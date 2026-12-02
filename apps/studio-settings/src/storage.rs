// SPDX-License-Identifier: MIT
//! Read the mounted filesystem layout as the desktop user.

use serde::Deserialize;
use std::{fs, os::unix::fs::MetadataExt, process::Command};

#[derive(Deserialize)]
pub struct Volume {
    pub target: String,
    pub fstype: String,
    pub fsroot: String,
    pub size: Option<u64>,
    pub avail: Option<u64>,
    #[serde(rename = "fs-options")]
    options: Option<String>,
}

impl Volume {
    pub fn subvolume_id(&self) -> Option<u64> {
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

#[derive(Deserialize)]
pub struct Snapshot {
    pub label: String,
    pub created: String,
    pub exclusive_bytes: Option<u64>,
}

#[derive(Deserialize)]
pub struct Inventory {
    pub snapshots: Vec<Snapshot>,
    pub pending: Option<String>,
}

pub fn valid_label(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

const HELPER: &str = "/usr/local/bin/crowbar-snapshots";

fn inventory() -> Result<Inventory, String> {
    let out = Command::new("/usr/bin/sudo")
        .args(["-n", "--", HELPER, "list"])
        .output()
        .map_err(|_| "Snapshot inventory is unavailable.")?;
    if !out.status.success() {
        return Err("Base could not verify the snapshot store and permanent home. Refresh to try again.".into());
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "Base returned an unreadable snapshot inventory.".into())
}

#[derive(Clone, Copy)]
pub enum Action {
    Create,
    Rollback,
}

impl Action {
    pub fn execute(self, name: &str) -> Result<(), String> {
        if !valid_label(name) {
            return Err("Invalid snapshot label.".into());
        }
        let verb = match self {
            Self::Create => "create",
            Self::Rollback => "rollback",
        };
        let status = Command::new("/usr/bin/foot")
            .args([
                "--title",
                "Confirm system snapshot",
                "--",
                "/usr/bin/sudo",
                "--",
                HELPER,
                verb,
                name,
            ])
            .status()
            .map_err(|_| "Could not open the snapshot confirmation terminal.")?;
        if status.success() {
            Ok(())
        } else if status.code() == Some(3) {
            Err("Cancelled.".into())
        } else {
            Err("Snapshot operation failed. Refresh to check the current inventory.".into())
        }
    }
}

pub struct StorageReport {
    pub inventory: Result<Inventory, String>,
    pub volumes: Vec<Volume>,
    pub shared_home: Option<bool>,
}

impl StorageReport {
    pub fn root(&self) -> Option<&Volume> {
        self.volumes.iter().find(|volume| volume.target == "/")
    }

    pub fn snapshot_status(&self) -> &'static str {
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

pub fn collect() -> Result<StorageReport, String> {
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
    mounts.filesystems.retain(|v| v.target != "/run/crowbar-storage/top");
    // Btrfs assigns each subvolume a distinct st_dev, even for nested
    // subvolumes that do not appear as separate entries in the mount table.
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
}
