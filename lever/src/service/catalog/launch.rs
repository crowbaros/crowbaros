use super::{CONFIGURED_ACCESS, CatalogChoice, ErrorCode, Folder, Log, RequestOutcome, Service, error_outcome};
use crowbar_protocol::lever::{LaunchThread, NewThreadStart};
use std::task::Poll;

#[derive(Clone, PartialEq, Eq)]
pub(in super::super) struct LaunchChoice {
    pub(in super::super) instance: String,
    pub(in super::super) name: String,
    pub(in super::super) model: String,
    pub(in super::super) effort: Option<String>,
    pub(in super::super) mode: String,
    pub(in super::super) configured_access: bool,
}

pub(in super::super) struct LaunchSelection {
    folders: Vec<Folder>,
    allowed: Option<Vec<String>>,
    candidates: Option<Vec<String>>,
    checking: Option<CatalogChoice>,
    index: usize,
    selected: Option<LaunchChoice>,
}

impl LaunchSelection {
    pub(in super::super) fn new(allowed: Option<Vec<String>>, folders: Vec<Folder>) -> Self {
        Self {
            folders,
            allowed,
            candidates: None,
            checking: None,
            index: 0,
            selected: None,
        }
    }

    pub(in super::super) fn matches_folders(&self, folders: &[Folder]) -> bool {
        self.folders == folders
    }

    fn candidates(
        &self,
        service: &Service,
        args: &LaunchThread,
        defaults: &NewThreadStart,
    ) -> Result<Vec<String>, RequestOutcome> {
        let allowed = |id: &String| self.allowed.as_ref().is_none_or(|ids| ids.contains(id));
        let instances = if args.instance.is_none() && args.model.is_some() {
            service
                .enabled_harness_infos()
                .into_iter()
                .map(|h| h.id)
                .filter(allowed)
                .filter(|id| service.resolve_runnable_instance(id, false, None).is_ok())
                .collect::<Vec<_>>()
        } else {
            let instance = args
                .instance
                .clone()
                .or_else(|| defaults.instance.clone())
                .or_else(|| service.new_thread_start().instance.clone())
                .or_else(|| service.default_instance_id())
                .ok_or_else(|| error_outcome(ErrorCode::NoHarness, "Choose an enabled harness in Lever Settings."))?;
            if !allowed(&instance) {
                return Err(error_outcome(
                    ErrorCode::Refused,
                    "This folder does not allow the chosen harness.",
                ));
            }
            vec![instance]
        };
        if instances.is_empty() {
            return Err(error_outcome(
                ErrorCode::NoHarness,
                "No enabled harness is available for this folder.",
            ));
        }
        Ok(instances)
    }

    fn choose(
        &self,
        service: &Service,
        args: &LaunchThread,
        cwd: &str,
        defaults: &NewThreadStart,
    ) -> Result<LaunchChoice, RequestOutcome> {
        let candidates = self.candidates(service, args, defaults)?;
        if self.candidates.as_ref() != Some(&candidates) {
            return Err(error_outcome(
                ErrorCode::Refused,
                "The available harnesses changed. Choose again.",
            ));
        }
        let catalog = |id: &str| {
            service
                .catalog
                .instance(id)
                .and_then(|cat| cat.matching_offers(&service.models_dir(id, Some(cwd)), Some(&self.folders)))
                .and_then(|offers| offers.models())
                .ok_or_else(|| {
                    error_outcome(
                        ErrorCode::HarnessError,
                        "Could not confirm this folder's Models. Choose an instance explicitly.",
                    )
                })
        };
        let instance = if let (None, Some(model)) = (&args.instance, &args.model) {
            let mut matches = Vec::new();
            for id in &candidates {
                if service.check_model_offer(id, catalog(id)?, model).is_ok() {
                    matches.push(id);
                }
            }
            match matches.as_slice() {
                [one] => *one,
                [] => {
                    return Err(error_outcome(
                        ErrorCode::InvalidModel,
                        "No available harness offers that Model here. Check list_harnesses for exact IDs.",
                    ));
                }
                _ => {
                    return Err(error_outcome(
                        ErrorCode::InvalidModel,
                        &format!(
                            "Several harnesses offer that Model. Specify instance.{}",
                            super::selection::hint(matches.into_iter().map(String::as_str))
                        ),
                    ));
                }
            }
        } else {
            &candidates[0]
        };
        let offered = catalog(instance)?;
        let settings = service.new_thread_start();
        let last = service.last_pick();
        let compatible = |start: &&NewThreadStart| start.instance.as_ref().is_none_or(|id| id == instance);
        let starts = [defaults, settings].into_iter().filter(compatible);
        let last_matches = last.instance.as_ref() == Some(instance);
        let model = args
            .model
            .as_ref()
            .or_else(|| starts.clone().find_map(|s| s.model.as_ref()))
            .or_else(|| last.model.as_ref().filter(|_| last_matches))
            .or(offered.default_model.as_ref())
            .ok_or_else(|| {
                error_outcome(
                    ErrorCode::InvalidModel,
                    "Choose a Model. This harness has no default here.",
                )
            })?;
        let effort = args
            .effort
            .clone()
            .or_else(|| {
                starts
                    .filter(|s| s.model.as_ref().is_none_or(|m| m == model))
                    .find_map(|s| s.effort.clone())
            })
            .or_else(|| {
                last.effort
                    .clone()
                    .filter(|_| last_matches && last.model.as_ref() == Some(model))
            });
        let chosen_mode = args
            .mode
            .clone()
            .or_else(|| defaults.mode.clone().filter(|_| compatible(&defaults)));
        let mode = chosen_mode.clone().unwrap_or_else(|| service.start_access(instance));
        let configured_access = mode == CONFIGURED_ACCESS && chosen_mode.is_none();
        let mode = if configured_access {
            offered
                .modes
                .first()
                .cloned()
                .ok_or_else(|| error_outcome(ErrorCode::InvalidMode, "Choose access for this folder."))?
        } else {
            mode
        };
        let inst = service.resolve_runnable_instance(instance, false, None)?;
        Ok(LaunchChoice {
            instance: instance.clone(),
            name: inst.name,
            model: model.clone(),
            effort,
            mode,
            configured_access,
        })
    }

    pub(in super::super) fn advance(
        &mut self,
        service: &mut Service,
        peer: u64,
        args: &LaunchThread,
        cwd: &str,
        defaults: &NewThreadStart,
        log: &mut Log,
    ) -> Poll<Result<(), RequestOutcome>> {
        if service.checking_instances() {
            return Poll::Pending;
        }
        if self.candidates.is_none() {
            self.candidates = Some(self.candidates(service, args, defaults)?);
        }
        while let Some(instance) = self.candidates.as_ref().and_then(|v| v.get(self.index)) {
            let unique = args.model.is_some() && args.instance.is_none();
            let choice = self
                .checking
                .get_or_insert_with(|| CatalogChoice::new(instance, cwd, args.model.as_deref(), None, None));
            match choice.validate(service, peer, Some(&self.folders), log) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(error))
                    if unique
                        && matches!(
                            error.reply.as_ref().and_then(|r| r.refusal_code()),
                            Some(ErrorCode::InvalidModel | ErrorCode::Unsupported | ErrorCode::NoModel)
                        ) => {}
                Poll::Ready(result) => result?,
            }
            self.checking = None;
            self.index += 1;
        }
        if self.selected.is_none() {
            let choice = self.choose(service, args, cwd, defaults)?;
            self.checking = Some(choice.check(cwd));
            self.selected = Some(choice);
        }
        let check = self
            .checking
            .as_mut()
            .ok_or_else(|| error_outcome(ErrorCode::Refused, "Check the starting choices again."))?;
        check.validate(service, peer, Some(&self.folders), log)
    }

    pub(in super::super) fn confirmed(
        &self,
        service: &Service,
        args: &LaunchThread,
        cwd: &str,
        defaults: &NewThreadStart,
    ) -> Result<LaunchChoice, RequestOutcome> {
        let choice = self.choose(service, args, cwd, defaults)?;
        if service.checking_instances()
            || self.selected.as_ref() != Some(&choice)
            || choice.check(cwd).needed(service, Some(&self.folders))?.is_some()
        {
            return Err(error_outcome(
                ErrorCode::Refused,
                "The starting choices changed. Check the destination and choose again.",
            ));
        }
        Ok(choice)
    }
}

impl LaunchChoice {
    fn check(&self, cwd: &str) -> CatalogChoice {
        CatalogChoice::new(
            &self.instance,
            cwd,
            Some(&self.model),
            self.effort.as_deref(),
            Some(&self.mode),
        )
    }
}
