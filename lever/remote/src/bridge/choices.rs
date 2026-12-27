// SPDX-License-Identifier: MIT

use super::{Call, ClientRequest as Local, Reply as Received, connect_person, lever, project, wire::Reply};
use crowbar_protocol::remote::Cursor;
use smol::lock::{Semaphore, SemaphoreGuardArc};
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Instant,
};

pub(super) struct Pool {
    path: PathBuf,
    slots: Arc<Semaphore>,
}

impl Pool {
    pub(super) fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            slots: Arc::new(Semaphore::new(2)),
        }
    }

    pub(super) fn reserve(&self) -> Option<SemaphoreGuardArc> {
        self.slots.try_acquire_arc()
    }

    pub(super) fn start(&self, guard: SemaphoreGuardArc, cwd: Option<String>, cursor: Cursor, call: Call) {
        let Some(cwd) = cwd else {
            let _ = call.result.send(error("This working folder is unavailable."));
            return;
        };
        let path = self.path.clone();
        let _ = thread::Builder::new().name("remote-models".into()).spawn(move || {
            let _guard = guard;
            if let Ok(reply) = choices(&path, cwd, cursor, call.deadline) {
                let _ = call.result.send(reply);
            }
        });
    }
}

fn error(message: &str) -> Reply {
    Reply::Error {
        message: message.to_owned(),
    }
}

fn choices(path: &Path, cwd: String, cursor: Cursor, deadline: Instant) -> io::Result<Reply> {
    let mut socket = connect_person(path, deadline)?;
    let mut ask = |request: Local| -> io::Result<Received> {
        socket.write_frame_before(&request, deadline)?;
        Ok(lever::read_reply(
            &mut socket,
            |peer| peer.read_frame_before(deadline),
            |_, _| Ok(()),
        )?)
    };
    let cwd = (!cwd.is_empty()).then_some(cwd);
    let reply = ask(Local::Status)?;
    let Received::Status(status) = reply else {
        return Ok(error("Lever could not read the available models."));
    };
    let mut instances = Vec::new();
    for harness in status.harnesses {
        let reply = ask(Local::Models {
            instance: Some(harness.id.clone()),
            cwd: cwd.clone(),
            refresh: false,
            include_hidden: false,
        })?;
        let Received::Models { offer, .. } = reply else {
            continue;
        };
        let mut instance = project::instance(&harness.id, &harness.name, &offer);
        for model in &mut instance.models {
            if let Received::Efforts { efforts, .. } = ask(Local::Efforts {
                instance: Some(harness.id.clone()),
                cwd: cwd.clone(),
                model: model.id.clone(),
            })? {
                model.efforts = project::efforts(&efforts);
            }
        }
        instances.push(instance);
    }
    Ok(Reply::Choices { cursor, instances })
}
