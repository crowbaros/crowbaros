use super::serde_helpers::is_false;
use super::words::{TurnState, on_one_line, valid_thread_id};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateProjectCopy {
    pub project: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default)]
    pub start: CopyStart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// The full ID of a commit to compare the copy with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_with: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopyStart {
    #[default]
    Current,
    Revision(String),
    Branch(String),
    RemoteDefault,
    RecoveryPoint(RecoveryStart),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryStart {
    pub thread: String,
    pub turn: u64,
}

impl RecoveryStart {
    pub fn valid(&self) -> bool {
        self.thread.len() <= 128 && valid_thread_id(&self.thread) && self.turn > 0 && i64::try_from(self.turn).is_ok()
    }

    pub fn describe(&self) -> String {
        format!("Before turn {} in {}", self.turn, on_one_line(&self.thread))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryChoice {
    pub point: RecoveryStart,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseForkCopy {
    pub thread: String,
    pub project: String,
    pub copy: String,
    #[serde(default)]
    pub original: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectCopies {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelProjectCopy {
    pub project: String,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCopy {
    pub id: String,
    pub project: String,
    pub key: String,
    pub source: CopyFolder,
    /// The folders the work was given in on its way here, the first giver's
    /// first and the last giver's last. A copy the person makes has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<CopyFolder>,
    pub working: CopyFolder,
    pub start: CopyStart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<CopyGit>,
    pub created_at: i64,
    pub files: u64,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requested_exclusions: Vec<String>,
    pub exclusions: Vec<CopyExclusions>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyFolder {
    pub path: String,
    pub identity: String,
}

/// The common starting files and the person's decision about this copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alternative {
    pub project: String,
    pub source_identity: String,
    pub working_identity: String,
    pub basis: String,
    pub observed: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_revision: Option<String>,
    pub decision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<ChosenVersion>,
}

/// A selection for later integration. No files change when it is recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenVersion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_revision: Option<u64>,
    pub turn: u64,
    pub outcome: TurnState,
    pub revision: String,
    pub at: i64,
}

impl CopyFolder {
    /// Whether this is the folder with `identity` at `path`.
    pub fn is(&self, path: &str, identity: &str) -> bool {
        self.path == path && self.identity == identity
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyGit {
    pub branch: String,
    pub source_branch: Option<String>,
    pub source_revision: Option<String>,
    pub base_revision: Option<String>,
    /// The last assignment's starting commit in this copy, named by refs/lever-previous after an update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_revision: Option<String>,
    /// Lever’s snapshot of the starting files when they differed from the base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_revision: Option<String>,
    /// The commit to compare with, which `refs/lever-base` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compared: Option<ComparedCommit>,
}

/// A commit the copy holds beside its own, to compare with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComparedCommit {
    pub source_revision: String,
    /// Its ID in the copy. It differs when the copy leaves some of its files out.
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyExclusions {
    pub reason: CopyExclusion,
    pub count: u64,
    pub examples: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopyExclusion {
    Sensitive,
    Generated,
    Requested,
    GitMetadata,
    Ignored,
    Link,
    Special,
    Submodule,
    /// An edit to a committed file with a sensitive name. The copy has the
    /// file as it was committed.
    SensitiveEdit,
    /// A file the copy has and its `refs/lever-start` does not.
    Uncompared,
    NotKept,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCopyStatus {
    pub copy: ProjectCopy,
    pub source_available: bool,
    pub working_available: bool,
    /// The thread that works in this copy. Another one cannot start there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<CopyUser>,
    /// Whether another caller's launch, or setup that has not finished, holds
    /// this copy.
    #[serde(default, skip_serializing_if = "is_false")]
    pub held: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyUser {
    pub thread: String,
    pub title: String,
}

impl ProjectCopyStatus {
    /// Why a thread cannot start in this copy, or none when it can.
    pub fn unavailable(&self) -> Option<String> {
        if !self.working_available {
            Some("The copy's folder is missing or was replaced.".into())
        } else if !self.source_available {
            Some("The folder it was copied from is missing or was replaced.".into())
        } else if let Some(user) = &self.used_by {
            Some(format!("“{}” works here.", on_one_line(&user.title)))
        } else if self.held {
            Some("A launch or its setup has not finished here.".into())
        } else {
            None
        }
    }
}

/// Asks about a project's folder before a new thread starts there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckWorkFolder {
    pub project: String,
    /// One of the project's folders, or none for its primary folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The request ID of the person's launch that the answer is for, to learn
    /// whether it is a retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// What an earlier launch with the same request ID left. It decides where a
/// retry goes, whatever the project starts with now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EarlierLaunch {
    /// A copy was made under that ID first. The launch goes there.
    Copy,
    /// Lever has the launch as it was sent. Sending the same one again returns
    /// its thread.
    Sent,
}

/// What a new thread finds in a project's folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkFolder {
    pub project: String,
    pub folder: String,
    /// Whether the project asks for a separate copy unless told otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub copy_by_default: bool,
    /// What an earlier launch with the asked request ID left, or none when
    /// the ID is new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<EarlierLaunch>,
    /// What a copy can start from, or none when the folder is not the root of
    /// a Git repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitStarts>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery_points: Vec<RecoveryChoice>,
    /// The project's actions that a launch runs in a new copy. A copy made on
    /// its own leaves them to the person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup: Vec<String>,
    /// Threads at work now that can change files here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writers: Vec<FolderWriter>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStarts {
    /// The branch in use, or none when the folder is on a commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Whether there is a commit to start from.
    pub committed: bool,
    /// Local branches by name.
    pub branches: Vec<String>,
    /// The default branch of `origin` as it was last fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_default: Option<String>,
}

/// A thread at work in a folder and the files Lever knows of. Commands can
/// change others that no harness reports.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderWriter {
    pub thread: String,
    pub title: String,
    /// Some of the files it changed or was given, from the folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    pub count: u32,
    /// Whether it works in a folder that contains this one.
    #[serde(default, skip_serializing_if = "is_false")]
    pub around: bool,
}

impl FolderWriter {
    /// How many files a writer names at most.
    pub const NAMED: usize = 8;

    /// One sentence that says who works here, and what is not known.
    pub fn notice(&self) -> String {
        let title = on_one_line(&self.title);
        let Some(first) = self.files.first() else {
            let place = if self.around {
                "in a folder that contains this one"
            } else {
                "here"
            };
            return format!("“{title}” is working {place}. Lever can’t tell which files it will change.");
        };
        let first = on_one_line(first);
        let files = match self.count {
            0 | 1 => first,
            2 => format!("{first} and 1 other file"),
            n => format!("{first} and {} other files", n - 1),
        };
        format!("“{title}” is working here on {files}. Lever can’t tell what else it will change.")
    }
}

impl WorkFolder {
    /// How many others can change this folder, where there is no room for more.
    pub fn others_counted(&self) -> Option<String> {
        let who = match self.writers.len() {
            0 => return None,
            1 => "1 other thread".to_owned(),
            n => format!("{n} other threads"),
        };
        Some(format!(
            "{who} can change files here now. Lever can’t tell whether your edits will meet."
        ))
    }

    /// Who else can change this folder now, or none when nobody can.
    pub fn others(&self) -> Option<String> {
        match self.writers.as_slice() {
            [] => None,
            [one] => Some(one.notice()),
            [first, rest @ ..] => {
                let others = match rest.len() {
                    1 => "1 other thread".to_owned(),
                    n => format!("{n} other threads"),
                };
                Some(format!("{} {others} can change files here too.", first.notice()))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadCopy {
    pub copy_id: String,
    pub copy_path: String,
    pub copy_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_recovery: Option<Box<RecoveryStart>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_branch: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub copy_removed: bool,
}

impl CopyExclusion {
    /// What these items are, for `count` of them.
    pub fn describe(self, count: u64) -> &'static str {
        match (self, count) {
            (Self::Sensitive, 1) => "item with a sensitive name",
            (Self::Sensitive, _) => "items with sensitive names",
            (Self::Generated, 1) => "generated item",
            (Self::Generated, _) => "generated items",
            (Self::Requested, 1) => "item you left out",
            (Self::Requested, _) => "items you left out",
            (Self::GitMetadata, 1) => "Git folder",
            (Self::GitMetadata, _) => "Git folders",
            (Self::Ignored, 1) => "ignored item",
            (Self::Ignored, _) => "ignored items",
            (Self::Link, 1) => "link",
            (Self::Link, _) => "links",
            (Self::Special, 1) => "special file",
            (Self::Special, _) => "special files",
            (Self::Submodule, 1) => "submodule",
            (Self::Submodule, _) => "submodules",
            (Self::SensitiveEdit, 1) => "edit to a committed file with a sensitive name",
            (Self::SensitiveEdit, _) => "edits to committed files with sensitive names",
            (Self::Uncompared, 1) => "file too large to compare",
            (Self::Uncompared, _) => "files too large to compare",
            (Self::NotKept, 1) => "item outside the recovery point",
            (Self::NotKept, _) => "items outside the recovery point",
        }
    }
}

impl CopyExclusions {
    /// One line that counts the items and names some of them.
    pub fn line(&self) -> String {
        let mut line = format!("{} {}", self.count, self.reason.describe(self.count));
        if !self.examples.is_empty() {
            let names: Vec<_> = self.examples.iter().map(|name| on_one_line(name)).collect();
            let more = if self.count > names.len() as u64 { ", …" } else { "" };
            line = format!("{line} ({}{more})", names.join(", "));
        }
        line
    }
}

impl ProjectCopy {
    /// Each kind of item the copy does not have. A copy of a repository has a
    /// Git folder of its own in place of the original's.
    pub fn left_out(&self) -> impl Iterator<Item = String> {
        self.exclusions.iter().filter_map(|excluded| {
            let mut excluded = excluded.clone();
            let own = |name: &String| self.git.is_some() && name == ".git";
            if excluded.reason == CopyExclusion::GitMetadata && excluded.examples.iter().any(own) {
                excluded.examples.retain(|name| !own(name));
                excluded.count = excluded.count.saturating_sub(1);
            }
            (excluded.count > 0).then(|| excluded.line())
        })
    }
}

impl CopyStart {
    /// The files a copy starts with, as the person would name them.
    pub fn describe(&self) -> String {
        match self {
            Self::Current => "Current work".into(),
            Self::Revision(id) if id == "HEAD" => "Last commit".into(),
            Self::Revision(id) => format!("Commit {}", on_one_line(id)),
            Self::Branch(name) => format!("Branch {}", on_one_line(name)),
            Self::RemoteDefault => "Default branch of origin, as last fetched".into(),
            Self::RecoveryPoint(point) => point.describe(),
        }
    }
}

impl From<&ProjectCopy> for ThreadCopy {
    fn from(copy: &ProjectCopy) -> Self {
        Self {
            copy_removed: false,
            copy_id: copy.id.clone(),
            copy_path: copy.working.path.clone(),
            copy_source: copy.source.path.clone(),
            copy_recovery: match &copy.start {
                CopyStart::RecoveryPoint(point) => Some(Box::new(point.clone())),
                _ => None,
            },
            copy_branch: copy.git.as_ref().map(|git| git.branch.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer(title: &str, files: &[&str], count: u32) -> FolderWriter {
        FolderWriter {
            thread: "t-one".into(),
            title: title.into(),
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            count,
            around: false,
        }
    }

    #[test]
    fn a_folder_says_who_works_there_on_one_line_and_that_more_may_change() {
        let mut folder = WorkFolder {
            project: "p-book".into(),
            folder: "/work/book".into(),
            copy_by_default: false,
            earlier: None,
            git: None,
            recovery_points: Vec::new(),
            setup: Vec::new(),
            writers: Vec::new(),
        };
        assert_eq!((folder.others(), folder.others_counted()), (None, None));
        for (files, count, says) in [
            (
                &[][..],
                0,
                "“Fix it” is working here. Lever can’t tell which files it will change.",
            ),
            (
                &["one.md"],
                1,
                "“Fix it” is working here on one.md. Lever can’t tell what else it will change.",
            ),
            (
                &["one.md", "two.md"],
                9,
                "“Fix it” is working here on one.md and 8 other files. Lever can’t tell what else it will change.",
            ),
        ] {
            folder.writers = vec![writer("Fix it", files, count)];
            assert_eq!(folder.others().as_deref(), Some(says));
        }
        folder.writers[0] = FolderWriter {
            around: true,
            ..writer("Fix it", &[], 0)
        };
        let says =
            "“Fix it” is working in a folder that contains this one. Lever can’t tell which files it will change.";
        assert_eq!(folder.others().as_deref(), Some(says));
        for others in 1..4 {
            folder.writers.push(writer("a\nb\u{1b}", &["c\td"], 1));
            let says = folder.others().unwrap();
            assert!(says.contains(&format!("{others} other thread")), "{says}");
            assert!(!says.contains(char::is_control), "{says:?}");
            assert!(folder.others_counted().unwrap().starts_with(&(others + 1).to_string()));
        }
    }

    #[test]
    fn a_line_counts_what_a_copy_leaves_out_and_says_when_it_names_only_some() {
        let left = |reason, count, examples: &[&str]| {
            CopyExclusions {
                reason,
                count,
                examples: examples.iter().map(|name| (*name).to_owned()).collect(),
            }
            .line()
        };
        assert_eq!(
            left(CopyExclusion::Sensitive, 1, &[".env"]),
            "1 item with a sensitive name (.env)"
        );
        assert_eq!(
            left(CopyExclusion::Generated, 5, &["a", "b"]),
            "5 generated items (a, b, …)"
        );
        assert_eq!(left(CopyExclusion::Link, 2, &[]), "2 links");
    }

    #[test]
    fn a_copy_of_a_repository_names_only_the_git_folders_inside_it() {
        let folder = |path: &str| CopyFolder {
            path: path.into(),
            identity: path.into(),
        };
        let mut copy = ProjectCopy {
            id: "c-one".into(),
            project: "p-book".into(),
            key: "draft".into(),
            source: folder("/work/book"),
            from: Vec::new(),
            working: folder("/copies/c-one"),
            start: CopyStart::Current,
            git: Some(CopyGit {
                branch: "lever/c-one".into(),
                source_branch: None,
                source_revision: None,
                base_revision: None,
                previous_revision: None,
                start_revision: None,
                compared: None,
            }),
            created_at: 1,
            files: 1,
            bytes: 1,
            requested_exclusions: Vec::new(),
            exclusions: vec![CopyExclusions {
                reason: CopyExclusion::GitMetadata,
                count: 1,
                examples: vec![".git".into()],
            }],
        };
        assert_eq!(copy.left_out().count(), 0);
        copy.exclusions[0].count = 2;
        copy.exclusions[0].examples.push("vendor/.git".into());
        assert_eq!(copy.left_out().collect::<Vec<_>>(), ["1 Git folder (vendor/.git)"]);
        copy.git = None;
        assert_eq!(
            copy.left_out().collect::<Vec<_>>(),
            ["2 Git folders (.git, vendor/.git)"]
        );
    }
}
