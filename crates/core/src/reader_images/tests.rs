use super::*;
use spoke_model::{Attachment, BodyImage, ImageSource, Message, Page};

const URL: &str = "https://receipts.example.com/items.png?token=private";
const IMAGE: &[u8] = b"GIF89a\x20\x00\x20\x00";
const FROM: &str = "billing@northwind.example";

struct App {
    engine: Engine,
    dir: tempfile::TempDir,
}

impl App {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &[23; 32]).unwrap();
        engine.execute(Request::Sample).unwrap();
        let app = Self { engine, dir };
        for id in ["work", "personal"] {
            app.deliver(id, URL, FROM);
        }
        app
    }

    fn reopen(self) -> Self {
        let Self { engine, dir } = self;
        drop(engine);
        let engine = Engine::open(dir.path(), &[23; 32]).unwrap();
        Self { engine, dir }
    }

    fn disable(&self, account: &str) {
        let status = self
            .act(account, json!({"action":"setMailbox","always":false}))
            .unwrap();
        assert_eq!(status["always"], false);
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
            reader_html: Some(r#"<p>📦 <a data-spoke-link="0">Delivery</a></p>"#.into()),
            html_version: Some(spoke_model::READER_HTML_VERSION),
            html_deferred: false,
            html_targets: vec!["https://receipts.example.com/check".into()],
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
fn formatting_exceptions_follow_one_sender_without_changing_image_permissions() {
    let app = App::new();
    let receipt = |app: &App, account: &str| {
        app.engine
            .execute(Request::Thread {
                account_id: account.into(),
                thread_id: "order".into(),
            })
            .unwrap()[0]
            .clone()
    };
    let original = receipt(&app, "work");
    assert!(
        original["readerHtml"]
            .as_str()
            .unwrap()
            .contains("Delivery")
    );
    assert!(original.get("htmlTargets").is_none());
    assert_eq!(original["formattedLinks"][0]["slot"], 0);
    assert_eq!(
        original["formattedLinks"][0]["host"],
        "receipts.example.com"
    );
    assert!(original.get("formatSender").is_none());
    app.disable("work");
    for mailbox in ["work", "personal"] {
        app.act(mailbox, json!({"action":"setFormatted","formatted":false}))
            .unwrap();
    }
    let plain = receipt(&app, "work");
    for key in ["readerHtml", "formattedLinks", "htmlTargets"] {
        assert!(plain.get(key).is_none());
    }
    assert_eq!(plain["formatSender"], FROM);
    for key in ["body", "contentVersion", "pictures", "attachmentInfo"] {
        assert_eq!(plain[key], original[key]);
    }
    let permit = |sender: &str, allowed: bool| {
        json!({
            "action": "setFormattedSender", "sender": sender, "allowed": allowed,
        })
    };
    assert!(app.act("work", permit("@northwind.example", true)).is_err());
    let status = app
        .act("work", permit(&FROM.to_ascii_uppercase(), true))
        .unwrap();
    assert_eq!(
        status,
        json!({"formatted":false,"always":false,"senders":[],"formattedSenders":[FROM]})
    );
    let app = app.reopen();
    assert_eq!(receipt(&app, "work"), original);
    assert!(receipt(&app, "personal").get("readerHtml").is_none());
    let policy =
        json!({"action":"policy","messageId":"receipt","version":original["pictures"]["version"]});
    assert_eq!(app.act("work", policy).unwrap()["allowed"], false);
    app.deliver("work", URL, "other@northwind.example");
    assert!(receipt(&app, "work").get("readerHtml").is_none());
    app.deliver("work", URL, FROM);
    let status = app.act("work", permit(FROM, false)).unwrap();
    assert!(status.get("formattedSenders").is_none());
    assert_eq!(receipt(&app, "work"), plain);
}

#[test]
fn matching_remote_sources_share_only_a_local_ordinal_in_the_same_message() {
    let app = App::new();
    let raw = format!(
        "From: {FROM}\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>First <a href='https://orders.example.com/red'><img alt='Red' src='{URL}'></a></p>\
         <p>Second <img alt='Blue' src='{URL}2'></p>\
         <p>Third <a href='https://orders.example.com/green'><img alt='Green' src='{URL}'></a></p>\
         <p>Fourth <img alt='Yellow' src='{URL}'></p>"
    );
    let mut mail = spoke_sync::parse_mime(raw.as_bytes()).unwrap();
    mail.id = "lines".into();
    mail.thread_id = "invoice".into();
    mail.account_id = "work".into();
    mail.folder = "inbox".into();
    mail.at = 123456;
    app.engine
        .lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &Page {
                messages: vec![mail],
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let app = app.reopen();
    let body = app
        .engine
        .execute(Request::Thread {
            account_id: "work".into(),
            thread_id: "invoice".into(),
        })
        .unwrap();
    let record = &body[0];
    let pictures = &record["pictures"];
    assert!(!pictures.to_string().contains("token="));
    let items = pictures["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert!(items.iter().all(|item| item["remote"] == true));
    assert_eq!(
        items
            .iter()
            .map(|item| item["alt"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["Red", "Blue", "Green", "Yellow"]
    );
    assert!(items[0].get("sameAs").is_none() && items[1].get("sameAs").is_none());
    assert_eq!(items[2]["sameAs"], 0);
    assert_eq!(items[3]["sameAs"], 0);
    assert_ne!(items[0]["offset"], items[2]["offset"]);
    let html = record["readerHtml"].as_str().unwrap();
    assert!(html.contains("spoke-image://local/0") && html.contains("spoke-image://local/2"));
    assert!(html.contains("data-spoke-link=\"0\"") && html.contains("data-spoke-link=\"1\""));
}

#[test]
fn ordinary_images_load_by_default_until_the_mailbox_opts_out() {
    let app = App::new();
    let cancel = Cancel::default();
    let version = &app.layout("work")["version"];
    let policy = json!({"action":"policy","messageId":"receipt","version":version});
    assert_eq!(
        app.act("work", json!({"action":"status"})).unwrap(),
        json!({"always":true,"formatted":true,"senders":[]})
    );
    assert_eq!(
        app.act("work", policy.clone()).unwrap(),
        json!({"allowed":true,"onceOnly":false})
    );
    assert_eq!(
        app.load("work", version, false, &cancel, || {}).unwrap(),
        json!({"data":STANDARD.encode(IMAGE)})
    );
    assert_eq!(
        app.load("work", version, false, &cancel, || app.disable("work")),
        Err(Error::Denied)
    );

    let app = app.reopen();
    assert_eq!(
        app.act("work", json!({"action":"status"})).unwrap(),
        json!({"always":false,"formatted":true,"senders":[]})
    );
    assert_eq!(
        app.act("work", policy).unwrap(),
        json!({"allowed":false,"onceOnly":false})
    );
    assert_eq!(
        app.load("work", version, false, &cancel, || panic!("opted out")),
        Err(Error::Denied)
    );
    let other = &app.layout("personal")["version"];
    assert!(app.load("personal", other, false, &cancel, || {}).is_ok());
}

#[test]
fn stored_switch_without_sites_is_respected_and_malformed_settings_fail_closed() {
    let app = App::new();
    let version = &app.layout("work")["version"];
    let cancel = Cancel::default();
    for (stored, valid) in [
        (json!({"always":false}), true),
        (json!({}), false),
        (json!({"always":"false"}), false),
        (json!({"always":true,"sites":null}), false),
    ] {
        {
            let state = app.engine.lock().unwrap();
            state
                .store
                .mailbox("work")
                .unwrap()
                .set(SETTINGS, &stored)
                .unwrap();
        }
        let status = app.act("work", json!({"action":"status"}));
        if valid {
            assert_eq!(
                status.unwrap(),
                json!({"always":false,"formatted":true,"senders":[]})
            );
        } else {
            assert!(status.is_err());
        }
        assert!(
            app.load("work", version, false, &cancel, || panic!(
                "unexpected fetch"
            ))
            .is_err()
        );
        let state = app.engine.lock().unwrap();
        let saved = state
            .store
            .mailbox("work")
            .unwrap()
            .get::<Value>(SETTINGS)
            .unwrap();
        assert_eq!(saved, Some(stored));
    }
}

#[test]
fn pictures_in_html_survive_reopen_without_a_file_or_a_network_permission() {
    // Two 12 x 8 PNGs with the same byte length and different pixels.
    let blue = "iVBORw0KGgoAAAANSUhEUgAAAAwAAAAICAIAAABChommAAAAEUlEQVR4nGNQ9FhFEDGMKgIAb71nISmMdNwAAAAASUVORK5CYII=";
    let gray = "iVBORw0KGgoAAAANSUhEUgAAAAwAAAAICAIAAABChommAAAAEUlEQVR4nGMo79pFEDGMKgIA+BmmIQOP+wcAAAAASUVORK5CYII=";
    let gif = "R0lGODdhCAAIAIAAAChu3P///ywAAAAACAAIAAACB4SPqcvtXQAAOw==";
    let webp = "UklGRh4AAABXRUJQVlA4TBEAAAAvB8ABAAdQt6KUu/+BiOh/AAA=";
    let deliver = |app: &App, png: &str| {
        let raw = format!(
            "From: {FROM}\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
             <img src='data:image/png;base64,{png}' alt='Map'>\
             <img src='{URL}' alt='Report'>\
             <img src='data:image/gif;base64,{gif}' alt='Badge'>\
             <img src='data:image/webp;base64,{webp}' alt='Shop'>"
        );
        let mut mail = spoke_sync::parse_mime(raw.as_bytes()).unwrap();
        mail.id = "receipt".into();
        mail.thread_id = "order".into();
        mail.account_id = "work".into();
        mail.folder = "inbox".into();
        mail.at = 123456;
        assert!(mail.attachments.is_empty());
        assert_eq!(mail.remote_images, 1);
        app.engine
            .lock()
            .unwrap()
            .store
            .mailbox_mut("work")
            .unwrap()
            .apply(
                &Page {
                    messages: vec![mail],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
    };
    let read = |app: &App| {
        app.engine
            .execute(Request::Thread {
                account_id: "work".into(),
                thread_id: "order".into(),
            })
            .unwrap()[0]
            .clone()
    };
    let load = |app: &App, version: &Value, index| {
        app.engine.reader_images(
            "work",
            Command::Load {
                message_id: "receipt".into(),
                index,
                version: version.as_str().unwrap().to_owned(),
                once: false,
            },
            &Cancel::default(),
            |_| panic!("no network needed"),
        )
    };
    let app = App::new();
    app.disable("work");
    deliver(&app, blue);
    let app = app.reopen();
    let initial = read(&app);
    assert!(
        initial["readerHtml"]
            .as_str()
            .unwrap()
            .contains("spoke-image://local/0")
    );
    for private in ["data:image/", blue, URL, gif, webp] {
        assert!(!initial.to_string().contains(private));
    }
    assert_eq!(initial["pictures"]["items"][0]["remote"], false);
    assert_eq!(initial["pictures"]["items"][1]["remote"], true);
    let version = &initial["pictures"]["version"];
    assert_eq!(load(&app, version, 0).unwrap()["data"], blue);
    assert_eq!(load(&app, version, 1), Err(Error::Denied));
    assert_eq!(load(&app, version, 2).unwrap()["data"], gif);
    assert_eq!(load(&app, version, 3).unwrap()["data"], webp);
    {
        let mut state = app.engine.lock().unwrap();
        let m = state.store.mailbox_mut("work").unwrap();
        let copy = m.message("receipt").unwrap();
        assert!(copy.attachments.is_empty());
        assert_eq!(copy.embedded_images.byte_len(), 0);
        assert!(
            m.attachment("receipt", spoke_model::EMBEDDED_IMAGE_START)
                .is_err()
        );
        // A same-revision flags refresh has no separate picture payload.
        m.apply(
            &Page {
                messages: vec![Message {
                    starred: true,
                    ..copy
                }],
                ..Default::default()
            },
            None,
        )
        .unwrap();
    }
    app.act("work", json!({"action":"setFormatted","formatted":false}))
        .unwrap();
    let plain = read(&app);
    assert!(plain.get("readerHtml").is_none());
    assert_eq!(plain["pictures"], initial["pictures"]);
    assert_eq!(load(&app, version, 0).unwrap()["data"], blue);
    deliver(&app, gray);
    let updated = read(&app);
    let next = &updated["pictures"]["version"];
    assert_ne!(version, next);
    assert_eq!(
        load(&app, version, 0),
        Err(Error::Store(spoke_store::Error::Conflict))
    );
    assert_eq!(load(&app, next, 0).unwrap()["data"], gray);
    assert_eq!(load(&app, next, 1), Err(Error::Denied));
    assert_eq!(load(&app, next, 2).unwrap()["data"], gif);
    assert_eq!(load(&app, next, 3).unwrap()["data"], webp);
    assert_eq!(
        app.act("work", json!({"action":"status"})).unwrap()["senders"],
        json!([])
    );
}

#[test]
fn embedded_works_offline_and_once_never_grants_future_access() {
    let app = App::new();
    app.disable("work");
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
        json!({"always":false,"formatted":true,"senders":[]})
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
    app.disable("work");
    app.disable("personal");
    let version = &app.layout("work")["version"];
    let other = &app.layout("personal")["version"];
    let cancel = Cancel::default();
    let allow = json!({"action":"allowSender","messageId":"receipt","version":version});
    assert!(app.act("personal", allow.clone()).is_err());
    assert_eq!(app.act("work", allow).unwrap()["senders"], json!([FROM]));
    let app = app.reopen();
    assert_eq!(
        app.act("work", json!({"action":"status"})).unwrap(),
        json!({"always":false,"formatted":true,"senders":[FROM]})
    );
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
    let app = app.reopen();
    assert_eq!(
        app.load("work", version, false, &cancel, || panic!("removed sender")),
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
fn sender_exceptions_cover_only_the_sites_chosen_from_responsive_images() {
    let app = App::new();
    app.disable("work");
    let saved = app.layout("work");
    app.act(
        "work",
        json!({"action":"allowSender","messageId":"receipt","version":saved["version"]}),
    )
    .unwrap();
    let app = app.reopen();
    for (id, small, large, expected) in [
        ("same", "receipts", "other", true),
        ("new", "other", "receipts", false),
    ] {
        let raw = format!(
            "From: {FROM}\r\nSubject: Receipt\r\nContent-Type: text/html\r\n\r\n\
             Receipt<img src='https://receipts.example.com/hero.jpg'>\
             <img srcset='https://{small}.example.com/item.jpg 1x, https://{large}.example.com/item.jpg 2x'>"
        );
        let message = Message {
            id: id.into(),
            thread_id: id.into(),
            account_id: "work".into(),
            folder: "inbox".into(),
            ..spoke_sync::parse_mime(raw.as_bytes()).unwrap()
        };
        assert_eq!(message.body_images.len(), 2);
        let version = {
            let mut state = app.engine.lock().unwrap();
            let mailbox = state.store.mailbox_mut("work").unwrap();
            mailbox
                .apply(
                    &Page {
                        messages: vec![message],
                        ..Default::default()
                    },
                    None,
                )
                .unwrap();
            mailbox.reader_image_version(id).unwrap().unwrap()
        };
        let policy = app
            .act(
                "work",
                json!({"action":"policy","messageId":id,"version":version}),
            )
            .unwrap();
        assert_eq!(policy["allowed"], expected);
        for index in 0..2 {
            let answer = app.engine.reader_images(
                "work",
                Command::Load {
                    message_id: id.into(),
                    version: version.clone(),
                    index,
                    once: false,
                },
                &Cancel::default(),
                |url| {
                    assert!(expected && url.starts_with("https://receipts.example.com/"));
                    Ok(IMAGE.into())
                },
            );
            if expected {
                assert!(answer.is_ok());
            } else {
                assert_eq!(answer, Err(Error::Denied));
            }
        }
    }
}

#[test]
fn cancelled_and_replaced_message_images_are_never_published() {
    let app = App::new();
    let version = &app.layout("work")["version"];
    for once in [false, true] {
        let cancel = Cancel::default();
        assert_eq!(
            app.load("work", version, once, &cancel, || cancel
                .store(true, Ordering::Release)),
            Err(Error::Cancelled)
        );
        assert_eq!(
            app.load("work", version, once, &cancel, || panic!()),
            Err(Error::Cancelled)
        );
    }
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
    app.disable("work");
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
    assert_eq!(
        status,
        json!({"always":false,"formatted":true,"senders":[FROM]})
    );
    app.deliver("work", URL, "other@northwind.example");
    let other = &app.layout("work")["version"];
    assert_eq!(
        app.load("work", other, false, &cancel, || panic!("different sender")),
        Err(Error::Denied)
    );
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
