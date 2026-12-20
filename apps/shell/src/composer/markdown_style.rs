// SPDX-License-Identifier: MIT

use std::ops::Range;

use crowbar_theme::accessibility::ContrastMode;
use gpui::{Font, FontStyle, FontWeight, Hsla, StrikethroughStyle, TextRun, UnderlineStyle, px, rgb};

use crate::theme::Palette;

use super::markdown_edit::{FenceState, leading_ws_len, line_spans, parse_list_line, scan_fenced_blocks};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RunStyle {
    mono: bool,
    bold: bool,
    italic: bool,
    strike: bool,
    muted: bool,
    inline_code_bg: bool,
}

impl RunStyle {
    const PLAIN: Self = Self {
        mono: false,
        bold: false,
        italic: false,
        strike: false,
        muted: false,
        inline_code_bg: false,
    };
}

pub(super) struct StyledComposer {
    pub runs: Vec<TextRun>,
    pub fenced_blocks: Vec<Range<usize>>,
}

#[derive(Clone, Copy)]
struct StyleColors {
    text: Hsla,
    muted: Hsla,
    inline_code_bg: Hsla,
}

pub(super) fn inline_code_alpha(palette: Palette) -> f32 {
    match (palette.contrast == ContrastMode::High, palette.is_dark()) {
        (true, true) => 0.12,
        (true, false) => 0.09,
        (false, true) => 0.08,
        (false, false) => 0.07,
    }
}

pub(super) fn fenced_block_alpha(palette: Palette) -> f32 {
    match (palette.contrast == ContrastMode::High, palette.is_dark()) {
        (true, true) => 0.09,
        (true, false) => 0.07,
        (false, true) => 0.055,
        (false, false) => 0.045,
    }
}

pub(super) fn fenced_block_fill(palette: Palette) -> Hsla {
    Hsla::from(rgb(palette.text)).opacity(fenced_block_alpha(palette))
}

pub(super) fn fenced_block_border(palette: Palette) -> Hsla {
    let alpha = if palette.contrast == ContrastMode::High {
        0.55
    } else {
        0.25
    };
    Hsla::from(rgb(palette.line)).opacity(alpha)
}

pub(super) fn effective_tinted_rgb(ground: u32, palette: Palette, alpha: f32) -> u32 {
    crowbar_theme::mix(ground, palette.text, f64::from(alpha))
}

pub(super) fn syntax_muted_rgb(palette: Palette) -> u32 {
    let alpha = inline_code_alpha(palette);
    let mut ink = palette.muted;
    for ground in [palette.canvas, palette.surface, palette.surface_elevated] {
        ink = crowbar_theme::ensure_contrast(ink, ground, 4.5);
        ink = crowbar_theme::ensure_contrast(ink, effective_tinted_rgb(ground, palette, alpha), 4.5);
    }
    ink
}

fn style_colors(palette: Palette, text_color: Hsla) -> StyleColors {
    let muted_rgb = syntax_muted_rgb(palette);
    StyleColors {
        text: text_color,
        muted: rgb(muted_rgb).into(),
        inline_code_bg: Hsla::from(rgb(palette.text)).opacity(inline_code_alpha(palette)),
    }
}

fn push_segment(out: &mut Vec<(usize, RunStyle)>, len: usize, style: RunStyle) {
    if len == 0 {
        return;
    }
    if let Some((last_len, last_style)) = out.last_mut()
        && *last_style == style
    {
        *last_len += len;
    } else {
        out.push((len, style));
    }
}

fn find_inline_closing(source: &str, delim: &str, underscore: bool) -> Option<usize> {
    let width = delim.len();
    let mark = delim.as_bytes()[0];
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        match rest.as_bytes()[0] {
            b'\\' if rest.len() > 1 => {
                let next = rest[1..].chars().next().map_or(1, char::len_utf8);
                at += 1 + next;
            }
            b'`' => {
                let ticks = rest.bytes().take_while(|&b| b == b'`').count();
                let fence = &rest[..ticks];
                if let Some(close) = rest[ticks..].match_indices(fence).map(|(i, _)| i).find(|&i| {
                    let after = ticks + i + ticks;
                    !rest[after..].starts_with('`') && !rest[..ticks + i].ends_with('`')
                }) {
                    at += ticks + close + ticks;
                } else {
                    at += ticks;
                }
            }
            b if b == mark && rest.starts_with(delim) => {
                let run = rest.bytes().take_while(|&c| c == mark).count();
                let before = source[..at].chars().next_back();
                let after_run = rest[run..].chars().next();
                let word_bound = underscore && after_run.is_some_and(char::is_alphanumeric);
                if at > 0 && before.is_some_and(|c| !c.is_whitespace()) && !word_bound {
                    if run == width {
                        return Some(at);
                    }
                    if width == 1 && run > 1 {
                        return Some(at + run - 1);
                    }
                    if width == 2 && run >= 3 {
                        return Some(at + run - 2);
                    }
                }
                at += run;
            }
            _ => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    None
}

fn delim_bit(mark: u8, width: usize) -> u8 {
    match (mark, width) {
        (b'*', 1) => 1 << 0,
        (b'*', 2) => 1 << 1,
        (b'*', 3) => 1 << 2,
        (b'_', 1) => 1 << 3,
        (b'_', 2) => 1 << 4,
        (b'_', 3) => 1 << 5,
        (b'~', 2) => 1 << 6,
        _ => 0,
    }
}

fn scan_inline(slice: &str, base: RunStyle, depth: u8, out: &mut Vec<(usize, RunStyle)>) {
    if slice.is_empty() {
        return;
    }
    if depth >= 4 {
        push_segment(out, slice.len(), base);
        return;
    }

    let bytes = slice.as_bytes();
    let mut at = 0;
    let mut plain_from = 0;
    let mut unclosed_mask = 0u8;

    while at < bytes.len() {
        let rest = &slice[at..];
        let before = slice[..at].chars().next_back();
        match bytes[at] {
            b'\\' if rest[1..].chars().next().is_some_and(|c| c.is_ascii_punctuation()) => {
                at += 2;
            }
            b'`' => {
                let ticks = rest.bytes().take_while(|&b| b == b'`').count();
                let fence = &rest[..ticks];
                let close = rest[ticks..].match_indices(fence).map(|(i, _)| i).find(|&i| {
                    let after = ticks + i + ticks;
                    !rest[after..].starts_with('`') && !rest[..ticks + i].ends_with('`')
                });
                if let Some(close) = close
                    && close > 0
                {
                    push_segment(out, at - plain_from, base);
                    let tick_style = RunStyle {
                        mono: true,
                        muted: true,
                        inline_code_bg: true,
                        ..RunStyle::PLAIN
                    };
                    let code_style = RunStyle {
                        mono: true,
                        inline_code_bg: true,
                        ..RunStyle::PLAIN
                    };
                    push_segment(out, ticks, tick_style);
                    push_segment(out, close, code_style);
                    push_segment(out, ticks, tick_style);
                    at += ticks + close + ticks;
                    plain_from = at;
                } else {
                    at += ticks;
                }
            }
            b'*' | b'_' | b'~' => {
                let mark = bytes[at];
                let run = rest.bytes().take_while(|&b| b == mark).count();
                let width = match (mark, run) {
                    (b'~', 2..) => 2,
                    (b'~', _) => 0,
                    (_, 3..) => 3,
                    (_, 2) => 2,
                    _ => 1,
                };
                let bit = delim_bit(mark, width);
                let in_word = mark == b'_' && before.is_some_and(char::is_alphanumeric);
                let opens = width > 0
                    && (unclosed_mask & bit) == 0
                    && !in_word
                    && rest[width..].chars().next().is_some_and(|c| !c.is_whitespace());
                let close = if opens {
                    let found = find_inline_closing(&rest[width..], &rest[..width], mark == b'_');
                    if found.is_none() {
                        unclosed_mask |= bit;
                    }
                    found
                } else {
                    None
                };
                if let Some(close) = close {
                    push_segment(out, at - plain_from, base);
                    let delim_style = RunStyle { muted: true, ..base };
                    let mut inner = base;
                    match (mark, width) {
                        (b'~', _) => inner.strike = true,
                        (_, 3) => {
                            inner.bold = true;
                            inner.italic = true;
                        }
                        (_, 2) => inner.bold = true,
                        _ => inner.italic = true,
                    }
                    push_segment(out, width, delim_style);
                    scan_inline(&rest[width..width + close], inner, depth + 1, out);
                    push_segment(out, width, delim_style);
                    at += width + close + width;
                    plain_from = at;
                } else {
                    at += run.max(1);
                }
            }
            _ => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    push_segment(out, bytes.len() - plain_from, base);
}

fn parse_heading_prefix(line: &str) -> Option<usize> {
    let ws = leading_ws_len(line);
    if ws > 3 {
        return None;
    }
    let rest = &line[ws..];
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = *rest.as_bytes().get(hashes)?;
    if after == b' ' || after == b'\t' {
        Some(ws + hashes + 1)
    } else {
        None
    }
}

fn parse_blockquote_prefix(line: &str) -> Option<usize> {
    let ws = leading_ws_len(line);
    if ws > 3 {
        return None;
    }
    let bytes = line.as_bytes();
    if bytes.get(ws) != Some(&b'>') {
        return None;
    }
    let mut at = ws;
    let mut saw_quote = false;
    while at < bytes.len() {
        let mut spaces = at;
        while spaces < bytes.len() && bytes[spaces] == b' ' && spaces - at < 3 {
            spaces += 1;
        }
        if bytes.get(spaces) == Some(&b'>') {
            let next = spaces + 1;
            if next == bytes.len() || bytes[next] == b' ' || bytes[next] == b'\t' || bytes[next] == b'>' {
                saw_quote = true;
                at = next;
                if at < bytes.len() && (bytes[at] == b' ' || bytes[at] == b'\t') {
                    at += 1;
                }
                continue;
            }
        }
        break;
    }
    saw_quote.then_some(at)
}

fn style_to_run(style: RunStyle, len: usize, base_font: &Font, mono_font: &Font, colors: StyleColors) -> TextRun {
    let mut font = if style.mono {
        mono_font.clone()
    } else {
        base_font.clone()
    };
    if style.bold {
        font.weight = FontWeight::BOLD;
    }
    if style.italic {
        font.style = FontStyle::Italic;
    }
    let color = if style.muted { colors.muted } else { colors.text };
    TextRun {
        len,
        font,
        color,
        background_color: style.inline_code_bg.then_some(colors.inline_code_bg),
        underline: None,
        strikethrough: style.strike.then_some(StrikethroughStyle {
            color: Some(color),
            thickness: px(1.),
        }),
    }
}

fn runs_match(a: &TextRun, b: &TextRun) -> bool {
    a.font == b.font
        && a.color == b.color
        && a.background_color == b.background_color
        && a.underline == b.underline
        && a.strikethrough == b.strikethrough
}

fn push_run(out: &mut Vec<TextRun>, run: TextRun) {
    if run.len == 0 {
        return;
    }
    if let Some(last) = out.last_mut()
        && runs_match(last, &run)
    {
        last.len += run.len;
    } else {
        out.push(run);
    }
}

fn overlay_underlines(
    base_runs: Vec<TextRun>,
    text: &str,
    ranges: &[Range<usize>],
    make_underline: impl Fn(&TextRun) -> UnderlineStyle,
) -> Vec<TextRun> {
    let mut clean: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    let mut prev_end = 0usize;
    for r in ranges {
        if r.start >= r.end || r.end > text.len() || r.start < prev_end {
            continue;
        }
        if !text.is_char_boundary(r.start) || !text.is_char_boundary(r.end) {
            continue;
        }
        clean.push(r.clone());
        prev_end = r.end;
    }
    if clean.is_empty() {
        return base_runs;
    }

    let mut out = Vec::with_capacity(base_runs.len() + clean.len() * 2);
    let mut mark_idx = 0usize;
    let mut offset = 0usize;

    for run in base_runs {
        let run_start = offset;
        let run_end = offset + run.len;
        offset = run_end;
        let mut cursor = run_start;

        while mark_idx < clean.len() && clean[mark_idx].end <= run_start {
            mark_idx += 1;
        }

        let mut i = mark_idx;
        while i < clean.len() && clean[i].start < run_end {
            let mark = &clean[i];
            let ov_start = mark.start.max(cursor);
            let ov_end = mark.end.min(run_end);
            if ov_start > cursor {
                push_run(
                    &mut out,
                    TextRun {
                        len: ov_start - cursor,
                        ..run.clone()
                    },
                );
            }
            if ov_end > ov_start {
                let underline = make_underline(&run);
                push_run(
                    &mut out,
                    TextRun {
                        len: ov_end - ov_start,
                        underline: Some(underline),
                        ..run.clone()
                    },
                );
                cursor = ov_end;
            }
            if mark.end <= run_end {
                i += 1;
            } else {
                break;
            }
        }
        mark_idx = i;

        if cursor < run_end {
            push_run(
                &mut out,
                TextRun {
                    len: run_end - cursor,
                    ..run
                },
            );
        }
    }

    out
}

pub(super) fn build_styled_composer(
    text: &str,
    base_font: Font,
    text_color: Hsla,
    palette: Palette,
    marked_range: Option<Range<usize>>,
    spell_marks: &[Range<usize>],
    skip_markdown: bool,
) -> StyledComposer {
    let mono_font = crate::theme::literal_font(palette.mono);
    let colors = style_colors(palette, text_color);

    if text.is_empty() {
        return StyledComposer {
            runs: vec![style_to_run(RunStyle::PLAIN, 0, &base_font, &mono_font, colors)],
            fenced_blocks: Vec::new(),
        };
    }

    let (base_runs, fenced_blocks) = if skip_markdown {
        (
            vec![style_to_run(
                RunStyle::PLAIN,
                text.len(),
                &base_font,
                &mono_font,
                colors,
            )],
            Vec::new(),
        )
    } else {
        let spans = line_spans(text);
        let (fence_states, blocks) = scan_fenced_blocks(text);
        let mut segments: Vec<(usize, RunStyle)> = Vec::new();

        for (idx, span) in spans.iter().enumerate() {
            let line = &text[span.start..span.end];
            match fence_states[idx] {
                FenceState::OpenFence { .. } => {
                    if let Some(list) = parse_list_line(line) {
                        push_segment(
                            &mut segments,
                            list.content_start,
                            RunStyle {
                                muted: true,
                                ..RunStyle::PLAIN
                            },
                        );
                        push_segment(
                            &mut segments,
                            line.len() - list.content_start,
                            RunStyle {
                                mono: true,
                                muted: true,
                                ..RunStyle::PLAIN
                            },
                        );
                    } else {
                        push_segment(
                            &mut segments,
                            line.len(),
                            RunStyle {
                                mono: true,
                                muted: true,
                                ..RunStyle::PLAIN
                            },
                        );
                    }
                }
                FenceState::CloseFence { .. } => {
                    push_segment(
                        &mut segments,
                        line.len(),
                        RunStyle {
                            mono: true,
                            muted: true,
                            ..RunStyle::PLAIN
                        },
                    );
                }
                FenceState::Inside { .. } => {
                    push_segment(
                        &mut segments,
                        line.len(),
                        RunStyle {
                            mono: true,
                            ..RunStyle::PLAIN
                        },
                    );
                }
                FenceState::Outside => {
                    if let Some(prefix_len) = parse_heading_prefix(line) {
                        push_segment(
                            &mut segments,
                            prefix_len,
                            RunStyle {
                                bold: true,
                                muted: true,
                                ..RunStyle::PLAIN
                            },
                        );
                        scan_inline(
                            &line[prefix_len..],
                            RunStyle {
                                bold: true,
                                ..RunStyle::PLAIN
                            },
                            0,
                            &mut segments,
                        );
                    } else if let Some(prefix_len) = parse_blockquote_prefix(line) {
                        push_segment(
                            &mut segments,
                            prefix_len,
                            RunStyle {
                                muted: true,
                                ..RunStyle::PLAIN
                            },
                        );
                        scan_inline(
                            &line[prefix_len..],
                            RunStyle {
                                italic: true,
                                muted: true,
                                ..RunStyle::PLAIN
                            },
                            0,
                            &mut segments,
                        );
                    } else if let Some(list) = parse_list_line(line) {
                        push_segment(
                            &mut segments,
                            list.content_start,
                            RunStyle {
                                muted: true,
                                ..RunStyle::PLAIN
                            },
                        );
                        scan_inline(&line[list.content_start..], RunStyle::PLAIN, 0, &mut segments);
                    } else {
                        scan_inline(line, RunStyle::PLAIN, 0, &mut segments);
                    }
                }
            }
            if span.end < text.len() {
                push_segment(&mut segments, 1, RunStyle::PLAIN);
            }
        }

        let mut runs = Vec::with_capacity(segments.len());
        for (len, style) in segments {
            push_run(&mut runs, style_to_run(style, len, &base_font, &mono_font, colors));
        }
        (runs, blocks)
    };

    let runs = if let Some(marked) = marked_range {
        overlay_underlines(base_runs, text, &[marked], |run| UnderlineStyle {
            color: Some(run.color),
            thickness: px(1.0),
            wavy: false,
        })
    } else if !spell_marks.is_empty() {
        let wave = crowbar_ui::spelling::underline(palette.ui);
        overlay_underlines(base_runs, text, spell_marks, |_| wave)
    } else {
        base_runs
    };

    StyledComposer { runs, fenced_blocks }
}
