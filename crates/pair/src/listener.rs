//! Optional desktop listener for one user-selected network address.

use crate::{Desktop, Error, Incoming, MAX_DEVICES, Result, lock, net, opaque};
use std::{
    collections::VecDeque,
    io::ErrorKind,
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

const WORKERS: usize = 10;
const PROMPTS: usize = MAX_DEVICES + 1;

/// Serve an open desktop on a single trusted interface. Stop on network
/// changes and before turning pairing off. Use one listener per desktop.
pub struct Listener {
    address: SocketAddr,
    state: Arc<State>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}
opaque!(Listener);

struct State {
    desktop: Arc<Desktop>,
    stopped: AtomicBool,
    prompts: Mutex<VecDeque<Incoming>>,
}

impl Listener {
    /// Bind a private or loopback address. Port zero asks the OS for a port.
    pub fn start(desktop: Arc<Desktop>, address: SocketAddr) -> Result<Self> {
        if !net::is_local(address.ip()) {
            return Err(Error::Address);
        }
        let socket = TcpListener::bind(SocketAddr::new(address.ip(), address.port()))
            .map_err(|_| Error::Offline)?;
        let address = net::local(socket.local_addr().map_err(|_| Error::Offline)?)?;
        socket.set_nonblocking(true).map_err(|_| Error::Offline)?;

        let listener = Self {
            address,
            state: Arc::new(State {
                desktop,
                stopped: AtomicBool::new(false),
                prompts: Mutex::default(),
            }),
            threads: Mutex::default(),
        };

        // Each free worker has one ticket. Dispatch never waits for a busy
        // worker, and closing the mailboxes wakes every idle worker on exit.
        let (free, available) = mpsc::sync_channel(WORKERS);
        let mut workers = Vec::with_capacity(WORKERS);
        for id in 0..WORKERS {
            let (send, receive) = mpsc::sync_channel::<TcpStream>(1);
            workers.push(send);
            let free = free.clone();
            free.try_send(id).map_err(|_| Error::Internal)?;
            listener.spawn("spoke-pair-setup", move |state| {
                while let Ok(stream) = receive.recv() {
                    if state.stopped.load(Ordering::Acquire) {
                        break;
                    }
                    state.accept(stream);
                    if free.try_send(id).is_err() {
                        break;
                    }
                }
            })?;
        }

        listener.spawn("spoke-pair-listen", move |state| {
            while !state.stopped.load(Ordering::Acquire) {
                match socket.accept() {
                    Ok((stream, _)) => {
                        if let Ok(id) = available.try_recv() {
                            let _ = workers[id].try_send(stream);
                        }
                    }
                    Err(error) if net::again(&error) => thread::sleep(net::NAP),
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset
                        ) =>
                    {
                        continue;
                    }
                    Err(_) => break,
                }
            }
            state.stop();
        })?;
        Ok(listener)
    }

    fn spawn(&self, name: &str, run: impl FnOnce(Arc<State>) + Send + 'static) -> Result<()> {
        let state = Arc::clone(&self.state);
        let thread = thread::Builder::new()
            .name(name.into())
            .spawn(move || run(state))
            .map_err(|_| Error::Internal)?;
        lock(&self.threads).push(thread);
        Ok(())
    }

    /// The bound address, including the selected port, for [`Desktop::invite`].
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Whether the listener is still accepting connections.
    pub fn is_running(&self) -> bool {
        !self.state.stopped.load(Ordering::Acquire)
    }

    /// Poll for one unapproved phone or draft without waiting. The host owns
    /// prompts it takes and must close them when it stops listening.
    pub fn take(&self) -> Option<Incoming> {
        let mut prompts = self.state.prompts.try_lock().ok()?;
        if self.is_running() {
            prompts.pop_front()
        } else {
            None
        }
    }

    /// Cancel the invitation and pending handshakes, discard queued prompts
    /// and wait for all listener threads to exit. Safe to call repeatedly.
    pub fn stop(&self) {
        let mut threads = lock(&self.threads);
        self.state.stop();
        for thread in threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

impl State {
    fn accept(&self, stream: TcpStream) {
        let Ok(prompt @ (Incoming::Phone(_) | Incoming::Draft(_))) =
            self.desktop.accept(stream, &self.stopped)
        else {
            return;
        };
        let mut prompts = lock(&self.prompts);
        if !self.stopped.load(Ordering::Acquire) && prompts.len() < PROMPTS {
            prompts.push_back(prompt);
        }
    }

    fn stop(&self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            self.desktop.cancel_invitation();
            lock(&self.prompts).clear();
        }
    }
}

#[cfg(test)]
mod tests;
