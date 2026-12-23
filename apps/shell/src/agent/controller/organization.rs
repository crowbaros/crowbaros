use super::types::DiscardedDraft;
use super::{AgentState, ProjectFormState, ProjectOrder};
use crate::agent::types::AgentEvent;
use crowbar_protocol::lever::{ProjectSummary, UpdateProject};

#[derive(Debug)]
pub(super) enum Undo {
    Finish {
        thread: String,
        turns: u64,
        finished: bool,
    },
    ArchiveThread(String),
    ArchiveProject {
        project: String,
        archive: String,
    },
    RemoveProject(Box<ProjectSummary>),
    Rename {
        thread: String,
        previous: String,
        title: String,
    },
    Label {
        expected: Box<ProjectSummary>,
        restore: Box<UpdateProject>,
    },
    Order(Box<ProjectOrder>),
    Discard(Box<DiscardedDraft>),
}

impl Undo {
    pub(super) fn label_change(project: &ProjectSummary, change: &UpdateProject) -> Option<Self> {
        let mut expected = Box::new(project.clone());
        let mut restore = Box::new(UpdateProject {
            project: project.id.clone(),
            ..Default::default()
        });
        if let Some(name) = change.name.as_ref() {
            restore.name = Some(std::mem::replace(&mut expected.name, name.clone()));
        }
        if let Some(icon) = change.icon.as_ref() {
            restore.icon = Some(std::mem::replace(&mut expected.icon, icon.clone()));
        }
        if let Some(pinned) = change.pinned {
            restore.pinned = Some(std::mem::replace(&mut expected.pinned, pinned));
        }
        (*expected != *project).then_some(Self::Label { expected, restore })
    }

    fn current(&self, state: &AgentState, projects: &ProjectFormState) -> bool {
        let row = |id: &str| state.threads().iter().find(|t| t.thread == id);
        match self {
            Self::Finish {
                thread,
                turns,
                finished,
            } => row(thread).is_some_and(|t| {
                !t.archived && !t.working && !t.waiting && !t.queued && t.turns == *turns && t.finished == *finished
            }),
            Self::ArchiveThread(id) => row(id).is_some_and(|t| t.archived && !projects.thread_in_archive(t)),
            Self::ArchiveProject { project, archive } => projects
                .archived(project)
                .is_some_and(|p| p.archive.as_ref() == Some(archive)),
            Self::RemoveProject(project) => projects.hidden.iter().any(|p| p == project.as_ref()),
            Self::Rename { thread, title, .. } => row(thread).is_some_and(|t| !t.archived && t.title == *title),
            Self::Label { expected, .. } => projects.get(&expected.id) == Some(expected),
            Self::Order(order) => order.applies(&projects.saved),
            Self::Discard(_) => true,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Finish { finished: true, .. } => "Thread finished",
            Self::Finish { finished: false, .. } => "Thread active",
            Self::ArchiveThread(_) => "Thread archived. Undo keeps work stopped.",
            Self::ArchiveProject { .. } => "Project archived. Undo keeps work stopped.",
            Self::RemoveProject(_) => "Project removed from Lever",
            Self::Rename { .. } => "Thread renamed",
            Self::Label { restore, .. } if restore.name.is_some() => "Project renamed",
            Self::Label { restore, .. } if restore.icon.is_some() => "Project icon changed",
            Self::Label { restore, .. } if restore.pinned == Some(false) => "Project pinned",
            Self::Label { .. } => "Project unpinned",
            Self::Order(_) => "Project order changed",
            Self::Discard(_) => "Draft discarded",
        }
    }
}

#[derive(Default, Debug)]
pub(super) struct Organization {
    pending: Option<Undo>,
    saved: Option<Undo>,
}

impl Organization {
    pub(super) fn pending(&mut self, change: Undo) {
        self.pending = Some(change);
        self.saved = None;
    }

    pub(super) fn remember(&mut self, change: Undo) {
        self.saved = Some(change);
        self.pending = None;
    }

    pub(super) fn dismiss(&mut self) {
        self.saved = None;
        self.pending = None;
    }

    pub(super) fn observe(&mut self, event: &AgentEvent) {
        if matches!(event, AgentEvent::Disconnected) {
            self.pending = None;
            if !matches!(self.saved, Some(Undo::Order(_) | Undo::Discard(_))) {
                self.saved = None;
            }
            return;
        }
        let Some(pending) = &mut self.pending else { return };
        let accepted = match (pending, event) {
            (
                Undo::Finish {
                    thread,
                    turns,
                    finished,
                },
                AgentEvent::ThreadFinished {
                    thread: id,
                    turns: n,
                    finished: value,
                },
            ) => thread == id && turns == n && finished == value,
            (
                Undo::ArchiveThread(id),
                AgentEvent::Lifecycle {
                    thread,
                    deleted: false,
                    announced: false,
                    ..
                },
            ) => id == thread,
            (Undo::RemoveProject(project), AgentEvent::Projects(hidden, ..)) => hidden.contains(project),
            (
                Undo::Rename { thread, title, .. },
                AgentEvent::ThreadUpdated {
                    thread: id,
                    title: Some(name),
                    ..
                },
            ) => id == thread && name == title,
            (
                Undo::Rename { thread, title, .. },
                AgentEvent::Threads { threads, .. } | AgentEvent::ThreadChanges { threads, .. },
            ) => threads.iter().any(|row| row.thread == *thread && row.title == *title),
            (Undo::Label { restore, .. }, AgentEvent::ProjectUpdated { project, revision })
                if &restore.project == project =>
            {
                restore.expected_revision = Some(revision.clone());
                true
            }
            (
                _,
                AgentEvent::Error { request: None, .. } | AgentEvent::RowRefused { .. } | AgentEvent::EndRefused { .. },
            ) => {
                self.pending = None;
                return;
            }
            _ => false,
        };
        if accepted {
            self.saved = self.pending.take();
        }
    }

    pub(super) fn label(&self, state: &AgentState, projects: &ProjectFormState) -> Option<&'static str> {
        self.saved
            .as_ref()
            .filter(|undo| undo.current(state, projects))
            .map(Undo::label)
    }

    pub(super) fn take(&mut self, state: &AgentState, projects: &ProjectFormState) -> Option<Undo> {
        self.saved.take().filter(|undo| undo.current(state, projects))
    }
}
