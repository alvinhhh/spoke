//! Runs the program itself on a small mailbox: import, every cell, cold
//! starts, receipts and cleanup.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// A directory below the system's temporary one, removed at the end.
struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        let name = format!("spoke-pipeline-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn text(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn bench(arguments: &[&str]) -> Output {
    let program = env!("CARGO_BIN_EXE_spoke-bench");
    Command::new(program).args(arguments).output().unwrap()
}
fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_small_run_checks_every_response_and_cleans_up() {
    let temp = Temp::new("small");
    let (stores, out) = (temp.text("stores"), temp.text("out"));
    let options = ["--per-account", "400", "--samples", "2"];
    let run = bench(&[&["smoke", "--dir", &stores, "--out", &out], &options[..]].concat());
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{errors}");
    assert!(!Path::new(&stores).exists(), "the mail stores were left");

    let out = Path::new(&out);
    let receipt = read(&out.join("receipt.json"));
    assert_eq!(receipt["benchmark"], false);
    let cells = receipt["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 4);
    for name in cells {
        let cell = read(&out.join(name.as_str().unwrap()));
        let ops = cell["ops"].as_object().unwrap();
        // 9 lists and openings, 2 actions, their 2 results, star, read, the
        // change feed and 17 searches.
        assert_eq!(ops.len(), 33, "{name}");
        for (operation, samples) in ops {
            let expected = if operation == "changes" { 4 } else { 2 };
            let count = samples["total"].as_array().unwrap().len();
            assert_eq!(count, expected, "{name} {operation}");
        }
        let pages = cell["pages"]["hold"].as_array().unwrap().len();
        assert_eq!(pages > 0, cell["load"] == "backfill", "{name}: {pages}");
    }
    let warm = &receipt["cold"][0];
    assert_eq!(warm["cache"], "warm");
    assert!(warm["cold"]["rows_ns"].as_u64() > warm["cold"]["open_ns"].as_u64());

    let report = fs::read_to_string(out.join("report.md")).unwrap();
    assert!(report.starts_with("# Not a benchmark"));
    let again = bench(&["report", "--out", out.to_str().unwrap()]);
    let again = String::from_utf8(again.stdout).unwrap();
    assert_eq!(again.trim_end(), report.trim_end());
}

#[test]
fn a_run_that_would_not_count_does_not_start() {
    let temp = Temp::new("refused");
    let (stores, out) = (temp.text("stores"), temp.text("out"));
    let run = bench(&["run", "--samples", "1", "--dir", &stores, "--out", &out]);
    assert_eq!(run.status.code(), Some(2));
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(errors.contains("not the standard workload"), "{errors}");
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
}

#[test]
fn a_directory_with_files_is_left_alone() {
    let temp = Temp::new("foreign");
    let note = temp.0.join("note.txt");
    fs::write(&note, "mine").unwrap();
    let (used, new) = (temp.0.to_str().unwrap(), temp.text("new"));
    for places in [
        ["--dir", used, "--out", &new],
        ["--dir", &new, "--out", used],
    ] {
        let run = bench(&[&["smoke"], &places[..]].concat());
        assert_eq!(run.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&run.stderr).contains("is not empty"));
        assert_eq!(fs::read_to_string(&note).unwrap(), "mine");
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 1);
    }
}

/// cargo test --release -p spoke-bench --test pipeline related_search -- --ignored --nocapture
#[test]
#[ignore = "seeds both encrypted mailboxes with 50,000 synthetic messages"]
fn related_search_first_page() {
    use spoke_core::{Engine, Request};
    use std::time::Instant;

    let root = Temp::new("related");
    let engine = Engine::open(&root.0, &[93; 32]).unwrap();
    let seed = engine
        .execute(Request::BenchmarkSeed { per_account: None })
        .unwrap();
    assert_eq!(seed["messages"], 50_000);
    let list = |query: &str| {
        engine
            .execute(Request::List {
                account_id: None,
                view: None,
                query: Some(query.into()),
                limit: Some(60),
                offset: None,
            })
            .unwrap()
    };
    let mut saw_related = false;
    for query in [
        "trips",
        "invoices",
        "flight receipts",
        "quarterly forecast",
        "has:attachment trips",
        "postponed",
        "quarterly forecast redelivery",
        "magnolias aurora kaleidoscope",
    ] {
        let expanded = format!("is:related {query}");
        let exact = list(query);
        let literal = exact["rows"].as_array().unwrap();
        let mut timings = Vec::new();
        let mut added = 0;
        for _ in 0..100 {
            let start = Instant::now();
            let result = list(&expanded);
            timings.push(start.elapsed());
            let rows = result["rows"].as_array().unwrap();
            if query == "quarterly forecast redelivery" {
                assert!(rows.is_empty());
                assert_eq!(result["shorterQuery"], "quarterly forecast");
            } else if query == "magnolias aurora kaleidoscope" {
                assert!(rows.is_empty());
                assert!(result.get("shorterQuery").is_none());
            }
            assert!(
                rows.starts_with(literal),
                "literal results changed for {query}"
            );
            assert!(
                rows[literal.len()..]
                    .iter()
                    .all(|row| row["related"] == true)
            );
            added = rows.len() - literal.len();
            saw_related |= added != 0;
        }
        timings.sort_unstable();
        println!(
            "{query}: {} literal, {added} related, p50 {:?}, p95 {:?}",
            literal.len(),
            timings[49],
            timings[94]
        );
    }
    assert!(saw_related);
}
