use super::{AgentEffect, AgentState, FocusTarget, FolderAction};
use crate::agent::types::{AgentCommand, AgentEvent, ThreadSummary};
use crowbar_protocol::lever::{
    ChooseForkCopy, CopyStart, CreateProjectCopy, ForkOrigin, ForkPoint, ForkThread, ProjectCopies, ProjectCopyStatus,
    ProjectSummary, TextSliceWire,
};
use std::path::Path;

#[derive(Clone, Debug)]
pub(crate) struct ForkFolders {
    thread: String,
    project: String,
    pub(crate) source: Option<String>,
    pub(crate) selected: Option<String>,
    pub(crate) copies: Vec<ProjectCopyStatus>,
    pub(crate) before: Option<String>,
    pub(crate) error: Option<String>,
    pending: Option<AgentCommand>,
}

impl ForkFolders {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn new(row: &ThreadSummary, projects: &[ProjectSummary]) -> Option<Self> {
        let origin = row.fork.as_ref()?;
        let project = row.project.as_ref()?;
        let source = projects
            .iter()
            .find(|p| p.id == *project)
            .and_then(|saved| {
                std::iter::once(&saved.primary)
                    .chain(&saved.folders)
                    .filter(|path| Path::new(&row.cwd).starts_with(path))
                    .max_by_key(|path| path.len())
                    .cloned()
            })
            .or_else(|| row.copy.as_ref().map(|copy| copy.copy_source.clone()));
        Some(Self {
            thread: row.thread.clone(),
            project: project.clone(),
            source,
            selected: origin.copy.clone(),
            copies: Vec::new(),
            before: None,
            error: None,
            pending: None,
        })
    }

    fn list(&self) -> AgentCommand {
        AgentCommand::ProjectCopies(ProjectCopies {
            project: self.project.clone(),
            id: None,
            before: self.before.clone(),
        })
    }

    fn choose(&self, copy: String, original: bool) -> AgentCommand {
        AgentCommand::ChooseForkCopy(ChooseForkCopy {
            thread: self.thread.clone(),
            project: self.project.clone(),
            copy,
            original,
        })
    }

    fn request(&mut self, command: AgentCommand, effects: &mut Vec<AgentEffect>) {
        self.error = None;
        self.pending = Some(command.clone());
        effects.push(AgentEffect::SendLeverCommand(command));
    }

    fn failed(&mut self, message: String) {
        self.pending = None;
        self.error = Some(message);
    }
}

#[derive(Debug)]
struct PendingFork {
    request: ForkThread,
    from: Option<String>,
    listed: bool,
    edit_draft: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PendingMessageAction {
    Copy,
    Edit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingMessageRead {
    thread: String,
    point: ForkPoint,
    action: PendingMessageAction,
}

#[derive(Debug)]
pub(super) struct ResolvedFork {
    pub(super) matched: bool,
    pub(super) open: bool,
    pub(super) edit_draft: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Forks {
    pending: Option<PendingFork>,
    folders: Option<ForkFolders>,
    pending_message: Option<PendingMessageRead>,
}

impl Forks {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn read_message(
        &mut self,
        thread: String,
        point: ForkPoint,
        offset: u64,
        action: PendingMessageAction,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.pending_message = Some(PendingMessageRead {
            thread: thread.clone(),
            point,
            action,
        });
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReadMessage {
            thread,
            turn: point.turn,
            offset,
        }));
    }

    pub(super) fn on_message_slice(
        &mut self,
        part: &TextSliceWire,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<(String, ForkPoint, PendingMessageAction)> {
        let matches = self
            .pending_message
            .as_ref()
            .is_some_and(|pending| pending.thread == part.thread && pending.point.turn == part.turn);
        if !matches {
            return None;
        }
        let Some(turn) = state.turns().iter().find(|t| t.turn == part.turn) else {
            self.pending_message = None;
            return None;
        };
        if let Some(offset) = turn.next_message_offset() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReadMessage {
                thread: part.thread.clone(),
                turn: part.turn,
                offset,
            }));
            return None;
        }
        let done = self.pending_message.take()?;
        Some((done.thread, done.point, done.action))
    }

    pub(super) fn begin(
        &mut self,
        request: ForkThread,
        edit_draft: Option<String>,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.pending = Some(PendingFork {
            request: request.clone(),
            from: state.thread().map(str::to_owned),
            listed: state.list_view(),
            edit_draft,
        });
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Fork(request)));
    }

    pub(super) fn resolved(&mut self, key: &str, origin: &ForkOrigin, state: &AgentState) -> ResolvedFork {
        let Some(pending) = self.pending.take_if(|p| p.request.key == key) else {
            return ResolvedFork {
                matched: false,
                open: false,
                edit_draft: None,
            };
        };
        let same_request = pending.request.thread == origin.thread
            && pending.request.point == Some(origin.point)
            && pending.request.before == origin.before;
        let open = same_request && pending.from.as_deref() == state.thread() && pending.listed == state.list_view();
        ResolvedFork {
            matched: same_request,
            open,
            edit_draft: same_request.then_some(pending.edit_draft).flatten(),
        }
    }

    pub(super) fn failed(&mut self, key: &str) -> bool {
        self.pending.take_if(|p| p.request.key == key).is_some()
    }

    pub(super) fn folders_for(&self, state: &AgentState) -> Option<&ForkFolders> {
        self.folders
            .as_ref()
            .filter(|f| !state.list_view() && Some(f.thread.as_str()) == state.thread())
    }

    pub(super) fn folder_action(
        &mut self,
        action: FolderAction,
        key: Option<String>,
        state: &AgentState,
        projects: &[ProjectSummary],
        effects: &mut Vec<AgentEffect>,
    ) {
        if self.folders.as_ref().is_some_and(ForkFolders::busy) {
            return;
        }
        if action == FolderAction::Close {
            self.folders = None;
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
            return;
        }
        if !state.connected() {
            return;
        }
        if action == FolderAction::Show {
            self.folders = state
                .threads()
                .iter()
                .find(|row| {
                    state.thread() == Some(&row.thread)
                        && row.fork.as_ref().is_some_and(|f| f.inherited_turns() == row.turns)
                })
                .and_then(|row| ForkFolders::new(row, projects));
            if self.folders.is_some() {
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
        }
        let Some(folder) = self
            .folders
            .as_mut()
            .filter(|f| Some(f.thread.as_str()) == state.thread())
        else {
            return;
        };
        let command = match action {
            FolderAction::Show | FolderAction::More => folder.list(),
            FolderAction::Create => {
                let (Some(key), Some(source)) = (key, folder.source.clone()) else {
                    return;
                };
                AgentCommand::CreateProjectCopy(CreateProjectCopy {
                    project: folder.project.clone(),
                    folder: Some(source),
                    key,
                    start: CopyStart::Current,
                    branch: None,
                    exclude: Vec::new(),
                })
            }
            FolderAction::Choose(id) => folder.choose(id, false),
            FolderAction::Original => {
                let Some(id) = folder.selected.clone() else { return };
                folder.choose(id, true)
            }
            FolderAction::Close => return,
        };
        folder.request(command, effects);
    }

    pub(super) fn on_event(&mut self, event: &AgentEvent, effects: &mut Vec<AgentEffect>) {
        if matches!(
            event,
            AgentEvent::Disconnected | AgentEvent::Error { request: None, .. }
        ) {
            self.pending_message = None;
        }
        if matches!(event, AgentEvent::Connected { .. })
            && let Some(pending) = &self.pending
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Fork(
                pending.request.clone(),
            )));
        }
        let Some(folder) = self.folders.as_mut() else { return };
        match (event, &folder.pending) {
            (AgentEvent::ProjectCopies { copies, before }, Some(AgentCommand::ProjectCopies(query))) => {
                if query.before.is_none() {
                    folder.copies.clear();
                }
                for row in copies.iter().filter(|row| row.copy.project == folder.project) {
                    if folder.selected.as_ref() == Some(&row.copy.id) {
                        folder.source = Some(row.copy.source.path.clone());
                    }
                    folder.copies.push(row.clone());
                }
                folder.before.clone_from(before);
                folder.pending = None;
            }
            (AgentEvent::ProjectCopy(copy), Some(AgentCommand::CreateProjectCopy(request)))
                if copy.project == request.project && copy.key == request.key =>
            {
                folder.request(folder.choose(copy.id.clone(), false), effects);
            }
            (AgentEvent::ForkFolder { thread, .. }, Some(AgentCommand::ChooseForkCopy(choice)))
                if thread == &choice.thread =>
            {
                self.folders = None;
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            (
                AgentEvent::Error {
                    message, request: None, ..
                },
                Some(_),
            ) => folder.failed(message.clone()),
            (AgentEvent::Disconnected, Some(_)) => {
                folder.failed("Connection lost. Check the selected folder before sending.".into());
            }
            _ => return,
        }
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
    }
}
