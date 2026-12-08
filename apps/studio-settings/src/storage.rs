// SPDX-License-Identifier: MIT
//! Read the mounted filesystem layout as the desktop user.

use serde::Deserialize;
use std::{fs, os::unix::fs::MetadataExt, process::Command};

use crowbar_actions::{ActionError, ErrorKind};

#[derive(Deserialize)]
pub(crate) struct Volume {
    pub(crate) target: String,
    pub(crate) fstype: String,
    pub(crate) fsroot: String,
    pub(crate) size: Option<u64>,
    pub(crate) avail: Option<u64>,
    #[serde(rename = "fs-options")]
    options: Option<String>,
}

impl Volume {
    pub(crate) fn subvolume_id(&self) -> Option<u64> {
        self.options
            .as_deref()?
            .split(',')
            .find_map(|option| option.strip_prefix("subvolid=")?.parse().ok())
    }
}

#[derive(Deserialize)]
struct MountTable {
    filesystems: Vec<Volume>,
}

pub(crate) use crowbar_actions::snapshots::SnapshotInventory as Inventory;

pub(crate) use crowbar_ipc::root_helper::is_valid_snapshot_label as valid_label;

fn inventory() -> Result<Inventory, String> {
    inventory_with(crowbar_actions::snapshots::list)
}

fn inventory_with(list: impl FnOnce() -> Result<Inventory, crowbar_actions::ActionError>) -> Result<Inventory, String> {
    list().map_err(|err| match err.kind {
        crowbar_actions::ErrorKind::Conflict => {
            "Another snapshot operation is in progress. Refresh to try again.".into()
        }
        crowbar_actions::ErrorKind::CorruptState => "Base returned an unreadable snapshot inventory.".into(),
        crowbar_actions::ErrorKind::PermissionDenied => "Snapshot inventory access was refused.".into(),
        crowbar_actions::ErrorKind::Unavailable if err.message.contains("permanent home") => {
            "Base could not verify the snapshot store and permanent home. Refresh to try again.".into()
        }
        crowbar_actions::ErrorKind::Unavailable => "Snapshot inventory is unavailable.".into(),
        _ => "Could not read the snapshot inventory. Refresh to try again.".into(),
    })
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Create,
    Rollback,
}

impl Action {
    /// Makes or restores the snapshot through Base's root helper, which waits
    /// for the person's yes at Fulcrum's ask: no terminal and no password.
    pub(crate) fn execute(self, name: &str) -> Result<(), String> {
        self.execute_with(name, |action, name| {
            match action {
                Self::Create => crowbar_actions::snapshots::create(name),
                Self::Rollback => crowbar_actions::snapshots::restore(name),
            }
            .map(drop)
        })
    }

    fn execute_with(self, name: &str, run: impl FnOnce(Self, &str) -> Result<(), ActionError>) -> Result<(), String> {
        if !valid_label(name) {
            return Err("Invalid snapshot label.".into());
        }
        run(self, name).map_err(|err| match err.kind {
            ErrorKind::PermissionDenied => "Cancelled.".into(),
            ErrorKind::Conflict => format!("{}. Refresh to check the current inventory.", err.message),
            ErrorKind::Unavailable if err.message.contains("Fulcrum") => {
                "The ask could not be shown, so nothing changed.".into()
            }
            _ => "Snapshot operation failed. Refresh to check the current inventory.".into(),
        })
    }

    /// What the page says while Fulcrum's ask waits for the person.
    pub(crate) fn waiting(self, name: &str) -> String {
        match self {
            Self::Create => format!("Answer the ask to create '{name}'."),
            Self::Rollback => format!("Answer the ask to restore '{name}' at the next boot."),
        }
    }
}

pub(crate) struct StorageReport {
    pub(crate) inventory: Result<Inventory, String>,
    pub(crate) volumes: Vec<Volume>,
    pub(crate) shared_home: Option<bool>,
}

impl StorageReport {
    pub(crate) fn root(&self) -> Option<&Volume> {
        self.volumes.iter().find(|volume| volume.target == "/")
    }

    pub(crate) fn snapshot_status(&self) -> &'static str {
        match self.root().map(|volume| volume.fstype.as_str()) {
            Some("btrfs") => match self.shared_home {
                Some(true) => {
                    "System files and /home share a Btrfs subvolume. Rolling it back would also roll back files in /home."
                }
                Some(false) if self.inventory.is_ok() => "System snapshots exclude /home.",
                Some(false) => "/home is on a separate subvolume or filesystem.",
                None => "The location of /home could not be verified. Snapshot creation and rollback are unavailable.",
            },
            Some(_) => "System snapshots require a Btrfs root filesystem.",
            None => "The root filesystem could not be identified.",
        }
    }
}

pub(crate) fn collect() -> Result<StorageReport, String> {
    let result = Command::new("findmnt")
        .args([
            "--real",
            "--list",
            "--json",
            "--bytes",
            "--output",
            "TARGET,FSTYPE,FSROOT,SIZE,AVAIL,FS-OPTIONS",
        ])
        .output()
        .map_err(|_| "Could not start findmnt to read mounted volumes.")?;
    if !result.status.success() {
        return Err("Could not read the mounted volumes.".into());
    }
    let mut mounts: MountTable = serde_json::from_slice(&result.stdout)
        .map_err(|_| "Could not read the mount information returned by findmnt.")?;
    // The helper mounts a private second view of the same device here.
    mounts
        .filesystems
        .retain(|v| v.target != crowbar_actions::snapshots::STORAGE_TOP);
    // Btrfs gives each subvolume a distinct st_dev even without a separate mount entry.
    let shared_home = fs::metadata("/")
        .and_then(|root| fs::metadata("/home").map(|home| root.dev() == home.dev()))
        .ok();
    let snapshots = if shared_home == Some(false)
        && mounts
            .filesystems
            .iter()
            .any(|v| v.target == "/" && v.fstype == "btrfs")
    {
        inventory()
    } else {
        Err("Snapshot operations are unavailable on this layout.".into())
    };
    Ok(StorageReport {
        inventory: snapshots,
        volumes: mounts.filesystems,
        shared_home,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(fstype: &str, shared_home: Option<bool>) -> StorageReport {
        let table: MountTable = serde_json::from_value(serde_json::json!({"filesystems":[
            {"target":"/boot/efi", "fstype":"vfat","fsroot":"/","size":null,"avail":null},
            {"target":"/","fstype":fstype,"fsroot":"/","fs-options":"rw,subvolid=5,subvol=/","size":8589934592_u64,"avail":2147483648_u64}
        ]})).unwrap();
        StorageReport {
            inventory: Err("unavailable".into()),
            volumes: table.filesystems,
            shared_home,
        }
    }

    #[test]
    fn reads_mounted_root_and_optional_capacity() {
        let data = report("btrfs", Some(true));
        let root = data.root().unwrap();
        assert_eq!(root.subvolume_id(), Some(5));
        assert_eq!(root.size, Some(8589934592));
        assert_eq!(root.avail, Some(2147483648));
        assert_eq!(data.volumes[0].avail, None);
        assert_eq!(data.volumes[0].subvolume_id(), None);
    }

    #[test]
    fn distinguishes_shared_home_separate_home_and_unknown_layouts() {
        assert!(
            report("btrfs", Some(true))
                .snapshot_status()
                .contains("share a Btrfs subvolume")
        );
        assert!(
            report("btrfs", Some(false))
                .snapshot_status()
                .contains("separate subvolume")
        );
        assert!(
            report("btrfs", None)
                .snapshot_status()
                .contains("could not be verified")
        );
        assert!(
            report("ext4", Some(true))
                .snapshot_status()
                .contains("require a Btrfs root")
        );
        assert!(
            StorageReport {
                inventory: Err("unavailable".into()),
                volumes: vec![],
                shared_home: None
            }
            .snapshot_status()
            .contains("could not be identified")
        );
    }

    #[test]
    fn create_and_restore_go_to_the_actions_and_a_no_reads_as_cancelled() {
        let mut ran = Vec::new();
        Action::Create
            .execute_with("before", |action, name| {
                ran.push((matches!(action, Action::Create), name.to_string()));
                Ok(())
            })
            .unwrap();
        Action::Rollback
            .execute_with("before", |action, name| {
                ran.push((matches!(action, Action::Create), name.to_string()));
                Ok(())
            })
            .unwrap();
        assert_eq!(ran, [(true, "before".into()), (false, "before".into())]);

        let refused = Action::Rollback.execute_with("before", |_, _| {
            Err(ActionError::permission_denied("Refused at Fulcrum's ask."))
        });
        assert_eq!(refused.unwrap_err(), "Cancelled.");
        let busy = Action::Create.execute_with("before", |_, _| {
            Err(ActionError::conflict("That snapshot label already exists"))
        });
        assert_eq!(
            busy.unwrap_err(),
            "That snapshot label already exists. Refresh to check the current inventory."
        );
        let no_ask = Action::Create.execute_with("before", |_, _| {
            Err(ActionError::unavailable("Could not confirm act with Fulcrum: gone"))
        });
        assert_eq!(no_ask.unwrap_err(), "The ask could not be shown, so nothing changed.");

        let mut called = false;
        let bad = Action::Create.execute_with("../home", |_, _| {
            called = true;
            Ok(())
        });
        assert_eq!(bad.unwrap_err(), "Invalid snapshot label.");
        assert!(!called);
        assert_eq!(Action::Create.waiting("x"), "Answer the ask to create 'x'.");
    }

    #[test]
    fn inventory_uses_action_and_maps_error_kinds_to_clear_messages() {
        let ok = inventory_with(|| {
            Ok(Inventory {
                snapshots: vec![crowbar_actions::snapshots::Snapshot {
                    label: "before".into(),
                    created: "2026-12-04 10:00:00 +0000".into(),
                    exclusive_bytes: Some(512),
                }],
                pending: None,
            })
        })
        .unwrap();
        assert_eq!(ok.snapshots.len(), 1);
        assert_eq!(ok.snapshots[0].label, "before");

        assert_eq!(
            inventory_with(|| Err(crowbar_actions::ActionError::unavailable("socket missing"))).unwrap_err(),
            "Snapshot inventory is unavailable."
        );
        assert_eq!(
            inventory_with(|| Err(crowbar_actions::ActionError::unavailable(
                "Cannot verify the permanent home and the empty system mountpoint"
            )))
            .unwrap_err(),
            "Base could not verify the snapshot store and permanent home. Refresh to try again."
        );
        assert_eq!(
            inventory_with(|| Err(crowbar_actions::ActionError::corrupt_state("bad json"))).unwrap_err(),
            "Base returned an unreadable snapshot inventory."
        );
        assert_eq!(
            inventory_with(|| Err(crowbar_actions::ActionError::conflict("busy"))).unwrap_err(),
            "Another snapshot operation is in progress. Refresh to try again."
        );
        assert_eq!(
            inventory_with(|| Err(crowbar_actions::ActionError::permission_denied("refused"))).unwrap_err(),
            "Snapshot inventory access was refused."
        );
    }
}
