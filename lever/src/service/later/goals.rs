use super::{Broadcast, Log, START_RETRY, Service, WaitRecord, store_failed, unix_now};
use crate::project::{FolderFingerprint, open_unfollowed};
use crate::project_files::FileChange;
use crate::service::machine_events::{MachineEvent, format_machine_event_json};
use crate::store::GoalWake;
use crowbar_protocol::lever::DirectoryIdentity;
use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
use rustix::io::Errno;
use serde_json::{Value, json};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Instant;

const CHECK_FOLDER: &str = "Lever cannot verify the file in this project folder. Check the path and access.";

fn file_state(root: &File, path: &str) -> Result<Value, String> {
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    let file = match openat2(root, path, flags, Mode::empty(), resolve) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(Value::Null),
        Err(_) => return Err(CHECK_FOLDER.into()),
    };
    let meta = file.metadata().map_err(|_| CHECK_FOLDER)?;
    if meta.is_dir() {
        return Ok(json!({"folder": true}));
    }
    if !meta.is_file() {
        return Err(CHECK_FOLDER.into());
    }
    Ok(json!({
        "inode":meta.ino(), "bytes":meta.len(), "modified":[meta.mtime(),meta.mtime_nsec()],
        "changed":[meta.ctime(),meta.ctime_nsec()]
    }))
}

fn observed(state: &Value) -> Value {
    if state.is_null() {
        json!({"missing":true})
    } else if state["folder"] == true {
        json!({"folder":true})
    } else {
        json!({"bytes":state["bytes"],"modified":state["modified"]})
    }
}

fn open_root(path: &Path) -> Result<(File, String), String> {
    let dir = open_unfollowed(path).map_err(|_| CHECK_FOLDER)?;
    let id = DirectoryIdentity::of(&dir).map_err(|_| CHECK_FOLDER)?;
    Ok((dir, id.0))
}

pub(super) fn remember_file(spec: &mut Value, root: &Path, rel: Option<&str>, repeat: bool) -> Result<(), String> {
    let (dir, id) = open_root(root)?;
    spec["goal_root"] = json!(id);
    if !repeat && let Some(rel) = rel {
        let state = file_state(&dir, rel)?;
        if state["folder"] != true {
            spec["goal_file"] = state;
        }
    }
    Ok(())
}

impl super::LaterTurn {
    pub(in crate::service) fn matches_folder(&self, folder: Option<FolderFingerprint>) -> bool {
        let Ok(spec) = serde_json::from_str::<Value>(&self.record.spec) else {
            return false;
        };
        spec.get("goal_folder").is_none_or(|saved| *saved == json!(folder))
    }
}

impl Service {
    fn goal_file_root(&self, record: &WaitRecord, spec: &Value) -> Result<File, String> {
        let root = self.thread_project_root(&record.thread_id)?;
        let (dir, id) = open_root(&root)?;
        if spec["goal_root"] != id {
            return Err(CHECK_FOLDER.into());
        }
        Ok(dir)
    }

    fn tracked_file(&self, record: &WaitRecord, spec: &Value) -> Result<Value, String> {
        let path = spec["path"].as_str().ok_or(CHECK_FOLDER)?;
        file_state(&self.goal_file_root(record, spec)?, path)
    }

    pub(super) fn resume_goal_file(&mut self, record: &WaitRecord, now: i64) -> Result<Option<WaitRecord>, String> {
        if record.kind != "file_changed" || record.repeat {
            return Ok(None);
        }
        let Ok(mut spec) = serde_json::from_str::<Value>(&record.spec) else {
            return Ok(None);
        };
        if spec.get("goal_file").is_none() {
            return Ok(None);
        }
        let Ok(state) = self.tracked_file(record, &spec) else {
            return self.record().wait_held(&record.id, "goal-folder", now);
        };
        spec["goal_file"] = state;
        let mut ready = record.clone();
        ready.spec = spec.to_string();
        self.record().wait_comes_next(&ready)?;
        Ok(None)
    }

    pub(super) fn observe_goal_file(&self, record: &WaitRecord, event: &mut Value) -> Result<(), String> {
        if record.kind != "file_changed" || event["file"].get("observed").is_some() {
            return Ok(());
        }
        let spec: Value = serde_json::from_str(&record.spec).map_err(|_| CHECK_FOLDER)?;
        if spec.get("goal_root").is_some() {
            let path = event["file"]["path"].as_str().ok_or(CHECK_FOLDER)?;
            let root = self.goal_file_root(record, &spec)?;
            match file_state(&root, path) {
                Ok(current) => event["file"]["observed"] = observed(&current),
                Err(err) if spec.get("goal_file").is_some() => return Err(err),
                Err(_) => {}
            }
        }
        Ok(())
    }

    fn missed_goal_file(&self, record: &WaitRecord) -> Result<Option<Value>, String> {
        let spec: Value = serde_json::from_str(&record.spec).map_err(|_| CHECK_FOLDER)?;
        let Some(before) = spec.get("goal_file") else {
            return Ok(None);
        };
        let path = spec["path"].as_str().ok_or(CHECK_FOLDER)?;
        let current = self.tracked_file(record, &spec)?;
        if *before == current {
            return Ok(None);
        }
        let change = if before.is_null() {
            FileChange::Created
        } else if current.is_null() {
            FileChange::Removed
        } else {
            FileChange::Written
        };
        let mut event = format_machine_event_json(&MachineEvent::File {
            path: path.into(),
            change,
        });
        event["file"]["observed"] = observed(&current);
        event["note"] = json!("The file state changed between checks. Read the current file before deciding.");
        Ok(Some(event))
    }

    pub(super) fn recover_goal_file(&mut self, record: &WaitRecord, log: &mut Log) -> Vec<Broadcast> {
        if record.kind != "file_changed"
            || record.repeat
            || record.held.is_some()
            || record.pending.is_some()
            || self.later.stopped.contains(&record.thread_id)
        {
            return Vec::new();
        }
        match self.missed_goal_file(record) {
            Ok(Some(event)) => self.later_wait_has_event(&record.id, event, log),
            Ok(None) => Vec::new(),
            Err(_) => {
                let mut broadcasts = Vec::new();
                self.hold_goal_wait(record, Some("goal-folder"), &mut broadcasts, log);
                broadcasts
            }
        }
    }

    pub(super) fn goal_wait_ready(
        &mut self,
        record: &WaitRecord,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> bool {
        let reason = match self
            .recorded()
            .goal_wake_hold(&record.thread_id, GoalWake::Wait(&record.id))
        {
            Ok(reason) => reason,
            Err(err) => {
                store_failed(log, &err);
                self.later
                    .start_retry
                    .insert(record.id.clone(), Instant::now() + START_RETRY);
                return false;
            }
        };
        let reason = reason.or_else(|| {
            let meta = self.recorded().meta(&record.thread_id).ok()??;
            self.instance_config(&meta.harness_instance)
                .is_none()
                .then_some("goal-access")
        });
        reason.is_none() || !self.hold_goal_wait(record, reason, broadcasts, log)
    }

    pub(in crate::service) fn hold_goal_wait(
        &mut self,
        record: &WaitRecord,
        reason: Option<&str>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> bool {
        match self.record().failed_goal_wait(&record.id, reason, unix_now()) {
            Ok(Some(held)) => broadcasts.extend(self.moved_waits(&[held])),
            Ok(None) => return false,
            Err(err) => {
                store_failed(log, &err);
                self.later
                    .start_retry
                    .insert(record.id.clone(), Instant::now() + START_RETRY);
            }
        }
        true
    }
}
