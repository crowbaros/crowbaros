use super::super::acts::{PowerAct, ResolvedAct, ServiceAct, SnapshotAct, SoftwareAct};
use super::{FakeBackend, PERSON_UID, exchange_pair, person_cred};
use crowbar_ipc::root_helper::{RootAct, RootReply, RootRequest};
use serde_json::json;

#[test]
fn the_request_a_caller_makes_for_each_action_is_the_act_the_root_helper_carries_out() {
    let packages = ["ripgrep".to_string(), "tree".to_string()];
    for (request, resolved) in [
        (
            RootAct::software_install(&packages, Some(false)),
            ResolvedAct::Software(SoftwareAct::Install {
                packages: packages.to_vec(),
                sync: false,
            }),
        ),
        (
            RootAct::software_install(&packages, None),
            ResolvedAct::Software(SoftwareAct::Install {
                packages: packages.to_vec(),
                sync: true,
            }),
        ),
        (
            RootAct::software_remove(&packages),
            ResolvedAct::Software(SoftwareAct::Remove {
                packages: packages.to_vec(),
            }),
        ),
        (
            RootAct::software_update(),
            ResolvedAct::Software(SoftwareAct::Update { xbps_on_hold: false }),
        ),
        (RootAct::power(PowerAct::Restart), ResolvedAct::Power(PowerAct::Restart)),
        (RootAct::power(PowerAct::Off), ResolvedAct::Power(PowerAct::Off)),
        (RootAct::power(PowerAct::Sleep), ResolvedAct::Power(PowerAct::Sleep)),
        (
            RootAct::snapshots_create("before-update"),
            ResolvedAct::Snapshots(SnapshotAct::Create {
                label: "before-update".into(),
            }),
        ),
        (
            RootAct::snapshots_restore("before-update"),
            ResolvedAct::Snapshots(SnapshotAct::Restore {
                label: "before-update".into(),
            }),
        ),
        (
            RootAct::service(ServiceAct::Start, "sshd"),
            ResolvedAct::Service {
                verb: ServiceAct::Start,
                name: "sshd".into(),
            },
        ),
        (
            RootAct::service(ServiceAct::Stop, "sshd"),
            ResolvedAct::Service {
                verb: ServiceAct::Stop,
                name: "sshd".into(),
            },
        ),
        (
            RootAct::service(ServiceAct::Restart, "sshd"),
            ResolvedAct::Service {
                verb: ServiceAct::Restart,
                name: "sshd".into(),
            },
        ),
    ] {
        assert_eq!(ResolvedAct::resolve(&request, &|| true), Ok(resolved), "{request:?}");
    }
}

#[test]
fn the_request_a_caller_makes_for_the_snapshot_list_is_answered_with_no_ask() {
    let backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    let reply = exchange_pair(
        person_cred(),
        PERSON_UID,
        &backend,
        RootRequest::Act {
            act: RootAct::snapshots_list(),
            thread_id: None,
        },
    )
    .unwrap();
    assert_eq!(
        reply,
        RootReply::Ok {
            result: json!({
                "snapshots": [{
                    "label": "before-upgrade",
                    "created": "2026-12-04 10:00:00 +0000",
                    "exclusive_bytes": 4096
                }],
                "pending": null
            })
        }
    );
    assert!(backend.asked_as().is_empty());
}
