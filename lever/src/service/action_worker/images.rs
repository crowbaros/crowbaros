use super::videos::{locate_again, may_open};
use super::viewed::Opening;
use super::{PeerReply, Sight};
use crate::attachments::previews::{self, Kept};
use crate::attachments::{PictureFile, VideoFile};
use crate::fulcrum::encode_base64;
use crate::store::{VideoSource, ViewedFiles};
use crowbar_fs::{ReadError, open_regular_beneath_nofollow};
use crowbar_ipc::line::line_exchange_with_timeouts;
use crowbar_protocol::launcher::{self, Done, PersonRequest};
use crowbar_protocol::lever::{
    GeneratedImageLaunchStatus as Status, GeneratedImageTarget, MAX_OUTPUT_IMAGE_BYTES, OpenGeneratedImage, Reply,
    VideoLaunch, VideoRequest, ViewedImageCopy, ViewedImageLaunch, ViewedImageReply, ViewedImageRequest,
};
use sha2::{Digest, Sha256};
use std::fs::{File, Metadata};
use std::io::{Cursor, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const MAX_LAUNCHES: usize = 8;

struct Pending {
    peer: u64,
    result: mpsc::Receiver<Reply>,
    if_lost: Reply,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// The kept pictures that peers wait to see or to have opened, each on a
/// thread of its own.
pub(super) struct Launches {
    socket: PathBuf,
    pending: Vec<Pending>,
}

impl Default for Launches {
    fn default() -> Self {
        Self {
            socket: launcher::socket_for_caller(
                std::env::var_os(launcher::SOCKET_ENV),
                std::env::var_os("XDG_RUNTIME_DIR"),
                crowbar_ipc::current_euid(),
            ),
            pending: Vec::new(),
        }
    }
}

impl Launches {
    pub(super) fn cancel_peer(&mut self, peer: u64) {
        for entry in self.pending.iter().filter(|entry| entry.peer == peer) {
            entry.cancelled.store(true, Ordering::Release);
        }
    }

    pub(super) fn drain_replies(&mut self) -> Vec<PeerReply> {
        let mut replies = Vec::new();
        self.pending.retain(|entry| {
            let reply = match entry.result.try_recv() {
                Ok(reply) => reply,
                Err(mpsc::TryRecvError::Disconnected) => entry.if_lost.clone(),
                Err(mpsc::TryRecvError::Empty) => return true,
            };
            if entry.cancelled.load(Ordering::Acquire) {
                return false;
            }
            replies.push(PeerReply {
                peer_id: entry.peer,
                message: reply.into(),
                subscribe: None,
            });
            false
        });
        replies
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_socket(&mut self, socket: PathBuf) {
        self.socket = socket;
    }

    pub(super) fn open_generated(
        &mut self,
        peer: u64,
        request: &OpenGeneratedImage,
        file: PictureFile,
        wake: &UnixStream,
    ) -> bool {
        let (thread, id, target) = (request.thread.clone(), request.id.clone(), request.target);
        let reply = move |status| Reply::GeneratedImageLaunch { thread, id, status };
        let socket = self.socket.clone();
        self.start(peer, reply.clone()(Status::Unavailable), wake, move |cancelled| {
            reply(launch(&socket, target, file, None, cancelled).map_or_else(|error| error, |()| Status::Opened))
        })
    }

    /// Opens a viewed picture's original in Viewer: the newest of `files`
    /// that is still there and unchanged.
    pub(super) fn open_viewed(
        &mut self,
        peer: u64,
        request: &ViewedImageRequest,
        files: Vec<PictureFile>,
        sight: Sight,
        wake: &UnixStream,
    ) -> bool {
        let ViewedImageRequest { thread, id } = request.clone();
        let reply = move |status| Reply::ViewedImageLaunch(ViewedImageLaunch { thread, id, status });
        let socket = self.socket.clone();
        self.start(peer, reply.clone()(Status::Unavailable), wake, move |cancelled| {
            let sight = sight.resolved();
            let mut refused = None;
            for file in files {
                match launch(&socket, GeneratedImageTarget::Viewer, file, Some(&sight), cancelled) {
                    Ok(()) => return reply(Status::Opened),
                    Err(Status::Unavailable) => return reply(Status::Unavailable),
                    Err(status) => refused = refused.or(Some(status)),
                }
            }
            reply(refused.unwrap_or(Status::Missing))
        })
    }

    /// Opens the file behind an embedded video in Viewer. One that was found
    /// when the reply came must still be the same file.
    pub(super) fn open_video(
        &mut self,
        peer: u64,
        request: &VideoRequest,
        source: VideoSource,
        sight: Sight,
        wake: &UnixStream,
    ) -> bool {
        let VideoRequest { thread, id } = request.clone();
        let reply = move |status| Reply::VideoLaunch(VideoLaunch { thread, id, status });
        let socket = self.socket.clone();
        self.start(peer, reply.clone()(Status::Unavailable), wake, move |cancelled| {
            let sight = sight.resolved();
            let file = match source {
                VideoSource::Found(file) => same_video(&file).and_then(|()| {
                    if may_open(&file, &sight) {
                        Ok(file)
                    } else {
                        Err(Status::Unavailable)
                    }
                }),
                VideoSource::Named(path) => locate_again(&path, &sight),
            };
            let opened =
                file.and_then(|file| ask_launcher(&socket, GeneratedImageTarget::Viewer, file.path, cancelled));
            reply(opened.map_or_else(|error| error, |()| Status::Opened))
        })
    }

    pub(super) fn read_viewed(
        &mut self,
        peer: u64,
        request: &ViewedImageRequest,
        state: PathBuf,
        files: ViewedFiles,
        sight: Sight,
        wake: &UnixStream,
    ) -> bool {
        let ViewedImageRequest { thread, id } = request.clone();
        self.start(
            peer,
            viewed_reply(request, ViewedImageCopy::Unavailable, false),
            wake,
            {
                let request = request.clone();
                move |cancelled| {
                    let copy = files
                        .copy_sha256
                        .and_then(|digest| previews::read(&state, &thread, Kept::ViewedCopy, &id, &digest))
                        .and_then(|png| kept_copy(&png))
                        .unwrap_or(ViewedImageCopy::Removed);
                    let sight = sight.resolved();
                    let original = files
                        .originals
                        .iter()
                        .any(|file| !cancelled.load(Ordering::Acquire) && unchanged(file, Some(&sight)).is_ok());
                    viewed_reply(&request, copy, original)
                }
            },
        )
    }

    fn start(
        &mut self,
        peer: u64,
        if_lost: Reply,
        wake: &UnixStream,
        work: impl FnOnce(&AtomicBool) -> Reply + Send + 'static,
    ) -> bool {
        if self.pending.len() >= MAX_LAUNCHES {
            return false;
        }
        let Ok(mut wake) = wake.try_clone() else {
            return false;
        };
        let (send, result) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let entry = Pending {
            peer,
            result,
            if_lost,
            cancelled: cancelled.clone(),
        };
        if std::thread::Builder::new()
            .name("kept-picture".into())
            .spawn(move || {
                let _ = send.send(work(&cancelled));
                let _ = wake.write_all(&[1]);
            })
            .is_err()
        {
            return false;
        }
        self.pending.push(entry);
        true
    }
}

/// The answer to a request for a viewed picture's larger copy.
pub(in crate::service) fn viewed_reply(request: &ViewedImageRequest, copy: ViewedImageCopy, original: bool) -> Reply {
    Reply::ViewedImage(ViewedImageReply {
        thread: request.thread.clone(),
        id: request.id.clone(),
        copy,
        original,
    })
}

fn kept_copy(png: &[u8]) -> Option<ViewedImageCopy> {
    let reader = png::Decoder::new(Cursor::new(png)).read_info().ok()?;
    Some(ViewedImageCopy::Kept {
        width: reader.info().width,
        height: reader.info().height,
        data_base64: encode_base64(png),
    })
}

fn open_kept(path: &str, max_bytes: Option<u64>) -> Result<(File, Metadata), Status> {
    let root = Path::new("/");
    let relative = Path::new(path).strip_prefix(root).map_err(|_| Status::Changed)?;
    open_regular_beneath_nofollow(root, relative, max_bytes).map_err(|err| match err {
        ReadError::NotFound(_) => Status::Missing,
        ReadError::PermissionDenied(_) => Status::Unavailable,
        ReadError::NotRegularFile | ReadError::TooLarge { .. } | ReadError::Io(_) => Status::Changed,
    })
}

fn same_video(video: &VideoFile) -> Result<(), Status> {
    let (_, stat) = open_kept(&video.path, None)?;
    if VideoFile::identity_of(&stat) == video.identity {
        Ok(())
    } else {
        Err(Status::Changed)
    }
}

fn unchanged(image: &PictureFile, sight: Option<&Sight>) -> Result<(), Status> {
    if !(1..=MAX_OUTPUT_IMAGE_BYTES as u64).contains(&image.bytes) || image.path.len() > launcher::MAX_LAUNCH_ARG_BYTES
    {
        return Err(Status::Changed);
    }
    let read = || {
        let (file, stat) = open_kept(&image.path, Some(image.bytes))?;
        if let Some(sight) = sight {
            let path = Path::new(&image.path);
            let Opening::Opened { file, .. } = sight.check_opened(path, file) else {
                return Err(Status::Changed);
            };
            return Ok((file, stat));
        }
        Ok((file, stat))
    };
    let (file, original) = read()?;
    if original.len() != image.bytes {
        return Err(Status::Changed);
    }
    let mut hash = Sha256::new();
    let count = std::io::copy(&mut (&file).take(image.bytes + 1), &mut hash).map_err(|_| Status::Unavailable)?;
    if count != image.bytes || format!("{:x}", hash.finalize()) != image.sha256 {
        return Err(Status::Changed);
    }
    let (_, current) = read()?;
    let identity = |stat: &Metadata| (stat.dev(), stat.ino(), stat.len(), stat.ctime(), stat.ctime_nsec());
    if identity(&original) != identity(&current) {
        return Err(Status::Changed);
    }
    Ok(())
}

fn launch(
    socket: &Path,
    target: GeneratedImageTarget,
    image: PictureFile,
    sight: Option<&Sight>,
    cancelled: &AtomicBool,
) -> Result<(), Status> {
    if cancelled.load(Ordering::Acquire) {
        return Err(Status::Unavailable);
    }
    unchanged(&image, sight)?;
    ask_launcher(socket, target, image.path, cancelled)
}

fn ask_launcher(
    socket: &Path,
    target: GeneratedImageTarget,
    path: String,
    cancelled: &AtomicBool,
) -> Result<(), Status> {
    if cancelled.load(Ordering::Acquire) || path.len() > launcher::MAX_LAUNCH_ARG_BYTES {
        return Err(Status::Unavailable);
    }
    let desktop = match target {
        GeneratedImageTarget::Viewer => launcher::VIEWER_DESKTOP,
        GeneratedImageTarget::Files => launcher::FILES_DESKTOP,
    };
    let request = PersonRequest::Launch {
        desktop: desktop.to_owned(),
        args: vec![path],
    };
    let timeout = Duration::from_secs(2);
    match line_exchange_with_timeouts::<_, launcher::Reply<Done>>(
        socket,
        &request,
        launcher::MAX_REPLY_BYTES,
        launcher::LAUNCH_TIMEOUT + timeout,
        timeout,
    ) {
        Ok(launcher::Reply::Accepted(_)) => Ok(()),
        _ => Err(Status::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_peers_keep_their_worker_slots_until_completion_and_receive_no_reply() {
        let mut launches = Launches::default();
        let (send, result) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        launches.pending.push(Pending {
            peer: 5,
            result,
            if_lost: Reply::Ok,
            cancelled: cancelled.clone(),
        });
        launches.cancel_peer(5);
        assert!(cancelled.load(Ordering::Acquire));
        assert!(launches.drain_replies().is_empty());
        assert_eq!(launches.pending.len(), 1);
        send.send(Reply::Ok).unwrap();
        assert!(launches.drain_replies().is_empty());
        assert!(launches.pending.is_empty());
    }
}
