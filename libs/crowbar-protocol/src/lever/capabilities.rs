// SPDX-License-Identifier: MIT
//! Wire contract for Lever's Capabilities and the direct Providers that back
//! them: the Provider and Capability slot records `lever.json` holds, the
//! non-secret `capability-status` snapshot, the rules for a Provider's
//! `base_url` and Model IDs, and the route resolution every caller shares.

use super::serde_helpers::{default_true, is_false};
use serde::{Deserialize, Serialize};

/// The most Providers `lever.json` may configure.
pub const MAX_PROVIDERS: usize = 32;
/// The most Model IDs one Provider may list.
pub const MAX_PROVIDER_MODELS: usize = 64;
/// The longest Model ID, in characters.
pub const MAX_MODEL_ID_CHARS: usize = 200;
/// The longest Provider `base_url`, in bytes.
pub const MAX_BASE_URL_BYTES: usize = 2048;
/// The longest Provider name, in characters.
pub const MAX_PROVIDER_NAME_CHARS: usize = 80;
/// The longest keyring secret name, in bytes.
pub const MAX_SECRET_NAME_BYTES: usize = 128;
/// The largest Provider API key Lever stores, in bytes.
pub const MAX_PROVIDER_SECRET_BYTES: usize = 16 * 1024;
/// The keyring secret name a Provider's API key is stored under when its
/// configuration names none.
pub const DEFAULT_PROVIDER_SECRET_NAME: &str = "API_KEY";
/// Maximum UTF-8 byte length accepted for an image-generation prompt.
pub const MAX_IMAGE_PROMPT_BYTES: usize = 16 * 1024;
/// Maximum number of local reference images accepted in a single request.
pub const MAX_REFERENCE_IMAGES: usize = 4;
/// Maximum byte size accepted for a single local reference image.
pub const MAX_REFERENCE_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum combined byte size across all reference images in one request.
pub const MAX_TOTAL_REFERENCE_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum decoded byte size accepted for a returned generated image.
pub const MAX_OUTPUT_IMAGE_BYTES: usize = 20 * 1024 * 1024;
/// Maximum width or height (in pixels) accepted for input or output images.
pub const MAX_IMAGE_DIMENSION: u32 = 8192;
/// Maximum total pixel count (`width * height`) accepted for input or output images.
pub const MAX_IMAGE_PIXELS: u64 = 33_554_432;
/// Private directory name under Lever's store directory for managed generated images.
pub const GENERATED_IMAGES_DIR_NAME: &str = "generated-images";

/// Direct Provider protocol supported by Lever for specialized capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    OpenaiImages,
    GoogleGemini,
}

impl ProviderKind {
    /// Every direct Provider protocol this build recognizes.
    pub const ALL: [Self; 2] = [Self::OpenaiImages, Self::GoogleGemini];

    /// Canonical wire/config identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenaiImages => "openai-images",
            Self::GoogleGemini => "google-gemini",
        }
    }

    /// Human-readable display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenaiImages => "OpenAI Images",
            Self::GoogleGemini => "Google Gemini",
        }
    }

    /// Default HTTPS API base URL when the Provider leaves `base_url` empty.
    pub const fn default_base_url(self) -> &'static str {
        match self {
            Self::OpenaiImages => "https://api.openai.com",
            Self::GoogleGemini => "https://generativelanguage.googleapis.com",
        }
    }

    /// Default image-generation Model ID when none is pinned.
    pub const fn default_model(self) -> &'static str {
        match self {
            Self::OpenaiImages => "gpt-image-1",
            Self::GoogleGemini => "gemini-2.5-flash-image",
        }
    }
}

/// Configured direct Provider stored in `lever.json` without any secret value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub id: String,
    pub kind: ProviderKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Keyring secret name for this Provider's API key, or `None` when the
    /// endpoint requires no authentication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Permits plain HTTP on a non-loopback `base_url`; loopback HTTP is
    /// always allowed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_insecure_http: bool,
}

impl ProviderConfig {
    /// Effective base URL after applying the protocol's default.
    pub fn effective_base_url(&self) -> &str {
        self.base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.kind.default_base_url())
    }

    /// Effective default Model ID after applying configured models and protocol defaults.
    pub fn effective_default_model(&self) -> &str {
        self.default_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| self.models.first().map(|s| s.trim()).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| self.kind.default_model())
    }

    /// Whether Lever reads a keyring secret before calling this Provider.
    pub fn needs_secret(&self) -> bool {
        self.api_key_secret.is_some()
    }

    /// Whether this Provider calls a hosted service that always takes an
    /// API key: Google Gemini, or OpenAI Images at its own endpoint.
    pub fn requires_secret(&self) -> bool {
        self.kind == ProviderKind::GoogleGemini
            || check_base_url(self.effective_base_url())
                .is_ok_and(|url| url.host.eq_ignore_ascii_case("api.openai.com"))
    }
}

/// Configured routing target for a named Capability slot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CapabilityTarget {
    /// Select the sole unambiguous eligible Harness or ready Provider.
    #[default]
    Auto,
    /// Disable the capability completely.
    Off,
    /// Route explicitly to a configured direct Provider and optional Model.
    Provider {
        provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Route explicitly to an eligible configured Harness instance.
    Harness { instance: String },
}

impl CapabilityTarget {
    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    /// The Provider this target pins, if any.
    pub fn provider(&self) -> Option<&str> {
        match self {
            Self::Provider { provider, .. } => Some(provider),
            _ => None,
        }
    }

    /// The Harness instance this target pins, if any.
    pub fn instance(&self) -> Option<&str> {
        match self {
            Self::Harness { instance } => Some(instance),
            _ => None,
        }
    }
}

/// Top-level capability slot selections stored in `lever.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilitySettings {
    #[serde(default, skip_serializing_if = "CapabilityTarget::is_auto")]
    pub image_generation: CapabilityTarget,
}

impl CapabilitySettings {
    pub fn is_default(&self) -> bool {
        self.image_generation.is_auto()
    }

    /// Every slot with the capability it selects for.
    pub fn slots(&self) -> [(&'static str, &CapabilityTarget); 1] {
        [("image_generation", &self.image_generation)]
    }

    /// Every slot, to change the targets that name a Provider or Harness
    /// instance that went away.
    pub fn slots_mut(&mut self) -> [&mut CapabilityTarget; 1] {
        [&mut self.image_generation]
    }
}

/// Non-secret status of a Provider's keyring credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKeyStatus {
    Set,
    NotSet,
    Locked,
    NotRequired,
}

impl ProviderKeyStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Set => "Set in keyring",
            Self::NotSet => "Not set",
            Self::Locked => "Locked",
            Self::NotRequired => "Not required",
        }
    }
}

/// Non-secret status summary for one configured Provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderStatusWire {
    pub id: String,
    pub kind: ProviderKind,
    pub name: String,
    pub base_url: String,
    pub default_model: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    pub enabled: bool,
    pub key_status: ProviderKeyStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_secret: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_insecure_http: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub insecure_http_warning: bool,
}

/// Non-secret summary of an eligible image-capable Harness instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityHarnessWire {
    pub instance: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_label: Option<String>,
    pub ready: bool,
}

/// Resolved target that Lever will invoke for a capability.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CapabilityResolvedTarget {
    Provider {
        provider: String,
        provider_name: String,
        model: String,
    },
    Harness {
        instance: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capability_label: Option<String>,
    },
}

/// Overall availability of a capability slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CapabilityAvailability {
    Ready,
    Unavailable,
    Ambiguous,
    Off,
}

/// Why a capability slot is not ready, for a client to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CapabilityReason {
    /// The person turned the slot off.
    Off,
    /// Automatic found no ready Harness or Provider.
    NoBackend,
    /// Automatic found more than one ready Harness or Provider.
    Ambiguous,
    /// The pinned Provider or Harness instance is not configured.
    MissingTarget,
    /// The pinned Provider or Harness instance is switched off.
    TargetOff,
    /// The pinned Harness instance cannot do this job.
    NotCapable,
    /// The pinned Harness instance is not installed, signed in or runnable.
    NotRunnable,
    /// The pinned Provider needs an API key the keyring does not hold.
    KeyNotSet,
    /// The keyring is locked.
    KeyringLocked,
}

/// Status of Lever's `image_generation` capability.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageGenerationStatusWire {
    pub state: CapabilityAvailability,
    pub configured: CapabilityTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<CapabilityResolvedTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<CapabilityReason>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<ProviderStatusWire>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<CapabilityHarnessWire>,
}

/// Reply payload for `capability-status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityStatus {
    pub image_generation: ImageGenerationStatusWire,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_error: Option<String>,
}

/// Request payload for `generate-image`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerateImageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<CapabilityBackend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The disclosed Provider snapshot. A change before dispatch refuses this call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_provider: Option<Box<ProviderStatusWire>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Structured metadata returned when `generate-image` succeeds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedImageResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub path: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub sha256: String,
    pub bytes: u64,
    pub provider: String,
    pub model: String,
}

/// Request payload for `cancel-capability`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelCapabilityRequest {
    pub request_id: String,
}

/// Which kind of backend serves a capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CapabilityBackend {
    Harness,
    Provider,
}

/// Whether one backend can serve a capability right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackendReadiness {
    Ready,
    Disabled,
    NotCapable,
    NotRunnable,
    KeyNotSet,
    KeyringLocked,
}

impl BackendReadiness {
    /// The reason a pinned backend in this state gives.
    pub const fn reason(self) -> Option<CapabilityReason> {
        match self {
            Self::Ready => None,
            Self::Disabled => Some(CapabilityReason::TargetOff),
            Self::NotCapable => Some(CapabilityReason::NotCapable),
            Self::NotRunnable => Some(CapabilityReason::NotRunnable),
            Self::KeyNotSet => Some(CapabilityReason::KeyNotSet),
            Self::KeyringLocked => Some(CapabilityReason::KeyringLocked),
        }
    }
}

/// One configured backend that route resolution may pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteCandidate<I> {
    pub backend: CapabilityBackend,
    pub id: I,
    pub readiness: BackendReadiness,
}

/// What the person chose for a slot, with each target named by `I`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteChoice<I> {
    Auto,
    Off,
    Pinned(CapabilityBackend, I),
}

impl<'a> RouteChoice<&'a str> {
    /// The choice `target` makes.
    pub fn of(target: &'a CapabilityTarget) -> Self {
        match target {
            CapabilityTarget::Auto => Self::Auto,
            CapabilityTarget::Off => Self::Off,
            CapabilityTarget::Provider { provider, .. } => Self::Pinned(CapabilityBackend::Provider, provider),
            CapabilityTarget::Harness { instance } => Self::Pinned(CapabilityBackend::Harness, instance),
        }
    }
}

/// Where a capability request goes, or exactly why it goes nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route<I> {
    Off,
    Resolved(CapabilityBackend, I),
    Ambiguous(usize),
    NoBackend,
    Missing(CapabilityBackend, I),
    NotReady(CapabilityBackend, I, BackendReadiness),
}

impl<I> Route<I> {
    pub const fn availability(&self) -> CapabilityAvailability {
        match self {
            Self::Off => CapabilityAvailability::Off,
            Self::Resolved(..) => CapabilityAvailability::Ready,
            Self::Ambiguous(_) => CapabilityAvailability::Ambiguous,
            Self::NoBackend | Self::Missing(..) | Self::NotReady(..) => CapabilityAvailability::Unavailable,
        }
    }

    pub const fn reason(&self) -> Option<CapabilityReason> {
        match self {
            Self::Off => Some(CapabilityReason::Off),
            Self::Resolved(..) => None,
            Self::Ambiguous(_) => Some(CapabilityReason::Ambiguous),
            Self::NoBackend => Some(CapabilityReason::NoBackend),
            Self::Missing(..) => Some(CapabilityReason::MissingTarget),
            Self::NotReady(_, _, readiness) => readiness.reason(),
        }
    }
}

/// Resolves a capability slot. A slot that is off refuses everything. A
/// caller's `request`, then the person's pin, names the one backend that may
/// serve; it is used only when ready and never replaced by another. With
/// neither, Automatic picks the sole ready candidate.
pub fn resolve_route<I: Copy + Eq>(
    choice: RouteChoice<I>,
    request: Option<(CapabilityBackend, I)>,
    candidates: &[RouteCandidate<I>],
) -> Route<I> {
    let pinned = match choice {
        RouteChoice::Off => return Route::Off,
        RouteChoice::Pinned(backend, id) => Some((backend, id)),
        RouteChoice::Auto => None,
    };
    if let Some((backend, id)) = request.or(pinned) {
        return match candidates.iter().find(|c| c.backend == backend && c.id == id) {
            None => Route::Missing(backend, id),
            Some(c) if c.readiness == BackendReadiness::Ready => Route::Resolved(backend, id),
            Some(c) => Route::NotReady(backend, id, c.readiness),
        };
    }
    let mut ready = candidates.iter().filter(|c| c.readiness == BackendReadiness::Ready);
    match (ready.next(), ready.count()) {
        (None, _) => Route::NoBackend,
        (Some(only), 0) => Route::Resolved(only.backend, only.id),
        (Some(_), more) => Route::Ambiguous(more + 1),
    }
}

/// The scheme of a Provider `base_url`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlScheme {
    Http,
    Https,
}

/// A Provider `base_url` that passed [`check_base_url`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BaseUrl<'a> {
    pub scheme: UrlScheme,
    pub host: &'a str,
    pub port: Option<u16>,
    pub path: &'a str,
}

impl BaseUrl<'_> {
    /// Whether the host is `localhost`, `127.0.0.1` or `[::1]`.
    pub fn is_loopback(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost") || self.host == "127.0.0.1" || self.host == "[::1]"
    }

    /// Whether the URL sends requests in plain text off the machine.
    pub fn is_insecure(&self) -> bool {
        self.scheme == UrlScheme::Http && !self.is_loopback()
    }
}

/// Checks a Provider `base_url`: `http` or `https`, a host, an optional
/// port and path, and no credentials, query, fragment, whitespace or control
/// characters.
pub fn check_base_url(raw: &str) -> Result<BaseUrl<'_>, String> {
    if raw.is_empty() || raw.len() > MAX_BASE_URL_BYTES {
        return Err(format!("Use a base URL of 1-{MAX_BASE_URL_BYTES} bytes."));
    }
    if !raw.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Use a base URL without spaces, control or non-ASCII characters.".into());
    }
    let (scheme, rest) = if raw.len() >= 8 && raw[..8].eq_ignore_ascii_case("https://") {
        (UrlScheme::Https, &raw[8..])
    } else if raw.len() >= 7 && raw[..7].eq_ignore_ascii_case("http://") {
        (UrlScheme::Http, &raw[7..])
    } else {
        return Err("Use a base URL that starts with https:// or http://.".into());
    };
    if rest.contains(['?', '#', '\\']) {
        return Err("Use a base URL without a query, fragment or backslash.".into());
    }
    if rest.contains('@') {
        return Err("Keep credentials out of the base URL; store the API key in the keyring.".into());
    }
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some(end) = bracketed.find(']') else {
            return Err("Close the IPv6 address in the base URL with ].".into());
        };
        if bracketed[..end].parse::<std::net::Ipv6Addr>().is_err() {
            return Err("Use a valid IPv6 address in the base URL.".into());
        }
        (&authority[..end + 2], &bracketed[end + 1..])
    } else {
        let split = authority.find(':').unwrap_or(authority.len());
        let host = &authority[..split];
        if !is_valid_host(host) {
            return Err("Use a valid host name or IPv4 address in the base URL.".into());
        }
        (host, &authority[split..])
    };
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => None,
        None => return Err("Use a host name or address in the base URL.".into()),
        Some(digits) => match digits.parse::<u16>() {
            Ok(n) if n > 0 && !digits.is_empty() && digits.len() <= 5 && digits.bytes().all(|b| b.is_ascii_digit()) => {
                Some(n)
            }
            _ => return Err("Use a port from 1 to 65535 in the base URL.".into()),
        },
    };
    Ok(BaseUrl {
        scheme,
        host,
        port,
        path,
    })
}

fn is_valid_host(host: &str) -> bool {
    let Some(last) = host.rsplit('.').next() else {
        return false;
    };
    if !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) {
        return host.parse::<std::net::Ipv4Addr>().is_ok();
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// Whether `id` can name a Model: 1-200 characters, no surrounding
/// whitespace, and no control characters.
pub fn is_valid_model_id(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && id.chars().count() <= MAX_MODEL_ID_CHARS && !id.chars().any(char::is_control)
}

/// Whether `name` can name a Provider's keyring secret: 1-128 ASCII letters,
/// digits, `_`, `-` or `.`.
pub fn is_valid_secret_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SECRET_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Whether a thread exposes `generate_image` on its `crowbar` MCP bridge or
/// defers to its own native image generator (`C09`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageToolPolicy {
    /// Expose `generate_image` on the thread's MCP bridge. When
    /// `steer_to_lever_backend` is true, the thread's own harness has a native
    /// image generator, so the tool description steers it to honor the person's
    /// Lever Settings choice instead.
    Expose {
        steer_to_lever_backend: bool,
        target_label: String,
    },
    /// Omit `generate_image` from the thread's MCP tool list and defer
    /// un-overridden calls to the thread's own native image generator.
    DeferToNative {
        instance_id: String,
        native_tool: &'static str,
    },
    /// Omit `generate_image` because image generation is turned off or no
    /// backend is currently available.
    Unavailable { reason: String },
}

/// Allocation-free routing decision for whether a thread exposes
/// `generate_image` on its `crowbar` MCP bridge or defers to its own native
/// generator (`C09`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InThreadExposure {
    /// Expose `generate_image` on MCP; `steer_to_lever` is true when the
    /// thread's own harness also has a native generator that should yield to
    /// Lever Settings' selected backend.
    Expose { steer_to_lever: bool },
    /// Omit `generate_image` from MCP and defer un-overridden calls to the
    /// thread's own native generator so it never double-spawns itself.
    DeferToNative,
    /// Omit `generate_image` because the capability is off or unavailable.
    Unavailable,
}

/// Pure, allocation-free `C09` in-thread deferral decision shared by
/// [`evaluate_in_thread_policy`] and Kani verification.
pub fn decide_in_thread_exposure<I: Copy + Eq>(
    calling_id: I,
    calling_has_native: bool,
    availability: CapabilityAvailability,
    resolved: Option<(CapabilityBackend, I)>,
) -> InThreadExposure {
    match availability {
        CapabilityAvailability::Off | CapabilityAvailability::Unavailable => InThreadExposure::Unavailable,
        CapabilityAvailability::Ambiguous => InThreadExposure::Expose { steer_to_lever: false },
        CapabilityAvailability::Ready => match resolved {
            Some((CapabilityBackend::Harness, id)) if calling_has_native && id == calling_id => {
                InThreadExposure::DeferToNative
            }
            Some((CapabilityBackend::Harness | CapabilityBackend::Provider, _)) => InThreadExposure::Expose {
                steer_to_lever: calling_has_native,
            },
            None => InThreadExposure::Unavailable,
        },
    }
}

/// Allocation-free check for whether an explicit backend/target override
/// bypasses in-thread native deferral.
pub fn should_defer_in_thread_call<I: Copy + Eq>(
    exposure: InThreadExposure,
    calling_id: I,
    override_backend: Option<CapabilityBackend>,
    override_id: Option<I>,
) -> bool {
    if !matches!(exposure, InThreadExposure::DeferToNative) {
        return false;
    }
    match (override_backend, override_id) {
        (Some(CapabilityBackend::Provider), Some(_)) => false,
        (_, Some(id)) => id == calling_id,
        (_, None) => true,
    }
}

/// Evaluates the `C09` in-thread deferral matrix for a thread running on
/// `calling_instance_id` (whose harness kind declares `calling_native_tool`, if
/// any) against Lever's resolved `image_generation` status.
pub fn evaluate_in_thread_policy(
    calling_instance_id: &str,
    calling_native_tool: Option<&'static str>,
    status: &ImageGenerationStatusWire,
) -> ImageToolPolicy {
    let resolved_key = status.resolved.as_ref().map(|target| match target {
        CapabilityResolvedTarget::Harness { instance, .. } => (CapabilityBackend::Harness, instance.as_str()),
        CapabilityResolvedTarget::Provider { provider, .. } => (CapabilityBackend::Provider, provider.as_str()),
    });
    match decide_in_thread_exposure(
        calling_instance_id,
        calling_native_tool.is_some(),
        status.state,
        resolved_key,
    ) {
        InThreadExposure::Unavailable => ImageToolPolicy::Unavailable {
            reason: status
                .reason
                .clone()
                .unwrap_or_else(|| "Image generation is not available. Configure it in Lever Settings.".to_string()),
        },
        InThreadExposure::DeferToNative => ImageToolPolicy::DeferToNative {
            instance_id: calling_instance_id.to_string(),
            native_tool: calling_native_tool.unwrap_or("image-generator"),
        },
        InThreadExposure::Expose { steer_to_lever } => {
            let target_label = match &status.resolved {
                Some(CapabilityResolvedTarget::Harness {
                    name,
                    model: Some(model),
                    capability_label: Some(label),
                    ..
                }) => format!("{name} ({label} · {model})"),
                Some(CapabilityResolvedTarget::Harness {
                    name,
                    model: Some(model),
                    capability_label: None,
                    ..
                }) => format!("{name} ({model})"),
                Some(CapabilityResolvedTarget::Harness {
                    name,
                    model: None,
                    capability_label: Some(label),
                    ..
                }) => format!("{name} ({label})"),
                Some(CapabilityResolvedTarget::Harness {
                    name,
                    model: None,
                    capability_label: None,
                    ..
                }) => name.clone(),
                Some(CapabilityResolvedTarget::Provider {
                    provider_name, model, ..
                }) => format!("{provider_name} ({model})"),
                None => "Lever Settings image generation (multiple backends configured)".to_string(),
            };
            ImageToolPolicy::Expose {
                steer_to_lever_backend: steer_to_lever,
                target_label,
            }
        }
    }
}

/// Checks whether a thread's `generate_image` MCP call must be deferred back to
/// its own native generator instead of spawning a second copy of the same
/// harness instance. Explicit overrides naming a *different* backend or
/// instance bypass deferral so the caller can explicitly route elsewhere.
pub fn deferral_refusal_for_call(
    policy: &ImageToolPolicy,
    backend_override: Option<CapabilityBackend>,
    provider_override: Option<&str>,
) -> Option<String> {
    let ImageToolPolicy::DeferToNative {
        instance_id,
        native_tool,
    } = policy
    else {
        return None;
    };
    let normalized_override = provider_override.map(str::trim).filter(|s| !s.is_empty());
    if !should_defer_in_thread_call(
        InThreadExposure::DeferToNative,
        instance_id.as_str(),
        backend_override,
        normalized_override,
    ) {
        return None;
    }
    Some(format!(
        "This thread is already running on '{instance_id}', which is Lever's active image-generation backend. Use your native '{native_tool}' tool directly instead of calling crowbar generate_image."
    ))
}

#[cfg(test)]
mod deferral_tests {
    use super::*;

    fn status(state: CapabilityAvailability, resolved: Option<CapabilityResolvedTarget>) -> ImageGenerationStatusWire {
        ImageGenerationStatusWire {
            state,
            configured: CapabilityTarget::Auto,
            resolved,
            reason: None,
            reason_code: None,
            providers: Vec::new(),
            harnesses: Vec::new(),
        }
    }

    #[test]
    fn same_native_harness_defers_unless_explicitly_overridden_elsewhere() {
        let st = status(
            CapabilityAvailability::Ready,
            Some(CapabilityResolvedTarget::Harness {
                instance: "antigravity".into(),
                name: "Antigravity".into(),
                model: Some("gemini-4-neon".into()),
                capability_label: Some("image-generator".into()),
            }),
        );
        let policy = evaluate_in_thread_policy("antigravity", Some("image-generator"), &st);
        assert_eq!(
            policy,
            ImageToolPolicy::DeferToNative {
                instance_id: "antigravity".into(),
                native_tool: "image-generator",
            }
        );
        assert!(deferral_refusal_for_call(&policy, None, None).is_some());
        assert!(deferral_refusal_for_call(&policy, None, Some("antigravity")).is_some());
        assert!(deferral_refusal_for_call(&policy, Some(CapabilityBackend::Harness), Some("antigravity")).is_some());
        assert!(deferral_refusal_for_call(&policy, None, Some("  antigravity ")).is_some());
        assert!(deferral_refusal_for_call(&policy, Some(CapabilityBackend::Provider), Some("antigravity")).is_none());
        assert!(deferral_refusal_for_call(&policy, None, Some("openai")).is_none());
        assert!(deferral_refusal_for_call(&policy, None, Some("antigravity-work")).is_none());
    }

    #[test]
    fn native_harness_steers_when_different_provider_or_harness_is_active() {
        let provider_status = status(
            CapabilityAvailability::Ready,
            Some(CapabilityResolvedTarget::Provider {
                provider: "openai".into(),
                provider_name: "OpenAI".into(),
                model: "gpt-image-1".into(),
            }),
        );
        assert_eq!(
            evaluate_in_thread_policy("antigravity", Some("image-generator"), &provider_status),
            ImageToolPolicy::Expose {
                steer_to_lever_backend: true,
                target_label: "OpenAI (gpt-image-1)".into(),
            }
        );

        let other_harness_status = status(
            CapabilityAvailability::Ready,
            Some(CapabilityResolvedTarget::Harness {
                instance: "antigravity-work".into(),
                name: "Antigravity Work".into(),
                model: Some("gemini-4-neon".into()),
                capability_label: Some("image-generator".into()),
            }),
        );
        assert_eq!(
            evaluate_in_thread_policy("antigravity", Some("image-generator"), &other_harness_status),
            ImageToolPolicy::Expose {
                steer_to_lever_backend: true,
                target_label: "Antigravity Work (image-generator · gemini-4-neon)".into(),
            }
        );
    }

    #[test]
    fn non_native_harness_exposes_without_steering_when_ready_and_hides_when_off() {
        let ready = status(
            CapabilityAvailability::Ready,
            Some(CapabilityResolvedTarget::Harness {
                instance: "antigravity".into(),
                name: "Antigravity".into(),
                model: Some("gemini-4-neon".into()),
                capability_label: Some("image-generator".into()),
            }),
        );
        assert_eq!(
            evaluate_in_thread_policy("claude", None, &ready),
            ImageToolPolicy::Expose {
                steer_to_lever_backend: false,
                target_label: "Antigravity (image-generator · gemini-4-neon)".into(),
            }
        );

        let off = status(CapabilityAvailability::Off, None);
        assert!(matches!(
            evaluate_in_thread_policy("claude", None, &off),
            ImageToolPolicy::Unavailable { .. }
        ));
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    impl kani::Arbitrary for CapabilityBackend {
        fn any() -> Self {
            if kani::any() { Self::Harness } else { Self::Provider }
        }
    }

    impl kani::Arbitrary for BackendReadiness {
        fn any() -> Self {
            match kani::any::<u8>() % 6 {
                0 => Self::Ready,
                1 => Self::Disabled,
                2 => Self::NotCapable,
                3 => Self::NotRunnable,
                4 => Self::KeyNotSet,
                _ => Self::KeyringLocked,
            }
        }
    }

    fn any_candidate() -> RouteCandidate<u8> {
        RouteCandidate {
            backend: kani::any(),
            id: kani::any::<u8>() % 4,
            readiness: kani::any(),
        }
    }

    fn any_choice() -> RouteChoice<u8> {
        match kani::any::<u8>() % 3 {
            0 => RouteChoice::Auto,
            1 => RouteChoice::Off,
            _ => RouteChoice::Pinned(kani::any(), kani::any::<u8>() % 4),
        }
    }

    fn any_request() -> Option<(CapabilityBackend, u8)> {
        if kani::any() {
            Some((kani::any(), kani::any::<u8>() % 4))
        } else {
            None
        }
    }

    /// Off refuses all requests. A request or pin selects its first matching
    /// candidate only when ready. Automatic requires one ready candidate and
    /// counts all ambiguous choices. Covers both backend kinds, all readiness
    /// states, IDs 0 through 3, zero to three candidates and all caller choices.
    /// Unwind bound 5. No assumptions or stubs.
    #[kani::proof]
    #[kani::unwind(5)]
    fn resolve_route_never_substitutes_a_backend() {
        let candidates = [any_candidate(), any_candidate(), any_candidate()];
        let len = kani::any::<usize>() % 4;
        let candidates = &candidates[..len];
        let choice = any_choice();
        let request = any_request();
        let route = resolve_route(choice, request, candidates);
        let ready = candidates
            .iter()
            .filter(|c| c.readiness == BackendReadiness::Ready)
            .count();
        let named = match choice {
            RouteChoice::Off => {
                assert!(route == Route::Off);
                return;
            }
            RouteChoice::Pinned(backend, id) => Some(request.unwrap_or((backend, id))),
            RouteChoice::Auto => request,
        };
        match named {
            Some((backend, id)) => {
                let mut expected = Route::Missing(backend, id);
                for candidate in candidates {
                    if candidate.backend == backend && candidate.id == id {
                        expected = match candidate.readiness {
                            BackendReadiness::Ready => Route::Resolved(backend, id),
                            other => Route::NotReady(backend, id, other),
                        };
                        break;
                    }
                }
                assert!(route == expected);
            }
            None => match route {
                Route::Resolved(b, i) => {
                    assert!(ready == 1);
                    assert!(
                        candidates
                            .iter()
                            .any(|c| c.backend == b && c.id == i && c.readiness == BackendReadiness::Ready)
                    );
                }
                Route::Ambiguous(n) => {
                    assert!(n == ready && n >= 2);
                }
                Route::NoBackend => {
                    assert!(ready == 0);
                }
                _ => panic!("Automatic resolves, is ambiguous, or finds no backend"),
            },
        }
    }

    /// Contract: across all availability states, calling harnesses, and resolved
    /// targets, a native-image thread whose own instance is the resolved image
    /// backend always defers to native (never exposes MCP `generate_image` and
    /// refuses un-overridden or self-targeted calls while allowing overrides to
    /// another backend), whereas any other harness or direct Provider exposes
    /// `generate_image` with steering whenever the caller has a native tool.
    #[kani::proof]
    fn deferral_matrix_prevents_self_spawn_and_routes_cross_backend() {
        let calling_id: u8 = kani::any::<u8>() % 4;
        let caller_has_native: bool = kani::any();
        let availability = match kani::any::<u8>() % 4 {
            0 => CapabilityAvailability::Ready,
            1 => CapabilityAvailability::Unavailable,
            2 => CapabilityAvailability::Ambiguous,
            _ => CapabilityAvailability::Off,
        };
        let resolved: Option<(CapabilityBackend, u8)> = if kani::any() {
            Some((kani::any(), kani::any::<u8>() % 4))
        } else {
            None
        };
        let override_backend: Option<CapabilityBackend> = if kani::any() { Some(kani::any()) } else { None };
        let override_id: Option<u8> = if kani::any() { Some(kani::any::<u8>() % 4) } else { None };

        let exposure = decide_in_thread_exposure(calling_id, caller_has_native, availability, resolved);
        match availability {
            CapabilityAvailability::Off | CapabilityAvailability::Unavailable => {
                assert!(exposure == InThreadExposure::Unavailable);
            }
            CapabilityAvailability::Ambiguous => {
                assert!(exposure == InThreadExposure::Expose { steer_to_lever: false });
            }
            CapabilityAvailability::Ready => match resolved {
                None => {
                    assert!(exposure == InThreadExposure::Unavailable);
                }
                Some((CapabilityBackend::Harness, id)) if caller_has_native && id == calling_id => {
                    assert!(exposure == InThreadExposure::DeferToNative);
                    let deferred = should_defer_in_thread_call(exposure, calling_id, override_backend, override_id);
                    let targets_different_backend = match (override_backend, override_id) {
                        (Some(CapabilityBackend::Provider), Some(_)) => true,
                        (_, Some(ov)) => ov != calling_id,
                        (_, None) => false,
                    };
                    assert!(deferred == !targets_different_backend);
                }
                Some(_) => {
                    assert!(
                        exposure
                            == InThreadExposure::Expose {
                                steer_to_lever: caller_has_native
                            }
                    );
                    assert!(!should_defer_in_thread_call(
                        exposure,
                        calling_id,
                        override_backend,
                        override_id
                    ));
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BACKENDS: [CapabilityBackend; 2] = [CapabilityBackend::Harness, CapabilityBackend::Provider];
    const READINESS: [BackendReadiness; 6] = [
        BackendReadiness::Ready,
        BackendReadiness::Disabled,
        BackendReadiness::NotCapable,
        BackendReadiness::NotRunnable,
        BackendReadiness::KeyNotSet,
        BackendReadiness::KeyringLocked,
    ];
    const IDS: [u8; 3] = [0, 1, 2];

    fn every_candidate() -> Vec<RouteCandidate<u8>> {
        let mut out = Vec::new();
        for backend in BACKENDS {
            for id in &IDS[..2] {
                for readiness in READINESS {
                    out.push(RouteCandidate {
                        backend,
                        id: *id,
                        readiness,
                    });
                }
            }
        }
        out
    }

    fn every_choice() -> Vec<RouteChoice<u8>> {
        let mut out = vec![RouteChoice::Auto, RouteChoice::Off];
        for backend in BACKENDS {
            for id in IDS {
                out.push(RouteChoice::Pinned(backend, id));
            }
        }
        out
    }

    fn every_request() -> Vec<Option<(CapabilityBackend, u8)>> {
        let mut out = vec![None];
        for backend in BACKENDS {
            for id in IDS {
                out.push(Some((backend, id)));
            }
        }
        out
    }

    fn check_route(
        choice: RouteChoice<u8>,
        request: Option<(CapabilityBackend, u8)>,
        candidates: &[RouteCandidate<u8>],
    ) {
        let route = resolve_route(choice, request, candidates);
        let ready: Vec<_> = candidates
            .iter()
            .filter(|c| c.readiness == BackendReadiness::Ready)
            .collect();
        let named = match choice {
            RouteChoice::Off => {
                assert_eq!(route, Route::Off);
                assert_eq!(route.availability(), CapabilityAvailability::Off);
                return;
            }
            RouteChoice::Pinned(backend, id) => Some(request.unwrap_or((backend, id))),
            RouteChoice::Auto => request,
        };
        if let Some((backend, id)) = named {
            let first = candidates.iter().find(|c| c.backend == backend && c.id == id);
            let expected = match first {
                None => Route::Missing(backend, id),
                Some(c) if c.readiness == BackendReadiness::Ready => Route::Resolved(backend, id),
                Some(c) => Route::NotReady(backend, id, c.readiness),
            };
            assert_eq!(route, expected, "{choice:?} {request:?} {candidates:?}");
            return;
        }
        let expected = match ready.as_slice() {
            [] => Route::NoBackend,
            [only] => Route::Resolved(only.backend, only.id),
            more => Route::Ambiguous(more.len()),
        };
        assert_eq!(route, expected, "{candidates:?}");
        assert_eq!(route.reason().is_none(), matches!(route, Route::Resolved(..)));
    }

    #[test]
    fn route_resolution_names_one_backend_or_says_exactly_why_not_across_every_small_configuration() {
        let candidates = every_candidate();
        let choices = every_choice();
        let requests = every_request();
        let mut sets: Vec<Vec<RouteCandidate<u8>>> = vec![Vec::new()];
        for a in &candidates {
            sets.push(vec![*a]);
            for b in &candidates {
                sets.push(vec![*a, *b]);
            }
        }
        for set in &sets {
            for choice in &choices {
                for request in &requests {
                    check_route(*choice, *request, set);
                }
            }
        }
        let ready = |backend, id| RouteCandidate {
            backend,
            id,
            readiness: BackendReadiness::Ready,
        };
        for a in &candidates {
            for b in &candidates {
                let set = [*a, *b, ready(CapabilityBackend::Provider, 2)];
                for choice in &choices {
                    check_route(*choice, None, &set);
                }
            }
        }
    }

    #[test]
    fn automatic_with_zero_one_and_several_ready_backends() {
        let harness = |id, readiness| RouteCandidate {
            backend: CapabilityBackend::Harness,
            id,
            readiness,
        };
        let provider = |id, readiness| RouteCandidate {
            backend: CapabilityBackend::Provider,
            id,
            readiness,
        };
        assert_eq!(resolve_route::<&str>(RouteChoice::Auto, None, &[]), Route::NoBackend);
        assert_eq!(
            resolve_route(
                RouteChoice::Auto,
                None,
                &[
                    harness("agy", BackendReadiness::Disabled),
                    provider("img", BackendReadiness::KeyNotSet)
                ]
            ),
            Route::NoBackend
        );
        assert_eq!(
            resolve_route(
                RouteChoice::Auto,
                None,
                &[
                    harness("agy", BackendReadiness::Disabled),
                    provider("img", BackendReadiness::Ready)
                ]
            ),
            Route::Resolved(CapabilityBackend::Provider, "img")
        );
        let both = [
            harness("agy", BackendReadiness::Ready),
            provider("img", BackendReadiness::Ready),
        ];
        assert_eq!(resolve_route(RouteChoice::Auto, None, &both), Route::Ambiguous(2));
        assert_eq!(
            resolve_route(RouteChoice::Pinned(CapabilityBackend::Harness, "agy"), None, &both),
            Route::Resolved(CapabilityBackend::Harness, "agy")
        );
        assert_eq!(
            resolve_route(
                RouteChoice::Pinned(CapabilityBackend::Harness, "agy"),
                Some((CapabilityBackend::Provider, "img")),
                &both
            ),
            Route::Resolved(CapabilityBackend::Provider, "img")
        );
        assert_eq!(
            resolve_route(RouteChoice::Off, Some((CapabilityBackend::Provider, "img")), &both),
            Route::Off
        );
        let locked = [
            harness("agy", BackendReadiness::Ready),
            provider("img", BackendReadiness::KeyringLocked),
        ];
        assert_eq!(
            resolve_route(RouteChoice::Pinned(CapabilityBackend::Provider, "img"), None, &locked),
            Route::NotReady(CapabilityBackend::Provider, "img", BackendReadiness::KeyringLocked)
        );
        assert_eq!(
            resolve_route(RouteChoice::Pinned(CapabilityBackend::Provider, "gone"), None, &locked),
            Route::Missing(CapabilityBackend::Provider, "gone")
        );
    }

    #[test]
    fn a_route_choice_reads_each_capability_target() {
        let provider = CapabilityTarget::Provider {
            provider: "img".into(),
            model: Some("m".into()),
        };
        let harness = CapabilityTarget::Harness { instance: "agy".into() };
        assert_eq!(RouteChoice::of(&CapabilityTarget::Auto), RouteChoice::Auto);
        assert_eq!(RouteChoice::of(&CapabilityTarget::Off), RouteChoice::Off);
        assert_eq!(
            RouteChoice::of(&provider),
            RouteChoice::Pinned(CapabilityBackend::Provider, "img")
        );
        assert_eq!(
            RouteChoice::of(&harness),
            RouteChoice::Pinned(CapabilityBackend::Harness, "agy")
        );
    }

    #[test]
    fn capability_settings_and_providers_round_trip_through_json() {
        for (target, expected) in [
            (CapabilityTarget::Auto, json!({})),
            (CapabilityTarget::Off, json!({"image_generation": {"mode": "off"}})),
            (
                CapabilityTarget::Harness { instance: "agy".into() },
                json!({"image_generation": {"mode": "harness", "instance": "agy"}}),
            ),
            (
                CapabilityTarget::Provider {
                    provider: "img".into(),
                    model: None,
                },
                json!({"image_generation": {"mode": "provider", "provider": "img"}}),
            ),
            (
                CapabilityTarget::Provider {
                    provider: "img".into(),
                    model: Some("gpt-image-1".into()),
                },
                json!({"image_generation": {"mode": "provider", "provider": "img", "model": "gpt-image-1"}}),
            ),
        ] {
            let settings = CapabilitySettings {
                image_generation: target,
            };
            let value = serde_json::to_value(&settings).unwrap();
            assert_eq!(value, expected);
            assert_eq!(serde_json::from_value::<CapabilitySettings>(value).unwrap(), settings);
        }
        assert!(serde_json::from_value::<CapabilitySettings>(json!({"image_generation": {"mode": "maybe"}})).is_err());

        let minimal: ProviderConfig =
            serde_json::from_value(json!({"id": "img", "kind": "google-gemini", "name": "Gemini"})).unwrap();
        assert!(minimal.enabled);
        assert!(!minimal.needs_secret());
        assert_eq!(
            minimal.effective_base_url(),
            "https://generativelanguage.googleapis.com"
        );
        assert_eq!(minimal.effective_default_model(), "gemini-2.5-flash-image");
        assert_eq!(
            serde_json::to_value(&minimal).unwrap(),
            json!({"id": "img", "kind": "google-gemini", "name": "Gemini", "enabled": true})
        );
        assert!(serde_json::from_value::<ProviderConfig>(json!({"id": "x", "kind": "dall-e", "name": "X"})).is_err());
    }

    #[test]
    fn hosted_endpoints_require_a_key_regardless_of_how_the_url_was_spelled() {
        for (base_url, hosted) in [
            (None, true),
            (Some("https://api.openai.com"), true),
            (Some("https://API.OPENAI.COM:443/v1/"), true),
            (Some("http://localhost:8080/v1"), false),
            (Some("https://api.openai.com.example.org"), false),
        ] {
            let mut provider: ProviderConfig = serde_json::from_value(json!({
                "id": "art", "kind": "openai-images", "name": "Art", "base_url": base_url
            }))
            .unwrap();
            assert_eq!(provider.requires_secret(), hosted, "{base_url:?}");
            provider.kind = ProviderKind::GoogleGemini;
            assert!(provider.requires_secret(), "{base_url:?}");
        }
    }

    #[test]
    fn base_urls_take_http_or_https_hosts_and_refuse_credentials_queries_and_control_characters() {
        for (raw, host, port, path, loopback, insecure) in [
            ("https://api.openai.com", "api.openai.com", None, "", false, false),
            (
                "https://api.example.org/v1/",
                "api.example.org",
                None,
                "/v1/",
                false,
                false,
            ),
            (
                "HTTPS://Api.Example.org:8443/v1",
                "Api.Example.org",
                Some(8443),
                "/v1",
                false,
                false,
            ),
            ("http://localhost:8080", "localhost", Some(8080), "", true, false),
            ("http://LOCALHOST/v1", "LOCALHOST", None, "/v1", true, false),
            (
                "http://127.0.0.1:11434/v1",
                "127.0.0.1",
                Some(11434),
                "/v1",
                true,
                false,
            ),
            ("http://[::1]:9000", "[::1]", Some(9000), "", true, false),
            ("http://192.0.2.20:8000", "192.0.2.20", Some(8000), "", false, true),
            ("http://[2001:db8::1]", "[2001:db8::1]", None, "", false, true),
            (
                "http://inference.example.org",
                "inference.example.org",
                None,
                "",
                false,
                true,
            ),
            (
                "http://[::ffff:192.0.2.1]:81",
                "[::ffff:192.0.2.1]",
                Some(81),
                "",
                false,
                true,
            ),
            (
                "https://192.0.2.7:65535/api",
                "192.0.2.7",
                Some(65535),
                "/api",
                false,
                false,
            ),
            ("https://a-b.c1.example", "a-b.c1.example", None, "", false, false),
        ] {
            let url = check_base_url(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
            assert_eq!((url.host, url.port, url.path), (host, port, path), "{raw}");
            assert_eq!(url.is_loopback(), loopback, "{raw}");
            assert_eq!(url.is_insecure(), insecure, "{raw}");
        }
        for raw in [
            "",
            "api.openai.com",
            "ftp://example.org",
            "https://",
            "https:///v1",
            "https://user:pass@example.org",
            "https://token@example.org/v1",
            "https://example.org/v1?key=abc",
            "https://example.org/#frag",
            "https://exa mple.org",
            "https://example.org/\u{7}",
            "https://example.org\n",
            "https://exämple.org",
            "https://example.org:0",
            "https://example.org:65536",
            "https://example.org:",
            "https://example.org:80x",
            "https://-example.org",
            "https://example..org",
            "https://[::1",
            "https://[]",
            "https://[::g]",
            "https://example.org\\v1",
            "http://[::1]x",
            "http://[1::2::3]",
            "http://[12345::1]",
            "http://[::1]:",
            "http://999.1.1.1",
            "http://1.2.3",
            "http://256.0.0.1:8080",
            "http://01.2.3.4",
            "http://example.org.",
            "http://ex_ample.org",
            "http://example-.org",
            "http://a.-b.org",
            "http://example.org:8080:1",
            "https://user@example.org",
            "https://example.org/a@b",
        ] {
            assert!(check_base_url(raw).is_err(), "{raw:?} was accepted");
        }
        assert!(check_base_url(&format!("https://example.org/{}", "a".repeat(MAX_BASE_URL_BYTES))).is_err());
    }

    #[test]
    fn every_short_url_the_checker_accepts_is_free_of_credentials_queries_and_control_characters() {
        const ALPHABET: &[u8] = b"a1.:/@?#[] -\t";
        let mut tail = Vec::new();
        let mut checked = 0;
        fn walk(tail: &mut Vec<u8>, depth: usize, checked: &mut usize) {
            for scheme in ["http://", "https://"] {
                let raw = format!("{scheme}{}", String::from_utf8_lossy(tail));
                *checked += 1;
                if let Ok(url) = check_base_url(&raw) {
                    let rest = &raw[scheme.len()..];
                    assert!(!url.host.is_empty(), "{raw}");
                    assert!(!rest.contains(['@', '?', '#', ' ', '\t']), "{raw}");
                    assert!(rest.starts_with(url.host), "{raw}");
                    assert!(url.path.is_empty() || url.path.starts_with('/'), "{raw}");
                    assert!(url.port.is_none_or(|p| p > 0), "{raw}");
                    if let Some(inner) = url.host.strip_prefix('[') {
                        assert!(
                            inner.trim_end_matches(']').parse::<std::net::Ipv6Addr>().is_ok(),
                            "{raw}"
                        );
                    } else if url
                        .host
                        .rsplit('.')
                        .next()
                        .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()))
                    {
                        assert!(url.host.parse::<std::net::Ipv4Addr>().is_ok(), "{raw}");
                    }
                }
            }
            if depth == 0 {
                return;
            }
            for &b in ALPHABET {
                tail.push(b);
                walk(tail, depth - 1, checked);
                tail.pop();
            }
        }
        walk(&mut tail, 5, &mut checked);
        assert!(checked > 700_000);
    }

    #[test]
    fn model_ids_and_secret_names_refuse_empty_padded_and_control_characters() {
        for ok in ["gpt-image-1", "models/gemini-2.5-flash-image", "a b", "ü"] {
            assert!(is_valid_model_id(ok), "{ok}");
        }
        for bad in [
            "",
            " gpt",
            "gpt ",
            "a\u{0}b",
            "a\nb",
            &"m".repeat(MAX_MODEL_ID_CHARS + 1),
        ] {
            assert!(!is_valid_model_id(bad), "{bad:?}");
        }
        for ok in ["API_KEY", "openai.key-2"] {
            assert!(is_valid_secret_name(ok), "{ok}");
        }
        for bad in [
            "",
            "API KEY",
            "KEY=1",
            "kéy",
            "a\u{7}",
            &"K".repeat(MAX_SECRET_NAME_BYTES + 1),
        ] {
            assert!(!is_valid_secret_name(bad), "{bad:?}");
        }
    }
}
