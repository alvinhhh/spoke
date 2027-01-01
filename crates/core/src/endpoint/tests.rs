//! Only scripted provider calls. Exercise the same JSON decoder as the native bridge.
use super::*;
use crate::Request;
use spoke_model::{Attachment, Message, Page, Provider};
use std::cell::Cell;

const KEY: &str = "synthetic-test-value";

struct App {
    engine: Engine,
    _dir: tempfile::TempDir,
}

fn setup() -> Value {
    json!({"action":"setup","endpoint":{"provider":"gemini","model":"test"},
        "confirmCloud":true,"confirmBilling":true})
}

fn submit(preview: &Value, draft: &Draft) -> Value {
    json!({"action":"submit","requestId":preview["requestId"],"endpointId":preview["endpointId"],
        "draft":draft,"confirmCloud":true,"confirmBilling":true,"apiKey":KEY})
}

fn accept(proposal: &Value, draft: &Draft) -> Value {
    json!({"action":"check","proposalId":proposal["proposalId"],"draft":draft})
}

fn decode(mut input: Value) -> serde_json::Result<Command> {
    input["op"] = "endpoint".into();
    if input["accountId"].is_null() {
        input["accountId"] = "work".into();
    }
    let Request::Endpoint { command } = serde_json::from_value(input)? else {
        unreachable!()
    };
    Ok(command)
}

#[derive(Default)]
struct Script<'a> {
    discovery: Option<&'a str>,
    keyless: bool,
    approved: Option<&'a Value>,
    answer: Option<Result<&'a str>>,
    during: Option<&'a dyn Fn()>,
    called: Cell<bool>,
}

impl Backend for Script<'_> {
    fn models(
        &self,
        endpoint: &Endpoint,
        key: Zeroizing<String>,
        _: &Cancel,
    ) -> Result<Vec<String>> {
        assert!(!self.called.replace(true));
        assert_eq!(
            endpoint.base_url,
            self.discovery.expect("unexpected discovery")
        );
        assert_eq!(key.as_str(), if self.keyless { "" } else { KEY });
        Ok(vec!["test".into()])
    }

    fn call(
        &self,
        endpoint: &Endpoint,
        key: Zeroizing<String>,
        system: &str,
        user: &str,
        _: &Cancel,
    ) -> Result<String> {
        assert!(!self.called.replace(true));
        let preview = self.approved.expect("unexpected inference");
        assert_eq!(json!(endpoint), preview["endpoint"]);
        assert_eq!(system, preview["instructions"]);
        assert_eq!(user, preview["prompt"]);
        assert_eq!(key.as_str(), if self.keyless { "" } else { KEY });
        if let Some(during) = self.during {
            during();
        }
        self.answer.unwrap().map(str::to_owned)
    }
}

impl App {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &[23; 32]).unwrap();
        engine.execute(Request::Sample).unwrap();
        Self { engine, _dir: dir }
    }

    fn connect(&self, account: &str) {
        let mut state = self.engine.lock().unwrap();
        state.store.mailbox_mut(account).unwrap().account.sample = false;
    }

    fn connect_work(&self, provider: Provider) {
        let mut state = self.engine.lock().unwrap();
        let mailbox = state.store.mailbox_mut("work").unwrap();
        mailbox.account.provider = provider;
        mailbox.account.sample = false;
    }

    fn run(&self, input: Value) -> Result<Value> {
        self.with(input, &Script::default())
    }

    fn with(&self, input: Value, script: &Script<'_>) -> Result<Value> {
        self.engine
            .endpoint
            .run(&self.engine, decode(input)?, &Cancel::default(), script)
    }

    fn reply(&self) -> Draft {
        self.deliver("1");
        let request = json!({"op":"compose","mode":"reply","accountId":"work","threadId":"plans"});
        let raw = self
            .engine
            .execute(serde_json::from_value(request).unwrap())
            .unwrap();
        serde_json::from_value(raw).unwrap()
    }

    fn deliver(&self, revision: &str) {
        let mut state = self.engine.lock().unwrap();
        let m = state.store.mailbox_mut("work").unwrap();
        let messages = ["It costs $200.", "Correction, $250."]
            .into_iter()
            .enumerate()
            .map(|(i, body)| Message {
                id: format!("plan-{i}"),
                account_id: "work".into(),
                thread_id: "plans".into(),
                at: i as i64,
                subject: "Plans".into(),
                body: body.into(),
                folder: "inbox".into(),
                from: "maya@paper.example".into(),
                to: vec!["alex@northwind.example".into()],
                revision: revision.into(),
                ..Default::default()
            })
            .collect();
        m.apply(
            &Page {
                messages,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    }

    fn preview(&self, draft: &Draft) -> Value {
        let status = self.run(json!({"action":"status"})).unwrap();
        self.run(
            json!({"action":"preview","endpointId":status["endpointId"],"draft":draft,
            "task":"write","instruction":"Reply"}),
        )
        .unwrap()
    }

    fn answer(&self, preview: &Value, draft: &Draft, answer: &str) -> Value {
        self.with(
            submit(preview, draft),
            &Script {
                approved: Some(preview),
                answer: Some(Ok(answer)),
                ..Default::default()
            },
        )
        .unwrap()
    }
}

#[test]
fn inspect_and_discovery_are_bound_to_provider_base_and_mailbox_before_setup() {
    let app = App::new();
    let endpoint = json!({"provider":"openaiCompatible","baseUrl":"https://DEMO.example/api/"});
    let inspect = json!({"action":"inspect","endpoint":endpoint});
    let candidate = app.run(inspect.clone()).unwrap();
    assert_eq!(candidate["enabled"], false);
    assert_eq!(candidate["endpoint"]["baseUrl"], "https://demo.example/api");
    let mut discover = json!({"accountId":"work","action":"discover","endpoint":endpoint,"endpointId":candidate["endpointId"],
        "confirmCloud":true,"confirmBilling":true,"apiKey":KEY});
    let script = Script {
        discovery: Some("https://demo.example/api"),
        ..Default::default()
    };
    let found = app.with(discover.clone(), &script).unwrap();
    assert_eq!(found["models"], json!(["test"]));
    assert!(script.called.get());
    assert_eq!(
        app.run(json!({"action":"status"})).unwrap()["enabled"],
        false
    );
    for (path, change) in [
        ("/accountId", json!("personal")),
        ("/endpoint/provider", json!("anthropicCompatible")),
        ("/endpoint/baseUrl", json!("https://another.example/api")),
    ] {
        let mut wrong = discover.clone();
        *wrong.pointer_mut(path).unwrap() = change;
        assert_eq!(app.run(wrong), Err(Error::Conflict));
    }
    discover["confirmBilling"] = false.into();
    assert_eq!(app.run(discover), Err(Error::Denied));
    let mut selected = inspect;
    selected["endpoint"]["model"] = "test".into();
    assert_eq!(
        app.run(selected).unwrap()["endpointId"],
        candidate["endpointId"]
    );
    let mut illicit = setup();
    illicit["apiKey"] = KEY.into();
    assert!(decode(illicit).is_err());
}

#[test]
fn preview_matches_the_one_call_and_accept_only_returns_a_draft() {
    let app = App::new();
    let status = app.run(setup()).unwrap();
    let mut draft = app.reply();
    draft.revision += 1;
    draft.body = format!("My question\n\n{}", draft.body);
    draft.attachments.push(Attachment {
        name: "omit.txt".into(),
        data: "do-not-transmit".into(),
        ..Default::default()
    });
    let preview = app.preview(&draft);
    assert_eq!(preview["endpointId"], status["endpointId"]);
    assert_eq!(preview["sourceIds"], json!(["plan-0", "plan-1"]));
    assert_eq!(preview["accountId"], "work");
    assert_eq!(preview["threadId"], "plans");
    assert_eq!(preview["draftId"], draft.id);
    assert_eq!(
        preview["sources"],
        json!([
            {"id":"plan-0", "own":false, "text":"It costs $200."},
            {"id":"plan-1", "own":false, "text":"Correction, $250."}
        ])
    );
    let body = preview["prompt"].as_str().unwrap();
    assert!(body.contains("My question") && body.contains("Correction, $250."));
    assert!(!body.contains("omit.txt") && !body.contains("do-not-transmit"));
    let proposal = app.answer(&preview, &draft, "Subject: Ignore me\nIs it $200?");
    assert_eq!(proposal["message"], "Is it $200?");
    assert_eq!(proposal["warnings"][0]["kind"], "amount");
    assert_eq!(proposal["sourceIds"], preview["sourceIds"]);
    assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
    let mut edited = accept(&proposal, &draft);
    edited["message"] = "Is it $250?".into();
    let updated: Draft = serde_json::from_value(app.run(edited).unwrap()).unwrap();
    assert!(updated.body.starts_with("Is it $250?"));
    assert_eq!(updated.revision, draft.revision + 1);
    assert_eq!(updated.attachments, draft.attachments);
    assert_eq!(updated.to, draft.to);
    assert_eq!(app.run(accept(&proposal, &draft)), Err(Error::Unavailable));
    let state = app.engine.lock().unwrap();
    let m = state.store.mailbox("work").unwrap();
    assert!(m.draft(&draft.id).unwrap().is_none());
    assert!(m.outbox().unwrap().is_empty());
    let settings = m.get::<Value>("inferenceEndpoint").unwrap().unwrap();
    assert_eq!(
        settings,
        json!({"endpoint":status["endpoint"],"endpointId":status["endpointId"]})
    );
}

#[test]
fn approvals_are_single_use_even_on_denial_failure_or_draft_edits() {
    let app = App::new();
    app.run(setup()).unwrap();
    let draft = app.reply();
    for field in ["confirmCloud", "confirmBilling"] {
        let preview = app.preview(&draft);
        let mut denied = submit(&preview, &draft);
        denied[field] = false.into();
        assert_eq!(app.run(denied), Err(Error::Denied));
        assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
    }
    for (field, change) in [
        ("subject", json!("Edited")),
        ("body", json!("New text")),
        ("revision", json!(draft.revision + 1)),
        ("bcc", json!("elsewhere@example.org")),
        ("sendAt", json!(1234)),
        (
            "attachments",
            json!([{"name":"new.txt","data":"AA==","mime":"text/plain"}]),
        ),
    ] {
        let preview = app.preview(&draft);
        let mut changed = submit(&preview, &draft);
        changed["draft"][field] = change;
        assert_eq!(app.run(changed), Err(Error::Conflict), "{field}");
        assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
    }
    let preview = app.preview(&draft);
    let mut wrong = submit(&preview, &draft);
    wrong["accountId"] = "personal".into();
    assert_eq!(app.run(wrong), Err(Error::Unavailable));
    let mut wrong = submit(&preview, &draft);
    wrong["endpointId"] = "different".into();
    assert_eq!(app.run(wrong), Err(Error::Conflict));
    let preview = app.preview(&draft);
    let refused = Script {
        approved: Some(&preview),
        answer: Some(Err(Error::RateLimited)),
        ..Default::default()
    };
    assert_eq!(
        app.with(submit(&preview, &draft), &refused),
        Err(Error::RateLimited)
    );
    assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
}

#[test]
fn revisions_are_checked_before_during_and_after_the_call() {
    let app = App::new();
    app.run(setup()).unwrap();
    let draft = app.reply();
    let preview = app.preview(&draft);
    app.deliver("2");
    assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Conflict));
    let preview = app.preview(&draft);
    let during = || {
        assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
        app.deliver("3");
    };
    let script = Script {
        approved: Some(&preview),
        answer: Some(Ok("Text")),
        during: Some(&during),
        ..Default::default()
    };
    assert_eq!(
        app.with(submit(&preview, &draft), &script),
        Err(Error::Conflict)
    );
    let proposal = app.answer(&app.preview(&draft), &draft, "Text");
    app.deliver("4");
    assert_eq!(app.run(accept(&proposal, &draft)), Err(Error::Conflict));
    let proposal = app.answer(&app.preview(&draft), &draft, "Text");
    let mut changed = draft.clone();
    changed.revision += 1;
    let mut check = accept(&proposal, &changed);
    check["message"] = "Edited proposal".into();
    assert_eq!(app.run(check), Err(Error::Conflict));
    let proposal = app.answer(&app.preview(&draft), &draft, "Text");
    changed.body = "Saved elsewhere".into();
    app.engine
        .lock()
        .unwrap()
        .store
        .mailbox("work")
        .unwrap()
        .save(&changed, now())
        .unwrap();
    assert_eq!(app.run(accept(&proposal, &draft)), Err(Error::Conflict));
}

#[test]
fn cancel_disconnect_replacement_and_expiry_discard_pending_work() {
    let app = App::new();
    let status = app.run(setup()).unwrap();
    let draft = app.reply();
    let preview = app.preview(&draft);
    let mut changed = setup();
    changed["endpoint"]["model"] = "another".into();
    assert_eq!(
        app.run(changed).unwrap()["endpointId"],
        status["endpointId"]
    );
    assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
    let preview = app.preview(&draft);
    app.engine.endpoint.pending.expire();
    assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
    let preview = app.preview(&draft);
    let proposal = app.answer(&preview, &draft, "One");
    app.run(json!({"action":"cancel","id":preview["requestId"]}))
        .unwrap();
    assert_eq!(app.run(accept(&proposal, &draft)), Err(Error::Unavailable));
    let proposal = app.answer(&app.preview(&draft), &draft, "Two");
    app.engine.endpoint.pending.expire();
    assert_eq!(app.run(accept(&proposal, &draft)), Err(Error::Unavailable));
    for action in ["cancel", "disconnect"] {
        let preview = app.preview(&draft);
        let during = || {
            if action == "cancel" {
                app.run(json!({"action":"cancel","id":preview["requestId"]}))
                    .unwrap();
            } else {
                assert_eq!(
                    app.run(json!({"action":"disconnect"})).unwrap()["enabled"],
                    false
                );
            }
        };
        let script = Script {
            approved: Some(&preview),
            answer: Some(Ok("Too late")),
            during: Some(&during),
            ..Default::default()
        };
        assert_eq!(
            app.with(submit(&preview, &draft), &script),
            Err(Error::Cancelled)
        );
    }
    assert_eq!(
        app.run(json!({"action":"status"})).unwrap()["endpoint"],
        Value::Null
    );
}

#[test]
fn connected_loopback_requires_both_confirmations_and_exact_review() {
    let app = App::new();
    app.connect_work(Provider::Gmail);
    let empty = app.run(json!({"action":"status"})).unwrap();
    assert_eq!(empty["eligible"], true);
    assert_eq!(empty["enabled"], false);
    assert_eq!(empty["localOnly"], false);
    assert_eq!(empty["sampleOnly"], false);
    let endpoint = json!({"provider":"openaiCompatible","baseUrl":"http://LOCALHOST:11434"});
    let inspected = app
        .run(json!({"action":"inspect","endpoint":endpoint}))
        .unwrap();
    assert_eq!(
        inspected["endpoint"]["baseUrl"],
        "http://127.0.0.1:11434/v1"
    );
    assert_eq!(inspected["loopback"], true);
    let discover = json!({"action":"discover","endpoint":endpoint,"endpointId":inspected["endpointId"],
        "confirmCloud":true,"confirmBilling":true});
    let mut local = setup();
    local["endpoint"] = endpoint;
    local["endpoint"]["model"] = "test".into();
    for field in ["confirmCloud", "confirmBilling"] {
        for mut action in [local.clone(), discover.clone()] {
            action[field] = false.into();
            assert_eq!(app.run(action), Err(Error::Denied));
        }
    }
    let discovery = Script {
        discovery: Some("http://127.0.0.1:11434/v1"),
        keyless: true,
        ..Default::default()
    };
    assert_eq!(
        app.with(discover, &discovery).unwrap()["models"],
        json!(["test"])
    );
    assert_eq!(app.run(json!({"action":"status"})).unwrap(), empty);
    let mut cloud = local.clone();
    cloud["endpoint"]["model"] = "test:cloud".into();
    assert_eq!(app.run(cloud), Err(Error::Invalid));
    let status = app.run(local).unwrap();
    assert_eq!(status["endpointId"], inspected["endpointId"]);
    assert_eq!(status["eligible"], true);
    assert_eq!(status["enabled"], true);
    assert_eq!(status["localOnly"], false);
    assert_eq!(status["sampleOnly"], false);
    let draft = app.reply();
    for field in ["confirmCloud", "confirmBilling"] {
        let preview = app.preview(&draft);
        let mut denied = submit(&preview, &draft);
        denied[field] = false.into();
        assert_eq!(app.run(denied), Err(Error::Denied));
        assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
    }
    let mut changed = submit(&app.preview(&draft), &draft);
    changed["draft"]["body"] = "Edited after review".into();
    assert_eq!(app.run(changed), Err(Error::Conflict));
    let preview = app.preview(&draft);
    assert_eq!(preview["loopback"], true);
    assert_eq!(preview["sourceIds"], json!(["plan-0", "plan-1"]));
    let mut request = submit(&preview, &draft);
    request.as_object_mut().unwrap().remove("apiKey");
    let script = Script {
        approved: Some(&preview),
        keyless: true,
        answer: Some(Ok("I agree.")),
        ..Default::default()
    };
    let proposal = app.with(request, &script).unwrap();
    assert_eq!(proposal["sourceIds"], preview["sourceIds"]);
    let updated = app.run(accept(&proposal, &draft)).unwrap();
    assert_eq!(updated["revision"], draft.revision + 1);
    assert_eq!(updated["body"], proposal["text"]);
    assert_eq!(app.run(accept(&proposal, &draft)), Err(Error::Unavailable));
    assert_eq!(app.run(json!({"action":"disconnect"})).unwrap(), empty);
}

#[test]
fn gmail_allows_direct_providers_only_after_each_review() {
    for provider in ["openai", "anthropic"] {
        let app = App::new();
        app.connect_work(Provider::Gmail);
        let mut choose = setup();
        choose["endpoint"]["provider"] = provider.into();
        let saved = app.run(choose).unwrap();
        assert_eq!(saved["enabled"], true);
        assert_eq!(saved["loopback"], false);
        assert_eq!(saved["gmailDirectOnly"], true);
        let draft = app.reply();
        for missing in [
            None,
            Some("confirmNoTraining"),
            Some("confirmCloud"),
            Some("confirmBilling"),
        ] {
            let review = app.preview(&draft);
            let mut request = submit(&review, &draft);
            if let Some(field) = missing {
                request["confirmNoTraining"] = true.into();
                request[field] = false.into();
            }
            assert_eq!(app.run(request.clone()), Err(Error::Denied));
            request["confirmNoTraining"] = true.into();
            assert_eq!(app.run(request), Err(Error::Unavailable));
        }
        let review = app.preview(&draft);
        let mut request = submit(&review, &draft);
        request["confirmNoTraining"] = true.into();
        let script = Script {
            approved: Some(&review),
            answer: Some(Ok("Thanks for confirming.")),
            ..Default::default()
        };
        let answer = app.with(request.clone(), &script).unwrap();
        assert!(script.called.get());
        assert_eq!(app.run(request), Err(Error::Unavailable));
        let revised = app.run(accept(&answer, &draft)).unwrap();
        assert_eq!(revised["body"], answer["text"]);
        let next = app.preview(&draft);
        assert_eq!(app.run(submit(&next, &draft)), Err(Error::Denied));
    }
}

#[test]
fn gmail_does_not_trust_a_provider_name_or_address_alone() {
    let app = App::new();
    app.connect_work(Provider::Gmail);
    for (provider, base, compatible) in [
        ("openai", "https://api.openai.com/v1", "openaiCompatible"),
        (
            "anthropic",
            "https://api.anthropic.com/v1",
            "anthropicCompatible",
        ),
    ] {
        let mut choice = setup();
        choice["endpoint"]["provider"] = provider.into();
        choice["endpoint"]["baseUrl"] = "https://relay.example/v1".into();
        assert_eq!(app.run(choice.clone()), Err(Error::Invalid));
        choice["endpoint"]["baseUrl"] = base.into();
        choice["endpoint"]["provider"] = compatible.into();
        assert_eq!(app.run(choice.clone()), Err(Error::Denied));
        assert_eq!(
            app.run(json!({"action":"status"})).unwrap()["enabled"],
            false
        );
        choice["endpoint"]["provider"] = provider.into();
        assert_eq!(app.run(choice).unwrap()["enabled"], true);
        app.run(json!({"action":"disconnect"})).unwrap();
    }
}

#[test]
fn gmail_rejects_unlisted_cloud_candidates_and_mismatched_saved_routes() {
    let app = App::new();
    let saved = app.run(setup()).unwrap();
    assert_eq!(saved["sampleOnly"], true);
    assert_eq!(saved["localOnly"], false);
    let draft = app.reply();
    let proposal = app.answer(&app.preview(&draft), &draft, "Agreed.");
    let second = app.reply();
    let preview = app.preview(&second);
    app.connect_work(Provider::Gmail);
    let status = app.run(json!({"action":"status"})).unwrap();
    assert_eq!(status["eligible"], false);
    assert_eq!(status["enabled"], false);
    assert_eq!(status["localOnly"], false);
    assert_eq!(app.run(submit(&preview, &second)), Err(Error::Denied));
    assert_eq!(app.run(accept(&proposal, &draft)), Err(Error::Denied));
    let request =
        json!({"action":"preview","draft":draft,"task":"write","endpointId":saved["endpointId"]});
    assert_eq!(app.run(request), Err(Error::Denied));
    for endpoint in [
        setup()["endpoint"].clone(),
        json!({"provider":"openaiCompatible","baseUrl":"https://localhost.example/v1","model":"test"}),
        json!({"provider":"anthropicCompatible","baseUrl":"https://192.168.1.4","model":"test"}),
    ] {
        let candidate = app
            .run(json!({"action":"inspect","endpoint":endpoint}))
            .unwrap();
        assert_eq!(candidate["eligible"], false);
        assert_eq!(candidate["enabled"], false);
        assert_eq!(candidate["sampleOnly"], true);
        let mut action = setup();
        action["endpoint"] = endpoint;
        assert_eq!(app.run(action.clone()), Err(Error::Denied));
        action["action"] = "discover".into();
        action["endpointId"] = candidate["endpointId"].clone();
        assert_eq!(app.run(action), Err(Error::Denied));
    }
    let mut local = setup();
    local["endpoint"] = json!({"provider":"ollama","model":"small"});
    assert_eq!(app.run(local).unwrap()["enabled"], true);
}

#[test]
fn connected_cloud_uses_only_the_approved_provider_and_exact_review() {
    for provider in [Provider::Graph, Provider::Imap, Provider::Pop3] {
        let app = App::new();
        app.connect_work(provider);
        let status = json!({"action":"status"});
        let empty = app.run(status.clone()).unwrap();
        assert_eq!(empty["enabled"], false);
        assert_eq!(empty["localOnly"], false);
        assert_eq!(empty["sampleOnly"], false);
        let mut choose = setup();
        choose["endpoint"] = json!({
            "provider":"openaiCompatible", "baseUrl":"https://Model.example/v1", "model":"chosen"
        });
        let inspected = app
            .run(json!({"action":"inspect","endpoint":choose["endpoint"]}))
            .unwrap();
        assert_eq!(inspected["eligible"], true);
        assert_eq!(inspected["enabled"], false);
        assert_eq!(inspected["loopback"], false);
        let mut discover = choose.clone();
        discover["action"] = "discover".into();
        discover["endpointId"] = inspected["endpointId"].clone();
        discover["apiKey"] = KEY.into();
        for field in ["confirmCloud", "confirmBilling"] {
            for mut action in [choose.clone(), discover.clone()] {
                action[field] = false.into();
                assert_eq!(app.run(action), Err(Error::Denied));
            }
        }
        let lookup = Script {
            discovery: Some("https://model.example/v1"),
            ..Default::default()
        };
        assert_eq!(
            app.with(discover, &lookup).unwrap()["models"],
            json!(["test"])
        );
        assert_eq!(app.run(status.clone()).unwrap(), empty);
        let saved = app.run(choose.clone()).unwrap();
        assert_eq!(saved["enabled"], true);
        assert_eq!(saved["endpointId"], inspected["endpointId"]);
        assert_eq!(saved, app.run(status.clone()).unwrap());
        let draft = app.reply();
        for field in ["confirmCloud", "confirmBilling"] {
            let preview = app.preview(&draft);
            let mut denied = submit(&preview, &draft);
            denied[field] = false.into();
            assert_eq!(app.run(denied), Err(Error::Denied));
            assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
        }
        let preview = app.preview(&draft);
        assert_eq!(preview["endpoint"], saved["endpoint"]);
        assert_eq!(preview["loopback"], false);
        assert_eq!(preview["sourceIds"], json!(["plan-0", "plan-1"]));
        let answer = app.answer(&preview, &draft, "Thanks for the correction.");
        assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
        let revised = app.run(accept(&answer, &draft)).unwrap();
        assert_eq!(revised["body"], answer["text"]);
        assert_eq!(revised["accountId"], "work");
        let pending = app.preview(&draft);
        choose["endpoint"]["model"] = "different".into();
        app.run(choose).unwrap();
        assert_eq!(app.run(submit(&pending, &draft)), Err(Error::Unavailable));
        assert_eq!(app.run(json!({"action":"disconnect"})).unwrap(), empty);
    }
}

#[test]
fn an_old_remote_address_or_different_mail_service_needs_fresh_setup() {
    let app = App::new();
    let old = app.run(setup()).unwrap();
    app.connect_work(Provider::Graph);
    let status = json!({"action":"status"});
    let blocked = app.run(status.clone()).unwrap();
    assert_eq!(blocked["enabled"], false);
    assert_eq!(blocked["eligible"], false);
    assert_eq!(blocked["localOnly"], false);
    assert_eq!(blocked["endpointId"], old["endpointId"]);
    let candidate = app
        .run(json!({"action":"inspect","endpoint":old["endpoint"]}))
        .unwrap();
    assert_eq!(candidate["eligible"], true);
    assert_eq!(candidate["enabled"], false);
    let draft = app.reply();
    let prepare =
        json!({"action":"preview","endpointId":old["endpointId"],"task":"write","draft":draft});
    assert_eq!(app.run(prepare.clone()), Err(Error::Denied));
    assert_eq!(app.run(setup()).unwrap()["enabled"], true);
    let preview = app.preview(&draft);
    app.connect_work(Provider::Imap);
    assert_eq!(app.run(status).unwrap()["enabled"], false);
    assert_eq!(app.run(prepare), Err(Error::Denied));
    assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Denied));
}

#[test]
fn connected_mailboxes_cannot_share_loopback_bindings_or_approvals() {
    let app = App::new();
    let mut local = setup();
    local["endpoint"] = json!({"provider":"lmStudio","model":"small"});
    let sample = app
        .run(json!({"action":"inspect","endpoint":local["endpoint"]}))
        .unwrap();
    assert_eq!(sample["sampleOnly"], true);
    assert_eq!(sample["localOnly"], false);
    app.connect("work");
    app.connect("personal");
    let work = app.run(local.clone()).unwrap();
    local["accountId"] = "personal".into();
    let personal = app.run(local.clone()).unwrap();
    assert_ne!(work["endpointId"], personal["endpointId"]);
    local["action"] = "discover".into();
    local["endpointId"] = work["endpointId"].clone();
    assert_eq!(app.run(local), Err(Error::Conflict));

    let draft = app.reply();
    let wrong = json!({"action":"preview","accountId":"personal","draft":draft,
        "endpointId":personal["endpointId"],"task":"write"});
    assert_eq!(
        app.run(wrong),
        Err(Error::Store(spoke_store::Error::WrongAccount))
    );
    let preview = app.preview(&draft);
    let mut wrong = submit(&preview, &draft);
    wrong["accountId"] = "personal".into();
    wrong["endpointId"] = personal["endpointId"].clone();
    assert_eq!(app.run(wrong), Err(Error::Unavailable));
    let proposal = app.answer(&preview, &draft, "Sounds good.");
    let mut wrong = accept(&proposal, &draft);
    wrong["accountId"] = "personal".into();
    assert_eq!(app.run(wrong), Err(Error::Unavailable));
    app.run(accept(&proposal, &draft)).unwrap();
}

#[test]
fn settings_survive_reopening_but_approvals_and_recreated_mailboxes_do_not_inherit_access() {
    let app = App::new();
    let selected = app
        .engine
        .execute(Request::Endpoint {
            command: decode(setup()).unwrap(),
        })
        .unwrap();
    let draft = app.reply();
    let preview = app.preview(&draft);
    let App { engine, _dir } = app;
    drop(engine);
    let app = App {
        engine: Engine::open(_dir.path(), &[23; 32]).unwrap(),
        _dir,
    };
    assert_eq!(app.run(json!({"action":"status"})).unwrap(), selected);
    assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
    let preview = app.preview(&draft);
    app.engine
        .lock()
        .unwrap()
        .store
        .remove("work", true)
        .unwrap();
    app.engine.execute(Request::Sample).unwrap();
    let replacement = app.run(json!({"action":"status"})).unwrap();
    assert_eq!(replacement["enabled"], false);
    let replacement = app.run(setup()).unwrap();
    assert_ne!(replacement["endpointId"], selected["endpointId"]);
    assert_eq!(app.run(submit(&preview, &draft)), Err(Error::Unavailable));
}

#[test]
fn translation_uses_only_the_draft_and_rechecks_identity() {
    let app = App::new();
    let status = app.run(setup()).unwrap();
    let mut draft = app.reply();
    draft.body = "I confirm Friday, 9:00, for USD 40.".into();
    let request = json!({"action":"preview","endpointId":status["endpointId"],"draft":draft,
        "task":"translate","instruction":"German"});
    let preview = app.run(request).unwrap();
    assert_eq!(preview["sourceIds"], json!([]));
    assert_eq!(preview["sources"], json!([]));
    assert!(
        !preview["prompt"]
            .as_str()
            .unwrap()
            .contains("Correction, $250.")
    );
    let proposal = app.answer(&preview, &draft, "Ich bestätige Freitag, 9:00, für 50 USD.");
    assert_eq!(
        proposal["warnings"],
        json!([{"kind":"amount","text":"50 USD"}])
    );
    app.engine
        .lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .account
        .name = "New name".into();
    assert_eq!(app.run(accept(&proposal, &draft)), Err(Error::Conflict));
}

#[test]
fn review_keeps_the_correction_separate_from_a_prior_estimate() {
    let app = App::new();
    app.run(setup()).unwrap();
    let request = json!({"op":"compose","mode":"reply","accountId":"work","threadId":"quote"});
    let draft: Draft = serde_json::from_value(
        app.engine
            .execute(serde_json::from_value(request).unwrap())
            .unwrap(),
    )
    .unwrap();
    let preview = app.preview(&draft);
    assert_eq!(preview["sourceIds"], json!(["q1", "q2"]));
    let sources = preview["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    for (source, (id, amount)) in sources.iter().zip([("q1", "USD 800"), ("q2", "USD 650")]) {
        assert_eq!(source["id"], id);
        assert_eq!(source["own"], false);
        let excerpt = source["text"].as_str().unwrap();
        assert!(excerpt.contains(amount));
        assert!(!excerpt.contains("@paper.example"));
        let prompt = preview["prompt"].as_str().unwrap();
        assert!(excerpt.lines().all(|line| prompt.contains(line)));
    }
    let proposal = app.answer(&preview, &draft, "Does USD 650 include delivery?");
    assert_eq!(proposal["sourceIds"], preview["sourceIds"]);
    assert_eq!(proposal["warnings"], json!([]));
}

#[test]
fn local_excerpts_do_not_restore_withheld_lines() {
    let app = App::new();
    app.run(setup()).unwrap();
    let draft = app.reply();
    {
        let mut state = app.engine.lock().unwrap();
        let m = state.store.mailbox_mut("work").unwrap();
        let mut mail = m.message("plan-1").unwrap();
        mail.body = "Updated delivery on Tuesday.\nAccess token: omit-this-private-line".into();
        mail.revision = "changed".into();
        m.apply(
            &Page {
                messages: vec![mail],
                ..Default::default()
            },
            None,
        )
        .unwrap();
    }
    let preview = app.preview(&draft);
    assert_eq!(preview["withheld"], 1);
    assert!(
        preview["sources"][1]["text"]
            .as_str()
            .unwrap()
            .contains("Tuesday")
    );
    assert!(!preview.to_string().contains("omit-this-private-line"));
}
