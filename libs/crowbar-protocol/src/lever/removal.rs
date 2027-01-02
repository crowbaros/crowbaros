use super::copies::{CopyUser, ProjectCopy};
use super::words::on_one_line;
use serde::{Deserialize, Serialize};

pub const COPY_REMOVED: &str = "This copy was removed. Start a new thread in the project to continue.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ReviewCopies {
    Project {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
    },
    Copy {
        project: String,
        id: String,
    },
    Group {
        group: String,
    },
    Task {
        task: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveCopies {
    pub confirmation: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyReview {
    pub target: ReviewCopies,
    pub copies: Vec<ReviewedCopy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
    pub discard: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedCopy {
    pub copy: ProjectCopy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<super::copies::ChosenVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<CopyUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    pub work: CopyWork,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopyWork {
    #[default]
    Unchecked,
    Missing,
    Clean,
    Unique {
        edits: u64,
        paths: Vec<String>,
        commits: u64,
        revisions: Vec<String>,
    },
}

impl CopyWork {
    pub fn unique(&self) -> bool {
        matches!(self, Self::Unique { .. })
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Unchecked => "Lever couldn’t check for unique work.".into(),
            Self::Missing => "Folder already gone. Only the record will be cleared.".into(),
            Self::Clean => "No unique edits or commits.".into(),
            Self::Unique {
                edits,
                paths,
                commits,
                revisions,
            } => {
                let mut lines = Vec::new();
                for (count, examples, noun) in [(*edits, paths, "file"), (*commits, revisions, "commit")] {
                    if count > 0 {
                        let suffix = if count == 1 { "" } else { "s" };
                        let more = if count > examples.len() as u64 { ", …" } else { "" };
                        lines.push(format!("{count} unique {noun}{suffix} · {}{more}", examples.join(", ")));
                    }
                }
                lines.join("\n")
            }
        }
    }
}

fn size(bytes: u64) -> String {
    for (unit, name) in [
        (1_u64 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ] {
        if bytes >= unit {
            return format!("{:.1} {name}", bytes as f64 / unit as f64);
        }
    }
    format!("{bytes} B")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyStorage {
    pub bytes: u64,
    pub copies: u64,
    pub incomplete: bool,
    pub prepared: u64,
    pub review_updates: u64,
    pub removing: u64,
}

impl CopyStorage {
    pub fn size(&self) -> String {
        size(self.bytes)
    }
}

impl ReviewedCopy {
    pub fn owner(&self) -> String {
        self.used_by.as_ref().map_or_else(
            || "No thread".into(),
            |user| format!("{} ({})", on_one_line(&user.title), user.thread),
        )
    }

    pub fn size(&self) -> String {
        let Some(bytes) = self.bytes else {
            return "Size unknown".into();
        };
        size(bytes)
    }

    pub fn heading(&self) -> String {
        let chosen = if self.chosen.is_some() {
            "Chosen version · "
        } else {
            ""
        };
        format!("{chosen}{} · {}", self.owner(), self.size())
    }
}

const REMOVE_ONE: &str = "Remove this copy?";
const REMOVE_GROUP: &str = "Remove these copies?";
const DISCARD_WORK: &str = "Discard the unique work too?";

impl CopyReview {
    pub fn is_question(title: &str) -> bool {
        matches!(title, REMOVE_ONE | REMOVE_GROUP | DISCARD_WORK)
    }

    pub fn question(&self) -> &'static str {
        if self.discard {
            DISCARD_WORK
        } else if self.copies.len() == 1 {
            REMOVE_ONE
        } else {
            REMOVE_GROUP
        }
    }

    pub fn consequence(&self) -> &'static str {
        if self.discard {
            "These edits or commits will be lost. This can’t be undone."
        } else if self.copies.iter().any(|copy| copy.work.unique()) {
            "You’ll decide separately about unique work. Nothing goes until then."
        } else if self.copies.iter().any(|row| row.used_by.is_some()) {
            "The project stays as it is. You can still read the threads, but you can’t continue them."
        } else {
            "The project stays as it is. Removal can’t be undone."
        }
    }

    pub fn action(&self) -> &'static str {
        if self.discard {
            "Discard and remove"
        } else if self.copies.iter().any(|copy| copy.work.unique()) {
            "Review unique work"
        } else if self.copies.len() == 1 {
            "Remove copy"
        } else {
            "Remove copies"
        }
    }
}
