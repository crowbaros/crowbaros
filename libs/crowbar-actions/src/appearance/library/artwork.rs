// SPDX-License-Identifier: MIT

mod generation;
pub use generation::{ArtworkGeneration, generate_picture};

use super::{Picture, ThemeReceipt, WorkingTheme, save::save_numbered};
use crate::{
    ActionError,
    appearance::{AppearancePaths, hex},
    root_helper::thread_id_from_env,
};
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FrameError, FramedStream, VERSION_1};
use crowbar_protocol::lever::{
    CapabilityAvailability, CapabilityBackend, CapabilityResolvedTarget, CapabilityStatus, ClientRequest,
    ProviderKeyStatus, ProviderStatusWire, Reply, ThreadImageStatus, UpdateProject, check_base_url,
    is_valid_instance_id, is_valid_model_id, read_reply,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CHECK_TIMEOUT: Duration = Duration::from_secs(2);
const PUBLISH_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeArtworkArgs {
    #[serde(default, deserialize_with = "object", skip_serializing_if = "Option::is_none")]
    generate: Option<ArtworkGeneration>,
    #[serde(default, deserialize_with = "object", skip_serializing_if = "Option::is_none")]
    returned: Option<Returned>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Returned {
    offer: String,
    image: PathBuf,
}

fn object<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(decoder: D) -> Result<Option<T>, D::Error> {
    let fields = serde_json::Map::<String, serde_json::Value>::deserialize(decoder)?;
    T::deserialize(serde_json::Value::Object(fields))
        .map(Some)
        .map_err(serde::de::Error::custom)
}

impl ThemeArtworkArgs {
    pub fn run(self, paths: &AppearancePaths, cancelled: &dyn Fn() -> bool) -> Result<ArtworkResult, ActionError> {
        match (self.generate, self.returned) {
            (None, None) => Ok(check_offer(paths, thread_id_from_env().as_deref())),
            (Some(_), None) if thread_id_from_env().is_some() => Err(ActionError::permission_denied(
                "Use generate_image in the Agent thread and return the picture.",
            )),
            (Some(request), None) => {
                let picture = generate_picture(paths, &request, cancelled)?;
                created(paths, picture, &|| if cancelled() { Err(stopped()) } else { Ok(()) })
            }
            (None, Some(result)) => result.create(paths, cancelled),
            (Some(_), Some(_)) => Err(ActionError::invalid_input(
                "Generate a picture or return one, each with its offer.",
            )),
        }
    }
}

/// Save a picture as a new theme with colors taken from it. The desktop stays as it is.
fn created(
    paths: &AppearancePaths,
    picture: Picture,
    stopped: &dyn Fn() -> Result<(), ActionError>,
) -> Result<ArtworkResult, ActionError> {
    let mut theme = WorkingTheme::from_picture(picture)?;
    theme.name = "Agent artwork".into();
    let saved = save_numbered(paths, &theme, stopped)?;
    Ok(ArtworkResult::Created(Box::new(ThemeReceipt::of(&saved, None)?)))
}

fn changed() -> ActionError {
    ActionError::conflict(
        "The image generator is not the one you were shown. Check who receives the prompt, then try again.",
    )
}

fn stopped() -> ActionError {
    ActionError::conflict("Image generation cancelled. Nothing was saved.")
}

impl Returned {
    fn create(self, paths: &AppearancePaths, cancelled: &dyn Fn() -> bool) -> Result<ArtworkResult, ActionError> {
        if !self.image.is_absolute() || !hex(&self.offer, 64) {
            return Err(ActionError::invalid_input(
                "Use the current offer and the absolute path of the returned picture.",
            ));
        }
        let Some(thread) = thread_id_from_env() else {
            return Err(ActionError::permission_denied(
                "Return the picture in the Agent thread that requested it.",
            ));
        };
        let check = |timeout| {
            if cancelled() {
                return Err(stopped());
            }
            let status = thread_offer(paths, &thread, Instant::now() + timeout).map_err(|_| changed())?;
            status.confirm(&self.offer)?;
            if cancelled() { Err(stopped()) } else { Ok(()) }
        };
        check(CHECK_TIMEOUT)?;
        let picture = Picture::returned(&self.image)?;
        check(CHECK_TIMEOUT)?;
        created(paths, picture, &|| check(PUBLISH_TIMEOUT))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtworkOffer {
    pub offer: String,
    pub target: CapabilityResolvedTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

impl ArtworkOffer {
    pub fn disclosure(&self) -> String {
        match &self.target {
            CapabilityResolvedTarget::Provider {
                provider,
                provider_name,
                model,
            } => {
                let endpoint = self.endpoint.as_deref().unwrap_or_default();
                format!("Provider {provider_name} ({provider}) · Model {model} · {endpoint}")
            }
            CapabilityResolvedTarget::Harness {
                instance,
                name,
                model: Some(model),
                ..
            } => {
                format!("Harness {name} ({instance}) · Model {model}")
            }
            CapabilityResolvedTarget::Harness { model: None, .. } => "Image generation is unavailable.".into(),
        }
    }

    fn route(&self) -> Option<(CapabilityBackend, &str, &str)> {
        match &self.target {
            CapabilityResolvedTarget::Provider { provider, model, .. } => {
                Some((CapabilityBackend::Provider, provider, model))
            }
            CapabilityResolvedTarget::Harness { instance, model, .. } => {
                Some((CapabilityBackend::Harness, instance, model.as_deref()?))
            }
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ArtworkResult {
    Unavailable,
    Ambiguous,
    Off,
    Offered(ArtworkOffer),
    /// The picture is in the library as a new theme, which the desktop does not show yet.
    Created(Box<ThemeReceipt>),
}

impl ArtworkResult {
    pub fn message(&self) -> String {
        let reason = match self {
            Self::Unavailable => "Image generation is unavailable. Set it up in Lever Settings.",
            Self::Ambiguous => "Several Models can make pictures. Choose one in Lever Settings.",
            Self::Off => "Image generation is off. Turn it on in Lever Settings.",
            Self::Offered(offer) => {
                return format!(
                    "{} will receive your prompt and any reference image.\nOffer {}",
                    offer.disclosure(),
                    offer.offer
                );
            }
            Self::Created(theme) => {
                return format!(
                    "Saved “{}” as {}. Desktop unchanged.\nTry it with crowbar theme preview {}, or remove it with crowbar theme delete {} --expected-version {}.",
                    theme.name.escape_debug(),
                    theme.id,
                    theme.id,
                    theme.id,
                    theme.version
                );
            }
        };
        reason.into()
    }

    fn confirm(self, expected: &str) -> Result<ArtworkOffer, ActionError> {
        match self {
            Self::Offered(offer) if offer.offer == expected => Ok(offer),
            _ => Err(changed()),
        }
    }

    fn status(status: &CapabilityStatus) -> Result<Self, FrameError> {
        let image = &status.image_generation;
        if status.settings_error.is_some() {
            return Ok(Self::Unavailable);
        }
        match image.state {
            CapabilityAvailability::Off => return Ok(Self::Off),
            CapabilityAvailability::Ambiguous => return Ok(Self::Ambiguous),
            CapabilityAvailability::Unavailable => return Ok(Self::Unavailable),
            CapabilityAvailability::Ready => (),
        }
        let Some(target) = &image.resolved else {
            return Ok(Self::Unavailable);
        };
        let (id, name, destination) = match target {
            CapabilityResolvedTarget::Provider {
                provider,
                provider_name,
                model,
            } => {
                let Some(destination) = resolved_provider(status) else {
                    return Ok(Self::Unavailable);
                };
                if !is_valid_model_id(model)
                    || model.contains(UpdateProject::unsafe_character)
                    || &destination.name != provider_name
                    || !destination.enabled
                    || !matches!(
                        destination.key_status,
                        ProviderKeyStatus::Set | ProviderKeyStatus::NotRequired
                    )
                    || check_base_url(&destination.base_url).is_err()
                {
                    return Ok(Self::Unavailable);
                }
                (provider, provider_name, Some(destination))
            }
            CapabilityResolvedTarget::Harness {
                instance,
                name,
                model,
                capability_label,
            } => {
                let Some(model) = model else {
                    return Ok(Self::Unavailable);
                };
                if !is_valid_model_id(model)
                    || model.contains(UpdateProject::unsafe_character)
                    || !image.harnesses.iter().any(|h| {
                        &h.instance == instance
                            && &h.name == name
                            && h.ready
                            && h.model.as_ref() == Some(model)
                            && &h.capability_label == capability_label
                    })
                {
                    return Ok(Self::Unavailable);
                }
                (instance, name, None)
            }
        };
        if !is_valid_instance_id(id) || name.trim().is_empty() || name.contains(UpdateProject::unsafe_character) {
            return Ok(Self::Unavailable);
        }
        let identity = serde_json::to_vec(&(target, destination))?;
        let offer = format!("{:x}", Sha256::digest(identity));
        Ok(Self::Offered(ArtworkOffer {
            offer,
            target: target.clone(),
            endpoint: destination.map(|p| p.base_url.clone()),
        }))
    }
}

fn resolved_provider(status: &CapabilityStatus) -> Option<&ProviderStatusWire> {
    let image = &status.image_generation;
    let CapabilityResolvedTarget::Provider { provider, .. } = image.resolved.as_ref()? else {
        return None;
    };
    image.providers.iter().find(|p| &p.id == provider)
}

pub fn artwork_offer(paths: &AppearancePaths) -> ArtworkResult {
    check_offer(paths, None)
}

fn check_offer(paths: &AppearancePaths, thread: Option<&str>) -> ArtworkResult {
    let until = Instant::now() + CHECK_TIMEOUT;
    match thread {
        Some(thread) => thread_offer(paths, thread, until),
        None => query(paths, until).and_then(|(status, _)| ArtworkResult::status(&status)),
    }
    .unwrap_or(ArtworkResult::Unavailable)
}

fn thread_offer(paths: &AppearancePaths, thread: &str, until: Instant) -> Result<ArtworkResult, FrameError> {
    let mut stream = connect(paths, until)?;
    stream.write_frame_before(
        &ClientRequest::ThreadImageStatus {
            thread: thread.to_owned(),
        },
        until,
    )?;
    let Reply::ThreadImageStatus(status) = read_reply(&mut stream, |s| s.read_frame_before(until), |_, _| Ok(()))?
    else {
        return Err(FrameError::Closed);
    };
    let (target, endpoint, revision) = match status {
        ThreadImageStatus::Unavailable => return Ok(ArtworkResult::Unavailable),
        ThreadImageStatus::Off => return Ok(ArtworkResult::Off),
        ThreadImageStatus::Ambiguous => return Ok(ArtworkResult::Ambiguous),
        ThreadImageStatus::Ready {
            target,
            endpoint,
            revision,
        } => (target, endpoint, revision),
    };
    let (id, name, model) = match &target {
        CapabilityResolvedTarget::Provider {
            provider,
            provider_name,
            model,
        } if endpoint.as_deref().is_some_and(|url| check_base_url(url).is_ok()) => (provider, provider_name, model),
        CapabilityResolvedTarget::Harness {
            instance,
            name,
            model: Some(model),
            ..
        } if endpoint.is_none() => (instance, name, model),
        _ => return Ok(ArtworkResult::Unavailable),
    };
    if !hex(&revision, 64)
        || !is_valid_instance_id(id)
        || name.trim().is_empty()
        || name.contains(UpdateProject::unsafe_character)
        || !is_valid_model_id(model)
        || model.contains(UpdateProject::unsafe_character)
    {
        return Ok(ArtworkResult::Unavailable);
    }
    let identity = serde_json::to_vec(&(thread, &target, &endpoint, revision))?;
    Ok(ArtworkResult::Offered(ArtworkOffer {
        offer: format!("{:x}", Sha256::digest(identity)),
        target,
        endpoint,
    }))
}

fn connect(paths: &AppearancePaths, until: Instant) -> Result<FramedStream, FrameError> {
    let socket = paths.agent_socket.as_deref().ok_or(FrameError::Closed)?;
    let mut stream = FramedStream::connect_before(socket, DEFAULT_MAX_FRAME, until)?;
    if crowbar_ipc::peer_uid(&stream)? != crowbar_ipc::current_euid() {
        return Err(FrameError::Closed);
    }
    stream.handshake_before(VERSION_1, until)?;
    Ok(stream)
}

fn query(paths: &AppearancePaths, until: Instant) -> Result<(CapabilityStatus, FramedStream), FrameError> {
    let mut stream = connect(paths, until)?;
    stream.write_frame_before(&ClientRequest::CapabilityStatus, until)?;
    let Reply::CapabilityStatus(status) = read_reply(&mut stream, |s| s.read_frame_before(until), |_, _| Ok(()))?
    else {
        return Err(FrameError::Closed);
    };
    Ok((status, stream))
}
