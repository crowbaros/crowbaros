pub(crate) mod goals;

use super::{
    ClientRequest, Connection, Ended, NextSelection, Reply, Result, Selection, ThreadActivity, Typing, after_delivery,
    deliver, follow, lines, plain, refused,
};
use crate::{commands::retry_key, places, render::mode_name};
use crowbar_protocol::lever::{
    CHOOSE_ACCESS, CONFIGURED_ACCESS, CheckWorkFolder, EarlierLaunch, ErrorCode, GoalWork, InstancesSnapshot,
    LaunchCopy, LaunchThread, LaunchWorkspace, ProjectCopies, ProjectCopy, ProjectStart, ProjectSummary, StartDefaults,
    StartSource, ThreadSummary, WorkFolder, is_known_mode,
};

fn choose<'a>(projects: &'a [ProjectSummary], hidden: &'a [ProjectSummary], query: &str) -> Option<&'a ProjectSummary> {
    let all = || projects.iter().chain(hidden);
    let project = if let Some(project) = all().find(|p| p.id == query) {
        project
    } else {
        let mut matching = all().filter(|p| p.name == query);
        let Some(project) = matching.next() else {
            eprintln!(
                "No project named {}. Use crowbar-agent projects to see names and IDs.",
                plain(query)
            );
            return None;
        };
        if matching.next().is_some() {
            eprintln!("Several projects have that name. Use the project ID.");
            for p in all().filter(|p| p.name == query) {
                eprintln!("{}  {}", plain(&p.id), plain(&p.primary));
            }
            return None;
        }
        project
    };
    if project.archive.is_some() || !projects.iter().any(|p| p.id == project.id) {
        eprintln!("Restore or reopen this project in the drawer first.");
        return None;
    }
    Some(project)
}

fn copy(lever: &mut Connection, project: &str, id: &str) -> Result<Option<ProjectCopy>> {
    let reply = lever.request(&ClientRequest::ProjectCopies(ProjectCopies {
        project: project.into(),
        id: Some(id.into()),
        before: None,
    }))?;
    let Reply::ProjectCopies { copies, .. } = reply else {
        refused(&reply);
        return Ok(None);
    };
    Ok(copies.into_iter().find(|row| row.copy.id == id).map(|row| row.copy))
}

fn same_place(lever: &mut Connection, options: &LaunchThread, row: &ThreadSummary, id: &str) -> Result<bool> {
    eprintln!("Thread  {}", plain(&row.thread));
    let source = match &row.copy {
        Some(copy) => {
            eprintln!("Separate copy  {}  {}", plain(&copy.copy_id), plain(&copy.copy_path));
            eprintln!("Copied from  {}", plain(&copy.copy_source));
            &copy.copy_source
        }
        None => {
            eprintln!("Folder  {}", plain(&row.cwd));
            &row.cwd
        }
    };
    let same = match &options.workspace {
        None => true,
        Some(LaunchWorkspace::SystemCopy {}) => false,
        Some(LaunchWorkspace::Root { .. }) => row.copy.is_none(),
        Some(LaunchWorkspace::ExistingCopy { id, .. }) => {
            row.copy.as_ref().is_some_and(|c| Some(&c.copy_id) == id.as_ref())
        }
        Some(LaunchWorkspace::Copy(plan)) => {
            if let (Some(key), Some(saved)) = (&options.request_id, &row.copy) {
                copy(lever, id, &saved.copy_id)?.is_some_and(|c| {
                    c.key == *key
                        && plan.start.as_ref().is_none_or(|start| start == &c.start)
                        && plan.exclude == c.requested_exclusions
                        && plan
                            .branch
                            .as_ref()
                            .is_none_or(|b| c.git.as_ref().is_some_and(|git| b == &git.branch))
                })
            } else {
                false
            }
        }
    };
    Ok(same && options.cwd.as_ref().is_none_or(|folder| folder == source))
}

fn show_access(mode: &str) {
    eprintln!("Access  {}", mode_name(mode));
    super::onboarding::show_access(mode);
}

struct Start {
    project: ProjectStart,
    snapshot: InstancesSnapshot,
    access: String,
}

fn read_start(lever: &mut Connection, options: &LaunchThread, project: ProjectStart) -> Result<Option<Box<Start>>> {
    let reply = lever.request(&ClientRequest::Instances)?;
    let Reply::Instances(snapshot) = reply else {
        refused(&reply);
        return Ok(None);
    };
    let default = snapshot.default_instance();
    let start = project.for_send(default);
    let selected = options.instance.as_deref().or(start.instance.as_deref()).or(default);
    let config = snapshot
        .instances
        .iter()
        .find(|i| Some(i.config.id.as_str()) == selected);
    let mode = options
        .mode
        .as_deref()
        .or_else(|| Some(config?.config.kind.starting_mode(start.mode_for(selected?, default)?)))
        .unwrap_or_else(|| snapshot.new_thread.start_mode(config.map(|i| &i.config)))
        .to_owned();
    Ok(Some(Box::new(Start {
        project: start,
        snapshot,
        access: mode,
    })))
}

fn check_choices(lever: &mut Connection, options: &LaunchThread, first: &Start) -> Result<Option<String>> {
    let start = &first.project;
    let snapshot = &first.snapshot;
    let reply = lever.request(&ClientRequest::Models {
        instance: options.instance.clone().or_else(|| start.instance.clone()),
        cwd: options.cwd.clone(),
        refresh: false,
        include_hidden: false,
    })?;
    let Reply::Models { offer, .. } = reply else {
        refused(&reply);
        return Ok(None);
    };
    let access = if first.access == CONFIGURED_ACCESS {
        let Some(mode) = super::onboarding::effective_access(&offer, snapshot, None) else {
            eprintln!("Lever couldn't confirm access in this folder. Choose access with --mode.");
            return Ok(None);
        };
        mode
    } else {
        first.access.clone()
    };
    let defaults = StartDefaults {
        project: start,
        settings: &snapshot.new_thread,
        last: &snapshot.last_pick,
        default_instance: snapshot.default_instance(),
    };
    let instance = offer.instance.as_deref();
    let model = options
        .model
        .as_deref()
        .or_else(|| defaults.model_in(instance?, Some(&offer)).map(|(id, _)| id));
    let effort = options.effort.as_deref().or_else(|| {
        defaults
            .effort(instance?, model)
            .filter(|(_, source)| *source == StartSource::Project)
            .map(|(id, _)| id)
    });
    if let (Some(model), Some(effort)) = (model, effort) {
        let reply = lever.request(&ClientRequest::Efforts {
            instance: offer.instance.clone(),
            cwd: options.cwd.clone(),
            model: model.to_string(),
        })?;
        let Reply::Efforts {
            instance: found,
            model: target,
            efforts,
        } = reply
        else {
            refused(&reply);
            return Ok(None);
        };
        if found != offer.instance || target != model || !efforts.iter().any(|level| level.id == effort) {
            eprintln!("This Model does not offer that effort here. Check the project choices.");
            return Ok(None);
        }
    }
    Ok(Some(access))
}

pub(super) struct Destination {
    goal: Option<GoalWork>,
    delegate: Option<String>,
    id: String,
    options: LaunchThread,
    start: Option<Box<Start>>,
    prepare: Option<(Box<WorkFolder>, LaunchCopy)>,
    unsent: Option<String>,
    interactive: bool,
    retry_options: bool,
    access: Option<String>,
    review_access: bool,
}

impl Destination {
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn expected_workspace(&self) -> Option<LaunchWorkspace> {
        let Some(cwd) = &self.options.cwd else {
            return self.options.workspace.clone();
        };
        Some(match &self.options.workspace {
            Some(LaunchWorkspace::ExistingCopy { id, .. }) => LaunchWorkspace::ExistingCopy {
                id: id.clone(),
                path: Some(cwd.clone()),
            },
            _ => LaunchWorkspace::Root {
                folder: Some(cwd.clone()),
            },
        })
    }

    fn review(&mut self, mode: &str) {
        show_access(mode);
        self.access = Some(mode.to_owned());
        self.review_access = true;
    }

    pub(super) fn observe_access(&mut self, mode: &str) {
        if self.options.mode.is_none() && self.access.as_deref() != Some(mode) {
            eprintln!("Project access changed.");
            self.review(mode);
        }
    }

    pub(super) fn check_retry(&mut self, mode: Option<&str>) -> bool {
        let Some(mode) = mode.filter(|id| is_known_mode(id)) else {
            eprintln!("Check project access before retrying.");
            return false;
        };
        if self.access.as_deref() != Some(mode) {
            eprintln!("A retry uses the conversation’s current access.");
            self.review(mode);
        }
        if std::mem::take(&mut self.review_access) {
            eprintln!("Check access and use /retry to send the unanswered message again.");
            return false;
        }
        true
    }

    fn first_access(&mut self, lever: &mut Connection) -> Result<Option<String>> {
        if self.start.is_none() {
            let reply = lever.request(&ClientRequest::Projects { watch: false })?;
            let Reply::Projects { projects, .. } = reply else {
                refused(&reply);
                return Ok(None);
            };
            let Some(project) = projects.into_iter().find(|p| p.id == self.id && p.archive.is_none()) else {
                eprintln!("Restore or reopen this project in the drawer first.");
                return Ok(None);
            };
            self.start = read_start(lever, &self.options, project.start)?;
        }
        let Some(start) = self.start.as_deref() else {
            return Ok(None);
        };
        let mode = check_choices(lever, &self.options, start)?;
        if mode.is_none() {
            self.start = None;
        }
        Ok(mode)
    }

    fn place(&mut self, lever: &mut Connection) -> Result<bool> {
        let options = &mut self.options;
        if let Some(LaunchWorkspace::ExistingCopy { id: Some(id), .. }) = &options.workspace {
            let Some(copy) = copy(lever, &self.id, id)? else {
                eprintln!("Choose an available project copy.");
                return Ok(false);
            };
            places::show_copy(&copy);
            options.cwd = Some(copy.working.path);
            return Ok(true);
        }
        let Ok(folder) = places::visit(
            lever,
            &CheckWorkFolder {
                project: self.id.clone(),
                folder: options.cwd.clone(),
                request_id: options.request_id.clone(),
            },
        )?
        else {
            return Ok(false);
        };
        eprintln!("Folder  {}", plain(&folder.folder));
        if let Some(others) = folder.others() {
            eprintln!("{}", plain(&others));
        }
        options.cwd = Some(folder.folder.clone());
        let plan = match &options.workspace {
            Some(LaunchWorkspace::Copy(plan)) => plan.as_ref().clone(),
            None if folder.earlier == Some(EarlierLaunch::Copy) || folder.copy_by_default => LaunchCopy::default(),
            _ => {
                options.workspace = Some(LaunchWorkspace::Root { folder: None });
                return Ok(true);
            }
        };
        eprintln!(
            "Separate copy on first send  {}",
            plain(&plan.start.clone().unwrap_or_default().describe())
        );
        self.prepare = Some((folder, plan));
        Ok(true)
    }

    fn refused(&self) -> Ended {
        if self.interactive {
            eprintln!("Use /resend to try this message again.");
        }
        Ended::Failed
    }

    pub(super) fn send(
        &mut self,
        lever: &mut Connection,
        thread: &mut Option<String>,
        line: String,
        activity: &mut ThreadActivity,
    ) -> Result<Ended> {
        let line = if self.interactive && line.trim() == "/resend" {
            let Some(draft) = &self.unsent else {
                eprintln!("There is no unsent message to try again.");
                return Ok(Ended::Refused);
            };
            draft.clone()
        } else {
            if self.unsent.as_ref().is_some_and(|previous| previous != &line) {
                self.options.request_id = None;
            }
            line
        };
        self.unsent = Some(line.clone());
        let options = &mut self.options;
        let receipt_only = thread.is_some()
            && options.request_id.is_some()
            && options.mode.is_none()
            && self.access.as_deref() == Some(CHOOSE_ACCESS);
        let key = match &options.request_id {
            Some(key) => key.clone(),
            None => retry_key()?,
        };
        options.request_id = Some(key.clone());
        if let Some((folder, plan)) = &self.prepare {
            let Some(copy) = places::prepare(lever, folder, plan, key.clone())? else {
                return Ok(self.refused());
            };
            options.cwd = Some(copy.working.path);
            options.workspace = Some(LaunchWorkspace::ExistingCopy {
                id: Some(copy.id),
                path: None,
            });
            self.prepare = None;
        }
        if thread.is_none() {
            let Some(mode) = self.first_access(lever)? else {
                return Ok(self.refused());
            };
            if self.access.as_ref() != Some(&mode) {
                show_access(&mode);
                self.access = Some(mode);
                self.review_access = self.interactive;
            }
        } else if let Some(mode) = &self.options.mode
            && self.access.as_ref() != Some(mode)
        {
            eprintln!("New messages use the access you chose with --mode.");
            show_access(mode);
            self.access.clone_from(&self.options.mode);
        }
        if !receipt_only && !self.access.as_deref().is_some_and(is_known_mode) {
            eprintln!("Check the conversation's access or choose it with --mode before sending.");
            return Ok(self.refused());
        }
        if std::mem::take(&mut self.review_access) {
            eprintln!("Message not sent. Check access and use /resend to send it.");
            return Ok(Ended::Refused);
        }
        let options = &self.options;
        if let Some(work) = &self.goal {
            eprintln!(
                "Goal {} · Revision {}  Stop covers this whole turn and its attached work. Actions may already have taken effect when you stop.",
                plain(&work.goal),
                work.expected_revision
            );
            eprintln!("Ctrl-C stops the thread, drops its queued messages and holds its waits. The goal stays open.");
            eprintln!(
                "To stop just this goal, run crowbar-agent project {} --stop-goal {} --expect {}",
                plain(&self.id),
                plain(&work.goal),
                work.expected_revision
            );
            eprintln!("To retry this message, use the same command with --key {key} before the message.");
            return self.submit(lever, thread, line, key, activity, false);
        }
        let command = format!("project {} --key {}", plain(&self.id), plain(&key));
        if let Some(LaunchWorkspace::ExistingCopy { id: Some(id), .. }) = &options.workspace {
            let other = if self.retry_options {
                "Keep the other options."
            } else {
                "Use no other options."
            };
            eprintln!(
                "To retry this message, use {command} --use-copy {} with the same message. Omit --folder, --copy, --branch and --exclude. {other}",
                plain(id)
            );
        } else if self.retry_options {
            eprintln!("To retry this message, use {command} with the same options and message.");
        } else {
            eprintln!("To retry this message, use {command} with the same message and no other options.");
        }
        self.submit(lever, thread, line, key, activity, false)
    }

    fn submit(
        &mut self,
        lever: &mut Connection,
        thread: &mut Option<String>,
        line: String,
        key: String,
        activity: &mut ThreadActivity,
        moved: bool,
    ) -> Result<Ended> {
        let options = &self.options;
        let request = ClientRequest::Send {
            secrets: Default::default(),
            goal: self.goal.clone().map(Box::new),
            conversation: Some(self.id.clone()),
            request: None,
            draft_key: Some(key),
            expected_mode: if moved {
                Some(CHOOSE_ACCESS.into())
            } else {
                self.access.clone()
            },
            expected_start: self.start.as_deref().map(|first| Box::new(first.project.clone())),
            project: thread.is_none().then(|| self.id.clone()),
            thread: thread.clone(),
            retry: None,
            text: line,
            has_quotes: false,
            cwd: options.cwd.clone(),
            workspace: options.workspace.clone(),
            instance: options.instance.clone(),
            mode: options.mode.clone(),
            model: options.model.clone(),
            effort: options.effort.clone(),
            switches: options.switches.clone().filter(|s| thread.is_none() || !s.is_empty()),
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: self
                .delegate
                .as_ref()
                .map(|name| Box::new(crowbar_protocol::lever::SendDelegate::Named { name: name.clone() })),
        };
        let reply = deliver(lever, &request)?;
        let ended = if let Reply::DraftResolved { thread: Some(id), .. } = reply {
            eprintln!("Lever already accepted this message in {}.", plain(&id));
            *thread = Some(id.clone());
            let mut last = Ended::Done;
            follow(lever, &id, Some(&self.id), Typing::Waits, activity, &mut last)?.unwrap_or(last)
        } else {
            let changed = matches!(
                reply,
                Reply::Error {
                    code: ErrorCode::InvalidMode,
                    ..
                }
            );
            if moved && changed && self.options.mode.as_deref().is_none_or(is_known_mode) {
                eprintln!("No matching receipt. Open the project again to check the working folder before sending.");
                return Ok(Ended::Failed);
            }
            let outcome = after_delivery(lever, thread, reply, activity)?;
            if outcome.ended == Ended::ProjectChanged {
                return Ok(outcome.ended);
            }
            if changed && !self.interactive && self.options.instance.is_some() && self.options.mode.is_none() {
                eprintln!("If the selected harness needs different access, choose it with --mode.");
            }
            if self.interactive && matches!(outcome.selection, NextSelection::RefreshProject) {
                self.start = None;
                if let Some(mode) = self.first_access(lever)? {
                    self.observe_access(&mode);
                    self.review_access = false;
                }
            } else if changed
                && self.interactive
                && let Some(id) = thread.as_ref()
            {
                let reply = lever.request(&ClientRequest::Resume {
                    thread: id.clone(),
                    conversation: Some(self.id.clone()),
                })?;
                if let Reply::Resumed(record) = reply
                    && let Some(mode) = record.mode.as_deref()
                {
                    if self.options.mode.is_none()
                        && (!is_known_mode(mode)
                            || (self.options.instance.is_some() && self.access.as_deref() == Some(mode)))
                    {
                        eprintln!(
                            "Reopen the project with the same message, key and options. Choose access with --mode."
                        );
                        return Ok(outcome.ended);
                    }
                    self.observe_access(mode);
                    self.review_access = false;
                }
            }
            if !matches!(outcome.selection, NextSelection::Clear) {
                self.refused();
                return Ok(outcome.ended);
            }
            outcome.ended
        };
        self.unsent = None;
        self.start = None;
        self.options = LaunchThread {
            workspace: self.expected_workspace(),
            ..LaunchThread::default()
        };
        self.retry_options = false;
        Ok(ended)
    }
}

pub(crate) fn resolve(lever: &mut Connection, query: &str) -> Result<Option<(ProjectSummary, Option<ThreadSummary>)>> {
    let reply = lever.request(&ClientRequest::Projects { watch: false })?;
    let Reply::Projects { projects, hidden, .. } = reply else {
        refused(&reply);
        return Ok(None);
    };
    let Some(project) = choose(&projects, &hidden, query) else {
        return Ok(None);
    };
    let reply = lever.request(&ClientRequest::List {
        watch: false,
        archived: true,
    })?;
    let Reply::List { threads } = reply else {
        refused(&reply);
        return Ok(None);
    };
    Ok(Some((project.clone(), project.conversation(&threads).cloned())))
}

pub(crate) fn open(lever: &mut Connection, options: LaunchThread) -> Result<Ended> {
    open_for(lever, options, None, None)
}

fn open_for(
    lever: &mut Connection,
    mut options: LaunchThread,
    goal: Option<GoalWork>,
    delegate: Option<String>,
) -> Result<Ended> {
    let Some((project, conversation)) = resolve(lever, options.project.as_deref().unwrap_or_default())? else {
        return Ok(Ended::Failed);
    };
    let row = conversation.as_ref();
    let message = options.message.take();
    if goal.is_some() && row.is_none() {
        eprintln!("Open the project conversation and check its goals before starting work.");
        return Ok(Ended::Failed);
    }
    let mut destination = Destination {
        goal,
        delegate,
        id: project.id.clone(),
        retry_options: options.instance.is_some()
            || options.mode.is_some()
            || options.model.is_some()
            || options.effort.is_some()
            || options.switches.as_ref().is_some_and(|s| !s.is_empty())
            || options.cwd.is_some()
            || options.workspace.is_some(),
        options,
        start: None,
        prepare: None,
        unsent: None,
        interactive: message.is_none(),
        access: None,
        review_access: false,
    };
    eprintln!("Project conversation  {}  {}", plain(&project.name), plain(&project.id));
    let access = if let Some(row) = row {
        if row.archived {
            eprintln!("Restore this project conversation in the drawer before sending.");
            return Ok(Ended::Failed);
        }
        if !same_place(lever, &destination.options, row, &project.id)? {
            if let (Some(line), Some(key)) = (message, destination.options.request_id.take()) {
                eprintln!("The conversation is in a different folder or copy. Checking only for a saved receipt.");
                destination.options.cwd = None;
                destination.options.workspace = None;
                return destination.submit(
                    lever,
                    &mut Some(row.thread.clone()),
                    line,
                    key,
                    &mut ThreadActivity::default(),
                    true,
                );
            }
            eprintln!("This conversation keeps its working folder. Use launch for a separate thread.");
            return Ok(Ended::Failed);
        }
        destination.options.cwd = None;
        destination.options.workspace = Some(match &row.copy {
            Some(copy) => LaunchWorkspace::ExistingCopy {
                id: Some(copy.copy_id.clone()),
                path: Some(row.cwd.clone()),
            },
            None => LaunchWorkspace::Root {
                folder: Some(row.cwd.clone()),
            },
        });
        destination.options.mode.clone().or_else(|| row.mode.clone())
    } else {
        if !destination.place(lever)? {
            return Ok(Ended::Failed);
        }
        let Some(start) = read_start(lever, &destination.options, project.start.clone())? else {
            return Ok(Ended::Failed);
        };
        let mode = start.access.clone();
        destination.start = Some(start);
        Some(mode)
    };
    if let Some(mode) = access.as_deref() {
        show_access(mode);
        if mode == CONFIGURED_ACCESS && destination.interactive {
            eprintln!("Type your message to check access before sending.");
        }
    }
    destination.access = access;
    let mut thread = row.map(|row| row.thread.clone());
    match message {
        Some(line) => destination.send(lever, &mut thread, line, &mut ThreadActivity::default()),
        None => lines(lever, thread.as_deref(), Selection::default(), Some(destination)),
    }
}
