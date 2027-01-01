//! Saved queries belong to the mailboxes in which they were created.
use serde_json::{Value, json};
use spoke_core::{Engine, Error};

fn call(app: &Engine, input: Value) -> Result<Value, Error> {
    app.execute(serde_json::from_value(input).unwrap())
}

#[test]
fn same_name_different_queries_stay_separate_across_edits() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &[28; 32]).unwrap();
    let run = |input| call(&app, input).unwrap();
    run(json!({"op":"sample"}));
    for (account, query) in [("work", "quote"), ("personal", "estimate")] {
        run(json!({"op":"saveSearch","accountId":account,"name":"Quotes","query":query}));
    }
    let read = || run(json!({"op":"savedSearches"}));
    let before = read();
    assert_eq!(
        before,
        json!([
            {"name":"Quotes","query":"estimate","accountIds":["personal"]},
            {"name":"Quotes","query":"quote","accountIds":["work"]}
        ])
    );
    assert_eq!(
        run(json!({"op":"savedSearches","accountId":"work"})),
        json!([before[1]])
    );
    let change = |owners: &[&str], query: &str, remove: bool| {
        call(
            &app,
            json!({"op":"editSavedSearch","accountIds":owners,"name":"Quotes","query":query,"remove":remove}),
        )
    };
    let all = &["personal", "work"];
    assert_eq!(change(all, "ceramics", false), Err(Error::Conflict));
    assert_eq!(change(all, "estimate", true), Err(Error::Conflict));
    assert_eq!(
        change(&["work", "gone"], "quote", true),
        Err(Error::Store(spoke_store::Error::WrongAccount))
    );
    assert_eq!(change(&[], "quote", true), Err(Error::Invalid));
    assert_eq!(
        change(&["work", "work"], "quote", true),
        Err(Error::Invalid)
    );
    assert_eq!(before, read());
    change(&["personal"], "estimate", true).unwrap();
    assert_eq!(read(), json!([before[1]]));
    // The first mailbox is empty. Do not add a copy there before checking the second.
    assert_eq!(change(all, "estimate", false), Err(Error::Conflict));
    assert_eq!(read(), json!([before[1]]));
    change(all, "quote", false).unwrap();
    let combined = read();
    assert_eq!(
        combined,
        json!([{"name":"Quotes","query":"quote","accountIds":all}])
    );
    assert_eq!(
        change(&["personal"], "estimate", true),
        Err(Error::Conflict)
    );
    assert_eq!(combined, read());
    change(all, "quote", true).unwrap();
    assert_eq!(read(), json!([]));
}
