mod home;
mod projects;
mod tasks;
mod threads;

use super::transport::{self, Channel, Key, Role, accept, connect, decode, encode, listen, now, remaining};
use super::trust::{Trust, valid_name};
use super::{Failure, Result};
use crowbar_protocol::lever::{
    DefinitionPath, FleetCall, FleetDestination, FleetHomeReport, FleetMachine, FleetPair, FleetReply, FleetReport,
    FleetRequest, FleetTaskReport, HomeOffer, SecretValue,
};
pub(crate) use projects::{ProjectContact, ProjectJob};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Duration;
pub(crate) use threads::Transfer;

const CODE_LIFETIME: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub(crate) struct Route {
    pub(crate) pair: FleetPair,
    pub(crate) thread: String,
    pub(crate) id: String,
}

pub(super) enum News {
    Continue(FleetReply),
    CheckHome {
        offer: Box<HomeOffer>,
        file: Option<(DefinitionPath, String)>,
        reply: mpsc::Sender<Result<bool>>,
    },
    ApplyHome(Box<crowbar_protocol::lever::HomeReview>),
    Incoming {
        route: Route,
        call: FleetCall,
        reply: mpsc::Sender<FleetReport>,
    },
    Project(Box<ProjectContact>),
    Transfer(Box<Transfer>),
    Done(Result<FleetReply>, Vec<String>),
}

pub(super) struct Worker {
    trust: Arc<Trust>,
    stop: UnixStream,
    news: mpsc::Sender<News>,
    commands: mpsc::Receiver<FleetRequest>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "step", rename_all = "kebab-case", deny_unknown_fields)]
enum Pairing {
    Identity(FleetMachine),
    Confirm(FleetPair),
    Saved {},
}

fn confirmed_report(pair: &FleetPair, call: &FleetCall, received: Result<FleetReport>) -> Result<FleetReport> {
    match received {
        Ok(report) if call.accepts(pair, &report) => {
            if let FleetReport::Task(answer) = &report
                && let FleetTaskReport::Targets {
                    thread,
                    linked: Some(target),
                    ..
                } = answer.as_ref()
                && super::linked_target_id(&pair.reversed(), thread, &target.place, target.copy.as_ref())? != target.id
            {
                return Err(Failure::Verification);
            }
            Ok(report)
        }
        _ if call.is_answer() => Err(Failure::UnknownAnswer),
        Ok(FleetReport::Task(report))
            if matches!(call, FleetCall::Task(_)) && matches!(report.as_ref(), FleetTaskReport::Busy {}) =>
        {
            Err(Failure::Busy)
        }
        Ok(FleetReport::Invalid {} | FleetReport::Stale {}) if matches!(call, FleetCall::Task(_)) => {
            Err(Failure::AssignmentRoute)
        }
        Err(error) => Err(error),
        Ok(_) => Err(Failure::Verification),
    }
}

impl Worker {
    pub(super) fn run(
        trust: Arc<Trust>,
        stop: UnixStream,
        news: mpsc::Sender<News>,
        commands: mpsc::Receiver<FleetRequest>,
        first: FleetRequest,
        project: ProjectJob,
        home: Option<PathBuf>,
    ) {
        let worker = Worker {
            trust,
            stop,
            news,
            commands,
        };
        if let FleetRequest::ReviewHome(request) = first {
            let news = home
                .as_deref()
                .ok_or(Failure::HomeLocal)
                .and_then(|home| home::review(&worker, home, *request))
                .unwrap_or_else(|reason| News::Done(Err(reason), Vec::new()));
            let _ = worker.notify(news);
            return;
        }
        let result = worker.start(first, &project, home.as_deref());
        let suggestions = project.suggestions(&result);
        let _ = worker.notify(News::Done(result, suggestions));
    }

    fn notify(&self, update: News) -> Result<()> {
        self.news.send(update).map_err(|_| Failure::Cancelled)?;
        (&self.stop).write_all(&[1]).map_err(|_| Failure::Cancelled)
    }

    fn next(&self, reply: FleetReply, until: Option<Duration>) -> Result<FleetRequest> {
        self.notify(News::Continue(reply))?;
        let next = match until {
            None => self.commands.recv().map_err(|_| Failure::Cancelled)?,
            Some(end) => {
                let request = self.commands.recv_timeout(remaining(end)?).map_err(|err| match err {
                    mpsc::RecvTimeoutError::Timeout => Failure::Expired,
                    mpsc::RecvTimeoutError::Disconnected => Failure::Cancelled,
                })?;
                remaining(end)?;
                request
            }
        };
        Ok(next)
    }

    fn start(&self, first: FleetRequest, job: &ProjectJob, home: Option<&Path>) -> Result<FleetReply> {
        match first {
            FleetRequest::List {} => self.trust.list(),
            FleetRequest::Offer { name, listen } => self.offer(name, listen, CODE_LIFETIME),
            FleetRequest::Join { name, address, code } => {
                let code = decode(code.as_str().trim()).map_err(|_| Failure::InvalidCode)?;
                let (local, private) = self.trust.identity(name)?;
                self.pair(
                    connect(address, &self.stop)?,
                    Role::Initiator,
                    local,
                    private,
                    code,
                    now().saturating_add(CODE_LIFETIME),
                )
            }
            FleetRequest::Revoke { pair, .. } => {
                self.trust.revoke(&pair)?;
                Ok(FleetReply::Revoked { pair })
            }
            FleetRequest::AcceptTasks { pair, thread, listen } => tasks::serve(self, pair, thread, listen),
            FleetRequest::ShareHome {
                pair,
                listen,
                selection,
            } => home::serve(self, home.ok_or(Failure::HomeLocal)?, pair, listen, selection),
            FleetRequest::ReviewHome(_)
            | FleetRequest::ApplyHome { .. }
            | FleetRequest::TaskTargets { .. }
            | FleetRequest::Handoffs { .. }
            | FleetRequest::Assign { .. }
            | FleetRequest::TaskQuestion { .. }
            | FleetRequest::SyncTask { .. }
            | FleetRequest::CloseTask { .. }
            | FleetRequest::AnswerTask { .. } => Err(Failure::Step),
            FleetRequest::Listen { pair, listen } => self.serve(pair, None, listen),
            FleetRequest::Route { pair, thread, listen } => self.serve(pair, Some(thread), listen),
            FleetRequest::ShareThreads {
                pair,
                listen,
                accept_moves,
            } => threads::serve(self, pair, listen, accept_moves),
            FleetRequest::ShareProject { pair, project, listen } => {
                projects::serve_project(self, pair, project, listen, job)
            }
            FleetRequest::Contact { destination, operation } => self.contact(destination, operation),
            FleetRequest::Wait {} | FleetRequest::Confirm { .. } | FleetRequest::Cancel {} => Err(Failure::Step),
        }
    }

    fn offer(&self, name: String, bind: SocketAddr, lifetime: Duration) -> Result<FleetReply> {
        let listener = listen(bind)?;
        let (local, private) = self.trust.identity(name)?;
        let code = transport::random()?;
        let expires = now().saturating_add(lifetime);
        let offered = FleetReply::Offered {
            local: local.clone(),
            address: listener.local_addr()?,
            code: SecretValue::new(encode(&*code)),
            seconds: lifetime.as_secs(),
        };
        match self.next(offered, Some(expires))? {
            FleetRequest::Wait {} => (),
            FleetRequest::Cancel {} => return Ok(FleetReply::Cancelled {}),
            _ => return Err(Failure::Step),
        }
        let stream = accept(&listener, &self.stop, Some(expires))?;
        drop(listener);
        self.pair(stream, Role::Responder, local, private, code, expires)
    }

    fn pair(
        &self,
        stream: TcpStream,
        role: Role,
        local: FleetMachine,
        private: Key,
        code: Key,
        expires: Duration,
    ) -> Result<FleetReply> {
        let (mut channel, key, pairing) = Channel::pairing(stream, &self.stop, role, &private, &code, expires)?;
        drop(code);
        drop(private);
        channel.send(&Pairing::Identity(local.clone()))?;
        let Pairing::Identity(peer) = channel.receive()? else {
            return Err(Failure::Verification);
        };
        if peer.id != key || local.id == key || !valid_name(&peer.name) {
            return Err(Failure::Verification);
        }
        let pair = FleetPair { local, peer, pairing };
        channel.await_confirmation();
        let review = FleetReply::Review { pair: pair.clone() };
        match self.next(review, Some(expires))? {
            FleetRequest::Confirm { pair: reviewed } if reviewed == pair => (),
            FleetRequest::Cancel {} => return Ok(FleetReply::Cancelled {}),
            _ => return Err(Failure::Step),
        }
        channel.send(&Pairing::Confirm(pair.clone()))?;
        if channel.receive::<Pairing>()? != Pairing::Confirm(pair.reversed()) {
            return Err(Failure::Verification);
        }
        remaining(expires)?;
        self.trust.remember(&pair)?;
        let saved = channel
            .send(&Pairing::Saved {})
            .and_then(|()| channel.receive::<Pairing>());
        if !matches!(saved, Ok(Pairing::Saved {})) {
            self.trust.revoke(&pair)?;
            return Err(Failure::Unavailable);
        }
        self.trust.key_for(&pair)?;
        Ok(FleetReply::Paired { pair })
    }

    fn check_definition(&self, offer: &HomeOffer, file: Option<(&DefinitionPath, &str)>) -> Result<()> {
        if offer
            .selection
            .definitions
            .iter()
            .any(|entry| crate::credentials::in_definition(&entry.path.to_string()))
        {
            return Err(Failure::HomePrivate);
        }
        let (reply, result) = mpsc::channel();
        self.notify(News::CheckHome {
            offer: Box::new(offer.clone()),
            file: file.map(|(path, text)| (path.clone(), text.to_owned())),
            reply,
        })?;
        let public = result.recv().map_err(|_| Failure::Cancelled)??;
        if let Some((path, text)) = file
            && (!public || crate::agent_home::sharing::checked_text(path, text).is_err())
        {
            return Err(Failure::HomeFile(Box::new(path.clone())));
        }
        Ok(())
    }

    fn contact(&self, destination: FleetDestination, operation: FleetCall) -> Result<FleetReply> {
        let pair = &destination.pair;
        let key = self.trust.key_for(pair)?;
        if let FleetCall::Answer { ticket, .. } = &operation
            && !ticket.comes_from(pair)
        {
            return Err(Failure::Unpaired);
        }
        let stream = connect(destination.address, &self.stop)?;
        let mut channel = Channel::paired(stream, &self.stop, Role::Initiator, &key, pair)?;
        self.trust.key_for(pair)?;
        channel.send(&operation)?;
        let received = channel.receive().and_then(|response| {
            self.trust.key_for(pair)?;
            let response = threads::after_offer(self, &mut channel, pair, &operation, response)?;
            self.trust.key_for(pair)?;
            Ok(response)
        });
        let response = confirmed_report(pair, &operation, received)?;
        if let FleetReport::Home(report) = &response
            && let FleetHomeReport::Offered(offer) = report.as_ref()
        {
            self.check_definition(offer, None)?;
        }
        Ok(FleetReply::Received { destination, response })
    }

    fn serve(&self, pair: FleetPair, thread: Option<String>, address: SocketAddr) -> Result<FleetReply> {
        let key = self.trust.key_for(&pair)?;
        let listener = listen(address)?;
        let address = listener.local_addr()?;
        let reply = match &thread {
            Some(thread) => FleetReply::Routing {
                pair: pair.clone(),
                thread: thread.clone(),
                address,
            },
            None => FleetReply::Listening {
                pair: pair.clone(),
                address,
            },
        };
        match self.next(reply, None)? {
            FleetRequest::Wait {} => (),
            FleetRequest::Cancel {} => return Ok(FleetReply::Cancelled {}),
            _ => return Err(Failure::Step),
        }
        let route = match thread {
            Some(thread) => Some(Route {
                pair: pair.clone(),
                thread,
                id: encode(&*transport::random()?),
            }),
            None => None,
        };
        let mut offered = None;
        loop {
            let stream = accept(&listener, &self.stop, None)?;
            let Ok(mut channel) = Channel::paired(stream, &self.stop, Role::Responder, &key, &pair) else {
                continue;
            };
            let Ok(call) = channel.receive::<FleetCall>() else {
                continue;
            };
            self.trust.key_for(&pair)?;
            let report = match (&route, call) {
                (_, FleetCall::Project(_) | FleetCall::Home(_)) => FleetReport::VerificationOnly {},
                (_, FleetCall::Threads(_) | FleetCall::Task(_)) => FleetReport::Invalid {},
                (_, FleetCall::Verify {}) => FleetReport::Verified {},
                (None, FleetCall::Pending {}) => FleetReport::VerificationOnly {},
                (None, FleetCall::Answer { .. }) => FleetReport::Stale {},
                (_, FleetCall::Answer { ref ticket, .. }) if offered.as_ref() != Some(ticket) => FleetReport::Stale {},
                (Some(route), call) => self.forward(route, call)?,
            };
            match &report {
                FleetReport::Question(decision) => offered = Some(decision.ticket.clone()),
                FleetReport::Answered { .. } | FleetReport::LocalOnly {} | FleetReport::Idle {} => offered = None,
                FleetReport::Threads(_)
                | FleetReport::Task(_)
                | FleetReport::Home(_)
                | FleetReport::Project(_)
                | FleetReport::Stale {}
                | FleetReport::Invalid {}
                | FleetReport::Verified {}
                | FleetReport::VerificationOnly {} => (),
            }
            let _ = channel.send(&report);
        }
    }

    fn forward(&self, route: &Route, call: FleetCall) -> Result<FleetReport> {
        let (reply, result) = mpsc::channel();
        self.notify(News::Incoming {
            route: route.clone(),
            call,
            reply,
        })?;
        result.recv().map_err(|_| Failure::Cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::{
        FleetAnswer, FleetCopy, FleetTaskCall, FleetTicket, LinkedTarget, MachineId, ProjectPlace,
    };
    use std::net::Ipv4Addr;

    fn reviewed_target(pair: &FleetPair) -> LinkedTarget {
        let place = ProjectPlace {
            owner: pair.peer.id.clone(),
            project: "project".into(),
            folder: "/Book".into(),
            identity: "primary".into(),
        };
        let copy = Some(FleetCopy {
            id: "draft".into(),
            folder: "/Draft".into(),
            identity: "draft-folder".into(),
        });
        let id = crate::store::fleet_digest(&(&pair.reversed(), "offered", &place, &copy)).unwrap();
        LinkedTarget { id, place, copy }
    }

    fn offer(thread: &str, target: LinkedTarget) -> FleetReport {
        FleetReport::Task(Box::new(FleetTaskReport::Targets {
            linked: Some(Box::new(target)),
            thread: thread.into(),
            targets: Vec::new(),
            capacity: None,
        }))
    }

    #[test]
    fn another_thread_or_copy_cannot_reuse_the_reviewed_linked_target() {
        let pair = paired();
        let target = reviewed_target(&pair);
        let call = FleetCall::Task(Box::new(FleetTaskCall::LinkedTargets {
            place: target.place.clone(),
        }));
        let check = |thread, target| confirmed_report(&pair, &call, Ok(offer(thread, target)));
        assert!(check("offered", target.clone()).is_ok());
        assert!(check("different", target.clone()).is_err());
        assert!(check("offered", LinkedTarget { copy: None, ..target }).is_err());
    }

    fn paired() -> FleetPair {
        let machine = |name: &str| FleetMachine {
            id: MachineId(name.into()),
            name: name.into(),
        };
        FleetPair {
            local: machine("Reader"),
            peer: machine("Writer"),
            pairing: "confirmed".into(),
        }
    }

    #[test]
    fn a_busy_task_listener_is_retryable_only_for_task_contacts() {
        let pair = paired();
        let call = FleetCall::Task(Box::new(FleetTaskCall::Targets {}));
        let busy = FleetReport::Task(Box::new(FleetTaskReport::Busy {}));
        assert_eq!(confirmed_report(&pair, &call, Ok(busy.clone())), Err(Failure::Busy));
        assert_eq!(
            confirmed_report(&pair, &FleetCall::Verify {}, Ok(busy)),
            Err(Failure::Verification)
        );
        for report in [FleetReport::Stale {}, FleetReport::Invalid {}] {
            assert_eq!(
                confirmed_report(&pair, &call, Ok(report)),
                Err(Failure::AssignmentRoute)
            );
        }
    }

    #[test]
    fn a_lost_or_unrelated_receipt_cannot_confirm_or_deny_a_sent_answer() {
        let pair = paired();
        let ticket = FleetTicket {
            origin: pair.peer.id.clone(),
            destination: pair.local.id.clone(),
            pairing: pair.pairing.clone(),
            route: "one".into(),
            thread: "t-owner".into(),
            turn: 3,
            request: "r-live".into(),
            subagent: None,
        };
        let call = FleetCall::Answer {
            ticket: ticket.clone(),
            answer: FleetAnswer::Decline {},
        };
        let other = FleetTicket {
            request: "r-other".into(),
            ..ticket
        };
        for report in [
            Err(Failure::Unavailable),
            Err(Failure::Unpaired),
            Ok(FleetReport::Task(Box::new(FleetTaskReport::Busy {}))),
            Ok(offer("different", reviewed_target(&pair))),
            Ok(FleetReport::Verified {}),
            Ok(FleetReport::Answered { ticket: other }),
        ] {
            assert_eq!(confirmed_report(&pair, &call, report), Err(Failure::UnknownAnswer));
        }
        assert_eq!(
            confirmed_report(&pair, &call, Ok(FleetReport::Stale {})),
            Ok(FleetReport::Stale {})
        );
        assert_eq!(
            confirmed_report(&pair, &FleetCall::Verify {}, Err(Failure::Unavailable)),
            Err(Failure::Unavailable)
        );
    }

    #[test]
    fn expiry_precedes_even_an_already_queued_wait_for_the_code() {
        let directory = tempfile::tempdir().unwrap();
        let (_control, stop) = UnixStream::pair().unwrap();
        let (news, events) = mpsc::channel();
        let (input, commands) = mpsc::channel();
        let worker = Worker {
            trust: Arc::new(Trust::new(directory.path().to_owned())),
            stop,
            news,
            commands,
        };
        input.send(FleetRequest::Wait {}).unwrap();
        let offer = worker.offer("Writer".into(), (Ipv4Addr::LOCALHOST, 0).into(), Duration::ZERO);
        assert_eq!(offer, Err(Failure::Expired));
        let News::Continue(FleetReply::Offered { local, seconds, .. }) = events.try_recv().unwrap() else {
            panic!("expected one offer");
        };
        assert_eq!(seconds, 0);
        assert!(events.try_recv().is_err());
        assert_eq!(
            worker.trust.list().unwrap(),
            FleetReply::List {
                local: Some(local),
                pairs: Vec::new()
            }
        );
    }
}
