//! A cold start. A new process opens the store through the C interface and
//! asks for the first page, a conversation and a search.
use crate::{
    cell::check_store,
    client::{Client, Layer, ListPage},
    oracle::{Entry, Expect, PAGE},
    sys::{self, Memory, Priority, Usage},
};
use serde::{Deserialize, Serialize};
use spoke_bench::fixture;
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

const SEARCH: &str = "search.common";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Cold {
    /// From the request for a process to the first statement of `main`.
    pub launch_ns: u64,
    pub open_ns: u64,
    pub list_ns: u64,
    /// From the request for a process to the decoded first page.
    pub rows_ns: u64,
    pub thread_ns: u64,
    pub search_ns: u64,
    /// After the search. Nothing but the engine has been used by then.
    pub memory: Memory,
    /// Since the process started.
    pub usage: Usage,
}

/// `launch` is the time it took to reach `main`, which began at `start`.
pub fn run(
    store: &Path,
    launch: Duration,
    start: Instant,
    model: impl FnOnce() -> Result<Expect, String>,
) -> Result<Cold, String> {
    sys::prioritize(Priority::Person);
    let (client, open_ns) = Client::open(Layer::Bridge, store);
    let (inbox, list) = client.list(None, "", PAGE, 0);
    let rows = launch + start.elapsed();
    let first = inbox.rows.first().ok_or("the inbox is empty")?;
    let (messages, thread) = client.thread(&first.account_id, &first.thread_id);
    let query = fixture::queries(fixture::ANCHOR)
        .into_iter()
        .find(|query| query.name == SEARCH)
        .ok_or("the fixture has no such search")?;
    let (found, search) = client.list(None, &query.text, PAGE, 0);
    let (memory, usage) = (sys::memory(), sys::usage());
    client.close();

    let expect = model()?;
    let same = |page: &ListPage, expected: &[Entry]| {
        page.rows.len() == expected.len()
            && page.rows.iter().zip(expected).all(|(row, entry)| {
                (&row.account_id, &row.thread_id, row.at, row.count)
                    == (&entry.account, &entry.thread, entry.at, entry.count)
            })
    };
    let matches = expect.searches.iter().find(|search| search.name == SEARCH);
    let matches = &matches.ok_or("the model has no such search")?.page;
    let shown = expect.inbox.len().min(PAGE);
    assert!(same(&inbox, &expect.inbox[..shown]), "cold start: inbox");
    assert!(same(&found, matches), "cold start: search");
    let count = expect.inbox[0].count as usize;
    assert_eq!(messages.len(), count, "cold start: conversation");
    check_store(store, &expect, &BTreeMap::new());

    Ok(Cold {
        launch_ns: launch.as_nanos() as u64,
        open_ns,
        list_ns: list.total,
        rows_ns: rows.as_nanos() as u64,
        thread_ns: thread.total,
        search_ns: search.total,
        memory,
        usage,
    })
}
