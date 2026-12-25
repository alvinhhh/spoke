//! The temporary `127.0.0.1` listener that receives the browser redirect.
//!
//! Any program or web page on the device can reach this port, so a request
//! without the secret `state` is answered and ignored. It can neither finish
//! the sign-in nor end it.

use crate::{CancelToken, Error, ErrorKind, Result, endpoints, secret::Secret, transport::Io};
use openidconnect::CsrfToken;
use std::{
    net::Ipv4Addr,
    sync::{Arc, mpsc},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

const PATH: &str = "/auth/callback";
/// Browsers open idle connections in advance, so one visitor must not block
/// the next, and a flood must not grow without bound.
const MAX_VISITORS: usize = 32;
const VISIT_LIMIT: Duration = Duration::from_secs(10);
/// Large, because browsers share `127.0.0.1` cookies across every local port.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// A bound listener. Closed on drop.
pub(crate) struct Loopback {
    listener: std::net::TcpListener,
    authority: String,
}

/// Query parameters from a redirect that carried the right `state`.
pub(crate) struct Returned(Vec<(String, Secret)>);

impl Returned {
    fn parse(query: &str) -> Self {
        Self(
            url::form_urlencoded::parse(query.as_bytes())
                .map(|(name, value)| (name.into_owned(), Secret::new(value)))
                .collect(),
        )
    }

    /// The value, unless it is missing or repeated.
    fn only(&self, name: &str) -> Option<&str> {
        let mut found = self.0.iter().filter(|(key, _)| key == name);
        match (found.next(), found.next()) {
            (Some((_, value)), None) => Some(value.expose()),
            _ => None,
        }
    }

    fn has_repeats(&self) -> bool {
        self.0
            .iter()
            .enumerate()
            .any(|(at, (name, _))| self.0[..at].iter().any(|(earlier, _)| earlier == name))
    }
}

/// A callback that passed every check.
pub(crate) struct Accepted {
    pub(crate) code: Secret,
    pub(crate) client_id: String,
}

/// Interpret a redirect whose `state` already matched.
///
/// `registered` is the client ID this attempt was started with, if any.
pub(crate) fn accept(returned: &Returned, registered: Option<&str>) -> Result<Accepted> {
    let rejected = |reason| Error::because(ErrorKind::CallbackRejected, reason);
    if returned.has_repeats() {
        return Err(rejected("repeated_parameter"));
    }
    // RFC 9207. The documented callback omits `iss`, so absence is allowed and
    // the ID token's issuer check still applies. A wrong value never is.
    if returned
        .only("iss")
        .is_some_and(|issuer| issuer != endpoints::ISSUER)
    {
        return Err(rejected("issuer"));
    }
    let code = returned.only("code").filter(|code| !code.trim().is_empty());
    match (returned.only("error"), code) {
        (Some(_), Some(_)) => return Err(rejected("code_and_error")),
        (Some("access_denied"), None) => return Err(Error::new(ErrorKind::ConsentDeclined)),
        (Some("temporarily_unavailable" | "server_error"), None) => {
            return Err(Error::new(ErrorKind::TemporarilyUnavailable));
        }
        (Some(_), None) => return Err(rejected("provider_error")),
        (None, _) => {}
    }
    let code = code.ok_or_else(|| rejected("code"))?;
    let client_id = match (returned.only("client_id"), registered) {
        (Some(issued), Some(known)) if issued != known => {
            return Err(Error::because(ErrorKind::AccountMismatch, "client_id"));
        }
        (_, Some(known)) => known,
        (Some(issued), None) if issued != endpoints::DYNAMIC_CLIENT => issued,
        (_, None) => return Err(Error::new(ErrorKind::RegistrationIncomplete)),
    };
    let well_formed = (1..=200).contains(&client_id.len())
        && client_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':'));
    if !well_formed {
        return Err(rejected("client_id"));
    }
    Ok(Accepted {
        code: Secret::new(code),
        client_id: client_id.to_owned(),
    })
}

impl Loopback {
    pub(crate) fn bind() -> Result<Self> {
        let failed = |_| Error::because(ErrorKind::Loopback, "bind");
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        Ok(Self {
            listener,
            authority: format!("127.0.0.1:{port}"),
        })
    }

    pub(crate) fn redirect_uri(&self) -> String {
        format!("http://{}{PATH}", self.authority)
    }

    /// Wait for the redirect that carries `state`.
    pub(crate) fn wait(
        self,
        io: &Io,
        state: CsrfToken,
        limit: Duration,
        cancel: &CancelToken,
    ) -> Result<Returned> {
        let (done, outcome) = mpsc::channel();
        let guard = Arc::new(Guard {
            authority: self.authority,
            state,
        });
        let listener = self.listener;
        let task = io.spawn(async move {
            let result = tokio::select! {
                () = sleep(limit) => Err(Error::new(ErrorKind::SignInExpired)),
                result = serve(listener, guard) => result,
            };
            let _ = done.send(result);
        });
        let _hook = task.abort_on(cancel);
        let result = outcome.recv();
        cancel.check()?;
        result.unwrap_or_else(|_| Err(Error::because(ErrorKind::Loopback, "stopped")))
    }
}

async fn serve(listener: std::net::TcpListener, guard: Arc<Guard>) -> Result<Returned> {
    let listener = TcpListener::from_std(listener)
        .map_err(|_| Error::because(ErrorKind::Loopback, "listen"))?;
    let mut visitors = JoinSet::new();
    loop {
        tokio::select! {
            visit = visitors.join_next(), if !visitors.is_empty() => {
                if let Some(Ok(Some(returned))) = visit {
                    return Ok(returned);
                }
            }
            accepted = listener.accept(), if visitors.len() < MAX_VISITORS => match accepted {
                Ok((stream, _)) => {
                    let guard = Arc::clone(&guard);
                    visitors.spawn(async move {
                        timeout(VISIT_LIMIT, guard.visit(stream)).await.ok().flatten()
                    });
                }
                // Out of descriptors, for example. Do not spin.
                Err(_) => sleep(Duration::from_millis(100)).await,
            },
        }
    }
}

struct Guard {
    authority: String,
    state: CsrfToken,
}

#[derive(Clone, Copy)]
enum Page {
    Finishing,
    Declined,
    NotValid,
    NotFound,
    WrongMethod,
}

impl Guard {
    async fn visit(&self, mut stream: TcpStream) -> Option<Returned> {
        let mut head = Zeroizing::new(Vec::new());
        let mut chunk = Zeroizing::new([0u8; 2048]);
        while !head.windows(4).any(|end| end == b"\r\n\r\n") {
            let count = stream.read(chunk.as_mut_slice()).await.ok()?;
            if count == 0 || head.len() + count > MAX_HEAD_BYTES {
                return None;
            }
            head.extend_from_slice(&chunk[..count]);
        }
        let (page, returned) = self.judge(&head);
        // The redirect counts even if the browser leaves before reading this.
        let _ = stream.write_all(&page.render()).await;
        let _ = stream.shutdown().await;
        returned
    }

    /// Decide what one request is. Only a match returns parameters.
    fn judge(&self, head: &[u8]) -> (Page, Option<Returned>) {
        let mut headers = [httparse::EMPTY_HEADER; 100];
        let mut request = httparse::Request::new(&mut headers);
        if !matches!(request.parse(head), Ok(httparse::Status::Complete(_))) {
            return (Page::NotValid, None);
        }
        // A page using DNS rebinding arrives with its own host name.
        let mut hosts = request
            .headers
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case("host"));
        let own_host = hosts
            .next()
            .is_some_and(|host| host.value == self.authority.as_bytes())
            && hosts.next().is_none();
        if !own_host {
            return (Page::NotValid, None);
        }
        let target = request.path.unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path != PATH {
            return (Page::NotFound, None);
        }
        if request.method != Some("GET") {
            return (Page::WrongMethod, None);
        }
        let returned = Returned::parse(query);
        // `CsrfToken` equality compares digests, not text.
        let matches = returned
            .only("state")
            .is_some_and(|state| CsrfToken::new(state.to_owned()) == self.state);
        if !matches {
            return (Page::NotValid, None);
        }
        let page = if returned.only("error").is_some() {
            Page::Declined
        } else {
            Page::Finishing
        };
        (page, Some(returned))
    }
}

impl Page {
    /// Fixed text only. Nothing from the request is echoed.
    fn render(self) -> Vec<u8> {
        let (status, title, text) = match self {
            Self::Finishing => (
                "200 OK",
                "Return to Spoke",
                "Spoke received the browser response. You can close this tab.",
            ),
            Self::Declined => (
                "200 OK",
                "Sign-in was not completed",
                "You can close this tab and return to Spoke.",
            ),
            Self::NotValid => (
                "400 Bad Request",
                "This link is not valid",
                "Return to Spoke and start sign-in again if needed.",
            ),
            Self::NotFound => ("404 Not Found", "Nothing here", "Return to Spoke."),
            Self::WrongMethod => ("405 Method Not Allowed", "Nothing here", "Return to Spoke."),
        };
        let body = format!(
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title>\
             <style>:root{{color-scheme:light dark}}body{{font:1rem/1.5 system-ui,sans-serif;\
             max-width:28rem;margin:20vh auto;padding:0 1.5rem}}</style>\
             <h1>{title}</h1><p>{text}</p></html>"
        );
        format!(
            "HTTP/1.1 {status}\r\n\
             Content-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\n\
             Cache-Control: no-store\r\n\
             Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n\
             Referrer-Policy: no-referrer\r\n\
             X-Content-Type-Options: nosniff\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }
}

#[cfg(test)]
mod tests;
