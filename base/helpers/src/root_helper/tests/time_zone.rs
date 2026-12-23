use super::super::acts::ResolvedAct;
use super::super::exec::set_time_zone;
use super::super::fulcrum::AskOutcome;
use super::{FakeBackend, PERSON_UID, exchange_pair, exchange_stream, install_request, person_cred};
use crowbar_ipc::root_helper::{
    ActRow, ActWords, AskAct, CallerIdentity, RootAct, RootErrorCode, RootReply, RootRequest, TimeZoneChange,
};
use crowbar_ipc::time_zone::linked_zone;
use serde_json::json;
use std::os::unix::fs::symlink;

const PERSON: &str = "0::/user.slice/user-1003.slice\n";
const NOT_THE_PERSONS: [&str; 6] = [
    "0::/crowbar-lever/threads/t-0123456789ab\n",
    "0::/crowbar-lever/threads/t-0123456789ab/nested\n",
    "0::/crowbar-lever/lever\n",
    "0::/crowbar-lever/made-by-a-thread\n",
    "0::/crowbar-bus\n",
    "0::/crowbar-bus (deleted)\n",
];

fn set(zone: &str) -> RootRequest {
    RootRequest::Act {
        act: RootAct::time_zone_set(zone),
        thread_id: None,
    }
}

fn paris() -> ResolvedAct {
    ResolvedAct::TimeZone("Europe/Paris".into())
}

#[test]
fn the_persons_program_on_the_desktop_changes_the_zone_with_no_ask_and_no_password() {
    let backend = FakeBackend::new(PERSON);
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, set("Europe/Paris")).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert!(backend.asked_as().is_empty());
    assert_eq!(backend.executed(), [paris()]);
    assert!(
        backend.events().iter().any(|e| e.op == "act:time-zone.set"
            && e.outcome == "ok:no-ask"
            && e.caller == Some(CallerIdentity::Person))
    );
}

#[test]
fn any_caller_inside_levers_control_groups_or_the_buses_waits_for_fulcrums_ask() {
    for cgroup in NOT_THE_PERSONS {
        for (outcome, ran) in [(AskOutcome::Refused, vec![]), (AskOutcome::Approved, vec![paris()])] {
            let mut backend = FakeBackend::new(cgroup);
            backend.ask_outcome = outcome;
            let _ = exchange_stream(person_cred(), PERSON_UID, &backend, set("Europe/Paris")).unwrap();
            assert_eq!(
                backend.asked_acts.lock().unwrap().as_slice(),
                [AskAct::One(ActWords {
                    title: "Change the time zone".into(),
                    sentence: Some("Every clock on this machine shows the time in this zone.".into()),
                    rows: vec![ActRow::machine("Time zone", "Europe/Paris")],
                })],
                "{cgroup}"
            );
            assert_eq!(backend.executed(), ran, "{cgroup}");
        }
    }
}

#[test]
fn with_no_control_groups_to_tell_a_thread_by_the_person_is_asked() {
    let mut backend = FakeBackend::new(PERSON);
    backend.threads_dir_exists = false;
    let _ = exchange_stream(person_cred(), PERSON_UID, &backend, set("Europe/Paris")).unwrap();
    assert_eq!(backend.asked_as(), [CallerIdentity::Person]);
    assert!(backend.executed().is_empty());
}

#[test]
fn a_call_lever_makes_for_a_thread_waits_for_the_threads_ask() {
    let mut backend = FakeBackend::new("0::/crowbar-lever/lever\n");
    backend.ask_outcome = AskOutcome::Refused;
    let request = RootRequest::Act {
        act: RootAct::time_zone_set("Europe/Paris"),
        thread_id: Some("t-0123456789ab".into()),
    };
    let _ = exchange_stream(person_cred(), PERSON_UID, &backend, request).unwrap();
    assert_eq!(
        backend.asked_as(),
        [CallerIdentity::Thread {
            thread_id: "t-0123456789ab".into()
        }]
    );
    assert!(backend.executed().is_empty());
}

#[test]
fn off_the_desktop_it_takes_the_password_as_any_act_does() {
    let mut backend = FakeBackend::new(PERSON);
    backend.logged_in = true;
    let reply = exchange_pair(person_cred(), PERSON_UID, &backend, set("Europe/Paris")).unwrap();
    assert!(matches!(reply, RootReply::Password { .. }), "{reply:?}");
    assert!(backend.executed().is_empty());
}

#[test]
fn no_other_act_and_no_list_goes_without_an_ask() {
    let list = RootRequest::Batch {
        acts: vec![RootAct::time_zone_set("Europe/Paris"), RootAct::time_zone_set("UTC")],
        thread_id: None,
    };
    for request in [list, install_request("tree", None)] {
        let mut backend = FakeBackend::new(PERSON);
        backend.ask_outcome = AskOutcome::Refused;
        let _ = exchange_stream(person_cred(), PERSON_UID, &backend, request).unwrap();
        assert_eq!(backend.asked_as(), [CallerIdentity::Person]);
        assert!(backend.executed().is_empty());
    }
}

#[test]
fn a_zone_the_system_lacks_or_a_name_that_is_no_zones_is_refused_before_anything_runs() {
    let bad_args = [
        json!({ "zone": "Mars/Olympus" }),
        json!({ "zone": "../../etc/passwd" }),
        json!({ "zone": "right/UTC" }),
        json!({ "zone": 7 }),
        json!({ "zone": "UTC", "name": "UTC" }),
        json!({}),
        json!("UTC"),
    ];
    for args in bad_args {
        for cgroup in [PERSON, NOT_THE_PERSONS[0]] {
            let backend = FakeBackend::new(cgroup);
            let request = RootRequest::Act {
                act: RootAct::Action {
                    thing: "time-zone".into(),
                    act: "set".into(),
                    args: args.clone(),
                },
                thread_id: None,
            };
            let reply = exchange_pair(person_cred(), PERSON_UID, &backend, request).unwrap();
            assert!(
                matches!(
                    reply,
                    RootReply::Error {
                        code: RootErrorCode::InvalidInput,
                        ..
                    }
                ),
                "{args} {reply:?}"
            );
            assert!(backend.asked_as().is_empty() && backend.executed().is_empty());
        }
    }
}

#[test]
fn the_link_moves_to_each_zone_and_leaves_nothing_beside_it() {
    let etc = tempfile::tempdir().unwrap();
    let localtime = etc.path().join("localtime");
    symlink("/nonexistent", etc.path().join(".localtime.crowbar-next")).unwrap();
    for zone in ["Europe/Paris", "UTC", "America/Argentina/Buenos_Aires"] {
        let result = set_time_zone(zone, &localtime).unwrap();
        assert_eq!(
            serde_json::from_value::<TimeZoneChange>(result).unwrap(),
            TimeZoneChange { zone: zone.into() }
        );
        assert_eq!(linked_zone(&localtime).as_deref(), Some(zone));
        assert_eq!(std::fs::read_dir(etc.path()).unwrap().count(), 1);
    }
}

#[test]
fn a_file_someone_put_at_localtime_is_replaced_by_the_link() {
    let etc = tempfile::tempdir().unwrap();
    let localtime = etc.path().join("localtime");
    std::fs::write(&localtime, b"TZif").unwrap();
    set_time_zone("Asia/Tokyo", &localtime).unwrap();
    assert_eq!(linked_zone(&localtime).as_deref(), Some("Asia/Tokyo"));
}
