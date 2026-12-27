// SPDX-License-Identifier: MIT

use super::{Call, ClientRequest as Local, Reply as Received, connect_person, lever, project, wire::Reply};
use crowbar_ipc::frames::FramedStream;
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

fn ask(socket: &mut FramedStream, request: Local, deadline: Instant) -> io::Result<Received> {
    socket.write_frame_before(&request, deadline)?;
    Ok(lever::read_reply(
        socket,
        |peer| peer.read_frame_before(deadline),
        |_, _| Ok(()),
    )?)
}

fn choices(path: &Path, cwd: String, cursor: Cursor, deadline: Instant) -> io::Result<Reply> {
    let mut socket = connect_person(path, deadline)?;
    let cwd = (!cwd.is_empty()).then_some(cwd);
    let Received::Status(status) = ask(&mut socket, Local::Status, deadline)? else {
        return Ok(error("Lever could not read the available models."));
    };
    let mut instances = Vec::new();
    let mut harnesses = status.harnesses.into_iter();
    let now = Instant::now();
    let cutoff = now + deadline.saturating_duration_since(now).mul_f64(0.9);
    let mut connection = Some(socket);
    while let Some(harness) = harnesses.next() {
        let now = Instant::now();
        let remaining = cutoff.saturating_duration_since(now);
        if remaining.is_zero() {
            break;
        }
        let until = now + remaining / (harnesses.len() + 1) as u32;
        let mut peer = match connection.take() {
            Some(peer) => peer,
            None => connect_person(path, until)?,
        };
        let result = ask(
            &mut peer,
            Local::Models {
                instance: Some(harness.id.clone()),
                cwd: cwd.clone(),
                refresh: false,
                include_hidden: false,
            },
            until,
        );
        let offer = match result {
            Ok(Received::Models { offer, .. }) => offer,
            Ok(_) => {
                connection = Some(peer);
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::TimedOut => continue,
            Err(e) => return Err(e),
        };
        let mut instance = project::instance(&harness.id, &harness.name, &offer);
        let mut timed_out = false;
        for model in &mut instance.models {
            match ask(
                &mut peer,
                Local::Efforts {
                    instance: Some(harness.id.clone()),
                    cwd: cwd.clone(),
                    model: model.id.clone(),
                },
                until,
            ) {
                Ok(Received::Efforts { efforts, .. }) => model.efforts = project::efforts(&efforts),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    timed_out = true;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        instances.push(instance);
        if !timed_out {
            connection = Some(peer);
        }
    }
    Ok(Reply::Choices { cursor, instances })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, VERSION_1, read_frame, state_version, write_frame};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use serde_json::{Value, json};
    use std::{
        os::unix::net::{UnixListener, UnixStream},
        time::Duration,
    };

    fn accept(listener: &UnixListener) -> UnixStream {
        let mut fds = [PollFd::new(listener, PollFlags::IN)];
        let timeout = Duration::from_secs(3);
        assert_eq!(poll(&mut fds, Some(&Timespec::try_from(timeout).unwrap())).unwrap(), 1);
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(timeout)).unwrap();
        state_version(&mut peer, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
        peer
    }

    fn offer(peer: &mut UnixStream, id: &str) {
        let request = read_frame::<Value>(peer, DEFAULT_MAX_FRAME).unwrap();
        assert_eq!(request["instance"], id);
        write_frame(peer, &json!({"reply":"models","instance":id,"models":[{"id":"m"}]})).unwrap();
        assert_eq!(read_frame::<Value>(peer, DEFAULT_MAX_FRAME).unwrap()["op"], "efforts");
        write_frame(
            peer,
            &json!({"reply":"efforts","instance":id,"model":"m","efforts":[{"id":"high"}]}),
        )
        .unwrap();
    }

    #[test]
    fn a_stalled_harness_keeps_the_ones_before_and_after_it_available() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("person");
        let listener = UnixListener::bind(&path).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut peer = accept(&listener);
                assert_eq!(
                    read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap()["op"],
                    "status"
                );
                write_frame(
                    &mut peer,
                    &json!({"reply":"status","version":"1","harnesses":[
                        {"id":"one","name":"One"},{"id":"slow","name":"Slow"},{"id":"two","name":"Two"}
                    ]}),
                )
                .unwrap();
                offer(&mut peer, "one");
                assert_eq!(
                    read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap()["instance"],
                    "slow"
                );
                offer(&mut accept(&listener), "two");
            });
            let cursor = Cursor::start().unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            let Reply::Choices { instances, .. } = choices(&path, String::new(), cursor, deadline).unwrap() else {
                panic!("expected model choices")
            };
            let available: Vec<_> = instances.iter().map(|i| i.id.as_str()).collect();
            assert_eq!(available, ["one", "two"]);
            assert!(instances.iter().all(|i| i.models[0].efforts[0].id == "high"));
        });
    }
}
