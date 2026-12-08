// SPDX-License-Identifier: MIT
use super::*;

fn bubble_fill(p: Palette) -> u32 {
    if p.is_dark() {
        p.surface
    } else {
        style::mix(p.surface, p.line, 0.28)
    }
}

pub(super) fn styled(id: String, line: &markdown::Line, p: Palette, weight: FontWeight) -> AnyElement {
    if line.text.is_empty() {
        return div().into_any_element();
    }
    let plain = |weight: FontWeight| {
        let mut face = style::face();
        face.weight = weight;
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
            font("IBM Plex Mono")
        } else if look.strong {
            plain(FontWeight::BOLD)
        } else if look.emphasis {
            plain(FontWeight::SEMIBOLD)
        } else {
            plain(weight)
        };
        let color: Hsla = rgb(if look.link.is_some() { p.focus } else { p.text }).into();
        TextRun {
            len,
            font: face,
            color,
            background_color: look.code.then(|| rgb(style::block_fill(p)).into()),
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
    let mut link_ranges: Vec<std::ops::Range<usize>> = Vec::new();
    let mut link_urls: Vec<String> = Vec::new();
    let mut at = 0;
    for span in &line.spans {
        if span.range.start > at {
            let chunk = &line.text[at..span.range.start];
            display.push_str(chunk);
            runs.push(run(chunk.len(), None));
        }
        let start_in_display = display.len();
        let chunk = &line.text[span.range.clone()];
        display.push_str(chunk);
        runs.push(run(chunk.len(), Some(&span.look)));
        if let Some(url) = &span.look.link {
            if chunk != url.as_str() {
                let suffix = format!(" ({url})");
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
            link_ranges.push(start_in_display..display.len());
            link_urls.push(url.clone());
        }
        at = span.range.end;
    }
    if at < line.text.len() {
        let chunk = &line.text[at..];
        display.push_str(chunk);
        runs.push(run(chunk.len(), None));
    }
    let text = StyledText::new(display).with_runs(runs);
    if link_ranges.is_empty() {
        text.into_any_element()
    } else {
        InteractiveText::new(SharedString::from(id), text)
            .on_click(link_ranges, move |ix, _, cx| {
                if let Some(url) = link_urls.get(ix) {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                }
            })
            .into_any_element()
    }
}

/// What a turn a wait started says of it, from the first line of the
/// message Lever wrote for it.
/// A line of what the person typed, with what they put between backticks
/// as code. Nothing else they typed is taken for markup.
pub(crate) fn code_spans(source: &str) -> markdown::Line {
    let mut text = String::new();
    let mut spans = Vec::new();
    let mut rest = source;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        match after.find('`') {
            None => break,
            // Two backticks with nothing between them are two backticks.
            Some(0) => {
                text.push_str(&rest[..open + 2]);
                rest = &after[1..];
            }
            Some(close) => {
                text.push_str(&rest[..open]);
                let start = text.len();
                text.push_str(&after[..close]);
                spans.push(markdown::Span {
                    range: start..text.len(),
                    look: markdown::Look {
                        code: true,
                        ..Default::default()
                    },
                });
                rest = &after[close + 1..];
            }
        }
    }
    text.push_str(rest);
    markdown::Line { text, spans }
}

pub(super) fn message_bubble(text: String, p: Palette) -> Div {
    let mut said = div()
        .max_w(relative(0.86))
        .px(px(14.))
        .py(px(9.))
        .rounded(px(style::RADIUS_L))
        .bg(rgb(bubble_fill(p)))
        .flex()
        .flex_col()
        .text_size(px(style::BODY))
        .line_height(px(style::BODY_LINE))
        .text_color(rgb(p.text));
    // Treat bubble fill as canvas so inline code spans contrast against the bubble.
    let mut within = p;
    within.canvas = bubble_fill(p);
    within.surface = style::mix(bubble_fill(p), p.text, 0.22);
    for (at, line) in text.split('\n').enumerate() {
        said = said.child(if line.is_empty() {
            div().h(px(style::BODY_LINE)).into_any_element()
        } else {
            styled(format!("said-{at}"), &code_spans(line), within, FontWeight::NORMAL)
        });
    }
    div().w_full().flex().justify_end().child(said)
}

/// Whether the drawer can currently offer "Send again" on a failed turn:
/// Lever is reachable, sending is allowed, and no structured question owns the composer.
pub(crate) fn table_cells(rows: &[String]) -> (bool, Vec<Vec<String>>) {
    let is_rule = |row: &str| {
        let row = row.trim();
        row.contains('-') && row.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
    };
    let headed = rows.get(1).is_some_and(|row| is_rule(row));
    let cells = rows
        .iter()
        .enumerate()
        .filter(|(at, _)| !(headed && *at == 1))
        .map(|(_, row)| {
            let row = row.trim();
            let row = row.strip_prefix('|').unwrap_or(row);
            let row = match row.strip_suffix('|') {
                Some(rest) if !rest.ends_with('\\') => rest,
                _ => row,
            };
            split_cells(row)
        })
        .collect();
    (headed, cells)
}

/// A table row's cells. A pipe after a backslash is part of its cell, and
/// stays escaped for the line's own reading to undo.
fn split_cells(row: &str) -> Vec<String> {
    let mut cells = vec![String::new()];
    let mut escaped = false;
    for c in row.chars() {
        if c == '|' && !escaped {
            cells.push(String::new());
        } else if let Some(cell) = cells.last_mut() {
            cell.push(c);
        }
        escaped = c == '\\' && !escaped;
    }
    cells.into_iter().map(|cell| cell.trim().to_string()).collect()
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

/// A block of code: its language, a control that wraps its lines or lets
/// them run, a control that copies it as written, and the code in its
/// language's colours.
fn code_block(id: String, language: Option<&str>, text: String, p: Palette, view: &CodeView) -> Div {
    let wraps = !view.unwrapped.contains(&id);
    let copied = view.copied == Some(id.as_str());
    let mono = font("IBM Plex Mono");
    let mut lines = div().flex().flex_col().when(!wraps, gpui::Styled::whitespace_nowrap);
    let coloured = code::lines(language, &text);
    if coloured.is_empty() {
        lines = lines.child(" ");
    }
    for parts in coloured.iter() {
        let shown: String = parts.iter().map(|(part, _)| part.as_str()).collect();
        lines = lines.child(if shown.is_empty() {
            div().child(" ").into_any_element()
        } else {
            let runs = parts
                .iter()
                .map(|(part, kind)| TextRun {
                    len: part.len(),
                    font: mono.clone(),
                    color: rgb(code_colour(*kind, p)).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                })
                .collect();
            StyledText::new(shown).with_runs(runs).into_any_element()
        });
    }
    let wrap = {
        let (surface, block) = (view.view.clone(), id.clone());
        style::icon_button(
            SharedString::from(format!("wrap-{id}")),
            "wrap",
            if wraps { "Let long lines run" } else { "Wrap long lines" },
            true,
            p,
        )
        .when(wraps, |b| b.bg(rgb(style::mix(style::block_fill(p), p.text, 0.1))))
        .child(tracked(view.frame, format!("wrap:{id}"), true))
        .on_click(move |_, _, cx| {
            let _ = surface.update(cx, |this, cx| this.toggle_code_wrap(block.clone(), cx));
        })
    };
    let copy = {
        let (surface, block, code) = (view.view.clone(), id.clone(), text.clone());
        style::icon_button(
            SharedString::from(format!("copy-{id}")),
            if copied { "check" } else { "copy" },
            if copied { "Copied" } else { "Copy" },
            true,
            p,
        )
        .child(tracked(view.frame, format!("copy:{id}"), true))
        .on_click(move |_, _, cx| {
            let _ = surface.update(cx, |this, cx| this.copy_code(block.clone(), code.clone(), cx));
        })
    };
    div()
        .w_full()
        .rounded(px(style::RADIUS_M))
        .bg(rgb(style::block_fill(p)))
        .border_1()
        .border_color(rgb(style::hairline(p)))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(px(32.))
                .pl(px(12.))
                .pr(px(2.))
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family("IBM Plex Mono")
                        .text_size(px(style::META))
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
                .font_family("IBM Plex Mono")
                .text_size(px(style::SMALL))
                .line_height(px(19.))
                .text_color(rgb(p.text))
                .child(lines),
        )
}

pub(super) fn answer_blocks(prefix: &str, text: &str, p: Palette, code: &CodeView) -> Div {
    answer_blocks_at(prefix, text, p, style::BODY, style::BODY_LINE, code)
}

/// What the Agent said between its acts, on the way to its answer: smaller
/// and quieter than the answer, so the two read apart.
pub(super) fn said_blocks(prefix: &str, text: &str, p: Palette, code: &CodeView) -> Div {
    let mut quiet = p;
    quiet.text = p.muted;
    answer_blocks_at(prefix, text, quiet, style::SMALL, SAID_LINE, code).py(px(2.))
}

/// The line height of what the Agent said between its acts.
const SAID_LINE: f32 = 18.;

pub(super) fn answer_blocks_at(prefix: &str, text: &str, p: Palette, size: f32, line: f32, code: &CodeView) -> Div {
    let mut out = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .text_size(px(size))
        .line_height(px(line))
        .text_color(rgb(p.text));
    for (block_ix, block) in markdown::blocks(text).into_iter().enumerate() {
        let id = format!("{prefix}-{block_ix}");
        out = out.child(match block {
            markdown::Block::Paragraph(line) => div().w_full().child(styled(id, &line, p, FontWeight::NORMAL)),
            markdown::Block::Heading { level, line } => {
                let size = match level {
                    1 => style::HEADING,
                    2 => style::TITLE,
                    _ => style::BODY,
                };
                div()
                    .w_full()
                    .pt(px(6.))
                    .text_size(px(size))
                    .line_height(px((size * 1.35).round()))
                    .child(styled(id, &line, p, FontWeight::SEMIBOLD))
            }
            markdown::Block::Code { language, text } => code_block(id, language.as_deref(), text, p, code),
            markdown::Block::List(items) => {
                let mut list = div().w_full().flex().flex_col().gap(px(4.));
                for (item_ix, item) in items.into_iter().enumerate() {
                    let item_id = format!("{id}-{item_ix}");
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
                                    .min_w(px(14.))
                                    .text_color(rgb(p.muted))
                                    .child(item.marker),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(styled(item_id, &item.line, p, FontWeight::NORMAL)),
                            ),
                    );
                }
                list
            }
            markdown::Block::Quote(line) => div()
                .w_full()
                .pl(px(12.))
                .border_l_2()
                .border_color(rgb(p.line))
                .text_color(rgb(p.muted))
                .child(styled(id, &line, p, FontWeight::NORMAL)),
            markdown::Block::Table(rows) => {
                let (headed, rows) = table_cells(&rows);
                let rule = style::hairline(p);
                let mut table = div()
                    .w_full()
                    .rounded(px(style::RADIUS_M))
                    .border_1()
                    .border_color(rgb(rule))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .text_size(px(style::UI))
                    .line_height(px(20.));
                for (row_ix, cells) in rows.into_iter().enumerate() {
                    let head = headed && row_ix == 0;
                    let mut row = div()
                        .w_full()
                        .flex()
                        .when(row_ix > 0, |r| r.border_t_1().border_color(rgb(rule)))
                        .when(head, |r| r.bg(rgb(style::block_fill(p))));
                    for (cell_ix, cell) in cells.into_iter().enumerate() {
                        let weight = if head { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
                        row = row.child(div().flex_1().min_w_0().px(px(12.)).py(px(6.)).child(styled(
                            format!("{id}-{row_ix}-{cell_ix}"),
                            &markdown::line(&cell),
                            p,
                            weight,
                        )));
                    }
                    table = table.child(row);
                }
                table
            }
            markdown::Block::Rule => div().w_full().h(px(1.)).bg(rgb(style::hairline(p))),
        });
    }
    out
}

impl AgentSurface {
    pub(super) fn code_view(&self, cx: &Context<Self>) -> CodeView<'_> {
        CodeView {
            view: cx.entity().downgrade(),
            unwrapped: &self.unwrapped_code,
            copied: self.copied_code.as_deref(),
            frame: &self.frame,
        }
    }
}
