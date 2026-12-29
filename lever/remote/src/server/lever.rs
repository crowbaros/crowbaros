// SPDX-License-Identifier: MIT

use crate::{
    bridge::Bridge,
    uploads::{Refusal, Uploads},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use crowbar_protocol::remote::lever::{Reply, Request};
use std::{io, sync::Arc, time::Instant};

fn received(result: Result<(String, u32), Refusal>) -> Reply {
    match result {
        Ok((upload, received)) => Reply::Upload { upload, received },
        Err(message) => refused(message),
    }
}

fn refused(message: Refusal) -> Reply {
    Reply::Error {
        message: message.to_owned(),
    }
}

/// Answer what concerns a device's uploads here, and ask Lever for the rest.
pub(super) fn answer(uploads: &Arc<Uploads>, bridge: &Bridge, device: &str, request: Request) -> io::Result<Reply> {
    let now = Instant::now();
    Ok(match request {
        Request::BeginUpload { kind, name, bytes } => {
            received(uploads.begin(device, kind, &name, bytes, now).map(|id| (id, 0)))
        }
        Request::AppendUpload {
            upload,
            offset,
            data_base64,
        } => received(
            STANDARD
                .decode(data_base64)
                .map_err(|_| "This part of the file is not valid Base64.")
                .and_then(|data| uploads.append(device, &upload, offset, &data, now))
                .map(|received| (upload, received)),
        ),
        Request::CancelUpload { upload } => match uploads.cancel(device, &upload, now) {
            Ok(()) => Reply::Ok {},
            Err(message) => refused(message),
        },
        Request::Send { uploads: ref ids, .. } if !ids.is_empty() => match uploads.claim(device, ids, now) {
            Ok(files) => bridge.send(request, files)?,
            Err(message) => refused(message),
        },
        request => bridge.request(request)?,
    })
}
