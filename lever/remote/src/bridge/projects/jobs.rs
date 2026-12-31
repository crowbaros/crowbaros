// SPDX-License-Identifier: MIT

use super::copy;
use crate::bridge::{
    Call, ClientRequest as Local, Reply as Received,
    side::{self, Side, ask, error, refusal},
    wire::{self, Reply},
};
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_protocol::lever::{
    self, CreateProjectCopy, ErrorCode, Event, LaunchThread, ProjectCopies, RunProjectScript, ServerMessage,
};
use std::{
    cell::Cell,
    io,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    time::{Duration, Instant},
};

const ANSWER: Duration = Duration::from_secs(5);
const LIMIT: Duration = Duration::from_secs(200);
const FAILURES: usize = 32;
const LOST: &str = "Lever stopped before this finished. Check the project, then try again.";

type Key = (String, String);

#[derive(Clone, PartialEq, Eq)]
enum Work {
    /// Whether somebody was told to ask again.
    Going { told: bool },
    /// How it ended, for whoever asks again.
    Failed(String),
}

#[derive(Clone, Default)]
struct Held(Arc<Mutex<Vec<(Key, Work)>>>);

struct Hold {
    held: Held,
    key: Key,
    ended: Cell<bool>,
}

impl Held {
    fn lock(&self) -> MutexGuard<'_, Vec<(Key, Work)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fails with how the work ended, or nothing while it goes on.
    fn begin(&self, key: Key) -> Result<Hold, Option<String>> {
        let mut held = self.lock();
        if let Some(at) = held.iter().position(|(known, _)| *known == key) {
            if let Work::Going { told } = &mut held[at].1 {
                *told = true;
                return Err(None);
            }
            return Err(match held.remove(at).1 {
                Work::Failed(message) => Some(message),
                Work::Going { .. } => None,
            });
        }
        held.push((key.clone(), Work::Going { told: false }));
        drop(held);
        Ok(Hold {
            held: self.clone(),
            key,
            ended: Cell::new(false),
        })
    }
}

impl Hold {
    fn told(&self) {
        let mut held = self.held.lock();
        if let Some((_, work)) = held.iter_mut().find(|(key, _)| *key == self.key) {
            *work = Work::Going { told: true };
        }
    }

    /// Free the key, or keep the failure when somebody was told to ask again.
    fn end(&self, failure: Option<&str>) {
        if self.ended.replace(true) {
            return;
        }
        let mut held = self.held.lock();
        let Some(at) = held.iter().position(|(key, _)| *key == self.key) else {
            return;
        };
        let (key, work) = held.remove(at);
        let Some(message) = failure.filter(|_| work == Work::Going { told: true }) else {
            return;
        };
        let failed = |(_, work): &(Key, Work)| matches!(work, Work::Failed(_));
        if held.iter().filter(|entry| failed(entry)).count() >= FAILURES
            && let Some(oldest) = held.iter().position(failed)
        {
            held.remove(oldest);
        }
        held.push((key, Work::Failed(message.to_owned())));
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.end(None);
    }
}

/// Copies, first messages in one and actions outlive the request that starts
/// them. Lever cancels one when its connection closes, so each keeps its own
/// until it ends.
pub(in crate::bridge) struct Jobs {
    pool: side::Pool,
    held: Held,
}

fn start(project: &str, start: wire::CopyStart, key: &str) -> CreateProjectCopy {
    CreateProjectCopy {
        project: project.to_owned(),
        key: key.to_owned(),
        folder: None,
        start: match start {
            wire::CopyStart::Current {} => lever::CopyStart::Current,
            wire::CopyStart::Branch { name } => lever::CopyStart::Branch(name),
            wire::CopyStart::RemoteDefault {} => lever::CopyStart::RemoteDefault,
        },
        branch: None,
        exclude: Vec::new(),
        compare_with: None,
    }
}

fn made(reply: Received) -> Reply {
    match reply {
        Received::ProjectCopy { copy: made } => Reply::Copy {
            copy: copy(&made, None),
        },
        Received::ThreadLaunched(launch) => Reply::Sent {
            thread: launch.thread_id,
        },
        Received::Error {
            code: ErrorCode::Working,
            ..
        } => Reply::Preparing {},
        other => refusal(other),
    }
}

fn message(socket: &mut FramedStream, until: Instant) -> Result<ServerMessage, FrameError> {
    socket.read_frame_before(until)
}

fn finish(side: &Side, request: &Local, hold: &Hold, result: &mpsc::Sender<Reply>) -> io::Result<Reply> {
    let ended = (|| {
        let mut socket = side.connect(side.deadline)?;
        socket.write_frame_before(request, side.deadline)?;
        let early = side.deadline.checked_sub(ANSWER).unwrap_or(side.deadline);
        let read = |socket: &mut FramedStream, until| {
            lever::read_reply(socket, |peer| message(peer, until), |_, _| Ok::<_, FrameError>(()))
        };
        match read(&mut socket, early) {
            Err(FrameError::TimedOut) => {
                hold.told();
                let _ = result.send(Reply::Preparing {});
                read(&mut socket, Instant::now() + LIMIT)
            }
            reply => reply,
        }
        .map_err(io::Error::from)
    })();
    match ended {
        Ok(reply) => {
            let reply = made(reply);
            hold.end(match &reply {
                Reply::Error { message } => Some(message),
                _ => None,
            });
            Ok(reply)
        }
        Err(problem) => {
            hold.end(Some(LOST));
            Err(problem)
        }
    }
}

fn copy_path(socket: &mut FramedStream, side: &Side, project: &str, id: String) -> io::Result<Result<String, Reply>> {
    let request = Local::ProjectCopies(ProjectCopies {
        project: project.to_owned(),
        before: None,
        id: Some(id.clone()),
    });
    Ok(match ask(socket, request, side.deadline)? {
        Received::ProjectCopies { copies, .. } => copies
            .into_iter()
            .find(|status| status.copy.id == id)
            .map(|status| status.copy.working.path)
            .ok_or_else(|| error("This copy is unavailable.")),
        other => Err(refusal(other)),
    })
}

fn run(side: &Side, mut request: RunProjectScript, result: &mpsc::Sender<Reply>) -> io::Result<Option<Reply>> {
    let id = crate::random().map_err(|_| io::Error::other("Could not name this run."))?;
    request.request_id = Some(id.clone());
    let mut socket = side.connect(side.deadline)?;
    if let Some(copy) = request.copy_path.take() {
        match copy_path(&mut socket, side, &request.project, copy)? {
            Ok(folder) => request.copy_path = Some(folder),
            Err(refused) => return Ok(Some(refused)),
        }
    }
    ask(&mut socket, Local::Projects { watch: true }, side.deadline)?;
    socket.write_frame_before(&Local::RunProjectScript(request), side.deadline)?;
    let early = side.deadline.checked_sub(ANSWER).unwrap_or(side.deadline);
    let mut until = early;
    let mut started = false;
    loop {
        match message(&mut socket, until).map(ServerMessage::into_event) {
            Ok(Ok(Event::ProjectScript(run))) if !started && run.request_id.as_ref() == Some(&id) => {
                let _ = result.send(Reply::Run { run: run.run_id });
                started = true;
                until = Instant::now() + LIMIT;
            }
            Ok(Ok(_)) => {}
            Ok(Err(reply)) => {
                return Ok((!started).then(|| match reply {
                    Received::ProjectScript(run) => Reply::Run { run: run.run_id },
                    other => refusal(other),
                }));
            }
            Err(FrameError::TimedOut) if !started => {
                return Ok(Some(error("This action did not start in time. Try again.")));
            }
            Err(problem) => return Err(problem.into()),
        }
    }
}

impl Jobs {
    pub(in crate::bridge) fn new(path: &Path) -> Self {
        Self {
            pool: side::Pool::new(
                path,
                4,
                "Too many copies or actions are at work. Wait for one to finish.",
            ),
            held: Held::default(),
        }
    }

    pub(super) fn prepare(&self, call: Call, project: &str, key: &str, from: wire::CopyStart) {
        let request = Local::CreateProjectCopy(start(project, from, key));
        self.finish(call, (project.to_owned(), key.to_owned()), request);
    }

    pub(super) fn launch(&self, call: Call, request: LaunchThread) {
        let key = format!("launch {}", request.request_id.as_deref().unwrap_or_default());
        let project = request.project.clone().unwrap_or_default();
        self.finish(call, (project, key), Local::LaunchThread(request));
    }

    fn finish(&self, call: Call, key: Key, request: Local) {
        let hold = match self.held.begin(key) {
            Ok(hold) => hold,
            Err(failure) => {
                let _ = call
                    .result
                    .send(failure.map_or(Reply::Preparing {}, |message| Reply::Error { message }));
                return;
            }
        };
        self.pool.hold(call, move |side, result| {
            finish(&side, &request, &hold, result).map(Some)
        });
    }

    pub(super) fn run(&self, call: Call, request: RunProjectScript) {
        let place = request.copy_path.as_deref().unwrap_or_default();
        let key = format!("action {} {place}", request.script_id);
        let Ok(hold) = self.held.begin((request.project.clone(), key)) else {
            let _ = call.result.send(error(super::RUNNING));
            return;
        };
        self.pool.hold(call, move |side, result| {
            let _hold = hold;
            run(&side, request, result)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_action_refusal_waits_for_the_worker_to_give_up_its_place() {
        use crate::bridge::tests::{request, send};
        use crowbar_ipc::frames::{LARGE_MAX_FRAME, VERSION_1, state_version};
        use serde_json::json;
        use std::{os::unix::net::UnixListener, thread};

        for copy in [None, Some("c")] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("person");
            let listener = UnixListener::bind(&path).unwrap();
            let side = Side::new(&path, Instant::now() + crate::bridge::TIMEOUT);
            let action = RunProjectScript {
                project: "p".into(),
                script_id: "test".into(),
                expected_revision: Some("r".into()),
                thread_id: None,
                copy_path: copy.map(str::to_owned),
                setup: false,
                request_id: None,
            };
            thread::scope(|scope| {
                scope.spawn(|| {
                    let (mut peer, _) = listener.accept().unwrap();
                    peer.set_read_timeout(Some(ANSWER)).unwrap();
                    state_version(&mut peer, VERSION_1, LARGE_MAX_FRAME).unwrap();
                    if copy.is_some() {
                        assert!(matches!(request(&mut peer), Local::ProjectCopies(_)));
                    } else {
                        assert_eq!(request(&mut peer), Local::Projects { watch: true });
                        send(&mut peer, json!({"reply":"projects","projects":[]}));
                        assert!(matches!(request(&mut peer), Local::RunProjectScript(_)));
                    }
                    send(
                        &mut peer,
                        json!({"reply":"error","code":"refused","message":"Try later."}),
                    );
                });
                let (result, early) = mpsc::channel();
                let reply = run(&side, action, &result).unwrap();
                assert_eq!(early.try_recv(), Err(mpsc::TryRecvError::Empty));
                assert_eq!(reply, Some(error("Try later.")));
            });
        }
    }

    #[test]
    fn work_that_failed_leaves_the_next_try_alone_as_it_ends() {
        let held = Held::default();
        let key = || ("p".to_owned(), "k".to_owned());
        let first = held.begin(key()).ok().unwrap();
        first.told();
        first.end(Some("Failed"));
        assert_eq!(held.begin(key()).err(), Some(Some("Failed".into())));
        let next = held.begin(key()).ok().unwrap();
        drop(first);
        assert_eq!(held.begin(key()).err(), Some(None));
        drop(next);
        let unasked = held.begin(key()).ok().unwrap();
        unasked.end(Some("Failed"));
        let next = held.begin(key()).ok().unwrap();
        drop(unasked);
        assert_eq!(held.begin(key()).err(), Some(None));
        drop(next);
    }

    #[test]
    fn the_newest_failures_wait_for_whoever_asks_again() {
        let held = Held::default();
        let key = |n: usize| ("p".to_owned(), format!("{:03}", 999 - n));
        for n in 0..FAILURES + 5 {
            let hold = held.begin(key(n)).ok().unwrap();
            hold.told();
            hold.end(Some(&n.to_string()));
        }
        for n in 0..FAILURES + 5 {
            let kept = held.begin(key(n)).err();
            assert_eq!(kept, (n >= 5).then(|| Some(n.to_string())));
        }
    }
}
