use super::{Broadcast, Log, START_RETRY, Service, Unsaved, WaitRecord, store_failed, unix_now};
use crate::project::FolderFingerprint;
use crate::project_files::FileChange;
use crate::service::machine_events::{MachineEvent, format_machine_event_json, project_root};
use crate::service::wire::EventFrame;
use crate::store::{GoalWake, WaitPlanCheck};
use crowbar_protocol::lever::{DirectoryIdentity, Event, GoalEvidence, GoalEvidenceKind, GoalEvidenceState, GoalPage};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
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
        json!({"bytes":state["bytes"],"modified":state["modified"],"changed":state["changed"]})
    }
}

impl Service {
    pub(in crate::service) fn update_wait_plans(&mut self, broadcasts: &mut Vec<Broadcast>, log: &mut Log) {
        let mut check = None;
        for broadcast in broadcasts.iter() {
            let EventFrame::Event(event) = &broadcast.message else {
                continue;
            };
            match event.as_ref() {
                Event::NotesChanged { .. } => check = Some(WaitPlanCheck::Notes),
                Event::Archived { archived: true, .. }
                | Event::Deleted { .. }
                | Event::Projects { .. }
                | Event::ThreadUpdated { cwd: Some(_), .. } => {
                    check = Some(WaitPlanCheck::Sources);
                    break;
                }
                _ => {}
            }
        }
        if let Some(check) = check {
            self.publish_hidden_plans(check, broadcasts, log);
        }
    }

    pub(in crate::service) fn publish_hidden_plans(
        &mut self,
        check: WaitPlanCheck<'_>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) {
        match self.record().recheck_wait_plans(check) {
            Ok(held) if !held.is_empty() => {
                broadcasts.retain(|broadcast| {
                    !matches!(&broadcast.message, EventFrame::Event(event) if matches!(event.as_ref(),
                        Event::Wait { wait, .. } if held.iter().any(|record| record.id == wait.wait)))
                });
                broadcasts.extend(self.moved_waits(&held));
            }
            Ok(_) => {}
            Err(err) => {
                store_failed(log, &err);
                self.later.load = super::WaitLoad::Retry;
            }
        }
    }

    fn open_goal_root(&self, thread: &str) -> Result<(File, String), String> {
        let cwd = self.recorded().meta(thread)?.ok_or(CHECK_FOLDER)?.cwd;
        let path = Path::new(&cwd);
        let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let dir =
            File::from(openat2(CWD, path, flags, Mode::empty(), ResolveFlags::NO_SYMLINKS).map_err(|_| CHECK_FOLDER)?);
        if project_root(&cwd)? != path {
            return Err(CHECK_FOLDER.into());
        }
        let id = DirectoryIdentity::of(&dir).map_err(|_| CHECK_FOLDER)?;
        Ok((dir, id.0))
    }

    pub(super) fn remember_goal_file(
        &self,
        thread: &str,
        spec: &mut Value,
        rel: Option<&str>,
        repeat: bool,
    ) -> Result<(), String> {
        let (dir, id) = self.open_goal_root(thread)?;
        spec["goal_root"] = json!(id);
        if let Some(rel) = rel {
            let state = file_state(&dir, rel)?;
            if !repeat && state["folder"] != true {
                spec["goal_file"] = state;
            }
        }
        Ok(())
    }

    pub(in crate::service) fn check_goal_files(&self, page: &mut GoalPage) {
        for entry in page.status.values_mut().flat_map(|row| &mut row.evidence) {
            if entry.kind == GoalEvidenceKind::File {
                entry.state = self.current_goal_file(entry).unwrap_or(GoalEvidenceState::Unavailable);
            }
        }
    }

    fn current_goal_file(&self, entry: &GoalEvidence) -> Option<GoalEvidenceState> {
        let path = entry.path.as_deref()?;
        let (root, event) = self.recorded().goal_file_observation(&entry.thread, entry.turn)?;
        let file = &event["file"];
        if file["path"] != path || file.get("observed").is_none() {
            return None;
        }
        let dir = self.goal_file_root(&entry.thread, &json!({"goal_root": root})).ok()?;
        let current = file_state(&dir, path).ok()?;
        if current.is_null() || current["folder"] == true {
            return None;
        }
        Some(if observed(&current) == file["observed"] {
            GoalEvidenceState::Unchanged
        } else {
            GoalEvidenceState::Stale
        })
    }

    pub(in crate::service) fn matches_wait_target(
        &self,
        thread: &str,
        saved: &str,
        folder: Option<FolderFingerprint>,
    ) -> bool {
        let Ok(spec) = serde_json::from_str::<Value>(saved) else {
            return false;
        };
        if spec
            .get("goal_folder")
            .is_some_and(|expected| *expected != json!(folder))
        {
            return false;
        }
        if spec.get("goal_root").is_none() {
            return true;
        }
        let Ok(root) = self.goal_file_root(thread, &spec) else {
            return false;
        };
        match &spec["path"] {
            Value::Null => true,
            Value::String(path) => file_state(&root, path).is_ok(),
            _ => false,
        }
    }

    fn goal_file_root(&self, thread: &str, spec: &Value) -> Result<File, String> {
        let (dir, id) = self.open_goal_root(thread)?;
        if spec["goal_root"] != id {
            return Err(CHECK_FOLDER.into());
        }
        Ok(dir)
    }

    fn tracked_file(&self, record: &WaitRecord, spec: &Value) -> Result<Value, String> {
        let path = spec["path"].as_str().ok_or(CHECK_FOLDER)?;
        file_state(&self.goal_file_root(&record.thread_id, spec)?, path)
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
            let root = self.goal_file_root(&record.thread_id, &spec)?;
            match file_state(&root, path) {
                Ok(current) => event["file"]["observed"] = observed(&current),
                Err(err) if spec["path"] == path => return Err(err),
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
                self.hold_goal_wait(&record.id, Some("goal-folder"), &mut broadcasts, log);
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
            .poll_goal_wake(&record.thread_id, GoalWake::Wait(&record.id))
        {
            Ok(std::task::Poll::Ready(reason)) => reason,
            Ok(std::task::Poll::Pending) => return false,
            Err(err) => {
                self.retry_wait_after_error(&record.id, &err, log);
                return false;
            }
        };
        let reason = reason.or_else(|| {
            let meta = self.recorded().meta(&record.thread_id).ok()??;
            self.instance_config(&meta.harness_instance)
                .is_none()
                .then_some("goal-access")
        });
        reason.is_none() || !self.hold_goal_wait(&record.id, reason, broadcasts, log)
    }

    pub(in crate::service) fn hold_goal_wait(
        &mut self,
        id: &str,
        reason: Option<&'static str>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> bool {
        match self.record().failed_goal_wait(id, reason, unix_now()) {
            Ok(Some(held)) => broadcasts.extend(self.moved_waits(&[held])),
            Ok(None) => return false,
            Err(err) => {
                store_failed(log, &err);
                let retry = Instant::now() + START_RETRY;
                if let (Some(reason), Some(live)) = (reason, self.later.live.get_mut(id)) {
                    live.unsaved = Some(Unsaved::Hold { reason, retry });
                } else {
                    self.later.start_retry.insert(id.to_owned(), retry);
                }
            }
        }
        true
    }
}
