// SPDX-License-Identifier: MIT
//! The root helper's typed OS actions: what it answers for each, as both ends
//! of its socket read and write it. The root helper serializes one of these
//! into the `result` of [`super::RootReply::Ok`], and a caller reads the same
//! type back.
//!
//! Each struct declares its fields in the order they go on the wire.

use serde::{Deserialize, Serialize};

/// One read-only Btrfs system snapshot reported by Base's root helper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub label: String,
    pub created: String,
    pub exclusive_bytes: Option<u64>,
}

/// System snapshot inventory and any rollback staged for the next boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotInventory {
    pub snapshots: Vec<Snapshot>,
    pub pending: Option<String>,
}

/// Answer after a snapshot was made, or staged to restore at the next boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotChange {
    pub action: String,
    pub label: String,
}

/// Answer after `sv` brought the service to its new state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceActResult {
    pub action: String,
    pub service: String,
    pub exit_code: i32,
}

/// Answer after a power act's command ran as root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerActResult {
    pub action: String,
    pub exit_code: i32,
}

/// Result returned after a Void package transaction succeeds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoftwareResult {
    pub action: String,
    #[serde(default)]
    pub packages: Vec<String>,
    pub exit_code: i32,
}

/// What the root helper writes after `software update`, which names no
/// package: a [`SoftwareResult`] with no `packages` at all. A caller reads it
/// as a [`SoftwareResult`], whose `packages` are then empty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoftwareUpdateResult {
    pub action: String,
    pub exit_code: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_inventory_is_written_as_the_root_helper_sends_it() {
        let inventory = SnapshotInventory {
            snapshots: vec![
                Snapshot {
                    label: "before-update".into(),
                    created: "2026-12-04 12:00:00 +0000".into(),
                    exclusive_bytes: Some(1024),
                },
                Snapshot {
                    label: "initial".into(),
                    created: "2026-12-01 09:00:00 +0000".into(),
                    exclusive_bytes: None,
                },
            ],
            pending: Some("before-update".into()),
        };
        let written = concat!(
            r#"{"snapshots":["#,
            r#"{"label":"before-update","created":"2026-12-04 12:00:00 +0000","exclusive_bytes":1024},"#,
            r#"{"label":"initial","created":"2026-12-01 09:00:00 +0000","exclusive_bytes":null}"#,
            r#"],"pending":"before-update"}"#,
        );
        assert_eq!(serde_json::to_string(&inventory).unwrap(), written);
        assert_eq!(serde_json::from_str::<SnapshotInventory>(written).unwrap(), inventory);

        let nothing_staged = SnapshotInventory {
            snapshots: vec![Snapshot {
                label: "before-upgrade".into(),
                created: "2026-12-04 10:00:00 +0000".into(),
                exclusive_bytes: Some(4096),
            }],
            pending: None,
        };
        let written = concat!(
            r#"{"snapshots":["#,
            r#"{"label":"before-upgrade","created":"2026-12-04 10:00:00 +0000","exclusive_bytes":4096}"#,
            r#"],"pending":null}"#,
        );
        assert_eq!(serde_json::to_string(&nothing_staged).unwrap(), written);
        assert_eq!(
            serde_json::from_str::<SnapshotInventory>(written).unwrap(),
            nothing_staged
        );
        assert_eq!(
            serde_json::to_string(&SnapshotInventory {
                snapshots: Vec::new(),
                pending: None
            })
            .unwrap(),
            r#"{"snapshots":[],"pending":null}"#
        );
    }

    #[test]
    fn a_snapshot_change_is_written_as_the_root_helper_sends_it() {
        for action in ["create", "restore"] {
            let change = SnapshotChange {
                action: action.into(),
                label: "before-update".into(),
            };
            let written = format!(r#"{{"action":"{action}","label":"before-update"}}"#);
            assert_eq!(serde_json::to_string(&change).unwrap(), written);
            assert_eq!(serde_json::from_str::<SnapshotChange>(&written).unwrap(), change);
        }
        assert!(
            serde_json::from_str::<SnapshotChange>(r#"{"action":"create","label":"before-update","exit_code":0}"#)
                .is_err()
        );
    }

    #[test]
    fn a_service_acts_answer_is_written_as_the_root_helper_sends_it() {
        for action in ["start", "stop", "restart"] {
            let result = ServiceActResult {
                action: action.into(),
                service: "sshd".into(),
                exit_code: 0,
            };
            let written = format!(r#"{{"action":"{action}","service":"sshd","exit_code":0}}"#);
            assert_eq!(serde_json::to_string(&result).unwrap(), written);
            assert_eq!(serde_json::from_str::<ServiceActResult>(&written).unwrap(), result);
        }
        assert!(
            serde_json::from_str::<ServiceActResult>(r#"{"action":"stop","service":"sshd","exit_code":0,"pid":9}"#)
                .is_err()
        );
    }

    #[test]
    fn a_power_acts_answer_is_written_as_the_root_helper_sends_it() {
        for action in ["restart", "off", "sleep"] {
            let result = PowerActResult {
                action: action.into(),
                exit_code: 0,
            };
            let written = format!(r#"{{"action":"{action}","exit_code":0}}"#);
            assert_eq!(serde_json::to_string(&result).unwrap(), written);
            assert_eq!(serde_json::from_str::<PowerActResult>(&written).unwrap(), result);
        }
        assert!(serde_json::from_str::<PowerActResult>(r#"{"action":"off","exit_code":0,"packages":[]}"#).is_err());
    }

    #[test]
    fn a_package_transactions_answer_is_written_as_the_root_helper_sends_it() {
        for (action, packages, written) in [
            (
                "install",
                vec!["ripgrep".to_string()],
                r#"{"action":"install","packages":["ripgrep"],"exit_code":0}"#,
            ),
            (
                "remove",
                vec!["tree".to_string(), "jq".to_string()],
                r#"{"action":"remove","packages":["tree","jq"],"exit_code":0}"#,
            ),
        ] {
            let result = SoftwareResult {
                action: action.into(),
                packages,
                exit_code: 0,
            };
            assert_eq!(serde_json::to_string(&result).unwrap(), written);
            assert_eq!(serde_json::from_str::<SoftwareResult>(written).unwrap(), result);
        }
    }

    #[test]
    fn an_updates_answer_names_no_packages_and_reads_as_a_package_transactions() {
        let written = r#"{"action":"update","exit_code":0}"#;
        let update = SoftwareUpdateResult {
            action: "update".into(),
            exit_code: 0,
        };
        assert_eq!(serde_json::to_string(&update).unwrap(), written);
        assert_eq!(serde_json::from_str::<SoftwareUpdateResult>(written).unwrap(), update);
        assert_eq!(
            serde_json::from_str::<SoftwareResult>(written).unwrap(),
            SoftwareResult {
                action: "update".into(),
                packages: Vec::new(),
                exit_code: 0,
            }
        );
    }
}
