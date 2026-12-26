use super::super::acts::{ResolvedAct, SnapshotAct};
use super::super::fulcrum::AskOutcome;
use super::super::system_files::tests::{FIRST, Machine};
use super::{FakeBackend, PERSON_UID, exchange_stream, person_cred, thread_cred};
use crowbar_ipc::root_helper::{
    AppPackages, PowerAct, RESTORE_WAITS, RootAct, RootErrorCode, RootReply, RootRequest, ServiceAct, UpdateRequest,
};
use proptest::prelude::*;
use std::sync::LazyLock;
use std::sync::atomic::Ordering;

const THREAD: &str = "0::/crowbar-lever/threads/t-0123456789ab\n";
const PERSON: &str = "0::/user.slice/user-1003.slice\n";

fn waiting(cgroup: &str) -> FakeBackend {
    let mut backend = FakeBackend::new(cgroup);
    backend.ask_outcome = AskOutcome::Approved;
    backend.restore_waits = true.into();
    backend
}

fn asked(backend: &FakeBackend, request: RootRequest) -> RootReply {
    let cred = if backend.cgroup_proc_text == THREAD {
        thread_cred()
    } else {
        person_cred()
    };
    exchange_stream(cred, PERSON_UID, backend, request).unwrap().1
}

fn one(act: RootAct) -> RootRequest {
    RootRequest::Act { act, thread_id: None }
}

fn refusal(message: &str) -> RootReply {
    RootReply::Error {
        code: RootErrorCode::Conflict,
        message: message.into(),
    }
}

const WITHOUT_FILES: usize = 5;

static CHANGES: LazyLock<Vec<RootAct>> = LazyLock::new(|| {
    vec![
        RootAct::software_install(&["tor".into()], None),
        RootAct::software_install(&["tor".into()], Some(true)),
        RootAct::software_remove(&["nano".into()]),
        RootAct::software_update(),
        RootAct::service(ServiceAct::Enable, "tor"),
        RootAct::system_files_install(&Machine::new().list("1", FIRST)),
        RootAct::system_files_remove("example"),
    ]
});

static GOES_ON: LazyLock<Vec<RootAct>> = LazyLock::new(|| {
    vec![
        RootAct::power(PowerAct::Restart),
        RootAct::power(PowerAct::Off),
        RootAct::service(ServiceAct::Stop, "sshd"),
        RootAct::service(ServiceAct::Disable, "sshd"),
        RootAct::time_zone_set("UTC"),
        RootAct::Command {
            argv: vec!["/usr/bin/true".into()],
            cwd: "/".into(),
        },
    ]
});

fn everything(snapshot: bool, system: bool) -> RootAct {
    RootAct::software_update_everything(&UpdateRequest {
        snapshot,
        system,
        apps: vec![AppPackages {
            name: "spotify".into(),
            packages: vec!["nss".into()],
        }],
        clean_up: None,
    })
}

#[test]
fn no_caller_changes_software_while_a_restore_waits_and_nobody_is_asked() {
    let updates = [(true, true), (false, true), (false, false)].map(|(snapshot, system)| everything(snapshot, system));
    for (cgroup, logged_in, yolo_on) in [
        (THREAD, false, false),
        (PERSON, false, false),
        (PERSON, true, false),
        (PERSON, true, true),
    ] {
        for act in CHANGES.iter().chain(&updates) {
            let mut backend = waiting(cgroup);
            (backend.logged_in, backend.yolo_on) = (logged_in, yolo_on);
            assert_eq!(asked(&backend, one(act.clone())), refusal(RESTORE_WAITS), "{act:?}");
            assert!(
                backend.asked_as().is_empty() && backend.executed().is_empty(),
                "{act:?}"
            );
            assert_eq!(backend.events()[0].outcome, "error:conflict");
        }
    }
}

proptest! {
    #[test]
    fn a_list_waits_for_the_restart_if_and_only_if_an_act_of_it_changes_software(
        (acts, comes_at_the_ask) in any::<bool>().prop_flat_map(|comes_at_the_ask| {
            let changes = if comes_at_the_ask { &CHANGES[..WITHOUT_FILES] } else { &CHANGES[..] };
            let acts = prop::collection::vec(prop_oneof![
                1 => prop::sample::select(changes.to_vec()).prop_map(|act| (act, true)),
                4 => prop::sample::select(GOES_ON.clone()).prop_map(|act| (act, false)),
            ], 1..6);
            (acts, Just(comes_at_the_ask))
        }),
    ) {
        let mut backend = waiting(PERSON);
        backend.restore_waits = (!comes_at_the_ask).into();
        backend.restore_comes_at_the_ask = comes_at_the_ask;
        let waits = acts.iter().any(|(_, waits)| *waits);
        let count = acts.len();
        let acts = acts.into_iter().map(|(act, _)| act).collect();
        let reply = asked(&backend, RootRequest::Batch { acts, thread_id: None });
        if waits {
            prop_assert_eq!(reply, refusal(RESTORE_WAITS));
            let asks = usize::from(comes_at_the_ask);
            prop_assert_eq!((backend.asked_as().len(), backend.executed().len()), (asks, 0));
        } else {
            prop_assert!(matches!(reply, RootReply::Ok { .. }), "{:?}", reply);
            prop_assert_eq!(backend.executed().len(), count);
        }
    }
}

#[test]
fn what_is_there_can_be_read_while_a_restore_waits() {
    let mut backend = waiting(THREAD);
    let machine = Machine::new();
    backend.system_files = super::super::system_files::SystemFiles::under(machine.dir.path());
    for act in [RootAct::snapshots_list(), RootAct::system_files_installed("example")] {
        let reply = asked(&backend, one(act));
        assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    }
}

#[test]
fn a_restore_that_comes_while_the_question_waits_keeps_the_yes_from_changing_software() {
    for act in &CHANGES[..WITHOUT_FILES] {
        let mut backend = waiting(PERSON);
        backend.restore_waits = false.into();
        backend.restore_comes_at_the_ask = true;
        assert_eq!(asked(&backend, one(act.clone())), refusal(RESTORE_WAITS), "{act:?}");
        assert_eq!((backend.asked_as().len(), backend.executed().len()), (1, 0), "{act:?}");
    }
}

#[test]
fn a_list_that_goes_back_to_a_snapshot_installs_nothing_after_it() {
    let backend = waiting(PERSON);
    backend.restore_waits.store(false, Ordering::Relaxed);
    let acts = vec![
        RootAct::snapshots_restore("before-work"),
        RootAct::software_install(&["tor".into()], Some(false)),
    ];
    let reply = asked(&backend, RootRequest::Batch { acts, thread_id: None });
    let said = format!("Batch failed at act 2 of 2: {RESTORE_WAITS}");
    assert_eq!(reply, refusal(&said));
    let label = "before-work".to_string();
    assert_eq!(
        backend.executed(),
        [ResolvedAct::Snapshots(SnapshotAct::Restore { label })]
    );
}
