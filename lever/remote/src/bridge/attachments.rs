// SPDX-License-Identifier: MIT

use super::{
    ClientRequest as Local, Reply as Received, lever,
    projects::refused,
    requests::accepted,
    side::{Side, ask, error},
    wire::Reply,
};
use crate::uploads::Claim;
use std::{io, path::Path};

const UNREADABLE: &str = "The computer could not read these attachments. Attach them again.";
const UNSAVED: &str = "Lever could not save this message. Attach the files again, then send it.";

pub(super) fn send(side: &Side, mut request: Local, mut files: Claim, home: &Path) -> io::Result<Reply> {
    let Local::Send { images, documents, .. } = &mut request else {
        return Ok(error(UNREADABLE));
    };
    let Ok(attached) = files.files() else {
        return Ok(error(UNREADABLE));
    };
    (*images, *documents) = attached;
    let mut socket = side.connect(side.deadline)?;
    files.sending();
    let reply = ask(&mut socket, request, side.deadline)?;
    let private = match &reply {
        Received::Error { code, message, .. } | Received::ThreadRefused { code, message, .. } => {
            files.names_folder(message) || *code == lever::ErrorCode::StorageError && message.contains('/')
        }
        _ => false,
    };
    files.answered();
    Ok(match reply {
        _ if private => error(UNSAVED),
        Received::Sent { .. } | Received::Queued { .. } => accepted(reply),
        other => refused(other, home),
    })
}
