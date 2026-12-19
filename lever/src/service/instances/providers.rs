//! Direct Providers, their keyring API keys, the Capability slots, and the
//! non-secret `capability-status` snapshot with its route resolution.

use super::super::Service;
use super::super::wire::{ACTIVITY, Broadcast, RequestOutcome, error_outcome};
use crate::factory;
use crate::keyring::{KeyringError, SecretPresence};
use crate::log::{Event, Log};
use crate::settings::{self, LeverSettings};
use crowbar_protocol::lever::{
    BackendReadiness, CapabilityBackend, CapabilityHarnessWire, CapabilityResolvedTarget, CapabilitySettings,
    CapabilityStatus, CapabilityTarget, DEFAULT_PROVIDER_SECRET_NAME, ErrorCode, HarnessInstanceConfig,
    ImageGenerationStatusWire, InstanceState, MAX_PROVIDER_SECRET_BYTES, ProviderConfig, ProviderKeyStatus,
    ProviderStatusWire, Reply as WireReply, Route, RouteCandidate, RouteChoice, SecretValue, check_base_url,
    resolve_route,
};
use std::collections::HashMap;

fn keyring_refusal(err: KeyringError) -> RequestOutcome {
    match err {
        KeyringError::Locked(msg) => error_outcome(ErrorCode::Locked, &msg),
        KeyringError::Failed(msg) => error_outcome(ErrorCode::KeyringError, &msg),
    }
}

fn no_provider(id: &str) -> RequestOutcome {
    error_outcome(ErrorCode::NoInstance, &format!("There is no Provider '{id}'."))
}

fn check_secret(value: &SecretValue) -> Result<(), RequestOutcome> {
    let text = value.as_str();
    if text.trim().is_empty() || text.len() > MAX_PROVIDER_SECRET_BYTES || text.chars().any(char::is_control) {
        return Err(error_outcome(
            ErrorCode::InvalidRequest,
            &format!("Enter an API key of 1-{MAX_PROVIDER_SECRET_BYTES} bytes without control characters."),
        ));
    }
    Ok(())
}

fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

fn refuse_control(provider: &ProviderConfig) -> Result<(), RequestOutcome> {
    let fields = [
        Some(provider.id.as_str()),
        Some(provider.name.as_str()),
        provider.base_url.as_deref(),
        provider.api_key_secret.as_deref(),
        provider.default_model.as_deref(),
    ];
    if fields.into_iter().flatten().chain(provider.models.iter().map(String::as_str)).any(has_control) {
        return Err(error_outcome(
            ErrorCode::InvalidRequest,
            "Use Provider fields without control characters.",
        ));
    }
    Ok(())
}

fn refuse_control_in_targets(capabilities: &CapabilitySettings) -> Result<(), RequestOutcome> {
    let named = capabilities.slots().into_iter().any(|(_, target)| match target {
        CapabilityTarget::Provider { provider, model } => {
            has_control(provider) || model.as_deref().is_some_and(has_control)
        }
        CapabilityTarget::Harness { instance } => has_control(instance),
        CapabilityTarget::Auto | CapabilityTarget::Off => false,
    });
    if named {
        return Err(error_outcome(
            ErrorCode::InvalidRequest,
            "Use Capability targets without control characters.",
        ));
    }
    Ok(())
}

fn validate_next(next: &LeverSettings) -> Result<(), RequestOutcome> {
    settings::validate_capabilities(&next.providers, &next.capabilities, &next.instances)
        .map_err(|err| error_outcome(ErrorCode::InvalidRequest, &err))
}

fn normalize_provider(mut provider: ProviderConfig) -> ProviderConfig {
    provider.id = provider.id.trim().to_string();
    provider.name = provider.name.trim().to_string();
    provider.base_url = provider.base_url.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    provider.api_key_secret = provider
        .api_key_secret
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    provider.default_model = provider
        .default_model
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    provider.models = provider
        .models
        .into_iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .collect();
    if provider.requires_secret() && provider.api_key_secret.is_none() {
        provider.api_key_secret = Some(DEFAULT_PROVIDER_SECRET_NAME.to_string());
    }
    provider
}

fn normalize_capabilities(mut capabilities: CapabilitySettings) -> CapabilitySettings {
    for slot in capabilities.slots_mut() {
        match slot {
            CapabilityTarget::Provider { provider, model } => {
                *provider = provider.trim().to_string();
                *model = model.take().map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
            }
            CapabilityTarget::Harness { instance } => *instance = instance.trim().to_string(),
            CapabilityTarget::Auto | CapabilityTarget::Off => {}
        }
    }
    capabilities
}

fn harness_runnable(state: InstanceState) -> bool {
    matches!(state, InstanceState::Ready | InstanceState::SignedIn)
}

fn provider_readiness(provider: &ProviderConfig, key: ProviderKeyStatus) -> BackendReadiness {
    if !provider.enabled {
        return BackendReadiness::Disabled;
    }
    match key {
        ProviderKeyStatus::Set | ProviderKeyStatus::NotRequired => BackendReadiness::Ready,
        ProviderKeyStatus::NotSet => BackendReadiness::KeyNotSet,
        ProviderKeyStatus::Locked => BackendReadiness::KeyringLocked,
    }
}

fn describe_route(route: &Route<&str>, settings: &LeverSettings) -> Option<String> {
    let name = |backend: CapabilityBackend, id: &str| match backend {
        CapabilityBackend::Provider => settings
            .provider(id)
            .map_or_else(|| format!("Provider '{id}'"), |p| format!("Provider {}", p.name)),
        CapabilityBackend::Harness => settings
            .instance(id)
            .map_or_else(|| format!("harness instance '{id}'"), |i| format!("harness {}", i.name)),
    };
    Some(match *route {
        Route::Resolved(..) => return None,
        Route::Off => "Image generation is off. Turn it on in Lever Settings.".to_string(),
        Route::NoBackend => {
            "No image-capable harness or ready Provider is set up. Add a Provider or enable a harness that generates images in Lever Settings.".to_string()
        }
        Route::Ambiguous(count) => format!(
            "{count} harnesses or Providers can generate images. Choose one for image generation in Lever Settings."
        ),
        Route::Missing(backend, id) => format!("Image generation is set to {}, which is not configured.", name(backend, id)),
        Route::NotReady(backend, id, readiness) => {
            let target = name(backend, id);
            match readiness {
                BackendReadiness::Ready => return None,
                BackendReadiness::Disabled => format!("Image generation is set to {target}, which is switched off."),
                BackendReadiness::NotCapable => format!("Image generation is set to {target}, which cannot generate images."),
                BackendReadiness::NotRunnable => {
                    format!("Image generation is set to {target}, which is not installed, signed in or able to run.")
                }
                BackendReadiness::KeyNotSet => {
                    format!("Image generation is set to {target}, whose API key is not set in the keyring.")
                }
                BackendReadiness::KeyringLocked => {
                    format!("The keyring is locked. Unlock the desktop to use {target} for image generation.")
                }
            }
        }
    })
}

impl Service {
    fn provider_key_status(&mut self, provider: &ProviderConfig) -> ProviderKeyStatus {
        let Some(name) = provider.api_key_secret.as_deref() else {
            return ProviderKeyStatus::NotRequired;
        };
        if let Some(status) = self.instances.provider_keys.get(&provider.id) {
            return *status;
        }
        let status = match self.instances.keyring.provider_secret_status(&provider.id, name) {
            SecretPresence::Set => ProviderKeyStatus::Set,
            SecretPresence::NotSet => ProviderKeyStatus::NotSet,
            SecretPresence::Locked(_) => ProviderKeyStatus::Locked,
        };
        self.instances.provider_keys.insert(provider.id.clone(), status);
        status
    }

    /// Forgets what Lever last read of the Providers' keyring entries, so
    /// the next status reads them again.
    pub(in super::super) fn forget_provider_keys(&mut self) {
        self.instances.provider_keys.clear();
    }

    fn image_capable(inst: &HarnessInstanceConfig) -> bool {
        factory::describe(inst.kind).native_image_generation
    }

    fn harness_readiness(&self, inst: &HarnessInstanceConfig) -> BackendReadiness {
        if !inst.enabled {
            BackendReadiness::Disabled
        } else if !Self::image_capable(inst) {
            BackendReadiness::NotCapable
        } else if harness_runnable(self.instance_status(inst).state) {
            BackendReadiness::Ready
        } else {
            BackendReadiness::NotRunnable
        }
    }

    /// The non-secret status of every Capability slot, with the Providers
    /// and image-capable harness instances that could serve it.
    pub(in super::super) fn capability_status(&mut self) -> CapabilityStatus {
        let settings = self.instances.settings().clone();
        let mut keys = HashMap::new();
        let providers: Vec<ProviderStatusWire> = settings
            .providers
            .iter()
            .map(|p| {
                let key_status = self.provider_key_status(p);
                keys.insert(p.id.as_str(), key_status);
                let base_url = p.effective_base_url().to_string();
                ProviderStatusWire {
                    id: p.id.clone(),
                    kind: p.kind,
                    name: p.name.clone(),
                    insecure_http_warning: check_base_url(&base_url).is_ok_and(|url| url.is_insecure()),
                    base_url,
                    default_model: p.effective_default_model().to_string(),
                    models: p.models.clone(),
                    enabled: p.enabled,
                    key_status,
                    api_key_secret: p.api_key_secret.clone(),
                    allow_insecure_http: p.allow_insecure_http,
                }
            })
            .collect();
        let mut candidates: Vec<RouteCandidate<&str>> = settings
            .instances
            .iter()
            .filter(|inst| Self::image_capable(inst) || settings.capabilities.image_generation.instance() == Some(&inst.id))
            .map(|inst| RouteCandidate {
                backend: CapabilityBackend::Harness,
                id: inst.id.as_str(),
                readiness: self.harness_readiness(inst),
            })
            .collect();
        let harnesses = settings
            .instances
            .iter()
            .filter(|inst| Self::image_capable(inst))
            .map(|inst| CapabilityHarnessWire {
                instance: inst.id.clone(),
                name: inst.name.clone(),
                ready: self.harness_readiness(inst) == BackendReadiness::Ready,
            })
            .collect();
        candidates.extend(settings.providers.iter().map(|p| RouteCandidate {
            backend: CapabilityBackend::Provider,
            id: p.id.as_str(),
            readiness: provider_readiness(p, keys.get(p.id.as_str()).copied().unwrap_or(ProviderKeyStatus::Locked)),
        }));
        let configured = settings.capabilities.image_generation.clone();
        let route = resolve_route(RouteChoice::of(&configured), None, &candidates);
        let resolved = match route {
            Route::Resolved(CapabilityBackend::Provider, id) => settings.provider(id).map(|p| {
                let model = match &configured {
                    CapabilityTarget::Provider { model: Some(model), .. } => model.clone(),
                    _ => p.effective_default_model().to_string(),
                };
                CapabilityResolvedTarget::Provider {
                    provider: p.id.clone(),
                    provider_name: p.name.clone(),
                    model,
                }
            }),
            Route::Resolved(CapabilityBackend::Harness, id) => {
                settings.instance(id).map(|inst| CapabilityResolvedTarget::Harness {
                    instance: inst.id.clone(),
                    name: inst.name.clone(),
                })
            }
            _ => None,
        };
        CapabilityStatus {
            image_generation: ImageGenerationStatusWire {
                state: route.availability(),
                reason: describe_route(&route, &settings),
                reason_code: route.reason(),
                configured,
                resolved,
                providers,
                harnesses,
            },
            settings_error: self.instances.settings_error().map(str::to_string),
        }
    }

    fn capability_reply(&mut self) -> RequestOutcome {
        let status = self.capability_status();
        self.instances.last_capabilities = Some(status.clone());
        RequestOutcome {
            reply: Some(WireReply::CapabilityStatus(status.clone()).into()),
            subscribe: None,
            broadcasts: vec![Broadcast {
                thread_id: ACTIVITY.to_string(),
                message: crowbar_protocol::lever::Event::CapabilityStatus(status).into(),
            }],
        }
    }

    /// A `capability-status` event for watchers when the status changed
    /// since Lever last sent one.
    pub(in super::super) fn capability_broadcast_if_changed(&mut self) -> Option<Broadcast> {
        let status = self.capability_status();
        if self.instances.last_capabilities.as_ref() == Some(&status) {
            return None;
        }
        self.instances.last_capabilities = Some(status.clone());
        Some(Broadcast {
            thread_id: ACTIVITY.to_string(),
            message: crowbar_protocol::lever::Event::CapabilityStatus(status).into(),
        })
    }

    pub(in super::super) fn handle_capability_status(&mut self) -> RequestOutcome {
        self.forget_provider_keys();
        let status = self.capability_status();
        self.instances.last_capabilities = Some(status.clone());
        RequestOutcome {
            reply: Some(WireReply::CapabilityStatus(status).into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    fn save_capability_settings(&mut self, next: LeverSettings) -> Result<(), RequestOutcome> {
        self.instances
            .save_settings(next)
            .map_err(|err| error_outcome(ErrorCode::StorageError, &err))
    }

    pub(in super::super) fn handle_add_provider(
        &mut self,
        provider: ProviderConfig,
        api_key: Option<SecretValue>,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(outcome) = refuse_control(&provider) {
            return outcome;
        }
        let mut provider = normalize_provider(provider);
        if let Some(key) = api_key.as_ref() {
            if let Err(outcome) = check_secret(key) {
                return outcome;
            }
            if provider.api_key_secret.is_none() {
                provider.api_key_secret = Some(DEFAULT_PROVIDER_SECRET_NAME.to_string());
            }
        }
        if let Err(err) = settings::validate_provider(&provider) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let prev = self.instances.settings().clone();
        if prev.provider(&provider.id).is_some() {
            return error_outcome(
                ErrorCode::AlreadyExists,
                &format!("A Provider with ID '{}' already exists.", provider.id),
            );
        }
        let id = provider.id.clone();
        let secret_name = provider.api_key_secret.clone();
        let mut next = prev;
        next.providers.push(provider);
        if let Err(outcome) = validate_next(&next) {
            return outcome;
        }
        let stored = match (api_key.as_ref(), secret_name.as_deref()) {
            (Some(key), Some(name)) => {
                if let Err(err) = self.instances.keyring.set_provider_secret(&id, name, key) {
                    return keyring_refusal(err);
                }
                true
            }
            _ => false,
        };
        drop(api_key);
        if let Err(outcome) = self.save_capability_settings(next) {
            if stored {
                let _ = self.instances.keyring.remove_provider_secrets(&id);
            }
            return outcome;
        }
        self.instances.provider_keys.remove(&id);
        let _ = log.write(Event::Harness, &format!("added Provider '{id}'"));
        self.capability_reply()
    }

    pub(in super::super) fn handle_update_provider(&mut self, provider: ProviderConfig, log: &mut Log) -> RequestOutcome {
        if let Err(outcome) = refuse_control(&provider) {
            return outcome;
        }
        let provider = normalize_provider(provider);
        if let Err(err) = settings::validate_provider(&provider) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let prev = self.instances.settings().clone();
        let Some(pos) = prev.providers.iter().position(|p| p.id == provider.id) else {
            return no_provider(&provider.id);
        };
        let id = provider.id.clone();
        let old_secret = prev.providers[pos].api_key_secret.clone();
        let secret_renamed = old_secret.is_some() && old_secret != provider.api_key_secret;
        if secret_renamed
            && let Some(name) = old_secret.as_deref()
            && let SecretPresence::Locked(msg) = self.instances.keyring.provider_secret_status(&id, name)
        {
            return error_outcome(ErrorCode::Locked, &msg);
        }
        let mut next = prev.clone();
        next.providers[pos] = provider;
        if let Err(outcome) = validate_next(&next) {
            return outcome;
        }
        if let Err(outcome) = self.save_capability_settings(next) {
            return outcome;
        }
        if secret_renamed && let Err(err) = self.instances.keyring.remove_provider_secrets(&id) {
            let _ = self.instances.save_settings(prev);
            return keyring_refusal(err);
        }
        self.instances.provider_keys.remove(&id);
        let _ = log.write(Event::Harness, &format!("updated Provider '{id}'"));
        self.capability_reply()
    }

    pub(in super::super) fn handle_remove_provider(&mut self, id: &str, log: &mut Log) -> RequestOutcome {
        let prev = self.instances.settings().clone();
        let Some(pos) = prev.providers.iter().position(|p| p.id == id) else {
            return no_provider(id);
        };
        let secret = prev.providers[pos].api_key_secret.clone();
        if let Some(name) = secret.as_deref()
            && let SecretPresence::Locked(msg) = self.instances.keyring.provider_secret_status(id, name)
        {
            return error_outcome(ErrorCode::Locked, &msg);
        }
        let mut next = prev.clone();
        next.providers.remove(pos);
        next.turn_off_missing_targets();
        if let Err(outcome) = self.save_capability_settings(next) {
            return outcome;
        }
        if secret.is_some()
            && let Err(err) = self.instances.keyring.remove_provider_secrets(id)
        {
            let _ = self.instances.save_settings(prev);
            return keyring_refusal(err);
        }
        self.instances.provider_keys.remove(id);
        let _ = log.write(Event::Harness, &format!("removed Provider '{id}'"));
        self.capability_reply()
    }

    pub(in super::super) fn handle_set_provider_secret(
        &mut self,
        id: &str,
        value: SecretValue,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(outcome) = check_secret(&value) {
            return outcome;
        }
        let prev = self.instances.settings().clone();
        let Some(pos) = prev.providers.iter().position(|p| p.id == id) else {
            return no_provider(id);
        };
        let declared = prev.providers[pos].api_key_secret.clone();
        let name = declared
            .clone()
            .unwrap_or_else(|| DEFAULT_PROVIDER_SECRET_NAME.to_string());
        if let Err(err) = self.instances.keyring.set_provider_secret(id, &name, &value) {
            return keyring_refusal(err);
        }
        drop(value);
        if declared.is_none() {
            let mut next = prev;
            next.providers[pos].api_key_secret = Some(name);
            if let Err(outcome) = self.save_capability_settings(next) {
                let _ = self.instances.keyring.remove_provider_secrets(id);
                return outcome;
            }
        }
        self.instances
            .provider_keys
            .insert(id.to_string(), ProviderKeyStatus::Set);
        let _ = log.write(Event::Harness, &format!("saved the API key for Provider '{id}'"));
        self.capability_reply()
    }

    pub(in super::super) fn handle_remove_provider_secret(&mut self, id: &str, log: &mut Log) -> RequestOutcome {
        let Some(provider) = self.instances.settings().provider(id) else {
            return no_provider(id);
        };
        let declared = provider.api_key_secret.is_some();
        if let Err(err) = self.instances.keyring.remove_provider_secrets(id) {
            return keyring_refusal(err);
        }
        if declared {
            self.instances
                .provider_keys
                .insert(id.to_string(), ProviderKeyStatus::NotSet);
        }
        let _ = log.write(Event::Harness, &format!("removed the API key for Provider '{id}'"));
        self.capability_reply()
    }

    pub(in super::super) fn handle_set_capabilities(
        &mut self,
        capabilities: CapabilitySettings,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(outcome) = refuse_control_in_targets(&capabilities) {
            return outcome;
        }
        let capabilities = normalize_capabilities(capabilities);
        let prev = self.instances.settings().clone();
        if let Err(err) = settings::validate_capabilities(&prev.providers, &capabilities, &prev.instances) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let mut next = prev;
        next.capabilities = capabilities;
        if let Err(outcome) = self.save_capability_settings(next) {
            return outcome;
        }
        let _ = log.write(Event::Harness, "updated the Capability choices");
        self.capability_reply()
    }
}
