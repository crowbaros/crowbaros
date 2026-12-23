// SPDX-License-Identifier: MIT
//! Reads and launches of the pictures and videos Lever keeps, each on a connection of
//! its own so that a slow file never holds up the thread's messages.

use std::{
    os::{fd::AsFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use crowbar_ipc::frames::FramedStream;
use crowbar_protocol::lever::{
    ClientRequest, GeneratedImageLaunchStatus, OpenGeneratedImage, Reply, VideoRequest, ViewedImageCopy,
    ViewedImageReply, ViewedImageRequest, read_reply,
};

use super::super::wire::{MAX_FRAME, SURFACE_VERSION};
use super::{AgentEvent, INIT_DEADLINE, read_message_before};
use crate::channel::Sender;

/// How long the larger copy of a picture may take to come.
pub(super) const VIEWED_IMAGE_DEADLINE: Duration = Duration::from_secs(15);

/// How long Lever may take to answer a connection. A newer read waits for it.
const CONNECT_LIMIT: Duration = Duration::from_secs(2);

/// A picture or a video whose original file the person asked to open.
#[derive(Clone)]
pub(super) enum OriginalFile {
    Generated(OpenGeneratedImage),
    Viewed(ViewedImageRequest),
    Video(VideoRequest),
}

impl OriginalFile {
    fn request(&self) -> ClientRequest {
        match self {
            Self::Generated(request) => ClientRequest::OpenGeneratedImage(request.clone()),
            Self::Viewed(request) => ClientRequest::OpenViewedImage(request.clone()),
            Self::Video(request) => ClientRequest::OpenVideo(request.clone()),
        }
    }

    fn status(&self, reply: Reply) -> Option<GeneratedImageLaunchStatus> {
        match (self, reply) {
            (Self::Generated(request), Reply::GeneratedImageLaunch { thread, id, status })
                if thread == request.thread && id == request.id =>
            {
                Some(status)
            }
            (Self::Viewed(request), Reply::ViewedImageLaunch(launch))
                if launch.thread == request.thread && launch.id == request.id =>
            {
                Some(launch.status)
            }
            (Self::Video(request), Reply::VideoLaunch(launch))
                if launch.thread == request.thread && launch.id == request.id =>
            {
                Some(launch.status)
            }
            _ => None,
        }
    }

    fn launched(self, started: Instant, status: GeneratedImageLaunchStatus) -> AgentEvent {
        match self {
            Self::Generated(OpenGeneratedImage { thread, id, .. }) => AgentEvent::GeneratedImageLaunch {
                thread,
                id,
                started,
                status,
            },
            Self::Viewed(ViewedImageRequest { thread, id }) => AgentEvent::ViewedImageLaunch {
                thread,
                id,
                started,
                status,
            },
            Self::Video(VideoRequest { thread, id }) => AgentEvent::VideoLaunch {
                thread,
                id,
                started,
                status,
            },
        }
    }
}

fn launch_reply(path: &Path, image: &OriginalFile, started: Instant) -> Option<GeneratedImageLaunchStatus> {
    let deadline = started + crowbar_protocol::launcher::LAUNCH_TIMEOUT + INIT_DEADLINE;
    let mut stream = FramedStream::connect_before(path, 4096, deadline).ok()?;
    stream.handshake_before(SURFACE_VERSION, deadline).ok()?;
    stream.write_frame_before(&image.request(), deadline).ok()?;
    image.status(stream.read_frame_before::<Reply>(deadline).ok()?)
}

pub(super) fn launches(path: PathBuf, events: Sender<AgentEvent>) -> impl Fn(OriginalFile, Instant) {
    let (tx, rx) = mpsc::sync_channel::<(OriginalFile, Instant)>(1);
    let report = move |image: OriginalFile, started, status| {
        let _ = events.send(image.launched(started, status));
    };
    let completed = report.clone();
    std::thread::spawn(move || {
        for (image, started) in rx {
            let status = launch_reply(&path, &image, started).unwrap_or(GeneratedImageLaunchStatus::Unavailable);
            completed(image, started, status);
        }
    });
    move |image, started| {
        if let Err(mpsc::TrySendError::Full((image, started)) | mpsc::TrySendError::Disconnected((image, started))) =
            tx.try_send((image, started))
        {
            report(image, started, GeneratedImageLaunchStatus::Unavailable);
        }
    }
}

#[derive(Default)]
struct NewestRead {
    number: u64,
    peer: Option<UnixStream>,
}

fn viewed_image_reply(
    path: &Path,
    request: &ViewedImageRequest,
    number: u64,
    newest: &Mutex<NewestRead>,
    deadline: Instant,
) -> Option<ViewedImageReply> {
    let mut stream =
        FramedStream::connect_before(path, MAX_FRAME, deadline.min(Instant::now() + CONNECT_LIMIT)).ok()?;
    {
        let mut newest = newest.lock().ok()?;
        if newest.number != number {
            return None;
        }
        newest.peer = Some(stream.as_fd().try_clone_to_owned().ok()?.into());
    }
    stream.handshake_before(SURFACE_VERSION, deadline).ok()?;
    stream
        .write_frame_before(&ClientRequest::ReadViewedImage(request.clone()), deadline)
        .ok()?;
    let reply = read_reply(
        &mut stream,
        |stream| read_message_before(stream, deadline),
        |_, _| Ok(()),
    )
    .ok()?;
    match reply {
        Reply::ViewedImage(reply) if reply.thread == request.thread && reply.id == request.id => Some(reply),
        _ => None,
    }
}

/// Reads the larger copy of one picture at a time. A newer request ends the
/// one before it, which then says nothing. Every other request ends in one
/// [`AgentEvent::ViewedImage`], whatever went wrong.
pub(in crate::agent) fn viewed_reads(
    path: PathBuf,
    events: Sender<AgentEvent>,
    allowed: Duration,
) -> impl Fn(ViewedImageRequest) {
    let (tx, rx) = mpsc::channel::<(u64, ViewedImageRequest)>();
    let newest = Arc::new(Mutex::new(NewestRead::default()));
    let active = newest.clone();
    std::thread::spawn(move || {
        for (number, request) in rx {
            if active.lock().is_ok_and(|newest| newest.number != number) {
                continue;
            }
            let reply = viewed_image_reply(&path, &request, number, &active, Instant::now() + allowed);
            {
                let Ok(mut newest) = active.lock() else { break };
                if newest.number != number {
                    continue;
                }
                newest.peer = None;
            }
            let reply = reply.unwrap_or(ViewedImageReply {
                thread: request.thread,
                id: request.id,
                copy: ViewedImageCopy::Unavailable,
                original: false,
            });
            if events.send(AgentEvent::ViewedImage(reply)).is_err() {
                break;
            }
        }
    });
    move |request| {
        let Ok(mut newest) = newest.lock() else { return };
        newest.number += 1;
        if let Some(peer) = newest.peer.take() {
            let _ = peer.shutdown(std::net::Shutdown::Both);
        }
        let _ = tx.send((newest.number, request));
    }
}
