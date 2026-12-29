// SPDX-License-Identifier: MIT

mod attachments;
mod choices;
mod commands;
mod delegation;
mod details;
mod diffs;
mod events;
mod history;
mod paths;
mod projects;
mod quotes;
mod requests;
mod side;
#[cfg(test)]
mod tests;

use crate::{
    project,
    stream::{self, Stream},
    uploads::Claim,
};
use crowbar_ipc::frames::{FramedStream, LARGE_MAX_FRAME, VERSION_1};
use crowbar_protocol::{
    lever::{self, ClientRequest, Reply, ServerMessage},
    remote::lever as wire,
};
use rustix::event::{PollFd, PollFlags, Timespec};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(20);
const STATUS_INTERVAL: Duration = Duration::from_secs(1);

const FILES_IN_A_COPY: &str = "The first message in a copy can carry text and quotes. Send the files in the next one.";

struct Call {
    request: wire::Request,
    files: Option<Claim>,
    deadline: Instant,
    result: mpsc::Sender<wire::Reply>,
}

struct Inbox {
    sender: mpsc::SyncSender<Call>,
    wake: UnixStream,
    home: PathBuf,
}

#[derive(Clone)]
pub(crate) struct Bridge(Arc<Mutex<Option<Inbox>>>);

fn disconnected() -> io::Error {
    io::Error::from(io::ErrorKind::NotConnected)
}

impl Bridge {
    pub(crate) fn request(&self, request: wire::Request) -> io::Result<wire::Reply> {
        self.call(request, None)
    }

    pub(crate) fn send(&self, request: wire::Request, files: Claim) -> io::Result<wire::Reply> {
        self.call(request, Some(files))
    }

    fn call(&self, request: wire::Request, files: Option<Claim>) -> io::Result<wire::Reply> {
        let deadline = Instant::now() + TIMEOUT;
        let (result, receive) = mpsc::channel();
        let hidden = projects::hidden(&request);
        let home = {
            let mut inbox = self.0.lock().map_err(|_| disconnected())?;
            let inbox = inbox.as_mut().ok_or_else(disconnected)?;
            inbox
                .sender
                .try_send(Call {
                    request,
                    files,
                    deadline,
                    result,
                })
                .map_err(|_| disconnected())?;
            inbox.wake.write_all(&[1])?;
            inbox.home.clone()
        };
        let reply = receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| disconnected())?;
        Ok(match reply {
            wire::Reply::Error { message } => wire::Reply::Error {
                message: paths::from_home(&message, &home, hidden),
            },
            reply => reply,
        })
    }
}

pub(crate) fn start(path: PathBuf, mut stream: Stream) -> io::Result<Bridge> {
    let bridge = Bridge(Arc::new(Mutex::new(None)));
    let inbox = Arc::downgrade(&bridge.0);
    let pools = Pools::new(&path);
    thread::Builder::new().name("remote-lever".into()).spawn(move || {
        while inbox.strong_count() != 0 {
            let _ = Session::connect(&path, &mut stream).and_then(|mut session| session.run(&inbox, &pools));
            stream.offline();
            let Some(current) = inbox.upgrade() else { break };
            let Ok(mut slot) = current.lock() else { break };
            *slot = None;
            drop(slot);
            drop(current);
            thread::sleep(Duration::from_millis(250));
        }
    })?;
    Ok(bridge)
}

struct Pools {
    models: side::Pool,
    searches: side::Pool,
    deletes: side::Pool,
    lookups: side::Pool,
    sends: side::Pool,
    projects: side::Pool,
    folders: side::Pool,
    jobs: projects::Jobs,
}

impl Pools {
    fn new(path: &Path) -> Self {
        Self {
            models: side::Pool::new(path, 2, "The model list is busy. Try again."),
            searches: side::Pool::new(path, 2, "Search is busy. Try again."),
            deletes: side::Pool::new(path, 2, "Lever is deleting other threads. Try again."),
            lookups: side::Pool::new(path, 2, "Lever is busy with other checks. Try again."),
            sends: side::Pool::new(path, 2, "Another message is being sent. Try again."),
            projects: side::Pool::new(path, 4, "Lever is busy with other projects. Try again."),
            folders: side::Pool::new(path, 2, "Other folders are slow to answer. Try again."),
            jobs: projects::Jobs::new(path),
        }
    }
}

struct Session<'a> {
    reader: FramedStream,
    writer: UnixStream,
    stream: &'a mut Stream,
    initial: Option<wire::Snapshot>,
    projects: projects::Projects,
    threads: BTreeMap<String, lever::ThreadSummary>,
    reads: details::Reads,
    status: lever::RemoteStatus,
    refresh: BTreeSet<String>,
    deferred: BTreeMap<String, Instant>,
    closing: BTreeSet<String>,
    offered: commands::Offered,
    delegation: delegation::Delegation,
    next_status: Instant,
    deadline: Instant,
}

impl<'a> Session<'a> {
    fn connect(path: &Path, stream: &'a mut Stream) -> io::Result<Self> {
        let deadline = Instant::now() + TIMEOUT;
        let writer = connect_person(path, deadline)?.into_inner();
        let mut session = Self {
            reader: FramedStream::from_stream(writer.try_clone()?, LARGE_MAX_FRAME),
            writer,
            stream,
            initial: Some(wire::Snapshot::default()),
            projects: projects::Projects::default(),
            threads: BTreeMap::new(),
            reads: details::Reads::default(),
            status: lever::RemoteStatus::default(),
            refresh: BTreeSet::new(),
            deferred: BTreeMap::new(),
            closing: BTreeSet::new(),
            offered: commands::Offered::default(),
            delegation: delegation::Delegation::default(),
            next_status: Instant::now(),
            deadline,
        };
        let Reply::Projects { home, projects, hidden } = session.ask(ClientRequest::Projects { watch: true })? else {
            return Err(disconnected());
        };
        session.projects = projects::Projects::at(home);
        session.projects(projects, hidden)?;
        let Reply::List { threads } = session.ask(ClientRequest::List {
            watch: true,
            archived: true,
        })?
        else {
            return Err(disconnected());
        };
        session.threads(threads, vec![])?;
        let _unread = session.refresh_waits()?;
        session.check_status()?;
        let busy = std::mem::take(&mut session.refresh);
        for thread in busy {
            session.resume(&thread)?;
        }
        Ok(session)
    }

    fn activate(&mut self) -> io::Result<()> {
        self.stream.reset(self.initial.take().ok_or_else(disconnected)?)
    }

    fn run(&mut self, inbox: &Weak<Mutex<Option<Inbox>>>, pools: &Pools) -> io::Result<()> {
        let (mut signal, wake) = UnixStream::pair()?;
        let (sender, calls) = mpsc::sync_channel(32);
        {
            let current = inbox.upgrade().ok_or_else(disconnected)?;
            let mut slot = current.lock().map_err(|_| disconnected())?;
            self.activate()?;
            let home = self.projects.home().to_owned();
            *slot = Some(Inbox { sender, wake, home });
        }
        loop {
            self.deadline = Instant::now() + TIMEOUT;
            if Instant::now() >= self.next_status {
                self.check_status()?;
            }
            if let Some(thread) = self.next_refresh(Instant::now()) {
                self.resume(&thread)?;
            }
            let timeout = if self.refresh.is_empty() {
                let deadline = self.deferred.values().copied().min().unwrap_or(self.next_status);
                deadline.min(self.next_status).saturating_duration_since(Instant::now())
            } else {
                Duration::ZERO
            };
            let timeout = Timespec::try_from(timeout).map_err(io::Error::other)?;
            let mut fds = [
                PollFd::new(&self.reader, PollFlags::IN),
                PollFd::new(&signal, PollFlags::IN),
            ];
            rustix::io::retry_on_intr(|| rustix::event::poll(&mut fds, Some(&timeout)))?;
            let [socket, pending] = fds.map(|fd| !fd.revents().is_empty());
            if socket {
                self.receive()?;
            }
            if pending {
                signal.read_exact(&mut [0])?;
                let call = calls.recv().map_err(|_| disconnected())?;
                self.deadline = call.deadline;
                if Instant::now() < self.deadline
                    && let Some(call) = self.aside(call, pools)?
                {
                    let reply = self.dispatch(call.request)?;
                    let _ = call.result.send(reply);
                }
            }
        }
    }
}

impl Session<'_> {
    /// Hand a slow request to a side connection. Any other comes back to be answered here.
    fn aside(&mut self, mut call: Call, pools: &Pools) -> io::Result<Option<Call>> {
        if let wire::Request::Send { target, .. } = &mut call.request
            && let wire::Target::New { place, .. } = &*target
            && (place.is_some() || call.files.is_some())
            && let Err(refused) = self.only_asked_switches(target)?
        {
            drop(call.files.take());
            let _ = call.result.send(side::error(refused));
            return Ok(None);
        }
        Ok(match &call.request {
            wire::Request::Choices { project, thread } => {
                let cwd = match (thread, project) {
                    (Some(id), _) => self.threads.get(id).map(|t| t.cwd.clone()),
                    (_, Some(id)) => self.projects.primary(id),
                    _ => Some(String::new()),
                };
                let cursor = self.stream.cursor();
                pools.models.start(call, move |side| match cwd {
                    Some(cwd) => choices::choices(&side, cwd, cursor),
                    None => Ok(side::error("This working folder is unavailable.")),
                });
                None
            }
            wire::Request::Search { text, project, cursor } => {
                let (text, project, cursor) = (text.clone(), project.clone(), *cursor);
                pools
                    .searches
                    .start(call, move |side| history::search(&side, text, project, cursor));
                None
            }
            wire::Request::Delete { thread } => {
                let thread = thread.clone();
                pools.deletes.start(call, move |side| history::delete(&side, thread));
                None
            }
            wire::Request::DelegateTargets { thread } | wire::Request::TaskEvidence { thread } => {
                if self.threads.contains_key(thread) {
                    delegation::look_up(call, self.stream.cursor(), &pools.lookups);
                } else {
                    let _ = call.result.send(side::error(delegation::NO_THREAD));
                }
                None
            }
            wire::Request::Send {
                target, text, quotes, ..
            } if call.files.is_some() => {
                if matches!(
                    target,
                    wire::Target::New {
                        place: Some(wire::Place::Copy { .. }),
                        ..
                    }
                ) {
                    drop(call.files.take());
                    let _ = call.result.send(side::error(FILES_IN_A_COPY));
                    return Ok(None);
                }
                match requests::send(target.clone(), text.clone(), quotes, |id| self.projects.primary(id)) {
                    Ok(send) => {
                        let Some(files) = call.files.take() else {
                            return Ok(None);
                        };
                        pools
                            .sends
                            .start(call, move |side| attachments::send(&side, send, files));
                    }
                    Err(refused) => {
                        drop(call.files.take());
                        let _ = call.result.send(side::error(refused));
                    }
                }
                None
            }
            _ => self.projects.aside(call, pools, self.stream.cursor()),
        })
    }
}

fn connect_person(path: &Path, deadline: Instant) -> io::Result<FramedStream> {
    let mut socket = FramedStream::connect_before(path, LARGE_MAX_FRAME, deadline)?;
    if crowbar_ipc::peer_uid(&socket)? != crowbar_ipc::current_euid() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    socket.handshake_before(VERSION_1, deadline)?;
    Ok(socket)
}
