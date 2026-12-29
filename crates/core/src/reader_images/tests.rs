use super::*;
use spoke_model::{Attachment, BodyImage, ImageSource, Message, Page};

const URL: &str = "https://receipts.example.com/items.png?token=private";
const IMAGE: &[u8] = b"GIF89a\x20\x00\x20\x00";
const FROM: &str = "billing@northwind.example";

struct App {
    engine: Engine,
    _dir: tempfile::TempDir,
}

impl App {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &[23; 32]).unwrap();
        engine.execute(Request::Sample).unwrap();
        let app = Self { engine, _dir: dir };
        for id in ["work", "personal"] {
            app.deliver(id, URL, FROM);
        }
        app
    }

    fn deliver(&self, id: &str, url: &str, from: &str) {
        self.deliver_in(id, url, from, "inbox");
    }

    fn deliver_in(&self, id: &str, url: &str, from: &str, folder: &str) {
        let message = Message {
            id: "receipt".into(),
            thread_id: "order".into(),
            account_id: id.into(),
            folder: folder.into(),
            from: from.into(),
            at: 123456,
            body: "📦 Delivery".into(),
            attachments: vec![Attachment {
                name: "photo.gif".into(),
                mime: "image/gif".into(),
                data: STANDARD.encode(IMAGE),
            }],
            body_images: vec![
                BodyImage {
                    offset: 0,
                    alt: "Store".into(),
                    source: ImageSource::Attachment(0),
                },
                BodyImage {
                    offset: 2,
                    alt: "Parcel".into(),
                    source: ImageSource::Remote(url.into()),
                },
            ],
            images_scanned: true,
            remote_images: 2,
            suspected_trackers: 1,
            ..Default::default()
        };
        let mut state = self.engine.lock().unwrap();
        state
            .store
            .mailbox_mut(id)
            .unwrap()
            .apply(
                &Page {
                    messages: vec![message],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
    }

    fn layout(&self, account: &str) -> Value {
        let body = self
            .engine
            .execute(Request::Thread {
                account_id: account.into(),
                thread_id: "order".into(),
            })
            .unwrap();
        assert!(!body.to_string().contains("token=private"));
        assert!(body[0].get("bodyImages").is_none());
        assert_eq!(
            body[0]["pictures"]["items"],
            json!([
                {"offset":0,"alt":"Store","remote":false},
                {"offset":2,"alt":"Parcel","remote":true}
            ])
        );
        body[0]["pictures"].clone()
    }

    fn act(&self, account: &str, mut cmd: Value) -> Result<Value> {
        cmd["op"] = "readerImages".into();
        cmd["accountId"] = account.into();
        self.engine.execute(serde_json::from_value(cmd)?)
    }

    fn load(
        &self,
        account: &str,
        version: &Value,
        once: bool,
        cancel: &Cancel,
        during: impl FnOnce(),
    ) -> Result<Value> {
        self.engine.reader_images(
            account,
            Command::Load {
                message_id: "receipt".into(),
                version: version.as_str().unwrap().to_owned(),
                index: 1,
                once,
            },
            cancel,
            |url| {
                assert_eq!(url, URL);
                assert!(self.engine.local.try_lock().is_ok());
                during();
                Ok(IMAGE.into())
            },
        )
    }
}

#[test]
fn embedded_works_offline_and_once_never_grants_future_access() {
    let app = App::new();
    let version = &app.layout("work")["version"];
    let cancel = Cancel::default();
    let data = app
        .act(
            "work",
            json!({"action":"load","messageId":"receipt","version":version,"index":0}),
        )
        .unwrap();
    assert_eq!(data["data"], STANDARD.encode(IMAGE));
    let denied = || app.load("work", version, false, &cancel, || panic!("not authorized"));
    assert_eq!(denied(), Err(Error::Denied));
    assert_eq!(
        app.load("work", version, true, &cancel, || {}).unwrap(),
        data
    );
    assert_eq!(denied(), Err(Error::Denied));
    assert_eq!(
        app.act("work", json!({"action":"status"})).unwrap(),
        json!({"always":false,"senders":[]})
    );
    assert!(
        app.act(
            "work",
            json!({"action":"load","messageId":"receipt","version":version,"index":2})
        )
        .is_err()
    );
    assert!(
        app.act(
            "work",
            json!({"action":"load","messageId":"receipt","version":version,"index":0,"url":URL})
        )
        .is_err()
    );
}

#[test]
fn persistent_permissions_are_scoped_and_revocation_discards_in_flight_data() {
    let app = App::new();
    let version = &app.layout("work")["version"];
    let other = &app.layout("personal")["version"];
    let cancel = Cancel::default();
    let allow = json!({"action":"allowSender","messageId":"receipt","version":version});
    assert!(app.act("personal", allow.clone()).is_err());
    assert_eq!(app.act("work", allow).unwrap()["senders"], json!([FROM]));
    assert!(app.load("work", version, false, &cancel, || {}).is_ok());
    assert_eq!(
        app.load("personal", other, false, &cancel, || panic!()),
        Err(Error::Denied)
    );
    assert_eq!(
        app.load("work", version, false, &cancel, || {
            app.act("work", json!({"action":"removeSender","sender":FROM}))
                .unwrap();
        }),
        Err(Error::Denied)
    );
    app.act("work", json!({"action":"setMailbox","always":true}))
        .unwrap();
    assert!(app.load("work", version, false, &cancel, || {}).is_ok());
    assert_eq!(
        app.load("work", version, false, &cancel, || {
            app.act("work", json!({"action":"setMailbox","always":false}))
                .unwrap();
        }),
        Err(Error::Denied)
    );
    assert!(
        app.load("personal", version, true, &cancel, || panic!())
            .is_err()
    );
}

#[test]
fn cancelled_and_replaced_message_images_are_never_published() {
    let app = App::new();
    let version = &app.layout("work")["version"];
    let cancel = Cancel::default();
    assert_eq!(
        app.load("work", version, true, &cancel, || cancel
            .store(true, Ordering::Release)),
        Err(Error::Cancelled)
    );
    assert_eq!(
        app.load("work", version, true, &cancel, || panic!()),
        Err(Error::Cancelled)
    );
    let cancel = Cancel::default();
    assert!(
        app.load("work", version, true, &cancel, || {
            app.deliver("work", "https://receipts.example.com/different.png", FROM);
        })
        .is_err()
    );
    assert!(
        app.load("work", version, true, &cancel, || panic!())
            .is_err()
    );
    app.deliver("work", URL, "A <one@example.com>, B <two@example.net>");
    let layout = app.layout("work");
    assert!(layout["sender"].is_null());
    assert!(
        app.act(
            "work",
            json!({"action":"allowSender","messageId":"receipt","version":layout["version"]})
        )
        .is_err()
    );
}

#[test]
fn saved_choices_do_not_apply_to_junk_or_trash_even_if_a_move_races_a_fetch() {
    let app = App::new();
    let cancel = Cancel::default();
    let version = &app.layout("work")["version"];
    app.act(
        "work",
        json!({"action":"allowSender","messageId":"receipt","version":version}),
    )
    .unwrap();
    app.act("work", json!({"action":"setMailbox","always":true}))
        .unwrap();
    assert!(
        app.load("work", version, false, &cancel, || {
            app.deliver_in("work", URL, FROM, "spam");
        })
        .is_err()
    );
    for folder in ["spam", "Junk", "TRASH", "junkemail", "deleteditems"] {
        app.deliver_in("work", URL, FROM, folder);
        let current = &app.layout("work")["version"];
        assert_ne!(version, current);
        assert_eq!(
            app.act(
                "work",
                json!({"action":"policy","messageId":"receipt","version":current})
            )
            .unwrap(),
            json!({"allowed":false,"onceOnly":true})
        );
        assert!(
            app.act(
                "work",
                json!({"action":"allowSender","messageId":"receipt","version":current})
            )
            .is_err()
        );
        assert_eq!(
            app.load("work", current, false, &cancel, || panic!(
                "junk must not be fetched"
            )),
            Err(Error::Denied)
        );
        assert!(app.load("work", current, true, &cancel, || {}).is_ok());
    }
}

#[test]
fn matching_from_does_not_grant_new_sites_or_ports() {
    let app = App::new();
    let cancel = Cancel::default();
    let version = &app.layout("work")["version"];
    app.act(
        "work",
        json!({"action":"allowSender","messageId":"receipt","version":version}),
    )
    .unwrap();
    for (raw, allowed) in [
        ("https://receipts.example.com:443/a/new/path", true),
        ("https://receipts.example.com.evil.example.com/image", false),
        ("https://other.example.com/picture", false),
        ("https://receipts.example.com:8443/image", false),
    ] {
        app.deliver("work", raw, FROM);
        let v = &app.layout("work")["version"];
        assert_eq!(
            app.act(
                "work",
                json!({"action":"policy","messageId":"receipt","version":v})
            )
            .unwrap(),
            json!({"allowed":allowed, "onceOnly":false})
        );
        if !allowed {
            assert_eq!(
                app.load("work", v, false, &cancel, || panic!("new site")),
                Err(Error::Denied)
            );
        }
    }
    assert!(
        app.act(
            "work",
            json!({"action":"policy","messageId":"receipt","version":version})
        )
        .is_err()
    );
    let status = app.act("work", json!({"action":"status"})).unwrap();
    assert_eq!(status, json!({"always":false,"senders":[FROM]}));
}

#[test]
fn a_cached_tracker_stays_blocked_with_saved_and_once_permissions() {
    let app = App::new();
    let cancel = Cancel::default();
    app.act("work", json!({"action":"setMailbox","always":true}))
        .unwrap();
    for raw in [
        "https://x.emltrk.com/abc",
        "http://images.example.com/pic",
        "https://127.0.0.1/image",
    ] {
        app.deliver("work", raw, FROM);
        let v = &app.layout("work")["version"];
        for once in [false, true] {
            assert_eq!(
                app.load("work", v, once, &cancel, || panic!("ineligible image")),
                Err(Error::Denied)
            );
        }
    }
}
