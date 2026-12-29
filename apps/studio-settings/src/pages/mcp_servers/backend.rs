// SPDX-License-Identifier: MIT

use crowbar_ipc::{
    frames::{FramedStream, LARGE_MAX_FRAME, VERSION_1},
    secret::Secret,
};
use crowbar_protocol::lever::{ClientRequest, Reply, default_person_socket_path, read_reply};
use std::{
    io::Cursor,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) type Backend = Arc<dyn Fn(&ClientRequest) -> Result<Reply, String> + Send + Sync>;

pub(crate) fn request(request: &ClientRequest) -> Result<Reply, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut stream = FramedStream::connect_before(&default_person_socket_path(), LARGE_MAX_FRAME, deadline)
        .map_err(|_| "Could not connect to Lever. Start Lever and refresh this page.")?;
    stream
        .handshake_before(VERSION_1, deadline)
        .map_err(|_| "Could not reach Lever. Refresh this page and try again.")?;
    let mut frame = Secret::zeroed(512 * 1024);
    let mut writer = Cursor::new(frame.as_mut_slice());
    serde_json::to_writer(&mut writer, request).map_err(|_| "Shorten the server settings and try again.")?;
    let size = writer.position() as usize;
    stream
        .write_secret_frame_before(&frame.as_bytes()[..size], deadline)
        .map_err(|_| "Could not send the request. Check that Lever is running.")?;
    drop(frame);
    let reply = read_reply(&mut stream, |stream| stream.read_frame_before(deadline), |_, _| Ok(()))
        .map_err(|_| "Lever did not answer. Refresh this page to see what was saved.")?;
    match reply {
        Reply::Error { message, .. } => Err(message),
        _ => Ok(reply),
    }
}
