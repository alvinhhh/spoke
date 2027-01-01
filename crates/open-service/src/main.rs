//! Optional HTTP/1.1 upstream for a same-host HTTPS reverse proxy.
mod source;
mod store;

use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::Full;
use hyper::{
    Method, Request, Response, StatusCode, body::Bytes, header, server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use store::{Action, Id, Outcome, Store};
use tokio::{
    net::TcpListener,
    sync::{Mutex, Semaphore},
    time,
};

type Shared = Arc<Mutex<Store>>;
type Reply = Response<Full<Bytes>>;
const OPENS_MEDIA_TYPE: &str = "application/vnd.spoke.opens+json";
const OPENS_V2_MEDIA_TYPE: &str = "application/vnd.spoke.opens.v2+json";
const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff!\xf9\x04\x01\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";

fn now() -> Option<i64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

fn decode(value: &str) -> Option<Id> {
    let mut bytes = [0; 32];
    if value.len() != 43 || URL_SAFE_NO_PAD.decode_slice(value, &mut bytes).ok()? != 32 {
        return None;
    }
    Some(bytes)
}

fn single<'a, B>(request: &'a Request<B>, name: &str) -> Option<&'a str> {
    let mut values = request.headers().get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn authorized_id<B>(request: &Request<B>) -> Option<Id> {
    let (scheme, token) = single(request, "authorization")?.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    Some(Sha256::digest(decode(token)?).into())
}

fn reply(status: StatusCode, mime: &'static str, data: impl Into<Bytes>) -> Reply {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(
            header::CACHE_CONTROL,
            "private, no-store, no-cache, max-age=0, must-revalidate",
        )
        .header(header::PRAGMA, "no-cache")
        .header(header::EXPIRES, "0")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Full::new(data.into()))
        .unwrap()
}

fn empty(status: StatusCode) -> Reply {
    let mut response = reply(status, "text/plain", Bytes::new());
    if status == StatusCode::UNAUTHORIZED {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer"),
        );
    }
    response
}

// Acquire the sole database slot before starting blocking work. A timed-out
// request cannot leave an unbounded queue of database jobs behind.
async fn apply(store: Shared, action: Action, id: Id) -> Option<Outcome> {
    let mut store = store.lock_owned().await;
    tokio::task::spawn_blocking(move || store.apply(action, id, now()?).ok())
        .await
        .ok()?
}

async fn handle<B>(store: Shared, request: Request<B>) -> Reply {
    if single(&request, "x-forwarded-proto") != Some("https") {
        return empty(StatusCode::FORBIDDEN);
    }
    let path = request.uri().path();
    let clean = request.uri().query().is_none()
        && !request.headers().contains_key(header::TRANSFER_ENCODING)
        && (!request.headers().contains_key(header::CONTENT_LENGTH)
            || single(&request, "content-length") == Some("0"));

    if let Some(pixel) = path
        .strip_prefix("/v1/p/")
        .and_then(|s| s.strip_suffix(".gif"))
    {
        if request.method() == Method::GET
            && clean
            && let Some(id) = decode(pixel)
        {
            // A missing, repeated or non-ASCII value is unknown.
            let agent = single(&request, "user-agent").unwrap_or_default();
            let _ = apply(store, Action::Load(source::classify(agent)), id).await;
        } else if request.method() != Method::GET && request.method() != Method::HEAD {
            return empty(StatusCode::METHOD_NOT_ALLOWED);
        }
        // Hyper suppresses the body for HEAD and retains the GET length.
        return reply(StatusCode::OK, "image/gif", GIF);
    }
    if path != "/v1/events" || !clean {
        return empty(StatusCode::NOT_FOUND);
    }
    let action = match *request.method() {
        Method::PUT => Action::Register,
        Method::GET => Action::Status,
        Method::DELETE => Action::Revoke,
        _ => return empty(StatusCode::METHOD_NOT_ALLOWED),
    };
    let Some(id) = authorized_id(&request) else {
        return empty(StatusCode::UNAUTHORIZED);
    };
    let accept = single(&request, "accept").unwrap_or_default().trim();
    let mime = [OPENS_MEDIA_TYPE, OPENS_V2_MEDIA_TYPE]
        .into_iter()
        .find(|mime| accept.eq_ignore_ascii_case(mime))
        .unwrap_or("application/json");
    let include_last = mime != "application/json";
    let include_source = mime == OPENS_V2_MEDIA_TYPE
        || (include_last && single(&request, "spoke-opens-version") == Some("2"));
    drop(request);
    match apply(store, action, id).await {
        Some(Outcome::Done) => empty(StatusCode::NO_CONTENT),
        Some(Outcome::Missing) => empty(StatusCode::NOT_FOUND),
        Some(Outcome::Event {
            first,
            last,
            source,
            expires,
        }) => {
            let data = if include_source {
                serde_json::json!({
                    "firstLoadAt": first,
                    "lastLoadAt": last,
                    "lastLoadSource": source,
                    "expiresAt": expires,
                })
            } else if include_last {
                serde_json::json!({"firstLoadAt": first, "lastLoadAt": last, "expiresAt": expires})
            } else {
                serde_json::json!({"firstLoadAt": first, "expiresAt": expires})
            };
            reply(StatusCode::OK, mime, data.to_string())
        }
        Some(Outcome::Limited) => empty(StatusCode::TOO_MANY_REQUESTS),
        Some(Outcome::Full) | None => empty(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn serve(listener: TcpListener, store: Shared) -> std::io::Result<()> {
    let cleanup = store.clone();
    tokio::spawn(async move {
        let mut interval = time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            let db = cleanup.clone().lock_owned().await;
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(t) = now() {
                    let _ = db.cleanup(t);
                }
            })
            .await;
        }
    });

    let slots = Arc::new(Semaphore::new(64));
    loop {
        let permit = slots.clone().acquire_owned().await.unwrap();
        let (stream, _) = listener.accept().await?;
        let state = store.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let service = service_fn(move |req| {
                let db = state.clone();
                async move { Ok::<_, Infallible>(handle(db, req).await) }
            });
            let conn = http1::Builder::new()
                .keep_alive(false)
                .auto_date_header(false)
                .max_headers(32)
                .max_buf_size(8192)
                .serve_connection(TokioIo::new(stream), service);
            let _ = time::timeout(Duration::from_secs(5), conn).await;
        });
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args_os()
        .nth(1)
        .ok_or("usage: spoke-open-service PRIVATE_DATA_DIRECTORY")?;
    let store = Store::open(dir.as_ref())?;
    store.cleanup(now().ok_or("invalid system clock")?)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let listener = TcpListener::bind("127.0.0.1:8787").await?;
            serve(listener, Arc::new(Mutex::new(store))).await
        })?;
    Ok(())
}

#[cfg(test)]
mod tests;
