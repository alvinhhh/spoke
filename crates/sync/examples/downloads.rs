//! Offline backfill timing. Only message downloads incur simulated latency.
//! cargo run --offline --locked --release -p spoke-sync --example downloads
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use spoke_model::{
    Account,
    Provider::{self, Gmail, Graph},
};
use spoke_sync::{Client, Method, Request, Response, Result, Transport};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

const COUNT: u16 = 24;
const DELAY: Duration = Duration::from_millis(20);
const DELTA: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/InboxID/messages/delta?$deltatoken=done";

#[derive(Default)]
struct Fixture {
    downloads: HashMap<String, Vec<u8>>,
    listing: Vec<u8>,
    reads: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
}

impl Fixture {
    fn new(provider: Provider) -> Self {
        let mut fixture = Self::default();
        let mut rows = Vec::new();
        for i in 0..COUNT {
            let id = format!("m{i}");
            let mime = format!(
                "From: sender@example.test\r\nTo: me@example.test\r\nMessage-ID: <{id}@example.test>\r\nSubject: Message {i}\r\nContent-Type: text/plain\r\n\r\nBody {i}"
            );
            let (path, body) = match provider {
                Gmail => {
                    rows.push(json!({"id":id}));
                    let detail = json!({
                        "id":id, "threadId":id, "labelIds":["INBOX"], "historyId":"100",
                        "internalDate":"1001000", "raw":URL_SAFE_NO_PAD.encode(mime)
                    });
                    (
                        format!("/gmail/v1/users/me/messages/{id}"),
                        detail.to_string().into_bytes(),
                    )
                }
                Graph => {
                    rows.push(json!({
                        "id":id, "conversationId":id, "parentFolderId":"InboxID",
                        "receivedDateTime":"2025-01-01T00:00:00Z", "isRead":true,
                        "categories":[], "bccRecipients":[], "changeKey":"r1",
                        "flag":{"flagStatus":"notFlagged"}
                    }));
                    (format!("/v1.0/me/messages/{id}/$value"), mime.into_bytes())
                }
                _ => unreachable!(),
            };
            fixture.downloads.insert(path, body);
        }
        fixture.listing = match provider {
            Gmail => json!({"messages":rows}),
            Graph => json!({"value":rows,"@odata.deltaLink":DELTA}),
            _ => unreachable!(),
        }
        .to_string()
        .into_bytes();
        fixture
    }
}

struct Offline {
    fixture: Arc<Fixture>,
    concurrent: bool,
}

impl Transport for Offline {
    fn concurrent_reads(&self) -> bool {
        self.concurrent
    }

    fn execute(&self, request: Request) -> Result<Response> {
        assert_eq!(request.method(), Method::GET);
        let fixture = &self.fixture;
        let body = match request.url().path() {
            "/gmail/v1/users/me/profile" => {
                br#"{"emailAddress":"me@example.test","historyId":"100"}"#.to_vec()
            }
            "/v1.0/me" => br#"{"id":"test","mail":"me@example.test"}"#.to_vec(),
            "/v1.0/me/mailFolders/inbox" => br#"{"id":"InboxID"}"#.to_vec(),
            "/gmail/v1/users/me/messages" | "/v1.0/me/mailFolders/InboxID/messages/delta" => {
                fixture.listing.clone()
            }
            path => {
                let bytes = &fixture.downloads[path];
                fixture.reads.fetch_add(1, Relaxed);
                let active = fixture.active.fetch_add(1, Relaxed) + 1;
                fixture.peak.fetch_max(active, Relaxed);
                thread::sleep(DELAY);
                fixture.active.fetch_sub(1, Relaxed);
                bytes.clone()
            }
        };
        Ok(Response {
            status: 200,
            retry_after: None,
            body,
        })
    }
}

fn main() -> Result<()> {
    for (provider, folder, cursor) in [(Gmail, "all", "100"), (Graph, "inbox", DELTA)] {
        for concurrent in [false, true] {
            let mut times = [Duration::ZERO; 5];
            let mut peak = 0;
            for elapsed in &mut times {
                let account = Account {
                    id: "test".into(),
                    provider,
                    email: "me@example.test".into(),
                    name: "Test".into(),
                    aliases: vec![],
                    signature: String::new(),
                    sample: false,
                };
                let fixture = Arc::new(Fixture::new(provider));
                let client = Client::with_transport(
                    account,
                    Offline {
                        fixture: fixture.clone(),
                        concurrent,
                    },
                )?;
                let start = Instant::now();
                let page = client.backfill(folder, None, COUNT)?;
                *elapsed = start.elapsed();

                assert_eq!(fixture.reads.load(Relaxed), usize::from(COUNT));
                assert_eq!(fixture.active.load(Relaxed), 0);
                peak = peak.max(fixture.peak.load(Relaxed));
                assert_eq!(page.cursor.as_deref(), Some(cursor));
                assert!(page.next.is_none() && page.removed.is_empty());
                assert_eq!(page.messages.len(), usize::from(COUNT));
                for (i, message) in page.messages.iter().enumerate() {
                    assert_eq!(message.id, format!("m{i}"));
                    assert_eq!(message.body, format!("Body {i}"));
                    assert_eq!(message.folder, "inbox");
                }
            }
            times.sort_unstable();
            println!(
                "{provider:?} offline backfill: concurrent={concurrent} messages={COUNT} delay={DELAY:?} runs={} p50={:.1?} peak_inflight={peak}",
                times.len(),
                times[times.len() / 2]
            );
        }
    }
    Ok(())
}
