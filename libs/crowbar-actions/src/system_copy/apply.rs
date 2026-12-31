// SPDX-License-Identifier: MIT
//! Bringing chosen changes from a copy to the real system, and back.
//!
//! What is sent is read from the copy once and holds both sides of each
//! file. The root helper checks all of it against the real files itself and
//! never opens the copy.

use super::{Record, SystemCopies, compare};
use crate::error::ActionError;
use crate::root_helper;
use crowbar_ipc::cgroup::is_valid_thread_cgroup_name;
use crowbar_ipc::root_helper::{
    APPLIED_ANSWER_LOST, AppliedChanges, AppliedFile, AppliedRecords, AppliedState, MAX_APPLIED_BYTES,
    MAX_APPLIED_FILES, OutputStream, RootAct, SystemCopyEdit,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// Typed arguments for `system-copy apply`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyApplyArgs {
    pub id: String,
    /// The files to change, as `system-copy changes` names them.
    pub paths: Vec<String>,
    /// The digest that `system-copy changes` gave.
    pub digest: String,
}

/// Typed arguments for `system-copy undo`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyUndoArgs {
    pub record: String,
}

/// Typed arguments for `system-copy applied`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyAppliedArgs {}

/// One act that changed the real system, or began to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyRecord {
    pub record: String,
    pub created: String,
    /// The thread that asked. The person's own has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The record it undid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undoes: Option<String>,
    pub state: AppliedState,
    pub files: Vec<AppliedFile>,
}

/// Typed answer returned by `system-copy applied`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyRecords {
    pub records: Vec<SystemCopyRecord>,
}

impl SystemCopies {
    /// The act as root that `system-copy apply` asks for. A copy that changed
    /// since `digest` was given, or a path that cannot be applied, is a
    /// conflict.
    pub fn to_apply(&self, args: &SystemCopyApplyArgs, cancelled: &dyn Fn() -> bool) -> Result<RootAct, ActionError> {
        self.prepare_selection(args, cancelled).map(|(act, _)| act)
    }

    fn prepare_selection(
        &self,
        args: &SystemCopyApplyArgs,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(RootAct, Record), ActionError> {
        let chosen: BTreeSet<&str> = args.paths.iter().map(String::as_str).collect();
        if chosen.is_empty() || args.paths.len() > MAX_APPLIED_FILES || chosen.len() < args.paths.len() {
            return Err(ActionError::invalid_input(format!(
                "Choose between 1 and {MAX_APPLIED_FILES} files, each once."
            )));
        }
        let (changes, record) = self.compared(&args.id, cancelled)?;
        let record = record
            .filter(|record| !record.delegated || record.thread.as_deref().is_some_and(is_valid_thread_cgroup_name))
            .ok_or_else(|| {
                ActionError::corrupt_state("The system copy’s owner could not be checked. No files were selected.")
            })?;
        if compare::digest(&changes)? != args.digest {
            return Err(ActionError::conflict(
                "The system copy is not what this digest names. Read its changes again. Nothing was asked for.",
            ));
        }
        let edits = args
            .paths
            .iter()
            .map(|path| {
                let change = changes.iter().find(|change| change.path == *path);
                let why = match change {
                    None => "It did not change in this copy.",
                    Some(change) => match &change.reason {
                        Some(reason) => reason,
                        None => {
                            return Ok(SystemCopyEdit {
                                path: path.clone(),
                                before: change.before.clone(),
                                after: change.after.clone(),
                            });
                        }
                    },
                };
                Err(ActionError::conflict(format!(
                    "{} cannot be applied. {why} Nothing was asked for.",
                    path.escape_debug()
                )))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let bytes: usize = edits
            .iter()
            .flat_map(|edit| [&edit.before, &edit.after])
            .flatten()
            .map(|file| file.text.len())
            .sum();
        if bytes > MAX_APPLIED_BYTES {
            return Err(ActionError::invalid_input(format!(
                "These files hold more than {} KiB together, before and after. Choose fewer. Nothing was asked for.",
                MAX_APPLIED_BYTES >> 10
            )));
        }
        let act = if record.delegated {
            RootAct::delegated_system_copy_apply(&args.id, &edits)
        } else {
            RootAct::system_copy_apply(&edits)
        };
        Ok((act, record))
    }

    /// Brings chosen changes to the real system (`system-copy apply`),
    /// through the root helper at `socket`.
    pub fn apply(
        &self,
        socket: &Path,
        args: &SystemCopyApplyArgs,
        cancelled: &dyn Fn() -> bool,
        on_output: impl FnMut(OutputStream, &str),
    ) -> Result<AppliedChanges, ActionError> {
        let (act, owner) = self.prepare_selection(args, cancelled)?;
        if !owner.delegated {
            return change_files(socket, act, on_output);
        }
        if self.caller != super::Caller::Person {
            return Err(ActionError::permission_denied(
                "Ask to apply files from this experiment through its assignment.",
            ));
        }
        let current = || {
            self.prepare_selection(args, cancelled)
                .is_ok_and(|(selection, record)| record == owner && selection == act)
                && !cancelled()
        };
        let (record, result) = root_helper::apply_selection(socket, &act, current)?;
        let applied: AppliedChanges = read(result)?;
        let paths = |names: &[String]| names.iter().cloned().collect::<BTreeSet<_>>();
        if applied.record != record
            || !applied.left.is_empty()
            || args.paths.len() != applied.changed.len()
            || paths(&applied.changed) != paths(&args.paths)
        {
            return Err(ActionError::corrupt_state(APPLIED_ANSWER_LOST));
        }
        Ok(applied)
    }
}

fn read<T: DeserializeOwned>(answer: Value) -> Result<T, ActionError> {
    serde_json::from_value(answer)
        .map_err(|error| ActionError::corrupt_state(format!("Unreadable answer from the root helper: {error}")))
}

fn change_files(
    socket: &Path,
    act: RootAct,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<AppliedChanges, ActionError> {
    let answer = root_helper::run_acts_streaming(socket, &[act], on_output).map_err(|mut error| {
        if root_helper::lost_the_answer(&error) {
            error.message = format!("{} {APPLIED_ANSWER_LOST}", error.message);
        }
        error
    })?;
    read(answer)
}

/// Takes back what `record` says was applied (`system-copy undo`), through
/// the root helper at `socket`.
pub fn undo_at(
    socket: &Path,
    args: &SystemCopyUndoArgs,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<AppliedChanges, ActionError> {
    change_files(socket, RootAct::system_copy_undo(&args.record), on_output)
}

/// Lists what was applied and undone (`system-copy applied`), as the root
/// helper at `socket` recorded it.
pub fn applied_at(socket: &Path) -> Result<SystemCopyRecords, ActionError> {
    let kept: AppliedRecords = read(root_helper::run_query(socket, RootAct::system_copy_applied())?)?;
    let records = kept
        .records
        .into_iter()
        .map(|kept| SystemCopyRecord {
            record: kept.record,
            created: i64::try_from(kept.created)
                .ok()
                .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
                .map_or_else(|| "time unknown".to_owned(), |created| created.to_string()),
            thread: kept.thread,
            undoes: kept.undoes,
            state: kept.state,
            files: kept.files,
        })
        .collect();
    Ok(SystemCopyRecords { records })
}
