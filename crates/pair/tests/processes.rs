//! The phone and the desktop as two separate processes. These tests play both
//! users. The apps share nothing but a loopback connection.
mod common;

use common::*;
use spoke_pair::*;
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
};

const ROLE: &str = "SPOKE_PAIR_TEST_ROLE";
const FILES: &str = "SPOKE_PAIR_TEST_FILES";
/// Tells what an app shows from what the test runner prints.
const SHOWN: &str = "app: ";

/// One running app with its own storage. Its user types lines and reads lines.
struct App {
    process: Child,
    keyboard: ChildStdin,
    screen: Receiver<String>,
}

impl App {
    fn start(role: &str, files: &Path) -> Self {
        let mut process = Command::new(env::current_exe().unwrap())
            .args(["--exact", "app", "--ignored", "--nocapture"])
            .env(ROLE, role)
            .env(FILES, files)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        let (sender, screen) = mpsc::channel();
        thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if let Some(shown) = line.strip_prefix(SHOWN) {
                    let _ = sender.send(shown.to_owned());
                }
            }
        });
        Self {
            keyboard: process.stdin.take().unwrap(),
            process,
            screen,
        }
    }
    fn enter(&mut self, line: &str) {
        writeln!(self.keyboard, "{line}").unwrap();
    }
    fn read(&self) -> String {
        self.screen
            .recv_timeout(PATIENCE)
            .expect("the app shows nothing")
    }
    fn ask(&mut self, line: &str) -> String {
        self.enter(line);
        self.read()
    }
}

impl Drop for App {
    /// Killed without a warning, so nothing can be saved on the way out.
    fn drop(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }
}

#[test]
fn two_processes_pair_draft_restart_and_part() {
    let (desktop_files, phone_files) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let start_desktop = || App::start("desktop", desktop_files.path());
    let start_phone = || App::start("phone", phone_files.path());
    let (mut desktop, mut phone) = (start_desktop(), start_phone());

    // The phone scans the desktop's code. The desktop's user types the digits.
    assert_eq!(desktop.ask("open"), "0 phones");
    desktop.ask("listen");
    let invitation = desktop.ask("invite");
    let digits = phone.ask(&format!("scan {invitation}"));
    phone.enter("agree");
    assert_eq!(desktop.ask(&format!("type {digits}")), "paired with Pixel");
    assert_eq!(phone.read(), "paired with Studio Mac");
    phone.enter("request");
    assert_eq!(
        desktop.ask("draft Yes, please"),
        "asked: Accept the corrected price"
    );
    assert_eq!(phone.read(), "Yes, please");

    // The desktop goes away. Then both apps are killed and started again.
    drop(desktop);
    assert_eq!(phone.ask("status"), "Offline");
    assert_eq!(phone.ask("request"), "offline");
    drop(phone);
    let (mut desktop, mut phone) = (start_desktop(), start_phone());
    assert_eq!(desktop.ask("open"), "1 phones");
    let address = desktop.ask("listen");
    assert_eq!(phone.ask(&format!("move {address}")), "moved");
    assert_eq!(phone.ask("status"), "Online");
    phone.enter("request");
    assert_eq!(
        desktop.ask("draft Still yes"),
        "asked: Accept the corrected price"
    );
    assert_eq!(phone.read(), "Still yes");

    // The user removes the phone while the keychain is locked, and the app is
    // killed at once. It cannot be opened with the old list, now or later.
    assert_eq!(desktop.ask("lock"), "locked");
    assert_eq!(desktop.ask("revoke"), "0 phones");
    assert_eq!(phone.ask("status"), "Refused");
    drop(desktop);
    let mut desktop = start_desktop();
    assert_eq!(desktop.ask("lock"), "locked");
    assert_eq!(desktop.ask("open"), "locked");
    drop(desktop);
    let mut desktop = start_desktop();
    assert_eq!(desktop.ask("open"), "0 phones");
    let address = desktop.ask("listen");
    assert_eq!(phone.ask(&format!("move {address}")), "moved");
    assert_eq!(phone.ask("status"), "Refused");
    assert_eq!(phone.ask("request"), "notPaired");
}

/// A native app may leave the signal for a broken connection at its default,
/// which ends the process. Sockets from its own listener do not carry the
/// protection that Rust gives to its own.
#[cfg(unix)]
#[test]
fn a_phone_that_hangs_up_does_not_end_a_native_host() {
    use std::os::unix::process::ExitStatusExt;

    let files = tempfile::tempdir().unwrap();
    let mut host = App::start("native host", files.path());
    let phone = phone(&Memory::new());
    let invitation = Invitation::parse(&host.ask("invite")).unwrap();
    let pending = phone.pair(invitation, &go()).unwrap();
    host.enter(&format!("type {}", pending.code()));
    let to = pending.approve(None, &go()).unwrap();
    assert_eq!(host.read(), "paired with Pixel");
    for _ in 0..5 {
        let waiting = phone.send(request().approve(&to), &go()).unwrap();
        assert_eq!(host.ask("hold"), "holding a request");
        drop(waiting);
        // The host has not looked again, so it writes to a connection that is
        // gone: first the refusal, then the goodbye.
        assert_eq!(host.ask("decline"), "declined");
    }
    // It could have ended the process: without the crate in between it does.
    host.enter("write to a closed connection");
    let ended = Err(mpsc::RecvTimeoutError::Disconnected);
    assert_eq!(host.screen.recv_timeout(PATIENCE), ended);
    assert_eq!(host.process.wait().unwrap().signal(), Some(native::SIGPIPE));
}

/// One app, started by the tests above.
#[test]
#[ignore = "this is a helper process"]
fn app() {
    let (Ok(role), Some(folder)) = (env::var(ROLE), env::var_os(FILES)) else {
        return;
    };
    let files = Arc::new(Files {
        folder: folder.into(),
        locked: AtomicBool::new(false),
    });
    match role.as_str() {
        "phone" => phone_app(files),
        "desktop" => desktop_app(files),
        #[cfg(unix)]
        "native host" => native::host_app(files),
        _ => panic!("unknown: {role}"),
    }
}

fn show(text: &str) {
    // The test runner may have left a line unfinished.
    println!("\n{SHOWN}{text}");
}

fn typed() -> impl Iterator<Item = (String, String)> {
    io::stdin().lines().map_while(Result::ok).map(|line| {
        let (verb, rest) = line.split_once(' ').unwrap_or((&line, ""));
        (verb.to_owned(), rest.to_owned())
    })
}

fn desktop_app(files: Arc<Files>) {
    let mut opened = None;
    let mut listening = None;
    for (verb, rest) in typed() {
        match verb.as_str() {
            "lock" => {
                files.locked.store(true, Ordering::SeqCst);
                show("locked");
                continue;
            }
            "open" => {
                match Desktop::open(files.clone(), files.clone(), "Studio Mac") {
                    Ok(desktop) => {
                        show(&format!("{} phones", desktop.devices().len()));
                        opened = Some(Arc::new(desktop));
                    }
                    Err(error) => show(error.code()),
                }
                continue;
            }
            "listen" => {
                let desktop = Arc::clone(opened.as_ref().unwrap());
                let host = Host::serve(desktop, "127.0.0.1:0".parse().unwrap());
                show(&host.address.to_string());
                listening = Some(host);
                continue;
            }
            _ => {}
        }
        let host = listening.as_ref().unwrap();
        match verb.as_str() {
            "invite" => show(&host.invite().text()),
            "type" => {
                let device = host.phone().approve(&rest, &go()).unwrap();
                show(&format!("paired with {}", device.name));
            }
            "draft" => {
                let draft = loop {
                    match host.next() {
                        Ok(Incoming::Draft(draft)) => break draft,
                        Ok(Incoming::Status(_)) => {}
                        other => panic!("expected a request, got {other:?}"),
                    }
                };
                let asked = draft.brief().instruction().to_owned();
                draft.approve(&go(), |_, _| Some(rest)).unwrap();
                show(&format!("asked: {asked}"));
            }
            "revoke" => {
                for device in host.desktop.devices() {
                    host.desktop.revoke(&device.id).unwrap();
                }
                show(&format!("{} phones", host.desktop.devices().len()));
            }
            _ => panic!("unknown: {verb}"),
        }
    }
}

fn phone_app(files: Arc<Files>) {
    let phone = Phone::open(files.clone(), files, "Pixel").unwrap();
    let mut scanned = None;
    for (verb, rest) in typed() {
        match verb.as_str() {
            "scan" => {
                let pending = phone
                    .pair(Invitation::parse(&rest).unwrap(), &go())
                    .unwrap();
                show(pending.code());
                scanned = Some(pending);
            }
            "agree" => {
                let device = scanned.take().unwrap().approve(None, &go()).unwrap();
                show(&format!("paired with {}", device.name));
            }
            "move" => {
                phone.set_address(rest.parse().unwrap()).unwrap();
                show("moved");
            }
            "status" => show(&format!("{:?}", phone.status(&go()).unwrap())),
            "request" => {
                let approved = request().approve(&phone.desktop().unwrap());
                let answer = phone
                    .send(approved, &go())
                    .and_then(|waiting| waiting.wait(&go()));
                match answer {
                    Ok(proposal) => show(proposal.text(&target()).unwrap()),
                    Err(error) => show(error.code()),
                }
            }
            _ => panic!("unknown: {verb}"),
        }
    }
}

/// A desktop app that listens with its own sockets, as one in Swift or C would.
#[cfg(unix)]
mod native {
    use super::*;
    use socket2::{Domain, Socket, Type};
    use std::{
        io::IoSlice,
        net::{SocketAddr, TcpStream},
        time::Duration,
    };

    pub const SIGPIPE: i32 = 13;
    const DEFAULT: usize = 0;

    unsafe extern "C" {
        fn signal(number: i32, action: usize) -> usize;
    }

    pub fn host_app(files: Arc<Files>) {
        // SAFETY: standard C, called with a valid signal and the default action.
        // Rust programs ignore this signal, other programs do not.
        unsafe { signal(SIGPIPE, DEFAULT) };
        let desktop = Arc::new(Desktop::open(files.clone(), files, "Studio Mac").unwrap());
        // `raw` leaves out everything that the libraries add for safety.
        let listener = Socket::new_raw(Domain::IPV4, Type::STREAM, None).unwrap();
        let any: SocketAddr = "127.0.0.1:0".parse().unwrap();
        listener.bind(&any.into()).unwrap();
        listener.listen(8).unwrap();
        let address = listener.local_addr().unwrap().as_socket().unwrap();
        let (sender, arrivals) = mpsc::channel();
        let raw = Arc::new(AtomicBool::new(false));
        let (accepting, hand_over) = (Arc::clone(&desktop), Arc::clone(&raw));
        thread::spawn(move || {
            loop {
                let (socket, _) = listener.accept_raw().unwrap();
                let socket = TcpStream::from(socket);
                if hand_over.load(Ordering::SeqCst) {
                    write_regardless(socket);
                    show("survived");
                    return;
                }
                sender.send(accepting.accept(socket, &go())).unwrap();
            }
        });
        let next = || arrivals.recv_timeout(PATIENCE).unwrap().unwrap();
        let mut held = None;
        for (verb, rest) in typed() {
            match verb.as_str() {
                "invite" => {
                    let lifetime = Duration::from_secs(60);
                    show(&desktop.invite(address, lifetime).unwrap().text());
                }
                "type" => {
                    let Incoming::Phone(mut phone) = next() else {
                        panic!("expected a phone");
                    };
                    let device = phone.approve(&rest, &go()).unwrap();
                    show(&format!("paired with {}", device.name));
                }
                "hold" => {
                    let Incoming::Draft(draft) = next() else {
                        panic!("expected a request");
                    };
                    held = Some(draft);
                    show("holding a request");
                }
                "decline" => {
                    held.take().unwrap().decline();
                    show("declined");
                }
                "write" => {
                    raw.store(true, Ordering::SeqCst);
                    drop(TcpStream::connect(address).unwrap());
                }
                _ => panic!("unknown: {verb}"),
            }
        }
    }

    /// What the crate has to prevent. Vectored, because that is what its TLS
    /// library does. The first error can be a reset, which raises no signal on
    /// Linux. The write after it does.
    fn write_regardless(mut socket: TcpStream) {
        for _ in 0..100 {
            let _ = socket.write_vectored(&[IoSlice::new(b"hello")]);
            thread::sleep(Duration::from_millis(1));
        }
    }
}
