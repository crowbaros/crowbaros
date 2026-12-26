// SPDX-License-Identifier: MIT
//! The updates of the design's pictures. Each is written as its file holds it.

use crowbar_actions::job::JobState;
use crowbar_actions::software::updates::{ReadyUpdates, UpdateReport};
use crowbar_actions::vendor_apps::VendorAppCheckItem;
use serde_json::{Value, json};

/// The snapshots of the last three updates, newest first.
pub const SNAPSHOTS: [&str; 3] = [
    "update-20261225-150500",
    "update-20261217-091200",
    "update-20261209-184800",
];

/// The pictures of Updates that are not its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Updating,
    Result,
    Stopped,
    /// Over, and its result left.
    UpToDate,
}

/// 28 updates, 758 MB to download, looked up at `checked_at`.
pub fn ready(checked_at: u64) -> ReadyUpdates {
    let app = |name: &str, label: &str, version: &str, release: &str, megabytes: u64, running: bool| {
        let running = running.then(|| json!({"pid": 7, "command": name}));
        json!({
            "name": name, "label": label, "status": "available", "version": version, "release": release,
            "download": megabytes * 1_000_000, "running": Vec::from_iter(running),
        })
    };
    let package = |name: &str, from: &str, to: &str, download: u64| json!({"name": name, "action": "update", "from": from, "to": to, "download": download, "size": download * 3});
    let mut packages = vec![
        package("linux6.18", "6.18.70_1", "6.18.71_1", 183_000_000),
        package("nvidia", "620.80_1", "620.85.02_1", 66_000_000),
        package("mesa", "26.2.8_1", "26.2.8_2", 804_000),
        package("pipewire", "1.6.12_1", "1.6.12_2", 1_200_000),
        package("openssh", "10.6p1_1", "10.6p2_1", 1_300_000),
    ];
    packages.extend((1..=19).map(|at| package(&format!("zz-library-{at:05}"), "1.0_1", "1.1_1", 1_984_000)));
    serde_json::from_value(json!({
        "checked_at": checked_at, "complete_at": checked_at, "settled_at": 0, "packages": packages,
        "apps": [
            app("google-chrome", "Google Chrome", "158.0.8104.71", "159.0.8154.112", 152, true),
            app("signal", "Signal", "8.38.0", "8.39.1", 132, false),
            app("ghostty", "Ghostty", "1.3.1", "1.4.0", 49, false),
            app("obsidian", "Obsidian", "1.16.1", "1.16.2", 135, false),
        ],
    }))
    .unwrap_or_default()
}

/// What is left of [`ready`] after the update of [`Scene::Result`].
pub fn left(checked_at: u64) -> ReadyUpdates {
    let mut left = ready(checked_at);
    left.packages.clear();
    left.apps.retain(|app| app.name == "ghostty");
    left
}

/// An app whose files root puts in place, so that it is updated alone.
pub fn alone() -> Vec<VendorAppCheckItem> {
    serde_json::from_value(json!([{
        "name": "1password", "label": "1Password", "status": "available", "version": "8.12.48", "release": "8.12.50",
        "download": 198_141_252_u64, "message": "Only root can change its files, so update it on its own.",
    }]))
    .unwrap_or_default()
}

/// An app of the person's own recipe that no update takes.
pub fn held() -> Vec<VendorAppCheckItem> {
    serde_json::from_value(json!([{
        "name": "localsend", "label": "LocalSend (localsend)", "status": "held",
        "message": "Its files come from another place than when you installed it, so CrowbarOS leaves it as it is until you install it again.",
    }]))
    .unwrap_or_default()
}

/// The update of a picture, begun at `began` and over at `ended`.
pub fn report(scene: Scene, began: u64, ended: u64) -> UpdateReport {
    let step = |name: &str, state: &str, done: Option<u64>, total: Option<u64>| json!({"step": name, "state": state, "at": began, "done": done, "total": total});
    let (state, steps, result) = match scene {
        Scene::Updating => (
            JobState::Running,
            vec![
                step("snapshot", "done", None, None),
                step("download", "running", Some(407_000_000), Some(758_000_000)),
                step("system", "waiting", None, Some(24)),
                step("apps", "waiting", None, Some(4)),
                step("clean_up", "waiting", None, None),
            ],
            Value::Null,
        ),
        Scene::Result => (JobState::Finished, Vec::new(), result(ended, 27)),
        Scene::UpToDate => (JobState::Finished, Vec::new(), result(ended, 28)),
        Scene::Stopped => (
            JobState::Finished,
            Vec::new(),
            json!({
                "finished_at": ended, "outcome": "no_snapshot", "updated": [], "failed": [], "reopen": [], "restart": [],
                "no_snapshot": {
                    "reason": "disk_almost_full", "message": "The disk is almost full.",
                    "free": 1_200_000_000_u64, "needed": 3_000_000_000_u64,
                },
            }),
        ),
    };
    let snapshot = (scene != Scene::Stopped).then_some(SNAPSHOTS[0]);
    UpdateReport {
        state,
        job: serde_json::from_value(json!({
            "id": "1798211100-7", "boot": this_boot(), "started_at": began,
            "request": {"do": "update_everything", "without_snapshot": false}, "title": "Update everything",
            "steps": steps, "can_stop": false, "result": result, "seen": scene == Scene::UpToDate,
            "update": {"snapshot": snapshot, "before": [
                {"snapshot": SNAPSHOTS[1], "at": began, "changed": 39},
                {"snapshot": SNAPSHOTS[2], "at": began, "changed": 73},
            ]},
        }))
        .ok(),
    }
}

fn result(ended: u64, count: usize) -> Value {
    let updated = |at: usize| json!({"kind": "package", "name": format!("zz-library-{at:05}"), "to": "1.1_1"});
    json!({
        "finished_at": ended, "outcome": "updated", "updated": (1..=count).map(updated).collect::<Vec<_>>(),
        "failed": [{
            "kind": "app", "name": "ghostty", "label": "Ghostty",
            "message": "GitHub didn't answer. The version you have still works.",
        }],
        "reopen": ["Google Chrome"], "restart": ["kernel", "graphics_driver"],
        "cleaned": {
            "kernels": ["6.18.60_1"], "packages": ["a", "b", "c", "d", "e", "f"], "downloads": 28,
            "bytes": 1_100_000_000_u64, "problems": [],
        },
    })
}

fn this_boot() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").map_or_else(|_| String::new(), |id| id.trim().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sample_is_written_as_its_file_holds_it() {
        let ready = ready(5);
        assert_eq!((ready.checked_at, ready.count()), (5, 28));
        let download = ready.apps.iter().filter_map(|app| app.download).sum::<u64>()
            + ready.packages.iter().map(|package| package.download).sum::<u64>();
        assert_eq!(crowbar_actions::text::size(download), "758 MB");
        assert_eq!((alone().len(), held().len()), (1, 1));
        for scene in [Scene::Updating, Scene::Result, Scene::Stopped, Scene::UpToDate] {
            assert!(report(scene, 1, 2).job.is_some(), "{scene:?}");
        }
        assert_eq!(report(Scene::Result, 1, 2).result().unwrap().updated.len(), 27);
    }
}
