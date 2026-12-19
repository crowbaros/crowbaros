use super::PeerReply;
use crate::store::GeneratedImageFile;
use crowbar_fs::{ReadError, open_regular_beneath_nofollow};
use crowbar_ipc::line::line_exchange_with_timeouts;
use crowbar_protocol::launcher::{self, Done, PersonRequest};
use crowbar_protocol::lever::{
    GeneratedImageLaunchStatus as Status, GeneratedImageTarget, MAX_OUTPUT_IMAGE_BYTES, OpenGeneratedImage, Reply,
};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const MAX_LAUNCHES: usize = 8;

struct Pending {
    peer: u64,
    request: OpenGeneratedImage,
    result: mpsc::Receiver<Status>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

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
            let status = match entry.result.try_recv() {
                Ok(status) => status,
                Err(mpsc::TryRecvError::Disconnected) => Status::Unavailable,
                Err(mpsc::TryRecvError::Empty) => return true,
            };
            if entry.cancelled.load(Ordering::Acquire) {
                return false;
            }
            replies.push(PeerReply {
                peer_id: entry.peer,
                message: Reply::GeneratedImageLaunch {
                    thread: entry.request.thread.clone(),
                    id: entry.request.id.clone(),
                    status,
                }
                .into(),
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

    pub(super) fn start(
        &mut self,
        peer: u64,
        request: &OpenGeneratedImage,
        file: GeneratedImageFile,
        wake: &std::os::unix::net::UnixStream,
    ) -> bool {
        if self.pending.len() >= MAX_LAUNCHES {
            return false;
        }
        let Ok(mut wake) = wake.try_clone() else {
            return false;
        };
        let socket = self.socket.clone();
        let target = request.target;
        let (send, result) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let entry = Pending {
            peer,
            request: request.clone(),
            result,
            cancelled: cancelled.clone(),
        };
        if std::thread::Builder::new()
            .name("generated-image-launch".into())
            .spawn(move || {
                let status = launch(&socket, target, file, &cancelled).map_or_else(|error| error, |()| Status::Opened);
                let _ = send.send(status);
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

fn launch(
    socket: &Path,
    target: GeneratedImageTarget,
    image: GeneratedImageFile,
    cancelled: &AtomicBool,
) -> Result<(), Status> {
    if cancelled.load(Ordering::Acquire) {
        return Err(Status::Unavailable);
    }
    if !(1..=MAX_OUTPUT_IMAGE_BYTES as u64).contains(&image.bytes) || image.path.len() > launcher::MAX_LAUNCH_ARG_BYTES
    {
        return Err(Status::Changed);
    }
    let root = Path::new("/");
    let relative = Path::new(&image.path).strip_prefix(root).map_err(|_| Status::Changed)?;
    let read = || {
        open_regular_beneath_nofollow(root, relative, Some(image.bytes)).map_err(|err| match err {
            ReadError::NotFound(_) => Status::Missing,
            ReadError::PermissionDenied(_) => Status::Unavailable,
            ReadError::NotRegularFile | ReadError::TooLarge { .. } | ReadError::Io(_) => Status::Changed,
        })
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
    let identity = |stat: &std::fs::Metadata| (stat.dev(), stat.ino(), stat.len(), stat.ctime(), stat.ctime_nsec());
    if identity(&original) != identity(&current) {
        return Err(Status::Changed);
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(Status::Unavailable);
    }
    let desktop = match target {
        GeneratedImageTarget::Viewer => launcher::VIEWER_DESKTOP,
        GeneratedImageTarget::Files => launcher::FILES_DESKTOP,
    };
    let request = PersonRequest::Launch {
        desktop: desktop.to_owned(),
        args: vec![image.path],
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
            request: OpenGeneratedImage {
                thread: "thread".into(),
                id: "image-1".into(),
                target: GeneratedImageTarget::Files,
            },
            result,
            cancelled: cancelled.clone(),
        });
        launches.cancel_peer(5);
        assert!(cancelled.load(Ordering::Acquire));
        assert!(launches.drain_replies().is_empty());
        assert_eq!(launches.pending.len(), 1);
        send.send(Status::Unavailable).unwrap();
        assert!(launches.drain_replies().is_empty());
        assert!(launches.pending.is_empty());
    }
}
