// SPDX-License-Identifier: MIT

use super::{Draft, DraftSummary, storage};
use crate::{
    ActionError,
    appearance::{self, AppearancePaths, ThemeCancelArgs},
    root_helper::thread_id_from_env,
};
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FrameError, FramedStream, VERSION_1};
use crowbar_protocol::lever::{
    ClientRequest, CommandKind, InstanceState, Reply, ThreadState, default_person_socket_path, read_reply,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeArtworkArgs {
    #[serde(default, deserialize_with = "returned", skip_serializing_if = "Option::is_none")]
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

fn returned<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Option<Returned>, D::Error> {
    let fields = serde_json::Map::<String, serde_json::Value>::deserialize(decoder)?;
    Returned::deserialize(serde_json::Value::Object(fields))
        .map(Some)
        .map_err(serde::de::Error::custom)
}

impl ThemeArtworkArgs {
    pub fn run(self, paths: &AppearancePaths) -> Result<ArtworkResult, ActionError> {
        match (self.returned, self.keep, self.cancel) {
            (None, None, None) => Ok(artwork_offer()),
            (Some(result), None, None) => result.stage(paths),
            (None, Some(id), None) if valid_id(&id) => {
                let draft = super::open_draft(paths, &id)?;
                let kept = keep_artwork(paths, &draft)?;
                Ok(ArtworkResult::Kept {
                    id,
                    revision: kept.revision(),
                })
            }
            (None, None, Some(id)) if valid_id(&id) => {
                discard_artwork(paths, &storage::summary(paths, &id)?)?;
                Ok(ArtworkResult::Discarded { id })
            }
            _ => Err(ActionError::invalid_input(
                "Return one image with its offer or choose one artwork ID to keep or discard.",
            )),
        }
    }
}

fn hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn valid_id(id: &str) -> bool {
    id.strip_prefix("art-").is_some_and(|v| hex(v, 24))
}

impl Returned {
    fn check(&self) -> Result<(), ActionError> {
        if matches!(artwork_offer(), ArtworkResult::Offered{offer} if offer == self.offer) {
            Ok(())
        } else {
            Err(ActionError::conflict(
                "This artwork offer is no longer active. Check the Agent thread again.",
            ))
        }
    }

    fn stage(self, paths: &AppearancePaths) -> Result<ArtworkResult, ActionError> {
        if !self.image.is_absolute() || !hex(&self.offer, 64) {
            return Err(ActionError::invalid_input(
                "Use the current offer and the absolute path of the returned picture.",
            ));
        }
        self.check()?;
        let draft = Draft::returned_artwork(&self.image)?;
        self.check()?;
        let info = storage::stage_artwork(paths, &draft)?;
        Ok(ArtworkResult::Review {
            id: info.id,
            name: info.name,
            revision: info.revision,
        })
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
    storage::save_kept(paths, draft)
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
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ArtworkResult {
    Unavailable,
    NoModel,
    AskAgent,
    Unknown,
    Unsupported,
    Offered { offer: String },
    Review { id: String, name: String, revision: u64 },
    Kept { id: String, revision: u64 },
    Discarded { id: String },
}

impl ArtworkResult {
    pub fn message(&self) -> String {
        let reason = match self {
            Self::Unavailable => "The Agent is unavailable.",
            Self::NoModel => "No Model is available for this request.",
            Self::AskAgent => "Ask the Agent in a thread to check for image generation.",
            Self::Unknown => "The Agent could not confirm image generation. Try again.",
            Self::Unsupported => "This thread does not advertise image generation.",
            Self::Offered { offer } => return format!("Check the image generator in this turn. Offer {offer}"),
            Self::Review { id, name, revision } => {
                return format!(
                    "Review “{name}” in Theme Studio · {id} · revision {revision}. Desktop unchanged.\nKeep with crowbar theme artwork --keep {id} or discard with crowbar theme artwork --cancel {id}."
                );
            }
            Self::Kept { id, revision } => return format!("Kept draft {id} · revision {revision}. Desktop unchanged."),
            Self::Discarded { id } => return format!("Discarded artwork {id}. Desktop unchanged."),
        };
        format!("{reason} Use Generate for local wallpapers.")
    }
}

/// Check this thread's advertised commands without sending a prompt or opening a picture.
pub fn artwork_offer() -> ArtworkResult {
    check(thread_id_from_env().as_deref()).unwrap_or(ArtworkResult::Unavailable)
}

fn check(thread: Option<&str>) -> Result<ArtworkResult, FrameError> {
    use ArtworkResult as Status;
    let until = Instant::now() + Duration::from_secs(2);
    let mut stream = FramedStream::connect_before(&default_person_socket_path(), DEFAULT_MAX_FRAME, until)?;
    if crowbar_ipc::peer_uid(&stream)? != crowbar_ipc::current_euid() {
        return Ok(Status::Unavailable);
    }
    stream.handshake_before(VERSION_1, until)?;
    let mut ask = |request: ClientRequest| {
        stream.write_frame_before(&request, until)?;
        read_reply(&mut stream, |s| s.read_frame_before(until), |_, _| Ok(()))
    };
    let Reply::Status(status) = ask(ClientRequest::Status)? else {
        return Ok(Status::Unavailable);
    };
    if !status.models_chosen || status.harnesses.is_empty() {
        return Ok(Status::NoModel);
    }
    let ready = |state| matches!(state, Some(InstanceState::Ready | InstanceState::SignedIn));
    if !status.harnesses.iter().any(|h| ready(h.state)) {
        return Ok(Status::Unavailable);
    }
    let Some(thread) = thread.filter(|_| status.harness_started) else {
        return Ok(Status::AskAgent);
    };
    let Reply::List { threads } = ask(ClientRequest::List {
        watch: false,
        archived: false,
    })?
    else {
        return Ok(Status::Unknown);
    };
    let Some(active) = threads
        .iter()
        .find(|t| t.thread == thread && !t.archived && t.working && t.state == ThreadState::Working)
    else {
        return Ok(Status::AskAgent);
    };
    let Some(model) = active.model.as_deref().filter(|id| !id.trim().is_empty()) else {
        return Ok(Status::NoModel);
    };
    let Some(instance) = active.instance.as_deref().filter(|id| !id.is_empty()) else {
        return Ok(Status::Unknown);
    };
    if !status.harnesses.iter().any(|h| h.id == instance && ready(h.state)) {
        return Ok(Status::Unavailable);
    }
    let Reply::Commands {
        thread: Some(owner),
        instance: Some(source),
        known: true,
        commands,
    } = ask(ClientRequest::Commands {
        thread: Some(thread.into()),
        instance: None,
    })?
    else {
        return Ok(Status::Unknown);
    };
    if owner != thread || source != instance {
        return Ok(Status::Unknown);
    }
    let Some(generator) = commands.iter().find(|cmd| {
        matches!(cmd.kind, CommandKind::Skill | CommandKind::Slash)
            && matches!(cmd.name.as_str(), "imagegen" | "generate-image")
    }) else {
        return Ok(Status::Unsupported);
    };
    let identity = serde_json::to_vec(&(thread, active.turns, instance, model, generator.kind, &generator.name))?;
    Ok(Status::Offered {
        offer: format!("{:x}", Sha256::digest(identity)),
    })
}
