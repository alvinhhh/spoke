use super::*;
use spoke_sync::SentLookup;

#[test]
fn observation_requires_the_last_page_before_confirming_a_copy() {
    for path in ["mailFolders/sentitems/messages", "messages"] {
        let page = |n| {
            let items = if n == 1 { vec![graph_copy()] } else { vec![] };
            ok(json!({
                "value":items,
                "@odata.nextLink":format!("https://graph.microsoft.com/v1.0/me/{path}?$skip={n}")
            }))
        };
        for (pages, last, expected) in [
            (1, Some(reply(404, "")), Err(Error::Ambiguous)),
            (10, None, Err(Error::Ambiguous)),
            (9, Some(ok(json!({"value":[]}))), Ok(Some("m1".into()))),
        ] {
            let mut replies = vec![];
            if path == "messages" {
                replies.push(ok(json!({"value":[]})));
            }
            replies.extend((1..=pages).map(page));
            replies.extend(last);
            let (client, script) = Script::client(Graph, replies);
            assert_eq!(client.reconcile(ID), expected, "{path}, {pages} links");
            assert!(script.done().iter().all(|r| r.method() == Method::GET));
        }
    }
}

fn sent_copy(listed: bool, details: Vec<Result<Response>>) -> Result<SentLookup<Message>> {
    let mut replies = if listed {
        vec![ok(json!({"value":[graph_copy()]}))]
    } else {
        // No Message-ID hit. Check the original immutable draft ID.
        vec![ok(json!({"value":[]})), ok(json!({"value":[]}))]
    };
    replies.extend(details);
    let (client, script) = Script::client(Graph, replies);
    let result = client.sent_draft_copy(ID, &account(Graph).email, Some("m1"), Default::default());
    assert!(script.done().iter().all(|r| r.method() == Method::GET));
    result
}

#[test]
fn a_hidden_sent_copy_requires_review() {
    for listed in [false, true] {
        let mut item = graph_copy();
        item["parentFolderId"] = json!("deleted");
        let mut details = vec![ok(item)];
        for id in [
            "inbox", "archive", "trash", "sent", "drafts", "spam", "deleted",
        ] {
            details.push(ok(json!({"id":id})));
        }
        assert_eq!(sent_copy(listed, details), Err(Error::Ambiguous));
    }
}

#[test]
fn a_sent_copy_can_disappear_while_loading_its_content() {
    for listed in [false, true] {
        for (status, expected) in [(404, Error::Ambiguous), (503, Error::Server)] {
            let mut item = graph_copy();
            item["parentFolderId"] = json!("inbox-id");
            let details = vec![
                ok(item),
                ok(json!({"id":"inbox-id"})),
                reply(404, ""),    // MIME
                reply(status, ""), // fallback envelope
            ];
            assert_eq!(sent_copy(listed, details), Err(expected));
        }
    }
}

#[test]
fn a_missing_immutable_id_only_contradicts_a_prior_hit() {
    assert_eq!(sent_copy(true, vec![reply(404, "")]), Err(Error::Ambiguous));
    assert_eq!(
        sent_copy(false, vec![reply(404, "")]),
        Ok(SentLookup::Missing(Default::default()))
    );
}
