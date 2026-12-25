use super::super::instances::{
    AssignmentCheck, COPY_CHANGED, CheckedTaskCopy, CopyOrder, CopyOrders, FolderRules, Preparing, ProjectResult, Slot,
};
use super::super::proposed::Place;
use super::super::thread_access::acts_freely;
use super::super::wire::{ReplyFrame, RequestOutcome};
use super::super::workspace::copy_request;
use super::place::NO_PROJECT;
use super::refusal::{Refusal, UNVERIFIED, denied};
use super::{FolderFingerprint, ProjectError, Service, ThreadMeta, storage};
use crate::factory;
use crate::log::Log;
use crate::observation::Observation;
use crate::project::copies::{CopyPlan, CopySource, CopyTask};
use crate::settings::to_harness_config;
use crate::store::{CheckedFolder, DelegateGroup, PlacesTaken, TakenCopy};
use crowbar_protocol::lever::{Assignment, CopyFolder, DelegateStatus, LaunchCopy, ProjectCopy};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

pub(super) enum Taken {
    Folder,
    Copy(Box<TakenCopy>),
    ToMake,
}

pub(super) struct Copied {
    project: String,
    source: CopyFolder,
    managed: Option<Box<ProjectCopy>>,
}

impl Copied {
    pub(super) fn root(&self) -> &str {
        self.managed
            .as_ref()
            .map_or(&self.source.path, |copy| &copy.working.path)
    }
}

fn preparing(copies: usize, project: &str) -> String {
    if copies == 1 {
        format!("Preparing a copy of {project} for the delegate.")
    } else {
        format!("Preparing {copies} copies of {project} for the delegates.")
    }
}

pub(super) fn no_copy(reason: &str) -> String {
    let stop = if reason.ends_with('.') { "" } else { "." };
    format!("A copy could not be made. {reason}{stop} Nothing was sent.")
}

pub(super) fn not_made(reason: &str) -> Refusal {
    denied(no_copy(reason))
}

impl Service {
    pub(super) fn copied_folder(&self, thread: &str, parent: &ThreadMeta, mode: &str) -> Result<Copied, Refusal> {
        let record = self.recorded();
        let unavailable = |error: ProjectError| match error {
            ProjectError::Storage(error) => Refusal::Request(storage(error)),
            _ => denied(DelegateStatus::ProjectUnavailable.label()),
        };
        let copied = match record.copy_for_thread(thread).map_err(unavailable)? {
            Some((copy, _)) => Copied {
                project: copy.project.clone(),
                source: copy.source.clone(),
                managed: Some(copy),
            },
            None => {
                let (project, source) = record
                    .project_folder_around(thread, &parent.cwd)
                    .map_err(unavailable)?
                    .ok_or_else(|| denied(NO_PROJECT))?;
                Copied {
                    project,
                    source,
                    managed: None,
                }
            }
        };
        let root = copied.root();
        if root != parent.cwd && !acts_freely(mode) {
            return Err(denied(format!(
                "This thread works in {}, and a copy would hold all of {root}. Work in the folder, or give the work from a thread there.",
                parent.cwd
            )));
        }
        Ok(copied)
    }

    pub(super) fn copy_order(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        folder: &CheckedFolder,
        (choice, options): (&Assignment, &LaunchCopy),
        until: Option<Instant>,
    ) -> Result<Box<CopyOrder>, ProjectError> {
        let changed = || ProjectError::Invalid("The project or its folders changed.".into());
        let mode = self.access_now(thread, &parent.mode);
        let copied = self
            .copied_folder(thread, parent, &mode)
            .map_err(|refusal| match refusal {
                Refusal::Access(reason) => ProjectError::Invalid(reason),
                Refusal::Request(outcome) => {
                    let reason = outcome.reply.as_ref().and_then(ReplyFrame::refusal_message);
                    ProjectError::Storage(reason.unwrap_or_default().into())
                }
                _ => changed(),
            })?;
        let instance = self.instance_config(&choice.instance).ok_or_else(changed)?;
        let kind = factory::describe(instance.kind);
        let decides = |name: &&String| kind.person_settings_variables.contains(&name.as_str());
        if let Some(hidden) = instance.sensitive_env.iter().find(decides) {
            return Err(ProjectError::Invalid(format!(
                "Lever can’t tell where {} keeps its settings, because {hidden} is a sensitive variable, so it can’t check that the rules in them would hold in a copy. Work in the folder, or ask the person.",
                instance.name
            )));
        }
        let mut order = copy_request(&copied.project, &copied.source.path, options).map_err(|outcome| {
            let reason = outcome.reply.as_ref().and_then(ReplyFrame::refusal_message);
            ProjectError::Invalid(reason.unwrap_or_default().into())
        })?;
        order.key = format!("task-{}", crate::sys::random_hex(12));
        let CopyPlan::New { source, state } = self.recorded().copy_plan(&order)? else {
            return Err(changed());
        };
        if !source.same_folder(&copied.source) {
            return Err(changed());
        }
        let task = CopyTask {
            parent: thread.into(),
            from: CopyFolder {
                path: folder.cwd.clone(),
                identity: folder.identity.clone(),
            },
            harness: instance.name.clone(),
            settings: kind.settings_files,
            person: kind.person_settings(&to_harness_config(instance)),
            acts_freely: acts_freely(&mode),
            lever_settings: self.instances.settings_path().map(PathBuf::from),
        };
        Ok(Box::new(CopyOrder {
            request: order,
            source: CopySource {
                project: source,
                managed: copied.managed,
                task: Some(task),
            },
            state,
            launch: None,
            until,
        }))
    }

    pub(in crate::service) fn order_copies(
        &mut self,
        peer: u64,
        check: AssignmentCheck,
        orders: CopyOrders,
        places: usize,
        log: &mut Log,
    ) -> RequestOutcome {
        let digest = match check.request.digest() {
            Ok(digest) => digest,
            Err(error) => return storage(error),
        };
        let mut slots = BTreeMap::new();
        let mut being_made = 0;
        let project = orders
            .iter()
            .find_map(|(_, order)| Some(order.as_ref().ok()?.request.project.clone()));
        for (member, order) in orders {
            let slot = match order {
                Ok(order) => {
                    let key = order.request.key.clone();
                    let started = self.start_copy(None, *order);
                    match started.reply.as_ref().and_then(ReplyFrame::refusal_message) {
                        Some(reason) => Slot::Failed(ProjectError::Invalid(reason.into())),
                        None => {
                            being_made += 1;
                            Slot::Ordered(key)
                        }
                    }
                }
                Err(error) => Slot::Failed(error),
            };
            slots.insert(member, slot);
        }
        let (thread, turn) = (check.request.thread.clone(), check.request.turn);
        self.prepare(Preparing::new(peer, check, digest, places, slots));
        let told = project
            .filter(|_| being_made > 0)
            .and_then(|project| self.recorded().action_project(&project).ok())
            .map(|project| preparing(being_made, &project.name));
        let ended = self.turns.working_turn_number(&thread) != Some(turn);
        RequestOutcome {
            broadcasts: told.map_or_else(Vec::new, |told| {
                self.record().note(&thread, turn, "{}", &told, ended, log)
            }),
            ..RequestOutcome::default()
        }
    }

    fn allowed_in(&self, folders: &FolderRules, choice: &Assignment, checked: &CheckedTaskCopy) -> Result<(), Refusal> {
        let limits = self.delegate_project_limits(&folders.cwd, folders, Some(&checked.matches))?;
        self.delegate_permission(&choice.instance, Some(&limits))
            .map_err(Refusal::Status)
    }

    pub(super) fn taken(
        &self,
        check: &AssignmentCheck,
        member: usize,
        place: &Place,
        result: &ProjectResult,
    ) -> Result<Taken, Refusal> {
        let choice = &check.request.assignments[member];
        match place {
            Place::Folder => Ok(Taken::Folder),
            Place::Own(copy) => {
                let holds = |child: &str, checked: &CheckedTaskCopy| {
                    self.recorded().catalog_folder_matches(child, &checked.folders)
                };
                let checked = result
                    .task_copy(copy)
                    .filter(|checked| {
                        choice
                            .continue_child
                            .as_deref()
                            .is_some_and(|child| holds(child, checked))
                    })
                    .ok_or_else(|| denied(COPY_CHANGED))?;
                self.allowed_in(&check.folders, choice, checked)?;
                Ok(Taken::Copy(Box::new(TakenCopy {
                    copy: (**copy).clone(),
                    folder: FolderFingerprint::checked(&checked.folders),
                    read: None,
                    why: None,
                })))
            }
            Place::Copy { why, .. } => match self.slot(&check.request, member) {
                None if !check.prepared => Ok(Taken::ToMake),
                None | Some(Slot::Ordered(_)) => Err(denied(UNVERIFIED)),
                Some(Slot::Failed(error)) => Err(not_made(error.message())),
                Some(Slot::Made(copy, read)) => self
                    .take(&check.folders, choice, (copy, read), why.clone(), result)
                    .map(Taken::Copy),
            },
        }
    }

    pub(super) fn take(
        &self,
        folders: &FolderRules,
        choice: &Assignment,
        (copy, read): (&ProjectCopy, &Option<Observation>),
        why: Option<String>,
        result: &ProjectResult,
    ) -> Result<Box<TakenCopy>, Refusal> {
        let checked = result.task_copy(copy).ok_or_else(|| not_made(COPY_CHANGED))?;
        self.allowed_in(folders, choice, checked)?;
        Ok(Box::new(TakenCopy {
            copy: copy.clone(),
            folder: FolderFingerprint::checked(&checked.folders),
            read: read.clone(),
            why,
        }))
    }

    pub(in crate::service) fn places_taken(
        &self,
        thread: &str,
        except: Option<&str>,
        request: Option<&DelegateGroup>,
    ) -> Result<Option<PlacesTaken>, String> {
        let record = self.recorded();
        let Some(mut taken) = record.places_taken(thread, except)? else {
            return Ok(None);
        };
        for (giver, places) in self.places_held(request) {
            if giver == thread {
                taken.parent += places;
            }
            if record.origin(giver)? == record.origin(thread)? {
                taken.branch += places;
            }
        }
        Ok(Some(taken))
    }
}
