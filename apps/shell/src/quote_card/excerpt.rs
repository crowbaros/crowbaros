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

pub(super) fn block(excerpt: &Excerpt, lines: usize, width: f32, p: Palette, window: &Window) -> Div {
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
        Some(place) => {
            let fit = Fit {
                ground: tokens::block_fill(p),
                size: px(tokens::SMALL),
                width: width - 20.,
                lines,
            };
            quoted.child(fitted(place, &excerpt.text, excerpt.code, fit, p, window))
        }
        None => quoted.child(excerpt.text.clone()),
    }
}

/// Where a thread quote's excerpt is drawn: on `ground`, in text of
/// `size`, in at most `lines` lines of `width`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fit {
    pub(crate) ground: u32,
    pub(crate) size: Pixels,
    pub(crate) width: f32,
    pub(crate) lines: usize,
}

/// A thread quote's `words` between the dimmed text around them, set in
/// the mono face when they are code, shortened as [`fit_words`] says.
pub(crate) fn fitted(place: &QuotePlace, words: &str, code: bool, fit: Fit, p: Palette, window: &Window) -> StyledText {
    let shown = fit_words(place, words, code, fit, p, window);
    let (face, words_face) = faces(code, p);
    let (text, runs) = excerpt(place, &shown, p, fit.ground, face, words_face);
    StyledText::new(text).with_runs(runs)
}

/// What a card shows of `words` so that they and the text around them
/// wrap within `fit`: all of them when they fit, and otherwise their start
/// and their end with an ellipsis between, so the text after them stays
/// in view.
pub(crate) fn fit_words(place: &QuotePlace, words: &str, code: bool, fit: Fit, p: Palette, window: &Window) -> String {
    let (face, words_face) = faces(code, p);
    shorten(words, |shown| {
        let (text, runs) = excerpt(place, shown, p, fit.ground, face.clone(), words_face.clone());
        window
            .text_system()
            .shape_text(text.into(), fit.size, &runs, Some(px(fit.width.max(1.))), None)
            .map_or(true, |laid| {
                laid.iter().map(|line| line.wrap_boundaries.len() + 1).sum::<usize>() <= fit.lines
            })
    })
}

/// `words` whole when `fits` takes them, or else as much of their start
/// and end, with an ellipsis between, as it takes, and never less than
/// their first and last character.
pub(crate) fn shorten(words: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(words) {
        return words.to_string();
    }
    let chars: Vec<char> = words.chars().collect();
    let cut = |kept: usize| {
        let head: String = chars[..kept.div_ceil(2)].iter().collect();
        let tail: String = chars[chars.len() - kept / 2..].iter().collect();
        format!("{}…{}", head.trim_end(), tail.trim_start())
    };
    let (mut low, mut high) = (chars.len().min(2), chars.len().saturating_sub(1));
    if low >= high || !fits(&cut(low)) {
        return cut(low.min(high));
    }
    while low < high {
        let middle = (low + high).div_ceil(2);
        if fits(&cut(middle)) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    cut(low)
}

fn faces(code: bool, p: Palette) -> (Font, Font) {
    let face = literal_font(p.interface);
    let words_face = if code { literal_font(p.mono) } else { face.clone() };
    (face, words_face)
}

fn excerpt(
    place: &QuotePlace,
    words: &str,
    p: Palette,
    ground: u32,
    face: Font,
    words_face: Font,
) -> (String, Vec<TextRun>) {
    let (fill, ink) = tokens::quote_mark(p, ground, p.text);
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
        (words.len(), run(words.len(), &words_face, ink, Some(rgb(fill).into()))),
        (after.len(), run(after.len(), &face, p.muted, None)),
    ]
    .into_iter()
    .filter(|(len, _)| *len > 0)
    .map(|(_, run)| run)
    .collect();
    (format!("{before}{words}{after}"), runs)
}

/// `runs`, styled for words that are already laid out on `ground`, cut
/// where `words` begin and end: the text around them dimmed and the words
/// marked.
pub(crate) fn around_runs(runs: Vec<TextRun>, words: std::ops::Range<usize>, ground: u32, p: Palette) -> Vec<TextRun> {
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
                    let base = piece.background_color.map_or(ground, hsla_rgb);
                    let (fill, ink) = tokens::quote_mark(p, base, hsla_rgb(piece.color));
                    piece.background_color = Some(rgb(fill).into());
                    piece.color = rgb(ink).into();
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

fn hsla_rgb(color: Hsla) -> u32 {
    let rgba = color.to_rgb();
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
}

#[cfg(test)]
mod tests {
    use gpui::{Font, rgb};
    use proptest::prelude::*;

    use super::{around_runs, excerpt, shorten};

    proptest! {
        #[test]
        fn shortened_words_keep_their_start_and_end_and_fit(words in "[a-zé😀 ]{1,80}", room in 0usize..90) {
            let fits = |shown: &str| shown.chars().count() <= room;
            let shown = shorten(&words, fits);
            if fits(&words) {
                prop_assert_eq!(&shown, &words);
            } else {
                let (first, last) = (words.chars().next().unwrap(), words.chars().last().unwrap());
                prop_assert!(shown.contains('…'));
                prop_assert!(first.is_whitespace() || shown.starts_with(first), "{shown:?}");
                prop_assert!(last.is_whitespace() || shown.ends_with(last), "{shown:?}");
                prop_assert!(fits(&shown) || shown.chars().count() <= 3 || room < 3, "{shown:?} in {room}");
                prop_assert!(shown.chars().count() <= words.chars().count() + 1);
            }
        }
    }
    use crate::{agent::quote_place::QuotePlace, theme::Palette, tokens};

    #[test]
    fn the_words_are_marked_between_the_dimmed_text_around_them() {
        let p = Palette::from_colors(&crowbar_theme::ThemeColors::studio_neutral());
        let ground = tokens::block_fill(p);
        let text = format!("{} the second option and wait.", "w".repeat(40));
        let start = text.find("the second option").unwrap();
        let place = QuotePlace::record(&text, start..start + 17, "t-1", None, "").unwrap();
        let (shown, runs) = excerpt(&place, "the second option", p, ground, Font::default(), Font::default());
        assert_eq!(shown, format!("…{} the second option and wait.", "w".repeat(31)));
        let lengths: Vec<usize> = runs.iter().map(|run| run.len).collect();
        assert_eq!(lengths, [place.shown_before().len(), 17, " and wait.".len()]);
        assert_eq!(lengths.iter().sum::<usize>(), shown.len());
        let (before, words, after) = (&runs[0], &runs[1], &runs[2]);
        let (fill, ink) = tokens::quote_mark(p, ground, p.text);
        assert_eq!(before.color, rgb(p.muted).into());
        assert_eq!(after.color, rgb(p.muted).into());
        assert_eq!(words.color, rgb(ink).into());
        assert!(before.background_color.is_none() && after.background_color.is_none());
        assert_eq!(words.background_color, Some(rgb(fill).into()));

        let plain = vec![gpui::TextRun {
            len: shown.len(),
            font: Font::default(),
            color: rgb(p.text).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
        let at = place.shown_before().len();
        let laid = around_runs(plain, at..at + 17, ground, p);
        assert_eq!(laid.len(), 3);
        assert_eq!(laid[1].background_color, Some(rgb(fill).into()));
        assert_eq!(laid[1].color, rgb(ink).into());
        assert_eq!(laid[2].color, rgb(p.muted).into());
    }
}
