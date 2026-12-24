use super::super::decode::MainCaller;
use super::super::delegate_access::{NO_LIMITED_SESSION, UNCONFIRMED, give, opened, same_harness};
use super::super::instances::{ProjectCheck, ProjectResult, TargetList};
use super::super::proposed::Given;
use super::super::sides;
use super::super::wire::{ReplyFrame, RequestOutcome, default_cwd, error_outcome};
use super::work::Giving;
use super::{CatalogDirectory, REVIEW_ACCESS, Service, ThreadMeta, factory, storage};
use crate::project::{Folder, ProjectError};
use crowbar_protocol::lever::{
    AccessMode, DelegateAccess, DelegateTarget, ErrorCode, HarnessInstanceConfig, InstanceState, ProjectDelegation,
    ReadOnlyTarget, Reply, ReviewModel, ReviewStatus, ReviewTarget, mode_can_write,
};

pub(in crate::service) struct TargetsQuery<'a> {
    pub(in crate::service) list: TargetList,
    pub(in crate::service) thread: Option<&'a str>,
    pub(in crate::service) cwd: Option<&'a str>,
    pub(in crate::service) in_copy: bool,
    pub(in crate::service) parent_instance: Option<&'a str>,
    pub(in crate::service) parent_mode: Option<&'a str>,
    pub(in crate::service) instance: Option<&'a str>,
}

/// A parent as a list or a message describes it, saved already or not.
pub(super) struct Asking<'a> {
    pub(super) thread: Option<&'a str>,
    pub(super) saved: Option<&'a ThreadMeta>,
    pub(super) cwd: &'a str,
    pub(super) in_copy: bool,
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
            Some(tid) => match self.review_parent(tid) {
                Ok(parent) => {
                    let cwd = parent.cwd.clone();
                    (Some(parent), cwd)
                }
                Err(outcome) => return outcome,
            },
            None => (None, query.cwd.map_or_else(default_cwd, str::to_owned)),
        };
        if self.delegation_settings().is_none() {
            return self.targets(&query, parent.as_ref(), &query_cwd, Some(&[]), None);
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
                return self.targets(&query, parent.as_ref(), &query_cwd, None, None);
            }
        };
        let rules = self.project_delegation();
        if copy.is_none()
            && rules.is_empty()
            && self
                .recorded()
                .reserved_project_folders()
                .is_ok_and(|roots| roots.is_empty())
        {
            return self.targets(&query, parent.as_ref(), &query_cwd, Some(&[]), None);
        }
        self.check_project_folders(
            peer,
            ProjectCheck::Targets {
                list: query.list,
                caller,
                thread: query.thread.map(str::to_owned),
                in_copy: query.in_copy,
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
            Some(tid) => match self.review_parent(tid) {
                Ok(parent) => Some(parent),
                Err(outcome) => return outcome,
            },
            None => None,
        };
        let effective_cwd = parent.as_ref().map_or(cwd, |p| p.cwd.as_str());
        let directory = match self.review_directory(query.thread, cwd, result) {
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
        self.targets(
            query,
            parent.as_ref(),
            effective_cwd,
            limits.as_deref(),
            directory.and_then(|dir| dir.folders),
        )
    }

    pub(super) fn target_giver(&self, asking: &Asking<'_>) -> Result<(Option<Giving<'_>>, String), RequestOutcome> {
        let Asking {
            thread,
            saved,
            cwd,
            instance: parent_instance,
            mode: parent_mode,
            ..
        } = *asking;
        let record = self.recorded();
        let in_copy = asking.in_copy || record.in_managed_copy(thread, cwd).map_err(storage)?;
        let Some((tid, parent)) = thread.zip(saved) else {
            let id = parent_instance
                .map(str::to_owned)
                .or_else(|| self.default_instance_id());
            let instance = id.as_deref().and_then(|id| self.instance_config(id));
            let mode = parent_mode.map_or_else(
                || {
                    let start = self.new_thread_start();
                    if start.mode.is_some() {
                        start.start_mode(instance).to_owned()
                    } else {
                        self.default_mode()
                    }
                },
                str::to_owned,
            );
            let giving = instance
                .filter(|instance| instance.enabled && sides::known(&mode))
                .map(|instance| Giving {
                    instance,
                    mode: mode.clone(),
                    in_copy,
                });
            return Ok((giving, mode));
        };
        let as_saved = parent_instance.is_none() && parent_mode.is_none();
        let session = self.resolve_session_instance(parent);
        let id = if as_saved {
            session.clone()
        } else {
            parent_instance
                .map(str::to_owned)
                .or_else(|| self.resolve_thread_instance(parent))
                .or_else(|| session.clone())
        };
        let mode = parent_mode.unwrap_or(&parent.mode);
        let instance = id
            .as_deref()
            .and_then(|id| self.instance_config(id))
            .filter(|instance| instance.enabled && sides::known(mode));
        let confirmed = if as_saved {
            self.results_fit(tid, parent).map_err(storage)?
        } else {
            let source = record.source_access(tid, &parent.cwd).map_err(storage)?;
            !parent.has_pending_move()
                && !self.session_change_pending(tid)
                && !record.archived(tid).map_err(storage)?
                && instance.is_some_and(|instance| {
                    !instance.kind.configured_access() || parent_mode.is_some() || session == id && source
                })
        };
        let giving = instance.filter(|_| confirmed).map(|instance| Giving {
            instance,
            mode: if mode == parent.mode {
                self.access_now(tid, mode)
            } else {
                mode.to_owned()
            },
            in_copy,
        });
        Ok((giving, mode.to_owned()))
    }

    fn targets(
        &self,
        query: &TargetsQuery<'_>,
        parent: Option<&ThreadMeta>,
        cwd: &str,
        limits: Option<&[&ProjectDelegation]>,
        folders: Option<&[Folder]>,
    ) -> RequestOutcome {
        let directory = CatalogDirectory {
            cwd: Some(cwd),
            folders,
        };
        let (giving, parent_mode) = match self.target_giver(&Asking {
            thread: query.thread,
            saved: parent,
            cwd,
            in_copy: query.in_copy,
            instance: query.parent_instance,
            mode: query.parent_mode,
        }) {
            Ok(giver) => giver,
            Err(outcome) => return outcome,
        };
        let instances = match self.instances_for_query(query.instance) {
            Ok(instances) => instances,
            Err(outcome) => return outcome,
        };
        let giving = giving.as_ref();
        let thread = query.thread.unwrap_or_default().to_owned();
        let delegation = self.delegation_settings().map(|settings| settings.when);
        let capacity = |available: bool| {
            query
                .thread
                .filter(|_| available)
                .and_then(|thread| self.review_capacity(thread).ok())
        };
        if query.list == TargetList::Delegates {
            let targets: Vec<_> = instances
                .iter()
                .map(|inst| self.delegate_target(inst, directory, limits, giving))
                .collect();
            return reply(Reply::DelegateTargets {
                thread,
                parent_mode,
                delegation,
                capacity: capacity(targets.iter().any(takes_work)),
                targets,
            });
        }
        let work = query.list == TargetList::Work;
        let targets: Vec<_> = instances
            .iter()
            .map(|inst| {
                if work {
                    self.work_target(inst, directory, limits, giving)
                } else {
                    self.review_target(inst, directory, limits, giving.is_some())
                }
            })
            .collect();
        let available = targets.iter().any(|t| t.status == ReviewStatus::Available);
        reply(Reply::ReviewTargets {
            thread,
            delegation,
            required_access: if work { parent_mode.clone() } else { REVIEW_ACCESS.id() },
            parent_mode,
            capacity: capacity(available),
            targets,
        })
    }

    pub(super) fn read_only_offer(
        &self,
        inst: &HarnessInstanceConfig,
        cwd: &str,
    ) -> Result<DelegateAccess, &'static str> {
        let version = self.instance_status(inst).version;
        let version = version.as_deref();
        if factory::review_efforts(inst, version).is_empty() {
            return Err(factory::review_block(inst, version).map_or(NO_LIMITED_SESSION, |(_, reason)| reason));
        }
        Ok(factory::review_capabilities(inst, version, cwd).tools.into())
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
            if status == ReviewStatus::Available {
                target.status = ReviewStatus::IncompatibleAccess;
            }
            return target;
        };
        let cwd = directory.cwd.unwrap_or_default();
        let read_only = self.read_only_target(inst, directory, limits);
        let given = give(
            Some(&giving.giver()),
            same_harness(giving.instance, inst),
            inst.kind,
            None,
            self.read_only_offer(inst, cwd),
        );
        match given {
            Ok(Given::Parent(mode)) => {
                if status == ReviewStatus::Available {
                    target.access = Some(DelegateAccess::Parent);
                    target.allows = Some(factory::ordinary_access(&mode));
                    target.mode = Some(mode);
                    target.messages = self.callers_unknown(None, inst).is_none();
                }
            }
            other => {
                target.status = read_only.status;
                target.detail.clone_from(&read_only.detail);
                target.models.clone_from(&read_only.models);
                match other {
                    Ok(Given::Limited(access, why)) if read_only.status == ReviewStatus::Available => {
                        target.access = Some(access);
                        target.mode = Some(REVIEW_ACCESS.id());
                        target.allows = Some(self.limited_access(inst, access, cwd));
                        target.why = why.map(str::to_owned);
                        target.messages = read_only.messages;
                    }
                    Err(reason) if read_only.detail.is_some() || read_only.status == ReviewStatus::Unverified => {
                        target.detail = Some(reason);
                    }
                    _ => {}
                }
            }
        }
        if target.status == ReviewStatus::Available || read_only.status == ReviewStatus::Available {
            target.read_only = Some(read_only);
        }
        target
    }

    fn limited_access(&self, inst: &HarnessInstanceConfig, access: DelegateAccess, cwd: &str) -> String {
        let version = self.instance_status(inst).version;
        let mut offered = factory::review_capabilities(inst, version.as_deref(), cwd);
        offered.tools = access.tools().unwrap_or(offered.tools);
        offered.description()
    }

    pub(super) fn read_only_target(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
    ) -> ReadOnlyTarget {
        let instance = self.instance_status(inst);
        let supported = factory::review_efforts(inst, instance.version.as_deref());
        let block = factory::review_block(inst, instance.version.as_deref());
        let (status, models) = match self.offered_models(inst, directory, limits, instance.state, supported) {
            Err(
                ReviewStatus::NotSignedIn
                | ReviewStatus::CatalogUnknown
                | ReviewStatus::NoModelSelection
                | ReviewStatus::NoModels,
            ) if let Some((status, _)) = block
                && (status != ReviewStatus::Unverified || instance.version.is_some()) =>
            {
                (status, Vec::new())
            }
            Err(status) => (status, Vec::new()),
            Ok(models) if !supported.is_empty() => (ReviewStatus::Available, models),
            Ok(models) => (block.map_or(ReviewStatus::Unverified, |(status, _)| status), models),
        };
        let available = status == ReviewStatus::Available;
        let offer = self.read_only_offer(inst, directory.cwd.unwrap_or_default());
        ReadOnlyTarget {
            status,
            detail: block
                .filter(|(blocked, _)| *blocked == status)
                .map(|(_, reason)| reason.to_owned()),
            access: offer.ok().filter(|_| available).map_or_default(|best| {
                DelegateAccess::ALL
                    .into_iter()
                    .filter(|access| access.tools().is_some() && opened(inst.kind, best, *access).is_ok())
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
    ) -> (ReviewStatus, Vec<ReviewModel>) {
        let state = self.instance_status(inst).state;
        match self.offered_models(inst, directory, limits, state, &[]) {
            Err(status) => (status, Vec::new()),
            Ok(models) => {
                let models: Vec<_> = models
                    .into_iter()
                    .filter(|model| model.efforts.as_ref().is_some_and(|levels| !levels.is_empty()))
                    .collect();
                let status = if models.is_empty() {
                    ReviewStatus::NoModels
                } else {
                    ReviewStatus::Available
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
    ) -> Result<Vec<ReviewModel>, ReviewStatus> {
        if !inst.enabled {
            return Err(ReviewStatus::Off);
        }
        self.review_permission(&inst.id, limits)?;
        let instance = &inst.id;
        let dir = self.models_dir(instance, directory.cwd);
        let catalog = self
            .matching_model_catalog(instance, &dir, directory.folders)
            .filter(|_| !self.any_free_models_stale_for(instance) && !self.models_refresh_pending(instance));
        match state.for_work(inst.kind) {
            InstanceState::Off => return Err(ReviewStatus::Off),
            InstanceState::Locked => return Err(ReviewStatus::Locked),
            InstanceState::NotInstalled => return Err(ReviewStatus::NotInstalled),
            InstanceState::UnsupportedVersion => return Err(ReviewStatus::UnsupportedVersion),
            InstanceState::NotSignedIn => {
                let provider = factory::describe(inst.kind).live_models_imply_signin
                    && catalog.is_some_and(|c| c.supported && !c.models.is_empty());
                if !provider && !self.free_hosted_models_for(instance) {
                    return Err(ReviewStatus::NotSignedIn);
                }
            }
            InstanceState::SignedIn | InstanceState::Ready => {}
        }
        let catalog = catalog.ok_or(ReviewStatus::CatalogUnknown)?;
        if !catalog.supported {
            return Err(ReviewStatus::NoModelSelection);
        }
        let models: Vec<_> = self
            .customized_models_for(instance, catalog, false)
            .into_iter()
            .filter(|m| !m.added && (supported.is_empty() || factory::review_model(inst.kind, &m.id)))
            .map(|m| ReviewModel {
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
            return Err(ReviewStatus::NoModels);
        }
        Ok(models)
    }

    fn review_target(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
        confirmed: bool,
    ) -> ReviewTarget {
        let ReadOnlyTarget {
            mut status,
            mut detail,
            models,
            ..
        } = self.read_only_target(inst, directory, limits);
        if !confirmed && !models.is_empty() {
            status = ReviewStatus::IncompatibleAccess;
            detail = None;
        }
        let version = self.instance_status(inst).version;
        ReviewTarget {
            capabilities: (status == ReviewStatus::Available)
                .then(|| factory::review_capabilities(inst, version.as_deref(), directory.cwd.unwrap_or_default())),
            instance: inst.id.clone(),
            name: inst.name.clone(),
            status,
            detail,
            models,
        }
    }

    fn work_target(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
        giving: Option<&Giving<'_>>,
    ) -> ReviewTarget {
        let (mut status, models) = self.ordinary_models(inst, directory, limits);
        let given = giving.and_then(|giving| {
            let needed = Some(DelegateAccess::Parent);
            let same = same_harness(giving.instance, inst);
            give(Some(&giving.giver()), same, inst.kind, needed, Err(UNCONFIRMED)).ok()
        });
        let mode = match given {
            Some(Given::Parent(mode)) => Some(mode),
            _ => None,
        };
        if status == ReviewStatus::Available && mode.is_none() {
            status = ReviewStatus::IncompatibleAccess;
        }
        ReviewTarget {
            capabilities: mode.filter(|_| status == ReviewStatus::Available).map(|mode| {
                let network = AccessMode::parse(&mode).is_none_or(|mode| mode.network);
                factory::work_capabilities(inst, mode_can_write(&mode), network)
            }),
            instance: inst.id.clone(),
            name: inst.name.clone(),
            status,
            detail: None,
            models,
        }
    }
}

pub(in crate::service) fn takes_work(target: &DelegateTarget) -> bool {
    target.status == ReviewStatus::Available
        || target
            .read_only
            .as_ref()
            .is_some_and(|limited| limited.status == ReviewStatus::Available)
}
