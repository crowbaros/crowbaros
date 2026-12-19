use super::{is_plain_attachment_id, is_plain_thread_id};
use crate::{fulcrum::encode_base64, runtime_dir, sys};
use crowbar_fs::{open_dir_beneath_nofollow, open_regular_beneath_nofollow};
use crowbar_protocol::lever::{DirectoryIdentity, MAX_THUMBNAIL_PNG_BYTES};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::fd::AsFd;
use std::path::Path;

pub(crate) fn save(state: &Path, identity: &DirectoryIdentity, thread: &str, id: &str, thumbnail: &[u8]) -> Option<()> {
    if !is_plain_thread_id(thread) || !is_plain_attachment_id(id) {
        return None;
    }
    let root = open_dir_beneath_nofollow(Path::new("/"), state.strip_prefix("/").ok()?).ok()?;
    if &DirectoryIdentity::from(&root.metadata().ok()?) != identity {
        return None;
    }
    let uid = sys::current_uid();
    let mut dir = std::os::fd::OwnedFd::from(root);
    for part in ["attachments", thread, "generated"] {
        dir = runtime_dir::open_verified_subdir(dir.as_fd(), part, uid, Some(0o700))?;
    }
    runtime_dir::create_private_file_at(dir.as_fd(), &format!("{id}.png"), thumbnail, true).ok()
}

pub(crate) fn read(state: &Path, thread: &str, id: &str, digest: &[u8]) -> Option<String> {
    if !is_plain_thread_id(thread) || !is_plain_attachment_id(id) {
        return None;
    }
    let relative = state
        .strip_prefix("/")
        .ok()?
        .join("attachments")
        .join(thread)
        .join("generated")
        .join(format!("{id}.png"));
    let limit = MAX_THUMBNAIL_PNG_BYTES as u64;
    let (file, _) = open_regular_beneath_nofollow(Path::new("/"), &relative, Some(limit)).ok()?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX_THUMBNAIL_PNG_BYTES && Sha256::digest(&bytes).as_slice() == digest)
        .then(|| encode_base64(&bytes))
}
