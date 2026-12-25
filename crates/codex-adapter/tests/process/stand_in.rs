//! A program that talks like app-server, following a script. It keeps its
//! script and its notes in the directory it was started from.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::{self, BufRead, Write},
    os::unix::{fs::MetadataExt, process::parent_id},
    path::{Path, PathBuf},
    process::{self, Command},
    thread,
    time::Duration,
};

/// Written in scripts for the directories the adapter chose.
pub const HOME: &str = "{home}";
pub const WORK: &str = "{work}";

/// Something to do when a message arrives.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum Act {
    /// Answer the request that just arrived.
    Answer(Value),
    /// Write one message.
    Say(Value),
    /// Write messages as one run of bytes, this many at a time.
    Pieces(Vec<Value>, usize),
    /// Write exactly this, and no newline.
    Raw(String),
    /// Write one message over and over.
    Repeat(Value),
    /// Start a program that would go on after this one.
    StartChild,
    /// Stop reading and writing, but keep running.
    Hang,
    Exit,
}

/// What to do on each method.
pub type Script = BTreeMap<String, Vec<Act>>;

pub fn serve() -> ! {
    let program = env::current_exe().unwrap();
    let notes = program.parent().unwrap();
    let script: Script =
        serde_json::from_slice(&fs::read(notes.join("script.json")).unwrap()).unwrap();
    fs::write(notes.join("launch.json"), launch().to_string()).unwrap();
    let mut received = File::create(notes.join("received.jsonl")).unwrap();
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        received.write_all(format!("{line}\n").as_bytes()).unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        let method = message["method"].as_str().unwrap_or_default();
        for act in script.get(method).into_iter().flatten() {
            perform(act, &message["id"], &mut output, notes);
        }
    }
    process::exit(0)
}

fn perform(act: &Act, id: &Value, output: &mut impl Write, notes: &Path) {
    match act {
        Act::Answer(result) => write(output, &line(&json!({"id": id, "result": result}))),
        Act::Say(message) => write(output, &line(message)),
        Act::Pieces(messages, size) => {
            let all: String = messages.iter().map(line).collect();
            for piece in all.as_bytes().chunks(*size) {
                output.write_all(piece).unwrap();
                output.flush().unwrap();
            }
        }
        Act::Raw(text) => write(output, text),
        Act::Repeat(message) => loop {
            write(output, &line(message));
        },
        Act::StartChild => {
            // Left running on purpose. The adapter has to stop it.
            #[expect(clippy::zombie_processes)]
            let child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
            fs::write(notes.join("child"), child.id().to_string()).unwrap();
        }
        Act::Hang => loop {
            thread::sleep(Duration::from_secs(60));
        },
        Act::Exit => process::exit(0),
    }
}

fn write(output: &mut impl Write, text: &str) {
    output.write_all(text.as_bytes()).unwrap();
    output.flush().unwrap();
}

fn line(message: &Value) -> String {
    let work = env::current_dir().unwrap();
    let text = message
        .to_string()
        .replace(HOME, &env::var("CODEX_HOME").unwrap())
        .replace(WORK, work.to_str().unwrap());
    text + "\n"
}

/// Everything this process was given.
fn launch() -> Value {
    let work = env::current_dir().unwrap();
    let root = work.parent().unwrap();
    let files: usize = ["HOME", "CODEX_HOME", "PATH", "TMPDIR"]
        .iter()
        .map(|name| env::var(name).unwrap().into())
        .chain([work.clone()])
        .map(|directory: PathBuf| fs::read_dir(directory).unwrap().count())
        .sum();
    json!({
        "pid": process::id(),
        "parent": parent_id(),
        "args": env::args().skip(1).collect::<Vec<_>>(),
        "env": env::vars().collect::<BTreeMap<_, _>>(),
        "root": root,
        "mode": fs::metadata(root).unwrap().mode() & 0o777,
        "files": files,
    })
}
