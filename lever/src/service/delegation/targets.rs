use super::super::decode::MainCaller;
use super::super::delegate_access::{FORBIDS_READING, NO_LIMITED_SESSION, exceeds_giver, give, opened, same_harness};
use super::super::instances::{ProjectCheck, ProjectResult};
use super::super::proposed::Given;
use super::super::sides;
use super::super::wire::{ReplyFrame, RequestOutcome, default_cwd, error_outcome};
use super::ordinary::Giving;
use super::{CatalogDirectory, LIMITED_ACCESS, Service, ThreadMeta, factory, storage};
use crate::agent_home::Roster;
use crate::project::{ProjectError, StartFolders};
use crowbar_protocol::lever::{
    DelegateAccess, DelegateModel, DelegateStatus, DelegateTarget, ErrorCode, HarnessInstanceConfig, InstanceState,
    ProjectDelegation, ReadOnlyTarget, Reply, SavedDelegates,
};

pub(in crate::service) struct TargetsQuery<'a> {
    pub(in crate::service) thread: Option<&'a str>,
    pub(in crate::service) project: Option<&'a str>,
    pub(in crate::service) cwd: Option<&'a str>,
    pub(in crate::service) parent_instance: Option<&'a str>,
    pub(in crate::service) parent_mode: Option<&'a str>,
    pub(in crate::service) instance: Option<&'a str>,
}

pub(super) struct ScopedRoster<'a> {
    pub(super) roster: &'a Roster,
    pub(super) project: Option<String>,
}

pub(super) struct Asking<'a> {
    pub(super) thread: Option<&'a str>,
    pub(super) saved: Option<&'a ThreadMeta>,
    pub(super) instance: Option<&'a str>,
    pub(super) mode: Option<&'a str>,
}

fn reply(reply: Reply) -> RequestOutcome {
    RequestOutcome {
        reply: Some(reply.into()),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

impl Service {
    pub(in crate::service) fn handle_targets(
        &mut self,
        peer: u64,
        query: TargetsQuery<'_>,
        caller: Option<Box<MainCaller>>,
    ) -> RequestOutcome {
        let (parent, query_cwd) = match query.thread {
            Some(tid) => match self.delegate_parent(tid) {
                Ok(parent) => {
                    let cwd = parent.cwd.clone();
                    (Some(parent), cwd)
                }
                Err(outcome) => return outcome,
            },
            None => (None, query.cwd.map_or_else(default_cwd, str::to_owned)),
        };
        if self.delegation_settings().is_none() {
            return self.targets(&query, parent.as_ref(), &query_cwd, Some(&[]), None, None);
        }
        if let Err(outcome) = self.instances_for_query(query.instance) {
            return outcome;
        }
        let copy = match query.thread {
            Some(tid) => self.recorded().copy_for_thread(tid),
            None => self.recorded().copy_in_path(&query_cwd),
        };
        let copy = match copy {
            Ok(copy) => copy,
            Err(error @ ProjectError::Storage(_)) => {
                return error_outcome(error.code(), error.message());
            }
            Err(_) => {
                return self.targets(&query, parent.as_ref(), &query_cwd, None, None, None);
            }
        };
        let has_home = self.pending_actions().has_agent_home();
        let rules = self.project_delegation();
        if copy.is_none()
            && query.project.is_none()
            && !has_home
            && rules.is_empty()
            && self
                .recorded()
                .reserved_project_folders()
                .is_ok_and(|roots| !self.catalog_needs_folder(&roots))
        {
            return self.targets(
                &query,
                parent.as_ref(),
                &query_cwd,
                Some(&[]),
                None,
                Some(ScopedRoster {
                    roster: &Roster::default(),
                    project: None,
                }),
            );
        }
        self.check_project_folders(
            peer,
            ProjectCheck::Targets {
                caller,
                thread: query.thread.map(str::to_owned),
                project: query.project.map(str::to_owned),
                parent_instance: query.parent_instance.map(str::to_owned),
                parent_mode: query.parent_mode.map(str::to_owned),
                instance: query.instance.map(str::to_owned),
                cwd: query_cwd,
                rules: rules.to_vec(),
            },
        )
    }

    pub(in crate::service) fn checked_targets(
        &self,
        query: &TargetsQuery<'_>,
        cwd: &str,
        rules: &[ProjectDelegation],
        result: &ProjectResult,
    ) -> RequestOutcome {
        let parent = match query.thread {
            Some(tid) => match self.delegate_parent(tid) {
                Ok(parent) => Some(parent),
                Err(outcome) => return outcome,
            },
            None => None,
        };
        let effective_cwd = parent.as_ref().map_or(cwd, |p| p.cwd.as_str());
        let directory = match self.delegate_directory(query.thread, cwd, result) {
            Ok(directory) => Some(directory),
            Err(outcome)
                if outcome.reply.as_ref().and_then(ReplyFrame::refusal_code) == Some(&ErrorCode::StorageError) =>
            {
                return outcome;
            }
            Err(_) => None,
        };
        let limits = result
            .matches()
            .filter(|_| directory.is_some())
            .filter(|matches| {
                matches.len() == rules.len() && effective_cwd == cwd && self.project_delegation() == rules
            })
            .map(|matches| {
                rules
                    .iter()
                    .zip(matches)
                    .filter_map(|(rule, applies)| applies.then_some(rule))
                    .collect::<Vec<_>>()
            });
        let project = match (
            query.thread,
            &result.checked_copy,
            directory.and_then(CatalogDirectory::projects),
        ) {
            (Some(_), _, _) => None,
            (_, Some((copy, _)), _) if query.project.is_none_or(|id| id == copy.project) => Some(copy.project.clone()),
            (_, None, Some(folders)) => {
                let root = crowbar_protocol::lever::LaunchWorkspace::Root {
                    folder: Some(cwd.to_owned()),
                };
                let membership = match query.project {
                    Some(id) => self.recorded().project_for_new_thread(Some(id), Some(&root), folders),
                    None => self.recorded().starting_project(None, folders),
                };
                match membership {
                    Ok(membership) => membership.single().map(str::to_owned),
                    Err(error) => return error_outcome(error.code(), error.message()),
                }
            }
            _ if query.project.is_some() => {
                return error_outcome(ErrorCode::ProjectError, "Choose an available project folder.");
            }
            _ => None,
        };
        let saved = limits.as_ref().and_then(|_| {
            let roster = result.roster.as_ref()?.as_ref().ok()?;
            Some(ScopedRoster { roster, project })
        });
        self.targets(
            query,
            parent.as_ref(),
            effective_cwd,
            limits.as_deref(),
            directory.and_then(|dir| dir.folders),
            saved,
        )
    }

    pub(super) fn target_giver(&self, asking: &Asking<'_>) -> Result<(Option<Giving<'_>>, String), RequestOutcome> {
        let Asking {
            thread,
            saved,
            instance: parent_instance,
            mode: parent_mode,
        } = *asking;
        let record = self.recorded();
        let Some((tid, parent)) = thread.zip(saved) else {
            let id = parent_instance
                .map(str::to_owned)
                .or_else(|| self.default_instance_id());
            let instance = id.as_deref().and_then(|id| self.instance_config(id));
            let mode = parent_mode.map_or_else(
                || {
                    id.as_deref()
                        .map_or_else(|| self.default_mode(), |id| self.instance_start_mode(id))
                },
                str::to_owned,
            );
            let giving = instance
                .filter(|instance| instance.enabled && sides::known(&mode))
                .map(|instance| Giving {
                    instance,
                    mode: mode.clone(),
                    limited: None,
                    unreviewed: super::super::delegate_access::Unreviewed::Ask,
                });
            return Ok((giving, mode));
        };
        let as_saved = parent_instance.is_none() && parent_mode.is_none();
        let session = parent.session_owner();
        let id = if as_saved {
            session
        } else {
            parent_instance.unwrap_or(&parent.harness_instance)
        };
        let mode = parent_mode.unwrap_or(&parent.mode);
        let instance = self
            .instance_config(id)
            .filter(|instance| instance.enabled && sides::known(mode));
        let confirmed = if as_saved {
            self.results_fit(tid, parent).map_err(storage)?
        } else {
            let source = record.source_access(tid, &parent.cwd).map_err(storage)?;
            self.stands_under_parents(tid).map_err(storage)?
                && !parent.has_pending_move()
                && !self.giver_changes(tid)
                && !record.archived(tid).map_err(storage)?
                && instance.is_some_and(|instance| {
                    !instance.kind.configured_access() || parent_mode.is_some() || session == id && source
                })
        };
        let giving = match instance.filter(|_| confirmed) {
            Some(instance) => {
                let effective = if mode == parent.mode {
                    self.access_now(tid, mode)
                } else {
                    mode.to_owned()
                };
                Some(Giving {
                    limited: self.own_limit(tid, &instance.id)?,
                    unreviewed: self.unreviewed(tid, &effective).map_err(storage)?,
                    instance,
                    mode: effective,
                })
            }
            None => None,
        };
        Ok((giving, mode.to_owned()))
    }

    fn targets(
        &self,
        query: &TargetsQuery<'_>,
        parent: Option<&ThreadMeta>,
        cwd: &str,
        limits: Option<&[&ProjectDelegation]>,
        folders: Option<&StartFolders>,
        saved: Option<ScopedRoster<'_>>,
    ) -> RequestOutcome {
        let directory = CatalogDirectory {
            cwd: Some(cwd),
            folders,
        };
        let (giving, parent_mode) = match self.target_giver(&Asking {
            thread: query.thread,
            saved: parent,
            instance: query.parent_instance,
            mode: query.parent_mode,
        }) {
            Ok(giver) => giver,
            Err(outcome) => return outcome,
        };
        let filter = query.instance.filter(|_| saved.is_none());
        let instances = match self.instances_for_query(filter) {
            Ok(instances) => instances,
            Err(outcome) => return outcome,
        };
        let giving = giving.as_ref();
        let thread = query.thread.unwrap_or_default().to_owned();
        let delegation = self.delegation_settings().map(|settings| settings.when);
        let mut targets: Vec<_> = instances
            .iter()
            .map(|inst| self.delegate_target(inst, directory, limits, giving))
            .collect();
        let mut saved = saved
            .zip(giving)
            .and_then(|(saved, giving)| self.saved_delegates(query.thread, directory, limits, saved, giving, &targets));
        if let Some(instance) = query.instance {
            targets.retain(|target| target.instance == instance);
            if let Some(saved) = &mut saved {
                saved.roles.retain(|id, _| id == instance);
                saved.members.retain(|member| member.target.instance == instance);
            }
        }
        let copies = match (query.thread, parent, giving) {
            (Some(thread), Some(parent), Some(giving)) => match self.copy_offer(thread, parent, giving, &targets) {
                Ok(copies) => copies,
                Err(outcome) => return outcome,
            },
            _ => None,
        };
        let capacity = match query.thread.filter(|thread| {
            has_delegate_choice(&targets, saved.as_deref())
                || giving.is_some()
                    && query.instance.is_none()
                    && limits.is_some_and(<[_]>::is_empty)
                    && !self.paired_targets(thread).is_empty()
        }) {
            Some(thread) => match self.delegate_capacity(thread, directory) {
                Ok(capacity) => Some(capacity),
                Err(outcome)
                    if outcome.reply.as_ref().and_then(ReplyFrame::refusal_code) == Some(&ErrorCode::StorageError) =>
                {
                    None
                }
                Err(outcome) => return outcome,
            },
            None => None,
        };
        reply(Reply::DelegateTargets {
            saved,
            thread,
            parent_mode: giving.map_or(parent_mode, |giving| giving.mode.clone()),
            delegation,
            capacity,
            copies,
            targets,
        })
    }

    pub(super) fn saved_delegates(
        &self,
        thread: Option<&str>,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
        ScopedRoster { roster, project }: ScopedRoster<'_>,
        giving: &Giving<'_>,
        targets: &[DelegateTarget],
    ) -> Option<Box<SavedDelegates>> {
        if giving.limited.is_some() {
            return None;
        }
        let project = match thread {
            Some(thread) => self.recorded().delegation_project(thread).ok()?,
            None => project,
        };
        let mut saved = SavedDelegates {
            revision: roster.revision.clone(),
            ..Default::default()
        };
        for target in targets {
            let context = self.definition_context(&target.instance, project.clone());
            let roles = roster.offers(&context).ok()?;
            saved.roles.insert(target.instance.clone(), roles);
        }
        let context = self.definition_context(&giving.instance.id, project.clone());
        let mut teams = roster.teams(&context).ok()?;
        for team in &mut teams {
            if team.problem.is_none() {
                team.problem = team
                    .members
                    .iter()
                    .find_map(|member| saved.member_problem(member, targets));
            }
        }
        saved.teams = teams;
        if let Some((thread, project)) = thread.zip(project.as_deref()) {
            saved.members = self
                .recorded()
                .teammates(thread, project)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|member| self.returning_teammate(thread, directory, limits, giving, member))
                .filter(|member| {
                    saved
                        .check_role(
                            &member.role,
                            &member.target,
                            member.access,
                            member.mode.as_deref(),
                            targets,
                        )
                        .is_ok()
                })
                .collect();
        }
        Some(Box::new(saved))
    }

    pub(super) fn read_only_offer(
        &self,
        inst: &HarnessInstanceConfig,
        cwd: &str,
    ) -> Result<DelegateAccess, &'static str> {
        let version = self.instance_status(inst).version;
        let version = version.as_deref();
        if let Some((_, reason)) = self.read_only_block(inst, version, cwd) {
            return Err(reason);
        }
        if factory::limited_efforts(inst, version).is_empty() {
            return Err(NO_LIMITED_SESSION);
        }
        Ok(factory::best_limit(inst, version, cwd))
    }

    fn read_only_block(
        &self,
        inst: &HarnessInstanceConfig,
        version: Option<&str>,
        cwd: &str,
    ) -> Option<(DelegateStatus, &'static str)> {
        factory::limited_block(inst, version).or_else(|| {
            self.forbidden_modes(&inst.id, cwd)
                .contains(&LIMITED_ACCESS.id())
                .then_some((DelegateStatus::UnsupportedSettings, FORBIDS_READING))
        })
    }

    pub(super) fn delegate_target(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
        giving: Option<&Giving<'_>>,
    ) -> DelegateTarget {
        let (status, models) = self.ordinary_models(inst, directory, limits);
        let mut target = DelegateTarget {
            instance: inst.id.clone(),
            name: inst.name.clone(),
            status,
            detail: None,
            access: None,
            mode: None,
            allows: None,
            why: None,
            messages: false,
            models,
            read_only: None,
        };
        let Some(giving) = giving else {
            if status == DelegateStatus::Available {
                target.status = DelegateStatus::IncompatibleAccess;
            }
            return target;
        };
        let cwd = directory.cwd.unwrap_or_default();
        let giver = giving.giver();
        let mut read_only = self.read_only_target(inst, directory, limits);
        read_only.access.retain(|access| !exceeds_giver(&giver, *access));
        let given = give(
            Some(&giver),
            same_harness(giving.instance, inst),
            inst.kind,
            None,
            self.read_only_offer(inst, cwd),
            &self.delegate_policy(giving, inst, cwd),
        );
        match given {
            Ok(Given::Parent(mode)) => {
                if status == DelegateStatus::Available {
                    if factory::is_auto(&mode) {
                        target
                            .models
                            .retain(|model| self.auto_unavailable(&inst.id, cwd, Some(&model.id)).is_none());
                        if target.models.is_empty() {
                            target.status = DelegateStatus::IncompatibleAccess;
                            target.detail = Some(crowbar_protocol::lever::MODEL_WITHOUT_AUTO.into());
                            target.read_only = Some(read_only);
                            return target;
                        }
                    }
                    if factory::is_auto(&giving.mode) && super::super::thread_access::acts_freely(&mode) {
                        target.why = Some(super::plan::UNREVIEWED.to_owned());
                    }
                    target.access = Some(DelegateAccess::Parent);
                    target.allows = Some(factory::ordinary_access(&mode));
                    target.mode = Some(mode);
                    target.messages = self.callers_unknown(None, inst).is_none();
                }
            }
            Err(reason) if read_only.status == DelegateStatus::Available && read_only.access.is_empty() => {
                target.status = DelegateStatus::IncompatibleAccess;
                target.detail = Some(reason);
                return target;
            }
            other => {
                target.status = read_only.status;
                target.detail.clone_from(&read_only.detail);
                target.models.clone_from(&read_only.models);
                match other {
                    Ok(Given::Limited(access, why)) if read_only.status == DelegateStatus::Available => {
                        target.access = Some(access);
                        target.mode = Some(LIMITED_ACCESS.id());
                        target.allows = Some(factory::limited_access(inst, access, cwd));
                        target.why = why.map(str::to_owned);
                        target.messages = read_only.messages;
                    }
                    Err(reason) if read_only.detail.is_some() || read_only.status == DelegateStatus::Unverified => {
                        target.detail = Some(reason);
                    }
                    _ => {}
                }
            }
        }
        if target.status == DelegateStatus::Available || read_only.status == DelegateStatus::Available {
            target.read_only = Some(read_only);
        }
        target
    }

    pub(super) fn read_only_target(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
    ) -> ReadOnlyTarget {
        let instance = self.instance_status(inst);
        let cwd = directory.cwd.unwrap_or_default();
        let block = self.read_only_block(inst, instance.version.as_deref(), cwd);
        let supported = if block.is_some() {
            &[]
        } else {
            factory::limited_efforts(inst, instance.version.as_deref())
        };
        let (status, models) = match self.offered_models(inst, directory, limits, instance.state, supported) {
            Err(
                DelegateStatus::NotSignedIn
                | DelegateStatus::CatalogUnknown
                | DelegateStatus::NoModelSelection
                | DelegateStatus::NoModels,
            ) if let Some((status, _)) = block
                && (status != DelegateStatus::Unverified || instance.version.is_some()) =>
            {
                (status, Vec::new())
            }
            Err(status) => (status, Vec::new()),
            Ok(models) if !supported.is_empty() => (DelegateStatus::Available, models),
            Ok(models) => (block.map_or(DelegateStatus::Unverified, |(status, _)| status), models),
        };
        let available = status == DelegateStatus::Available;
        let offer = self.read_only_offer(inst, cwd);
        ReadOnlyTarget {
            status,
            detail: block
                .filter(|(blocked, _)| *blocked == status)
                .map(|(_, reason)| reason.to_owned()),
            access: offer.ok().filter(|_| available).map_or_default(|best| {
                DelegateAccess::LIMITS
                    .into_iter()
                    .filter(|access| opened(inst.kind, best, *access).is_ok())
                    .collect()
            }),
            messages: available && factory::can_collaborate(inst.kind),
            models,
        }
    }

    pub(super) fn ordinary_models(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
    ) -> (DelegateStatus, Vec<DelegateModel>) {
        let state = self.instance_status(inst).state;
        match self.offered_models(inst, directory, limits, state, &[]) {
            Err(status) => (status, Vec::new()),
            Ok(models) => {
                let models: Vec<_> = models
                    .into_iter()
                    .filter(|model| model.efforts.as_ref().is_some_and(|levels| !levels.is_empty()))
                    .collect();
                let status = if models.is_empty() {
                    DelegateStatus::NoModels
                } else {
                    DelegateStatus::Available
                };
                (status, models)
            }
        }
    }

    fn offered_models(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
        state: InstanceState,
        supported: &[&str],
    ) -> Result<Vec<DelegateModel>, DelegateStatus> {
        if !inst.enabled {
            return Err(DelegateStatus::Off);
        }
        self.delegate_permission(&inst.id, limits)?;
        let instance = &inst.id;
        let dir = self.models_dir(instance, directory.cwd);
        let folders = directory
            .session()
            .filter(|_| !self.uses_unscoped_catalog(instance, &dir));
        let catalog = self
            .matching_model_catalog(instance, &dir, folders)
            .filter(|_| !self.any_free_models_stale_for(instance) && !self.models_refresh_pending(instance));
        match state.for_work(inst.kind) {
            InstanceState::Off => return Err(DelegateStatus::Off),
            InstanceState::Locked => return Err(DelegateStatus::Locked),
            InstanceState::NotInstalled => return Err(DelegateStatus::NotInstalled),
            InstanceState::UnsupportedVersion => return Err(DelegateStatus::UnsupportedVersion),
            InstanceState::CheckingSignIn => return Err(DelegateStatus::CheckingSignIn),
            InstanceState::SignInUnknown => return Err(DelegateStatus::SignInUnknown),
            InstanceState::NotSignedIn => {
                let provider = factory::describe(inst.kind).live_models_imply_signin
                    && catalog.is_some_and(|c| c.supported && !c.models.is_empty());
                if !provider && !self.free_hosted_models_for(instance) {
                    return Err(DelegateStatus::NotSignedIn);
                }
            }
            InstanceState::SignedIn | InstanceState::Ready => {}
        }
        let catalog = catalog.ok_or(DelegateStatus::CatalogUnknown)?;
        if !catalog.supported {
            return Err(DelegateStatus::NoModelSelection);
        }
        let models: Vec<_> = self
            .customized_models_for(instance, catalog, false)
            .into_iter()
            .filter(|m| !m.added && (supported.is_empty() || factory::limited_model(inst.kind, &m.id)))
            .map(|m| DelegateModel {
                efforts: self.effort_levels(instance, &dir, &m.id).map(|levels| {
                    levels
                        .iter()
                        .filter(|level| supported.is_empty() || supported.contains(&level.id.as_str()))
                        .map(|level| level.id.clone())
                        .collect()
                }),
                id: m.id,
            })
            .filter(|model| supported.is_empty() || model.efforts.as_ref().is_some_and(|levels| !levels.is_empty()))
            .collect();
        if models.is_empty() {
            return Err(DelegateStatus::NoModels);
        }
        Ok(models)
    }
}

pub(in crate::service) fn has_delegate_choice(targets: &[DelegateTarget], saved: Option<&SavedDelegates>) -> bool {
    saved.is_some_and(|saved| !saved.members.is_empty())
        || targets.iter().any(|target| {
            target.status == DelegateStatus::Available
                || target
                    .read_only
                    .as_ref()
                    .is_some_and(|limited| limited.status == DelegateStatus::Available)
        })
}
