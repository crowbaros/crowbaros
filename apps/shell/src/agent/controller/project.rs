// SPDX-License-Identifier: MIT
use super::types::{AgentEffect, FocusTarget, GoalAction, NoteAction, PairedAction, ThreadAction};
use crate::agent::state::AgentState;
use crate::agent::types::{
    AgentCommand, CloneJob, ClonePlan, CopyResponse, DirEntry, DirListing, GoalsEvent, NotesEvent, PairedAnswer,
    SavedAction,
};
use crowbar_actions::git::{CloneField, ClonedRepository};
use crowbar_fs::new_folder::PROJECTS_PLACE;
use crowbar_protocol::launcher::GitCloneArgs;
use crowbar_protocol::lever::{DirectoryIdentity, MoveToProject, ProjectSummary, RecoverProjectFolder, message_link};
use std::sync::Arc;

mod clone;
mod goals;
mod linked;
mod moves;
mod paired;
pub(crate) use linked::{LinkedPage, LinkedProjects, LinkedView, PeerThreads};
pub(crate) use paired::{OwnerList, PairedPage, PairedView};
mod note_drafts;
mod notes;

pub(crate) use goals::{GoalEdit, GoalsPanel, PairedForm, PairedStep, goal_conversation, goal_message};
pub(crate) use note_drafts::{NoteDrafts, NoteEdit};
pub(crate) use notes::NotesPanel;

pub(super) const DESTINATION_CHANGED: &str = "The project folder changed. Choose a destination with Ctrl+Shift+P.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CloneStep {
    Edit(String),
    Review(ClonePlan),
    Running(CloneJob),
    Cloned(ClonedRepository),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ProjectPanel {
    #[default]
    Closed,
    Destination {
        new_thread: bool,
    },
    Launch {
        message: Option<Arc<str>>,
        inline: Option<(Arc<str>, std::ops::Range<usize>)>,
    },
    Move {
        thread: String,
        excerpt: Option<Arc<str>>,
    },
    ReviewMove {
        request: Box<MoveToProject>,
        excerpt: Option<Arc<str>>,
    },
    Moved(Box<MoveToProject>),
    Recover {
        request: Box<RecoverProjectFolder>,
        locate: bool,
        from_draft: bool,
    },
    Add,
    Hidden,
    Paired(Box<PairedView>),
    Archived,
    ArchivedProject(String),
    ArchivedThread {
        thread: String,
        project: Option<String>,
        transcript: Option<Arc<str>>,
    },
    ReviewArchive {
        project: String,
        request: String,
        preview: Option<Box<crowbar_protocol::lever::ProjectArchivePreview>>,
    },
    Clone(CloneStep),
    Goals(Box<GoalsPanel>),
    Notes(Box<NotesPanel>),
    Inspect(String),
    Action {
        action: Arc<SavedAction>,
        copy: Option<String>,
    },
    Run(u64),
    Choose {
        thread: String,
        choices: Vec<String>,
    },
    Make(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProjectFormState {
    pub(crate) saved: Arc<[ProjectSummary]>,
    pub(crate) hidden: Arc<[ProjectSummary]>,
    pub(crate) received_projects: bool,
    pub(crate) panel: ProjectPanel,
    pub(crate) from_projects: bool,
    pub(crate) saving: bool,
    pub(crate) archive_request: Option<(String, String)>,
    pub(crate) waiting_archives: Vec<(String, String)>,
    pub(crate) archive_sequence: u64,
    pub(crate) linked: LinkedProjects,
    pub(crate) paired_sequence: u64,
    pub(crate) goal_sequence: u64,
    pub(crate) goal_drafts: goals::GoalDrafts,
    pub(crate) note_drafts: NoteDrafts,
    pub(crate) opening_folder: bool,
    pub(crate) folder_request: u64,
    pub(crate) name: String,
    pub(crate) folder: String,
    pub(crate) place: Option<String>,
    pub(crate) choosing_parent: bool,
    pub(crate) checking: Option<u64>,
    pub(crate) browse_open: bool,
    pub(crate) browse_loading: bool,
    pub(crate) browse_failed: bool,
    pub(crate) browse_again: bool,
    pub(crate) browse_identity: Option<DirectoryIdentity>,
    pub(crate) browse_dir: Option<String>,
    pub(crate) browse_parent: Option<String>,
    pub(crate) browse_home: Option<String>,
    pub(crate) repository: Option<String>,
    pub(crate) browse_entries: Vec<DirEntry>,
    pub(crate) clone_notice: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) refused: Option<CloneField>,
}

pub(super) fn same_destination(saved: Option<&ProjectSummary>, current: Option<&ProjectSummary>) -> bool {
    match (saved, current) {
        (None, None) => true,
        (Some(saved), Some(current)) => saved.id == current.id && saved.same_primary_folder(current),
        _ => false,
    }
}

pub(crate) fn notes_project<'a>(state: &'a AgentState, project: &ProjectFormState) -> Option<&'a str> {
    let ordinary = !state.in_side() && state.open_thread_summary().is_some_and(|row| !row.archived);
    state
        .open_thread_project()
        .filter(|id| ordinary && project.get(id).is_some())
}

impl ProjectFormState {
    pub(crate) fn paired(&self) -> Option<&PairedView> {
        match &self.panel {
            ProjectPanel::Paired(view) => Some(view),
            _ => None,
        }
    }

    pub(super) fn start_paired(&mut self, effects: &mut Vec<AgentEffect>) -> ProjectPanel {
        let mut view = Box::<PairedView>::default();
        view.refresh(&mut self.paired_sequence, effects);
        ProjectPanel::Paired(view)
    }

    pub(super) fn act_paired(
        &mut self,
        action: PairedAction,
        blocked: impl Fn(&str) -> bool,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<ThreadAction> {
        let ProjectPanel::Paired(view) = &mut self.panel else {
            return None;
        };
        let action = view.act(&mut self.paired_sequence, action, blocked, effects)?;
        if matches!(action, ThreadAction::Open(_) | ThreadAction::ArchivedThread(_)) {
            self.close();
        }
        Some(action)
    }

    pub(super) fn hear_paired(&mut self, serial: u64, outcome: Result<Box<PairedAnswer>, String>) -> Vec<AgentEffect> {
        match &mut self.panel {
            ProjectPanel::Paired(view) => view.hear(&mut self.paired_sequence, serial, outcome),
            _ => Vec::new(),
        }
    }

    pub(crate) fn goals(&self) -> Option<&GoalsPanel> {
        match &self.panel {
            ProjectPanel::Goals(goals) => Some(goals),
            _ => None,
        }
    }

    pub(crate) fn has_goal_drafts(&self) -> bool {
        self.goals().is_some_and(|panel| self.goal_drafts.has_for(panel))
    }

    pub(super) fn retain_goal_owners(&mut self, state: &AgentState) {
        self.goal_drafts.retain_owners(state);
    }

    pub(super) fn goal_action(
        &mut self,
        action: GoalAction,
        state: &AgentState,
        key: impl FnOnce() -> Option<String>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let Some((project, thread)) = goal_conversation(state, self).filter(|_| state.connected()) else {
            return false;
        };
        if action.opens() {
            let selected = if let GoalAction::View(target) = &action {
                Some(target.clone())
            } else {
                None
            };
            let source = if let GoalAction::Record { thread: source, turn } = action {
                let Some(message) = goal_message(state, turn).filter(|_| source == thread) else {
                    return false;
                };
                Some(message)
            } else {
                None
            };
            if self.goals().is_some() {
                return false;
            }
            self.goal_sequence = self.goal_sequence.wrapping_add(1);
            let panel = GoalsPanel::open(
                project,
                thread,
                source,
                selected,
                self.goal_sequence,
                &mut self.goal_drafts,
                effects,
            );
            self.open(ProjectPanel::Goals(Box::new(panel)), effects);
            return true;
        }
        let ProjectPanel::Goals(goals) = &mut self.panel else {
            return false;
        };
        if goals.project != project || goals.thread != thread {
            return false;
        }
        goals.act(action, key, &mut self.goal_drafts, effects)
    }

    pub(super) fn restore_goals(
        &mut self,
        state: &AgentState,
        place: Box<super::GoalPlace>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let Some((project, thread)) = goal_conversation(state, self) else {
            return;
        };
        self.goal_sequence = self.goal_sequence.wrapping_add(1);
        let panel = GoalsPanel::restore(project.into(), thread.into(), place, self.goal_sequence, effects);
        self.open(ProjectPanel::Goals(Box::new(panel)), effects);
    }

    pub(super) fn goal_save_pending(&self, request: &str) -> bool {
        self.goal_drafts.waiting_for(request) || self.goals().is_some_and(|panel| panel.waiting_for(request))
    }

    pub(super) fn goal_files_edited(&mut self, effects: &mut Vec<AgentEffect>) {
        if let ProjectPanel::Goals(panel) = &mut self.panel {
            panel.files_edited(effects);
        }
    }

    pub(super) fn goal_inspected(
        &mut self,
        key: &str,
        result: Result<CopyResponse, String>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if let ProjectPanel::Goals(panel) = &mut self.panel {
            panel.inspected(key, result, effects);
        }
    }

    pub(super) fn hear_goals(&mut self, event: GoalsEvent, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        self.check_goals(state, false, effects);
        if state.connected() {
            self.goal_drafts.hear(&event);
            if let ProjectPanel::Goals(panel) = &mut self.panel {
                panel.hear(event, effects);
            }
        }
    }

    pub(super) fn check_goals(&mut self, state: &AgentState, refresh: bool, effects: &mut Vec<AgentEffect>) {
        if !state.connected() {
            self.goal_drafts.disconnect();
        }
        let owner = goal_conversation(state, self);
        let ProjectPanel::Goals(panel) = &mut self.panel else {
            return;
        };
        if !state.connected() {
            panel.disconnect(effects);
            effects.push(AgentEffect::Focus(FocusTarget::Surface));
        } else if owner != Some((&panel.project, &panel.thread)) {
            self.close();
            effects.push(AgentEffect::Focus(if state.list_view() {
                FocusTarget::Surface
            } else {
                FocusTarget::Composer
            }));
        } else if refresh {
            panel.refresh(effects);
        } else {
            return;
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(crate) fn notes(&self) -> Option<&NotesPanel> {
        match &self.panel {
            ProjectPanel::Notes(notes) => Some(notes),
            _ => None,
        }
    }

    pub(super) fn notes_mut(&mut self) -> Option<&mut NotesPanel> {
        match &mut self.panel {
            ProjectPanel::Notes(notes) => Some(notes),
            _ => None,
        }
    }

    fn open_notes(&mut self, project: &str, edit: Option<NoteEdit>, effects: &mut Vec<AgentEffect>) {
        let notes = NotesPanel::open(project, effects);
        self.open(ProjectPanel::Notes(Box::new(notes)), effects);
        match edit {
            Some(edit) => self.note_drafts.begin(project, edit),
            None => {
                self.note_drafts.resume(project);
            }
        }
    }

    pub(super) fn hear_notes(&mut self, event: NotesEvent, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        let drafts = &mut self.note_drafts;
        let says = match (&mut self.panel, event) {
            (ProjectPanel::Notes(notes), event) => notes.hear(event, drafts, effects),
            (_, NotesEvent::Answered(request, reply)) => drafts.answer(&request, reply).and_then(|(_, says)| says),
            _ => None,
        };
        if let Some(why) = says {
            state.show_error(why);
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn note_action(
        &mut self,
        action: NoteAction,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let (text, source) = match action {
            NoteAction::Open(project) => {
                let listed = self.get(&project).is_some();
                if listed {
                    self.open_notes(&project, None, effects);
                }
                return listed;
            }
            NoteAction::Revise(link, draft) => return self.note_drafts.revise(state, link, draft),
            NoteAction::KeepText { text, source } => (text, source),
            NoteAction::KeepMessage { thread, point } => {
                let text = notes::message_text(state, point).filter(|_| state.thread() == Some(&thread));
                (text.unwrap_or_default().to_owned(), message_link(&thread, point))
            }
            action => {
                let ProjectPanel::Notes(notes) = &mut self.panel else {
                    return false;
                };
                let turned = notes.act(action, &mut self.note_drafts, state.connected(), effects);
                if matches!(turned, notes::Turned::Left) {
                    self.close();
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
                return !matches!(turned, notes::Turned::Refused);
            }
        };
        let project = notes_project(state, self).filter(|_| !text.trim().is_empty());
        let Some(project) = project.map(str::to_owned) else {
            return false;
        };
        self.open_notes(&project, Some(notes::passage(&text, source)), effects);
        true
    }

    pub(crate) fn get(&self, id: &str) -> Option<&ProjectSummary> {
        self.saved.iter().find(|p| p.id == id)
    }

    pub(crate) fn recoverable(&self, id: &str) -> Option<&ProjectSummary> {
        self.saved
            .iter()
            .chain(self.hidden.iter())
            .find(|p| p.id == id && p.archive.is_none())
    }

    pub(crate) fn archived(&self, id: &str) -> Option<&ProjectSummary> {
        self.hidden.iter().find(|p| p.id == id && p.archive.is_some())
    }

    pub(crate) fn thread_in_archive(&self, thread: &crowbar_protocol::lever::ThreadSummary) -> bool {
        thread.project.as_deref().and_then(|id| self.archived(id)).is_some()
    }

    pub(crate) fn draft_in_archive(&self, draft: &super::UnsentThreadDraft) -> bool {
        draft
            .side
            .as_deref()
            .and_then(|s| s.project.as_deref())
            .or_else(|| draft.project.as_ref().map(|p| p.id.as_str()))
            .is_some_and(|id| self.archived(id).is_some())
    }

    pub(super) fn next_archive_request(&mut self) -> String {
        self.archive_sequence = self.archive_sequence.wrapping_add(1);
        format!("archive-{}", self.archive_sequence)
    }

    pub(super) fn saving_archive(&mut self, project: &str) -> String {
        let key = self.next_archive_request();
        self.archive_request = Some((project.into(), key.clone()));
        self.saving = true;
        self.error = None;
        key
    }

    pub(super) fn archive_waits(&mut self, threads: &[crowbar_protocol::lever::ThreadSummary]) -> bool {
        let Some(request) = self.archive_request.take_if(|(project, _)| {
            threads
                .iter()
                .filter_map(|thread| thread.closing.as_ref())
                .any(|closing| closing.project.as_ref() == Some(project))
        }) else {
            return false;
        };
        self.waiting_archives.retain(|(project, _)| *project != request.0);
        self.waiting_archives.push(request);
        self.saving = false;
        true
    }

    pub(super) fn take_waiting_archive(&mut self, key: &str) -> bool {
        let waiting = self.waiting_archives.iter().position(|(_, request)| request == key);
        waiting.map(|at| self.waiting_archives.remove(at)).is_some()
    }

    pub(super) fn take_archive_request(&mut self, key: &str) -> bool {
        let taken = self.archive_request.take_if(|(_, request)| request == key).is_some();
        self.saving &= !taken;
        taken
    }

    pub(super) fn archive_error(&mut self, key: &str) -> bool {
        if !self.take_archive_request(key)
            && !matches!(&self.panel, ProjectPanel::ReviewArchive { request, .. } if request == key)
        {
            return false;
        }
        if let ProjectPanel::ReviewArchive { request, preview, .. } = &mut self.panel {
            request.clear();
            *preview = None;
        }
        true
    }

    pub(super) fn destination(&self, saved: &ProjectSummary) -> Option<&ProjectSummary> {
        self.get(&saved.id)
            .filter(|project| same_destination(Some(saved), Some(project)))
    }

    fn pending_folder_check(&self) -> Option<&'static str> {
        if !self.received_projects {
            Some("Loading projects…")
        } else if self.browse_loading || self.saving {
            Some("Wait for the folder check to finish, then send again.")
        } else {
            None
        }
    }

    pub(super) fn draft_blocker(&self, state: &AgentState) -> Option<&'static str> {
        let project = state.draft_project()?;
        if self.archived(&project.id).is_some() {
            return Some("This project is archived. Press Ctrl+P and choose Archived to restore it.");
        }
        self.pending_folder_check()
            .or_else(|| self.destination(project).is_none().then_some(DESTINATION_CHANGED))
    }

    pub(crate) fn is_open(&self) -> bool {
        self.panel != ProjectPanel::Closed
    }

    pub(crate) fn picking_destination(&self) -> bool {
        matches!(
            self.panel,
            ProjectPanel::Destination { .. } | ProjectPanel::Move { .. } | ProjectPanel::Launch { .. }
        )
    }

    /// The thread that the open panel would move or make a project of.
    pub(super) fn choosing_for(&self) -> Option<&str> {
        match &self.panel {
            ProjectPanel::Move { thread, .. } | ProjectPanel::Choose { thread, .. } | ProjectPanel::Make(thread) => {
                Some(thread)
            }
            ProjectPanel::ReviewMove { request, .. } | ProjectPanel::Moved(request) => Some(&request.thread),
            _ => None,
        }
    }

    pub(crate) fn making(&self) -> bool {
        matches!(self.panel, ProjectPanel::Make(_))
    }

    pub(super) fn open(&mut self, panel: ProjectPanel, effects: &mut Vec<AgentEffect>) {
        let from_projects = self.from_projects || matches!(self.panel, ProjectPanel::Add | ProjectPanel::Clone(_));
        let adding = |panel: &ProjectPanel| matches!(panel, ProjectPanel::Add | ProjectPanel::Clone(_));
        let chosen = self.place.take().filter(|_| adding(&self.panel) && adding(&panel));
        self.close();
        self.from_projects = from_projects;
        self.panel = panel;
        let cloning = matches!(self.panel, ProjectPanel::Clone(_));
        self.place = chosen.or_else(|| (cloning || self.making()).then(|| PROJECTS_PLACE.into()));
        self.folder = self.place.clone().unwrap_or_else(|| "~".into());
        effects.push(AgentEffect::SetProjectNameText(String::new()));
        effects.push(AgentEffect::SetProjectPlaceText(self.place.clone().unwrap_or_default()));
        effects.push(AgentEffect::ProjectFormOpened);
        effects.push(AgentEffect::Focus(if cloning {
            FocusTarget::ProjectRemote
        } else {
            FocusTarget::ProjectName
        }));
    }

    pub(crate) fn close(&mut self) -> bool {
        self.cancel_clone();
        let was_open = self.is_open();
        self.note_drafts.put_away();
        self.linked.close();
        if let ProjectPanel::Goals(panel) = &mut self.panel {
            self.goal_drafts.put_away(panel, true);
        }
        *self = Self {
            goal_drafts: std::mem::take(&mut self.goal_drafts),
            linked: std::mem::take(&mut self.linked),
            note_drafts: std::mem::take(&mut self.note_drafts),
            saved: std::mem::take(&mut self.saved),
            hidden: std::mem::take(&mut self.hidden),
            received_projects: self.received_projects,
            browse_home: self.browse_home.take(),
            saving: self.saving,
            archive_request: self.archive_request.take(),
            waiting_archives: std::mem::take(&mut self.waiting_archives),
            archive_sequence: self.archive_sequence,
            paired_sequence: self.paired_sequence,
            goal_sequence: self.goal_sequence,
            folder_request: self.folder_request,
            browse_loading: self.browse_loading,
            ..Self::default()
        };
        was_open
    }

    pub(super) fn open_folder(
        &mut self,
        project: String,
        index: usize,
        path: String,
        app: crowbar_protocol::launcher::FolderApp,
        effects: &mut Vec<AgentEffect>,
    ) {
        if self.saving
            || self.browse_open
            || self.opening_folder
            || self.panel != ProjectPanel::Inspect(project.clone())
        {
            return;
        }
        let Some(identity) = self.get(&project).and_then(|p| {
            std::iter::once(&p.primary)
                .chain(&p.folders)
                .nth(index)
                .filter(|current| **current == path)
                .and_then(|current| p.folder_identities.get(current))
                .cloned()
        }) else {
            self.error = Some("This folder is unavailable. Check the project’s folders.".into());
            return;
        };
        self.error = None;
        self.opening_folder = true;
        self.folder_request += 1;
        effects.push(AgentEffect::AgentKeyboard(false));
        effects.push(AgentEffect::OpenFolder(
            self.folder_request,
            crowbar_protocol::launcher::FolderLaunch { app, path, identity },
        ));
    }

    pub(super) fn folder_opened(&mut self, request: u64, result: Result<(), String>) -> bool {
        if !self.opening_folder || request != self.folder_request {
            return false;
        }
        self.opening_folder = false;
        self.error = result.err();
        true
    }

    pub(super) fn confirm(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        if self.saving || self.browse_loading || !state.connected() || !state.configured() {
            return;
        }
        if self.browse_open && (self.choosing_parent || !self.can_use_folder()) {
            return;
        }
        let (name, place, path) = match validate_project_form(&self.name, &self.folder, self.place.as_deref()) {
            Ok(checked) => checked,
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        let command = match &self.panel {
            ProjectPanel::Make(thread) if state.thread() == Some(thread) && !state.settings_locked() => {
                state.begin_loading();
                AgentCommand::MakeProject {
                    thread: thread.clone(),
                    name,
                    place,
                    path,
                }
            }
            ProjectPanel::Add if self.browse_open => {
                let Some(path) = path.filter(|p| Some(p) == self.browse_dir.as_ref()) else {
                    return;
                };
                AgentCommand::OpenProject {
                    path,
                    create: false,
                    expected_identity: None,
                }
            }
            ProjectPanel::Add => {
                let (Some(name), Some(place)) = (name, self.place.as_deref()) else {
                    return;
                };
                AgentCommand::OpenProject {
                    path: join_project_place(place, &name),
                    create: true,
                    expected_identity: None,
                }
            }
            ProjectPanel::Inspect(id) if self.get(id).is_some() && self.browse_open => {
                let Some(path) = path.filter(|p| Some(p) == self.browse_dir.as_ref()) else {
                    return;
                };
                AgentCommand::AddProjectFolder {
                    project: id.clone(),
                    path,
                }
            }
            _ => return,
        };
        self.saving = !self.making();
        self.error = None;
        effects.push(AgentEffect::SendLeverCommand(command));
    }

    pub(super) fn choose(&mut self, project: Option<String>, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        let ProjectPanel::Choose { thread, choices } = &self.panel else {
            return;
        };
        if self.saving || self.browse_loading || !state.connected() || !state.configured() {
            return;
        }
        let current = state.threads().iter().find(|t| t.thread == *thread && !t.archived);
        if state.thread() != Some(thread)
            || !current.is_some_and(|t| t.project.is_none() && t.project_choices == *choices)
            || project
                .as_ref()
                .is_some_and(|id| !choices.contains(id) || self.get(id).is_none())
        {
            self.error = Some("The project choices changed. Close this list and try again.".into());
            return;
        }
        self.error = None;
        self.saving = true;
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::ChooseProject {
            thread: thread.clone(),
            project,
        }));
    }

    pub(super) fn finish_save(
        &mut self,
        project: Option<String>,
        state: &mut AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        if !std::mem::take(&mut self.saving) || !self.is_open() {
            return;
        }
        if let ProjectPanel::ReviewMove { request, .. } = &self.panel
            && request.to.project == project
        {
            self.open(ProjectPanel::Moved(request.clone()), effects);
        } else if matches!(
            self.panel,
            ProjectPanel::Choose { .. } | ProjectPanel::Moved(_) | ProjectPanel::Recover { from_draft: true, .. }
        ) {
            if let ProjectPanel::Recover { request, .. } = &self.panel
                && project.as_ref() == Some(&request.project)
                && state.showing_project_error()
            {
                state.forget_folder_catalog();
                state.clear_error();
            }
            self.close();
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        } else if let Some(id) = project {
            self.open(ProjectPanel::Inspect(id), effects);
        }
    }

    pub(super) fn name_changed(&mut self, state: &mut AgentState, name: String, effects: &mut Vec<AgentEffect>) {
        if self.clone_is_set() {
            return;
        }
        if name != self.name {
            self.name = name;
            self.new_folder_changed(state);
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn place_changed(&mut self, state: &mut AgentState, place: String, effects: &mut Vec<AgentEffect>) {
        if self.clone_is_set() || self.place.as_ref().is_none_or(|current| *current == place) {
            return;
        }
        self.place = Some(place);
        self.new_folder_changed(state);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn clone_is_set(&self) -> bool {
        matches!(&self.panel, ProjectPanel::Clone(step) if !matches!(step, CloneStep::Edit(_)))
    }

    fn new_folder_changed(&mut self, state: &mut AgentState) {
        self.follow_place();
        self.checking = None;
        self.clone_notice = None;
        self.clear_refusal();
        state.clear_error();
    }

    fn follow_place(&mut self) {
        if let Some(place) = self.place.as_deref() {
            self.folder = join_project_place(place, &self.name);
        }
    }

    pub(super) fn pick_place(&mut self, state: &mut AgentState, place: String, effects: &mut Vec<AgentEffect>) {
        self.close_browser();
        effects.push(AgentEffect::SetProjectPlaceText(place.clone()));
        self.place = Some(place);
        self.new_folder_changed(state);
    }

    pub(crate) fn can_use_folder(&self) -> bool {
        self.browse_open
            && !self.browse_loading
            && !self.browse_failed
            && !self.saving
            && self
                .browse_dir
                .as_deref()
                .is_some_and(|dir| dir != "/" && (self.choosing_parent || Some(dir) != self.browse_home.as_deref()))
    }

    pub(super) fn choose_parent(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        if self.place.is_none() || self.browse_open || self.saving || self.clone_is_set() {
            return;
        }
        self.checking = None;
        self.choosing_parent = true;
        state.clear_error();
        self.start_browsing(effects);
    }

    pub(super) fn use_parent(&mut self, state: &mut AgentState, folder: &str, effects: &mut Vec<AgentEffect>) {
        self.pick_place(state, display_folder_path(folder, self.browse_home.as_deref()), effects);
        effects.push(AgentEffect::Focus(FocusTarget::ProjectParent));
    }

    pub(super) fn close_browser(&mut self) {
        self.browse_open = false;
        self.browse_again = false;
        self.choosing_parent = false;
        self.browse_dir = None;
        self.repository = None;
        self.clear_refusal();
    }

    pub(super) fn start_browsing(&mut self, effects: &mut Vec<AgentEffect>) {
        self.clear_refusal();
        self.browse_open = true;
        if self.browse_loading {
            self.browse_again = true;
            return;
        }
        self.browse_loading = true;
        let path = if self.choosing_parent {
            let place = self.place.as_deref().filter(|place| check_folder_path(place).is_ok());
            Some(place.unwrap_or("~").trim_start().into())
        } else if self.making() {
            browse_start_path(&self.folder)
        } else {
            Some("~".into())
        };
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs {
            path,
            exact: false,
        }));
    }

    pub(super) fn finish_browsing(&mut self, result: Result<DirListing, String>, effects: &mut Vec<AgentEffect>) {
        self.browse_loading = false;
        if !self.browse_open || !self.is_open() {
            return;
        }
        if std::mem::take(&mut self.browse_again) {
            self.start_browsing(effects);
            return;
        }
        self.browse_failed = result.is_err();
        match result {
            Ok(listing) => {
                self.browse_home = Some(listing.home);
                self.repository = listing.repository.filter(|root| *root != listing.path);
                self.browse_identity = listing.identity;
                self.browse_dir = Some(listing.path);
                self.browse_parent = listing.parent;
                self.browse_entries = listing.entries;
                self.error = None;
            }
            Err(message) => self.error = Some(message),
        }
    }

    pub(super) fn disconnected(&mut self) -> bool {
        let linked = self.linked.disconnected();
        let paired = if let ProjectPanel::Paired(view) = &mut self.panel {
            view.disconnect();
            true
        } else {
            false
        };
        let lost = self.note_drafts.disconnected();
        let noted = self.notes_mut().is_some_and(|notes| notes.disconnected(lost));
        let reviewing = if let ProjectPanel::ReviewArchive { request, preview, .. } = &mut self.panel {
            request.clear();
            *preview = None;
            true
        } else {
            false
        };
        let reading = matches!(self.panel, ProjectPanel::ArchivedThread { transcript: None, .. });
        let pending = self.saving || self.browse_loading || reviewing || reading;
        if pending {
            let message = match self.panel {
                _ if self.archive_request.is_some() => "Lever disconnected. Check Archived after reconnecting.",
                ProjectPanel::ReviewMove { .. } | ProjectPanel::Moved(_) | ProjectPanel::Recover { .. }
                    if self.saving =>
                {
                    "Lever disconnected before confirming. Check the saved destination after reconnecting."
                }
                _ => "Lever disconnected. Try again when it reconnects.",
            };
            self.clear_refusal();
            self.error = Some(message.into());
        }
        self.archive_request = None;
        self.waiting_archives.clear();
        self.saving = false;
        self.browse_failed |= self.browse_loading;
        self.browse_loading = false;
        self.browse_again = false;
        pending || noted || linked || paired
    }
}

/// Joins a base place (`~/Projects`, `~/Code`, `/home/crowbar`, etc.) with a project name when given.
pub(crate) fn join_project_place(place: &str, name: &str) -> String {
    let place = if place.trim() == "~" { "~" } else { place.trim_start() };
    let base = place.trim_end_matches('/');
    let base = if base.trim().is_empty() { "/" } else { base };
    let trimmed = name.trim();
    if trimmed.is_empty() {
        base.to_string()
    } else if base == "/" {
        format!("/{trimmed}")
    } else {
        format!("{base}/{trimmed}")
    }
}

/// Normalizes a folder input for `list-dirs` browsing while preserving trailing spaces.
pub(crate) fn browse_start_path(folder: &str) -> Option<String> {
    (!folder.trim().is_empty()).then(|| folder.trim_start().to_string())
}

/// Validated `(name, place, path)` arguments for Lever's `make-project` command.
pub(crate) type ProjectFormResult = Result<(Option<String>, Option<String>, Option<String>), String>;

/// Validates the inline "Make this a project" form and returns `(name, place, path)` for Lever.
pub(crate) fn validate_project_form(name: &str, folder: &str, place: Option<&str>) -> ProjectFormResult {
    if let Some(place) = place {
        let name = check_name(name)?;
        check_folder_path(place)?;
        let place_arg = (place != PROJECTS_PLACE).then(|| place.to_string());
        return Ok((Some(name.to_string()), place_arg, None));
    }
    check_folder_path(folder)?;
    Ok((None, None, Some(folder.trim_start().to_string())))
}

fn check_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a project name.".into());
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') || name.chars().any(char::is_control) {
        return Err("Project name must be a single folder name.".into());
    }
    Ok(name)
}

fn check_folder_path(folder: &str) -> Result<(), String> {
    let folder = folder.trim_start();
    if folder.trim().is_empty() {
        return Err("Enter or choose a folder.".into());
    }
    if folder.chars().any(char::is_control) {
        return Err("Folder path contains an invalid character.".into());
    }
    if !folder.starts_with('/') && folder.trim() != "~" && !folder.starts_with("~/") {
        return Err("Enter an absolute folder path or start with ~/.".into());
    }
    Ok(())
}

/// Formats an absolute path using `~` only when Lever has supplied the person's
/// actual home directory.
pub(crate) fn display_folder_path(path: &str, known_home: Option<&str>) -> String {
    if let Some(home) = known_home.map(|h| h.trim_end_matches('/')).filter(|h| !h.is_empty()) {
        if path == home {
            return "~".into();
        }
        if let Some(rest) = path.strip_prefix(home).and_then(|r| r.strip_prefix('/')) {
            return format!("~/{rest}");
        }
    }
    path.to_string()
}
