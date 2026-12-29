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
fn immediate_send_uses_the_selected_undo_time_even_after_reopening() {
    for (op, seconds) in [
        ("queue", None),
        ("queue", Some(5)),
        ("queueAndDone", Some(10)),
        ("queue", Some(20)),
        ("queueAndDone", Some(30)),
    ] {
        let (dir, app, draft) = sample();
        let mut send = json!({"op":op, "draft":draft});
        if let Some(delay) = seconds {
            send["undoSeconds"] = json!(delay);
        }
        let before = spoke_core::now();
        let queued = call(&app, send).unwrap();
        let due = queued["due"].as_i64().unwrap();
        let start = due - seconds.unwrap_or(10);
        assert!((before..=spoke_core::now()).contains(&start));
        assert_eq!(queued["doneAfterSend"], op == "queueAndDone");
        let status = |id| call(&app, json!({"op":"status", "accountId":id})).unwrap();
        assert_eq!(status("work")["nextSendAt"], due);
        assert!(status("personal")["nextSendAt"].is_null());
        assert_eq!(
            call(&app, json!({"op":"deliverySchedule"})).unwrap(),
            json!({"work":due})
        );
        drop(app);
        let mut store = Store::open(dir.path(), &KEY).unwrap();
        let m = store.mailbox_mut("work").unwrap();
        assert_eq!(m.outbox().unwrap()[0].due, due);
        assert!(m.claim(due - 1).unwrap().is_none());
        assert!(m.claim(due).unwrap().is_some());
        assert!(m.claim(due).unwrap().is_none());
    }
}

#[test]
fn undo_delay_cannot_bypass_review_or_move_an_existing_ticket() {
    let (_dir, app, draft) = sample();
    for seconds in [
        json!(0),
        json!(-1),
        json!(1),
        json!(11),
        json!(31),
        json!(256),
        json!("5"),
        json!(2.5),
    ] {
        assert!(
            call(
                &app,
                json!({"op":"queueAndDone","draft":draft,"undoSeconds":seconds})
            )
            .is_err()
        );
    }
    assert_eq!(call(&app, json!({"op":"outbox"})).unwrap(), json!([]));
    let first = call(
        &app,
        json!({"op":"queueAndDone","draft":draft,"undoSeconds":30}),
    )
    .unwrap();
    assert!(call(&app, json!({"op":"queue","draft":draft,"undoSeconds":5})).is_err());
    assert_eq!(call(&app, json!({"op":"outbox"})).unwrap(), json!([first]));
    let restored = call(&app, request("cancelSend", &first)).unwrap();
    assert_eq!(restored["body"], draft["body"]);
    assert!(restored["sendAt"].is_null());
    let second = call(
        &app,
        json!({"op":"queue", "draft":restored,"undoSeconds":5}),
    )
    .unwrap();
    assert_ne!(first["ticket"], second["ticket"]);
    assert_eq!(second["doneAfterSend"], false);
    assert!(call(&app, request("cancelSend", &first)).is_err());
    assert_eq!(
        call(&app, request("cancelSend", &second)).unwrap()["id"],
        draft["id"]
    );
}

#[test]
fn scheduled_mail_and_reminders_respect_the_actual_delivery_time() {
    let (dir, app, draft) = sample();
    drop(app);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let mut draft: Draft = serde_json::from_value(draft).unwrap();
    let options = spoke_store::QueueOptions {
        undo_seconds: Some(30),
        ..Default::default()
    };
    draft.remind_at = Some(1030);
    assert!(matches!(
        m.queue_with_options(&draft, 1000, options),
        Err(spoke_store::Error::Invalid)
    ));
    assert!(m.outbox().unwrap().is_empty());
    draft.send_at = Some(1015);
    let queued = m.queue_with_options(&draft, 1000, options).unwrap();
    assert_eq!(queued.due, 1015);
    m.cancel(&draft.id).unwrap();
    draft.send_at = Some(1001);
    draft.revision += 1;
    let short = spoke_store::QueueOptions {
        undo_seconds: Some(5),
        ..Default::default()
    };
    assert_eq!(m.queue_with_options(&draft, 1000, short).unwrap().due, 1010);
}

#[test]
fn a_new_time_replaces_only_the_selected_send_and_survives_restart() {
    let (dir, app, mut draft) = sample();
    let future = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 3600;
    draft["sendAt"] = json!(future);
    draft["remindAt"] = json!(future + 7200);
    let first = call(&app, json!({"op":"queueAndDone", "draft":draft})).unwrap();
    let changes = call(&app, json!({"op":"changes", "since":0})).unwrap();
    let read_changes = json!({"op":"changes", "since":changes["version"]});
    let mut edit = request("rescheduleSend", &first);
    for (field, value) in [
        ("ticket", json!("")),
        ("accountId", json!("personal")),
        ("draftId", json!("wrong")),
        ("until", json!(0)),
        ("until", json!(future + 7200)),
    ] {
        let mut invalid = edit.clone();
        invalid["until"] = json!(future + 100);
        invalid[field] = value;
        assert!(call(&app, invalid).is_err());
        assert_eq!(call(&app, json!({"op":"outbox"})).unwrap(), json!([first]));
    }
    assert_eq!(call(&app, read_changes.clone()).unwrap()["keys"], json!([]));
    edit["until"] = json!(future + 1800);
    let next = call(&app, edit.clone()).unwrap();
    assert_ne!(next["ticket"], first["ticket"]);
    assert_eq!(next["due"], future + 1800);
    assert_eq!(next["doneAfterSend"], true);
    assert_eq!(next["threadId"], "quote");
    assert_eq!(
        call(&app, read_changes).unwrap()["keys"],
        json!([{"accountId":"work", "threadId":"quote"}])
    );
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert!(call(&app, edit).is_err());
    assert!(call(&app, request("cancelSend", &first)).is_err());
    assert_eq!(
        call(&app, request("sendState", &first)).unwrap(),
        "withdrawn"
    );
    assert_eq!(call(&app, json!({"op":"outbox"})).unwrap(), json!([next]));
    let mut earlier = request("rescheduleSend", &next);
    earlier["until"] = json!(future + 900);
    let moved = call(&app, earlier).unwrap();
    assert_ne!(moved["ticket"], next["ticket"]);
    assert_eq!(moved["doneAfterSend"], true);
    assert!(call(&app, request("cancelSend", &next)).is_err());
    let restored = call(&app, request("cancelSend", &moved)).unwrap();
    assert_eq!(restored["sendAt"], future + 900);
    assert_eq!(restored["remindAt"], draft["remindAt"]);
    assert_eq!(restored["body"], draft["body"]);
    assert_eq!(restored["to"], draft["to"]);
    assert_eq!(call(&app, json!({"op":"outbox"})).unwrap(), json!([]));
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
