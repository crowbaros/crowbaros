// SPDX-License-Identifier: MIT

mod generation;
pub use generation::{ArtworkGeneration, generate_artwork};

use super::{Draft, DraftInfo, DraftSummary, storage};
use crate::{
    ActionError,
    appearance::{self, AppearancePaths, ThemeCancelArgs},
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
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    keep: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    cancel: Option<String>,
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
        match (self.generate, self.returned, self.keep, self.cancel) {
            (None, None, None, None) => Ok(check_offer(paths, thread_id_from_env().as_deref())),
            (Some(_), None, None, None) if thread_id_from_env().is_some() => Err(ActionError::permission_denied(
                "Use generate_image in the Agent thread and return the picture for review.",
            )),
            (Some(request), None, None, None) => generate_artwork(paths, &request, cancelled).map(review),
            (None, Some(result), None, None) => result.stage(paths, cancelled).map(review),
            (None, None, Some(id), None) if super::artwork_id(&id) => {
                let draft = super::open_draft(paths, &id)?;
                let kept = keep_artwork(paths, &draft)?;
                Ok(ArtworkResult::Kept {
                    id,
                    revision: kept.revision(),
                })
            }
            (None, None, None, Some(id)) if super::artwork_id(&id) => {
                discard_artwork(paths, &storage::summary(paths, &id)?)?;
                Ok(ArtworkResult::Discarded { id })
            }
            _ => Err(ActionError::invalid_input(
                "Generate or return one image with its offer, or choose one artwork ID to keep or discard.",
            )),
        }
    }
}

fn review(info: DraftInfo) -> ArtworkResult {
    ArtworkResult::Review {
        id: info.id,
        name: info.name,
        revision: info.revision,
    }
}

fn changed() -> ActionError {
    ActionError::conflict("This artwork offer could not be confirmed. Check image generation again.")
}

fn stopped() -> ActionError {
    ActionError::conflict("Image generation cancelled. No draft created.")
}

impl Returned {
    fn stage(self, paths: &AppearancePaths, cancelled: &dyn Fn() -> bool) -> Result<DraftInfo, ActionError> {
        if !self.image.is_absolute() || !super::hex(&self.offer, 64) {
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
        let draft = Draft::returned_artwork(&self.image)?;
        check(CHECK_TIMEOUT)?;
        storage::stage_artwork(paths, &draft, || check(PUBLISH_TIMEOUT))
    }
}

fn pending(row: &DraftSummary) -> Result<(), ActionError> {
    if !row.info.artwork {
        return Err(ActionError::conflict("This draft is not awaiting artwork review."));
    }
    Ok(())
}

/// Keep the reviewed artwork and any explicit edits as an ordinary private draft.
pub fn keep_artwork(paths: &AppearancePaths, draft: &Draft) -> Result<Draft, ActionError> {
    pending(
        draft
            .saved()
            .ok_or_else(|| ActionError::invalid_input("Choose the artwork to keep."))?,
    )?;
    storage::save_kept(paths, draft, || Ok(()))
}

/// End this caller's matching preview and discard only the reviewed temporary draft.
pub fn discard_artwork(paths: &AppearancePaths, expected: &DraftSummary) -> Result<(), ActionError> {
    pending(expected)?;
    storage::check_current(paths, expected)?;
    if let Some(trial) = appearance::current_trial(paths)?
        && trial
            .draft
            .as_ref()
            .is_some_and(|d| d.id == expected.info.id && d.revision == expected.info.revision)
    {
        appearance::cancel_trial(
            paths,
            &ThemeCancelArgs {
                trial_id: trial.trial_id,
            },
        )?;
    }
    storage::discard(paths, expected)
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ArtworkResult {
    Unavailable,
    Ambiguous,
    Off,
    Offered(ArtworkOffer),
    Review { id: String, name: String, revision: u64 },
    Kept { id: String, revision: u64 },
    Discarded { id: String },
}

impl ArtworkResult {
    pub fn message(&self) -> String {
        let reason = match self {
            Self::Unavailable => "Image generation is unavailable. Check Lever Settings",
            Self::Ambiguous => "Automatic found several choices. Choose a default in Lever Settings",
            Self::Off => "Image generation is off. Turn it on in Lever Settings",
            Self::Offered(offer) => {
                return format!(
                    "{} will receive your prompt and any reference image.\nOffer {}",
                    offer.disclosure(),
                    offer.offer
                );
            }
            Self::Review { id, name, revision } => {
                return format!(
                    "Review “{name}” in Theme Studio · {id} · revision {revision}. Desktop unchanged.\nKeep with crowbar theme artwork --keep {id} or discard with crowbar theme artwork --cancel {id}."
                );
            }
            Self::Kept { id, revision } => return format!("Kept draft {id} · revision {revision}. Desktop unchanged."),
            Self::Discarded { id } => return format!("Discarded artwork {id}. Desktop unchanged."),
        };
        format!("{reason} or use Generate for local wallpapers.")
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
    if !super::hex(&revision, 64)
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
