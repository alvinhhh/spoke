use super::*;
use spoke_sync::SentLookup;

const CREATED: i64 = 1_700_000_000;

fn summary(key: &str, message_id: &str, at: i64) -> Result<Response> {
    ok(
        json!({"id":key,"labelIds":["SENT"],"internalDate":(at * 1000).to_string(),"payload":{"headers":[
            {"name":"From","value":account(Gmail).email},
            {"name":"Message-ID","value":format!("<{message_id}>")}
        ]}}),
    )
}

#[test]
fn a_broken_list_is_not_proof_of_an_empty_sent_folder() {
    for value in [json!(null), json!([]), json!(false), json!("oops")] {
        let (client, _) = Script::client(Gmail, vec![ok(json!({})), ok(value)]);
        assert_eq!(
            client.reconcile_before_retry(ID, &account(Gmail).email),
            Err(Error::Protocol)
        );
    }
}

#[test]
fn draft_and_sent_labels_cannot_confirm_either_state() {
    let labels = json!(["SENT", "DRAFT"]);
    let mut copy = current(Gmail);
    copy["message"]["labelIds"] = labels.clone();
    let (client, _) = Script::client(Gmail, vec![ok(copy.clone()), ok(copy)]);
    assert_eq!(
        client.refresh_draft(&known(Gmail)).err(),
        Some(Error::Conflict)
    );
    assert_eq!(client.get_draft(&known(Gmail)).err(), Some(Error::Conflict));

    let (client, _) = Script::client(
        Gmail,
        vec![
            ok(json!({"messages":[{"id":"m1"}]})),
            sent(
                labels,
                json!([{"name":"Message-ID","value":format!("<{ID}>")},{"name":"From","value":account(Gmail).email}]),
            ),
            ok(json!({})),
        ],
    );
    assert_eq!(
        client.reconcile_before_retry(ID, &account(Gmail).email),
        Err(Error::Ambiguous)
    );
}

#[test]
fn an_unindexed_send_on_the_second_unfiltered_page_blocks_replay() {
    let ids: Vec<_> = (0..10).map(|i| json!({"id":format!("other{i}")})).collect();
    let mut replies = vec![
        ok(json!({})),
        ok(json!({"messages":ids,"nextPageToken":"recent"})),
        ok(json!({"historyId":"130"})),
        ok(json!({"messages":ids,"nextPageToken":"recent"})),
    ];
    replies.extend(
        (0..10).map(|i| summary(&format!("other{i}"), "other@example.test", CREATED + 20 - i)),
    );
    replies.push(ok(json!({"messages":[{"id":"sent"}]})));
    replies.push(summary("sent", ID, CREATED));
    let (client, script) = Script::client(Gmail, replies);
    assert_eq!(
        client.reconcile_before_retry(ID, &account(Gmail).email),
        Ok(Some("sent".into()))
    );
    let seen = script.done();
    assert!(queries(&seen[14], "q").is_empty());
    assert_eq!(queries(&seen[14], "pageToken"), ["recent"]);
}

#[test]
fn a_disappearing_hit_is_rechecked_without_losing_the_other_exclusions() {
    let page = || {
        let mut ids = vec![json!({"id":"gone"})];
        ids.extend((0..31).map(|i| json!({"id":format!("other{i}")})));
        ids.push(json!({"id":"sent"}));
        ok(json!({"messages":ids}))
    };
    let mut replies = vec![ok(json!({})), page(), reply(404, "")];
    replies.extend(
        (0..31).map(|i| summary(&format!("other{i}"), "other@example.test", CREATED + 60 - i)),
    );
    replies.extend([
        ok(json!({})),
        page(),
        reply(404, ""),
        summary("sent", ID, CREATED),
    ]);
    let (client, script) = Script::client(Gmail, replies);
    let lookup = |progress: Option<&spoke_model::SentProgress>| {
        client.reconcile_attempt(
            ID,
            &account(Gmail).email,
            spoke_sync::SentSearch {
                progress,
                gmail_history: None,
            },
        )
    };
    let SentLookup::Continue(checked) = lookup(None).unwrap() else {
        panic!("expected partial lookup")
    };
    assert_eq!(checked.checked.len(), 31);
    assert_eq!(checked.unresolved, ["gone"]);
    assert!(!checked.checked.iter().any(|k| k == "gone"));
    assert_eq!(lookup(Some(&checked)), Ok(SentLookup::Found("sent".into())));
    script.done();
}

fn anchored() -> spoke_sync::SentSearch<'static> {
    spoke_sync::SentSearch {
        gmail_history: Some("101"),
        progress: None,
    }
}

#[test]
fn sent_history_handles_label_changes_and_messages_added_across_pages() {
    let mut replies = vec![
        ok(json!({})),
        ok(json!({"messages":[{"id":"new"}],"nextPageToken":"old"})),
        summary("new", "irrelevant@paper.example", CREATED - 600),
        ok(
            json!({"historyId":"130","nextPageToken":"h2","history":[{"id":"121",
            "messages":[{"id":"new"}],"messagesAdded":[{"message":{"id":"new"}}]}]}),
        ),
        ok(json!({"historyId":"130","history":[{"id":"125",
            "labelsAdded":[{"message":{"id":"m1"},"labelIds":["SENT"]}]}]})),
    ];
    replies.push(summary("m1", ID, CREATED - 3600));
    let (client, script) = Script::client(Gmail, replies);
    assert_eq!(
        client.reconcile_attempt(ID, &account(Gmail).email, anchored()),
        Ok(SentLookup::Found("m1".into()))
    );
    let seen = script.done();
    for r in &seen[3..5] {
        assert_eq!(queries(r, "startHistoryId"), ["101"]);
        assert_eq!(queries(r, "labelId"), ["SENT"]);
        assert_eq!(queries(r, "historyTypes"), ["messageAdded", "labelAdded"]);
    }
    assert_eq!(queries(&seen[4], "pageToken"), ["h2"]);
}

#[test]
fn expired_history_searches_past_the_first_unfiltered_page() {
    let recent = || ok(json!({"messages":[{"id":"new"}],"nextPageToken":"old"}));
    let (client, script) = Script::client(
        Gmail,
        vec![
            ok(json!({})),
            recent(),
            summary("new", "other@paper.example", CREATED - 600),
            reply(404, ""),
            recent(),
            ok(json!({"historyId":"130"})),
            recent(),
            ok(json!({"messages":[{"id":"m1"}]})),
            summary("m1", ID, CREATED - 3600),
        ],
    );
    assert_eq!(
        client.reconcile_attempt(ID, &account(Gmail).email, anchored()),
        Ok(SentLookup::Found("m1".into()))
    );
    let seen = script.done();
    assert_eq!(queries(&seen[7], "pageToken"), ["old"]);
    assert!(queries(&seen[7], "q").is_empty());
}

#[test]
fn a_history_gap_is_never_a_clean_miss() {
    for value in [
        json!({}),
        json!({"historyId":"bad"}),
        json!({"historyId":"99"}),
        json!({"historyId":"106","history":[{"id":"104"}]}),
        json!({"historyId":"106","history":[{"id":"105","messagesAdded":[{}]}]}),
        json!({"historyId":"106","history":[{"id":"107","messages":[{"id":"m1"}]}]}),
        json!({"historyId":"106","history":[{"id":"100","messages":[{"id":"m1"}]}]}),
    ] {
        let (client, _) = Script::client(Gmail, vec![ok(json!({})), ok(json!({})), ok(value)]);
        assert_eq!(
            client.reconcile_attempt(ID, &account(Gmail).email, anchored()),
            Err(Error::Protocol)
        );
    }
}

#[test]
fn regressing_history_never_authorizes_replay() {
    for last in [
        json!({"historyId":"102"}),
        json!({"historyId":"145","history":[{"id":"115","messages":[{"id":"other"}]}]}),
    ] {
        let (client, script) = Script::client(
            Gmail,
            vec![
                ok(json!({})),
                ok(json!({})),
                ok(
                    json!({"historyId":"140","history":[{"id":"130","messages":[{"id":"other"}]}],"nextPageToken":"h2"}),
                ),
                summary("other", "x@paper.example", CREATED),
                ok(last),
            ],
        );
        assert_eq!(
            client.reconcile_attempt(ID, &account(Gmail).email, anchored()),
            Err(Error::Protocol)
        );
        script.done();
    }
}

#[test]
fn a_fallback_scan_restarts_if_its_page_boundaries_move() {
    let first = || ok(json!({"messages":[{"id":"other"}],"nextPageToken":"p2"}));
    let (client, script) = Script::client(
        Gmail,
        vec![
            ok(json!({})),
            first(),
            ok(json!({"historyId":"150"})),
            first(),
            summary("other", "unrelated@paper.example", CREATED),
            ok(json!({})),
            ok(json!({"historyId":"151"})),
            ok(json!({})),
            ok(json!({"messages":[{"id":"sent"}]})),
            summary("sent", ID, CREATED),
        ],
    );
    let SentLookup::Continue(progress) = client
        .reconcile_attempt(ID, &account(Gmail).email, Default::default())
        .unwrap()
    else {
        panic!("a shifted page cannot rule out delivery");
    };
    assert_eq!(progress.checked, ["other"]);
    assert_eq!(
        client.reconcile_attempt(
            ID,
            &account(Gmail).email,
            spoke_sync::SentSearch {
                progress: Some(&progress),
                gmail_history: None
            }
        ),
        Ok(SentLookup::Found("sent".into()))
    );
    script.done();
}

#[test]
fn thirty_two_missing_items_cannot_block_positive_proof_or_clear_the_retry() {
    for found in [false, true] {
        let mut ids: Vec<_> = (0..32).map(|n| json!({"id":format!("gone{n}")})).collect();
        ids.push(json!({"id":"later"}));
        let page = || ok(json!({"messages":ids}));
        let mut replies = vec![ok(json!({})), page()];
        replies.extend((0..32).map(|_| reply(404, "")));
        replies.extend([ok(json!({})), page()]);
        replies.extend((0..4).map(|_| reply(404, "")));
        replies.push(summary(
            "later",
            if found { ID } else { "other@paper.example" },
            CREATED,
        ));
        let (client, script) = Script::client(Gmail, replies);
        let SentLookup::Continue(p) = client
            .reconcile_attempt(ID, &account(Gmail).email, Default::default())
            .unwrap()
        else {
            panic!("need another page");
        };
        assert_eq!(p.unresolved.len(), 32);
        assert!(p.checked.is_empty());
        let result = client
            .reconcile_attempt(
                ID,
                &account(Gmail).email,
                spoke_sync::SentSearch {
                    progress: Some(&p),
                    gmail_history: None,
                },
            )
            .unwrap();
        match result {
            SentLookup::Found(item) if found => assert_eq!(item, "later"),
            SentLookup::Inconclusive(rest) if !found => {
                assert_eq!(rest.unresolved.len(), 32);
                assert_eq!(rest.unresolved[0], "gone4");
                assert_eq!(rest.checked, ["later"]);
            }
            _ => panic!("incomplete evidence cannot clear a retry"),
        }
        script.done();
    }
}

#[test]
fn a_sent_addition_deleted_before_lookup_is_not_a_clean_miss() {
    let (client, script) = Script::client(
        Gmail,
        vec![
            ok(json!({})),
            ok(json!({})),
            ok(
                json!({"historyId":"123","history":[{"id":"110","messagesAdded":[{"message":{"id":"gone"}}]}]}),
            ),
            reply(404, ""),
        ],
    );
    let SentLookup::Inconclusive(p) = client
        .reconcile_attempt(ID, &account(Gmail).email, anchored())
        .unwrap()
    else {
        panic!("a missing addition can still be the lost send");
    };
    assert_eq!(p.unresolved, ["gone"]);
    script.done();
}
