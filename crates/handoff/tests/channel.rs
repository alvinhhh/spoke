//! The channel itself, as any other program of the same user could reach it.
#![cfg(unix)]
mod support;
use serde_json::{Value, json};
use spoke_handoff::{Error, Phase};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::{fs::PermissionsExt, fs::symlink, net::UnixStream},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use support::*;

const MINUTE: Duration = Duration::from_secs(60);

fn dial(channel: &str) -> UnixStream {
    let stream = UnixStream::connect(channel_dir(channel).join("socket")).unwrap();
    // macOS refuses this once the host has hung up. Then a read can't block anyway.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    stream
}

fn frame(body: &str) -> Vec<u8> {
    [&(body.len() as u32).to_be_bytes()[..], body.as_bytes()].concat()
}

fn read_request() -> Vec<u8> {
    frame(&json!({"version":2,"message":{"read":{}}}).to_string())
}

/// Everything the host sends before it hangs up, without the length. Not hanging up is a failure.
fn answer(mut stream: UnixStream) -> Option<Value> {
    let mut reply = vec![];
    let mut length = [0; 4];
    if let Err(e) = stream.read_exact(&mut length) {
        assert!(!matches!(
            e.kind(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut
        ));
        return None;
    }
    stream
        .take(u32::from_be_bytes(length).into())
        .read_to_end(&mut reply)
        .unwrap();
    Some(serde_json::from_slice(&reply).unwrap())
}

#[test]
fn bad_requests_get_nothing_and_change_nothing() {
    let (host, records) = approved("frames", MINUTE);
    let request = |body: Value| frame(&body.to_string());
    let bad = [
        vec![],
        vec![0, 0],
        u32::MAX.to_be_bytes().to_vec(),
        (128 * 1024 + 1u32).to_be_bytes().to_vec(),
        frame(""),
        frame("read"),
        frame("{\"version\":2,\"message\":{\"read\":{}}"),
        read_request()[..20].to_vec(),
        request(json!({"version":2})),
        request(json!({"version":2,"message":"read"})),
        request(json!({"version":2,"message":{"read":{}},"threadId":"other"})),
        request(json!({"version":2,"message":{"read":{"code":null,"threadId":"other"}}})),
        request(json!({"version":2,"message":{"return":{"handoff":"a","body":"b","to":"c"}}})),
        request(json!({"version":2,"message":{"return":{"body":"b"}}})),
        request(json!({"version":2,"message":{"return":{"handoff":7,"body":"b"}}})),
    ];
    for bytes in &bad {
        let mut stream = dial("frames");
        // The host may hang up as soon as it has seen enough.
        let _ = stream.write_all(bytes);
        let _ = stream.shutdown(std::net::Shutdown::Write);
        assert_eq!(answer(stream), None, "{:?}", String::from_utf8_lossy(bytes));
    }
    assert_eq!(records.asked.load(Ordering::SeqCst), 0);
    assert_eq!(host.status().phase, Phase::Waiting);
    // This is the last request the limit allows, and it still works.
    Session::stateless("frames").read().unwrap();
}

#[test]
fn another_version_is_told_so() {
    let (host, _records) = approved("version", MINUTE);
    // The first is what a connector from before read codes sends.
    for request in [
        json!({"version":1,"message":"read"}),
        json!({"version":3,"message":{"somethingNew":true},"more":1}),
    ] {
        let mut stream = dial("version");
        stream.write_all(&frame(&request.to_string())).unwrap();
        let reply = answer(stream).unwrap();
        assert!(
            reply["message"]["Err"]
                .as_str()
                .unwrap()
                .contains("different versions")
        );
        assert_eq!(host.status().phase, Phase::Waiting);
    }
}

#[test]
fn too_many_requests_end_the_approval() {
    let (host, _records) = approved("flood", MINUTE);
    for n in 0..17 {
        assert_eq!(host.status().phase, Phase::Waiting, "after {n}");
        let mut stream = dial("flood");
        let _ = stream.write_all(&frame("{}"));
        assert_eq!(answer(stream), None);
    }
    eventually("the end", || host.status().phase == Phase::Failed);
    assert!(Session::stateless("flood").read().is_err());
}

#[test]
fn an_idle_connection_ends_with_the_approval() {
    let ttl = Duration::from_millis(700);
    let start = Instant::now();
    let (host, _records) = approved("idle", ttl);
    let mut stream = dial("idle");
    stream.write_all(&read_request()[..10]).unwrap();
    assert_eq!(stream.read(&mut [0; 8]).unwrap(), 0);
    let took = start.elapsed();
    assert!(
        took >= ttl && took < ttl + Duration::from_secs(1),
        "{took:?}"
    );
    let status = host.status();
    assert_eq!((status.phase, status.read), (Phase::Expired, false));
}

#[test]
fn an_idle_connection_only_delays_others() {
    let (_host, _records) = approved("queue", MINUTE);
    let _idle = dial("queue");
    Session::stateless("queue").read().unwrap();
}

#[test]
fn revoking_stops_an_answer_that_is_being_prepared() {
    let (host, records) = approved("cut", MINUTE);
    let busy = records.busy.lock().unwrap();
    let mut stream = dial("cut");
    stream.write_all(&read_request()).unwrap();
    eventually("the question", || records.asked.load(Ordering::SeqCst) == 1);
    // The app is still busy. Revoking must not wait for it.
    let start = Instant::now();
    host.revoke();
    assert!(start.elapsed() < Duration::from_millis(100));
    assert_eq!(answer(stream.try_clone().unwrap()), None);
    drop(busy);
    let status = host.status();
    assert_eq!((status.phase, status.read), (Phase::Revoked, false));
    eventually("the socket's removal", || {
        !channel_dir("cut").join("socket").exists()
    });
}

#[test]
fn an_approval_that_ends_while_the_app_is_busy_shares_nothing() {
    let (host, records) = approved("late", Duration::from_millis(500));
    let busy = records.busy.lock().unwrap();
    let mut stream = dial("late");
    stream.write_all(&read_request()).unwrap();
    eventually("the question", || records.asked.load(Ordering::SeqCst) == 1);
    std::thread::sleep(Duration::from_millis(600));
    drop(busy);
    assert_eq!(answer(stream), None);
    let status = host.status();
    assert_eq!((status.phase, status.read), (Phase::Expired, false));
}

#[test]
fn a_new_approval_waits_for_the_old_one_to_close() {
    let (host, records) = approved("again", MINUTE);
    let preview = |host: &TestHost| host.preview(&records.now(), None).unwrap().id;
    let busy = records.busy.lock().unwrap();
    let mut stream = dial("again");
    stream.write_all(&read_request()).unwrap();
    eventually("the question", || records.asked.load(Ordering::SeqCst) == 1);
    host.revoke();
    let late = host.approve(preview(&host), &records.now());
    assert_eq!(late.unwrap_err(), Error::Busy);
    // Revoking also stops an approval that is still waiting for its turn.
    let id = preview(&host);
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| host.approve(id, &records.now()));
        std::thread::sleep(Duration::from_millis(200));
        host.revoke();
        drop(busy);
        assert!(waiting.join().unwrap().is_err());
    });
    assert_eq!(host.status().phase, Phase::Revoked);
    approve(&host, &records);
}

#[test]
fn only_one_app_listens_at_a_time() {
    let (first, records) = approved("single", MINUTE);
    let second = TestHost::new(&records, "single", MINUTE);
    let id = second.preview(&records.now(), None).unwrap().id;
    assert_eq!(second.approve(id, &records.now()).unwrap_err(), Error::Busy);
    Session::stateless("single").read().unwrap();
    first.revoke();
    eventually("the first to close", || {
        !channel_dir("single").join("socket").exists()
    });
    approve(&second, &records);
}

#[test]
fn a_socket_left_by_a_crash_is_replaced() {
    let (host, records) = host("crash");
    let dir = channel_dir("crash");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    drop(std::os::unix::net::UnixListener::bind(dir.join("socket")).unwrap());
    approve(&host, &records);
    Session::stateless("crash").read().unwrap();
}

#[test]
fn a_place_others_can_reach_is_refused() {
    let (host, records) = host("exposed");
    let dir = channel_dir("exposed");
    let refused = || {
        let id = host.preview(&records.now(), None).unwrap().id;
        assert_eq!(
            host.approve(id, &records.now()).unwrap_err(),
            Error::Channel
        );
    };
    fs::create_dir(&dir).unwrap();
    for mode in [0o755, 0o710, 0o701, 0o770] {
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        refused();
    }
    fs::remove_dir(&dir).unwrap();

    let real = dir.with_extension("real");
    fs::create_dir(&real).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&real, &dir).unwrap();
    refused();
    fs::remove_file(&dir).unwrap();
    fs::remove_dir(&real).unwrap();

    // The program checks for itself, whatever the app did.
    approve(&host, &records);
    let mode = |name: &str| fs::metadata(dir.join(name)).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        (mode("."), mode("socket"), mode("lock")),
        (0o700, 0o600, 0o600)
    );
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Session::stateless("exposed").read().is_err());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    Session::stateless("exposed").read().unwrap();
}
