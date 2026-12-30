use super::ChangeKind;
use serde::{Deserialize, Serialize};

const fn is_false(value: &bool) -> bool {
    !*value
}

const fn is_zero(value: &u32) -> bool {
    *value == 0
}

const fn no_turn(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RecoveryScope {
    #[default]
    Turn,
    Change {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
    },
    Task {
        task: String,
    },
    Group {
        group: String,
    },
    Thread,
}

impl RecoveryScope {
    const fn is_turn(&self) -> bool {
        matches!(self, Self::Turn)
    }

    pub const fn needs_turn(&self) -> bool {
        matches!(self, Self::Turn | Self::Change { .. })
    }
}

/// Asks which files can go back to how they were before a turn, or before an
/// earlier restore. It changes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewRecoveryPoint {
    pub thread: String,
    #[serde(default, skip_serializing_if = "no_turn")]
    pub turn: u64,
    #[serde(default, skip_serializing_if = "RecoveryScope::is_turn")]
    pub scope: RecoveryScope,
    /// An earlier restore of this turn to take back, or none for the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<String>,
}

/// Puts files back as a preview showed. Lever refuses it when anything in
/// that preview has changed since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreRecoveryPoint {
    pub thread: String,
    #[serde(default, skip_serializing_if = "no_turn")]
    pub turn: u64,
    #[serde(default, skip_serializing_if = "RecoveryScope::is_turn")]
    pub scope: RecoveryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<String>,
    /// The `digest` of the preview the person saw.
    pub digest: String,
    /// Files in conflict that the person chose to put back as well.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
}

/// What a restore would do with one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryOutcome {
    /// It goes back to how it was.
    Restores,
    /// Only the turn's edits go. Later edits to other lines stay.
    KeepsLaterEdits,
    /// It already is as it was.
    Unchanged,
    /// It stays as it is, for the `conflict` given.
    Conflict,
}

/// Why Lever does not put a file back by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryConflict {
    /// The harness did not say it changed the file, so a command, the person
    /// or another program may have.
    Unattributed,
    /// Another thread changed the file while the turn worked.
    Shared,
    /// The turn never ended, so Lever cannot tell its edits from later ones.
    Interrupted,
    /// Someone changed the same lines, or a file that has no lines, since.
    ChangedSince,
    /// Its earlier contents were not kept.
    NotKept,
    /// It is ignored now, or cannot be read or replaced safely.
    Unavailable,
}

impl RecoveryConflict {
    /// Whether the person can choose to put the file back all the same.
    pub const fn can_be_included(self) -> bool {
        matches!(self, Self::Unattributed | Self::Shared | Self::Interrupted)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryFile {
    pub path: String,
    /// What happened to it since the point.
    pub kind: ChangeKind,
    pub outcome: RecoveryOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<RecoveryConflict>,
    /// Other threads that reported an edit to it during the turn or since.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryEffect {
    pub thread: String,
    pub turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    pub title: String,
}

/// An earlier restore, which can be taken back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryRecord {
    pub id: String,
    pub at: i64,
    pub files: u32,
    /// Whether it stopped before it was done.
    #[serde(default, skip_serializing_if = "is_false")]
    pub interrupted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryPreview {
    pub thread: String,
    #[serde(default, skip_serializing_if = "no_turn")]
    pub turn: u64,
    #[serde(default, skip_serializing_if = "RecoveryScope::is_turn")]
    pub scope: RecoveryScope,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub turns: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<String>,
    /// When the files were kept.
    pub at: i64,
    /// The project folders or the copy the files are in.
    pub folders: Vec<String>,
    /// The folder that `files` and `not_covered` are named from.
    pub base: String,
    pub digest: String,
    /// Set when a restore found that its preview was out of date. Nothing was
    /// changed, and this is the preview as it is now.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stale: bool,
    pub files: Vec<RecoveryFile>,
    /// How many more files changed than `files` lists.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: u32,
    /// Whether some files were not looked at, so that changes may be missing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub incomplete: bool,
    /// Some of the paths that recovery leaves out, such as ignored files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_covered: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub not_covered_count: u32,
    /// Commands and tools the turn used. What they did elsewhere stays.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub other_acts: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<RecoveryEffect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restores: Vec<RecoveryRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveredFiles {
    pub thread: String,
    #[serde(default, skip_serializing_if = "no_turn")]
    pub turn: u64,
    #[serde(default, skip_serializing_if = "RecoveryScope::is_turn")]
    pub scope: RecoveryScope,
    /// The restore, to take it back with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<String>,
    pub restored: Vec<String>,
    /// Files that someone changed at that very moment, or that could not be
    /// replaced. They stay as they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<String>,
}

impl RecoveryPreview {
    pub fn restore_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| {
                matches!(
                    file.outcome,
                    RecoveryOutcome::Restores | RecoveryOutcome::KeepsLaterEdits
                )
            })
            .count()
    }

    pub fn can_restore(&self) -> bool {
        self.restore_count() > 0
    }

    pub fn confirm(&self) -> RestoreRecoveryPoint {
        RestoreRecoveryPoint {
            thread: self.thread.clone(),
            turn: self.turn,
            scope: self.scope.clone(),
            restore: self.restore.clone(),
            digest: self.digest.clone(),
            include: Vec::new(),
        }
    }
}
