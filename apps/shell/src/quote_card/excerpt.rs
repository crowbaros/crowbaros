// SPDX-License-Identifier: MIT
//! What a quote's card shows of the quoted words. A quote from a thread
//! shows its words marked between the dimmed text around them in their
//! message, so the person sees all the Agent is told of the passage.

use gpui::{prelude::*, *};

use super::fit::{EXCERPT_INSET, EXCERPT_LINE};
use crate::{
    agent::{QuoteSource, quote_place::QuotePlace},
    theme::{Palette, literal_font},
    tokens,
};

/// The quoted words a card shows above its comment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Excerpt {
    pub(crate) text: String,
    /// Where in a thread the words were quoted, when they were.
    pub(crate) place: Option<QuotePlace>,
    pub(crate) code: bool,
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
    let quoted = div()
        .w_full()
        .pl(px(10.))
        .pr(px(8.))
        .py(px(EXCERPT_INSET))
        .border_l_2()
        .border_color(rgb(tokens::accent_ink(p)))
        .rounded_r(px(tokens::RADIUS_S))
        .bg(rgb(tokens::block_fill(p)))
        .text_size(px(tokens::SMALL))
        .line_height(px(EXCERPT_LINE))
        .text_color(rgb(p.muted))
        .line_clamp(lines)
        .text_ellipsis();
    match &excerpt.place {
        Some(place) => quoted.child(words(place, &excerpt.text, excerpt.code, p)),
        None => quoted.child(excerpt.text.clone()),
    }
}

/// A thread quote's `words` between the dimmed text around them, set in
/// the mono face when they are code.
pub(crate) fn words(place: &QuotePlace, words: &str, code: bool, p: Palette) -> StyledText {
    let face = literal_font(p.interface);
    let words_face = if code { literal_font(p.mono) } else { face.clone() };
    let (text, runs) = excerpt(place, words, p, face, words_face);
    StyledText::new(text).with_runs(runs)
}

fn excerpt(place: &QuotePlace, words: &str, p: Palette, face: Font, words_face: Font) -> (String, Vec<TextRun>) {
    let before = place.shown_before();
    let after = place.shown_after();
    let run = |len: usize, font: &Font, color: u32, background_color: Option<Hsla>| TextRun {
        len,
        font: font.clone(),
        color: rgb(color).into(),
        background_color,
        underline: None,
        strikethrough: None,
    };
    let runs = [
        (before.len(), run(before.len(), &face, p.muted, None)),
        (
            words.len(),
            run(words.len(), &words_face, p.text, Some(tokens::selection_fill(p))),
        ),
        (after.len(), run(after.len(), &face, p.muted, None)),
    ]
    .into_iter()
    .filter(|(len, _)| *len > 0)
    .map(|(_, run)| run)
    .collect();
    (format!("{before}{words}{after}"), runs)
}

/// `runs`, styled for words that are already laid out, cut where `words`
/// begin and end: the text around them dimmed and the words marked.
pub(crate) fn around_runs(runs: Vec<TextRun>, words: std::ops::Range<usize>, p: Palette) -> Vec<TextRun> {
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut at = 0;
    for run in runs {
        let end = at + run.len;
        let mut start = at;
        for cut in [words.start, words.end, end] {
            if start < cut && cut <= end {
                let mut piece = run.clone();
                piece.len = cut - start;
                if words.contains(&start) {
                    piece.background_color = piece.background_color.or(Some(tokens::selection_fill(p)));
                } else {
                    piece.color = rgb(p.muted).into();
                }
                out.push(piece);
                start = cut;
            }
        }
        at = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use gpui::{Font, rgb};

    use super::{around_runs, excerpt};
    use crate::{agent::quote_place::QuotePlace, theme::Palette, tokens};

    #[test]
    fn the_words_are_marked_between_the_dimmed_text_around_them() {
        let p = Palette::from_colors(&crowbar_theme::ThemeColors::studio_neutral());
        let text = format!("{} the second option and wait.", "w".repeat(40));
        let start = text.find("the second option").unwrap();
        let place = QuotePlace::record(&text, start..start + 17, "t-1", None, "").unwrap();
        let (shown, runs) = excerpt(&place, "the second option", p, Font::default(), Font::default());
        assert_eq!(shown, format!("…{} the second option and wait.", "w".repeat(31)));
        let lengths: Vec<usize> = runs.iter().map(|run| run.len).collect();
        assert_eq!(lengths, [place.shown_before().len(), 17, " and wait.".len()]);
        assert_eq!(lengths.iter().sum::<usize>(), shown.len());
        let (before, words, after) = (&runs[0], &runs[1], &runs[2]);
        assert_eq!(before.color, rgb(p.muted).into());
        assert_eq!(after.color, rgb(p.muted).into());
        assert_eq!(words.color, rgb(p.text).into());
        assert!(before.background_color.is_none() && after.background_color.is_none());
        assert_eq!(words.background_color, Some(tokens::selection_fill(p)));

        let laid = around_runs(runs, place.shown_before().len()..place.shown_before().len() + 17, p);
        assert_eq!(laid.len(), 3);
        assert_eq!(laid[1].background_color, Some(tokens::selection_fill(p)));
        assert_eq!(laid[2].color, rgb(p.muted).into());
    }
}
