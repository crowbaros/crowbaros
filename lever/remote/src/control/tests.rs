// SPDX-License-Identifier: MIT

use super::*;
use crate::tests::host::{client::Phone, person::Person};
use crowbar_protocol::remote::Scopes;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::unix::net::UnixListener,
};

#[derive(Default)]
struct Tailnet {
    config: RefCell<Value>,
    offline: Cell<bool>,
}

impl Tailnet {
    fn call(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        if self.offline.get() {
            return Err("Service stopped.".into());
        }
        let value = match args {
            ["status", "--json", "--peers=false"] => json!({
                "BackendState": "Running", "Self":{"DNSName":"example.org."}, "CertDomains":["example.org"]
            }),
            ["debug", "prefs"] => json!({"OperatorUser":"alex"}),
            ["serve", "status", "--json"] => self.config.borrow().clone(),
            ["serve", "--bg", port, proxy] => {
                let port = port.strip_prefix("--https=").unwrap();
                assert!(self.config.borrow().is_null());
                assert!(proxy.starts_with("http://127.0.0.1:"));
                self.config.replace(json!({
                    "TCP": {port: {"HTTPS": true}},
                    "Web": {format!("example.org:{port}"): {"Handlers": {"/":{"Proxy":proxy}}}}
                }));
                Value::Null
            }
            ["serve", port, "--set-path=/", "off"] => {
                assert!(self.config.borrow()["TCP"][port.strip_prefix("--https=").unwrap()]["HTTPS"] == true);
                self.config.replace(Value::Null);
                Value::Null
            }
            _ => panic!("unexpected Tailscale operation"),
        };
        Ok(serde_json::to_vec(&value).unwrap())
    }
}

fn open<'a>(root: &Path, run: &'a impl Fn(&[&str]) -> Result<Vec<u8>, String>) -> Control<'a> {
    let auth = Auth::load(&root.join("state"), None, "Desktop".into()).unwrap();
    let mut control = Control {
        tailscale: tailscale::Client { user: "alex", run },
        auth: Authority::start(auth).unwrap(),
        person: root.join("person"),
        local: 0,
        server: None,
    };
    if let Err(message) = control.restore() {
        assert!(message.starts_with(RETRY), "{message}");
    }
    control
}

#[test]
fn local_commands_pair_and_revoke_a_live_read_only_client() {
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let run = |args: &[&str]| net.call(args);
    let mut host = open(root.path(), &run);
    let listener = UnixListener::bind(&host.person).unwrap();
    let status = host.status().unwrap();
    assert!(!status.enabled);
    assert_eq!(status.origin, None);
    assert!(
        host.handle(Request::Pair {
            scopes: Scopes::PAIRING
        })
        .is_err()
    );
    host.handle(Request::Enable { port: Some(443) }).unwrap();
    let port = host.route().unwrap().unwrap().local.get();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let _person = Person::accept(&listener, "Initial");
    host.handle(Request::Name {
        name: "Writing desk".into(),
    })
    .unwrap();
    let before = now();
    let Reply::Paired(grant) = host
        .handle(Request::Pair {
            scopes: Scopes::READ_ONLY,
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(grant.machine.name, "Writing desk");
    assert_eq!(grant.machine.id, status.machine.id);
    assert_eq!(grant.origin, "https://example.org");
    assert_eq!(grant.scopes, Scopes::READ_ONLY);
    assert!((before + 300..=now() + 300).contains(&grant.expires_at));
    let phone = Phone::pair(address, grant);
    let mut live = phone.subscribe(None);
    assert_eq!(live.snapshot().1["threads"][0]["title"], "Initial");
    phone.refused(json!({"type":"stop","turn":"1","thread":"t"}), 403);
    let Reply::Devices(list) = host.handle(Request::Devices).unwrap() else {
        panic!()
    };
    assert_eq!(list.devices.len(), 1);
    assert_eq!(host.status().unwrap().sessions, 1);
    let id = list.devices[0].device_id.clone();
    host.handle(Request::Revoke { id }).unwrap();
    live.assert_closed();
    phone.refused(json!({"type":"threads","archived":false}), 401);
    assert_eq!(host.status().unwrap().sessions, 0);
    host.handle(Request::Disable).unwrap();
    assert!(net.config.borrow().is_null());
    assert!(TcpStream::connect(address).is_err());
}

#[test]
fn disabled_stays_off_when_teardown_fails_and_cleanup_can_be_retried_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let run = |args: &[&str]| net.call(args);
    let mut host = open(root.path(), &run);
    let id = host.status().unwrap().machine.id;
    host.handle(Request::Name { name: "Studio".into() }).unwrap();
    host.enable(None).unwrap();
    host.enable(None).unwrap();
    assert!(host.enable(Some(443)).unwrap_err().contains("Turn off remote access"));
    assert_eq!(
        host.status().unwrap().origin.as_deref(),
        Some("https://example.org:8443")
    );
    drop(host);
    let mut host = open(root.path(), &run);
    assert!(host.status().unwrap().enabled);
    host.handle(Request::Pair {
        scopes: Scopes::PAIRING,
    })
    .unwrap();
    net.offline.set(true);
    assert!(host.disable().is_err());
    assert!(!host.running());
    assert!(host.auth().unwrap().state.grants.is_empty());
    drop(host);
    let mut host = open(root.path(), &run);
    let status = host.status().unwrap();
    assert!(!status.enabled);
    assert_eq!(status.diagnostic.as_deref(), Some(RETRY));
    assert_eq!(status.origin.as_deref(), Some("https://example.org:8443"));
    assert_eq!(status.machine.id, id);
    assert_eq!(status.machine.name, "Studio");
    net.offline.set(false);
    assert!(host.enable(None).is_err());
    host.disable().unwrap();
    host.disable().unwrap();
    assert!(net.config.borrow().is_null());
    assert!(host.route().unwrap().is_none());
    assert!(host.status().unwrap().origin.is_none());
}

#[test]
fn a_busy_local_port_or_tailscale_error_cannot_switch_on_access() {
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let run = |args: &[&str]| net.call(args);
    let mut host = open(root.path(), &run);
    let busy = server::bind(0).unwrap();
    host.local = busy.local_addr().unwrap().port();
    assert!(host.enable(None).unwrap_err().contains("turn on remote access again"));
    drop(busy);
    net.offline.set(true);
    assert!(host.enable(None).is_err());
    assert!(!host.running());
    assert!(net.config.borrow().is_null());
    assert_eq!(host.status().unwrap().diagnostic.as_deref(), Some("Service stopped."));
}

#[test]
fn a_storage_failure_leaves_no_listener_or_proxy_on_either_transition() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let run = |args: &[&str]| net.call(args);
    let mut host = open(root.path(), &run);
    let mode = |bits| fs::set_permissions(root.path().join("state"), fs::Permissions::from_mode(bits)).unwrap();
    mode(0o755);
    assert!(host.enable(None).is_err());
    assert!(!host.running());
    assert!(net.config.borrow().is_null());
    mode(0o700);
    host.disable().unwrap();
    host.enable(None).unwrap();
    mode(0o755);
    assert!(host.disable().is_err());
    assert!(!host.running());
    assert!(net.config.borrow().is_null());
    assert!(host.route().unwrap().is_none());
    mode(0o700);
    assert!(host.status().unwrap().diagnostic.is_none());
    drop(host);
    assert!(!open(root.path(), &run).running());
}

#[test]
fn a_lost_serve_reply_cannot_orphan_the_route() {
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let run = |args: &[&str]| {
        let result = net.call(args)?;
        if args.starts_with(&["serve", "--bg"]) {
            return Err("No reply.".into());
        }
        Ok(result)
    };
    let mut host = open(root.path(), &run);
    assert!(host.enable(None).is_err());
    assert!(!host.running());
    assert!(net.config.borrow().is_null());
}

#[test]
fn a_restart_after_the_proxy_is_installed_can_finish_teardown() {
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let run = |args: &[&str]| {
        let result = net.call(args)?;
        if args.starts_with(&["serve", "--bg"]) {
            panic!("interrupted after installation");
        }
        Ok(result)
    };
    let mut host = open(root.path(), &run);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host.enable(None)));
    assert!(stopped.is_err());
    drop(host);
    assert!(!net.config.borrow().is_null());
    let host = open(root.path(), &run);
    assert!(!host.running());
    assert!(host.route().unwrap().is_none());
    assert!(net.config.borrow().is_null());
}

#[test]
fn a_failed_revocation_is_retried_while_access_is_off() {
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let run = |args: &[&str]| net.call(args);
    let mut host = open(root.path(), &run);
    host.enable(Some(443)).unwrap();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, host.route().unwrap().unwrap().local.get()));
    let grant = host.auth().unwrap().pair(Scopes::READ_ONLY, now()).unwrap();
    let _phone = Phone::pair(address, grant);
    host.disable().unwrap();
    let id = host.auth().unwrap().devices(now()).unwrap().devices[0]
        .device_id
        .clone();
    let mode = |bits| fs::set_permissions(root.path().join("state"), fs::Permissions::from_mode(bits)).unwrap();
    mode(0o755);
    assert!(host.handle(Request::Revoke { id }).is_err());
    mode(0o700);
    let deadline = Instant::now() + Duration::from_secs(4);
    while host.auth().unwrap().pending_save && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(host);
    let host = open(root.path(), &run);
    assert!(host.auth().unwrap().state.sessions.is_empty());
}

#[test]
fn a_temporarily_empty_serve_config_does_not_cancel_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let starting = Cell::new(false);
    let run = |args: &[&str]| match args {
        ["serve", "status", "--json"] if starting.get() => Ok(b"null".to_vec()),
        ["status", ..] if starting.get() => Ok(br#"{"BackendState":"NoState"}"#.to_vec()),
        _ => net.call(args),
    };
    let mut host = open(root.path(), &run);
    host.enable(None).unwrap();
    starting.set(true);
    let message = host.disable().unwrap_err();
    assert!(message.contains("starting"));
    assert!(!host.running());
    assert!(host.route().unwrap().is_some());
    starting.set(false);
    host.disable().unwrap();
    assert!(net.config.borrow().is_null());
}

#[test]
fn losing_storage_after_installation_rolls_back_once_before_contacting_lever() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let net = Tailnet::default();
    let run = |args: &[&str]| {
        let result = net.call(args)?;
        if args.starts_with(&["serve", "--bg"]) {
            fs::set_permissions(root.path().join("state"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        Ok(result)
    };
    let mut host = open(root.path(), &run);
    let person = UnixListener::bind(&host.person).unwrap();
    person.set_nonblocking(true).unwrap();
    let error = host.enable(None).unwrap_err();
    assert_eq!(person.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(error, SAVE);
    assert!(host.route().unwrap().is_none());
    assert!(net.config.borrow().is_null());
}

#[test]
fn changing_backend_readiness_cannot_hide_a_saved_route_during_teardown() {
    for starts_online in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let net = Tailnet::default();
        let transition = Cell::new(None);
        let run = |args: &[&str]| {
            if let Some(online) = transition.get() {
                transition.set(Some(!starts_online));
                if !online {
                    return match args {
                        ["serve", "status", "--json"] => Ok(b"null".to_vec()),
                        ["status", ..] => Ok(br#"{"BackendState":"NoState"}"#.to_vec()),
                        _ => panic!("unexpected mutation"),
                    };
                }
            }
            net.call(args)
        };
        let mut host = open(root.path(), &run);
        host.enable(None).unwrap();
        transition.set(Some(starts_online));
        assert!(host.disable().is_err());
        assert!(!host.running());
        assert!(host.route().unwrap().is_some());
        transition.set(None);
        host.disable().unwrap();
        assert!(net.config.borrow().is_null());
    }
}
