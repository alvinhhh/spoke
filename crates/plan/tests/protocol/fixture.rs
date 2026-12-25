//! A synthetic OpenAI that enforces its side of the protocol.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use http::{HeaderMap, HeaderValue};
use rsa::{
    Pkcs1v15Sign, RsaPrivateKey,
    sha2::{Digest, Sha256},
    traits::PublicKeyParts,
};
use serde_json::{Value, json};
use spoke_plan::*;
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    net::TcpStream,
    result::Result,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicI64, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use url::Url;

pub const NOW: i64 = 1_800_000_000;
/// How long a test waits for another thread. Only a broken test gets there.
pub const PATIENCE: Duration = Duration::from_secs(60);
/// Longest acceptable reaction to a cancel. Far below `PATIENCE`, which is how
/// long a call that ignores the cancel would take, and roomy for a busy machine.
pub const PROMPT: Duration = Duration::from_secs(15);
pub const HOST_ID: &str = "urn:uuid:3f2b8c1e-9a4d-4f6b-8c2d-1e5a7b9c0d3f";
pub const PLAN_SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

pub struct Signer {
    key: RsaPrivateKey,
    pub kid: &'static str,
}

/// Two keys, so rotation can be tested. They are made fresh for each run, and
/// 1024 bits keeps that quick in a debug build.
static SIGNERS: LazyLock<[Signer; 2]> = LazyLock::new(|| {
    ["key-1", "key-2"].map(|kid| Signer {
        key: RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 1024).unwrap(),
        kid,
    })
});

pub fn signer(at: usize) -> &'static Signer {
    &SIGNERS[at]
}

impl Signer {
    fn jwk(&self) -> Value {
        json!({"kty": "RSA", "use": "sig", "alg": "RS256", "kid": self.kid,
               "n": B64.encode(self.key.n().to_bytes_be()), "e": B64.encode(self.key.e().to_bytes_be()),
               "x5c": ["ignored"]})
    }

    pub fn public_bytes(&self) -> Vec<u8> {
        self.key.n().to_bytes_be()
    }

    pub fn sign(&self, header: &Value, claims: &Value) -> String {
        let input = signing_input(header, claims);
        let signature = self
            .key
            .sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(&input))
            .unwrap();
        format!("{input}.{}", B64.encode(signature))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn signing_input(header: &Value, claims: &Value) -> String {
    format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(claims.to_string())
    )
}

#[derive(Default)]
pub struct FakeClock {
    now: AtomicI64,
    reads: AtomicU32,
}

impl FakeClock {
    pub fn advance(&self, secs: i64) {
        self.now.fetch_add(secs, Ordering::SeqCst);
    }

    /// Do `start`, then wait until something has read the clock.
    pub fn until_read<T>(&self, start: impl FnOnce() -> T) -> T {
        let before = self.reads.load(Ordering::SeqCst);
        let started = start();
        while self.reads.load(Ordering::SeqCst) == before {
            thread::sleep(Duration::from_millis(1));
        }
        started
    }
}

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        let now = self.now.load(Ordering::SeqCst);
        self.reads.fetch_add(1, Ordering::SeqCst);
        now
    }
}

/// An in-memory keychain with switchable faults.
#[derive(Default)]
pub struct MemoryStore {
    pub items: Mutex<HashMap<String, Vec<u8>>>,
    pub refuse_save: Mutex<bool>,
    pub locked: Mutex<bool>,
    pub saves: AtomicU32,
    /// Holds the next save open until the test releases it.
    pub gate: Gate,
}

/// Lets a test stop one call midway: it reports arrival, then waits.
pub type Gate = Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>;

/// Arm a gate. Returns (arrived, release).
pub fn arm(gate: &Gate) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (arrived, seen) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    *hold(gate) = Some((arrived, wait));
    (seen, release)
}

fn pass(gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>) {
    if let Some((arrived, release)) = gate {
        arrived.send(()).unwrap();
        release.recv_timeout(PATIENCE).unwrap();
    }
}

impl SecretStore for MemoryStore {
    fn load(&self, key: &str) -> Result<Option<SecretBytes>, StoreError> {
        if *hold(&self.locked) {
            return Err(StoreError::Locked);
        }
        Ok(hold(&self.items).get(key).cloned().map(SecretBytes::new))
    }
    fn save(&self, key: &str, value: &SecretBytes) -> Result<(), StoreError> {
        if *hold(&self.locked) || *hold(&self.refuse_save) {
            return Err(StoreError::Failed);
        }
        self.saves.fetch_add(1, Ordering::SeqCst);
        let gate = hold(&self.gate).take();
        pass(gate);
        hold(&self.items).insert(key.into(), value.expose().to_vec());
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), StoreError> {
        hold(&self.items).remove(key);
        Ok(())
    }
}

impl MemoryStore {
    pub fn record(&self, id: &ConnectionId) -> Value {
        serde_json::from_slice(&hold(&self.items)[id.as_str()]).unwrap()
    }
}

pub fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One request as the service saw it.
#[derive(Clone, Debug)]
pub struct Seen {
    pub url: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Seen {
    pub fn form(&self) -> HashMap<String, String> {
        url::form_urlencoded::parse(&self.body)
            .into_owned()
            .collect()
    }
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
    pub fn bearer(&self) -> String {
        self.headers["authorization"].to_str().unwrap()[7..].to_owned()
    }
}

pub enum Step {
    Bytes(Vec<u8>),
    /// Stay silent until the caller cancels.
    Stall,
    Fail(TransportError),
}

/// A scripted answer.
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub steps: Vec<Step>,
}

impl Reply {
    pub fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            headers: vec![
                ("content-type", "application/json".into()),
                ("x-request-id", "req_synthetic_1".into()),
            ],
            steps: vec![Step::Bytes(body.to_string().into_bytes())],
        }
    }

    pub fn code(status: u16, code: &str) -> Self {
        Self::json(
            status,
            json!({"error": {"code": code, "message": "secret prose", "param": null}}),
        )
    }

    pub fn stream(steps: Vec<Step>) -> Self {
        Self {
            status: 200,
            headers: vec![
                ("content-type", "text/event-stream; charset=utf-8".into()),
                ("x-request-id", "req_synthetic_2".into()),
            ],
            steps,
        }
    }

    pub fn events(events: &[Value]) -> Self {
        Self::stream(events.iter().map(|event| Step::Bytes(sse(event))).collect())
    }

    pub fn with_header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    fn send(self, cancel: &CancelToken) -> Response {
        let mut headers = HeaderMap::new();
        for (name, value) in self.headers {
            headers.insert(name, HeaderValue::from_str(&value).unwrap());
        }
        Response {
            status: self.status,
            headers,
            body: Box::new(Scripted {
                steps: self.steps.into(),
                cancel: cancel.clone(),
            }),
        }
    }
}

struct Scripted {
    steps: VecDeque<Step>,
    cancel: CancelToken,
}

impl Body for Scripted {
    fn chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        if self.cancel.is_cancelled() {
            return Err(TransportError::Cancelled);
        }
        match self.steps.pop_front() {
            None => Ok(None),
            Some(Step::Bytes(bytes)) => Ok(Some(bytes)),
            Some(Step::Fail(error)) => Err(error),
            Some(Step::Stall) => {
                let (wake, woken) = mpsc::channel();
                let _hook = self.cancel.on_cancel(move || {
                    let _ = wake.send(());
                });
                woken
                    .recv_timeout(PATIENCE)
                    .expect("a stalled stream was never cancelled");
                Err(TransportError::Cancelled)
            }
        }
    }
}

pub fn sse(event: &Value) -> Vec<u8> {
    format!(
        "event: {}\ndata: {event}\n\n",
        event["type"].as_str().unwrap()
    )
    .into_bytes()
}

pub fn created() -> Value {
    json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress", "store": false, "tools": [], "output": []}})
}

pub fn message_added() -> Value {
    json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "message", "role": "assistant", "content": []}})
}

pub fn delta(text: &str) -> Value {
    json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": text})
}

pub fn completed(text: &str) -> Value {
    json!({"type": "response.completed", "response": {
        "id": "resp_1", "status": "completed", "store": false, "tools": [], "model": "model-a-2026-12-01",
        "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]}],
        "usage": {"input_tokens": 11, "output_tokens": 3, "total_tokens": 14}}})
}

pub fn answer(text: &str) -> Reply {
    let (left, right) = text.split_at(text.len() / 2);
    Reply::events(&[
        created(),
        message_added(),
        delta(left),
        delta(right),
        completed(text),
    ])
}

/// An authorization waiting to be exchanged.
#[derive(Clone)]
struct Code {
    client_id: String,
    redirect_uri: String,
    challenge: String,
    nonce: String,
}

type Twist = Arc<dyn Fn(&mut Value, &mut Value) + Send + Sync>;
type Change = Arc<dyn Fn(&mut Value) + Send + Sync>;
type Forge = Arc<dyn Fn(String, &Value) -> String + Send + Sync>;

pub struct Server {
    pub seen: Vec<Seen>,
    codes: HashMap<String, Code>,
    /// Live refresh tokens and the client each belongs to.
    pub refresh: HashMap<String, String>,
    pub revoked: Vec<String>,
    issued: u32,
    /// Next answers for the models and responses endpoints.
    pub api: VecDeque<Reply>,
    /// Next answers for the token endpoint, before normal handling.
    pub token: VecDeque<Reply>,
    pub revocation: VecDeque<Reply>,
    /// Consulted before every request is handled.
    pub offline: bool,
    pub subject: String,
    pub email: String,
    pub next_client: String,
    pub scope: String,
    pub sign_with: usize,
    pub published: Vec<usize>,
    /// Alters ID token header and claims before signing.
    pub twist: Option<Twist>,
    /// Replaces a signed ID token.
    pub forge: Option<Forge>,
    /// Alters the token response.
    pub change: Option<Change>,
    /// Client ID named inside access tokens, when not the real one.
    pub access_client: Option<String>,
    pub discovery: Option<Change>,
}

pub struct FakeOpenAi {
    pub server: Mutex<Server>,
    pub clock: Arc<FakeClock>,
    /// Holds the next token response until the test releases it.
    pub gate: Gate,
}

impl FakeOpenAi {
    fn new(clock: Arc<FakeClock>) -> Self {
        Self {
            clock,
            gate: Mutex::new(None),
            server: Mutex::new(Server {
                seen: Vec::new(),
                codes: HashMap::new(),
                refresh: HashMap::new(),
                revoked: Vec::new(),
                issued: 0,
                api: VecDeque::new(),
                token: VecDeque::new(),
                revocation: VecDeque::new(),
                offline: false,
                subject: "user-one".into(),
                email: "alex@sample.example".into(),
                next_client: "oaiapp_workspace_one_AAAA".into(),
                scope: PLAN_SCOPES.into(),
                sign_with: 0,
                published: vec![0],
                twist: None,
                forge: None,
                change: None,
                access_client: None,
                discovery: None,
            }),
        }
    }

    pub fn server(&self) -> MutexGuard<'_, Server> {
        hold(&self.server)
    }

    pub fn requests(&self, path: &str) -> Vec<Seen> {
        self.server()
            .seen
            .iter()
            .filter(|seen| seen.url.ends_with(path))
            .cloned()
            .collect()
    }

    /// Act as the authorization page: check the request, then approve it.
    /// Returns the callback URL the browser would be sent to.
    pub fn approve(&self, authorization_url: &str) -> Url {
        let url = Url::parse(authorization_url).unwrap();
        assert_eq!(
            url.origin().ascii_serialization(),
            "https://auth.openai.com"
        );
        assert_eq!(url.path(), "/api/accounts/authorize");
        let ask: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(ask.len(), url.query_pairs().count(), "repeated parameter");
        assert_eq!(ask["response_type"], "code");
        assert_eq!(ask["scope"], PLAN_SCOPES);
        assert_eq!(ask["resource"], "https://api.openai.com/v1");
        assert_eq!(ask["code_challenge_method"], "S256");
        assert_eq!(ask["ext_agent_host_id"], HOST_ID);
        for random in ["state", "nonce", "code_challenge"] {
            assert_eq!(ask[random].len(), 43, "{random} should hold 256 bits");
        }
        let mut server = self.server();
        let client_id = if ask["client_id"] == "dynamic_agent_client" {
            assert_eq!(ask["agent_name_hint"], "Spoke");
            server.next_client.clone()
        } else {
            assert!(!ask.contains_key("agent_name_hint"));
            ask["client_id"].clone()
        };
        server.issued += 1;
        let code = format!("code-{}&client_id=smuggled", server.issued);
        server.codes.insert(
            code.clone(),
            Code {
                client_id: client_id.clone(),
                redirect_uri: ask["redirect_uri"].clone(),
                challenge: ask["code_challenge"].clone(),
                nonce: ask["nonce"].clone(),
            },
        );
        let mut callback = Url::parse(&ask["redirect_uri"]).unwrap();
        assert_eq!(callback.host_str(), Some("127.0.0.1"));
        assert_eq!(callback.path(), "/auth/callback");
        callback
            .query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("scope", &server.scope)
            .append_pair("state", &ask["state"])
            .append_pair("client_id", &client_id);
        callback
    }

    fn issue(&self, server: &mut Server, client_id: &str, nonce: Option<&str>) -> Reply {
        let now = self.clock.now();
        server.issued += 1;
        let number = server.issued;
        let named = server.access_client.clone();
        let access = signing_input(
            &json!({"alg": "RS256"}),
            &json!({"client_id": named.as_deref().unwrap_or(client_id), "jti": format!("access-{number}")}),
        ) + ".c2lnbmF0dXJl";
        // Lowercase and short: the hardest shape to tell from an error code.
        let refresh = hex(&Sha256::digest(format!("refresh-{number}"))[..20]);
        server.refresh.insert(refresh.clone(), client_id.into());
        let mut header = json!({"alg": "RS256", "typ": "JWT", "kid": signer(server.sign_with).kid});
        let mut claims = json!({
            "iss": "https://auth.openai.com", "sub": server.subject, "aud": [client_id],
            "iat": now, "exp": now + 3600, "auth_time": now, "jti": format!("id-{number}"),
            "email": server.email, "email_verified": true, "name": "Alex Rivera", "sid": "sid_1",
            "https://api.openai.com/auth": {"per_user_salt": "synthetic"},
            "at_hash": B64.encode(&Sha256::digest(&access)[..16]),
        });
        if let Some(nonce) = nonce {
            claims["nonce"] = nonce.into();
        }
        if let Some(twist) = &server.twist {
            twist(&mut header, &mut claims);
        }
        let mut id_token = signer(server.sign_with).sign(&header, &claims);
        if let Some(forge) = &server.forge {
            id_token = forge(id_token, &claims);
        }
        let mut body = json!({"access_token": access, "refresh_token": refresh, "id_token": id_token,
            "token_type": "Bearer", "expires_in": 3600, "scope": server.scope});
        if let Some(change) = &server.change {
            change(&mut body);
        }
        Reply::json(200, body)
    }

    fn token(&self, server: &mut Server, seen: &Seen) -> Reply {
        let form = seen.form();
        assert_eq!(form["resource"], "https://api.openai.com/v1");
        assert!(!form.contains_key("client_secret"));
        assert!(!seen.headers.contains_key("authorization"));
        assert_ne!(form["client_id"], "dynamic_agent_client");
        let client_id = form["client_id"].clone();
        match form["grant_type"].as_str() {
            "authorization_code" => {
                let Some(code) = server.codes.remove(&form["code"]) else {
                    return Reply::json(400, json!({"error": "invalid_grant"}));
                };
                let proof = B64.encode(Sha256::digest(&form["code_verifier"]));
                if proof != code.challenge
                    || form["redirect_uri"] != code.redirect_uri
                    || client_id != code.client_id
                {
                    return Reply::json(400, json!({"error": "invalid_grant"}));
                }
                self.issue(server, &client_id, Some(&code.nonce))
            }
            "refresh_token" => {
                assert!(!form.contains_key("scope"), "scope would change the grant");
                // Rotation: each refresh token works once.
                match server.refresh.remove(&form["refresh_token"]) {
                    Some(owner) if owner == client_id => self.issue(server, &client_id, None),
                    _ => Reply::code(400, "refresh_token_reused"),
                }
            }
            other => panic!("unexpected grant {other}"),
        }
    }
}

impl Transport for FakeOpenAi {
    fn send(&self, request: Request, cancel: &CancelToken) -> Result<Response, TransportError> {
        if cancel.is_cancelled() {
            return Err(TransportError::Cancelled);
        }
        let seen = Seen {
            url: request.url.clone(),
            headers: request.headers.clone(),
            body: request.body.to_vec(),
        };
        self.server().seen.push(seen.clone());
        if self.server().offline {
            return Err(TransportError::Connect);
        }
        let reply = match (request.method.as_str(), request.url.as_str()) {
            ("GET", "https://auth.openai.com/.well-known/openid-configuration") => {
                let mut document = discovery();
                if let Some(change) = &self.server().discovery {
                    change(&mut document);
                }
                Reply::json(200, document)
            }
            ("GET", "https://auth.openai.com/.well-known/jwks.json") => {
                let published = self.server().published.clone();
                let keys: Vec<_> = published.iter().map(|at| signer(*at).jwk()).collect();
                Reply::json(200, json!({ "keys": keys }))
            }
            ("POST", "https://auth.openai.com/api/accounts/oauth/token") => {
                let gate = hold(&self.gate).take();
                let reply = {
                    let mut server = self.server();
                    match server.token.pop_front() {
                        Some(reply) => reply,
                        None => self.token(&mut server, &seen),
                    }
                };
                // The service has already rotated the token at this point.
                pass(gate);
                reply
            }
            ("POST", "https://auth.openai.com/api/accounts/oauth/revoke") => {
                let form = seen.form();
                let mut server = self.server();
                match server.revocation.pop_front() {
                    Some(reply) => reply,
                    None => {
                        assert_eq!(form["token_type_hint"], "refresh_token");
                        server.refresh.remove(&form["token"]);
                        server.revoked.push(form["token"].clone());
                        Reply {
                            status: 200,
                            headers: vec![],
                            steps: vec![],
                        }
                    }
                }
            }
            ("GET", "https://api.openai.com/v1/models") => {
                self.server().api.pop_front().unwrap_or_else(|| {
                    Reply::json(
                        200,
                        json!({"models": [
                            {"slug": "model-a", "display_name": "Model A", "visibility": "list"},
                            {"slug": "model-b", "display_name": "Model B", "visibility": "list"},
                            {"slug": "internal", "display_name": "Internal", "visibility": "hide"}]}),
                    )
                })
            }
            ("POST", "https://api.openai.com/v1/responses") => self
                .server()
                .api
                .pop_front()
                .unwrap_or_else(|| answer("OK")),
            (method, url) => panic!("unexpected request {method} {url}"),
        };
        Ok(reply.send(cancel))
    }
}

/// OpenAI's published document, as served in December 2026.
fn discovery() -> Value {
    json!({
        "issuer": "https://auth.openai.com",
        "authorization_response_iss_parameter_supported": true,
        "authorization_endpoint": "https://auth.openai.com/api/accounts/authorize",
        "token_endpoint": "https://auth.openai.com/api/accounts/oauth/token",
        "revocation_endpoint": "https://auth.openai.com/api/accounts/oauth/revoke",
        "jwks_uri": "https://auth.openai.com/.well-known/jwks.json",
        "userinfo_endpoint": "https://auth.openai.com/api/accounts/oauth/userinfo",
        "scopes_supported": ["openid", "profile", "email", "offline_access"],
        "claims_supported": ["sub", "name", "email", "email_verified"],
        "response_types_supported": ["code"],
        "code_challenge_methods_supported": ["S256"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post", "none"],
        "revocation_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post", "none"],
        "request_uri_parameter_supported": false,
        "request_parameter_supported": false
    })
}

/// Everything one test needs.
pub struct World {
    pub api: Arc<FakeOpenAi>,
    pub store: Arc<MemoryStore>,
    pub clock: Arc<FakeClock>,
    pub client: PlanClient,
}

pub fn sample() -> LocalAccount {
    LocalAccount::sample("sample-inbox").unwrap()
}

pub fn never() -> CancelToken {
    CancelToken::new()
}

impl World {
    pub fn new() -> Self {
        let clock = Arc::new(FakeClock::default());
        clock.advance(NOW);
        let api = Arc::new(FakeOpenAi::new(Arc::clone(&clock)));
        let store = Arc::new(MemoryStore::default());
        let client = connect(&api, &store, HOST_ID);
        Self {
            api,
            store,
            clock,
            client,
        }
    }

    /// A second client on the same store, as after an app restart.
    pub fn restart(&self) -> PlanClient {
        connect(&self.api, &self.store, HOST_ID)
    }

    pub fn on_host(&self, host_id: &str) -> PlanClient {
        connect(&self.api, &self.store, host_id)
    }

    /// Start a sign-in and return the callback the browser would receive.
    pub fn begin(&self, request: SignIn) -> (PendingSignIn, Url) {
        let pending = self.client.begin_sign_in(request, &never()).unwrap();
        let callback = self.api.approve(pending.authorization_url().expose());
        (pending, callback)
    }

    /// Finish on a worker while the "browser" visits `urls` in order.
    pub fn finish(&self, pending: PendingSignIn, urls: &[Url]) -> Result<Connected, Error> {
        let worker = thread::spawn(move || pending.finish(&never()));
        for url in urls {
            visit(url);
        }
        worker.join().unwrap()
    }

    pub fn try_sign_in(&self, request: SignIn) -> Result<Connected, Error> {
        let (pending, callback) = self.begin(request);
        self.finish(pending, &[callback])
    }

    pub fn sign_in(&self) -> ConnectionId {
        self.sign_in_as(sample())
    }

    pub fn sign_in_as(&self, account: LocalAccount) -> ConnectionId {
        self.try_sign_in(SignIn::new(account))
            .unwrap()
            .connection
            .id
    }

    pub fn session(&self, id: &ConnectionId) -> Session {
        self.client.session(&sample(), id).unwrap()
    }

    /// Signed in, with `model-a` already checked.
    pub fn ready(&self) -> Session {
        let session = self.session(&self.sign_in());
        session.models(&never()).unwrap();
        session.verify_model("model-a", &never()).unwrap();
        session
    }

    pub fn reply(&self, reply: Reply) {
        self.api.server().api.push_back(reply);
    }
}

fn connect(api: &Arc<FakeOpenAi>, store: &Arc<MemoryStore>, host_id: &str) -> PlanClient {
    PlanClient::with_transport(
        HostId::parse(host_id).unwrap(),
        Arc::clone(store) as Arc<dyn SecretStore>,
        Arc::clone(api) as Arc<dyn Transport>,
        Arc::clone(&api.clock) as Arc<dyn Clock>,
    )
    .unwrap()
}

/// Draft with an approval granted on the spot.
pub fn draft(session: &Session, cancel: &CancelToken) -> (Result<Draft, Error>, Vec<Event>) {
    let preview = session
        .preview_sample(SampleThread::VenueBooking, SampleGoal::Accept, "model-a")
        .unwrap();
    let approved = session.approve(&preview.id).unwrap();
    let mut events = Vec::new();
    let result = session.draft(approved, cancel, &mut |event| events.push(event));
    (result, events)
}

/// Visit a loopback URL the way a browser does.
pub fn visit(url: &Url) -> String {
    let target = &url[url::Position::BeforePath..];
    let authority = format!("127.0.0.1:{}", url.port().unwrap());
    raw(
        url,
        &format!("GET {target} HTTP/1.1\r\nHost: {authority}\r\nAccept: text/html\r\n\r\n"),
    )
}

/// Send exact bytes to the loopback port and read the whole reply.
pub fn raw(url: &Url, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let _ = stream.write_all(request.as_bytes());
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    reply
}

/// Replace one query parameter, or remove it.
pub fn with_param(url: &Url, name: &str, value: Option<&str>) -> Url {
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .into_owned()
        .filter(|(key, _)| key != name)
        .collect();
    pairs.extend(value.map(|value| (name.to_owned(), value.to_owned())));
    let mut changed = url.clone();
    changed.query_pairs_mut().clear().extend_pairs(pairs);
    changed
}
