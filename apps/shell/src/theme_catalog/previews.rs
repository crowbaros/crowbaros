// SPDX-License-Identifier: MIT

use super::LockReporter;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

#[derive(Default)]
struct Sequences {
    retired: u64,
    confirmed: u64,
    waiting: Option<u64>,
    download: Option<(u64, Weak<UnixStream>)>,
}

impl Sequences {
    fn retire(&mut self, sequence: u64) {
        self.retired = self.retired.max(sequence);
        if let Some((_, socket)) = self.download.take_if(|(id, _)| *id <= self.retired)
            && let Some(socket) = socket.upgrade()
        {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    }
}

#[derive(Default)]
pub(super) struct Previews(Mutex<Sequences>);

impl Previews {
    fn retire(&self, sequence: u64) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.retire(sequence);
    }

    pub(super) fn track(&self, sequence: u64, socket: &Arc<UnixStream>) -> bool {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if sequence <= state.retired {
            return false;
        }
        state.download = Some((sequence, Arc::downgrade(socket)));
        true
    }

    fn confirm(&self, sequence: u64) -> bool {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if sequence <= state.retired {
            return false;
        }
        state.retire(sequence.saturating_sub(1));
        state.confirmed = sequence;
        state.waiting.take() == Some(sequence)
    }

    pub(super) fn accepts(&self, sequence: u64, requires_receipt: bool) -> bool {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sequence > state.retired && (!requires_receipt || state.confirmed == sequence)
    }

    pub(super) fn published(&self, sequence: u64) -> bool {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if sequence <= state.retired {
            return false;
        }
        if state.confirmed != sequence {
            state.retire(sequence.saturating_sub(1));
            state.waiting = Some(sequence);
            return false;
        }
        true
    }
}

enum Receipt {
    Confirmed(u64),
    Dismissed,
}

pub(crate) struct Preview {
    session: Weak<Previews>,
    receipt: Arc<OnceLock<Receipt>>,
    locks: Option<LockReporter>,
}

impl Drop for Preview {
    fn drop(&mut self) {
        if let Receipt::Confirmed(sequence) = self.receipt.get_or_init(|| Receipt::Dismissed)
            && let Some(session) = self.session.upgrade()
        {
            session.retire(*sequence);
        }
    }
}

pub(crate) struct Recorder {
    session: Weak<Previews>,
    receipt: Weak<OnceLock<Receipt>>,
    locks: Option<LockReporter>,
}

impl Recorder {
    pub(crate) fn active(&self) -> bool {
        self.session.strong_count() > 0 && self.receipt.strong_count() > 0
    }

    pub(crate) fn record(self, sequence: u64) {
        let Some(session) = self.session.upgrade() else { return };
        if !self
            .receipt
            .upgrade()
            .is_some_and(|slot| slot.set(Receipt::Confirmed(sequence)).is_ok())
        {
            session.retire(sequence);
            return;
        }
        if session.confirm(sequence)
            && let Some(locks) = self.locks
        {
            locks.refresh();
        }
    }
}

impl Preview {
    pub(super) fn new(session: &Arc<Previews>, locks: Option<LockReporter>) -> Self {
        Self {
            session: Arc::downgrade(session),
            receipt: Arc::default(),
            locks,
        }
    }

    pub(crate) fn recorder(&self) -> Recorder {
        Recorder {
            session: self.session.clone(),
            receipt: Arc::downgrade(&self.receipt),
            locks: self.locks.clone(),
        }
    }

    pub(crate) fn matches(&self, sequence: u64) -> bool {
        matches!(self.receipt.get(), Some(Receipt::Confirmed(n)) if *n == sequence) && self.current()
    }

    pub(crate) fn current(&self) -> bool {
        self.session.upgrade().is_some_and(|session| match self.receipt.get() {
            None => true,
            Some(Receipt::Confirmed(sequence)) => session.accepts(*sequence, true),
            Some(Receipt::Dismissed) => false,
        })
    }
}
