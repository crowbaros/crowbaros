// SPDX-License-Identifier: MIT
use super::*;
use crowbar_protocol::lever::{TaskSummary, ThreadCopy, ThreadSummary};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorksIn<'a> {
    SystemCopy(&'a crowbar_protocol::lever::TaskSystemCopy),
    Project(&'a str),
    ParentsCopy(&'a ThreadCopy),
    OwnCopy {
        made: Option<&'a ThreadCopy>,
        why: Option<&'a str>,
    },
}

impl<'a> WorksIn<'a> {
    pub(super) fn of_task(controller: &'a AgentRenderSnapshot, task: &'a TaskSummary, parent: &str) -> Option<Self> {
        if let Some(copy) = task.system_copy.as_deref() {
            return Some(Self::SystemCopy(copy));
        }
        if let Some(copy) = task.copy.as_deref() {
            return Some(Self::OwnCopy {
                made: copy.made.as_ref(),
                why: copy.why.as_deref(),
            });
        }
        let thread = task.child.as_ref().map_or(parent, |child| &child.thread);
        Self::shared(
            controller,
            controller.state.threads().iter().find(|row| row.thread == thread)?,
        )
    }

    pub(super) fn of_open_child(controller: &'a AgentRenderSnapshot) -> Option<Self> {
        let state = &controller.state;
        let parent = state.task_parent()?;
        if let Some(copy) = parent.system_copy.as_deref() {
            return Some(Self::SystemCopy(copy));
        }
        let row = state.open_thread_summary()?;
        match row.copy.as_deref() {
            Some(copy) => Some(Self::OwnCopy {
                made: Some(copy),
                why: None,
            }),
            None => Self::shared(controller, row),
        }
    }

    fn shared(controller: &'a AgentRenderSnapshot, row: &'a ThreadSummary) -> Option<Self> {
        let holds = |folder: &String| !folder.is_empty() && Path::new(&row.cwd).starts_with(folder);
        let mut copies = controller.state.threads().iter().filter_map(|row| row.copy.as_deref());
        if let Some(copy) = copies.find(|copy| holds(&copy.copy_path)) {
            return Some(Self::ParentsCopy(copy));
        }
        let project = controller.project.recoverable(row.project.as_deref()?)?;
        std::iter::once(&project.primary)
            .chain(&project.folders)
            .any(holds)
            .then_some(Self::Project(&row.cwd))
    }

    pub(super) fn is_copy(self) -> bool {
        !matches!(self, Self::Project(_))
    }

    fn removed(self) -> bool {
        match self {
            Self::ParentsCopy(copy) | Self::OwnCopy { made: Some(copy), .. } => copy.copy_removed,
            _ => false,
        }
    }

    pub(super) fn label(self) -> &'static str {
        if self.removed() {
            return "Copy removed";
        }
        match self {
            Self::SystemCopy(..) => "System copy",
            Self::Project(_) => "Project folder",
            Self::ParentsCopy(_) => "Parent’s copy",
            Self::OwnCopy { .. } => "Own copy",
        }
    }

    pub(super) fn glyph(self) -> &'static str {
        if self.is_copy() { "copy" } else { "folder" }
    }

    pub(super) fn reads(self) -> &'static str {
        if self.removed() {
            return crowbar_protocol::lever::COPY_REMOVED;
        }
        match self {
            Self::SystemCopy(..) => crowbar_protocol::lever::TaskSystemCopy::SCOPE,
            Self::Project(_) => "Reads the project folder.",
            Self::ParentsCopy(_) => "Reads its parent’s copy.",
            Self::OwnCopy { .. } => "Reads its own copy.",
        }
    }

    pub(super) fn details(self, home: Option<&str>) -> String {
        if self.removed() {
            return crowbar_protocol::lever::COPY_REMOVED.into();
        }
        let (whose, made, why) = match self {
            Self::SystemCopy(copy) => return copy.details().join("\n"),
            Self::Project(folder) => {
                return format!("Works in the project folder.\n{}", display_folder_path(folder, home));
            }
            Self::ParentsCopy(copy) => ("its parent’s copy", Some(copy), None),
            Self::OwnCopy { made, why } => ("its own copy", made, why),
        };
        let mut lines = match made {
            Some(copy) => {
                let source = display_folder_path(&copy.copy_source, home);
                let path = display_folder_path(&copy.copy_path, home);
                let mut lines = vec![format!("Works in {whose} of {source}."), path];
                lines.extend(
                    copy.copy_recovery
                        .as_deref()
                        .map(crowbar_protocol::lever::RecoveryStart::describe),
                );
                lines.extend(copy.copy_branch.as_ref().map(|branch| format!("Branch {branch}")));
                lines
            }
            None => vec![format!("Works in {whose}, made when it starts.")],
        };
        lines.extend(why.map(str::to_owned));
        lines.join("\n")
    }
}
