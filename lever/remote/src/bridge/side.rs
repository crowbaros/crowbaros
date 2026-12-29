// SPDX-License-Identifier: MIT

use super::{Call, ClientRequest as Local, Reply as Received, connect_person, lever, wire::Reply};
use crowbar_ipc::frames::FramedStream;
use smol::lock::Semaphore;
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Instant,
};

/// Work that would hold up the main connection, each on a thread and connection of its own.
pub(super) struct Pool {
    path: PathBuf,
    slots: Arc<Semaphore>,
    busy: &'static str,
}

impl Pool {
    pub(super) fn new(path: &Path, slots: usize, busy: &'static str) -> Self {
        Self {
            path: path.to_owned(),
            slots: Arc::new(Semaphore::new(slots)),
            busy,
        }
    }

    pub(super) fn start(&self, call: Call, work: impl FnOnce(Side) -> io::Result<Reply> + Send + 'static) {
        let Some(slot) = self.slots.try_acquire_arc() else {
            let _ = call.result.send(error(self.busy));
            return;
        };
        let side = Side {
            path: self.path.clone(),
            deadline: call.deadline,
        };
        let _ = thread::Builder::new().name("remote-side".into()).spawn(move || {
            let reply = work(side);
            drop(slot);
            if let Ok(reply) = reply {
                let _ = call.result.send(reply);
            }
        });
    }
}

pub(super) struct Side {
    path: PathBuf,
    pub(super) deadline: Instant,
}

impl Side {
    #[cfg(test)]
    pub(super) fn new(path: &Path, deadline: Instant) -> Self {
        Self {
            path: path.to_owned(),
            deadline,
        }
    }

    pub(super) fn connect(&self, until: Instant) -> io::Result<FramedStream> {
        connect_person(&self.path, until)
    }
}

pub(super) fn ask(socket: &mut FramedStream, request: Local, deadline: Instant) -> io::Result<Received> {
    socket.write_frame_before(&request, deadline)?;
    answer(socket, deadline)
}

pub(super) fn answer(socket: &mut FramedStream, deadline: Instant) -> io::Result<Received> {
    Ok(lever::read_reply(
        socket,
        |peer| peer.read_frame_before(deadline),
        |_, _| Ok(()),
    )?)
}

pub(super) fn error(message: &str) -> Reply {
    Reply::Error {
        message: message.to_owned(),
    }
}

pub(super) fn refusal(reply: Received) -> Reply {
    match reply {
        Received::Error {
            code: lever::ErrorCode::MayRepeat,
            message,
            ..
        } => Reply::ConfirmRetry { ask: message },
        Received::Error { message, .. } | Received::ThreadRefused { message, .. } => Reply::Error { message },
        Received::Closing { .. } => error("Waiting on desktop"),
        _ => error("Lever could not complete this request."),
    }
}
