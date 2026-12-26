//! Test-only commands for native release measurements. No attached mailbox
//! can be used for seeding. The normal library omits these commands and data.
use super::*;
use spoke_mail_fixture::{ACCOUNT_MESSAGES, ANCHOR, accounts, fixture_page};

use std::time::Instant;

const PAGE: usize = 12;

// Calls are synchronous but several native worker threads can call the engine
// at the same time. A thread-local sample keeps the timing on the right call
// without changing the mail result or taking another lock.
thread_local! {
    static COMMAND_WAIT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

pub(super) fn acquired(requested: Instant) -> Instant {
    let now = Instant::now();
    COMMAND_WAIT.set(Some((now - requested).as_nanos() as u64));
    now
}

impl Engine {
    pub fn run_profiled(&self, request: Request, cancel: Cancel) -> Result<(Value, Option<u64>)> {
        COMMAND_WAIT.set(None);
        let result = self.run(request, cancel)?;
        Ok((result, COMMAND_WAIT.take()))
    }
}

/// Split a list call into time queued behind other commands and time
/// assembling the page (queries, ordering and constructing the result).
pub(super) fn list_times(mut page: Value, requested: Instant, acquired: Instant) -> Value {
    let read = acquired.elapsed();
    page["storeWaitNs"] = json!((acquired - requested).as_nanos() as u64);
    page["storeReadNs"] = json!(read.as_nanos() as u64);
    page
}

// Match DispatchTime, System.nanoTime and Stopwatch on the native targets.
// This module is absent from ordinary builds.
#[cfg(any(target_vendor = "apple", target_os = "android"))]
fn uptime_ns() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    #[cfg(target_vendor = "apple")]
    let clock = libc::CLOCK_UPTIME_RAW;
    #[cfg(target_os = "android")]
    let clock = libc::CLOCK_MONOTONIC;
    // SAFETY: a valid, writable timespec lives until clock_gettime returns.
    let code = unsafe { libc::clock_gettime(clock, &mut time) };
    if code == 0 {
        (time.tv_sec as u64) * 1_000_000_000 + time.tv_nsec as u64
    } else {
        0
    }
}

#[cfg(windows)]
fn uptime_ns() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryPerformanceCounter(count: *mut i64) -> i32;
        fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
    }
    let (mut count, mut frequency) = (0i64, 0i64);
    // SAFETY: both pointers refer to writable integers for the duration of the calls.
    let read = unsafe {
        QueryPerformanceFrequency(&mut frequency) != 0 && QueryPerformanceCounter(&mut count) != 0
    };
    if read && frequency > 0 && count > 0 {
        (count as u128 * 1_000_000_000 / frequency as u128) as u64
    } else {
        0
    }
}

#[cfg(not(any(target_vendor = "apple", target_os = "android", windows)))]
fn uptime_ns() -> u64 {
    0
}

fn cursor(end: usize) -> String {
    json!({
        "streams":[{"folder":"all","cursor":null,"next":end.to_string(),"rounds":0}],
        "turn":0, "discovered":0, "benchmarkIndex":end.max(ACCOUNT_MESSAGES),
    })
    .to_string()
}

fn next(mailbox: &Mailbox) -> Result<usize> {
    if !mailbox.account.sample || mailbox.get::<bool>("benchmark")? != Some(true) {
        return Err(Error::WrongAccount);
    }
    mailbox
        .get::<Value>("sync")?
        .and_then(|cursor| cursor["benchmarkIndex"].as_u64())
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n >= ACCOUNT_MESSAGES && *n <= ACCOUNT_MESSAGES * 4)
        .ok_or(Error::Invalid)
}

impl Engine {
    pub(super) fn seed_benchmark(
        &self,
        per_account: Option<usize>,
        cancel: &Cancel,
    ) -> Result<Value> {
        let count = per_account.unwrap_or(ACCOUNT_MESSAGES);
        if !(1..=ACCOUNT_MESSAGES).contains(&count) {
            return Err(Error::Invalid);
        }
        let accounts = accounts();
        let mut state = self.lock()?;
        if !state.store.accounts().is_empty() {
            return Err(Error::Conflict);
        }
        for account in &accounts {
            state.store.register(account.clone())?;
        }
        // Only run on a fresh, disposable store, before the first measured
        // launch. A cancelled or interrupted import cannot pass the count gate.
        for start in (0..count).step_by(PAGE) {
            let end = (start + PAGE).min(count);
            for account in &accounts {
                check(cancel)?;
                let page = fixture_page(account, start, end - start, ANCHOR);
                online::commit_page(&mut state, &account.id, &page, &cursor(end), end < count)?;
            }
        }
        for account in accounts {
            let mailbox = state.store.mailbox(&account.id)?;
            if mailbox.count()? != count as i64 {
                return Err(Error::Internal);
            }
            mailbox.set("seeded", &true)?;
            mailbox.set("benchmark", &true)?;
        }
        state.changed(vec![]);
        Ok(
            json!({"messages":count * 2,"pageSize":PAGE,"anchor":ANCHOR,"debugAssertions":cfg!(debug_assertions)}),
        )
    }

    pub(super) fn backfill_benchmark(&self, id: &str, cancel: &Cancel) -> Result<Value> {
        let timer = Instant::now();
        let state = self.lock()?;
        let mut wait = timer.elapsed();
        let timer = Instant::now();
        // Sample inside each guard so the intervals exclude time waiting for the lock.
        let lookup_start = uptime_ns();
        let mailbox = state.store.mailbox(id)?;
        let start = next(mailbox)?;
        let account = mailbox.account.clone();
        let generation = mailbox.generation.clone();
        let lookup_end = uptime_ns();
        drop(state);
        let mut hold = timer.elapsed();
        let page = fixture_page(&account, start, PAGE, ANCHOR);
        let timer = Instant::now();
        let mut state = self.lock()?;
        wait += timer.elapsed();
        let timer = Instant::now();
        let write_start = uptime_ns();
        check(cancel)?;
        let mailbox = state.store.mailbox(id)?;
        if mailbox.generation != generation || next(mailbox)? != start {
            return Err(Error::Conflict);
        }
        let before_count_start = uptime_ns();
        let count = mailbox.count()?;
        let before_count_end = uptime_ns();
        let cursor = cursor(start + PAGE);
        let commit_start = uptime_ns();
        online::commit_page(&mut state, id, &page, &cursor, true)?;
        let commit_end = uptime_ns();
        let mailbox = state.store.mailbox(id)?;
        let page_timing = mailbox.take_page_timing().ok_or(Error::Internal)?;
        let after_count_start = uptime_ns();
        let new_count = mailbox.count()?;
        let after_count_end = uptime_ns();
        let inserted = new_count - count;
        if inserted != PAGE as i64 {
            return Err(Error::Internal);
        }
        let write_end = uptime_ns();
        drop(state);
        hold += timer.elapsed();
        let timer = Instant::now();
        let mut state = self.lock()?;
        wait += timer.elapsed();
        let timer = Instant::now();
        let status_start = uptime_ns();
        online::record_result(&mut state, id, &generation, &Ok(Value::Null))?;
        let status_end = uptime_ns();
        drop(state);
        hold += timer.elapsed();
        Ok(json!({
            "accountId": id,
            "next": start + PAGE,
            "messages": inserted,
            "debugAssertions": cfg!(debug_assertions),
            "commitStartNs": commit_start,
            "commitEndNs": commit_end,
            "lockTiming": {
                "lookupStartNs": lookup_start,
                "lookupEndNs": lookup_end,
                "writeStartNs": write_start,
                "beforeCountStartNs": before_count_start,
                "beforeCountEndNs": before_count_end,
                "afterCountStartNs": after_count_start,
                "afterCountEndNs": after_count_end,
                "writeEndNs": write_end,
                "statusStartNs": status_start,
                "statusEndNs": status_end,
            },
            "pageTiming": page_timing,
            "waitNs": wait.as_nanos() as u64,
            "holdNs": hold.as_nanos() as u64,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_seeds_or_backfills_the_user_sample() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &[9; 32]).unwrap();
        engine.execute(Request::Sample).unwrap();
        assert_eq!(
            engine.execute(Request::BenchmarkSeed { per_account: None }),
            Err(Error::Conflict)
        );
        assert_eq!(
            engine.backfill_benchmark("work", &Cancel::default()),
            Err(Error::WrongAccount)
        );
    }

    #[test]
    fn native_import_has_two_accounts_and_checks_the_resume_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let key = &[1; 32];
        let engine = Engine::open(dir.path(), key).unwrap();
        assert_eq!(
            engine.seed_benchmark(Some(0), &Cancel::default()),
            Err(Error::Invalid)
        );
        let request = serde_json::from_str(r#"{"op":"benchmarkSeed","perAccount":17}"#).unwrap();
        assert_eq!(engine.execute(request).unwrap()["messages"], 34);
        let list = serde_json::from_value(json!({"op":"list","limit":5})).unwrap();
        let page = engine.execute(list).unwrap();
        assert_eq!(page["rows"].as_array().unwrap().len(), 5);
        assert!(page["storeWaitNs"].as_u64().is_some());
        assert!(page["storeReadNs"].as_u64().unwrap() > 0);
        drop(engine);
        let engine = Engine::open(dir.path(), key).unwrap();
        for account in accounts() {
            {
                let state = engine.lock().unwrap();
                let mailbox = state.store.mailbox(&account.id).unwrap();
                assert_eq!(mailbox.count().unwrap(), 17);
                assert!(!mailbox.status().unwrap().0);
                assert_eq!(next(mailbox), Ok(ACCOUNT_MESSAGES));
            }
            let receipt = engine
                .backfill_benchmark(&account.id, &Cancel::default())
                .unwrap();
            assert_eq!(receipt["next"], ACCOUNT_MESSAGES + PAGE);
            assert_eq!(receipt["messages"], PAGE);
            assert_eq!(receipt["debugAssertions"], cfg!(debug_assertions));
            let locks = &receipt["lockTiming"];
            assert_eq!(locks.as_object().unwrap().len(), 10);
            let timestamps = [
                &locks["lookupStartNs"],
                &locks["lookupEndNs"],
                &locks["writeStartNs"],
                &locks["beforeCountStartNs"],
                &locks["beforeCountEndNs"],
                &receipt["commitStartNs"],
                &receipt["commitEndNs"],
                &locks["afterCountStartNs"],
                &locks["afterCountEndNs"],
                &locks["writeEndNs"],
                &locks["statusStartNs"],
                &locks["statusEndNs"],
            ]
            .map(|value| value.as_u64().unwrap());
            if cfg!(any(target_vendor = "apple", target_os = "android", windows)) {
                assert!(timestamps[0] > 0);
                assert!(timestamps.is_sorted(), "{timestamps:?}");
                assert!(receipt["commitEndNs"].as_u64() > receipt["commitStartNs"].as_u64());
            } else {
                assert_eq!(timestamps, [0; 12]);
            }
            let timing = &receipt["pageTiming"];
            let prepare = timing["prepareNs"].as_u64().unwrap();
            let transaction = timing["transactionNs"].as_u64().unwrap();
            assert!(prepare > 0 && transaction > 0);
            assert!(prepare + transaction <= receipt["holdNs"].as_u64().unwrap());
            assert!(timing["walFrames"].as_u64().is_some());
            assert!(timing["walCopied"].as_u64() <= timing["walFrames"].as_u64());
            assert!(timing["automaticAt"].as_u64().unwrap() > 0);
            assert!(receipt["holdNs"].as_u64().unwrap() > 0);
            assert!(receipt["waitNs"].as_u64().is_some());
            let state = engine.lock().unwrap();
            let mailbox = state.store.mailbox(&account.id).unwrap();
            assert_eq!(mailbox.count().unwrap(), 17 + PAGE as i64);
            assert!(mailbox.status().unwrap().0);
            assert_eq!(next(mailbox).unwrap(), ACCOUNT_MESSAGES + PAGE);
        }
    }
}
