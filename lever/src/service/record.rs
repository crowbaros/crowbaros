//! The one place Lever's service writes a thread's record: the store, the
//! ends the store has yet to take, and the turns at work, written together
//! so that each thing recorded is written the same way wherever it happens.

mod notes;
mod reads;

pub(super) enum ReadScope {
    Ordinary,
    Chosen,
    Searched,
}

use super::HarnessKey;
use super::journal::{HelperStop, PendingStop, WriteBehindJournal};
use super::own_act::{ImageRecord, OwnAct};
use super::proposed::AssignmentChoices;
use super::turns::{HarnessStart, PendingHelper, TurnDispatch, TurnTracker, Waiting, WorkingSubagent};
use super::wire::{
    Broadcast, EventFrame, PeerReply, ThreadChange, act_event, act_output_event, compaction_event, note_wire,
    queued_event, request_event, store_failed, subagent_act_event, subagent_text_event, text_event, thought_event,
    thread_moved, thread_updated, unix_now, video_event,
};
use crate::attachments::{StillPicture, VideoFile, ViewedPicture};
use crate::harness::{LimitedSession, SessionHistory};
use crate::log::{Event, Log};
use crate::project::actions::{ActionProject, CopySetup};
use crate::project::copies::removal::{Approved, Inspection, Outcome, Plan, Recovery};
use crate::project::copies::version::StartingPaths;
use crate::project::copies::{CopyPage, CopyPlan, CopyUse};
use crate::project::{Folder, ForkChoice, PreparedProject, ProjectError, ProjectPaths};
use crate::store::{
    ActPatch, ActPlace, ActRecord, Admission, ArchiveScope, AssignedTurn, AssignmentAnswer, AssignmentProgress,
    CheckedFolder, CommitThreadMove, CopyAdmission, CopyLaunch, DelegateGroup, DelegatePlan, DelegateThread,
    DiscussionPage, DiscussionScope, DiscussionSeat, FinishedTask, FleetContact, GoalPageOptions, GroupStop,
    IncomingAssignment, IncomingResult, LeftAct, NewNotice, NewQueuedTurn, NewRequest, NewTaskMessage, NewThread,
    NewThreadMove, NewVideo, NoteInput, OutgoingTask, PendingMoveUpdate, PlacesTaken, PostResult, PrerequisiteResult,
    PriorMessage, ProjectStop, QueuedRecord, ReminderTarget, RequestRecord, ResultRead, RunningTasks, Said,
    SameSessionTarget, SavedAccess, SideLink, Speaker, StoppedGroupInputs, Store, SubagentActPatch, SubagentPatch,
    SubagentRecord, SubagentSummary, TaskEnding, TaskEvidence, TaskResult, TaskResultPage, TaskReturn, TaskStop,
    ThreadMeta, ThreadMoveRecord, ThreadRecord, ThreadSummary, TitleBy, TurnRecord, UntoldTask, VideoSource,
    ViewedFiles, WaitRecord, WaitingTask,
};
use crowbar_protocol::lever::{
    ActState, Assignment, ErrorCode, FleetPair, FleetTaskId, FleetTaskReceipt, FleetTaskState, FleetWork,
    RECORDING_ACT, StartNeed, TOOL_GENERATE_IMAGE,
};
use crowbar_protocol::lever::{
    ChangeGoal, ChooseForkCopy, CopyFolder, CopyUser, CreateProjectCopy, DelegateOutcome, DelegateReceipt,
    EarlierLaunch, ForkOrigin, ForkThread, GoalActor, GoalChanged, GoalHold, GoalPage, GoalWork, IntegrationGoal,
    LaunchThread, LaunchWorkspace, ProjectCopies, ProjectCopy, ProjectGoals, ProjectStart, ProjectSummary,
    ReviewCopies, SetProjectStart,
};
use crowbar_protocol::lever::{
    CompactionState, Event as WireEvent, HistoryLink, HistoryPage, HistoryPassage, ParentActivity, PendingRequest,
    QueuedState, RequestLink, RequestState, ShareRequestState, SubagentState, TaskChild, TaskHistory, TaskParent,
    TaskReport, TaskSummary, TurnFailure, TurnOrigin, TurnState,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

pub(super) struct ProjectCatalog {
    pub(super) projects: Vec<ProjectSummary>,
    pub(super) hidden: Vec<ProjectSummary>,
}

impl ProjectCatalog {
    fn new(store: &Store, projects: Vec<ProjectSummary>) -> Result<Self, ProjectError> {
        Ok(Self {
            projects,
            hidden: store.hidden_projects()?,
        })
    }
}

/// A thread's record as it is to be read: what the store holds, with the
/// ends the store has yet to take and what works and waits now.
pub(super) struct Recorded<'a> {
    store: &'a Store,
    journal: &'a WriteBehindJournal,
    turns: &'a TurnTracker,
}

/// What it takes to write a thread's record.
pub(super) struct Recorder<'a> {
    store: &'a Store,
    journal: &'a mut WriteBehindJournal,
    turns: &'a mut TurnTracker,
}

pub(super) enum InputSource {
    Withdrawn,
    Personal,
    Assigned(Vec<AssignedTurn>),
}

pub(super) struct ReadOnlyLink {
    pub(super) thread: String,
    pub(super) independent: bool,
    pub(super) task: String,
    pub(super) can_delegate: bool,
}

pub(super) struct RecordedGroup {
    pub(super) receipt: DelegateReceipt,
    pub(super) turns: Vec<u64>,
    pub(super) broadcasts: Vec<Broadcast>,
}

pub(super) fn task_event(thread: String, task: TaskSummary) -> Broadcast {
    Broadcast {
        thread_id: thread.clone(),
        message: WireEvent::Task {
            thread,
            task: Box::new(task),
        }
        .into(),
    }
}

fn placed(act: ActRecord, turn: u64, subagent: Option<&str>) -> ActPlace {
    ActPlace {
        id: act.id,
        turn,
        subagent: subagent.map(str::to_owned),
        kind: act.kind,
        title: act.title,
        state: act.state,
    }
}

impl<'a> Recorded<'a> {
    pub(super) fn has_private_outcomes(&self, thread: &str) -> bool {
        self.store
            .private_outcomes(thread)
            .is_ok_and(|outcomes| outcomes.is_some())
    }

    pub(super) fn integration_later_work(
        &self,
        project: &str,
        source: &crate::project::recovery::integration::SelectedCopy,
    ) -> Result<bool, ProjectError> {
        self.store.integration_later_work(project, source)
    }

    pub(super) fn generated_image_file(
        &self,
        thread: &str,
        id: &str,
    ) -> Result<Option<crate::attachments::PictureFile>, String> {
        if self.being_deleted(thread) {
            return Ok(None);
        }
        self.store.generated_image_file(thread, id)
    }

    /// The act a harness's call stands for, unless its thread is being
    /// deleted.
    pub(super) fn act_of_call(&self, thread: &str, subagent: Option<&str>, call: &str) -> Option<ActPlace> {
        (!self.being_deleted(thread))
            .then(|| self.store.act_of_call(thread, subagent, call).ok().flatten())
            .flatten()
    }

    /// Whether an act is still in the record of a thread that is not being
    /// deleted.
    pub(super) fn act_stands(&self, thread: &str, act: &ActPlace) -> bool {
        !self.being_deleted(thread) && self.store.act_stands(thread, act).is_ok_and(|stands| stands)
    }

    pub(super) fn done_acts(&self, thread: &str, turn: u64, subagent: Option<&str>) -> Vec<(String, ActPlace)> {
        self.store.done_acts(thread, turn, subagent).unwrap_or_default()
    }

    pub(super) fn viewed_files(&self, thread: &str, id: &str) -> Result<Option<ViewedFiles>, String> {
        if self.being_deleted(thread) {
            return Ok(None);
        }
        self.store.viewed_files(thread, id)
    }

    /// Reads the thumbnails and stills of a turn, which a thread's record is
    /// read without.
    pub(super) fn fill_pictures(&self, thread: &str, turn: &mut TurnRecord) {
        self.store.fill_viewed_thumbnails(thread, turn);
        self.store.fill_video_stills(thread, turn);
    }

    /// Who said something, in a thread or in any, that has yet to be read for
    /// videos, each with how much of it was.
    pub(super) fn speakers_to_read(&self, thread: Option<&str>) -> Vec<(Speaker, u64)> {
        self.turns.speakers_to_read(thread)
    }

    /// Whether a turn or a subagent still works.
    pub(super) fn speaks(&self, speaker: &Speaker) -> bool {
        match &speaker.subagent {
            Some(subagent) => self.turns.is_working_subagent(subagent),
            None => self.turns.working_turn_number(&speaker.thread) == Some(speaker.turn),
        }
    }

    pub(super) fn asked_to_stop(&self, speaker: &Speaker) -> bool {
        self.stop_caught(&speaker.thread, speaker.turn)
            || speaker
                .subagent
                .as_deref()
                .is_some_and(|subagent| self.subagent_stop_asked(subagent))
    }

    pub(super) fn said(&self, speaker: &Speaker, already: u64) -> Result<Option<Said>, String> {
        if self.being_deleted(&speaker.thread) {
            return Ok(None);
        }
        self.store.said(speaker, already)
    }

    /// The folder a relative path in what a speaker said begins at.
    pub(super) fn folder(&self, speaker: &Speaker) -> Option<String> {
        let working = self
            .turns
            .working_turn(&speaker.thread)
            .filter(|active| active.turn == speaker.turn);
        match working {
            Some(active) => Some(active.cwd.clone()),
            None => self.meta(&speaker.thread).ok().flatten().map(|meta| meta.cwd),
        }
    }

    pub(super) fn video_source(&self, thread: &str, id: &str) -> Result<Option<VideoSource>, String> {
        if self.being_deleted(thread) {
            return Ok(None);
        }
        self.store.video_source(thread, id)
    }

    /// The folder Lever keeps its state in.
    pub(super) fn state_dir(&self) -> Option<&std::path::Path> {
        self.store.path().parent()
    }

    pub(super) fn read_changes(
        &self,
        thread: &str,
        turn: u64,
        file: Option<u32>,
    ) -> Result<Option<crate::store::ChangeData>, ProjectError> {
        if self.being_deleted(thread) {
            return Ok(None);
        }
        self.store.read_changes(thread, turn, file)
    }

    pub(super) fn registered_identities(&self) -> Result<Option<Vec<String>>, ProjectError> {
        self.store.registered_identities()
    }

    pub(super) fn change_target(
        &self,
        thread: &str,
        turn: u64,
    ) -> Result<Option<crate::store::ChangeTarget>, ProjectError> {
        if self.being_deleted(thread) {
            return Ok(None);
        }
        self.store.change_target(thread, turn)
    }

    pub(super) fn recovery_points(&self) -> Result<std::collections::BTreeSet<String>, ProjectError> {
        self.store.recovery_points()
    }

    pub(super) fn recovery_turns(
        &self,
        request: &crowbar_protocol::lever::PreviewRecoveryPoint,
    ) -> Result<crate::store::SelectedTurns, ProjectError> {
        if self.being_deleted(&request.thread) {
            return Ok(Default::default());
        }
        self.store.recovery_turns(&request.thread, request.turn, &request.scope)
    }

    pub(super) fn goal_application_points(&self, goal: Option<&str>) -> Result<Vec<String>, ProjectError> {
        self.store.goal_application_points(goal)
    }

    pub(super) fn turn_point(
        &self,
        thread: &str,
        turn: u64,
        project: &str,
    ) -> Result<Option<(i64, String)>, ProjectError> {
        self.store.turn_point(thread, turn, project)
    }

    pub(super) fn turn_reports(&self, turn: i64) -> crate::project::recovery::ReadReports {
        self.store.turn_reports(turn)
    }

    pub(super) fn project_start(&self, id: &str) -> Result<(String, ProjectStart), ProjectError> {
        self.store.project_start(id)
    }

    pub(super) fn outside_projects(&self, folders: &[Folder]) -> Result<bool, ProjectError> {
        self.store.outside_projects(folders)
    }

    pub(super) fn starting_project(
        &self,
        requested: Option<&str>,
        folders: &[Folder],
    ) -> Result<crate::store::ThreadProject, ProjectError> {
        self.store.starting_project(requested, folders)
    }

    pub(super) fn project_for_new_thread(
        &self,
        requested: Option<&str>,
        workspace: Option<&LaunchWorkspace>,
        folders: &[Folder],
    ) -> Result<crate::store::ThreadProject, ProjectError> {
        self.store.project_for_new_thread(requested, workspace, folders)
    }

    pub(super) fn fork_choice(&self, choice: &ChooseForkCopy) -> Result<Box<ForkChoice>, ProjectError> {
        self.store.fork_choice(choice)
    }

    pub(super) fn copy_plan(&self, request: &CreateProjectCopy) -> Result<CopyPlan, ProjectError> {
        self.store.copy_plan(request)
    }

    pub(super) fn removal_plan(&self, target: ReviewCopies, caller: Option<&str>) -> Result<Plan, ProjectError> {
        self.store.removal_plan(target, caller)
    }

    pub(super) fn version_plan(&self, parent: &str, task: &str, revised: Option<u64>) -> Result<Plan, ProjectError> {
        self.store.version_plan(parent, task, revised)
    }

    pub(super) fn integration_source(
        &self,
        copy: &ProjectCopy,
        users: &[String],
    ) -> Result<crate::project::recovery::integration::Source, ProjectError> {
        self.store.integration_source(copy, users)
    }

    pub(super) fn copy_goals(&self, copy: &str) -> Result<Vec<Option<GoalWork>>, ProjectError> {
        self.store.copy_goals(copy)
    }

    pub(super) fn version_goal(&self, project: &str, group: &str) -> Result<Option<IntegrationGoal>, ProjectError> {
        let goal = self.store.version_goal(project, group)?;
        if let Some(goal) = &goal {
            self.check_goal_owner(project, &goal.thread)?;
        }
        Ok(goal)
    }

    pub(super) fn goal_alternative(&self, copy: &str) -> Result<Option<(String, String)>, ProjectError> {
        self.store.goal_alternative(copy)
    }

    pub(super) fn integration_turn(&self, thread: &str, turn: u64) -> Result<Option<GoalWork>, ProjectError> {
        self.store.integration_turn(thread, turn)
    }

    pub(super) fn integration_goal(&self, project: &str, work: &GoalWork) -> Result<IntegrationGoal, ProjectError> {
        let goal = self.store.integration_goal(project, &work.goal)?;
        self.check_goal_work(project, &goal.thread, work)?;
        Ok(goal)
    }

    pub(super) fn applied_goal(&self, project: &str, point: &str) -> Result<Option<IntegrationGoal>, ProjectError> {
        let goal = self.store.applied_goal(project, point)?;
        if let Some(goal) = &goal {
            self.check_goal_owner(project, &goal.thread)?;
        }
        Ok(goal)
    }

    pub(super) fn interrupted_removals(&self) -> Result<Recovery, ProjectError> {
        self.store.interrupted_removals()
    }

    pub(super) fn check_kept_copy(&self, thread: &str) -> Result<(), ProjectError> {
        self.store.check_kept_copy(thread)
    }

    pub(super) fn copies_directory(&self) -> Result<std::path::PathBuf, ProjectError> {
        self.store.copies_directory()
    }

    pub(super) fn managed_copy(&self, project: &str, id: &str) -> Result<Box<ProjectCopy>, ProjectError> {
        self.store.managed_copy(project, id)
    }

    pub(super) fn other_working_folders(
        &self,
        copy: &ProjectCopy,
        caller: Option<&str>,
    ) -> Result<Option<BTreeSet<String>>, ProjectError> {
        self.store.other_working_folders(copy, caller)
    }

    pub(super) fn thread_copy(&self, thread: &str) -> Result<Option<Box<ProjectCopy>>, ProjectError> {
        self.store.thread_copy(thread)
    }

    pub(super) fn project_folder_around(
        &self,
        thread: &str,
        cwd: &str,
        admitted: Option<CopyAdmission<'_>>,
    ) -> Result<Option<(String, CopyFolder)>, ProjectError> {
        self.store.project_folder_around(thread, cwd, admitted)
    }

    pub(super) fn copy_threads(&self, copy: &ProjectCopy) -> Result<Vec<CopyUser>, ProjectError> {
        self.store.copy_threads(copy)
    }

    pub(super) fn copy_for_thread(&self, thread: &str) -> Result<Option<(Box<ProjectCopy>, bool)>, ProjectError> {
        self.store.copy_for_thread(thread)
    }

    pub(super) fn copy_source_visible(&self, copy: &ProjectCopy) -> Result<bool, ProjectError> {
        self.store.copy_source_visible(copy)
    }

    pub(super) fn in_another_project(&self, thread: &str, copy: &ProjectCopy) -> Result<bool, ProjectError> {
        self.store.in_another_project(thread, copy)
    }

    pub(super) fn copy_in_path(&self, cwd: &str) -> Result<Option<(Box<ProjectCopy>, bool)>, ProjectError> {
        self.store.copy_in_path(cwd)
    }

    pub(super) fn delegates_copy(&self, cwd: &str) -> Result<Option<ProjectCopy>, ProjectError> {
        self.store.delegates_copy(cwd)
    }

    pub(super) fn checked_copy_folder_matches(
        &self,
        cwd: &str,
        folders: &[Folder],
        checked_copy: bool,
    ) -> Result<bool, ProjectError> {
        self.store.copy_folder_path_matches(cwd, folders, checked_copy)
    }

    pub(super) fn child_thread(&self, thread: &str) -> Result<bool, ProjectError> {
        self.store.child_thread(thread)
    }

    pub(super) fn has_attached_side(&self, parent: &str) -> Result<bool, String> {
        self.store.has_attached_side(parent)
    }

    pub(super) fn copy_for_move(
        &self,
        request: &crowbar_protocol::lever::MoveToProject,
    ) -> Result<Option<Box<crate::project::CopyReturn>>, ProjectError> {
        self.store.copy_for_move(request)
    }

    pub(super) fn copy_setup(&self, copy: &ProjectCopy) -> Result<Option<CopySetup>, ProjectError> {
        self.store.copy_setup(copy)
    }

    pub(super) fn saved_workspace(
        &self,
        source: Option<&str>,
        request: &LaunchThread,
    ) -> Result<Option<LaunchWorkspace>, ProjectError> {
        self.store.saved_workspace(source, request)
    }

    pub(super) fn earlier_launch(&self, project: &str, id: &str) -> Result<Option<EarlierLaunch>, ProjectError> {
        self.store.earlier_launch(project, id)
    }

    pub(super) fn project_copies(
        &self,
        query: &ProjectCopies,
        pending: &[&str],
        with_held_for_tasks: bool,
    ) -> Result<CopyPage, ProjectError> {
        self.store.project_copies(query, pending, with_held_for_tasks)
    }

    pub(super) fn unstarted_copies(&self) -> Result<Vec<ProjectCopy>, ProjectError> {
        self.store.unstarted_copies()
    }

    pub(super) fn copy_unstarted(&self, copy: &ProjectCopy) -> Result<bool, ProjectError> {
        self.store.copy_unstarted(copy)
    }

    pub(super) fn copy_uses(&self, page: &CopyPage) -> Result<Vec<CopyUse>, ProjectError> {
        self.store.copy_uses(page)
    }

    pub(super) fn free_copy(&self, copy: &ProjectCopy) -> Result<BTreeSet<String>, ProjectError> {
        self.store.free_copy(copy)
    }

    pub(super) fn threads_writing(&self) -> Result<Vec<crate::project::ThreadAtWork>, String> {
        let mut writing = Vec::new();
        for thread in self.store.at_work(&self.turns.threads_at_work().collect())? {
            if super::Service::mode_writes(&thread.mode) && self.read_only_thread(&thread.thread)?.is_none() {
                writing.push(thread);
            }
        }
        Ok(writing)
    }

    pub(super) fn conversation_target(
        &self,
        project: &str,
        receipt: Option<(&str, &[u8; 32])>,
    ) -> Result<crate::store::ConversationTarget, ProjectError> {
        self.store.conversation_target(project, receipt)
    }

    fn check_goal_owner(&self, project: &str, thread: &str) -> Result<(), ProjectError> {
        if !self.being_deleted(thread)
            && !self.holds_old_session(thread)
            && let Some(meta) = self.meta(thread).map_err(ProjectError::Storage)?
            && self.stored_project(thread, &meta.cwd)?.as_deref() == Some(project)
        {
            return Ok(());
        }
        Err(ProjectError::Changed("Reopen the project to check its conversation."))
    }

    pub(super) fn check_goal_work(
        &self,
        project: &str,
        thread: &str,
        work: &crowbar_protocol::lever::GoalWork,
    ) -> Result<(), ProjectError> {
        self.check_goal_owner(project, thread)?;
        self.store.check_goal_work(project, thread, work)
    }

    pub(super) fn is_goal_conversation(&self, thread: &str) -> bool {
        self.store
            .goal_conversation(thread)
            .ok()
            .flatten()
            .is_some_and(|project| self.check_goal_owner(&project, thread).is_ok())
    }

    pub(super) fn routing_source(
        &self,
        thread: &str,
        turn: u64,
    ) -> Result<(String, Option<crowbar_protocol::lever::GoalWork>), ProjectError> {
        let source = self.store.routing_source(thread, turn)?;
        self.check_goal_owner(&source.0, thread)?;
        Ok(source)
    }

    pub(super) fn protected_brief(&self, request: &DelegateGroup) -> Result<bool, String> {
        Ok(self.store.note_reader(&request.thread, request.turn)?.is_some())
    }

    pub(super) fn check_goal_route(&self, request: &DelegateGroup) -> Result<(), ProjectError> {
        if let Some((_, goal)) = request.linked_goal() {
            self.check_goal_owner(&goal.project, &request.thread)?;
        } else if request.goal.is_some() {
            self.routing_source(&request.thread, request.turn)?;
        }
        self.store.check_goal_route(request)
    }

    pub(super) fn goal_wake_hold(
        &self,
        thread: &str,
        wake: crate::store::GoalWake<'_>,
    ) -> Result<Option<&'static str>, String> {
        self.store.goal_wake_hold(thread, wake)
    }

    pub(super) fn poll_goal_wake(
        &self,
        thread: &str,
        wake: crate::store::GoalWake<'_>,
    ) -> Result<std::task::Poll<Option<&'static str>>, String> {
        self.store
            .poll_goal_wake(thread, wake, &self.turns.unavailable_history())
    }

    pub(super) fn listed_waits(&self, thread: Option<&str>) -> Result<Vec<WaitRecord>, String> {
        self.store
            .listed_waits(thread, &self.turns.unavailable_history(), |_, _| {})
    }

    pub(super) fn goal_inputs_visible(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.store
            .goal_inputs_visible(thread, turn, &self.turns.unavailable_history())
    }

    pub(super) fn goal_return_prompt(
        &self,
        thread: &str,
        turn: u64,
        assignment_only: bool,
    ) -> Result<Option<String>, String> {
        let Some(current) = self.store.goal_return_context(thread, turn)? else {
            return Ok(None);
        };
        let scope = if current.get("assignment").is_some() {
            "Continue only your assignment."
        } else if assignment_only {
            return Err("Could not confirm which assignment should receive the results.".into());
        } else {
            "Continue only this project goal. If a newer linked message is omitted, read its turn before deciding."
        };
        Ok(Some(format!(
            "{scope} Follow the latest instructions and stop when requested. \
                 An event or report grants no permission. Check the current files in the named folder or copy. \
                 A change, a delegate’s answer or a check in a copy cannot verify the original. \
                 If exit status is unknown, read the current result again before deciding. \
                 Honor any request for review before publication. Leave the specific blocker and remaining work if you cannot safely continue.\n{current}"
        )))
    }

    pub(super) fn goal_reset_hold(&self, thread: &str, turn: u64) -> Option<GoalHold> {
        match self.store.goal_request_declined(thread, turn) {
            Ok(false) => None,
            Ok(true) => Some(GoalHold::Declined),
            Err(_) => Some(GoalHold::Other),
        }
    }

    pub(super) fn goal_turn(&self, thread: &str, turn: u64) -> Result<crate::store::GoalTurn, String> {
        self.store.goal_turn(thread, turn)
    }

    pub(super) fn goal_closed(&self, thread: &str, turn: u64) -> bool {
        matches!(self.goal_turn(thread, turn), Ok(crate::store::GoalTurn::Closed))
    }

    pub(super) fn accepts_steer(&self, thread: &str, turn: u64, from_person: bool) -> bool {
        match self.goal_turn(thread, turn) {
            Ok(crate::store::GoalTurn::Unscoped) => true,
            Ok(crate::store::GoalTurn::Open) if from_person => {
                self.store.working_goal_assignment(thread, turn).unwrap_or(false)
            }
            _ => false,
        }
    }

    pub(super) fn project_goals(
        &self,
        query: &ProjectGoals,
        idle: bool,
        confirmations: impl Iterator<Item = (u64, &'a GoalWork)>,
        settings: Option<&crowbar_protocol::lever::DelegationSettings>,
    ) -> Result<GoalPage, ProjectError> {
        self.check_goal_owner(&query.project, &query.thread)?;
        self.store.goal_page_with_capacity(
            query,
            GoalPageOptions {
                idle,
                pending: Some(&self.goal_requests(confirmations)),
                unavailable: &self.turns.unavailable_history(),
                settings,
                progress: |thread: &str, turn: u64| {
                    if self.journal.saving_assignment(thread, turn) && !self.turns.has_live_session_work(thread) {
                        return Some(AssignmentProgress::Saving);
                    }
                    self.turns
                        .working_prompt(thread, turn)
                        .filter(|work| matches!(work.dispatch, TurnDispatch::PromptInFlight { .. }))
                        .map(|_| AssignmentProgress::Dispatched)
                },
                handoff_limit: None,
            },
        )
    }

    pub(super) fn goal_handoff(
        &self,
        thread: &str,
        confirmations: impl Iterator<Item = (u64, &'a GoalWork)>,
    ) -> Result<GoalPage, ProjectError> {
        let project = self.store.goal_conversation(thread)?.ok_or(ProjectError::Changed(
            "The project conversation changed. Reopen the project to check its goals.",
        ))?;
        self.check_goal_owner(&project, thread)?;
        let query = ProjectGoals {
            version: crowbar_protocol::lever::GOAL_VERSION,
            project,
            thread: thread.into(),
            goal: None,
            source_turn: None,
            after: None,
            request: None,
        };
        self.store.goal_page(
            &query,
            false,
            &self.goal_requests(confirmations),
            &self.turns.unavailable_history(),
            Some(super::goal_account::HANDOFF_GOALS),
        )
    }

    fn goal_requests(
        &self,
        confirmations: impl Iterator<Item = (u64, &'a GoalWork)>,
    ) -> Vec<crate::store::GoalRequest<'_>> {
        let targets = confirmations.collect::<HashMap<_, _>>();
        self.request_links(None)
            .map(|(link, _, helper)| {
                let target = if !link.share
                    && helper.is_none()
                    && let Some(waiting) = self.waiting_request(&link.request)
                    && let super::turns::RequestTarget::Bridge(peer) = waiting.target
                {
                    targets.get(&peer).copied()
                } else {
                    None
                };
                crate::store::GoalRequest { link, helper, target }
            })
            .collect()
    }

    pub(super) fn goal_source_available(
        &self,
        query: &crowbar_protocol::lever::OpenGoalSource,
        confirmations: impl Iterator<Item = (u64, &'a GoalWork)>,
    ) -> Result<bool, ProjectError> {
        self.check_goal_owner(&query.project, &query.thread)?;
        self.store.goal_source_available(
            query,
            &self.goal_requests(confirmations),
            &self.turns.unavailable_history(),
        )
    }

    pub(super) fn draft_settled(&self, key: &str) -> Result<bool, String> {
        self.store.draft_settled(key)
    }

    pub(super) fn action_project(&self, id: &str) -> Result<ActionProject, ProjectError> {
        self.store.action_project(id)
    }

    pub(super) fn action_copy(&self, project: &str, path: &str, pending: &[&str]) -> Result<ProjectCopy, ProjectError> {
        self.store.action_copy(project, path, pending)
    }

    pub(super) fn project_page(
        &self,
        request: &crowbar_protocol::lever::ListProjects,
        owner: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<Vec<(String, usize)>, ProjectError> {
        let mut rows = self
            .store
            .project_page(request, owner.map(|(_, project)| project), limit)?;
        if let Some((caller, _)) = owner
            && let Some((_, count)) = rows.first_mut()
        {
            let unavailable = self.turns.unavailable_history();
            *count = self
                .store
                .agent_history_page(caller, &unavailable, 0, 0)
                .map_err(ProjectError::Storage)?
                .1;
        }
        Ok(rows)
    }

    pub(super) fn project_for_action(
        &self,
        selected: &str,
        owner: Option<&str>,
    ) -> Result<crate::store::LaunchProject, ProjectError> {
        self.store.resolve_project(Some(selected), None, owner)
    }

    pub(super) fn launch_project(
        &self,
        project: Option<&str>,
        path: Option<&str>,
    ) -> Result<crate::store::LaunchProject, ProjectError> {
        self.store.launch_project(project, path)
    }

    pub(super) fn follows_brief(&self, thread: &str) -> bool {
        !matches!(self.read_only_thread(thread), Ok(None))
    }

    pub(super) fn guided_project(&self, thread: &str, cwd: &str) -> Option<String> {
        self.store.guided_project(thread, cwd).ok().flatten()
    }

    pub(super) fn project_folder_over(&self, project: &str, cwd: &std::path::Path) -> Option<std::path::PathBuf> {
        let project = self
            .store
            .projects()
            .ok()?
            .into_iter()
            .chain(self.store.hidden_projects().ok()?)
            .find(|known| known.id == project)?;
        std::iter::once(project.primary)
            .chain(project.folders)
            .map(std::path::PathBuf::from)
            .filter(|folder| cwd.starts_with(folder))
            .max_by_key(|folder| folder.components().count())
    }

    pub(super) fn session_instructions(&self, session: &str, through: Option<u64>) -> Option<crate::guidance::Held> {
        self.store.session_instructions(session, through).ok().flatten()
    }

    pub(super) fn started_instructions(&self, thread: &str) -> Option<crate::guidance::Held> {
        self.store.started_instructions(thread).ok().flatten()
    }

    pub(super) fn stored_project(&self, thread: &str, cwd: &str) -> Result<Option<String>, ProjectError> {
        self.store
            .stored_project(thread, cwd)
            .map(|owner| owner.map(|(id, _)| id))
    }

    pub(super) fn verified_project(
        &self,
        thread: &str,
        cwd: &str,
        folders: &[Folder],
    ) -> Result<Option<String>, ProjectError> {
        self.store.verified_project(thread, cwd, folders)
    }

    pub(super) fn pending_launch_folder(
        &self,
        thread: &str,
        cwd: &str,
        instance: &str,
        mode: &str,
    ) -> Result<Option<crate::store::LaunchFolder>, String> {
        self.store.pending_launch_folder(thread, cwd, instance, mode)
    }

    pub(super) fn prior_launch(
        &self,
        source: Option<&str>,
        request: &crowbar_protocol::lever::LaunchThread,
        project: Option<&str>,
        folders: &[Folder],
    ) -> Result<Option<crowbar_protocol::lever::ThreadLaunch>, ProjectError> {
        let prior = self.store.prior_launch(source, request, project, folders)?;
        if let Some(receipt) = &prior {
            let available = match (source, project) {
                (Some(caller), Some(project)) => matches!(
                    self.agent_history_access(caller, &receipt.thread_id),
                    Some(crate::store::HistoryAccess::Project(id)) if id == project
                ),
                _ => !self.being_deleted(&receipt.thread_id),
            };
            if !available {
                return Err(ProjectError::Invalid(
                    "That launch is no longer available here. No new thread was started.".into(),
                ));
            }
        }
        Ok(prior)
    }

    pub(super) fn held_report_folder(
        &self,
        after: &str,
        owner: Option<&str>,
    ) -> Result<Option<crate::store::ReportFolder>, ProjectError> {
        self.store.held_report_folder(after, owner)
    }

    pub(super) fn project_paths(&self) -> Result<BTreeMap<String, ProjectPaths>, ProjectError> {
        self.store.project_paths()
    }

    pub(super) fn projects(&self) -> Result<ProjectCatalog, ProjectError> {
        ProjectCatalog::new(self.store, self.store.projects()?)
    }

    pub(super) fn catalog_folder_matches(&self, thread: &str, folders: &[Folder]) -> bool {
        self.check_catalog_folder(thread, folders).unwrap_or(false)
    }

    pub(super) fn check_catalog_folder(&self, thread: &str, folders: &[Folder]) -> Result<bool, ProjectError> {
        self.store.catalog_folder_matches(thread, folders)
    }

    pub(super) fn recovery_paths(
        &self,
        request: &crowbar_protocol::lever::RecoverProjectFolder,
    ) -> Result<BTreeSet<String>, ProjectError> {
        self.store.recovery_paths(request)
    }

    pub(super) fn recovery_threads(
        &self,
        request: &crowbar_protocol::lever::RecoverProjectFolder,
        recovered: &crate::project::RecoveredFolder,
    ) -> Result<Vec<crate::store::RecoveredThread>, ProjectError> {
        self.store.recovery_threads(request, recovered)
    }

    pub(super) fn reserved_project_folders(&self) -> Result<Vec<Folder>, ProjectError> {
        self.store.reserved_project_folders()
    }

    pub(super) fn agent_project_folders(&self, thread: &str) -> Result<BTreeSet<String>, ProjectError> {
        self.store.agent_project_folders(thread)
    }

    pub(super) fn pending_project_folders(&self, deferred: &[String]) -> Result<Vec<String>, ProjectError> {
        self.store.pending_project_folders(deferred)
    }

    pub(super) fn attached_children(&self, thread: &str, turn: Option<u64>) -> Result<Vec<String>, String> {
        self.store.attached_children(thread, turn)
    }

    pub(super) fn inputs_to_stop(
        &self,
        root: Option<&str>,
        turn: Option<u64>,
        threads: &[String],
    ) -> Result<Vec<TaskChild>, String> {
        match (root, turn) {
            (Some(thread), Some(turn)) => self.store.input_turns_for_stop(thread, turn),
            _ => self.store.input_turns_on_threads(root, threads),
        }
    }

    pub(super) fn active_task_parents(&self, thread: Option<&str>, turn: Option<u64>) -> HashSet<&str> {
        self.turns.active_task_parents(thread, turn)
    }

    pub(super) fn known_children(&self, thread: &str, turn: Option<u64>) -> Vec<String> {
        self.turns.known_children(thread, turn)
    }

    pub(super) fn stop_pending(&self, thread: Option<&str>) -> bool {
        self.journal.stop_pending(thread)
    }

    pub(super) fn finding_desktop_asks(&self, thread: &str) -> bool {
        self.journal.finding_desktop_asks(thread)
    }

    pub(super) fn desktop_ask_ended(&self, id: &str) -> bool {
        self.journal.desktop_ask_ended(id)
    }

    pub(super) fn work_stop_pending(&self, thread: &str) -> bool {
        self.journal.work_stop_pending(thread)
    }

    pub(super) fn parent_stop_pending(&self, thread: &str, turn: Option<u64>) -> bool {
        self.journal.work_stop_pending(thread)
            || self.journal.stop_pending(Some(thread)) && self.store.has_deferred_steer(thread, None).unwrap_or(true)
            || self
                .journal
                .stopping_groups()
                .any(|id| self.store.thread_stop_includes_group(thread, turn, id).unwrap_or(true))
    }

    pub(super) fn group_work_stop_pending(&self, group: &str) -> bool {
        self.journal
            .stopping_groups()
            .any(|id| self.store.group_stop_includes_group(group, id).unwrap_or(true))
    }

    pub(super) fn task_pending(&self, thread: &str) -> bool {
        self.journal.task_pending(thread)
    }

    pub(super) fn new(store: &'a Store, journal: &'a WriteBehindJournal, turns: &'a TurnTracker) -> Self {
        Self { store, journal, turns }
    }

    pub(super) fn access_config(&self, thread_id: &str) -> Result<Option<(String, String)>, String> {
        self.store.access_config(thread_id)
    }

    pub(super) fn received_unreviewed(&self, thread: &str) -> Result<bool, String> {
        self.store.received_unreviewed(thread)
    }

    pub(super) fn allows_unreviewed(&self, thread: &str) -> Result<bool, String> {
        self.store.allows_unreviewed(thread)
    }

    pub(super) fn assignment_project_matches(&self, child: &str, turn: u64) -> Result<bool, String> {
        self.store.assignment_project_matches(child, turn)
    }

    pub(super) fn check_assignment_project(&self, child: &str, turn: u64) -> Result<(), ProjectError> {
        self.store.check_assignment_project(child, turn)
    }

    pub(super) fn assigned_mode(&self, child: &str, turn: u64) -> Result<Option<String>, String> {
        self.store.assigned_mode(child, turn)
    }

    pub(super) fn saved_access(&self, thread: &str) -> Result<SavedAccess, String> {
        self.store.saved_access(thread)
    }

    pub(super) fn source_access(&self, thread: &str, cwd: &str) -> Result<bool, String> {
        Ok(self
            .store
            .session_access(thread, true)?
            .is_some_and(|(_, path)| path == cwd))
    }

    pub(super) fn needs_task_handoff(&self, thread: &str) -> Result<bool, String> {
        Ok(self.store.task_handoff_pending(thread)? || self.delegate_count(thread)? != 0)
    }

    pub(super) fn has_open_goals(&self, thread: &str) -> Result<bool, String> {
        self.store
            .has_open_goals(thread)
            .map_err(|error| error.message().to_owned())
    }

    pub(super) fn goal_file_observation(&self, thread: &str, turn: u64) -> Option<(String, serde_json::Value)> {
        self.store.goal_file_observation(thread, turn)
    }

    pub(super) fn needs_parent_handoff(&self, thread: &str) -> Result<bool, String> {
        Ok(self.needs_task_handoff(thread)? || self.has_open_goals(thread)?)
    }

    pub(super) fn deferred_goal_move_matches(&self, thread: &str) -> Result<Option<bool>, String> {
        self.store.deferred_goal_move_matches(thread)
    }

    pub(super) fn tasks_running(&self, thread: &str) -> Result<bool, String> {
        Ok(self.store.tasks_collecting(thread)? || self.delegate_count(thread)? != 0)
    }

    pub(super) fn pending_task_move(&self, thread: &str) -> Result<bool, String> {
        Ok(self.meta(thread)?.is_some_and(|meta| meta.has_pending_move()) && self.needs_parent_handoff(thread)?)
    }

    pub(super) fn task_folder_matches(
        &self,
        thread: &str,
        folder: &CheckedFolder,
        evidence: TaskEvidence<'_>,
    ) -> Result<bool, String> {
        self.store.task_folder_matches(thread, &folder.identity, evidence)
    }

    pub(super) fn task_session_available(
        &self,
        thread: &str,
        session: &str,
        peers: &[String],
        key: &str,
    ) -> Result<bool, String> {
        self.store.task_session_available(thread, session, peers, key)
    }

    pub(super) fn attachments_dir(&self, thread: &str) -> Option<std::path::PathBuf> {
        self.thread_dir("attachments", thread)
    }

    pub(super) fn remove_limited_home(&self, thread: &str) -> std::io::Result<()> {
        let home = self.limited_home(thread).ok_or(std::io::ErrorKind::InvalidInput)?;
        crowbar_fs::refuse_symlink_ancestors(&home)?;
        match std::fs::remove_dir_all(home) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub(super) fn limited_home(&self, thread: &str) -> Option<std::path::PathBuf> {
        let path = self.thread_dir("limited-homes", thread)?;
        std::path::absolute(path).ok()
    }

    fn thread_dir(&self, folder: &str, thread: &str) -> Option<std::path::PathBuf> {
        if !crate::attachments::is_plain_thread_id(thread) {
            return None;
        }
        self.store
            .path()
            .parent()
            .map(|parent| parent.join(folder).join(thread))
    }

    pub(super) fn text_wait(&self) -> Option<Duration> {
        self.store.text_wait()
    }

    /// How long until Lever tries again to save an end the store did not
    /// take, when it holds one.
    pub(super) fn retry_wait(&self) -> Option<Duration> {
        self.journal.retry_wait()
    }

    /// Whether the store has yet to take how a turn of the thread ended.
    pub(super) fn turn_end_unsaved(&self, thread_id: &str) -> bool {
        self.journal.has_unsaved_turn_ending(thread_id)
    }

    /// Whether the store has yet to take how a turn or a subagent of the
    /// thread ended.
    pub(super) fn end_unsaved(&self, thread_id: &str) -> bool {
        self.journal.has_unsaved_for_thread(thread_id)
    }

    /// Whether any thread works on a turn.
    pub(super) fn any_turn_works(&self) -> bool {
        self.turns.any_turn_works()
    }

    /// The number of the turn a thread works on.
    pub(super) fn working_turn_number(&self, thread_id: &str) -> Option<u64> {
        self.turns.working_turn_number(thread_id)
    }

    pub(super) fn stopped_while_waiting(&self, thread_id: &str, turn: u64) -> bool {
        self.turns.stopped_while_waiting(thread_id, turn)
    }

    pub(super) fn working_cwd(&self, thread_id: &str) -> Option<&str> {
        self.turns.working_turn(thread_id).map(|active| active.cwd.as_str())
    }

    pub(super) fn working_mode(&self, thread_id: &str, turn: u64) -> Option<&str> {
        let active = self.turns.working_turn(thread_id)?;
        (active.turn == turn && !active.unsaved && active.stop_asked.is_none()).then_some(active.mode.as_str())
    }

    /// Every thread that works on a turn, with the turn's number.
    pub(super) fn working_turn_numbers(&self) -> HashMap<String, u64> {
        self.turns
            .working_turns()
            .map(|(thread, active)| (thread.clone(), active.turn))
            .collect()
    }

    /// Whether a thread is being deleted: what its harness says of it now
    /// goes nowhere.
    pub(super) fn being_deleted(&self, thread_id: &str) -> bool {
        self.turns.deleting(thread_id)
    }

    pub(super) fn delegate_available(&self, parent: &str, child: &str) -> bool {
        [parent, child]
            .into_iter()
            .all(|thread| !self.being_deleted(thread) && self.archived(thread) == Ok(false))
    }

    /// Whether something of a thread waits or is on its way besides a turn:
    /// a queued message, a steered message the harness has yet to answer, a
    /// request, a subagent that works, or a command in the background.
    pub(super) fn holds_work(&self, thread_id: &str) -> bool {
        self.holds_a_message_back(thread_id) || self.turns.has_work_beside_a_turn(thread_id)
    }

    pub(super) fn holds_a_message_back(&self, thread_id: &str) -> bool {
        self.has_queued(thread_id)
            || self.turns.has_pending_steer(thread_id)
            || self.turns.has_session_request(thread_id)
    }

    /// Whether the person's Stop of a thread stands: it holds until their
    /// next message, or the thread's turn was asked to stop.
    pub(super) fn stop_stands(&self, thread_id: &str) -> bool {
        self.turns.stop_held(thread_id)
            || self
                .turns
                .working_turn(thread_id)
                .is_some_and(|active| active.stop_asked.is_some())
    }

    pub(super) fn is_stopping(&self, thread: &str) -> bool {
        self.turns
            .working_turn(thread)
            .map_or_else(|| self.turns.stop_held(thread), |active| active.stop_asked.is_some())
    }

    pub(super) fn stop_held(&self, thread: &str) -> bool {
        self.turns.stop_held(thread)
    }

    pub(super) fn stop_holds_paired_work(&self, thread: &str) -> bool {
        self.stop_held(thread)
            || self
                .turns
                .working_turn(thread)
                .is_some_and(|active| active.stop_asked.is_some() && !self.goal_closed(thread, active.turn))
    }

    pub(super) fn stop_holds_results(&self, thread: &str) -> bool {
        self.stop_stands(thread) && !self.turns.stop_held_for_assignment(thread)
    }

    /// Whether a Stop of a thread caught `turn`: it holds until the
    /// person's next message, or that turn works and was asked to stop.
    pub(super) fn stop_caught(&self, thread_id: &str, turn: u64) -> bool {
        self.turns.stop_held(thread_id) || self.turn_stopping(thread_id, turn)
    }

    pub(super) fn turn_stopping(&self, thread_id: &str, turn: u64) -> bool {
        self.goal_closed(thread_id, turn) || self.turn_stop_asked(thread_id, turn)
    }

    pub(super) fn turn_stop_asked(&self, thread_id: &str, turn: u64) -> bool {
        self.turns
            .working_turn(thread_id)
            .is_some_and(|active| active.turn == turn && active.stop_asked.is_some())
    }

    pub(super) fn session_turn(&self, thread: &str) -> Option<u64> {
        self.turns.session_turn(thread)
    }

    pub(super) fn awaiting_launch(&self, thread: &str, pending: u64) -> Vec<PendingHelper<'a>> {
        self.turns.awaiting_launch(thread, pending)
    }

    pub(super) fn launch_pending(&self, thread: &str, id: &str) -> bool {
        self.turns.launch_pending(thread, id)
    }

    /// Whether the person asked to stop a subagent that works.
    pub(super) fn subagent_stop_asked(&self, subagent_id: &str) -> bool {
        self.turns
            .working_subagent(subagent_id)
            .is_some_and(WorkingSubagent::is_stopping)
    }

    /// Whether a request the harness asks for a thread, or for the subagent
    /// in `subagent_session`, comes too late to wait: the thread is being
    /// deleted, or the turn or the subagent it is for was asked to stop.
    pub(super) fn request_comes_too_late(&self, thread_id: &str, subagent_session: Option<&str>) -> bool {
        let stopped_turn = self
            .turns
            .working_turn(thread_id)
            .filter(|active| active.stop_asked.is_some())
            .map(|active| active.turn);
        self.turns.deleting(thread_id)
            || match subagent_session {
                None => stopped_turn.is_some(),
                Some(session) => self
                    .turns
                    .working_subagent_of_session(thread_id, session)
                    .is_some_and(|sub| {
                        sub.is_stopping()
                            || stopped_turn == Some(sub.turn) && !self.launch_pending(thread_id, &sub.subagent_id)
                    }),
            }
    }

    pub(super) fn can_approve_helper(&self, thread: &str, id: &str) -> bool {
        self.turns.senders_allow(thread, id, |turn| {
            !self.stop_caught(thread, turn)
                && matches!(self.turn_state(thread,turn),Ok(Some(state)) if state!=TurnState::Stopped)
                && matches!(
                    self.goal_turn(thread, turn),
                    Ok(crate::store::GoalTurn::Open | crate::store::GoalTurn::Unscoped)
                )
        })
    }

    pub(super) fn waiting_for_launcher(&self, thread: &str, id: &str) -> Option<&'static str> {
        self.launch_pending(thread, id).then_some(
            "Lever is waiting for the harness to identify the turn that sent this subagent. Try again when it does.",
        )
    }

    /// The turn a tool call is made in, with Lever's ID for the subagent
    /// that makes it when one does. A subagent's call needs the subagent to
    /// work with no Stop asked of it, and the thread's own needs its turn to
    /// work, begun or with its prompt out, with no Stop asked of it. The
    /// error is what the tool is told, `stopped` when the person stopped
    /// the turn.
    pub(super) fn tool_caller(
        &self,
        thread_id: &str,
        is_subagent: bool,
        session: Option<&str>,
        stopped: &str,
    ) -> Result<(u64, Option<String>), String> {
        if is_subagent {
            let sub = session
                .and_then(|sid| self.turns.working_subagent_of_session(thread_id, sid))
                .filter(|sub| !sub.is_stopping())
                .ok_or_else(|| "Could not identify an active subagent for this tool call.".to_string())?;
            if let Some(reason) = self.waiting_for_launcher(thread_id, &sub.subagent_id) {
                return Err(reason.into());
            }
            return Ok((sub.turn, Some(sub.subagent_id.clone())));
        }
        let Some(active) = self.turns.working_turn(thread_id) else {
            return Err("Could not identify an active turn for this tool call.".to_string());
        };
        if active.stop_asked.is_some() {
            return Err(stopped.to_string());
        }
        if !matches!(
            active.dispatch,
            TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
        ) {
            return Err("Could not identify an active turn for this tool call.".to_string());
        }
        Ok((self.turns.working_turn_number(thread_id).unwrap_or(1), None))
    }

    /// The thread a working subagent of `owner` in a harness session is of.
    pub(super) fn thread_of_subagent_session(&self, owner: &str, session: &str) -> Option<String> {
        self.turns
            .working_subagent_of_session(owner, session)
            .map(|sub| sub.thread_id.clone())
    }

    pub(super) fn has_work_beside_a_turn(&self, thread_id: &str) -> bool {
        self.turns.has_work_beside_a_turn(thread_id)
    }

    pub(super) fn works(&self, thread: &str) -> bool {
        self.turns.works(thread)
    }

    pub(super) fn has_moved_command(&self, thread: &str) -> bool {
        self.turns.has_moved_command(thread)
    }

    pub(super) fn moved_command_calls(&self, thread: &str) -> Vec<String> {
        self.turns.moved_command_calls(thread)
    }

    pub(super) fn command_owner(&self, thread: &str, call: &str) -> Option<(u64, Option<String>)> {
        self.turns.command_owner(thread, call)
    }

    /// A subagent that works, by Lever's ID for it.
    pub(super) fn working_subagent(&self, subagent_id: &str) -> Option<&'a WorkingSubagent> {
        self.turns.working_subagent(subagent_id)
    }

    /// A thread's working subagent that runs in a harness session.
    pub(super) fn working_subagent_of_session(&self, thread_id: &str, session: &str) -> Option<&'a WorkingSubagent> {
        self.turns.working_subagent_of_session(thread_id, session)
    }

    /// The harness sessions heard of as subagents' of the threads
    /// `of_thread` picks.
    pub(super) fn subagent_sessions_of(&self, of_thread: impl FnMut(&str) -> bool) -> Vec<String> {
        self.turns.harness_children_where(of_thread)
    }

    /// Whether a harness session was heard of as a subagent's of a thread
    /// `of_thread` picks.
    pub(super) fn is_subagent_session_of(&self, session: &str, of_thread: impl FnMut(&str) -> bool) -> bool {
        self.turns.contains_harness_child_where(session, of_thread)
    }

    /// Whether a harness session is a subagent's of a thread other than
    /// `thread_id` that `of_thread` picks.
    pub(super) fn subagent_session_is_anothers(
        &self,
        thread_id: &str,
        session: &str,
        of_thread: impl FnMut(&str) -> bool,
    ) -> bool {
        self.turns.subagent_owned_by_other_where(thread_id, session, of_thread)
    }

    /// Whether a request of one of the thread's subagents waits.
    pub(super) fn subagent_request_waits(&self, thread_id: &str) -> bool {
        self.turns.has_waiting_subagent_request(thread_id)
    }

    pub(super) fn stop_over_new_subagent(&self, thread_id: &str, turn: u64) -> Option<Instant> {
        if self.turns.stop_held(thread_id) || self.goal_closed(thread_id, turn) {
            return Some(Instant::now());
        }
        if let Some(active) = self.turns.working_turn(thread_id) {
            return active.stop_asked.filter(|_| active.turn == turn);
        }
        match self.latest_turn(thread_id) {
            Ok(Some((latest, TurnState::Stopped, _))) if latest == turn => Some(Instant::now()),
            _ => None,
        }
    }

    pub(super) fn settled_steers(&self) -> Result<Vec<String>, String> {
        let mut ready = Vec::new();
        for thread in self.store.settled_steers()? {
            if self.journal.can_release_steer(self.store, &thread)? {
                ready.push(thread);
            }
        }
        Ok(ready)
    }

    pub(super) fn steer_acceptance(&self, thread: &str, turn: u64, log: &mut Log) -> crate::store::SteerAcceptance {
        use crate::store::SteerAcceptance;
        if let Some(prompt) = self.turns.working_prompt(thread, turn) {
            return if prompt.stop_asked.is_some() {
                SteerAcceptance::AfterTurn
            } else {
                SteerAcceptance::Immediate
            };
        }
        if self.journal.turn_ending(thread, turn) == Some(&TurnState::Stopped) {
            return SteerAcceptance::Stopped;
        }
        match self.store.turn_state(thread, turn) {
            Ok(Some(TurnState::Working)) => SteerAcceptance::AfterTurn,
            Ok(Some(TurnState::Stopped) | None) => SteerAcceptance::Stopped,
            Ok(Some(_)) => SteerAcceptance::Immediate,
            Err(error) => {
                store_failed(log, &error);
                SteerAcceptance::Stopped
            }
        }
    }

    pub(super) fn turn_stopped(&self, thread: &str, turn: u64) -> bool {
        matches!(self.turn_state(thread, turn), Ok(Some(TurnState::Stopped)))
    }

    pub(super) fn stop_for_launch(&self, thread: &str, turn: u64) -> Option<Instant> {
        (self.turns.launch_stopped(thread, turn) || self.stop_caught(thread, turn) || self.turn_stopped(thread, turn))
            .then(Instant::now)
    }

    pub(super) fn stopped_launch(&self, thread_id: &str, child: &str, turn: u64) -> bool {
        !self.turns.may_resume_subagent(thread_id, child) && self.turn_stopped(thread_id, turn)
    }

    pub(super) fn helper_turn(&self, helper: &WorkingSubagent) -> u64 {
        self.journal
            .stopped_launch(&helper.thread_id, &helper.subagent_id)
            .map_or(helper.turn, |(owner, _)| owner)
    }

    pub(super) fn unsaved_launch_stop(&self, thread: &str, session: &str) -> Option<(u64, HelperStop)> {
        self.journal
            .stopped_launch(thread, self.turns.latest_helper_id(thread, session)?)
    }

    pub(super) fn stop_over_launcher(
        &self,
        thread_id: &str,
        session: &str,
        child: &str,
        turn: u64,
    ) -> Option<HelperStop> {
        if self.turns.stop_held(thread_id) || self.goal_closed(thread_id, turn) {
            return Some(HelperStop::Thread(Instant::now()));
        }
        if let Some((owner, scope)) = self.unsaved_launch_stop(thread_id, session) {
            return (owner == turn).then_some(scope);
        }
        if let Some(launcher) = self.working_subagent_of_session(thread_id, session) {
            if launcher.turn != turn {
                return self.stop_over_new_subagent(thread_id, turn).map(HelperStop::Thread);
            }
            return launcher.requested_stop();
        }
        let original = self.subagent_turn(thread_id, session).ok().flatten();
        if original.is_some_and(|parent| parent > turn)
            || original != Some(turn) && self.turns.may_resume_subagent(thread_id, child)
        {
            return self.stop_over_new_subagent(thread_id, turn).map(HelperStop::Thread);
        }
        let inherited = || {
            self.stop_for_launch(thread_id, turn)
                .map_or(HelperStop::Individual, HelperStop::Thread)
        };
        if let Some(stopped) = self.turns.launcher_stopped(thread_id, session) {
            return stopped.then(inherited);
        }
        if let Ok(Some(SubagentSummary {
            state: SubagentState::Stopped,
            ..
        })) = self.subagent_summary(thread_id, session)
        {
            return Some(inherited());
        }
        if let Some(original) = original {
            return (self.stop_caught(thread_id, original) || self.turn_stopped(thread_id, original))
                .then(|| HelperStop::Thread(Instant::now()));
        }
        self.stop_over_new_subagent(thread_id, turn).map(HelperStop::Thread)
    }

    pub(super) fn launched_subagent(
        &self,
        thread: &str,
        session: &str,
        turn: u64,
        run: Option<u64>,
    ) -> Option<(u64, String)> {
        if let Some(run) = run {
            return self.turns.launched_subagent(thread, session, run);
        }
        let id = self.store.subagent_at_turn(thread, session, turn).ok()??;
        Some((turn, id))
    }

    pub(super) fn subagent_summary(&self, thread_id: &str, session: &str) -> Result<Option<SubagentSummary>, String> {
        self.store.subagent_summary(thread_id, session)
    }

    pub(super) fn has_act(&self, thread_id: &str, turn: u64, harness_call_id: &str) -> bool {
        self.store
            .act_id_for_call(thread_id, turn, harness_call_id, false)
            .ok()
            .flatten()
            .is_some()
    }

    pub(super) fn subagent_acted_on_prompt(&self, subagent_id: &str) -> bool {
        self.store.subagent_acted_on_prompt(subagent_id).unwrap_or(false)
    }

    pub(super) fn has_subagent_act(&self, subagent_id: &str, harness_call_id: &str) -> bool {
        self.store
            .has_subagent_act(subagent_id, harness_call_id)
            .unwrap_or(false)
    }

    /// The turn the store has the subagent in a harness session in.
    pub(super) fn subagent_turn(&self, thread_id: &str, session: &str) -> Result<Option<u64>, String> {
        self.store.subagent_turn(thread_id, session)
    }

    /// Whether something of a thread still works on its harness session, so
    /// that the session cannot be let go or changed for another now.
    pub(super) fn session_at_work(&self, thread_id: &str) -> bool {
        self.turns.has_live_session_work(thread_id)
    }

    /// A request that waits for the person, by Lever's ID for it.
    pub(super) fn waiting_request(&self, request_id: &str) -> Option<&'a Waiting> {
        self.turns.waiting_request(request_id)
    }

    /// The effort a thread's turn asks of its session, until its prompt is
    /// out.
    pub(super) fn effort_asked(&self, thread_id: &str) -> Option<String> {
        self.turns
            .working_turn(thread_id)
            .filter(|active| !matches!(active.dispatch, TurnDispatch::PromptInFlight { .. }))
            .and_then(|active| active.desired_effort.clone())
    }

    pub(super) fn switches_asked(&self, thread_id: &str) -> Option<&'a crate::harness::Switches> {
        self.turns
            .working_turn(thread_id)
            .filter(|active| !matches!(active.dispatch, TurnDispatch::PromptInFlight { .. }))
            .map(|active| &active.desired_switches)
    }

    /// Whether a thread that moved to another folder still holds the
    /// session it had before.
    pub(super) fn holds_old_session(&self, thread_id: &str) -> bool {
        self.turns.session_reset_pending(thread_id)
    }

    pub(super) fn task_progress(&self, parent: &str, cwd: &str) -> Result<Vec<crate::store::TaskProgress>, String> {
        self.store.task_progress(parent, cwd)
    }

    pub(super) fn parent_history(&self, parent: &str, before: u64) -> Result<serde_json::Value, String> {
        self.store.parent_history(parent, before)
    }

    pub(super) fn task_decisions(&self, child: &TaskChild) -> Vec<&'a crate::store::RequestRecord> {
        let mut requests: Vec<_> = self
            .turns
            .waiting_requests()
            .filter(|waiting| waiting.thread_id == child.thread && waiting.turn == child.turn)
            .map(|waiting| &waiting.record)
            .collect();
        requests.sort_unstable_by_key(|r| &r.id);
        requests
    }

    pub(super) fn task_files(&self, child: &str, turn: u64) -> Result<crate::store::TaskFiles, String> {
        self.store.task_files(child, turn)
    }

    pub(super) fn files_of_whole_task(&self, task: &str, child: &TaskChild) -> Result<crate::store::TaskFiles, String> {
        self.store.files_of_whole_task(task, &child.thread, child.turn)
    }

    pub(super) fn task_result(&self, parent: &str, page: &TaskResultPage) -> Result<Option<TaskResult>, String> {
        self.store.task_result(parent, page, &self.turns.unavailable_history())
    }

    pub(super) fn discussion_seat(&self, member: &TaskChild) -> Result<Option<DiscussionSeat>, String> {
        self.store.discussion_seat(member)
    }

    pub(super) fn waiting_for_message(&self, scope: &DiscussionScope, after: u64) -> bool {
        self.store.waiting_for_message(scope, after)
    }

    pub(super) fn recovering_assignment(&self, child: &str, turn: u64) -> Result<bool, String> {
        self.store.recovering_assignment(child, turn)
    }

    pub(super) fn unchecked_assignment(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.store.unchecked_assignment(thread, turn)
    }

    pub(super) fn recovery_instances(
        &self,
        request: &crowbar_protocol::lever::RecoverTasks,
    ) -> Result<Vec<String>, String> {
        if self.group_stop_pending(&request.group) {
            return Ok(Vec::new());
        }
        Ok(self
            .store
            .recovery_tasks(request)?
            .into_iter()
            .filter(|task| request.action.selects(task))
            .map(|task| task.instance)
            .collect())
    }

    pub(super) fn recovery_plan(
        &self,
        request: &crowbar_protocol::lever::RecoverTasks,
        folder: &CheckedFolder,
    ) -> Result<Option<crate::store::RecoveryPlan>, String> {
        if self.group_stop_pending(&request.group) {
            return Ok(None);
        }
        self.store.recovery_plan(request, folder)
    }

    pub(super) fn recovery_changes(&self, log: &mut Log) -> Vec<Broadcast> {
        match self.store.take_recovery_changes() {
            Ok(changes) => changes
                .into_iter()
                .map(|(thread, task)| task_event(thread, task))
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }

    pub(super) fn wait_changes(&self, log: &mut Log) -> Vec<Broadcast> {
        match self.store.take_changed_waits() {
            Ok(changes) => changes
                .into_iter()
                .map(|(thread, task)| task_event(thread, task))
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }

    pub(super) fn projectless_assignment(&self, thread: &str, folders: &[Folder]) -> Result<bool, String> {
        self.store.projectless_assignment(thread, folders)
    }

    pub(super) fn resource_project(&self, thread: &str) -> Result<Option<String>, String> {
        self.store.resource_project(thread)
    }

    pub(super) fn delegation_project(&self, thread: &str) -> Result<Option<String>, String> {
        self.store.delegation_project(thread)
    }

    pub(super) fn answering_task(&self, child: &str) -> Result<Option<(String, String)>, String> {
        self.store.answering_task(child)
    }

    pub(super) fn project_capacity(
        &self,
        project: &str,
        limit: u8,
    ) -> Result<crowbar_protocol::lever::ProjectCapacity, String> {
        self.store.project_capacity(project, limit)
    }

    pub(super) fn outgoing_deliveries(&self) -> HashMap<String, Vec<crowbar_protocol::lever::OutgoingDelivery>> {
        self.turns.outgoing_deliveries()
    }

    pub(super) fn activity_paired(&self) -> Result<Vec<(String, crowbar_protocol::lever::PairedAssignment)>, String> {
        self.store.activity_paired()
    }

    pub(super) fn waiting_assignments(&self) -> Result<Vec<crate::store::WaitingAssignment>, String> {
        self.store.waiting_assignments(unix_now())
    }

    pub(super) fn turn_timing(
        &self,
        thread: &str,
        turn: u64,
    ) -> Result<Option<crowbar_protocol::lever::TurnTiming>, String> {
        self.store.turn_timing(thread, turn, unix_now())
    }

    pub(super) fn activity_timings(
        &self,
    ) -> Result<std::collections::HashMap<String, crowbar_protocol::lever::TurnTiming>, String> {
        self.store.activity_timings(unix_now())
    }

    pub(super) fn activity_usage(
        &self,
    ) -> Result<std::collections::HashMap<String, crowbar_protocol::lever::ActivityUsage>, String> {
        self.store.activity_usage()
    }

    pub(super) fn activity_helpers(&self, thread: &str) -> Vec<crowbar_protocol::lever::ActivityHelper> {
        let mut helpers = self
            .turns
            .working_subagents()
            .filter(|helper| helper.thread_id == thread)
            .map(|helper| crowbar_protocol::lever::ActivityHelper {
                id: helper.subagent_id.clone(),
                turn: helper.turn,
                title: crowbar_protocol::lever::MessageSender::title_line(&crate::fulcrum::strip_share_fences(
                    &helper.title,
                )),
            })
            .collect::<Vec<_>>();
        helpers.sort_by(|a, b| a.id.cmp(&b.id));
        helpers
    }

    pub(super) fn any_waiting(&self) -> Result<bool, String> {
        self.store.any_waiting()
    }

    pub(super) fn due_tasks(&self) -> Result<Vec<WaitingTask>, String> {
        self.store.due_tasks()
    }

    pub(super) fn tasks_ready_under_a_stop(&self) -> Result<Vec<WaitingTask>, String> {
        self.store.tasks_ready_under_a_stop()
    }

    pub(super) fn tasks_ready_under_broken_off_work(&self) -> Result<Vec<WaitingTask>, String> {
        self.store.tasks_ready_under_broken_off_work()
    }

    pub(super) fn due_task(&self, task: &str) -> Result<Option<WaitingTask>, String> {
        self.store.due_task(task)
    }

    pub(super) fn waiting_goal_current(&self, waiting: &WaitingTask) -> Result<bool, String> {
        self.store.waiting_goal_current(waiting)
    }

    pub(super) fn prerequisite_results(&self, task: &str) -> Result<Vec<PrerequisiteResult>, String> {
        self.store.prerequisite_results(task, &self.turns.unavailable_history())
    }

    pub(super) fn mode_changes(&self, log: &mut Log) -> Vec<Broadcast> {
        match self.store.take_changed_children() {
            Ok(changes) => changes
                .into_iter()
                .map(|(thread, task)| task_event(thread, task))
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }

    pub(super) fn attached_fleet_work(&self, parent: &str) -> Result<Option<FleetContact>, String> {
        self.store.attached_fleet_work(parent)
    }

    pub(super) fn outgoing_task(&self, parent: &str, task: &str) -> Result<Option<OutgoingTask>, String> {
        self.store.fleet_outgoing(parent, task)
    }

    pub(super) fn open_handoffs(&self, parent: &str, pair: &FleetPair, thread: &str) -> Result<Vec<String>, String> {
        self.store.open_handoffs(parent, pair, thread)
    }

    pub(super) fn incoming_task(
        &self,
        id: &FleetTaskId,
        work: Option<&FleetWork>,
    ) -> Result<IncomingAssignment, String> {
        self.store.incoming_assignment(id, work)
    }

    pub(super) fn fleet_result(&self, task: &str) -> Result<IncomingResult, String> {
        self.store.fleet_result(task)
    }

    pub(super) fn group_to_stop(
        &self,
        parent: &str,
        group: &str,
        by_person: bool,
    ) -> Result<Option<GroupStop>, String> {
        self.store.group_to_stop(parent, group, by_person)
    }

    pub(super) fn cancel_would_end_pause(&self, parent: &str, group: &str, task: Option<&str>) -> Result<bool, String> {
        self.store.cancel_would_end_pause(parent, group, task)
    }

    pub(super) fn paused_requests(&self, parent: &str, group: &str) -> Result<Vec<(TaskChild, String)>, String> {
        self.store.paused_requests(parent, group)
    }

    pub(super) fn request_assignment(&self, child: &TaskChild) -> Result<Option<(String, TaskSummary)>, String> {
        self.store.request_assignment(child)
    }

    pub(super) fn can_resume_requests(&self, thread: &str, turn: u64, allow_direct: bool) -> bool {
        let mut requests = self
            .request_links(Some(thread))
            .filter(|(link, _, _)| link.turn == turn)
            .peekable();
        requests.peek().is_some()
            && requests.all(|(_, _, helper)| helper.map_or(allow_direct, |id| self.can_approve_helper(thread, id)))
    }

    pub(super) fn requests_in_turns(&self, waiting: &[(TaskChild, String)]) -> BTreeSet<RequestLink> {
        self.request_links(None)
            .map(|(link, _, _)| link)
            .filter(|link| {
                waiting
                    .iter()
                    .any(|(turn, _)| turn.thread == link.thread && turn.turn == link.turn)
            })
            .collect()
    }

    pub(super) fn group_paused(&self, group: &str) -> Result<bool, String> {
        self.store.group_paused(group)
    }

    pub(super) fn assignment_paused(&self, thread: &str) -> Result<bool, String> {
        self.store.assignment_paused(thread)
    }

    pub(super) fn request_paused(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.store.request_paused(thread, turn)
    }

    pub(super) fn reminder_assignment(&self, wait: &WaitRecord) -> Result<Option<ReminderTarget>, String> {
        self.store.reminder_assignment(wait)
    }

    pub(super) fn reminder_admission(&self, target: &ReminderTarget) -> Result<(), super::reminder::Facts> {
        use super::reminder::Facts;
        match target {
            ReminderTarget::Withdrawn => Err(Facts::Withdrawn),
            ReminderTarget::Handoff { owner, .. }
            | ReminderTarget::Assigned {
                owner,
                independent: true,
                ..
            } => {
                if self
                    .desktop_stop_pending(&owner.child.thread)
                    .map_err(|_| Facts::Storage)?
                {
                    return Err(Facts::Stopping);
                }
                Ok(())
            }
            ReminderTarget::Assigned { owner, .. } => self
                .reminder_authority(&owner.child.thread, owner.child.turn)
                .map(|_| ()),
        }
    }

    pub(super) fn unsent_reminders(&self) -> Result<Vec<crate::store::UnsentReminder>, String> {
        self.store.unsent_reminders()
    }

    pub(super) fn wait_paused(&self, id: &str) -> Result<bool, String> {
        self.store.wait_paused(id)
    }

    pub(super) fn queue_paused(&self, thread: &str) -> Result<bool, String> {
        self.store.queue_paused(thread)
    }

    pub(super) fn queue_needs_recovery(&self, thread: &str) -> Result<bool, String> {
        self.store.queue_needs_recovery(thread)
    }

    pub(super) fn input_assignment(&self, thread: &str, turn: u64) -> Result<Option<u64>, String> {
        self.store.input_assignment(thread, turn)
    }

    fn input_owner_stopped(&self, owner: &crate::store::InputOwner) -> bool {
        owner.stopped || self.journal.input_stop_pending(self.store, owner)
    }

    pub(super) fn desktop_stop_pending(&self, thread: &str) -> Result<bool, String> {
        Ok(self.work_stop_pending(thread)
            || self.stop_pending(None)
                && self
                    .threads_above(thread)?
                    .iter()
                    .any(|parent| self.stop_pending(Some(parent))))
    }

    pub(super) fn reminder_access_choice(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.store.reminder_access_choice(thread, turn)
    }

    pub(super) fn promoted_reminder_access(&self, thread: &str, mode: &str) -> Result<Option<String>, ProjectError> {
        let Some(active) = self.turns.working_turn(thread) else {
            return Ok(None);
        };
        let prompt = active.waiting_prompt().unwrap_or(active);
        if prompt.reminder.is_none() || prompt.access.is_none() {
            return Ok(None);
        }
        self.saved_access(thread)
            .map_err(ProjectError::Storage)?
            .next_request(mode, false)
            .map(Some)
            .ok_or(ProjectError::Refused(
                "Check the thread’s access before making it independent.",
            ))
    }

    pub(super) fn reminder_authority(
        &self,
        thread: &str,
        turn: u64,
    ) -> Result<super::reminder::Authority, super::reminder::Facts> {
        use super::reminder::{Authority, Facts};
        let owners = self.store.authority_owners(thread, turn).map_err(|_| Facts::Storage)?;
        if self.turn_stop_asked(thread, turn) || owners.iter().any(|owner| owner.stopped) {
            return Err(Facts::Stopped);
        }
        if owners
            .iter()
            .any(|owner| self.journal.input_stop_pending(self.store, owner))
            || self.desktop_stop_pending(thread).map_err(|_| Facts::Storage)?
        {
            return Err(Facts::Stopping);
        }
        if self.journal.withdrawing_access(thread) {
            return Err(Facts::Withdrawn);
        }
        if owners.is_empty() {
            return self
                .store
                .promoted_reminder(thread, turn)
                .map_err(|_| Facts::Storage)?
                .then_some(Authority::Independent)
                .ok_or(Facts::Withdrawn);
        }
        if owners.iter().any(|owner| owner.superseded) {
            return Err(Facts::Withdrawn);
        }
        Ok(Authority::Attached)
    }

    pub(super) fn input_source(&self, thread: &str, turn: u64) -> Result<InputSource, String> {
        if self.archived(thread)?
            || self.being_deleted(thread)
            || matches!(self.turn_state(thread, turn)?, None | Some(TurnState::Stopped))
            || self.turn_stop_asked(thread, turn)
            || matches!(self.goal_turn(thread, turn)?, crate::store::GoalTurn::Closed)
        {
            return Ok(InputSource::Withdrawn);
        }
        let owners = self.store.authority_owners(thread, turn)?;
        if owners.is_empty() {
            return Ok(InputSource::Personal);
        }
        let mut assignments = Vec::with_capacity(owners.len());
        for owner in owners {
            if self.input_owner_stopped(&owner)
                || !self.assignment_project_matches(&owner.child.thread, owner.child.turn)?
            {
                return Ok(InputSource::Withdrawn);
            }
            assignments.push(AssignedTurn {
                task: owner.task,
                child: owner.child,
            });
        }
        assignments.sort_by(|a, b| a.child.thread.cmp(&b.child.thread));
        if !assignments.iter().any(|owner| owner.child.thread == thread) {
            return Ok(InputSource::Withdrawn);
        }
        Ok(InputSource::Assigned(assignments))
    }

    pub(super) fn assignment_parents(&self, thread: &str, turn: u64) -> Result<Vec<AssignedTurn>, ProjectError> {
        let Some(assigned) = self
            .turns
            .working_turn(thread)
            .filter(|active| active.turn == turn)
            .and_then(super::turns::WorkingTurn::parked_assignment)
        else {
            return Ok(Vec::new());
        };
        let changed = || ProjectError::Refused("The assignment changed. Give the work again.");
        let InputSource::Assigned(mut owners) = self.input_source(thread, turn).map_err(ProjectError::Storage)? else {
            self.check_assignment_project(thread, assigned)?;
            return Err(changed());
        };
        let leaf = owners
            .iter()
            .position(|owner| owner.child.thread == thread && owner.child.turn == assigned)
            .ok_or_else(changed)?;
        owners.remove(leaf);
        Ok(owners)
    }

    pub(super) fn harness_source_stopped(&self, thread: &str, turn: u64) -> bool {
        self.goal_closed(thread, turn)
            || match self.store.input_owners(thread, turn) {
                Ok(owners) => owners.iter().any(|owner| self.input_owner_stopped(owner)),
                Err(_) => true,
            }
    }

    pub(super) fn parked_assignment(
        &self,
        thread: &str,
        queued: Option<&str>,
        wait: Option<&str>,
    ) -> Result<Option<u64>, String> {
        self.store.parked_assignment(thread, queued, wait)
    }

    pub(super) fn group_stop_pending(&self, group: &str) -> bool {
        self.journal.group_stop_pending(group)
    }

    pub(super) fn group_results(&self, target: &TaskReturn) -> Result<Vec<TaskResult>, String> {
        self.store.group_results(target, &self.turns.unavailable_history())
    }

    pub(super) fn untold_tasks(&self, parent: &str, turn: u64) -> Result<Vec<UntoldTask>, String> {
        self.store.untold_tasks(parent, turn)
    }

    pub(super) fn has_alternative(&self, child: &str) -> Result<bool, String> {
        self.store.has_alternative(child)
    }

    pub(super) fn version_paths(&self, parent: &str, group: &str, basis: &str) -> Result<StartingPaths, String> {
        self.store.version_paths(parent, group, basis)
    }

    pub(super) fn version_turn(&self, child: &str) -> Result<crowbar_protocol::lever::VersionTurn, String> {
        self.store.version_turn(child)
    }

    pub(super) fn group_tasks(&self, parent: &str, group: &str) -> Result<Vec<TaskSummary>, String> {
        self.store.group_tasks(parent, group)
    }

    pub(super) fn results_read(&self, group: &str) -> Result<bool, String> {
        self.store.results_read(group)
    }

    pub(super) fn tasks_still_running(&self, parent: &str, group: Option<&str>) -> Result<RunningTasks, String> {
        self.store.tasks_still_running(parent, group)
    }

    pub(super) fn running_for_notice(&self, parent: &str, turn: u64) -> Result<RunningTasks, String> {
        self.store.running_for_notice(parent, turn)
    }

    pub(super) fn return_waits_for_work(&self, parent: &str) -> bool {
        self.turns.has_live_session_work(parent) || self.journal.task_waits_for_writes(parent)
    }

    pub(super) fn prior_group(&self, request: &DelegateGroup) -> Result<Option<(DelegateReceipt, bool)>, String> {
        self.store.prior_group(request)
    }

    pub(super) fn limited_session_id(
        &self,
        request: &DelegateGroup,
        choice: &Assignment,
        folder: &CheckedFolder,
        continuation_key: &str,
    ) -> Result<Option<String>, String> {
        self.store.limited_session_id(request, choice, folder, continuation_key)
    }

    fn delegates_at_work(&self, thread: &str) -> Result<HashSet<String>, String> {
        let mut active = self.store.active_delegates(thread)?;
        active.extend(self.turns.working_children(thread));
        Ok(active)
    }

    pub(super) fn delegate_count(&self, thread: &str) -> Result<usize, String> {
        Ok(self.delegates_at_work(thread)?.len())
    }

    pub(super) fn places_taken(&self, thread: &str, except: Option<&str>) -> Result<Option<PlacesTaken>, String> {
        let lineage = self.store.lineage(thread)?;
        let mut branch = self.store.active_in_branch(&lineage.origin)?;
        branch.extend(self.turns.working_below(&lineage.origin));
        if except.is_some_and(|child| branch.contains(child)) {
            return Ok(None);
        }
        Ok(Some(PlacesTaken {
            parent: self.delegate_count(thread)?,
            branch: branch.len(),
            level: lineage.level,
        }))
    }

    pub(super) fn is_assigned_turn(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.store.is_assigned_turn(thread, turn)
    }

    pub(super) fn threads_above(&self, thread: &str) -> Result<Vec<String>, String> {
        self.store.threads_above(thread)
    }

    pub(super) fn in_place(&self, child: &str) -> Result<bool, String> {
        self.store.in_place(child)
    }

    pub(super) fn level(&self, thread: &str) -> Result<u8, String> {
        Ok(self.store.lineage(thread)?.level)
    }

    pub(super) fn origin(&self, thread: &str) -> Result<String, String> {
        Ok(self.store.lineage(thread)?.origin)
    }

    pub(super) fn has_given_work(&self, thread: &str) -> Result<bool, String> {
        self.store.has_given_work(thread)
    }

    pub(super) fn results_to_read(&self, thread: &str) -> Result<Vec<String>, String> {
        self.store.results_to_read(thread)
    }

    pub(super) fn reading_ends_tasks(&self, thread: &str) -> Result<bool, String> {
        self.store.reading_ends_tasks(thread)
    }

    pub(super) fn held_until_a_decision(&self) -> HashSet<String> {
        let mut held = self.store.parents_of_starts_that_need_the_person().unwrap_or_default();
        if self.turns.any_open_task() {
            held.extend(self.store.answers_on_hold().unwrap_or_default());
        }
        held
    }

    pub(super) fn answer_from(&self, group: &str) -> Result<Option<AssignmentAnswer>, String> {
        self.store.answer_from(group)
    }

    pub(super) fn went_on_after(&self, assigned: &TaskChild) -> Result<bool, String> {
        self.store.went_on_after(assigned)
    }

    pub(super) fn has_open_task(&self, thread: &str) -> bool {
        self.turns.has_open_task(thread)
    }

    pub(super) fn starting_follow_up(&self, thread: &str) -> bool {
        self.turns.works(thread) || self.turns.drain_pending(thread)
    }

    pub(super) fn waits_for_delegates(&self, thread: &str) -> bool {
        self.turns.has_open_task(thread)
            && !self.turns.works(thread)
            && !self.journal.task_pending(thread)
            && self.store.child_waits(thread) == Ok(true)
    }

    pub(super) fn task_to_stop(&self, task: &str, child: TaskChild) -> Result<TaskStop, String> {
        let below = self.store.work_below(&[task.to_owned()])?;
        let below: Vec<_> = below.into_iter().filter_map(|task| task.child).collect();
        let mut input_turns = self.store.task_input_turns(task)?;
        input_turns.retain(|input| input != &child && !below.contains(input));
        Ok(TaskStop {
            child,
            below,
            input_turns,
        })
    }

    pub(super) fn same_member(
        &self,
        request: &crate::store::DelegateGroup,
        choice: &crowbar_protocol::lever::Assignment,
    ) -> Result<bool, String> {
        Ok(!matches!(
            self.store.previous_role(request, choice)?,
            crate::store::PreviousRole::Different
        ))
    }

    pub(super) fn teammates(
        &self,
        parent: &str,
        project: &str,
    ) -> Result<Vec<crowbar_protocol::lever::Teammate>, String> {
        self.store.teammates(parent, project)
    }

    pub(super) fn interrupted_system_copies(&self) -> Result<Vec<(String, TaskSummary)>, String> {
        self.store.interrupted_system_copies()
    }

    pub(super) fn task_for_child(&self, thread: &str) -> Result<Option<(String, TaskSummary)>, String> {
        self.store.task_for_child(thread)
    }

    pub(super) fn read_only_thread(&self, thread: &str) -> Result<Option<(ReadOnlyLink, String)>, String> {
        let delegate = self.store.delegate_thread(thread)?;
        Ok(delegate.filter(|delegate| delegate.parent.access.limited()).map(
            |DelegateThread {
                 parent,
                 instance,
                 can_delegate,
             }| {
                (
                    ReadOnlyLink {
                        thread: parent.thread,
                        independent: parent.independent,
                        task: parent.task,
                        can_delegate,
                    },
                    instance,
                )
            },
        ))
    }

    pub(super) fn side_link(&self, thread: &str) -> Result<Option<SideLink>, String> {
        self.store.side_link(thread)
    }

    /// The link that holds a thread to its parent's access: an ordinary
    /// session beside the parent, or a child doing work for it.
    pub(super) fn held_link(&self, thread: &str) -> Result<Option<SideLink>, String> {
        match self.store.side_link(thread)? {
            Some(link) => Ok(Some(link)),
            None => self.store.delegate_link(thread),
        }
    }

    pub(super) fn delegate_link(&self, thread: &str) -> Result<Option<SideLink>, String> {
        self.store.delegate_link(thread)
    }

    pub(super) fn delegate_links_of(&self, children: &[&str]) -> Result<Vec<SideLink>, String> {
        self.store.delegate_links_of(children)
    }

    pub(super) fn ordinary_session_id(
        &self,
        parent: &str,
        choice: &Assignment,
        folder: &CheckedFolder,
    ) -> Result<Option<String>, String> {
        self.store.ordinary_session_id(parent, choice, folder)
    }

    pub(super) fn side_parent(&self, thread: &str) -> Result<Option<String>, String> {
        Ok(self
            .store
            .side_link(thread)?
            .filter(|side| !side.independent)
            .map(|side| side.parent))
    }

    pub(super) fn planning(&self, thread: &str) -> Result<bool, String> {
        self.store.planning(thread)
    }

    pub(super) fn sides_to_keep(&self) -> Result<Vec<SideLink>, String> {
        self.store.sides_to_keep()
    }

    pub(super) fn take_delegates_to_keep(&self) -> Result<Vec<SideLink>, String> {
        self.store.take_delegates_to_keep()
    }

    pub(super) fn task_parent(&self, thread: &str) -> Result<Option<TaskParent>, String> {
        self.store.task_parent(thread)
    }

    pub(super) fn side_history_for(&self, side: &str) -> Result<Option<String>, String> {
        self.store.side_history_for(side)
    }

    pub(super) fn prior_side_message(
        &self,
        side: &str,
        turn: u64,
        parent: &str,
        text: &str,
    ) -> Result<Option<PriorMessage>, String> {
        self.store.prior_side_message(side, turn, parent, text)
    }

    pub(super) fn changes_beside(
        &self,
        target: &crate::store::ChangeTarget,
    ) -> Result<Vec<(String, u64, crowbar_protocol::lever::ChangeSummary)>, ProjectError> {
        self.store.changes_beside(target)
    }

    pub(super) fn side_origin(&self, child: &str) -> Result<Option<crowbar_protocol::lever::SideOrigin>, String> {
        self.store.side_origin(child)
    }

    pub(super) fn shared_copy(&self, thread: &str) -> Result<Option<crate::store::SharedCopy>, String> {
        self.store.shared_copy(thread)
    }

    pub(super) fn in_managed_copy(&self, thread: Option<&str>, cwd: &str) -> Result<bool, String> {
        self.store.in_managed_copy(thread, cwd)
    }

    pub(super) fn side_source_matches(&self, source: &crowbar_protocol::lever::SideSource) -> Result<bool, String> {
        self.store.side_source_matches(source)
    }

    pub(super) fn native_side(&self, child: &str, instance: &str) -> Option<crate::harness::NativeFork> {
        self.store.native_side(child, instance).ok().flatten()
    }

    pub(super) fn delegate_evidence(
        &self,
        thread: &str,
        task: &TaskSummary,
        current: Option<&crate::observation::Observation>,
    ) -> Result<Option<crowbar_protocol::lever::DelegateEvidence>, String> {
        self.store.delegate_evidence(thread, task, current)
    }

    pub(super) fn edited_its_folder_since(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.store.edited_its_folder_since(thread, turn)
    }

    pub(super) fn briefed_before(&self, child: &str, turn: u64) -> Result<bool, String> {
        self.store.briefed_before(child, turn)
    }

    pub(super) fn folder_beside_copy(&self, child: &str) -> Result<Option<String>, String> {
        self.store.folder_beside_copy(child)
    }

    pub(super) fn root_that_was_copied(&self, source: &str, given_from: &str) -> Result<String, String> {
        self.store.root_that_was_copied(source.to_owned(), given_from)
    }

    pub(super) fn exchanges_messages(&self, group: &str) -> Result<bool, String> {
        self.store.exchanges_messages(group)
    }

    pub(super) fn limited_session(&self, thread: &str, instance: &str) -> Result<Option<LimitedSession>, ProjectError> {
        self.store.limited_session(thread, instance)
    }

    pub(super) fn task_history(&self, thread: &str, before: Option<u64>) -> Result<Option<TaskHistory>, String> {
        if self.meta(thread)?.is_none() {
            return Ok(None);
        }
        let mut page = self.store.task_history(thread, before)?;
        if before.is_none() && !self.store.groups_collecting(Some(thread))?.is_empty() {
            page.parent_activity = self.parent_activity(thread);
        }
        Ok(Some(page))
    }

    fn parent_activity(&self, thread: &str) -> Option<ParentActivity> {
        if self.stop_holds_results(thread) || self.stop_pending(Some(thread)) {
            return None;
        }
        Some(ParentActivity::while_collecting(
            self.turns.has_live_session_work(thread),
            self.turns.has_waiting_request(thread),
        ))
    }

    /// What the store holds about a thread apart from its turns.
    pub(super) fn meta(&self, thread_id: &str) -> Result<Option<ThreadMeta>, String> {
        self.store.thread_meta(thread_id)
    }

    pub(super) fn check_session_resume(
        &self,
        instance: &str,
        key: Option<&str>,
        session: &str,
    ) -> Result<(), ProjectError> {
        self.store.check_session_resume(instance, key, session)
    }

    pub(super) fn resume_starts(&self, thread: &str, count: u64) -> Result<(u64, u64, Option<u64>), String> {
        let (recent, live, current) = self.store.resume_starts(thread, count)?;
        let first = self
            .turns
            .shares()
            .waiting_shares()
            .filter(|s| s.thread_id == thread)
            .map(|s| s.turn)
            .chain(live)
            .chain(current)
            .chain(self.turns.first_command_turn(thread))
            .fold(recent, u64::min);
        Ok((recent, first, current))
    }

    pub(super) fn earlier_tasks(
        &self,
        thread: &str,
        before: u64,
        include_group: Option<&str>,
    ) -> Result<Vec<TaskSummary>, String> {
        self.store.earlier_tasks(thread, before, include_group)
    }

    /// The number of a thread's newest turn before turn `before`, if it has
    /// one.
    pub(super) fn turn_before(&self, thread_id: &str, before: u64) -> Result<Option<u64>, String> {
        self.store.turn_before(thread_id, before)
    }

    /// Whether a thread is archived.
    pub(super) fn archived(&self, thread_id: &str) -> Result<bool, String> {
        self.store.is_thread_archived(thread_id)
    }

    pub(super) fn in_archived_project(&self, thread: &str) -> Result<bool, String> {
        self.store.in_archived_project(thread)
    }

    pub(super) fn archive_scope(&self, project: &str) -> Result<ArchiveScope, ProjectError> {
        self.store.archive_scope(project)
    }

    pub(super) fn latest_turn(&self, thread_id: &str) -> Result<Option<(u64, TurnState, Option<TurnOrigin>)>, String> {
        self.store.latest_turn(thread_id)
    }

    pub(super) fn turn_state(&self, thread_id: &str, turn: u64) -> Result<Option<TurnState>, String> {
        if let Some(state) = self.journal.turn_ending(thread_id, turn) {
            return Ok(Some(state.clone()));
        }
        self.store.turn_state(thread_id, turn)
    }

    pub(super) fn sent_by(&self, thread_id: &str, turn: u64) -> Result<Option<crate::store::MessageSource>, String> {
        self.store.sent_by(thread_id, turn)
    }

    pub(super) fn turn_has_quotes(&self, thread_id: &str, turn: u64) -> Result<bool, String> {
        self.store.turn_has_quotes(thread_id, turn)
    }

    pub(super) fn message_sender(
        &self,
        thread: &str,
        turn: u64,
    ) -> Result<Option<crowbar_protocol::lever::MessageSender>, String> {
        self.store.message_sender(thread, turn)
    }

    pub(super) fn message_source(
        &self,
        thread_id: &str,
        turn: u64,
    ) -> Result<Option<crate::store::MessageSource>, String> {
        self.store.message_source(thread_id, turn)
    }

    pub(super) fn message_notes_visible(&self, recipient: &str, input: Option<NoteInput>) -> bool {
        input.is_none_or(|input| {
            self.store
                .message_notes_visible(recipient, input, &self.turns.unavailable_history())
                == Ok(true)
        })
    }

    pub(super) fn last_turn_mode(&self, thread_id: &str) -> Option<String> {
        self.store.last_turn_mode(thread_id).ok().flatten()
    }

    /// A thread's title, and who gave it when someone did.
    pub(super) fn title(&self, thread_id: &str) -> Result<Option<(String, Option<TitleBy>)>, String> {
        self.store.thread_title(thread_id)
    }

    pub(super) fn title_source_known(&self, thread: &str) -> Result<bool, String> {
        self.store.title_source_known(thread)
    }

    pub(super) fn history_for_handoff(&self, thread: &str) -> Result<Option<ThreadRecord>, String> {
        self.store.history_for_handoff(thread)
    }

    /// The `(harness_instance, harness_session_id, continuation_key)` tuples a
    /// thread retired across all prior instances.
    pub(super) fn retired_sessions_with_keys(
        &self,
        thread_id: &str,
    ) -> Result<Vec<(String, String, Option<String>)>, String> {
        self.store.retired_sessions_with_keys_for_thread(thread_id)
    }

    pub(super) fn private_prompt_pending(&self, thread: &str) -> bool {
        self.turns.working_turn(thread).is_some_and(|active| {
            matches!(active.dispatch, TurnDispatch::PromptInFlight { .. })
                && (active.private_input.is_some() || active.private_outcomes.is_some())
        })
    }

    pub(super) fn history_turn(&self, thread: &str, session: &str, is_subagent: bool) -> Option<(u64, Option<String>)> {
        let (turn, subagent) = self
            .tool_caller(thread, is_subagent, Some(session), "This turn was stopped.")
            .ok()?;
        if self.stop_caught(thread, turn) || self.stop_pending(Some(thread)) || self.holds_old_session(thread) {
            return None;
        }
        if !is_subagent
            && !matches!(
                &self.turns.working_turn(thread)?.dispatch,
                TurnDispatch::PromptInFlight { session_id } | TurnDispatch::HarnessStarted { session_id, .. }
                    if session_id == session
            )
        {
            return None;
        }
        Some((turn, subagent))
    }

    pub(super) fn history_path(&self) -> std::path::PathBuf {
        self.store.path().to_owned()
    }

    pub(super) fn history_link_visible(&self, link: &HistoryLink) -> Result<bool, String> {
        if self.being_deleted(&link.thread) {
            return Ok(false);
        }
        self.store.history_link_visible(link).map_err(|err| err.to_string())
    }

    pub(super) fn history_passage(&self, link: &HistoryLink) -> Result<Option<HistoryPassage>, String> {
        if !self.history_link_visible(link)? {
            return Ok(None);
        }
        self.store.history_passage(link).map_err(|err| err.to_string())
    }

    pub(super) fn recheck_history_page(&self, mut page: HistoryPage) -> Result<HistoryPage, String> {
        let mut visible = Vec::with_capacity(page.matches.len());
        for hit in page.matches {
            if self.history_passage(&hit.link)?.is_some() {
                visible.push(hit);
            }
        }
        page.matches = visible;
        Ok(page)
    }

    pub(super) fn agent_history_access(&self, caller: &str, target: &str) -> Option<crate::store::HistoryAccess> {
        if self.being_deleted(caller) || self.being_deleted(target) || self.holds_old_session(target) {
            return None;
        }
        self.store.agent_history_access(caller, target).ok().flatten()
    }

    pub(super) fn add_pending_requests(&self, threads: &mut [crowbar_protocol::lever::ThreadSummary]) {
        for thread in threads.iter_mut().filter(|t| t.waiting) {
            thread.pending = self.pending_requests(&thread.thread);
        }
    }

    fn request_links<'r>(
        &'r self,
        filter: Option<&'r str>,
    ) -> impl Iterator<Item = (RequestLink, &'r str, Option<&'r str>)> {
        let requests = self.turns.waiting_requests().map(|w| {
            (
                w.thread_id.as_str(),
                w.turn,
                &w.record.id,
                false,
                if w.record.secret.is_some() {
                    "Private input"
                } else {
                    w.record.title.as_str()
                },
                w.record.subagent.as_deref(),
            )
        });
        let shares = self.turns.shares().waiting_shares().filter(|w| !w.resolving).map(|w| {
            (
                w.thread_id.as_str(),
                w.turn,
                &w.id,
                true,
                "Share request",
                w.subagent_id.as_deref(),
            )
        });
        requests
            .chain(shares)
            .filter(move |(thread, ..)| filter.is_none_or(|id| id == *thread))
            .map(|(thread, turn, id, share, title, helper)| {
                (
                    RequestLink {
                        thread: thread.to_owned(),
                        turn,
                        request: id.clone(),
                        share,
                    },
                    title,
                    helper,
                )
            })
    }

    pub(super) fn pending_requests(&self, thread: &str) -> Vec<PendingRequest> {
        let mut pending: Vec<_> = self
            .request_links(Some(thread))
            .map(|(link, title, _)| PendingRequest {
                link,
                title: title
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .chars()
                    .take(80)
                    .collect(),
            })
            .collect();
        pending.sort_unstable_by(|a, b| a.link.cmp(&b.link));
        pending
    }

    pub(super) fn waiting_on_person(&self, thread: &str) -> bool {
        self.turns.waiting_requests().any(|w| w.thread_id == thread)
            || self
                .turns
                .shares()
                .waiting_shares()
                .any(|w| w.thread_id == thread && !w.resolving)
    }

    pub(super) fn list_threads_mcp(&self, caller: &str, arguments: &serde_json::Value) -> Result<String, String> {
        self.agent_history_access(caller, caller)
            .ok_or(crate::thread_read::UNAVAILABLE)?;
        let unavailable = self.turns.unavailable_history();
        crate::thread_read::list_threads(
            self.store,
            caller,
            &unavailable,
            arguments,
            crate::thread_read::MAX_LIST_THREADS_BYTES,
        )
    }

    pub(super) fn is_fork(&self, thread: &str) -> bool {
        self.store.is_fork(thread).unwrap_or(true)
    }

    pub(super) fn native_fork(&self, thread: &str, turn: u64, instance: &str) -> Option<crate::harness::NativeFork> {
        self.store
            .native_fork(thread, turn, instance, crate::handoff::MAX_HANDOFF_BYTES)
            .ok()
            .flatten()
    }

    pub(super) fn all_known_sessions(&self) -> Option<HashSet<String>> {
        self.store.all_known_harness_sessions().ok()
    }

    pub(super) fn has_undispatched_delete_for(&self, key: &HarnessKey) -> bool {
        self.turns.has_undispatched_delete_for(key)
    }

    pub(super) fn turn_references(&self, thread: &str) -> Option<Vec<String>> {
        self.store.turn_references(thread).ok()
    }

    /// The IDs a harness gave a thread's acts, and those it gave the
    /// sessions of its subagents, each where the store could be read.
    pub(super) fn harness_ids(
        &self,
        thread_id: &str,
    ) -> (Option<Vec<String>>, Option<crate::harness::SubagentSessions>) {
        (
            self.store.harness_call_ids(thread_id).ok(),
            self.store.subagent_sessions(thread_id).ok(),
        )
    }

    pub(super) fn assignment_choices(&self, thread: &str, turn: u64) -> Result<AssignmentChoices, String> {
        let source = self.turns.report_from(thread, turn).unwrap_or(turn);
        let evidence = self.store.assignment_evidence(thread, turn, source)?;
        let effective = evidence
            .saved
            .iter()
            .map(|choice| choice.effective(&evidence.saved))
            .collect();
        Ok(AssignmentChoices {
            evidence: Box::new(evidence),
            effective,
            in_use: BTreeSet::new(),
            pending: self.journal.pending_choices(),
        })
    }

    pub(super) fn turn_has_other_group(&self, thread_id: &str, turn_number: u64, key: &str) -> Result<bool, String> {
        let source = self.turns.report_from(thread_id, turn_number).unwrap_or(turn_number);
        self.store.turn_has_other_group(thread_id, source, turn_number, key)
    }

    pub(super) fn queued_folder(&self, id: &str) -> Result<Option<crate::store::QueuedFolder>, String> {
        self.store.queued_folder(id)
    }

    pub(super) fn queued_goal_access_changed(&self, thread: &str, id: &str) -> Result<bool, String> {
        self.store.queued_goal_access_changed(thread, id)
    }

    pub(super) fn has_checked_queue(&self, thread_id: &str) -> Result<bool, String> {
        self.store.has_checked_queue(thread_id)
    }

    pub(super) fn queued_threads(&self) -> Result<Vec<String>, String> {
        self.store.queued_threads()
    }

    pub(super) fn waiting_modes(&self, thread_id: &str) -> Result<Vec<String>, String> {
        self.store.waiting_modes(thread_id)
    }

    /// The first of a thread's messages that wait behind a turn, with the
    /// turn it waits behind.
    pub(super) fn next_queued(&self, thread_id: &str) -> Result<Option<(u64, QueuedRecord)>, String> {
        Ok(self.store.queued_of(thread_id, false)?.into_iter().next())
    }

    /// A thread's messages that wait behind a turn, each with the turn it
    /// waits behind.
    pub(super) fn queued(&self, thread_id: &str) -> Result<Vec<(u64, QueuedRecord)>, String> {
        self.store.queued_of(thread_id, false)
    }

    /// Whether a thread has messages that wait behind a turn.
    pub(super) fn has_queued(&self, thread_id: &str) -> bool {
        self.queued(thread_id).is_ok_and(|q| !q.is_empty())
    }

    pub(super) fn threads_for_instances(&self, ids: &HashSet<String>) -> Result<Vec<String>, String> {
        self.store.threads_for_instances(ids)
    }

    pub(super) fn take_list_changes(&self) -> Result<HashSet<String>, String> {
        self.store.take_list_changes()
    }

    /// The requested threads as the list shows them, with the ends the store has
    /// yet to take and with what works and waits now.
    pub(super) fn threads(&self, changed: Option<&HashSet<String>>) -> Result<Vec<ThreadSummary>, String> {
        let mut threads = match changed {
            Some(ids) => self.store.changed_threads(ids)?,
            None => self.store.list_threads()?,
        };
        let collecting = self.store.groups_collecting(None)?;
        let on_hold = self.held_until_a_decision();
        for thread in &mut threads {
            if let Some(parent) = &mut thread.parent
                && collecting.contains(&parent.group)
            {
                parent.activity = self.parent_activity(&parent.thread);
            }
            let has_working_turn = self.turns.has_working_turn(&thread.id);
            let works_beside_a_turn = self.turns.has_work_beside_a_turn(&thread.id);
            let waits = self.waiting_on_person(&thread.id) || on_hold.contains(&thread.id);
            self.journal
                .overlay_thread_summary(thread, has_working_turn, works_beside_a_turn, waits);
        }
        Ok(threads)
    }

    /// A thread's whole record, with the ends the store has yet to take.
    pub(super) fn thread(&self, thread_id: &str) -> Result<Option<ThreadRecord>, String> {
        self.thread_turns(thread_id, 0, u64::MAX)
    }

    pub(super) fn comparing_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.turns.comparing_turn(thread_id, turn)
    }

    pub(super) fn held_access(&self) -> Result<Vec<(String, u64, String)>, String> {
        let mut held = self.store.held_access()?;
        held.retain(|(thread, turn, _)| self.journal.turn_ending(thread, *turn).is_none());
        Ok(held)
    }

    /// A thread's record with only its turns numbered `first` to `last`.
    pub(super) fn thread_turns(&self, thread_id: &str, first: u64, last: u64) -> Result<Option<ThreadRecord>, String> {
        let mut record = self.store.get_thread_turns(thread_id, first, last)?;
        if let Some(record) = record.as_mut() {
            self.journal.overlay_thread_record(thread_id, record);
            for queued in record.turns.iter_mut().flat_map(|turn| &mut turn.queued) {
                if queued.state.awaits_harness() && !self.turns.steer_is_pending(&queued.id) {
                    queued.state = QueuedState::Uncertain;
                }
            }
        }
        Ok(record)
    }
}

impl<'a> Recorder<'a> {
    pub(super) fn release_group_copy(&self, owner: &str, copy: &str, kind: crate::cgroup::CopyRelease) -> bool {
        self.store.release_group_copy(owner, copy, kind)
    }

    pub(super) fn save_vacant_group(&self, owner: &str, group: &crate::cgroup::SavedGroup) -> bool {
        self.store.save_vacant_group(owner, group)
    }

    pub(super) fn save_group(&self, owner: &str, group: Option<&crate::cgroup::SavedGroup>) -> Result<(), String> {
        self.store.save_group(owner, group)
    }

    pub(super) fn keep_turn_private(&self, thread: &str, turn: u64) -> Result<(), String> {
        self.store.keep_turn_private(thread, turn)
    }

    pub(super) fn desktop_caller(
        &self,
        thread: &str,
        is_subagent: bool,
        session: Option<&str>,
    ) -> Result<(u64, Option<String>), String> {
        let caller = Recorded::new(self.store, self.journal, self.turns).tool_caller(
            thread,
            is_subagent,
            session,
            "This turn was stopped.",
        )?;
        self.keep_turn_private(thread, caller.0)?;
        Ok(caller)
    }

    pub(super) fn expire_goal_applications(&self, points: &[String], log: &mut Log) -> Vec<Broadcast> {
        self.store
            .expire_goal_applications(points)
            .unwrap_or_else(|error| {
                store_failed(log, error.message());
                Vec::new()
            })
            .into_iter()
            .map(|(project, thread)| super::wire::goals_changed(project, thread))
            .collect()
    }

    pub(super) fn link_goal_application(
        &self,
        project: &str,
        point: &str,
        goal: &IntegrationGoal,
    ) -> Result<(), ProjectError> {
        Recorded::new(self.store, self.journal, self.turns).check_goal_owner(project, &goal.thread)?;
        self.store.link_goal_application(project, point, goal)
    }

    pub(super) fn failed_goal_wait(
        &self,
        id: &str,
        reason: Option<&str>,
        now: i64,
    ) -> Result<Option<WaitRecord>, String> {
        self.store.failed_goal_wait(id, reason, now)
    }

    pub(super) fn failed_goal_return(&mut self, target: &TaskReturn, retry: bool) -> Result<bool, String> {
        let held = self.store.failed_goal_return(target, retry)?;
        if held {
            self.journal.group_changed(&target.parent, &target.group);
        }
        Ok(held)
    }

    pub(super) fn change_goal(
        &mut self,
        request: &ChangeGoal,
        idle: bool,
        actor: GoalActor,
        agent_turn: Option<u64>,
    ) -> Result<(GoalChanged, crate::store::GoalStop), ProjectError> {
        Recorded::new(self.store, self.journal, self.turns).check_goal_owner(&request.project, &request.thread)?;
        let (mut saved, stop) = match agent_turn {
            Some(turn) => self.store.route_goal(request, turn, unix_now())?,
            None => self.store.change_goal(request, idle, actor, unix_now())?,
        };
        if !saved.goal.routes.is_empty() {
            let unavailable = self.turns.unavailable_history();
            for route in &mut saved.goal.routes {
                if let Some(target) = &route.destination {
                    route.unavailable |= unavailable.contains(&target.thread.as_str());
                }
            }
        }
        for (_, group) in &stop.groups {
            self.journal.forget_group_return(group);
        }
        Ok((saved, stop))
    }

    pub(super) fn save_session_instructions(
        &self,
        thread: &str,
        turn: u64,
        session: &str,
        held: &crate::guidance::Held,
    ) -> Result<(), String> {
        self.store.save_session_instructions(thread, turn, session, held)
    }

    pub(super) fn take_recorded_recoveries(&mut self) -> BTreeSet<String> {
        self.journal.take_recorded_recoveries()
    }

    pub(super) fn interrupt_recorded_thread(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        self.journal.flush(self.store);
        if self.journal.has_unsaved_for_thread(thread_id) {
            self.journal.keep_recorded_recovery(thread_id);
            return Vec::new();
        }
        let ended = match self.store.interrupt_thread_working(thread_id, unix_now()) {
            Ok(ended) => ended,
            Err(err) => {
                store_failed(log, &err);
                self.journal.keep_recorded_recovery(thread_id);
                return Vec::new();
            }
        };
        let mut task_turns: Vec<_> = ended.turns.iter().map(|(turn, _)| *turn).collect();
        for (turn, _) in &ended.subagents {
            if !task_turns.contains(turn) {
                task_turns.push(*turn);
            }
        }
        for turn in task_turns {
            match self.store.is_assigned_turn(thread_id, turn) {
                Ok(false) => {}
                Ok(true) => self.journal.keep_task_ending(thread_id.to_string(), turn, true),
                Err(err) => {
                    store_failed(log, &err);
                    self.journal.keep_task_ending(thread_id.to_string(), turn, true);
                }
            }
        }
        let mut broadcasts = ended
            .subagents
            .into_iter()
            .map(|(turn, record)| Broadcast {
                thread_id: thread_id.to_string(),
                message: super::wire::subagent_event(thread_id, turn, &record),
            })
            .collect::<Vec<_>>();
        broadcasts.extend(ended.compactions.into_iter().map(|(turn, record)| Broadcast {
            thread_id: thread_id.to_string(),
            message: compaction_event(thread_id, turn, &record),
        }));
        let record = Recorded::new(self.store, self.journal, self.turns);
        broadcasts.extend(
            ended
                .turns
                .into_iter()
                .map(|(turn, state)| record.turn_lost(thread_id, turn, state)),
        );
        broadcasts
    }

    pub(super) fn fork_thread(&self, request: &ForkThread) -> Result<(String, ForkOrigin), ProjectError> {
        if self.turns.deleting(&request.thread)
            || self.turns.session_reset_pending(&request.thread)
            || self.journal.has_unsaved_turn_ending(&request.thread)
        {
            return Err(ProjectError::Invalid(
                "Wait for Lever to finish saving this thread.".into(),
            ));
        }
        self.store.fork_thread(request, unix_now())
    }

    pub(super) fn choose_fork_copy(&self, checked: &ForkChoice, folders: &[Folder]) -> Result<String, ProjectError> {
        let thread = &checked.choice.thread;
        if self.turns.deleting(thread)
            || self.turns.has_working_turn(thread)
            || self.turns.session_reset_pending(thread)
        {
            return Err(ProjectError::Invalid(
                "Choose the folder before sending a message.".into(),
            ));
        }
        self.store.choose_fork_copy(checked, folders, unix_now())
    }

    pub(super) fn begin_removal(
        &self,
        plan: &Plan,
        caller: Option<&str>,
        seals: &[String],
    ) -> Result<Vec<Approved>, ProjectError> {
        self.store.begin_removal(plan, caller, seals)
    }

    pub(super) fn begin_retention(&self, plan: &Plan, inspection: &Inspection) -> Result<Vec<Approved>, ProjectError> {
        self.store.begin_retention(plan, inspection)
    }

    pub(super) fn save_versions(
        &self,
        review: &crowbar_protocol::lever::VersionReview,
    ) -> Result<Vec<Broadcast>, String> {
        let mut events: Vec<_> = self
            .store
            .save_versions(review)?
            .into_iter()
            .map(|task| task_event(review.thread.clone(), task))
            .collect();
        if let (Some(goal), Some(first)) = (&review.goal, review.versions.first()) {
            events.push(super::wire::goals_changed(
                first.alternative.project.clone(),
                goal.thread.clone(),
            ));
        }
        Ok(events)
    }

    pub(super) fn settle_removals(
        &self,
        entries: &[Approved],
        outcomes: &[Outcome],
    ) -> Result<Vec<Broadcast>, ProjectError> {
        let settled = self.store.settle_removals(entries, outcomes)?;
        let mut events: Vec<_> = settled
            .threads
            .into_iter()
            .map(|thread| thread_updated(&thread, ThreadChange::default()))
            .collect();
        for (parent, group) in settled.groups {
            if let Ok(tasks) = self.store.group_tasks(&parent, &group) {
                events.extend(
                    tasks
                        .into_iter()
                        .filter(|task| {
                            task.copy
                                .as_ref()
                                .and_then(|c| c.made.as_ref())
                                .is_some_and(|copy| copy.copy_removed)
                        })
                        .map(|task| task_event(parent.clone(), task)),
                );
            }
        }
        Ok(events)
    }

    pub(super) fn save_copy(
        &self,
        request: &CreateProjectCopy,
        copy: &ProjectCopy,
        launch: Option<&CopyLaunch>,
        parent: Option<&str>,
    ) -> Result<(), ProjectError> {
        match (launch, parent) {
            (Some(launch), _) => self.store.save_launch_copy(request, copy, launch),
            (None, Some(parent)) => self.store.save_task_copy(request, copy, parent),
            (None, None) => self.store.save_copy(request, copy),
        }
    }

    pub(super) fn keep_unstarted_copy(&self, id: &str) -> Result<(), ProjectError> {
        self.store.keep_unstarted_copy(id)
    }

    pub(super) fn forget_unpublished_copy(&self, id: &str, folder: &str) -> Result<(), ProjectError> {
        self.store.forget_unpublished_copy(id, folder)
    }

    pub(super) fn begin_launch(&self, launch: crate::store::LaunchRecord<'_>) -> Result<(), String> {
        self.store.begin_launch(launch, unix_now())
    }

    pub(super) fn save_copy_setup(
        &self,
        copy: &ProjectCopy,
        expected: Option<&CopySetup>,
        next: &CopySetup,
        launch: Option<(Option<&str>, &LaunchThread)>,
    ) -> Result<(), ProjectError> {
        self.store.save_copy_setup(copy, expected, next, launch)
    }

    pub(super) fn remove_project(&self, project: &str) -> Result<(), ProjectError> {
        self.store.remove_project(project)
    }

    pub(super) fn update_missing_projects(
        &self,
        checked: BTreeMap<String, ProjectPaths>,
    ) -> Result<bool, ProjectError> {
        self.store.update_missing_projects(checked)
    }

    pub(super) fn save_action_project(
        &self,
        expected: &ActionProject,
        next: &ActionProject,
    ) -> Result<ProjectCatalog, ProjectError> {
        ProjectCatalog::new(self.store, self.store.save_action_project(expected, next)?)
    }

    pub(super) fn save_project_start(&self, change: &SetProjectStart) -> Result<ProjectCatalog, ProjectError> {
        ProjectCatalog::new(self.store, self.store.save_project_start(change)?)
    }

    pub(super) fn open_project(&self, folder: &Folder, project: Option<&str>) -> Result<String, ProjectError> {
        self.store.open_project(folder, project)
    }

    pub(super) fn recover_project_folder(
        &self,
        request: &crowbar_protocol::lever::RecoverProjectFolder,
        recovered: &crate::project::RecoveredFolder,
        threads: &[crate::store::RecoveredThread],
    ) -> Result<Vec<WaitRecord>, ProjectError> {
        self.store
            .recover_project_folder(request, recovered, threads, unix_now())
    }

    pub(super) fn move_to_project(
        &self,
        request: &crowbar_protocol::lever::MoveToProject,
        checked: &crate::project::CheckedMove,
        returning: Option<&crate::project::CopyReturn>,
        old_session: Option<&str>,
    ) -> Result<Vec<WaitRecord>, ProjectError> {
        self.store
            .move_to_project(request, checked, returning, old_session, unix_now())
    }

    pub(super) fn match_projects(
        &mut self,
        paths: std::collections::BTreeMap<String, Option<Vec<Folder>>>,
    ) -> Result<bool, ProjectError> {
        self.store.match_projects(paths)
    }

    pub(super) fn choose_project(
        &self,
        thread: &str,
        cwd: &str,
        folders: &[Folder],
        project: Option<&str>,
    ) -> Result<(), ProjectError> {
        self.store.choose_project(thread, cwd, folders, project)
    }

    pub(super) fn new(store: &'a Store, journal: &'a mut WriteBehindJournal, turns: &'a mut TurnTracker) -> Self {
        Self { store, journal, turns }
    }

    /// The store did not take something of a thread. The log says so, and
    /// the turn the thread is working on ends as failed, not as done.
    pub(super) fn could_not_save(&mut self, thread_id: &str, err: &str, log: &mut Log) {
        let turn = if let Some(active) = self.turns.working_turn_mut(thread_id) {
            active.unsaved = true;
            Some(active.turn)
        } else {
            self.store.latest_turn(thread_id).ok().flatten().map(|(turn, ..)| turn)
        };
        match turn {
            Some(turn) => self.lost_part(thread_id, turn, err, log),
            None => store_failed(log, err),
        }
    }

    pub(super) fn lost_part(&mut self, thread_id: &str, turn: u64, err: &str, log: &mut Log) {
        store_failed(log, err);
        self.journal.mark_incomplete(thread_id, turn);
    }

    pub(super) fn save_due_text(&self, log: &mut Log) {
        if let Some(err) = self.store.save_due_text() {
            store_failed(log, &err);
        }
    }

    pub(super) fn save_text(&self, thread: &str, log: &mut Log) {
        if let Err(err) = self.store.save_text(Some(thread)) {
            store_failed(log, &err);
        }
    }

    pub(super) fn retry_steers(&mut self, retry: bool) {
        self.journal.retry_steers(retry);
    }

    /// Tries again to save each end the store did not take.
    pub(super) fn save_endings(&mut self) {
        self.journal.flush(self.store);
    }

    pub(super) fn save_before_access_choice(&mut self, thread: &str) -> Result<(), &'static str> {
        self.save_endings();
        if self.journal.withdrawing_access(thread) {
            return Err("Lever is still saving the change to this thread’s access. Try again shortly.");
        }
        Ok(())
    }

    pub(super) fn begin_changes(&self, target: &crate::store::ChangeTarget) -> Result<(), ProjectError> {
        self.store.begin_changes(target)
    }

    pub(super) fn begin_recovery_point(&self, target: &crate::store::ChangeTarget) -> Result<String, ProjectError> {
        self.store.begin_recovery_point(target)
    }

    pub(super) fn forget_changes(&self, target: &crate::store::ChangeTarget) -> Result<(), ProjectError> {
        self.store.forget_changes(target)
    }

    pub(super) fn confirm_change_project(
        &self,
        thread: &str,
        project: &str,
        ancestors: &[Folder],
    ) -> Result<bool, ProjectError> {
        self.store.confirm_change_project(thread, project, ancestors)
    }

    pub(super) fn save_changes(
        &self,
        target: &crate::store::ChangeTarget,
        result: &crate::project::history::Comparison,
        compared_at: i64,
    ) -> Result<crowbar_protocol::lever::ChangeSummary, ProjectError> {
        self.store.save_changes(target, result, compared_at)
    }

    pub(super) fn end_desktop_ask(&mut self, id: &str) -> Result<bool, String> {
        self.journal.end_desktop_ask(self.store, id)
    }

    pub(super) fn stop_desktop_asks(&self, thread: &str, ids: &[String]) -> Result<(), String> {
        self.store.retire_root_asks(thread, ids)
    }

    pub(super) fn save_turn_stop(&mut self, thread: &str, turn: u64, log: &mut Log) {
        if let Err(err) = self.store.mark_turn_stopping(thread, turn) {
            store_failed(log, &err);
            self.journal.retry_stop(PendingStop::Turn {
                thread: thread.into(),
                turn,
                sender: None,
            });
        } else {
            self.journal.turn_stop_saved(thread, turn);
        }
    }

    pub(super) fn withdrawn_turn(&mut self, parent: &str, turn: u64, side: &str) {
        self.journal.withdrawn_turn(parent, turn, side);
    }

    pub(super) fn retry_turn_stops(&mut self, thread: &str, log: &mut Log) {
        for turn in self.journal.pending_turn_stops(thread) {
            match self.retry_turn_stop(thread, turn) {
                Ok(()) => self.journal.turn_stop_saved(thread, turn),
                Err(err) => store_failed(log, &err),
            }
        }
    }

    pub(super) fn retry_turn_stop(&self, thread: &str, turn: u64) -> Result<(), String> {
        if self
            .turns
            .working_turn(thread)
            .is_some_and(|active| active.turn == turn && active.stop_asked.is_some())
            || self
                .turns
                .working_prompt(thread, turn)
                .is_some_and(|prompt| prompt.stop_asked.is_some())
            || self.journal.turn_ending(thread, turn) == Some(&TurnState::Stopped)
        {
            self.store.mark_turn_stopping(thread, turn)?;
        }
        Ok(())
    }

    pub(super) fn stop_launches(&mut self, thread: &str, turn: Option<u64>, now: Instant) -> Vec<String> {
        self.journal.stop_launches(thread, turn, now)
    }

    pub(super) fn retry_stop(&mut self, stop: PendingStop) {
        self.journal.retry_stop(stop);
    }

    pub(super) fn take_stops(&mut self) -> Vec<PendingStop> {
        self.journal.take_stops()
    }

    pub(super) fn record_delegate_source(
        &self,
        thread: &str,
        turn: u64,
        source: &crate::observation::Observation,
        inputs: &[NoteInput],
    ) -> Result<(), String> {
        self.store.record_delegate_source(thread, turn, source, inputs)
    }

    pub(super) fn begin_group(
        &mut self,
        request: &DelegateGroup,
        folder: &CheckedFolder,
        plans: &[DelegatePlan],
        mut admission: Admission,
        log: &mut Log,
    ) -> Result<RecordedGroup, String> {
        if let Some(source) = self.turns.report_from(&request.thread, request.turn) {
            admission.by_person |= self.store.turn_delegate(&request.thread, source)?.is_some();
        }
        let (mut receipt, tasks) = self.store.begin_group(request, folder, plans, admission)?;
        let turns = tasks
            .iter()
            .filter_map(|task| Some(task.child.as_ref()?.turn))
            .collect();
        let mut broadcasts = Vec::new();
        for (parent, task) in self.tasks_begun(&request.thread, tasks, log) {
            if let Some(member) = receipt.tasks.iter_mut().find(|member| member.task == task.id)
                && let DelegateOutcome::Started { overlaps, .. } = &mut member.outcome
            {
                overlaps.clone_from(&task.overlaps);
            }
            broadcasts.push(task_event(parent, task));
        }
        Ok(RecordedGroup {
            receipt,
            turns,
            broadcasts,
        })
    }

    pub(super) fn rows_above(&mut self, broadcasts: &[Broadcast], log: &mut Log) -> Vec<Broadcast> {
        let mut events = Vec::new();
        let mut checked = BTreeSet::new();
        let mut owners = BTreeSet::new();
        for (thread, turn) in self.turns.take_goal_work_changes() {
            let Some(turn) = turn else {
                match self.store.attached_goal_conversations(&thread) {
                    Ok(attached) => owners.extend(attached),
                    Err(err) => {
                        store_failed(log, &err.to_string());
                        self.turns.desktop_stop_changed(&thread);
                    }
                }
                continue;
            };
            match self.store.goal_owner(&thread, turn) {
                Ok(Some(owner)) => {
                    owners.insert(owner);
                }
                Ok(None) => {}
                Err(err) => store_failed(log, &err),
            }
        }
        events.extend(
            owners
                .into_iter()
                .map(|(project, thread)| super::wire::goals_changed(project, thread)),
        );
        for broadcast in broadcasts {
            let EventFrame::Event(event) = &broadcast.message else {
                continue;
            };
            if let WireEvent::Wait { wait, .. } = event.as_ref()
                && self.turns.attached_task_parent(&wait.thread).is_some()
            {
                self.turns.check_input_rows(&wait.thread);
            }
            if let WireEvent::ShareRequest { thread, request, .. } = event.as_ref()
                && request.state == ShareRequestState::Waiting
            {
                self.save_text(thread, log);
            }
            if let WireEvent::Task { thread, task } = event.as_ref() {
                self.turns.row_told(thread, task);
                if (task.ended.is_some() || task.independent)
                    && matches!(
                        task.fleet.as_deref(),
                        Some(crowbar_protocol::lever::FleetTaskView::Outgoing { .. })
                    )
                    && checked.insert(&task.group)
                {
                    match self.store.ended_tasks_above(&task.group) {
                        Ok(rows) => {
                            for (parent, task) in rows {
                                self.turns.row_told(&parent, &task);
                                events.push(task_event(parent, task));
                            }
                        }
                        Err(err) => store_failed(log, &err),
                    }
                }
            }
        }
        if let Some(shares) = self.turns.changed_shares() {
            match self.store.set_waiting_shares(&shares) {
                Ok(()) => self.turns.shares_told(shares),
                Err(err) => store_failed(log, &err),
            }
        }
        while let Some((child, check)) = self.turns.next_row_to_check() {
            if check.include_inputs
                || self.turns.attached_task_parent(&child).is_some() && !self.turns.has_open_task(&child)
                || self
                    .turns
                    .working_turn(&child)
                    .is_some_and(|active| active.parked_assignment().is_some())
            {
                match self.store.assignments_for_child(&child, true) {
                    Ok(rows) => {
                        for (parent, task) in rows {
                            if !check.ask_changed && self.turns.told_row(&task) {
                                continue;
                            }
                            self.turns.row_told(&parent, &task);
                            events.push(task_event(parent, task));
                        }
                    }
                    Err(err) => store_failed(log, &err),
                }
                continue;
            }
            let row = self.store.active_task_for_child(&child).and_then(|row| {
                self.store
                    .with_changes(row.filter(|(_, task)| !self.turns.told_row(task)))
            });
            match row {
                Ok(Some((parent, task))) => {
                    self.turns.row_told(&parent, &task);
                    events.push(task_event(parent, task));
                }
                Ok(None) => {}
                Err(err) => store_failed(log, &err),
            }
        }
        events
    }

    fn tasks_begun(&mut self, parent: &str, tasks: Vec<TaskSummary>, log: &mut Log) -> Vec<(String, TaskSummary)> {
        let mut writers = Vec::new();
        let mut begun = Vec::new();
        for task in tasks {
            let assignment = (parent.to_owned(), task);
            if let Some(child) = &assignment.1.child {
                if !assignment.1.access.limited() {
                    writers.push((child.thread.clone(), child.turn));
                }
                self.turns.remember_parent(&child.thread, Some(&assignment));
            }
            begun.push(assignment);
        }
        for (child, turn) in writers {
            begun.extend(self.files_noted(&child, turn, false, log));
        }
        begun
    }

    pub(super) fn set_answer_waits(&self, waits: &BTreeMap<String, u8>) -> Result<(), String> {
        self.store.set_answer_waits(waits)
    }

    pub(super) fn queue_project_wait(&self, task: &str, project: &str, limit: u8) -> Result<(), String> {
        self.store.queue_project_wait(task, project, limit)
    }

    pub(super) fn begin_waiting(
        &mut self,
        task: &str,
        plan: &DelegatePlan,
        now: i64,
        project_limit: u8,
        log: &mut Log,
    ) -> Result<Option<(u64, Vec<Broadcast>)>, String> {
        let Some((parent, started)) = self.store.begin_waiting(task, plan, now, project_limit)? else {
            return Ok(None);
        };
        let turn = started.child.as_ref().ok_or("The started task has no child.")?.turn;
        let events = self.tasks_begun(&parent, vec![started], log);
        Ok(Some((
            turn,
            events
                .into_iter()
                .map(|(parent, task)| task_event(parent, task))
                .collect(),
        )))
    }

    pub(super) fn end_held_out(&mut self) -> Result<Vec<Broadcast>, String> {
        let ended = self.store.end_held_out(unix_now())?;
        Ok(self.tasks_ended(ended))
    }

    pub(super) fn set_start_needs(&mut self, needs: &BTreeMap<String, StartNeed>) -> Result<(), String> {
        self.store.set_start_needs(needs)
    }

    pub(super) fn set_project_checks(&mut self, checks: &BTreeMap<String, Option<&str>>) -> Result<(), String> {
        self.store.set_project_checks(checks)
    }

    pub(super) fn set_preparing_copies(
        &mut self,
        preparing: &BTreeSet<String>,
        resting: &BTreeSet<String>,
    ) -> Result<(), String> {
        self.store.set_preparing_copies(preparing, resting)
    }

    pub(super) fn not_started(&mut self, task: &str, reason: &str) -> Result<Vec<Broadcast>, String> {
        let ended = self.store.not_started(task, reason, unix_now())?;
        Ok(self.tasks_ended(ended))
    }

    pub(super) fn cancel_waiting(&mut self, task: &str) -> Result<Vec<Broadcast>, String> {
        let ended = self.store.cancel_waiting(task, unix_now())?;
        Ok(self.tasks_ended(ended))
    }

    fn tasks_ended(&mut self, ended: Vec<FinishedTask>) -> Vec<Broadcast> {
        ended.into_iter().map(|finished| self.task_ended(finished)).collect()
    }

    pub(super) fn close_incoming(&self, id: &FleetTaskId, refused: Option<&FleetWork>) -> Result<(), String> {
        self.store.close_incoming(id, refused)
    }

    pub(super) fn withhold_fleet_result(&self, task: &str) -> Result<(), String> {
        self.store.withhold_fleet_result(task)
    }

    pub(super) fn end_fleet_wait(
        &mut self,
        outgoing: &OutgoingTask,
        state: FleetTaskState,
    ) -> Result<Broadcast, String> {
        let finished = self.store.end_fleet_wait(outgoing, state, unix_now())?;
        Ok(self.task_ended(finished))
    }

    pub(super) fn fleet_revoked(&mut self, pair: &FleetPair) -> Result<Vec<Broadcast>, String> {
        Ok(self
            .store
            .fleet_revoked(pair)?
            .into_iter()
            .map(|(thread, task)| task_event(thread, task))
            .collect())
    }

    pub(super) fn fleet_contact(
        &mut self,
        outgoing: &OutgoingTask,
        stop: bool,
    ) -> Result<(i64, Option<Broadcast>), String> {
        let (contact, task) = self.store.fleet_contact(outgoing, stop)?;
        Ok((
            contact,
            (!outgoing.ended).then(|| task_event(outgoing.id.parent.clone(), task)),
        ))
    }

    pub(super) fn reconcile_fleet(
        &mut self,
        contact: i64,
        receipt: &FleetTaskReceipt,
    ) -> Result<Option<Broadcast>, String> {
        let finished = self.store.reconcile_fleet(contact, receipt, unix_now())?;
        Ok(finished.map(|finished| self.fleet_update(finished)))
    }

    pub(super) fn observe_handoff(
        &mut self,
        contact: i64,
        receipt: &FleetTaskReceipt,
    ) -> Result<Option<Broadcast>, String> {
        let finished = self.store.observe_handoff(contact, receipt, unix_now())?;
        Ok(finished.map(|finished| self.fleet_update(finished)))
    }

    fn fleet_update(&mut self, finished: FinishedTask) -> Broadcast {
        if finished.assignment.1.ended.is_some() {
            self.task_ended(finished)
        } else {
            task_event(finished.assignment.0, finished.assignment.1)
        }
    }

    fn task_ended(&mut self, finished: FinishedTask) -> Broadcast {
        if let Some(child) = &finished.assignment.1.child {
            for group in &finished.held {
                self.journal.group_changed(&child.thread, group);
            }
        }
        let mut assignment = finished.assignment;
        self.turns.look_for_notices(&assignment.0);
        if let Some(ready) = finished.ready {
            self.journal.keep_return(ready, false);
        }
        if assignment.1.report != TaskReport::Group {
            assignment.1.return_pending = false;
        }
        if let Some(child) = &assignment.1.child {
            self.turns.remember_parent(&child.thread, Some(&assignment));
        }
        task_event(assignment.0, assignment.1)
    }

    fn files_noted(&mut self, thread: &str, turn: u64, changed: bool, log: &mut Log) -> Vec<(String, TaskSummary)> {
        let tasks = self.store.note_overlaps(thread, turn).and_then(|shares| {
            let shares: BTreeSet<_> = shares.into_iter().collect();
            let mut children = shares.clone();
            if changed {
                children.extend(self.store.tasks_beside(thread, turn)?);
            }
            let mut tasks = Vec::new();
            for child in children {
                let task = self.store.child_assignment(&child.0, Some(child.1))?;
                tasks.extend(task.filter(|(_, task)| shares.contains(&child) || !self.turns.told_files(task)));
            }
            Ok(tasks)
        });
        tasks.unwrap_or_else(|err| {
            store_failed(log, &err);
            Vec::new()
        })
    }

    pub(super) fn file_events(&mut self, thread: &str, turn: u64, changed: bool, log: &mut Log) -> Vec<Broadcast> {
        self.files_noted(thread, turn, changed, log)
            .into_iter()
            .map(|(parent, task)| task_event(parent, task))
            .collect()
    }

    /// Saves which files a thread's harness said it changed.
    pub(super) fn files_edited(
        &mut self,
        thread: &str,
        turn: u64,
        paths: &[std::path::PathBuf],
        log: &mut Log,
    ) -> Vec<Broadcast> {
        match self.store.files_edited(thread, turn, paths, unix_now()) {
            Ok(saved) => {
                let mut broadcasts = self.file_events(thread, turn, saved.newer_edit, log);
                if saved.new_file || !paths.is_empty() && self.store.has_goal_applications() {
                    broadcasts.push(super::wire::files_edited(Some(thread.to_owned()), None));
                }
                broadcasts
            }
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }

    pub(super) fn update_report_hold(
        &mut self,
        thread: &str,
        group: &str,
        revision: u64,
        folder: &Folder,
        check: crate::store::ReportCheck,
    ) -> Result<(), String> {
        self.store.update_report_hold(thread, group, revision, folder, check)
    }

    pub(super) fn set_report_harnesses(&mut self, runnable: &[String], active_only: &[String]) -> Result<(), String> {
        self.store.set_report_harnesses(runnable, active_only)
    }

    pub(super) fn begin_recovery(
        &mut self,
        request: &crowbar_protocol::lever::RecoverTasks,
        folder: &CheckedFolder,
        plan: &crate::store::RecoveryPlan,
        admission: Admission,
    ) -> Result<Vec<u64>, String> {
        let tasks = self.store.recover_assignments(request, folder, plan, admission)?;
        let mut turns = Vec::new();
        for task in tasks {
            if let Some(child) = task.child.clone()
                && plan.turns.iter().any(|saved| saved.task == task.id)
            {
                turns.push(child.turn);
                self.turns
                    .remember_parent(&child.thread, Some(&(request.thread.clone(), task)));
            }
        }
        Ok(turns)
    }

    pub(super) fn start_failed(
        &mut self,
        child: &str,
        turn: u64,
        session: Option<&str>,
        reason: &crowbar_protocol::lever::StartFailure,
    ) -> Result<crate::store::NextStart, String> {
        self.store.start_failed(child, turn, session, reason)
    }

    pub(super) fn start_again(&mut self, child: &str, turn: u64) -> Result<bool, String> {
        self.store.start_again(child, turn)
    }

    pub(super) fn record_system_recovery(
        &mut self,
        parent: String,
        mut task: TaskSummary,
    ) -> Result<Vec<Broadcast>, String> {
        let copy = task.system_copy.as_mut().ok_or("The task has no system copy.")?;
        let owner = copy.owner.clone().ok_or("The task has no system copy owner.")?;
        self.store.save_system_copy(&owner, None, Some(&task.id), copy)?;
        Ok(vec![task_event(parent, task)])
    }

    pub(super) fn save_system_copy(
        &mut self,
        child: &str,
        turn: u64,
        copy: &mut crowbar_protocol::lever::TaskSystemCopy,
        log: &mut Log,
    ) -> Result<Vec<Broadcast>, String> {
        self.store.save_system_copy(child, Some(turn), None, copy)?;
        Ok(self.task_changed(child, turn, log))
    }

    /// Tells the parent how the assignment of a child's turn now stands.
    pub(super) fn task_changed(&self, child: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        match self.store.child_assignment(child, Some(turn)) {
            Ok(assignment) => assignment
                .into_iter()
                .map(|(parent, task)| task_event(parent, task))
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }

    pub(super) fn stop_new_waits(&mut self, thread: Option<&str>) -> Result<(), String> {
        self.store.set_waits_stopped(thread, true)
    }

    pub(super) fn begin_side(&mut self, start: &crate::store::SideStart<'_>, now: i64) -> Result<u64, String> {
        let turn = self.store.begin_side(start, now)?;
        self.turns
            .remember_side(start.child, Some(&start.request.source.thread));
        Ok(turn)
    }

    pub(super) fn set_side_mode(&mut self, side: &str, mode: &str, own: &str) -> Result<(), String> {
        self.store.set_side_mode(side, mode, own, unix_now())
    }

    pub(super) fn hold_assignment_return(&mut self, thread: &str, turn: u64) -> Result<Option<String>, String> {
        Ok(self
            .store
            .pending_goal_return(thread, turn)?
            .then(|| self.hold_goal_dispatch(thread, turn, "goal-access")))
    }

    pub(super) fn hold_goal_dispatch(&mut self, thread: &str, turn: u64, fallback: &str) -> String {
        let reason = self
            .store
            .goal_wake_hold(thread, crate::store::GoalWake::Turn(turn))
            .ok()
            .flatten()
            .unwrap_or(fallback);
        self.store.hold_goal_dispatch(thread, turn, reason)
    }

    pub(super) fn begin_goal_dispatch(&mut self, thread: &str, turn: u64) -> Result<(), String> {
        self.store.begin_goal_dispatch(thread, turn)
    }

    pub(super) fn deliver_goal_handoff(&mut self, thread: &str, turn: u64) -> Result<(), String> {
        self.store.deliver_goal_handoff(thread, turn)
    }

    pub(super) fn begin_reminder_dispatch(&mut self, thread: &str, turn: u64) -> Result<bool, String> {
        let Some(active) = self.turns.working_prompt(thread, turn) else {
            return Ok(false);
        };
        let Some(reminder) = &active.reminder else {
            return Ok(false);
        };
        self.store.begin_reminder_dispatch(
            thread,
            turn,
            &reminder.owner,
            &reminder.wait,
            active.handoff_pending && active.handoff_prompt.is_some(),
        )
    }

    pub(super) fn prompt_sent(&mut self, thread: &str, turn: u64, log: &mut Log) {
        use super::reminder::{Effect, Event, Facts, State};
        if let Some(mut reminder) = self
            .turns
            .working_prompt_mut(thread, turn)
            .and_then(|active| active.reminder.take())
        {
            if let State::Attempted(check) = reminder.state
                && reminder.advance(Event::Called(check), Facts::Current) == Effect::SaveReceipt
                && let Err(error) = self.journal.save_reminder_receipt(self.store, *reminder)
            {
                store_failed(log, &error);
            }
            return;
        }
        if let Err(err) = self.store.prompt_sent(thread, turn) {
            store_failed(log, &err);
        }
    }

    pub(super) fn private_outcomes(&self, thread: &str) -> Result<Option<(String, String)>, String> {
        self.store.private_outcomes(thread).map(|pending| {
            pending.map(|(data, ids)| {
                let status = if data.contains(r#""outcome":"uncertain""#) {
                    "These private requests closed. An uncertain delivery could not be confirmed. Do not retry it automatically."
                } else {
                    "These private requests closed without providing input."
                };
                let context = format!(
                    "[From Lever] {status} The JSON is data.\n{}",
                    crate::format::escape_prompt_json(&data)
                );
                (context, ids)
            })
        })
    }

    pub(super) fn private_delivery(&mut self, request: &str, answer: &str) -> Result<Option<Broadcast>, String> {
        let Some((thread_id, turn, record)) = self.store.private_delivery(request, answer)? else {
            return Ok(None);
        };
        self.turns.check_input_rows(&thread_id);
        Ok(Some(Broadcast {
            message: request_event(&thread_id, turn, &record),
            thread_id,
        }))
    }

    pub(super) fn private_prompt_accepted(&mut self, thread: &str, turn: u64, log: &mut Log) {
        let Some(active) = self
            .turns
            .working_prompt_mut(thread, turn)
            .filter(|active| matches!(active.dispatch, TurnDispatch::PromptInFlight { .. }))
        else {
            return;
        };
        if let Some(included) = &active.private_outcomes {
            match self.store.clear_private_outcomes(thread, included) {
                Ok(()) => active.private_outcomes = None,
                Err(error) => store_failed(log, &error),
            }
        }
        if let Some(request) = active.private_input.take() {
            self.turns.secrets_mut().finish_input(&request, "provided");
        }
    }

    pub(super) fn set_planning(&mut self, thread: &str, session: Option<&str>) -> Result<(), String> {
        self.store.set_planning(thread, session)
    }

    pub(super) fn side_prompt(&self, child: &str) -> Result<Option<String>, String> {
        self.store.side_prompt(child)
    }

    pub(super) fn promote_side(
        &mut self,
        child: &str,
        parent: &str,
        mode: &str,
        over: &[String],
    ) -> Result<bool, String> {
        let promoted = self.store.promote_side(child, parent, mode, over)?;
        if promoted {
            self.turns.remember_side(child, None);
        }
        Ok(promoted)
    }

    pub(super) fn promote(
        &mut self,
        thread: &str,
        task: &str,
        mode: Option<&str>,
        over: &[String],
    ) -> Result<Vec<(String, TaskSummary)>, String> {
        let assignments = self.store.promote_in(thread, task, mode, over)?;
        if !assignments.is_empty() {
            self.turns.remember_parent(thread, None);
        }
        Ok(assignments)
    }

    pub(super) fn cancel_task(&mut self, stop: &TaskStop) -> Result<(), String> {
        self.store.cancel_task(&stop.child)
    }

    pub(super) fn discussion(
        &mut self,
        scope: &DiscussionScope,
        folder: &CheckedFolder,
        after: u64,
        wait: bool,
    ) -> Result<Option<DiscussionPage>, String> {
        self.store
            .read_discussion(scope, folder, after, wait, &self.turns.unavailable_history())
    }

    pub(super) fn post_message(
        &mut self,
        scope: &DiscussionScope,
        folder: &CheckedFolder,
        post: &NewTaskMessage,
    ) -> Result<(PostResult, Vec<Broadcast>), String> {
        let (result, update) = self
            .store
            .post_task_message(scope, folder, post, &self.turns.unavailable_history())?;
        Ok((
            result,
            update
                .into_iter()
                .map(|task| task_event(scope.parent.clone(), task))
                .collect(),
        ))
    }

    pub(super) fn set_group_pause(
        &mut self,
        parent: &str,
        group: &str,
        pause: bool,
    ) -> Result<Option<Vec<(String, TaskSummary)>>, String> {
        self.store.set_group_pause(parent, group, pause)
    }

    pub(super) fn drop_stopped_group_queue(&mut self, thread: &str) -> Result<Vec<(u64, QueuedRecord)>, String> {
        self.store.drop_stopped_group_queue(thread)
    }

    pub(super) fn take_stopped_group_inputs(&mut self) -> Result<StoppedGroupInputs, String> {
        self.store.take_stopped_group_inputs()
    }

    pub(super) fn stop_group(&mut self, stop: &GroupStop) -> Result<Vec<Broadcast>, String> {
        self.journal.forget_group_return(&stop.group);
        let tasks = self.store.stop_group(stop, unix_now())?;
        self.turns.check_input_rows(&stop.parent);
        Ok(tasks
            .into_iter()
            .map(|task| task_event(stop.parent.clone(), task))
            .collect())
    }

    pub(super) fn stop_tasks(
        &mut self,
        thread: Option<&str>,
        turn: Option<u64>,
        returns_from: Option<u64>,
        children: &[String],
        input_turns: &[TaskChild],
    ) -> Result<(), String> {
        let promoted = self
            .store
            .stop_tasks_and_inputs(thread, turn, returns_from, input_turns)?;
        self.journal.suppressed_promoted_returns(promoted);
        self.forget_branch_returns(thread, returns_from, children);
        Ok(())
    }

    fn forget_branch_returns(&mut self, thread: Option<&str>, turn: Option<u64>, children: &[String]) {
        self.journal.forget_returns(thread, turn);
        for child in children {
            self.journal.forget_returns(Some(child), None);
        }
    }

    pub(super) fn take_returns(&mut self) -> Vec<TaskReturn> {
        self.journal.take_returns()
    }

    pub(super) fn keep_return(&mut self, target: TaskReturn, retry: bool) {
        self.journal.keep_return(target, retry);
    }

    pub(super) fn changed_returns(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut events = Vec::new();
        self.journal
            .announce_returns(|parent, group| match self.store.group_tasks(parent, group) {
                Ok(tasks) => {
                    events.extend(tasks.into_iter().map(|task| task_event(parent.into(), task)));
                    true
                }
                Err(err) => {
                    store_failed(log, &err);
                    false
                }
            });
        events
    }

    pub(super) fn hold_group(&mut self, target: &TaskReturn, reason: &str) -> Result<(), String> {
        self.store.hold_goal_return(target, reason)?;
        self.journal.group_changed(&target.parent, &target.group);
        Ok(())
    }

    pub(super) fn close_heard_group(&mut self, target: &TaskReturn) -> Result<(), String> {
        self.store.close_heard_group(&target.group)
    }

    pub(super) fn result_turn_begun(
        &mut self,
        target: &TaskReturn,
        message: &str,
        now: i64,
        inputs: &[NoteInput],
    ) -> Result<(u64, Option<u64>), String> {
        self.turns
            .remember_parent(&target.parent, self.store.task_for_child(&target.parent)?.as_ref());
        let turn = self.store.begin_result_turn(target, message, now, inputs)?;
        self.journal.group_changed(&target.parent, &target.group);
        Ok(turn)
    }

    pub(super) fn heard_of(&mut self, parent: &str, turn: u64, work: &[&str]) -> Result<(), String> {
        self.store.heard_of(parent, turn, work)
    }

    pub(super) fn receive_result_page(
        &self,
        parent: &str,
        turn: u64,
        page: &TaskResultPage,
    ) -> Result<Option<TaskResult>, String> {
        self.store.replay_notes(parent, turn, || {
            let result = self
                .store
                .task_result(parent, page, &self.turns.unavailable_history())?;
            let input = result.as_ref().and_then(|result| result.note_input);
            Ok((result, input))
        })
    }

    pub(super) fn result_read(
        &mut self,
        parent: &str,
        task: &str,
        turn: u64,
        arrives: bool,
    ) -> Result<Vec<Broadcast>, String> {
        let read = self.store.result_read(parent, task, turn, arrives, unix_now())?;
        let Some(ResultRead { group, report, ended }) = read else {
            return Ok(Vec::new());
        };
        let ended = self.tasks_ended(ended);
        if let Some(report) = report {
            self.journal.keep_return(report, false);
        }
        self.journal.group_changed(parent, &group);
        Ok(ended)
    }

    pub(super) fn notice_taken(&mut self, notice: &NewNotice<'_>, log: &mut Log) -> Vec<Broadcast> {
        match self.store.record_notice(notice, unix_now()) {
            Ok(note) => vec![Broadcast {
                thread_id: notice.thread.to_owned(),
                message: WireEvent::Note {
                    thread: notice.thread.to_owned(),
                    turn: notice.turn,
                    note: note_wire(&note),
                }
                .into(),
            }],
            Err(err) => {
                self.lost_part(notice.thread, notice.turn, &err, log);
                Vec::new()
            }
        }
    }

    pub(super) fn finish_tasks(
        &mut self,
        buffered: impl Fn(&str) -> bool,
        due: &HashSet<String>,
        log: &mut Log,
    ) -> (Vec<Broadcast>, Vec<String>) {
        let mut events = Vec::new();
        let mut deferred = Vec::new();
        let endings = self.journal.take_task_endings();
        let mut ended = self.store.tasks_to_finish().unwrap_or_else(|err| {
            store_failed(log, &err);
            Vec::new()
        });
        ended.retain(|task| !endings.contains(task));
        let endings = endings.into_iter().map(|ending| (ending, true));
        for ((thread, turn), kept) in endings.chain(ended.into_iter().map(|task| (task, false))) {
            if self.turns.works(&thread)
                || self.turns.has_waiting_request(&thread)
                || self.turns.has_pending_steer(&thread)
                || self.journal.task_waits_for_writes(&thread)
                || buffered(&thread)
            {
                if kept {
                    self.journal.keep_task_ending(thread, turn, false);
                }
                continue;
            }
            if self.turns.drain_pending(&thread) || due.contains(&thread) {
                match self.store.task_for_child(&thread) {
                    Ok(Some((_, task)))
                        if task.pause.is_some() && task.active_and_attached() && !task.group_stopped =>
                    {
                        deferred.push(thread);
                        continue;
                    }
                    Ok(_) => {}
                    Err(err) => {
                        store_failed(log, &err);
                        self.journal.keep_task_ending(thread, turn, true);
                        continue;
                    }
                }
            }
            match self.store.finish_task(&thread, turn, unix_now()) {
                Ok(TaskEnding::Finished(finished)) => events.push(self.task_ended(*finished)),
                Ok(TaskEnding::Awaits) => self.turns.check_row_of(&thread),
                Ok(TaskEnding::NotAssigned) => {}
                Err(err) => {
                    store_failed(log, &err);
                    self.journal.keep_task_ending(thread, turn, true);
                }
            }
        }
        if !events.is_empty() {
            self.turns.look_at_waiting_tasks_again(Some(std::time::Instant::now()));
        }
        (events, deferred)
    }

    /// Begins a turn with a message and attachment metadata in one
    /// SQLite transaction, on a thread that begins with it when `new_thread`
    /// says what the thread is.
    pub(super) fn turn_begun(
        &mut self,
        thread_id: &str,
        new_thread: Option<NewThread<'_>>,
        message: &str,
        mode: Option<&str>,
        attachments: crate::store::TurnAttachments<'_>,
        now: i64,
    ) -> Result<u64, crate::store::BeginTurnError> {
        if new_thread.is_none() {
            self.turns
                .remember_parent(thread_id, self.store.task_for_child(thread_id)?.as_ref());
        }
        self.store
            .begin_turn_with_attachments(thread_id, new_thread, message, mode, attachments, now)
    }

    pub(super) fn resolve_draft(&self, key: &str) -> Result<crate::store::DraftReceipt, String> {
        self.store.resolve_draft(key)
    }

    pub(super) fn idle_compaction(&mut self, thread: &str, session: &str, now: i64) -> Result<Option<u64>, String> {
        self.store
            .begin_idle_compaction(thread, session, super::compaction::COMPACT, now)
    }

    pub(super) fn rearm_idle_compaction(&mut self, thread: &str, session: &str, log: &mut Log) {
        if let Err(err) = self.store.rearm_idle_compaction(thread, session) {
            store_failed(log, &err);
        }
    }

    pub(super) fn wait_turn_begun(
        &mut self,
        wait: &WaitRecord,
        message: &str,
        now: i64,
        reminder: Option<&ReminderTarget>,
        folder: Option<crate::project::FolderFingerprint>,
    ) -> Result<u64, String> {
        self.turns
            .remember_parent(&wait.thread_id, self.store.task_for_child(&wait.thread_id)?.as_ref());
        match reminder {
            Some(reminder) => self.store.begin_reminder_turn(wait, message, now, reminder, folder),
            None => self.store.begin_wait_turn(wait, message, now),
        }
    }

    pub(super) fn private_input_turn_begun(
        &mut self,
        thread: &str,
        source: u64,
        message: &str,
        now: i64,
    ) -> Result<u64, String> {
        self.turns
            .remember_parent(thread, self.store.task_for_child(thread)?.as_ref());
        self.store.begin_private_input_turn(thread, source, message, now)
    }

    pub(super) fn harness_turn_opened(
        &mut self,
        thread_id: &str,
        start: HarnessStart,
        message: &str,
        source: Option<u64>,
        mode: Option<&str>,
        log: &mut Log,
    ) -> Result<u64, ()> {
        let now = unix_now();
        let reopened = match self.store.latest_turn(thread_id) {
            Ok(Some((turn, TurnState::Done, Some(TurnOrigin::Harness)))) if start == HarnessStart::Continue => {
                match self.store.reopen_harness_turn(thread_id, turn, now) {
                    Ok(true) => Some(turn),
                    Ok(false) => None,
                    Err(err) => {
                        store_failed(log, &err);
                        None
                    }
                }
            }
            _ => None,
        };
        if self.turns.attached_task_parent(thread_id).is_some() {
            self.turns.check_input_rows(thread_id);
        }
        let waiting = self.turns.working_turn(thread_id).map(|turn| turn.turn);
        match reopened {
            Some(turn) => Ok(turn),
            None => self
                .store
                .begin_harness_turn_from(
                    thread_id,
                    message,
                    crate::store::HarnessTurnContext {
                        source,
                        waiting,
                        mode,
                        stopping: start == HarnessStart::Stopping,
                    },
                    now,
                )
                .map_err(|err| {
                    store_failed(log, &err);
                }),
        }
    }

    pub(super) fn turn_failure(&mut self, thread_id: &str, turn: u64, failure: &TurnFailure, log: &mut Log) {
        if let Err(err) = self.store.set_turn_failure(thread_id, turn, failure) {
            self.lost_part(thread_id, turn, &err, log);
        }
    }

    pub(super) fn error_is_ours(&mut self, thread_id: &str, turn: u64, log: &mut Log) {
        if let Err(err) = self.store.mark_error_ours(thread_id, turn) {
            self.lost_part(thread_id, turn, &err, log);
        }
    }

    /// Writes what the shares a turn's prompt carried were, without what
    /// they held.
    pub(super) fn turn_shares(&mut self, thread_id: &str, turn: u64, shares: &str, log: &mut Log) {
        if let Err(err) = self.store.set_turn_shares(thread_id, turn, shares) {
            self.could_not_save(thread_id, &err, log);
        }
    }

    /// Writes the history a harness had of a thread's session into the
    /// thread's record.
    pub(super) fn history_imported(
        &mut self,
        thread_id: &str,
        history: &SessionHistory,
        fallback_title: Option<&str>,
    ) -> Result<bool, String> {
        self.store
            .import_thread_history(thread_id, history, fallback_title, unix_now())
    }

    /// Keeps a message to wait behind a turn, or one on its way into a
    /// turn until the harness says whether it took it.
    pub(super) fn queued(&mut self, message: NewQueuedTurn<'_>) -> Result<QueuedRecord, String> {
        self.store.insert_queued(message)
    }

    pub(super) fn retry_withdrawals(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let pending = self.journal.take_withdrawals();
        self.withdraw_queued(pending, log)
    }

    fn withdraw_queued(&mut self, pending: HashMap<String, HashSet<String>>, log: &mut Log) -> Vec<Broadcast> {
        let mut events = Vec::new();
        for (thread, ids) in pending {
            let waiting = match self.store.queued_of(&thread, false) {
                Ok(waiting) => waiting,
                Err(error) => {
                    store_failed(log, &error);
                    self.journal.retry_withdrawal(thread, ids);
                    continue;
                }
            };
            let mut failed = HashSet::new();
            for (behind, mut queued) in waiting {
                if !queued.requires_caller || !ids.contains(&queued.id) {
                    continue;
                }
                match self.settle_steer(&thread, &queued, &QueuedState::Dropped) {
                    Ok(true) => {
                        queued.state = QueuedState::Dropped;
                        events.push(Broadcast {
                            thread_id: thread.clone(),
                            message: queued_event(&thread, behind, &queued),
                        });
                    }
                    Ok(false) => {}
                    Err(error) => {
                        store_failed(log, &error);
                        failed.insert(queued.id);
                    }
                }
            }
            if !failed.is_empty() {
                self.journal.retry_withdrawal(thread, failed);
            }
        }
        events
    }

    pub(super) fn settle_steer(
        &mut self,
        thread_id: &str,
        queued: &QueuedRecord,
        to: &QueuedState,
    ) -> Result<bool, String> {
        self.store.set_queued_state(thread_id, &queued.id, &queued.state, to)
    }

    /// Forgets a message that waited, once it went as a turn of its own or
    /// into one. The log says when the store does not.
    pub(super) fn queued_forgotten(&mut self, queued_id: &str, log: &mut Log) {
        if let Err(err) = self.store.forget_queued(queued_id) {
            store_failed(log, &err);
        }
    }

    /// Drops what waits behind a thread's turn, or all the thread has
    /// waiting, and gives each message dropped with the turn it waited
    /// behind.
    pub(super) fn queued_dropped(
        &mut self,
        thread_id: &str,
        turn: Option<u64>,
    ) -> Result<Vec<(u64, QueuedRecord)>, String> {
        self.store.drop_queued(thread_id, turn)
    }

    /// Takes back a message that waits, and says whether it still waited.
    pub(super) fn queued_taken_back(&mut self, thread_id: &str, queued_id: &str) -> Result<bool, String> {
        self.store.remove_queued(thread_id, queued_id)
    }

    /// Keeps a message the harness took into a turn with that turn and removes
    /// its steering reservation in one SQLite transaction.
    pub(super) fn steer_taken(
        &mut self,
        queued_id: &str,
        steer: crate::store::NewSteer<'_>,
        acceptance: crate::store::SteerAcceptance,
    ) -> Result<u64, String> {
        let thread = steer.thread_id;
        let seq = self.store.accept_queued_steer(queued_id, steer, acceptance)?;
        if acceptance == crate::store::SteerAcceptance::AfterTurn && self.turns.attached_task_parent(thread).is_some() {
            self.turns.check_input_rows(thread);
        }
        Ok(seq)
    }

    /// Keeps a wait that outlasts its turn.
    pub(super) fn wait_kept(&mut self, wait: &WaitRecord, turn: u64, retry: bool) -> Result<(), String> {
        self.store
            .insert_planned_wait(wait, Some(turn), &self.turns.unavailable_history(), retry)
    }

    pub(super) fn receive_waits(&self, thread: &str, turn: u64) -> Result<Vec<WaitRecord>, String> {
        self.store.replay_notes(thread, turn, || {
            let mut inputs = Vec::new();
            let waits = self
                .store
                .listed_waits(Some(thread), &self.turns.unavailable_history(), |wait, input| {
                    if wait_has_note(wait) {
                        inputs.push(input);
                    }
                })?;
            Ok((waits, inputs))
        })
    }

    pub(super) fn recheck_wait_plans(
        &mut self,
        check: crate::store::WaitPlanCheck<'_>,
    ) -> Result<Vec<WaitRecord>, String> {
        let changes = self
            .store
            .recheck_wait_plans(check, &self.turns.unavailable_history(), unix_now())?;
        for (thread, turn) in changes.turns {
            self.turns.goal_work_changed(&thread, turn);
        }
        Ok(changes.held)
    }

    /// Ends a wait, and says whether the record still had it.
    pub(super) fn wait_ended(&mut self, wait_id: &str) -> Result<bool, String> {
        self.store.delete_wait(wait_id)
    }

    /// Holds a wait for `reason`, and gives it as it is held when the
    /// record has it.
    pub(super) fn wait_held(&mut self, wait_id: &str, reason: &str, now: i64) -> Result<Option<WaitRecord>, String> {
        self.store.hold_wait(wait_id, reason, now)
    }

    /// Keeps when a wait on the clock next comes.
    pub(super) fn wait_comes_next(&mut self, wait: &WaitRecord) -> Result<(), String> {
        self.store.set_wait_schedule(wait)
    }

    pub(super) fn queued_waits_again(&mut self, thread_id: &str, retry: bool, log: &mut Log) {
        if retry {
            self.turns.clear_drain_stuck(thread_id);
        } else if self.turns.mark_drain_stuck(thread_id.to_string()) {
            let _ = log.write(Event::Error, "a queued message could not begin its turn yet");
        }
    }

    /// A message that waited went as a turn of its own: the thread's next
    /// waits for that turn's end, and the record keeps the message with
    /// its turn alone.
    pub(super) fn queued_went(&mut self, thread_id: &str, queued_id: &str, log: &mut Log) {
        self.turns.drain_done(thread_id);
        self.turns.clear_drain_stuck(thread_id);
        self.queued_forgotten(queued_id, log);
    }

    /// Marks a thread read or unread, and says whether that changed it.
    pub(super) fn unread(&mut self, thread_id: &str, unread: bool) -> Result<bool, String> {
        self.store.set_thread_unread(thread_id, unread)
    }

    pub(super) fn finish_thread(&mut self, thread: &str, turns: u64, finished: bool) -> Result<bool, String> {
        self.store.finish_thread(thread, turns, finished)
    }

    pub(super) fn archive_project(&mut self, scope: &ArchiveScope) -> Result<ProjectStop, ProjectError> {
        let mut stop = self.store.archive_project(scope, unix_now())?;
        self.journal
            .suppressed_promoted_returns(std::mem::take(&mut stop.promoted));
        for thread in &scope.threads {
            self.journal.forget_returns(Some(&thread.id), None);
            self.turns.retire_secret_files(&thread.id, "archived");
        }
        Ok(stop)
    }

    pub(super) fn restore_project(&self, project: &str, archive: &str) -> Result<Vec<String>, ProjectError> {
        self.store.restore_project(project, archive)
    }

    /// Archives a thread, or brings it back.
    pub(super) fn archive(&mut self, thread_id: &str, archived: bool, children: &[String]) -> Result<(), String> {
        let promoted = self.store.archive_thread(thread_id, archived)?;
        if archived {
            self.journal.suppressed_promoted_returns(promoted);
            self.turns.retire_secret_files(thread_id, "archived");
            self.forget_branch_returns(Some(thread_id), None, children);
        }
        Ok(())
    }

    /// Notes that a harness deleted one of a thread's sessions on `instance_id`.
    pub(super) fn session_deleted_for_instance(
        &mut self,
        thread_id: &str,
        instance_id: &str,
        session_id: &str,
        continuation_key: Option<&str>,
    ) -> Result<(), String> {
        self.store
            .mark_session_deleted_for_instance(thread_id, instance_id, session_id, continuation_key, unix_now())
    }

    /// Deletes a thread's record, and forgets what the turns kept of the
    /// thread between its turns.
    pub(super) fn thread_deleted(&mut self, thread_id: &str) -> Result<Vec<Broadcast>, String> {
        let assignments = self.store.delete_thread(thread_id, unix_now())?;
        self.turns.forget_search_match(thread_id);
        self.turns.secrets_mut().clear(Some(thread_id));
        self.journal.forget_returns(Some(thread_id), None);
        self.turns.remember_parent(thread_id, None);
        self.turns.remember_side(thread_id, None);
        self.turns.forget_subagent_thread(thread_id);
        self.turns.forget_selected_prompt(thread_id);
        self.turns.forget_deliveries(thread_id);
        self.turns.forget_notices(thread_id);
        self.turns.lift_held_stop(thread_id);
        self.turns.drain_done(thread_id);
        self.turns.drop_text_redactors_of(thread_id);
        self.turns.drop_words_of(thread_id);
        self.turns.take_session_reset(thread_id);
        Ok(assignments
            .into_iter()
            .map(|(thread, task)| task_event(thread, task))
            .collect())
    }

    /// Takes a piece of a turn's answer as the harness sends it. What of it
    /// may be kept is written and told to who watches the thread, after any
    /// break the store put before it, though the store did not take it.
    /// None while all of it may yet be part of a picture.
    pub(super) fn answer_text(&mut self, thread_id: &str, turn: u64, text: &str, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.break_thought(thread_id, turn, log);
        let safe_text = self.turns.redact_text(thread_id, String::new(), text);
        if safe_text.is_empty() {
            return broadcasts;
        }
        let lead = match self.store.append_answer(thread_id, turn, &safe_text, unix_now()) {
            Ok(lead) => {
                self.turns.keep_words_to_read(thread_id, turn, None);
                lead
            }
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                ""
            }
        };
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: text_event(thread_id, turn, format!("{lead}{safe_text}")),
        });
        broadcasts
    }

    pub(super) fn break_thought(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for (key, tail) in self.turns.flush_thoughts(thread_id, Some(turn)) {
            match self
                .store
                .append_thought(thread_id, turn, Some(&key), &tail, unix_now())
            {
                Ok((id, at, seq, _)) => broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: thought_event(thread_id, turn, &id, tail, at, seq),
                }),
                Err(err) => self.could_not_save(thread_id, &err, log),
            }
        }
        broadcasts
    }

    pub(super) fn thought_text(
        &mut self,
        thread_id: &str,
        turn: u64,
        harness_thought_id: Option<&str>,
        text: &str,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let key = self.turns.thought_key(thread_id, turn, harness_thought_id);
        let safe_text = self.turns.redact_thought(thread_id, &key, text);
        if safe_text.is_empty() {
            return Vec::new();
        }
        let mut broadcasts = Vec::new();
        match self
            .store
            .append_thought(thread_id, turn, Some(&key), &safe_text, unix_now())
        {
            Ok((id, at, seq, is_new)) => {
                let notify_child = is_new
                    || safe_text.contains('\n')
                    || self
                        .turns
                        .child_thought_needs_activity_refresh(thread_id, safe_text.len());
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: thought_event(thread_id, turn, &id, safe_text, at, seq),
                });
                if notify_child {
                    broadcasts.extend(self.child_task_activity(thread_id, log));
                }
            }
            Err(err) => self.could_not_save(thread_id, &err, log),
        }
        broadcasts
    }

    pub(super) fn discard_live_act_output_for_call(&mut self, thread_id: &str, turn: u64, harness_call_id: &str) {
        if let Ok(Some((act_id, _, _))) = self.store.act_id_for_call(thread_id, turn, harness_call_id, false) {
            let _ = self.turns.take_act_output_redactor(thread_id, &act_id);
            let _ = self.turns.take_act_output_fence_stripper(thread_id, &act_id);
            let _ = self.turns.take_pending_act_output(thread_id, &act_id);
            let _ = self.turns.take_live_act_output(thread_id, &act_id);
        }
    }

    pub(super) fn take_live_act_output_for_call(
        &mut self,
        thread_id: &str,
        turn: u64,
        harness_call_id: &str,
    ) -> Option<String> {
        let (act_id, kind, title) = self
            .store
            .act_id_for_call(thread_id, turn, harness_call_id, false)
            .ok()??;
        let blocked = self
            .turns
            .shares()
            .act_output_blocked(thread_id, turn, harness_call_id, &kind, &title);
        let pending = self.turns.take_pending_act_output(thread_id, &act_id);
        let redactor_tail = self
            .turns
            .take_act_output_redactor(thread_id, &act_id)
            .map(|mut r| r.flush(self.turns.secrets(), thread_id))
            .filter(|s| !s.is_empty());
        let mut fence_stripper = self
            .turns
            .take_act_output_fence_stripper(thread_id, &act_id)
            .unwrap_or_default();
        let mut suffix = String::new();
        if let Some(p) = pending {
            suffix.push_str(&p);
        }
        if let Some(t) = redactor_tail {
            suffix.push_str(&fence_stripper.push(&t));
        }
        suffix.push_str(&fence_stripper.flush());
        if !suffix.is_empty() && !blocked {
            self.turns.append_live_act_output(thread_id, &act_id, &suffix);
        }
        let live_tail = self.turns.take_live_act_output(thread_id, &act_id);
        (!blocked).then_some(live_tail).flatten()
    }

    pub(super) fn act_output(
        &mut self,
        thread_id: &str,
        turn: u64,
        harness_call_id: &str,
        text: &str,
        log: &mut Log,
    ) -> Option<Broadcast> {
        let (act_id, kind, title) = match self.store.act_id_for_call(thread_id, turn, harness_call_id, true) {
            Ok(Some(found)) => found,
            Ok(None) => return None,
            Err(err) => {
                store_failed(log, &err);
                return None;
            }
        };
        if self
            .turns
            .shares()
            .act_output_blocked(thread_id, turn, harness_call_id, &kind, &title)
        {
            let _ = self.turns.take_act_output_redactor(thread_id, &act_id);
            let _ = self.turns.take_act_output_fence_stripper(thread_id, &act_id);
            let _ = self.turns.take_pending_act_output(thread_id, &act_id);
            let _ = self.turns.take_live_act_output(thread_id, &act_id);
            return None;
        }
        let safe_text = self.turns.redact_output(thread_id, &act_id, text);
        if safe_text.is_empty() {
            return None;
        }
        let safe_text = self
            .turns
            .act_output_fence_stripper(thread_id, &act_id)
            .push(&safe_text);
        if safe_text.is_empty() {
            return None;
        }
        let holdback = self.turns.shares().act_output_share_holdback(thread_id);
        let emit = if holdback > 0 {
            let pending = self
                .turns
                .push_pending_act_output(thread_id, &act_id, &safe_text)
                .clone();
            let prior_tail = self.turns.live_act_output(thread_id, &act_id);
            if let Some(kind) = self
                .turns
                .shares()
                .act_output_share_match(thread_id, &pending, prior_tail)
            {
                self.turns
                    .shares_mut()
                    .taint_act_output_share(thread_id, turn, harness_call_id, kind);
                let _ = self.turns.take_act_output_redactor(thread_id, &act_id);
                let _ = self.turns.take_act_output_fence_stripper(thread_id, &act_id);
                let _ = self.turns.take_pending_act_output(thread_id, &act_id);
                let _ = self.turns.take_live_act_output(thread_id, &act_id);
                return None;
            }
            if pending.len() <= holdback {
                return None;
            }
            let cut = pending.floor_char_boundary(pending.len() - holdback);
            if cut == 0 {
                return None;
            }
            let release = pending[..cut].to_string();
            let rest = pending[cut..].to_string();
            let _ = self.turns.take_pending_act_output(thread_id, &act_id);
            if !rest.is_empty() {
                self.turns.push_pending_act_output(thread_id, &act_id, &rest);
            }
            release
        } else {
            safe_text
        };
        if emit.is_empty() {
            return None;
        }
        self.turns.append_live_act_output(thread_id, &act_id, &emit);
        Some(Broadcast {
            thread_id: thread_id.to_string(),
            message: act_output_event(thread_id, turn, &act_id, emit),
        })
    }

    pub(super) fn compaction(
        &mut self,
        thread_id: &str,
        turn: u64,
        harness_compaction_id: Option<&str>,
        state: &CompactionState,
        log: &mut Log,
    ) -> Option<Broadcast> {
        match self
            .store
            .upsert_compaction(thread_id, turn, harness_compaction_id, state, unix_now())
        {
            Ok((record, true)) => Some(Broadcast {
                thread_id: thread_id.to_string(),
                message: compaction_event(thread_id, turn, &record),
            }),
            Ok((_, false)) => None,
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                None
            }
        }
    }

    pub(super) fn settle_compactions(
        &mut self,
        thread_id: &str,
        turn: u64,
        state: &CompactionState,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        match self
            .store
            .settle_in_progress_compactions(thread_id, turn, state, unix_now())
        {
            Ok(records) => records
                .into_iter()
                .map(|record| Broadcast {
                    thread_id: thread_id.to_string(),
                    message: compaction_event(thread_id, turn, &record),
                })
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }

    pub(super) fn settle_thread_compactions(
        &mut self,
        thread_id: &str,
        state: &CompactionState,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        match self
            .store
            .settle_in_progress_compactions_for_thread(thread_id, state, unix_now())
        {
            Ok(records) => records
                .into_iter()
                .map(|(turn, record)| Broadcast {
                    thread_id: thread_id.to_string(),
                    message: compaction_event(thread_id, turn, &record),
                })
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }

    pub(super) fn child_task_activity(&mut self, child_thread: &str, log: &mut Log) -> Option<Broadcast> {
        let (parent, task) = match self.store.active_task_for_child(child_thread) {
            Ok(Some(found)) => found,
            Ok(None) => return None,
            Err(err) => {
                store_failed(log, &err);
                return None;
            }
        };
        if !self.turns.note_child_task_activity(child_thread, &task) {
            if !self.turns.told_row(&task) {
                self.turns.check_row_of(child_thread);
            }
            return None;
        }
        self.store
            .with_changes(Some((parent, task)))
            .unwrap_or_else(|err| {
                store_failed(log, &err);
                None
            })
            .map(|(parent, task)| task_event(parent, task))
    }

    /// Takes a piece of what a subagent says in `role` as the harness sends
    /// it. What of it may be kept is written, and told to who watches the
    /// thread when the store took it, after any break the store put before
    /// it. None while all of it may yet be part of a picture. Text that
    /// `begins` a message joins none before it.
    pub(super) fn subagent_text(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: &str,
        (role, text, begins): (&str, &str, bool),
        log: &mut Log,
    ) -> Option<Broadcast> {
        let safe_text = self.turns.redact_text(thread_id, format!("{subagent_id}:{role}"), text);
        if safe_text.is_empty() && !begins {
            return None;
        }
        match self
            .store
            .append_subagent_message(thread_id, subagent_id, role, &safe_text, begins, unix_now())
        {
            Ok(Some((lead, seq))) => {
                self.turns.keep_words_to_read(thread_id, turn, Some(subagent_id));
                Some(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: subagent_text_event(thread_id, turn, subagent_id, role, format!("{lead}{safe_text}"), seq),
                })
            }
            Ok(None) => None,
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                None
            }
        }
    }

    pub(super) fn set_session_schedule(&self, thread: &str, session: &str, active: bool) -> Result<(), String> {
        self.store.set_session_schedule(thread, session, active, unix_now())
    }

    pub(super) fn retire_scheduled_session(&mut self, thread: &str, session: &str) -> Result<(), String> {
        self.store.retire_scheduled_sessions(Some((thread, session)))?;
        self.turns.retire_secret_files(thread, "session_changed");
        Ok(())
    }

    /// Keeps the harness session a thread works in across its continuation-key peer group.
    pub(super) fn harness_session_for_peers(
        &mut self,
        thread_id: &str,
        session_id: &str,
        peer_instances: &[&str],
        continuation_key: Option<&str>,
        native_fork: bool,
        needs_handoff: bool,
    ) -> Result<(), String> {
        self.store.register_session(
            thread_id,
            session_id,
            peer_instances,
            continuation_key,
            native_fork,
            needs_handoff,
        )
    }

    /// Enters or retargets an uncommitted cross-harness move.
    pub(super) fn set_pending_move_target(
        &mut self,
        thread_id: &str,
        update: &PendingMoveUpdate<'_>,
    ) -> Result<(), String> {
        self.store.set_pending_move_target(thread_id, update, unix_now())?;
        self.turns.change_secret_target(thread_id, "session_changed");
        Ok(())
    }

    /// Cancels a pending cross-harness move and returns the resulting mode.
    pub(super) fn cancel_pending_move(
        &mut self,
        thread_id: &str,
        harness_name: &str,
        model: Option<&str>,
        mode_override: Option<&str>,
        effort: Option<&str>,
    ) -> Result<String, String> {
        self.store
            .cancel_pending_move(thread_id, harness_name, model, mode_override, effort, unix_now())
    }

    /// Updates a thread's target without entering a pending move.
    pub(super) fn set_thread_target_same_session(
        &mut self,
        thread_id: &str,
        target: &SameSessionTarget<'_>,
    ) -> Result<(), String> {
        self.store
            .set_thread_target_same_session(thread_id, target, unix_now())?;
        self.turns.change_secret_target(thread_id, "session_changed");
        Ok(())
    }

    /// Atomically commits a cross-harness move on turn start.
    pub(super) fn commit_thread_move(
        &mut self,
        thread_id: &str,
        commit: &CommitThreadMove<'_>,
        goal_handoff: Option<crate::store::GoalDelivery>,
    ) -> Result<ThreadMoveRecord, String> {
        let configured = self
            .turns
            .working_turn(thread_id)
            .and_then(|active| active.move_commit.as_ref())
            .and_then(|pending| pending.confirmed_access.as_ref())
            .filter(|(session, _)| session == commit.new_session_id)
            .map(|(_, configured)| configured.as_str());
        let moved = self
            .store
            .commit_move_with_access(thread_id, commit, configured, goal_handoff, unix_now())?;
        self.turns.change_secret_target(thread_id, "session_changed");
        self.journal
            .move_returns(thread_id, commit.move_record.from_instance, commit.new_instance);
        Ok(moved)
    }

    /// Inserts or updates a `thread_moves` row anchored to `(thread_id, turn_number)`.
    pub(super) fn upsert_thread_move(
        &mut self,
        thread_id: &str,
        record: &NewThreadMove<'_>,
    ) -> Result<ThreadMoveRecord, String> {
        self.store.upsert_thread_move(thread_id, record, unix_now())
    }

    /// Marks an existing `thread_moves` row as failed with `error`.
    pub(super) fn mark_thread_move_failed(
        &mut self,
        thread_id: &str,
        turn_number: u64,
        error: &str,
    ) -> Result<Option<ThreadMoveRecord>, String> {
        self.store.mark_thread_move_failed(thread_id, turn_number, error)
    }

    pub(super) fn record_usage(
        &self,
        thread: &str,
        session: &str,
        usage: crowbar_protocol::lever::ActivityUsage,
    ) -> Result<(), String> {
        self.store.record_usage(thread, session, usage)
    }

    pub(super) fn bind_turn_reference(&self, thread_id: &str, turn: u64, reference: &str) -> Result<(), String> {
        self.store.bind_turn_reference(thread_id, turn, reference)
    }

    pub(super) fn effective_access(
        &mut self,
        thread_id: &str,
        session: Option<&str>,
        mode: &str,
        configured: &str,
        source: Option<crowbar_protocol::lever::AccessSource>,
    ) -> Result<Option<ThreadChange>, String> {
        if self.journal.withdrawing_access(thread_id) {
            return Ok(None);
        }
        let Some(active) = self.turns.working_turn_mut(thread_id) else {
            let Some(meta) = self.store.thread_meta(thread_id)? else {
                return Ok(None);
            };
            if meta.has_pending_move() || meta.harness_session_id.as_deref() != session {
                return Ok(None);
            }
            let Some((_, cwd)) = self.store.access_config(thread_id)? else {
                return Ok(None);
            };
            self.store
                .set_effective_access(thread_id, None, (mode, None), configured, &cwd, session)?;
            return Ok((meta.mode != mode).then(|| ThreadChange {
                mode: Some(mode.to_owned()),
                ..ThreadChange::default()
            }));
        };
        if let Some(pending) = active.move_commit.as_mut().filter(|pending| !pending.committed) {
            pending.confirmed_access = session
                .filter(|sid| !sid.is_empty() && mode == active.mode && mode != crowbar_protocol::lever::CHOOSE_ACCESS)
                .map(|sid| (sid.to_owned(), configured.to_owned()));
            return Ok(None);
        }
        let prompt = active.waiting_prompt().unwrap_or(active);
        if prompt.reminder.is_some() {
            if mode == crowbar_protocol::lever::CHOOSE_ACCESS {
                let turn = prompt.turn;
                let running = active.turn;
                mode.clone_into(&mut active.mode);
                active.access = None;
                if let TurnDispatch::HarnessStarted {
                    waiting: Some(waiting), ..
                } = &mut active.dispatch
                {
                    mode.clone_into(&mut waiting.mode);
                    waiting.access = None;
                }
                self.journal
                    .withdraw_reminder_access(self.store, thread_id, turn, running)?;
                return Ok(Some(ThreadChange {
                    mode: Some(mode.to_owned()),
                    ..ThreadChange::default()
                }));
            }
            if !super::thread_access::within(mode, &prompt.mode) {
                return Ok(None);
            }
        }
        let previous = self.store.inherited_access(thread_id)?;
        let first = active
            .launch
            .as_ref()
            .and_then(|start| start.session.as_ref())
            .is_some_and(|start| start.configured_access)
            || active.access.as_deref().is_some_and(|id| {
                id == crowbar_protocol::lever::CONFIGURED_ACCESS
                    || crowbar_protocol::lever::AccessMode::parse(id).is_some()
            });
        let inherited = if mode == configured {
            (first || previous.is_some() || active.mode != mode).then_some(crate::store::InheritedAccess(source))
        } else {
            previous.map(|_| crate::store::InheritedAccess(None))
        };
        self.store.set_effective_access(
            thread_id,
            Some(active.turn),
            (mode, inherited),
            configured,
            &active.cwd,
            session,
        )?;
        let changed = active.mode != mode || previous != inherited || first;
        active.mode = mode.to_string();
        active.access = Some(format!("{configured}/{mode}"));
        Ok(changed.then(|| ThreadChange {
            mode: Some(mode.to_owned()),
            access_source: inherited.and_then(|access| access.0),
            ..ThreadChange::default()
        }))
    }

    /// Keeps the mode a harness says a thread's session is at: in the turn
    /// that works on it, and in the record.
    pub(super) fn session_mode(&mut self, thread_id: &str, mode: &str, log: &mut Log) {
        if let Some(active) = self.turns.working_turn_mut(thread_id) {
            active.mode = mode.to_string();
        }
        if let Err(err) = self.store.set_thread_mode(thread_id, mode, unix_now()) {
            self.could_not_save(thread_id, &err, log);
        }
    }

    pub(super) fn mode_before_move(&mut self, thread_id: &str, mode: &str, log: &mut Log) {
        if let Err(err) = self.store.set_mode_before_move(thread_id, mode, unix_now()) {
            self.could_not_save(thread_id, &err, log);
        }
    }

    /// Writes a thread's title as `by` gave it, and says whether it was
    /// written: a title the person or a Model wrote stands over a
    /// harness's, and a thread that is gone takes none.
    pub(super) fn title(&mut self, thread_id: &str, title: &str, by: TitleBy) -> Result<bool, String> {
        self.store.set_thread_title(thread_id, title, by, unix_now())
    }

    pub(super) fn model_title(
        &mut self,
        thread_id: &str,
        title: &str,
        through_turn: Option<u64>,
    ) -> Result<bool, String> {
        self.store.set_model_title(thread_id, title, through_turn, unix_now())
    }

    /// Writes what is left of a turn's answer once the turn is over, and of
    /// what each of its subagents that no longer works said, and tells who
    /// watches the thread.
    pub(super) fn flush_turn_text(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        if let Some(mut redactor) = self.turns.take_text_redactor(&(thread_id.to_string(), String::new())) {
            let tail = redactor.flush(self.turns.secrets(), thread_id);
            if !tail.is_empty() {
                match self.store.append_answer(thread_id, turn, &tail, unix_now()) {
                    Err(err) => self.lost_part(thread_id, turn, &err, log),
                    Ok(lead) => {
                        self.turns.keep_words_to_read(thread_id, turn, None);
                        broadcasts.push(Broadcast {
                            thread_id: thread_id.to_string(),
                            message: text_event(thread_id, turn, format!("{lead}{tail}")),
                        });
                    }
                }
            }
        }
        for (key, tail) in self.turns.flush_thoughts(thread_id, None) {
            match self
                .store
                .append_thought(thread_id, turn, Some(&key), &tail, unix_now())
            {
                Err(err) => self.lost_part(thread_id, turn, &err, log),
                Ok((id, at, seq, _)) => broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: thought_event(thread_id, turn, &id, tail, at, seq),
                }),
            }
        }
        // Flush redactors for non-working subagents so finished entries do not linger in memory.
        let orphan_subs: Vec<String> = self
            .turns
            .text_redactor_streams()
            .filter_map(|(tid, stream)| {
                if tid != thread_id || stream.is_empty() {
                    return None;
                }
                let (sub_id, _) = stream.split_once(':')?;
                (!self.turns.is_working_subagent(sub_id)).then(|| sub_id.to_string())
            })
            .collect();
        for sub_id in orphan_subs {
            broadcasts.extend(self.flush_subagent_text(thread_id, turn, &sub_id, None, log));
        }
        broadcasts
    }

    /// Records how a turn ended. An end the store does not take is kept and
    /// tried again on each wake.
    pub(super) fn turn_ended(
        &mut self,
        thread_id: &str,
        turn: u64,
        state: TurnState,
        error: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        self.journal.save_incomplete(self.store);
        if self.journal.steer_stop_pending(self.store, thread_id, turn) {
            self.journal.push_turn_ending(thread_id, turn, state, error);
        } else if let Err(err) = self.store.finish_turn(thread_id, turn, &state, error, unix_now()) {
            store_failed(log, &err);
            if state == TurnState::Stopped {
                self.save_turn_stop(thread_id, turn, log);
            }
            self.journal.push_turn_ending(thread_id, turn, state, error);
        } else {
            self.journal.turn_stop_saved(thread_id, turn);
        }
        match self.store.is_assigned_turn(thread_id, turn) {
            Ok(false) if self.turns.attached_task_parent(thread_id).is_some() => self.turns.check_input_rows(thread_id),
            Ok(false) => {}
            Ok(true) => self.journal.keep_task_ending(thread_id.into(), turn, false),
            Err(err) => {
                store_failed(log, &err);
                self.journal.keep_task_ending(thread_id.into(), turn, true);
            }
        }
        self.turns.secrets_mut().end_turn(thread_id, turn);
        self.turns.forget_stopped_secrets();
        let released = self
            .turns
            .release_caller_queue(thread_id, |permit| permit.caller.turn == turn && !permit.to_parent());
        self.withdraw_queued(released, log)
    }

    pub(super) fn withdraw_sent(&mut self, owner: &str, turn: Option<u64>, log: &mut Log) -> Vec<Broadcast> {
        let released = self
            .turns
            .release_caller_queue(owner, |permit| turn.is_none_or(|turn| permit.caller.turn == turn));
        self.withdraw_queued(released, log)
    }

    /// Writes what is left of what a subagent said, but for `exclude_role`,
    /// and tells who watches the thread.
    pub(super) fn flush_subagent_text(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: &str,
        exclude_role: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let prefix = format!("{subagent_id}:");
        let mut keys: Vec<(String, String)> = self
            .turns
            .text_redactor_streams()
            .filter(|(tid, stream)| {
                tid == thread_id
                    && stream
                        .strip_prefix(&prefix)
                        .is_some_and(|role| exclude_role != Some(role))
            })
            .cloned()
            .collect();
        keys.sort();
        let mut broadcasts = Vec::new();
        for key in keys {
            if let Some(mut redactor) = self.turns.take_text_redactor(&key) {
                let tail = redactor.flush(self.turns.secrets(), thread_id);
                let role = key.1.strip_prefix(&prefix).unwrap_or("answer");
                if !tail.is_empty() {
                    match self
                        .store
                        .append_subagent_message(thread_id, subagent_id, role, &tail, false, unix_now())
                    {
                        Ok(Some((lead, seq))) => {
                            self.turns.keep_words_to_read(thread_id, turn, Some(subagent_id));
                            broadcasts.push(Broadcast {
                                thread_id: thread_id.to_string(),
                                message: subagent_text_event(
                                    thread_id,
                                    turn,
                                    subagent_id,
                                    role,
                                    format!("{lead}{tail}"),
                                    seq,
                                ),
                            });
                        }
                        Ok(None) => {}
                        Err(err) => self.lost_part(thread_id, turn, &err, log),
                    }
                }
            }
        }
        broadcasts
    }

    /// Writes what is left of what a subagent said and records how it
    /// ended. An end the store does not take is kept and tried again on
    /// each wake.
    pub(super) fn subagent_ended(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: &str,
        state: SubagentState,
        error: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let broadcasts = self.flush_subagent_text(thread_id, turn, subagent_id, None, log);
        if let Err(err) = self
            .store
            .finish_subagent(thread_id, subagent_id, &state, error, unix_now())
        {
            store_failed(log, &err);
            self.journal
                .push_subagent_ending(thread_id, subagent_id, state, error.map(str::to_string));
        } else {
            self.journal.clear_subagent_stop(subagent_id);
        }
        self.check_assignment_operation(thread_id, turn);
        broadcasts
    }

    pub(super) fn reminder_waiting(&mut self, thread: &str, turn: u64, reason: &str, log: &mut Log) -> Vec<Broadcast> {
        let text = format!("The reminder is waiting. {reason}");
        let text = self.turns.secrets().redact(thread, &text);
        match self.store.has_note_on_turn(thread, Some(turn), &text) {
            Ok(false) => self.note(thread, turn, "{}", &text, false, log),
            Ok(true) => Vec::new(),
            Err(error) => {
                store_failed(log, &error);
                Vec::new()
            }
        }
    }

    pub(super) fn has_note(&self, thread_id: &str, plain_text: &str) -> bool {
        self.store.has_note(thread_id, plain_text).unwrap_or(false)
    }

    /// Keeps a note on a turn of a thread and tells who is watching.
    pub(super) fn note(
        &mut self,
        thread_id: &str,
        turn: u64,
        raw_json: &str,
        plain_text: &str,
        after_turn: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let raw_json = self.turns.secrets().redact(thread_id, raw_json);
        let plain_text = self.turns.secrets().redact(thread_id, plain_text);
        let note = match self
            .store
            .insert_note(thread_id, turn, &raw_json, &plain_text, after_turn, unix_now())
        {
            Ok(note) => note,
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                return Vec::new();
            }
        };
        vec![Broadcast {
            thread_id: thread_id.to_string(),
            message: WireEvent::Note {
                thread: thread_id.to_string(),
                turn,
                note: note_wire(&note),
            }
            .into(),
        }]
    }

    /// Keeps how a subagent ended for the next wake to save, when the store
    /// has already refused the subagent's row.
    pub(super) fn keep_subagent_end(
        &mut self,
        thread_id: &str,
        subagent_id: &str,
        state: SubagentState,
        error: Option<String>,
    ) {
        self.journal.push_subagent_ending(thread_id, subagent_id, state, error);
    }

    /// A harness started for the thread: a session reset that waited for
    /// one is done.
    pub(super) fn harness_started(&mut self, thread_id: &str) {
        self.turns.take_session_reset(thread_id);
    }

    /// Forgets what was kept of a thread for as long as its harness ran.
    pub(super) fn harness_stopped(&mut self, thread_id: &str) {
        self.turns.clear_thread_harness_ephemeral(thread_id);
    }

    /// Fails each deletion that waited on a harness that is gone, and adds
    /// what each peer that asked is told.
    pub(super) fn deletes_failed(&mut self, key: &HarnessKey, message: &str, replies: &mut Vec<PeerReply>) {
        self.turns.fail_pending_deletes_for(key, message, replies);
    }

    /// Notes a harness session heard of as a subagent's of a thread, and
    /// says whether it is the first heard of it since the thread's harness
    /// started.
    pub(super) fn heard_of_subagent_session(&mut self, thread_id: &str, session: &str) -> bool {
        self.turns.insert_harness_child(thread_id, session)
    }

    /// Notes that a thread has had a subagent in the harness now running:
    /// what its session says after its turn ended is a turn the harness
    /// began.
    pub(super) fn thread_had_subagent(&mut self, thread_id: &str) {
        self.turns.note_subagent_thread(thread_id.to_string());
    }

    pub(super) fn remember_launch(&mut self, thread: &str, session: &str, id: &str, run: u64) {
        self.turns.remember_launch(thread, session, id, run);
    }

    pub(super) fn identify_launch(
        &mut self,
        thread: &str,
        pending: u64,
        parent: Option<u64>,
        owner: Option<u64>,
        stopping: impl Fn(&str) -> bool,
    ) -> Result<Vec<(String, u64, SubagentRecord)>, String> {
        let mut records = self.store.identify_launch(thread, pending, parent, owner, &stopping)?;
        for (session, turn, record) in &mut records {
            self.journal.overlay_subagent(record);
            self.turns.identify_helper(thread, session, &record.id, *turn, parent);
            if record.state == SubagentState::Working && stopping(&record.id) {
                self.turns.subagent_stop_saved(&record.id, true);
                self.journal.clear_subagent_stop(&record.id);
            }
        }
        Ok(records)
    }

    /// Tracks a subagent that works, so its thread stays working after the
    /// turn that began it ends.
    pub(super) fn subagent_works(&mut self, subagent: WorkingSubagent) {
        self.turns.note_subagent_thread(subagent.thread_id.clone());
        self.turns.hold_working_subagent(subagent.subagent_id.clone(), subagent);
    }

    pub(super) fn retry_subagent_stop(&mut self, id: &str, log: &mut Log) -> Result<(), String> {
        if self.turns.is_working_subagent(id) {
            self.save_subagent_stop(id, log);
        } else if let Some(state) = self.journal.subagent_ending(id) {
            self.store
                .mark_subagent_stopping(id, state == &SubagentState::Stopped)?;
        }
        Ok(())
    }

    pub(super) fn save_subagent_stop(&mut self, subagent_id: &str, log: &mut Log) {
        let Some(subagent) = self.turns.working_subagent(subagent_id) else {
            return;
        };
        let stopping = subagent.is_stopping();
        self.journal.clear_subagent_stop(subagent_id);
        if subagent.stop_saved == Some(stopping) {
            return;
        }
        match self.store.mark_subagent_stopping(subagent_id, stopping) {
            Ok(()) => self.turns.subagent_stop_saved(subagent_id, stopping),
            Err(err) => {
                store_failed(log, &err);
                if stopping || subagent.stop_saved == Some(true) {
                    self.journal.retry_stop(PendingStop::Subagent {
                        thread: subagent.thread_stop().map(|_| subagent.thread_id.clone()),
                        id: subagent_id.into(),
                    });
                }
            }
        }
    }

    /// Ends the tracking of a subagent, and gives it back.
    pub(super) fn subagent_let_go(&mut self, subagent_id: &str) -> Option<WorkingSubagent> {
        self.turns.take_working_subagent(subagent_id)
    }

    /// Ends the tracking of a thread's subagent that no longer works, and
    /// says whether it worked. The quiet a turn the harness began waits
    /// for counts from now.
    pub(super) fn subagent_stopped_working(
        &mut self,
        patch: &SubagentPatch<'_>,
        turn: u64,
        record: &SubagentRecord,
        stop_asked: bool,
        launcher: Option<&str>,
    ) -> bool {
        let was_working = self.turns.take_working_subagent(&record.id).is_some();
        self.turns.note_subagent_end(
            patch.thread_id,
            patch.harness_session_id,
            &record.id,
            turn,
            record.state == SubagentState::Stopped || (stop_asked && patch.turn_number == turn),
            launcher,
        );
        if was_working {
            self.turns.heard_from(patch.thread_id);
        }
        was_working
    }

    /// Writes a subagent's row and reads it back with the end the store has
    /// yet to take, if it has one. Says whether it had one.
    pub(super) fn subagent(
        &mut self,
        patch: &SubagentPatch<'_>,
        now: i64,
        stopping: bool,
    ) -> Result<(u64, SubagentRecord, bool), String> {
        let (turn, mut record) = if stopping {
            self.store.upsert_stopping_subagent(patch, now)?
        } else {
            self.store.upsert_subagent(patch, now)?
        };
        self.check_assignment_operation(patch.thread_id, turn);
        if let crate::store::SubagentOrigin::Pending(run) = patch.origin
            && !self.turns.is_working_subagent(&record.id)
        {
            self.turns.await_launcher(patch.thread_id, &record.id, run);
        }
        if record.state != SubagentState::Working {
            self.journal.clear_subagent_stop(&record.id);
        }
        let ended_unsaved = self.journal.overlay_subagent(&mut record);
        Ok((turn, record, ended_unsaved))
    }

    /// Moves a thread's record to a project's folder. The turn that works
    /// on the session it had goes on without the history the next one is
    /// handed, and no longer says that history was delivered.
    pub(super) fn moved_to_project(
        &mut self,
        thread_id: &str,
        destination: &PreparedProject,
        meta: &ThreadMeta,
        old_session: Option<&str>,
    ) -> Result<(ProjectCatalog, bool), ProjectError> {
        let (projects, reset) = self.store.move_thread_to_project(
            thread_id,
            destination,
            meta.latest_turn.is_some(),
            old_session,
            unix_now(),
        )?;
        if reset && let Some(active) = self.turns.working_turn_mut(thread_id) {
            active.handoff_pending = false;
        }
        Ok((ProjectCatalog::new(self.store, projects)?, reset))
    }

    /// Notes that the harness took the history a thread's turn handed it,
    /// once it acknowledges or answers that turn's prompt, clearing any
    /// earlier failed move marker once the handoff succeeds.
    pub(super) fn handoff_delivered(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        if let Some(active) = self.turns.working_turn_mut(thread_id)
            && active.handoff_pending
            && matches!(active.dispatch, TurnDispatch::PromptInFlight { .. })
        {
            active.handoff_pending = false;
            if let Err(err) = self.store.clear_needs_handoff(thread_id) {
                store_failed(log, &err);
            } else if matches!(self.store.side_link(thread_id), Ok(Some(_))) {
                broadcasts.push(thread_updated(thread_id, ThreadChange::default()));
            }
            match self.store.clear_failed_thread_move(thread_id) {
                Ok(Some(rec)) => broadcasts.push(thread_moved(thread_id, rec.to_wire())),
                Ok(None) => {}
                Err(err) => store_failed(log, &err),
            }
        }
        broadcasts
    }

    /// Writes an act the harness reports of a turn, and gives its place with
    /// the event for who watches the thread. A turn the harness began is
    /// not quiet while the act works. None when the store does not take it.
    pub(super) fn harness_act(&mut self, patch: &ActPatch<'_>, log: &mut Log) -> Option<(ActPlace, Broadcast)> {
        if matches!(patch.kind, Some(crowbar_protocol::viewer::INSPECT | RECORDING_ACT)) {
            return None;
        }
        let title = patch
            .title
            .map(|value| self.turns.secrets().redact(patch.thread_id, value));
        let detail = patch
            .detail
            .map(|value| self.turns.secrets().redact(patch.thread_id, value));
        let patch = ActPatch {
            title: title.as_deref(),
            detail: detail.as_deref(),
            ..*patch
        };
        match self.store.record_act(&patch, unix_now()) {
            Ok((turn, act, check_changed)) => {
                if crate::mcp::private_tool_detail(&act.kind, &act.title) {
                    self.discard_live_act_output_for_call(patch.thread_id, turn, patch.harness_call_id);
                }
                if act.state == ActState::Background {
                    self.turns
                        .bind_command(patch.thread_id, turn, None, patch.harness_call_id, &act.id);
                }
                self.turns.note_harness_act(patch.thread_id, turn, &act.id, &act.state);
                if patch.state.is_some() {
                    self.check_assignment_operation(patch.thread_id, turn);
                }
                if check_changed {
                    self.turns.goal_work_changed(patch.thread_id, turn);
                }
                let event = Broadcast {
                    thread_id: patch.thread_id.to_string(),
                    message: act_event(patch.thread_id, turn, &act),
                };
                Some((placed(act, turn, None), event))
            }
            Err(err) => {
                self.could_not_save(patch.thread_id, &err, log);
                None
            }
        }
    }

    fn check_assignment_operation(&mut self, thread: &str, turn: u64) {
        if self.turns.attached_task_parent(thread).is_some()
            && self.store.operation_affects_rows(thread, turn) == Ok(true)
        {
            self.turns.check_input_rows(thread);
        }
    }

    pub(super) fn command_state(
        &mut self,
        patch: &ActPatch<'_>,
        subagent: Option<&str>,
        log: &mut Log,
    ) -> Option<Broadcast> {
        let (_, event) = if let Some(subagent_id) = subagent {
            let sub = SubagentActPatch {
                subagent_id,
                thread_id: patch.thread_id,
                harness_call_id: patch.harness_call_id,
                kind: patch.kind,
                title: patch.title,
                state: patch.state,
                detail: patch.detail,
                replace_detail: patch.replace_detail,
            };
            self.subagent_harness_act(&sub, patch.turn_number, log)?
        } else {
            self.harness_act(patch, log)?
        };
        Some(event)
    }

    pub(super) fn end_moved_commands(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for (call_id, turn, subagent, stop_asked) in self.turns.take_moved_commands(thread_id) {
            let (state, why) = if stop_asked {
                (ActState::Stopped, "Stopped.")
            } else {
                (ActState::Failed, "The harness ended before the command did.")
            };
            let ended = ActPatch {
                thread_id,
                turn_number: turn,
                harness_call_id: &call_id,
                is_new: true,
                kind: None,
                title: None,
                state: Some(&state),
                detail: Some(why),
                replace_detail: true,
            };
            broadcasts.extend(self.command_state(&ended, subagent.as_deref(), log));
        }
        if !broadcasts.is_empty() {
            broadcasts.push(thread_updated(thread_id, ThreadChange::default()));
        }
        broadcasts
    }

    /// Writes an act the harness reports of a subagent in `turn`, and gives
    /// its place with the event for who watches the thread. None when the
    /// store does not take it.
    pub(super) fn subagent_harness_act(
        &mut self,
        patch: &SubagentActPatch<'_>,
        turn: u64,
        log: &mut Log,
    ) -> Option<(ActPlace, Broadcast)> {
        let title = patch
            .title
            .map(|value| self.turns.secrets().redact(patch.thread_id, value));
        let detail = patch
            .detail
            .map(|value| self.turns.secrets().redact(patch.thread_id, value));
        let patch = SubagentActPatch {
            title: title.as_deref(),
            detail: detail.as_deref(),
            ..*patch
        };
        match self.store.upsert_subagent_act(&patch, unix_now()) {
            Ok(act) => {
                if patch.state.is_some() {
                    self.check_assignment_operation(patch.thread_id, turn);
                }
                if act.state == ActState::Background {
                    self.turns.bind_command(
                        patch.thread_id,
                        turn,
                        Some(patch.subagent_id),
                        patch.harness_call_id,
                        &act.id,
                    );
                }
                let event = Broadcast {
                    thread_id: patch.thread_id.to_string(),
                    message: subagent_act_event(patch.thread_id, turn, patch.subagent_id, &act),
                };
                Some((placed(act, turn, Some(patch.subagent_id)), event))
            }
            Err(err) => {
                self.could_not_save(patch.thread_id, &err, log);
                None
            }
        }
    }

    pub(super) fn request_waits(
        &mut self,
        request: &NewRequest<'_>,
        target: super::turns::RequestTarget,
        log: &mut Log,
    ) -> Result<Broadcast, (ErrorCode, &'static str)> {
        self.request_for_goal(request, target, None, log)
    }

    pub(super) fn request_for_goal(
        &mut self,
        request: &NewRequest<'_>,
        target: super::turns::RequestTarget,
        proposed_goal: Option<&str>,
        log: &mut Log,
    ) -> Result<Broadcast, (ErrorCode, &'static str)> {
        if matches!(target, super::turns::RequestTarget::Bridge(_))
            && [Some(request.title), request.detail, request.path]
                .into_iter()
                .flatten()
                .any(|text| self.turns.secrets().redact_values(request.thread_id, text) != text)
        {
            return Err((ErrorCode::Refused, "The action cannot be shown for confirmation."));
        }
        let secrets = self.turns.secrets();
        let title = secrets.redact(request.thread_id, request.title);
        let detail = request.detail.map(|text| secrets.redact(request.thread_id, text));
        let path = request.path.map(|text| secrets.redact(request.thread_id, text));
        let safe = NewRequest {
            title: title.as_ref(),
            detail: detail.as_deref(),
            path: path.as_deref(),
            ..*request
        };
        self.keep_request(&safe, target, proposed_goal, |_| {}, log)
            .map(|(_, event)| event)
            .ok_or((ErrorCode::StorageError, "Could not record the request."))
    }

    pub(super) fn hold_request(
        &mut self,
        request: &NewRequest<'_>,
        target: super::turns::RequestTarget,
        show: impl FnOnce(&mut RequestRecord),
        log: &mut Log,
    ) -> Option<(String, Broadcast)> {
        self.keep_request(request, target, None, show, log)
    }

    fn keep_request(
        &mut self,
        request: &NewRequest<'_>,
        target: super::turns::RequestTarget,
        proposed_goal: Option<&str>,
        show: impl FnOnce(&mut RequestRecord),
        log: &mut Log,
    ) -> Option<(String, Broadcast)> {
        let inserted = if matches!(target, super::turns::RequestTarget::Access) {
            self.turns
                .working_prompt(request.thread_id, request.turn_number)?
                .access_binding()
                .and_then(|binding| {
                    self.store
                        .insert_waiting_request(request, unix_now(), Some(&binding), None)
                })
        } else if let Some(goal) = proposed_goal {
            self.store.insert_waiting_request(request, unix_now(), None, Some(goal))
        } else {
            self.store.insert_request(request, unix_now())
        };
        match inserted {
            Ok(mut record) => {
                show(&mut record);
                let id = record.id.clone();
                let event = Broadcast {
                    thread_id: request.thread_id.to_string(),
                    message: request_event(request.thread_id, request.turn_number, &record),
                };
                self.turns.check_input_rows(request.thread_id);
                self.turns.hold_request(
                    record.id.clone(),
                    Waiting {
                        target,
                        thread_id: request.thread_id.to_string(),
                        turn: request.turn_number,
                        record,
                    },
                );
                Some((id, event))
            }
            Err(err) => {
                self.could_not_save(request.thread_id, &err, log);
                None
            }
        }
    }

    pub(super) fn defer_private_request(&mut self, request: &str) {
        if let Some(waiting) = self.turns.waiting_request_mut(request) {
            waiting.target = super::turns::RequestTarget::DeferredSecret;
            self.store.set_request_deferred(request, true);
            let thread = waiting.thread_id.clone();
            self.turns.check_input_rows(&thread);
        }
    }

    pub(super) fn choose_held_access(
        &mut self,
        thread: &str,
        turn: u64,
        request: &str,
        answer: &str,
        mode: &str,
    ) -> Result<Broadcast, String> {
        let record = self
            .store
            .choose_held_access(thread, turn, request, answer, mode, unix_now())?;
        self.turns.take_waiting_request(request);
        self.turns.heard_from(thread);
        self.turns.check_input_rows(thread);
        Ok(Broadcast {
            thread_id: thread.to_owned(),
            message: request_event(thread, turn, &record),
        })
    }

    pub(super) fn withdraw_recovering_choice(&mut self, thread: &str, id: &str, log: &mut Log) -> Option<Broadcast> {
        let state = RequestState::Withdrawn;
        match self.store.end_request(id, &state, None, &BTreeMap::new(), unix_now()) {
            Ok(Some((thread_id, turn, record))) => Some(Broadcast {
                message: request_event(&thread_id, turn, &record),
                thread_id,
            }),
            Ok(None) => None,
            Err(err) => {
                store_failed(log, &err);
                self.journal.push_request_end(id, thread, state, None, &BTreeMap::new());
                self.store.request_end_pending(id);
                None
            }
        }
    }

    /// Ends a request Lever holds, in the record, and tells who watches its
    /// thread. An end the store does not take is kept, said to whoever asks,
    /// and tried again on each wake.
    pub(super) fn request_ended(
        &mut self,
        request_id: &str,
        state: RequestState,
        answer: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        self.questions_answered(request_id, state, answer, &BTreeMap::new(), log)
    }

    /// Ends a request as [`Self::request_ended`] does, and keeps what the
    /// person answered each of its questions, by question ID.
    pub(super) fn questions_answered(
        &mut self,
        request_id: &str,
        state: RequestState,
        answer: Option<&str>,
        question_answers: &BTreeMap<String, String>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(waiting) = self.turns.take_waiting_request(request_id) else {
            return Vec::new();
        };
        if waiting.target == super::turns::RequestTarget::DeferredSecret {
            self.store.set_request_deferred(request_id, false);
        }
        self.turns.heard_from(&waiting.thread_id);
        let ended = self
            .store
            .end_request(request_id, &state, answer, question_answers, unix_now());
        let (thread_id, turn, mut record) = match ended {
            Ok(Some(ended)) => ended,
            Ok(None) => return Vec::new(),
            Err(err) => {
                store_failed(log, &err);
                self.journal
                    .push_request_end(request_id, &waiting.thread_id, state.clone(), answer, question_answers);
                self.store.request_end_pending(request_id);
                let mut record = waiting.record;
                crate::store::answer_questions(&mut record.questions, question_answers);
                record.secret = None;
                record.choice.take_if(|choice| choice.chosen.is_none());
                record.note = None;
                if crate::mcp::private_tool_detail(&record.kind, &record.title) {
                    record.detail = None;
                }
                record.state = state;
                record.answer = answer.map(str::to_string);
                (waiting.thread_id, waiting.turn, record)
            }
        };
        self.mark_readable(&thread_id, turn, &mut record);
        self.turns.check_input_rows(&thread_id);
        vec![Broadcast {
            message: request_event(&thread_id, turn, &record),
            thread_id,
        }]
    }

    pub(super) fn image_act(&mut self, record: ImageRecord) -> Vec<Broadcast> {
        let ImageRecord { act, status, output } = record;
        if let Some(image) = output {
            return self
                .generated_image(&act.thread, act.turn, act.subagent.as_deref(), image)
                .into_iter()
                .collect();
        }
        let detail = json!({"provider": act.provider, "model": act.model, "status": status});
        self.own_act(
            &act.thread,
            act.turn,
            act.subagent.as_deref(),
            OwnAct {
                call_id: &format!("image-{}", crate::sys::random_hex(12)),
                kind: TOOL_GENERATE_IMAGE,
                title: "Generate image",
                state: &ActState::Failed,
                detail: Some(&detail.to_string()),
            },
        )
    }

    /// Keeps the pictures an act looked at and tells who watches the thread
    /// of the act again. A turn that has ended still gets them. When the
    /// store does not take them the act keeps its text alone.
    pub(super) fn viewed_images(
        &mut self,
        thread: &str,
        act: &ActPlace,
        mut pictures: Vec<(usize, ViewedPicture)>,
    ) -> Option<Broadcast> {
        for (_, picture) in &mut pictures {
            let secrets = self.turns.secrets();
            if let Some(name) = &mut picture.name {
                *name = secrets.redact(thread, name).into_owned();
            }
            picture.original = picture
                .original
                .take()
                .filter(|file| secrets.redact(thread, &file.path) == file.path);
        }
        let record = self.store.record_viewed_images(thread, act, pictures).ok()?;
        let message = match &act.subagent {
            Some(id) => subagent_act_event(thread, act.turn, id, &record),
            None => act_event(thread, act.turn, &record),
        };
        Some(Broadcast {
            thread_id: thread.to_owned(),
            message,
        })
    }

    /// Keeps how much of what a speaker said was read for videos, or that all
    /// of it was.
    pub(super) fn words_read(&mut self, speaker: &Speaker, settled: Option<u64>) {
        self.turns.words_read(speaker, settled);
    }

    /// Keeps a row for each new video whose name and path hold no secret once
    /// their escapes are read, and gives its ID, the file it
    /// names and what to tell who watches the thread.
    pub(super) fn embedded_videos(
        &mut self,
        speaker: &Speaker,
        turn_id: i64,
        mut videos: Vec<NewVideo>,
    ) -> Result<Vec<(String, String, Broadcast)>, String> {
        let secrets = self.turns.secrets();
        videos.retain(|video| {
            [&video.path, &video.name]
                .into_iter()
                .all(|text| secrets.redact(&speaker.thread, text) == text.as_str())
        });
        let added = self.store.add_videos(speaker, turn_id, videos)?;
        Ok(added
            .into_iter()
            .map(|(placed, path)| {
                let id = placed.video.id.clone();
                let broadcast = Broadcast {
                    thread_id: speaker.thread.clone(),
                    message: video_event(&speaker.thread, placed),
                };
                (id, path, broadcast)
            })
            .collect())
    }

    /// Keeps the file a video was found to be, unless its real path holds a
    /// secret.
    pub(super) fn video_file(&mut self, thread: &str, id: &str, file: &VideoFile) {
        if self.turns.secrets().redact(thread, &file.path) == file.path {
            let _ = self.store.set_video_file(thread, id, file);
        }
    }

    pub(super) fn reply_picture(
        &mut self,
        thread: &str,
        id: &str,
        picture: Option<(ViewedPicture, [u8; 32])>,
    ) -> Option<Broadcast> {
        if self.turns.deleting(thread) {
            return None;
        }
        let picture = picture.and_then(|(picture, digest)| {
            let file = picture.original.as_ref()?;
            (!self.turns.shares().pictures().is_shared(&digest)
                && self.turns.secrets().redact(thread, &file.path) == file.path)
                .then_some(picture)
        });
        let placed = self.store.record_reply_picture(thread, id, picture).ok().flatten()?;
        Some(Broadcast {
            thread_id: thread.to_owned(),
            message: video_event(thread, placed),
        })
    }

    /// Keeps a video's still and tells who watches the thread, unless the
    /// thread is gone or going. When the store does not take it the drawer
    /// keeps the video's name.
    pub(super) fn video_still(&mut self, thread: &str, id: &str, still: &StillPicture) -> Option<Broadcast> {
        if self.turns.deleting(thread) {
            return None;
        }
        let placed = self.store.record_video_still(thread, id, still).ok().flatten()?;
        Some(Broadcast {
            thread_id: thread.to_owned(),
            message: video_event(thread, placed),
        })
    }

    fn generated_image(
        &mut self,
        thread: &str,
        turn: u64,
        subagent: Option<&str>,
        image: crate::attachments::GeneratedImage,
    ) -> Result<Broadcast, String> {
        let recorded = Recorded::new(self.store, self.journal, self.turns);
        let active = match subagent {
            None => recorded.working_mode(thread, turn).is_some(),
            Some(id) => recorded
                .working_subagent(id)
                .is_some_and(|sub| sub.thread_id == thread && sub.turn == turn && !sub.is_stopping()),
        };
        if !active || recorded.being_deleted(thread) || recorded.stop_caught(thread, turn) {
            return Err("This image request is no longer active.".into());
        }
        let act = self
            .store
            .record_generated_image(thread, turn, subagent, image, unix_now())
            .inspect_err(|_| self.journal.mark_incomplete(thread, turn))?;
        let message = match subagent {
            Some(id) => subagent_act_event(thread, turn, id, &act),
            None => act_event(thread, turn, &act),
        };
        Ok(Broadcast {
            thread_id: thread.to_owned(),
            message,
        })
    }

    /// The acts of a kind of Lever's own that were under way when Lever last
    /// ended.
    pub(super) fn unfinished_acts(&mut self, kind: &str, log: &mut Log) -> Vec<LeftAct> {
        self.store.unfinished_acts(kind).unwrap_or_else(|error| {
            store_failed(log, &error);
            Vec::new()
        })
    }

    /// Records an act Lever made itself, in the turn or in the subagent it
    /// was made for, and tells who watches the thread. An act the store
    /// does not take is told to no one.
    pub(super) fn own_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        act: OwnAct<'_>,
    ) -> Vec<Broadcast> {
        self.placed_own_act(thread_id, turn, subagent_id, act)
            .map(|(_, event)| event)
            .into_iter()
            .collect()
    }

    /// As [`Self::own_act`], with the act's place in the record.
    pub(super) fn placed_own_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        act: OwnAct<'_>,
    ) -> Option<(ActPlace, Broadcast)> {
        let OwnAct {
            call_id,
            kind,
            title,
            state,
            detail,
        } = act;
        if let Some(sub_id) = subagent_id {
            let patch = SubagentActPatch {
                subagent_id: sub_id,
                thread_id,
                harness_call_id: call_id,
                kind: Some(kind),
                title: Some(title),
                state: Some(state),
                detail,
                replace_detail: true,
            };
            let saved = self.store.upsert_subagent_act(&patch, unix_now());
            let record = saved.map_err(|_| self.journal.mark_incomplete(thread_id, turn)).ok()?;
            self.check_assignment_operation(thread_id, turn);
            let event = Broadcast {
                thread_id: thread_id.to_string(),
                message: subagent_act_event(thread_id, turn, sub_id, &record),
            };
            return Some((placed(record, turn, subagent_id), event));
        }
        let patch = ActPatch {
            thread_id,
            turn_number: turn,
            harness_call_id: call_id,
            is_new: true,
            kind: Some(kind),
            title: Some(title),
            state: Some(state),
            detail,
            replace_detail: true,
        };
        let saved = self.store.record_act(&patch, unix_now());
        let (actual_turn, record, check_changed) =
            saved.map_err(|_| self.journal.mark_incomplete(thread_id, turn)).ok()?;
        self.check_assignment_operation(thread_id, actual_turn);
        if check_changed {
            self.turns.goal_work_changed(thread_id, actual_turn);
        }
        let event = Broadcast {
            thread_id: thread_id.to_string(),
            message: act_event(thread_id, actual_turn, &record),
        };
        Some((placed(record, actual_turn, None), event))
    }
}

fn wait_has_note(wait: &WaitRecord) -> bool {
    serde_json::from_str::<serde_json::Value>(&wait.spec)
        .ok()
        .is_some_and(|spec| spec.get("note").and_then(serde_json::Value::as_str).is_some())
}
