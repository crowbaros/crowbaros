// SPDX-License-Identifier: MIT
use super::reading::scroll_by_key;
use super::review_gate::Sheet;
use crowbar_protocol::lever::ProjectScriptRun;
use gpui::{Pixels, ScrollHandle, px};
use std::sync::Arc;

type Part = fn(&ProjectScriptRun) -> (&str, bool, u64);

const STREAMS: [Part; 2] = [
    |run| (&run.stdout, run.stdout_truncated, run.stdout_omitted_bytes),
    |run| (&run.stderr, run.stderr_truncated, run.stderr_omitted_bytes),
];

#[derive(Default)]
struct Stream {
    scroll: ScrollHandle,
    shown: Option<Arc<ProjectScriptRun>>,
}

#[derive(Clone, PartialEq)]
pub(super) struct Place {
    pub(super) sheet: Sheet,
    pub(super) diagnostic: Option<String>,
}

#[derive(Default)]
pub(super) struct RunOutput {
    run: Option<u64>,
    fitted: Option<(Place, Pixels)>,
    streams: [Stream; 2],
}

pub(super) struct Shown<'a> {
    pub(super) scroll: &'a ScrollHandle,
    pub(super) text: &'a str,
    pub(super) truncated: bool,
    pub(super) omitted: u64,
}

pub(super) fn at_end(scroll: &ScrollHandle) -> bool {
    scroll.max_offset().y + scroll.offset().y < px(1.)
}

pub(super) fn stay_at_end(scroll: &ScrollHandle) -> bool {
    let stays = at_end(scroll);
    if stays {
        scroll.scroll_to_bottom();
    }
    stays
}

impl RunOutput {
    pub(super) fn follow(&mut self, key: u64, run: &Arc<ProjectScriptRun>) {
        if self.run != Some(key) {
            *self = Self {
                run: Some(key),
                ..Self::default()
            };
        }
        for (stream, part) in self.streams.iter_mut().zip(STREAMS) {
            let goes_on = |shown: &Arc<ProjectScriptRun>| part(run).0.starts_with(part(shown).0);
            if stay_at_end(&stream.scroll) || stream.shown.as_ref().is_none_or(goes_on) {
                stream.shown = Some(run.clone());
            }
        }
    }

    pub(super) fn height(&self, place: &Place, most: Pixels) -> Pixels {
        match &self.fitted {
            Some((fitted, height)) if fitted == place => most.min(*height),
            _ => most,
        }
    }

    pub(super) fn fit(&mut self, place: Place, height: Pixels) {
        self.fitted = Some((place, height));
    }

    pub(super) fn shown(&self) -> [Option<Shown<'_>>; 2] {
        let mut parts = self.streams.iter().zip(STREAMS).map(|(stream, part)| {
            let (text, truncated, omitted) = part(stream.shown.as_ref()?);
            Some(Shown {
                scroll: &stream.scroll,
                text,
                truncated,
                omitted,
            })
        });
        std::array::from_fn(|_| parts.next().flatten())
    }

    pub(super) fn scroll_by_key(&self, card: &ScrollHandle, key: &str, line: Pixels) -> bool {
        let last = self
            .streams
            .iter()
            .map(|stream| &stream.scroll)
            .rfind(|scroll| scroll.max_offset().y > px(0.));
        let moves = |scroll: &ScrollHandle| {
            let before = scroll.offset();
            scroll_by_key(scroll, key, line) && scroll.offset() != before
        };
        let scrolls = match key {
            "pageup" | "home" => [last, Some(card)],
            "pagedown" | "end" => [Some(card), last],
            _ => return false,
        };
        for scroll in scrolls.into_iter().flatten() {
            if moves(scroll) && key != "end" {
                break;
            }
        }
        true
    }
}
