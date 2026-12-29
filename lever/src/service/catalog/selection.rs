#[cfg(test)]
mod tests;

use super::probes::Probe;
use super::{ErrorCode, HarnessKey, ModelCatalog, RequestOutcome, Service, error_outcome};
use crate::log::Log;
pub(super) use crate::service::instance_resolve::permits_mode;
use crate::store::TurnRecord;
use crowbar_protocol::lever::{FailureCause, RetryMove};
use std::task::Poll;

pub(in super::super) struct CatalogChoice {
    instance: String,
    cwd: String,
    model: Option<String>,
    effort: Option<String>,
    mode: Option<String>,
    refresh: bool,
    read_models: bool,
    read_efforts: bool,
    probe_efforts: bool,
    waiting: Option<Probe>,
}

pub(super) fn hint<'a>(ids: impl Iterator<Item = &'a str>) -> String {
    let choices: Vec<_> = ids
        .filter(|id| !id.is_empty() && id.len() <= 128 && !id.contains(char::is_control))
        .take(4)
        .collect();
    let mut help = match choices.as_slice() {
        [] => String::new(),
        [one] => format!(" Did you mean {one}?"),
        _ => format!(" Choices include {}.", choices.join(", ")),
    };
    help.push_str(" Use list_harnesses(search=...) for exact IDs.");
    help
}

impl Service {
    pub(in crate::service) fn retry_destination(
        &self,
        thread: &str,
        turn: &TurnRecord,
        destination: &RetryMove,
    ) -> Result<String, RequestOutcome> {
        let storage = |error: String| error_outcome(ErrorCode::StorageError, &error);
        let refused = |message: &str| error_outcome(ErrorCode::Refused, message);
        let record = self.recorded();
        let meta = record
            .meta(thread)
            .map_err(storage)?
            .ok_or_else(|| refused("Open this thread again."))?;
        if !turn.failure.as_ref().is_some_and(|failure| {
            failure.cause == FailureCause::UsageLimit && failure.instance.as_ref() == Some(&meta.harness_instance)
        }) || meta.has_pending_move()
            || meta.harness_instance == destination.instance
            || meta.cwd != destination.cwd
            || meta.mode != destination.mode
        {
            return Err(refused(
                "The thread changed. Check the harness, folder and access before continuing.",
            ));
        }
        if turn.delegate.is_some()
            || record
                .task_parent(thread)
                .map_err(storage)?
                .is_some_and(|parent| !parent.independent)
            || record.held_link(thread).map_err(storage)?.is_some()
        {
            return Err(refused(
                "Keep this assignment on its harness so the parent can track its work and access.",
            ));
        }
        let instance = &destination.instance;
        let unavailable =
            || refused("Choose a signed-in harness that offers this Model and access in the thread’s folder.");
        let config = self.instance_config(instance).ok_or_else(unavailable)?;
        let mode = self
            .instance_status(config)
            .retry_mode(&meta.mode)
            .ok_or_else(unavailable)?;
        let catalog = self
            .model_catalog(instance, &self.models_dir(instance, Some(&meta.cwd)))
            .ok_or_else(unavailable)?;
        if !catalog.supported
            || !catalog.modes.iter().any(|id| id == mode)
            || catalog.forbidden.iter().any(|id| id == mode)
            || config.models.hidden.contains(&destination.model)
            || !catalog.models.iter().any(|model| model.id == destination.model)
            || crate::factory::is_auto(mode)
                && self
                    .auto_unavailable(instance, &meta.cwd, Some(&destination.model))
                    .is_some()
        {
            return Err(unavailable());
        }
        self.check_cached_model(instance, &meta.cwd, &destination.model)?;
        self.check_mode(Some(instance), Some(&meta.cwd), mode)?;
        Ok(mode.to_owned())
    }

    pub(super) fn check_model_offer(
        &self,
        instance: &str,
        catalog: &ModelCatalog,
        model: &str,
    ) -> Result<(), RequestOutcome> {
        if !catalog.supported {
            return Err(error_outcome(
                ErrorCode::Unsupported,
                "This harness does not offer Model selection.",
            ));
        }
        let settings = self.instance_config(instance).map(|inst| &inst.models);
        let added = settings
            .into_iter()
            .flat_map(|cfg| cfg.added.iter())
            .map(|m| m.id.as_str());
        if catalog.models.iter().any(|m| m.id == model) || added.clone().any(|id| id == model) {
            return Ok(());
        }
        if catalog.models.is_empty() && added.clone().next().is_none() {
            return Err(self.no_model(instance));
        }
        let visible = catalog
            .models
            .iter()
            .map(|m| m.id.as_str())
            .chain(added)
            .filter(|id| settings.is_none_or(|cfg| !cfg.hidden.iter().any(|h| h == id)));
        Err(error_outcome(
            ErrorCode::InvalidModel,
            &format!("The harness does not offer Model {model}.{}", hint(visible)),
        ))
    }
}

impl CatalogChoice {
    pub(in super::super) fn new(
        instance: &str,
        cwd: &str,
        model: Option<&str>,
        effort: Option<&str>,
        mode: Option<&str>,
    ) -> Self {
        Self {
            instance: instance.into(),
            cwd: cwd.into(),
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
            mode: mode.map(str::to_owned),
            refresh: false,
            read_models: false,
            read_efforts: false,
            probe_efforts: false,
            waiting: None,
        }
    }

    pub(super) fn probe_efforts(mut self) -> Self {
        self.probe_efforts = true;
        self
    }

    pub(super) fn refresh(mut self, refresh: bool) -> Self {
        self.refresh = refresh;
        self
    }

    pub(in super::super) fn validate(
        &mut self,
        service: &mut Service,
        peer: u64,
        folders: Option<&[crate::project::Folder]>,
        log: &mut Log,
    ) -> Poll<Result<(), RequestOutcome>> {
        if let Some(reason) = service.catalog.folder_errors.get(&peer) {
            return Poll::Ready(Err(error_outcome(ErrorCode::ProjectError, reason)));
        }
        if service.checking_instances() {
            return Poll::Pending;
        }
        if service.instances.settings_error().is_some() {
            return Poll::Ready(Err(error_outcome(
                ErrorCode::SettingsError,
                "Check Lever Settings before choosing a harness.",
            )));
        }
        if let Some(probe) = &self.waiting {
            service.start_catalog_harnesses(|reader| reader.lookup() == Some(peer), log);
            if service
                .catalog
                .instance(&self.instance)
                .and_then(|cat| cat.probe(probe))
                .is_some_and(|pending| pending.waiting(peer))
            {
                return Poll::Pending;
            }
            self.waiting = None;
        }
        let Some(probe) = self.needed(service, folders)? else {
            return Poll::Ready(Ok(()));
        };
        let refresh = probe.model.is_none() && self.refresh;
        if probe.model.is_some() {
            self.read_efforts = true;
        } else {
            self.read_models = true;
        }
        service.probe_catalog(peer, &self.instance, probe.clone(), folders, refresh, log)?;
        if let Some(reason) = service.catalog.folder_errors.get(&peer) {
            return Poll::Ready(Err(error_outcome(ErrorCode::ProjectError, reason)));
        }
        self.waiting = Some(probe);
        Poll::Pending
    }

    pub(super) fn needed(
        &self,
        service: &Service,
        folders: Option<&[crate::project::Folder]>,
    ) -> Result<Option<Probe>, RequestOutcome> {
        let instance = self.instance.as_str();
        let cwd = self.cwd.as_str();
        let inst = service
            .resolve_runnable_instance(instance, false, None)
            .map_err(|outcome| {
                let code = outcome
                    .reply
                    .as_ref()
                    .and_then(|reply| reply.refusal_code())
                    .cloned()
                    .unwrap_or(ErrorCode::HarnessError);
                error_outcome(
                    code,
                    "This harness is unavailable. Use list_harnesses to see enabled instances and their status.",
                )
            })?;
        if service.any_free_models_stale_for(instance)
            || service.slot_is_stale(&HarnessKey::Probe(instance.into()))
            || service.models_refresh_pending(instance)
        {
            return Err(error_outcome(
                ErrorCode::Working,
                "The harness settings are changing. Try again shortly.",
            ));
        }
        let dir = service.models_dir(instance, Some(cwd));
        let miss = |model: Option<&str>, error| {
            let checked = if model.is_some() {
                self.read_efforts
            } else {
                self.read_models
            };
            if checked {
                Err(error)
            } else {
                Ok(Some(Probe {
                    dir: dir.clone(),
                    model: model.map(str::to_owned),
                }))
            }
        };
        if let Some(mode) = self.mode.as_deref()
            && !permits_mode(inst.kind, mode)
        {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "Choose a mode offered by this harness. Use list_harnesses to check its modes.",
            ));
        }
        let Some(catalog) = service
            .catalog
            .instance(instance)
            .and_then(|cat| cat.matching_offers(&dir, folders))
            .and_then(|offers| offers.models())
            .filter(|_| !self.refresh || self.read_models)
        else {
            return miss(
                None,
                error_outcome(
                    ErrorCode::HarnessError,
                    "Could not check this folder's Models. Try list_harnesses(refresh=true).",
                ),
            );
        };
        if let Some(mode) = self.mode.as_deref()
            && !catalog.modes.is_empty()
            && !catalog.modes.iter().any(|m| m == mode)
        {
            let options = catalog
                .modes
                .iter()
                .map(String::as_str)
                .filter(|m| permits_mode(inst.kind, m));
            return miss(
                None,
                error_outcome(
                    ErrorCode::InvalidMode,
                    &format!("The harness does not offer the mode {mode}.{}", hint(options)),
                ),
            );
        }
        if let Some(model) = self.model.as_deref()
            && let Err(error) = service.check_model_offer(instance, catalog, model)
        {
            return miss(None, error);
        }
        let model = self.model.as_deref().or(catalog.default_model.as_deref());
        if self.mode.as_deref().is_some_and(crate::factory::is_auto)
            && let Some(reason) = service.auto_unavailable(instance, cwd, model)
        {
            return miss(None, error_outcome(ErrorCode::InvalidMode, reason));
        }
        if let Some(model) = model
            && (self.probe_efforts || self.effort.is_some())
        {
            if service.effort_levels(instance, &dir, model).is_none() {
                return miss(
                    Some(model),
                    error_outcome(
                        ErrorCode::HarnessError,
                        "Could not check this Model's Efforts. Try list_harnesses(search=...).",
                    ),
                );
            }
            if let Some(effort) = self.effort.as_deref()
                && let Err(error) = service.check_effort(Some(instance), cwd, Some(model), effort)
            {
                return miss(Some(model), error);
            }
        } else if self.effort.is_some() {
            return miss(
                None,
                error_outcome(
                    ErrorCode::InvalidEffort,
                    "Choose a Model before setting an Effort. Use list_harnesses(search=...).",
                ),
            );
        }
        Ok(None)
    }
}
