// SPDX-License-Identifier: MIT
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedModel {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) added: bool,
    pub(crate) starred: bool,
    pub(crate) hidden: bool,
}

impl LeverSettingsState {
    pub(crate) fn model_notice(&self, inst: &HarnessInstanceStatus) -> Option<&'static str> {
        let cfg = &inst.config;
        if !matches!(inst.state, InstanceState::SignedIn | InstanceState::Ready)
            || !inst.installed
            || !cfg.enabled
            || !cfg.models.added.is_empty()
            || self.install.running().is_some_and(|run| run.expected.id == cfg.id)
        {
            return None;
        }
        match self.offers.get(&cfg.id) {
            None if self.refreshing_models.contains(&cfg.id) => Some("Checking Models…"),
            None => Some("Check Models"),
            Some(offer) if offer.models.iter().all(|m| m.added) => Some("No Models listed"),
            Some(_) => None,
        }
    }

    pub(crate) fn empty_models_hint(&self, inst: &HarnessInstanceStatus) -> &'static str {
        let kind = inst.config.kind;
        if !self.connected {
            "Models are unavailable until Lever reconnects."
        } else if inst.state == InstanceState::Locked {
            "Unlock the desktop keyring, then choose Refresh."
        } else if can_install(inst) {
            "Choose Install or enter the program path in Setup, then check again."
        } else if !inst.installed || inst.state == InstanceState::NotInstalled {
            "Check the program path in Setup, then choose Check again."
        } else if !inst.config.enabled || inst.state == InstanceState::Off {
            "Switch on this harness to check its Models."
        } else if inst.state == InstanceState::UnsupportedVersion {
            "Update this harness, then choose Check again."
        } else if kind.supports_free_hosted_models() && !inst.config.free_hosted_models {
            if inst.state == InstanceState::SignedIn {
                "Add a Model or enable free hosted Models in Setup."
            } else {
                "Sign in, enable free hosted Models in Setup, or add a Model."
            }
        } else if kind.offers_signin() && inst.state != InstanceState::SignedIn {
            "Sign in if needed, then choose Refresh."
        } else {
            "Choose Refresh or add a Model."
        }
    }

    pub(crate) fn apply_offer(&mut self, mut offer: Offer) {
        if let Some(id) = offer.instance.clone() {
            // Event::Models omits hidden models; keep previously known ones so they stay unhideable.
            if let Some(inst) = self.instance(&id)
                && let Some(prev) = self.offers.get(&id)
            {
                let hidden = &inst.config.models.hidden;
                for m in &prev.models {
                    if hidden.iter().any(|h| h == &m.id) && !offer.models.iter().any(|cur| cur.id == m.id) {
                        offer.models.push(m.clone());
                    }
                }
            }
            self.offers.insert(id, offer);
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
        if let Some(offer) = self.offers.get(id) {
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

    pub(crate) fn selected_models_fetch_target(&self) -> Option<String> {
        if !self.connected {
            return None;
        }
        let inst = self.selected_instance()?;
        if !inst.config.enabled
            || matches!(
                inst.state,
                InstanceState::NotInstalled | InstanceState::Off | InstanceState::Locked
            )
        {
            return None;
        }
        Some(inst.config.id.clone())
    }

    pub(crate) fn threads_fetch_target(&self) -> Option<(String, Option<String>)> {
        if !self.connected {
            return None;
        }
        let id = self.snapshot().new_thread.instance.clone().or_else(|| {
            self.snapshot()
                .instances
                .iter()
                .find(|i| i.config.enabled)
                .map(|i| i.config.id.clone())
        })?;
        Some((id, self.snapshot().new_thread.model.clone()))
    }

    /// The instance whose Models the Titles group lists, when it can offer any.
    pub(crate) fn titles_fetch_target(&self) -> Option<String> {
        if !self.connected {
            return None;
        }
        let id = self.effective_titles().instance?;
        let inst = self.instance(&id)?;
        if !inst.config.enabled
            || matches!(
                inst.state,
                InstanceState::NotInstalled | InstanceState::Off | InstanceState::Locked
            )
        {
            return None;
        }
        Some(id)
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn preload_selected_models(&mut self, backend: &dyn LeverBackend) {
        let Some(id) = self.selected_models_fetch_target() else {
            return;
        };
        if let Ok(offer) = backend.models(&id, false, true) {
            self.offers.insert(id, offer);
        }
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn preload_threads_data(&mut self, backend: &dyn LeverBackend) {
        let Some((id, model)) = self.threads_fetch_target() else {
            return;
        };
        if let Ok(offer) = backend.models(&id, false, true) {
            self.offers.insert(id.clone(), offer);
        }
        if let Some(model) = model
            && let Ok(efforts) = backend.efforts(&id, &model)
        {
            self.efforts.insert((id, model), efforts);
        }
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn preload_title_models(&mut self, backend: &dyn LeverBackend) {
        let Some(id) = self.titles_fetch_target() else {
            return;
        };
        if let Ok(offer) = backend.models(&id, false, true) {
            self.offers.insert(id, offer);
        }
    }

    pub(crate) fn toggle_free_hosted_models(&mut self, id: &str, enabled: bool, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        self.refusal_error = None;
        match backend.set_free_models(id, enabled) {
            Ok(()) => {
                self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                if let Some(inst) = self.instance_mut(id) {
                    inst.config.free_hosted_models = enabled;
                }
                self.notice = Some(if enabled {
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
            models.order = order;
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
        self.refusal_error = None;
        let res = backend.models(instance_id, true, true);
        self.apply_models_result(instance_id, res, true)
    }

    pub(crate) fn apply_models_result(
        &mut self,
        instance_id: &str,
        res: Result<Offer, BackendError>,
        notify_on_ok: bool,
    ) -> bool {
        match res {
            Ok(offer) => {
                self.offers.insert(instance_id.to_string(), offer);
                if notify_on_ok && let Some(instance) = self.instance(instance_id) {
                    self.notice = Some(format!("Refreshed Models for {}.", instance.config.name));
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
        instance_id: &str,
        model: &str,
        res: Result<Vec<EffortInfo>, BackendError>,
    ) {
        if let Ok(levels) = res {
            self.efforts
                .insert((instance_id.to_string(), model.to_string()), levels);
        }
    }
}
