mod choices;
mod execution;
mod integration;
pub(super) use integration::Integrations;

pub(super) use execution::{ActiveRun, progress, supported};

use super::caller::{STALE, Source};
use super::{Confirmation, ErrorCode, Log, McpCall, RequestOutcome, Service, WireReply, error_outcome, mcp_result};
use crate::mcp;
use crate::project::ProjectError;
use crate::project::actions::{ActionProject, ProjectRow};
use crate::service::instances::{ActionFolders, CheckedActions, LaunchCallerFolder, ProjectCheck};
use crate::service::turns::RequestTarget;
use crate::store::NewRequest;
use crowbar_protocol::lever::{ListProjects, ProjectPage, RunProjectScript, UpdateProject};
use serde::Deserialize;

const CHANGED: &str = "The project, folder or access changed. Check the destination and try again.";
const SETTINGS: &str = "Set up actions, setup trust and starting choices in Lever Settings.";
const UNAVAILABLE: &str = "Choose this thread’s verified project. Only the person can work across projects.";

fn refused(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::Refused, message)
}

fn invalid(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::InvalidRequest, message)
}

fn project_error(error: ProjectError) -> RequestOutcome {
    if matches!(error, ProjectError::Storage(_)) {
        error_outcome(ErrorCode::StorageError, "Could not read or save the project.")
    } else {
        error_outcome(error.code(), error.message())
    }
}

fn stale(caller: &Caller, person: &str, agent: &str) -> RequestOutcome {
    let words = if caller.thread().is_none() { person } else { agent };
    error_outcome(ErrorCode::ProjectChanged, words)
}

fn respond(mut outcome: RequestOutcome, bridge: bool) -> RequestOutcome {
    if bridge {
        outcome.reply = outcome.reply.map(|reply| {
            let text = match reply.as_reply() {
                Some(WireReply::ProjectList(page)) => serde_json::to_string(page).ok(),
                Some(WireReply::ProjectUpdated { project, revision }) => {
                    Some(serde_json::json!({"project":project,"revision":revision}).to_string())
                }
                _ => None,
            };
            if let Some(text) = text {
                return mcp_result(true, text, None);
            }
            mcp_result(false, reply.refusal_message().unwrap_or(CHANGED).into(), None)
        });
    }
    outcome
}

struct Reader {
    thread: String,
    cwd: String,
    turn: u64,
    auth: String,
    token: String,
    session: String,
    subagent: Option<String>,
}

enum Caller {
    Person,
    Shell,
    Reader(Reader),
    Main(Source),
}

impl Caller {
    fn thread(&self) -> Option<(&str, &str)> {
        match self {
            Self::Person | Self::Shell => None,
            Self::Reader(reader) => Some((&reader.thread, &reader.cwd)),
            Self::Main(source) => Some((&source.thread, &source.cwd)),
        }
    }

    fn needs_approval(&self, service: &Service) -> Result<bool, RequestOutcome> {
        match self {
            Self::Person | Self::Shell => Ok(false),
            Self::Main(source) => source.needs_approval(service),
            Self::Reader(reader) => {
                let current = service.history_caller(
                    &reader.thread,
                    &reader.auth,
                    &reader.token,
                    &reader.session,
                    reader.subagent.is_some(),
                );
                if current != Some((reader.turn, reader.subagent.clone()))
                    || service
                        .recorded()
                        .agent_history_access(&reader.thread, &reader.thread)
                        .is_none()
                    || service
                        .recorded()
                        .meta(&reader.thread)
                        .ok()
                        .flatten()
                        .is_none_or(|meta| meta.cwd != reader.cwd || meta.has_pending_move())
                {
                    return Err(refused(UNAVAILABLE));
                }
                Ok(false)
            }
        }
    }

    fn owner(&self, service: &Service) -> Result<Option<String>, RequestOutcome> {
        let Some((thread, cwd)) = self.thread() else {
            return Ok(None);
        };
        service.recorded().stored_project(thread, cwd).map_err(project_error)
    }

    fn check(&mut self, service: &Service, checked: &CheckedActions) -> Result<(), RequestOutcome> {
        if let Some((thread, cwd)) = self.thread() {
            let owner = self.owner(service)?.ok_or_else(|| refused(UNAVAILABLE))?;
            if !service.session_matches_folders(thread, &checked.source)
                || service
                    .recorded()
                    .verified_project(thread, cwd, &checked.source)
                    .map_err(project_error)?
                    != Some(owner)
            {
                return Err(refused(UNAVAILABLE));
            }
            if let Some(allowed) = &checked.instances
                && service
                    .ordinary_slot(thread)
                    .is_none_or(|id| !allowed.iter().any(|item| item == id))
            {
                return Err(refused("This harness cannot work in all the selected folders."));
            }
        }
        if let Self::Main(source) = self {
            let current = crate::project::FolderFingerprint::checked(&checked.source);
            if *source.identity.get_or_insert(current) != current {
                return Err(refused(CHANGED));
            }
        }
        Ok(())
    }
}

fn label(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value.contains(mcp::unsafe_launch_character)
        && crate::service::requests::can_record_scope(value)
}

fn selected_project(service: &Service, caller: &Caller, selected: &str) -> Result<ActionProject, RequestOutcome> {
    if !label(selected, 256) {
        return Err(invalid("Choose a project ID or name."));
    }
    let record = service.recorded();
    let owner = caller.owner(service)?;
    let project = record.project_for_action(selected, owner.as_deref());
    let selected = if caller.thread().is_some() {
        let owner = owner.ok_or_else(|| refused(UNAVAILABLE))?;
        project
            .ok()
            .filter(|p| p.id == owner)
            .ok_or_else(|| refused(UNAVAILABLE))?
    } else {
        project.map_err(project_error)?
    };
    if !label(&selected.name, 256) || !label(&selected.folder.path, 4096) {
        return Err(refused("Choose a project with a readable name and folder."));
    }
    record.action_project(&selected.id).map_err(project_error)
}

enum Operation {
    List(ListProjects),
    Update(UpdateProject),
    Run(RunProjectScript),
    Check(RunProjectScript, String, Option<crowbar_protocol::lever::GoalWork>),
    Integrate(crowbar_protocol::lever::IntegrateCopies, Option<String>),
}

#[derive(PartialEq, Eq)]
enum Plan {
    Run(Box<execution::RunPlan>),
    Integrate(Box<crate::project::recovery::integration::Plan>),
    Page {
        rows: Vec<ProjectRow>,
        cursor: Option<u32>,
    },
    Edit {
        current: Box<ActionProject>,
        next: Box<ActionProject>,
    },
}

pub(super) struct PendingProjectAction {
    id: String,
    caller: Caller,
    operation: Operation,
    plan: Plan,
    revision: u64,
    approved: bool,
}

impl PendingProjectAction {
    /// Whether the act is one a paired phone can also start by itself: to run a
    /// saved action, or to change a project's name, icon or pin alone.
    pub(super) fn is_a_phones(&self) -> bool {
        match &self.operation {
            Operation::Run(_) => true,
            Operation::Update(UpdateProject {
                project: _,
                expected_revision: _,
                name: _,
                pinned: _,
                icon: _,
                defaults,
                scripts,
                trusted_setup,
            }) => defaults.is_none() && scripts.is_none() && trusted_setup.is_none(),
            Operation::List(_) | Operation::Check(..) | Operation::Integrate(..) => false,
        }
    }

    pub(super) fn decision_reason(&self) -> crowbar_protocol::lever::DecisionReason {
        use crowbar_protocol::lever::DecisionReason;
        match self.plan {
            Plan::Run(_) => DecisionReason::Script,
            Plan::Integrate(_) => DecisionReason::Integrate,
            Plan::Edit { .. } => DecisionReason::Project,
            Plan::Page { .. } => DecisionReason::Request,
        }
    }
}

impl Caller {
    fn on_socket(is_person: bool) -> Self {
        if is_person { Self::Person } else { Self::Shell }
    }
}

impl Service {
    pub(in crate::service) fn list_projects(
        &mut self,
        peer: u64,
        is_person: bool,
        query: ListProjects,
    ) -> RequestOutcome {
        self.begin_project_action(peer, Caller::on_socket(is_person), Operation::List(query))
    }

    pub(in crate::service) fn update_project(
        &mut self,
        peer: u64,
        is_person: bool,
        change: UpdateProject,
    ) -> RequestOutcome {
        if !is_person && (change.scripts.is_some() || change.trusted_setup.is_some() || change.defaults.is_some()) {
            return error_outcome(ErrorCode::Unauthorized, SETTINGS);
        }
        self.begin_project_action(peer, Caller::on_socket(is_person), Operation::Update(change))
    }

    pub(in crate::service) fn run_project_script(
        &mut self,
        peer: u64,
        is_person: bool,
        run: RunProjectScript,
    ) -> RequestOutcome {
        if !is_person && (run.setup || run.thread_id.is_some()) {
            return error_outcome(
                ErrorCode::Unauthorized,
                "The drawer runs saved actions apart from any thread and without copy setup.",
            );
        }
        self.begin_project_action(peer, Caller::on_socket(is_person), Operation::Run(run))
    }

    pub(super) fn agent_list_projects(
        &mut self,
        peer: u64,
        thread: String,
        session: Option<String>,
        is_subagent: bool,
        call: &McpCall<'_>,
    ) -> RequestOutcome {
        let reader = session.and_then(|session| {
            let (turn, subagent) = self.history_caller(&thread, call.auth, call.session, &session, is_subagent)?;
            let cwd = self.recorded().meta(&thread).ok()??.cwd;
            Some(Reader {
                thread,
                cwd,
                turn,
                auth: call.auth.into(),
                token: call.session.into(),
                session,
                subagent,
            })
        });
        let Some(reader) = reader else {
            return respond(refused(UNAVAILABLE), true);
        };
        let Ok(query) = ListProjects::deserialize(call.arguments) else {
            return respond(
                invalid("Give search, pinned_only, limit or cursor to list_projects."),
                true,
            );
        };
        if !mcp::valid_project_arguments(call.arguments) {
            return respond(invalid("Omit unused project filters."), true);
        }
        self.begin_project_action(peer, Caller::Reader(reader), Operation::List(query))
    }

    pub(super) fn agent_change_project(&mut self, peer: u64, thread: String, call: &McpCall<'_>) -> RequestOutcome {
        let Some(source) = self.main_source(thread.clone(), call) else {
            return respond(self.not_main(&thread, STALE), true);
        };
        if !mcp::valid_project_arguments(call.arguments) {
            return respond(invalid("Omit unused project choices."), true);
        }
        if call.tool == mcp::TOOL_RUN_PROJECT_SCRIPT {
            let mut fields = call.arguments.clone();
            let point = fields.as_object_mut().and_then(|args| args.remove("integration"));
            let Some(run) = RunProjectScript::deserialize(fields)
                .ok()
                .filter(|run| run.request_id.is_none())
            else {
                return respond(invalid("Name a saved project action and its destination."), true);
            };
            if call.arguments.get("setup").is_some() {
                return respond(refused("Only the person can request trusted setup."), true);
            }
            let operation = match point {
                None => Operation::Run(run),
                Some(serde_json::Value::String(point)) => Operation::Check(run, point, None),
                _ => return respond(invalid("Give the recovery point returned by integrate_task."), true),
            };
            return self.begin_project_action(peer, Caller::Main(source), operation);
        }
        let Ok(change) = UpdateProject::deserialize(call.arguments) else {
            return respond(invalid("Check the project ID and action definitions."), true);
        };
        if change.trusted_setup.is_some() || change.defaults.is_some() {
            return respond(
                refused("Only the person can trust setup or set starting choices."),
                true,
            );
        }
        if change.icon.is_some() {
            return respond(refused("Only the person can choose a project icon."), true);
        }
        self.begin_project_action(peer, Caller::Main(source), Operation::Update(change))
    }

    fn begin_project_action(&mut self, peer: u64, caller: Caller, operation: Operation) -> RequestOutcome {
        let bridge = caller.thread().is_some();
        let result = (|| {
            caller.needs_approval(self)?;
            if matches!(&operation, Operation::Integrate(..)) {
                self.release_drained_copies();
            }
            let plan = operation.prepare(self, &caller)?;
            if matches!(&plan, Plan::Page { rows, .. } if rows.is_empty()) && caller.owner(self)?.is_none() {
                return Ok(RequestOutcome {
                    reply: Some(WireReply::ProjectList(ProjectPage::default()).into()),
                    ..Default::default()
                });
            }
            let revision = self.project_revision();
            self.check_project_action(
                peer,
                PendingProjectAction {
                    id: format!("action-{}", crate::sys::random_hex(12)),
                    caller,
                    operation,
                    plan,
                    revision,
                    approved: false,
                },
            )
        })();
        respond(result.unwrap_or_else(|e| e), bridge)
    }

    fn check_project_action(
        &mut self,
        peer: u64,
        pending: PendingProjectAction,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let source = if let Some((thread, cwd)) = pending.caller.thread() {
            Some(LaunchCallerFolder {
                thread: thread.to_owned(),
                cwd: cwd.into(),
                process: self
                    .thread_harness(thread)
                    .and_then(crate::harness::Harness::session_process_cwd),
                copy: self.recorded().copy_for_thread(thread).map_err(project_error)?,
            })
        } else {
            None
        };
        let mut job = ActionFolders {
            source,
            reserved: self.recorded().reserved_project_folders().map_err(project_error)?,
            ..Default::default()
        };
        pending.prepare_folders(self, &mut job)?;
        if job.source.is_none()
            && job.rules.is_none()
            && job.targets.is_empty()
            && job.grants.is_empty()
            && matches!(pending.plan, Plan::Edit { .. })
        {
            return pending.apply(peer, self, &CheckedActions::default());
        }
        if self.mcp.project_actions.contains_key(&peer)
            || self.mcp.integrations.active(peer)
            || self.mcp.confirmations.contains_key(&peer)
            || self.mcp.project_runs.contains_key(&peer)
            || self.mcp.launches.contains_key(&peer)
            || self.mcp.actions.contains_key(&peer)
        {
            return Err(refused("A project request is already pending on this connection."));
        }
        let outcome = self.check_project_folders(peer, ProjectCheck::Actions(Box::new(job)));
        if outcome.reply.is_none() {
            self.mcp.project_actions.insert(peer, pending);
        }
        Ok(outcome)
    }

    pub(super) fn approve_project_action(&mut self, peer: u64, mut action: PendingProjectAction) -> RequestOutcome {
        action.approved = true;
        respond(self.check_project_action(peer, action).unwrap_or_else(|e| e), true)
    }

    pub(in crate::service) fn checked_project_action(
        &mut self,
        peer: u64,
        checked: Option<CheckedActions>,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(mut action) = self.mcp.project_actions.remove(&peer) else {
            return RequestOutcome::default();
        };
        let bridge = action.caller.thread().is_some();
        let result = (|| {
            let ask = action.caller.needs_approval(self)?;
            let checked = checked.ok_or_else(|| refused(CHANGED))?;
            action.caller.check(self, &checked)?;
            if action.operation.prepare(self, &action.caller)? != action.plan {
                return Err(refused(CHANGED));
            }
            if action.revision != self.project_revision() {
                return Err(refused(CHANGED));
            }
            if let Plan::Page { cursor, .. } = action.plan {
                let mut projects = checked.projects;
                if matches!(action.caller, Caller::Shell) {
                    projects.iter_mut().for_each(|project| project.trusted_setup = None);
                }
                let page = ProjectPage { projects, cursor };
                return Ok(RequestOutcome {
                    reply: Some(WireReply::ProjectList(page).into()),
                    ..Default::default()
                });
            }
            if ask && !action.approved && !matches!(action.operation, Operation::Integrate(_, Some(_))) {
                return self.ask_project_action(peer, action, log);
            }
            action.apply(peer, self, &checked)
        })();
        respond(result.unwrap_or_else(|e| e), bridge)
    }

    fn ask_project_action(
        &mut self,
        peer: u64,
        action: PendingProjectAction,
        log: &mut Log,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let Caller::Main(source) = &action.caller else {
            return Err(refused(STALE));
        };
        let (title, detail) = action.detail()?;
        if detail.len() > 16 * 1024 || !crate::service::requests::can_record_scope(&detail) {
            return Err(invalid(
                "Shorten the request so the complete change fits on the approval card.",
            ));
        }
        let answers = [("once".into(), "Allow once".into()), ("no".into(), "Decline".into())];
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
            .insert(peer, Confirmation::Project(Box::new(action)));
        Ok(RequestOutcome {
            broadcasts: vec![event],
            ..Default::default()
        })
    }
}
