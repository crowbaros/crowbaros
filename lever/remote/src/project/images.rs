// SPDX-License-Identifier: MIT

use super::{local, wire};
use base64::{Engine, engine::general_purpose::STANDARD};
use crowbar_protocol::remote::Cursor;

pub(crate) enum Image {
    Ready(wire::Reply),
    Fetch(Box<local::ClientRequest>),
}

enum Source<'a> {
    Sent(&'a str),
    Preview(&'a str),
}

fn records(turn: &local::TurnWire) -> impl Iterator<Item = (String, Source<'_>)> {
    let number = turn.turn;
    let sent = turn
        .images
        .iter()
        .chain(turn.steered.iter().flat_map(|s| &s.images))
        .chain(turn.queued.iter().flat_map(|q| &q.images))
        .filter(|i| valid_id(&i.id))
        .map(move |i| (sent_id(number, &i.id), Source::Sent(i.id.as_str())));
    let acts = turn
        .acts
        .iter()
        .chain(turn.subagents.iter().flat_map(|child| &child.acts));
    let previews = acts.flat_map(move |act| {
        let generated = act
            .generated_image
            .iter()
            .filter(|i| valid_id(&i.id) && !i.thumbnail_base64.is_empty())
            .map(move |i| {
                (
                    format!("{number}:generated:{}", i.id),
                    Source::Preview(i.thumbnail_base64.as_str()),
                )
            });
        let viewed = act
            .viewed_images
            .iter()
            .filter(|i| valid_id(&i.id) && !i.thumbnail_base64.is_empty())
            .map(move |i| {
                (
                    format!("{number}:viewed:{}", i.id),
                    Source::Preview(i.thumbnail_base64.as_str()),
                )
            });
        generated.chain(viewed)
    });
    sent.chain(previews)
}

pub(super) fn ids(turn: &local::TurnWire) -> Vec<String> {
    records(turn).map(|(id, _)| id).collect()
}

pub(super) fn sent_id(turn: u64, id: &str) -> String {
    format!("{turn}:sent:{id}")
}

pub(super) fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) fn image_turn(id: &str) -> Option<u64> {
    let (number, tail) = id.split_once(':')?;
    let (kind, key) = tail.split_once(':')?;
    let value = number.parse::<u64>().ok()?;
    (value > 0
        && value < i64::MAX as u64
        && value.to_string() == number
        && matches!(kind, "sent" | "generated" | "viewed")
        && valid_id(key))
    .then_some(value)
}

fn unavailable() -> wire::Reply {
    wire::Reply::Error {
        message: "This image is unavailable.".into(),
    }
}

fn png(cursor: Cursor, data_base64: String, limit: usize) -> wire::Reply {
    if data_base64.len() <= limit.div_ceil(3) * 4
        && STANDARD
            .decode(&data_base64)
            .is_ok_and(|data| data.len() <= limit && data.starts_with(b"\x89PNG\r\n\x1a\n"))
    {
        wire::Reply::Image {
            cursor,
            mime_type: "image/png".into(),
            data_base64,
        }
    } else {
        unavailable()
    }
}

pub(crate) fn image(thread: &str, id: &str, turns: &[local::TurnWire], cursor: Cursor) -> Image {
    let Some(number) = image_turn(id) else {
        return Image::Ready(unavailable());
    };
    let entry = turns
        .iter()
        .find(|t| t.turn == number)
        .and_then(|record| records(record).find(|(candidate, _)| candidate == id));
    match entry {
        Some((_, Source::Sent(key))) => Image::Fetch(Box::new(local::ClientRequest::ReadAttachment {
            thread: thread.to_owned(),
            id: key.to_owned(),
        })),
        Some((_, Source::Preview(data))) => Image::Ready(png(cursor, data.to_owned(), local::MAX_THUMBNAIL_PNG_BYTES)),
        None => Image::Ready(unavailable()),
    }
}

pub(crate) fn image_reply(id: &str, reply: local::Reply, cursor: Cursor) -> wire::Reply {
    match reply {
        local::Reply::Attachment {
            id: key,
            mime_type,
            data_base64,
            ..
        } if id.split_once(":sent:").is_some_and(|(_, wanted)| wanted == key) && mime_type == "image/png" => {
            png(cursor, data_base64, local::MAX_ATTACHMENT_PNG_BYTES)
        }
        _ => unavailable(),
    }
}
