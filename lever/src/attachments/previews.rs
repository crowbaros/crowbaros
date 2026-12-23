use super::{is_plain_attachment_id, is_plain_thread_id};
use crate::{runtime_dir, sys};
use crowbar_fs::{open_dir_beneath_nofollow, open_regular_beneath_nofollow};
use crowbar_protocol::lever::{
    DirectoryIdentity, MAX_THUMBNAIL_PNG_BYTES, MAX_VIDEO_STILL_PNG_BYTES, MAX_VIEWED_COPY_PNG_BYTES,
    MAX_VIEWED_THUMBNAIL_PNG_BYTES,
};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};

const ATTACHMENTS: &str = "attachments";

/// Which PNG of a thread's own Lever keeps under a picture's ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    GeneratedThumbnail,
    ViewedThumbnail,
    ViewedCopy,
    VideoStill,
}

impl Kept {
    const fn folder(self) -> &'static str {
        match self {
            Self::GeneratedThumbnail => "generated",
            Self::ViewedThumbnail | Self::ViewedCopy => "viewed",
            Self::VideoStill => "videos",
        }
    }

    fn file(self, id: &str) -> String {
        match self {
            Self::GeneratedThumbnail | Self::ViewedThumbnail | Self::VideoStill => format!("{id}.png"),
            Self::ViewedCopy => format!("{id}.full.png"),
        }
    }

    const fn limit(self) -> usize {
        match self {
            Self::GeneratedThumbnail => MAX_THUMBNAIL_PNG_BYTES,
            Self::ViewedThumbnail => MAX_VIEWED_THUMBNAIL_PNG_BYTES,
            Self::ViewedCopy => MAX_VIEWED_COPY_PNG_BYTES,
            Self::VideoStill => MAX_VIDEO_STILL_PNG_BYTES,
        }
    }
}

/// Where every thread's attachments and kept pictures are.
pub(crate) fn attachments_root(state: &Path) -> PathBuf {
    state.join(ATTACHMENTS)
}

fn open_folder(
    state: &Path,
    identity: &DirectoryIdentity,
    thread: &str,
    kept: Kept,
    create: Option<u32>,
) -> Option<OwnedFd> {
    let root = open_dir_beneath_nofollow(Path::new("/"), state.strip_prefix("/").ok()?).ok()?;
    if &DirectoryIdentity::from(&root.metadata().ok()?) != identity {
        return None;
    }
    let uid = sys::current_uid();
    let mut dir = OwnedFd::from(root);
    for part in [ATTACHMENTS, thread, kept.folder()] {
        dir = runtime_dir::open_verified_subdir(dir.as_fd(), part, uid, create)?;
    }
    Some(dir)
}

pub(crate) fn save(
    state: &Path,
    identity: &DirectoryIdentity,
    thread: &str,
    kept: Kept,
    id: &str,
    png: &[u8],
) -> Option<()> {
    if !is_plain_thread_id(thread) || !is_plain_attachment_id(id) || png.len() > kept.limit() {
        return None;
    }
    let dir = open_folder(state, identity, thread, kept, Some(0o700))?;
    runtime_dir::create_private_file_at(dir.as_fd(), &kept.file(id), png, true).ok()
}

pub(crate) fn remove(state: &Path, identity: &DirectoryIdentity, thread: &str, kept: Kept, id: &str) {
    if is_plain_thread_id(thread)
        && is_plain_attachment_id(id)
        && let Some(dir) = open_folder(state, identity, thread, kept, None)
    {
        runtime_dir::unlink_at(dir.as_fd(), &kept.file(id));
    }
}

pub(crate) fn read(state: &Path, thread: &str, kept: Kept, id: &str, digest: &[u8]) -> Option<Vec<u8>> {
    if !is_plain_thread_id(thread) || !is_plain_attachment_id(id) {
        return None;
    }
    let relative = attachments_root(state.strip_prefix("/").ok()?)
        .join(thread)
        .join(kept.folder())
        .join(kept.file(id));
    let limit = kept.limit() as u64;
    let (file, _) = open_regular_beneath_nofollow(Path::new("/"), &relative, Some(limit)).ok()?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= kept.limit() && Sha256::digest(&bytes).as_slice() == digest).then_some(bytes)
}
