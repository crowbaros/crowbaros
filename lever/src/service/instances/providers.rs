mod keys;
mod project;

use super::super::wire::{ACTIVITY, Broadcast, Effects, PeerReply, RequestOutcome, error_outcome};
use super::InstanceCoordinator;
use crate::factory;
use crate::keyring::{KeyringError, ProviderKey};
use crate::log::{Event, Log};
use crate::settings::{self, LeverSettings};
use crate::store::Store;
use crowbar_protocol::lever::{
    BackendReadiness, CapabilityBackend, CapabilityHarnessWire, CapabilityResolvedTarget, CapabilitySettings,
    CapabilityStatus, CapabilityTarget, ClientRequest, DEFAULT_PROVIDER_SECRET_NAME, ErrorCode, HarnessInstanceConfig,
    ImageGenerationStatusWire, InstanceState, MAX_PROVIDER_SECRET_BYTES, ProjectCapabilityRule, ProviderConfig,
    ProviderKeyStatus, ProviderStatusWire, Reply as WireReply, Route, RouteCandidate, SecretValue, check_base_url,
    resolve_image_route,
};
pub(super) use keys::ProviderKeys;
use keys::{Change, Edit, Stage};
use std::collections::HashMap;

pub(in super::super) enum ResolvedImageTarget {
    Provider(Box<crate::image_gen::DirectProviderSpec>),
    Harness {
        instance: Box<HarnessInstanceConfig>,
        model: String,
        capability_label: String,
    },
}

impl ResolvedImageTarget {
    pub(in super::super) fn same_approved(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Provider(a), Self::Provider(b)) => {
                a.provider_id == b.provider_id
                    && a.provider_name == b.provider_name
                    && a.kind == b.kind
                    && a.base_url == b.base_url
                    && a.model == b.model
                    && a.provider_key == b.provider_key
                    && a.allow_insecure_http == b.allow_insecure_http
            }
            (
                Self::Harness {
                    instance: a_inst,
                    model: a_model,
                    capability_label: a_cap,
                },
                Self::Harness {
                    instance: b_inst,
                    model: b_model,
                    capability_label: b_cap,
                },
            ) => a_inst == b_inst && a_model == b_model && a_cap == b_cap,
            _ => false,
        }
    }
}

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
    if text.is_empty()
        || text.trim() != text
        || text.len() > MAX_PROVIDER_SECRET_BYTES
        || text.chars().any(char::is_control)
    {
        return Err(error_outcome(
            ErrorCode::InvalidRequest,
            &format!(
                "Enter an API key of 1-{MAX_PROVIDER_SECRET_BYTES} bytes without surrounding spaces or control characters."
            ),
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
    if fields
        .into_iter()
        .flatten()
        .chain(provider.models.iter().map(String::as_str))
        .any(has_control)
    {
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
    provider.base_url = provider
        .base_url
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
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
        Route::Restricted => "The project does not allow this image generation target or Model. Check Projects in Lever Settings.".into(),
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

struct ImageSelection<'a> {
    route: Route<&'a str>,
    model: Option<&'a str>,
    reason: Option<String>,
}

pub(in super::super) struct Capabilities<'a> {
    instances: &'a mut InstanceCoordinator,
    store: &'a Store,
    states: HashMap<String, InstanceState>,
}

impl<'a> Capabilities<'a> {
    pub(super) fn new(
        instances: &'a mut InstanceCoordinator,
        store: &'a Store,
        states: HashMap<String, InstanceState>,
    ) -> Self {
        Self {
            instances,
            store,
            states,
        }
    }

    fn image_capable(inst: &HarnessInstanceConfig) -> bool {
        factory::native_image_generator(inst.kind).is_some()
    }

    fn harness_readiness(&self, inst: &HarnessInstanceConfig) -> BackendReadiness {
        if !inst.enabled {
            BackendReadiness::Disabled
        } else if !Self::image_capable(inst) {
            BackendReadiness::NotCapable
        } else {
            let version = self.instances.probe_of(&inst.id).and_then(|p| p.version.as_deref());
            match self.states.get(&inst.id) {
                Some(InstanceState::Ready | InstanceState::SignedIn)
                    if factory::supports_ephemeral_image_generation(inst, version) =>
                {
                    BackendReadiness::Ready
                }
                Some(InstanceState::Locked) => BackendReadiness::KeyringLocked,
                _ => BackendReadiness::NotRunnable,
            }
        }
    }

    fn provider_status(&self, p: &ProviderConfig) -> ProviderStatusWire {
        let key_status = self.instances.provider_keys.status(p);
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
    }

    pub(in super::super) fn matches_provider(&self, expected: &ProviderStatusWire) -> bool {
        self.instances
            .settings()
            .provider(&expected.id)
            .is_some_and(|p| self.provider_status(p) == *expected)
    }

    fn image_candidates(&self) -> Vec<RouteCandidate<&str>> {
        let settings = self.instances.settings();
        let mut candidates: Vec<RouteCandidate<&str>> = settings
            .instances
            .iter()
            .map(|inst| RouteCandidate {
                backend: CapabilityBackend::Harness,
                id: inst.id.as_str(),
                readiness: self.harness_readiness(inst),
            })
            .collect();
        candidates.extend(settings.providers.iter().map(|p| RouteCandidate {
            backend: CapabilityBackend::Provider,
            id: p.id.as_str(),
            readiness: provider_readiness(p, self.instances.provider_keys.status(p)),
        }));
        candidates
    }

    fn resolved_image(&self, route: Route<&str>, pinned_model: Option<&str>) -> Option<CapabilityResolvedTarget> {
        let settings = self.instances.settings();
        match route {
            Route::Resolved(CapabilityBackend::Provider, id) => settings.provider(id).map(|p| {
                let model = pinned_model.unwrap_or_else(|| p.effective_default_model()).to_string();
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
                    model: factory::native_image_generator(inst.kind).map(|s| s.model.to_string()),
                    capability_label: factory::native_image_generator(inst.kind)
                        .map(|s| s.capability_label.to_string()),
                })
            }
            _ => None,
        }
    }

    fn image_selection<'route>(
        &'route self,
        limit: Option<&'route ProjectCapabilityRule>,
        backend: Option<CapabilityBackend>,
        id: Option<&'route str>,
        model: Option<&'route str>,
    ) -> ImageSelection<'route> {
        let settings = self.instances.settings();
        let configured = &settings.capabilities.image_generation;
        let request = match (backend, id) {
            (_, None) => None,
            (Some(kind), Some(id)) => Some((kind, id)),
            (None, Some(id)) if settings.instance(id).is_some() => {
                if settings.provider(id).is_some()
                    && !matches!(configured, CapabilityTarget::Off)
                    && !limit.is_some_and(ProjectCapabilityRule::is_off)
                {
                    return ImageSelection {
                        route: Route::Ambiguous(2),
                        model: None,
                        reason: Some(format!(
                            "Both a Provider and a Harness use id '{id}'. Specify backend ('provider' or 'harness') to choose one."
                        )),
                    };
                }
                Some((CapabilityBackend::Harness, id))
            }
            (None, Some(id)) => Some((CapabilityBackend::Provider, id)),
        };
        let (route, model) = resolve_image_route(configured, limit, request, model, &self.image_candidates());
        if let Route::Resolved(CapabilityBackend::Provider, id) = route
            && let Some(provider) = settings.provider(id)
            && provider.kind == crowbar_protocol::lever::ProviderKind::GoogleGemini
            && let Err(error) =
                crate::image_gen::gemini_model_id(model.unwrap_or_else(|| provider.effective_default_model()))
        {
            return ImageSelection {
                route: Route::NotReady(CapabilityBackend::Provider, id, BackendReadiness::NotCapable),
                model: None,
                reason: Some(error.message),
            };
        }
        if let Route::Resolved(CapabilityBackend::Harness, id) = route
            && let Some(requested) = model
            && let Some(instance) = settings.instance(id)
            && let Some(spec) = factory::native_image_generator(instance.kind)
            && requested != spec.model
        {
            return ImageSelection {
                route: Route::NotReady(CapabilityBackend::Harness, id, BackendReadiness::NotCapable),
                model: None,
                reason: Some(format!(
                    "Harness '{}' supports only verified image-generation model '{}'.",
                    instance.name, spec.model
                )),
            };
        }
        let reason = match route {
            Route::Off if !matches!(configured, CapabilityTarget::Off) => {
                Some("The folder limits turn image generation off.".into())
            }
            Route::NoBackend if limit.is_some() => Some("No allowed Provider or harness is ready.".into()),
            _ => describe_route(&route, settings),
        };
        ImageSelection { route, model, reason }
    }

    pub(in crate::service) fn image_status(&self, limit: Option<&ProjectCapabilityRule>) -> ImageGenerationStatusWire {
        let ImageSelection { route, model, reason } = self.image_selection(limit, None, None, None);
        ImageGenerationStatusWire {
            state: route.availability(),
            reason,
            reason_code: route.reason(),
            configured: self.instances.settings().capabilities.image_generation.clone(),
            resolved: self.resolved_image(route, model),
            providers: Vec::new(),
            harnesses: Vec::new(),
        }
    }

    /// The non-secret status of every Capability slot, with the Providers
    /// and image-capable harness instances that could serve it.
    fn capability_status(&self) -> CapabilityStatus {
        let settings = self.instances.settings();
        let providers = settings.providers.iter().map(|p| self.provider_status(p)).collect();
        let harnesses = settings
            .instances
            .iter()
            .filter(|inst| inst.enabled && Self::image_capable(inst))
            .map(|inst| {
                let spec = factory::native_image_generator(inst.kind);
                CapabilityHarnessWire {
                    instance: inst.id.clone(),
                    name: inst.name.clone(),
                    model: spec.map(|s| s.model.to_string()),
                    capability_label: spec.map(|s| s.capability_label.to_string()),
                    ready: self.harness_readiness(inst) == BackendReadiness::Ready,
                }
            })
            .collect();
        CapabilityStatus {
            project_capabilities: settings.project_capabilities.clone(),
            image_generation: ImageGenerationStatusWire {
                providers,
                harnesses,
                ..self.image_status(None)
            },
            settings_error: self
                .instances
                .settings_error()
                .map(str::to_string)
                .or_else(|| self.instances.provider_keys.cleanup_error()),
        }
    }

    pub(in super::super) fn thread_image_snapshot(
        &self,
        limit: Option<&ProjectCapabilityRule>,
    ) -> Option<ImageGenerationStatusWire> {
        if self.instances.settings_error().is_some() || self.instances.provider_keys.cleanup_error().is_some() {
            return None;
        }
        let mut image = self.image_status(limit);
        if let Some(CapabilityResolvedTarget::Provider { provider, .. }) = &image.resolved {
            image
                .providers
                .push(self.provider_status(self.instances.settings().provider(provider)?));
        }
        Some(image)
    }

    pub(in super::super) fn remember_initial_status(&mut self) {
        self.instances.provider_keys.restore(self.store);
        if self.instances.provider_keys.cleanup_error().is_some() {
            self.instances.refresh_provider_keys();
        }
        self.instances.last_capabilities = Some(self.capability_status());
    }

    fn broadcast(&mut self, status: &CapabilityStatus) -> Option<Broadcast> {
        if self.instances.last_capabilities.as_ref() == Some(status) {
            return None;
        }
        self.instances.last_capabilities = Some(status.clone());
        Some(Broadcast {
            thread_id: ACTIVITY.to_string(),
            message: crowbar_protocol::lever::Event::CapabilityStatus(status.clone()).into(),
        })
    }

    pub(super) fn capability_broadcast_if_changed(&mut self) -> Option<Broadcast> {
        if self.instances.provider_keys.busy() {
            return None;
        }
        self.broadcast(&self.capability_status())
    }

    fn reply(&mut self, peer: u64) -> RequestOutcome {
        if self.instances.provider_keys.busy() {
            self.instances.provider_keys.wait(peer);
            return RequestOutcome::default();
        }
        let status = self.capability_status();
        RequestOutcome {
            broadcasts: self.broadcast(&status).into_iter().collect(),
            reply: Some(WireReply::CapabilityStatus(status).into()),
            subscribe: None,
        }
    }

    pub(in super::super) fn handle_capability_status(&mut self, peer: u64) -> RequestOutcome {
        if !self.instances.provider_keys.busy() {
            self.instances.provider_keys.retry_storage(self.store);
            self.instances.refresh_provider_keys();
        }
        self.reply(peer)
    }

    pub(in super::super) fn matches_edit(&self, request: &ClientRequest) -> bool {
        let (id, expected) = match request {
            ClientRequest::UpdateProvider { provider, expected } => (&provider.id, expected),
            ClientRequest::RemoveProvider { id, expected }
            | ClientRequest::SetProviderSecret {
                provider: id, expected, ..
            }
            | ClientRequest::RemoveProviderSecret { provider: id, expected } => (id, expected),
            _ => return true,
        };
        let Some(expected) = expected.as_deref() else {
            return true;
        };
        let Some(current) = self.instances.settings().provider(id) else {
            return false;
        };
        let mut shown = current.clone();
        shown.base_url = Some(current.effective_base_url().into());
        shown.default_model = Some(current.effective_default_model().into());
        current == expected || &shown == expected
    }

    pub(in super::super) fn provider_keys_busy(&self) -> bool {
        self.instances.provider_keys.busy()
    }

    pub(in super::super) fn resolve_image_tool_target(
        &self,
        request: &crate::image_gen::ValidatedImageRequest,
        limit: Option<&ProjectCapabilityRule>,
    ) -> Result<ResolvedImageTarget, &'static str> {
        let selection = self.image_selection(
            limit,
            request.backend,
            request.provider.as_deref(),
            request.model.as_deref(),
        );
        let route = selection.route;
        self.resolve_image_selection(selection, request.provider.is_some(), request.model.is_some())
            .map_err(|error| match route {
                Route::Off | Route::NotReady(_, _, BackendReadiness::Disabled) => {
                    "Image generation is switched off for this destination."
                }
                Route::Missing(..) => "The selected image generator is not configured.",
                Route::Restricted => "The project does not allow this image target or Model.",
                Route::Ambiguous(_) => "Specify an image backend and target to resolve the ambiguity.",
                Route::NotReady(CapabilityBackend::Harness, id, BackendReadiness::NotCapable) => {
                    if self.instances.settings().instance(id).is_some_and(Self::image_capable) {
                        "The requested image Model is not verified for this Harness."
                    } else {
                        "The selected Harness cannot generate images."
                    }
                }
                _ => error.kind.image_tool_message(),
            })
    }

    pub(in super::super) fn resolve_image_target(
        &self,
        backend: Option<CapabilityBackend>,
        provider: Option<&str>,
        requested_model: Option<&str>,
        limit: Option<&ProjectCapabilityRule>,
    ) -> Result<ResolvedImageTarget, crate::image_gen::ImageGenError> {
        self.resolve_image_selection(
            self.image_selection(limit, backend, provider, requested_model),
            provider.is_some(),
            requested_model.is_some(),
        )
    }

    fn resolve_image_selection(
        &self,
        selection: ImageSelection<'_>,
        explicit: bool,
        model_requested: bool,
    ) -> Result<ResolvedImageTarget, crate::image_gen::ImageGenError> {
        use crate::image_gen::{DirectProviderSpec, ImageGenError, ImageGenErrorKind, validate};
        use crate::keyring::ProviderKey;

        if self.instances.provider_keys.busy() {
            return Err(ImageGenError::new(
                ImageGenErrorKind::Refused,
                "Provider keyring status is still updating. Try again in a moment.",
            ));
        }

        let settings = self.instances.settings();
        let ImageSelection { route, model, reason } = selection;

        let provider_id = match route {
            Route::Resolved(CapabilityBackend::Provider, id) => id,
            Route::Resolved(CapabilityBackend::Harness, id) => {
                let Some(inst) = settings.instance(id) else {
                    return Err(ImageGenError::new(
                        ImageGenErrorKind::NoInstance,
                        format!("There is no configured harness '{id}'."),
                    ));
                };
                let Some(spec) = factory::native_image_generator(inst.kind) else {
                    return Err(ImageGenError::new(
                        ImageGenErrorKind::Unsupported,
                        format!("Harness '{}' cannot generate images.", inst.name),
                    ));
                };
                return Ok(ResolvedImageTarget::Harness {
                    instance: Box::new(inst.clone()),
                    model: spec.model.to_string(),
                    capability_label: spec.capability_label.to_string(),
                });
            }
            Route::Off | Route::Restricted => {
                return Err(ImageGenError::new(
                    ImageGenErrorKind::Refused,
                    reason.unwrap_or_else(|| "Image generation is off.".to_string()),
                ));
            }
            Route::Missing(CapabilityBackend::Harness, id) if explicit => {
                return Err(ImageGenError::new(
                    ImageGenErrorKind::NoInstance,
                    format!("There is no configured harness '{id}'."),
                ));
            }
            Route::Missing(CapabilityBackend::Provider, id) if explicit => {
                return Err(ImageGenError::new(
                    ImageGenErrorKind::NoInstance,
                    format!("There is no configured Provider '{id}'."),
                ));
            }
            Route::NotReady(CapabilityBackend::Harness, _, BackendReadiness::NotCapable) if model_requested => {
                return Err(ImageGenError::new(
                    ImageGenErrorKind::Unsupported,
                    reason.unwrap_or_else(|| "This Harness does not support the requested image Model.".into()),
                ));
            }
            Route::NotReady(CapabilityBackend::Harness, id, readiness) if explicit => {
                let target = settings
                    .instance(id)
                    .map_or_else(|| format!("harness '{id}'"), |i| format!("harness {}", i.name));
                return match readiness {
                    BackendReadiness::KeyringLocked => Err(ImageGenError::new(
                        ImageGenErrorKind::Locked,
                        format!("The keyring is locked. Unlock the desktop to use {target} for image generation."),
                    )),
                    BackendReadiness::Disabled => Err(ImageGenError::new(
                        ImageGenErrorKind::Refused,
                        format!("{target} is switched off."),
                    )),
                    BackendReadiness::NotCapable => Err(ImageGenError::new(
                        ImageGenErrorKind::Unsupported,
                        format!("{target} cannot generate images."),
                    )),
                    _ => Err(ImageGenError::new(
                        ImageGenErrorKind::Refused,
                        format!("{target} is not installed, signed in or able to run."),
                    )),
                };
            }
            Route::NotReady(CapabilityBackend::Provider, _, BackendReadiness::NotCapable) => {
                return Err(ImageGenError::invalid(
                    reason.unwrap_or_else(|| "Check the Model for this Provider.".into()),
                ));
            }
            Route::NotReady(CapabilityBackend::Provider, id, readiness) if explicit => {
                let target = settings
                    .provider(id)
                    .map_or_else(|| format!("Provider '{id}'"), |p| format!("Provider {}", p.name));
                return match readiness {
                    BackendReadiness::KeyringLocked => Err(ImageGenError::new(
                        ImageGenErrorKind::Locked,
                        format!("The keyring is locked. Unlock the desktop to use {target} for image generation."),
                    )),
                    BackendReadiness::Disabled => Err(ImageGenError::new(
                        ImageGenErrorKind::Refused,
                        format!("{target} is switched off."),
                    )),
                    BackendReadiness::KeyNotSet => Err(ImageGenError::new(
                        ImageGenErrorKind::Refused,
                        format!("{target} has no API key set in the keyring."),
                    )),
                    _ => Err(ImageGenError::new(
                        ImageGenErrorKind::Refused,
                        format!("{target} is not ready for image generation."),
                    )),
                };
            }
            Route::NotReady(_, _, BackendReadiness::KeyringLocked) => {
                return Err(ImageGenError::new(
                    ImageGenErrorKind::Locked,
                    reason.unwrap_or_else(|| "The keyring is locked.".to_string()),
                ));
            }
            Route::Missing(..) | Route::NotReady(..) | Route::NoBackend | Route::Ambiguous(_) => {
                return Err(ImageGenError::new(
                    ImageGenErrorKind::Refused,
                    reason.unwrap_or_else(|| "Image generation is unavailable.".to_string()),
                ));
            }
        };

        let Some(provider_cfg) = settings.provider(provider_id) else {
            return Err(ImageGenError::new(
                ImageGenErrorKind::NoInstance,
                format!("There is no configured Provider '{provider_id}'."),
            ));
        };

        let chosen_model = model.unwrap_or_else(|| provider_cfg.effective_default_model());
        let model = validate::validate_model_id(chosen_model)?;
        let base_url =
            validate::validate_base_url(provider_cfg.effective_base_url(), provider_cfg.allow_insecure_http)?;

        Ok(ResolvedImageTarget::Provider(Box::new(DirectProviderSpec {
            provider_id: provider_cfg.id.clone(),
            provider_name: provider_cfg.name.clone(),
            kind: provider_cfg.kind,
            base_url,
            model,
            keyring: self.instances.keyring(),
            provider_key: ProviderKey::for_provider(provider_cfg),
            settings_current: std::sync::Arc::new(self.instances.settings.check_on_worker()),
            allow_insecure_http: provider_cfg.allow_insecure_http,
        })))
    }

    fn save(&mut self, next: LeverSettings) -> Result<(), RequestOutcome> {
        if !self.instances.settings.backing_file_unchanged() {
            return Err(settings_changed());
        }
        self.instances
            .save_settings(next)
            .map_err(|err| error_outcome(ErrorCode::StorageError, &err))
    }

    fn start_write(&mut self, edit: Edit, change: Change) -> Result<(), RequestOutcome> {
        let Some(runner) = self.instances.probe_runner.as_ref() else {
            return Err(error_outcome(
                ErrorCode::KeyringError,
                "The keyring worker is unavailable.",
            ));
        };
        let keyring = self.instances.keyring();
        self.instances
            .provider_keys
            .write(runner.wake_sender(), keyring, edit, change)
            .map_err(keyring_refusal)
    }

    fn submit(&mut self, edit: Edit, change: Change) -> RequestOutcome {
        self.start_write(edit, change).err().unwrap_or_default()
    }

    fn commit(&mut self, edit: &Edit) -> Result<(), RequestOutcome> {
        if self.instances.settings() != &edit.before || !self.instances.settings.backing_file_unchanged() {
            return Err(settings_changed());
        }
        if let Some(next) = &edit.after {
            self.save(next.clone())?;
        }
        Ok(())
    }

    fn undo_removal(&mut self, edit: Edit) -> Result<(), RequestOutcome> {
        if let Some(saved) = edit.after {
            let restored = if self.instances.settings() == &saved {
                self.save(edit.before)
            } else {
                Err(settings_changed())
            };
            if restored.is_err() {
                self.instances.provider_keys.defer_removal(self.store, edit.id);
            }
            return restored;
        }
        Ok(())
    }

    fn finish_write(
        &mut self,
        mut edit: Edit,
        stage: Stage,
        result: Result<(), KeyringError>,
        log: &mut Log,
    ) -> Result<(), RequestOutcome> {
        match stage {
            Stage::Stored => {
                result.map_err(keyring_refusal)?;
                if edit.after.is_none() {
                    let key =
                        |settings: &LeverSettings| settings.provider(&edit.id).and_then(ProviderKey::for_provider);
                    if key(self.instances.settings()) != key(&edit.before) {
                        return Err(settings_changed());
                    }
                } else if let Err(outcome) = self.commit(&edit) {
                    self.instances.provider_keys.defer_removal(self.store, edit.id);
                    return Err(outcome);
                }
            }
            Stage::Checked => {
                result.map_err(keyring_refusal)?;
                self.commit(&edit)?;
                if edit.after.is_some() {
                    edit.after = Some(self.instances.settings().clone());
                }
                if let Err(outcome) = self.start_write(edit.clone(), Change::Remove) {
                    self.undo_removal(edit)?;
                    return Err(outcome);
                }
                return Ok(());
            }
            Stage::Removed => {
                if let Err(err) = result {
                    self.undo_removal(edit)?;
                    return Err(keyring_refusal(err));
                }
            }
        }
        let _ = log.write(Event::Harness, &edit.message);
        if let Some(peer) = edit.peer {
            self.instances.provider_keys.wait(peer);
        }
        Ok(())
    }

    pub(in super::super) fn collect(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        let mut refresh = self.instances.provider_keys.collect(self.store);
        if let Some((edit, stage, result)) = self.instances.provider_keys.take_write() {
            let peer = edit.peer;
            if let Err(outcome) = self.finish_write(edit, stage, result, log) {
                effects.push_outcome(peer, outcome);
            }
            refresh = true;
        }
        if refresh {
            self.instances.refresh_provider_keys();
        }
        if !self.instances.provider_keys.busy() {
            let waiting = self.instances.provider_keys.take_waiting();
            if !waiting.is_empty() {
                let status = self.capability_status();
                effects.broadcasts.extend(self.broadcast(&status));
                effects.replies.extend(waiting.into_iter().map(|peer_id| PeerReply {
                    peer_id,
                    message: WireReply::CapabilityStatus(status.clone()).into(),
                    subscribe: None,
                }));
            }
        }
        effects
    }

    pub(in super::super) fn handle_add_provider(
        &mut self,
        peer: u64,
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
            provider
                .api_key_secret
                .get_or_insert_with(|| DEFAULT_PROVIDER_SECRET_NAME.to_string());
        }
        if let Err(err) = settings::validate_provider(&provider) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let prev = self.instances.settings();
        if prev.provider(&provider.id).is_some() {
            return error_outcome(
                ErrorCode::AlreadyExists,
                &format!("A Provider with ID '{}' already exists.", provider.id),
            );
        }
        let id = provider.id.clone();
        let mut next = prev.clone();
        next.providers.push(provider);
        if let Err(outcome) = validate_next(&next) {
            return outcome;
        }
        let message = format!("added Provider '{id}'");
        if let Some(value) = api_key {
            return self.submit(
                Edit {
                    peer: Some(peer),
                    id,
                    before: prev.clone(),
                    after: Some(next),
                    message,
                },
                Change::Store(value),
            );
        }
        if let Err(outcome) = self.save(next) {
            return outcome;
        }
        let _ = log.write(Event::Harness, &message);
        self.instances.refresh_provider_keys();
        self.reply(peer)
    }

    pub(in super::super) fn handle_update_provider(
        &mut self,
        peer: u64,
        mut provider: ProviderConfig,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(outcome) = refuse_control(&provider) {
            return outcome;
        }
        let prev = self.instances.settings();
        let Some(pos) = prev.providers.iter().position(|p| p.id == provider.id.trim()) else {
            return no_provider(&provider.id);
        };
        let old = &prev.providers[pos];
        if provider.api_key_secret.is_none() {
            provider.api_key_secret.clone_from(&old.api_key_secret);
        }
        let provider = normalize_provider(provider);
        let id = provider.id.clone();
        let invalidate = old.needs_secret()
            && (old.api_key_secret != provider.api_key_secret
                || old.kind != provider.kind
                || old.effective_base_url() != provider.effective_base_url());
        let mut next = prev.clone();
        next.providers[pos] = provider;
        if let Err(outcome) = validate_next(&next) {
            return outcome;
        }
        let message = format!("updated Provider '{id}'");
        if invalidate {
            return self.submit(
                Edit {
                    peer: Some(peer),
                    id,
                    before: prev.clone(),
                    after: Some(next),
                    message,
                },
                Change::CheckRemoval,
            );
        }
        if let Err(outcome) = self.save(next) {
            return outcome;
        }
        let _ = log.write(Event::Harness, &message);
        self.instances.refresh_provider_keys();
        self.reply(peer)
    }

    pub(in super::super) fn handle_remove_provider(&mut self, peer: u64, id: &str, log: &mut Log) -> RequestOutcome {
        let prev = self.instances.settings();
        let Some(pos) = prev.providers.iter().position(|p| p.id == id) else {
            return no_provider(id);
        };
        let mut next = prev.clone();
        let removed = next.providers.remove(pos);
        next.turn_off_missing_targets();
        let message = format!("removed Provider '{id}'");
        if removed.needs_secret() {
            return self.submit(
                Edit {
                    peer: Some(peer),
                    id: id.to_owned(),
                    before: prev.clone(),
                    after: Some(next),
                    message,
                },
                Change::CheckRemoval,
            );
        }
        if let Err(outcome) = self.save(next) {
            return outcome;
        }
        let _ = log.write(Event::Harness, &message);
        self.reply(peer)
    }

    pub(in super::super) fn handle_set_provider_secret(
        &mut self,
        peer: u64,
        id: &str,
        value: SecretValue,
    ) -> RequestOutcome {
        if let Err(outcome) = check_secret(&value) {
            return outcome;
        }
        let prev = self.instances.settings();
        let Some(pos) = prev.providers.iter().position(|p| p.id == id) else {
            return no_provider(id);
        };
        let declared = prev.providers[pos].api_key_secret.as_ref();
        let name = declared
            .cloned()
            .unwrap_or_else(|| DEFAULT_PROVIDER_SECRET_NAME.to_string());
        let after = declared.is_none().then(|| {
            let mut next = prev.clone();
            next.providers[pos].api_key_secret = Some(name.clone());
            next
        });
        self.submit(
            Edit {
                peer: Some(peer),
                id: id.to_owned(),
                before: prev.clone(),
                after,
                message: format!("saved the API key for Provider '{id}'"),
            },
            Change::Store(value),
        )
    }

    pub(in super::super) fn handle_remove_provider_secret(&mut self, peer: u64, id: &str) -> RequestOutcome {
        let prev = self.instances.settings();
        let Some(provider) = prev.provider(id) else {
            return no_provider(id);
        };
        let after = (!provider.requires_secret() && provider.needs_secret()).then(|| {
            let mut next = prev.clone();
            if let Some(config) = next.providers.iter_mut().find(|p| p.id == id) {
                config.api_key_secret = None;
            }
            next
        });
        self.submit(
            Edit {
                peer: Some(peer),
                id: id.to_owned(),
                before: prev.clone(),
                after,
                message: format!("removed the API key for Provider '{id}'"),
            },
            Change::CheckRemoval,
        )
    }

    pub(in super::super) fn handle_set_capabilities(
        &mut self,
        peer: u64,
        capabilities: CapabilitySettings,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(outcome) = refuse_control_in_targets(&capabilities) {
            return outcome;
        }
        let mut next = self.instances.settings().clone();
        next.capabilities = normalize_capabilities(capabilities);
        if let Err(outcome) = validate_next(&next).and_then(|()| self.save(next)) {
            return outcome;
        }
        let _ = log.write(Event::Harness, "updated the Capability choices");
        self.reply(peer)
    }
}

pub(super) fn settings_changed() -> RequestOutcome {
    error_outcome(
        ErrorCode::Refused,
        "Lever settings changed. Check the current settings before trying again.",
    )
}
