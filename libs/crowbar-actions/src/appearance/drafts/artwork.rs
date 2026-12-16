// SPDX-License-Identifier: MIT

use crate::root_helper::thread_id_from_env;
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FrameError, FramedStream, VERSION_1};
use crowbar_protocol::lever::{
    ClientRequest, CommandKind, InstanceState, Reply, ThreadState, default_person_socket_path, read_reply,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeArtworkArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ArtworkResult {
    Unavailable,
    NoModel,
    AskAgent,
    Unknown,
    Unsupported,
    Offered { offer: String },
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
