// SPDX-License-Identifier: MIT

use super::*;

fn requests() -> Vec<(Scope, Value)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/crowbar-protocol/fixtures/remote/v1");
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|kind| kind == "json") {
            let examples: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            for (scope, requests) in examples["requests"].as_object().into_iter().flatten() {
                let scope = scope.parse::<Scope>().unwrap();
                found.extend(
                    requests
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|request| (scope, request.clone())),
                );
            }
        }
    }
    assert!(found.len() > 20);
    found
}

#[test]
fn every_scope_combination_checks_each_v1_route_and_lever_operation_independently() {
    let fixtures = requests();
    let negotiate = serde_json::to_vec(&Negotiate {
        versions: vec!["v1".into()],
        scopes: scopes(63),
        features: None,
    })
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    for mask in 1..16 {
        let granted = scopes(mask);
        let client = Client::pair(&mut auth, granted);
        let call = |auth: &mut Auth, route, body: &[u8]| client.call(auth, route, body, START);
        assert!(matches!(call(&mut auth, routes::RENEW, &[]), Ok(Outcome::Session(_))));
        let Outcome::Capabilities(Capabilities::V1 { scopes, .. }) =
            call(&mut auth, routes::NEGOTIATE, &negotiate).unwrap()
        else {
            panic!()
        };
        assert_eq!(scopes, granted);
        for (route, body, scope) in [
            (routes::DEVICES, &[][..], Scope::RemoteManage),
            (routes::REVOKE, br#"{"device_id":"absent"}"#, Scope::RemoteManage),
            (routes::TICKET, &[], Scope::LeverRead),
        ] {
            let result = call(&mut auth, route, body);
            if granted.contains(scope) {
                result.unwrap();
            } else {
                assert!(matches!(result, Err(Error::Forbidden)));
            }
        }
        if granted.contains(Scope::LeverRead) {
            let socket = client.connect(&mut auth, START);
            assert!(auth.subscribe(&socket, b"{}", START).is_ok());
            assert!(
                auth.subscribe(
                    &socket,
                    br#"{"after":{"epoch":"1123456789abcdef0123456789abcdef","sequence":"4"}}"#,
                    START
                )
                .is_ok()
            );
        }
        for (scope, op) in &fixtures {
            let body = serde_json::to_vec(op).unwrap();
            let result = call(&mut auth, routes::LEVER, &body);
            if granted.contains(*scope) {
                let Outcome::Lever(authorized, _) = result.unwrap() else {
                    panic!()
                };
                assert_eq!(*authorized, decode(&body).unwrap());
            } else {
                assert!(matches!(result, Err(Error::Forbidden)));
            }
        }
    }
}

#[test]
fn transport_downgrades_missing_proofs_and_unrecognized_requests_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    for invalid in [
        "http://example.org",
        "https://name@example.org",
        "https://example.org/other",
        "https://example.org?x",
    ] {
        assert!(Auth::open(dir.path(), invalid, "Desktop".into()).is_err());
    }
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::PAIRING);
    let token = client.session.access_token.as_str();
    let header = format!("DPoP {token}");
    let jwt = client.key.sign(
        "POST",
        &format!("{ORIGIN}{}", routes::RENEW),
        Some(token),
        START,
        "valid",
    );
    let valid = || request(routes::RENEW, &[], Some(&header), &jwt);
    for invalid in [
        Request {
            peer: Ipv4Addr::UNSPECIFIED.into(),
            ..valid()
        },
        Request {
            scheme: "http",
            ..valid()
        },
        Request {
            authority: "other.example.org",
            ..valid()
        },
        Request {
            authorization: None,
            ..valid()
        },
        Request {
            authorization: Some(&format!("Bearer {token}")),
            ..valid()
        },
        Request { dpop: "", ..valid() },
        Request {
            method: "GET",
            ..valid()
        },
        Request {
            target: routes::RESERVED_SYSTEM_PREFIX,
            ..valid()
        },
        Request {
            target: routes::TICKET,
            ..valid()
        },
    ] {
        assert!(auth.handle(invalid, START).is_err());
    }
    auth.handle(valid(), START).unwrap();
    assert!(matches!(auth.handle(valid(), START), Err(Error::Unauthorized)));
    assert!(
        client
            .call(&mut auth, routes::LEVER, br#"{"type":"approve_root"}"#, START)
            .is_err()
    );
    assert!(auth.pair(scopes(17), START).is_err());
    assert!(auth.pair(scopes(0), START).is_err());
}

#[test]
fn a_failed_exchange_cannot_consume_a_grant_or_publish_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let key = Key::new();
    let grant = auth.pair(Scopes::PAIRING, START).unwrap();
    let mut exchange_body = ExchangeRequest {
        grant: grant.grant.clone(),
        device_name: "Phone".into(),
        scopes: Scopes::PAIRING,
    };
    let body = serde_json::to_vec(&exchange_body).unwrap();
    assert!(matches!(
        auth.handle(request(routes::EXCHANGE, &body, None, ""), START),
        Err(Error::Unauthorized)
    ));
    exchange_body.device_name = grant.grant.as_str().to_owned();
    let body = serde_json::to_vec(&exchange_body).unwrap();
    assert!(matches!(
        send(&mut auth, &key, None, routes::EXCHANGE, &body, START, "invalid"),
        Err(Error::BadRequest)
    ));
    let path = dir.path().join("remote");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        exchange(&mut auth, &key, &grant, Scopes::PAIRING, START),
        Err(Error::Storage)
    );
    assert!(auth.devices(START).unwrap().devices.is_empty());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    exchange(&mut auth, &key, &grant, Scopes::PAIRING, START).unwrap();
}

#[test]
fn storage_device_lists_and_diagnostics_exclude_credentials_proofs_and_private_answers() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let key = Key::new();
    let grant = auth.pair(Scopes::PAIRING, START).unwrap();
    let saved = || fs::read_to_string(dir.path().join("remote/auth.json")).unwrap();
    assert!(!saved().contains(grant.grant.as_str()));
    assert!(saved().contains(&digest(grant.grant.as_str().as_bytes())));
    let session = exchange(&mut auth, &key, &grant, Scopes::PAIRING, START).unwrap();
    let client = Client { key, session };
    let ticket = client.ticket(&mut auth, START);
    let answer = "sensitive-answer";
    let body = json!({"type":"answer_secret","thread":"t1","prompt":"p1","answer":{"type":"provide","values":{"code":answer}}});
    let jti = "sensitive-proof-id";
    let Outcome::Lever(authorized, _) = send(
        &mut auth,
        &client.key,
        Some(&client.session.access_token),
        routes::LEVER,
        &serde_json::to_vec(&body).unwrap(),
        START,
        jti,
    )
    .unwrap() else {
        panic!()
    };
    let devices = serde_json::to_string(&auth.devices(START).unwrap()).unwrap();
    let diagnostics = format!("{grant:?} {:?} {ticket:?} {authorized:?}", client.session);
    let state = saved();
    let token = client.session.access_token.as_str();
    assert!(state.contains(&digest(token.as_bytes())));
    assert!(!devices.contains(&client.session.cnf.jkt));
    assert!(!devices.contains(&digest(token.as_bytes())));
    for raw in [grant.grant.as_str(), token, ticket.ticket.as_str(), answer, jti] {
        assert!(!state.contains(raw) && !devices.contains(raw) && !diagnostics.contains(raw));
    }
}

#[test]
fn rolling_back_wall_time_cannot_revive_a_proof_after_pruning() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::READ_ONLY);
    let token = client.session.access_token.as_str();
    let header = format!("DPoP {token}");
    let jwt = client.key.sign(
        "POST",
        &format!("{ORIGIN}{}", routes::RENEW),
        Some(token),
        START,
        "first",
    );
    let signed = || request(routes::RENEW, &[], Some(&header), &jwt);
    auth.handle(signed(), START).unwrap();
    client.call(&mut auth, routes::RENEW, &[], START + 61).unwrap();
    drop(auth);
    let mut auth = open(&dir);
    assert!(matches!(auth.handle(signed(), START + 60), Err(Error::Unauthorized)));
}

#[test]
fn a_timer_tick_on_an_empty_store_cannot_disable_pairing_after_a_clock_correction() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    auth.expire(START + 600).unwrap();
    let grant = auth.pair(Scopes::READ_ONLY, START).unwrap();
    drop(auth);
    let mut auth = open(&dir);
    exchange(&mut auth, &Key::new(), &grant, Scopes::READ_ONLY, START).unwrap();
}

#[test]
fn the_origin_authority_and_proof_agree_on_default_and_nondefault_ports() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::READ_ONLY);
    let token = client.session.access_token.as_str();
    let header = format!("DPoP {token}");
    let renew = |auth: &mut Auth, authority: &str, origin: &str| {
        let jwt = client.key.sign(
            "POST",
            &format!("{origin}{}", routes::RENEW),
            Some(token),
            START,
            &random().unwrap(),
        );
        let mut req = request(routes::RENEW, &[], Some(&header), &jwt);
        req.authority = authority;
        auth.handle(req, START)
    };
    for authority in [
        "example.org:8443",
        "example.org:443/",
        "example.org:443?",
        "name@example.org",
        "example.org:443:443",
    ] {
        assert!(renew(&mut auth, authority, ORIGIN).is_err());
    }
    renew(&mut auth, "EXAMPLE.ORG:443", "https://example.org:443").unwrap();
    drop(auth);
    let mut auth = Auth::open(&dir.path().join("remote"), "https://example.org:443", "Desktop".into()).unwrap();
    assert_eq!(auth.pair(Scopes::READ_ONLY, START).unwrap().origin, ORIGIN);
    drop(auth);
    let custom = "https://example.org:8443";
    let mut auth = Auth::open(&dir.path().join("remote"), custom, "Desktop".into()).unwrap();
    assert!(renew(&mut auth, "example.org", custom).is_err());
    assert!(renew(&mut auth, "example.org:443", custom).is_err());
    assert!(renew(&mut auth, "example.org:8443", ORIGIN).is_err());
    renew(&mut auth, "example.org:8443", custom).unwrap();
}

#[test]
fn a_timer_tick_ahead_of_the_clock_does_not_lock_out_the_device() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::PAIRING);
    client.call(&mut auth, routes::RENEW, &[], START + 1).unwrap();
    auth.expire(START + 9 * 3600).unwrap();
    client.call(&mut auth, routes::RENEW, &[], START + 10).unwrap();
    let grant = auth.pair(Scopes::PAIRING, START + 20).unwrap();
    exchange(&mut auth, &Key::new(), &grant, Scopes::PAIRING, START + 20).unwrap();
    drop(auth);
    let mut auth = open(&dir);
    client.call(&mut auth, routes::RENEW, &[], START + 30).unwrap();
}

#[test]
fn a_clock_correction_back_before_issue_invalidates_a_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::READ_ONLY);
    let ahead = START + 9 * 3600;
    let ticket = client.ticket(&mut auth, ahead);
    auth.expire(START + 10).unwrap();
    assert!(upgrade(&mut auth, &client.key, &ticket.ticket, ahead).is_err());
}

#[test]
fn a_clock_correction_back_before_issue_permanently_invalidates_the_grant() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let ahead = START + 9 * 3600;
    let grant = auth.pair(Scopes::READ_ONLY, ahead).unwrap();
    auth.expire(START + 10).unwrap();
    drop(auth);
    let mut auth = open(&dir);
    assert_eq!(
        exchange(&mut auth, &Key::new(), &grant, Scopes::READ_ONLY, ahead + 290),
        Err(Error::Unauthorized)
    );
}

#[test]
fn local_revocation_reports_whether_the_device_was_found() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::PAIRING);
    assert!(!auth.revoke("absent").unwrap());
    assert_eq!(auth.devices(START).unwrap().devices.len(), 1);
    assert!(auth.revoke(&client.session.device_id).unwrap());
}

#[test]
fn revocation_cuts_off_current_access_even_when_the_store_cannot_save() {
    for remote in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut auth = open(&dir);
        let client = Client::pair(&mut auth, Scopes::READ_ONLY);
        let manager = Client::pair(&mut auth, scopes(8));
        let live = client.connect(&mut auth, START);
        let ticket = client.ticket(&mut auth, START);
        let path = dir.path().join("remote");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o500)).unwrap();
        let id = &client.session.device_id;
        let result = if remote {
            let body = serde_json::to_vec(&RevokeRequest { device_id: id.clone() }).unwrap();
            manager.call(&mut auth, routes::REVOKE, &body, START).map(|_| ())
        } else {
            auth.revoke(id).map(|_| ())
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result, Err(Error::Storage));
        assert!(live.is_closed());
        assert!(client.call(&mut auth, routes::RENEW, &[], START).is_err());
        assert!(upgrade(&mut auth, &client.key, &ticket.ticket, START).is_err());
        auth.expire(START).unwrap();
        drop(auth);
        assert!(client.call(&mut open(&dir), routes::RENEW, &[], START).is_err());
    }
}

#[test]
fn authenticated_body_errors_consume_the_proof_but_never_renew_or_consume_a_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::READ_ONLY);
    let ticket = client.ticket(&mut auth, START);
    for (route, token, valid) in [
        (
            routes::LEVER,
            &client.session.access_token,
            &br#"{"type":"projects"}"#[..],
        ),
        (routes::RENEW, &client.session.access_token, &[]),
        (routes::STREAM, &ticket.ticket, &[]),
    ] {
        let header = format!("DPoP {}", token.as_str());
        let mut req = request(route, br#"{"type":"approve_root"}"#, Some(&header), "");
        let jwt = client.key.sign(
            req.method,
            &format!("{ORIGIN}{route}"),
            Some(token.as_str()),
            START + 1,
            route,
        );
        req.dpop = &jwt;
        assert!(matches!(auth.handle(req, START + 1), Err(Error::BadRequest)));
        assert!(matches!(
            auth.handle(request(route, valid, Some(&header), &jwt), START + 1),
            Err(Error::Unauthorized)
        ));
    }
    assert_eq!(auth.devices(START + 1).unwrap().devices[0].last_used_at, START);
    upgrade(&mut auth, &client.key, &ticket.ticket, START + 1).unwrap();
}

#[test]
fn missing_bearer_and_revoked_credentials_fail_before_body_validation() {
    let dir = tempfile::tempdir().unwrap();
    let mut auth = open(&dir);
    let client = Client::pair(&mut auth, Scopes::PAIRING);
    auth.revoke(&client.session.device_id).unwrap();
    for target in [
        routes::LEVER,
        routes::NEGOTIATE,
        routes::REVOKE,
        routes::RENEW,
        routes::TICKET,
        routes::DEVICES,
        routes::STREAM,
    ] {
        for header in [None, Some("Bearer token")] {
            assert!(matches!(
                auth.handle(request(target, b"{", header, ""), START),
                Err(Error::Unauthorized)
            ));
        }
        assert!(matches!(
            client.call(&mut auth, target, b"{", START),
            Err(Error::Unauthorized)
        ));
    }
}
