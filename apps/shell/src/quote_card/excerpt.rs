// SPDX-License-Identifier: MIT
//! What a quote's card shows of the quoted words. A quote from a thread
//! shows its words marked between the dimmed text around them in their
//! message, so the person sees all the Agent is told of the passage.

use gpui::{prelude::*, *};

use super::fit::{self, EXCERPT_INSET};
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
        .text_size(p.interface.px(tokens::SMALL))
        .line_height(fit::excerpt_line(p))
        .text_color(rgb(p.muted));
    match &excerpt.place {
        Some(place) => {
            let fit = Fit {
                ground: tokens::block_fill(p),
                size: p.interface.px(tokens::SMALL),
                width: width - 20.,
                lines,
            };
            quoted.child(fitted(place, &excerpt.text, excerpt.code, fit, p, window))
        }
        None => quoted.line_clamp(lines).text_ellipsis().child(excerpt.text.clone()),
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

/// What a thread quote's excerpt shows: the text before the words, the
/// words, and the text after them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    pub(crate) before: String,
    pub(crate) words: String,
    pub(crate) after: String,
}

/// A thread quote's `words` between the dimmed text around them, set in
/// the mono face when they are code, arranged by [`fit_excerpt`] to wrap
/// within `fit`. The element sets no clamp or ellipsis of its own, so what
/// it draws is what was fitted.
pub(crate) fn fitted(place: &QuotePlace, words: &str, code: bool, fit: Fit, p: Palette, window: &Window) -> StyledText {
    let shown = fit_excerpt(place, words, code, fit, p, window);
    let (face, words_face) = faces(code, p);
    let (text, runs) = excerpt(&shown, p, fit.ground, face, words_face);
    let styled = StyledText::new(text).with_runs(runs);
    #[cfg(test)]
    drawn::record(styled.layout().clone(), shown, fit.lines);
    styled
}

/// What an excerpt shows of `words` in `fit`, measured with the text
/// system in the fonts it is drawn in, as [`arrange`] decides.
pub(crate) fn fit_excerpt(place: &QuotePlace, words: &str, code: bool, fit: Fit, p: Palette, window: &Window) -> Shown {
    let (face, words_face) = faces(code, p);
    let room = ((fit.lines as f32 * fit.width.max(1.) / (0.2 * f32::from(fit.size).max(1.))).ceil() as usize)
        .saturating_add(1);
    arrange(place.shown_before(), words, place.shown_after(), room, |shown| {
        let (text, runs) = excerpt(shown, p, fit.ground, face.clone(), words_face.clone());
        window
            .text_system()
            .shape_text(text.into(), fit.size, &runs, Some(px(fit.width.max(1.))), None)
            .map_or(true, |laid| {
                laid.iter().map(|line| line.wrap_boundaries.len() + 1).sum::<usize>() <= fit.lines
            })
    })
}

struct Ends {
    head: Vec<char>,
    tail: Vec<char>,
    whole: bool,
}

impl Ends {
    fn of(words: &str, room: usize) -> Self {
        let room = room.max(1);
        let limit = room.saturating_mul(2).saturating_add(1);
        let start = folded(words.chars(), limit);
        if start.len() <= limit {
            return Self {
                head: start,
                tail: Vec::new(),
                whole: true,
            };
        }
        let mut tail = folded(words.chars().rev(), room);
        tail.truncate(room);
        tail.reverse();
        Self {
            head: start[..room].to_vec(),
            tail,
            whole: false,
        }
    }

    fn text(&self) -> String {
        self.head.iter().collect()
    }

    fn cut(&self, kept: usize) -> String {
        let back = if self.whole { &self.head } else { &self.tail };
        let head: String = self.head[..kept.div_ceil(2)].iter().collect();
        let tail: String = back[back.len() - kept / 2..].iter().collect();
        format!("{}…{}", head.trim_end(), tail.trim_start())
    }

    fn most(&self) -> usize {
        if self.whole {
            self.head.len().saturating_sub(2)
        } else {
            self.head.len() + self.tail.len()
        }
    }

    fn least(&self) -> String {
        if self.most() >= 2 { self.cut(2) } else { self.text() }
    }
}

fn folded(chars: impl Iterator<Item = char>, limit: usize) -> Vec<char> {
    let mut kept = Vec::new();
    let mut gap = false;
    for c in chars {
        if c.is_whitespace() {
            gap = !kept.is_empty();
            continue;
        }
        if gap {
            kept.push(' ');
            gap = false;
        }
        kept.push(c);
        if kept.len() > limit {
            break;
        }
    }
    kept
}

/// What an excerpt shows of `words` between `before` and `after`, as the
/// largest arrangement `fits` takes: the words whole; or else as much of
/// their start and end as fits, with an ellipsis between, when that is
/// shorter than the words, keeping at least one character of each; or else
/// their least form with the text around them giving way from its far
/// ends, down to an ellipsis for each side that had text, even when that
/// does not fit. `room` bounds how many characters could ever be shown, so
/// what is kept and shaped grows with `room` and not with the selection:
/// the words whole only up to `2 * room + 1` folded characters, and the text
/// around them. A run of whitespace before that limit is scanned in full,
/// without allocating.
pub(crate) fn arrange(before: String, words: &str, after: String, room: usize, fits: impl Fn(&Shown) -> bool) -> Shown {
    let ends = Ends::of(words, room);
    let shown = |before: &str, words: String, after: &str| Shown {
        before: before.to_string(),
        words,
        after: after.to_string(),
    };
    if ends.whole {
        let whole = shown(&before, ends.text(), &after);
        if fits(&whole) {
            return whole;
        }
    }
    let most = ends.most();
    if most >= 2 && fits(&shown(&before, ends.cut(2), &after)) {
        let (mut low, mut high) = (2, most);
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            if fits(&shown(&before, ends.cut(middle), &after)) {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        return shown(&before, ends.cut(low), &after);
    }
    let least = ends.least();
    let before_text: Vec<char> = before.strip_prefix('…').unwrap_or(&before).chars().collect();
    let after_text: Vec<char> = after.strip_suffix('…').unwrap_or(&after).chars().collect();
    let side = |kept: usize| {
        let before = match before_text.len() - kept.min(before_text.len()) {
            0 => before.clone(),
            cut => format!("…{}", before_text[cut..].iter().collect::<String>()),
        };
        let after = if kept >= after_text.len() {
            after.clone()
        } else {
            format!("{}…", after_text[..kept].iter().collect::<String>())
        };
        (before, after)
    };
    let widest = before_text.len().max(after_text.len());
    let (mut low, mut high) = (0, widest);
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        let (b, a) = side(middle);
        if fits(&shown(&b, least.clone(), &a)) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    let (b, a) = side(low);
    shown(&b, least, &a)
}

fn faces(code: bool, p: Palette) -> (Font, Font) {
    let face = literal_font(p.interface);
    let words_face = if code { literal_font(p.mono) } else { face.clone() };
    (face, words_face)
}

fn excerpt(shown: &Shown, p: Palette, ground: u32, face: Font, words_face: Font) -> (String, Vec<TextRun>) {
    let (fill, ink) = tokens::quote_mark(p, ground, p.text);
    let Shown { before, words, after } = shown;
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

#[cfg(test)]
pub(crate) mod drawn {
    use std::cell::RefCell;

    use gpui::TextLayout;

    pub(crate) use super::Shown;

    thread_local! {
        static DRAWN: RefCell<Vec<(TextLayout, Shown, usize)>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn record(layout: TextLayout, shown: Shown, lines: usize) {
        DRAWN.with(|drawn| drawn.borrow_mut().push((layout, shown, lines)));
    }

    /// Every thread quote excerpt drawn on this thread since the last call,
    /// with what was fitted and its line budget.
    pub(crate) fn take() -> Vec<(TextLayout, Shown, usize)> {
        DRAWN.with(|drawn| std::mem::take(&mut *drawn.borrow_mut()))
    }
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
                    let ink: Hsla = rgb(ink).into();
                    piece.background_color = Some(rgb(fill).into());
                    piece.color = ink;
                    if let Some(underline) = piece.underline.as_mut() {
                        underline.color = Some(ink);
                    }
                    if let Some(strike) = piece.strikethrough.as_mut() {
                        strike.color = Some(ink);
                    }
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

    use super::{Shown, around_runs, arrange, excerpt};
    use crate::{agent::quote_place::QuotePlace, theme::Palette, tokens};

    fn folded(words: &str) -> String {
        words.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn total(shown: &Shown) -> usize {
        shown.before.chars().count() + shown.words.chars().count() + shown.after.chars().count()
    }

    fn least_form(words: &str) -> String {
        let words: Vec<char> = folded(words).chars().collect();
        match words.as_slice() {
            [first, _, _, _, ..] => format!("{first}…{}", words[words.len() - 1]),
            _ => words.iter().collect(),
        }
    }

    fn start_and_end(words: &str, shown: &str) -> bool {
        let words = folded(words);
        if shown == words {
            return true;
        }
        let length = words.chars().count();
        shown.char_indices().filter(|&(_, c)| c == '…').any(|(at, _)| {
            let (head, tail) = (&shown[..at], &shown[at + '…'.len_utf8()..]);
            !head.is_empty()
                && !tail.is_empty()
                && words.starts_with(head)
                && words.ends_with(tail)
                && head.chars().count() + tail.chars().count() + 2 <= length
        })
    }

    fn spaced() -> impl Strategy<Value = String> {
        (
            "[ \n\t]{0,300}",
            "[a-zé😀…]{1,12}",
            "[ \n\t]{0,300}",
            "[a-zé😀… ]{0,20}",
            "[a-zé😀…]{1,12}",
            "[ \n\t]{0,300}",
        )
            .prop_map(|(a, b, c, d, e, f)| format!("{a}{b}{c}{d}{e}{f}"))
    }

    fn holds(before: &str, words: &str, after: &str, room: usize, budget: usize) -> Result<(), TestCaseError> {
        let fits = |shown: &Shown| total(shown) <= budget.min(room);
        let shown = arrange(before.into(), words, after.into(), room, fits);
        let all: Vec<char> = folded(words).chars().collect();
        prop_assert!(start_and_end(words, &shown.words), "{:?} from {words:?}", shown.words);
        let before_kept = kept(before, &shown.before, Front);
        let after_kept = kept(after, &shown.after, Back);
        prop_assert!(before_kept.is_some() && after_kept.is_some(), "{shown:?}");
        let dropped = |text: &str, end: End| {
            if own(text, end).is_empty() {
                text.to_string()
            } else {
                "…".into()
            }
        };
        prop_assert!(
            fits(&shown) || (shown.before == dropped(before, Front) && shown.after == dropped(after, Back)),
            "{shown:?}"
        );
        let whole = Shown {
            before: before.into(),
            words: folded(words),
            after: after.into(),
        };
        let surrounded = Shown {
            before: before.into(),
            words: least_form(words),
            after: after.into(),
        };
        if fits(&whole) {
            prop_assert_eq!(&shown, &whole);
        } else if fits(&surrounded) {
            prop_assert!(
                fits(&shown) && shown.before == before && shown.after == after,
                "{shown:?}"
            );
            let longest = (2..=all.len() - 2).rev().find(|&k| cut(&all, k) == shown.words);
            prop_assert!(longest.is_some(), "{shown:?}");
            let longest = longest.unwrap_or_default();
            let more = Shown {
                words: cut(&all, longest + 1),
                ..shown.clone()
            };
            prop_assert!(longest == all.len() - 2 || !fits(&more), "{shown:?} but {more:?} fits");
        } else {
            prop_assert_eq!(&shown.words, &least_form(words), "{:?}", shown);
            let cuts: Vec<usize> = [before_kept, after_kept].into_iter().flatten().flatten().collect();
            let most = cuts.iter().copied().max().unwrap_or(0);
            prop_assert!(cuts.iter().all(|&k| k == most), "{shown:?}");
            prop_assert!(
                own(before, Front).chars().count() <= most || before_kept == Some(Some(most)),
                "{shown:?}"
            );
            prop_assert!(
                own(after, Back).chars().count() <= most || after_kept == Some(Some(most)),
                "{shown:?}"
            );
            let more = Shown {
                before: side(before, most + 1, Front),
                words: shown.words.clone(),
                after: side(after, most + 1, Back),
            };
            prop_assert!(
                if fits(&shown) { !fits(&more) } else { most == 0 },
                "{shown:?} against {more:?}"
            );
        }
        Ok(())
    }

    proptest! {
        #[test]
        fn an_excerpt_shows_the_words_or_their_start_and_end_joined_by_one_ellipsis(
            words in prop_oneof![
                "[a-zé😀…][a-zé😀… ]{0,78}[a-zé😀…]|[a-zé😀…]",
                "[a-zé😀…][a-zé😀… ]{0,3}[a-zé😀…]",
                spaced(),
            ],
            before in prop_oneof!["", "…{1,3}", "…{0,3}[a-z …]{0,32}"],
            after in prop_oneof!["", "…{1,3}", "[a-z …]{0,32}…{0,3}"],
            room in 0usize..200,
            budget in 0usize..200,
        ) {
            holds(&before, &words, &after, room, budget)?;
        }
    }

    #[test]
    fn a_side_that_cannot_fit_gives_way_to_one_ellipsis() {
        for (before, words, after, budget) in [("……", "abcd", "", 0), ("ab", "x", "", 2), ("", "…", "…", 0)] {
            holds(before, words, after, 1000, budget).unwrap();
        }
    }

    #[derive(Clone, Copy)]
    enum End {
        Front,
        Back,
    }
    use End::{Back, Front};

    fn own(side: &str, end: End) -> &str {
        match end {
            Front => side.strip_prefix('…'),
            Back => side.strip_suffix('…'),
        }
        .unwrap_or(side)
    }

    fn side(text: &str, kept: usize, end: End) -> String {
        let own: Vec<char> = own(text, end).chars().collect();
        if kept >= own.len() {
            return text.to_string();
        }
        match end {
            Front => format!("…{}", own[own.len() - kept..].iter().collect::<String>()),
            Back => format!("{}…", own[..kept].iter().collect::<String>()),
        }
    }

    fn kept(text: &str, shown: &str, end: End) -> Option<Option<usize>> {
        if shown == text {
            return Some(None);
        }
        let rest = match end {
            Front => shown.strip_prefix('…')?,
            Back => shown.strip_suffix('…')?,
        };
        let own = own(text, end);
        let inside = match end {
            Front => own.ends_with(rest),
            Back => own.starts_with(rest),
        };
        (!text.is_empty() && inside && rest.chars().count() < own.chars().count()).then_some(Some(rest.chars().count()))
    }

    fn cut(all: &[char], kept: usize) -> String {
        let head: String = all[..kept.div_ceil(2)].iter().collect();
        let tail: String = all[all.len() - kept / 2..].iter().collect();
        format!("{}…{}", head.trim_end(), tail.trim_start())
    }

    fn within(limit: usize) -> impl Fn(&Shown) -> bool {
        move |shown: &Shown| total(shown) <= limit
    }

    #[test]
    fn short_words_stay_whole_and_the_text_around_gives_way_first() {
        let nothing = |_: &Shown| false;
        let dropped = |words: &str| Shown {
            before: "…".into(),
            words: words.into(),
            after: "…".into(),
        };
        for words in ["😀", "😀😀", "abc"] {
            let shown = arrange("…before ".into(), words, " after…".into(), 1000, nothing);
            assert_eq!(shown, dropped(words));
        }
        let shown = arrange("…before ".into(), "abcd", " after…".into(), 1000, nothing);
        assert_eq!(shown, dropped("a…d"));
        let shown = arrange(String::new(), "abcd", String::new(), 1000, nothing);
        assert_eq!(
            shown,
            Shown {
                before: String::new(),
                words: "a…d".into(),
                after: String::new()
            }
        );
        let shown = arrange(
            "…the text before ".into(),
            "the quoted words",
            " the text after…".into(),
            1000,
            within(12),
        );
        assert_eq!(shown.words, "t…s");
        assert!(total(&shown) <= 12, "{shown:?}");
        assert!(shown.before.starts_with('…') && shown.after.ends_with('…'), "{shown:?}");
        assert!(
            "the text before ".ends_with(shown.before.trim_start_matches('…')),
            "{shown:?}"
        );
        assert!(
            " the text after".starts_with(shown.after.trim_end_matches('…')),
            "{shown:?}"
        );
    }

    #[test]
    fn a_side_of_only_ellipses_gives_way_to_one() {
        let shown = arrange("……".into(), "abcd", String::new(), 1000, |_: &Shown| false);
        assert_eq!(
            shown,
            Shown {
                before: "…".into(),
                words: "a…d".into(),
                after: String::new()
            }
        );
        let side = "…".repeat(31);
        let shown = arrange(side.clone(), "WWW", side, 1000, within(5));
        assert_eq!(
            shown,
            Shown {
                before: "…".into(),
                words: "WWW".into(),
                after: "…".into()
            }
        );
    }

    #[test]
    fn a_long_selection_shows_only_its_own_start_and_end() {
        let words = |words: &str, room: usize, limit: usize| {
            arrange(String::new(), words, String::new(), room, within(limit)).words
        };
        assert_eq!(words(&format!("a{}bc", " ".repeat(200)), 10, 10), "a bc");
        assert_eq!(words(&format!("A{}BCDEF", " ".repeat(20_000)), 10, 10), "A BCDEF");
        let staged = format!("a{}bcdefghij {}", "\n".repeat(2160), "z".repeat(2500));
        assert_eq!(
            words(&staged, 270, 40),
            format!("a bcdefghij zzzzzzzz…{}", "z".repeat(19))
        );
        let indented = format!("{}start of it {} end", " ".repeat(100), "x".repeat(200));
        assert_eq!(words(&indented, 10, 9), "start…end");
        assert_eq!(words(&format!("a{}b", " ".repeat(20)), 1, 1), "a b");
    }

    #[test]
    fn a_long_selection_is_shaped_only_as_far_as_could_ever_show() {
        let words = "word ".repeat(20_000);
        let longest = std::cell::Cell::new(0);
        let fits = |shown: &Shown| {
            longest.set(longest.get().max(total(shown)));
            total(shown) <= 60
        };
        let shown = arrange("…before ".into(), &words, " after…".into(), 64, fits);
        assert!(
            longest.get() <= 2 * 64 + 1 + "…before ".len() + " after…".len(),
            "{}",
            longest.get()
        );
        assert!(
            shown.words.starts_with("word") && shown.words.ends_with("word"),
            "{shown:?}"
        );
        assert!(shown.words.contains('…'));
    }

    #[test]
    fn the_words_are_marked_between_the_dimmed_text_around_them() {
        let p = Palette::from_colors(&crowbar_theme::builtin::nullkeel_mono().colors);
        let ground = tokens::block_fill(p);
        let text = format!("{} the second option and wait.", "w".repeat(40));
        let start = text.find("the second option").unwrap();
        let place = QuotePlace::record(&text, start..start + 17, "t-1", None, "").unwrap();
        let shown = Shown {
            before: place.shown_before(),
            words: "the second option".into(),
            after: place.shown_after(),
        };
        let (text, runs) = excerpt(&shown, p, ground, Font::default(), Font::default());
        assert_eq!(text, format!("…{} the second option and wait.", "w".repeat(31)));
        let lengths: Vec<usize> = runs.iter().map(|run| run.len).collect();
        assert_eq!(lengths, [place.shown_before().len(), 17, " and wait.".len()]);
        let (before, words, after) = (&runs[0], &runs[1], &runs[2]);
        let (fill, ink) = tokens::quote_mark(p, ground, p.text);
        assert_eq!(before.color, rgb(p.muted).into());
        assert_eq!(after.color, rgb(p.muted).into());
        assert_eq!(words.color, rgb(ink).into());
        assert_eq!(words.background_color, Some(rgb(fill).into()));

        let line = |color| gpui::UnderlineStyle {
            color: Some(color),
            thickness: gpui::px(1.),
            wavy: false,
        };
        let plain = vec![gpui::TextRun {
            len: text.len(),
            font: Font::default(),
            color: rgb(p.muted).into(),
            background_color: None,
            underline: Some(line(rgb(p.muted).into())),
            strikethrough: Some(gpui::StrikethroughStyle {
                color: Some(rgb(p.muted).into()),
                thickness: gpui::px(1.),
            }),
        }];
        let at = place.shown_before().len();
        let laid = around_runs(plain, at..at + 17, ground, p);
        assert_eq!(laid.len(), 3);
        let (fill, ink) = tokens::quote_mark(p, ground, p.muted);
        assert_eq!(laid[1].background_color, Some(rgb(fill).into()));
        assert_eq!(laid[1].color, rgb(ink).into());
        assert_eq!(laid[1].underline.unwrap().color, Some(rgb(ink).into()));
        assert_eq!(laid[1].strikethrough.unwrap().color, Some(rgb(ink).into()));
        assert_eq!(laid[2].color, rgb(p.muted).into());
    }
}
