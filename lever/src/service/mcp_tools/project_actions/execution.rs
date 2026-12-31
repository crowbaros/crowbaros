use super::{
    Caller, CheckedActions, Operation, Plan, RequestOutcome, Service, UNAVAILABLE, WireReply, invalid, mcp_result,
    project_error, refused, respond,
};
use super::{PendingProjectAction, label, selected_project, stale};
use crate::actions::project::{Printed, Script};
use crate::service::thread_access::acts_freely;
use crate::service::wire::{
    Broadcast, Effects, PROJECTS_SUBSCRIPTION, PeerReply, files_edited, goal_activity, ok_reply,
};
use crowbar_protocol::lever::{
    ActivityScript, CopyFolder, Event, GoalAttention, GoalPage, GoalState, GoalWork, IntegrationAction,
    IntegrationGoal, IntegrationNotice, ProjectCopy, ProjectScript, ProjectScriptRun, ProjectScriptStatus as Status,
    RunProjectScript,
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
    request_id: Option<String>,
    integration: Option<String>,
    goal: Option<Box<IntegrationGoal>>,
}

pub(in crate::service::mcp_tools) fn supported(mode: &str) -> bool {
    matches!(mode, "ask-first" | "accept-edits") || crate::factory::is_auto(mode) || acts_freely(mode)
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
    if request.request_id.as_ref().is_some_and(|id| !label(id, 128)) {
        return Err(invalid("Use a single-line request ID of up to 128 bytes."));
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
        (None, Caller::Main(main)) => service
            .recorded()
            .copy_for_thread(&main.thread)
            .map_err(project_error)?
            .map(|(copy, _)| copy),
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
        request_id: request.request_id.clone(),
        integration: None,
        goal: None,
    })))
}

pub(super) fn prepare_check(
    service: &Service,
    caller: &Caller,
    request: &RunProjectScript,
    point: &str,
    expected: Option<&GoalWork>,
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
    if service.pending_actions.running_in_copy(&run.destination.path) || service.mcp.integrations.writing(&run.project)
    {
        return Err(refused(
            "Wait for the project action or file changes to finish before checking this result.",
        ));
    }
    run.goal = super::integration::goals::check(service, caller, &run.project, point, expected)?;
    run.integration = Some(point.into());
    Ok(Plan::Run(run))
}

pub(in crate::service::mcp_tools) struct ActiveRun {
    caller: Caller,
    settings: u64,
    check: Option<ActiveCheck>,
}

struct ActiveCheck {
    run: String,
    destination: CopyFolder,
    thread: String,
    goal: String,
    stopping: bool,
    disconnected: bool,
}

impl ActiveRun {
    pub(in crate::service::mcp_tools) fn detach_check(&mut self) -> bool {
        let Some(check) = &mut self.check else { return false };
        check.stopping = true;
        check.disconnected = true;
        true
    }
}

fn action_goal(action: &PendingProjectAction) -> Option<&IntegrationGoal> {
    match &action.plan {
        Plan::Run(run) => run.goal.as_deref(),
        _ => action.writing_goal(),
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Preparing,
    Integrating,
}

impl Stage {
    fn owner(self, action: &PendingProjectAction) -> Option<(&str, Option<u64>)> {
        match &action.caller {
            Caller::Main(main) => Some((&main.thread, Some(main.caller.turn))),
            Caller::Person | Caller::Shell => {
                let thread = match &action.plan {
                    Plan::Run(run) => run
                        .thread
                        .as_deref()
                        .or_else(|| run.goal.as_ref().map(|g| g.thread.as_str())),
                    Plan::Integrate(plan) if matches!(self, Self::Integrating) => {
                        plan.goal.as_ref().map(|g| g.thread.as_str())
                    }
                    _ => action_goal(action).map(|g| g.thread.as_str()),
                }?;
                Some((thread, None))
            }
            Caller::Reader(_) => None,
        }
    }

    fn stopped_by(self, action: &PendingProjectAction, thread: Option<&str>, turn: Option<u64>) -> bool {
        !matches!(action.operation, Operation::List(_))
            && thread.is_none_or(|thread| {
                self.owner(action)
                    .is_some_and(|(owner, current)| owner == thread && (turn.is_none() || current == turn))
            })
    }

    fn activity(self, action: &PendingProjectAction) -> Option<(&str, ActivityScript)> {
        let (thread, _) = self.owner(action)?;
        let name = match (&action.operation, &action.plan) {
            (_, Plan::Run(run)) => &run.script.name,
            (Operation::Integrate(request, _), _) => match request.action {
                IntegrationAction::Compare { .. } => "Compare copies",
                IntegrationAction::Preview { .. } => "Preview changes",
                IntegrationAction::Apply { .. } => "Apply changes",
                IntegrationAction::History { .. } => "Read project history",
                IntegrationAction::Review { .. } => "Review changes",
                IntegrationAction::Inspect { .. } => "Inspect changes",
                IntegrationAction::Recover { .. } => "Recover changes",
                IntegrationAction::Check { .. } => "Check changes",
            },
            (Operation::Update(_), _) => "Update project",
            _ => return None,
        };
        Some((
            thread,
            ActivityScript {
                run: action.id.clone(),
                name: name.to_owned(),
                pending: matches!(self, Self::Preparing),
            },
        ))
    }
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
        if let Some(goal) = &self.goal {
            lines.push(goal.label());
            if let Some(stop) = &goal.stop_when {
                lines.push(format!("Stop when    {stop}"));
            }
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
                    self.goal.as_ref().map(|goal| goal.current_revision),
                )
            })
            .transpose()?;
        let mut script = service.project_command(
            self.project,
            self.script,
            self.source,
            self.copy,
            self.thread,
            self.setup,
        )?;
        script.run.request_id = self.request_id;
        let mut broadcasts = vec![progress(&script.run)];
        if let Some(goal) = &self.goal {
            broadcasts.push(goal_activity(
                script.run.project.clone(),
                goal.thread.clone(),
                Some(IntegrationNotice::Run(script.run.run_id.clone())),
            ));
        }
        let check_scope = self.goal.map(|goal| ActiveCheck {
            run: script.run.run_id.clone(),
            destination: self.destination,
            thread: goal.thread,
            goal: goal.goal,
            stopping: false,
            disconnected: false,
        });
        let standalone = script.run.thread_id.is_none().then(|| script.run.run_id.clone());
        if let Err(reason) = service.pending_actions.start_checked_script(peer, script, turn, check) {
            if let Some(run) = standalone {
                if service.record().save_group(&run, None).is_ok() {
                    service.cgroups.release_standalone_action(&run);
                }
            } else {
                service.release_drained_copies();
            }
            return Err(refused(reason));
        }
        service.mcp.project_runs.insert(
            peer,
            ActiveRun {
                caller,
                settings,
                check: check_scope,
            },
        );
        Ok(RequestOutcome {
            broadcasts,
            ..Default::default()
        })
    }
}

impl Service {
    pub(in crate::service) fn project_command(
        &mut self,
        project: String,
        script: ProjectScript,
        source: CopyFolder,
        copy: Option<Box<ProjectCopy>>,
        thread: Option<String>,
        setup: bool,
    ) -> Result<Script, RequestOutcome> {
        if let Some(owner) = &thread
            && self.thread_harness(owner).is_some()
            && self.cgroups.changed_project(owner, Some(&project))
        {
            return Err(refused(
                "The project changed during this turn. Wait for the turn to finish, then run the project action again.",
            ));
        }
        if thread
            .as_deref()
            .is_some_and(|owner| self.pending_actions.running_script(owner))
        {
            return Err(refused(
                "Another action is running in this thread. Wait for it to finish or stop it.",
            ));
        }
        self.confirm_group_vacancies();
        let run_id = format!("a-{}", crate::sys::random_hex(12));
        let budget = self.project_budgets().map(|budgets| budgets.for_project(&project));
        let group = self
            .cgroups
            .action_dir(
                &project,
                thread.as_deref(),
                &run_id,
                copy.as_ref().map(|copy| copy.id.as_str()),
                budget,
            )
            .ok_or_else(|| {
                refused("The action needs a control group. Check that Lever can create one and try again.")
            })?;
        if self.record_group(thread.as_deref().unwrap_or(&run_id)).is_err() {
            drop(group);
            if let Some(owner) = &thread {
                self.cgroups.release_action_copy(owner);
            } else {
                self.cgroups.release_standalone_action(&run_id);
            }
            return Err(refused("Could not save this action’s control group. No command ran."));
        }
        let destination = copy.as_ref().map_or(&source, |copy| &copy.working);
        let display = thread
            .as_deref()
            .and_then(|thread| self.fulcrum.thread_socket_path(thread));
        let run = ProjectScriptRun {
            run_id,
            request_id: None,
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

    pub(in crate::service::mcp_tools) fn action_uses_copy(&self, copy: &ProjectCopy) -> bool {
        self.pending_actions.running_in_copy(&copy.working.path)
            || self.cgroups.action_uses_copy(&copy.project, &copy.id)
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

    fn integration_goals(&self) -> impl Iterator<Item = (&str, &str)> {
        self.mcp
            .integrations
            .writing_goals()
            .chain(self.mcp.project_actions.values().filter_map(action_goal))
            .map(|goal| (goal.thread.as_str(), goal.goal.as_str()))
            .chain(self.mcp.project_runs.values().filter_map(|active| {
                active
                    .check
                    .as_ref()
                    .filter(|check| !check.stopping)
                    .map(|check| (check.thread.as_str(), check.goal.as_str()))
            }))
    }

    pub(in crate::service) fn integration_scope(&self, page: &mut GoalPage) {
        if page.goal.is_some() {
            return;
        }
        for (_, id) in self.integration_goals().filter(|(thread, _)| *thread == page.thread) {
            if let Some(goal) = page
                .goals
                .iter_mut()
                .find(|goal| goal.goal == id && goal.state == GoalState::Open)
            {
                goal.scope.get_or_insert_default().project_actions += 1;
                if let Some(status) = page.status.get_mut(id)
                    && status.kind != GoalAttention::Decision
                {
                    status.kind = GoalAttention::Underway;
                    status.next = "Review the project action or stop this goal.".into();
                }
            }
        }
    }

    pub(in crate::service) fn integrating_goal(&self, thread: &str) -> bool {
        self.integration_goals().any(|(owner, _)| owner == thread)
    }

    pub(in crate::service) fn project_action_before_start(&self, thread: &str) -> bool {
        self.pending_actions.has_initial_script(thread)
            || self.mcp.project_actions.values().any(|action| {
                matches!(action.caller, Caller::Person)
                    && matches!(&action.plan, Plan::Run(run) if run.thread.as_deref() == Some(thread))
            })
    }

    pub(in crate::service) fn stop_goal_actions(&mut self, thread: &str, goal: &str) {
        self.stop_integration_checks(thread, Some(goal));
        self.withdraw_project_actions(|action| {
            action_goal(action).is_some_and(|link| link.thread == thread && link.goal == goal)
        });
    }

    pub(in crate::service) fn activity_scripts(&self) -> impl Iterator<Item = (&str, ActivityScript)> {
        let approvals = self.mcp.confirmations.values().filter_map(|request| match request {
            super::Confirmation::Project(action) => Some(action.as_ref()),
            _ => None,
        });
        let preparing = self
            .mcp
            .project_actions
            .values()
            .chain(approvals)
            .filter_map(|action| Stage::Preparing.activity(action));
        let integrating = self
            .mcp
            .integrations
            .cancellable()
            .filter_map(|action| Stage::Integrating.activity(action));
        let running = self.pending_actions.active_scripts().filter_map(|(peer, run)| {
            let thread = run.thread_id.as_deref().or_else(|| {
                let check = self.mcp.project_runs.get(&peer)?.check.as_ref()?;
                (check.run == run.run_id).then_some(check.thread.as_str())
            })?;
            Some((
                thread,
                ActivityScript {
                    run: run.run_id.clone(),
                    name: run.name.clone(),
                    pending: false,
                },
            ))
        });
        preparing.chain(integrating).chain(running)
    }

    fn stop_integration_checks(&mut self, thread: &str, goal: Option<&str>) {
        for check in self
            .mcp
            .project_runs
            .values_mut()
            .filter_map(|active| active.check.as_mut())
        {
            if check.thread == thread && goal.is_none_or(|id| id == check.goal) {
                check.stopping |= self.pending_actions.cancel_script(&check.run);
            }
        }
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
        self.mcp
            .integrations
            .cancel(|action| Stage::Integrating.stopped_by(action, thread, turn));
        if thread.is_none() {
            self.pending_actions.cancel_scripts();
        } else if turn.is_none()
            && let Some(thread) = thread
        {
            self.stop_integration_checks(thread, None);
        }
        self.withdraw_project_actions(|action| Stage::Preparing.stopped_by(action, thread, turn));
    }

    fn withdraw_project_actions(&mut self, withdraw: impl Fn(&PendingProjectAction) -> bool) {
        let pending: Vec<_> = self
            .mcp
            .project_actions
            .extract_if(|_, action| withdraw(action))
            .collect();
        for (peer_id, action) in pending {
            self.forget_project_check(peer_id);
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
            if run.status.finished() {
                if run.thread_id.is_some() {
                    self.release_drained_copies();
                } else if self.cgroups.action_ended(&run.project, &run.run_id)
                    && self.record().save_group(&run.run_id, None).is_ok()
                {
                    self.cgroups.release_standalone_action(&run.run_id);
                }
                effects.broadcasts.push(files_edited(
                    run.thread_id.clone(),
                    Some(IntegrationNotice::Run(run.run_id.clone())),
                ));
            }
            let Some(active) = self.mcp.project_runs.get(&peer_id) else {
                if run.setup {
                    setup.push((peer_id, run, printed));
                }
                continue;
            };
            let disconnected = active.check.as_ref().is_some_and(|check| check.disconnected);
            let bridge = !disconnected && active.caller.thread().is_some();
            let stale = bridge
                && (active.settings != self.project_revision()
                    || active.caller.needs_approval(self).is_err()
                    || active.caller.owner(self).ok().flatten().as_ref() != Some(&run.project));
            if !run.status.finished() && (!stale || active.check.is_some()) {
                if stale {
                    self.pending_actions.cancel_script(&run.run_id);
                }
                continue;
            }
            if let Some(check) = self.mcp.project_runs.remove(&peer_id).and_then(|active| active.check)
                && self.recorded().is_goal_conversation(&check.thread)
            {
                self.turns.published_goal_result(&check.destination);
                effects.broadcasts.push(goal_activity(
                    run.project.clone(),
                    check.thread,
                    Some(IntegrationNotice::Run(check.run)),
                ));
            }
            if disconnected {
                continue;
            }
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
