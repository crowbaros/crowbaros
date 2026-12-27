// SPDX-License-Identifier: MIT

use crate::{Auth, Connection, Error, Error::Unauthorized, State, digest, proof};
use crowbar_protocol::remote::{
    Capabilities, Negotiate, Scope,
    auth::{DeviceList, ExchangeRequest, RevokeRequest, Session, Ticket},
    decode, lever, routes,
};
use std::net::{IpAddr, Ipv4Addr};
use url::Url;

/// Supply the TCP peer, trusted Serve scheme and authority, and the complete
/// request target including any query. Reject duplicate headers before dispatch.
pub struct Request<'a> {
    pub peer: IpAddr,
    pub scheme: &'a str,
    pub authority: &'a str,
    pub method: &'a str,
    pub target: &'a str,
    pub authorization: Option<&'a str>,
    pub dpop: &'a str,
    pub body: &'a [u8],
}

pub enum Outcome {
    Session(Session),
    Capabilities(Capabilities),
    Devices(DeviceList),
    Revoked,
    Ticket(Ticket),
    Lever(lever::Request),
    Upgrade(Connection),
}

enum Operation {
    Renew,
    Negotiate(Negotiate),
    Devices,
    Revoke(RevokeRequest),
    Ticket,
    Lever(lever::Request),
    Upgrade,
}

pub(super) fn origin(value: &str) -> Result<String, Error> {
    let (scheme, authority) = value
        .strip_suffix('/')
        .unwrap_or(value)
        .split_once("://")
        .ok_or(Error::BadRequest)?;
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(Error::BadRequest);
    }
    https_origin(authority)
}

fn https_origin(authority: &str) -> Result<String, Error> {
    let value = format!("https://{authority}");
    let url = Url::parse(&value).map_err(|_| Error::BadRequest)?;
    let canonical = url.origin().ascii_serialization();
    let default_port = url.port().is_none()
        && value
            .strip_suffix(":443")
            .is_some_and(|base| base.eq_ignore_ascii_case(&canonical));
    if !value.eq_ignore_ascii_case(&canonical) && !default_port {
        return Err(Error::BadRequest);
    }
    Ok(canonical)
}

impl Request<'_> {
    fn check_transport(&self, origin: &str) -> Result<(), Error> {
        if self.peer != Ipv4Addr::LOCALHOST
            || self.scheme != "https"
            || https_origin(self.authority).as_deref() != Ok(origin)
        {
            return Err(Unauthorized);
        }
        Ok(())
    }

    fn operation(&self) -> Result<Operation, Error> {
        let bad = |_| Error::BadRequest;
        let empty = self.body.is_empty();
        match (self.method, self.target) {
            ("POST", routes::RENEW) if empty => Ok(Operation::Renew),
            ("POST", routes::NEGOTIATE) => Ok(Operation::Negotiate(decode(self.body).map_err(bad)?)),
            ("GET", routes::DEVICES) if empty => Ok(Operation::Devices),
            ("POST", routes::REVOKE) => Ok(Operation::Revoke(decode(self.body).map_err(bad)?)),
            ("POST", routes::TICKET) if empty => Ok(Operation::Ticket),
            ("POST", routes::LEVER) => Ok(Operation::Lever(decode(self.body).map_err(bad)?)),
            ("GET", routes::STREAM) if empty => Ok(Operation::Upgrade),
            _ => Err(Error::BadRequest),
        }
    }

    fn token(&self) -> Result<&str, Error> {
        let (scheme, token) = self
            .authorization
            .and_then(|value| value.split_once(' '))
            .ok_or(Unauthorized)?;
        if !scheme.eq_ignore_ascii_case("DPoP") || token.is_empty() || token.bytes().any(|b| b.is_ascii_whitespace()) {
            return Err(Unauthorized);
        }
        Ok(token)
    }
}

impl Operation {
    fn required_scope(&self) -> Option<Scope> {
        match self {
            Self::Devices | Self::Revoke(_) => Some(Scope::RemoteManage),
            Self::Ticket | Self::Upgrade => Some(Scope::LeverRead),
            Self::Lever(request) => Some(request.required_scope()),
            Self::Renew | Self::Negotiate(_) => None,
        }
    }
}

impl Auth {
    fn prove(&mut self, request: &Request<'_>, token: Option<&str>, now: u64) -> Result<(State, String), Error> {
        let uri = format!("{}{}", self.origin, request.target);
        let proof = proof::verify(request.dpop, request.method, &uri, token, now)?;
        self.expire(now)?;
        if proof.expires_at <= self.state.last_replay_expiry || self.state.replay.contains_key(&proof.replay) {
            return Err(Unauthorized);
        }
        let mut next = self.state.clone();
        next.replay.insert(proof.replay, proof.expires_at);
        Ok((next, proof.jkt))
    }

    /// Authorize and commit a single v1 operation before returning its result for dispatch.
    pub fn handle(&mut self, request: Request<'_>, now: u64) -> Result<Outcome, Error> {
        request.check_transport(&self.origin)?;
        if (request.method, request.target) == ("POST", routes::EXCHANGE) {
            if request.authorization.is_some() {
                return Err(Unauthorized);
            }
            let (mut next, jkt) = self.prove(&request, None, now)?;
            let exchange: ExchangeRequest = decode(request.body).map_err(|_| Error::BadRequest)?;
            let session = next.exchange(exchange, jkt, now)?;
            self.commit(next)?;
            return Ok(Outcome::Session(session));
        }

        let op = request.operation()?;
        let token = request.token()?;
        let (mut next, jkt) = self.prove(&request, Some(token), now)?;
        let hash = digest(token.as_bytes());
        let session = if matches!(op, Operation::Upgrade) {
            next.tickets.remove(&hash).ok_or(Unauthorized)?.session
        } else {
            hash
        };
        let binding = next.sessions.get_mut(&session).ok_or(Unauthorized)?;
        if jkt != binding.jkt {
            return Err(Unauthorized);
        }
        let scopes = binding.device.scopes;
        if op.required_scope().is_some_and(|scope| !scopes.contains(scope)) {
            self.commit(next)?;
            return Err(Error::Forbidden);
        }
        binding.device.last_used_at = binding.device.last_used_at.max(now);
        let outcome = match op {
            Operation::Renew => Outcome::Session(binding.session(token.into())),
            Operation::Negotiate(request) => Outcome::Capabilities(request.select(self.machine(), scopes)),
            Operation::Devices => Outcome::Devices(next.devices()),
            Operation::Revoke(request) => {
                self.state = next;
                self.revoke(&request.device_id)?;
                return Ok(Outcome::Revoked);
            }
            Operation::Ticket => Outcome::Ticket(next.ticket(session, jkt, now)?),
            Operation::Lever(operation) => Outcome::Lever(operation),
            Operation::Upgrade => {
                let (_, close) = binding.sockets.get_or_insert_with(|| async_channel::bounded(1));
                Outcome::Upgrade(Connection {
                    session,
                    close: close.clone(),
                })
            }
        };
        self.commit(next)?;
        Ok(outcome)
    }
}
