//! The network boundary: a small trait, and the production implementation.
//!
//! Only two hosts are ever contacted. There is no API-key path and no redirect
//! following, so a credential cannot reach another host or another billing
//! route. The usual proxy variables are honored, but TLS still ends at OpenAI.

use crate::{CancelToken, Error, ErrorKind, Result, Subscription};
use http::{HeaderMap, Method};
use std::{
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use tokio::{runtime, sync::oneshot, task::AbortHandle, time::timeout};
use zeroize::Zeroizing;

/// Hosts that may receive a request.
const HOSTS: [&str; 2] = ["auth.openai.com", "api.openai.com"];

/// Time and size limits for one request.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Longest wait for response headers.
    pub headers: Duration,
    /// Longest silence between body chunks.
    pub idle: Duration,
    /// Longest total duration.
    pub total: Duration,
    /// Largest accepted body.
    pub body_bytes: usize,
}

impl Limits {
    /// Sign-in, renewal, and catalog calls.
    pub(crate) const SHORT: Self = Self {
        headers: Duration::from_secs(20),
        idle: Duration::from_secs(10),
        total: Duration::from_secs(30),
        body_bytes: 1024 * 1024,
    };
    /// Streaming inference.
    pub(crate) const STREAM: Self = Self {
        headers: Duration::from_secs(60),
        idle: Duration::from_secs(60),
        total: Duration::from_secs(180),
        body_bytes: 8 * 1024 * 1024,
    };
}

/// One outgoing request. `Debug` prints only the method, host, and path.
pub struct Request {
    /// `GET` or `POST`.
    pub method: Method,
    /// Absolute URL. Never contains a credential.
    pub url: String,
    /// Headers. May contain a bearer token.
    pub headers: HeaderMap,
    /// Body. May contain an authorization code or refresh token.
    pub body: Zeroizing<Vec<u8>>,
    /// Limits the transport must enforce.
    pub limits: Limits,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = self.url.split(['?', '#']).next().unwrap_or_default();
        write!(f, "Request({} {path})", self.method)
    }
}

/// A response whose headers have arrived.
pub struct Response {
    /// HTTP status.
    pub status: u16,
    /// Response headers.
    pub headers: HeaderMap,
    /// Remaining body.
    pub body: Box<dyn Body>,
}

/// A response body read in order. Dropping it must close the connection.
pub trait Body: Send {
    /// The next chunk, or `None` at a clean end.
    fn chunk(&mut self) -> std::result::Result<Option<Vec<u8>>, TransportError>;
}

/// Why a transfer failed. Carries no address, header, or body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// The cancel token fired.
    #[error("cancelled")]
    Cancelled,
    /// A limit in [`Limits`] elapsed.
    #[error("timed out")]
    Timeout,
    /// The connection could not be made, including TLS failure.
    #[error("could not connect")]
    Connect,
    /// The connection closed early.
    #[error("connection interrupted")]
    Interrupted,
    /// The body passed the size limit.
    #[error("response too large")]
    TooLarge,
    /// The request was not allowed or could not be built.
    #[error("request rejected locally")]
    Rejected,
}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        match error {
            TransportError::Cancelled => Error::new(ErrorKind::Cancelled),
            TransportError::Timeout => Error::new(ErrorKind::Timeout),
            TransportError::Connect => Error::because(ErrorKind::Network, "connect"),
            TransportError::Interrupted => Error::because(ErrorKind::Network, "interrupted"),
            TransportError::TooLarge => Error::because(ErrorKind::Protocol, "response_size"),
            TransportError::Rejected => Error::because(ErrorKind::Protocol, "request"),
        }
    }
}

/// Sends requests for this crate.
///
/// The app uses [`HttpTransport`]. Implement this only for tests or a
/// host-managed network stack: an implementation sees live credentials.
///
/// `send` returns once headers arrive. It must stop promptly on cancellation,
/// enforce the limits, verify TLS, and never follow a redirect.
pub trait Transport: Send + Sync {
    /// Send one request without retrying it.
    fn send(
        &self,
        request: Request,
        cancel: &CancelToken,
    ) -> std::result::Result<Response, TransportError>;
}

/// Read a short body completely.
pub(crate) fn read_all(mut body: Box<dyn Body>, cap: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut all = Zeroizing::new(Vec::new());
    while let Some(chunk) = body.chunk()? {
        let chunk = Zeroizing::new(chunk);
        if all.len() + chunk.len() > cap {
            return Err(TransportError::TooLarge.into());
        }
        all.extend_from_slice(&chunk);
    }
    Ok(all)
}

/// One background thread that drives sockets. It stops when dropped.
pub(crate) struct Io {
    handle: runtime::Handle,
    _stop: oneshot::Sender<()>,
}

impl Io {
    pub(crate) fn start() -> Result<Arc<Self>> {
        let failed = || Error::because(ErrorKind::Loopback, "io_thread");
        let runtime = runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(|_| failed())?;
        let handle = runtime.handle().clone();
        let (stop, stopped) = oneshot::channel::<()>();
        thread::Builder::new()
            .name("spoke-plan-io".into())
            // The runtime lives and dies on this thread, so dropping the
            // client is safe even from inside another async runtime.
            .spawn(move || drop(runtime.block_on(stopped)))
            .map_err(|_| failed())?;
        Ok(Arc::new(Self {
            handle,
            _stop: stop,
        }))
    }

    pub(crate) fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) -> Task {
        Task(self.handle.spawn(task).abort_handle())
    }
}

/// Aborts its background task when dropped, which closes the socket.
pub(crate) struct Task(AbortHandle);

impl Task {
    pub(crate) fn abort_on(&self, cancel: &CancelToken) -> Subscription {
        let abort = self.0.clone();
        cancel.on_cancel(move || abort.abort())
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Frame {
    Head(u16, HeaderMap),
    Chunk(Vec<u8>),
    End(std::result::Result<(), TransportError>),
}

/// HTTPS to OpenAI using rustls and bundled Mozilla roots.
///
/// It uses reqwest's async client on a private thread rather than
/// `reqwest::blocking`, because a blocking `send` cannot be aborted: a
/// cancelled request would keep running, and could keep using the plan, until
/// the server answered.
pub struct HttpTransport {
    io: Arc<Io>,
    client: reqwest::Client,
    #[cfg(test)]
    pub(crate) allow_loopback: bool,
}

impl HttpTransport {
    /// Create the production transport with its own network thread.
    pub fn new() -> Result<Self> {
        Self::on(Io::start()?)
    }

    pub(crate) fn on(io: Arc<Io>) -> Result<Self> {
        let client = Self::builder()
            .https_only(true)
            .build()
            .map_err(|_| Error::because(ErrorKind::Network, "tls_setup"))?;
        Ok(Self {
            io,
            client,
            #[cfg(test)]
            allow_loopback: false,
        })
    }

    fn builder() -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("Spoke/", env!("CARGO_PKG_VERSION")))
    }

    fn admits(&self, url: &str) -> bool {
        let Ok(url) = url::Url::parse(url) else {
            return false;
        };
        #[cfg(test)]
        if self.allow_loopback && url.host_str() == Some("127.0.0.1") {
            return true;
        }
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some_and(|host| HOSTS.contains(&host))
    }
}

/// Map without keeping the error: its text includes the URL.
fn classify(error: &reqwest::Error) -> TransportError {
    if error.is_timeout() {
        TransportError::Timeout
    } else if error.is_connect() {
        TransportError::Connect
    } else if error.is_builder() {
        TransportError::Rejected
    } else {
        TransportError::Interrupted
    }
}

async fn pump(
    client: reqwest::Client,
    request: reqwest::Request,
    limits: Limits,
    frames: &mpsc::Sender<Frame>,
) -> std::result::Result<(), TransportError> {
    let mut response = timeout(limits.headers, client.execute(request))
        .await
        .map_err(|_| TransportError::Timeout)?
        .map_err(|error| classify(&error))?;
    let head = Frame::Head(response.status().as_u16(), response.headers().clone());
    if frames.send(head).is_err() {
        return Ok(());
    }
    let mut received = 0usize;
    while let Some(chunk) = timeout(limits.idle, response.chunk())
        .await
        .map_err(|_| TransportError::Timeout)?
        .map_err(|error| classify(&error))?
    {
        received = received.saturating_add(chunk.len());
        if received > limits.body_bytes {
            return Err(TransportError::TooLarge);
        }
        if frames.send(Frame::Chunk(chunk.to_vec())).is_err() {
            return Ok(());
        }
    }
    Ok(())
}

impl Transport for HttpTransport {
    fn send(
        &self,
        request: Request,
        cancel: &CancelToken,
    ) -> std::result::Result<Response, TransportError> {
        if cancel.is_cancelled() {
            return Err(TransportError::Cancelled);
        }
        if !self.admits(&request.url) {
            return Err(TransportError::Rejected);
        }
        let limits = request.limits;
        let outgoing = self
            .client
            .request(request.method, &request.url)
            .headers(request.headers)
            .body(request.body.to_vec())
            .build()
            .map_err(|error| classify(&error))?;
        let (frames, incoming) = mpsc::channel();
        let client = self.client.clone();
        let task = self.io.spawn(async move {
            let result = timeout(limits.total, pump(client, outgoing, limits, &frames))
                .await
                .unwrap_or(Err(TransportError::Timeout));
            let _ = frames.send(Frame::End(result));
        });
        let hook = task.abort_on(cancel);
        let body = Incoming {
            incoming,
            cancel: cancel.clone(),
            _hook: hook,
            _task: task,
        };
        match body.next()? {
            Frame::Head(status, headers) => Ok(Response {
                status,
                headers,
                body: Box::new(body),
            }),
            Frame::End(Err(error)) => Err(error),
            _ => Err(TransportError::Interrupted),
        }
    }
}

struct Incoming {
    incoming: mpsc::Receiver<Frame>,
    cancel: CancelToken,
    _hook: Subscription,
    _task: Task,
}

impl Incoming {
    fn next(&self) -> std::result::Result<Frame, TransportError> {
        // Cancelling aborts the task, which drops the sender and wakes this.
        let frame = self.incoming.recv();
        if self.cancel.is_cancelled() {
            return Err(TransportError::Cancelled);
        }
        frame.map_err(|_| TransportError::Interrupted)
    }
}

impl Body for Incoming {
    fn chunk(&mut self) -> std::result::Result<Option<Vec<u8>>, TransportError> {
        match self.next()? {
            Frame::Chunk(bytes) => Ok(Some(bytes)),
            Frame::End(result) => result.map(|()| None),
            Frame::Head(..) => Err(TransportError::Interrupted),
        }
    }
}

#[cfg(test)]
mod tests;
