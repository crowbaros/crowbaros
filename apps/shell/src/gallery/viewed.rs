// SPDX-License-Identifier: MIT
//! Pictures the Agent looked at, and the answers Lever gives about them.

use std::sync::Arc;

use base64::Engine as _;
use crowbar_protocol::lever::{
    ReplyPicture, VideoWire, ViewedImageCopy, ViewedImageReply, ViewedImageRequest, ViewedImageWire,
};

use super::fixtures::{HOME, act, drawing, resumed, turn};
use crate::agent::types::{
    Act, ActState, ResumedThread, Subagent, SubagentMessage, SubagentState, TurnState, unix_now,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Larger {
    Kept,
    Removed,
    Unavailable,
}

struct Picture {
    id: &'static str,
    name: Option<&'static str>,
    drawing: (&'static str, u32),
    size: (u32, u32),
    larger: Larger,
    original: bool,
}

const fn kept(id: &'static str, name: &'static str, drawing: (&'static str, u32), size: (u32, u32)) -> Picture {
    Picture {
        id,
        name: Some(name),
        drawing,
        size,
        larger: Larger::Kept,
        original: true,
    }
}

const PICTURES: &[Picture] = &[
    kept("viewed-01", "settings-wide.png", ("window", 0), (1440, 900)),
    kept("viewed-02", "settings-narrow.png", ("window", 0), (720, 1280)),
    kept("viewed-03", "launch-times.png", ("chart", 0), (960, 640)),
    kept("viewed-04", "wallpaper-dusk.jpg", ("dusk", 0), (1600, 900)),
    kept("viewed-05", "wallpaper-dawn.jpg", ("dusk", 1), (1600, 900)),
    kept("viewed-06", "about.png", ("window", 1), (1280, 800)),
    kept("viewed-07", "memory.png", ("chart", 1), (960, 640)),
    kept("viewed-08", "icon-48.png", ("dusk", 2), (48, 48)),
    kept("viewed-09", "titlebar.png", ("chart", 0), (1200, 60)),
    Picture {
        name: None,
        original: false,
        ..kept("viewed-10", "", ("window", 2), (1024, 768))
    },
    kept("viewed-11", "network.png", ("window", 1), (1100, 720)),
    kept("viewed-12", "power.png", ("chart", 2), (960, 640)),
    kept("viewed-13", "lock-screen.webp", ("dusk", 2), (1920, 1080)),
    kept(
        "viewed-14",
        "display-arrangement-with-three-monitors-and-scale.png",
        ("window", 2),
        (1366, 768),
    ),
    kept("viewed-15", "storage.png", ("chart", 0), (800, 800)),
    Picture {
        original: false,
        ..kept("viewed-16", "settings-wide-before.png", ("window", 1), (1440, 900))
    },
    Picture {
        larger: Larger::Removed,
        ..kept("viewed-old", "settings-wide.png", ("window", 0), (1440, 900))
    },
    Picture {
        larger: Larger::Unavailable,
        original: false,
        ..kept("viewed-lost", "launch-times.png", ("chart", 0), (960, 640))
    },
];

/// The longest edge of the larger copies, enough for the widest gallery.
const COPY_EDGE: u32 = 960;

fn picture(id: &str) -> Option<&'static Picture> {
    PICTURES.iter().find(|picture| picture.id == id)
}

fn png(picture: &Picture, edge: u32) -> String {
    let (width, height) = picture.size;
    let longest = width.max(height);
    let scaled = |side: u32| {
        if longest <= edge {
            side
        } else {
            (side * edge / longest).max(1)
        }
    };
    let (kind, tint) = picture.drawing;
    base64::engine::general_purpose::STANDARD.encode(drawing(kind, tint, scaled(width), scaled(height)))
}

fn wire(id: &str) -> Option<Arc<ViewedImageWire>> {
    let picture = picture(id)?;
    Some(Arc::new(ViewedImageWire {
        original_id: None,
        id: picture.id.into(),
        name: picture.name.map(Into::into),
        width: picture.size.0,
        height: picture.size.1,
        thumbnail_base64: if picture.larger == Larger::Unavailable {
            String::new()
        } else {
            png(picture, crowbar_protocol::lever::THUMBNAIL_MAX_EDGE)
        },
    }))
}

pub(super) fn answer(request: ViewedImageRequest) -> ViewedImageReply {
    let picture = picture(&request.id);
    let copy = match picture {
        Some(picture) if picture.larger == Larger::Kept => ViewedImageCopy::Kept {
            width: picture.size.0,
            height: picture.size.1,
            data_base64: png(picture, COPY_EDGE),
        },
        Some(picture) if picture.larger == Larger::Removed => ViewedImageCopy::Removed,
        _ => ViewedImageCopy::Unavailable,
    };
    ViewedImageReply {
        thread: request.thread,
        id: request.id,
        copy,
        original: picture.is_some_and(|picture| picture.original),
    }
}

fn looked_at(number: usize, id: &str) -> Act {
    let name = picture(id).and_then(|picture| picture.name);
    let id_of_act = format!("look-{number:02}");
    Act {
        viewed_images: wire(id).into_iter().collect(),
        seq: u64::try_from(number).ok(),
        at: Some(0),
        ..match name {
            Some(name) => act(&id_of_act, "read", &format!("captures/{name}"), ActState::Done, None),
            None => act(&id_of_act, "tool", "browser · take_screenshot", ActState::Done, None),
        }
    }
}

fn thread(asked: &str, answer: &str, ids: &[&str]) -> ResumedThread {
    let mut looked = turn(1, asked, answer, TurnState::Done, (96, 24));
    looked.acts = ids.iter().enumerate().map(|(at, id)| looked_at(at + 1, id)).collect();
    resumed("t-captures", "Check the captures", HOME, vec![looked])
}

pub(super) fn reply() -> ResumedThread {
    let answer = "Launch times fell over the last week.\n\n![Launch times by day](captures/launch-times.png)\n\n\
                  I couldn’t compare memory use.\n\n![Memory use](captures/memory.png)\n\n\
                  ![Earlier results](https://example.org/results.png)";
    let mut thread = thread("How did this week’s builds compare?", answer, &["viewed-03"]);
    let turn = &mut thread.turns[0];
    let chart = turn.acts[0].viewed_images[0].as_ref().clone();
    turn.videos = crowbar_protocol::video_embed::media_embeds(answer)
        .into_iter()
        .zip([ReplyPicture::Kept(chart), ReplyPicture::Unavailable])
        .map(|(embed, picture)| {
            VideoWire {
                id: format!("picture-{}", embed.range.start),
                at: embed.range.start as u64,
                name: embed.file_name().to_owned(),
                still: None,
                picture: Some(picture),
            }
            .into()
        })
        .collect();
    thread
}

pub(super) fn one() -> ResumedThread {
    let mut thread = thread(
        "Does the settings window still look right?",
        "Yes. The page list, the preview and the footer line up, and nothing is cut off.",
        &["viewed-01"],
    );
    thread.turns[0].acts.insert(
        0,
        Act {
            at: Some(0),
            seq: Some(0),
            ..act(
                "take",
                "command",
                "lab/void/desktop_check.py --only appearance",
                ActState::Done,
                None,
            )
        },
    );
    thread
}

/// Sixteen pictures over seventeen looks: one twice, and one again after its
/// file had changed.
pub(super) fn many() -> ResumedThread {
    let mut ids: Vec<&str> = PICTURES[..15].iter().map(|picture| picture.id).collect();
    ids.insert(4, "viewed-01");
    ids.push("viewed-16");
    let mut thread = thread(
        "Look through the captures and say which ones changed.",
        "Two changed. The wide settings page has a new footer, and the launch times are lower than last week.",
        &ids,
    );
    if let Some(changed) = thread.turns[0].acts.last_mut()
        && let Some(image) = changed.viewed_images.first_mut()
    {
        changed.title = "captures/settings-wide.png".into();
        Arc::make_mut(image).name = Some("settings-wide.png".into());
    }
    thread
}

pub(super) fn removed() -> ResumedThread {
    thread(
        "What did the settings window look like last month?",
        "It had the same page list, with the preview above the theme tiles.",
        &["viewed-old", "viewed-lost"],
    )
}

pub(super) fn subagent() -> ResumedThread {
    let now = unix_now();
    let said = |role: &str, text: &str| SubagentMessage {
        role: role.into(),
        text: text.into(),
        seq: None,
        videos: Vec::new(),
    };
    let mut review = turn(
        1,
        "Check the settings window at each size.",
        "A subagent compared the captures. Every page fits, down to the narrowest window.",
        TurnState::Done,
        (131, 12),
    );
    let first = "The wide captures match. Now the narrow ones.";
    let mut acts: Vec<Act> = ["viewed-01", "viewed-06", "viewed-11", "viewed-02", "viewed-14"]
        .into_iter()
        .enumerate()
        .map(|(at, id)| looked_at(at + 1, id))
        .collect();
    for act in &mut acts[3..] {
        act.at = Some(first.len());
    }
    review.subagents = vec![Subagent {
        parent: None,
        controls: None,
        id: "sub-captures".into(),
        title: "Compare the captures".into(),
        state: SubagentState::Done,
        started: Some(now - 113),
        ended: Some(now - 72),
        at: None,
        seq: None,
        videos: Vec::new(),
        messages: vec![
            said(
                "prompt",
                "Compare each settings capture with the design and list what differs.",
            ),
            said("answer", first),
            said("answer", "Nothing is cut off at any size."),
        ],
        acts,
    }];
    resumed("t-captures", "Check the captures", HOME, vec![review])
}
