mod request;

use super::super::catalog::{LaunchChoice, LaunchSelection};
use super::super::decode::MainCaller;
use super::super::instances::{ProjectCheck, ProjectResult, ReviewFolders};
use super::super::turns::RequestTarget;
use super::{
    Confirmation, ErrorCode, Log, McpCall, PeerReply, RequestOutcome, Service, WireReply, error_outcome, mcp_result,
};
use crate::project::FolderFingerprint;
use crate::store::{LaunchProject, LaunchRecord, NewRequest};
use crowbar_protocol::lever::{AccessMode, LaunchThread, WriteScope};
use std::task::Poll;
use std::time::{Duration, Instant};

const STALE: &str = "Launching a thread requires the live main session and its current access.";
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

pub(in super::super) struct Source {
    thread: String,
    caller: Box<MainCaller>,
    identity: Option<FolderFingerprint>,
    cwd: String,
    mode: String,
}

impl Source {
    fn needs_approval(&self, service: &Service) -> Result<bool, RequestOutcome> {
        let stale = || error_outcome(ErrorCode::Unauthorized, STALE);
        let thread = &self.thread;
        if !self.caller.valid(service, thread)
            || service.history_caller(
                thread,
                &self.caller.auth,
                &self.caller.token,
                &self.caller.session,
                false,
            ) != Some((self.caller.turn, None))
            || service.recorded().agent_history_access(thread, thread).is_none()
        {
            return Err(stale());
        }
        let active = service.turns.working_turn(thread).ok_or_else(stale)?;
        let harness = service.thread_harness(thread).ok_or_else(stale)?;
        let slot = service.review_parent_slot(thread).ok_or_else(stale)?;
        let session = &self.caller.session;
        if active.mode != self.mode
            || active.cwd != self.cwd
            || harness.session_current_mode(session) != Some(self.mode.as_str())
            || service
                .recorded()
                .meta(thread)
                .ok()
                .flatten()
                .is_none_or(|m| m.mode != self.mode)
            || service.session_disputed(slot, session)
            || service.session_owned_or_loading_elsewhere(slot, thread, session)
            || !service.task_session_available(slot, thread, session)
        {
            return Err(stale());
        }
        if self.identity.is_none()
            && harness.review_process_cwd().is_none()
            && service
                .recorded()
                .stored_project(thread, &self.cwd)
                .map_err(request::project_error)?
                .is_some()
        {
            return Err(refused(
                "The calling session started before its project folder was checked. Try again in the next turn.",
            ));
        }
        let access = AccessMode::parse(&self.mode);
        if self.mode == "plan" || harness.is_planning() || access.is_some_and(|m| m.writes == WriteScope::ReadOnly) {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "Plan and read-only sessions cannot launch threads.",
            ));
        }
        match self.mode.as_str() {
            "ask-first" | "accept-edits" | "auto" => Ok(true),
            "full-access" => Ok(harness.bridge_requires_confirmation() == Some(true)),
            "unrestricted" if harness.bridge_requires_confirmation() == Some(false) => Ok(false),
            _ if access.is_some() => Ok(true),
            _ => Err(stale()),
        }
    }
}

#[derive(PartialEq, Eq)]
struct Destination {
    cwd: String,
    project: Option<LaunchProject>,
}

enum Stage {
    Opening,
    Selecting(Instant),
    Ready,
    Approved,
}

pub(super) struct PendingLaunch {
    args: LaunchThread,
    source: Option<Source>,
    destination: Destination,
    revision: u64,
    selection: Option<LaunchSelection>,
    stage: Stage,
}

impl PendingLaunch {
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
            || !service.review_settings_current(self.revision)
            || folders.rules != service.project_delegation()
            || result
                .matches()
                .is_none_or(|matches| matches.len() != folders.rules.len())
            || Destination::resolve(service, &self.args, self.source.as_ref())? != self.destination
        {
            return Err(refused(CHANGED));
        }
        let Some(folder) = result.folder().filter(|f| f.cwd == self.destination.cwd) else {
            return Err(refused(CHANGED));
        };
        if self
            .destination
            .project
            .as_ref()
            .is_some_and(|p| p.folder.identity != folder.identity)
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
        let Some(caller) = self.claim_main_call(&thread, call, None) else {
            return respond(error_outcome(ErrorCode::Unauthorized, STALE), true);
        };
        let Some(active) = self.turns.working_turn(&thread) else {
            return respond(refused(STALE), true);
        };
        let source = Source {
            identity: self.session_catalog_folder(&thread),
            thread,
            caller,
            cwd: active.cwd.clone(),
            mode: active.mode.clone(),
        };
        let Some(args) = crate::mcp::parse_launch(call.arguments) else {
            return respond(
                invalid(
                    "Give only supported launch fields. Omit unused choices. Copies, scripts and shares are not supported.",
                ),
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
            let revision = self.review_folders(destination.cwd.clone()).revision;
            let launch = PendingLaunch {
                args,
                source,
                destination,
                revision,
                selection: None,
                stage: Stage::Opening,
            };
            Ok(self.check_launch(peer, launch))
        })();
        respond(result.unwrap_or_else(|err| err), bridge)
    }

    fn check_launch(&mut self, peer: u64, launch: PendingLaunch) -> RequestOutcome {
        if self.mcp.launches.len() >= MAX_LAUNCHES
            || self.mcp.launches.contains_key(&peer)
            || self.mcp.confirmations.contains_key(&peer)
        {
            return refused("Other launches are still being checked. Try again shortly.");
        }
        let folders = self.review_folders(launch.destination.cwd.clone());
        let source = launch.source.as_ref().map(|s| {
            let process = self
                .thread_harness(&s.thread)
                .and_then(crate::harness::Harness::review_process_cwd);
            (s.cwd.clone().into(), process)
        });
        let result = self.check_project_folders(peer, ProjectCheck::Launch { source, folders });
        if result.reply.is_none() {
            self.mcp.launches.insert(peer, launch);
        }
        result
    }

    pub(super) fn approve_launch(&mut self, peer: u64, mut launch: PendingLaunch) -> RequestOutcome {
        launch.stage = Stage::Approved;
        respond(self.check_launch(peer, launch), true)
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
        let folder = result.folder().ok_or_else(|| refused(CHANGED))?;
        let destination = &launch.destination;
        let checked = result.launch_folders().ok_or_else(|| refused(CHANGED))?;
        if launch
            .selection
            .as_ref()
            .is_some_and(|selection| !selection.matches_folders(checked))
        {
            return Err(refused(CHANGED));
        }
        let source = launch.source.as_ref().map(|s| (s.thread.as_str(), s.caller.turn));
        let args = &launch.args;
        if let Some(prior) = self
            .recorded()
            .prior_launch(source.map(|(id, _)| id), args, destination.project_id(), checked)
            .map_err(request::project_error)?
        {
            return Ok(RequestOutcome {
                reply: Some(WireReply::ThreadLaunched(prior).into()),
                ..Default::default()
            });
        }
        if args.workspace.is_none() && destination.project.as_ref().is_some_and(|p| p.workspace != "root") {
            return Err(refused(
                "This project starts in a separate copy. Copies are unavailable. Choose the project folder explicitly to use it.",
            ));
        }
        let allowed = folders.launch_instances(result.matches().ok_or_else(|| refused(CHANGED))?);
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
        if approval && !matches!(launch.stage, Stage::Approved) {
            let detail = destination.detail(args, &choice)?;
            let (thread_id, turn_number) = source.ok_or_else(|| refused(STALE))?;
            let answers = [("once".into(), "Start once".into()), ("no".into(), "Decline".into())];
            let request = NewRequest {
                thread_id,
                turn_number,
                act: None,
                subagent: None,
                kind: "other",
                title: crate::mcp::LAUNCH_APPROVAL_TITLE,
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
            return Ok(RequestOutcome {
                broadcasts: vec![event],
                ..Default::default()
            });
        }
        let configured_access = choice.configured_access;
        let project_baseline = choice.project_baseline.clone();
        let receipt = destination.receipt(args, choice)?;
        let record = LaunchRecord {
            configured_access,
            project_baseline: project_baseline.as_deref(),
            request: args,
            source,
            folders: checked,
            receipt: &receipt,
        };
        Ok(self.start_independent_thread(record, folders.revision, log))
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
        } else if !self.review_settings_current(launch.revision) {
            Poll::Ready(Err(refused(CHANGED)))
        } else {
            selection.advance(
                self,
                peer,
                &launch.args,
                &launch.destination.cwd,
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

    pub(in super::super) fn cancel_launches(&mut self) {
        for (peer_id, launch) in std::mem::take(&mut self.mcp.launches) {
            self.cancel_catalog_lookup(peer_id);
            if let Some(message) = respond(
                refused("The launch was stopped before it began."),
                launch.source.is_some(),
            )
            .reply
            {
                self.reply_later(PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                });
            }
        }
    }
}
