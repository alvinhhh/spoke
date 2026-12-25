//! Markdown for the fixture and for the receipts of a run.
use crate::{
    Receipt,
    cell::{Cell, Samples},
    cold::Cold,
    oracle::{Entry, Expect},
    stats::{Summary, ms, summarize},
};
use spoke_bench::fixture;
use std::fmt::Write;

/// Operations in the order of the tables. The searches follow.
const OPERATIONS: [&str; 16] = [
    "list.inbox",
    "list.deep",
    "thread.single",
    "thread.typical",
    "thread.medium",
    "thread.long",
    "thread.longest",
    "thread.recent",
    "thread.random",
    "archive",
    "feedback.archive",
    "undo",
    "feedback.undo",
    "star",
    "read",
    "changes",
];
/// Operations that follow another one without a pause.
const FOLLOWING: [&str; 3] = ["feedback.archive", "feedback.undo", "changes"];
const MISSING: &str = "not measured";

fn three(s: &Summary) -> String {
    format!("{} / {} / {}", ms(s.p50), ms(s.p95), ms(s.p99))
}
fn mib(bytes: Option<u64>) -> String {
    bytes.map_or(MISSING.into(), |b| format!("{:.1}", b as f64 / 1_048_576.0))
}
fn percent(share: Option<f64>) -> String {
    share.map_or(MISSING.into(), |share| format!("{:.1}%", share * 100.0))
}
fn or_unknown(text: &str) -> &str {
    if text.is_empty() { "unknown" } else { text }
}
fn row(out: &mut String, columns: &[String]) {
    let _ = writeln!(out, "| {} |", columns.join(" | "));
}
fn head(out: &mut String, columns: &[&str]) {
    let _ = writeln!(out, "| {} |", columns.join(" | "));
    let _ = writeln!(out, "|{}", "---|".repeat(columns.len()));
}

/// The rounds of one layer under one load.
struct Kind<'a>(Vec<&'a Cell>);
impl<'a> Kind<'a> {
    fn new(cells: &'a [Cell], layer: &str, load: &str) -> Self {
        let same = cells.iter().filter(|c| c.layer == layer && c.load == load);
        Self(same.collect())
    }
    /// One measure of one operation over all rounds.
    fn all(&self, operation: &str, pick: fn(&Samples) -> &Vec<u64>) -> Option<Summary> {
        let rounds = self.0.iter().filter_map(|cell| cell.ops.get(operation));
        let samples: Vec<u64> = rounds.flat_map(|s| pick(s).iter().copied()).collect();
        (!samples.is_empty()).then(|| summarize(&samples))
    }
    /// Median of the JSON work that the library does inside `spoke_call`.
    fn wrapping(&self, operation: &str) -> Option<u64> {
        let rounds = self.0.iter().filter_map(|cell| cell.ops.get(operation));
        let rest = rounds.flat_map(|s| s.call.iter().zip(&s.engine));
        let rest: Vec<u64> = rest
            .map(|(call, engine)| call.saturating_sub(*engine))
            .collect();
        (!rest.is_empty()).then(|| summarize(&rest).p50)
    }
    /// Lowest and highest p95 of a single round.
    fn spread(&self, operation: &str) -> String {
        let rounds = self.0.iter().filter_map(|cell| cell.ops.get(operation));
        let p95: Vec<u64> = rounds.map(|s| summarize(&s.total).p95).collect();
        match (p95.iter().min(), p95.iter().max()) {
            (Some(low), Some(high)) => format!("{} to {}", ms(*low), ms(*high)),
            _ => MISSING.into(),
        }
    }
}

/// Accounts, identifiers, searches and counts of the fixture.
pub fn contract(expect: &Expect) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} messages per account. The newest is dated {} at the latest.\n",
        expect.per_account,
        fixture::iso_date(expect.anchor)
    );
    head(
        &mut out,
        &[
            "account",
            "provider",
            "conversations",
            "in the inbox",
            "unread messages",
            "messages with files",
            "longest",
            "body bytes p50 / p95 / max",
            "digest",
        ],
    );
    for account in &expect.accounts {
        let s = &expect.stats[&account.id];
        let bytes = &s.body_bytes;
        row(
            &mut out,
            &[
                account.id.clone(),
                format!("{:?}", account.provider),
                s.threads.to_string(),
                s.inbox_threads.to_string(),
                s.unread_messages.to_string(),
                s.messages_with_files.to_string(),
                s.longest.to_string(),
                format!("{} / {} / {}", bytes.p50, bytes.p95, bytes.max),
                format!("`{}`", s.digest),
            ],
        );
    }
    out.push_str(
        "\nConversations of 1, 2, 3, 4-5, 6-10, 11-30, 31-60 and 61 or more messages:\n\n",
    );
    for account in &expect.accounts {
        let sizes = &expect.stats[&account.id].sizes;
        let _ = writeln!(out, "- {}: {sizes:?}", account.id);
    }
    out.push('\n');
    head(
        &mut out,
        &[
            "operation",
            "account",
            "conversation",
            "messages",
            "body bytes",
        ],
    );
    for opening in &expect.canonical {
        let entry = &opening.entry;
        row(
            &mut out,
            &[
                opening.name.clone(),
                entry.account.clone(),
                format!("`{}`", entry.thread),
                entry.count.to_string(),
                opening.body_bytes.to_string(),
            ],
        );
    }
    out.push('\n');
    head(
        &mut out,
        &[
            "operation",
            "query",
            "account",
            "matching messages",
            "matching conversations",
        ],
    );
    for search in &expect.searches {
        row(
            &mut out,
            &[
                search.name.clone(),
                format!("`{}`", search.text),
                search.account.clone().unwrap_or("all".into()),
                search.messages.to_string(),
                search.threads.to_string(),
            ],
        );
    }
    let some = |entries: &[Entry]| {
        let names = entries.iter().take(3).map(|e| format!("`{}`", e.thread));
        names.collect::<Vec<_>>().join(", ")
    };
    let _ = writeln!(
        out,
        "\nThe unified inbox has {} conversations. It starts with {}.\n",
        expect.inbox_threads,
        some(&expect.inbox)
    );
    for (action, pool) in [
        ("archive and undo", &expect.archive),
        ("star", &expect.star),
        ("read", &expect.read),
    ] {
        let _ = writeln!(
            out,
            "- {action}: one of {} conversations, such as {}",
            pool.len(),
            some(pool)
        );
    }
    out
}

pub fn render(receipt: &Receipt, expect: &Expect, cells: &[Cell]) -> String {
    let mut out = String::new();
    summary(&mut out, receipt);
    let mut operations: Vec<&str> = OPERATIONS.to_vec();
    operations.extend(expect.searches.iter().map(|s| s.name.as_str()));
    targets(&mut out, &operations, cells);
    out.push_str(
        "\nThe tables give milliseconds as p50 / p95 / p99 over all rounds. `direct` is a typed call of the engine. `bridge` is the whole round trip of an app: encode the request as JSON, call the C function, decode typed values, free the response.\n",
    );
    for (title, load) in [("Idle", "idle"), ("During backfill", "backfill")] {
        operation_table(&mut out, title, load, &operations, cells);
    }
    steps(&mut out, &operations, cells);
    backfill(&mut out, cells);
    cold_starts(&mut out, receipt);
    process(&mut out, receipt, cells);
    out
}

fn summary(out: &mut String, receipt: &Receipt) {
    if receipt.benchmark {
        out.push_str("# Benchmark\n\n");
    } else {
        let _ = writeln!(
            out,
            "# Not a benchmark\n\nThese numbers do not count: {}.\n",
            receipt.problems.join("; ")
        );
    }
    let (host, build, seed) = (&receipt.host, &receipt.build, &receipt.seed);
    let s = &receipt.settings;
    let gibibytes = host
        .memory
        .map_or("unknown".into(), |b| (b >> 30).to_string());
    let _ = writeln!(
        out,
        "- Run: {} to {}\n- Host: {}, {}, {} processors, {gibibytes} GiB, {}, stores on {}",
        receipt.started,
        receipt.finished,
        or_unknown(&host.model),
        or_unknown(&host.processor),
        or_unknown(&host.cores),
        or_unknown(&host.system),
        or_unknown(&host.file_system),
    );
    let _ = writeln!(
        out,
        "- Build: {} for {}, optimization level {} with {}, sources {} at {}",
        build.profile,
        build.target,
        build.opt_level,
        build.release,
        build.sources,
        or_unknown(&build.commit),
    );
    let _ = writeln!(out, "- Compiler: {}", build.rustc);
    let _ = writeln!(
        out,
        "- Workload: {} messages per account, {} rounds, {} samples per operation and cell, mean pause {} ms, {}-{} ms after a sync page",
        s.per_account, s.rounds, s.samples, s.pace.think, s.pace.gap.0, s.pace.gap.1,
    );
    let _ = writeln!(
        out,
        "- Mail store: {} files, {} MiB, imported in {} s",
        seed.files,
        mib(Some(seed.bytes)),
        seed.ns / 1_000_000_000,
    );
    if !receipt.unchecked.is_empty() {
        let _ = writeln!(out, "- Not checked here: {}", receipt.unchecked.join(", "));
    }
}

fn targets(out: &mut String, operations: &[&str], cells: &[Cell]) {
    out.push_str(
        "\n## The engine's share of the targets\n\nWorst p95 of the `bridge` operations in each group. The targets run from input to the first visible result, so the app's own time comes on top.\n\n",
    );
    head(out, &["group", "target ms", "idle", "during backfill"]);
    for (group, target, prefixes) in [
        ("cached conversation", 100, &["thread."][..]),
        ("action", 100, &["feedback.", "star", "read"]),
        ("first search results", 250, &["search."]),
    ] {
        let worst = |load: &str| {
            let kind = Kind::new(cells, "bridge", load);
            operations
                .iter()
                .filter(|op| prefixes.iter().any(|prefix| op.starts_with(prefix)))
                .filter_map(|op| Some((kind.all(op, |s| &s.total)?.p95, *op)))
                .max()
                .map_or(MISSING.into(), |(p95, op)| {
                    let over = if p95 > target * 1_000_000 {
                        ", over"
                    } else {
                        ""
                    };
                    format!("{} ({op}){over}", ms(p95))
                })
        };
        row(
            out,
            &[
                group.into(),
                target.to_string(),
                worst("idle"),
                worst("backfill"),
            ],
        );
    }
}

fn operation_table(out: &mut String, title: &str, load: &str, operations: &[&str], cells: &[Cell]) {
    let direct = Kind::new(cells, "direct", load);
    let bridge = Kind::new(cells, "bridge", load);
    let _ = writeln!(out, "\n## {title}\n");
    head(
        out,
        &[
            "operation",
            "samples",
            "direct",
            "bridge",
            "bridge p95 by round",
            "bridge CPU p50 / p95",
            "response KiB",
        ],
    );
    for op in operations {
        let (Some(typed), Some(total), Some(bytes)) = (
            direct.all(op, |s| &s.total),
            bridge.all(op, |s| &s.total),
            bridge.all(op, |s| &s.bytes),
        ) else {
            continue;
        };
        let cpu = bridge.all(op, |s| &s.cpu);
        row(
            out,
            &[
                (*op).into(),
                total.n.to_string(),
                three(&typed),
                three(&total),
                bridge.spread(op),
                cpu.map_or(MISSING.into(), |c| format!("{} / {}", ms(c.p50), ms(c.p95))),
                format!("{:.1}", bytes.p50 as f64 / 1024.0),
            ],
        );
    }
}

fn steps(out: &mut String, operations: &[&str], cells: &[Cell]) {
    let bridge = Kind::new(cells, "bridge", "idle");
    out.push_str(
        "\n## Steps of an idle bridge request\n\nMedians in milliseconds. `engine` is the work a direct call would do. The other columns are the cost of the interface.\n\n",
    );
    head(
        out,
        &[
            "operation",
            "encode the request",
            "engine",
            "JSON inside the library",
            "decode the response",
            "free",
        ],
    );
    for op in operations {
        let median = |pick| bridge.all(op, pick).map(|summary| summary.p50);
        let columns = [
            median(|s| &s.encode),
            median(|s| &s.engine),
            bridge.wrapping(op),
            median(|s| &s.decode),
            median(|s| &s.free),
        ];
        if let Some(columns) = columns.into_iter().collect::<Option<Vec<_>>>() {
            let columns = columns.into_iter().map(ms);
            row(
                out,
                &std::iter::once((*op).into())
                    .chain(columns)
                    .collect::<Vec<_>>(),
            );
        }
    }
}

/// Share of the requests after a random pause that began while a sync page
/// held the engine's lock.
fn met(cell: &Cell) -> Option<f64> {
    let pages = &cell.pages;
    let mut starts = cell
        .ops
        .iter()
        .filter(|(name, _)| !FOLLOWING.contains(&name.as_str()))
        .flat_map(|(_, samples)| &samples.at)
        .peekable();
    starts.peek()?;
    let (mut all, mut held) = (0, 0);
    for at in starts {
        let next = pages.end.partition_point(|end| end < at);
        all += 1;
        held += usize::from(
            pages
                .end
                .get(next)
                .zip(pages.hold.get(next))
                .is_some_and(|(end, hold)| end.saturating_sub(*hold) <= *at),
        );
    }
    Some(f64::from(held as u32) / f64::from(all as u32))
}

fn backfill(out: &mut String, cells: &[Cell]) {
    out.push_str(
        "\n## Sync pages during backfill\n\nThe lock is the engine's own. The last two columns must be close. If fewer requests met the lock than its share of the time, the pauses hid some of the waiting.\n\n",
    );
    head(
        out,
        &[
            "cell",
            "pages",
            "pages per second",
            "lock held ms p50 / p95 / p99",
            "longest ms",
            "time the lock was held",
            "requests that met it",
        ],
    );
    for cell in cells.iter().filter(|cell| cell.load == "backfill") {
        let hold = summarize(&cell.pages.hold);
        let window = cell.window_ns as f64;
        let held = cell.pages.hold.iter().sum::<u64>() as f64 / window;
        row(
            out,
            &[
                format!("{} {}", cell.round, cell.layer),
                hold.n.to_string(),
                format!("{:.1}", hold.n as f64 * 1e9 / window),
                three(&hold),
                ms(hold.max),
                percent(Some(held)),
                percent(met(cell)),
            ],
        );
    }
}

fn cold_starts(out: &mut String, receipt: &Receipt) {
    out.push_str(
        "\n## Cold starts\n\nA new process for each, through the C interface. Milliseconds, p50 / max. `warm` had the store's files in the file cache and `evicted` did not. The program itself was cached in both.\n\n",
    );
    head(
        out,
        &[
            "file cache",
            "runs",
            "store still cached",
            "launch",
            "spoke_open",
            "first page",
            "launch to first page",
            "first conversation",
            "first search",
            "peak memory MiB",
            "read from disk MiB",
        ],
    );
    for cache in ["warm", "evicted"] {
        let same = receipt.cold.iter().filter(|run| run.cache == cache);
        let runs: Vec<_> = same.collect();
        if runs.is_empty() {
            continue;
        }
        let time = |pick: fn(&Cold) -> u64| {
            let s = summarize(&runs.iter().map(|r| pick(&r.cold)).collect::<Vec<_>>());
            format!("{} / {}", ms(s.p50), ms(s.max))
        };
        let most = |pick: fn(&Cold) -> Option<u64>| runs.iter().filter_map(|r| pick(&r.cold)).max();
        let still = runs.iter().filter_map(|r| r.still_cached);
        row(
            out,
            &[
                cache.into(),
                runs.len().to_string(),
                if cache == "warm" {
                    "all".into()
                } else {
                    percent(still.reduce(f64::max))
                },
                time(|c| c.launch_ns),
                time(|c| c.open_ns),
                time(|c| c.list_ns),
                time(|c| c.rows_ns),
                time(|c| c.thread_ns),
                time(|c| c.search_ns),
                mib(most(|c| c.memory.peak)),
                mib(most(|c| c.usage.read_bytes)),
            ],
        );
    }
}

fn process(out: &mut String, receipt: &Receipt, cells: &[Cell]) {
    let _ = writeln!(
        out,
        "\n## Memory and processor time\n\nMemory is the {} of the measuring process in MiB. It includes the expected results and the samples, so compare it with the value before the store was opened. Processor time is relative to the timed window, over all threads. Time spent waiting for a processor shows pressure from other programs.\n",
        receipt.memory_kind
    );
    head(
        out,
        &[
            "cell",
            "open ms",
            "before open",
            "after open",
            "warmed up",
            "end",
            "peak",
            "window s",
            "processor time",
            "waiting for a processor",
            "read MiB",
            "written MiB",
            "load before / after",
        ],
    );
    let share = |part: Option<u64>, window: u64| Some(part? as f64 / window as f64);
    let load = |load: Option<f64>| load.map_or(MISSING.into(), |load| format!("{load:.1}"));
    for cell in cells {
        let (memory, usage) = (&cell.memory, &cell.usage);
        row(
            out,
            &[
                format!("{} {} {}", cell.round, cell.layer, cell.load),
                ms(cell.open_ns),
                mib(memory.before_open.now),
                mib(memory.after_open.now),
                mib(memory.warm.now),
                mib(memory.end.now),
                mib(memory.end.peak),
                format!("{:.1}", cell.window_ns as f64 / 1e9),
                percent(share(usage.cpu_ns(), cell.window_ns)),
                percent(share(usage.waiting_ns, cell.window_ns)),
                mib(usage.read_bytes),
                mib(usage.written_bytes),
                format!("{} / {}", load(cell.before.load), load(cell.after.load)),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_that_met_a_page_are_counted() {
        let mut cell = Cell {
            layer: "bridge".into(),
            load: "backfill".into(),
            round: 1,
            prioritized: false,
            open_ns: 0,
            window_ns: 1_000,
            checked: 0,
            ops: Default::default(),
            pages: Default::default(),
            messages: Default::default(),
            memory: Default::default(),
            usage: Default::default(),
            before: Default::default(),
            after: Default::default(),
        };
        assert_eq!(met(&cell), None);
        // The lock was held from 90 to 100 and from 280 to 300.
        cell.pages.end = vec![100, 300];
        cell.pages.hold = vec![10, 20];
        let at = |at: &[u64]| Samples {
            at: at.to_vec(),
            ..Default::default()
        };
        cell.ops.insert("archive".into(), at(&[89, 90, 100, 101]));
        cell.ops
            .insert("list.inbox".into(), at(&[279, 299, 301, 900]));
        cell.ops.insert("changes".into(), at(&[95, 95, 95]));
        assert_eq!(met(&cell), Some(3.0 / 8.0));
    }
}
