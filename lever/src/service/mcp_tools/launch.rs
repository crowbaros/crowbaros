mod request;
mod setup;
mod workspace;

use super::super::catalog::{LaunchChoice, LaunchSelection};
use super::super::instances::{
    CancelledCopy, LaunchCallerFolder, LaunchCopyJoin, ProjectCheck, ProjectResult, ReviewFolders,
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
        folders: &ReviewFolders,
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
            if !matches!(self.workspace, Workspace::Root)
                && (result.source_matches.len() != folders.rules.len()
                    || folders.launch_instances(&result.source_matches).is_some_and(|allowed| {
                        service
                            .review_parent_slot(&source.thread)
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
        let Some(source) = self.main_source(thread, call) else {
            return respond(error_outcome(ErrorCode::Unauthorized, STALE), true);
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
        let bridge = source.is_some();
        let result = (|| {
            if let Some(source) = source.as_ref() {
                source.needs_approval(self)?;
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
            let revision = self.review_folders(destination.cwd.clone()).revision;
            let launch = PendingLaunch {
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

    fn sync_pending_copy(&self, launch: &mut PendingLaunch) -> Result<(), RequestOutcome> {
        let Some(key) = launch.args.request_id.as_deref() else {
            return Ok(());
        };
        let caller = launch.source.as_ref().map(|s| s.thread.as_str());
        for other in self.mcp.launches.values() {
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
                && matches!(launch.workspace, Workspace::Root)
            {
                let mut fresh = (**request).clone();
                fresh.key = format!("launch-{}", crate::sys::random_hex(12));
                launch.workspace = Workspace::Create(Box::new(fresh));
            }
            return Ok(());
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
        let folders = self.review_folders(launch.workspace.cwd(&launch.destination).into());
        let source = if let Some(s) = &launch.source {
            let process = self
                .thread_harness(&s.thread)
                .and_then(crate::harness::Harness::review_process_cwd);
            let copy = match self.recorded().thread_copy(&s.thread) {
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
        let result = self.check_project_folders(peer, ProjectCheck::Launch { source, copy, folders });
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

    pub(in super::super) fn cancel_opening_copy_launches(&mut self, project: &str, cancelled: &CancelledCopy) {
        let Some(cancelled_launch) = &cancelled.launch else {
            return;
        };
        let Some(key) = cancelled_launch.request.request_id.as_deref() else {
            return;
        };
        let affected: Vec<(u64, PendingLaunch)> = self
            .mcp
            .launches
            .extract_if(|_, launch| {
                matches!(launch.stage, Stage::Opening)
                    && launch.source.as_ref().map(|s| s.thread.as_str()) == cancelled_launch.caller.as_deref()
                    && launch.args.request_id.as_deref() == Some(key)
            })
            .collect();
        for (peer_id, launch) in affected {
            self.forget_project_check(peer_id);
            let matches = launch.args == cancelled_launch.request
                && launch.destination.project_id() == Some(project)
                && cancelled.folder.as_deref() == Some(launch.destination.cwd.as_str());
            let outcome = if matches {
                request::project_error(crate::project::ProjectError::Cancelled)
            } else {
                invalid("This request ID already names a different launch. Use a new ID for new work.")
            };
            if let Some(message) = respond(outcome, launch.source.is_some()).reply {
                self.reply_later(PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                });
            }
        }
    }

    pub(in super::super) fn checked_launch(
        &mut self,
        peer: u64,
        folders: &ReviewFolders,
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
        respond(outcome, bridge)
    }

    fn finish_launch_check(
        &mut self,
        peer: u64,
        mut launch: PendingLaunch,
        folders: &ReviewFolders,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let approval = launch.approval(self)?;
        launch.verify(self, folders, result)?;
        if launch.join_copy(self, peer)? {
            self.mcp.launches.insert(peer, launch);
            return Ok(RequestOutcome::default());
        }
        self.sync_pending_copy(&mut launch)?;
        let allowed = folders.launch_instances(result.matches().ok_or_else(|| refused(CHANGED))?);
        let checked = result.launch_folders().ok_or_else(|| refused(CHANGED))?;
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
        if allowed.is_some_and(|ids| !ids.contains(&choice.instance)) {
            return Err(refused("This folder no longer allows the selected harness."));
        }
        launch.check_setup(self, &choice)?;
        if (approval || launch.setup.as_ref().is_some_and(|s| !s.trusted)) && !matches!(launch.stage, Stage::Approved) {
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
            configured_access,
            project_baseline: project_baseline.as_deref(),
            request: &launch.args,
            source,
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
        launch
            .selection
            .as_ref()
            .ok_or_else(|| refused(CHANGED))?
            .check_copy_source(self, args, &destination.defaults())?;
        if approval && !matches!(launch.stage, Stage::PrepareApproved) {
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
            .ok_or_else(storage)?;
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
            self.cancel_catalog_lookup(peer_id);
            self.cancel_launch_copy(peer_id);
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
