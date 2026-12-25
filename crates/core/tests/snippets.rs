//! Reusable text for the composer, sent through the same JSON as native clients. All mailboxes
//! and texts are made up.
use serde_json::{Value, json};
use spoke_core::{
    Engine, Error, Request, Result,
    model::{Account, Provider},
};
use spoke_store::{Error as StoreError, Store};
use std::{collections::HashSet, path::Path};

const KEY: [u8; 32] = [0x5e; 32];
const STARTERS: [&str; 3] = ["Find a time", "Follow up", "Thank you"];

/// The app with its two sample mailboxes. The fields drop in order, so the engine closes first.
struct App {
    engine: Engine,
    dir: tempfile::TempDir,
}

impl App {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &KEY).unwrap();
        let app = Self { engine, dir };
        app.run(json!({"op":"sample"}));
        app
    }

    /// Close the app, do something with its files, and open it again.
    fn restart(self, between: impl FnOnce(&Path)) -> Self {
        let Self { engine, dir } = self;
        drop(engine);
        between(dir.path());
        let engine = Engine::open(dir.path(), &KEY).unwrap();
        Self { engine, dir }
    }

    fn run(&self, request: Value) -> Value {
        let request: Request = serde_json::from_value(request).unwrap();
        self.engine.execute(request).unwrap()
    }

    fn snippets(&self, account: &str, action: &str, fields: Value) -> Result<Vec<Value>> {
        let mut request = json!({"op":"snippets","accountId":account,"action":action});
        let fields = fields.as_object().unwrap().clone();
        request.as_object_mut().unwrap().extend(fields);
        let answer = self.engine.execute(serde_json::from_value(request)?)?;
        Ok(answer.as_array().unwrap().clone())
    }

    fn list(&self, account: &str) -> Vec<Value> {
        self.snippets(account, "list", json!({})).unwrap()
    }

    fn save(&self, account: &str, name: &str, text: &str) -> Result<Vec<Value>> {
        self.snippets(account, "save", json!({"name":name,"text":text}))
    }

    /// Save over `old`, as an editor that was opened on it does.
    fn edit(&self, account: &str, old: &Value, name: &str, text: &str) -> Result<Vec<Value>> {
        let fields = json!({"id":old["id"],"revision":old["revision"],"name":name,"text":text});
        self.snippets(account, "save", fields)
    }

    fn delete(&self, account: &str, old: &Value) -> Result<Vec<Value>> {
        let fields = json!({"id":old["id"],"revision":old["revision"]});
        self.snippets(account, "delete", fields)
    }
}

fn names(all: &[Value]) -> Vec<&str> {
    all.iter().map(|s| s["name"].as_str().unwrap()).collect()
}

fn named<'a>(all: &'a [Value], name: &str) -> &'a Value {
    all.iter().find(|s| s["name"] == name).unwrap()
}

fn ids(all: &[Value]) -> HashSet<&str> {
    all.iter().map(|s| s["id"].as_str().unwrap()).collect()
}

#[test]
fn every_mailbox_starts_with_its_own_templates() {
    let connected = Account {
        id: "connected".into(),
        provider: Provider::Gmail,
        email: "sam@harbor.example".into(),
        name: "Sam".into(),
        aliases: vec![],
        signature: String::new(),
        sample: false,
    };
    let app =
        App::new().restart(|dir| Store::open(dir, &KEY).unwrap().register(connected).unwrap());
    let mut seen = HashSet::new();
    let mut before = vec![];
    for account in ["work", "personal", "connected"] {
        // Nobody has turned AI on.
        let status = app.run(json!({"op":"status","accountId":account}));
        assert_eq!(status["localAI"], false);
        let all = app.list(account);
        let expected = [
            ("Find a time", "What time works best for you?"),
            (
                "Follow up",
                "Just checking in. Is there anything else you need from me?",
            ),
            ("Thank you", "Thanks for the update."),
        ];
        assert_eq!(all.len(), expected.len());
        for (snippet, (name, text)) in all.iter().zip(expected) {
            let id = snippet["id"].as_str().unwrap();
            let whole = json!({"id":id,"accountId":account,"revision":1,"name":name,"text":text});
            assert_eq!(*snippet, whole);
            assert!(seen.insert(id.to_owned()), "an ID is shared");
        }
        before.push((account, all));
    }
    let app = app.restart(|_| {});
    for (account, all) in before {
        assert_eq!(app.list(account), all);
    }
}

#[test]
fn edits_keep_the_id_and_exact_wording() {
    let app = App::new();
    let text = "Hi {name}, {{time}} %s $HOME \\n <b>é</b>\r\n\tTake exit 4.\rBye\u{2028} ";
    let saved = "Hi {name}, {{time}} %s $HOME \\n <b>é</b>\n\tTake exit 4.\nBye\n ";
    let all = app.save("work", "  how to\u{a0} get here ", text).unwrap();
    assert_eq!(
        names(&all),
        ["Find a time", "Follow up", "how to get here", "Thank you"]
    );
    let first = named(&all, "how to get here").clone();
    assert_eq!(
        (&first["revision"], &first["text"]),
        (&json!(1), &json!(saved))
    );

    let all = app.edit("work", &first, "Directions", "Exit 5").unwrap();
    assert_eq!(
        names(&all),
        ["Directions", "Find a time", "Follow up", "Thank you"]
    );
    let second = json!({
        "id":first["id"],"accountId":"work","revision":2,"name":"Directions","text":"Exit 5",
    });
    assert_eq!(all[0], second);
    assert_eq!(app.list("work"), all);
    assert_eq!(names(&app.list("personal")), STARTERS);

    let app = app.restart(|_| {});
    assert_eq!(app.list("work"), all);
    let all = app.edit("work", &second, "Directions", "Exit 6").unwrap();
    assert_eq!(
        (&all[0]["id"], &all[0]["revision"]),
        (&first["id"], &json!(3))
    );
}

#[test]
fn an_emptied_list_stays_empty() {
    let app = App::new();
    let mut all = app.list("work");
    while let Some(next) = all.first().cloned() {
        let left = app.delete("work", &next).unwrap();
        assert_eq!(left, all[1..]);
        all = left;
    }
    assert!(app.list("work").is_empty());
    let app = app.restart(|_| {});
    app.run(json!({"op":"sample"}));
    assert!(app.list("work").is_empty());
    assert_eq!(names(&app.list("personal")), STARTERS);
    assert_eq!(names(&app.save("work", "Mine", "Text").unwrap()), ["Mine"]);
}

#[test]
fn only_the_latest_revision_of_an_own_snippet_can_change() {
    let app = App::new();
    let old = named(&app.list("work"), "Follow up").clone();
    let work = app.edit("work", &old, "Follow up", "Any news?").unwrap();
    let new = named(&work, "Follow up").clone();
    let personal = app.list("personal");
    let refused = |account: &str, snippet: &Value, error: Error| {
        assert_eq!(app.edit(account, snippet, "Other", "Text"), Err(error));
        assert_eq!(app.delete(account, snippet), Err(error));
    };

    refused("work", &old, Error::Conflict);
    for revision in [i64::MIN, -1, 0, 3, i64::MAX] {
        let guess = json!({"id":new["id"],"revision":revision});
        refused("work", &guess, Error::Conflict);
    }
    refused("personal", &new, Error::Unavailable);
    refused("work", &personal[0], Error::Unavailable);
    refused("nobody", &new, StoreError::WrongAccount.into());
    let id = new["id"].as_str().unwrap();
    for crafted in [
        String::new(),
        "%".into(),
        "' OR 1=1 --".into(),
        "0".repeat(32),
        id.to_uppercase() + " ",
        format!("work/{id}"),
        id[..31].into(),
        id.repeat(10_000),
    ] {
        let guess = json!({"id":crafted,"revision":2});
        refused("work", &guess, Error::Unavailable);
    }
    // Half a reference must not turn an edit into a second snippet.
    for half in [json!({"id":id}), json!({"revision":2})] {
        assert_eq!(
            app.edit("work", &half, "Other", "Text"),
            Err(Error::Invalid)
        );
    }
    assert_eq!(app.list("work"), work);
    assert_eq!(app.list("personal"), personal);

    // A deleted ID never comes back, not even under the same name.
    app.delete("work", &new).unwrap();
    refused("work", &new, Error::Unavailable);
    let all = app.save("work", "Follow up", "Any news?").unwrap();
    assert_ne!(named(&all, "Follow up")["id"], new["id"]);
}

#[test]
fn a_name_is_used_once_in_each_mailbox() {
    let app = App::new();
    let all = app.save("work", "Été", "Bon été !").unwrap();
    for taken in ["Thank you", "THANK  you", "\tthank\nyou ", "éTÉ"] {
        assert_eq!(app.save("work", taken, "Text"), Err(Error::Conflict));
        let other = named(&all, "Follow up");
        assert_eq!(app.edit("work", other, taken, "Text"), Err(Error::Conflict));
    }
    assert_eq!(app.list("work"), all);
    // Neither its own name nor another mailbox's gets in the way.
    let own = named(&all, "Thank you");
    assert!(app.edit("work", own, "THANK YOU", "Thanks!").is_ok());
    assert!(app.save("personal", "Été", "Bon été !").is_ok());
}

#[test]
fn names_and_texts_are_limited_and_plain() {
    let app = App::new();
    let before = app.list("work");
    let old = &before[0];
    let refused = |name: &str, text: &str| {
        assert_eq!(app.save("work", name, text), Err(Error::Invalid));
        assert_eq!(app.edit("work", old, name, text), Err(Error::Invalid));
    };
    for blank in ["", "  ", "\r\n\t", "\u{2028}\u{a0}"] {
        refused(blank, "Text");
        refused("Name", blank);
    }
    refused(&"語".repeat(81), "Text");
    refused("Name", &"語".repeat(10_001));
    let controls = "\0\u{7}\u{8}\u{1b}\u{7f}\u{9b}";
    let marks = "\u{202a}\u{202e}\u{2066}\u{2069}\u{e0001}\u{e0041}\u{e007f}";
    for hidden in controls.chars().chain(marks.chars()) {
        refused(&format!("Na{hidden}me"), "Text");
        refused("Name", &format!("Te{hidden}xt"));
    }
    assert_eq!(app.list("work"), before);

    // Joiners, direction marks and variation selectors belong to normal writing.
    let text = "👩‍💻 ❤️ می‌خواهم \u{200f}שלום";
    let all = app.save("work", text, text).unwrap();
    assert_eq!(named(&all, text)["text"], text);
    let (name, text) = ("語".repeat(80), "語".repeat(10_000));
    let all = app.save("work", &name, &text).unwrap();
    assert_eq!(named(&all, &name)["text"], text);
}

#[test]
fn a_full_list_can_still_be_changed() {
    let app = App::new();
    let mut all = app.list("work");
    for n in all.len()..100 {
        all = app.save("work", &format!("Number {n}"), "Text").unwrap();
    }
    assert_eq!((all.len(), ids(&all).len()), (100, 100));
    assert_eq!(app.save("work", "One more", "Text"), Err(Error::Invalid));
    assert_eq!(app.list("work"), all);
    assert_eq!(
        app.edit("work", &all[0], "Edited", "Text").unwrap().len(),
        100
    );
    assert_eq!(app.delete("work", &all[1]).unwrap().len(), 99);
    assert_eq!(app.save("work", "One more", "Text").unwrap().len(), 100);
    assert_eq!(app.save("personal", "One more", "Text").unwrap().len(), 4);
}

#[test]
fn removing_a_mailbox_removes_its_snippets() {
    let app = App::new();
    let work = app.list("work");
    let old = app.save("personal", "Mine", "Text").unwrap();
    app.run(json!({"op":"remove","accountId":"personal"}));
    let gone = Err(StoreError::WrongAccount.into());
    assert_eq!(app.snippets("personal", "list", json!({})), gone);
    assert_eq!(app.save("personal", "Mine", "Text"), gone);

    // The same account ID, added again, is a new mailbox.
    let app = app.restart(|_| {});
    assert_eq!(app.snippets("personal", "list", json!({})), gone);
    app.run(json!({"op":"sample"}));
    let new = app.list("personal");
    assert_eq!(names(&new), STARTERS);
    assert!(ids(&new).is_disjoint(&ids(&old)));
    for snippet in &old {
        let edit = app.edit("personal", snippet, "Other", "Text");
        assert_eq!(edit, Err(Error::Unavailable));
        assert_eq!(app.delete("personal", snippet), Err(Error::Unavailable));
    }
    assert_eq!(app.list("personal"), new);
    assert_eq!(app.list("work"), work);
}

#[test]
fn turning_ai_on_and_off_leaves_snippets_alone() {
    let app = App::new();
    let all = app.save("work", "Mine", "Text").unwrap();
    for enabled in [true, false] {
        app.run(json!({"op":"setLocalAI","accountId":"work","enabled":enabled}));
        assert_eq!(app.list("work"), all);
    }
    app.run(json!({"op":"clearStyle","accountId":"work"}));
    assert_eq!(app.list("work"), all);
}

#[test]
fn nothing_is_readable_on_disk() {
    let app = App::new();
    let secret = "Gate code for the harbor cabin";
    let all = app.save("work", "Cabin directions", secret).unwrap();
    let id = named(&all, "Cabin directions")["id"].as_str().unwrap();
    let search = |dir: &Path| {
        let mut files = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            // Empty, and Windows doesn't let anyone read it while the app is open.
            if path.ends_with("mail.lock") {
                continue;
            }
            let bytes = std::fs::read(path).unwrap();
            for needle in [secret, "Cabin directions", id, "Find a time"] {
                let found = bytes.windows(needle.len()).any(|w| w == needle.as_bytes());
                assert!(!found, "{needle:?} is on disk");
            }
            files += 1;
        }
        // The catalog and both mailboxes.
        assert!(files >= 3);
    };
    // While it is open, recent changes are in a separate log file.
    search(app.dir.path());
    let app = app.restart(search);
    assert_eq!(app.list("work"), all);
}

#[test]
fn requests_must_be_complete() {
    let app = App::new();
    // Native clients may send every field, with null for those that don't apply.
    let nulls = json!({"id":null,"revision":null,"name":null,"text":null});
    let all = app.snippets("work", "list", nulls).unwrap();
    assert_eq!(names(&all), STARTERS);
    let create = json!({"id":null,"revision":null,"name":"Mine","text":"Text"});
    let all = app.snippets("work", "save", create).unwrap();
    let id = &named(&all, "Mine")["id"];
    for (action, fields) in [
        ("save", json!({"name":"Name"})),
        ("save", json!({"text":"Text"})),
        ("save", json!({"name":"Name","text":null})),
        ("save", json!({"name":["Name"],"text":"Text"})),
        ("save", json!({"id":7,"revision":1,"name":"A","text":"B"})),
        (
            "save",
            json!({"id":id,"revision":"1","name":"A","text":"B"}),
        ),
        ("delete", json!({"id":id})),
        ("delete", json!({"id":id,"revision":null})),
        ("delete", json!({"id":id,"revision":1.5})),
        ("delete", json!({"revision":1})),
        ("clear", json!({})),
        ("List", json!({})),
    ] {
        assert_eq!(app.snippets("work", action, fields), Err(Error::Invalid));
    }
    assert_eq!(app.list("work"), all);
}
