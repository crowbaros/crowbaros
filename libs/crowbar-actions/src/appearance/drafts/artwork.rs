// SPDX-License-Identifier: MIT

use super::{Draft, DraftSummary, storage};
use crate::{
    ActionError,
    appearance::{self, AppearancePaths, ThemeCancelArgs},
    root_helper::thread_id_from_env,
};
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FrameError, FramedStream, VERSION_1};
use crowbar_protocol::lever::{
    ClientRequest, CommandKind, HarnessInfo, HarnessKind, InstanceState, Reply, is_valid_instance_id, read_reply,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CHECK_TIMEOUT: Duration = Duration::from_secs(2);
const PUBLISH_TIMEOUT: Duration = Duration::from_millis(250);

type Generator = (CommandKind, &'static str);

const GENERATORS: [Generator; 4] = [
    (CommandKind::Skill, "imagegen"),
    (CommandKind::Slash, "imagegen"),
    (CommandKind::Skill, "generate-image"),
    (CommandKind::Slash, "generate-image"),
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeArtworkArgs {
    #[serde(default, deserialize_with = "harness", skip_serializing_if = "Option::is_none")]
    harness: Option<HarnessKind>,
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
    #[serde(default, deserialize_with = "harness", skip_serializing_if = "Option::is_none")]
    harness: Option<HarnessKind>,
    offer: String,
    image: PathBuf,
}

fn harness<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Option<HarnessKind>, D::Error> {
    HarnessKind::from_word(&String::deserialize(decoder)?)
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("Unknown harness kind."))
}

fn returned<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Option<Returned>, D::Error> {
    let fields = serde_json::Map::<String, serde_json::Value>::deserialize(decoder)?;
    Returned::deserialize(serde_json::Value::Object(fields))
        .map(Some)
        .map_err(serde::de::Error::custom)
}

impl ThemeArtworkArgs {
    pub fn run(self, paths: &AppearancePaths) -> Result<ArtworkResult, ActionError> {
        match (self.harness, self.returned, self.keep, self.cancel) {
            (kind, None, None, None) => Ok(offer_within(paths, kind, None, CHECK_TIMEOUT)),
            (None, Some(result), None, None) => result.stage(paths),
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
                "Return one image with its offer or choose one artwork ID to keep or discard.",
            )),
        }
    }
}

impl Returned {
    fn check(&self, paths: &AppearancePaths, timeout: Duration) -> Result<(), ActionError> {
        let current = offer_within(paths, self.harness, Some(&self.offer), timeout);
        if matches!(current, ArtworkResult::Offered { offer } if offer == self.offer) {
            Ok(())
        } else {
            Err(ActionError::conflict(
                "This artwork offer could not be confirmed. Check again in the Agent thread.",
            ))
        }
    }

    fn stage(self, paths: &AppearancePaths) -> Result<ArtworkResult, ActionError> {
        if !self.image.is_absolute() || !super::hex(&self.offer, 64) {
            return Err(ActionError::invalid_input(
                "Use the current offer and the absolute path of the returned picture.",
            ));
        }
        self.check(paths, CHECK_TIMEOUT)?;
        let draft = Draft::returned_artwork(&self.image)?;
        self.check(paths, CHECK_TIMEOUT)?;
        let info = storage::stage_artwork(paths, &draft, || self.check(paths, PUBLISH_TIMEOUT))?;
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
            Self::Unknown => {
                "The harness is ambiguous or its commands are unconfirmed. If you know your harness kind and left it out, pass it with --harness."
            }
            Self::Unsupported => "No image generator is listed.",
            Self::Offered { offer } => {
                return format!("An image generator is listed. Check access in this turn. Offer {offer}");
            }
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

/// Check the enabled harness's commands without sending a prompt or opening a picture.
pub fn artwork_offer(paths: &AppearancePaths) -> ArtworkResult {
    offer_within(paths, None, None, CHECK_TIMEOUT)
}

fn offer_id(thread: &str, instance: &HarnessInfo, kind: CommandKind, name: &str) -> Result<String, FrameError> {
    let identity = serde_json::to_vec(&(thread, &instance.id, instance.kind, kind, name))?;
    Ok(format!("{:x}", Sha256::digest(identity)))
}

fn generators_for_offer(
    expected: Option<&str>,
    thread: &str,
    instance: &HarnessInfo,
) -> Result<&'static [Generator], FrameError> {
    let Some(offer) = expected else {
        return Ok(&GENERATORS);
    };
    for generator in &GENERATORS {
        let (kind, name) = *generator;
        if offer_id(thread, instance, kind, name)? == offer {
            return Ok(std::slice::from_ref(generator));
        }
    }
    Ok(&[])
}

fn offer_within(
    paths: &AppearancePaths,
    kind: Option<HarnessKind>,
    expected: Option<&str>,
    timeout: Duration,
) -> ArtworkResult {
    let Some(socket) = &paths.agent_socket else {
        return ArtworkResult::Unavailable;
    };
    let thread = thread_id_from_env();
    check(socket, thread.as_deref(), kind, expected, Instant::now() + timeout).unwrap_or(ArtworkResult::Unavailable)
}

fn check(
    socket: &std::path::Path,
    thread: Option<&str>,
    kind: Option<HarnessKind>,
    expected: Option<&str>,
    until: Instant,
) -> Result<ArtworkResult, FrameError> {
    use ArtworkResult as Status;
    let mut stream = FramedStream::connect_before(socket, DEFAULT_MAX_FRAME, until)?;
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
    let supports_free = |h: &HarnessInfo| h.kind.is_some_and(HarnessKind::supports_free_hosted_models);
    let free = status.free_hosted_models && status.harnesses.iter().filter(|h| supports_free(h)).count() == 1;
    let ready = |h: &HarnessInfo| {
        matches!(h.state, Some(InstanceState::Ready | InstanceState::SignedIn))
            || (h.state == Some(InstanceState::NotSignedIn) && free && supports_free(h))
    };
    if !status.harnesses.iter().any(ready) {
        return Ok(Status::Unavailable);
    }
    let Some(thread) = thread.filter(|_| status.harness_started) else {
        return Ok(Status::AskAgent);
    };
    let mut candidates = status.harnesses.iter().filter(|h| kind.is_none() || h.kind == kind);
    let (Some(active), None) = (candidates.next(), candidates.next()) else {
        return Ok(Status::Unknown);
    };
    if !is_valid_instance_id(&active.id) || status.harnesses.iter().filter(|h| h.id == active.id).count() != 1 {
        return Ok(Status::Unknown);
    }
    if !ready(active) {
        return Ok(Status::Unavailable);
    }
    let generators = generators_for_offer(expected, thread, active)?;
    if generators.is_empty() {
        return Ok(Status::Unknown);
    }
    let Reply::Commands {
        thread: None,
        instance: Some(source),
        known: true,
        commands,
    } = ask(ClientRequest::Commands {
        thread: None,
        instance: Some(active.id.clone()),
    })?
    else {
        return Ok(Status::Unknown);
    };
    if source != active.id {
        return Ok(Status::Unknown);
    }
    let Some(generator) = commands
        .iter()
        .find(|cmd| generators.contains(&(cmd.kind, cmd.name.as_str())))
    else {
        return Ok(Status::Unsupported);
    };
    Ok(Status::Offered {
        offer: offer_id(thread, active, generator.kind, &generator.name)?,
    })
}
