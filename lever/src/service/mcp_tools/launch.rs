mod request;
mod setup;
mod workspace;

use super::super::catalog::{LaunchChoice, LaunchSelection};
use super::super::instances::{
    CancelledCopy, FolderRules, LaunchCallerFolder, LaunchCopyJoin, ProjectCheck, ProjectResult,
};
use super::super::turns::RequestTarget;
use super::caller::{STALE, Source};
use super::{
    Confirmation, ErrorCode, Log, McpCall, PeerReply, RequestOutcome, Service, WireReply, error_outcome, mcp_result,
};
use crate::project::FolderFingerprint;
use crate::store::{CopyLaunch, LaunchProject, LaunchRecord, NewRequest};
use crowbar_protocol::lever::{LaunchThread, ProjectCopy, ThreadCopy};
use std::task::Poll;
use std::time::{Duration, Instant};
use workspace::Workspace;

const CHANGED: &str = "The project, folder or settings changed. Check the destination and try again.";
const MAX_LAUNCHES: usize = 8;

fn refused(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::Refused, message)
}

fn invalid(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::InvalidRequest, message)
}

fn storage() -> RequestOutcome {
    error_outcome(ErrorCode::StorageError, "Could not read or save the launch record.")
}

fn respond(mut outcome: RequestOutcome, bridge: bool) -> RequestOutcome {
    if bridge {
        outcome.reply = outcome.reply.map(|reply| {
            if let Some(WireReply::ThreadLaunched(receipt)) = reply.as_reply()
                && let Ok(text) = serde_json::to_string(receipt)
            {
                return mcp_result(true, text, None);
            }
            let reason = reply.refusal_message().unwrap_or("Could not read the launch receipt.");
            mcp_result(false, reason.into(), None)
        });
    }
    outcome
}

#[derive(PartialEq, Eq)]
struct Destination {
    cwd: String,
    project: Option<LaunchProject>,
}

enum Stage {
    Opening,
    PrepareApproved,
    Copying,
    WaitingCopy,
    Selecting(Instant),
    Ready,
    Approved,
    SettingUp,
}

pub(super) struct PendingLaunch {
    linked: Option<Box<crate::store::LinkedMessage>>,
    args: LaunchThread,
    source: Option<Source>,
    destination: Destination,
    workspace: Workspace,
    revision: u64,
    selection: Option<LaunchSelection>,
    setup: Option<setup::Setup>,
    stage: Stage,
}

impl PendingLaunch {
    pub(super) fn prepares_copy(&self) -> bool {
        matches!(self.workspace, Workspace::Create(_))
    }

    pub(super) fn runs_setup(&self) -> bool {
        self.setup.is_some()
    }

    fn join_copy(&mut self, service: &mut Service, peer: u64) -> Result<bool, RequestOutcome> {
        let caller = self.source.as_ref().map(|s| s.thread.as_str());
        match service.join_launch_copy(
            peer,
            caller,
            &self.args,
            self.destination.project_id(),
            &self.destination.cwd,
        )? {
            LaunchCopyJoin::None => Ok(false),
            LaunchCopyJoin::Shared(request) => {
                self.stage = Stage::Copying;
                self.workspace = Workspace::Create(request);
                Ok(true)
            }
            LaunchCopyJoin::WaitForCancel(mut request) => {
                request.key = format!("launch-{}", crate::sys::random_hex(12));
                self.stage = Stage::WaitingCopy;
                self.workspace = Workspace::Create(request);
                Ok(true)
            }
        }
    }

    fn approval(&self, service: &Service) -> Result<bool, RequestOutcome> {
        self.source
            .as_ref()
            .map_or(Ok(false), |source| source.needs_approval(service))
    }

    fn verify(
        &mut self,
        service: &Service,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<(), RequestOutcome> {
        if self.revision != folders.revision
            || self.revision != service.project_revision()
            || !result.launch_settings_current
            || folders.rules != service.project_delegation()
            || self.workspace.destination(
                service,
                &self.args,
                Destination::resolve(service, &self.args, self.source.as_ref())?,
            )? != self.destination
        {
            return Err(refused(CHANGED));
        }
        if let Some(Err(error)) = &result.destination {
            return Err(refused(error.message()));
        }
        let Some(folder) = result
            .folder()
            .filter(|f| result.launch_folders().is_some() && f.cwd == self.workspace.cwd(&self.destination))
        else {
            if self.workspace.copy().is_some() {
                return Err(refused(
                    "The copy, its Git branch or its original folder is unavailable or changed. Check the project’s copies.",
                ));
            }
            return Err(refused(CHANGED));
        };
        if result
            .matches()
            .is_none_or(|matches| matches.len() != folders.rules.len())
            || self.workspace.copy().map_or_else(
                || {
                    self.destination
                        .project
                        .as_ref()
                        .is_some_and(|p| p.folder.identity != folder.identity)
                },
                |copy| copy.working.identity != folder.identity,
            )
        {
            return Err(refused(CHANGED));
        }
        if let Some(source) = &mut self.source {
            let identity = FolderFingerprint::checked(&result.source);
            if result.source.first().is_none_or(|f| f.path != source.cwd)
                || !service
                    .recorded()
                    .catalog_folder_matches(&source.thread, &result.source)
                || *source.identity.get_or_insert(identity) != identity
            {
                return Err(refused(CHANGED));
            }
            let Some(project) = &self.destination.project else {
                return Ok(());
            };
            if !matches!(self.workspace, Workspace::Root(_))
                && (result.source_matches.len() != folders.rules.len()
                    || folders.launch_instances(&result.source_matches).is_some_and(|allowed| {
                        service
                            .ordinary_slot(&source.thread)
                            .is_none_or(|slot| !allowed.iter().any(|id| id == slot))
                    }))
            {
                return Err(refused(
                    "The calling harness cannot prepare a copy under this folder's limits.",
                ));
            }
            let owner = service
                .recorded()
                .verified_project(&source.thread, &source.cwd, &result.source)
                .map_err(request::project_error)?;
            if owner.as_ref() != Some(&project.id) {
                return Err(refused("The calling thread no longer has a verified project here."));
            }
        }
        Ok(())
    }
}

impl Service {
    pub(super) fn launch_from_bridge(&mut self, peer: u64, thread: String, call: &McpCall<'_>) -> RequestOutcome {
        let Some(source) = self.main_source(thread.clone(), call) else {
            return respond(self.not_main(&thread, STALE), true);
        };
        let Some(args) = crate::mcp::parse_launch(call.arguments) else {
            return respond(
                invalid("Give only supported launch fields. Omit unused choices, scripts and shares."),
                true,
            );
        };
        self.handle_launch(peer, args, Some(source))
    }

    pub(in super::super) fn handle_launch(
        &mut self,
        peer: u64,
        args: LaunchThread,
        source: Option<Source>,
    ) -> RequestOutcome {
        self.begin_launch_request(peer, args, source, None)
    }

    pub(in crate::service) fn begin_launch_request(
        &mut self,
        peer: u64,
        mut args: LaunchThread,
        source: Option<Source>,
        linked: Option<Box<crate::store::LinkedMessage>>,
    ) -> RequestOutcome {
        let bridge = source.is_some();
        let asked = args.switches.take_if(|_| bridge).unwrap_or_default();
        let result = (|| {
            if let Some(source) = source.as_ref() {
                source.needs_approval(self)?;
                if !asked.is_empty() {
                    return Err(error_outcome(
                        ErrorCode::Unauthorized,
                        crate::service::catalog::PERSON_SWITCHES,
                    ));
                }
            }
            request::validate(&args)?;
            let destination = Destination::resolve(self, &args, source.as_ref())?;
            let caller = source.as_ref().map(|s| s.thread.as_str());
            let saved = self
                .recorded()
                .saved_workspace(caller, &args)
                .map_err(request::project_error)?;
            let workspace = Workspace::choose(self, &args, &destination, saved.as_ref())?;
            let destination = workspace.destination(self, &args, destination)?;
            let revision = self.folder_rules(destination.cwd.clone()).revision;
            let launch = PendingLaunch {
                linked,
                args,
                source,
                destination,
                workspace,
                revision,
                selection: None,
                setup: None,
                stage: Stage::Opening,
            };
            Ok(self.check_launch(peer, launch))
        })();
        respond(result.unwrap_or_else(|err| err), bridge)
    }

    fn pending_launches(&self) -> impl Iterator<Item = &PendingLaunch> {
        self.mcp
            .launches
            .values()
            .chain(self.mcp.confirmations.values().filter_map(|held| match held {
                Confirmation::Launch(other) => Some(other.as_ref()),
                _ => None,
            }))
    }

    pub(super) fn launching_copy(&self, id: &str) -> bool {
        self.pending_launches()
            .any(|launch| launch.workspace.copy().is_some_and(|copy| copy.id == id))
    }

    fn sync_pending_copy(&self, launch: &mut PendingLaunch) -> Result<(), RequestOutcome> {
        let Some(key) = launch.args.request_id.as_deref() else {
            return Ok(());
        };
        let caller = launch.source.as_ref().map(|s| s.thread.as_str());
        for other in self.pending_launches() {
            if other.source.as_ref().map(|s| s.thread.as_str()) != caller
                || other.args.request_id.as_deref() != Some(key)
            {
                continue;
            }
            if other.args != launch.args
                || other.destination.project_id() != launch.destination.project_id()
                || other.destination.cwd != launch.destination.cwd
            {
                return Err(invalid(
                    "This request ID already names a different launch. Use a new ID for new work.",
                ));
            }
            if let Workspace::Create(request) = &other.workspace
                && matches!(launch.workspace, Workspace::Root(_))
            {
                let mut fresh = (**request).clone();
                fresh.key = format!("launch-{}", crate::sys::random_hex(12));
                launch.workspace = Workspace::Create(Box::new(fresh));
            }
        }
        Ok(())
    }

    fn check_launch(&mut self, peer: u64, mut launch: PendingLaunch) -> RequestOutcome {
        if self.mcp.launches.len() >= MAX_LAUNCHES
            || self.mcp.launches.contains_key(&peer)
            || self.pending_thread_calls().any(|other| other == peer)
            || self.mcp.confirmations.contains_key(&peer)
            || self.mcp.project_actions.contains_key(&peer)
            || self.mcp.project_runs.contains_key(&peer)
        {
            return refused("Other launches are still being checked. Try again shortly.");
        }
        match launch.join_copy(self, peer) {
            Err(outcome) => return outcome,
            Ok(true) => {
                self.mcp.launches.insert(peer, launch);
                return RequestOutcome::default();
            }
            Ok(false) => {}
        }
        if let Err(outcome) = self.sync_pending_copy(&mut launch) {
            return outcome;
        }
        let folders = self.folder_rules(launch.workspace.cwd(&launch.destination).into());
        let source = if let Some(s) = &launch.source {
            let process = self
                .thread_harness(&s.thread)
                .and_then(crate::harness::Harness::session_process_cwd);
            let copy = match self.recorded().copy_for_thread(&s.thread) {
                Ok(copy) => copy,
                Err(error) => return request::project_error(error),
            };
            Some(LaunchCallerFolder {
                thread: s.thread.clone(),
                cwd: s.cwd.clone().into(),
                process,
                copy,
            })
        } else {
            None
        };
        let copy = launch.workspace.copy().cloned().map(Box::new);
        let require_images = launch.linked.as_ref().is_some_and(|message| message.require_images);
        let result = self.check_project_folders(
            peer,
            ProjectCheck::Launch {
                source,
                copy,
                folders,
                require_images,
            },
        );
        if result.reply.is_none() {
            self.mcp.launches.insert(peer, launch);
        }
        result
    }

    pub(super) fn approve_launch(&mut self, peer: u64, mut launch: PendingLaunch) -> RequestOutcome {
        launch.stage = if matches!(launch.workspace, Workspace::Create(_)) {
            Stage::PrepareApproved
        } else {
            Stage::Approved
        };
        respond(self.check_launch(peer, launch), true)
    }

    pub(in super::super) fn launch_copy_ready(
        &mut self,
        peer: u64,
        result: Result<Box<ProjectCopy>, crate::project::ProjectError>,
    ) -> RequestOutcome {
        let Some(mut launch) = self.mcp.launches.remove(&peer) else {
            return RequestOutcome::default();
        };
        let bridge = launch.source.is_some();
        let outcome = match result {
            Ok(copy)
                if matches!(&launch.workspace, Workspace::Create(request)
                if matches!(launch.stage, Stage::Copying) && request.project == copy.project && request.key == copy.key) =>
            {
                launch.workspace = Workspace::Managed(copy);
                launch.selection = None;
                launch.stage = Stage::Opening;
                self.check_launch(peer, launch)
            }
            Ok(_) => refused(CHANGED),
            Err(error) => request::project_error(error),
        };
        respond(outcome, bridge)
    }

    pub(in super::super) fn retry_launch_after_copy(&mut self, peer: u64) -> RequestOutcome {
        let Some(mut launch) = self.mcp.launches.remove(&peer) else {
            return RequestOutcome::default();
        };
        let bridge = launch.source.is_some();
        let outcome = match (&launch.stage, launch.approval(self)) {
            (Stage::WaitingCopy, Ok(_)) => {
                launch.stage = Stage::Opening;
                launch.selection = None;
                self.check_launch(peer, launch)
            }
            (Stage::WaitingCopy, Err(err)) => err,
            _ => refused(CHANGED),
        };
        respond(outcome, bridge)
    }

    fn verify_checked_launch(
        &self,
        launch: &mut PendingLaunch,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<(), RequestOutcome> {
        self.sync_pending_copy(launch)?;
        launch.verify(self, folders, result)
    }

    pub(in super::super) fn cancel_opening_copy_launches(
        &mut self,
        project: &str,
        cancelled: &CancelledCopy,
        log: &mut Log,
    ) -> Vec<super::Broadcast> {
        let Some(cancelled_launch) = &cancelled.launch else {
            return Vec::new();
        };
        let Some(key) = cancelled_launch.request.request_id.as_deref() else {
            return Vec::new();
        };
        let mut broadcasts = Vec::new();
        let affected: Vec<(u64, PendingLaunch)> = self
            .mcp
            .launches
            .extract_if(|_, launch| {
                matches!(
                    launch.stage,
                    Stage::Opening | Stage::PrepareApproved | Stage::Selecting(_) | Stage::Ready | Stage::Approved
                ) && launch.source.as_ref().map(|s| s.thread.as_str()) == cancelled_launch.caller.as_deref()
                    && launch.args.request_id.as_deref() == Some(key)
            })
            .collect();
        let confirmed: Vec<(u64, PendingLaunch)> = self
            .mcp
            .confirmations
            .extract_if(|_, held| {
                matches!(
                    held,
                    Confirmation::Launch(launch)
                        if launch.source.as_ref().map(|s| s.thread.as_str())
                            == cancelled_launch.caller.as_deref()
                            && launch.args.request_id.as_deref() == Some(key)
                )
            })
            .filter_map(|(peer_id, held)| match held {
                Confirmation::Launch(launch) => Some((peer_id, *launch)),
                _ => None,
            })
            .collect();
        let finish_cancelled = |this: &mut Self, peer_id: u64, launch: &PendingLaunch| {
            let matches = launch.args == cancelled_launch.request
                && launch.destination.project_id() == Some(project)
                && cancelled.folder.as_deref() == Some(launch.destination.cwd.as_str());
            let outcome = if matches {
                request::project_error(crate::project::ProjectError::Cancelled)
            } else {
                invalid("This request ID already names a different launch. Use a new ID for new work.")
            };
            if let Some(message) = respond(outcome, launch.source.is_some()).reply {
                this.reply_later(PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                });
            }
        };
        for (peer_id, launch) in affected {
            self.cancel_catalog_lookup(peer_id);
            self.forget_project_check(peer_id);
            finish_cancelled(self, peer_id, &launch);
        }
        for (peer_id, launch) in confirmed {
            broadcasts.extend(self.withdraw_requests(|waiting| waiting.target == RequestTarget::Bridge(peer_id), log));
            finish_cancelled(self, peer_id, &launch);
        }
        broadcasts
    }

    pub(in super::super) fn checked_launch(
        &mut self,
        peer: u64,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(launch) = self.mcp.launches.remove(&peer) else {
            return RequestOutcome::default();
        };
        let bridge = launch.source.is_some();
        let outcome = self
            .finish_launch_check(peer, launch, folders, result, log)
            .unwrap_or_else(|err| err);
        let mut prompts = Vec::new();
        if let Some(WireReply::ThreadLaunched(receipt)) = outcome.reply.as_ref().and_then(|reply| reply.as_reply())
            && crate::factory::is_auto(&receipt.mode)
            && let Some(turn) = receipt.turn
        {
            prompts.push((receipt.thread_id.clone(), turn));
        }
        self.await_auto(peer, bridge, prompts, respond(outcome, bridge))
    }

    fn finish_launch_check(
        &mut self,
        peer: u64,
        mut launch: PendingLaunch,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let approval = launch.approval(self)?;
        self.verify_checked_launch(&mut launch, folders, result)?;
        if launch.join_copy(self, peer)? {
            self.mcp.launches.insert(peer, launch);
            return Ok(RequestOutcome::default());
        }
        let allowed = folders.launch_instances(result.matches().ok_or_else(|| refused(CHANGED))?);
        let checked = result.launch_folders().ok_or_else(|| refused(CHANGED))?;
        if launch.linked.as_deref().is_some_and(|linked| {
            linked.revision != folders.revision
                || !linked.matches(checked)
                || launch.destination.project_id() != Some(&linked.place.project)
                || launch.destination.cwd != linked.place.folder
                || launch.source.is_some()
                || !matches!(launch.workspace, Workspace::Root(_))
        }) {
            return Err(refused(CHANGED));
        }
        if launch
            .selection
            .as_ref()
            .is_some_and(|selection| !selection.matches_folders(checked))
        {
            return Err(refused(CHANGED));
        }
        if matches!(launch.workspace, Workspace::Create(_)) {
            launch.selection = Some(LaunchSelection::new(allowed, checked.to_vec()));
            return self.prepare_launch_copy(peer, launch, approval, log);
        }
        let folder = result.folder().ok_or_else(|| refused(CHANGED))?;
        let destination = &launch.destination;
        let source = launch.source.as_ref().map(|s| (s.thread.as_str(), s.caller.turn));
        let args = &launch.args;
        if let Some(prior) = self
            .recorded()
            .prior_launch(source.map(|(id, _)| id), args, destination.project_id(), checked)
            .map_err(request::project_error)?
        {
            if prior.copy.as_deref() != launch.workspace.copy().map(ThreadCopy::from).as_ref() {
                return Err(refused(CHANGED));
            }
            return Ok(RequestOutcome {
                reply: Some(WireReply::ThreadLaunched(prior).into()),
                ..Default::default()
            });
        }
        let copy = launch.workspace.copy();
        if let Some(copy) = copy {
            let Some(checked) = &result.other_working_folders else {
                return Err(refused(
                    "Another thread already uses this copy. Return to that thread or choose another copy.",
                ));
            };
            let current = self
                .recorded()
                .other_working_folders(copy, source.map(|(id, _)| id))
                .map_err(request::project_error)?;
            if !current.is_some_and(|paths| paths.is_subset(checked)) {
                return Err(refused(CHANGED));
            }
        }
        if launch.linked.as_ref().is_some_and(|message| message.require_images) {
            self.check_linked_images(peer, result)?;
        }
        if matches!(launch.stage, Stage::Opening) {
            launch.selection = Some(LaunchSelection::new(allowed, checked.to_vec()));
            launch.stage = Stage::Selecting(Instant::now() + Duration::from_secs(45));
            return Ok(self.select_launch(peer, launch, log));
        }
        let choice = launch.selection.as_ref().ok_or_else(|| refused(CHANGED))?.confirmed(
            self,
            args,
            &folder.cwd,
            &destination.defaults(),
        )?;
        if launch.linked.is_some() {
            self.check_linked_launch(peer, &choice)?;
        }
        if allowed.is_some_and(|ids| !ids.contains(&choice.instance)) {
            return Err(refused("This folder no longer allows the selected harness."));
        }
        launch.check_setup(self, &choice)?;
        let covered = launch.setup.is_none()
            && launch.source.as_ref().is_some_and(|source| source.in_auto(self))
            && self
                .instance_config(&choice.instance)
                .is_some_and(|instance| super::super::thread_access::auto_covers(instance.kind, &choice.mode));
        if (approval && !covered || launch.setup.as_ref().is_some_and(|s| !s.trusted))
            && !matches!(launch.stage, Stage::Approved)
        {
            let mut detail = launch
                .destination
                .detail(&launch.args, &choice, launch.workspace.copy())?;
            if let Some(setup) = &launch.setup {
                detail = request::detail_text(format!("{detail}\n\n{}", setup.detail()))?;
            }
            return self.ask_launch(peer, launch, detail, log);
        }
        if let Some(step) = launch.setup.as_ref().and_then(setup::Setup::next) {
            return self.start_launch_setup(peer, launch, step);
        }
        let source = launch.source.as_ref().map(|s| (s.thread.as_str(), s.caller.turn));
        let configured_access = choice.configured_access;
        let project_baseline = choice.project_baseline.clone();
        let thread = launch.setup.map(|s| s.thread);
        let receipt = launch
            .destination
            .receipt(&launch.args, choice, launch.workspace.copy(), thread)?;
        let record = LaunchRecord {
            linked: launch.linked.as_deref(),
            configured_access,
            project_baseline: project_baseline.as_deref(),
            request: &launch.args,
            source,
            switches: &receipt.switches,
            folders: checked,
            receipt: &receipt,
        };
        Ok(self.start_independent_thread(record, folders.revision, log))
    }

    fn prepare_launch_copy(
        &mut self,
        peer: u64,
        mut launch: PendingLaunch,
        approval: bool,
        log: &mut Log,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let caller = launch.source.as_ref().map(|s| s.thread.as_str());
        let args = &launch.args;
        let destination = &launch.destination;
        if let Some(saved) = self
            .recorded()
            .saved_workspace(caller, args)
            .map_err(request::project_error)?
        {
            launch.workspace = Workspace::choose(self, args, destination, Some(&saved))?;
            launch.selection = None;
            if !matches!(launch.workspace, Workspace::Managed(_)) {
                return Err(refused(CHANGED));
            }
            launch.stage = Stage::Opening;
            return Ok(self.check_launch(peer, launch));
        }
        let Workspace::Create(request) = &launch.workspace else {
            return Err(refused(CHANGED));
        };
        let covered = launch
            .selection
            .as_ref()
            .ok_or_else(|| refused(CHANGED))?
            .check_copy_source(self, args, &destination.defaults())?
            && launch.source.as_ref().is_some_and(|source| source.in_auto(self))
            && {
                let project = self
                    .recorded()
                    .action_project(&request.project)
                    .map_err(request::project_error)?;
                project.scripts.iter().all(|script| {
                    !script.run_on_copy_create
                        || project.root(script).is_ok_and(|folder| folder.path != destination.cwd)
                })
            };
        if approval && !covered && !matches!(launch.stage, Stage::PrepareApproved) {
            let detail = destination.prepare_detail(args, request)?;
            return self.ask_launch(peer, launch, detail, log);
        }
        let intent = CopyLaunch {
            caller: caller.map(str::to_owned),
            request: args.clone(),
        };
        let outcome = self.create_project_copy(peer, request.as_ref().clone(), Some(intent));
        if outcome.reply.is_none() {
            launch.stage = Stage::Copying;
            self.mcp.launches.insert(peer, launch);
        }
        Ok(outcome)
    }

    fn ask_launch(
        &mut self,
        peer: u64,
        launch: PendingLaunch,
        detail: String,
        log: &mut Log,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let source = launch.source.as_ref().ok_or_else(|| refused(STALE))?;
        let (title, accept) = if matches!(launch.workspace, Workspace::Create(_)) {
            (crate::mcp::COPY_APPROVAL_TITLE, "Prepare once")
        } else if launch.setup.is_some() {
            (crate::mcp::LAUNCH_APPROVAL_TITLE, "Trust setup and start once")
        } else {
            (crate::mcp::LAUNCH_APPROVAL_TITLE, "Start once")
        };
        let answers = [("once".into(), accept.into()), ("no".into(), "Decline".into())];
        let request = NewRequest {
            thread_id: &source.thread,
            turn_number: source.caller.turn,
            act: None,
            subagent: None,
            kind: "other",
            title,
            detail: Some(&detail),
            path: None,
            answers: &answers,
            questions: &[],
        };
        let event = self
            .record()
            .request_waits(&request, RequestTarget::Bridge(peer), log)
            .map_err(|(code, message)| error_outcome(code, message))?;
        self.mcp
            .confirmations
            .insert(peer, Confirmation::Launch(Box::new(launch)));
        Ok(RequestOutcome {
            broadcasts: vec![event],
            ..Default::default()
        })
    }

    fn select_launch(&mut self, peer: u64, mut launch: PendingLaunch, log: &mut Log) -> RequestOutcome {
        let Stage::Selecting(deadline) = launch.stage else {
            return refused(CHANGED);
        };
        let Some(selection) = &mut launch.selection else {
            return refused(CHANGED);
        };
        let result = if Instant::now() >= deadline {
            Poll::Ready(Err(refused(
                "The harness check timed out. Check list_harnesses and try again.",
            )))
        } else if let Some(err) = launch
            .source
            .as_ref()
            .and_then(|source| source.needs_approval(self).err())
        {
            Poll::Ready(Err(err))
        } else if self.project_revision() != launch.revision {
            Poll::Ready(Err(refused(CHANGED)))
        } else {
            selection.advance(
                self,
                peer,
                &launch.args,
                launch.workspace.cwd(&launch.destination),
                &launch.destination.defaults(),
                log,
            )
        };
        if result.is_ready() {
            self.cancel_catalog_lookup(peer);
        }
        match result {
            Poll::Ready(Ok(())) => {
                launch.stage = Stage::Ready;
                self.check_launch(peer, launch)
            }
            Poll::Ready(Err(outcome)) => outcome,
            Poll::Pending => {
                self.mcp.launches.insert(peer, launch);
                RequestOutcome::default()
            }
        }
    }

    pub(in super::super) fn next_launch_check(&self) -> Option<Duration> {
        self.mcp
            .launches
            .values()
            .filter_map(|launch| match launch.stage {
                Stage::Selecting(deadline) => Some(deadline.saturating_duration_since(Instant::now())),
                _ => None,
            })
            .min()
    }

    pub(in super::super) fn advance_launches(&mut self, log: &mut Log, replies: &mut Vec<PeerReply>) {
        let checking: Vec<_> = self
            .mcp
            .launches
            .extract_if(|_, launch| matches!(launch.stage, Stage::Selecting(_)))
            .collect();
        for (peer_id, launch) in checking {
            let bridge = launch.source.is_some();
            if let Some(message) = respond(self.select_launch(peer_id, launch, log), bridge).reply {
                replies.push(PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                });
            }
        }
    }

    pub(in super::super) fn launching_in_project(&self, project: &str) -> bool {
        self.mcp
            .launches
            .values()
            .any(|launch| launch.destination.project_id() == Some(project))
    }

    pub(in crate::service) fn withdraw_linked_launch(&mut self, peer: u64) {
        if self
            .mcp
            .launches
            .get(&peer)
            .is_some_and(|launch| launch.linked.is_some())
        {
            self.mcp.launches.remove(&peer);
            self.cancel_catalog_lookup(peer);
        }
    }

    pub(in super::super) fn cancel_launches(&mut self, thread: Option<&str>, turn: Option<u64>) {
        let cancelled: Vec<_> = self
            .mcp
            .launches
            .extract_if(|_, launch| {
                thread.is_none_or(|id| {
                    launch
                        .source
                        .as_ref()
                        .is_some_and(|s| s.thread == id && turn.is_none_or(|turn| turn == s.caller.turn))
                        || (turn.is_none() && launch.setup.as_ref().is_some_and(|s| s.thread == id))
                })
            })
            .collect();
        for (peer_id, launch) in cancelled {
            self.forget_project_check(peer_id);
            self.cancel_catalog_lookup(peer_id);
            self.cancel_launch_copy(peer_id);
            if launch.linked.is_some() {
                self.stop_linked_call(peer_id);
                continue;
            }
            let reason = if let Some(setup) = launch.setup {
                setup.stop(self);
                "The launch was stopped. The copy is kept. Check its contents before continuing."
            } else {
                "The launch was stopped before it began."
            };
            if let Some(message) = respond(refused(reason), launch.source.is_some()).reply {
                self.reply_later(PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::PeerProcess;
    use crate::factory::ProductionHarnessFactory;
    use crate::harness::HarnessConfig;
    use crate::service::decode::{MainCaller, MainProof};
    use crate::service::instances::{CopyCompletion, ProjectCheck};
    use crate::service::wire;
    use crate::store::Store;
    use crowbar_protocol::lever::{CopyStart, CreateProjectCopy, HarnessKind, LaunchWorkspace, ProjectDelegation};
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    struct Fixture {
        dir: PathBuf,
        root: PathBuf,
        db_path: PathBuf,
        service: Service,
        log: Log,
        person: PeerProcess,
        project: String,
        idle_fds: usize,
    }

    impl Fixture {
        fn new(name: &str, restrict_root: bool) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "crowbar-lever-launch-{name}-{}-{}",
                std::process::id(),
                crate::sys::random_hex(6)
            ));
            let root = dir.join("root");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("text"), "original").unwrap();
            let db_path = dir.join("lever.sqlite");
            let store = Store::open(&db_path, wire::unix_now()).unwrap();
            let mut service = Service::new(
                store,
                Some(HarnessConfig {
                    id: "fake".into(),
                    name: "Fake".into(),
                    program: "fake-harness".into(),
                    args: Vec::new(),
                    env: Vec::new(),
                    watch_paths: Vec::new(),
                    kind: HarnessKind::Acp,
                }),
                Box::new(ProductionHarnessFactory),
                None,
                None,
                dir.join("tool.sock"),
                Duration::from_secs(1),
                Duration::from_secs(1),
                Duration::from_secs(1),
                Duration::from_secs(1),
            );
            if restrict_root {
                let mut cfg = service.instances.settings().clone();
                cfg.project_delegation.push(ProjectDelegation {
                    folder: root.to_string_lossy().into_owned(),
                    allowed: BTreeSet::new(),
                });
                service.instances.save_settings(cfg).unwrap();
            }
            let mut log = Log::open(dir.join("lever.log")).unwrap();
            let pid = std::process::id();
            let person = PeerProcess {
                pid,
                start_time: crate::sys::start_time(pid),
            };
            let idle_fds = service.wait_poll_fds().len();
            let open = serde_json::json!({"op":"open-project","path":root});
            assert!(
                service
                    .handle_request_from(1, true, false, Some(person), &open, &mut log)
                    .reply
                    .is_none()
            );
            let deadline = Instant::now() + Duration::from_secs(20);
            let project = loop {
                let effects = service.on_wake(&mut log);
                if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == 1) {
                    assert_eq!(reply.message["reply"], "project-saved", "{}", reply.message);
                    break reply.message["project"].as_str().unwrap().to_owned();
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            };
            Self {
                dir,
                root,
                db_path,
                service,
                log,
                person,
                project,
                idle_fds,
            }
        }

        fn set_default_workspace(&self, choice: &str) {
            let db = rusqlite::Connection::open(&self.db_path).unwrap();
            db.execute(
                "UPDATE projects SET default_workspace=?1 WHERE id=?2",
                [choice, self.project.as_str()],
            )
            .unwrap();
        }

        fn counts(&self) -> (i64, i64) {
            let db = rusqlite::Connection::open(&self.db_path).unwrap();
            db.query_row(
                "SELECT (SELECT count(*) FROM project_copies), (SELECT count(*) FROM threads)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        }

        fn launch_args(&self, workspace: Option<LaunchWorkspace>, key: &str) -> LaunchThread {
            LaunchThread {
                project: Some(self.project.clone()),
                cwd: None,
                create_folder: false,
                plain_talk: false,
                workspace,
                title: None,
                message: None,
                has_quotes: false,
                instance: None,
                model: None,
                effort: None,
                switches: Default::default(),
                no_default_switches: false,
                mode: None,
                request_id: Some(key.into()),
            }
        }

        fn fake_source(&self, thread: &str) -> Source {
            Source {
                thread: thread.into(),
                caller: Box::new(MainCaller {
                    turn: 1,
                    proof: MainProof::Queued(self.person),
                    session: "main".into(),
                    auth: "auth".into(),
                    token: "tok".into(),
                    arrived: std::time::Instant::now(),
                }),
                identity: None,
                cwd: self.root.to_string_lossy().into_owned(),
                mode: "ask-first".into(),
            }
        }

        fn pending_launch(
            &self,
            args: LaunchThread,
            source: Option<Source>,
            workspace: Workspace,
            stage: Stage,
        ) -> PendingLaunch {
            let Ok(destination) = Destination::resolve(&self.service, &args, None) else {
                panic!("resolve test launch destination");
            };
            let revision = self.service.project_revision();
            PendingLaunch {
                linked: None,
                args,
                source,
                destination,
                workspace,
                revision,
                selection: None,
                setup: None,
                stage,
            }
        }

        fn copy_request(&self, key: &str) -> CreateProjectCopy {
            CreateProjectCopy {
                project: self.project.clone(),
                key: key.into(),
                folder: Some(self.root.to_string_lossy().into_owned()),
                start: CopyStart::Current,
                branch: None,
                exclude: Vec::new(),
                compare_with: None,
            }
        }

        fn drain_to_idle(&mut self) -> Vec<crate::service::PeerReply> {
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut replies = Vec::new();
            while self.service.wait_poll_fds().len() > self.idle_fds {
                replies.extend(self.service.on_wake(&mut self.log).replies);
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            replies.extend(self.service.on_wake(&mut self.log).replies);
            replies
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.service.handle_request_from(
                99,
                true,
                false,
                Some(self.person),
                &serde_json::json!({"op":"stop-all"}),
                &mut self.log,
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            while self.service.wait_poll_fds().len() > self.idle_fds && Instant::now() < deadline {
                let _ = self.service.on_wake(&mut self.log);
                std::thread::sleep(Duration::from_millis(1));
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn stopping_a_caller_discards_its_launch_check_even_if_the_peer_stays_connected() {
        let mut fx = Fixture::new("stop-caller", false);
        let pending = fx.pending_launch(
            fx.launch_args(Some(LaunchWorkspace::Copy(Box::default())), "stop-caller"),
            Some(fx.fake_source("t-caller")),
            Workspace::Create(Box::new(fx.copy_request("launch-stopcaller"))),
            Stage::Opening,
        );
        assert!(fx.service.check_launch(1, pending).reply.is_none());
        assert_eq!(fx.service.project_check_fds().count(), 1);
        fx.service.cancel_launches(Some("t-caller"), Some(1));
        assert!(!fx.service.mcp.launches.contains_key(&1));
        let deadline = Instant::now() + Duration::from_secs(20);
        while fx.service.project_check_fds().next().is_some() {
            assert!(fx.service.checked_projects().is_empty());
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn explicit_cancel_forgets_registered_checks_and_rejects_conflicting_opening_launches() {
        let mut fx = Fixture::new("cancel-opening", false);
        let args = fx.launch_args(Some(LaunchWorkspace::Copy(Box::default())), "race-cancel");
        let mut mismatched = args.clone();
        mismatched.title = Some("Different".into());

        assert!(fx.service.handle_launch(1, args.clone(), None).reply.is_none());
        let deadline = Instant::now() + Duration::from_secs(20);
        let (f1, r1) = loop {
            let mut ready = fx.service.checked_projects();
            if let Some(idx) = ready.iter().position(|(peer, _, _)| *peer == Some(1)) {
                let (_, check, result) = ready.remove(idx);
                if let ProjectCheck::Launch { folders, .. } = check {
                    break (folders, result);
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };

        assert!(fx.service.handle_launch(2, args.clone(), None).reply.is_none());
        let mismatch_reply = fx.service.handle_launch(5, mismatched.clone(), None).reply.unwrap();
        assert_eq!(
            serde_json::to_value(&mismatch_reply).unwrap()["code"],
            "invalid-request"
        );

        let peer2_fd = *fx.service.project_check_fds().collect::<Vec<_>>().last().unwrap();
        let mut pfd = [libc::pollfd {
            fd: peer2_fd,
            events: libc::POLLIN,
            revents: 0,
        }];
        assert_eq!(crate::sys::poll(&mut pfd, 20_000).unwrap(), 1);

        assert!(fx.service.checked_launch(1, &f1, &r1, &mut fx.log).reply.is_none());

        let conflict = fx.pending_launch(
            mismatched,
            None,
            Workspace::Create(Box::new(fx.copy_request("launch-conflict123456"))),
            Stage::Opening,
        );
        fx.service.mcp.launches.insert(6, conflict);

        let cancel = serde_json::json!({"op":"cancel-project-copy","project":fx.project,"key":"race-cancel"});
        let cancelled = fx
            .service
            .handle_request_from(3, true, false, Some(fx.person), &cancel, &mut fx.log)
            .reply
            .unwrap();
        assert_eq!(cancelled["reply"], "ok", "{cancelled}");
        assert!(fx.service.checked_projects().is_empty());

        let replies = fx.drain_to_idle();
        assert_eq!(replies.len(), 3);
        assert_eq!(
            replies.iter().find(|r| r.peer_id == 1).unwrap().message["code"],
            "cancelled"
        );
        assert_eq!(
            replies.iter().find(|r| r.peer_id == 2).unwrap().message["code"],
            "cancelled"
        );
        assert_eq!(
            replies.iter().find(|r| r.peer_id == 6).unwrap().message["code"],
            "invalid-request"
        );
        assert_eq!(fx.counts(), (0, 0));
    }

    #[test]
    fn retry_arriving_during_replacement_folder_check_never_switches_to_root_default() {
        let mut fx = Fixture::new("replacement-root", false);
        fx.set_default_workspace("copy");
        let args = fx.launch_args(None, "replace-copy");

        assert!(fx.service.handle_launch(1, args.clone(), None).reply.is_none());
        let deadline = Instant::now() + Duration::from_secs(20);
        while fx.service.pending_copy_keys(&fx.project).is_empty() {
            assert!(fx.service.on_wake(&mut fx.log).replies.is_empty());
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }

        fx.set_default_workspace("root");
        fx.service.on_peer_gone(1);
        assert!(fx.service.handle_launch(2, args.clone(), None).reply.is_none());

        let deadline = Instant::now() + Duration::from_secs(20);
        while !fx.service.pending_copy_keys(&fx.project).is_empty() {
            for completion in fx.service.advance_copies(&mut fx.log) {
                if let CopyCompletion::RetryLaunch(peer) = completion {
                    assert!(fx.service.retry_launch_after_copy(peer).reply.is_none());
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }

        assert!(fx.service.handle_launch(3, args.clone(), None).reply.is_none());

        let mut checks = std::collections::HashMap::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while checks.len() < 2 {
            for (peer, check, result) in fx.service.checked_projects() {
                if let (Some(peer), ProjectCheck::Launch { folders, .. }) = (peer, check) {
                    checks.insert(peer, (folders, result));
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }

        let (f3, r3) = checks.remove(&3).unwrap();
        assert!(fx.service.checked_launch(3, &f3, &r3, &mut fx.log).reply.is_none());
        assert!(!fx.service.pending_copy_keys(&fx.project).is_empty());

        let (f2, r2) = checks.remove(&2).unwrap();
        assert!(fx.service.checked_launch(2, &f2, &r2, &mut fx.log).reply.is_none());

        assert_eq!(fx.counts(), (0, 0));
    }

    #[test]
    fn agent_confirmations_and_prepare_approved_preserve_copy_intent_and_respect_explicit_cancel() {
        let mut fx = Fixture::new("agent-approval-cancel", false);
        fx.set_default_workspace("copy");
        let args = fx.launch_args(None, "agent-copy");
        let mut mismatched = args.clone();
        mismatched.title = Some("Conflict".into());

        let confirm_launch = fx.pending_launch(
            args.clone(),
            Some(fx.fake_source("t-caller")),
            Workspace::Create(Box::new(fx.copy_request("launch-confirm123456"))),
            Stage::Opening,
        );
        fx.service
            .mcp
            .confirmations
            .insert(20, Confirmation::Launch(Box::new(confirm_launch)));

        fx.set_default_workspace("root");
        let root_peer = fx.pending_launch(
            args.clone(),
            Some(fx.fake_source("t-caller")),
            Workspace::Root(fx.root.to_string_lossy().into_owned()),
            Stage::Selecting(Instant::now() + Duration::from_secs(30)),
        );
        fx.service.mcp.launches.insert(19, root_peer);

        let mut arriving = fx.pending_launch(
            args.clone(),
            Some(fx.fake_source("t-caller")),
            Workspace::Root(fx.root.to_string_lossy().into_owned()),
            Stage::Opening,
        );
        assert!(fx.service.sync_pending_copy(&mut arriving).is_ok());
        assert!(matches!(arriving.workspace, Workspace::Create(_)));

        let mut conflicting = fx.pending_launch(
            mismatched,
            Some(fx.fake_source("t-caller")),
            Workspace::Root(fx.root.to_string_lossy().into_owned()),
            Stage::Opening,
        );
        let Err(conflict_err) = fx.service.sync_pending_copy(&mut conflicting) else {
            panic!("expected conflicting launch error");
        };
        assert_eq!(
            serde_json::to_value(conflict_err.reply.unwrap()).unwrap()["code"],
            "invalid-request"
        );

        let now = wire::unix_now();
        let db = rusqlite::Connection::open(&fx.db_path).unwrap();
        db.execute(
            "INSERT INTO threads (id, harness_instance, harness_name, mode, title, cwd, created_at, updated_at) VALUES ('t-caller', 'opencode', 'OpenCode', 'ask-first', 'Caller', ?1, ?2, ?2)",
            rusqlite::params![fx.root.to_string_lossy().as_ref(), now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns (thread_id, turn_number, message, state, created_at) VALUES ('t-caller', 1, 'Hi', 'working', ?1)",
            [now],
        )
        .unwrap();
        let answers = [("once".into(), "Prepare once".into()), ("no".into(), "Decline".into())];
        let req = NewRequest {
            thread_id: "t-caller",
            turn_number: 1,
            act: None,
            subagent: None,
            kind: "other",
            title: crate::mcp::COPY_APPROVAL_TITLE,
            detail: Some("Prepare a copy"),
            path: None,
            answers: &answers,
            questions: &[],
        };
        assert!(
            fx.service
                .record()
                .request_waits(&req, RequestTarget::Bridge(20), &mut fx.log)
                .is_ok()
        );

        let opening_retry = fx.pending_launch(
            args.clone(),
            Some(fx.fake_source("t-caller")),
            Workspace::Create(Box::new(fx.copy_request("launch-opening123456"))),
            Stage::Opening,
        );
        let approved_retry = fx.pending_launch(
            args.clone(),
            Some(fx.fake_source("t-caller")),
            Workspace::Create(Box::new(fx.copy_request("launch-approved12345"))),
            Stage::PrepareApproved,
        );
        fx.service.mcp.launches.insert(21, opening_retry);
        fx.service.mcp.launches.insert(22, approved_retry);

        let intent = CopyLaunch {
            caller: Some("t-caller".into()),
            request: args,
        };
        let copy_req = fx.copy_request("launch-agentkey123456");
        assert!(
            fx.service
                .create_project_copy(10, copy_req, Some(intent))
                .reply
                .is_none()
        );
        let key = fx.service.pending_copy_keys(&fx.project)[0].to_owned();

        let cancel = serde_json::json!({"op":"cancel-project-copy","project":fx.project,"key":key});
        let outcome = fx
            .service
            .handle_request_from(3, true, false, Some(fx.person), &cancel, &mut fx.log);
        assert_eq!(outcome.reply.unwrap()["reply"], "ok");
        assert!(
            outcome
                .broadcasts
                .iter()
                .any(|b| b.message["event"] == "request" && b.message["state"] == "withdrawn"),
            "{:?}",
            outcome.broadcasts.iter().map(|b| &b.message).collect::<Vec<_>>()
        );
        assert!(fx.service.mcp.launches.is_empty());
        assert!(fx.service.mcp.confirmations.is_empty());

        let replies = fx.drain_to_idle();
        assert_eq!(replies.len(), 4);
        for peer in [19, 20, 21, 22] {
            let reply = &replies.iter().find(|r| r.peer_id == peer).unwrap().message;
            assert_eq!(reply["reply"], "mcp-result", "peer={peer}: {reply}");
            assert_eq!(reply["ok"], false, "peer={peer}: {reply}");
        }
        assert_eq!(fx.counts(), (0, 1));
    }

    #[test]
    fn sync_pending_copy_before_verify_enforces_copy_limits_for_upgraded_root_launch() {
        let mut fx = Fixture::new("root-to-copy-limits", true);
        let now = wire::unix_now();
        let db = rusqlite::Connection::open(&fx.db_path).unwrap();
        db.execute(
            "INSERT INTO threads (id, harness_instance, harness_name, mode, title, cwd, project_id, project_state, created_at, updated_at) VALUES ('t-caller', 'opencode', 'OpenCode', 'ask-first', 'Caller', ?1, ?2, 'chosen', ?3, ?3)",
            rusqlite::params![fx.root.to_string_lossy().as_ref(), fx.project.as_str(), now],
        )
        .unwrap();

        let args = fx.launch_args(None, "limit-check");
        let peer_copy = fx.pending_launch(
            args.clone(),
            Some(fx.fake_source("t-caller")),
            Workspace::Create(Box::new(fx.copy_request("launch-peercopy123456"))),
            Stage::Opening,
        );
        fx.service.mcp.launches.insert(30, peer_copy);

        let mut root_launch = fx.pending_launch(
            args,
            Some(fx.fake_source("t-caller")),
            Workspace::Root(fx.root.to_string_lossy().into_owned()),
            Stage::Opening,
        );
        let folders = fx.service.folder_rules(fx.root.to_string_lossy().into_owned());
        let check = ProjectCheck::Launch {
            require_images: false,
            source: Some(LaunchCallerFolder {
                thread: "t-caller".into(),
                cwd: fx.root.clone(),
                process: None,
                copy: None,
            }),
            copy: None,
            folders,
        };
        assert!(fx.service.check_project_folders(31, check).reply.is_none());
        let deadline = Instant::now() + Duration::from_secs(20);
        let (folders, result) = loop {
            let mut ready = fx.service.checked_projects();
            if let Some(idx) = ready.iter().position(|(peer, _, _)| *peer == Some(31)) {
                let (_, check, result) = ready.remove(idx);
                if let ProjectCheck::Launch { folders, .. } = check {
                    break (folders, result);
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };

        let Err(err) = fx.service.verify_checked_launch(&mut root_launch, &folders, &result) else {
            panic!("expected copy delegation limit refusal");
        };
        assert!(matches!(root_launch.workspace, Workspace::Create(_)));
        let val = serde_json::to_value(err.reply.unwrap()).unwrap();
        assert_eq!(val["code"], "refused");
        assert!(
            val["message"]
                .as_str()
                .unwrap()
                .contains("cannot prepare a copy under this folder's limits"),
            "{val}"
        );
    }
}
