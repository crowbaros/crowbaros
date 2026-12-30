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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopyRetention {
    #[default]
    Forever,
    OneDay,
    SevenDays,
    ThirtyDays,
    NinetyDays,
}

impl CopyRetention {
    pub const ALL: [Self; 5] = [
        Self::Forever,
        Self::OneDay,
        Self::SevenDays,
        Self::ThirtyDays,
        Self::NinetyDays,
    ];

    pub fn is_forever(&self) -> bool {
        *self == Self::Forever
    }

    pub fn days(self) -> Option<i64> {
        match self {
            Self::Forever => None,
            Self::OneDay => Some(1),
            Self::SevenDays => Some(7),
            Self::ThirtyDays => Some(30),
            Self::NinetyDays => Some(90),
        }
    }

    pub fn expired(self, applied: i64, now: i64) -> bool {
        applied > 0 && now >= applied && self.days().is_some_and(|days| now - applied >= days * 86_400)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetCopyRetention {
    pub expected: CopyRetention,
    pub retention: CopyRetention,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyStorage {
    pub retention: CopyRetention,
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
        } else {
            "The project stays as it is. You can still read the threads, but you can’t continue them."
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

#[cfg(kani)]
mod proofs {
    use super::CopyRetention;

    /// Expiry requires a positive application time and the full chosen period.
    /// Forever never expires. All i64 timestamp pairs and all choices, with no
    /// assumptions, unwind bounds or stubs.
    #[kani::proof]
    fn copy_retention_never_expires_early_or_overflows() {
        let applied: i64 = kani::any();
        let now: i64 = kani::any();
        let (period, seconds) = match kani::any::<u8>() {
            1 => (CopyRetention::OneDay, 86_400),
            2 => (CopyRetention::SevenDays, 604_800),
            3 => (CopyRetention::ThirtyDays, 2_592_000),
            4 => (CopyRetention::NinetyDays, 7_776_000),
            _ => (CopyRetention::Forever, 0),
        };
        let due = i128::from(applied) + i128::from(seconds);
        assert_eq!(
            period.expired(applied, now),
            seconds > 0 && applied > 0 && i128::from(now) >= due
        );
    }
}
