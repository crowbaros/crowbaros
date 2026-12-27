use super::{
    Caller, CheckedActions, Operation, Plan, RequestOutcome, Service, UNAVAILABLE, WireReply, invalid, mcp_result,
    project_error, refused, respond,
};
use super::{label, selected_project, stale};
use crate::actions::project::{Printed, Script};
use crate::service::thread_access::acts_freely;
use crate::service::wire::{Broadcast, Effects, PROJECTS_SUBSCRIPTION, PeerReply, ok_reply};
use crowbar_protocol::lever::{
    CopyFolder, Event, ProjectCopy, ProjectScript, ProjectScriptRun, ProjectScriptStatus as Status, RunProjectScript,
};

const MODE: &str =
    "A project command cannot keep this session’s restrictions. Run the named action from the project menu.";
const TRUST: &str = "Review the saved setup command and trust this exact managed copy before running setup.";
const THREAD: &str = "Choose a new project thread in this exact folder before sending its first message.";

#[derive(PartialEq, Eq)]
pub(super) struct RunPlan {
    project: String,
    project_name: String,
    revision: String,
    script: ProjectScript,
    pub(super) source: CopyFolder,
    pub(super) destination: CopyFolder,
    pub(super) copy: Option<Box<ProjectCopy>>,
    launch_folder: Option<crate::project::FolderFingerprint>,
    thread: Option<String>,
    instance: Option<String>,
    setup: bool,
    integration: Option<String>,
}

pub(in crate::service::mcp_tools) fn supported(mode: &str) -> bool {
    matches!(mode, "ask-first" | "accept-edits" | "auto") || acts_freely(mode)
}

pub(super) fn prepare_run(
    service: &Service,
    caller: &Caller,
    request: &RunProjectScript,
) -> Result<Plan, RequestOutcome> {
    if !label(&request.script_id, 128)
        || request.thread_id.as_ref().is_some_and(|id| !label(id, 255))
        || request.copy_path.as_ref().is_some_and(|path| !label(path, 4096))
    {
        return Err(invalid("Choose a saved action and a listed destination."));
    }
    let project = selected_project(service, caller, &request.project)?;
    let revision = project.revision().map_err(project_error)?;
    if (caller.thread().is_none() || request.expected_revision.is_some())
        && request.expected_revision.as_ref() != Some(&revision)
    {
        return Err(stale(
            caller,
            "The project changed after this action was reviewed. Review its command and folder, then run it again.",
            "Check the current command and folder with list_projects and give its revision as expected_revision.",
        ));
    }
    let script = project.script(&request.script_id).map_err(project_error)?.clone();
    let source = project.root(&script).map_err(project_error)?.clone();
    let copy = match (&request.copy_path, caller) {
        (Some(path), _) => Some(Box::new(
            service
                .recorded()
                .action_copy(&project.id, path, &service.pending_copy_keys(&project.id))
                .map_err(project_error)?,
        )),
        (None, Caller::Main(main)) => service.recorded().thread_copy(&main.thread).map_err(project_error)?,
        (None, _) => None,
    };
    if let Some(copy) = &copy
        && (copy.project != project.id
            || copy.source != source
            || request
                .copy_path
                .as_ref()
                .is_some_and(|path| *path != copy.working.path))
    {
        return Err(invalid("Choose a managed copy of the action’s project folder."));
    }
    if request.setup && copy.as_ref().is_none_or(|copy| !project.trusted_setup(&script, copy)) {
        return Err(refused(TRUST));
    }
    let destination = copy.as_ref().map_or(&source, |copy| &copy.working).clone();
    let mut instance = None;
    let mut launch_folder = None;
    let thread = match caller {
        Caller::Main(main) => {
            if request.setup || request.thread_id.as_ref().is_some_and(|thread| thread != &main.thread) {
                return Err(refused(UNAVAILABLE));
            }
            if !supported(&main.mode) {
                return Err(refused(MODE));
            }
            Some(main.thread.clone())
        }
        Caller::Person | Caller::Shell => {
            if request.setup && request.thread_id.is_none() {
                return Err(refused(THREAD));
            }
            if let Some(thread) = &request.thread_id {
                let record = service.recorded();
                let meta = record.meta(thread).ok().flatten().ok_or_else(|| refused(THREAD))?;
                if meta.cwd != destination.path
                    || meta.latest_turn.is_some()
                    || meta.working_turn.is_some()
                    || meta.harness_session_id.is_some()
                    || meta.has_pending_move()
                    || record.being_deleted(thread)
                    || record.stop_pending(Some(thread))
                    || record.stop_stands(thread)
                    || record
                        .stored_project(thread, &meta.cwd)
                        .map_err(project_error)?
                        .as_ref()
                        != Some(&project.id)
                {
                    return Err(refused(THREAD));
                }
                if !supported(&meta.mode) {
                    return Err(refused(MODE));
                }
                let launch = record
                    .pending_launch_folder(thread, &meta.cwd, &meta.harness_instance, &meta.mode)
                    .ok()
                    .flatten()
                    .ok_or_else(|| refused(THREAD))?;
                if !launch.first || !launch.access_matches || record.thread_copy(thread).map_err(project_error)? != copy
                {
                    return Err(refused(THREAD));
                }
                launch_folder = Some(launch.saved);
                instance = Some(meta.harness_instance);
            }
            request.thread_id.clone()
        }
        Caller::Reader(_) => return Err(refused(UNAVAILABLE)),
    };
    Ok(Plan::Run(Box::new(RunPlan {
        project: project.id,
        project_name: project.name,
        revision,
        script,
        source,
        destination,
        copy,
        launch_folder,
        thread,
        instance,
        setup: request.setup,
        integration: None,
    })))
}

pub(super) fn prepare_check(
    service: &Service,
    caller: &Caller,
    request: &RunProjectScript,
    point: &str,
) -> Result<Plan, RequestOutcome> {
    let Plan::Run(mut run) = prepare_run(service, caller, request)? else {
        return Err(refused(UNAVAILABLE));
    };
    if !label(point, 128)
        || run.copy.is_some()
        || run.script.run_on_copy_create
        || request.expected_revision.is_none()
        || request.setup
    {
        return Err(refused(
            "Review the saved action in the original project folder before checking this result.",
        ));
    }
    if service.pending_actions.running_in_copy(&run.destination.path)
        || service.mcp.integrations.in_project(&run.project)
    {
        return Err(refused(
            "Wait for the project action or copy review to finish before checking this result.",
        ));
    }
    run.integration = Some(point.into());
    Ok(Plan::Run(run))
}

pub(in crate::service::mcp_tools) struct ActiveRun {
    caller: Caller,
    settings: u64,
}

pub(in crate::service::mcp_tools) fn progress(run: &ProjectScriptRun) -> Broadcast {
    Broadcast {
        thread_id: PROJECTS_SUBSCRIPTION.into(),
        message: Event::ProjectScript(Box::new(run.clone())).into(),
    }
}

impl RunPlan {
    pub(super) fn detail(&self) -> String {
        let mut lines = vec![
            format!("Project    {} ({})", self.project_name, self.project),
            format!("Action    {} ({})", self.script.name, self.script.id),
            format!("Project folder    {}", self.source.path),
        ];
        if let Some(copy) = &self.copy {
            lines.push(format!("Managed copy    {}", copy.id));
        }
        lines.push(format!("Run in    {}", self.destination.path));
        lines.push(format!("Command    {}", self.script.command));
        lines.push(
            "Run this shell command once. It can change files outside this folder. Setup trust stays unchanged.".into(),
        );
        lines.join("\n")
    }

    pub(super) fn start(
        self,
        service: &mut Service,
        peer: u64,
        caller: Caller,
        checked: &CheckedActions,
        settings: u64,
    ) -> Result<RequestOutcome, RequestOutcome> {
        if self.launch_folder.is_some_and(|saved| {
            checked
                .destination
                .as_ref()
                .is_none_or(|folders| saved != crate::project::FolderFingerprint::checked(folders))
        }) {
            return Err(refused(THREAD));
        }
        if let Some(instance) = &self.instance
            && checked.instances.as_ref().is_some_and(|ids| !ids.contains(instance))
        {
            return Err(refused("The selected thread cannot work in this folder."));
        }
        let turn = match &caller {
            Caller::Main(main) => Some(main.caller.turn),
            _ => None,
        };
        let check = self
            .integration
            .map(|point| {
                super::integration::check(
                    service,
                    point,
                    self.revision,
                    caller.thread().map(|(thread, _)| thread.to_owned()),
                )
            })
            .transpose()?;
        let script = service.project_command(
            self.project,
            self.script,
            self.source,
            self.copy,
            self.thread,
            self.setup,
        )?;
        let event = progress(&script.run);
        service
            .pending_actions
            .start_checked_script(peer, script, turn, check)
            .map_err(refused)?;
        service.mcp.project_runs.insert(peer, ActiveRun { caller, settings });
        Ok(RequestOutcome {
            broadcasts: vec![event],
            ..Default::default()
        })
    }
}

impl Service {
    pub(in crate::service::mcp_tools) fn project_command(
        &self,
        project: String,
        script: ProjectScript,
        source: CopyFolder,
        copy: Option<Box<ProjectCopy>>,
        thread: Option<String>,
        setup: bool,
    ) -> Result<Script, RequestOutcome> {
        let run_id = format!("a-{}", crate::sys::random_hex(12));
        let group = self
            .cgroups
            .project_action_dir(thread.as_deref().unwrap_or(&run_id))
            .ok_or_else(|| {
                refused("The action needs a control group. Check that Lever can create one and try again.")
            })?;
        let destination = copy.as_ref().map_or(&source, |copy| &copy.working);
        let display = thread
            .as_deref()
            .and_then(|thread| self.fulcrum.thread_socket_path(thread));
        let run = ProjectScriptRun {
            run_id,
            project,
            script_id: script.id,
            name: script.name,
            command: script.command,
            cwd: destination.path.clone(),
            thread_id: thread,
            setup,
            status: Status::Starting,
            elapsed_ms: 0,
            stdout: String::new(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
            stdout_omitted_bytes: 0,
            stderr_omitted_bytes: 0,
            exit_code: None,
            signal: None,
            diagnostic: None,
        };
        Ok(Script {
            run,
            destination: destination.clone(),
            source,
            group,
            wayland_display: display,
            copy,
        })
    }

    pub(in crate::service) fn untracked_project_action(&self, thread: &str) -> bool {
        !self.pending_actions.running_script(thread) && self.cgroups.project_action_running(thread)
    }

    pub(in crate::service) fn checking_project_action(&self, project: &str) -> bool {
        self.mcp.integrations.in_project(project)
            || self.mcp.project_actions.values().any(|action| match &action.plan {
                Plan::Integrate(plan) => plan.project.id == project,
                Plan::Run(run) => run.project == project,
                Plan::Edit { current, .. } => current.id == project,
                Plan::Page { .. } => false,
            })
    }

    pub(in crate::service) fn project_action_before_start(&self, thread: &str) -> bool {
        self.pending_actions.has_initial_script(thread)
            || self.mcp.project_actions.values().any(|action| {
                matches!(action.caller, Caller::Person)
                    && matches!(&action.plan, Plan::Run(run) if run.thread.as_deref() == Some(thread))
            })
    }

    pub(in crate::service) fn cancel_project_script(&self, id: &str) -> RequestOutcome {
        if self.pending_actions.cancel_script(id) {
            RequestOutcome {
                reply: Some(ok_reply()),
                ..Default::default()
            }
        } else {
            refused("This project action is no longer running. Check the last result.")
        }
    }

    pub(in crate::service) fn stop_project_actions(&mut self, thread: Option<&str>, turn: Option<u64>) {
        self.mcp.integrations.cancel(thread, turn);
        if thread.is_none() {
            self.pending_actions.cancel_scripts();
        }
        let pending: Vec<_> = self
            .mcp
            .project_actions
            .extract_if(|_, action| {
                if matches!(action.operation, Operation::List(_)) {
                    return false;
                }
                let Some(thread) = thread else { return true };
                match &action.caller {
                    Caller::Main(main) => main.thread == thread && turn.is_none_or(|n| main.caller.turn == n),
                    Caller::Person | Caller::Shell => {
                        turn.is_none()
                            && matches!(&action.plan, Plan::Run(run) if run.thread.as_deref() == Some(thread))
                    }
                    Caller::Reader(_) => false,
                }
            })
            .collect();
        for (peer_id, action) in pending {
            if let Some(message) = respond(
                refused("The project action was stopped before it began."),
                action.caller.thread().is_some(),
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

    pub(in crate::service) fn advance_project_scripts(
        &mut self,
        effects: &mut Effects,
    ) -> Vec<(u64, ProjectScriptRun, Printed)> {
        let mut setup = Vec::new();
        for (peer_id, run, printed) in self.pending_actions.script_updates() {
            effects.broadcasts.push(progress(&run));
            let Some(active) = self.mcp.project_runs.get(&peer_id) else {
                if run.setup {
                    setup.push((peer_id, run, printed));
                }
                continue;
            };
            let bridge = active.caller.thread().is_some();
            let stale = bridge
                && (active.settings != self.project_revision()
                    || active.caller.needs_approval(self).is_err()
                    || active.caller.owner(self).ok().flatten().as_ref() != Some(&run.project));
            if !stale && !run.status.finished() {
                continue;
            }
            self.mcp.project_runs.remove(&peer_id);
            let message = if stale {
                self.pending_actions.cancel_script(&run.run_id);
                mcp_result(
                    false,
                    "The calling session, project or access changed, or the turn stopped.".into(),
                    None,
                )
            } else if bridge {
                let succeeded = run.status == Status::Succeeded;
                match serde_json::to_string(&printed.for_agent(run)) {
                    Ok(text) => mcp_result(succeeded, text, None),
                    Err(_) => mcp_result(false, "Could not return the action’s result.".into(), None),
                }
            } else {
                WireReply::ProjectScript(Box::new(run)).into()
            };
            effects.replies.push(PeerReply {
                peer_id,
                message,
                subscribe: None,
            });
        }
        setup
    }
}
