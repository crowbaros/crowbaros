use super::transport::{self, Channel, Key, Role, accept, connect, decode, encode, listen, now, remaining};
use super::trust::{Trust, valid_name};
use super::{Failure, Result};
use crowbar_protocol::lever::{
    FleetCall, FleetDestination, FleetMachine, FleetPair, FleetReply, FleetReport, FleetRequest, SecretValue,
};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::time::Duration;

const CODE_LIFETIME: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub(crate) struct Route {
    pub(crate) pair: FleetPair,
    pub(crate) thread: String,
    pub(crate) id: String,
}

pub(super) enum News {
    Continue(FleetReply),
    Incoming {
        route: Route,
        call: FleetCall,
        reply: mpsc::Sender<FleetReport>,
    },
    Done(Result<FleetReply>),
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

impl Worker {
    pub(super) fn run(
        trust: Arc<Trust>,
        stop: UnixStream,
        news: mpsc::Sender<News>,
        commands: mpsc::Receiver<FleetRequest>,
        first: FleetRequest,
    ) {
        let worker = Worker {
            trust,
            stop,
            news,
            commands,
        };
        let result = worker.start(first);
        let _ = worker.notify(News::Done(result));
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

    fn start(&self, first: FleetRequest) -> Result<FleetReply> {
        match first {
            FleetRequest::List {} => self.trust.list(),
            FleetRequest::Offer { name, listen: bind } => {
                let listener = listen(bind)?;
                let (local, private) = self.trust.identity(name)?;
                let code = transport::random()?;
                let expires = now().saturating_add(CODE_LIFETIME);
                let offered = FleetReply::Offered {
                    local: local.clone(),
                    address: listener.local_addr()?,
                    code: SecretValue::new(encode(&*code)),
                    seconds: CODE_LIFETIME.as_secs(),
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
            FleetRequest::Join { name, address, code } => {
                let code = decode(code.as_str())?;
                let (local, private) = self.trust.identity(name)?;
                self.pair(
                    connect(address)?,
                    Role::Initiator,
                    local,
                    private,
                    code,
                    now().saturating_add(CODE_LIFETIME),
                )
            }
            FleetRequest::Revoke { pair } => {
                self.trust.revoke(&pair)?;
                Ok(FleetReply::Revoked { pair })
            }
            FleetRequest::Route { pair, thread, listen } => self.route(pair, thread, listen),
            FleetRequest::Contact { destination, operation } => self.contact(destination, operation),
            FleetRequest::Wait {} | FleetRequest::Confirm { .. } | FleetRequest::Cancel {} => Err(Failure::Step),
        }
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
        Ok(FleetReply::Paired { pair })
    }

    fn contact(&self, destination: FleetDestination, operation: FleetCall) -> Result<FleetReply> {
        let pair = &destination.pair;
        let key = self.trust.key_for(pair)?;
        if let FleetCall::Answer { ticket, .. } = &operation
            && !ticket.comes_from(pair)
        {
            return Err(Failure::Unpaired);
        }
        let stream = connect(destination.address)?;
        let mut channel = Channel::paired(stream, &self.stop, Role::Initiator, &key, pair)?;
        self.trust.key_for(pair)?;
        channel.send(&operation)?;
        let response: FleetReport = channel.receive().map_err(|error| {
            if matches!(operation, FleetCall::Answer { .. }) {
                Failure::UnknownAnswer
            } else {
                error
            }
        })?;
        self.trust.key_for(pair)?;
        match (&operation, &response) {
            (FleetCall::Verify {}, FleetReport::Verified {})
            | (FleetCall::Pending {}, FleetReport::Idle {} | FleetReport::LocalOnly {})
            | (FleetCall::Answer { .. }, FleetReport::Stale {} | FleetReport::Invalid {}) => (),
            (FleetCall::Pending {}, FleetReport::Question(decision)) if decision.ticket.comes_from(pair) => (),
            (FleetCall::Answer { ticket, .. }, FleetReport::Answered { ticket: receipt }) if ticket == receipt => (),
            _ => return Err(Failure::Verification),
        }
        Ok(FleetReply::Received { destination, response })
    }

    fn route(&self, pair: FleetPair, thread: String, address: SocketAddr) -> Result<FleetReply> {
        let key = self.trust.key_for(&pair)?;
        let listener = listen(address)?;
        let reply = FleetReply::Routing {
            pair: pair.clone(),
            thread: thread.clone(),
            address: listener.local_addr()?,
        };
        match self.next(reply, None)? {
            FleetRequest::Wait {} => (),
            FleetRequest::Cancel {} => return Ok(FleetReply::Cancelled {}),
            _ => return Err(Failure::Step),
        }
        let route = Route {
            pair,
            thread,
            id: encode(&*transport::random()?),
        };
        let mut offered = None;
        loop {
            let stream = accept(&listener, &self.stop, None)?;
            let Ok(mut channel) = Channel::paired(stream, &self.stop, Role::Responder, &key, &route.pair) else {
                continue;
            };
            let Ok(call) = channel.receive::<FleetCall>() else {
                continue;
            };
            self.trust.key_for(&route.pair)?;
            let report = match call {
                FleetCall::Verify {} => FleetReport::Verified {},
                FleetCall::Answer { ref ticket, .. } if offered.as_ref() != Some(ticket) => FleetReport::Stale {},
                call => self.forward(&route, call)?,
            };
            match &report {
                FleetReport::Question(decision) => offered = Some(decision.ticket.clone()),
                FleetReport::Answered { .. } | FleetReport::LocalOnly {} | FleetReport::Idle {} => offered = None,
                FleetReport::Stale {} | FleetReport::Invalid {} | FleetReport::Verified {} => (),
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
