// SPDX-License-Identifier: MIT
mod integration;

use super::{AgentEffect, AgentState, Composer, DraftPlace, DraftWorkspace};
use crate::agent::controller::child::own_copy;
use crate::agent::controller::{FocusTarget, FolderAction, ProjectFormState, UnsentThreadDraft};
use crate::agent::types::{AgentCommand, AgentEvent, CopyResponse, ThreadSummary};
use crowbar_protocol::lever::{
    CancelProjectCopy, CheckWorkFolder, ChooseForkCopy, CopyReview, CopyStart, CreateProjectCopy, IntegrationAction,
    ProjectCopies, ProjectCopy, ProjectCopyStatus, ReviewCopies, VersionReview, VersionsRequest, WorkFolder,
};
use std::collections::HashMap;
use std::path::Path;

const OFFLINE: &str = "Lever is offline.";
const CANCELLED: &str = "You cancelled the copy. Nothing was sent.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartsIn {
    Folder,
    Copy,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkPlace {
    pub(crate) workspace: DraftWorkspace,
    pub(crate) chosen: bool,
    pub(crate) starts: StartsIn,
    pub(crate) others: Option<String>,
    pub(crate) others_counted: Option<String>,
    pub(crate) unchecked: Option<String>,
    pub(crate) checking: bool,
    pub(crate) setup: Vec<String>,
}

impl WorkPlace {
    pub(crate) fn asks_for_copy(&self) -> bool {
        !self.chosen && self.starts == StartsIn::Copy
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Owner {
    Thread(String),
    Fork(String),
    Draft(String),
}

#[derive(Clone, Debug)]
pub(crate) struct VersionPicker {
    pub(crate) thread: String,
    pub(crate) group: String,
    pub(crate) review: Option<Box<VersionReview>>,
    pub(crate) selected: Vec<String>,
    pub(crate) saved: bool,
}

impl VersionPicker {
    pub(crate) fn changed(&self) -> bool {
        self.review.as_ref().is_some_and(|review| {
            review.versions.iter().any(|row| {
                let chosen = row.alternative.chosen.is_some();
                chosen != self.selected.contains(&row.task) || chosen && !row.chosen_and_current()
            })
        })
    }

    fn toggle(&mut self, digest: &str, task: String) -> bool {
        if !self.review.as_ref().is_some_and(|review| {
            review.review == digest && review.versions.iter().any(|row| row.task == task && row.can_choose())
        }) {
            return false;
        }
        if self.selected.contains(&task) {
            self.selected.retain(|id| id != &task);
        } else {
            self.selected.push(task);
        }
        self.saved = false;
        true
    }
}

#[derive(Clone, Debug)]
pub(crate) struct FolderPicker {
    owner: Owner,
    project: String,
    pub(crate) roots: Vec<String>,
    pub(crate) source: Option<String>,
    pub(crate) selected: Option<String>,
    works_in: Option<String>,
    chosen: bool,
    starts: StartsIn,
    pub(crate) folder: Option<Box<WorkFolder>>,
    pub(crate) unchecked: Option<String>,
    pub(crate) checking: bool,
    pub(crate) copies: Vec<ProjectCopyStatus>,
    pub(crate) managing: bool,
    pub(crate) integration: integration::Selection,
    pub(crate) goal: Option<crate::agent::controller::StagedGoal>,
    pub(crate) review: Option<Box<CopyReview>>,
    pub(crate) versions: Option<VersionPicker>,
    pub(crate) removed: Option<String>,
    pub(crate) before: Option<String>,
    pub(crate) all_branches: bool,
    pub(crate) all_points: bool,
    pub(crate) error: Option<String>,
    pending: Option<AgentCommand>,
}

impl FolderPicker {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn removing(&self) -> bool {
        matches!(
            self.pending,
            Some(AgentCommand::ManageCopies {
                confirmation: Some(_),
                ..
            })
        )
    }

    pub(crate) fn saving_versions(&self) -> bool {
        matches!(&self.pending, Some(AgentCommand::Versions { request, .. }) if request.selected.is_some())
    }

    pub(crate) fn copying(&self) -> bool {
        self.wanted().is_some()
    }

    pub(crate) fn for_draft(&self) -> bool {
        matches!(self.owner, Owner::Draft(_))
    }

    pub(crate) fn in_folder(&self) -> bool {
        if !self.for_draft() {
            return self.selected.is_none();
        }
        let works_here = self.chosen || self.starts == StartsIn::Folder;
        works_here && self.works_in.is_some() && self.works_in == self.source
    }

    fn new(owner: Owner, project: String, source: Option<String>, selected: Option<String>) -> Self {
        Self {
            owner,
            project,
            roots: Vec::new(),
            source,
            selected,
            works_in: None,
            chosen: false,
            starts: StartsIn::Unknown,
            folder: None,
            unchecked: None,
            checking: false,
            copies: Vec::new(),
            managing: false,
            integration: Default::default(),
            goal: None,
            review: None,
            versions: None,
            removed: None,
            before: None,
            all_branches: false,
            all_points: false,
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
        if let Some(versions) = &mut self.versions {
            versions.review = None;
            versions.saved = false;
        }
        self.pending = None;
        self.error = Some(message);
    }

    fn hear(&mut self, event: &AgentEvent) -> bool {
        match (event, &self.pending) {
            (AgentEvent::Disconnected, None) if self.integration.view.is_some() => {
                self.integration.changed();
            }
            (AgentEvent::Disconnected, Some(AgentCommand::Integrate { request, .. })) => {
                self.review = None;
                self.integration.failed(request, None);
                self.failed("Connection lost. Check saved results when Lever reconnects.".into());
            }
            (AgentEvent::CopiesChecked { key, result }, Some(AgentCommand::Integrate { key: pending, request }))
                if key == pending =>
            {
                if let Ok(CopyResponse::Integration { view, check }) = result {
                    self.review = None;
                    if self.project == request.project && self.integration.accept(request, view, check.as_deref()) {
                        if let Some(scope) = &mut self.goal
                            && let crowbar_protocol::lever::IntegrationResult::Review { receipt, .. }
                            | crowbar_protocol::lever::IntegrationResult::Receipt(receipt) = view.as_ref()
                            && let Some(link) = &receipt.goal
                        {
                            scope.work = link.work();
                            scope.title.clone_from(&link.text);
                        }
                        self.pending = None;
                    } else {
                        if self.project == request.project {
                            self.integration.failed(request, check.as_deref());
                        } else {
                            self.integration = Default::default();
                        }
                        self.failed("Lever’s result didn’t match this request. Review saved results.".into());
                    }
                } else {
                    let (run, message) = match result {
                        Ok(CopyResponse::CheckWithoutReview { run, message }) if self.project == request.project => {
                            (Some(run.as_ref()), message.clone())
                        }
                        Err(message) => (None, message.clone()),
                        _ => (None, "Check the copies again.".into()),
                    };
                    if request.action.changes_files()
                        || matches!(
                            request.action,
                            IntegrationAction::Preview { .. } | IntegrationAction::Review { .. }
                        )
                    {
                        self.review = None;
                        self.integration.failed(request, run);
                    }
                    self.failed(message);
                }
            }
            (_, Some(AgentCommand::Integrate { .. })) => return false,
            (AgentEvent::Disconnected, Some(AgentCommand::Versions { .. })) => {
                self.failed("Connection lost. Compare the versions again to check your choice.".into());
            }
            (AgentEvent::CopiesChecked { key, result }, Some(AgentCommand::Versions { key: pending, request }))
                if key == pending =>
            {
                let Some(picker) = &mut self.versions else { return false };
                match result {
                    Ok(CopyResponse::Versions(review))
                        if review.answers(request)
                            && (request.selected.is_none()
                                || picker
                                    .review
                                    .as_ref()
                                    .is_some_and(|before| review.updates_choice(before))) =>
                    {
                        picker.selected = review
                            .versions
                            .iter()
                            .filter(|row| row.chosen_and_current())
                            .map(|row| row.task.clone())
                            .collect();
                        picker.review = Some(review.clone());
                        picker.saved = request.selected.is_some();
                        self.pending = None;
                    }
                    Err(reason) => self.failed(reason.clone()),
                    _ => self.failed("The versions changed. Compare them again.".into()),
                }
            }
            (_, Some(AgentCommand::Versions { .. })) => return false,
            (
                AgentEvent::CopiesChecked { key, result },
                Some(AgentCommand::ManageCopies {
                    key: pending, target, ..
                }),
            ) if key == pending => match result {
                Ok(CopyResponse::Review(page)) if &page.target == target => {
                    let mut page = page.clone();
                    if matches!(target, ReviewCopies::Project { before: Some(_), .. })
                        && let Some(previous) = self.review.take()
                    {
                        page.copies.splice(0..0, previous.copies);
                    }
                    self.review = Some(page);
                    self.pending = None;
                }
                Ok(CopyResponse::Removed(ids)) if self.removing() => {
                    self.review = None;
                    self.pending = None;
                    self.removed = Some(if ids.len() == 1 {
                        "Copy removed. You can still read its thread.".into()
                    } else {
                        format!("Removed {} copies. You can still read the threads.", ids.len())
                    });
                }
                Err(reason) => self.failed(reason.clone()),
                _ => self.failed("The copies changed. Check them again.".into()),
            },
            (_, Some(AgentCommand::ManageCopies { .. })) => return false,
            (AgentEvent::ProjectCopies { copies, before }, Some(AgentCommand::ProjectCopies(query))) => {
                if query.before.is_none() {
                    self.copies.clear();
                }
                for row in copies.iter().filter(|row| row.copy.project == self.project) {
                    if self.selected.as_ref() == Some(&row.copy.id) && !self.for_draft() {
                        self.source = Some(row.copy.source.path.clone());
                    }
                    self.copies.push(row.clone());
                }
                self.before.clone_from(before);
                self.pending = None;
            }
            (AgentEvent::Error { request: None, .. }, Some(AgentCommand::CreateProjectCopy(_))) => return false,
            (
                AgentEvent::Error {
                    message, request: None, ..
                },
                Some(_),
            ) => self.failed(message.clone()),
            (AgentEvent::Disconnected, Some(_)) => {
                self.failed("Connection lost. Check the selected folder before sending.".into());
            }
            _ => return false,
        }
        true
    }

    fn shown(&self, state: &AgentState, draft: &str) -> bool {
        !state.list_view()
            && match &self.owner {
                Owner::Thread(thread) | Owner::Fork(thread) => state.thread() == Some(thread),
                Owner::Draft(key) => state.thread().is_none() && key == draft,
            }
    }

    fn unsettled(&self) -> bool {
        !self.for_draft()
            && (self.error.is_some()
                || matches!(
                    self.pending,
                    Some(AgentCommand::CreateProjectCopy(_) | AgentCommand::ChooseForkCopy(_))
                ))
    }

    fn wanted(&self) -> Option<&CreateProjectCopy> {
        match &self.pending {
            Some(AgentCommand::CreateProjectCopy(request)) => Some(request),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct Making {
    project: String,
    stopping: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Question {
    request: CheckWorkFolder,
    working: Vec<(String, u64)>,
}

pub(in crate::agent::controller) struct Desk<'a> {
    pub(in crate::agent::controller) state: &'a mut AgentState,
    pub(in crate::agent::controller) project: &'a ProjectFormState,
    pub(in crate::agent::controller) movable: bool,
}

#[derive(Debug)]
struct Look {
    request: CheckWorkFolder,
    found: Result<Box<WorkFolder>, String>,
}

#[derive(Debug)]
struct CopyFacts {
    start: String,
    left_out: String,
}

#[derive(Debug, Default)]
pub(in crate::agent::controller) struct WorkFolders {
    pickers: Vec<FolderPicker>,
    asked: Option<Question>,
    waiting: bool,
    outdated: bool,
    known: Option<Look>,
    starts: HashMap<String, StartsIn>,
    making: HashMap<String, Making>,
    copies: HashMap<String, CopyFacts>,
    looked_up: Option<String>,
    next_review: u64,
}

impl WorkFolders {
    fn remember(&mut self, copy: &ProjectCopy) {
        let facts = CopyFacts {
            start: copy.start.describe(),
            left_out: left_out(copy),
        };
        self.copies.insert(copy.id.clone(), facts);
    }

    fn look_up_own_copy(&mut self, state: &AgentState, showing: bool, effects: &mut Vec<AgentEffect>) {
        let project = state.open_thread_summary().and_then(|row| row.project.as_ref());
        let open = own_copy(state)
            .filter(|copy| !copy.copy_removed)
            .zip(project)
            .filter(|_| showing && state.connected());
        let Some((copy, project)) = open else {
            self.looked_up = None;
            return;
        };
        let id = Some(copy.copy_id.clone());
        if self.looked_up != id && !self.copies.contains_key(&copy.copy_id) {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FindCopy {
                project: project.clone(),
                copy: copy.copy_id.clone(),
            }));
        }
        self.looked_up = id;
    }

    fn keep(&mut self, picker: FolderPicker) {
        self.close(&picker.owner);
        self.pickers.push(picker);
    }

    fn close(&mut self, owner: &Owner) {
        self.pickers.retain(|picker| picker.owner != *owner);
    }

    fn known_for(&self, project: &str, folder: &str) -> Option<&Result<Box<WorkFolder>, String>> {
        self.known
            .as_ref()
            .filter(|known| known.request.project == project && known.request.folder.as_deref() == Some(folder))
            .map(|known| &known.found)
    }

    fn starts_in(&self, project: &str) -> StartsIn {
        self.starts.get(project).copied().unwrap_or(StartsIn::Unknown)
    }

    fn learn_start(&mut self, project: &str, copies: bool) {
        let starts = if copies { StartsIn::Copy } else { StartsIn::Folder };
        self.starts.insert(project.to_owned(), starts);
        for picker in self.pickers.iter_mut().filter(|picker| picker.project == project) {
            picker.starts = starts;
        }
    }

    fn ask(&mut self, question: Option<Question>, effects: &mut Vec<AgentEffect>) {
        let Some(question) = question else {
            (self.asked, self.waiting, self.outdated) = (None, false, false);
            return;
        };
        let same_folder = |asked: &&Question| asked.request == question.request;
        if let Some(asked) = self.asked.as_ref().filter(same_folder)
            && (self.waiting || !self.outdated && asked.working == question.working)
        {
            return;
        }
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::CheckWorkFolder(
            question.request.clone(),
        )));
        (self.asked, self.waiting, self.outdated) = (Some(question), true, false);
    }
}

impl Composer {
    pub(in crate::agent::controller) fn files_edited(&mut self) {
        self.folders.outdated = true;
    }

    pub(in crate::agent::controller) fn folder_picker(&self, state: &AgentState) -> Option<&FolderPicker> {
        let key = self.active_key(state);
        self.folders.pickers.iter().find(|picker| picker.shown(state, &key))
    }

    pub(in crate::agent::controller) fn fork_left_out(&self, state: &AgentState) -> Option<String> {
        let copy = state.open_thread_summary()?.fork.as_ref()?.copy.as_ref()?;
        let known = self.folders.copies.get(copy)?;
        Some(known.left_out.clone())
    }

    pub(in crate::agent::controller) fn own_copy_facts(&self, state: &AgentState) -> Option<String> {
        let copy = own_copy(state).filter(|copy| !copy.copy_removed)?;
        let known = self.folders.copies.get(&copy.copy_id)?;
        if copy.copy_recovery.is_some() {
            return Some(known.left_out.clone());
        }
        Some(format!("Made from: {}\n{}", known.start, known.left_out))
    }

    pub(in crate::agent::controller) fn draft_copy(&self, state: &AgentState) -> Option<&ProjectCopy> {
        match &self.workspace(state).filter(|_| !state.list_view())?.place {
            DraftPlace::Copy(copy) => Some(copy),
            _ => None,
        }
    }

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
        let look = self.folders.known_for(&workspace.project, &workspace.folder);
        let known = look.and_then(|look| look.as_deref().ok());
        Some(WorkPlace {
            chosen: chosen.is_some(),
            starts: self.folders.starts_in(&project.id),
            others: known.and_then(WorkFolder::others),
            others_counted: known.and_then(WorkFolder::others_counted),
            unchecked: if state.connected() {
                look.and_then(|look| look.as_ref().err().cloned())
            } else {
                Some(OFFLINE.into())
            },
            checking: self.folders.waiting,
            setup: known.map_or_default(|known| known.setup.clone()),
            workspace,
        })
    }

    pub(in crate::agent::controller) fn folder_act(
        &mut self,
        action: FolderAction,
        desk: &mut Desk<'_>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let shown = self.folder_picker(desk.state).cloned();
        let busy = shown.as_ref().is_some_and(FolderPicker::busy);
        match action {
            FolderAction::Close => {
                if shown
                    .as_ref()
                    .is_some_and(|p| p.removing() || p.saving_versions() || !p.managing && busy)
                {
                    return false;
                }
                if let Some(mut picker) = shown {
                    if let Some(AgentCommand::Integrate { key, request }) = &picker.pending {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::CancelIntegration(
                            key.clone(),
                        )));
                        if request.action.changes_files() {
                            picker.integration = Default::default();
                            picker.review = None;
                            picker.failed("Stop requested. Review saved results to see which files changed.".into());
                            self.folders.keep(picker);
                            effects.push(AgentEffect::Focus(FocusTarget::Surface));
                            return true;
                        }
                    }
                    self.folders.close(&picker.owner);
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                return true;
            }
            FolderAction::Cancel => return self.cancel_copy(shown, desk, effects),
            FolderAction::Check => {
                if self.folders.waiting || !desk.state.connected() {
                    return false;
                }
                self.folders.outdated = true;
                let focus = if let Some(mut picker) = shown {
                    picker.checking = true;
                    self.folders.keep(picker);
                    FocusTarget::Surface
                } else {
                    FocusTarget::Composer
                };
                effects.push(AgentEffect::Focus(focus));
                return true;
            }
            _ if busy || !desk.state.connected() => return false,
            FolderAction::Compare { .. }
            | FolderAction::RefreshVersions
            | FolderAction::ToggleVersion { .. }
            | FolderAction::SaveVersions { .. } => {
                return self.version_action(action, shown, desk, effects);
            }
            FolderAction::Integrate(choice) => return self.integrate(choice, shown, effects),
            FolderAction::Manage | FolderAction::Review(_) | FolderAction::ConfirmRemoval { .. } => {
                return self.manage_copies(action, shown, desk, effects);
            }
            _ if shown.as_ref().is_some_and(|picker| picker.managing) => return false,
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
            FolderAction::Create(start) => return self.create_copy(start, shown, desk, effects),
            _ => {}
        }
        let Some(mut picker) = shown else {
            return false;
        };
        match action {
            FolderAction::More => {
                let command = picker.list();
                picker.request(command, effects);
            }
            FolderAction::Branches => {
                picker.all_branches = true;
                effects.push(AgentEffect::Focus(FocusTarget::Branches));
            }
            FolderAction::RecoveryPoints => {
                picker.all_points = true;
                effects.push(AgentEffect::Focus(FocusTarget::RecoveryPoints));
            }
            FolderAction::Root(folder) => {
                if !picker.roots.contains(&folder) || picker.source.as_ref() == Some(&folder) {
                    return false;
                }
                picker.source = Some(folder);
                picker.folder = None;
                picker.unchecked = None;
                picker.checking = false;
                picker.all_branches = false;
                picker.all_points = false;
            }
            FolderAction::Folder => match picker.owner {
                Owner::Thread(_) => return false,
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
        self.folders.keep(picker);
        true
    }

    pub(in crate::agent::controller) fn working_folder(&self, state: &AgentState) -> Option<(String, String)> {
        let workspace = self.work_place(state)?.workspace;
        Some((workspace.path().to_owned(), workspace.folder))
    }

    pub(in crate::agent::controller) fn draft_folder<'a>(&'a self, draft: &'a UnsentThreadDraft) -> Option<&'a str> {
        let project = draft.project.as_ref()?;
        let workspace = self.workspaces.get(&draft.id).filter(|w| w.project == project.id);
        Some(workspace.map_or(&project.primary, DraftWorkspace::path))
    }

    fn version_action(
        &mut self,
        action: FolderAction,
        shown: Option<FolderPicker>,
        desk: &Desk<'_>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let state = &desk.state;
        let Some(parent) = state
            .open_thread_summary()
            .filter(|_| !state.in_side() && !state.list_view())
        else {
            return false;
        };
        let action = if action == FolderAction::RefreshVersions {
            let Some(versions) = shown.as_ref().and_then(|picker| picker.versions.as_ref()) else {
                return false;
            };
            FolderAction::Compare {
                thread: versions.thread.clone(),
                group: versions.group.clone(),
            }
        } else {
            action
        };
        let group = match &action {
            FolderAction::Compare { group, .. } => group,
            _ => {
                let Some(versions) = shown.as_ref().and_then(|picker| picker.versions.as_ref()) else {
                    return false;
                };
                &versions.group
            }
        };
        let Some(project) = state
            .tasks()
            .filter(|task| task.group == *group)
            .find_map(|task| task.alternative().map(|version| &version.project))
        else {
            return false;
        };
        let mut picker = shown
            .unwrap_or_else(|| FolderPicker::new(Owner::Thread(parent.thread.clone()), project.clone(), None, None));
        if picker.owner != Owner::Thread(parent.thread.clone())
            || picker.project != *project
            || parent.project.as_ref().is_some_and(|id| id != project)
        {
            return false;
        }
        let request = match action {
            FolderAction::Compare { thread, group } => {
                if thread != parent.thread {
                    return false;
                }
                picker.versions = Some(VersionPicker {
                    thread: thread.clone(),
                    group: group.clone(),
                    review: None,
                    selected: Vec::new(),
                    saved: false,
                });
                VersionsRequest {
                    thread,
                    group,
                    review: None,
                    selected: None,
                }
            }
            FolderAction::ToggleVersion { review, task } => {
                if !picker
                    .versions
                    .as_mut()
                    .is_some_and(|versions| versions.toggle(&review, task))
                {
                    return false;
                }
                self.folders.keep(picker);
                effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                return true;
            }
            FolderAction::SaveVersions { review } => {
                let Some(versions) = picker.versions.as_mut().filter(|versions| versions.changed()) else {
                    return false;
                };
                if versions
                    .review
                    .as_ref()
                    .is_none_or(|r| r.review != review || r.thread != parent.thread)
                {
                    return false;
                }
                VersionsRequest {
                    thread: parent.thread.clone(),
                    group: versions.group.clone(),
                    review: Some(review),
                    selected: Some(versions.selected.clone()),
                }
            }
            _ => return false,
        };
        picker.review = None;
        picker.managing = true;
        self.folders.next_review = self.folders.next_review.wrapping_add(1);
        let key = self.folders.next_review.to_string();
        picker.request(AgentCommand::Versions { key, request }, effects);
        self.folders.keep(picker);
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
        true
    }

    fn manage_copies(
        &mut self,
        action: FolderAction,
        shown: Option<FolderPicker>,
        desk: &Desk<'_>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let mut picker = if let Some(picker) = shown {
            picker
        } else if let Some(thread) = desk.state.open_thread_summary()
            && let Some(project) = &thread.project
        {
            FolderPicker::new(Owner::Thread(thread.thread.clone()), project.clone(), None, None)
        } else {
            return false;
        };
        let (target, confirmation) = match action {
            FolderAction::Manage => (
                ReviewCopies::Project {
                    project: picker.project.clone(),
                    before: None,
                },
                None,
            ),
            FolderAction::Review(target)
                if picker.goal.is_none()
                    || matches!(&target, ReviewCopies::Project { project, .. } if *project == picker.project) =>
            {
                (target, None)
            }
            FolderAction::ConfirmRemoval { confirmation, discard } => {
                if picker.goal.is_some() {
                    return false;
                }
                let Some(review) = &picker.review else { return false };
                if review.confirmation.as_ref() != Some(&confirmation)
                    || review.discard != discard
                    || review.copies.is_empty()
                    || review.copies.iter().any(|row| row.blocked.is_some())
                    || matches!(review.target, ReviewCopies::Project { .. })
                {
                    return false;
                }
                (review.target.clone(), Some(confirmation))
            }
            _ => return false,
        };
        if !matches!(target, ReviewCopies::Project { before: Some(_), .. }) {
            picker.integration = Default::default();
            picker.review = None;
        }
        picker.versions = None;
        picker.managing = true;
        picker.removed = None;
        picker.source = None;
        self.folders.next_review = self.folders.next_review.wrapping_add(1);
        let key = self.folders.next_review.to_string();
        picker.request(
            AgentCommand::ManageCopies {
                key,
                target,
                confirmation,
            },
            effects,
        );
        self.folders.keep(picker);
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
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
            let in_folder = place.workspace.place == DraftPlace::Folder;
            let works_in = in_folder.then(|| place.workspace.folder.clone());
            let id = project.id.clone();
            let key = self.keep_draft_id();
            let mut picker = FolderPicker::new(Owner::Draft(key), id, Some(place.workspace.folder), selected);
            picker.roots = roots;
            picker.works_in = works_in;
            (picker.chosen, picker.starts) = (place.chosen, place.starts);
            Some(picker)
        } else {
            desk.state
                .threads()
                .iter()
                .find(|row| {
                    desk.state.thread() == Some(&row.thread)
                        && row.fork.as_ref().is_some_and(|f| f.inherited_turns() == row.turns)
                })
                .and_then(|row| FolderPicker::for_fork(row, desk.project))
        };
        let Some(mut picker) = picker else { return false };
        let command = picker.list();
        picker.request(command, effects);
        self.folders.keep(picker);
        self.folders.asked = None;
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
        true
    }

    fn settle_folder(&mut self, desk: &mut Desk<'_>, workspace: DraftWorkspace, effects: &mut Vec<AgentEffect>) {
        self.set_workspace(desk.state, workspace);
        self.folders.pickers.retain(|picker| !picker.for_draft());
        desk.state.clear_error();
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    fn create_copy(
        &mut self,
        start: CopyStart,
        picker: Option<FolderPicker>,
        desk: &mut Desk<'_>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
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
            compare_with: None,
        };
        if let Some(mut picker) = picker.filter(|picker| !picker.for_draft()) {
            picker.error = None;
            picker.pending = Some(AgentCommand::CreateProjectCopy(request));
            self.folders.keep(picker);
        } else {
            self.start_copy(request, desk, effects);
        }
        true
    }

    fn start_copy(&mut self, request: CreateProjectCopy, desk: &mut Desk<'_>, effects: &mut Vec<AgentEffect>) {
        let Some(folder) = request.folder.clone() else { return };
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

    fn cancel_copy(
        &mut self,
        picker: Option<FolderPicker>,
        desk: &mut Desk<'_>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        if let Some(mut picker) = picker.filter(FolderPicker::copying) {
            picker.failed(CANCELLED.into());
            self.folders.keep(picker);
            effects.push(AgentEffect::Focus(FocusTarget::Surface));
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
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
        true
    }

    fn make_copies(&mut self, effects: &mut Vec<AgentEffect>) {
        let wanted: Vec<_> = self
            .workspaces
            .values()
            .filter_map(DraftWorkspace::copying)
            .chain(self.folders.pickers.iter().filter_map(FolderPicker::wanted))
            .cloned()
            .collect();
        for (key, making) in &mut self.folders.making {
            if !making.stopping && !wanted.iter().any(|request| request.key == *key) {
                making.stopping = true;
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::CancelProjectCopy(
                    CancelProjectCopy {
                        project: making.project.clone(),
                        key: key.clone(),
                    },
                )));
            }
        }
        for request in wanted {
            let making = &mut self.folders.making;
            if making.contains_key(&request.key)
                || making
                    .values()
                    .any(|other| other.stopping && other.project == request.project)
            {
                continue;
            }
            making.insert(
                request.key.clone(),
                Making {
                    project: request.project.clone(),
                    stopping: false,
                },
            );
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::CreateProjectCopy(request)));
        }
    }

    pub(in crate::agent::controller) fn tend_folders(
        &mut self,
        state: &AgentState,
        showing: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        let key = self.active_key(state);
        self.folders
            .pickers
            .retain(|picker| picker.shown(state, &key) || picker.unsettled());
        self.make_copies(effects);
        self.folders.look_up_own_copy(state, showing, effects);
        let place = match self.folder_picker(state) {
            Some(picker) => picker.source.clone().map(|folder| (picker.project.clone(), folder)),
            None => self
                .work_place(state)
                .map(|place| (place.workspace.project, place.workspace.folder)),
        };
        let question = place
            .filter(|_| showing && state.connected())
            .map(|(project, folder)| Question {
                request: CheckWorkFolder {
                    project,
                    folder: Some(folder),
                    request_id: None,
                },
                working: state
                    .threads()
                    .iter()
                    .filter(|row| row.working)
                    .map(|row| (row.thread.clone(), row.turns))
                    .collect(),
            });
        self.folders.ask(question, effects);
    }

    pub(in crate::agent::controller) fn hear_folders(
        &mut self,
        event: &AgentEvent,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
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
                if let Ok(folder) = found {
                    self.folders.learn_start(&request.project, folder.copy_by_default);
                }
                for picker in &mut self.folders.pickers {
                    if picker.project != request.project || picker.source != request.folder {
                        continue;
                    }
                    if let Ok(folder) = found {
                        picker.folder = Some(folder.clone());
                    }
                    picker.unchecked = found.as_ref().err().cloned();
                    picker.checking = false;
                }
                self.folders.waiting = false;
                self.folders.known = Some(Look {
                    request: request.clone(),
                    found: found.clone(),
                });
            }
            AgentEvent::CopyFinished { key, made } => {
                if let Ok(copy) = made {
                    self.folders.remember(copy);
                }
                let stopped = self.folders.making.remove(key).is_some_and(|making| making.stopping);
                if !stopped {
                    self.copy_finished(key, made, effects);
                }
            }
            AgentEvent::CopyFound(copy) => self.folders.remember(copy),
            AgentEvent::CopiesChecked { .. } => {
                if self.hear_pickers(event, state, effects) && self.folder_picker(state).is_some() {
                    effects.push(AgentEffect::Focus(FocusTarget::Surface));
                }
            }
            _ => {
                if let AgentEvent::ProjectCopies { copies, .. } = event {
                    copies.iter().for_each(|row| self.folders.remember(&row.copy));
                }
                if !self.hear_pickers(event, state, effects) {
                    return;
                }
            }
        }
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
    }

    fn copy_finished(&mut self, key: &str, made: &Result<Box<ProjectCopy>, String>, effects: &mut Vec<AgentEffect>) {
        let waits = |picker: &&mut FolderPicker| picker.wanted().is_some_and(|request| request.key == key);
        if let Some(picker) = self.folders.pickers.iter_mut().find(waits) {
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

    fn hear_pickers(&mut self, event: &AgentEvent, state: &AgentState, effects: &mut Vec<AgentEffect>) -> bool {
        if let AgentEvent::ForkFolder { thread, .. } = event {
            if self
                .folder_picker(state)
                .is_some_and(|picker| picker.owner == Owner::Fork(thread.clone()))
            {
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            let before = self.folders.pickers.len();
            self.folders.close(&Owner::Fork(thread.clone()));
            return self.folders.pickers.len() < before;
        }
        let mut heard = false;
        for picker in &mut self.folders.pickers {
            heard |= picker.hear(event);
        }
        heard
    }
}

pub(crate) fn left_out(copy: &ProjectCopy) -> String {
    let lines = copy.left_out().collect::<Vec<_>>();
    if !lines.is_empty() {
        format!("Left out {}.", lines.join(", "))
    } else if matches!(copy.start, CopyStart::RecoveryPoint(_)) {
        "All saved files were copied.".into()
    } else {
        "Everything was copied.".into()
    }
}
