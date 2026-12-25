use super::LauncherClient;
use crowbar_actions::{
    ActionError,
    git::{CloneField, CloneRefusal},
};
use crowbar_ipc::line::{read_bounded_line, write_json_line};
use crowbar_protocol::launcher::{GitCloneArgs, GitClonePlan, GitCloneReply, MAX_REPLY_BYTES, Reply, Request};
use crowbar_protocol::lever::DirectoryIdentity;
use std::{
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClonePlan {
    pub(crate) args: GitCloneArgs,
    pub(crate) makes_parent: bool,
}

pub(crate) fn plan_clone(launcher: &LauncherClient, args: GitCloneArgs) -> Result<ClonePlan, CloneRefusal> {
    let unchecked = || {
        CloneField::Parent.refuses(ActionError::io(
            "Could not check the folder with the launcher service. Try again.",
        ))
    };
    let request = Request::CheckClone { args: args.clone() };
    match launcher
        .exchange::<GitClonePlan>(&request, MAX_REPLY_BYTES)
        .map_err(|_| unchecked())?
    {
        Reply::Accepted(plan) => Ok(ClonePlan {
            makes_parent: plan.makes_parent,
            args: GitCloneArgs {
                destination: plan.destination,
                ..args
            },
        }),
        Reply::Refused(error) => Err(serde_json::from_value(error).unwrap_or_else(|_| unchecked())),
    }
}

#[derive(Debug, Default)]
struct Progress {
    cancelled: bool,
    connection: Weak<UnixStream>,
}

#[derive(Clone, Debug)]
pub(crate) struct CloneJob {
    pub(crate) args: GitCloneArgs,
    progress: Arc<Mutex<Progress>>,
}

impl CloneJob {
    pub(crate) fn new(args: GitCloneArgs) -> Self {
        Self {
            args,
            progress: Arc::default(),
        }
    }

    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn cancel(&self) {
        let mut progress = self.progress();
        progress.cancelled = true;
        if let Some(socket) = progress.connection.upgrade() {
            let _ = socket.shutdown(Shutdown::Write);
        }
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.progress().cancelled
    }

    pub(crate) fn cancellation_confirmed(&self, refusal: &CloneRefusal) -> bool {
        self.cancelled() && *refusal == cancelled()
    }
}

impl PartialEq for CloneJob {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.progress, &other.progress)
    }
}

impl Eq for CloneJob {}

fn unavailable() -> CloneRefusal {
    CloneField::Remote.refuses(ActionError::unavailable(
        "Could not reach the launcher service. Check the destination before trying again.",
    ))
}

fn cancelled() -> CloneRefusal {
    CloneField::Remote.refuses(ActionError::unavailable("Clone cancelled. You can try again."))
}

pub(crate) fn clone_project(launcher: &LauncherClient, job: &CloneJob) -> Result<DirectoryIdentity, CloneRefusal> {
    if job.cancelled() {
        return Err(cancelled());
    }
    let path = launcher.socket.as_deref().ok_or_else(unavailable)?;
    let socket = UnixStream::connect(path).map_err(|_| unavailable())?;
    exchange(socket, job)
}

fn exchange(socket: UnixStream, job: &CloneJob) -> Result<DirectoryIdentity, CloneRefusal> {
    let request = job.args.shell_request().ok_or_else(unavailable)?;
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|_| unavailable())?;
    let socket = Arc::new(socket);
    {
        let mut progress = job.progress();
        if progress.cancelled {
            return Err(cancelled());
        }
        progress.connection = Arc::downgrade(&socket);
    }
    write_json_line(&mut &*socket, &request).map_err(|_| if job.cancelled() { cancelled() } else { unavailable() })?;
    let line = read_bounded_line(&*socket, MAX_REPLY_BYTES).map_err(|_| unavailable())?;
    match serde_json::from_str::<Reply<GitCloneReply>>(&line).map_err(|_| unavailable())? {
        Reply::Accepted(reply) => Ok(reply.identity),
        Reply::Refused(error) => Err(serde_json::from_value(error).unwrap_or_else(|_| unavailable())),
    }
}

#[cfg(test)]
mod tests {
    use super::{super::feed::PATIENCE, *};
    use crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES;
    use std::io::{Read, Write};

    fn job() -> CloneJob {
        CloneJob::new(GitCloneArgs {
            remote: "/source/Book.git".into(),
            destination: "/work/Book".into(),
        })
    }

    #[test]
    fn only_a_requested_and_confirmed_cancellation_is_routine() {
        let job = job();
        assert!(!job.cancellation_confirmed(&cancelled()));
        job.cancel();
        assert!(job.cancellation_confirmed(&cancelled()));
        assert!(!job.cancellation_confirmed(&unavailable()));
        assert!(!job.cancellation_confirmed(&CloneField::Remote.refuses(ActionError::io(cancelled().error.message))));
    }

    #[test]
    fn cancellation_during_connection_sends_no_request() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let job = job();
        job.cancel();
        assert_eq!(exchange(client, &job), Err(cancelled()));
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn cancelling_preserves_the_final_reply_when_the_checkout_was_already_published() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(PATIENCE)).unwrap();
        let job = job();
        let worker = job.clone();
        let result = std::thread::spawn(move || exchange(client, &worker));
        read_bounded_line(&peer, MAX_SHELL_REQUEST_BYTES).unwrap();
        job.cancel();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        let identity = DirectoryIdentity("2:8:42".into());
        write_json_line(
            &mut peer,
            &Reply::Accepted(GitCloneReply {
                identity: identity.clone(),
            }),
        )
        .unwrap();
        assert_eq!(result.join().unwrap(), Ok(identity));
    }

    #[test]
    fn a_missing_incomplete_or_invalid_reply_cannot_open_a_project_or_repeat_private_input() {
        for reply in [
            Vec::new(),
            br#"{"ok":true}"#.to_vec(),
            b"{\"ok\":true}\n".to_vec(),
            b"{\"ok\":true,\"identity\":null}\n".to_vec(),
            b"{\"ok\":true,\"identity\":\"\"}\n".to_vec(),
            b"private\n".to_vec(),
            b"{\"ok\":false,\"error\":\"private\"}\n".to_vec(),
            vec![b'x'; MAX_REPLY_BYTES + 1],
        ] {
            let (client, mut peer) = UnixStream::pair().unwrap();
            peer.write_all(&reply).unwrap();
            peer.shutdown(Shutdown::Write).unwrap();
            assert_eq!(exchange(client, &job()), Err(unavailable()));
        }
    }
}
