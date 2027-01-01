//! Bad records, transient failures, removals and coverage while reading mail.
mod support;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use spoke_model::{
    Message, Mutation, Page, Provider, Provider::Gmail, Provider::Graph, SendingApp,
};
use spoke_sync::{
    BODY_UNAVAILABLE, Client, Coverage, Error, Method, Request, Response, Result, Transport,
    body_unavailable,
};
use support::{BOTH, Respond, Script, account, body, ok, queries, reply};

const GOOD: &str = "From: Pat <pat@example.test>\r\nTo: me@example.test\r\nSubject: Good\r\nMessage-ID: <good@example.test>\r\n\r\nReadable";
const DELTA: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$deltatoken=1";
const WORK_DELTA: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/Work=/messages/delta?$deltatoken=1";
const NEXT: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/Work=/messages/delta?$skiptoken=1";

fn gmail(id: &str, raw: &str) -> Result<Response> {
    ok(
        json!({"id":id,"threadId":"thread","historyId":"9","internalDate":"5000","labelIds":["INBOX","UNREAD"],"raw":URL_SAFE_NO_PAD.encode(raw)}),
    )
}

fn gmail_metadata(id: &str) -> Result<Response> {
    ok(
        json!({"id":id,"threadId":"thread","historyId":"9","internalDate":"5000","labelIds":["INBOX","STARRED","Label_4"],"snippet":"not the whole text",
        "payload":{"headers":[
            {"name":"From","value":"Zoë Last <zoe@example.test>"},
            {"name":"Auto-Submitted","value":"auto-replied; x=y"},
            {"name":"to","value":"me@example.test, lee@example.test"},
            {"name":"CC","value":"ops@example.test"},
            {"name":"Bcc","value":"audit@example.test"},
            {"name":"Reply-To","value":"desk@example.test"},
            {"name":"Subject","value":"Résumé ✓\r\nBcc: injected@example.test"},
            {"name":"Message-Id","value":"<bad@example.test>"},
            {"name":"In-Reply-To","value":"<first@example.test>"},
            {"name":"References","value":"<first@example.test>"}]}}),
    )
}

fn item(id: &str, folder: &str) -> Value {
    json!({"id":id,"conversationId":"thread","parentFolderId":folder,"isRead":true,"flag":{"flagStatus":"flagged"},"categories":["Label_4"],"changeKey":"9","bccRecipients":[],"receivedDateTime":"1970-01-01T00:00:05Z","internetMessageId":"<bad@example.test>"})
}

fn person(name: &str, address: &str) -> Value {
    json!({"emailAddress":{"name":name,"address":address}})
}

fn graph_headers(id: &str) -> Value {
    json!({"id":id,"subject":"Résumé ✓","from":person("Zoë Last","zoe@example.test"),
        "internetMessageHeaders":[{"name":"auto-SUBMITTED","value":"auto-replied; x=y"}],
        "toRecipients":[person("Me","me@example.test"),person("Lee","lee@example.test")],
        "ccRecipients":[person("Ops","ops@example.test")],"replyTo":[person("Desk","desk@example.test")]})
}

fn graph_metadata(id: &str) -> Result<Response> {
    ok(graph_headers(id))
}

/// Answers the lookups of all system folders.
fn known_folders() -> Vec<Result<Response>> {
    ["In", "Arc", "Del", "Sent", "Dra", "Junk"]
        .map(|id| ok(json!({"id":id})))
        .into()
}

fn assert_placeholder(m: &Message) {
    assert!(body_unavailable(m));
    assert_eq!((m.body.as_str(), m.attachments.len()), ("", 0));
    assert_eq!(m.account_id, "work");
    assert_eq!((m.thread_id.as_str(), m.revision.as_str()), ("thread", "9"));
    assert_eq!((m.at, m.starred, m.unread), (5, true, false));
    assert_eq!(m.labels.last().unwrap(), BODY_UNAVAILABLE);
    assert!(m.labels.iter().any(|l| l == "Label_4"));
    assert_eq!(
        (m.from.as_str(), m.sender_name.as_str()),
        ("zoe@example.test", "Zoë Last")
    );
    assert_eq!(m.to, ["me@example.test", "lee@example.test"]);
    assert_eq!(m.cc, ["ops@example.test"]);
    assert_eq!(m.reply_to, "desk@example.test");
    assert!(m.subject.starts_with("Résumé ✓"));
    assert_eq!(m.internet_id, "bad@example.test");
}

/// Replies that no repetition of the request can improve.
fn unreadable() -> Vec<Result<Response>> {
    let coded = |code: &str| {
        json!({"error":{"code":"ErrorInternalServerError","innerError":{"code":code}}}).to_string()
    };
    vec![
        Err(Error::TooLarge),
        reply(400, ""),
        reply(413, ""),
        reply(500, coded("ErrorItemCorrupt")),
        reply(500, coded("ErrorMimeContentConversionFailed")),
    ]
}

#[test]
fn an_unreadable_gmail_message_does_not_stop_sync_or_search() {
    let mut cases = unreadable();
    for raw in [json!("%bad"), json!(""), Value::Null] {
        cases.push(ok(json!({"id":"bad","threadId":"thread","raw":raw})));
    }
    for (n, bad) in cases.into_iter().enumerate() {
        let list = json!({"messages":[{"id":"bad"},{"id":"good"}],"nextPageToken":"2"});
        let history = json!({"historyId":"12","history":[{"id":"9","messagesAdded":[{"message":{"id":"bad"}},{"message":{"id":"good"}}]}]});
        let mut replies = match n % 3 {
            0 => vec![ok(json!({"historyId":"7"})), ok(list)],
            1 => vec![ok(history)],
            _ => vec![ok(list)],
        };
        replies.extend([bad, gmail_metadata("bad"), gmail("good", GOOD)]);
        let (client, script) = Script::client(Gmail, replies);
        let page = match n % 3 {
            0 => client.backfill("all", None, 10).unwrap(),
            1 => client.changes("all", Some("8"), None, 10).unwrap(),
            _ => client.search("subject", None, 10).unwrap(),
        };
        let expected = [Some("7"), Some("12"), None][n % 3];
        assert_eq!(page.cursor.as_deref(), expected);
        assert_eq!(page.next.is_some(), n % 3 != 1);
        assert_placeholder(&page.messages[0]);
        assert!(page.messages[0].auto_submitted);
        assert!(!page.messages[1].auto_submitted);
        assert_eq!(page.messages[0].folder, "inbox");
        assert_eq!(page.messages[0].bcc, ["audit@example.test"]);
        assert_eq!(page.messages[0].in_reply_to, "first@example.test");
        assert_eq!(page.messages[1].body, "Readable");
        assert!(page.removed.is_empty());
        assert_eq!(Coverage::of(&page).unavailable, 1);
        let requests = script.done();
        let metadata = &requests[requests.len() - 2];
        assert_eq!(queries(metadata, "format"), ["metadata"]);
        assert!(queries(metadata, "metadataHeaders").contains(&"Subject".into()));
        assert!(queries(metadata, "metadataHeaders").contains(&"Auto-Submitted".into()));
    }
}

#[test]
fn an_unreadable_graph_message_does_not_stop_sync_or_search() {
    let mut cases = unreadable();
    cases.push(reply(200, ""));
    for (n, bad) in cases.into_iter().enumerate() {
        // Delta is read from the end. Search starts with the top result.
        let mut page = json!({"value":[item("bad","In"),item("good","In")]});
        let mut headers = graph_headers("bad");
        if n % 2 == 0 {
            page["@odata.deltaLink"] = json!(DELTA);
            headers["sender"] = person("Assistant", "assistant@example.test");
        } else {
            headers["sender"] = headers["from"].take();
        }
        let mut replies = vec![ok(page), ok(json!({"id":"In"}))];
        if n % 2 == 0 {
            replies.extend([reply(200, GOOD), bad, ok(headers)]);
        } else {
            replies.extend([bad, ok(headers), reply(200, GOOD)]);
        }
        let (client, script) = Script::client(Graph, replies);
        let page = if n % 2 == 0 {
            client.backfill("In", None, 10).unwrap()
        } else {
            client.search("subject", None, 10).unwrap()
        };
        assert_placeholder(&page.messages[0]);
        assert!(page.messages[0].auto_submitted);
        assert!(!page.messages[1].auto_submitted);
        assert_eq!(page.messages[0].folder, "inbox");
        assert_eq!(page.messages[1].body, "Readable");
        assert!(page.removed.is_empty());
        assert_eq!(page.cursor.as_deref(), (n % 2 == 0).then_some(DELTA));
        let requests = script.done();
        let (first, second, envelope) = if n % 2 == 0 {
            ("good", "bad", 4)
        } else {
            ("bad", "good", 3)
        };
        assert!(
            requests[2]
                .url()
                .path()
                .ends_with(&format!("/{first}/$value"))
        );
        assert!(
            requests[if n % 2 == 0 { 3 } else { 4 }]
                .url()
                .path()
                .ends_with(&format!("/{second}/$value"))
        );
        assert!(requests[envelope].url().path().ends_with("/bad"));
        assert!(
            queries(&requests[envelope], "$select")
                .iter()
                .any(|fields| fields.split(',').any(|f| f == "internetMessageHeaders"))
        );
    }
}

#[test]
fn placeholders_name_the_sending_app_only_from_one_safe_declaration() {
    let field = |name: &str, value: &str| json!({"name":name,"value":value});
    for (fields, expected) in [
        (
            vec![field("x-MAILER", "Microsoft Outlook 16.0")],
            Some(SendingApp::Outlook),
        ),
        (
            vec![field("User-Agent", "Claude/1.0")],
            Some(SendingApp::Claude),
        ),
        (
            vec![field(
                "User-Agent",
                "Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101\r\n Thunderbird/102.4.0",
            )],
            Some(SendingApp::Thunderbird),
        ),
        (vec![], None),
        (vec![field("Subject", "X-Mailer: Claude")], None),
        (vec![field("X-Mailer", "Example Mailer")], None),
        (vec![field("X-Mailer", "Microsoft\0Outlook")], None),
        (vec![field("X-Mailer", "Microsoft\nOutlook")], None),
        (
            vec![field("X-Mailer", "Claude\r\nAuto-Submitted: auto-replied")],
            None,
        ),
        (
            vec![field("X-Mailer", "Claude"), field("X-Mailer", "Claude")],
            None,
        ),
        (
            vec![field("X-Mailer", "Claude"), field("User-Agent", "Codex")],
            None,
        ),
        (
            vec![
                field("X-Mailer", "Claude"),
                json!({"name":"X-Mailer","value":null}),
            ],
            None,
        ),
    ] {
        for provider in BOTH {
            let refused = Err(Error::TooLarge);
            let replies = if provider == Gmail {
                let item = json!({"id":"bad","threadId":"thread","historyId":"9","internalDate":"5000",
                    "labelIds":["INBOX"],"payload":{"headers":fields}});
                vec![ok(json!({"messages":[{"id":"bad"}]})), refused, ok(item)]
            } else {
                vec![
                    ok(json!({"value":[item("bad","In")]})),
                    ok(json!({"id":"In"})),
                    refused,
                    ok(json!({"id":"bad","internetMessageHeaders":fields})),
                ]
            };
            let (client, script) = Script::client(provider, replies);
            let page = client.search("subject", None, 10).unwrap();
            let message = &page.messages[0];
            assert!(body_unavailable(message));
            assert_eq!(message.sent_with, expected, "{provider:?} {fields:?}");
            assert!(!message.auto_submitted);
            let requests = script.done();
            if provider == Gmail {
                let wanted = queries(&requests[2], "metadataHeaders");
                assert!(wanted.contains(&"X-Mailer".into()));
                assert!(wanted.contains(&"User-Agent".into()));
            }
        }
    }
}

#[test]
fn a_message_that_refuses_even_its_headers_keeps_its_listed_state() {
    let damaged = || reply(500, r#"{"error":{"code":"ErrorItemCorrupt"}}"#);
    let (client, script) = Script::client(
        Graph,
        vec![
            ok(json!({"value":[item("bad","In")]})),
            ok(json!({"id":"In"})),
            damaged(),
            damaged(),
        ],
    );
    let page = client.search("subject", None, 10).unwrap();
    let m = &page.messages[0];
    assert!(body_unavailable(m) && m.subject.is_empty());
    assert_eq!((m.id.as_str(), m.thread_id.as_str()), ("bad", "thread"));
    assert_eq!(m.internet_id, "bad@example.test");
    script.done();
}

#[test]
fn a_damaged_search_envelope_cannot_block_the_rest_of_a_resumed_page() {
    let damaged = || reply(500, r#"{"error":{"code":"ErrorItemCorrupt"}}"#);
    let (client, script) = Script::client(
        Graph,
        vec![
            ok(item("first", "In")),
            ok(json!({"id":"In"})),
            reply(200, GOOD),
            damaged(),
            ok(item("bad", "In")),
            damaged(),
            damaged(),
            ok(item("last", "In")),
            reply(200, GOOD),
        ],
    );
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let pass = client.for_search(&cancel);
    let (page, coverage) = pass
        .resume_search(&["first".into(), "bad".into(), "last".into()])
        .unwrap();
    assert!(!coverage.is_complete());
    assert!(pass.deferred_search_ids().is_empty());
    assert_eq!(
        page.messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["first", "bad", "last"]
    );
    assert_eq!(page.messages[0].body, "Readable");
    assert!(body_unavailable(&page.messages[1]));
    assert_eq!(page.messages[1].folder, "inbox");
    assert_eq!(page.messages[2].body, "Readable");
    let requests = script.done();
    for (position, headers) in [(3, true), (4, false)] {
        let req = &requests[position];
        assert!(req.url().path().ends_with("/bad"));
        assert_eq!(
            queries(req, "$select")[0].contains("internetMessageHeaders"),
            headers
        );
    }
}

#[test]
fn combined_search_reads_still_surface_backoff_and_auth_errors() {
    for (status, after, expect) in [
        (401, None, Error::Unauthorized),
        (403, None, Error::Forbidden),
        (429, None, Error::RateLimited { retry_after: 60 }),
        (503, Some(120), Error::RateLimited { retry_after: 120 }),
    ] {
        let mut response = reply(status, "").unwrap();
        response.retry_after = after;
        let (client, script) = Script::client(Graph, vec![Ok(response)]);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let pass = client.for_search(&cancel);
        assert!(matches!(pass.resume_search(&["bad".into()]), Err(e) if e == expect));
        assert!(pass.retry_search_ids().is_empty());
        script.done();
    }
}

#[test]
fn a_single_graph_item_without_a_retry_after_does_not_block_the_next_match() {
    let (client, script) = Script::client(
        Graph,
        vec![
            reply(503, ""),
            ok(item("last", "In")),
            ok(json!({"id":"In"})),
            reply(200, GOOD),
        ],
    );
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let pass = client.for_search(&cancel);
    let (page, _) = pass.resume_search(&["bad".into(), "last".into()]).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, "last");
    assert_eq!(pass.retry_search_ids(), ["bad"]);
    assert!(pass.deferred_search_ids().is_empty());
    script.done();
}

#[test]
fn transient_failures_fail_the_page_without_a_placeholder() {
    let failures = || {
        vec![
            (Err(Error::Offline), Error::Offline),
            (reply(401, ""), Error::Unauthorized),
            (reply(403, ""), Error::Forbidden),
            (reply(408, ""), Error::Server),
            (reply(409, ""), Error::Conflict),
            (reply(429, ""), Error::RateLimited { retry_after: 60 }),
            (reply(500, "not a document"), Error::Server),
            (
                reply(
                    500,
                    r#"{"error":{"code":"ErrorInternalServerTransientError"}}"#,
                ),
                Error::Server,
            ),
            (reply(503, ""), Error::Server),
        ]
    };
    for (failure, error) in failures() {
        let list = ok(json!({"messages":[{"id":"good"},{"id":"late"}]}));
        let (client, script) = Script::client(Gmail, vec![list, gmail("good", GOOD), failure]);
        assert_eq!(client.search("subject", None, 10), Err(error));
        script.done();
    }
    // A reply that was cut off says nothing about the message.
    let (client, script) = Script::client(Gmail, vec![reply(200, r#"{"id":"late","raw":"AA"#)]);
    assert_eq!(client.message("late"), Err(Error::Protocol));
    script.done();
    for (failure, error) in failures() {
        let page = ok(json!({"value":[item("late","In")],"@odata.deltaLink":DELTA}));
        let (client, script) = Script::client(Graph, vec![page, ok(json!({"id":"In"})), failure]);
        assert_eq!(client.changes("In", None, None, 10), Err(error));
        script.done();
    }
    // The same holds when only the metadata of a placeholder fails.
    for (failure, error) in failures() {
        let (client, script) = Script::client(Gmail, vec![Err(Error::TooLarge), failure]);
        assert_eq!(client.message("late"), Err(error));
        script.done();
    }
    for (failure, error) in failures() {
        let page = ok(json!({"value":[item("late","In")]}));
        let (client, script) = Script::client(
            Graph,
            vec![page, ok(json!({"id":"In"})), Err(Error::TooLarge), failure],
        );
        assert_eq!(client.search("subject", None, 10), Err(error));
        script.done();
    }
}

#[test]
fn failing_content_is_skipped_only_on_request_and_while_metadata_loads() {
    let failing = [
        Err(Error::Offline),
        reply(403, ""),
        reply(423, ""),
        reply(503, ""),
    ];
    for failure in failing {
        let list = ok(json!({"messages":[{"id":"bad"},{"id":"good"}]}));
        let (client, script) = Script::client(
            Gmail,
            vec![list, failure, gmail_metadata("bad"), gmail("good", GOOD)],
        );
        let page = client
            .skip_failing_content()
            .search("subject", None, 10)
            .unwrap();
        assert_placeholder(&page.messages[0]);
        assert_eq!(page.messages[1].body, "Readable");
        script.done();
    }
    let (client, script) = Script::client(
        Gmail,
        vec![
            Err(Error::Offline),
            Err(Error::Offline),
            Err(Error::WindowClosed),
            Err(Error::AccountMismatch),
            reply(401, ""),
            reply(429, ""),
            reply(404, ""),
        ],
    );
    let client = client.skip_failing_content();
    for error in [
        Error::Offline,
        Error::WindowClosed,
        Error::AccountMismatch,
        Error::Unauthorized,
        Error::RateLimited { retry_after: 60 },
        Error::NotFound,
    ] {
        assert_eq!(client.message("bad"), Err(error));
    }
    script.done();
    // Headers that fail as well leave the page failed.
    let page = ok(json!({"value":[item("bad","In")]}));
    let (client, script) = Script::client(
        Graph,
        vec![page, ok(json!({"id":"In"})), reply(503, ""), reply(503, "")],
    );
    let client = client.skip_failing_content();
    assert_eq!(client.search("subject", None, 10), Err(Error::Server));
    script.done();
}

#[test]
fn import_retry_defers_only_unreadable_ids_and_preserves_the_next_page() {
    for provider in BOTH {
        let listing = match provider {
            Gmail => vec![
                ok(json!({"historyId":"7"})),
                ok(
                    json!({"messages":[{"id":"bad"},{"id":"good"},{"id":"bad"}],"nextPageToken":"2"}),
                ),
            ],
            Graph => vec![
                ok(
                    json!({"value":[item("good","Work="),item("bad","Work=")],"@odata.nextLink":NEXT}),
                ),
                ok(json!({"id":"Work="})),
            ],
            _ => unreachable!(),
        };
        let mut replies = listing;
        replies.extend([reply(500, ""), reply(503, "")]);
        let folder = match provider {
            Gmail => {
                replies.extend([
                    gmail("good", GOOD),
                    ok(json!({"messages":[{"id":"last"}]})),
                    gmail("last", GOOD),
                ]);
                "all"
            }
            Graph => {
                replies.extend([
                    reply(200, GOOD),
                    ok(json!({"value":[{"id":"last"}],"@odata.deltaLink":WORK_DELTA})),
                    ok(item("last", "Work=")),
                    reply(200, GOOD),
                ]);
                "Work="
            }
            _ => unreachable!(),
        };
        let (mut client, script) = Script::client(provider, replies);
        client.set_content_retry(true);
        let page = client.backfill(folder, None, 10).unwrap();
        assert_eq!(page.deferred, ["bad"]);
        assert!(page.removed.is_empty());
        assert_eq!(page.messages.len(), 1);
        assert_eq!(page.messages[0].id, "good");
        assert_eq!(Coverage::of(&page).unavailable, 1);
        assert!(page.next.is_some());
        client.set_content_retry(false);
        let last = client.backfill(folder, page.next.as_deref(), 10).unwrap();
        assert_eq!(last.messages[0].id, "last");
        assert!(last.deferred.is_empty() && last.next.is_none());
        assert_eq!(
            last.cursor.as_deref(),
            Some(if provider == Gmail { "7" } else { WORK_DELTA })
        );
        script.done();
    }
}

#[test]
fn import_retry_gives_an_outage_extra_attempts_then_preserves_the_listed_ids() {
    for provider in BOTH {
        for (count, failures) in [(1, 2), (2, 2), (2, 3), (2, 4)] {
            let ids = &["bad", "other"][..count];
            let mut replies = if provider == Gmail {
                let entries: Vec<_> = ids.iter().map(|id| json!({"message":{"id":id}})).collect();
                vec![ok(
                    json!({"historyId":"11","history":[{"id":"10","messagesAdded":entries}]}),
                )]
            } else {
                let entries: Vec<_> = ids.iter().map(|id| item(id, "In")).collect();
                vec![
                    ok(json!({"value":entries,"@odata.deltaLink":DELTA})),
                    ok(json!({"id":"In"})),
                ]
            };
            for _ in ids {
                replies.extend([reply(500, ""), reply(503, "")]);
            }
            let (client, script) = Script::client(provider, replies);
            let mut client = client;
            client.set_import_attempt(failures);
            let result = if provider == Gmail {
                client.changes("all", Some("9"), None, 10)
            } else {
                client.changes("In", None, None, 10)
            };
            if count == 1 || failures >= 4 {
                let page = result.unwrap();
                let mut deferred = page.deferred;
                deferred.sort();
                assert_eq!(deferred, ids);
                assert!(page.messages.is_empty() && page.removed.is_empty());
                assert_eq!(
                    page.cursor.as_deref(),
                    Some(if provider == Gmail { "11" } else { DELTA })
                );
            } else {
                assert_eq!(result, Err(Error::Server));
            }
            script.done();
        }
    }
}

#[test]
fn repeated_item_refusals_do_not_pin_verified_siblings_or_hide_connection_loss() {
    for provider in BOTH {
        for reason in [Error::Offline, Error::Forbidden] {
            for (sibling, probe) in [
                (true, None),
                (false, None),
                (false, Some(Error::Offline)),
                (false, Some(Error::Unauthorized)),
                (false, Some(Error::RateLimited { retry_after: 90 })),
            ] {
                let mut replies = if provider == Gmail {
                    let mut ids = vec![json!({"id":"bad"})];
                    if sibling {
                        ids.push(json!({"id":"good"}));
                    }
                    vec![ok(json!({"historyId":"7"})), ok(json!({"messages":ids}))]
                } else {
                    let mut entries = vec![item("bad", "In")];
                    if sibling {
                        entries.insert(0, item("good", "In"));
                    }
                    vec![
                        ok(json!({"value":entries,"@odata.deltaLink":DELTA})),
                        ok(json!({"id":"In"})),
                    ]
                };
                replies.extend([
                    Err(reason),
                    if sibling { reply(503, "") } else { Err(reason) },
                ]);
                replies.push(if sibling {
                    if provider == Gmail {
                        gmail("good", GOOD)
                    } else {
                        reply(200, GOOD)
                    }
                } else if let Some(error) = probe {
                    Err(error)
                } else if provider == Gmail {
                    ok(json!({"emailAddress":"me@example.test"}))
                } else {
                    ok(json!({"id":"subject","mail":"me@example.test"}))
                });
                let (mut client, script) = Script::client(provider, replies);
                client.set_import_attempt(4);
                let folder = if provider == Gmail { "all" } else { "In" };
                let result = client.backfill(folder, None, 10);
                if let Some(error) = probe {
                    assert_eq!(result, Err(error));
                } else {
                    let page = result.unwrap();
                    assert_eq!(page.deferred, ["bad"]);
                    assert!(page.removed.is_empty());
                    assert_eq!(page.messages.len(), usize::from(sibling));
                    if sibling {
                        assert_eq!(page.messages[0].id, "good");
                    }
                    assert!(page.cursor.is_some());
                }
                script.done();
            }
        }
    }
}

#[test]
fn import_retry_requires_an_envelope_and_a_verified_folder() {
    let damaged = || reply(500, r#"{"error":{"code":"ErrorItemCorrupt"}}"#);
    let listing = || ok(json!({"value":[item("bad","In")],"@odata.deltaLink":DELTA}));
    let (mut client, script) = Script::client(
        Graph,
        vec![
            listing(),
            ok(json!({"id":"In"})),
            damaged(),
            damaged(),
            listing(),
            damaged(),
            damaged(),
        ],
    );
    assert_eq!(client.backfill("In", None, 10), Err(Error::Server));
    client.set_content_retry(true);
    let page = client.backfill("In", None, 10).unwrap();
    assert_eq!(page.deferred, ["bad"]);
    assert!(page.messages.is_empty() && page.removed.is_empty());
    script.done();

    let (client, script) = Script::client(Graph, vec![listing(), reply(500, "")]);
    assert_eq!(
        client.skip_failing_content().backfill("In", None, 10),
        Err(Error::Server)
    );
    script.done();
}

#[test]
fn import_retry_does_not_treat_a_possible_graph_move_as_a_deletion() {
    let (client, script) = Script::client(Graph, vec![removed_item(), reply(503, "")]);
    let page = client
        .skip_failing_content()
        .changes("Work=", None, None, 10)
        .unwrap();
    assert_eq!(page.deferred, ["m"]);
    assert_eq!(page.cursor.as_deref(), Some(WORK_DELTA));
    assert!(page.messages.is_empty() && page.removed.is_empty());
    assert!(script.done()[1].url().path().ends_with("/messages/m"));
}

#[test]
fn import_retry_accepts_verified_headers_after_a_body_timeout_or_refusal() {
    for provider in BOTH {
        for reason in [Error::Offline, Error::Forbidden] {
            let mut replies = if provider == Gmail {
                vec![
                    ok(json!({"historyId":"7"})),
                    ok(json!({"messages":[{"id":"bad"},{"id":"good"}]})),
                    Err(reason),
                    gmail_metadata("bad"),
                    gmail("good", GOOD),
                ]
            } else {
                vec![
                    ok(
                        json!({"value":[item("good","In"),item("bad","In")],"@odata.deltaLink":DELTA}),
                    ),
                    ok(json!({"id":"In"})),
                    Err(reason),
                    graph_metadata("bad"),
                    reply(200, GOOD),
                ]
            };
            if provider == Graph {
                replies.push(ok(item("bad", "In")));
            }
            replies.push(Err(reason));
            replies.push(if provider == Gmail {
                gmail_metadata("bad")
            } else {
                graph_metadata("bad")
            });
            let (client, script) = Script::client(provider, replies);
            let client = client.skip_failing_content();
            let folder = if provider == Gmail { "all" } else { "In" };
            let page = client.backfill(folder, None, 10).unwrap();
            assert!(page.deferred.is_empty() && page.removed.is_empty());
            assert_eq!(page.messages.len(), 2);
            assert_placeholder(page.messages.iter().find(|m| m.id == "bad").unwrap());
            assert_eq!(
                page.messages.iter().find(|m| m.id == "good").unwrap().body,
                "Readable"
            );
            assert_placeholder(&client.recheck_message("bad").unwrap());
            script.done();
        }
    }
}

fn recheck_state(provider: Provider) -> Vec<Result<Response>> {
    if provider == Graph {
        vec![ok(item("bad", "In")), ok(json!({"id":"In"}))]
    } else {
        vec![]
    }
}

#[test]
fn recheck_uses_verified_headers_without_enabling_import_retry() {
    for provider in BOTH {
        for error in [
            Error::Server,
            Error::Offline,
            Error::Forbidden,
            Error::Protocol,
            Error::Invalid,
            Error::TooLarge,
        ] {
            let mut replies = recheck_state(provider);
            replies.push(Err(error));
            replies.push(if provider == Gmail {
                gmail_metadata("bad")
            } else {
                graph_metadata("bad")
            });
            let (client, script) = Script::client(provider, replies);
            let message = client.recheck_message("bad").unwrap();
            assert_placeholder(&message);
            assert_eq!(message.id, "bad");
            assert_eq!(message.folder, "inbox");
            let requests = script.done();
            if provider == Gmail {
                assert_eq!(queries(&requests[0], "format"), ["raw"]);
                assert_eq!(queries(&requests[1], "format"), ["metadata"]);
            } else {
                assert!(requests[2].url().path().ends_with("/messages/bad/$value"));
                assert!(queries(&requests[3], "$select")[0].contains("subject"));
            }
        }
    }
}

#[test]
fn recheck_preserves_access_errors_and_requires_matching_metadata() {
    for provider in BOTH {
        for error in [
            Error::Unauthorized,
            Error::RateLimited { retry_after: 120 },
            Error::Certificate,
            Error::WindowClosed,
            Error::AccountMismatch,
        ] {
            for metadata in [false, true] {
                let mut replies = recheck_state(provider);
                if metadata {
                    replies.push(Err(Error::Offline));
                }
                replies.push(match (provider, error) {
                    (Gmail, Error::RateLimited { retry_after }) => Ok(Response {
                        status: 403,
                        retry_after: Some(retry_after),
                        body: br#"{"error":{"errors":[{"reason":"quotaExceeded"}]}}"#.to_vec(),
                    }),
                    _ => Err(error),
                });
                let (client, script) = Script::client(provider, replies);
                assert_eq!(client.recheck_message("bad"), Err(error));
                script.done();
            }
        }
        let mut replies = recheck_state(provider);
        replies.push(Err(Error::Server));
        replies.push(if provider == Gmail {
            gmail_metadata("other")
        } else {
            graph_metadata("other")
        });
        let (client, script) = Script::client(provider, replies);
        assert_eq!(client.recheck_message("bad"), Err(Error::Protocol));
        script.done();
    }
}

#[test]
fn gmail_recheck_never_retries_metadata_after_a_damaged_reply() {
    let (client, script) = Script::client(
        Gmail,
        vec![
            reply(200, "{"),
            gmail_metadata("bad"),
            ok(json!({"id":"bad","raw":URL_SAFE_NO_PAD.encode(GOOD)})),
            gmail_metadata("bad"),
            reply(503, ""),
            reply(200, "{"),
            gmail("other", GOOD),
            gmail("bad", GOOD),
        ],
    );
    assert_placeholder(&client.recheck_message("bad").unwrap());
    assert_placeholder(&client.recheck_message("bad").unwrap());
    assert_eq!(client.recheck_message("bad"), Err(Error::Protocol));
    assert_eq!(client.recheck_message("bad"), Err(Error::Protocol));
    assert_eq!(client.recheck_message("bad").unwrap().body, "Readable");
    script.done();
}

#[test]
fn import_retry_rechecks_graph_content_without_inventing_headers_or_deletions() {
    let (client, script) = Script::client(
        Graph,
        vec![
            ok(item("bad", "In")),
            ok(json!({"id":"In"})),
            reply(413, ""),
            reply(413, ""),
            ok(item("bad", "In")),
            reply(404, ""),
            graph_metadata("bad"),
            ok(item("bad", "In")),
            reply(200, GOOD),
        ],
    );
    let client = client.skip_failing_content();
    assert_eq!(client.recheck_message("bad"), Err(Error::TooLarge));
    assert_placeholder(&client.recheck_message("bad").unwrap());
    assert_eq!(client.recheck_message("bad").unwrap().body, "Readable");
    script.done();
}

#[test]
fn import_retry_does_not_defer_access_failures_backoff_or_wrong_identity() {
    for provider in BOTH {
        for error in [
            Error::Unauthorized,
            Error::Forbidden,
            Error::Offline,
            Error::WindowClosed,
            Error::RateLimited { retry_after: 120 },
            Error::AccountMismatch,
            Error::Certificate,
            Error::Protocol,
        ] {
            for metadata in [false, true] {
                if error == Error::Protocol && !metadata {
                    continue;
                }
                let mut replies = if provider == Gmail {
                    vec![
                        ok(json!({"historyId":"7"})),
                        ok(json!({"messages":[{"id":"bad"}]})),
                    ]
                } else {
                    vec![
                        ok(json!({"value":[item("bad","In")],"@odata.deltaLink":DELTA})),
                        ok(json!({"id":"In"})),
                    ]
                };
                if metadata {
                    replies.push(reply(500, ""));
                }
                replies.push(match error {
                    Error::Protocol => ok(json!({"id":"other"})),
                    Error::RateLimited { retry_after } => Ok(Response {
                        status: 503,
                        retry_after: Some(retry_after),
                        body: vec![],
                    }),
                    _ => Err(error),
                });
                if matches!(error, Error::Offline | Error::Forbidden) && !metadata {
                    replies.push(reply(503, ""));
                }
                let (client, script) = Script::client(provider, replies);
                let folder = if provider == Gmail { "all" } else { "In" };
                assert_eq!(
                    client.skip_failing_content().backfill(folder, None, 10),
                    Err(error)
                );
                script.done();
            }
        }
    }
}

#[test]
fn only_a_missing_message_is_removed() {
    // `Expired` would make the caller restart the whole stream.
    for status in [404, 410] {
        let history = json!({"historyId":"12","history":[{"id":"9","messagesDeleted":[{"message":{"id":"gone"}}]}]});
        let (client, script) = Script::client(Gmail, vec![ok(history), reply(status, "")]);
        let page = client.changes("all", Some("8"), None, 10).unwrap();
        assert_eq!(
            (page.removed, page.messages.len()),
            (vec!["gone".into()], 0)
        );
        script.done();
        // It can also disappear between the two requests.
        let replies = vec![Err(Error::TooLarge), reply(status, "")];
        let (client, script) = Script::client(Gmail, replies);
        assert_eq!(client.message("gone"), Err(Error::NotFound));
        script.done();
        let page = json!({"value":[item("gone","In"),item("bad","In")],"@odata.deltaLink":DELTA});
        let (client, script) = Script::client(
            Graph,
            vec![
                ok(page),
                ok(json!({"id":"In"})),
                // Missing content while the message itself can still be read.
                reply(status, ""),
                graph_metadata("bad"),
                reply(status, ""),
                reply(status, ""),
            ],
        );
        let page = client.changes("In", None, None, 10).unwrap();
        assert_eq!(page.removed, ["gone"]);
        assert_eq!(page.messages.len(), 1);
        assert_placeholder(&page.messages[0]);
        script.done();
    }
}

/// The state in such an entry, if there is any, belongs to the old folder.
fn removed_item() -> Result<Response> {
    let mut entry = item("m", "In");
    entry["@removed"] = json!({"reason":"deleted"});
    ok(json!({"value":[entry],"@odata.deltaLink":WORK_DELTA}))
}

#[test]
fn deleted_graph_mail_is_removed_although_its_id_still_works() {
    let recoverable = || ok(json!({"id":"Deletions","parentFolderId":"Dumpster"}));
    // Emptied from Deleted Items, purged beside it, and in a folder that is gone.
    let cases = [
        ("Deletions", vec![recoverable()]),
        (
            "Purges",
            vec![
                recoverable(),
                ok(json!({"id":"Purges","parentFolderId":"Dumpster"})),
            ],
        ),
        ("Lost", vec![recoverable(), reply(404, "")]),
    ];
    for (folder, lookups) in cases {
        let mut replies = vec![removed_item(), ok(item("m", folder))];
        replies.extend(known_folders());
        replies.extend(lookups);
        // The answer is remembered for the next message.
        replies.extend([removed_item(), ok(item("m", folder))]);
        let (client, script) = Script::client(Graph, replies);
        for _ in 0..2 {
            let page = client.changes("Work=", None, None, 10).unwrap();
            assert_eq!((page.removed, page.messages.len()), (vec!["m".into()], 0));
        }
        // No content is downloaded for deleted mail.
        let requests = script.done();
        assert!(!requests.iter().any(|r| r.url().path().contains("$value")));
        assert!(
            requests
                .iter()
                .any(|r| r.url().path().ends_with("/recoverableitemsdeletions"))
        );
    }
}

#[test]
fn moved_graph_mail_stays_when_its_folder_is_visible_or_unknown() {
    let visible = vec![
        ok(json!({"id":"Deletions","parentFolderId":"Dumpster"})),
        ok(json!({"id":"Projects","parentFolderId":"Root"})),
    ];
    let cases = [
        visible,
        // Unknown parents are not the same parent.
        vec![ok(json!({"id":"Deletions"})), ok(json!({"id":"Projects"}))],
        vec![
            ok(json!({"id":"Deletions","parentFolderId":"Dumpster"})),
            reply(403, ""),
        ],
        vec![reply(403, "")],
        vec![reply(404, "")],
        vec![reply(400, "")],
    ];
    for lookups in cases {
        let mut replies = vec![removed_item(), ok(item("m", "Projects"))];
        replies.extend(known_folders());
        replies.extend(lookups);
        replies.push(reply(200, GOOD));
        let (client, script) = Script::client(Graph, replies);
        let page = client.changes("Work=", None, None, 10).unwrap();
        assert!(page.removed.is_empty());
        assert_eq!(page.messages[0].folder, "Projects");
        script.done();
    }
    // An interrupted lookup decides nothing.
    let mut replies = vec![removed_item(), ok(item("m", "Projects"))];
    replies.extend(known_folders());
    replies.push(Err(Error::Offline));
    let (client, script) = Script::client(Graph, replies);
    assert_eq!(client.changes("Work=", None, None, 10), Err(Error::Offline));
    script.done();
}

#[test]
fn a_message_moved_back_into_the_synced_folder_needs_no_lookup() {
    let mut replies = vec![removed_item(), ok(item("m", "Work="))];
    replies.extend(known_folders());
    replies.push(reply(200, GOOD));
    let (client, script) = Script::client(Graph, replies);
    let page = client.changes("Work=", None, None, 10).unwrap();
    assert_eq!(page.messages[0].folder, "Work=");
    script.done();
}

#[test]
fn unset_graph_properties_and_reserved_labels_are_harmless() {
    let mut unset = item("m", "In");
    for key in ["conversationId", "isRead", "flag", "categories"] {
        unset[key] = Value::Null;
    }
    unset["receivedDateTime"] = json!("0001-01-01T00:00:00Z");
    let mut labelled = item("n", "In");
    labelled["categories"] = json!([BODY_UNAVAILABLE, "Work"]);
    labelled["bccRecipients"] = json!([person("Audit", "audit@example.test")]);
    let (client, script) = Script::client(
        Graph,
        vec![
            ok(json!({"value":[unset,labelled]})),
            ok(json!({"id":"In"})),
            reply(200, format!("Bcc: kept@example.test\r\n{GOOD}")),
            reply(200, GOOD),
        ],
    );
    let page = client.search("subject", None, 10).unwrap();
    let m = &page.messages[0];
    assert_eq!((m.thread_id.as_str(), m.at), ("m", 0));
    assert!(!m.unread && !m.starred && m.labels.is_empty());
    assert_eq!(m.bcc, ["kept@example.test"]);
    let m = &page.messages[1];
    assert_eq!(m.labels, ["Work"]);
    assert_eq!(m.bcc, ["audit@example.test"]);
    assert!(Coverage::of(&page).is_complete());
    for provider in BOTH {
        let (client, script) = Script::client(provider, vec![]);
        let label = Mutation::Label {
            label: BODY_UNAVAILABLE.into(),
            value: true,
        };
        assert_eq!(client.mutate("m", &label), Err(Error::Invalid));
        script.done();
    }
    script.done();
}

#[test]
fn odd_folders_do_not_stop_discovery() {
    let list = json!({"value":[
        {"id":"In","displayName":"Inbox","childFolderCount":0},
        {"id":"Found","displayName":"Unread","childFolderCount":0,"@odata.type":"#microsoft.graph.mailSearchFolder"},
        {"id":"Nameless","displayName":null,"childFolderCount":null}]});
    let mut replies = vec![ok(list)];
    replies.extend(known_folders());
    replies.push(ok(json!({"value":[]})));
    // A label can also be set on mail that has no categories yet.
    replies.push(ok(
        json!({"id":"m","categories":null,"@odata.etag":"W/\"v1\""}),
    ));
    replies.push(reply(200, "{}"));
    let (client, script) = Script::client(Graph, replies);
    let folders = client.folders().unwrap();
    let shown: Vec<_> = folders
        .iter()
        .map(|f| (f.id.as_str(), f.name.as_str()))
        .collect();
    assert_eq!(shown, [("inbox", "Inbox"), ("Nameless", "Nameless")]);
    let label = Mutation::Label {
        label: "Work".into(),
        value: true,
    };
    client.mutate("m", &label).unwrap();
    let requests = script.done();
    assert_eq!(body(&requests[9]), json!({"categories":["Work"]}));
}

#[test]
fn a_partial_graph_item_is_loaded_again_before_use() {
    let mut partial = item("m", "In");
    partial.as_object_mut().unwrap().remove("bccRecipients");
    let mut current = item("m", "In");
    current["bccRecipients"] = json!([person("Audit", "audit@example.test")]);
    let (client, script) = Script::client(
        Graph,
        vec![
            ok(json!({"value":[partial]})),
            ok(current),
            ok(json!({"id":"In"})),
            reply(200, GOOD),
            // Nothing sensible can be built from a reply without the state.
            ok(json!({"value":[{"id":"m"}]})),
            ok(json!({"id":"m","parentFolderId":"In"})),
            reply(200, GOOD),
        ],
    );
    let page = client.search("subject", None, 10).unwrap();
    assert_eq!(page.messages[0].bcc, ["audit@example.test"]);
    assert_eq!(client.search("subject", None, 10), Err(Error::Protocol));
    assert!(queries(&script.done()[1], "$select")[0].contains("bccRecipients"));
}

/// A mailbox where every search page holds `size` results and `total` are returned.
fn results(total: usize) -> impl Fn(&Request) -> Result<Response> + Send + Sync {
    move |r| {
        let path = r.url().path();
        if path.ends_with("/me") {
            return ok(json!({"id":"subject","mail":"me@example.test"}));
        }
        if path.ends_with("$value") {
            return reply(200, GOOD);
        }
        if path.contains("mailFolders") {
            return ok(json!({"id":"In"}));
        }
        if let Some(id) = path.strip_prefix("/v1.0/me/messages/") {
            return ok(item(id, "In"));
        }
        let skip = queries(r, "$skip").pop().map_or(0, |n| n.parse().unwrap());
        // The first message is listed twice.
        let ids = (skip..total.min(skip + 100)).map(|n| n.max(1));
        let value: Vec<_> = ids.map(|n| item(&format!("m{n}"), "In")).collect();
        let mut page = json!({"value":value});
        if skip + 100 < total {
            page["@odata.nextLink"] = json!(format!(
                "https://graph.microsoft.com/v1.0/me/messages?$search=x&$skip={}",
                skip + 100
            ));
        }
        ok(page)
    }
}

fn search_all(client: &Client<impl Transport>, mut next: Option<String>) -> (usize, Coverage) {
    let mut seen = 0;
    loop {
        let (page, coverage) = client
            .search_with_coverage("subject", next.as_deref(), 100)
            .unwrap();
        seen += page.messages.len();
        next = page.next;
        if next.is_none() {
            return (seen, coverage);
        }
        assert!(!coverage.limited, "decided before the last page");
    }
}

#[test]
fn a_search_that_ends_at_the_graph_limit_is_not_complete() {
    for (total, limited) in [
        (0, false),
        (250, false),
        (999, false),
        (1000, true),
        // More than documented. Nothing is known about the end of such a search.
        (1200, true),
    ] {
        let transport = Respond(results(total));
        let client = Client::with_transport(account(Graph), transport).unwrap();
        let (seen, coverage) = search_all(&client, None);
        let distinct = total - usize::from(total > 1);
        assert_eq!((seen, coverage.limited), (distinct, limited));
        assert_eq!(coverage.is_complete(), !limited);
        // A stored link from before counting began cannot prove completeness.
        let link = "https://graph.microsoft.com/v1.0/me/messages?$search=x&$skip=900";
        let (_, coverage) = search_all(&client, Some(link.into()));
        assert!(coverage.limited);
    }
}

#[test]
fn search_coverage_counts_placeholders_and_gmail_has_no_fixed_limit() {
    let list = json!({"messages":[{"id":"bad"},{"id":"good"}]});
    let (client, script) = Script::client(
        Gmail,
        vec![
            ok(list),
            Err(Error::TooLarge),
            gmail_metadata("bad"),
            gmail("good", GOOD),
        ],
    );
    let (page, coverage) = client.search_with_coverage("subject", None, 10).unwrap();
    assert_eq!(page.messages.len(), 2);
    assert_eq!((coverage.unavailable, coverage.limited), (1, false));
    assert!(!coverage.is_complete());
    script.done();
}

#[test]
fn pages_that_lead_to_themselves_are_refused() {
    let search = "https://graph.microsoft.com/v1.0/me/messages?$skip=20";
    let repeated = json!({"value":[],"@odata.nextLink":search});
    let (client, script) = Script::client(Graph, vec![ok(repeated.clone()), ok(repeated)]);
    let next = client.search("subject", None, 10).unwrap().next;
    assert_eq!(
        client.search("subject", next.as_deref(), 10),
        Err(Error::Protocol)
    );
    script.done();
    let repeated = || ok(json!({"value":[],"@odata.nextLink":NEXT}));
    let (client, script) = Script::client(Graph, vec![repeated(), repeated()]);
    let next = client.changes("Work=", None, None, 10).unwrap().next;
    assert_eq!(
        client.changes("Work=", None, next.as_deref(), 10),
        Err(Error::Protocol)
    );
    script.done();
    let folders = "https://graph.microsoft.com/v1.0/me/mailFolders?$skip=1";
    let repeated = || ok(json!({"value":[],"@odata.nextLink":folders}));
    let (client, script) = Script::client(Graph, vec![repeated(), repeated()]);
    assert!(client.folders().is_err());
    script.done();

    let repeated = || ok(json!({"nextPageToken":"same"}));
    let anchored = || ok(json!({"historyId":"7","nextPageToken":"same"}));
    type Read = fn(&Client<Script>, Option<&str>) -> Result<Page>;
    let reads: [(Read, Vec<Result<Response>>); 3] = [
        (
            |c, next| c.backfill("all", next, 10),
            vec![ok(json!({"historyId":"7"})), repeated(), repeated()],
        ),
        (
            |c, next| c.changes("all", Some("7"), next, 10),
            vec![anchored(), anchored()],
        ),
        (
            |c, next| c.search("subject", next, 10),
            vec![repeated(), repeated()],
        ),
    ];
    for (read, replies) in reads {
        let (client, script) = Script::client(Gmail, replies);
        let next = read(&client, None).unwrap().next;
        assert_eq!(read(&client, next.as_deref()), Err(Error::Protocol));
        script.done();
    }
}

#[test]
fn gmail_labels_decide_the_folder_and_sent_mail_can_leave_the_trash() {
    let with = |labels: Value| {
        let mut message = json!({"id":"m","threadId":"thread","historyId":"9","raw":URL_SAFE_NO_PAD.encode(GOOD)});
        if !labels.is_null() {
            message["labelIds"] = labels;
        }
        ok(message)
    };
    let cases = [
        (Value::Null, "archive"),
        (json!([]), "archive"),
        (json!(["Label_1", "UNREAD"]), "archive"),
        (json!(["SENT"]), "sent"),
        (json!(["SENT", "INBOX"]), "inbox"),
        (json!(["SENT", "TRASH"]), "trash"),
        (json!(["DRAFT"]), "drafts"),
        (json!(["SPAM", "UNREAD"]), "spam"),
    ];
    for (labels, folder) in cases {
        let (client, script) = Script::client(Gmail, vec![with(labels)]);
        assert_eq!(client.message("m").unwrap().folder, folder);
        script.done();
    }
    // Undoing a deletion moves a user's own replies back to Sent.
    let (client, script) = Script::client(
        Gmail,
        vec![
            ok(json!({"id":"m","labelIds":["SENT","TRASH"]})),
            reply(200, "{}"),
            ok(json!({"id":"m","labelIds":["INBOX"]})),
        ],
    );
    let to = |folder: &str| Mutation::Move {
        folder: folder.into(),
    };
    client.mutate("m", &to("sent")).unwrap();
    assert_eq!(client.mutate("m", &to("sent")), Err(Error::Unsupported));
    assert_eq!(client.mutate("m", &to("drafts")), Err(Error::Unsupported));
    let requests = script.done();
    assert_eq!(requests[1].method(), Method::POST);
    assert_eq!(
        body(&requests[1]),
        json!({"addLabelIds":[],"removeLabelIds":["TRASH","SPAM","INBOX"]})
    );
}

#[test]
fn replies_about_another_message_are_refused() {
    let listed = || vec![ok(item("m", "In")), ok(json!({"id":"In"}))];
    let mut headers = listed();
    headers.extend([Err(Error::TooLarge), graph_metadata("other")]);
    for (provider, replies) in [
        (Gmail, vec![gmail("other", GOOD)]),
        (Gmail, vec![Err(Error::TooLarge), gmail_metadata("other")]),
        (Graph, vec![ok(item("other", "In"))]),
        (Graph, headers),
    ] {
        let (client, script) = Script::client(provider, replies);
        assert_eq!(client.message("m"), Err(Error::Protocol));
        script.done();
    }
}

#[test]
fn a_page_with_too_much_content_keeps_every_message() {
    // Each body is admissible individually. Four together exceed a page.
    let full = spoke_model::MAX_BODY_BYTES;
    let large = format!("Subject: Large\r\n\r\n{}", "x".repeat(full));
    let ids = ["a", "b", "c", "d", "e"];
    let page = json!({"value":ids.map(|id| item(id, "In")),"@odata.deltaLink":DELTA});
    let mut replies = vec![ok(page), ok(json!({"id":"In"}))];
    // The last entry is read first.
    replies.extend([GOOD, &large, &large, &large, &large].map(|mail| reply(200, mail)));
    let (client, script) = Script::client(Graph, replies);
    let page = client.changes("In", None, None, 10).unwrap();
    script.done();
    let shown: Vec<_> = page
        .messages
        .iter()
        .map(|m| (m.id.as_str(), m.subject.as_str(), m.body.len()))
        .collect();
    let expected = [
        ("a", "Large", 0),
        ("b", "Large", full),
        ("c", "Large", full),
        ("d", "Large", full),
        ("e", "Good", 8),
    ];
    assert_eq!(shown, expected);
    assert_eq!(Coverage::of(&page).unavailable, 1);
    assert_eq!(page.cursor.as_deref(), Some(DELTA));
}

#[test]
fn placeholders_can_be_completed_later() {
    for provider in BOTH {
        let replies = match provider {
            Provider::Imap | Provider::Pop3 => unreachable!("HTTP provider fixture"),
            Provider::Gmail => vec![Err(Error::TooLarge), gmail_metadata("m"), gmail("m", GOOD)],
            Provider::Graph => vec![
                ok(item("m", "In")),
                ok(json!({"id":"In"})),
                Err(Error::TooLarge),
                graph_metadata("m"),
                ok(item("m", "In")),
                reply(200, GOOD),
            ],
        };
        let (client, script) = Script::client(provider, replies);
        assert_placeholder(&client.message("m").unwrap());
        let complete = client.message("m").unwrap();
        assert!(!body_unavailable(&complete));
        assert_eq!(complete.body, "Readable");
        script.done();
    }
}
