//! Synthetic body reads. No network or wall-clock ordering assumptions.
mod support;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use spoke_model::{Page, Provider, Provider::Graph};
use spoke_sync::{Client, Error, Method, Request, Response, Result, Transport};
use std::{
    sync::{Arc, Condvar, Mutex, atomic::AtomicBool},
    thread::{self, ThreadId},
    time::Duration,
};
use support::{BOTH, account, ok, queries, reply};

const NEXT: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$skiptoken=more";
const DELTA: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$deltatoken=done";
const IDS: [&str; 7] = ["a", "b", "c", "d", "e", "f", "g"];

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Paged,
    Missing,
    Throttled,
    BothThrottled,
    Interrupted,
    Retry,
    Unauthorized,
    Search,
    Unreadable,
}

#[derive(Default)]
struct Reads {
    active: usize,
    finished: String,
    checked_missing: bool,
}

struct Offline {
    case: Case,
    caller: ThreadId,
    reads: Arc<Mutex<Reads>>,
    ready: Condvar,
}

impl Offline {
    fn finish(&self, id: &str) {
        let mut reads = self.reads.lock().unwrap();
        if matches!(self.case, Case::Search | Case::Retry) {
            assert_eq!(thread::current().id(), self.caller);
            reads.finished.push_str(id);
            return;
        }

        // Both reads must enter before the second can return. The first
        // waits for the second to finish, whichever thread arrived first.
        let pair = IDS.chunks(2).nth(reads.finished.len() / 2).unwrap();
        assert!(pair.contains(&id), "unexpected read {id} during {pair:?}");
        reads.active += 1;
        assert!(reads.active <= 2);
        self.ready.notify_all();
        if let [first, second] = pair {
            let (guard, timeout) = self
                .ready
                .wait_timeout_while(reads, Duration::from_secs(2), |r| {
                    if id == *first {
                        !r.finished.ends_with(*second)
                    } else {
                        r.active < 2
                    }
                })
                .unwrap();
            assert!(!timeout.timed_out(), "no overlap for {pair:?}");
            reads = guard;
        }
        reads.active -= 1;
        reads.finished.push_str(id);
        self.ready.notify_all();
    }
}

impl Transport for Offline {
    fn concurrent_reads(&self) -> bool {
        true
    }

    fn prefetch_content(
        &self,
        request: Request,
    ) -> Result<impl FnOnce() -> Result<Option<Vec<u8>>> + Send> {
        let body = self.read_content(request)?;
        let interrupted = matches!(self.case, Case::Interrupted | Case::Retry);
        let caller = self.caller;
        Ok(move || {
            assert_eq!(thread::current().id(), caller);
            if interrupted {
                return Err(Error::Offline);
            }
            Ok(body)
        })
    }

    fn execute(&self, request: Request) -> Result<Response> {
        assert_eq!(request.method(), Method::GET);
        let path = request.url().path();
        let (id, gmail) = match path {
            "/gmail/v1/users/me/profile" => {
                return ok(json!({"emailAddress":"me@example.test","historyId":"100"}));
            }
            "/gmail/v1/users/me/history" => {
                return ok(json!({"historyId":"101", "history":[{"id":"101",
                    "messagesAdded": IDS.map(|id| json!({"message":{"id":id}}))
                }]}));
            }
            "/v1.0/me" => return ok(json!({"id":"work","mail":"me@example.test"})),
            "/v1.0/me/mailFolders/inbox" => return ok(json!({"id":"In"})),
            "/gmail/v1/users/me/messages" => {
                let mut list = json!({"messages":IDS.map(|id| json!({"id":id}))});
                if self.case == Case::Paged {
                    list["nextPageToken"] = json!("more");
                }
                return ok(list);
            }
            "/v1.0/me/mailFolders/In/messages/delta" | "/v1.0/me/messages" => {
                // Delta traverses the list backwards, then restores message order.
                let mut rows = IDS.map(|id| {
                    json!({
                        "id":id, "conversationId":id, "parentFolderId":"In", "isRead":true,
                        "categories":[], "bccRecipients":[], "changeKey":"r1", "flag":{}
                    })
                });
                if self.case == Case::Search {
                    return ok(json!({"value":rows}));
                }
                rows.reverse();
                return ok(if self.case == Case::Paged {
                    json!({"value":rows,"@odata.nextLink":NEXT})
                } else {
                    json!({"value":rows,"@odata.deltaLink":DELTA})
                });
            }
            // A missing Graph body alone doesn't prove deletion.
            "/v1.0/me/messages/b" if self.case == Case::Missing => {
                assert_eq!(thread::current().id(), self.caller);
                self.reads.lock().unwrap().checked_missing = true;
                return reply(404, "");
            }
            "/gmail/v1/users/me/messages/b"
                if self.case == Case::Unreadable && queries(&request, "format") == ["metadata"] =>
            {
                assert_eq!(thread::current().id(), self.caller);
                return reply(500, "");
            }
            _ if path.starts_with("/gmail/v1/users/me/messages/") => {
                assert_eq!(queries(&request, "format"), ["raw"]);
                (path.rsplit('/').next().unwrap(), true)
            }
            _ => {
                let tail = path.strip_prefix("/v1.0/me/messages/").unwrap();
                (tail.strip_suffix("/$value").unwrap(), false)
            }
        };
        let mime = format!("From: me@example.test\r\nSubject: {id}\r\n\r\nBody {id}");
        let response = match (self.case, id) {
            (Case::Missing, "b") => reply(404, ""),
            (Case::Unreadable, "b") => reply(500, ""),
            (Case::BothThrottled, "c") => Ok(Response {
                status: 429,
                retry_after: Some(120),
                body: vec![],
            }),
            (Case::Throttled | Case::BothThrottled, "d") => Ok(Response {
                status: 429,
                retry_after: Some(37),
                body: vec![],
            }),
            (Case::Unauthorized, "c") => reply(401, ""),
            _ if gmail => ok(json!({
                "id":id, "threadId":id, "historyId":"101", "labelIds":["INBOX"],
                "raw":URL_SAFE_NO_PAD.encode(mime)
            })),
            _ => reply(200, mime),
        };
        self.finish(id);
        response
    }
}

fn fetch(provider: Provider, case: Case, expected: &str) -> Result<Page> {
    read_page(provider, case, expected, false)
}

fn read_page(provider: Provider, case: Case, expected: &str, arrivals: bool) -> Result<Page> {
    let reads = Arc::new(Mutex::new(Reads::default()));
    let transport = Offline {
        case,
        caller: thread::current().id(),
        reads: reads.clone(),
        ready: Condvar::new(),
    };
    let mut client = Client::with_transport(account(provider), transport)?;
    client.set_content_retry(case == Case::Retry);
    let limit = IDS.len() as u16;
    let result = if arrivals {
        client.set_arrival_attempt(0);
        client
            .gmail_history("100", None, limit)
            .map(|(page, _)| page)
    } else if case == Case::Search {
        client
            .for_search(&AtomicBool::new(false))
            .search("body", None, limit)
    } else {
        let folder = if provider == Graph { "inbox" } else { "all" };
        client.backfill(folder, None, limit)
    };
    let log = reads.lock().unwrap();
    assert_eq!(log.active, 0);
    assert_eq!(log.finished, expected, "{provider:?}");
    assert_eq!(
        log.checked_missing,
        provider == Graph && case == Case::Missing
    );
    result
}

fn check_messages(page: &Page, ids: &str) {
    assert_eq!(page.messages.len(), ids.len());
    for (msg, id) in page.messages.iter().zip(ids.chars()) {
        assert_eq!(msg.id, id.to_string());
        assert_eq!(msg.body, format!("Body {id}"));
        assert_eq!(msg.folder, "inbox");
    }
}

#[test]
fn backfill_preserves_listing_order_and_continuation() {
    for provider in BOTH {
        let page = fetch(provider, Case::Paged, "badcfeg").unwrap();
        assert!(page.removed.is_empty());
        if provider == Graph {
            check_messages(&page, "gfedcba");
            assert_eq!(page.next.as_deref(), Some(NEXT));
            assert!(page.cursor.is_none());
        } else {
            check_messages(&page, "abcdefg");
            assert_eq!(page.next.as_deref(), Some(r#"["100","more"]"#));
            assert_eq!(page.cursor.as_deref(), Some("100"));
        }
    }
}

#[test]
fn a_missing_message_does_not_drop_its_sibling_or_the_checkpoint() {
    for provider in BOTH {
        let page = fetch(provider, Case::Missing, "badcfeg").unwrap();
        check_messages(
            &page,
            if provider == Graph {
                "gfedca"
            } else {
                "acdefg"
            },
        );
        assert_eq!(page.removed, ["b"]);
        assert!(page.next.is_none());
        let cursor = if provider == Graph { DELTA } else { "100" };
        assert_eq!(page.cursor.as_deref(), Some(cursor));
    }
}

#[test]
fn either_failed_read_stops_before_the_next_pair_without_returning_a_page() {
    for provider in BOTH {
        assert_eq!(
            fetch(provider, Case::BothThrottled, "badc"),
            Err(Error::RateLimited { retry_after: 120 })
        );
        assert_eq!(
            fetch(provider, Case::Throttled, "badc"),
            Err(Error::RateLimited { retry_after: 37 })
        );
        assert_eq!(
            fetch(provider, Case::Unauthorized, "badc"),
            Err(Error::Unauthorized)
        );
    }
}

#[test]
fn an_interrupted_deferred_body_is_read_directly_before_falling_back_to_headers() {
    for provider in BOTH {
        assert_eq!(
            fetch(provider, Case::Interrupted, "ba"),
            Err(Error::Offline)
        );
        let page = fetch(provider, Case::Retry, "abcdefg").unwrap();
        check_messages(
            &page,
            if provider == Graph {
                "gfedcba"
            } else {
                "abcdefg"
            },
        );
    }
}

#[test]
fn arrivals_still_overlap_and_defer_only_individual_message_failures() {
    let fetch = |case, expected| read_page(Provider::Gmail, case, expected, true);
    let page = fetch(Case::Unreadable, "badcfeg").unwrap();
    check_messages(&page, "acdefg");
    assert_eq!(page.deferred, ["b"]);
    assert!(page.removed.is_empty());
    assert_eq!(page.cursor.as_deref(), Some("101"));
    assert_eq!(
        fetch(Case::BothThrottled, "badc"),
        Err(Error::RateLimited { retry_after: 120 })
    );
    assert_eq!(fetch(Case::Unauthorized, "badc"), Err(Error::Unauthorized));
}

#[test]
fn interactive_search_keeps_body_reads_on_the_calling_thread() {
    for provider in BOTH {
        let page = fetch(provider, Case::Search, "abcdefg").unwrap();
        check_messages(&page, "abcdefg");
    }
}
