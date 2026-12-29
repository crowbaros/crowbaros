// SPDX-License-Identifier: MIT

use super::{
    ClientRequest as Local, Reply as Received, io, lever, project,
    side::{error, refusal},
    wire,
};
use lever::{ChangeDetail, ChangedFile};
use wire::{FileDiff, ReadDiff, Reply};

/// The page this names, or the reply that refuses it.
pub(super) fn diff(
    read: &ReadDiff,
    mut ask: impl FnMut(Local) -> io::Result<Received>,
) -> io::Result<Result<FileDiff, Reply>> {
    let files = match recorded(read, None, &mut ask, |files, _| files)? {
        Ok(files) => files,
        Err(refused) => return Ok(Err(refused)),
    };
    let listed = files.get(read.file as usize).filter(|file| file.path == read.path);
    let Some(file) = listed else {
        return Ok(Err(error("This file is not in these changes.")));
    };
    Ok(match file.detail {
        ChangeDetail::Binary => Ok(FileDiff::Binary {}),
        ChangeDetail::Unavailable => Ok(FileDiff::Unavailable {}),
        ChangeDetail::Text => match recorded(read, Some(read.file), &mut ask, |_, diff| diff)? {
            Ok(stored) => project::diff(&stored, read.offset)
                .ok_or_else(|| error("Expected offset to be within the diff and at the start of a character.")),
            Err(refused) => Err(refused),
        },
    })
}

fn recorded<T>(
    read: &ReadDiff,
    wanted: Option<u32>,
    ask: &mut impl FnMut(Local) -> io::Result<Received>,
    part: fn(Option<Vec<ChangedFile>>, Option<String>) -> Option<T>,
) -> io::Result<Result<T, Reply>> {
    let reply = ask(Local::ReadChanges {
        thread: read.thread.clone(),
        turn: read.turn.0,
        file: wanted,
    })?;
    Ok(match reply {
        Received::Changes {
            thread,
            turn,
            file,
            files,
            diff,
        } => part(files, diff)
            .filter(|_| thread == read.thread && turn == read.turn.0 && file == wanted)
            .ok_or_else(|| error("These changes are unavailable.")),
        reply => Err(refusal(reply)),
    })
}
