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
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    if authority.contains('@') {
        return Err("Keep credentials out of the base URL; store the API key in the keyring.".into());
    }
    let (host, port) = if authority.starts_with('[') {
        let Some(end) = authority.find(']') else {
            return Err("Close the IPv6 address in the base URL with ].".into());
        };
        let inner = &authority[1..end];
        if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.')) {
            return Err("Use a valid IPv6 address in the base URL.".into());
        }
        (&authority[..=end], &authority[end + 1..])
    } else {
        let split = authority.find(':').unwrap_or(authority.len());
        let host = &authority[..split];
        if host.is_empty()
            || host.starts_with(['.', '-'])
            || host.ends_with('-')
            || host.contains("..")
            || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        {
            return Err("Use a host name or address in the base URL.".into());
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

/// Whether `id` can name a Model: 1-200 characters, no surrounding
/// whitespace, and no control characters.
pub fn is_valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.trim() == id
        && id.chars().count() <= MAX_MODEL_ID_CHARS
        && !id.chars().any(char::is_control)
}

/// Whether `name` can name a Provider's keyring secret: 1-128 ASCII letters,
/// digits, `_`, `-` or `.`.
pub fn is_valid_secret_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SECRET_NAME_BYTES
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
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

    /// Contract: for any choice, caller request and up to three candidates,
    /// `resolve_route` never resolves an Off slot; when a caller request or
    /// pin names a backend it resolves to exactly that backend or to no
    /// backend; and Automatic resolves only to the single ready candidate,
    /// reporting ambiguity with the exact count when there are several.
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
            Some((backend, id)) => match route {
                Route::Resolved(b, i) | Route::Missing(b, i) | Route::NotReady(b, i, _) => {
                    assert!(b == backend && i == id);
                }
                _ => panic!("a named backend resolves to itself or to nothing"),
            },
            None => match route {
                Route::Resolved(b, i) => {
                    assert!(ready == 1);
                    assert!(
                        candidates
                            .iter()
                            .any(|c| c.backend == b && c.id == i && c.readiness == BackendReadiness::Ready)
                    );
                }
                Route::Ambiguous(n) => assert!(n == ready && n >= 2),
                Route::NoBackend => assert!(ready == 0),
                _ => panic!("Automatic resolves, is ambiguous, or finds no backend"),
            },
        }
    }
}
