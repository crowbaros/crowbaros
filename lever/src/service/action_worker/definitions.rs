use super::super::wire::{PeerReply, ReplyFrame, RequestOutcome, error_outcome, error_reply};
use crowbar_protocol::lever::{AgentHomeRequest, ErrorCode, Reply};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct Definitions {
    home: Option<PathBuf>,
    pending: Option<Pending>,
}

struct Pending {
    peer: Option<u64>,
    result: mpsc::Receiver<ReplyFrame>,
}

const UNAVAILABLE: &str = "Could not open the Agent's home. Check the account's home folder and try again.";

impl Definitions {
    pub(super) fn set_person_home(&mut self, home: PathBuf) {
        self.home = Some(home);
    }

    pub(super) fn start(
        &mut self,
        peer: u64,
        request: AgentHomeRequest,
        wake: Option<&std::os::unix::net::UnixStream>,
    ) -> RequestOutcome {
        if self.pending.is_some() {
            return error_outcome(ErrorCode::Working, "The Agent's home is busy. Try again in a moment.");
        }
        let Some(home) = self.home.clone() else {
            return error_outcome(ErrorCode::StorageError, UNAVAILABLE);
        };
        let Some(mut wake) = wake.and_then(|socket| socket.try_clone().ok()) else {
            return error_outcome(ErrorCode::StorageError, UNAVAILABLE);
        };
        let (send, result) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("agent-home".into())
            .spawn(move || {
                let reply = match crate::agent_home::run(&home, request) {
                    Ok(answer) => Reply::AgentHome(answer).into(),
                    Err(error) => error_reply(error.code, &error.message),
                };
                let _ = send.send(reply);
                let _ = wake.write_all(&[1]);
            })
            .is_err()
        {
            return error_outcome(ErrorCode::StorageError, UNAVAILABLE);
        }
        self.pending = Some(Pending {
            peer: Some(peer),
            result,
        });
        RequestOutcome::default()
    }

    pub(super) fn forget(&mut self, peer: u64) {
        if let Some(pending) = &mut self.pending
            && pending.peer == Some(peer)
        {
            pending.peer = None;
        }
    }

    pub(super) fn completed(&mut self) -> Option<PeerReply> {
        let message = match self.pending.as_ref()?.result.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => error_reply(ErrorCode::StorageError, UNAVAILABLE),
        };
        Some(PeerReply {
            peer_id: self.pending.take()?.peer?,
            message,
            subscribe: None,
        })
    }
}
