// SPDX-License-Identifier: MIT
//! Pure string-and-offset Markdown editing helpers for the composer:
//! fenced code block detection, list continuation/exit/renumbering on
//! `Shift+Enter`, list indent/outdent on `Tab`/`Shift+Tab`, and inline
//! backtick pairing/wrapping.

use std::ops::Range;

/// A single atomic buffer replacement and resulting selection (in UTF-8 byte offsets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TextEdit {
    pub range: Range<usize>,
    pub replacement: String,
    pub selection_after: Range<usize>,
}

/// Result of attempting a `Tab` or `Shift+Tab` list indent/outdent operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ListTabOutcome {
    NotOnList,
    NoOp,
    Edit(TextEdit),
}

/// Fenced code block state of a single line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FenceState {
    Outside,
    OpenFence { open_indent_cols: usize },
    Inside { open_indent_cols: usize },
    CloseFence { open_indent_cols: usize },
}

impl FenceState {
    pub(super) fn is_fenced(self) -> bool {
        !matches!(self, Self::Outside)
    }

    fn is_indented_fence(self) -> bool {
        match self {
            Self::Outside => false,
            Self::OpenFence { open_indent_cols }
            | Self::Inside { open_indent_cols }
            | Self::CloseFence { open_indent_cols } => open_indent_cols > 0,
        }
    }
}

/// Line metadata for a single `\n`-delimited line inside the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LineSpan {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListKind {
    Bullet(char),
    Ordered {
        number: u64,
        delimiter: char,
        digits_start: usize,
        digits_end: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ListLine {
    pub indent_bytes: usize,
    pub indent_cols: usize,
    pub marker_end: usize,
    pub content_start: usize,
    pub kind: ListKind,
    pub task: Option<bool>,
}

impl ListLine {
    pub(super) fn is_empty_content(self, line: &str) -> bool {
        line[self.content_start..].trim().is_empty()
    }

    pub(super) fn content_indent_cols(self) -> usize {
        self.indent_cols + (self.marker_end - self.indent_bytes)
    }

    fn marker_prefix(self, next_number: Option<u64>) -> String {
        let mut out = match self.kind {
            ListKind::Bullet(ch) => format!("{ch} "),
            ListKind::Ordered { number, delimiter, .. } => {
                let n = next_number.unwrap_or(number);
                format!("{n}{delimiter} ")
            }
        };
        if self.task.is_some() {
            out.push_str("[ ] ");
        }
        out
    }

    fn ordered_delimiter(self) -> Option<char> {
        match self.kind {
            ListKind::Ordered { delimiter, .. } => Some(delimiter),
            ListKind::Bullet(_) => None,
        }
    }
}

pub(super) fn line_spans(text: &str) -> Vec<LineSpan> {
    let mut spans = Vec::new();
    let mut start = 0;
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            spans.push(LineSpan { start, end: idx });
            start = idx + 1;
        }
    }
    spans.push(LineSpan { start, end: text.len() });
    spans
}

pub(super) fn leading_ws_len(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ' || b == b'\t').count()
}

pub(super) fn indent_cols(ws: &str) -> usize {
    ws.bytes().map(|b| if b == b'\t' { 4 } else { 1 }).sum()
}

fn parse_fence_run(line: &str) -> Option<(usize, u8, usize, &str)> {
    let indent = leading_ws_len(line);
    let rest = &line[indent..];
    let first = *rest.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let len = rest.bytes().take_while(|&b| b == first).count();
    if len < 3 {
        return None;
    }
    Some((indent, first, len, &rest[len..]))
}

/// Scans `text` for CommonMark-style fenced code blocks (` ``` ` or `~~~`) and
/// returns per-line fence states and half-open line-index block ranges.
pub(super) fn scan_fenced_blocks(text: &str) -> (Vec<FenceState>, Vec<Range<usize>>) {
    let spans = line_spans(text);
    let mut states = Vec::with_capacity(spans.len());
    let mut blocks = Vec::new();
    let mut open: Option<(usize, u8, usize, usize)> = None;

    for (idx, span) in spans.iter().enumerate() {
        let line = &text[span.start..span.end];
        match open {
            None => {
                if let Some((indent, ch, len, trailing)) = parse_fence_run(line)
                    && (ch != b'`' || !trailing.contains('`'))
                {
                    let open_cols = indent_cols(&line[..indent]);
                    open = Some((idx, ch, len, open_cols));
                    states.push(FenceState::OpenFence {
                        open_indent_cols: open_cols,
                    });
                } else {
                    states.push(FenceState::Outside);
                }
            }
            Some((start_line, open_char, open_len, open_cols)) => {
                if let Some((_, ch, len, trailing)) = parse_fence_run(line)
                    && ch == open_char
                    && len >= open_len
                    && trailing.trim().is_empty()
                {
                    states.push(FenceState::CloseFence {
                        open_indent_cols: open_cols,
                    });
                    blocks.push(start_line..idx + 1);
                    open = None;
                } else {
                    states.push(FenceState::Inside {
                        open_indent_cols: open_cols,
                    });
                }
            }
        }
    }

    if let Some((start_line, _, _, _)) = open {
        blocks.push(start_line..spans.len());
    }

    (states, blocks)
}

pub(super) fn parse_list_line(line: &str) -> Option<ListLine> {
    let indent_bytes = leading_ws_len(line);
    let indent_cols = indent_cols(&line[..indent_bytes]);
    let rest = &line[indent_bytes..];
    let bytes = rest.as_bytes();
    let first = *bytes.first()?;

    let (kind, after_marker_rel) = if matches!(first, b'-' | b'*' | b'+') {
        let ws = *bytes.get(1)?;
        if ws != b' ' && ws != b'\t' {
            return None;
        }
        (ListKind::Bullet(first as char), 2)
    } else if first.is_ascii_digit() {
        let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let delim = *bytes.get(digits)?;
        if delim != b'.' && delim != b')' {
            return None;
        }
        let ws = *bytes.get(digits + 1)?;
        if ws != b' ' && ws != b'\t' {
            return None;
        }
        let number = rest[..digits].parse::<u64>().ok()?;
        (
            ListKind::Ordered {
                number,
                delimiter: delim as char,
                digits_start: indent_bytes,
                digits_end: indent_bytes + digits,
            },
            digits + 2,
        )
    } else {
        return None;
    };

    let marker_end = indent_bytes + after_marker_rel;
    let after_marker = &line[marker_end..];
    let (task, content_start) = if let Some(after_box) = after_marker.strip_prefix("[ ]") {
        if after_box.is_empty() {
            (Some(false), marker_end + 3)
        } else if after_box.starts_with(' ') || after_box.starts_with('\t') {
            (Some(false), marker_end + 4)
        } else {
            (None, marker_end)
        }
    } else if let Some(after_box) = after_marker
        .strip_prefix("[x]")
        .or_else(|| after_marker.strip_prefix("[X]"))
    {
        if after_box.is_empty() {
            (Some(true), marker_end + 3)
        } else if after_box.starts_with(' ') || after_box.starts_with('\t') {
            (Some(true), marker_end + 4)
        } else {
            (None, marker_end)
        }
    } else {
        (None, marker_end)
    };

    Some(ListLine {
        indent_bytes,
        indent_cols,
        marker_end,
        content_start,
        kind,
        task,
    })
}

fn line_index_for_offset(spans: &[LineSpan], offset: usize) -> usize {
    spans
        .iter()
        .rposition(|s| s.start <= offset)
        .unwrap_or(0)
        .min(spans.len().saturating_sub(1))
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn shift_line_indent(line: &str, delta: isize) -> String {
    if is_blank(line) || delta == 0 {
        return line.to_string();
    }
    let ws_len = leading_ws_len(line);
    let cols = indent_cols(&line[..ws_len]);
    let new_cols = if delta >= 0 {
        cols.saturating_add(delta as usize)
    } else {
        cols.saturating_sub(delta.unsigned_abs())
    };
    let mut out = String::with_capacity(new_cols + (line.len() - ws_len));
    for _ in 0..new_cols {
        out.push(' ');
    }
    out.push_str(&line[ws_len..]);
    out
}

fn replace_ordered_number(line: &str, parsed: ListLine, new_number: u64) -> (String, isize) {
    let ListKind::Ordered {
        digits_start,
        digits_end,
        ..
    } = parsed.kind
    else {
        return (line.to_string(), 0);
    };
    let num_str = new_number.to_string();
    let old_width = digits_end - digits_start;
    let delta = num_str.len() as isize - old_width as isize;
    let mut out = String::with_capacity(line.len() - old_width + num_str.len());
    out.push_str(&line[..digits_start]);
    out.push_str(&num_str);
    out.push_str(&line[digits_end..]);
    (out, delta)
}

fn find_enclosing_parent(
    lines: &[String],
    fence_states: &[FenceState],
    from_line: usize,
    cur_indent: usize,
) -> Option<(usize, ListLine)> {
    let mut consecutive_blanks = 0usize;
    for idx in (0..from_line).rev() {
        if fence_states[idx].is_fenced() {
            continue;
        }
        let line = &lines[idx];
        if is_blank(line) {
            consecutive_blanks += 1;
            if consecutive_blanks >= 2 {
                return None;
            }
            continue;
        }
        consecutive_blanks = 0;
        let ws = indent_cols(&line[..leading_ws_len(line)]);
        if ws < cur_indent {
            return parse_list_line(line).map(|parsed| (idx, parsed));
        }
    }
    None
}

fn find_preceding_sibling(
    lines: &[String],
    fence_states: &[FenceState],
    from_line: usize,
    cur_indent: usize,
) -> Option<(usize, ListLine)> {
    let mut consecutive_blanks = 0usize;
    for idx in (0..from_line).rev() {
        if fence_states[idx].is_fenced() {
            continue;
        }
        let line = &lines[idx];
        if is_blank(line) {
            consecutive_blanks += 1;
            if consecutive_blanks >= 2 {
                return None;
            }
            continue;
        }
        consecutive_blanks = 0;
        let ws = indent_cols(&line[..leading_ws_len(line)]);
        if ws < cur_indent {
            return None;
        }
        if ws == cur_indent {
            return parse_list_line(line).map(|parsed| (idx, parsed));
        }
    }
    None
}

fn nested_subtree_end(lines: &[String], fence_states: &[FenceState], parent_idx: usize, parent_indent: usize) -> usize {
    let mut end = parent_idx;
    let mut idx = parent_idx + 1;
    let mut consecutive_blanks = 0usize;
    while idx < lines.len() {
        let line = &lines[idx];
        if is_blank(line) && !fence_states[idx].is_fenced() {
            consecutive_blanks += 1;
            if consecutive_blanks >= 2 {
                break;
            }
            idx += 1;
            continue;
        }
        consecutive_blanks = 0;
        let ws = indent_cols(&line[..leading_ws_len(line)]);
        if ws > parent_indent {
            end = idx;
            idx += 1;
        } else {
            break;
        }
    }
    end
}

fn list_block_bounds(
    lines: &[String],
    fence_states: &[FenceState],
    anchor_start: usize,
    anchor_end: usize,
) -> Range<usize> {
    let mut start = anchor_start;
    let mut consecutive_blanks = 0usize;
    while start > 0 {
        let prev = start - 1;
        if fence_states[prev].is_fenced() {
            if fence_states[prev].is_indented_fence() {
                start = prev;
                consecutive_blanks = 0;
                continue;
            }
            break;
        }
        let line = &lines[prev];
        if is_blank(line) {
            consecutive_blanks += 1;
            if consecutive_blanks >= 2 {
                break;
            }
            start = prev;
            continue;
        }
        consecutive_blanks = 0;
        let ws = indent_cols(&line[..leading_ws_len(line)]);
        if parse_list_line(line).is_some() || ws > 0 {
            start = prev;
        } else {
            break;
        }
    }
    while start < anchor_start && is_blank(&lines[start]) && !fence_states[start].is_fenced() {
        start += 1;
    }

    let mut end = anchor_end;
    let mut idx = anchor_end + 1;
    consecutive_blanks = 0;
    while idx < lines.len() {
        if fence_states[idx].is_fenced() {
            if fence_states[idx].is_indented_fence() {
                end = idx;
                idx += 1;
                consecutive_blanks = 0;
                continue;
            }
            break;
        }
        let line = &lines[idx];
        if is_blank(line) {
            consecutive_blanks += 1;
            if consecutive_blanks >= 2 {
                break;
            }
            idx += 1;
            continue;
        }
        consecutive_blanks = 0;
        let ws = indent_cols(&line[..leading_ws_len(line)]);
        if parse_list_line(line).is_some() || ws > 0 {
            end = idx;
            idx += 1;
        } else {
            break;
        }
    }

    start..end + 1
}

#[derive(Clone, Copy)]
struct ActiveLevel {
    indent_cols: usize,
    delimiter: Option<char>,
    next_number: u64,
}

/// Renumbers ordered lists inside `block` while preserving custom starting numbers
/// for lists whose first item was not in `restart_if_first`. Whenever an ordered
/// item's digit width changes, adjusts the indentation of its nested subtree.
fn renumber_list_block(lines: &mut [String], block: Range<usize>, restart_if_first: &[usize]) {
    let full = lines.join("\n");
    let (fence_states, _) = scan_fenced_blocks(&full);

    let mut stack: Vec<ActiveLevel> = Vec::new();
    let mut idx = block.start;
    let mut pending_shifts: Vec<(usize, isize)> = Vec::new();

    while idx < block.end {
        if fence_states[idx].is_fenced() {
            let line_indent = indent_cols(&lines[idx][..leading_ws_len(&lines[idx])]);
            let delta: isize = pending_shifts
                .iter()
                .filter(|&&(parent_indent, _)| line_indent > parent_indent)
                .map(|&(_, d)| d)
                .sum();
            if delta != 0 {
                lines[idx] = shift_line_indent(&lines[idx], delta);
            }
            idx += 1;
            continue;
        }

        if is_blank(&lines[idx]) {
            idx += 1;
            continue;
        }

        let orig_indent = indent_cols(&lines[idx][..leading_ws_len(&lines[idx])]);
        pending_shifts.retain(|&(parent_indent, _)| orig_indent > parent_indent);
        let inherited_delta: isize = pending_shifts.iter().map(|&(_, d)| d).sum();
        if inherited_delta != 0 {
            lines[idx] = shift_line_indent(&lines[idx], inherited_delta);
        }

        let cur_indent = indent_cols(&lines[idx][..leading_ws_len(&lines[idx])]);
        let Some(parsed) = parse_list_line(&lines[idx]) else {
            if cur_indent == 0 {
                stack.clear();
            }
            idx += 1;
            continue;
        };

        while stack.last().is_some_and(|lvl| lvl.indent_cols > cur_indent) {
            stack.pop();
        }

        match parsed.kind {
            ListKind::Bullet(_) => {
                if stack.last().is_some_and(|lvl| lvl.indent_cols == cur_indent) {
                    if let Some(top) = stack.last_mut() {
                        top.delimiter = None;
                    }
                } else {
                    stack.push(ActiveLevel {
                        indent_cols: cur_indent,
                        delimiter: None,
                        next_number: 1,
                    });
                }
            }
            ListKind::Ordered { number, delimiter, .. } => {
                let expected = if let Some(top) = stack.last_mut().filter(|lvl| lvl.indent_cols == cur_indent) {
                    if top.delimiter == Some(delimiter) {
                        let num = top.next_number;
                        top.next_number = num.saturating_add(1);
                        num
                    } else {
                        let start = if restart_if_first.contains(&idx) { 1 } else { number };
                        top.delimiter = Some(delimiter);
                        top.next_number = start.saturating_add(1);
                        start
                    }
                } else {
                    let start = if restart_if_first.contains(&idx) { 1 } else { number };
                    stack.push(ActiveLevel {
                        indent_cols: cur_indent,
                        delimiter: Some(delimiter),
                        next_number: start.saturating_add(1),
                    });
                    start
                };

                if expected != number {
                    let (updated, width_delta) = replace_ordered_number(&lines[idx], parsed, expected);
                    lines[idx] = updated;
                    if width_delta != 0 {
                        pending_shifts.push((orig_indent, width_delta));
                    }
                }
            }
        }

        idx += 1;
    }
}

fn map_offset_in_line(old_line: &str, new_line: &str, old_col: usize) -> usize {
    let old_parsed = parse_list_line(old_line);
    let new_parsed = parse_list_line(new_line);
    match (old_parsed, new_parsed) {
        (Some(old_l), Some(new_l)) => {
            if old_col >= old_l.content_start {
                let tail = old_col - old_l.content_start;
                (new_l.content_start + tail).min(new_line.len())
            } else if old_col >= old_l.marker_end {
                let tail = old_col - old_l.marker_end;
                (new_l.marker_end + tail).min(new_l.content_start)
            } else {
                let delta = new_l.indent_bytes as isize - old_l.indent_bytes as isize;
                let shifted = (old_col as isize + delta).clamp(0, new_l.content_start as isize) as usize;
                floor_char_boundary(new_line, shifted)
            }
        }
        _ => {
            let old_ws = leading_ws_len(old_line);
            let new_ws = leading_ws_len(new_line);
            if old_col >= old_ws {
                (new_ws + (old_col - old_ws)).min(new_line.len())
            } else {
                old_col.min(new_ws)
            }
        }
    }
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn build_block_edit(
    spans: &[LineSpan],
    lines: &[String],
    block: Range<usize>,
    cursor_line: usize,
    cursor_col: usize,
    end_line: usize,
    end_col: usize,
) -> TextEdit {
    let byte_start = spans[block.start].start;
    let byte_end = spans[block.end - 1].end;
    let replacement = lines[block.clone()].join("\n");

    let offset_for = |target_line: usize, target_col: usize| -> usize {
        let mut off = byte_start;
        for line in &lines[block.start..target_line] {
            off += line.len() + 1;
        }
        off + target_col.min(lines[target_line].len())
    };

    let sel_start = offset_for(cursor_line, cursor_col);
    let sel_end = offset_for(end_line, end_col).max(sel_start);

    TextEdit {
        range: byte_start..byte_end,
        replacement,
        selection_after: sel_start..sel_end,
    }
}

/// Computes a Markdown-aware `Shift+Enter` edit (list continuation, empty-item
/// exit/outdent, ordered renumbering, or fenced code indentation preservation).
pub(super) fn shift_enter_edit(text: &str, selection: Range<usize>) -> Option<TextEdit> {
    if !selection.is_empty() {
        return None;
    }
    let cursor = selection.start.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let spans = line_spans(text);
    let (fence_states, _) = scan_fenced_blocks(text);
    let line_idx = line_index_for_offset(&spans, cursor);
    let span = spans[line_idx];
    let line = &text[span.start..span.end];
    let col = cursor - span.start;

    match fence_states[line_idx] {
        FenceState::OpenFence { .. } | FenceState::Inside { .. } => {
            let ws_len = leading_ws_len(line).min(col);
            if ws_len == 0 {
                return None;
            }
            let indent = &line[..ws_len];
            let replacement = format!("\n{indent}");
            let next_cursor = cursor + replacement.len();
            return Some(TextEdit {
                range: cursor..cursor,
                replacement,
                selection_after: next_cursor..next_cursor,
            });
        }
        FenceState::CloseFence { .. } => return None,
        FenceState::Outside => {}
    }

    let parsed = parse_list_line(line)?;
    if col < parsed.content_start {
        return None;
    }

    let mut lines: Vec<String> = spans.iter().map(|s| text[s.start..s.end].to_string()).collect();

    if parsed.is_empty_content(line) {
        if let Some((_, parent)) = find_enclosing_parent(&lines, &fence_states, line_idx, parsed.indent_cols) {
            let block = list_block_bounds(&lines, &fence_states, line_idx, line_idx);
            let parent_indent = " ".repeat(parent.indent_cols);
            let next_num = match parent.kind {
                ListKind::Ordered { number, .. } => Some(number.saturating_add(1)),
                ListKind::Bullet(_) => None,
            };
            let new_line = format!("{parent_indent}{}", parent.marker_prefix(next_num));
            lines[line_idx] = new_line;

            let mut restarts = Vec::new();
            if line_idx + 1 < block.end
                && let Some(next_list) = parse_list_line(&lines[line_idx + 1])
                && next_list.indent_cols > parent.indent_cols
            {
                restarts.push(line_idx + 1);
            }
            renumber_list_block(&mut lines, block.clone(), &restarts);
            let final_col = parse_list_line(&lines[line_idx]).map_or(lines[line_idx].len(), |p| p.content_start);
            return Some(build_block_edit(
                &spans, &lines, block, line_idx, final_col, line_idx, final_col,
            ));
        }

        return Some(TextEdit {
            range: span.start..span.end,
            replacement: String::new(),
            selection_after: span.start..span.start,
        });
    }

    let block_before = list_block_bounds(&lines, &fence_states, line_idx, line_idx);
    let before = line[..col].to_string();
    let after = line[col..].to_string();
    let indent_str = &line[..parsed.indent_bytes];
    let next_num = match parsed.kind {
        ListKind::Ordered { number, .. } => Some(number.saturating_add(1)),
        ListKind::Bullet(_) => None,
    };
    let next_prefix = format!("{indent_str}{}", parsed.marker_prefix(next_num));
    let new_cursor_col = next_prefix.len();
    let new_line = format!("{next_prefix}{after}");

    lines[line_idx] = before;
    lines.insert(line_idx + 1, new_line);

    let new_block = block_before.start..block_before.end + 1;
    if parsed.ordered_delimiter().is_some() {
        renumber_list_block(&mut lines, new_block.clone(), &[]);
    }

    let byte_start = spans[block_before.start].start;
    let byte_end = spans[block_before.end - 1].end;
    let replacement = lines[new_block.clone()].join("\n");
    let final_cursor_col = parse_list_line(&lines[line_idx + 1]).map_or(new_cursor_col, |p| p.content_start);
    let mut cursor_after = byte_start;
    for l in &lines[new_block.start..=line_idx] {
        cursor_after += l.len() + 1;
    }
    cursor_after += final_cursor_col.min(lines[line_idx + 1].len());

    Some(TextEdit {
        range: byte_start..byte_end,
        replacement,
        selection_after: cursor_after..cursor_after,
    })
}

/// Computes a `Tab` (indent) or `Shift+Tab` (outdent) edit for list lines.
pub(super) fn list_indent_edit(text: &str, selection: Range<usize>, outdent: bool) -> ListTabOutcome {
    let start_off = selection.start.min(text.len());
    let end_off = selection.end.min(text.len()).max(start_off);
    if !text.is_char_boundary(start_off) || !text.is_char_boundary(end_off) {
        return ListTabOutcome::NotOnList;
    }

    let spans = line_spans(text);
    let (fence_states, _) = scan_fenced_blocks(text);
    let start_line = line_index_for_offset(&spans, start_off);
    let end_line = if end_off > start_off && spans.iter().any(|s| s.start == end_off) {
        line_index_for_offset(&spans, end_off - 1)
    } else {
        line_index_for_offset(&spans, end_off)
    };

    if (start_line..=end_line).any(|idx| fence_states[idx].is_fenced()) {
        return ListTabOutcome::NotOnList;
    }

    let orig_lines: Vec<String> = spans.iter().map(|s| text[s.start..s.end].to_string()).collect();

    let first_list = parse_list_line(&orig_lines[start_line]);
    let Some(first_parsed) = first_list else {
        return ListTabOutcome::NotOnList;
    };

    if start_line < end_line {
        let all_list_compatible = (start_line..=end_line).all(|idx| {
            let l = &orig_lines[idx];
            is_blank(l)
                || parse_list_line(l).is_some()
                || indent_cols(&l[..leading_ws_len(l)]) > first_parsed.indent_cols
        });
        if !all_list_compatible {
            return ListTabOutcome::NotOnList;
        }
    }

    let orig_indent = first_parsed.indent_cols;
    let delta: isize = if outdent {
        if orig_indent == 0 {
            return ListTabOutcome::NoOp;
        }
        let target = find_enclosing_parent(&orig_lines, &fence_states, start_line, orig_indent)
            .map_or_else(|| orig_indent.saturating_sub(2), |(_, p)| p.indent_cols);
        -((orig_indent - target) as isize)
    } else {
        let Some((_, prev)) = find_preceding_sibling(&orig_lines, &fence_states, start_line, orig_indent) else {
            return ListTabOutcome::NoOp;
        };
        let target = prev.content_indent_cols();
        if target <= orig_indent {
            return ListTabOutcome::NoOp;
        }
        (target - orig_indent) as isize
    };

    let subtree_end = if start_line == end_line {
        nested_subtree_end(&orig_lines, &fence_states, start_line, orig_indent)
    } else {
        let last_indent = parse_list_line(&orig_lines[end_line]).map_or(orig_indent, |p| p.indent_cols);
        nested_subtree_end(&orig_lines, &fence_states, end_line, last_indent)
    };

    let block = list_block_bounds(&orig_lines, &fence_states, start_line, subtree_end);
    let mut lines = orig_lines.clone();

    for line in &mut lines[start_line..=subtree_end] {
        *line = shift_line_indent(line, delta);
    }

    let mut restarts: Vec<usize> = (start_line..=subtree_end)
        .filter(|&idx| parse_list_line(&lines[idx]).is_some())
        .collect();
    if outdent
        && subtree_end + 1 < block.end
        && let Some(after) = parse_list_line(&lines[subtree_end + 1])
        && after.indent_cols > indent_cols(&lines[start_line][..leading_ws_len(&lines[start_line])])
    {
        restarts.push(subtree_end + 1);
    }

    renumber_list_block(&mut lines, block.clone(), &restarts);

    let start_col = if start_line < end_line && start_off == spans[start_line].start {
        0
    } else {
        map_offset_in_line(
            &orig_lines[start_line],
            &lines[start_line],
            start_off - spans[start_line].start,
        )
    };
    let end_target_line = line_index_for_offset(&spans, end_off);
    if end_target_line >= block.end {
        let byte_start = spans[block.start].start;
        let byte_end = spans[block.end - 1].end;
        let replacement = lines[block.clone()].join("\n");
        let mut sel_start = byte_start;
        for line in &lines[block.start..start_line] {
            sel_start += line.len() + 1;
        }
        sel_start += start_col.min(lines[start_line].len());
        let sel_end = (byte_start + replacement.len() + end_off.saturating_sub(byte_end)).max(sel_start);
        return ListTabOutcome::Edit(TextEdit {
            range: byte_start..byte_end,
            replacement,
            selection_after: sel_start..sel_end,
        });
    }
    let end_col = map_offset_in_line(
        &orig_lines[end_target_line],
        &lines[end_target_line],
        end_off - spans[end_target_line].start,
    );

    ListTabOutcome::Edit(build_block_edit(
        &spans,
        &lines,
        block,
        start_line,
        start_col,
        end_target_line,
        end_col,
    ))
}

/// Computes an inline backtick convenience edit when typing a single `` ` ``:
/// wraps a non-empty selection in backticks, skips over a closing backtick,
/// or auto-closes a backtick pair outside fenced code blocks.
pub(super) fn backtick_edit(text: &str, selection: Range<usize>) -> Option<TextEdit> {
    let start = selection.start.min(text.len());
    let end = selection.end.min(text.len()).max(start);
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return None;
    }

    let spans = line_spans(text);
    let (fence_states, _) = scan_fenced_blocks(text);
    let start_line = line_index_for_offset(&spans, start);
    let end_line = line_index_for_offset(&spans, end);
    if (start_line..=end_line).any(|idx| fence_states[idx].is_fenced()) {
        return None;
    }

    if start < end {
        let selected = &text[start..end];
        let replacement = format!("`{selected}`");
        return Some(TextEdit {
            range: start..end,
            replacement,
            selection_after: (start + 1)..(start + 1 + selected.len()),
        });
    }

    let span = spans[start_line];
    let line = &text[span.start..span.end];
    let col = start - span.start;
    let before = line[..col].chars().next_back();
    let after = line[col..].chars().next();

    if after == Some('`') && line.bytes().filter(|&b| b == b'`').count().is_multiple_of(2) {
        return Some(TextEdit {
            range: start..start,
            replacement: String::new(),
            selection_after: (start + 1)..(start + 1),
        });
    }

    let before_allows = before.is_none_or(|c| c != '`' && !c.is_alphanumeric());
    let after_allows = after.is_none_or(|c| c != '`' && !c.is_alphanumeric());
    if before_allows && after_allows {
        return Some(TextEdit {
            range: start..start,
            replacement: "``".to_string(),
            selection_after: (start + 1)..(start + 1),
        });
    }

    None
}

/// Deletes an empty backtick pair (`|`) cleanly on Backspace.
pub(super) fn backspace_pair_edit(text: &str, selection: Range<usize>) -> Option<TextEdit> {
    if !selection.is_empty() {
        return None;
    }
    let pos = selection.start;
    if pos == 0 || pos >= text.len() || !text.is_char_boundary(pos) {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes[pos - 1] != b'`' || bytes[pos] != b'`' {
        return None;
    }
    if (pos >= 2 && bytes[pos - 2] == b'`') || (pos + 1 < bytes.len() && bytes[pos + 1] == b'`') {
        return None;
    }
    let spans = line_spans(text);
    let (fence_states, _) = scan_fenced_blocks(text);
    let line_idx = line_index_for_offset(&spans, pos);
    if fence_states[line_idx].is_fenced() {
        return None;
    }
    Some(TextEdit {
        range: (pos - 1)..(pos + 1),
        replacement: String::new(),
        selection_after: (pos - 1)..(pos - 1),
    })
}
