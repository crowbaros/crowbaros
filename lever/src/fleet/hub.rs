use super::trust::Trust;
use super::worker::{News, ProjectContact, ProjectJob, Route, Worker};
use super::{Failure, Result};
use crowbar_protocol::lever::{FleetCall, FleetPair, FleetReply, FleetReport, FleetRequest};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

pub(crate) const MAX_CONNECTIONS: usize = 16;

#[derive(Default)]
pub(crate) struct Fleet {
    trust: Option<Arc<Trust>>,
    jobs: HashMap<u64, Job>,
    expired: HashSet<u64>,
}

pub(crate) enum Update {
    Transfer {
        peer: u64,
        transfer: Box<super::Transfer>,
    },
    Reply {
        peer: u64,
        result: Result<FleetReply>,
        suggestions: Vec<String>,
    },
    Project {
        peer: u64,
        contact: Box<ProjectContact>,
    },
    CheckHome {
        offer: Box<crowbar_protocol::lever::HomeOffer>,
        file: Option<(crowbar_protocol::lever::DefinitionPath, String)>,
        reply: mpsc::Sender<Result<bool>>,
    },
    ApplyHome {
        peer: u64,
        review: Box<crowbar_protocol::lever::HomeReview>,
    },
    Incoming {
        peer: u64,
        route: Route,
        call: FleetCall,
        reply: mpsc::Sender<FleetReport>,
    },
}

struct Job {
    pair: Option<FleetPair>,
    removing: bool,
    answering: bool,
    pending: bool,
    wake: UnixStream,
    commands: mpsc::Sender<FleetRequest>,
    news: mpsc::Receiver<News>,
}

impl Fleet {
    pub(crate) fn fds(&self) -> impl Iterator<Item = RawFd> {
        self.jobs.values().map(|job| job.wake.as_raw_fd())
    }

    pub(crate) fn serving(&self, peer: u64, pair: &FleetPair) -> bool {
        self.jobs
            .get(&peer)
            .is_some_and(|job| !job.removing && job.pending && job.pair.as_ref() == Some(pair))
    }

    pub(crate) fn disconnect(&mut self, peer: u64) {
        self.expired.remove(&peer);
        if self.jobs.get(&peer).is_some_and(|job| !job.removing) {
            self.jobs.remove(&peer);
        }
    }

    pub(crate) fn submit(
        &mut self,
        peer: u64,
        state: PathBuf,
        request: FleetRequest,
        project: ProjectJob,
        home: Option<PathBuf>,
    ) -> Result<Vec<(u64, Failure)>> {
        let expired = self.expired.remove(&peer);
        if matches!(
            request,
            FleetRequest::Confirm { .. }
                | FleetRequest::Wait {}
                | FleetRequest::Cancel {}
                | FleetRequest::ApplyHome { .. }
        ) {
            if expired {
                return Err(Failure::Expired);
            }
            let job = self
                .jobs
                .get_mut(&peer)
                .filter(|job| !job.pending)
                .ok_or(Failure::Step)?;
            job.pending = true;
            let _ = job.commands.send(request);
            return Ok(Vec::new());
        }
        let removing = matches!(request, FleetRequest::Revoke { .. });
        let answering = matches!(&request,FleetRequest::Contact {operation,..} if operation.is_answer());
        let pair = match &request {
            FleetRequest::AcceptTasks { pair, .. }
            | FleetRequest::Revoke { pair, .. }
            | FleetRequest::ShareThreads { pair, .. }
            | FleetRequest::ShareProject { pair, .. }
            | FleetRequest::ShareHome { pair, .. }
            | FleetRequest::Listen { pair, .. }
            | FleetRequest::Route { pair, .. } => Some(pair.clone()),
            FleetRequest::Contact { destination, .. } => Some(destination.pair.clone()),
            FleetRequest::ReviewHome(request) => Some(request.destination.pair.clone()),
            _ => None,
        };
        let capacity = match request {
            FleetRequest::Revoke { .. } => MAX_CONNECTIONS + 2,
            FleetRequest::List {} => MAX_CONNECTIONS + 1,
            _ => MAX_CONNECTIONS,
        };
        if self.jobs.contains_key(&peer)
            || self.jobs.len() >= capacity
            || self.jobs.values().any(|job| job.removing && job.pair == pair)
        {
            return Err(Failure::Busy);
        }
        let trust = Arc::clone(self.trust.get_or_insert_with(|| Arc::new(Trust::new(state))));
        let (wake, stop) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (commands, receive) = mpsc::channel();
        let (send, news) = mpsc::channel();
        std::thread::Builder::new()
            .name("lever-fleet".into())
            .spawn(move || Worker::run(trust, stop, send, receive, request, project, home))
            .map_err(|_| Failure::Busy)?;
        let mut stopped = Vec::new();
        if removing {
            self.jobs.retain(|&id, job| {
                if job.pair != pair {
                    return true;
                }
                if job.pending {
                    let reason = if job.answering {
                        Failure::UnknownAnswer
                    } else {
                        Failure::Unpaired
                    };
                    stopped.push((id, reason));
                }
                false
            });
        }
        self.jobs.insert(
            peer,
            Job {
                pair,
                removing,
                answering,
                pending: true,
                wake,
                commands,
                news,
            },
        );
        Ok(stopped)
    }

    pub(crate) fn collect(&mut self) -> Vec<Update> {
        let mut updates = Vec::new();
        self.jobs.retain(|&peer, job| {
            let _ = job.wake.read(&mut [0; 16]);
            match job.news.try_recv() {
                Ok(News::Continue(answer)) => {
                    job.pending = false;
                    updates.push(Update::Reply {
                        peer,
                        suggestions: Vec::new(),
                        result: Ok(answer),
                    });
                }
                Ok(News::CheckHome { offer, file, reply }) => updates.push(Update::CheckHome { offer, file, reply }),
                Ok(News::ApplyHome(review)) => {
                    updates.push(Update::ApplyHome { peer, review });
                    return false;
                }
                Ok(News::Incoming { route, call, reply }) => updates.push(Update::Incoming {
                    peer,
                    route,
                    call,
                    reply,
                }),
                Ok(News::Transfer(transfer)) => updates.push(Update::Transfer { peer, transfer }),
                Ok(News::Project(contact)) => updates.push(Update::Project { peer, contact }),
                Ok(News::Done(result, suggestions)) => {
                    if job.pending {
                        updates.push(Update::Reply {
                            peer,
                            result,
                            suggestions,
                        });
                    } else if matches!(result, Err(Failure::Expired)) {
                        self.expired.insert(peer);
                    }
                    return false;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if job.pending {
                        updates.push(Update::Reply {
                            peer,
                            suggestions: Vec::new(),
                            result: Err(if job.answering {
                                Failure::UnknownAnswer
                            } else {
                                Failure::Unavailable
                            }),
                        });
                    }
                    return false;
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
            true
        });
        updates
    }
}
