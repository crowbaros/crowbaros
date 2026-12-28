// SPDX-License-Identifier: MIT

use crowbar_ipc::{
    cgroup::{CgroupCaller, DEFAULT_LEVER_CGROUP_PATH, caller_for_peer_under},
    current_euid,
    frames::{FrameError, FramedStream},
    peer_cred,
    secret::wipe,
};
use crowbar_protocol::remote::control::{MAX_FRAME, Reply, Request, VERSION, socket_for_caller};
use std::{
    fs::{self, Permissions},
    io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::Path,
    time::{Duration, Instant},
};

const MAX_REQUEST: usize = 4096;
const IO_LIMIT: Duration = Duration::from_secs(2);

fn bind(path: &Path, uid: u32) -> io::Result<UnixListener> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    crowbar_fs::refuse_symlink_ancestors(directory)?;
    crowbar_fs::ensure_dir(directory, 0o700)?;
    let folder = directory.symlink_metadata()?;
    if !folder.is_dir() || folder.uid() != uid || folder.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if let Ok(previous) = path.symlink_metadata() {
        if !previous.file_type().is_socket() || previous.uid() != uid {
            return Err(io::ErrorKind::AddrInUse.into());
        }
        match FramedStream::connect_before(path, MAX_REQUEST, Instant::now() + IO_LIMIT) {
            Err(FrameError::Io(error)) if error.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(path)?,
            _ => return Err(io::ErrorKind::AddrInUse.into()),
        }
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub(super) fn serve(mut handle: impl FnMut(Request) -> Reply) -> io::Result<()> {
    let uid = current_euid();
    let listener = bind(&socket_for_caller(uid), uid)?;
    loop {
        let (stream, _) = listener.accept()?;
        let _ = answer(
            stream,
            uid,
            |socket, pid| caller_for_peer_under(socket, pid, DEFAULT_LEVER_CGROUP_PATH),
            &mut handle,
        );
    }
}

fn answer(
    stream: UnixStream,
    uid: u32,
    caller: impl FnOnce(&UnixStream, u32) -> io::Result<CgroupCaller>,
    handle: impl FnOnce(Request) -> Reply,
) -> io::Result<()> {
    let peer = peer_cred(&stream)?;
    if peer.uid != uid || caller(&stream, peer.pid)? != CgroupCaller::Other {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let deadline = Instant::now() + IO_LIMIT;
    let mut channel = FramedStream::from_stream(stream, MAX_REQUEST);
    channel.handshake_before(VERSION, deadline)?;
    let reply = handle(channel.read_frame_before(deadline)?);
    let mut bytes = serde_json::to_vec(&reply)?;
    let deadline = Instant::now() + IO_LIMIT;
    let result = if bytes.len() <= MAX_FRAME {
        channel.write_secret_frame_before(&bytes, deadline)
    } else {
        let error = Reply::Error {
            message: "The reply is too large. Revoke unused devices and try again.".into(),
        };
        channel.write_frame_before(&error, deadline)
    };
    wipe(&mut bytes);
    result.map_err(Into::into)
}

#[cfg(test)]
mod tests;
