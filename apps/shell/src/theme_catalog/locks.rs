// SPDX-License-Identifier: MIT

use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::TrialLock;
use std::{
    io,
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, PoisonError, Weak, mpsc},
};

#[derive(Default)]
struct State {
    socket: Weak<UnixStream>,
    locked: Option<bool>,
    saw_lock: bool,
    changed: bool,
}

#[derive(Clone)]
pub(crate) struct LockReporter {
    pending: Arc<Mutex<State>>,
    signal: mpsc::SyncSender<()>,
}

impl gpui::Global for LockReporter {}

impl LockReporter {
    pub(super) fn start() -> io::Result<Self> {
        let pending = Arc::new(Mutex::new(State::default()));
        let state = pending.clone();
        let (signal, worker) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("shell-trial-lock".into())
            .spawn(move || {
                while worker.recv().is_ok() {
                    let (socket, locked, saw_lock) = {
                        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                        if !std::mem::take(&mut state.changed) {
                            continue;
                        }
                        (
                            state.socket.upgrade(),
                            state.locked,
                            std::mem::take(&mut state.saw_lock),
                        )
                    };
                    if let (Some(socket), Some(locked)) = (socket, locked) {
                        let report = |locked| write_json_line(&mut &*socket, &TrialLock { locked });
                        if (saw_lock && !locked && report(true).is_err()) || report(locked).is_err() {
                            let _ = socket.shutdown(Shutdown::Both);
                        }
                    }
                }
            })?;
        Ok(Self { pending, signal })
    }

    pub(super) fn attach(&self, watch: &UnixStream) -> io::Result<Arc<UnixStream>> {
        let socket = Arc::new(watch.try_clone()?);
        let mut state = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        state.socket = Arc::downgrade(&socket);
        state.saw_lock = false;
        if state.locked.is_some() {
            state.changed = true;
            let _ = self.signal.try_send(());
        }
        Ok(socket)
    }

    pub(super) fn refresh(&self) {
        let mut state = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        state.changed = true;
        let _ = self.signal.try_send(());
    }

    pub(crate) fn set(&self, locked: bool) {
        let mut state = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if state.locked != Some(locked) {
            state.locked = Some(locked);
            state.saw_lock |= locked;
            state.changed = true;
            let _ = self.signal.try_send(());
        }
    }
}
