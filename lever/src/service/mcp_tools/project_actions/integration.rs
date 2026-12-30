pub(super) mod goals;

use super::{
    Caller, CheckedActions, McpCall, Operation, PendingProjectAction, Plan, RequestOutcome, Service, WireReply,
    invalid, label, mcp_result, project_error, refused, respond, selected_project,
};
use crate::project::ProjectError;
use crate::project::recovery::Settlement;
use crate::project::recovery::integration::{Check, Completed, Job, Plan as Selection};
use crate::service::requests::task_scope;
use crate::service::unix_now;
use crowbar_protocol::lever::{
    INTEGRATION_STALE, IntegrateCopies, IntegrationAction, IntegrationNotice, IntegrationResult, IntegrationState,
    ReviewCopies, RunProjectScript, SelectedVersion,
};
use serde::Deserialize;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const PERSON: &str =
    "Only the person can select alternatives or work outside one finished assignment. Review the copies in the drawer.";
const BUSY: &str = "Lever couldn’t finish this comparison. Check the saved results before trying again.";
const LIMIT: usize = 4;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FromTask {
    task: String,
    selected: Option<Vec<String>>,
    preview: Option<String>,
}

fn registered(service: &Service) -> Result<Vec<String>, RequestOutcome> {
    service
        .recorded()
        .registered_identities()
        .map_err(project_error)?
        .ok_or_else(|| refused(INTEGRATION_STALE))
}

pub(super) fn check(
    service: &mut Service,
    point: String,
    revision: String,
    parent: Option<String>,
    goal_revision: Option<u64>,
) -> Result<Check, RequestOutcome> {
    Ok(Check {
        keeper: service.recovery_keeper().ok_or_else(|| refused(BUSY))?,
        point,
        parent,
        goal_revision,
        registered: registered(service)?,
        revision,
        at: unix_now(),
        readable_at_start: None,
    })
}

fn valid(action: &IntegrationAction) -> bool {
    let copies = action.copies();
    if copies.len() > 3
        || copies
            .iter()
            .enumerate()
            .any(|(index, id)| !label(id, 128) || copies[..index].contains(id))
    {
        return false;
    }
    let hex = |text: &str, n| text.len() == n && text.bytes().all(|b| b.is_ascii_hexdigit());
    match action {
        IntegrationAction::Compare { .. } => !copies.is_empty(),
        IntegrationAction::Apply { preview, .. } if !hex(preview, 64) => false,
        IntegrationAction::Preview { selected, .. } | IntegrationAction::Apply { selected, .. } => {
            !copies.is_empty() && (1..=64).contains(&selected.len()) && selected.iter().all(|id| hex(id, 24))
        }
        IntegrationAction::History { before } => before.as_ref().is_none_or(|id| label(id, 128)),
        IntegrationAction::Review { point } | IntegrationAction::Inspect { point } => label(point, 128),
        IntegrationAction::Recover { point, preview } => label(point, 128) && hex(preview, 64),
        IntegrationAction::Check { .. } => false,
    }
}

pub(super) fn prepare(
    service: &Service,
    caller: &Caller,
    request: &IntegrateCopies,
    task: Option<&str>,
) -> Result<Plan, RequestOutcome> {
    if !valid(&request.action) {
        return Err(invalid(
            "Choose up to three copies, then up to 64 changes from their comparison.",
        ));
    }
    let project = selected_project(service, caller, &request.project)?;
    if request.action.changes_files()
        && std::iter::once(&project.primary)
            .chain(&project.folders)
            .any(|root| service.pending_actions.running_in_copy(&root.path))
    {
        return Err(refused("Wait for the project action to finish before changing files."));
    }
    let record = service.recorded();
    let parent = match caller {
        Caller::Person | Caller::Shell if task.is_none() => None,
        Caller::Main(source)
            if task.is_some()
                && request.action.copies().len() == 1
                && source.can_integrate(service)
                && source.caller.action_mode(service, &source.thread).as_ref() == Some(&source.mode)
                && !record.being_deleted(&source.thread)
                && !record.stop_pending(Some(&source.thread))
                && !service.began_as_delegate(&source.thread) =>
        {
            Some(source.thread.clone())
        }
        _ => return Err(refused(PERSON)),
    };
    let mut sources = Vec::new();
    for id in request.action.copies() {
        let target = match task {
            Some(task) => ReviewCopies::Task { task: task.into() },
            None => ReviewCopies::Copy {
                project: project.id.clone(),
                id: id.clone(),
            },
        };
        let available = match service.available_copies(target, parent.as_deref()) {
            Ok(plan) => plan,
            Err(_) if parent.is_some() => return Err(refused(PERSON)),
            Err(error) => service.revised_goal_copy(id).ok_or(error)?,
        };
        let ([row], [users]) = (available.review.copies.as_slice(), available.users.as_slice()) else {
            return Err(refused(INTEGRATION_STALE));
        };
        if row.copy.id != *id || row.copy.project != project.id || row.blocked.is_some() {
            return Err(refused(INTEGRATION_STALE));
        }
        let source = record.integration_source(&row.copy, users).map_err(project_error)?;
        if let (Some(task), Some((thread, cwd))) = (task, caller.thread())
            && (row.copy.source.path != cwd
                || source
                    .assignment
                    .as_ref()
                    .is_none_or(|a| !a.automatic || a.parent != thread || a.task != task || a.expected.is_empty()))
        {
            return Err(refused(PERSON));
        }
        sources.push(source);
    }
    let goal = goals::selection(service, &project.id, request, &sources, caller)?;
    if let Some(goal) = goal.as_deref() {
        service.bind_goal_versions(&mut sources, goal).map_err(refused)?;
        if parent.is_some() && sources.iter().any(|source| source.version.is_some()) {
            return Err(refused(PERSON));
        }
    }
    let goal_points = match (&request.action, &goal) {
        (IntegrationAction::Inspect { .. }, Some(link)) => record
            .goal_application_points(Some(&link.goal))
            .map_err(project_error)?,
        _ => Vec::new(),
    };
    Ok(Plan::Integrate(Box::new(Selection {
        goal,
        goal_points,
        project,
        sources,
        parent,
        protected: crate::guidance::project_inputs(crate::factory::ALL_HARNESS_SPECS),
        registered: registered(service)?,
    })))
}

enum Update {
    Authorize(Option<String>, mpsc::Sender<bool>),
    Finished(Box<Result<Completed, ProjectError>>),
}

struct Running {
    peer: Option<u64>,
    cancelled: Arc<AtomicBool>,
    may_have_written: bool,
    settlement: Arc<Settlement>,
    pending: PendingProjectAction,
    folders: CheckedActions,
    wake: UnixStream,
    worker: std::thread::JoinHandle<()>,
    updates: mpsc::Receiver<Update>,
}

impl Running {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn applies_choice(&self, matches: impl Fn(&str, &SelectedVersion) -> bool) -> bool {
        let (Operation::Integrate(request, _), Plan::Integrate(plan)) = (&self.pending.operation, &self.pending.plan)
        else {
            return false;
        };
        request.action.changes_files()
            && plan.sources.iter().any(|source| {
                matches!((&source.thread, &source.version), (Some(child), Some(version))
                    if matches(child, &version.selection))
            })
    }

    fn authorize(&mut self, service: &mut Service, point: Option<&str>) -> bool {
        if !self.current(service) {
            return false;
        }
        let Some(point) = point else {
            self.may_have_written = true;
            return true;
        };
        let Plan::Integrate(plan) = &self.pending.plan else {
            return false;
        };
        plan.goal.as_deref().is_some_and(|goal| {
            service
                .record()
                .link_goal_application(&plan.project.id, point, goal)
                .is_ok()
        })
    }

    fn current(&mut self, service: &Service) -> bool {
        self.peer.is_some()
            && !self.cancelled.load(Ordering::Acquire)
            && self.pending.integration_current(service, &self.folders)
    }

    fn answer(&mut self, service: &mut Service, result: Result<Completed, ProjectError>) -> RequestOutcome {
        let bridge = self.pending.caller.thread().is_some();
        let Completed { mut result, selected } = match result {
            Err(error) => return respond(project_error(error), bridge),
            Ok(result) => result,
        };
        if (bridge || !matches!(result, IntegrationResult::Receipt(_))) && !self.current(service) {
            let reason = if matches!(result, IntegrationResult::Receipt(_)) {
                BUSY
            } else {
                INTEGRATION_STALE
            };
            return respond(refused(reason), bridge);
        }
        if let IntegrationResult::Inspection { receipt, .. } = &mut result {
            for source in selected {
                match service.recorded().integration_later_work(&receipt.project, &source) {
                    Err(error) => return respond(project_error(error), bridge),
                    Ok(true) => continue,
                    Ok(false) => {
                        receipt.fully_selected_tasks.insert(source.copy, source.task);
                    }
                }
            }
        }
        goals::attach(service, &mut result);
        if let IntegrationResult::Inspection { receipt, .. } | IntegrationResult::Review { receipt, .. } = &result
            && receipt.goal.is_some()
        {
            service.turns.published_goal_result(&receipt.destination);
        }
        let reply = if let Some((thread, _)) = self.pending.caller.thread() {
            let Ok(value) = serde_json::to_value(&result) else {
                return respond(refused(PERSON), true);
            };
            let text = value.to_string();
            if text.len() > 64 * 1024 || !task_scope(service.secret_files(), thread, &value) {
                return respond(refused(PERSON), true);
            }
            let incomplete =
                matches!(&result, IntegrationResult::Receipt(saved) if saved.state != IntegrationState::Applied);
            mcp_result(!incomplete, text, None)
        } else {
            WireReply::CopyIntegration(Box::new(result)).into()
        };
        RequestOutcome {
            reply: Some(reply),
            ..Default::default()
        }
    }
}

struct Inspection {
    peer: u64,
    pending: PendingProjectAction,
    folders: CheckedActions,
}

#[derive(Default)]
pub(in crate::service::mcp_tools) struct Integrations {
    running: Vec<Running>,
    waiting: VecDeque<Inspection>,
    #[cfg(feature = "test-support")]
    release_on_shutdown: Option<Box<dyn FnOnce() + Send>>,
}

impl Integrations {
    pub(in crate::service::mcp_tools) fn active(&self, peer: u64) -> bool {
        self.running.iter().any(|job| job.peer == Some(peer)) || self.waiting.iter().any(|job| job.peer == peer)
    }

    pub(in crate::service::mcp_tools) fn disconnect(&mut self, peer: u64) {
        self.waiting.retain(|job| job.peer != peer);
        for job in &mut self.running {
            if job.peer == Some(peer) {
                job.peer = None;
                job.cancel();
            }
        }
    }

    pub(super) fn cancel(&self, thread: Option<&str>, turn: Option<u64>) {
        for job in &self.running {
            if thread.is_none()
                || matches!(&job.pending.caller, Caller::Main(main)
                if thread == Some(main.thread.as_str()) && turn.is_none_or(|turn| turn == main.caller.turn))
                || turn.is_none()
                    && matches!(&job.pending.plan, Plan::Integrate(plan)
                    if plan.goal.as_ref().is_some_and(|goal| Some(goal.thread.as_str()) == thread))
            {
                job.cancel();
            }
        }
    }

    pub(super) fn writing(&self, project: &str) -> bool {
        self.running.iter().any(|job| {
            matches!((&job.pending.operation, &job.pending.plan),
            (Operation::Integrate(request, _), Plan::Integrate(plan))
             if plan.project.id == project && request.action.changes_files())
        })
    }

    pub(super) fn writing_goals(&self) -> impl Iterator<Item = &crowbar_protocol::lever::IntegrationGoal> {
        self.running
            .iter()
            .filter(|job| !job.cancelled.load(Ordering::Acquire))
            .filter_map(|job| job.pending.writing_goal())
    }

    pub(super) fn in_project(&self, project: &str) -> bool {
        self.running
            .iter()
            .map(|job| &job.pending)
            .chain(self.waiting.iter().map(|job| &job.pending))
            .any(|pending| matches!(&pending.plan, Plan::Integrate(plan) if plan.project.id == project))
    }

    pub(in crate::service::mcp_tools) fn uses(&self, copy: &str) -> bool {
        self.running.iter().any(|job| {
            matches!(&job.pending.plan, Plan::Integrate(plan)
            if plan.sources.iter().any(|source| source.copy.id == copy))
        })
    }

    pub(in crate::service::mcp_tools) fn applying_choice(&self, group: &str) -> bool {
        self.running
            .iter()
            .any(|job| job.applies_choice(|_, version| version.group == group))
    }
}

impl PendingProjectAction {
    fn integration_current(&mut self, service: &Service, folders: &CheckedActions) -> bool {
        service.project_settings_current(self.revision)
            && self.caller.check(service, folders).is_ok()
            && self
                .operation
                .prepare(service, &self.caller)
                .is_ok_and(|plan| plan == self.plan)
    }

    pub(super) fn writing_goal(&self) -> Option<&crowbar_protocol::lever::IntegrationGoal> {
        match (&self.operation, &self.plan) {
            (Operation::Integrate(request, _), Plan::Integrate(plan)) if request.action.changes_files() => {
                plan.goal.as_deref()
            }
            _ => None,
        }
    }
}

impl Service {
    pub(in crate::service) fn cancel_chosen_integrations(&self, thread: &str) {
        for job in &self.mcp.integrations.running {
            if job.applies_choice(|child, _| child == thread) {
                job.cancel();
            }
        }
    }

    pub(in crate::service) fn cancel_goal_integrations(&self, thread: &str, goal: &str) {
        for job in &self.mcp.integrations.running {
            if job
                .pending
                .writing_goal()
                .is_some_and(|link| link.thread == thread && link.goal == goal)
            {
                job.cancel();
            }
        }
    }

    pub(in crate::service) fn integrate_copies(
        &mut self,
        peer: u64,
        person: bool,
        request: IntegrateCopies,
    ) -> RequestOutcome {
        let operation = match request.action {
            IntegrationAction::Check {
                point,
                script,
                revision,
            } => Operation::Check(
                RunProjectScript {
                    project: request.project,
                    script_id: script,
                    expected_revision: Some(revision),
                    copy_path: None,
                    thread_id: None,
                    setup: false,
                    request_id: None,
                },
                point,
                request.goal,
            ),
            _ => Operation::Integrate(request, None),
        };
        self.begin_project_action(peer, Caller::on_socket(person), operation)
    }

    pub(in crate::service::mcp_tools) fn agent_integrate_task(
        &mut self,
        peer: u64,
        thread: String,
        call: &McpCall<'_>,
    ) -> RequestOutcome {
        let Some(source) = self.main_source(thread.clone(), call) else {
            return respond(self.not_main(&thread, PERSON), true);
        };
        let Ok(FromTask {
            task,
            selected,
            preview,
        }) = FromTask::deserialize(call.arguments)
        else {
            return respond(
                invalid("Give one task ID, then selected change IDs and the preview digest."),
                true,
            );
        };
        if !label(&task, 128) || !crate::mcp::valid_project_arguments(call.arguments) || !source.can_integrate(self) {
            return respond(refused(PERSON), true);
        }
        let target = ReviewCopies::Task { task: task.clone() };
        let Ok(available) = self.available_copies(target, Some(&thread)) else {
            return respond(refused(PERSON), true);
        };
        let [row] = available.review.copies.as_slice() else {
            return respond(refused(PERSON), true);
        };
        let copies = vec![row.copy.id.clone()];
        let action = match (selected, preview) {
            (None, None) => IntegrationAction::Compare { copies },
            (Some(selected), None) => IntegrationAction::Preview { copies, selected },
            (Some(selected), Some(preview)) => IntegrationAction::Apply {
                copies,
                selected,
                preview,
            },
            _ => return respond(invalid("Give the selected change IDs from your preview."), true),
        };
        let request = IntegrateCopies {
            project: row.copy.project.clone(),
            goal: None,
            action,
        };
        self.begin_project_action(peer, Caller::Main(source), Operation::Integrate(request, Some(task)))
    }

    pub(super) fn start_integration(
        &mut self,
        peer: u64,
        pending: PendingProjectAction,
        checked: &CheckedActions,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let (Operation::Integrate(request, _), Plan::Integrate(plan)) = (&pending.operation, &pending.plan) else {
            return Err(refused(INTEGRATION_STALE));
        };
        let integrations = &mut self.mcp.integrations;
        if integrations.running.len() + integrations.waiting.len() >= LIMIT || integrations.active(peer) {
            return Err(refused(BUSY));
        }
        if matches!(request.action, IntegrationAction::Inspect { .. }) && !integrations.running.is_empty() {
            integrations.waiting.push_back(Inspection {
                peer,
                pending,
                folders: checked.clone(),
            });
            return Ok(RequestOutcome::default());
        }
        let job = Job {
            keeper: self.recovery_keeper().ok_or_else(|| refused(BUSY))?,
            settlement: Default::default(),
            cancelled: Default::default(),
            reports: plan
                .sources
                .iter()
                .enumerate()
                .filter_map(|(i, source)| {
                    let task = source.assignment.as_ref().filter(|task| task.automatic)?;
                    Some((i, self.recorded().turn_reports(task.turn_id)))
                })
                .collect(),
            plan: (**plan).clone(),
            action: request.action.clone(),
            at: unix_now(),
        };
        let settlement = job.settlement.clone();
        let cancelled = job.cancelled.clone();
        let (wake, mut signal) = UnixStream::pair().map_err(|_| refused(BUSY))?;
        wake.set_nonblocking(true).map_err(|_| refused(BUSY))?;
        let (tx, updates) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("copy-integration".into())
            .spawn(move || {
                let result = job.perform(|point| {
                    let (send, answer) = mpsc::channel();
                    tx.send(Update::Authorize(point.map(str::to_owned), send)).is_ok()
                        && signal.write_all(&[1]).is_ok()
                        && answer.recv_timeout(Duration::from_secs(10)).unwrap_or(false)
                });
                let _ = tx.send(Update::Finished(Box::new(result)));
            })
            .map_err(|_| refused(BUSY))?;
        let broadcasts = pending
            .writing_goal()
            .map(|goal| crate::service::wire::goals_changed(plan.project.id.clone(), goal.thread.clone()))
            .into_iter()
            .collect();
        self.mcp.integrations.running.push(Running {
            peer: Some(peer),
            pending,
            folders: checked.clone(),
            cancelled,
            may_have_written: false,
            settlement,
            worker,
            wake,
            updates,
        });
        Ok(RequestOutcome {
            broadcasts,
            ..Default::default()
        })
    }

    pub(crate) fn cancel_integrations(&self) {
        self.mcp.integrations.cancel(None, None);
    }

    pub(in crate::service) fn stop_integrations(&mut self) {
        self.cancel_integrations();
        self.mcp.integrations.waiting.clear();
        #[cfg(feature = "test-support")]
        if let Some(release) = self.mcp.integrations.release_on_shutdown.take() {
            release();
        }
        let workers: Vec<_> = self.mcp.integrations.running.drain(..).map(|job| job.worker).collect();
        for worker in workers {
            let _ = worker.join();
        }
    }

    pub(in crate::service) fn integration_fds(&self) -> impl Iterator<Item = RawFd> {
        self.mcp.integrations.running.iter().map(|job| job.wake.as_raw_fd())
    }

    #[cfg(feature = "test-support")]
    pub fn release_on_shutdown_for_test(&mut self, release: impl FnOnce() + Send + 'static) {
        self.mcp.integrations.release_on_shutdown = Some(Box::new(release));
    }

    #[cfg(feature = "test-support")]
    pub fn hold_write_authorization_for_test(&mut self) -> impl FnOnce() + use<> {
        let mut running = std::mem::take(&mut self.mcp.integrations.running);
        let [job] = running.as_mut_slice() else { panic!() };
        let Ok(Update::Authorize(None, send)) = job.updates.try_recv() else {
            panic!("Expected a request to write")
        };
        let granted = job.authorize(self, None);
        self.mcp.integrations.running = running;
        assert!(granted);
        move || assert!(send.send(granted).is_ok(), "The worker stopped waiting for permission")
    }

    pub(in crate::service) fn advance_integrations(&mut self) -> Vec<(u64, RequestOutcome)> {
        let mut replies = Vec::new();
        for mut job in std::mem::take(&mut self.mcp.integrations.running) {
            let _ = job.wake.read(&mut [0; 64]);
            let outcome = match job.updates.try_recv() {
                Ok(Update::Authorize(point, send)) => {
                    let _ = send.send(job.authorize(self, point.as_deref()));
                    self.mcp.integrations.running.push(job);
                    continue;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.mcp.integrations.running.push(job);
                    continue;
                }
                Ok(Update::Finished(result)) => job.answer(self, *result),
                Err(mpsc::TryRecvError::Disconnected) => respond(refused(BUSY), job.pending.caller.thread().is_some()),
            };
            let notice = if let Some(WireReply::CopyIntegration(view)) =
                outcome.reply.as_ref().and_then(|reply| reply.as_reply())
                && let IntegrationResult::Review {
                    review_id: Some(id), ..
                } = view.as_ref()
            {
                Some(IntegrationNotice::Review(id.to_string()))
            } else {
                None
            };
            if job.may_have_written || job.settlement.files_edited() {
                let thread = job.pending.caller.thread().map(|(thread, _)| thread.to_owned());
                self.defer_broadcast(crate::service::wire::files_edited(thread, notice.clone()));
            }
            if let (Operation::Integrate(request, _), Plan::Integrate(plan)) =
                (&job.pending.operation, &job.pending.plan)
                && (request.action.changes_files() || job.settlement.receipt_changed())
                && let Some(goal) = &plan.goal
                && self.recorded().is_goal_conversation(&goal.thread)
            {
                self.defer_broadcast(crate::service::wire::goal_activity(
                    plan.project.id.clone(),
                    goal.thread.clone(),
                    notice,
                ));
            }
            if let Some(peer) = job.peer {
                replies.push((peer, outcome));
            }
        }
        while self.mcp.integrations.running.is_empty()
            && let Some(Inspection {
                peer,
                mut pending,
                folders,
            }) = self.mcp.integrations.waiting.pop_front()
        {
            if !pending.integration_current(self, &folders) {
                replies.push((peer, refused(INTEGRATION_STALE)));
            } else if let Err(outcome) = self.start_integration(peer, pending, &folders) {
                replies.push((peer, outcome));
            }
        }
        replies
    }
}
