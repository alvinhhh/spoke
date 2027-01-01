//! A simulated app and a small MCP client.
#![allow(dead_code, unused_imports)]
mod sample;

pub use sample::*;
use serde_json::{Value, json};
use spoke_handoff::{App, Host, Live, Route, Settings, Target};
use spoke_model::{Account, Draft, Message, Provider};
use std::{
    io::{BufRead, BufReader, Write},
    ops::Deref,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};

/// Connected mailboxes that may use the handoff.
pub const CONNECTED: [Provider; 4] = [
    Provider::Gmail,
    Provider::Graph,
    Provider::Imap,
    Provider::Pop3,
];

/// A host on its own channel that cleans up after the test.
pub struct TestHost {
    host: Option<Host>,
    pub channel: String,
}

impl TestHost {
    pub fn new(records: &Records, channel: &str, ttl: Duration) -> Self {
        Self {
            host: Some(Host::for_test(records.clone(), channel, ttl)),
            channel: channel.into(),
        }
    }
}

impl Deref for TestHost {
    type Target = Host;

    fn deref(&self) -> &Host {
        self.host.as_ref().unwrap()
    }
}

impl Drop for TestHost {
    fn drop(&mut self) {
        self.host = None;
        #[cfg(unix)]
        {
            let dir = channel_dir(&self.channel);
            if !thread::panicking() {
                eventually("the socket's removal", || !dir.join("socket").exists());
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Where the channel should be, found without asking the crate.
#[cfg(unix)]
pub fn channel_dir(channel: &str) -> std::path::PathBuf {
    let ask = |program: &str, argument: &str| {
        let output = Command::new(program).arg(argument).output().unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let base = if cfg!(target_os = "macos") {
        ask("getconf", "DARWIN_USER_TEMP_DIR")
    } else {
        format!("/run/user/{}", ask("id", "-u"))
    };
    std::path::Path::new(&base).join(format!("org.spoke.mail.handoff.{channel}"))
}

pub fn host(channel: &str) -> (TestHost, Records) {
    let records = Records::new(sample());
    let host = TestHost::new(&records, channel, Duration::from_secs(60));
    (host, records)
}

/// A host with the sample conversation already approved.
pub fn approved(channel: &str, ttl: Duration) -> (TestHost, Records) {
    let records = Records::new(sample());
    let host = TestHost::new(&records, channel, ttl);
    approve(&host, &records);
    (host, records)
}

pub fn approve(host: &Host, records: &Records) {
    let preview = host.preview(&records.now(), None).unwrap();
    host.approve(preview.id, &records.now()).unwrap();
}

pub fn eventually(what: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(5), "never saw {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// The `spoke-handoff` program, started the way Claude Code starts it.
pub struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next: i64,
    stateless: bool,
}

impl Session {
    pub fn start(name: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_spoke-handoff"))
            .env("SPOKE_HANDOFF_TEST_CHANNEL", name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (send, lines) = channel();
        thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            stdin: child.stdin.take(),
            child,
            lines,
            next: 0,
            stateless: false,
        }
    }

    /// Connect the way clients did before the stateless revision.
    pub fn handshake(channel: &str) -> Self {
        let mut session = Self::start(channel);
        let reply = session.request(
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "1"}
            }),
        );
        assert_eq!(reply["result"]["protocolVersion"], "2025-11-25");
        session.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string());
        session
    }

    /// Declare the protocol version on every request instead.
    pub fn stateless(channel: &str) -> Self {
        let mut session = Self::start(channel);
        session.stateless = true;
        session
    }

    pub fn send(&mut self, line: &str) {
        writeln!(self.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    pub fn send_unterminated(&mut self, bytes: &[u8]) {
        self.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    }

    /// Whether the program has closed its output without writing more.
    pub fn closed(&self) -> bool {
        matches!(
            self.lines.recv_timeout(Duration::from_secs(5)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        )
    }

    pub fn receive(&self) -> Value {
        let line = self.lines.recv_timeout(Duration::from_secs(15)).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    pub fn request(&mut self, method: &str, mut params: Value) -> Value {
        self.next += 1;
        if self.stateless {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            });
        }
        self.send(
            &json!({"jsonrpc":"2.0","id":self.next,"method":method,"params":params}).to_string(),
        );
        let reply = self.receive();
        assert_eq!(reply["id"], self.next);
        reply
    }

    /// Call a tool. `Err` is the text of a call that did not work.
    pub fn call(&mut self, name: &str, arguments: Value) -> Result<String, String> {
        let reply = self.request("tools/call", json!({"name":name,"arguments":arguments}));
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        match result["isError"].as_bool().unwrap() {
            true => Err(text),
            false => Ok(text),
        }
    }

    pub fn read(&mut self) -> Result<Value, String> {
        self.call("read_approved_context", json!({}))
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    pub fn read_with(&mut self, code: &str) -> Result<Value, String> {
        self.call("read_approved_context", json!({"code":code}))
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    pub fn give(&mut self, handoff: &Value, body: &str) -> Result<String, String> {
        self.call(
            "return_proposed_draft",
            json!({"handoff":handoff,"body":body}),
        )
    }

    /// Close stdin and wait for the program to leave by itself.
    pub fn finish(mut self) -> ExitStatus {
        self.stdin = None;
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "still running");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
