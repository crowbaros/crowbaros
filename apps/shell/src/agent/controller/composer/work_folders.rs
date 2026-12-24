// SPDX-License-Identifier: MIT
use super::{AgentEffect, AgentState, Composer, DraftPlace, DraftWorkspace};
use crate::agent::controller::{FocusTarget, FolderAction, ProjectFormState};
use crate::agent::types::{AgentCommand, AgentEvent, ThreadSummary};
use crowbar_protocol::lever::{
    CancelProjectCopy, CheckWorkFolder, ChooseForkCopy, CopyStart, CreateProjectCopy, ProjectCopies, ProjectCopy,
    ProjectCopyStatus, WorkFolder,
};
use std::collections::HashMap;
use std::path::Path;

const CANCELLED: &str = "You cancelled the copy. Nothing was sent.";

/// The folder or copy that the draft in front will work in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkPlace {
    pub(crate) workspace: DraftWorkspace,
    /// Whether the project asks for a copy and the person has yet to choose.
    pub(crate) undecided: bool,
    pub(crate) others: Option<String>,
    pub(crate) setup: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Owner {
    Fork(String),
    Draft(String),
}

/// The choice between a project's folder, a new copy and the copies there are.
#[derive(Clone, Debug)]
pub(crate) struct FolderPicker {
    owner: Owner,
    project: String,
    pub(crate) roots: Vec<String>,
    pub(crate) source: Option<String>,
    pub(crate) selected: Option<String>,
    pub(crate) in_folder: bool,
    pub(crate) folder: Option<Box<WorkFolder>>,
    pub(crate) copies: Vec<ProjectCopyStatus>,
    pub(crate) before: Option<String>,
    pub(crate) all_branches: bool,
    pub(crate) error: Option<String>,
    pending: Option<AgentCommand>,
}

impl FolderPicker {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn copying(&self) -> bool {
        matches!(self.pending, Some(AgentCommand::CreateProjectCopy(_)))
    }

    pub(crate) fn for_draft(&self) -> bool {
        matches!(self.owner, Owner::Draft(_))
    }

    fn new(owner: Owner, project: String, source: Option<String>, selected: Option<String>) -> Self {
        Self {
            owner,
            project,
            roots: Vec::new(),
            source,
            in_folder: selected.is_none(),
            selected,
            folder: None,
            copies: Vec::new(),
            before: None,
            all_branches: false,
            error: None,
            pending: None,
        }
    }

    fn for_fork(row: &ThreadSummary, projects: &ProjectFormState) -> Option<Self> {
        let origin = row.fork.as_ref()?;
        let project = row.project.as_ref()?;
        let source = projects
            .recoverable(project)
            .and_then(|saved| {
                std::iter::once(&saved.primary)
                    .chain(&saved.folders)
                    .filter(|path| Path::new(&row.cwd).starts_with(path))
                    .max_by_key(|path| path.len())
                    .cloned()
            })
            .or_else(|| row.copy.as_ref().map(|copy| copy.copy_source.clone()));
        Some(Self::new(
            Owner::Fork(row.thread.clone()),
            project.clone(),
            source,
            origin.copy.clone(),
        ))
    }

    fn list(&self) -> AgentCommand {
        AgentCommand::ProjectCopies(ProjectCopies {
            project: self.project.clone(),
            id: None,
            before: self.before.clone(),
        })
    }

    fn choose(&self, copy: String, original: bool) -> Option<AgentCommand> {
        let Owner::Fork(thread) = &self.owner else {
            return None;
        };
        Some(AgentCommand::ChooseForkCopy(ChooseForkCopy {
            thread: thread.clone(),
            project: self.project.clone(),
            copy,
            original,
        }))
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

/// What the drawer last asked Lever about a folder. The threads at work are
/// part of the question, so it is asked again when they change.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Question {
    request: CheckWorkFolder,
    working: Vec<(String, u64)>,
}

/// What a choice of folder reads and changes in the drawer.
pub(in crate::agent::controller) struct Desk<'a> {
    pub(in crate::agent::controller) state: &'a mut AgentState,
    pub(in crate::agent::controller) project: &'a ProjectFormState,
    /// Whether the draft in front can still go elsewhere.
    pub(in crate::agent::controller) movable: bool,
}

#[derive(Debug, Default)]
pub(in crate::agent::controller) struct WorkFolders {
    picker: Option<FolderPicker>,
    asked: Option<Question>,
    known: Option<Box<WorkFolder>>,
    /// Copies in preparation, by request key, and the project of each.
    copying: HashMap<String, String>,
    /// What each copy seen here leaves out, by ID.
    left_out: HashMap<String, Vec<String>>,
}

impl WorkFolders {
    fn remember(&mut self, copy: &ProjectCopy) {
        self.left_out.insert(copy.id.clone(), copy.left_out().collect());
    }

    fn known_for(&self, project: &str, folder: &str) -> Option<&WorkFolder> {
        self.known
            .as_deref()
            .filter(|known| known.project == project && known.folder == folder)
    }
}

impl Composer {
    pub(in crate::agent::controller) fn folder_picker(&self, state: &AgentState) -> Option<&FolderPicker> {
        let key = self.active_key(state);
        self.folders.picker.as_ref().filter(|picker| {
            !state.list_view()
                && match &picker.owner {
                    Owner::Fork(thread) => state.thread() == Some(thread),
                    Owner::Draft(draft) => state.thread().is_none() && *draft == key,
                }
        })
    }

    /// What the copy of the fork in front leaves out, when that is known here.
    pub(in crate::agent::controller) fn fork_left_out(&self, state: &AgentState) -> Option<String> {
        let copy = state.open_thread_summary()?.fork.as_ref()?.copy.as_ref()?;
        let left = self.folders.left_out.get(copy)?;
        Some(left_out(left))
    }

    /// Where the draft in front works. A draft outside projects, a Side and a
    /// thread have no such choice.
    pub(in crate::agent::controller) fn work_place(&self, state: &AgentState) -> Option<WorkPlace> {
        if state.thread().is_some() || state.list_view() || state.in_side() {
            return None;
        }
        let project = state.draft_project()?;
        let chosen = self.workspace(state);
        let workspace = chosen.cloned().unwrap_or_else(|| DraftWorkspace {
            project: project.id.clone(),
            folder: project.primary.clone(),
            place: DraftPlace::Folder,
        });
        let known = self.folders.known_for(&workspace.project, &workspace.folder);
        Some(WorkPlace {
            undecided: chosen.is_none() && known.is_some_and(|known| known.copy_by_default),
            others: known.and_then(WorkFolder::others),
            setup: known.map(|known| known.setup.clone()).unwrap_or_default(),
            workspace,
        })
    }

    pub(in crate::agent::controller) fn folder_act(
        &mut self,
        action: FolderAction,
        desk: &mut Desk<'_>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        match action {
            FolderAction::Close => {
                if self.folders.picker.as_ref().is_some_and(FolderPicker::busy) {
                    return false;
                }
                self.folders.picker = None;
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                return true;
            }
            FolderAction::Cancel => return self.cancel_copy(desk, effects),
            _ if !desk.state.connected() || self.folders.picker.as_ref().is_some_and(FolderPicker::busy) => {
                return false;
            }
            FolderAction::Show | FolderAction::ShowFork => return self.show_folders(desk, effects),
            FolderAction::Retry => {
                let Some(workspace) = self.workspace(desk.state).cloned() else {
                    return false;
                };
                let DraftPlace::Failed { request, .. } = workspace.place else {
                    return false;
                };
                self.start_copy(request, desk, effects);
                return true;
            }
            FolderAction::Create(start) => return self.create_copy(start, desk, effects),
            _ => {}
        }
        let Some(mut picker) = self.folder_picker(desk.state).cloned() else {
            return false;
        };
        match action {
            FolderAction::More => {
                let command = picker.list();
                picker.request(command, effects);
            }
            FolderAction::Branches => picker.all_branches = true,
            FolderAction::Root(folder) => {
                if !picker.roots.contains(&folder) || picker.source.as_ref() == Some(&folder) {
                    return false;
                }
                picker.source = Some(folder);
                picker.folder = None;
                picker.all_branches = false;
                let chosen = self.workspace(desk.state);
                picker.in_folder = chosen.is_some_and(|chosen| {
                    chosen.place == DraftPlace::Folder && Some(&chosen.folder) == picker.source.as_ref()
                });
            }
            FolderAction::Folder => match picker.owner {
                Owner::Fork(_) => {
                    let Some(command) = picker.selected.clone().and_then(|id| picker.choose(id, true)) else {
                        return false;
                    };
                    picker.request(command, effects);
                }
                Owner::Draft(_) => {
                    let Some(folder) = picker.source.clone() else {
                        return false;
                    };
                    self.settle_folder(
                        desk,
                        DraftWorkspace {
                            project: picker.project,
                            folder,
                            place: DraftPlace::Folder,
                        },
                        effects,
                    );
                    return true;
                }
            },
            FolderAction::Choose(id) => {
                let Some(row) = picker.copies.iter().find(|row| row.copy.id == id) else {
                    return false;
                };
                if row.unavailable().is_some() {
                    return false;
                }
                if let Some(command) = picker.choose(id, false) {
                    picker.request(command, effects);
                } else {
                    let copy = row.copy.clone();
                    self.settle_folder(
                        desk,
                        DraftWorkspace {
                            project: picker.project,
                            folder: copy.source.path.clone(),
                            place: DraftPlace::Copy(Box::new(copy)),
                        },
                        effects,
                    );
                    return true;
                }
            }
            _ => return false,
        }
        self.folders.picker = Some(picker);
        true
    }

    fn show_folders(&mut self, desk: &mut Desk<'_>, effects: &mut Vec<AgentEffect>) -> bool {
        let picker = if let Some(place) = self.work_place(desk.state) {
            let selected = match &place.workspace.place {
                DraftPlace::Copy(copy) => Some(copy.id.clone()),
                _ => None,
            };
            let project = desk
                .state
                .draft_project()
                .and_then(|draft| desk.project.destination(draft));
            let Some(project) = project.filter(|_| desk.movable) else {
                return false;
            };
            let roots = std::iter::once(&project.primary)
                .chain(&project.folders)
                .cloned()
                .collect();
            let in_folder = place.workspace.place == DraftPlace::Folder && !place.undecided;
            let id = project.id.clone();
            let key = self.keep_draft_id();
            let mut picker = FolderPicker::new(Owner::Draft(key), id, Some(place.workspace.folder), selected);
            picker.roots = roots;
            picker.in_folder = in_folder;
            Some(picker)
        } else {
            desk.state
                .threads()
                .iter()
                .find(|row| {
                    desk.state.thread() == Some(&row.thread)
                        && row.fork.as_ref().is_some_and(|f| f.inherited_turns() == row.turns)
                })
                .and_then(|row| FolderPicker::for_fork(row, &desk.project))
        };
        let Some(mut picker) = picker else { return false };
        let command = picker.list();
        picker.request(command, effects);
        self.folders.picker = Some(picker);
        self.folders.asked = None;
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
        true
    }

    fn settle_folder(&mut self, desk: &mut Desk<'_>, workspace: DraftWorkspace, effects: &mut Vec<AgentEffect>) {
        self.set_workspace(desk.state, workspace);
        self.folders.picker = None;
        desk.state.clear_error();
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    fn create_copy(&mut self, start: CopyStart, desk: &mut Desk<'_>, effects: &mut Vec<AgentEffect>) -> bool {
        let picker = self.folder_picker(desk.state).cloned();
        let place = self.work_place(desk.state);
        let (project, folder) = match (&picker, &place) {
            (Some(picker), _) => (picker.project.clone(), picker.source.clone()),
            (None, Some(place)) if place.workspace.blocker().is_none() => {
                (place.workspace.project.clone(), Some(place.workspace.folder.clone()))
            }
            _ => return false,
        };
        let (Some(folder), Some(key)) = (folder, self.operation_key()) else {
            return false;
        };
        let request = CreateProjectCopy {
            project,
            key,
            folder: Some(folder),
            start,
            branch: None,
            exclude: Vec::new(),
        };
        if let Some(mut picker) = picker.filter(|picker| !picker.for_draft()) {
            self.folders
                .copying
                .insert(request.key.clone(), request.project.clone());
            picker.request(AgentCommand::CreateProjectCopy(request), effects);
            self.folders.picker = Some(picker);
        } else {
            self.start_copy(request, desk, effects);
        }
        true
    }

    fn start_copy(&mut self, request: CreateProjectCopy, desk: &mut Desk<'_>, effects: &mut Vec<AgentEffect>) {
        let Some(folder) = request.folder.clone() else { return };
        self.folders
            .copying
            .insert(request.key.clone(), request.project.clone());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::CreateProjectCopy(
            request.clone(),
        )));
        self.settle_folder(
            desk,
            DraftWorkspace {
                project: request.project.clone(),
                folder,
                place: DraftPlace::Copying(request),
            },
            effects,
        );
    }

    fn cancel_copy(&mut self, desk: &mut Desk<'_>, effects: &mut Vec<AgentEffect>) -> bool {
        if let Some(picker) = &self.folders.picker
            && let Some(AgentCommand::CreateProjectCopy(request)) = &picker.pending
        {
            effects.push(cancel(&request.project, &request.key));
            return true;
        }
        let Some(mut workspace) = self.workspace(desk.state).cloned() else {
            return false;
        };
        if workspace.copying().is_none() {
            return false;
        }
        workspace.fail(CANCELLED.into());
        self.set_workspace(desk.state, workspace);
        true
    }

    /// Asks Lever about the folder in view when that can have changed, and
    /// cancels a copy that no draft waits for any more.
    pub(in crate::agent::controller) fn tend_folders(
        &mut self,
        state: &AgentState,
        showing: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        if self.folders.picker.is_some() && !self.folder_picker(state).is_some() {
            self.folders.picker = None;
        }
        let waiting = |key: &String| {
            self.workspaces
                .values()
                .filter_map(DraftWorkspace::copying)
                .any(|request| request.key == *key)
                || matches!(
                    self.folders.picker.as_ref().and_then(|picker| picker.pending.as_ref()),
                    Some(AgentCommand::CreateProjectCopy(request)) if request.key == *key
                )
        };
        let abandoned: Vec<_> = self
            .folders
            .copying
            .iter()
            .filter(|(key, _)| !waiting(key))
            .map(|(key, project)| (key.clone(), project.clone()))
            .collect();
        for (key, project) in abandoned {
            effects.push(cancel(&project, &key));
            self.folders.copying.remove(&key);
        }
        let place = match self.folder_picker(state) {
            Some(picker) => picker.source.clone().map(|folder| (picker.project.clone(), folder)),
            None => self
                .work_place(state)
                .map(|place| (place.workspace.project, place.workspace.folder)),
        };
        let Some((project, folder)) = place.filter(|_| showing && state.connected()) else {
            self.folders.asked = None;
            return;
        };
        let question = Question {
            request: CheckWorkFolder {
                project,
                folder: Some(folder),
            },
            working: state
                .threads()
                .iter()
                .filter(|row| row.working)
                .map(|row| (row.thread.clone(), row.turns))
                .collect(),
        };
        if self.folders.asked.as_ref() != Some(&question) {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::CheckWorkFolder(
                question.request.clone(),
            )));
            self.folders.asked = Some(question);
        }
    }

    pub(in crate::agent::controller) fn hear_folders(&mut self, event: &AgentEvent, effects: &mut Vec<AgentEffect>) {
        match event {
            AgentEvent::WorkFolder { request, found } => {
                if self
                    .folders
                    .asked
                    .as_ref()
                    .is_none_or(|asked| asked.request != *request)
                {
                    return;
                }
                if let Some(picker) = &mut self.folders.picker
                    && picker.source == request.folder
                {
                    match found {
                        Ok(folder) => picker.folder = Some(folder.clone()),
                        Err(message) if picker.error.is_none() => picker.error = Some(message.clone()),
                        Err(_) => {}
                    }
                }
                self.folders.known = found.as_ref().ok().cloned();
            }
            AgentEvent::CopyFinished { key, made } => {
                if let Ok(copy) = made {
                    self.folders.remember(copy);
                }
                self.folders.copying.remove(key);
                self.copy_finished(key, made, effects);
            }
            _ => {
                if let AgentEvent::ProjectCopies { copies, .. } = event {
                    copies.iter().for_each(|row| self.folders.remember(&row.copy));
                }
                if !self.hear_picker(event, effects) {
                    return;
                }
            }
        }
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
    }

    fn copy_finished(&mut self, key: &str, made: &Result<Box<ProjectCopy>, String>, effects: &mut Vec<AgentEffect>) {
        if let Some(picker) = &mut self.folders.picker
            && matches!(&picker.pending, Some(AgentCommand::CreateProjectCopy(request)) if request.key == key)
        {
            match made {
                Ok(copy) => {
                    if let Some(command) = picker.choose(copy.id.clone(), false) {
                        picker.request(command, effects);
                    }
                }
                Err(message) => picker.failed(message.clone()),
            }
        }
        for workspace in self.workspaces.values_mut() {
            if workspace.copying().is_none_or(|request| request.key != key) {
                continue;
            }
            match made {
                Ok(copy) => workspace.place = DraftPlace::Copy(copy.clone()),
                Err(message) => workspace.fail(message.clone()),
            }
        }
    }

    fn hear_picker(&mut self, event: &AgentEvent, effects: &mut Vec<AgentEffect>) -> bool {
        let Some(picker) = self.folders.picker.as_mut() else {
            return false;
        };
        match (event, &picker.pending) {
            (AgentEvent::ProjectCopies { copies, before }, Some(AgentCommand::ProjectCopies(query))) => {
                if query.before.is_none() {
                    picker.copies.clear();
                }
                for row in copies.iter().filter(|row| row.copy.project == picker.project) {
                    if picker.selected.as_ref() == Some(&row.copy.id) && !picker.for_draft() {
                        picker.source = Some(row.copy.source.path.clone());
                    }
                    picker.copies.push(row.clone());
                }
                picker.before.clone_from(before);
                picker.pending = None;
            }
            (AgentEvent::ForkFolder { thread, .. }, Some(AgentCommand::ChooseForkCopy(choice)))
                if thread == &choice.thread =>
            {
                self.folders.picker = None;
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            (AgentEvent::Error { request: None, .. }, Some(AgentCommand::CreateProjectCopy(_))) => return false,
            (
                AgentEvent::Error {
                    message, request: None, ..
                },
                Some(_),
            ) => picker.failed(message.clone()),
            (AgentEvent::Disconnected, Some(_)) => {
                picker.failed("Connection lost. Check the selected folder before sending.".into());
            }
            _ => return false,
        }
        true
    }
}

/// What a copy does not have, in one sentence.
pub(crate) fn left_out(lines: &[String]) -> String {
    if lines.is_empty() {
        "Everything was copied.".into()
    } else {
        format!("Left out {}.", lines.join(", "))
    }
}

fn cancel(project: &str, key: &str) -> AgentEffect {
    AgentEffect::SendLeverCommand(AgentCommand::CancelProjectCopy(CancelProjectCopy {
        project: project.to_owned(),
        key: key.to_owned(),
    }))
}
