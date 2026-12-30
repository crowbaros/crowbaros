// SPDX-License-Identifier: MIT

use super::{
    ClientRequest as Local, Reply as Received, project,
    side::{Side, answer, ask, error, refusal},
    wire::{MessagePart, Reply, SearchCursor, TurnId},
};
use crowbar_protocol::lever::{ForkThread, HistoryCursor, HistoryQuery, SendRetry};
use std::{
    io,
    time::{Duration, Instant},
};

const ANSWER_MARGIN: Duration = Duration::from_secs(1);

fn answer_by(side: &Side) -> Instant {
    side.deadline.checked_sub(ANSWER_MARGIN).unwrap_or(side.deadline)
}

fn timed_out<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(None),
        other => other.map(Some),
    }
}

pub(super) fn search(
    side: &Side,
    text: String,
    project: Option<String>,
    cursor: Option<SearchCursor>,
) -> io::Result<Reply> {
    let until = answer_by(side);
    let query = Local::SearchHistory(HistoryQuery {
        request: 1,
        text,
        project,
        cursor: cursor.map(|at| HistoryCursor {
            record: at.record.0,
            part: at.part,
        }),
    });
    let found = side
        .connect(until)
        .and_then(|mut socket| ask(&mut socket, query, until));
    Ok(match timed_out(found)? {
        Some(Received::HistoryResults { page: Some(page), .. }) => project::results(page),
        Some(Received::HistoryResults { page: None, .. }) | None => error("Could not search. Try again."),
        Some(other) => refusal(other),
    })
}

/// Asks once. Lever goes on with a delete it was sent after this connection has closed.
pub(super) fn delete(side: &Side, thread: String) -> io::Result<Reply> {
    let until = answer_by(side);
    let sent = side.connect(until).and_then(|mut socket| {
        socket.write_frame_before(
            &Local::Delete {
                thread: thread.clone(),
                reviewed_archive: false,
            },
            until,
        )?;
        Ok(socket)
    });
    let Some(mut socket) = timed_out(sent)? else {
        return Ok(error("Lever did not take the request. Try again."));
    };
    Ok(match timed_out(answer(&mut socket, until))? {
        Some(Received::Deleted { thread: gone, warning }) if gone == thread => Reply::Deleted { thread, warning },
        Some(other) => refusal(other),
        None => error("Lever is still deleting this thread."),
    })
}

pub(super) fn fork(thread: String, key: String, turn: TurnId, part: MessagePart, before: bool) -> Local {
    Local::ForkThread(ForkThread {
        thread,
        key,
        point: Some(project::point(turn, part)),
        before,
    })
}

pub(super) fn forked(reply: Received, source_in_copy: bool) -> Reply {
    match reply {
        Received::Forked { thread, origin, .. } => Reply::Forked {
            thread,
            left_copy: source_in_copy && origin.copy.is_none(),
        },
        other => refusal(other),
    }
}

pub(super) fn retry(mut send: Local, turn: TurnId, repeat: bool) -> Local {
    if let Local::Send { retry, .. } = &mut send {
        *retry = Some(SendRetry {
            turn: turn.0,
            repeat,
            at: None,
            move_to: None,
        });
    }
    send
}

#[cfg(test)]
mod tests;
