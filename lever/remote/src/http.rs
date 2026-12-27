// SPDX-License-Identifier: MIT

use crate::{Auth, Connection, Error, Error::Unauthorized, digest, proof};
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
    Exchange(ExchangeRequest),
    Renew,
    Negotiate(Negotiate),
    Devices,
    Revoke(RevokeRequest),
    Ticket,
    Lever(lever::Request),
    Upgrade,
}

pub(super) fn origin(value: &str) -> Result<String, Error> {
    let url = Url::parse(value).map_err(|_| Error::BadRequest)?;
    let canonical = url.origin().ascii_serialization();
    if url.scheme() != "https" || value.strip_suffix('/').unwrap_or(value) != canonical {
        return Err(Error::BadRequest);
    }
    Ok(canonical)
}

impl Request<'_> {
    fn operation(&self, origin: &str) -> Result<Operation, Error> {
        if self.peer != Ipv4Addr::LOCALHOST
            || self.scheme != "https"
            || !origin
                .strip_prefix("https://")
                .is_some_and(|host| host.eq_ignore_ascii_case(self.authority))
        {
            return Err(Unauthorized);
        }
        let bad = |_| Error::BadRequest;
        let empty = self.body.is_empty();
        match (self.method, self.target) {
            ("POST", routes::EXCHANGE) => Ok(Operation::Exchange(decode(self.body).map_err(bad)?)),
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
            Self::Renew | Self::Negotiate(_) | Self::Exchange(_) => None,
        }
    }
}

impl Auth {
    /// Authorize and commit a single v1 operation before returning its result for dispatch.
    pub fn handle(&mut self, request: Request<'_>, now: u64) -> Result<Outcome, Error> {
        let op = request.operation(&self.origin)?;
        let token = match op {
            Operation::Exchange(_) if request.authorization.is_none() => None,
            Operation::Exchange(_) => return Err(Unauthorized),
            _ => Some(request.token()?),
        };
        let uri = format!("{}{}", self.origin, request.target);
        let proof = proof::verify(request.dpop, request.method, &uri, token, now)?;
        self.expire(now);
        if self.state.replay.contains_key(&proof.replay) {
            return Err(Unauthorized);
        }
        let mut next = self.state.clone();
        next.replay.insert(proof.replay, proof.expires_at);
        let Some(token) = token else {
            let Operation::Exchange(exchange) = op else {
                return Err(Unauthorized);
            };
            let session = next.exchange(exchange, proof.jkt, now)?;
            self.commit(next)?;
            return Ok(Outcome::Session(session));
        };

        let hash = digest(token.as_bytes());
        let session = if matches!(op, Operation::Upgrade) {
            next.tickets.remove(&hash).ok_or(Unauthorized)?.session
        } else {
            hash
        };
        let binding = next.sessions.get_mut(&session).ok_or(Unauthorized)?;
        if proof.jkt != binding.jkt {
            return Err(Unauthorized);
        }
        let scopes = binding.device.scopes;
        if op.required_scope().is_some_and(|scope| !scopes.contains(scope)) {
            self.commit(next)?;
            return Err(Error::Forbidden);
        }
        binding.device.last_used_at = binding.device.last_used_at.max(now);
        let outcome = match op {
            Operation::Exchange(_) => return Err(Unauthorized),
            Operation::Renew => Outcome::Session(binding.session(token.into())),
            Operation::Negotiate(request) => Outcome::Capabilities(request.select(self.machine(), scopes)),
            Operation::Devices => Outcome::Devices(next.devices()),
            Operation::Revoke(request) => {
                next.revoke(&request.device_id);
                Outcome::Revoked
            }
            Operation::Ticket => Outcome::Ticket(next.ticket(session, proof.jkt, now)?),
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
