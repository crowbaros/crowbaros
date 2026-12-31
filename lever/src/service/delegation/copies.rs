use super::super::instances::{
    AssignmentCheck, COPY_CHANGED, CheckedTaskCopy, CopyOrder, CopyOrders, FolderRules, Preparing, ProjectResult, Slot,
};
use super::super::proposed::Place;
use super::super::thread_access::acts_freely;
use super::super::wire::{ReplyFrame, RequestOutcome};
use super::super::workspace::copy_request;
use super::place::{ANOTHER_PROJECT, NO_PROJECT, files_named, with_way_out};
use super::refusal::{Refusal, UNVERIFIED, denied};
use super::{FolderFingerprint, ProjectError, Service, ThreadMeta, storage};
use crate::factory;
use crate::observation::Observation;
use crate::project::copies::{CopyPlan, CopySource, CopyTask};
use crate::settings::to_harness_config;
use crate::store::{CheckedFolder, CopyAdmission, DelegateGroup, PlacesTaken, TakenAlternative, TakenCopy};
use crowbar_protocol::lever::{
    Assignment, CopyFolder, CreateProjectCopy, DelegateStatus, HarnessInstanceConfig, LaunchCopy, LaunchWorkspace,
    ProjectCopy,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

pub(super) enum Taken {
    Folder,
    Copy(Box<TakenCopy>),
    ToMake(Box<LaunchCopy>, Option<(String, Box<ProjectCopy>)>),
}

pub(super) struct Copied {
    pub(super) project: String,
    pub(super) source: CopyFolder,
    pub(super) managed: Option<Box<ProjectCopy>>,
}

pub(super) struct Ready<'a> {
    pub(super) copied: Copied,
    source: CopyFolder,
    order: CreateProjectCopy,
    state: PathBuf,
    instance: &'a HarnessInstanceConfig,
    acts_freely: bool,
}

impl Copied {
    pub(super) fn root(&self) -> &str {
        self.managed
            .as_ref()
            .map_or(&self.source.path, |copy| &copy.working.path)
    }
}

fn preparing(copies: usize, project: &str, updating: bool) -> String {
    if updating && copies == 1 {
        format!("Updating the delegate’s copy of {project}.")
    } else if updating {
        format!("Updating {copies} copies of {project} for the delegates.")
    } else if copies == 1 {
        format!("Preparing a copy of {project} for the delegate.")
    } else {
        format!("Preparing {copies} copies of {project} for the delegates.")
    }
}

pub(super) fn no_copy(reason: &str, lever_chose: bool) -> String {
    let stop = if reason.ends_with('.') { "" } else { "." };
    with_way_out(
        format!("A copy could not be made. {reason}{stop} Nothing was sent."),
        lever_chose,
    )
}

fn update_refused(reason: &str) -> Refusal {
    denied(format!(
        "The child’s copy could not be updated. {reason} This child did not get the assignment. Start a fresh child in a new copy."
    ))
}

pub(super) fn not_made(reason: &str, lever_chose: bool) -> Refusal {
    denied(no_copy(reason, lever_chose))
}

impl Service {
    pub(super) fn copied_folder(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        mode: &str,
        admitted: Option<CopyAdmission<'_>>,
    ) -> Result<Copied, Refusal> {
        let record = self.recorded();
        let unavailable = |error: ProjectError| match error {
            ProjectError::Storage(error) => Refusal::Request(storage(error)),
            _ => denied(DelegateStatus::ProjectUnavailable.label()),
        };
        let owner = admitted.and_then(|admitted| admitted.owner);
        let copied = match record.copy_for_thread(thread).map_err(unavailable)? {
            Some((copy, _))
                if owner.is_some_and(|owner| owner != copy.project)
                    || record.in_another_project(thread, &copy).map_err(unavailable)? =>
            {
                return Err(denied(ANOTHER_PROJECT));
            }
            Some((copy, _)) if owner.is_none() && !record.copy_source_visible(&copy).map_err(unavailable)? => {
                return Err(denied(DelegateStatus::ProjectUnavailable.label()));
            }
            Some((copy, _)) if admitted.is_some_and(|admitted| !admitted.verifies(&copy.source, Some(&copy))) => {
                return Err(denied(COPY_CHANGED));
            }
            Some((copy, _)) => Copied {
                project: copy.project.clone(),
                source: copy.source.clone(),
                managed: Some(copy),
            },
            None => {
                let (project, source) = record
                    .project_folder_around(thread, &parent.cwd, admitted)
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

    pub(super) fn copy_ready(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        (choice, options): (&Assignment, &LaunchCopy),
        admitted: Option<CopyAdmission<'_>>,
    ) -> Result<Ready<'_>, ProjectError> {
        let changed = || ProjectError::Invalid("The project or its folders changed.".into());
        let mode = self.access_now(thread, &parent.mode);
        let copied = self
            .copied_folder(thread, parent, &mode, admitted)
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
        if source != copied.source {
            return Err(changed());
        }
        Ok(Ready {
            copied,
            source,
            order,
            state,
            instance,
            acts_freely: acts_freely(&mode),
        })
    }

    pub(super) fn copy_order(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        folder: &CheckedFolder,
        chosen: (&Assignment, &LaunchCopy),
        until: Option<Instant>,
        admitted: Option<CopyAdmission<'_>>,
    ) -> Result<Box<CopyOrder>, ProjectError> {
        let Ready {
            copied,
            source,
            order,
            state,
            instance,
            acts_freely,
        } = self.copy_ready(thread, parent, chosen, admitted)?;
        let kind = factory::describe(instance.kind);
        let task = CopyTask {
            parent: thread.into(),
            from: CopyFolder {
                path: folder.cwd.clone(),
                identity: folder.identity.clone(),
            },
            harness: instance.name.clone(),
            settings: kind.settings_files,
            person: kind.person_settings(&to_harness_config(instance)),
            acts_freely,
            lever_settings: self.instances.settings_path().map(PathBuf::from),
        };
        Ok(Box::new(CopyOrder {
            request: order,
            source: CopySource {
                project: source,
                managed: copied.managed,
                saved: None,
                task: Some(task),
            },
            state,
            launch: None,
            update: None,
            until,
        }))
    }

    pub(in crate::service) fn order_copies(
        &mut self,
        peer: u64,
        check: AssignmentCheck,
        orders: CopyOrders,
        places: usize,
    ) -> RequestOutcome {
        let digest = match check.request.digest() {
            Ok(digest) => digest,
            Err(error) => return storage(error),
        };
        let mut slots = BTreeMap::new();
        let mut being_made = 0;
        let mut updating = true;
        let project = orders
            .iter()
            .find_map(|(_, order)| Some(order.as_ref().ok()?.request.project.clone()));
        for (member, order) in orders {
            let slot = match order {
                Ok(order) => {
                    let key = order.request.key.clone();
                    let update = order.update.is_some();
                    let started = self.start_copy(None, *order);
                    match started.reply.as_ref().and_then(ReplyFrame::refusal_message) {
                        Some(reason) => Slot::Failed(ProjectError::Invalid(reason.into())),
                        None => {
                            being_made += 1;
                            updating &= update;
                            Slot::Ordered(key)
                        }
                    }
                }
                Err(error) => Slot::Failed(error),
            };
            slots.insert(member, slot);
        }
        if check.prepared {
            return if self.prepare_more(peer, check, &digest, slots) {
                RequestOutcome::default()
            } else {
                super::refused(UNVERIFIED)
            };
        }
        let writers = check.request.assignments.iter().zip(&check.proposed);
        let shared = writers
            .filter(|(_, member)| member.shares_the_folder())
            .flat_map(|(choice, _)| files_named(&check.folders.cwd, choice))
            .map(|(_, full)| full)
            .collect();
        let mut entry = Preparing::new(peer, check, digest, (places, shared), slots);
        let told = project
            .filter(|_| being_made > 0)
            .and_then(|project| self.recorded().action_project(&project).ok())
            .map(|project| entry.tell(preparing(being_made, &project.name, updating)));
        self.prepare(entry);
        RequestOutcome {
            broadcasts: told.into_iter().collect(),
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
            Place::Folder | Place::SystemCopy => Ok(Taken::Folder),
            Place::Own(copy) => {
                let child = choice.continue_child.as_ref().ok_or_else(|| denied(UNVERIFIED))?;
                let checked = result
                    .task_copy(copy)
                    .and_then(|checked| {
                        self.recorded()
                            .catalog_folder_matches(child, &checked.folders)
                            .then_some(checked)
                            .ok_or(COPY_CHANGED)
                    })
                    .map_err(|reason| {
                        if reason == crate::project::copies::INTERRUPTED_UPDATE {
                            return denied(reason);
                        }
                        if choice.workspace.is_some() {
                            update_refused(reason)
                        } else {
                            denied(reason)
                        }
                    })?;
                self.allowed_in(&check.folders, choice, checked)?;
                let (copy, read) = if let Some(LaunchWorkspace::Copy(options)) = &choice.workspace {
                    match self.slot(&check.request, member) {
                        None if !check.prepared => {
                            let mut options = options.clone();
                            options.exclude.clone_from(&copy.requested_exclusions);
                            return Ok(Taken::ToMake(options, Some((child.clone(), copy.clone()))));
                        }
                        Some(Slot::Updated(review)) if review.copy.id == copy.id => {
                            (review.copy.clone(), review.read.clone())
                        }
                        Some(Slot::Failed(error)) => return Err(update_refused(error.message())),
                        _ => return Err(denied(UNVERIFIED)),
                    }
                } else {
                    ((**copy).clone(), None)
                };
                Ok(Taken::Copy(Box::new(TakenCopy {
                    alternative: None,
                    copy,
                    folder: FolderFingerprint::checked(&checked.folders),
                    read,
                    why: None,
                })))
            }
            Place::Copy { why, options, .. } => match self.slot(&check.request, member) {
                None => Ok(Taken::ToMake(options.clone(), None)),
                Some(Slot::Ordered(_) | Slot::Updated(_)) => Err(denied(UNVERIFIED)),
                Some(Slot::Failed(error)) => Err(not_made(error.message(), why.is_some())),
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
        let checked = result
            .task_copy(copy)
            .map_err(|reason| not_made(reason, why.is_some()))?;
        self.allowed_in(folders, choice, checked)?;
        Ok(Box::new(TakenCopy {
            alternative: checked.basis.as_ref().map(|basis| {
                let git = copy.git.as_ref();
                let details = crowbar_protocol::lever::Alternative {
                    project: copy.project.clone(),
                    source_identity: copy.source.identity.clone(),
                    working_identity: copy.working.identity.clone(),
                    basis: basis.revision.clone(),
                    observed: read.as_ref().map_or(copy.created_at, |read| read.at),
                    source_revision: git.and_then(|git| git.source_revision.clone()),
                    start_revision: git
                        .and_then(|git| git.start_revision.clone().or_else(|| git.base_revision.clone())),
                    decision: 0,
                    chosen: None,
                };
                Box::new(TakenAlternative {
                    details,
                    paths: basis.paths.clone(),
                })
            }),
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
