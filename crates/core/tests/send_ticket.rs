//! Undo belongs to a single queue operation.
use serde_json::{Value, json};
use spoke_core::{Engine, Error, model::Draft};
use spoke_store::{SendOutcome, Store};
use tempfile::TempDir;

const KEY: [u8; 32] = [37; 32];
const CONFLICT: Error = Error::Store(spoke_store::Error::Conflict);

fn call(app: &Engine, request: Value) -> Result<Value, Error> {
    app.execute(serde_json::from_value(request)?)
}

fn sample() -> (TempDir, Engine, Value) {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    call(&app, json!({"op":"sample"})).unwrap();
    let mut draft = call(
        &app,
        json!({
            "op":"compose","accountId":"work","mode":"reply","threadId":"quote"
        }),
    )
    .unwrap();
    draft["body"] = json!("Please print 300.");
    draft["revision"] = json!(2);
    (dir, app, draft)
}

fn request(op: &str, queued: &Value) -> Value {
    json!({"op":op, "accountId":"work", "draftId":queued["draftId"], "ticket":queued["ticket"]})
}

#[test]
fn stale_undo_cannot_withdraw_a_second_queue_of_the_same_revision() {
    let (_dir, app, draft) = sample();
    let queue = json!({"op":"queue", "draft":draft});
    let first = call(&app, queue.clone()).unwrap();
    let ticket = first["ticket"].as_str().unwrap();
    assert_eq!(ticket.len(), 32);
    assert!(
        ticket
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(call(&app, request("sendState", &first)).unwrap(), "queued");
    let mut undo = request("cancelSend", &first);
    undo["expectedRevision"] = json!(1);
    assert_eq!(call(&app, undo.clone()), Err(CONFLICT));
    undo["expectedRevision"] = draft["revision"].clone();
    assert_eq!(call(&app, undo.clone()).unwrap(), draft);
    assert_eq!(
        call(&app, request("sendState", &first)).unwrap(),
        "withdrawn"
    );

    let second = call(&app, queue).unwrap();
    assert_ne!(first["ticket"], second["ticket"]);
    assert_eq!(call(&app, undo), Err(CONFLICT));
    assert_eq!(
        call(&app, request("sendState", &first)).unwrap(),
        "withdrawn"
    );
    assert_eq!(call(&app, request("sendState", &second)).unwrap(), "queued");
    assert_eq!(call(&app, json!({"op":"outbox"})).unwrap(), json!([second]));
    // Older clients only sent the draft ID.
    let legacy = json!({"op":"cancelSend","accountId":"work","draftId":draft["id"]});
    assert_eq!(call(&app, legacy).unwrap(), draft);
}

#[test]
fn only_the_current_ticket_can_prove_submission_after_restart() {
    let (dir, app, draft) = sample();
    drop(app);
    let draft: Draft = serde_json::from_value(draft).unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let first = m.queue(&draft, 100).unwrap();
    m.cancel(&draft.id).unwrap();
    let queued = m.queue(&draft, 100).unwrap();
    assert_eq!(first.due, queued.due);
    assert_ne!(first.ticket, queued.ticket);
    let job = m.claim(queued.due).unwrap().unwrap();
    assert_eq!(m.send_state(&draft.id, &queued.ticket).unwrap(), "sending");
    assert_eq!(
        m.cancel_if_current(&draft.id, Some(&queued.ticket), Some(draft.revision)),
        Err(spoke_store::Error::Uncertain)
    );
    m.settle(&job, SendOutcome::Submitted).unwrap();
    drop(store);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(call(&app, json!({"op":"outbox"})).unwrap(), json!([]));
    let submitted = request("sendState", &json!(queued));
    assert_eq!(call(&app, submitted.clone()).unwrap(), "submitted");
    assert_eq!(
        call(&app, request("sendState", &json!(first))).unwrap(),
        "withdrawn"
    );
    for (field, value) in [
        ("accountId", "personal"),
        ("draftId", "other"),
        ("ticket", ""),
    ] {
        let mut wrong = submitted.clone();
        wrong[field] = json!(value);
        assert_eq!(call(&app, wrong).unwrap(), "withdrawn");
    }
}

#[test]
fn failed_and_uncertain_sends_keep_their_ticket_until_withdrawn() {
    let (dir, app, draft) = sample();
    let queued = call(&app, json!({"op":"queue", "draft":draft})).unwrap();
    drop(app);
    let draft: Draft = serde_json::from_value(draft).unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let ticket = queued["ticket"].as_str().unwrap();
    let due = queued["due"].as_i64().unwrap();
    let job = m.claim(due).unwrap().unwrap();
    m.settle(&job, SendOutcome::Failed).unwrap();
    assert_eq!(m.send_state(&draft.id, ticket).unwrap(), "failed");
    m.cancel_if_current(&draft.id, Some(ticket), None).unwrap();
    let retry = m.queue(&draft, due).unwrap();
    let job = m.claim(retry.due).unwrap().unwrap();
    m.settle(&job, SendOutcome::Unknown).unwrap();
    assert_eq!(m.send_state(&draft.id, &retry.ticket).unwrap(), "uncertain");
    assert_eq!(m.send_state(&draft.id, ticket).unwrap(), "withdrawn");
    m.abandon(&draft.id, &job.internet_id, true).unwrap();
    assert_eq!(m.send_state(&draft.id, &retry.ticket).unwrap(), "withdrawn");
}

#[test]
fn repeated_discard_is_safe_but_stale_discard_keeps_newer_work() {
    let (_dir, app, draft) = sample();
    call(&app, json!({"op":"save","draft":draft})).unwrap();
    let mut discard =
        json!({"op":"discard","accountId":"work","draftId":draft["id"],"expectedRevision":1});
    assert_eq!(call(&app, discard.clone()), Err(CONFLICT));
    assert_eq!(call(&app, json!({"op":"drafts"})).unwrap(), json!([draft]));
    discard["expectedRevision"] = draft["revision"].clone();
    let queued = call(&app, json!({"op":"queue","draft":draft})).unwrap();
    assert_eq!(call(&app, discard.clone()), Err(CONFLICT));
    call(&app, request("cancelSend", &queued)).unwrap();
    call(&app, discard.clone()).unwrap();
    call(&app, discard).unwrap();
    assert_eq!(call(&app, json!({"op":"drafts"})).unwrap(), json!([]));
}
