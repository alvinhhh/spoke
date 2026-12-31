//! Native command, process-restart and account-boundary checks with synthetic mail.
use serde_json::{Value, json};
use spoke_core::{
    Engine, Error,
    model::{Account, Message, Mutation, Page, Provider},
};
use spoke_store::{Store, achievements::AchievementAction::*};

const KEY: [u8; 32] = [0x29; 32];
const DAY: i64 = 86400;
const NOW: i64 = 1_800_000_000;

fn seed(sample: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    for id in ["home", "desk"] {
        store
            .register(Account {
                id: id.into(),
                name: "Alex".into(),
                email: format!("{id}@example.test"),
                aliases: vec![],
                signature: String::new(),
                provider: Provider::Graph,
                sample,
            })
            .unwrap();
        let m = store.mailbox_mut(id).unwrap();
        let a = mail(id, "a");
        let mut b = mail(id, "b");
        b.at -= 60;
        m.apply(
            &Page {
                messages: vec![a, b],
                ..Page::default()
            },
            None,
        )
        .unwrap();
    }
    dir
}

fn mail(account: &str, id: &str) -> Message {
    Message {
        account_id: account.into(),
        id: id.into(),
        thread_id: id.into(),
        from: "info@studio.test".into(),
        to: vec![format!("{account}@example.test")],
        subject: "Winter invoice".into(),
        folder: "inbox".into(),
        at: 1_500_000_000,
        ..Message::default()
    }
}

fn run(app: &Engine, request: Value) -> Value {
    app.execute(serde_json::from_value(request).unwrap())
        .unwrap()
}

fn progress(app: &Engine, id: &str) -> Value {
    run(
        app,
        json!({"op":"achievements","accountId":id,"offsetMinutes":-480,"action":"status"}),
    )
}

#[test]
fn labels_can_be_removed_undone_and_recovered_after_process_restart() {
    let dir = seed(true);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let rule = json!({"label":"Expenses","subject":"invoice","enabled":true});
    let saved = run(
        &app,
        json!({"op":"rules","accountId":"desk","action":"save","rule":rule}),
    );
    let preview = run(
        &app,
        json!({"op":"rules","accountId":"desk","action":"preview","rule":saved["rule"]}),
    );
    assert_eq!(preview["matches"].as_array().unwrap().len(), 2);
    let result = run(
        &app,
        json!({"op":"rules","accountId":"desk","action":"apply","rule":rule,"messageIds":["a","b"]}),
    );
    assert_eq!(result["count"], 2);
    let search = json!({"op":"list","view":"all","query":"label:expenses"});
    let rows = run(&app, search.clone());
    assert!(
        rows["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["accountId"] == "desk")
    );
    assert_eq!(rows["rows"].as_array().unwrap().len(), 2);
    run(
        &app,
        json!({"op":"rules","accountId":"desk","action":"remove","messageId":"a","label":"Expenses"}),
    );
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(run(&app, search.clone())["rows"][0]["threadId"], "b");
    let info = run(
        &app,
        json!({"op":"rules","accountId":"desk","action":"list"}),
    );
    assert_eq!(info["undo"][0]["receipt"], result["receipt"]);
    assert_eq!(info["rules"][0]["id"], saved["rule"]["id"]);
    let undone = run(
        &app,
        json!({"op":"rules","action":"undo","accountId":"desk","receipt":result["receipt"]}),
    );
    assert_eq!(undone["count"], 1);
    assert_eq!(run(&app, search)["rows"], json!([]));
    let labels = run(
        &app,
        json!({"op":"rules","accountId":"desk","action":"labels","threadId":"a"}),
    );
    assert_eq!(labels["messages"][0]["exceptions"], json!(["Expenses"]));
    assert_eq!(
        run(&app, json!({"op":"list","view":"inbox"}))["rows"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn cleanup_rechecks_stars_rejects_duplicates_and_rolls_back_the_whole_selection() {
    let dir = seed(true);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let preview =
        json!({"op":"rules","accountId":"home","action":"cleanup","sender":"info@studio.test"});
    assert_eq!(
        run(&app, preview.clone())["matches"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut archive = json!({"op":"cleanupArchive","accountId":"home","sender":"info@studio.test","threadIds":["a","a"]});
    assert_eq!(
        app.execute(serde_json::from_value(archive.clone()).unwrap()),
        Err(Error::Store(spoke_store::Error::Conflict))
    );
    archive["threadIds"] = json!(["a", "b"]);
    let pinned = run(
        &app,
        json!({"op":"mutate","keys":[{"accountId":"home","threadId":"b"}],"action":{"kind":"star","value":true}}),
    );
    assert!(
        app.execute(serde_json::from_value(archive.clone()).unwrap())
            .is_err()
    );
    assert_eq!(progress(&app, "home")["inboxCount"], 2);
    run(&app, json!({"op":"undo","receipt":pinned["receipt"]}));
    let done = run(&app, archive);
    assert_eq!(done["changed"], 2);
    assert_eq!(progress(&app, "home")["days"], 1);
    assert_eq!(progress(&app, "home")["days"], 1);
    assert_eq!(progress(&app, "desk")["days"], 0);
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(progress(&app, "home")["streak"], 1);
    run(&app, json!({"op":"undo","receipt":done["receipt"]}));
    assert_eq!(progress(&app, "home")["days"], 0);
    assert_eq!(progress(&app, "home")["inboxCount"], 2);
}

#[test]
fn last_sync_belongs_to_one_connected_mailbox_and_never_proves_inbox_zero_after_a_gap() {
    for sample in [false, true] {
        let dir = seed(sample);
        let store = Store::open(dir.path(), &KEY).unwrap();
        let desk = store.mailbox("desk").unwrap();
        for at in [NOW - 30, NOW] {
            desk.set("lastFullRefresh", &at).unwrap();
            let expected = (!sample).then_some(at);
            assert_eq!(desk.last_synced_at(NOW).unwrap(), expected);
            assert_eq!(desk.last_synced_at(at - 1).unwrap(), None);
            desk.invalidate_refresh().unwrap();
            desk.invalidate_refresh().unwrap();
            assert_eq!(desk.last_synced_at(NOW).unwrap(), expected);
            assert_eq!(desk.get::<i64>("lastFullRefresh").unwrap(), None);
            assert_eq!(
                store.mailbox("home").unwrap().last_synced_at(NOW).unwrap(),
                None
            );
        }
    }
}

#[test]
fn incomplete_offline_pending_failed_stale_and_filtered_views_never_qualify() {
    let dir = seed(false);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("desk").unwrap();
    let first = m.achievements(Status, NOW, 0).unwrap();
    assert!(!first.enabled && !first.complete);
    m.achievements(Enable, NOW, 0).unwrap();
    m.mutate(&["a".into(), "b".into()], &Mutation::Archive, "all")
        .unwrap();
    assert_eq!(m.achievements(Status, NOW, 0).unwrap().days, 0);
    m.set("incomplete", &false).unwrap();
    m.set("lastFullRefresh", &NOW).unwrap();
    assert!(!m.achievements(Status, NOW, 0).unwrap().complete);
    while let Some(job) = m.take_pending().unwrap() {
        m.complete_pending(job.seq, true, false).unwrap();
    }
    m.set("offline", &true).unwrap();
    assert_eq!(m.achievements(Status, NOW, 0).unwrap().days, 0);
    m.set("offline", &false).unwrap();
    assert_eq!(m.achievements(Status, NOW + 901, 0).unwrap().days, 0);
    m.set("lastFullRefresh", &(NOW + 902)).unwrap();
    m.mark_gap(None).unwrap();
    assert_eq!(m.achievements(Status, NOW + 902, 0).unwrap().days, 0);
    let mut a = mail("desk", "a");
    let mut b = mail("desk", "b");
    a.folder = "archive".into();
    b.folder = "archive".into();
    m.apply(
        &Page {
            messages: vec![a, b],
            ..Page::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(m.achievements(Status, NOW + 902, 0).unwrap().days, 1);
    m.apply(
        &Page {
            messages: vec![mail("desk", "c")],
            ..Page::default()
        },
        None,
    )
    .unwrap();
    m.mutate(&["c".into()], &Mutation::Archive, "last").unwrap();
    let job = m.take_pending().unwrap().unwrap();
    m.complete_pending(job.seq, false, false).unwrap();
    m.set("lastFullRefresh", &(NOW + DAY)).unwrap();
    assert!(!m.achievements(Status, NOW + DAY, 0).unwrap().complete);
    assert_eq!(m.achievements(Status, NOW + DAY, 0).unwrap().days, 1);
}

#[test]
fn local_calendar_streaks_count_once_per_day_and_reset_erases_progress() {
    let dir = seed(true);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("home").unwrap();
    m.snooze(&["a".into(), "b".into()], NOW + DAY, "hidden")
        .unwrap();
    assert_eq!(m.achievements(Status, NOW, -480).unwrap().inbox_count, 2);
    assert_eq!(m.achievements(Status, NOW, -480).unwrap().days, 0);
    let midnight = (NOW / DAY + 1) * DAY + 8 * 3600;
    m.mutate(&["a".into(), "b".into()], &Mutation::Archive, "begin")
        .unwrap();
    assert!(m.achievements(Status, midnight - 60, -480).unwrap().today);
    assert!(!m.achievements(Status, midnight, -480).unwrap().today);
    for (i, sec) in [1, 3600, DAY, 3 * DAY].into_iter().enumerate() {
        let id = format!("extra{i}");
        m.apply(
            &Page {
                messages: vec![mail("home", &id)],
                ..Page::default()
            },
            None,
        )
        .unwrap();
        m.mutate(std::slice::from_ref(&id), &Mutation::Archive, &id)
            .unwrap();
        let stats = m.achievements(Status, midnight + sec, -480).unwrap();
        assert_eq!(stats.streak, [2, 2, 3, 1][i]);
    }
    let stats = m.achievements(Disable, midnight + 3 * DAY, -480).unwrap();
    assert!(!stats.enabled && stats.days == 4 && stats.best == 3 && stats.milestones[1].earned);
    assert!(m.achievements(Status, NOW, 1440).is_err());
    let reset = m.achievements(Reset, midnight + 3 * DAY, -480).unwrap();
    assert!(!reset.enabled && reset.days == 0 && reset.best == 0);
    assert_eq!(
        m.achievements(Enable, midnight + 4 * DAY, -480)
            .unwrap()
            .days,
        0
    );
}

#[test]
fn a_confirmed_clearance_is_recorded_while_the_settings_sheet_is_closed() {
    let dir = seed(false);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("desk").unwrap();
    let midnight = (NOW / DAY + 1) * DAY + 8 * 3600;
    m.achievements(Enable, midnight - 600, -480).unwrap();
    m.set("incomplete", &false).unwrap();
    m.mutate(&["a".into(), "b".into()], &Mutation::Archive, "clear")
        .unwrap();
    m.set("lastFullRefresh", &(midnight - 60)).unwrap();
    m.record_clearance(midnight - 60).unwrap();
    while let Some(change) = m.take_pending().unwrap() {
        m.complete_pending(change.seq, true, false).unwrap();
    }
    m.record_clearance(midnight - 30).unwrap();
    drop(store);
    let mut reopened = Store::open(dir.path(), &KEY).unwrap();
    let m = reopened.mailbox_mut("desk").unwrap();
    let after = m.achievements(Status, midnight + 15, -480).unwrap();
    assert_eq!(after.days, 1);
    assert!(!after.today);
    m.undo("clear").unwrap();
    assert_eq!(m.achievements(Status, midnight + 18, -480).unwrap().days, 0);
}

#[test]
fn incoming_mail_cancels_unconfirmed_progress_even_if_removed_before_next_check() {
    let dir = seed(false);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("desk").unwrap();
    m.achievements(Enable, NOW, 60).unwrap();
    m.mutate(&["a".into(), "b".into()], &Mutation::Archive, "first")
        .unwrap();
    m.apply(
        &Page {
            messages: vec![mail("desk", "incoming")],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let id = m.thread("incoming").unwrap()[0].id.clone();
    m.apply(
        &Page {
            removed: vec![id],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    while let Some(change) = m.take_pending().unwrap() {
        m.complete_pending(change.seq, true, false).unwrap();
    }
    m.set("lastFullRefresh", &NOW).unwrap();
    m.set("incomplete", &false).unwrap();
    m.record_clearance(NOW).unwrap();
    let stats = m.achievements(Status, NOW, 60).unwrap();
    assert!(stats.complete);
    assert_eq!(stats.inbox_count, 0);
    assert_eq!(stats.days, 0);
}
