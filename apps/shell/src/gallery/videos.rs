// SPDX-License-Identifier: MIT
//! Replies that embed recordings, with and without a still.

use base64::Engine as _;
use crowbar_protocol::lever::{VideoStill, VideoWire};

use super::fixtures::{HOME, act, drawing, resumed, turn};
use crate::agent::types::{ActState, ImageLaunch, ResumedThread, TurnState, VideoCard};

struct Recording {
    path: &'static str,
    still: Option<(&'static str, u32, u32)>,
    launch: ImageLaunch,
}

const fn recording(path: &'static str, still: Option<(&'static str, u32, u32)>) -> Recording {
    Recording {
        path,
        still,
        launch: ImageLaunch::Ready,
    }
}

/// A reply with each of `recordings` where `answer` embeds it.
fn thread(asked: &str, answer: &str, recordings: &[Recording]) -> ResumedThread {
    let mut recorded = turn(1, asked, answer, TurnState::Done, (96, 24));
    recorded.acts = vec![act(
        "record",
        "command",
        "lab/void/desktop_check.py --only drawer --record",
        ActState::Done,
        None,
    )];
    recorded.acts[0].at = Some(0);
    recorded.videos = crowbar_protocol::video_embed::video_embeds(answer)
        .into_iter()
        .zip(recordings)
        .enumerate()
        .map(|(index, (embed, recording))| {
            assert_eq!(embed.path, recording.path);
            VideoCard {
                launch: recording.launch,
                ..VideoWire {
                    id: format!("video-{index}"),
                    at: embed.range.start as u64,
                    name: embed.file_name().to_owned(),
                    picture: None,
                    still: recording.still.map(|(kind, width, height)| VideoStill {
                        width,
                        height,
                        png_base64: base64::engine::general_purpose::STANDARD.encode(drawing(kind, 0, width, height)),
                    }),
                }
                .into()
            }
        })
        .collect();
    resumed("t-recording", "Record the drawer check", HOME, vec![recorded])
}

pub(super) fn one() -> ResumedThread {
    thread(
        "Record the drawer opening and closing.",
        "The drawer opens in one step and the message box keeps the keyboard.\n\n\
         ![The drawer check](/home/alex/captures/drawer-check.webm)\n\n\
         The recording runs for 12 seconds. The drawer closes with Escape near the end.",
        &[recording(
            "/home/alex/captures/drawer-check.webm",
            Some(("window", 640, 360)),
        )],
    )
}

pub(super) fn no_still() -> ResumedThread {
    thread(
        "Record the drawer at both sizes.",
        "Two recordings:\n\n\
         1. The wide window\n   \
            ![Wide](/home/alex/captures/wide.mkv)\n\
         2. The narrow drawer\n   \
            ![Narrow](/home/alex/captures/narrow.mp4)\n\n\
         Both close with Escape.",
        &[
            recording("/home/alex/captures/wide.mkv", None),
            recording("/home/alex/captures/narrow.mp4", Some(("dusk", 360, 640))),
        ],
    )
}

pub(super) fn long_name() -> ResumedThread {
    const NARROW: &str = "/home/alex/captures/drawer-check-narrow-window-dark-theme-large-text-second-attempt.webm";
    const WIDE: &str = "/home/alex/captures/drawer-check-wide-window-light-theme-default-text-first-attempt.webm";
    thread(
        "Record the drawer in both themes.",
        &format!("Dark, in the narrow window:\n\n![Dark]({NARROW})\n\nLight, in the wide window:\n\n![Light]({WIDE})"),
        &[recording(NARROW, Some(("window", 640, 400))), recording(WIDE, None)],
    )
}

pub(super) fn failed() -> ResumedThread {
    thread(
        "Record the drawer before and after the change.",
        "Before:\n\n![Before](/home/alex/captures/before.webm)\n\n\
         After:\n\n![After](/home/alex/captures/after.webm)\n\n\
         The list no longer jumps.",
        &[
            Recording {
                launch: ImageLaunch::Missing,
                ..recording("/home/alex/captures/before.webm", Some(("window", 640, 360)))
            },
            Recording {
                launch: ImageLaunch::Changed,
                ..recording("/home/alex/captures/after.webm", None)
            },
        ],
    )
}
