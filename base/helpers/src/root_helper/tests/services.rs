use super::super::acts::{ResolvedAct, ServiceAct, SoftwareAct};
use super::super::fulcrum::AskOutcome;
use super::super::services::Services;
use super::{FakeBackend, PERSON_UID, exchange_pair, exchange_stream, person_cred};
use crowbar_ipc::root_helper::{RootAct, RootErrorCode, RootReply, RootRequest};
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tempfile::TempDir;

struct Machine {
    _dir: TempDir,
    services: Services,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let services = Services {
            on: dir.path().join("service"),
            source: dir.path().join("sv"),
            owner: fs::metadata(dir.path()).unwrap().uid(),
            within: Duration::from_millis(200),
        };
        for folder in [&services.on, &services.source] {
            fs::create_dir(folder).unwrap();
        }
        Self { _dir: dir, services }
    }

    fn installs(&self, name: &str) -> PathBuf {
        let source = self.services.source.join(name);
        fs::create_dir_all(source.join("supervise")).unwrap();
        fs::write(source.join("run"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(source.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
        source
    }

    fn link(&self, name: &str) -> PathBuf {
        self.services.on.join(name)
    }

    fn target(&self, name: &str) -> Option<PathBuf> {
        fs::read_link(self.link(name)).ok()
    }
}

fn is_supervised(source: &Path) -> fs::File {
    let ok = source.join("supervise/ok");
    assert!(Command::new("mkfifo").arg(&ok).status().unwrap().success());
    fs::OpenOptions::new().read(true).write(true).open(ok).unwrap()
}

fn never() -> Result<Value, (RootErrorCode, String)> {
    panic!("sv does not run")
}

#[test]
fn a_service_is_linked_and_then_started_once_its_supervisor_is_there() {
    let machine = Machine::new();
    let source = machine.installs("tor");
    let _supervisor = is_supervised(&source);
    for _ in 0..2 {
        let started = Cell::new(false);
        let on = machine.services.turn_on("tor", || {
            assert_eq!(machine.target("tor"), Some(source.clone()), "it is linked first");
            started.set(true);
            Ok(json!(1))
        });
        assert_eq!(on, Ok(json!(1)));
        assert!(started.get());
    }
}

#[test]
fn a_service_that_does_not_come_up_stays_on_and_the_answer_says_that_it_starts_with_the_machine() {
    let machine = Machine::new();
    let source = machine.installs("tor");
    let (_, why) = machine.services.turn_on("tor", never).unwrap_err();
    assert!(
        why.contains("starts with the machine") && why.contains("did not take it up"),
        "{why}"
    );
    drop(is_supervised(&source));
    let (_, why) = machine.services.turn_on("tor", never).unwrap_err();
    assert!(
        why.contains("did not take it up"),
        "one left by an earlier supervisor: {why}"
    );
    fs::remove_file(source.join("supervise/ok")).unwrap();
    let _supervisor = is_supervised(&source);
    let failed = || Err((RootErrorCode::IoError, "timeout: down: tor".into()));
    let (_, why) = machine.services.turn_on("tor", failed).unwrap_err();
    assert!(
        why.contains("starts with the machine") && why.contains("timeout: down: tor"),
        "{why}"
    );
    assert_eq!(machine.target("tor"), Some(source));
}

#[test]
fn what_is_no_service_of_roots_or_is_in_the_way_is_refused_and_left_as_it_is() {
    let machine = Machine::new();
    let refused = |name: &str, says: &str| {
        let why = machine.services.check(ServiceAct::Enable, name).unwrap_err();
        assert!(why.contains(says), "{name}: {why}");
        assert_eq!(machine.services.turn_on(name, never).unwrap_err().1, why);
    };
    refused("absent", "No service named 'absent' is in /etc/sv");
    let plain = machine.installs("plain");
    fs::set_permissions(plain.join("run"), fs::Permissions::from_mode(0o644)).unwrap();
    refused("plain", "No service named 'plain'");
    symlink(machine.installs("real"), machine.services.source.join("linked")).unwrap();
    refused("linked", "No service named 'linked'");
    let down = machine.installs("down");
    fs::write(down.join("down"), "").unwrap();
    refused("down", "Remove that file first");

    let taken = machine.installs("taken");
    symlink(&plain, machine.link("taken")).unwrap();
    refused("taken", "is there already");
    assert_eq!(machine.target("taken"), Some(plain));
    fs::create_dir(machine.link("real")).unwrap();
    refused("real", "is there already");
    assert!(taken.join("run").exists());

    let anothers = Services {
        owner: machine.services.owner + 1,
        on: machine.services.on.clone(),
        source: machine.services.source.clone(),
        ..machine.services
    };
    machine.installs("tor");
    assert!(anothers.check(ServiceAct::Enable, "tor").is_err());
}

#[test]
fn a_service_is_turned_off_once_it_stopped_and_one_that_does_not_stop_stays_on() {
    let machine = Machine::new();
    let source = machine.installs("tor");
    let not_on = machine.services.check(ServiceAct::Disable, "tor").unwrap_err();
    assert!(not_on.contains("No service named 'tor' is turned on"), "{not_on}");
    assert!(machine.services.turn_off("tor", never, never).is_err());

    symlink(&source, machine.link("tor")).unwrap();
    let supervisor = is_supervised(&source);
    let failed = || Err((RootErrorCode::IoError, "timeout: run: tor".into()));
    let (_, why) = machine.services.turn_off("tor", failed, never).unwrap_err();
    assert_eq!(why, "timeout: run: tor");
    assert!(machine.target("tor").is_some());

    let stopped = machine.services.turn_off(
        "tor",
        || {
            assert!(machine.target("tor").is_some(), "sv reaches it through its link");
            Ok(json!(1))
        },
        never,
    );
    assert_eq!(stopped, Ok(json!(1)));
    assert_eq!(machine.target("tor"), None);
    assert!(source.join("run").exists());

    drop(supervisor);
    symlink(&source, machine.link("tor")).unwrap();
    fs::remove_file(source.join("run")).unwrap();
    assert_eq!(machine.services.turn_off("tor", never, || Ok(json!(2))), Ok(json!(2)));
    assert_eq!(machine.target("tor"), None, "nothing ran it, or its package is gone");
}

#[test]
fn turning_a_service_off_waits_until_its_supervisor_is_gone_so_that_the_next_is_not_taken_for_it() {
    let machine = Machine::new();
    let source = machine.installs("tor");
    symlink(&source, machine.link("tor")).unwrap();
    let supervisor = is_supervised(&source);
    let services = Services {
        within: Duration::from_secs(20),
        on: machine.services.on.clone(),
        source: machine.services.source.clone(),
        ..machine.services
    };
    let link = machine.link("tor");
    let let_go = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while link.is_symlink() {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(100));
            let_go.store(true, Ordering::SeqCst);
            drop(supervisor);
        });
        services.turn_off("tor", || Ok(json!(1)), never).unwrap();
        assert!(let_go.load(Ordering::SeqCst));
    });
}

#[test]
fn a_service_may_be_turned_on_that_an_earlier_act_of_the_list_installs_and_no_other_way_unless_it_is_there() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let install = RootAct::software_install(&["tailscale".into()], Some(false));
    let on = RootAct::service(ServiceAct::Enable, "tailscaled");
    let list = |acts: Vec<RootAct>| RootRequest::Batch { acts, thread_id: None };
    for acts in [vec![on.clone()], vec![on.clone(), install.clone()]] {
        let reply = exchange_pair(person_cred(), PERSON_UID, &backend, list(acts)).unwrap();
        assert!(
            matches!(&reply, RootReply::Error { code: RootErrorCode::InvalidInput, message } if message.contains("tailscaled")),
            "{reply:?}"
        );
    }
    assert!(backend.asked_as().is_empty());
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, list(vec![install, on])).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert_eq!(backend.asked_as().len(), 1, "one yes for both");
    assert_eq!(
        backend.executed(),
        [
            ResolvedAct::Software(SoftwareAct::install(vec!["tailscale".into()], false)),
            ResolvedAct::Service {
                verb: ServiceAct::Enable,
                name: "tailscaled".into()
            },
        ]
    );
}
