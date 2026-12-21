// SPDX-License-Identifier: MIT
//! What a quote's card shows of the quoted words.

use gpui::{prelude::*, *};

use super::fit::{self, EXCERPT_INSET};
use crate::{agent::QuoteSource, theme::Palette, tokens};

/// The quoted words a card shows above its comment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Excerpt {
    pub(crate) text: String,
}

impl Excerpt {
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

/// Compact preview of a quoted excerpt: collapses blank runs and trims to `max_chars`.
pub(crate) fn preview_snippet(text: &str, max_chars: usize) -> String {
    quote_preview(text, None, max_chars)
}

/// A preview of quoted words in at most `max_chars`: a native document's
/// own lines kept on one line, and other text with its blank runs folded.
pub(crate) fn quote_preview(text: &str, source: Option<&QuoteSource>, max_chars: usize) -> String {
    let native = source.filter(|s| s.is_native_document());
    let compact = match native {
        Some(s) if s.app_id.as_deref() == Some("com.crowbaros.Files") => text.replace('\n', " · "),
        Some(_) => text.replace(['\r', '\n'], " "),
        None => text.split_whitespace().collect::<Vec<_>>().join(" "),
    };
    if compact.chars().nth(max_chars).is_none() {
        return compact;
    }
    let head: String = compact.chars().take(max_chars.saturating_sub(1)).collect();
    let head = if native.is_some() { &head } else { head.trim_end() };
    format!("{head}…")
}

pub(super) fn block(excerpt: &Excerpt, lines: usize, p: Palette) -> Div {
    div()
        .w_full()
        .pl(px(10.))
        .pr(px(8.))
        .py(px(EXCERPT_INSET))
        .border_l_2()
        .border_color(rgb(tokens::accent_ink(p)))
        .rounded_r(px(tokens::RADIUS_S))
        .bg(rgb(tokens::block_fill(p)))
        .text_size(p.interface.px(tokens::SMALL))
        .line_height(fit::excerpt_line(p))
        .text_color(rgb(p.muted))
        .line_clamp(lines)
        .text_ellipsis()
        .child(excerpt.text.clone())
}
