// SPDX-License-Identifier: MIT

use super::{local, wire};

pub(crate) fn history(summary: &local::ThreadSummary) -> wire::ThreadHistory {
    wire::ThreadHistory {
        turns: u32::try_from(summary.turns).unwrap_or(u32::MAX),
        closing: summary.closing.is_some(),
        fork_of: summary.fork.as_ref().map(|fork| wire::ForkSource {
            thread: fork.thread.clone(),
            turn: wire::TurnId(fork.point.turn),
        }),
    }
}

fn found(item: local::HistoryMatch) -> Option<wire::SearchMatch> {
    let point = item.link.point?;
    Some(wire::SearchMatch {
        thread: item.link.thread,
        project: item.link.project,
        turn: wire::TurnId(point.turn),
        part: match point.message {
            local::ForkMessage::Message => wire::MessagePart::Message {},
            local::ForkMessage::Reply => wire::MessagePart::Reply {},
            local::ForkMessage::Steer(index) => wire::MessagePart::Steer { index },
        },
        offset: u32::try_from(item.link.position?.offset).ok()?,
        excerpt: item.excerpt,
    })
}

pub(crate) fn results(page: local::HistoryPage) -> wire::Reply {
    wire::Reply::SearchResults {
        matches: page.matches.into_iter().filter_map(found).collect(),
        next: page.next.map(|next| wire::SearchCursor {
            record: wire::SortKey(next.record),
            part: next.part,
        }),
    }
}

pub(crate) fn point(turn: wire::TurnId, part: wire::MessagePart) -> local::ForkPoint {
    local::ForkPoint {
        turn: turn.0,
        message: match part {
            wire::MessagePart::Message {} => local::ForkMessage::Message,
            wire::MessagePart::Reply {} => local::ForkMessage::Reply,
            wire::MessagePart::Steer { index } => local::ForkMessage::Steer(index),
        },
    }
}
