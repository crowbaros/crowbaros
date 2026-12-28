// SPDX-License-Identifier: MIT
use std::borrow::Cow;

use super::super::links::Link;
use super::super::selection::{ARCHIVED_SCOPE, BlockKind, DisplaySpan, SelectableSegmentSpec, SelectionRenderCtx};
use super::*;
use crate::agent::quote_place::{QuotePlace, message_label, message_name};
use crowbar_protocol::launcher::web_url_host;
use crowbar_protocol::lever::{LinkTarget, ThreadState, ThreadSummary};

pub(super) fn bubble_fill(p: Palette) -> u32 {
    if p.is_dark() {
        p.surface
    } else {
        style::mix(p.surface, p.line, 0.11)
    }
}

/// Which of a sent message's pictures belong to each of its quotes, in the
/// quotes' order, and where the pictures sent on their own begin. A picture
/// carries the name of the place it was quoted from, or that place's window
/// title alone, and a message's pictures come in its quotes' order, so each
/// quote takes the pictures at the front that bear its name; of quotes from
/// one place in a row, each that quotes no words keeps at least one.
pub(crate) fn quote_pictures(
    blocks: &[BubbleBlock],
    labels: &[Option<String>],
) -> (Vec<std::ops::Range<usize>>, usize) {
    let alike = |a: &str, b: &str| a == b || (a.len().min(b.len()) >= 4 && (a.starts_with(b) || b.starts_with(a)));
    let named = |label: &str, picture: &Option<String>| {
        let label = label.trim_end_matches('…');
        let picture = picture.as_deref().unwrap_or_default().trim().trim_end_matches('…');
        !picture.is_empty()
            && (alike(label, picture) || label.split_once(" · ").is_some_and(|(_, title)| alike(title, picture)))
    };
    let sources: Vec<(&str, bool)> = blocks
        .iter()
        .enumerate()
        .filter_map(|(at, block)| match block {
            BubbleBlock::Source { label, .. } => Some((
                label.as_str(),
                !matches!(
                    blocks.get(at + 1),
                    Some(BubbleBlock::Quote(_) | BubbleBlock::Code { .. })
                ),
            )),
            _ => None,
        })
        .collect();
    let mut next = 0;
    let mut taken = Vec::with_capacity(sources.len());
    for (place, (label, pictures_only)) in sources.iter().enumerate() {
        let here = labels[next..]
            .iter()
            .take_while(|picture| named(label, picture))
            .count();
        let owed = sources[place + 1..]
            .iter()
            .take_while(|(later, _)| later == label)
            .filter(|(_, pictures_only)| *pictures_only)
            .count();
        let takes = if *pictures_only {
            here.saturating_sub(owed).max(1).min(here)
        } else {
            here.saturating_sub(owed)
        };
        taken.push(next..next + takes);
        next += takes;
    }
    (taken, next)
}

/// A sent message's blocks with the quote each belongs to: a quote is its
/// source, what it quotes, and the comment under it, and the rest is the
/// person's own message. After the last quote the comment is the first
/// paragraph and the message whatever follows it.
pub(crate) fn bubble_quotes(blocks: Vec<BubbleBlock>) -> Vec<(Option<usize>, BubbleBlock)> {
    let begins = |block: &BubbleBlock| {
        matches!(
            block,
            BubbleBlock::Source { .. } | BubbleBlock::Thread(_) | BubbleBlock::Quote(_)
        )
    };
    let last = blocks.iter().rposition(begins);
    let mut out: Vec<(Option<usize>, BubbleBlock)> = Vec::with_capacity(blocks.len() + 1);
    let mut quote = None;
    let mut open = false;
    let mut sourced = false;
    for (at, block) in blocks.into_iter().enumerate() {
        match block {
            BubbleBlock::Source { .. } | BubbleBlock::Thread(_) => {
                quote = Some(quote.map_or(0, |n| n + 1));
                open = true;
                sourced = true;
                out.push((quote, block));
            }
            BubbleBlock::Quote(_) | BubbleBlock::Code { .. } if open && sourced => {
                sourced = false;
                out.push((quote, block));
            }
            BubbleBlock::Quote(_) => {
                quote = Some(quote.map_or(0, |n| n + 1));
                open = true;
                sourced = false;
                out.push((quote, block));
            }
            BubbleBlock::Text(text) if open => {
                open = false;
                let after_last = last.is_some_and(|last| at > last);
                match text.split_once("\n\n").filter(|_| after_last) {
                    Some((comment, own)) => {
                        out.push((quote, BubbleBlock::Text(comment.to_string())));
                        out.push((None, BubbleBlock::Text(own.trim_start_matches('\n').to_string())));
                    }
                    None => out.push((quote, BubbleBlock::Text(text))),
                }
            }
            other => {
                open = false;
                out.push((None, other));
            }
        }
    }
    out
}

/// One structural block inside a person's sent message bubble.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BubbleBlock {
    Text(String),
    Quote(String),
    Code {
        language: Option<String>,
        text: String,
    },
    /// Where a quote came from, and the rest of what the Agent was told of
    /// that place.
    Source {
        label: String,
        details: Vec<(String, String)>,
    },
    /// Where in a thread a quote came from.
    Thread(Box<QuotePlace>),
}

/// The names Lever's message gives the parts of a quote's place, in the
/// order it writes them.
const SOURCE_DETAILS: [&str; 6] = ["window id", "app_id", "workspace", "url", "file", "page"];

/// Reads the line a quote from outside the thread begins with, such as
/// `From Chromium — Rust docs (window id: 0x1f, app_id: chromium):`, as the
/// name of where it came from and each further part of that place. A line
/// that only looks like one is left as the person typed it.
pub(crate) fn quote_source_line(line: &str) -> Option<(String, Vec<(String, String)>)> {
    if line == "From clipboard:" {
        return Some(("From clipboard".to_string(), Vec::new()));
    }
    let said = line.strip_prefix("From ")?.strip_suffix("):")?;
    let begins = |text: &str| SOURCE_DETAILS.iter().any(|name| text.starts_with(&format!("{name}: ")));
    let (subject, mut rest) = if let Some(rest) = said.strip_prefix('(').filter(|rest| begins(rest)) {
        ("", rest)
    } else {
        let at = said
            .match_indices(" (")
            .map(|(at, _)| at)
            .find(|at| begins(&said[at + 2..]))?;
        (&said[..at], &said[at + 2..])
    };
    let mut details = Vec::new();
    for (place, name) in SOURCE_DETAILS.iter().enumerate() {
        let Some(value) = rest.strip_prefix(&format!("{name}: ")) else {
            continue;
        };
        let end = SOURCE_DETAILS[place + 1..]
            .iter()
            .filter_map(|later| value.find(&format!(", {later}: ")))
            .min();
        details.push(((*name).to_string(), value[..end.unwrap_or(value.len())].to_string()));
        rest = end.map_or("", |end| &value[end + 2..]);
    }
    if !rest.is_empty() || details.is_empty() {
        return None;
    }
    let label = if subject.is_empty() {
        details
            .iter()
            .find(|(name, _)| name == "app_id")
            .map_or_else(|| "Another window".to_string(), |(_, app)| app.clone())
    } else {
        subject.replacen(" — ", " · ", 1)
    };
    Some((label, details))
}

fn fence_ticks(line: &str) -> Option<usize> {
    let ticks = line.bytes().take_while(|b| *b == b'`').count();
    (ticks >= 3 && !line[ticks..].contains('`')).then_some(ticks)
}

fn thread_header(lines: &[&str], at: usize) -> Option<QuotePlace> {
    let quoted = lines
        .get(at + 1)
        .is_some_and(|next| *next == ">" || next.starts_with("> ") || fence_ticks(next).is_some());
    quoted.then(|| QuotePlace::parse_header(lines[at])).flatten()
}

/// Splits a person's message into plain text, `>` blockquotes, and fenced code
/// blocks so quoted excerpts render cleanly inside message bubbles while plain
/// messages stay unchanged.
pub(crate) fn parse_bubble_blocks(text: &str) -> Vec<BubbleBlock> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    let mut text_buf: Vec<&str> = Vec::new();

    let flush_text = |text_buf: &mut Vec<&str>, blocks: &mut Vec<BubbleBlock>, had_structured: bool| {
        if text_buf.is_empty() {
            return;
        }
        let mut slice = text_buf.as_slice();
        if had_structured || !blocks.is_empty() {
            while slice.first().is_some_and(|l| l.is_empty()) {
                slice = &slice[1..];
            }
            while slice.last().is_some_and(|l| l.is_empty()) {
                slice = &slice[..slice.len() - 1];
            }
        }
        if !slice.is_empty() {
            blocks.push(BubbleBlock::Text(slice.join("\n")));
        }
        text_buf.clear();
    };

    let has_structured = lines.iter().enumerate().any(|(at, l)| {
        fence_ticks(l).is_some()
            || *l == ">"
            || l.starts_with("> ")
            || quote_source_line(l).is_some()
            || thread_header(&lines, at).is_some()
    });

    while i < lines.len() {
        let line = lines[i];
        if let Some(ticks) = fence_ticks(line) {
            flush_text(&mut text_buf, &mut blocks, has_structured);
            let lang = line[ticks..].trim();
            let language = (!lang.is_empty()).then(|| lang.to_string());
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                let candidate = lines[i];
                let close_ticks = candidate.bytes().take_while(|b| *b == b'`').count();
                if close_ticks >= ticks && candidate[close_ticks..].trim().is_empty() {
                    i += 1;
                    break;
                }
                code_lines.push(candidate);
                i += 1;
            }
            blocks.push(BubbleBlock::Code {
                language,
                text: code_lines.join("\n"),
            });
            continue;
        }
        if line == ">" || line.starts_with("> ") {
            flush_text(&mut text_buf, &mut blocks, has_structured);
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let candidate = lines[i];
                if let Some(rest) = candidate.strip_prefix("> ") {
                    quote_lines.push(rest);
                    i += 1;
                } else if candidate == ">" {
                    quote_lines.push("");
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(BubbleBlock::Quote(quote_lines.join("\n")));
            continue;
        }
        if let Some(place) = thread_header(&lines, i) {
            flush_text(&mut text_buf, &mut blocks, has_structured);
            blocks.push(BubbleBlock::Thread(Box::new(place)));
            i += 1;
            continue;
        }
        if let Some((label, details)) = quote_source_line(line) {
            flush_text(&mut text_buf, &mut blocks, has_structured);
            blocks.push(BubbleBlock::Source { label, details });
            i += 1;
            continue;
        }
        text_buf.push(line);
        i += 1;
    }
    flush_text(&mut text_buf, &mut blocks, has_structured);
    blocks
}

fn link_host(url: &str) -> &str {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let web = ["http", "https"].iter().any(|name| scheme.eq_ignore_ascii_case(name));
    let end = rest
        .find(|c| matches!(c, '/' | '?' | '#') || (web && c == '\\'))
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let host = if web {
        authority.rsplit('@').next().unwrap_or(authority)
    } else {
        authority
    };
    if host.is_empty() { rest } else { host }
}

/// Where a link goes, as the words beside it say: its host, and that there
/// is more when there is.
pub(crate) fn link_place(url: &str) -> String {
    let host = link_host(url);
    let more = url.substr_range(host).map_or("", |at| &url[at.end..]);
    if more.len() > 1 {
        format!("{host}/…")
    } else {
        host.to_owned()
    }
}

fn address_hides_host(url: &str) -> bool {
    url.split_once("://")
        .is_some_and(|(_, rest)| !rest.starts_with(link_host(url)))
}

fn turns_text(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn in_reading_order(text: &str) -> Cow<'_, str> {
    if text.contains(turns_text) {
        Cow::Owned(text.replace(turns_text, ""))
    } else {
        Cow::Borrowed(text)
    }
}

pub(super) fn address_link(label: &str, url: &str, folder: Option<&str>) -> Link {
    let label = in_reading_order(label);
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(path) = markdown::file::resolve(url, folder) {
        let name = if label.is_empty() || label == path {
            format!("Open {path}")
        } else {
            format!("Open {label}, {path}")
        };
        return Link::File { path, name };
    }
    let shown = in_reading_order(url);
    let titled = !label.is_empty() && label != shown;
    let host = web_url_host(url);
    let name = match host {
        Some(host) if titled => format!("Open {label}, {host}"),
        Some(_) => format!("Open {shown}"),
        None if titled => format!("Copy address of {label}, {shown}"),
        None => format!("Copy {shown}"),
    };
    let url = url.to_owned();
    if host.is_some() {
        Link::Web { url, name }
    } else {
        Link::Copy { url, name }
    }
}

struct StyledLineSpec<'a> {
    scope: &'a str,
    line: &'a markdown::Line,
    palette: Palette,
    weight: FontWeight,
    block_kind: BlockKind,
    join_plain: Cow<'static, str>,
    join_markdown: Cow<'static, str>,
}

fn thread_status(row: &ThreadSummary, p: Palette) -> (&'static str, u32) {
    if row.waiting {
        return ("Waiting for you", p.warning());
    }
    if row.working {
        return ("Working", p.focus);
    }
    let ink = match row.state {
        ThreadState::Working => p.focus,
        ThreadState::Failed | ThreadState::Interrupted => p.danger(),
        ThreadState::Done => p.success(),
        ThreadState::Stopped | ThreadState::Idle | ThreadState::Other(_) => p.muted,
    };
    (super::super::rows::result_label(&row.state), ink)
}

pub(super) fn thought_text(
    scope: &str,
    source: &str,
    mut palette: Palette,
    sel: &SelectionRenderCtx<'_>,
) -> AnyElement {
    palette.text = palette.muted;
    styled_selectable(
        StyledLineSpec {
            scope,
            line: &markdown::line(source),
            palette,
            weight: FontWeight::NORMAL,
            block_kind: BlockKind::Plain,
            join_plain: Cow::Borrowed(""),
            join_markdown: Cow::Borrowed(""),
        },
        sel,
    )
}

pub(super) fn inline_code_colors(p: Palette, ink: u32) -> (u32, u32) {
    let tint = style::mix(p.canvas, p.text, if p.is_dark() { 0.14 } else { 0.10 });
    let fill = crowbar_theme::ensure_contrast(tint, p.canvas, 1.25);
    (crowbar_theme::ensure_contrast(ink, fill, 4.5), fill)
}

fn styled_selectable(spec: StyledLineSpec<'_>, sel: &SelectionRenderCtx<'_>) -> AnyElement {
    styled_in_folder(spec, sel, sel.folder, px(0.))
}

fn styled_in_folder(
    spec: StyledLineSpec<'_>,
    sel: &SelectionRenderCtx<'_>,
    folder: Option<&str>,
    padding: Pixels,
) -> AnyElement {
    styled_segment(spec, sel, folder).map_or_else(
        || div().into_any_element(),
        |(segment, _)| sel.selectable_with_padding(segment, padding),
    )
}

fn styled_segment(
    spec: StyledLineSpec<'_>,
    sel: &SelectionRenderCtx<'_>,
    folder: Option<&str>,
) -> Option<(SelectableSegmentSpec, Vec<TextRun>)> {
    let StyledLineSpec {
        scope,
        line,
        palette: p,
        weight,
        block_kind,
        join_plain,
        join_markdown,
    } = spec;
    if line.text.is_empty() {
        return None;
    }
    let plain = |weight: FontWeight| {
        let mut face = literal_font(p.interface);
        if weight > face.weight {
            face.weight = weight;
        }
        face
    };
    let run = |len: usize, look: Option<&markdown::Look>| -> TextRun {
        let Some(look) = look else {
            return TextRun {
                len,
                font: plain(weight),
                color: rgb(p.text).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
        };
        let face = if look.code {
            literal_font(p.mono)
        } else if look.strong {
            plain(FontWeight::BOLD)
        } else if look.emphasis {
            plain(FontWeight::SEMIBOLD)
        } else {
            plain(weight)
        };
        let ink = if look.link.is_some() { p.focus } else { p.text };
        let (color, background_color) = if look.code {
            let (text, fill) = inline_code_colors(p, ink);
            (rgb(text).into(), Some(rgb(fill).into()))
        } else {
            (rgb(ink).into(), None)
        };
        TextRun {
            len,
            font: face,
            color,
            background_color,
            underline: look.link.is_some().then_some(UnderlineStyle {
                color: Some(color),
                thickness: px(1.),
                wavy: false,
            }),
            strikethrough: look.strike.then_some(StrikethroughStyle {
                color: Some(color),
                thickness: px(1.),
            }),
        }
    };
    let mut display = String::with_capacity(line.text.len());
    let mut runs = Vec::new();
    let mut display_spans = Vec::new();
    let mut links = Vec::new();
    let mut at = 0;
    let mut link_start = None;
    let linked = line.spans.iter().any(|span| span.look.link.is_some());
    let shown = |text| {
        if linked {
            in_reading_order(text)
        } else {
            Cow::Borrowed(text)
        }
    };
    for (index, span) in line.spans.iter().enumerate() {
        if span.range.start > at {
            let chunk = shown(&line.text[at..span.range.start]);
            display.push_str(&chunk);
            runs.push(run(chunk.len(), None));
        }
        let start_in_display = display.len();
        let chunk = &*shown(&line.text[span.range.clone()]);
        if let Some(url) = &span.look.link
            && let target = LinkTarget::parse(url)
            && target != LinkTarget::Other
        {
            let goal = target.goal_id();
            let row = target
                .thread_id()
                .and_then(|id| sel.linked_thread(id))
                .filter(|row| goal.is_none() || sel.current_conversation(row));
            let point = target.point();
            let base_title = row.map(|t| t.title.trim()).filter(|s| !s.is_empty()).unwrap_or(chunk);
            let location = row.and(point);
            let base_title = &*in_reading_order(base_title);
            let title = goal.map_or_else(|| message_label(base_title, location, '\u{a0}'), str::to_owned);
            let (status, dot) = row.map_or(("Unavailable", p.muted), |t| {
                if goal.is_some() {
                    ("Goal", p.focus)
                } else {
                    thread_status(t, p)
                }
            });
            let active = row.filter(|row| sel.can_follow(row, point.is_some() || goal.is_some()));
            let ink = if active.is_some() {
                evidence::link_ink(p)
            } else {
                p.muted
            };
            let chip = |len, weight, color| TextRun {
                len,
                font: plain(weight),
                color: rgb(color).into(),
                background_color: row.map(|_| rgb(style::block_fill(p)).into()),
                underline: None,
                strikethrough: None,
            };
            display.push_str(&title);
            runs.push(chip(title.len(), FontWeight::SEMIBOLD, ink));
            let label_end = display.len();
            let mark = " ● ";
            display.push_str(mark);
            runs.push(chip(mark.len(), weight, dot));
            display.push_str(status);
            runs.push(chip(status.len(), weight, p.muted));
            let range = start_in_display..display.len();
            if let Some(row) = active {
                links.push((
                    range.clone(),
                    Link::Thread {
                        id: row.thread.clone(),
                        point,
                        goal: goal.map(str::to_owned),
                        name: goal.map_or_else(
                            || format!("Open thread {}, {status}", message_name(base_title, location)),
                            |id| format!("Open goal {id}"),
                        ),
                    },
                ));
            }
            display_spans.push(DisplaySpan {
                range,
                look: span.look.clone(),
                label_end: Some(label_end),
                location_start: location.map(|_| start_in_display + base_title.len()),
            });
            at = span.range.end;
            continue;
        }
        display.push_str(chunk);
        runs.push(run(chunk.len(), Some(&span.look)));
        let label_end = display.len();
        if let Some(url) = &span.look.link {
            let start = *link_start.get_or_insert(start_in_display);
            let continues = line
                .spans
                .get(index + 1)
                .is_some_and(|next| next.range.start == span.range.end && next.look.link == span.look.link);
            if !continues {
                let label = &display[start..label_end];
                let link = address_link(label, url, folder);
                let place = match &link {
                    Link::File { path, .. } => (label != path).then(|| path.clone()),
                    _ => (label != url.as_str() || address_hides_host(url)).then(|| link_place(url)),
                };
                if let Some(place) = place {
                    let suffix = format!(" ({})", in_reading_order(&place));
                    display.push_str(&suffix);
                    runs.push(TextRun {
                        len: suffix.len(),
                        font: plain(weight),
                        color: rgb(p.muted).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    });
                }
                links.push((start..display.len(), link));
                link_start = None;
            }
            display_spans.push(DisplaySpan {
                range: start_in_display..display.len(),
                look: span.look.clone(),
                label_end: Some(label_end),
                location_start: None,
            });
        } else {
            display_spans.push(DisplaySpan {
                range: start_in_display..label_end,
                look: span.look.clone(),
                label_end: None,
                location_start: None,
            });
        }
        at = span.range.end;
    }
    if at < line.text.len() {
        let chunk = shown(&line.text[at..]);
        display.push_str(&chunk);
        runs.push(run(chunk.len(), None));
    }
    runs.retain(|run| run.len > 0);
    let text = StyledText::new(display.clone()).with_runs(runs.clone());
    Some((
        SelectableSegmentSpec {
            scope: scope.to_string(),
            text,
            display_text: display,
            spans: display_spans,
            labels: Vec::new(),
            block_kind,
            join_plain,
            join_markdown,
            links,
        },
        runs,
    ))
}

fn colored_code_styled_text(language: Option<&str>, text: &str, p: Palette) -> (StyledText, String) {
    let mono = literal_font(p.mono);
    let coloured = code::lines(language, text);
    if coloured.is_empty() {
        return (StyledText::new(" "), " ".to_string());
    }
    let mut full = String::with_capacity(text.len());
    let mut runs = Vec::new();
    let plain_run = |len: usize| TextRun {
        len,
        font: mono.clone(),
        color: rgb(p.text).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    for (line_ix, parts) in coloured.iter().enumerate() {
        if line_ix > 0 {
            full.push('\n');
            runs.push(plain_run(1));
        }
        for (part, kind) in parts {
            if part.is_empty() {
                continue;
            }
            full.push_str(part);
            runs.push(TextRun {
                len: part.len(),
                font: mono.clone(),
                color: rgb(code_colour(*kind, p)).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
    }
    let trailing_newlines = text.split('\n').count().saturating_sub(coloured.len());
    for _ in 0..trailing_newlines {
        full.push('\n');
        runs.push(plain_run(1));
    }
    if full.is_empty() {
        return (StyledText::new(" "), " ".to_string());
    }
    (StyledText::new(full.clone()).with_runs(runs), full)
}

/// What a sent quote's source line needs of the drawer: who to tell of a
/// click, and which lines the person has opened.
pub(crate) struct QuoteSources<'a> {
    view: WeakEntity<AgentSurface>,
    shown: &'a std::collections::HashSet<String>,
}

/// Where a sent quote came from: its name on one quiet line, and the rest of
/// what the Agent was told of that place behind a control.
fn quote_source(
    id: String,
    label: String,
    details: Vec<(String, String)>,
    pictures: Option<Div>,
    p: Palette,
    sources: &QuoteSources<'_>,
) -> Div {
    let shown = sources.shown.contains(&id);
    let opens = !details.is_empty();
    let (surface, block) = (sources.view.clone(), id.clone());
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .id(SharedString::from(format!("quote-source-{id}")))
                .max_w_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(18.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(p.muted))
                .when(opens, |row| row.child(disclosure_icon(shown, p.muted)))
                .child(div().flex_none().child(icon("quote", p.muted, 13.)))
                .child(div().min_w_0().text_ellipsis().child(label))
                .when(opens, |row| {
                    row.cursor_pointer()
                        .hover(move |s| s.text_color(rgb(p.text)))
                        .tooltip(move |_, cx| {
                            cx.new(|_| style::Tip::new("What the Agent was told about where this came from", p))
                                .into()
                        })
                        .on_click(move |_, _, cx| {
                            let _ = surface.update(cx, |this, cx| this.toggle_quote_details(block.clone(), cx));
                        })
                }),
        )
        .when(shown, |d| {
            d.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .text_size(p.interface.px(style::META))
                    .line_height(p.interface.line(16.))
                    .children(details.into_iter().map(|(name, value)| {
                        let name = match name.as_str() {
                            "window id" => "Window",
                            "app_id" => "App",
                            "workspace" => "Workspace",
                            "url" => "Address",
                            "file" => "File",
                            "page" => "Page",
                            _ => "",
                        };
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_none()
                                    .w(p.grow(64.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.muted))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font(literal_font(p.mono))
                                    .text_size(p.mono.px(style::META))
                                    .line_height(p.mono.line(16.))
                                    .text_color(rgb(p.text))
                                    .child(value),
                            )
                    })),
            )
        })
        .children(pictures)
}

fn thread_source(
    scope: &str,
    place: &QuotePlace,
    join: Cow<'static, str>,
    p: Palette,
    sel: &SelectionRenderCtx<'_>,
) -> AnyElement {
    let name = place.name().to_string();
    let line = markdown::Line {
        spans: place
            .link()
            .map(|link| markdown::Span {
                range: 0..name.len(),
                look: markdown::Look {
                    link: Some(link),
                    ..markdown::Look::default()
                },
            })
            .into_iter()
            .collect(),
        text: name,
    };
    let source = styled_segment(
        StyledLineSpec {
            scope,
            line: &line,
            palette: p,
            weight: FontWeight::MEDIUM,
            block_kind: BlockKind::Plain,
            join_plain: join.clone(),
            join_markdown: join,
        },
        sel,
        sel.folder,
    )
    .map(|(mut segment, _)| {
        segment.labels = std::iter::once(0..segment.display_text.len()).collect();
        sel.selectable(segment)
    });
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(6.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .child(div().flex_none().pt(px(2.)).child(icon("quote", p.muted, 13.)))
        .child(div().flex_1().min_w_0().children(source))
        .into_any_element()
}

fn quoted_message_words(place: &QuotePlace, sel: &SelectionRenderCtx<'_>) -> Option<String> {
    use crowbar_protocol::lever::ForkMessage;

    if !sel.quotes_person(place) {
        return Some(markdown::line(sel.quoted_message(place)?).text);
    }
    let mut pending = vec![place.clone()];
    let mut sources = std::collections::BTreeMap::new();
    while let Some(source) = pending.pop() {
        let Some(point) = source.point else {
            continue;
        };
        let order = (
            point.turn,
            match point.message {
                ForkMessage::Message => None,
                ForkMessage::Steer(index) => Some(index),
                ForkMessage::Reply => continue,
            },
        );
        if sources.contains_key(&order) {
            continue;
        }
        let Some(text) = sel.quoted_message(&source).filter(|text| text.contains("> ")) else {
            continue;
        };
        let blocks = parse_bubble_blocks(text);
        for block in &blocks {
            if let BubbleBlock::Thread(earlier) = block
                && earlier.thread == place.thread
                && sel.quotes_person(earlier)
            {
                pending.push(*earlier.clone());
            }
        }
        sources.insert(order, (source.link()?, blocks));
    }
    let mut prior = std::collections::HashMap::new();
    for (link, blocks) in sources.into_values() {
        let words = source_words(blocks, &prior, sel);
        prior.insert(link, words);
    }
    prior.remove(&place.link()?)
}

fn source_words(
    blocks: Vec<BubbleBlock>,
    prior: &std::collections::HashMap<String, String>,
    sel: &SelectionRenderCtx<'_>,
) -> String {
    let mut previous = None;
    let mut words = Vec::new();
    for block in blocks {
        match block {
            BubbleBlock::Text(text) => words.push(
                text.split('\n')
                    .map(|row| markdown::code_spans(row).text)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            BubbleBlock::Code { text, .. } => words.push(text),
            BubbleBlock::Quote(text) => words.push(match previous.take() {
                Some(BubbleBlock::Thread(source)) => {
                    excerpt_line(&source, &text, sel.quotes_person(&source), || {
                        prior.get(&source.link()?).map(|s| Cow::Borrowed(s.as_str()))
                    })
                    .text
                }
                Some(BubbleBlock::Source { .. }) => text,
                _ => markdown::line(&text).text,
            }),
            source => {
                previous = Some(source);
                continue;
            }
        }
        previous = None;
    }
    words.join("\n\n")
}

fn excerpt_line<'a>(
    place: &QuotePlace,
    quoted: &str,
    personal: bool,
    original: impl FnOnce() -> Option<Cow<'a, str>>,
) -> markdown::Line {
    let shown = markdown::quoted_line(quoted, &place.before, personal);
    let starts_line = place.before.is_empty() || place.before.ends_with('\n');
    if !personal && (starts_line || !quoted.starts_with("| ")) {
        return shown;
    }
    let other = if starts_line && quoted.starts_with("> ") {
        let Some(rows) = quoted
            .split('\n')
            .map(|row| row.strip_prefix("> "))
            .collect::<Option<Vec<_>>>()
        else {
            return shown;
        };
        markdown::code_spans(&rows.join("\n"))
    } else {
        markdown::line(quoted)
    };
    if other.text != shown.text
        && !other.text.is_empty()
        && let Some(original) = original()
        && place.marks_words(&original, &other.text)
        && !place.marks_words(&original, &shown.text)
    {
        return other;
    }
    shown
}

fn thread_excerpt(
    scope: &str,
    place: &QuotePlace,
    quoted: &str,
    join: Cow<'static, str>,
    p: Palette,
    sel: &SelectionRenderCtx<'_>,
) -> AnyElement {
    let words = excerpt_line(place, quoted, sel.quotes_person(place), || {
        quoted_message_words(place, sel).map(Cow::Owned)
    });
    let before = place.shown_before();
    let after = place.shown_after();
    let line = markdown::Line {
        text: format!("{before}{}{after}", words.text),
        spans: words
            .spans
            .into_iter()
            .map(|span| markdown::Span {
                range: span.range.start + before.len()..span.range.end + before.len(),
                look: span.look,
            })
            .collect(),
    };
    let excerpt = styled_segment(
        StyledLineSpec {
            scope,
            line: &line,
            palette: p,
            weight: FontWeight::NORMAL,
            block_kind: BlockKind::Quote,
            join_plain: join.clone(),
            join_markdown: join,
        },
        sel,
        sel.quote_folder(&place.thread),
    )
    .map(|(mut segment, runs)| {
        let words = before.len()..segment.display_text.len() - after.len();
        segment.labels = vec![0..words.start, words.end..segment.display_text.len()];
        let mut text = segment.display_text.replace('\t', " ");
        for span in segment.spans.iter().filter(|span| span.look.code) {
            text.replace_range(span.range.clone(), &segment.display_text[span.range.clone()]);
        }
        segment.text = StyledText::new(text).with_runs(crate::quote_card::around_runs(runs, words, p.canvas, p));
        sel.selectable(segment)
    });
    div()
        .w_full()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .children(excerpt)
        .into_any_element()
}

fn thread_code(place: &QuotePlace, code: CodeBlock<'_>, p: Palette, sel: &SelectionRenderCtx<'_>) -> AnyElement {
    let around = |text: String| {
        (!text.trim().is_empty()).then(|| {
            div()
                .w_full()
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(18.))
                .text_color(rgb(p.muted))
                .child(text)
        })
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(around(place.shown_before()))
        .child(code_card(code, p, sel))
        .children(around(place.shown_after()))
        .into_any_element()
}

struct CodeBlock<'a> {
    scope: &'a str,
    block_id: String,
    language: Option<String>,
    text: &'a str,
    join: &'static str,
    fill: u32,
}

fn code_card(code: CodeBlock<'_>, p: Palette, sel: &SelectionRenderCtx<'_>) -> Div {
    let CodeBlock {
        scope,
        block_id,
        language,
        text,
        join,
        fill,
    } = code;
    let (styled_code, full) = colored_code_styled_text(language.as_deref(), text, p);
    let lang_label = code::language_label(language.as_deref());
    let code_el = sel.selectable(SelectableSegmentSpec {
        scope: scope.to_string(),
        text: styled_code,
        display_text: full,
        spans: Vec::new(),
        labels: Vec::new(),
        block_kind: BlockKind::CodeLine { block_id, language },
        join_plain: Cow::Borrowed(join),
        join_markdown: Cow::Borrowed(join),
        links: Vec::new(),
    });
    div()
        .w_full()
        .rounded(px(style::RADIUS_S))
        .bg(rgb(fill))
        .px(px(10.))
        .py(px(7.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .when_some(lang_label, |card, lang| {
            card.child(
                div()
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::META))
                    .text_color(rgb(p.muted))
                    .child(lang),
            )
        })
        .child(
            div()
                .w_full()
                .font(literal_font(p.mono))
                .text_size(p.mono.px(style::SMALL))
                .line_height(p.mono.line(18.))
                .text_color(rgb(p.text))
                .child(code_el),
        )
}

pub(super) fn message_bubble(
    scope: &str,
    text: String,
    p: Palette,
    sources: &QuoteSources<'_>,
    sel: &SelectionRenderCtx<'_>,
) -> Div {
    message_bubble_with(scope, text, Vec::new(), false, p, sources, sel)
}

/// A person's message, with each quote's pictures set under its source line.
pub(super) fn message_bubble_with(
    scope: &str,
    text: String,
    pictures: Vec<Option<Div>>,
    wide: bool,
    p: Palette,
    sources: &QuoteSources<'_>,
    sel: &SelectionRenderCtx<'_>,
) -> Div {
    let blocks = bubble_quotes(parse_bubble_blocks(&text));
    let quotes = blocks.iter().any(|(quote, _)| quote.is_some());
    let mut pictures = pictures.into_iter();
    let bubble = format!("bubble-{scope}");
    let padding = px(14.);
    let mut said = div()
        .debug_selector(move || bubble.clone())
        .when(quotes && !wide, |d| d.w(relative(0.86)))
        .when(quotes && wide, |d| d.min_w(px(320.)))
        .max_w(relative(0.86))
        .px(padding)
        .py(px(if quotes { 12. } else { 9. }))
        .rounded(px(style::RADIUS_L))
        .bg(rgb(bubble_fill(p)))
        .flex()
        .flex_col()
        .gap(px(if quotes { 16. } else { 6. }))
        .text_size(p.interface.px(style::BODY))
        .line_height(p.interface.line(style::BODY_LINE))
        .text_color(rgb(p.text));
    let mut within = p;
    within.canvas = bubble_fill(p);
    within.surface = style::mix(bubble_fill(p), p.text, if p.is_dark() { 0.22 } else { 0.1 });

    let rail = || {
        div()
            .w_full()
            .pl(px(10.))
            .border_l_2()
            .border_color(rgb(style::mix(p.focus, p.line, 0.35)))
            .flex()
            .flex_col()
            .gap(px(4.))
    };
    let mut said_words = false;
    let mut unit: Option<(usize, Div, Vec<AnyElement>)> = None;
    let mut from_outside = None;
    let mut from_thread: Option<(usize, Box<QuotePlace>)> = None;
    let whole = |quoted: Div, comment: Vec<AnyElement>| {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(quoted)
            .children(comment)
    };
    for (block_ix, (quote, block)) in blocks.into_iter().enumerate() {
        let block_join = if said_words { "\n\n" } else { "" };
        said_words |= !matches!(block, BubbleBlock::Source { .. });
        if unit.as_ref().map(|(of, _, _)| *of) != quote
            && let Some((_, quoted, comment)) = unit.take()
        {
            said = said.child(whole(quoted, comment));
        }
        let own_words = matches!(block, BubbleBlock::Text(_));
        if matches!(block, BubbleBlock::Source { .. }) {
            from_outside = quote;
        }
        if let (BubbleBlock::Thread(place), Some(of)) = (&block, quote) {
            from_thread = Some((of, place.clone()));
        }
        let as_written = quote.is_some() && from_outside == quote;
        let around = from_thread
            .as_ref()
            .filter(|(of, _)| quote == Some(*of))
            .map(|(_, place)| place.as_ref());
        let piece: AnyElement = match block {
            BubbleBlock::Thread(place) => thread_source(scope, &place, Cow::Borrowed(block_join), within, sel),
            BubbleBlock::Quote(quoted) if let Some(place) = around => {
                thread_excerpt(scope, place, &quoted, Cow::Borrowed(block_join), within, sel)
            }
            BubbleBlock::Code {
                language,
                text: code_text,
            } if let Some(place) = around => thread_code(
                place,
                CodeBlock {
                    scope,
                    block_id: format!("{scope}-code-{block_ix}"),
                    language,
                    text: &code_text,
                    join: block_join,
                    fill: style::mix(bubble_fill(p), p.canvas, 0.55),
                },
                within,
                sel,
            ),
            BubbleBlock::Source { label, details } => quote_source(
                format!("{scope}-source-{block_ix}"),
                label,
                details,
                pictures.next().flatten(),
                p,
                sources,
            )
            .into_any_element(),
            BubbleBlock::Text(chunk) => {
                let mut col = div().w_full().flex().flex_col();
                let mut had_segment = false;
                let mut pending_blanks = 0usize;
                for line in chunk.split('\n') {
                    if line.is_empty() {
                        if had_segment {
                            pending_blanks += 1;
                        }
                        col = col.child(div().h(p.interface.line(style::BODY_LINE)).into_any_element());
                    } else {
                        let join: Cow<'static, str> = if !had_segment {
                            Cow::Borrowed(block_join)
                        } else if pending_blanks == 0 {
                            Cow::Borrowed("\n")
                        } else {
                            Cow::Owned("\n".repeat(pending_blanks + 1))
                        };
                        had_segment = true;
                        pending_blanks = 0;
                        col = col.child(styled_in_folder(
                            StyledLineSpec {
                                scope,
                                line: &markdown::code_spans(line),
                                palette: within,
                                weight: FontWeight::NORMAL,
                                block_kind: BlockKind::Plain,
                                join_plain: join.clone(),
                                join_markdown: join,
                            },
                            sel,
                            sel.folder,
                            padding,
                        ));
                    }
                }
                col.into_any_element()
            }
            BubbleBlock::Quote(quoted) => {
                let mut quote_palette = within;
                quote_palette.text = p.muted;
                let line = if as_written {
                    markdown::Line {
                        text: quoted,
                        spans: Vec::new(),
                    }
                } else {
                    markdown::line(&quoted)
                };
                div()
                    .w_full()
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.muted))
                    .child(styled_selectable(
                        StyledLineSpec {
                            scope,
                            line: &line,
                            palette: quote_palette,
                            weight: FontWeight::NORMAL,
                            block_kind: BlockKind::Quote,
                            join_plain: Cow::Borrowed(block_join),
                            join_markdown: Cow::Borrowed(block_join),
                        },
                        sel,
                    ))
                    .into_any_element()
            }
            BubbleBlock::Code {
                language,
                text: code_text,
            } => code_card(
                CodeBlock {
                    scope,
                    block_id: format!("{scope}-code-{block_ix}"),
                    language,
                    text: &code_text,
                    join: block_join,
                    fill: style::mix(bubble_fill(p), p.canvas, 0.55),
                },
                within,
                sel,
            )
            .into_any_element(),
        };
        match quote {
            Some(of) => {
                let (_, quoted, mut comment) = unit.take().unwrap_or_else(|| (of, rail(), Vec::new()));
                unit = Some(if own_words {
                    comment.push(piece);
                    (of, quoted, comment)
                } else {
                    (of, quoted.child(piece), comment)
                });
            }
            None => said = said.child(piece),
        }
    }
    if let Some((_, quoted, comment)) = unit {
        said = said.child(whole(quoted, comment));
    }
    div().w_full().flex().justify_end().child(said)
}

/// What a block of code needs of the drawer to draw its controls: who to
/// tell of a click, and how the person left each block.
pub(crate) struct CodeView<'a> {
    view: WeakEntity<AgentSurface>,
    unwrapped: &'a std::collections::HashSet<String>,
    copied: Option<&'a str>,
    frame: &'a std::rc::Rc<std::cell::RefCell<ControlFrame>>,
}

/// The colour of a kind of code, from the desktop theme's terminal colours.
fn code_colour(kind: code::Kind, p: Palette) -> u32 {
    match kind {
        code::Kind::Plain => p.text,
        code::Kind::Comment => p.muted,
        code::Kind::String => p.terminal(2),
        code::Kind::Constant => p.terminal(1),
        code::Kind::Keyword => p.terminal(5),
        code::Kind::Function => p.terminal(4),
        code::Kind::Type => p.terminal(6),
        code::Kind::Variable => p.terminal(3),
    }
}

fn code_action(button: Stateful<Div>, activate: impl Fn(&mut App) + 'static) -> Stateful<Div> {
    let enter = std::rc::Rc::new(activate);
    let click = enter.clone();
    button
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
        .on_click(move |_, _, cx| click(cx))
        .on_action(move |_: &SendMessage, _, cx| {
            cx.stop_propagation();
            enter(cx);
        })
}

struct CodeBlockSpec<'a> {
    scope: &'a str,
    id: String,
    language: Option<&'a str>,
    text: String,
    join: &'static str,
    palette: Palette,
}

/// A block of code: its language, a control that wraps its lines or lets
/// them run, a control that copies it as written, and the code in its
/// language's colours.
fn code_block(spec: CodeBlockSpec<'_>, view: &CodeView, sel: &SelectionRenderCtx<'_>) -> Div {
    let CodeBlockSpec {
        scope,
        id,
        language,
        text,
        join,
        palette: p,
    } = spec;
    let wraps = !view.unwrapped.contains(&id);
    let copied = view.copied == Some(id.as_str());
    let (styled_code, full) = colored_code_styled_text(language, &text, p);
    let code_el = sel.selectable(SelectableSegmentSpec {
        scope: scope.to_string(),
        text: styled_code,
        display_text: full,
        spans: Vec::new(),
        labels: Vec::new(),
        block_kind: BlockKind::CodeLine {
            block_id: id.clone(),
            language: language.map(str::to_string),
        },
        join_plain: Cow::Borrowed(join),
        join_markdown: Cow::Borrowed(join),
        links: Vec::new(),
    });
    let lines = div()
        .w_full()
        .when(!wraps, gpui::Styled::whitespace_nowrap)
        .child(code_el);
    let wrap = {
        let (surface, block) = (view.view.clone(), id.clone());
        let tip = if wraps {
            "Turn off line wrapping"
        } else {
            "Wrap long lines"
        };
        let ink = if wraps { style::accent_ink(p) } else { p.muted };
        let button = style::icon_control(
            SharedString::from(format!("wrap-{id}")),
            "Wrap long lines".into(),
            true,
            p,
        )
        .aria_toggled(if wraps { Toggled::True } else { Toggled::False })
        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
        .child(icon("wrap", ink, 16.))
        .child(tracked(view.frame, format!("wrap:{id}"), true));
        code_action(button, move |cx| {
            let _ = surface.update(cx, |this, cx| this.toggle_code_wrap(block.clone(), cx));
        })
    };
    let copy = {
        let (surface, block) = (view.view.clone(), id.clone());
        let button = style::icon_button(
            SharedString::from(format!("copy-{id}")),
            if copied { "check" } else { "copy" },
            if copied { "Copied" } else { "Copy" },
            true,
            p,
        )
        .child(tracked(view.frame, format!("copy:{id}"), true));
        code_action(button, move |cx| {
            let _ = surface.update(cx, |this, cx| this.copy_code(block.clone(), text.clone(), cx));
        })
    };
    div()
        .w_full()
        .rounded(px(style::RADIUS_M))
        .bg(rgb(style::block_fill(p)))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(p.grow(32.))
                .pl(px(12.))
                .pr(px(2.))
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font(literal_font(p.mono))
                        .text_size(p.mono.px(style::META))
                        .line_height(p.mono.line(16.))
                        .text_color(rgb(p.muted))
                        .text_ellipsis()
                        .child(code::language_label(language).unwrap_or_default()),
                )
                .child(wrap)
                .child(copy),
        )
        .child(
            div()
                .id(SharedString::from(format!("code-{id}")))
                .w_full()
                .px(px(12.))
                .pb(px(10.))
                .when(!wraps, gpui::StatefulInteractiveElement::overflow_x_scroll)
                .font(literal_font(p.mono))
                .text_size(p.mono.px(style::SMALL))
                .line_height(p.mono.line(19.))
                .text_color(rgb(p.text))
                .child(lines),
        )
}

/// A part of a reply as blocks, with a card for each of its videos.
pub(super) struct ReplyPart {
    pub(super) blocks: Vec<markdown::Block>,
    pub(super) cards: Vec<Div>,
}

impl From<Vec<markdown::Block>> for ReplyPart {
    fn from(blocks: Vec<markdown::Block>) -> Self {
        Self {
            blocks,
            cards: Vec::new(),
        }
    }
}

pub(super) fn answer_blocks(
    prefix: &str,
    blocks: impl Into<ReplyPart>,
    p: Palette,
    code: &CodeView,
    sel: &SelectionRenderCtx<'_>,
) -> Div {
    answer_blocks_at(prefix, blocks, p, style::BODY, style::BODY_LINE, code, sel)
}

pub(super) fn answer_blocks_at(
    prefix: &str,
    blocks: impl Into<ReplyPart>,
    p: Palette,
    size: f32,
    line: f32,
    code: &CodeView,
    sel: &SelectionRenderCtx<'_>,
) -> Div {
    let ReplyPart { blocks, cards } = blocks.into();
    let mut cards: Vec<Option<Div>> = cards.into_iter().map(Some).collect();
    let mut out = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .text_size(p.interface.px(size))
        .line_height(p.interface.line(line))
        .text_color(rgb(p.text));
    for (block_ix, block) in blocks.into_iter().enumerate() {
        let id = format!("{prefix}-{block_ix}");
        let join = if block_ix == 0 { "" } else { "\n\n" };
        let unavailable = matches!(block, markdown::Block::UnavailablePicture(_));
        out = out.child(match block {
            markdown::Block::Paragraph(line) | markdown::Block::UnavailablePicture(line) => div()
                .w_full()
                .child(styled_selectable(
                    StyledLineSpec {
                        scope: prefix,
                        line: &line,
                        palette: p,
                        weight: FontWeight::NORMAL,
                        block_kind: BlockKind::Plain,
                        join_plain: Cow::Borrowed(join),
                        join_markdown: Cow::Borrowed(join),
                    },
                    sel,
                ))
                .when(unavailable, |row| {
                    row.child(div().text_color(rgb(p.muted)).child("Couldn’t load this picture."))
                }),
            markdown::Block::Heading { level, line } => {
                let size = match level {
                    1 => style::HEADING,
                    2 => style::TITLE,
                    _ => style::BODY,
                };
                div()
                    .w_full()
                    .pt(px(6.))
                    .text_size(p.interface.px(size))
                    .line_height(p.interface.line((size * 1.35).round()))
                    .child(styled_selectable(
                        StyledLineSpec {
                            scope: prefix,
                            line: &line,
                            palette: p,
                            weight: FontWeight::SEMIBOLD,
                            block_kind: BlockKind::Heading(level),
                            join_plain: Cow::Borrowed(join),
                            join_markdown: Cow::Borrowed(join),
                        },
                        sel,
                    ))
            }
            markdown::Block::Code { language, text } => code_block(
                CodeBlockSpec {
                    scope: prefix,
                    id,
                    language: language.as_deref(),
                    text,
                    join,
                    palette: p,
                },
                code,
                sel,
            ),
            markdown::Block::List(items) => {
                let mut list = div().w_full().flex().flex_col().gap(px(4.));
                for (item_ix, item) in items.into_iter().enumerate() {
                    let item_join = if item_ix == 0 { join } else { "\n" };
                    let marker = item.marker.clone();
                    list = list.child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .pl(px(4. + item.depth as f32 * 16.))
                            .child(
                                div()
                                    .flex_none()
                                    .min_w(p.grow(14.))
                                    .text_color(rgb(p.muted))
                                    .child(item.marker),
                            )
                            .child(div().flex_1().min_w_0().child(styled_selectable(
                                StyledLineSpec {
                                    scope: prefix,
                                    line: &item.line,
                                    palette: p,
                                    weight: FontWeight::NORMAL,
                                    block_kind: BlockKind::ListItem {
                                        depth: item.depth,
                                        marker,
                                    },
                                    join_plain: Cow::Borrowed(item_join),
                                    join_markdown: Cow::Borrowed(item_join),
                                },
                                sel,
                            ))),
                    );
                }
                list
            }
            markdown::Block::Quote { line, lead_in } => {
                let source = lead_in
                    .as_deref()
                    .filter(|_| prefix.starts_with(ARCHIVED_SCOPE))
                    .and_then(QuotePlace::parse_header);
                let folder = source
                    .as_ref()
                    .map_or(sel.folder, |place| sel.quote_folder(&place.thread));
                div()
                    .w_full()
                    .pl(px(12.))
                    .border_l_2()
                    .border_color(rgb(style::mix(p.canvas, p.muted, 0.46)))
                    .text_color(rgb(p.muted))
                    .child(styled_in_folder(
                        StyledLineSpec {
                            scope: prefix,
                            line: &line,
                            palette: p,
                            weight: FontWeight::NORMAL,
                            block_kind: BlockKind::Quote,
                            join_plain: Cow::Borrowed(join),
                            join_markdown: Cow::Borrowed(join),
                        },
                        sel,
                        folder,
                        px(0.),
                    ))
            }
            markdown::Block::Table(rows) => {
                let (headed, rows) = markdown::table_cells(&rows);
                let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
                let rule = style::hairline(p);
                let mut table = div()
                    .w_full()
                    .rounded(px(style::RADIUS_M))
                    .border_1()
                    .border_color(rgb(rule))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(20.));
                let mut first_cell = true;
                for (row_ix, cells) in rows.into_iter().enumerate() {
                    let head = headed && row_ix == 0;
                    let mut row = div()
                        .w_full()
                        .flex()
                        .when(row_ix > 0, |r| r.border_t_1().border_color(rgb(rule)))
                        .when(head, |r| r.bg(rgb(style::block_fill(p))));
                    for (cell_ix, cell) in cells.into_iter().enumerate() {
                        let weight = if head { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
                        let line = markdown::line(&cell);
                        let (cell_join_plain, cell_join_md) = if first_cell {
                            (join, join)
                        } else if cell_ix == 0 {
                            ("\n", "\n")
                        } else {
                            ("\t", " | ")
                        };
                        if !line.text.is_empty() {
                            first_cell = false;
                        }
                        row = row.child(div().flex_1().min_w_0().px(px(12.)).py(px(6.)).child(styled_selectable(
                            StyledLineSpec {
                                scope: prefix,
                                line: &line,
                                palette: p,
                                weight,
                                block_kind: BlockKind::TableCell {
                                    table_ix: block_ix,
                                    row_ix,
                                    col_ix: cell_ix,
                                    col_count,
                                    headed,
                                },
                                join_plain: Cow::Borrowed(cell_join_plain),
                                join_markdown: Cow::Borrowed(cell_join_md),
                            },
                            sel,
                        )));
                    }
                    table = table.child(row);
                }
                table
            }
            markdown::Block::Rule => div().w_full().h(px(1.)).bg(rgb(style::hairline(p))),
            markdown::Block::Video { index, embed } => div()
                .relative()
                .w_full()
                .child(
                    div()
                        .absolute()
                        .size_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(sel.selectable_plain(prefix, embed, join)),
                )
                .children(cards.get_mut(index).and_then(Option::take)),
        });
    }
    out
}

impl AgentSurface {
    pub(super) fn selection_render_ctx<'a>(
        &'a self,
        state: &'a agent::AgentState,
        scroll: &'a ScrollHandle,
        p: crate::theme::Palette,
        cx: &Context<Self>,
    ) -> SelectionRenderCtx<'a> {
        let mut highlight: Hsla = rgb(p.focus).into();
        highlight.a = if p.is_dark() { 0.34 } else { 0.24 };
        SelectionRenderCtx::new(
            cx.entity().downgrade(),
            self.quote_selection(),
            &self.frame,
            state,
            scroll,
            highlight,
        )
    }

    pub(super) fn quote_sources(&self, cx: &Context<Self>) -> QuoteSources<'_> {
        QuoteSources {
            view: cx.entity().downgrade(),
            shown: self.quote_details_shown(),
        }
    }

    pub(super) fn code_view(&self, cx: &Context<Self>) -> CodeView<'_> {
        CodeView {
            view: cx.entity().downgrade(),
            unwrapped: &self.unwrapped_code,
            copied: self.copied_code.as_deref(),
            frame: &self.frame,
        }
    }
}
