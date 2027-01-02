//! Exact GET sequences for relisting a previously imported Gmail mailbox.
use super::*;

pub(super) fn metadata(id: &str) -> Value {
    let mut item = raw(id, "Unused");
    item.as_object_mut().unwrap().remove("raw");
    item["payload"] = json!({"headers":[{"name":"Subject","value":"Invoice"}]});
    item
}

fn read_units(f: &Fixture) -> usize {
    let state = f.engine.lock().unwrap();
    let mailbox = state.store.mailbox(&f.account.id).unwrap();
    mailbox
        .get::<Vec<(i64, usize)>>("gmailReads")
        .unwrap()
        .unwrap()
        .into_iter()
        .map(|(_, units)| units)
        .sum()
}

fn status(f: &Fixture) -> Value {
    f.engine
        .execute(Request::Status {
            account_id: f.account.id.clone(),
        })
        .unwrap()
}

fn reconnect(f: &mut Fixture, total: Value) {
    f.wire.expect([get(
        "profile",
        json!({"emailAddress":f.account.email, "messagesTotal":total}),
    )]);
    f.client = Client::with_transport_bound(
        f.account.clone(),
        TransportFixture(f.wire.clone()),
        "google-subject-1",
    )
    .unwrap();
    f.wire.done();
}

#[test]
fn mailbox_size_is_optional_and_never_decides_if_a_listing_is_done() {
    let mut f = Fixture::gmail();
    for total in [
        json!(-1),
        json!(0),
        json!(1.25),
        json!("22"),
        json!(4294967296_u64),
    ] {
        reconnect(&mut f, total);
        assert_eq!(f.client.gmail_message_total(), None);
    }
    f.wire.expect([
        get("profile", json!({"historyId":"22"})),
        get(
            "messages",
            json!({"messages":[{"id":"one"}],"resultSizeEstimate":700,"nextPageToken":"more"}),
        ),
        get("messages/one?format=raw", raw("one", "Statement")),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert!(status(&f)["historyTotal"].is_null());
    f.restart();
    reconnect(&mut f, json!(9100));
    f.wire.expect([
        get(
            "messages?pageToken=more",
            json!({"messages":[{"id":"two"}],"nextPageToken":"third"}),
        ),
        get("messages/two?format=raw", raw("two", "Receipt")),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    f.restart();
    let progress = status(&f);
    assert_eq!(progress["historyMessages"], 2);
    assert_eq!(progress["historyTotal"], 9100);
    reconnect(&mut f, json!(3));
    f.wire.expect([
        get(
            "messages?pageToken=third",
            json!({"messages":[{"id":"three"}],"nextPageToken":"last"}),
        ),
        get("messages/three?format=raw", raw("three", "Invoice")),
        get("history?startHistoryId=22", json!({"historyId":"43"})),
        get("messages?pageToken=last", json!({})),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    let progress = status(&f);
    assert_eq!(progress["historyPending"], true);
    assert_eq!(progress["historyMessages"], 3);
    assert_eq!(progress["historyTotal"], 3);
    // A fresh delivery check still runs after three listing pages.
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert_eq!(status(&f)["historyPending"], true);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    assert_eq!(status(&f)["historyPending"], false);
    f.wire.done();
}

#[test]
fn repeated_expiration_pauses_the_listing_without_counting_page_one_again() {
    let mut f = Fixture::gmail();
    let first = || {
        get(
            "messages",
            json!({"messages":[{"id":"same"}],"nextPageToken":"lost"}),
        )
    };
    let lost = || reply(Method::GET, "messages?pageToken=lost", 404, json!({}));
    f.wire.expect([
        get("profile", json!({"historyId":"22"})),
        first(),
        get("messages/same?format=raw", raw("same", "Invoice")),
        lost(),
        get("profile", json!({"historyId":"41"})),
        first(),
        get("messages/same?format=metadata", metadata("same")),
        lost(),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    assert_eq!(f.sync(None).unwrap()["checked"], 1);
    assert_eq!(status(&f)["historyChecked"], 1);
    f.restart();
    let before = now();
    let paused = f.sync(None).unwrap();
    assert_eq!(paused["more"], false);
    assert_eq!(paused["incomplete"], true);
    assert!(paused.get("resumeAt").is_none());
    f.restart();
    let current = status(&f);
    assert_eq!(current["historyStalled"], true);
    assert!(current["historyRetryAfter"].as_i64().unwrap_or(0) >= before + 60);
    assert!(current["retryAfter"].is_null());
    assert_eq!(current["historyPending"], false);
    assert!(current["historyChecked"].is_null());
    let mut arrival = raw("new", "Receipt");
    arrival["historyId"] = json!("49");
    f.wire.expect([
        get(
            "history?startHistoryId=41",
            json!({"historyId":"49","history":[{"id":"49","messagesAdded":[{"message":{"id":"new"}}]}]}),
        ),
        get("messages/new?format=raw", arrival),
    ]);
    let fresh = f.sync(None).unwrap();
    assert_eq!(fresh["more"], false);
    assert_eq!(fresh["incomplete"], true);
    f.wire.done();
    {
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        assert_eq!(m.message("new").unwrap().subject, "Receipt");
        let mut sync = m.get::<SyncState>("sync").unwrap().unwrap();
        assert_eq!(sync.streams[0].expirations, 2);
        assert!(sync.streams[0].retry_after >= before + 60);
        assert_eq!(current["historyRetryAfter"], sync.streams[0].retry_after);
        sync.streams[0].retry_after = now() - 1;
        m.set("sync", &sync).unwrap();
    }
    assert_eq!(status(&f)["historyChecked"], 0);
    assert!(status(&f)["historyRetryAfter"].is_null());
    f.wire.expect([
        get("profile", json!({"historyId":"53"})),
        get("messages", json!({"messages":[{"id":"same"}]})),
        get("messages/same?format=metadata", metadata("same")),
        reply(Method::GET, "history", 404, json!({})),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    assert_eq!(status(&f)["historyStalled"], false);
    // A later lost history anchor gets the normal immediate restart again.
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.wire.done();
}

#[test]
fn a_lost_history_anchor_during_a_pause_can_receive_mail_before_the_listing_resumes() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"22"})),
        get(
            "messages",
            json!({"messages":[{"id":"old"}],"nextPageToken":"lost"}),
        ),
        get("messages/old?format=raw", raw("old", "Invoice")),
    ]);
    f.sync(None).unwrap();
    let tune = |f: &Fixture, change: fn(&mut Stream)| {
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        let mut sync = m.get::<SyncState>("sync").unwrap().unwrap();
        change(&mut sync.streams[0]);
        m.set("sync", &sync).unwrap();
    };
    tune(&f, |s| {
        s.next = None;
        s.expirations = 2;
        s.retry_after = now() + 60;
        s.rechecked = Some(0);
    });
    f.restart();
    f.wire.expect([
        reply(Method::GET, "history?startHistoryId=22", 404, json!({})),
        get("profile", json!({"historyId":"53"})),
        get(
            "messages",
            json!({"messages":[{"id":"new"}],"nextPageToken":"rest"}),
        ),
        get("messages/new?format=raw", raw("new", "Receipt")),
        get("history?startHistoryId=53", json!({"historyId":"61"})),
    ]);
    for _ in 0..3 {
        let page = f.sync(None).unwrap();
        assert_eq!(page["more"], false);
        assert_eq!(page["incomplete"], true);
        assert!(page.get("resumeAt").is_none());
        f.restart();
    }
    f.wire.done();
    assert_eq!(f.page("Receipt")["rows"][0]["threadId"], "new");
    assert_eq!(status(&f)["historyStalled"], true);
    tune(&f, |s| s.retry_after = now() - 1);
    f.wire.expect([
        get(
            "messages?pageToken=rest",
            json!({"messages":[{"id":"old"}]}),
        ),
        get("messages/old?format=metadata", metadata("old")),
        get("history?startHistoryId=61", json!({"historyId":"62"})),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    assert_eq!(status(&f)["historyStalled"], false);
    assert_eq!(f.sync(None).unwrap()["incomplete"], false);
    f.wire.done();
}

#[test]
fn interrupted_first_import_counts_unchanged_mail_after_restart() {
    let mut f = Fixture::gmail();
    reconnect(&mut f, json!(80));
    f.wire.expect([
        get("profile", json!({"historyId":"22"})),
        get(
            "messages",
            json!({"messages":[{"id":"same"}],"nextPageToken":"expired"}),
        ),
        get("messages/same?format=raw", raw("same", "Invoice")),
        reply(Method::GET, "messages?pageToken=expired", 404, json!({})),
        get("profile", json!({"historyId":"41"})),
        get(
            "messages",
            json!({"messages":[{"id":"same"}],"nextPageToken":"last"}),
        ),
        get("messages/same?format=metadata", metadata("same")),
        get("messages?pageToken=last", json!({})),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert!(status(&f)["historyChecked"].is_null());
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.restart();
    assert_eq!(status(&f)["historyChecked"], 0);
    assert_eq!(f.sync(None).unwrap()["checked"], 1);
    f.restart();
    let read = status(&f);
    assert_eq!(read["historyMessages"], 1);
    assert_eq!(read["historyChecked"], 1);
    assert_eq!(read["historyTotal"], 80);
    assert_eq!(read["historyPending"], true);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    assert!(status(&f)["historyChecked"].is_null());
    assert!(status(&f)["historyTotal"].is_null());
    f.wire.done();
}

#[test]
fn missing_ids_are_verified_together_after_a_completed_listing() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"22"})),
        get(
            "messages",
            json!({"messages":[{"id":"a"},{"id":"b"},{"id":"c"}]}),
        ),
        get("messages/a", raw("a", "April")),
        get("messages/b", raw("b", "May")),
        get("messages/c", raw("c", "June")),
        reply(Method::GET, "history", 404, json!({})),
        get("profile", json!({"historyId":"41"})),
        get("messages", json!({})),
        reply(Method::GET, "messages/a", 404, json!({})),
        reply(Method::GET, "messages/b", 404, json!({})),
        reply(Method::GET, "messages/c", 404, json!({})),
    ]);
    assert_eq!(f.sync(None).unwrap()["changed"], 3);
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.restart();
    assert_eq!(status(&f)["historyMessages"], 3);
    let before = read_units(&f);
    let complete = f.sync(None).unwrap();
    assert_eq!(complete["changed"], 3);
    assert_eq!(complete["more"], false);
    assert_eq!(complete["incomplete"], false);
    assert_eq!(read_units(&f) - before, 8 + 3 * 88);
    f.wire.done();
}

#[test]
fn expired_list_token_reuses_only_verified_mail_and_keeps_files_after_restart() {
    let mut f = Fixture::gmail();
    let mut letter = raw("same", "Invoice");
    letter["raw"] = json!(URL_SAFE_NO_PAD.encode(concat!(
        "From: Ada <ada@example.test>\r\nSubject: Invoice\r\n",
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=parts\r\n\r\n",
        "--parts\r\nContent-Type: text/plain\r\n\r\nAttached invoice.\r\n",
        "--parts\r\nContent-Type: application/octet-stream\r\n",
        "Content-Disposition: attachment; filename=invoice.bin\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\nAAEC/w==\r\n--parts--\r\n"
    )));
    let mut same = metadata("same");
    same["labelIds"] = json!(["CATEGORY_PROMOTIONS", "INBOX"]);
    let mut changed = raw("changed", "Revised statement");
    changed["historyId"] = json!("36");
    changed["labelIds"] = json!(["STARRED"]);
    let mut probe = changed.clone();
    probe.as_object_mut().unwrap().remove("raw");
    f.wire.expect([
        get("profile", json!({"historyId":"22"})),
        get(
            "messages",
            json!({"messages":[{"id":"same"},{"id":"changed"}],"nextPageToken":"expired"}),
        ),
        get("messages/same?format=raw", letter),
        get(
            "messages/changed?format=raw",
            raw("changed", "Old statement"),
        ),
        reply(Method::GET, "messages?pageToken=expired", 404, json!({})),
        get("profile", json!({"historyId":"41"})),
        get(
            "messages",
            json!({"messages":[{"id":"same"},{"id":"changed"},{"id":"fresh"}]}),
        ),
        get("messages/same?format=metadata", same),
        get("messages/changed?format=metadata", probe),
        get("messages/changed?format=raw", changed),
        get("messages/fresh?format=raw", raw("fresh", "New letter")),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.restart();
    let before = read_units(&f);
    let result = f.sync(None).unwrap();
    assert_eq!(result["incomplete"], false);
    assert_eq!(result["changed"], 2);
    assert_eq!(read_units(&f) - before, 8 + 20 + 80 + 60);
    f.wire.done();
    f.restart();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
    assert!(
        m.message("same")
            .unwrap()
            .body
            .contains("Attached invoice.")
    );
    assert_eq!(m.attachment("same", 0).unwrap().data, "AAEC/w==");
    let updated = m.message("changed").unwrap();
    assert_eq!(updated.subject, "Revised statement");
    assert!(updated.starred);
    assert_eq!(updated.folder, "archive");
    assert_eq!(m.count().unwrap(), 3);
}

fn expired_history() -> Fixture {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"22"})),
        get("messages", json!({"messages":[{"id":"same"}]})),
        get("messages/same?format=raw", raw("same", "Invoice")),
        reply(Method::GET, "history", 404, json!({})),
        get("profile", json!({"historyId":"41"})),
        get(
            "messages",
            json!({"messages":[{"id":"same"}],"nextPageToken":"next"}),
        ),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.restart();
    f
}

#[test]
fn a_relist_counts_verified_messages_even_when_the_cache_size_never_changes() {
    let mut f = expired_history();
    let start = status(&f);
    assert_eq!(start["historyChecked"], 0);
    assert_eq!(start["historyMessages"], 1);
    f.wire.expect([
        get("messages/same?format=metadata", metadata("same")),
        get("messages?pageToken=next", json!({})),
    ]);
    let page = f.sync(None).unwrap();
    assert_eq!(page["more"], true);
    assert_eq!(page["changed"], 0);
    assert_eq!(page["checked"], 1);
    f.restart();
    let next = status(&f);
    assert_eq!(next["historyChecked"], 1);
    assert_eq!(next["historyMessages"], 1);
    assert_eq!(next["historyStalled"], false);
    assert_eq!(next["historyPending"], true);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    let settled = status(&f);
    assert!(settled["historyChecked"].is_null() && settled["historyMessages"].is_null());
    assert_eq!(settled["historyPending"], false);
    f.wire.done();
}

#[test]
fn changed_raw_fallback_reuses_the_probe_and_keeps_the_recheck() {
    let mut f = expired_history();
    let mut probe = metadata("same");
    probe["historyId"] = json!("31");
    f.wire.expect([
        get("messages/same?format=metadata", probe),
        reply(Method::GET, "messages/same?format=raw", 413, json!({})),
    ]);
    let before = read_units(&f);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert_eq!(read_units(&f) - before, 8 + 80);
    f.wire.done();
    f.restart();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    let placeholder = m.message("same").unwrap();
    assert!(spoke_sync::body_unavailable(&placeholder));
    assert_eq!(placeholder.revision, "31");
    assert_eq!(m.next_recheck(0).unwrap().as_deref(), Some("same"));
}

#[test]
fn probe_retry_after_keeps_the_checkpoint_and_recheck_across_restart() {
    let mut f = expired_history();
    let before = now();
    f.wire.expect([reply(
        Method::GET,
        "messages/same?format=metadata",
        429,
        json!({}),
    )]);
    assert_eq!(f.sync(None), Err(Error::RateLimited));
    f.wire.done();
    f.restart();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    assert!(m.get::<i64>("retryAfter").unwrap().unwrap() >= before + 241);
    let saved = m.get::<SyncState>("sync").unwrap().unwrap();
    assert!(saved.streams[0].next.is_none() && saved.streams[0].cursor.is_none());
    assert_eq!(m.next_recheck(0).unwrap().as_deref(), Some("same"));
}

#[test]
fn listed_id_is_removed_only_after_the_message_get_confirms_deletion() {
    let f = expired_history();
    f.wire.expect([reply(
        Method::GET,
        "messages/same?format=metadata",
        404,
        json!({}),
    )]);
    assert_eq!(f.sync(None).unwrap()["changed"], 1);
    f.wire.done();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
    assert_eq!(m.count().unwrap(), 0);
}
