//! ChatGPT commands from sign-in to an edited draft, against a synthetic OpenAI and credential
//! store. Nothing here reaches a real account, the network or this device's credentials.
#![cfg(all(
    feature = "synthetic-chatgpt",
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]

#[allow(dead_code)]
#[path = "../../plan/tests/protocol/fixture.rs"]
mod fixture;
#[path = "chatgpt/mail.rs"]
mod mail;

use fixture::{
    Gate, HOST_ID, PATIENCE, PROMPT, Reply, Step, World, answer, arm, created, delta,
    message_added, sse, visit,
};
use serde_json::{Value, json};
use spoke_core::{Cancel, Engine, Error, Request};
use spoke_plan::{Clock, SecretBytes, SecretStore, StoreError, Transport, TransportError};
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpStream,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const KEY: [u8; 32] = [57; 32];

/// A credential store that can be locked, and that counts how often it is asked.
#[derive(Default)]
struct Wallet {
    items: Mutex<HashMap<String, Vec<u8>>>,
    locked: AtomicBool,
    /// Reading fails although writing would work.
    unreadable: AtomicBool,
    calls: AtomicUsize,
    /// Holds the next call open until the test releases it.
    gate: Gate,
}

impl Wallet {
    fn open(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, Vec<u8>>>, StoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let held = self.gate.lock().unwrap().take();
        if let Some((arrived, release)) = held {
            arrived.send(()).unwrap();
            release.recv_timeout(PATIENCE).unwrap();
        }
        if self.locked.load(Ordering::SeqCst) {
            return Err(StoreError::Locked);
        }
        Ok(self.items.lock().unwrap())
    }

    fn lock(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }

    /// Stored sign-ins, without the installation's own ID.
    fn records(&self) -> Vec<String> {
        let items = self.items.lock().unwrap();
        let mut keys: Vec<_> = items.keys().filter(|key| *key != "installation").collect();
        keys.sort();
        keys.into_iter().cloned().collect()
    }
}

impl SecretStore for Wallet {
    fn load(&self, key: &str) -> Result<Option<SecretBytes>, StoreError> {
        let items = self.open()?;
        if self.unreadable.load(Ordering::SeqCst) {
            return Err(StoreError::Locked);
        }
        Ok(items.get(key).cloned().map(SecretBytes::new))
    }
    fn save(&self, key: &str, value: &SecretBytes) -> Result<(), StoreError> {
        self.open()?.insert(key.into(), value.expose().to_vec());
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), StoreError> {
        self.open()?.remove(key);
        Ok(())
    }
}

/// Spoke with its two sample mailboxes. Every command goes to `work`.
struct App {
    engine: Option<Engine>,
    world: World,
    wallet: Arc<Wallet>,
    dir: tempfile::TempDir,
}

fn wait<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < PATIENCE, "no {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

impl App {
    fn new() -> Self {
        let wallet = Arc::new(Wallet::default());
        // The synthetic OpenAI expects this installation.
        let known = ("installation".into(), HOST_ID.as_bytes().to_vec());
        wallet.items.lock().unwrap().extend([known]);
        let mut app = Self {
            engine: None,
            world: World::new(),
            wallet,
            dir: tempfile::tempdir().unwrap(),
        };
        app.restart();
        app.engine()
            .execute(request(json!({"op":"sample"})))
            .unwrap();
        app
    }

    fn restart(&mut self) {
        self.engine = None;
        let engine = Engine::open(self.dir.path(), &KEY).unwrap();
        self.engine = Some(engine.with_synthetic_chatgpt(
            Some(Arc::clone(&self.wallet) as Arc<dyn SecretStore>),
            Arc::clone(&self.world.api) as Arc<dyn Transport>,
            Arc::clone(&self.world.clock) as Arc<dyn Clock>,
        ));
    }

    fn engine(&self) -> &Engine {
        self.engine.as_ref().unwrap()
    }

    fn send(&self, action: &str, fields: Value) -> Result<Value, Error> {
        let mut command = json!({"op":"chatgpt","accountId":"work","action":action});
        let extra = fields.as_object().cloned().unwrap_or_default();
        command.as_object_mut().unwrap().extend(extra);
        let result = self.engine().execute(request(command));
        if let Ok(reply) = &result {
            self.hides_secrets(reply);
        }
        result
    }

    fn call(&self, action: &str, fields: Value) -> Value {
        self.send(action, fields).unwrap()
    }

    fn status(&self) -> Value {
        self.call("status", json!({}))
    }

    /// No reply may carry a stored token. A sign-in page can hold an ID token as a hint, and is
    /// checked separately.
    fn hides_secrets(&self, reply: &Value) {
        let mut reply = reply.clone();
        if reply["signIn"].is_object() {
            reply["signIn"]["url"] = Value::Null;
        }
        let text = reply.to_string();
        for record in self.wallet.items.lock().unwrap().values() {
            let Ok(record) = serde_json::from_slice::<Value>(record) else {
                continue;
            };
            for name in ["access", "refresh", "id_token"] {
                if let Some(token) = record["session"][name].as_str() {
                    assert!(!text.contains(token), "{name} token in a reply");
                }
            }
        }
    }

    fn begin(&self) -> url::Url {
        let state = self.call("connect", json!({}));
        assert_eq!(state["signIn"]["phase"], "waiting", "{state}");
        self.world
            .api
            .approve(state["signIn"]["url"].as_str().unwrap())
    }

    fn finished(&self) -> Value {
        wait("finished sign-in", || {
            let state = self.status();
            (state["signIn"]["phase"] != "waiting").then_some(state)
        })
    }

    fn sign_in(&self) -> Value {
        visit(&self.begin());
        let state = self.finished();
        assert_eq!(state["status"], "ready", "{state}");
        state
    }

    /// Signed in, with `model-a` checked.
    fn ready() -> Self {
        let app = Self::new();
        app.sign_in();
        app.check_model();
        app
    }

    fn check_model(&self) {
        self.call("models", json!({}));
        let state = self.call("verify", json!({"model":"model-a","consent":true}));
        assert_eq!(state["error"], Value::Null, "{state}");
    }

    fn preview(&self) -> Value {
        let choice = json!({"thread":"venueBooking","goal":"accept","model":"model-a"});
        let mut state = self.call("preview", choice);
        assert_eq!(state["error"], Value::Null, "{state}");
        state["preview"].take()
    }

    fn approve(&self, preview: &Value) -> Value {
        self.call("approve", json!({"previewId":preview["id"]}))
    }

    /// Start a draft and return its ID.
    fn start(&self, reply: Reply) -> String {
        self.world.reply(reply);
        let state = self.approve(&self.preview());
        assert_eq!(state["error"], Value::Null, "{state}");
        state["draft"]["id"].as_str().unwrap().to_owned()
    }

    fn poll(&self, id: &str, cursor: &Value) -> Value {
        self.call("poll", json!({"id":id,"cursor":cursor}))
    }

    /// Model requests that reached the service.
    fn sent(&self) -> usize {
        self.world.api.requests("/v1/responses").len()
    }

    fn remove(&self) -> Result<Value, Error> {
        self.engine()
            .execute(request(json!({"op":"remove","accountId":"work"})))
    }
}

fn request(command: Value) -> Request {
    serde_json::from_value(command).unwrap()
}

/// Come back from the browser when Spoke may have stopped listening.
fn visit_late(url: &url::Url) {
    let port = url.port().unwrap();
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return;
    };
    let target = &url[url::Position::BeforePath..];
    let page = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    let _ = stream.write_all(page.as_bytes());
    let _ = stream.read_to_string(&mut String::new());
}

/// Wait until Spoke stops listening for the browser.
fn closed(callback: &url::Url) {
    let port = callback.port().unwrap();
    wait("closed callback", || {
        TcpStream::connect(("127.0.0.1", port))
            .is_err()
            .then_some(())
    });
}

#[test]
fn a_sample_goes_from_sign_in_to_editable_text() {
    let app = App::new();
    let state = app.status();
    assert_eq!(state["status"], "notConnected");
    assert_eq!(
        app.wallet.calls.load(Ordering::SeqCst),
        0,
        "nothing to read"
    );

    let state = app.sign_in();
    assert_eq!(state["signIn"]["showPlanWelcome"], true);
    assert_eq!(
        state["signIn"]["url"],
        Value::Null,
        "only `connect` returns it"
    );
    assert_eq!(state["identity"]["email"], "alex@sample.example");
    assert_eq!(state["models"], Value::Null, "listing is a separate step");

    let models = app.call("models", json!({}))["models"].take();
    assert_eq!(models[0]["name"], "Model A");
    assert_eq!(models[0]["verified"], false);
    assert_eq!(app.sent(), 0, "listing uses no plan requests");
    for consent in [json!({}), json!({"consent":null}), json!({"consent":false})] {
        let mut fields = json!({"model":"model-a"});
        fields
            .as_object_mut()
            .unwrap()
            .extend(consent.as_object().unwrap().clone());
        assert_eq!(app.send("verify", fields), Err(Error::Denied));
    }
    assert_eq!(app.sent(), 0);
    let state = app.call("verify", json!({"model":"model-a","consent":true}));
    assert_eq!(state["models"][0]["verified"], true);
    assert_eq!(state["models"][0]["servedModel"], "model-a-2026-12-01");
    assert_eq!(state["usage"]["requestsStarted"], 1);

    let preview = app.preview();
    assert_eq!(app.sent(), 1, "a preview sends nothing");
    assert_eq!(preview["thread"], "venueBooking");
    assert_eq!(preview["cost"]["billing"], "chatgptPlan");
    assert_eq!(preview["cost"]["requestsLeft"], 19);
    assert!(preview["input"].as_str().unwrap().contains("garden room"));

    app.world.reply(answer("Hi Mara, that works for us."));
    let state = app.approve(&preview);
    assert_eq!(state["preview"], Value::Null, "the approval is spent");
    let id = state["draft"]["id"].as_str().unwrap().to_owned();
    let draft = wait("finished draft", || {
        let draft = app.poll(&id, &json!(0));
        (draft["phase"] != "running").then_some(draft)
    });
    assert_eq!(draft["phase"], "completed", "{draft}");
    assert_eq!(draft["text"], "Hi Mara, that works for us.");
    assert_eq!(draft["delta"], "");
    assert_eq!(draft["tokens"], json!({"inputTokens":11,"outputTokens":3}));

    // What was sent is exactly what was shown.
    let sent = app
        .world
        .api
        .requests("/v1/responses")
        .pop()
        .unwrap()
        .json();
    assert_eq!(sent["instructions"], preview["instructions"]);
    assert_eq!(sent["input"][0]["content"], preview["input"]);

    let again = app.approve(&preview);
    assert_eq!(again["error"]["kind"], "approvalInvalid");
    assert_eq!(again["error"]["recovery"], "reviewAgain");
    assert_eq!(app.sent(), 2);
}

#[test]
fn a_gmail_mailbox_reaches_neither_the_plan_store_nor_the_network() {
    let mut app = App::new();
    app.engine = None;
    {
        let mut store = spoke_store::Store::open(app.dir.path(), &KEY).unwrap();
        let mut account = store.mailbox("work").unwrap().account.clone();
        account.id = "real".into();
        account.provider = spoke_model::Provider::Gmail;
        account.email = "someone@real.example".into();
        account.sample = false;
        store.register(account).unwrap();
    }
    app.restart();
    let actions = [
        json!({"action":"status"}),
        json!({"action":"unlock"}),
        json!({"action":"connect"}),
        json!({"action":"models"}),
        json!({"action":"verify","model":"model-a","consent":true}),
        json!({"action":"preview","thread":"venueBooking","goal":"accept","model":"model-a"}),
        json!({"action":"approve","previewId":"preview_1"}),
        json!({"action":"disconnect"}),
        json!({"action":"forget"}),
    ];
    for mut action in actions {
        action["accountId"] = "real".into();
        let state = app.call("status", action.clone());
        assert_eq!(state["status"], "unavailable", "{action}");
        assert_eq!(state["unavailable"]["reason"], "localOnly");
        assert_eq!(state["unavailable"]["pending"], json!([]));
    }
    assert_eq!(app.wallet.calls.load(Ordering::SeqCst), 0);
    assert!(app.world.api.server().seen.is_empty());
    // Removing it doesn't need the credential store either.
    app.wallet.lock(true);
    let remove = json!({"op":"remove","accountId":"real"});
    assert_eq!(app.engine().execute(request(remove)), Ok(Value::Null));
}

#[test]
fn a_platform_without_a_credential_store_is_unavailable() {
    let world = World::new();
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &KEY)
        .unwrap()
        .with_synthetic_chatgpt(
            None,
            Arc::clone(&world.api) as Arc<dyn Transport>,
            Arc::clone(&world.clock) as Arc<dyn Clock>,
        );
    engine.execute(request(json!({"op":"sample"}))).unwrap();
    let connect = json!({"op":"chatgpt","accountId":"work","action":"connect"});
    let state = engine.execute(request(connect)).unwrap();
    assert_eq!(state["unavailable"]["reason"], "unsupportedPlatform");
    assert!(world.api.server().seen.is_empty());
}

#[test]
fn a_sign_in_can_be_cancelled_or_replaced() {
    let app = App::new();
    let state = app.call("connect", json!({}));
    let id = state["signIn"]["id"].clone();
    let callback = app
        .world
        .api
        .approve(state["signIn"]["url"].as_str().unwrap());
    let state = app.call("cancel", json!({"id":id}));
    assert_eq!(state["signIn"]["phase"], "cancelled");
    visit_late(&callback);
    let state = app.call("cancel", json!({"id":id}));
    assert_eq!(state["signIn"], Value::Null, "a finished one is dismissed");
    assert_eq!(app.wallet.records(), [""; 0]);

    // Starting again stops the attempt that is still waiting.
    let old = app.begin();
    let new = app.begin();
    closed(&old);
    assert_eq!(app.status()["signIn"]["phase"], "waiting");
    visit(&new);
    let state = app.finished();
    assert_eq!(state["signIn"]["phase"], "completed", "{state}");
    assert_eq!(state["status"], "ready");
    assert_eq!(app.wallet.records().len(), 1);

    // The other mailbox has its own connection.
    let other = json!({"accountId":"personal"});
    assert_eq!(app.call("status", other)["status"], "notConnected");
}

#[test]
fn a_host_can_cancel_a_request_that_waits() {
    let app = App::ready();
    app.world.reply(Reply::stream(vec![
        Step::Bytes(sse(&created())),
        Step::Stall,
    ]));
    let cancel = Cancel::default();
    let verify = json!({"op":"chatgpt","accountId":"work","action":"verify","model":"model-b","consent":true});
    thread::scope(|scope| {
        let running = scope.spawn(|| app.engine().run(request(verify), Arc::clone(&cancel)));
        wait("second request", || (app.sent() == 2).then_some(()));
        // Two requests at once are refused, and the approval is kept.
        let preview = app.preview();
        assert_eq!(app.approve(&preview)["error"]["kind"], "busy");
        assert_eq!(app.status()["preview"]["id"], preview["id"]);
        cancel.store(true, Ordering::Release);
        assert_eq!(running.join().unwrap(), Err(Error::Cancelled));
    });
    assert_eq!(app.sent(), 2);
}

#[test]
fn a_locked_store_stops_before_the_browser_and_can_be_retried() {
    let mut app = App::new();
    app.wallet.lock(true);
    let state = app.call("connect", json!({}));
    assert_eq!(state["error"]["kind"], "credentialStoreLocked");
    assert_eq!(state["error"]["recovery"], "unlock");
    assert_eq!(state["signIn"]["phase"], "failed");
    assert!(
        app.world.api.server().seen.is_empty(),
        "no sign-in page was made"
    );
    app.wallet.lock(false);
    app.sign_in();

    app.wallet.lock(true);
    app.restart();
    let state = app.status();
    assert_eq!(state["status"], "locked");
    assert_eq!(state["error"]["recovery"], "unlock");
    let asked = app.wallet.calls.load(Ordering::SeqCst);
    assert_eq!(app.status()["status"], "locked");
    assert_eq!(
        app.wallet.calls.load(Ordering::SeqCst),
        asked,
        "polling asks once"
    );
    app.wallet.lock(false);
    assert_eq!(app.call("unlock", json!({}))["status"], "ready");
}

#[test]
fn the_mailbox_names_a_credential_before_it_is_stored() {
    let mut app = App::new();
    let callback = app.begin();
    app.wallet.lock(true);
    visit(&callback);
    let state = app.finished();
    assert_eq!(state["signIn"]["error"]["kind"], "credentialStoreLocked");
    assert_eq!(app.wallet.records(), [""; 0]);
    app.engine = None;
    {
        let store = spoke_store::Store::open(app.dir.path(), &KEY).unwrap();
        let saved: Value = store
            .mailbox("work")
            .unwrap()
            .get("chatgpt")
            .unwrap()
            .unwrap();
        assert!(saved["connection"].as_str().unwrap().starts_with("plan_"));
    }
    // After a crash at that point the name leads nowhere, and is dropped.
    app.wallet.lock(false);
    app.restart();
    assert_eq!(app.status()["status"], "notConnected");
    app.sign_in();
    assert_eq!(app.wallet.records().len(), 1);
}

#[test]
fn forgetting_drops_a_failed_registration_before_the_next_attempt() {
    for forget in [false, true] {
        let app = App::new();
        app.world
            .api
            .server()
            .token
            .push_back(Reply::json(400, json!({"error":"invalid_grant"})));
        visit(&app.begin());
        assert_eq!(app.finished()["signIn"]["phase"], "failed");
        assert!(app.wallet.records().is_empty());
        if forget {
            let reads = app.wallet.calls.load(Ordering::SeqCst);
            assert_eq!(app.call("forget", json!({}))["status"], "notConnected");
            assert_eq!(app.wallet.calls.load(Ordering::SeqCst), reads);
        }
        let state = app.call("connect", json!({}));
        let url = url::Url::parse(state["signIn"]["url"].as_str().unwrap()).unwrap();
        let fresh = url
            .query_pairs()
            .any(|(k, v)| k == "client_id" && v == "dynamic_agent_client");
        assert_eq!(fresh, forget);
        visit(&app.world.api.approve(url.as_str()));
        assert_eq!(app.finished()["status"], "ready");
    }
}

#[test]
fn signing_out_keeps_the_registration_and_forgetting_deletes_it() {
    let app = App::ready();
    let record = app.wallet.records();
    let state = app.call("disconnect", json!({}));
    assert_eq!(state["status"], "signedOut");
    assert_eq!(state["revocation"], "confirmed");
    assert_eq!(state["models"], Value::Null);
    assert_eq!(app.wallet.records(), record);
    let stored = app.wallet.items.lock().unwrap()[&record[0]].clone();
    assert_eq!(
        serde_json::from_slice::<Value>(&stored).unwrap()["session"],
        Value::Null
    );

    let state = app.sign_in();
    assert_eq!(state["revocation"], Value::Null);
    assert_eq!(app.wallet.records(), record, "the same registration");

    let state = app.call("forget", json!({}));
    assert_eq!(state["status"], "notConnected");
    assert_eq!(state["revocation"], "confirmed");
    assert_eq!(app.wallet.records(), [""; 0]);
    assert_eq!(app.world.api.server().revoked.len(), 2);
}

#[test]
fn signing_out_stops_what_still_runs() {
    let app = App::ready();
    let id = app.start(Reply::stream(vec![
        Step::Bytes(sse(&created())),
        Step::Stall,
    ]));
    let late = app.begin();
    let start = Instant::now();
    let state = app.call("disconnect", json!({}));
    assert_eq!(state["status"], "signedOut");
    assert_eq!(state["signIn"], Value::Null);
    assert_eq!(state["draft"], Value::Null);
    closed(&late);
    assert_eq!(
        app.send("poll", json!({"id":id})),
        Err(Error::Unavailable),
        "its text is gone"
    );
    // The stopped request no longer blocks another one.
    app.sign_in();
    app.call("models", json!({}));
    wait("free slot", || {
        let state = app.call("verify", json!({"model":"model-a","consent":true}));
        (state["error"]["kind"] != "busy").then(|| assert_eq!(state["error"], Value::Null))
    });
    assert!(start.elapsed() < PROMPT, "stopped, not timed out");
}

#[test]
fn a_host_can_cut_a_stalled_sign_out_short() {
    let app = App::ready();
    let stalled = Reply::stream(vec![Step::Stall]);
    app.world.api.server().revocation.push_back(stalled);
    let cancel = Cancel::default();
    let leave = json!({"op":"chatgpt","accountId":"work","action":"disconnect"});
    let state = thread::scope(|scope| {
        let leaving = scope.spawn(|| app.engine().run(request(leave), Arc::clone(&cancel)));
        wait("revocation", || {
            let asked = !app.world.api.requests("/oauth/revoke").is_empty();
            asked.then_some(())
        });
        cancel.store(true, Ordering::Release);
        leaving.join().unwrap().unwrap()
    });
    // Erased here even though OpenAI never answered.
    assert_eq!(state["status"], "signedOut");
    assert_eq!(state["revocation"], "unconfirmed");
    let record = app.wallet.records().remove(0);
    let stored = app.wallet.items.lock().unwrap()[&record].clone();
    assert_eq!(
        serde_json::from_slice::<Value>(&stored).unwrap()["session"],
        Value::Null
    );
}

#[test]
fn an_interrupted_deletion_finishes_after_a_restart() {
    let mut app = App::ready();
    app.wallet.lock(true);
    let state = app.call("forget", json!({}));
    assert_eq!(state["status"], "locked");
    assert_eq!(state["error"]["kind"], "credentialStoreLocked");
    // The mailbox has to stay as long as its credential does.
    assert_eq!(app.remove(), Err(Error::Unavailable));
    assert_eq!(app.wallet.records().len(), 1);

    app.wallet.lock(false);
    app.restart();
    let requests = app.world.api.server().seen.len();
    let state = app.status();
    assert_eq!(state["status"], "notConnected");
    assert_eq!(
        state["revocation"], "unconfirmed",
        "drawing the page stays offline"
    );
    assert_eq!(app.world.api.server().seen.len(), requests);
    assert_eq!(app.wallet.records(), [""; 0]);
}

#[test]
fn removing_a_mailbox_leaves_no_credential_behind() {
    let app = App::ready();
    // Signing in again is still waiting for the browser when the mailbox goes.
    let late = app.begin();
    assert_eq!(app.remove(), Ok(Value::Null));
    assert_eq!(app.wallet.records(), [""; 0]);
    assert_eq!(app.world.api.server().revoked.len(), 1);
    visit_late(&late);

    // The same account ID added again is a new mailbox.
    app.engine()
        .execute(request(json!({"op":"sample"})))
        .unwrap();
    let state = app.status();
    assert_eq!(state["status"], "notConnected");
    assert_eq!(state["signIn"], Value::Null);
    assert_eq!(app.wallet.records(), [""; 0]);
}

#[test]
fn removing_a_mailbox_while_its_sign_in_is_being_stored_leaves_nothing() {
    let app = App::new();
    let callback = app.begin();
    let (storing, go_on) = arm(&app.wallet.gate);
    visit(&callback);
    storing.recv_timeout(PATIENCE).unwrap();
    thread::scope(|scope| {
        let removal = scope.spawn(|| app.remove());
        thread::sleep(Duration::from_millis(50));
        go_on.send(()).unwrap();
        assert_eq!(removal.join().unwrap(), Ok(Value::Null));
    });
    assert_eq!(app.wallet.records(), [""; 0]);
    assert_eq!(app.world.api.server().revoked.len(), 1);
}

#[test]
fn a_poll_during_sign_out_waits_for_its_outcome() {
    let app = App::ready();
    let (erasing, go_on) = arm(&app.wallet.gate);
    thread::scope(|scope| {
        let leaving = scope.spawn(|| app.call("disconnect", json!({})));
        erasing.recv_timeout(PATIENCE).unwrap();
        let polled = scope.spawn(|| app.status());
        thread::sleep(Duration::from_millis(50));
        go_on.send(()).unwrap();
        for state in [
            leaving.join().unwrap(),
            polled.join().unwrap(),
            app.status(),
        ] {
            assert_eq!(state["status"], "signedOut");
            assert_eq!(state["revocation"], "confirmed");
        }
    });
}

#[test]
fn removal_is_refused_before_it_touches_the_connection() {
    let app = App::ready();
    let compose = json!({"op":"compose","mode":"new","accountId":"work"});
    let draft = app.engine().execute(request(compose)).unwrap();
    app.engine()
        .execute(request(json!({"op":"save","draft":draft})))
        .unwrap();
    assert_eq!(app.remove(), Err(Error::Store(spoke_store::Error::Unsent)));
    assert_eq!(app.status()["status"], "ready");
}

#[test]
fn limits_hold_without_spending_the_approval() {
    let mut app = App::ready();
    let preview = app.preview();
    app.call("setUsage", json!({"paused":true,"maxRequests":2}));
    let state = app.approve(&preview);
    assert_eq!(state["error"]["kind"], "usagePaused");
    assert_eq!(state["error"]["recovery"], "adjustControls");
    assert_eq!(state["preview"]["id"], preview["id"]);
    app.call("setUsage", json!({"paused":false,"maxRequests":2}));
    assert_eq!(app.approve(&preview)["error"], Value::Null);
    wait("finished draft", || {
        (app.status()["draft"]["phase"] == "completed").then_some(())
    });

    let preview = app.preview();
    assert_eq!(preview["cost"]["requestsLeft"], 0);
    assert_eq!(app.approve(&preview)["error"]["kind"], "localCapReached");
    assert_eq!(app.sent(), 2);
    for max in [0, 101] {
        let fields = json!({"paused":false,"maxRequests":max});
        assert_eq!(app.send("setUsage", fields), Err(Error::Invalid));
    }
    app.restart();
    assert_eq!(app.status()["usage"]["maxRequests"], 2);
}

#[test]
fn only_the_newest_preview_can_be_approved() {
    let app = App::ready();
    let old = app.preview();
    // More than `spoke_plan` would hold at once.
    let new = (0..20).map(|_| app.preview()).last().unwrap();
    let state = app.approve(&old);
    assert_eq!(state["error"]["kind"], "approvalInvalid");
    assert_eq!(state["preview"]["id"], new["id"]);
    app.world.reply(answer("Thank you."));
    assert_eq!(app.approve(&new)["error"], Value::Null);
}

#[test]
fn a_different_model_invalidates_the_picker_and_can_be_checked_again() {
    for served in ["model-b", "model-a-2026-12-02"] {
        let app = App::ready();
        let mut end = fixture::completed("Wrong model");
        end["response"]["model"] = json!(served);
        let id = app.start(Reply::events(&[
            created(),
            message_added(),
            delta("Wrong model"),
            end,
        ]));
        let draft = wait("model check", || {
            let draft = app.poll(&id, &json!(0));
            (draft["phase"] != "running").then_some(draft)
        });
        assert_eq!(draft["phase"], "failed");
        assert_eq!(draft["error"]["recovery"], "chooseModel");
        assert!(!draft.to_string().contains("Wrong model"));
        for page in [app.status(), app.call("models", json!({}))] {
            assert_eq!(page["models"][0]["verified"], false);
            assert!(page["models"][0]["servedModel"].is_null());
        }
        assert_eq!(app.sent(), 2, "no automatic retry");
        app.check_model();
        assert_eq!(app.status()["models"][0]["verified"], true);
        assert_eq!(app.preview()["model"], "model-a");
    }
}

#[test]
fn an_unfinished_draft_leaves_no_text() {
    let app = App::ready();
    let partial = |end| {
        let mut steps: Vec<_> = [created(), message_added(), delta("Hi Mara")]
            .iter()
            .map(|event| Step::Bytes(sse(event)))
            .collect();
        steps.push(end);
        Reply::stream(steps)
    };
    let id = app.start(partial(Step::Stall));
    let seen = wait("provisional text", || {
        let draft = app.poll(&id, &json!(0));
        (draft["delta"] != "").then_some(draft)
    });
    assert_eq!(seen["phase"], "running");
    assert_eq!(seen["delta"], "Hi Mara");
    assert_eq!(seen["text"], Value::Null, "not final yet");
    assert_eq!(app.poll(&id, &seen["cursor"])["delta"], "");
    assert_eq!(app.status()["draft"]["more"], true);
    let draft = app.call("cancel", json!({"id":id}))["draft"].take();
    assert_eq!(draft["phase"], "cancelled");
    assert!(!app.poll(&id, &json!(0)).to_string().contains("Hi Mara"));

    let id = wait("free slot", || {
        app.world.api.server().api.clear();
        app.world
            .reply(partial(Step::Fail(TransportError::Connect)));
        let state = app.approve(&app.preview());
        (state["error"].is_null()).then(|| state["draft"]["id"].as_str().unwrap().to_owned())
    });
    let draft = wait("failed draft", || {
        let draft = app.poll(&id, &json!(0));
        (draft["phase"] != "running").then_some(draft)
    });
    assert_eq!(draft["phase"], "failed");
    assert_eq!(draft["error"]["recovery"], "retry");
    assert!(!draft.to_string().contains("Hi Mara"));
}

#[test]
fn polls_are_bounded_and_belong_to_one_draft() {
    let app = App::ready();
    let long = "é".repeat(10_000);
    let id = app.start(Reply::stream(vec![
        Step::Bytes(sse(&created())),
        Step::Bytes(sse(&message_added())),
        Step::Bytes(sse(&delta(&long))),
        Step::Stall,
    ]));
    wait("provisional text", || {
        (app.status()["draft"]["more"] == true).then_some(())
    });
    let (mut text, mut cursor, mut polls) = (String::new(), json!(null), 0);
    loop {
        let draft = app.poll(&id, &cursor);
        let part = draft["delta"].as_str().unwrap();
        assert!(part.len() <= 8 * 1024);
        text.push_str(part);
        cursor = draft["cursor"].clone();
        polls += 1;
        if draft["more"] == false {
            break;
        }
    }
    assert_eq!((text == long, polls), (true, 3));
    // Inside a character, and past the end.
    for cursor in [1, 20_001] {
        let fields = json!({"id":id,"cursor":cursor});
        assert_eq!(app.send("poll", fields), Err(Error::Invalid));
    }
    assert_eq!(
        app.send("poll", json!({"id":"other"})),
        Err(Error::Unavailable)
    );
    let elsewhere = json!({"id":id,"accountId":"personal"});
    assert_eq!(app.send("poll", elsewhere), Err(Error::Unavailable));
}

#[test]
fn a_damaged_record_can_only_be_removed() {
    let mut app = App::new();
    app.sign_in();
    let record = app.wallet.records().remove(0);
    app.wallet
        .items
        .lock()
        .unwrap()
        .insert(record, b"{\"version\":1".to_vec());
    app.restart();
    let state = app.status();
    assert_eq!(state["status"], "unreadable");
    assert_eq!(state["error"]["recovery"], "forget");
    assert_eq!(app.call("connect", json!({}))["signIn"]["url"], Value::Null);
    let state = app.call("forget", json!({}));
    assert_eq!(state["status"], "notConnected");
    assert_eq!(state["revocation"], "unconfirmed");
    assert_eq!(app.wallet.records(), [""; 0]);
    app.sign_in();
}

#[test]
fn an_installation_id_is_never_replaced_because_it_cannot_be_read() {
    let app = App::new();
    app.wallet.items.lock().unwrap().clear();
    let host = || {
        let url = app.call("connect", json!({}))["signIn"]["url"].take();
        let url = url::Url::parse(url.as_str().unwrap()).unwrap();
        let (_, id) = url
            .query_pairs()
            .find(|(name, _)| name == "ext_agent_host_id")
            .unwrap();
        id.into_owned()
    };
    let first = host();
    assert!(first.starts_with("urn:uuid:") && first != HOST_ID);
    app.wallet.unreadable.store(true, Ordering::SeqCst);
    let state = app.call("connect", json!({}));
    assert_eq!(state["error"]["kind"], "credentialStoreLocked");
    app.wallet.unreadable.store(false, Ordering::SeqCst);
    assert_eq!(host(), first);
    assert_eq!(
        app.wallet.items.lock().unwrap()["installation"],
        first.as_bytes()
    );
}

#[test]
fn closing_spoke_ends_a_waiting_sign_in() {
    let mut app = App::new();
    let callback = app.begin();
    // Opening the same mailboxes again needs the old engine to be fully gone.
    app.restart();
    closed(&callback);
    assert_eq!(app.status()["signIn"], Value::Null);
    assert_eq!(app.wallet.records(), [""; 0]);
}
