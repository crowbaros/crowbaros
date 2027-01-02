// SPDX-License-Identifier: MIT
use super::*;

#[derive(Clone, Debug, Default)]
pub(crate) struct InstanceOffers {
    generation: u64,
    pub(super) watched: bool,
    pub(crate) models: Option<Offer>,
    pub(crate) efforts: BTreeMap<String, Vec<EffortInfo>>,
    pub(crate) refreshing: bool,
    pub(super) failed: bool,
}

impl InstanceOffers {
    pub(super) fn new(generation: u64) -> Self {
        Self {
            generation,
            ..Self::default()
        }
    }

    pub(super) fn notice(&self) -> Option<&'static str> {
        match &self.models {
            Some(offer) if !offer.supported || offer.models.iter().any(|m| !m.added) => None,
            _ if self.failed => Some(MODELS_FAILED),
            Some(_) => Some(NO_MODELS),
            None => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelQuery {
    pub(crate) instance: String,
    generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedModel {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) added: bool,
    pub(crate) starred: bool,
    pub(crate) hidden: bool,
}

pub(crate) struct EmptyModelsHint {
    pub(crate) text: &'static str,
    pub(crate) open_setup: bool,
}

pub(super) fn switches_to_show(offer: Option<&Offer>, model: Option<&str>, saved: &Switches) -> Vec<SwitchInfo> {
    let listed = offer.and_then(|offer| offer.models.iter().find(|m| Some(m.id.as_str()) == model));
    let read = if offer.is_some_and(|offer| !offer.supported) {
        Some(&[][..])
    } else {
        listed.and_then(|model| model.switches.as_deref())
    };
    let missing = if read.is_some() {
        "This Model does not list it, so it stays off."
    } else {
        "Lever has not read what this Model offers, so what this costs is not known yet."
    };
    let offered = read.unwrap_or_default();
    let unlisted = saved
        .keys()
        .filter(|id| !offered.iter().any(|offer| offer.id == **id))
        .map(|id| SwitchInfo {
            id: id.clone(),
            description: missing.to_owned(),
            ..SwitchInfo::default()
        });
    offered.iter().cloned().chain(unlisted).collect()
}

impl LeverSettingsState {
    pub(crate) fn chooses_own_model(&self, id: &str) -> bool {
        self.model_offer(id).is_some_and(|offer| !offer.supported)
    }

    pub(crate) fn empty_models_heading(&self, id: &str) -> &'static str {
        self.offers.get(id).and_then(InstanceOffers::notice).unwrap_or("Models")
    }

    pub(crate) fn empty_models_hint(&self, inst: &HarnessInstanceStatus) -> EmptyModelsHint {
        let hint = |text| EmptyModelsHint {
            text,
            open_setup: false,
        };
        let setup = |text| EmptyModelsHint { text, open_setup: true };
        let kind = inst.config.kind;
        if !self.connected {
            hint("Models are unavailable until Lever reconnects.")
        } else if inst.state == InstanceState::CheckingSignIn {
            hint("Checking sign-in…")
        } else if inst.state == InstanceState::SignInUnknown {
            hint("Lever couldn’t check sign-in. Choose Check harnesses to try again.")
        } else if inst.state == InstanceState::Locked {
            hint("Unlock the desktop keyring, then choose Refresh.")
        } else if can_install(inst) {
            setup("Choose Install or enter the program path in Setup, then check again.")
        } else if !inst.installed || inst.state == InstanceState::NotInstalled {
            setup("Check the program path in Setup, then choose Check harnesses.")
        } else if !inst.config.enabled || inst.state == InstanceState::Off {
            hint("Switch on this harness to check its Models.")
        } else if inst.state == InstanceState::UnsupportedVersion {
            hint("Update this harness, then choose Check harnesses.")
        } else if self.chooses_own_model(&inst.config.id) {
            hint("This harness chooses its own Model.")
        } else if inst.state == InstanceState::SignedIn && self.models_failed(&inst.config.id) {
            hint("Choose Refresh to try again.")
        } else if kind.supports_free_hosted_models() && !inst.config.free_hosted_models {
            if inst.state == InstanceState::SignedIn {
                setup("Add a Model or enable free hosted Models in Setup.")
            } else {
                setup("Sign in, enable free hosted Models in Setup, or add a Model.")
            }
        } else if kind.offers_signin() && inst.state != InstanceState::SignedIn {
            hint("Sign in if needed, then choose Refresh.")
        } else {
            hint("Choose Refresh or add a Model.")
        }
    }

    pub(crate) fn models_failed(&self, id: &str) -> bool {
        self.offers.get(id).is_some_and(|offers| offers.failed)
    }

    pub(crate) fn model_offer(&self, id: &str) -> Option<&Offer> {
        self.offers.get(id)?.models.as_ref()
    }

    pub(crate) fn access_from_harness(&self, id: &str) -> Option<String> {
        if self
            .snapshot()
            .new_thread
            .chosen_mode(&self.instance(id)?.config)
            .is_some()
        {
            return None;
        }
        let offer = self.model_offer(id)?;
        let source = offer.access_source?.in_sentence();
        let name = crowbar_protocol::lever::mode_name(&offer.modes.first()?.id, &offer.modes);
        Some(format!(
            "In your home folder, new threads use {name} from {source}. Other folders can differ."
        ))
    }

    pub(crate) fn new_thread_switches(&self) -> Vec<(SwitchInfo, bool)> {
        let start = &self.snapshot().new_thread;
        let offer = start.instance.as_deref().and_then(|id| self.model_offer(id));
        switches_to_show(offer, start.model.as_deref(), &start.switches)
            .into_iter()
            .map(|offered| {
                let on = start.switches.get(&offered.id) == Some(&true);
                (offered, on)
            })
            .collect()
    }

    pub(crate) fn apply_offer(&mut self, mut offer: Offer) {
        if let Some(id) = offer.instance.as_deref()
            && self.offers.get(id).is_some_and(|offers| offers.watched)
            && let Some(inst) = self.instance(id)
        {
            // Event::Models omits hidden models; keep previously known ones so they stay unhideable.
            if let Some(prev) = self.model_offer(id) {
                let hidden = &inst.config.models.hidden;
                for m in &prev.models {
                    if hidden.iter().any(|h| h == &m.id) && !offer.models.iter().any(|cur| cur.id == m.id) {
                        offer.models.push(m.clone());
                    }
                }
            }
            if let Some(offers) = self.offers.get_mut(id) {
                offers.models = Some(offer);
                offers.failed = false;
            }
        }
    }

    /// Computes the live Model list for `id`, reflecting external changes in
    /// `inst.config.models` (order, starred, hidden, added/removed) immediately.
    pub(crate) fn resolved_models_for(&self, id: &str) -> Vec<ResolvedModel> {
        let Some(inst) = self.instance(id) else {
            return Vec::new();
        };
        let cfg = &inst.config.models;
        let mut rows: Vec<ResolvedModel> = Vec::new();
        if let Some(offer) = self.model_offer(id).filter(|offer| offer.supported) {
            for m in &offer.models {
                if m.added && !cfg.added.iter().any(|a| a.id == m.id) {
                    continue;
                }
                rows.push(ResolvedModel {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    added: cfg.added.iter().any(|a| a.id == m.id),
                    starred: cfg.starred.iter().any(|s| s == &m.id),
                    hidden: cfg.hidden.iter().any(|h| h == &m.id),
                });
            }
        }
        for a in &cfg.added {
            if !rows.iter().any(|r| r.id == a.id) {
                rows.push(ResolvedModel {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    added: true,
                    starred: cfg.starred.iter().any(|s| s == &a.id),
                    hidden: cfg.hidden.iter().any(|h| h == &a.id),
                });
            }
        }
        if !cfg.order.is_empty() {
            rows.sort_by_key(|r| cfg.order.iter().position(|o| o == &r.id).unwrap_or(usize::MAX));
        }
        rows
    }

    pub(crate) fn model_query(&self, id: &str) -> Option<ModelQuery> {
        let generation = self.offers.get(id)?.generation;
        Some(ModelQuery {
            instance: id.to_owned(),
            generation,
        })
    }

    fn current_offers(&mut self, query: &ModelQuery) -> Option<&mut InstanceOffers> {
        self.offers
            .get_mut(&query.instance)
            .filter(|offers| offers.generation == query.generation)
    }

    pub(crate) fn begin_model_refresh(&mut self, id: &str, manual: bool) -> Option<ModelQuery> {
        let query = self.model_query(id)?;
        if manual {
            let offers = self.offers.get_mut(id)?;
            if offers.refreshing {
                return None;
            }
            offers.refreshing = true;
        }
        self.refusal_error = None;
        Some(query)
    }

    pub(crate) fn selected_models_fetch_target(&self) -> Option<ModelQuery> {
        self.model_query(&self.selected_instance()?.config.id)
    }

    pub(crate) fn threads_fetch_target(&self) -> Option<(ModelQuery, Option<String>)> {
        let id = self.snapshot().new_thread.instance.as_deref().or_else(|| {
            self.snapshot()
                .instances
                .iter()
                .find(|i| i.config.enabled)
                .map(|i| i.config.id.as_str())
        })?;
        Some((self.model_query(id)?, self.snapshot().new_thread.model.clone()))
    }

    /// The instance whose Models the Titles group lists, when it can offer any.
    pub(crate) fn titles_fetch_target(&self) -> Option<ModelQuery> {
        self.model_query(&self.effective_titles().instance?)
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn preload_selected_models(&mut self, backend: &dyn LeverBackend) {
        let Some(query) = self.selected_models_fetch_target() else {
            return;
        };
        self.apply_models_result(&query, backend.models(&query.instance, false, true), false);
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn preload_threads_data(&mut self, backend: &dyn LeverBackend) {
        let Some((query, model)) = self.threads_fetch_target() else {
            return;
        };
        self.apply_models_result(&query, backend.models(&query.instance, false, true), false);
        if let Some(model) = model {
            self.apply_efforts_result(&query, &model, backend.efforts(&query.instance, &model));
        }
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn preload_title_models(&mut self, backend: &dyn LeverBackend) {
        let Some(query) = self.titles_fetch_target() else {
            return;
        };
        self.apply_models_result(&query, backend.models(&query.instance, false, true), false);
    }

    pub(crate) fn toggle_free_hosted_models(&mut self, id: &str, enabled: bool, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        self.refusal_error = None;
        match backend.set_free_models(id, enabled) {
            Ok(()) => {
                if let Some(mut inst) = self.instance(id).cloned() {
                    inst.config.free_hosted_models = enabled;
                    self.upsert_status(inst, false);
                }
                self.settings_saved(if enabled {
                    "OpenCode free hosted Models switched on.".into()
                } else {
                    "OpenCode free hosted Models switched off.".into()
                });
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub(crate) fn toggle_model_hidden(
        &mut self,
        instance_id: &str,
        model_id: &str,
        backend: &dyn LeverBackend,
    ) -> bool {
        self.mutate_models(instance_id, backend, |models| {
            if let Some(pos) = models.hidden.iter().position(|m| m == model_id) {
                models.hidden.remove(pos);
            } else {
                models.hidden.push(model_id.to_string());
            }
        })
    }

    fn listed_models(&self, instance_id: &str) -> Vec<ResolvedModel> {
        let mut rows = self.resolved_models_for(instance_id);
        rows.retain(|row| !row.added);
        rows
    }

    pub(crate) fn all_listed_models_hidden(&self, instance_id: &str) -> Option<bool> {
        let listed = self.listed_models(instance_id);
        (!listed.is_empty()).then(|| listed.iter().all(|row| row.hidden))
    }

    pub(crate) fn set_listed_models_hidden(
        &mut self,
        instance_id: &str,
        hide: bool,
        backend: &dyn LeverBackend,
    ) -> bool {
        let listed: Vec<String> = self.listed_models(instance_id).into_iter().map(|row| row.id).collect();
        if listed.is_empty() {
            return false;
        }
        self.mutate_models(instance_id, backend, |models| {
            models.hidden.retain(|m| !listed.contains(m));
            if hide {
                models.hidden.extend(listed);
            }
        })
    }

    pub(crate) fn toggle_model_starred(
        &mut self,
        instance_id: &str,
        model_id: &str,
        backend: &dyn LeverBackend,
    ) -> bool {
        self.mutate_models(instance_id, backend, |models| {
            if let Some(pos) = models.starred.iter().position(|m| m == model_id) {
                models.starred.remove(pos);
            } else {
                models.starred.push(model_id.to_string());
            }
        })
    }

    pub(crate) fn move_model(
        &mut self,
        instance_id: &str,
        model_id: &str,
        delta: isize,
        backend: &dyn LeverBackend,
    ) -> bool {
        let mut order: Vec<String> = self
            .resolved_models_for(instance_id)
            .into_iter()
            .map(|r| r.id)
            .collect();
        let Some(pos) = order.iter().position(|m| m == model_id) else {
            return false;
        };
        let next_pos = (pos as isize + delta).clamp(0, order.len().saturating_sub(1) as isize) as usize;
        if next_pos == pos {
            return false;
        }
        let item = order.remove(pos);
        order.insert(next_pos, item);
        self.mutate_models(instance_id, backend, |models| {
            let mut reordered = order.iter();
            for saved in &mut models.order {
                if order.contains(saved)
                    && let Some(next) = reordered.next()
                {
                    saved.clone_from(next);
                }
            }
            models.order.extend(reordered.cloned());
        })
    }

    pub(crate) fn add_custom_model(
        &mut self,
        instance_id: &str,
        model_id: &str,
        name: &str,
        backend: &dyn LeverBackend,
    ) -> bool {
        if !self.require_connected() {
            return false;
        }
        let id = model_id.trim();
        if id.is_empty() {
            self.refusal_error = Some("Enter a Model ID to add.".into());
            return false;
        }
        let display = if name.trim().is_empty() {
            id.to_string()
        } else {
            name.trim().to_string()
        };
        let added = AddedModel {
            id: id.to_string(),
            name: display,
            provider: None,
            provider_name: None,
        };
        self.mutate_models(instance_id, backend, |models| {
            models.added.retain(|m| m.id != added.id);
            models.added.push(added);
        })
    }

    pub(crate) fn remove_custom_model(
        &mut self,
        instance_id: &str,
        model_id: &str,
        backend: &dyn LeverBackend,
    ) -> bool {
        self.mutate_models(instance_id, backend, |models| {
            models.added.retain(|m| m.id != model_id);
            models.hidden.retain(|m| m != model_id);
            models.starred.retain(|m| m != model_id);
            models.order.retain(|m| m != model_id);
        })
    }

    fn mutate_models<F>(&mut self, instance_id: &str, backend: &dyn LeverBackend, edit: F) -> bool
    where
        F: FnOnce(&mut InstanceModelsConfig),
    {
        if !self.require_connected() {
            return false;
        }
        let Some(current) = self.instance(instance_id).cloned() else {
            return false;
        };
        let mut next = current.config;
        edit(&mut next.models);
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(updated) => {
                self.upsert_status(updated, false);
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn refresh_models_for(&mut self, instance_id: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(query) = self.begin_model_refresh(instance_id, true) else {
            return false;
        };
        let res = backend.models(instance_id, true, true);
        self.apply_models_result(&query, res, true)
    }

    pub(crate) fn apply_models_result(
        &mut self,
        query: &ModelQuery,
        res: Result<Offer, BackendError>,
        notify_on_ok: bool,
    ) -> bool {
        let Some(offers) = self.current_offers(query) else {
            return false;
        };
        if notify_on_ok {
            offers.refreshing = false;
        }
        offers.failed = res.is_err();
        match res {
            Ok(offer) => {
                offers.models = Some(offer);
                if notify_on_ok && let Some(instance) = self.instance(&query.instance) {
                    self.notice = Some(Notice::Message(format!(
                        "Refreshed Models for {}.",
                        instance.config.name
                    )));
                }
                true
            }
            Err(BackendError::Disconnected(msg)) => {
                // Watch stream owns liveness; a Models timeout must not mark Lever disconnected.
                if notify_on_ok {
                    self.refusal_error = Some(msg);
                }
                false
            }
            Err(err) => {
                if notify_on_ok {
                    self.handle_backend_error(err);
                }
                false
            }
        }
    }

    pub(crate) fn apply_efforts_result(
        &mut self,
        query: &ModelQuery,
        model: &str,
        res: Result<Vec<EffortInfo>, BackendError>,
    ) {
        if let Ok(levels) = res
            && let Some(offers) = self.current_offers(query)
        {
            offers.efforts.insert(model.to_string(), levels);
        }
    }
}
