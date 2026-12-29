// SPDX-License-Identifier: MIT

use super::*;
use crate::proof::signing::Key;
use crowbar_protocol::remote::{Capabilities, Feature, Negotiate, auth::RevokeRequest, routes};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{fs, net::Ipv4Addr, os::unix::fs::PermissionsExt};
use tempfile::TempDir;

const ORIGIN: &str = "https://example.org";
const START: u64 = 1_800_000_000;

fn open(dir: &TempDir) -> Auth {
    Auth::open(&dir.path().join("remote"), ORIGIN, "Desktop".into()).unwrap()
}

fn request<'a>(target: &'a str, body: &'a [u8], authorization: Option<&'a str>, dpop: &'a str) -> Request<'a> {
    Request {
        peer: Ipv4Addr::LOCALHOST.into(),
        scheme: "https",
        authority: "example.org",
        method: if matches!(target, routes::STREAM | routes::DEVICES) {
            "GET"
        } else {
            "POST"
        },
        target,
        authorization,
        dpop,
        body,
    }
}

fn send(
    auth: &mut Auth,
    key: &Key,
    token: Option<&Secret>,
    route: &str,
    body: &[u8],
    now: u64,
    jti: &str,
) -> Result<Outcome, Error> {
    let token = token.map(Secret::as_str);
    let header = token.map(|value| format!("DPoP {value}"));
    let mut req = request(route, body, header.as_deref(), "");
    let jwt = key.sign(req.method, &format!("{ORIGIN}{route}"), token, now, jti);
    req.dpop = &jwt;
    auth.handle(req, now)
}

fn exchange(auth: &mut Auth, key: &Key, grant: &PairingGrant, scopes: Scopes, now: u64) -> Result<Session, Error> {
    let body = ExchangeRequest {
        grant: grant.grant.clone(),
        device_name: "Phone".into(),
        scopes,
    };
    let result = send(
        auth,
        key,
        None,
        routes::EXCHANGE,
        &serde_json::to_vec(&body).unwrap(),
        now,
        &random().unwrap(),
    )?;
    let Outcome::Session(session) = result else { panic!() };
    Ok(session)
}

pub(crate) fn live_connection(auth: &mut Auth, now: u64) -> (Connection, String) {
    let key = Key::new();
    let grant = auth.pair(Scopes::READ_ONLY, now).unwrap();
    let session = exchange(auth, &key, &grant, Scopes::READ_ONLY, now).unwrap();
    let client = Client { key, session };
    (client.connect(auth, now), client.session.device_id)
}

struct Client {
    key: Key,
    session: Session,
}

impl Client {
    fn pair(auth: &mut Auth, scopes: Scopes) -> Self {
        let key = Key::new();
        let grant = auth.pair(scopes, START).unwrap();
        let session = exchange(auth, &key, &grant, scopes, START).unwrap();
        Self { key, session }
    }

    fn call(&self, auth: &mut Auth, route: &str, body: &[u8], now: u64) -> Result<Outcome, Error> {
        send(
            auth,
            &self.key,
            Some(&self.session.access_token),
            route,
            body,
            now,
            &random().unwrap(),
        )
    }

    fn ticket(&self, auth: &mut Auth, now: u64) -> Ticket {
        let Outcome::Ticket(ticket) = self.call(auth, routes::TICKET, &[], now).unwrap() else {
            panic!()
        };
        assert_eq!(ticket.cnf, self.session.cnf);
        assert_eq!(ticket.expires_at, now + 30);
        ticket
    }

    fn connect(&self, auth: &mut Auth, now: u64) -> Connection {
        let ticket = self.ticket(auth, now);
        upgrade(auth, &self.key, &ticket.ticket, now).unwrap()
    }
}

fn upgrade(auth: &mut Auth, key: &Key, token: &Secret, now: u64) -> Result<Connection, Error> {
    let result = send(auth, key, Some(token), routes::STREAM, &[], now, &random().unwrap())?;
    let Outcome::Upgrade(connection) = result else { panic!() };
    Ok(connection)
}

fn scopes(mask: u8) -> Scopes {
    [
        Scope::LeverRead,
        Scope::LeverOperate,
        Scope::LeverSecrets,
        Scope::RemoteManage,
        Scope::OsRead,
        Scope::OsOperate,
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(i, scope)| (mask & (1 << i) != 0).then_some(scope))
    .collect()
}

proptest! {
    #[test]
    fn only_a_live_grant_with_a_nonempty_intersection_issues_one_session(
        offered in 1u8..16, requested in 0u8..64, age in 0u64..600,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut auth = open(&dir);
        let key = Key::new();
        let grant = auth.pair(scopes(offered), START).unwrap();
        let result = exchange(&mut auth, &key, &grant, scopes(requested), START + age);
        if age >= 300 {
            prop_assert_eq!(result, Err(Error::Unauthorized));
        } else if offered & requested == 0 {
            prop_assert_eq!(result, Err(Error::Forbidden));
            prop_assert!(exchange(&mut auth, &key, &grant, scopes(offered), START + age).is_ok());
        } else {
            prop_assert_eq!(result.unwrap().scopes, scopes(offered & requested));
        }
        prop_assert_eq!(exchange(&mut auth, &key, &grant, scopes(offered), START + age), Err(Error::Unauthorized));
    }
}

#[test]
fn grant_consumption_and_session_binding_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let grant = auth.pair(Scopes::READ_ONLY, START).unwrap();
    let expired = auth.pair(Scopes::READ_ONLY, START).unwrap();
    assert_eq!(grant.expires_at, START + 300);
    drop(auth);
    let mut auth = open(&dir);
    assert_eq!(auth.machine(), grant.machine);
    let key = Key::new();
    let session = exchange(&mut auth, &key, &grant, Scopes::PAIRING, START + 299).unwrap();
    assert_eq!(session.scopes, Scopes::READ_ONLY);
    drop(auth);
    let mut auth = open(&dir);
    assert_eq!(
        exchange(&mut auth, &key, &grant, Scopes::PAIRING, START + 299),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        exchange(&mut auth, &key, &expired, Scopes::PAIRING, START + 300),
        Err(Error::Unauthorized)
    );
    let token = Some(&session.access_token);
    assert!(matches!(
        send(&mut auth, &Key::new(), token, routes::RENEW, &[], START + 300, "one"),
        Err(Error::Unauthorized)
    ));
    send(&mut auth, &key, token, routes::RENEW, &[], START + 300, "one").unwrap();
    drop(auth);
    let mut auth = open(&dir);
    assert!(matches!(
        send(&mut auth, &key, token, routes::TICKET, &[], START + 360, "one"),
        Err(Error::Unauthorized)
    ));
    send(&mut auth, &key, token, routes::TICKET, &[], START + 361, "two").unwrap();
}

#[test]
fn renewal_and_socket_use_move_the_idle_deadline_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::READ_ONLY);
    let socket = client.connect(&mut auth, START);
    let now = START + 30 * 86400 - 1;
    assert_eq!(client.session.expires_at, now + 1);
    let Outcome::Session(renewed) = client.call(&mut auth, routes::RENEW, &[], now).unwrap() else {
        panic!()
    };
    assert_eq!(renewed.expires_at, now + 30 * 86400);
    assert_eq!(
        renewed,
        Session {
            expires_at: renewed.expires_at,
            ..client.session.clone()
        }
    );
    assert_eq!(auth.devices(now).unwrap().devices.len(), 1);
    assert!(!socket.is_closed());
    let resume = auth.subscribe(&socket, br#"{"after":null}"#, now + 2).unwrap();
    assert!(resume.after.is_none());
    auth.expire(renewed.expires_at + 1).unwrap();
    assert!(!socket.is_closed());
    auth.expire(renewed.expires_at + 2).unwrap();
    assert!(socket.is_closed());
    assert!(matches!(
        client.call(&mut auth, routes::RENEW, &[], renewed.expires_at + 2),
        Err(Error::Unauthorized)
    ));
    assert!(auth.devices(renewed.expires_at + 2).unwrap().devices.is_empty());
}

#[test]
fn revocation_wakes_every_socket_for_just_that_device_and_invalidates_outstanding_tickets() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::PAIRING);
    let other = Client::pair(&mut auth, Scopes::READ_ONLY);
    let first = client.connect(&mut auth, START);
    let second = client.connect(&mut auth, START);
    let kept = other.connect(&mut auth, START);
    let ticket = client.ticket(&mut auth, START);
    let id = &client.session.device_id;
    let body = serde_json::to_vec(&RevokeRequest { device_id: id.clone() }).unwrap();
    assert!(matches!(
        client.call(&mut auth, routes::REVOKE, &body, START),
        Err(Error::Forbidden)
    ));
    assert!(!first.is_closed());
    let manager = Client::pair(&mut auth, scopes(8));
    assert!(matches!(
        manager.call(&mut auth, routes::REVOKE, &body, START),
        Ok(Outcome::Revoked)
    ));
    assert!(first.is_closed() && second.is_closed() && !kept.is_closed());
    assert!(auth.subscribe(&first, b"{}", START).is_err());
    assert!(upgrade(&mut auth, &client.key, &ticket.ticket, START).is_err());
    assert!(client.call(&mut auth, routes::RENEW, &[], START).is_err());
    auth.revoke(&other.session.device_id).unwrap();
    assert!(kept.is_closed());
    drop(auth);
    let mut auth = open(&dir);
    assert!(client.call(&mut auth, routes::RENEW, &[], START).is_err());
    let Outcome::Devices(list) = manager.call(&mut auth, routes::DEVICES, &[], START).unwrap() else {
        panic!()
    };
    assert_eq!(list.devices.len(), 1);
    assert_eq!(list.devices[0].device_id, manager.session.device_id);
}

#[test]
fn only_a_fresh_ticket_and_its_key_can_open_a_socket_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::READ_ONLY);
    let ticket = client.ticket(&mut auth, START);
    let expired = client.ticket(&mut auth, START);
    assert!(upgrade(&mut auth, &client.key, &client.session.access_token, START).is_err());
    assert!(upgrade(&mut auth, &Key::new(), &ticket.ticket, START).is_err());
    assert!(
        send(
            &mut auth,
            &client.key,
            Some(&ticket.ticket),
            routes::RENEW,
            &[],
            START,
            "wrong"
        )
        .is_err()
    );
    let header = format!("DPoP {}", ticket.ticket.as_str());
    let jwt = client.key.sign(
        "GET",
        &format!("{ORIGIN}{}", routes::STREAM),
        Some(ticket.ticket.as_str()),
        START,
        "valid",
    );
    let mut req = request(routes::STREAM, &[], Some(&header), &jwt);
    let url = format!(
        "{}?access_token={}",
        routes::STREAM,
        client.session.access_token.as_str()
    );
    req.target = &url;
    assert!(matches!(auth.handle(req, START), Err(Error::BadRequest)));
    let socket = upgrade(&mut auth, &client.key, &ticket.ticket, START + 29).unwrap();
    assert!(auth.subscribe(&socket, br#"{"type":"send"}"#, START + 29).is_err());
    assert!(upgrade(&mut auth, &client.key, &ticket.ticket, START + 29).is_err());
    assert!(upgrade(&mut auth, &client.key, &expired.ticket, START + 30).is_err());
}

mod policy;

pub(crate) mod host;

mod real;

#[test]
fn agreed_features_survive_a_refused_offer_and_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::READ_ONLY);
    assert_eq!(client.connect(&mut auth, START).features, Features::default());
    let offer = br#"{"versions":["v1"],"scopes":["lever:read"],"features":["details"]}"#;
    client.call(&mut auth, routes::NEGOTIATE, offer, START).unwrap();
    let refused = br#"{"versions":["v2"],"scopes":["lever:read"],"features":[]}"#;
    let result = client.call(&mut auth, routes::NEGOTIATE, refused, START).unwrap();
    assert!(matches!(result, Outcome::Capabilities(Capabilities::Unsupported {})));
    drop(auth);
    let mut auth = open(&dir);
    assert_eq!(
        client.connect(&mut auth, START).features,
        [Feature::Details].into_iter().collect()
    );
}

#[test]
fn a_revoked_devices_uploads_go_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::PAIRING);
    let body = br#"{"type":"projects"}"#;
    let Outcome::Lever(_, caller) = client.call(&mut auth, routes::LEVER, body, START).unwrap() else {
        panic!()
    };
    assert_eq!(caller.device, client.session.device_id);
    let kind = crowbar_protocol::remote::lever::UploadKind::Document;
    auth.uploads
        .begin(&caller.device, kind, "a", 1, Instant::now())
        .unwrap();
    let staged = || fs::read_dir(dir.path().join("remote/uploads")).unwrap().count();
    auth.expire_uploads();
    assert_eq!(staged(), 1);
    auth.revoke(&caller.device).unwrap();
    auth.expire_uploads();
    assert_eq!(staged(), 0);
}
