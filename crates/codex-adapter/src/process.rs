//! The Codex process. It starts directly, without a shell, in an empty private
//! directory. Dropping it kills Codex with everything Codex started, then
//! deletes the directory.

use super::{Error, Program, Result, frame, settings::EXTRA_ARGS};
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;
use spoke_ai::codex::ARGS;
use std::{
    fs::{self, Permissions},
    io::{self, BufReader, PipeReader, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};
use tempfile::TempDir;

pub(super) struct Process {
    child: Child,
    input: Option<Sender<Vec<u8>>>,
    /// A second read end of Codex's input. Writing to a pipe without a reader
    /// raises a signal that ends any app that does not ignore it.
    reader: Option<PipeReader>,
    output: Receiver<Result<Vec<u8>>>,
    home: String,
    work: String,
    // Dropped after `drop` has stopped Codex, which deletes the directory.
    _root: TempDir,
}

impl Process {
    pub(super) fn start(program: &Program, token: &str) -> Result<Self> {
        Self::launch(program, token).map_err(|_| Error::Launch)
    }

    fn launch(program: &Program, token: &str) -> io::Result<Self> {
        let root = tempfile::Builder::new()
            .prefix("spoke-codex-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        // Codex reports paths with links resolved.
        let base = root.path().canonicalize()?;
        let [user, home, work, temp, empty] =
            ["user", "codex", "work", "tmp", "empty"].map(|name| base.join(name));
        for directory in [&user, &home, &work, &temp, &empty] {
            fs::create_dir(directory)?;
        }
        let (home, work) = (utf8(&home)?, utf8(&work)?);

        let (reader, mut writer) = io::pipe()?;
        let mut child = Command::new(program.path())
            .args(ARGS)
            .args(EXTRA_ARGS)
            .current_dir(&work)
            .env_clear()
            .env("HOME", &user)
            .env("CODEX_HOME", &home)
            .env("TMPDIR", &temp)
            // Set and empty. If it were missing, the system would search its
            // own default directories for commands.
            .env("PATH", &empty)
            // Codex's name for having no place to run commands.
            .env("CODEX_EXEC_SERVER_URL", "none")
            .env("ACCESS_TOKEN", token)
            .stdin(reader.try_clone()?)
            .stdout(Stdio::piped())
            // May quote the request, so it is never read.
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        let stdout = child.stdout.take();
        let (input, frames) = mpsc::channel::<Vec<u8>>();
        let (lines, output) = mpsc::sync_channel(16);
        // From here on, returning early stops Codex.
        let process = Self {
            child,
            input: Some(input),
            reader: Some(reader),
            output,
            home,
            work,
            _root: root,
        };

        // Codex may stop reading or writing at any time, so neither happens on
        // the caller's thread. Neither thread is waited for.
        background(move || {
            for frame in frames {
                if writer.write_all(&frame).is_err() {
                    break;
                }
            }
        })?;
        let mut stdout = BufReader::new(stdout.ok_or(io::ErrorKind::BrokenPipe)?);
        background(move || {
            loop {
                let line = frame::read(&mut stdout);
                let ended = line.is_err();
                if lines.send(line).is_err() || ended {
                    break;
                }
            }
        })?;
        Ok(process)
    }

    /// The private directory Codex must report as its home.
    pub(super) fn home(&self) -> &str {
        &self.home
    }

    /// The empty directory Codex runs in.
    pub(super) fn work(&self) -> &str {
        &self.work
    }

    /// Queue one message. If Codex is gone, `receive` reports it.
    pub(super) fn send(&self, message: &Value) {
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        if let Some(input) = &self.input {
            let _ = input.send(line);
        }
    }

    /// Wait up to `limit` for one message.
    pub(super) fn receive(&self, limit: Duration) -> Result<Option<Vec<u8>>> {
        match self.output.recv_timeout(limit) {
            Ok(line) => line.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Error::Exited),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Codex has not been waited for yet, so its ID cannot belong to
        // another process.
        let _ = kill_process_group(Pid::from_child(&self.child), Signal::KILL);
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Let a blocked writer finish before its last reader goes away.
        self.input = None;
        if let Some(mut reader) = self.reader.take() {
            let _ = background(move || {
                let _ = io::copy(&mut reader, &mut io::sink());
            });
        }
    }
}

fn background(work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new()
        .name("spoke-codex".into())
        .spawn(work)
        .map(drop)
}

fn utf8(path: &Path) -> io::Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| io::ErrorKind::InvalidFilename.into())
}
