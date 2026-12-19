// SPDX-License-Identifier: MIT
//! Word and line layout geometry parsed from `pdftotext -bbox-layout`, plus
//! on-page selection hit-testing, highlight rectangle merging, and search
//! match highlighting.

use std::ops::Range;

const MAX_LAYOUT_WORDS: usize = 200_000;
const MAX_LAYOUT_LINES: usize = 50_000;
const MAX_HIGHLIGHT_MATCHES: usize = 1_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PdfRect {
    pub(crate) x_min: f32,
    pub(crate) y_min: f32,
    pub(crate) x_max: f32,
    pub(crate) y_max: f32,
}

impl PdfRect {
    pub(crate) fn new(x_min: f32, y_min: f32, x_max: f32, y_max: f32) -> Option<Self> {
        if !x_min.is_finite()
            || !y_min.is_finite()
            || !x_max.is_finite()
            || !y_max.is_finite()
            || x_max < x_min
            || y_max < y_min
        {
            return None;
        }
        Some(Self {
            x_min,
            y_min,
            x_max,
            y_max,
        })
    }

    pub(crate) fn width(self) -> f32 {
        (self.x_max - self.x_min).max(0.0)
    }

    pub(crate) fn height(self) -> f32 {
        (self.y_max - self.y_min).max(0.0)
    }

    pub(crate) fn center_x(self) -> f32 {
        f32::midpoint(self.x_min, self.x_max)
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            x_min: self.x_min.min(other.x_min),
            y_min: self.y_min.min(other.y_min),
            x_max: self.x_max.max(other.x_max),
            y_max: self.y_max.max(other.y_max),
        }
    }

    pub(crate) fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x_min && x <= self.x_max && y >= self.y_min && y <= self.y_max
    }

    pub(crate) fn distance_sq(self, x: f32, y: f32) -> f32 {
        let dx = if x < self.x_min {
            self.x_min - x
        } else if x > self.x_max {
            x - self.x_max
        } else {
            0.0
        };
        let dy = if y < self.y_min {
            self.y_min - y
        } else if y > self.y_max {
            y - self.y_max
        } else {
            0.0
        };
        dx * dx + dy * dy
    }

    /// Normalize to `(x, y, width, height)` strictly inside `[0.0, 1.0]`.
    pub(crate) fn normalized(self, page_width: f32, page_height: f32) -> Option<(f32, f32, f32, f32)> {
        if !page_width.is_finite() || !page_height.is_finite() || page_width <= 0.0 || page_height <= 0.0 {
            return None;
        }
        let x0 = (self.x_min / page_width).clamp(0.0, 1.0);
        let y0 = (self.y_min / page_height).clamp(0.0, 1.0);
        let x1 = (self.x_max / page_width).clamp(0.0, 1.0);
        let y1 = (self.y_max / page_height).clamp(0.0, 1.0);
        let w = (x1 - x0).max(0.0);
        let h = (y1 - y0).max(0.0);
        (w > 0.0 && h > 0.0).then_some((x0, y0, w, h))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextWord {
    pub(crate) text: String,
    pub(crate) bounds: PdfRect,
    pub(crate) line_index: usize,
    pub(crate) byte_range: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextLine {
    pub(crate) bounds: PdfRect,
    pub(crate) word_range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PageSelection {
    pub(crate) page: usize,
    pub(crate) anchor: usize,
    pub(crate) focus: usize,
    pub(crate) dragging: bool,
}

impl PageSelection {
    pub(crate) fn word_range(self) -> Range<usize> {
        let start = self.anchor.min(self.focus);
        let end = self.anchor.max(self.focus).saturating_add(1);
        start..end
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SearchMatchHighlight {
    pub(crate) byte_start: usize,
    pub(crate) byte_end: usize,
    pub(crate) rects: Vec<PdfRect>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PageTextLayout {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) lines: Vec<TextLine>,
    pub(crate) words: Vec<TextWord>,
    pub(crate) plain_text: String,
}

impl PageTextLayout {
    pub(crate) fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Reconcile layout page dimensions with the rotated media box reported by
    /// `pdfinfo`, since Poppler's `pdftotext -bbox-layout` rotates word
    /// coordinates on 90°/270° pages while keeping unrotated `<page>` extents.
    pub(crate) fn with_page_size(mut self, width: f32, height: f32) -> Self {
        if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
            self.width = width;
            self.height = height;
        }
        self
    }

    /// Hit-test a pointer click in PDF point coordinates. Returns `None` when
    /// clicking far from any text so empty margin clicks clear the selection.
    pub(crate) fn hit_test(&self, x_pts: f32, y_pts: f32) -> Option<usize> {
        if !x_pts.is_finite() || !y_pts.is_finite() || self.words.is_empty() {
            return None;
        }
        if let Some(index) = self.words.iter().position(|w| w.bounds.contains(x_pts, y_pts)) {
            return Some(index);
        }
        let mut best: Option<(usize, f32)> = None;
        for (index, word) in self.words.iter().enumerate() {
            let extent = word.bounds.width().min(word.bounds.height()).clamp(6.0, 28.0);
            let tol_y = extent * 0.75;
            let tol_x = extent * 1.5;
            let dy = if y_pts < word.bounds.y_min {
                word.bounds.y_min - y_pts
            } else if y_pts > word.bounds.y_max {
                y_pts - word.bounds.y_max
            } else {
                0.0
            };
            let dx = if x_pts < word.bounds.x_min {
                word.bounds.x_min - x_pts
            } else if x_pts > word.bounds.x_max {
                x_pts - word.bounds.x_max
            } else {
                0.0
            };
            if dy <= tol_y && dx <= tol_x {
                let d2 = dx * dx + dy * dy;
                if best.is_none_or(|(_, best_d2)| d2 < best_d2) {
                    best = Some((index, d2));
                }
            }
        }
        best.map(|(index, _)| index)
    }

    /// Hit-test while dragging across whitespace or margins so active pointer
    /// drags smoothly track reading order without losing focus.
    pub(crate) fn hit_test_drag(&self, x_pts: f32, y_pts: f32) -> Option<usize> {
        if !x_pts.is_finite() || !y_pts.is_finite() || self.words.is_empty() {
            return None;
        }
        if let Some(index) = self.words.iter().position(|w| w.bounds.contains(x_pts, y_pts)) {
            return Some(index);
        }
        if !self.lines.is_empty() {
            let best_line = self
                .lines
                .iter()
                .enumerate()
                .filter(|(_, line)| !line.word_range.is_empty())
                .min_by(|(_, a), (_, b)| {
                    let dy_a = vertical_distance(a.bounds, y_pts);
                    let dy_b = vertical_distance(b.bounds, y_pts);
                    dy_a.total_cmp(&dy_b).then_with(|| {
                        a.bounds
                            .distance_sq(x_pts, y_pts)
                            .total_cmp(&b.bounds.distance_sq(x_pts, y_pts))
                    })
                })
                .map(|(idx, _)| idx);
            if let Some(line_idx) = best_line {
                let range = self.lines[line_idx].word_range.clone();
                if let Some((offset, _)) = self.words[range.clone()].iter().enumerate().min_by(|(_, a), (_, b)| {
                    horizontal_distance(a.bounds, x_pts)
                        .total_cmp(&horizontal_distance(b.bounds, x_pts))
                        .then_with(|| {
                            (a.bounds.center_x() - x_pts)
                                .abs()
                                .total_cmp(&(b.bounds.center_x() - x_pts).abs())
                        })
                }) {
                    return Some(range.start + offset);
                }
            }
        }
        self.words
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                a.bounds
                    .distance_sq(x_pts, y_pts)
                    .total_cmp(&b.bounds.distance_sq(x_pts, y_pts))
            })
            .map(|(idx, _)| idx)
    }

    pub(crate) fn line_word_range(&self, word_index: usize) -> Option<Range<usize>> {
        let word = self.words.get(word_index)?;
        self.lines.get(word.line_index).map(|line| line.word_range.clone())
    }

    pub(crate) fn move_word_vertical(&self, word_index: usize, down: bool) -> usize {
        let Some(word) = self.words.get(word_index) else {
            return 0;
        };
        let target_line = if down {
            word.line_index
                .saturating_add(1)
                .min(self.lines.len().saturating_sub(1))
        } else {
            word.line_index.saturating_sub(1)
        };
        if target_line == word.line_index {
            return if down { self.words.len().saturating_sub(1) } else { 0 };
        }
        let target_x = word.bounds.center_x();
        let Some(line) = self.lines.get(target_line) else {
            return word_index;
        };
        let range = line.word_range.clone();
        self.words[range.clone()]
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.bounds.center_x() - target_x)
                    .abs()
                    .total_cmp(&(b.bounds.center_x() - target_x).abs())
            })
            .map_or(word_index, |(offset, _)| range.start + offset)
    }

    pub(crate) fn selected_text(&self, range: Range<usize>) -> String {
        let start = range.start.min(self.words.len());
        let end = range.end.min(self.words.len());
        if start >= end {
            return String::new();
        }
        let mut out = String::new();
        let mut prev_line = None;
        for word in &self.words[start..end] {
            if let Some(prev) = prev_line {
                out.push(if prev == word.line_index { ' ' } else { '\n' });
            }
            out.push_str(&word.text);
            prev_line = Some(word.line_index);
        }
        out
    }

    pub(crate) fn selected_byte_range(&self, range: Range<usize>) -> Option<Range<usize>> {
        let start = range.start.min(self.words.len());
        let end = range.end.min(self.words.len());
        if start >= end {
            return None;
        }
        let byte_start = self.words[start].byte_range.start;
        let byte_end = self.words[end - 1].byte_range.end;
        (byte_start < byte_end && byte_end <= self.plain_text.len()).then_some(byte_start..byte_end)
    }

    /// Merge selected words on each line into continuous per-line rectangles.
    pub(crate) fn selection_rects(&self, range: Range<usize>) -> Vec<PdfRect> {
        let start = range.start.min(self.words.len());
        let end = range.end.min(self.words.len());
        if start >= end {
            return Vec::new();
        }
        let mut rects: Vec<PdfRect> = Vec::new();
        let mut current: Option<(usize, PdfRect)> = None;
        for word in &self.words[start..end] {
            match current {
                Some((line, rect)) if line == word.line_index => {
                    current = Some((line, rect.union(word.bounds)));
                }
                Some((_, rect)) => {
                    rects.push(rect);
                    current = Some((word.line_index, word.bounds));
                }
                None => {
                    current = Some((word.line_index, word.bounds));
                }
            }
        }
        if let Some((_, rect)) = current {
            rects.push(rect);
        }
        rects
    }

    /// Case-insensitive Unicode-safe search over this page's layout, returning
    /// merged highlight rectangles for each occurrence (up to `MAX_HIGHLIGHT_MATCHES`).
    pub(crate) fn search_highlights(&self, query: &str) -> Vec<SearchMatchHighlight> {
        let query = query.trim().to_lowercase();
        if query.is_empty() || self.plain_text.is_empty() {
            return Vec::new();
        }
        let mut folded = String::new();
        let mut original_starts = Vec::new();
        let mut original_ends = Vec::new();
        for (offset, ch) in self.plain_text.char_indices() {
            let char_end = offset + ch.len_utf8();
            for lower in ch.to_lowercase() {
                folded.push(lower);
                let len = lower.len_utf8();
                original_starts.extend(std::iter::repeat_n(offset, len));
                original_ends.extend(std::iter::repeat_n(char_end, len));
            }
        }
        let mut results = Vec::new();
        for (start, matched) in folded.match_indices(&query) {
            let Some(&byte_start) = original_starts.get(start) else {
                continue;
            };
            let end_idx = start + matched.len();
            let Some(&byte_end) = end_idx.checked_sub(1).and_then(|idx| original_ends.get(idx)) else {
                continue;
            };
            let rects = self.rects_for_byte_span(byte_start..byte_end);
            if !rects.is_empty() {
                results.push(SearchMatchHighlight {
                    byte_start,
                    byte_end,
                    rects,
                });
                if results.len() == MAX_HIGHLIGHT_MATCHES {
                    break;
                }
            }
        }
        results
    }

    fn rects_for_byte_span(&self, span: Range<usize>) -> Vec<PdfRect> {
        if span.start >= span.end || self.words.is_empty() {
            return Vec::new();
        }
        let first = self.words.partition_point(|w| w.byte_range.end <= span.start);
        let mut rects = Vec::new();
        let mut current: Option<(usize, PdfRect)> = None;
        for word in &self.words[first..] {
            if word.byte_range.start >= span.end {
                break;
            }
            let rect = slice_word_rect(word, span.clone());
            match current {
                Some((line, prev)) if line == word.line_index => {
                    current = Some((line, prev.union(rect)));
                }
                Some((_, prev)) => {
                    rects.push(prev);
                    current = Some((word.line_index, rect));
                }
                None => {
                    current = Some((word.line_index, rect));
                }
            }
        }
        if let Some((_, rect)) = current {
            rects.push(rect);
        }
        rects
    }
}

fn vertical_distance(rect: PdfRect, y: f32) -> f32 {
    if y < rect.y_min {
        rect.y_min - y
    } else if y > rect.y_max {
        y - rect.y_max
    } else {
        0.0
    }
}

fn horizontal_distance(rect: PdfRect, x: f32) -> f32 {
    if x < rect.x_min {
        rect.x_min - x
    } else if x > rect.x_max {
        x - rect.x_max
    } else {
        0.0
    }
}

fn slice_word_rect(word: &TextWord, span: Range<usize>) -> PdfRect {
    let overlap_start = span.start.max(word.byte_range.start);
    let overlap_end = span.end.min(word.byte_range.end);
    if overlap_start <= word.byte_range.start && overlap_end >= word.byte_range.end {
        return word.bounds;
    }
    let total_chars = word.text.chars().count();
    if total_chars == 0 || word.bounds.height() > word.bounds.width() * 1.5 {
        return word.bounds;
    }
    let rel_start = overlap_start.saturating_sub(word.byte_range.start).min(word.text.len());
    let rel_end = overlap_end.saturating_sub(word.byte_range.start).min(word.text.len());
    if !word.text.is_char_boundary(rel_start) || !word.text.is_char_boundary(rel_end) {
        return word.bounds;
    }
    let chars_before = word.text[..rel_start].chars().count();
    let chars_until_end = word.text[..rel_end]
        .chars()
        .count()
        .max(chars_before + 1)
        .min(total_chars);
    let width = word.bounds.width();
    let x_min = word.bounds.x_min + width * (chars_before as f32 / total_chars as f32);
    let x_max = word.bounds.x_min + width * (chars_until_end as f32 / total_chars as f32);
    PdfRect::new(x_min, word.bounds.y_min, x_max, word.bounds.y_max).unwrap_or(word.bounds)
}

/// Parse XHTML output from `pdftotext -bbox-layout` for a single page into
/// bounded word and line geometry.
pub(crate) fn parse_bbox_layout(xml: &str) -> Result<PageTextLayout, String> {
    let mut page_size: Option<(f32, f32)> = None;
    let mut lines: Vec<TextLine> = Vec::new();
    let mut words: Vec<TextWord> = Vec::new();
    let mut plain_text = String::new();
    let mut active_line: Option<usize> = None;

    let bytes = xml.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel_lt) = xml[pos..].find('<') else {
            break;
        };
        let tag_start = pos + rel_lt;
        let Some(rel_gt) = xml[tag_start..].find('>') else {
            return Err("Malformed PDF text layout markup.".into());
        };
        let tag_end = tag_start + rel_gt;
        let tag_body = xml[tag_start + 1..tag_end].trim();
        pos = tag_end + 1;

        if tag_body.is_empty() || tag_body.starts_with('!') || tag_body.starts_with('?') {
            continue;
        }
        if let Some(closing) = tag_body.strip_prefix('/') {
            let name = closing.split_whitespace().next().unwrap_or("");
            if name == "line" {
                if let Some(line_idx) = active_line.take()
                    && let Some(line) = lines.get_mut(line_idx)
                {
                    line.word_range.end = words.len();
                    if line.word_range.is_empty() {
                        lines.pop();
                    }
                }
            } else if name == "page" && page_size.is_some() {
                break;
            }
            continue;
        }

        let self_closing = tag_body.ends_with('/');
        let header = tag_body.trim_end_matches('/').trim();
        let (name, attrs) = match header.find(char::is_whitespace) {
            Some(idx) => (&header[..idx], &header[idx..]),
            None => (header, ""),
        };

        match name {
            "page" => {
                let w = parse_attr_f32(attrs, "width")
                    .ok_or_else(|| "PDF text layout is missing a valid page width.".to_string())?;
                let h = parse_attr_f32(attrs, "height")
                    .ok_or_else(|| "PDF text layout is missing a valid page height.".to_string())?;
                if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 || w > 1_000_000.0 || h > 1_000_000.0 {
                    return Err("PDF text layout has invalid page dimensions.".into());
                }
                page_size = Some((w, h));
            }
            "line" => {
                if lines.len() >= MAX_LAYOUT_LINES {
                    return Err("PDF page text layout exceeds the line limit.".into());
                }
                if let Some(bounds) = parse_rect_attrs(attrs)
                    && !self_closing
                {
                    let word_start = words.len();
                    lines.push(TextLine {
                        bounds,
                        word_range: word_start..word_start,
                    });
                    active_line = Some(lines.len() - 1);
                }
            }
            "word" => {
                if self_closing {
                    continue;
                }
                let Some(close_rel) = xml[pos..].find("</word>") else {
                    return Err("Malformed PDF text layout word element.".into());
                };
                let raw_text = &xml[pos..pos + close_rel];
                pos += close_rel + "</word>".len();
                let Some(bounds) = parse_rect_attrs(attrs) else {
                    continue;
                };
                let text = unescape_xml(raw_text);
                if text.is_empty() {
                    continue;
                }
                if words.len() >= MAX_LAYOUT_WORDS {
                    return Err("PDF page text layout exceeds the word limit.".into());
                }
                let line_index = if let Some(idx) = active_line {
                    idx
                } else {
                    if lines.len() >= MAX_LAYOUT_LINES {
                        return Err("PDF page text layout exceeds the line limit.".into());
                    }
                    let word_start = words.len();
                    lines.push(TextLine {
                        bounds,
                        word_range: word_start..word_start + 1,
                    });
                    lines.len() - 1
                };
                if let Some(prev) = words.last() {
                    plain_text.push(if prev.line_index == line_index { ' ' } else { '\n' });
                }
                let byte_start = plain_text.len();
                plain_text.push_str(&text);
                let byte_end = plain_text.len();
                words.push(TextWord {
                    text,
                    bounds,
                    line_index,
                    byte_range: byte_start..byte_end,
                });
                if let Some(line) = lines.get_mut(line_index) {
                    line.word_range.end = words.len();
                    line.bounds = line.bounds.union(bounds);
                }
            }
            _ => {}
        }
    }

    if let Some(line_idx) = active_line
        && let Some(line) = lines.get_mut(line_idx)
    {
        line.word_range.end = words.len();
        if line.word_range.is_empty() {
            lines.pop();
        }
    }

    let Some((width, height)) = page_size else {
        return Err("PDF text layout contains no page element.".into());
    };
    Ok(PageTextLayout {
        width,
        height,
        lines,
        words,
        plain_text,
    })
}

fn parse_rect_attrs(attrs: &str) -> Option<PdfRect> {
    let x_min = parse_attr_f32(attrs, "xMin")?;
    let y_min = parse_attr_f32(attrs, "yMin")?;
    let x_max = parse_attr_f32(attrs, "xMax")?;
    let y_max = parse_attr_f32(attrs, "yMax")?;
    PdfRect::new(x_min, y_min, x_max, y_max)
}

fn parse_attr_f32(attrs: &str, name: &str) -> Option<f32> {
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = &attrs[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = &attrs[val_start..i];
        i += 1;
        if key == name {
            return val.trim().parse::<f32>().ok();
        }
    }
    None
}

fn unescape_xml(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push_str(&rest[amp..]);
            return out;
        };
        let entity = &after[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                if let Ok(code) = u32::from_str_radix(&entity[2..], 16)
                    && let Some(ch) = char::from_u32(code)
                {
                    out.push(ch);
                } else {
                    out.push('&');
                    out.push_str(entity);
                    out.push(';');
                }
            }
            _ if let Some(dec) = entity.strip_prefix('#') => {
                if let Ok(code) = dec.parse::<u32>()
                    && let Some(ch) = char::from_u32(code)
                {
                    out.push(ch);
                } else {
                    out.push('&');
                    out.push_str(entity);
                    out.push(';');
                }
            }
            _ => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_XHTML: &str = r#"<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml">
<body>
<doc>
  <page width="612.000000" height="792.000000">
    <flow>
      <block xMin="50.0" yMin="79.0" xMax="143.0" yMax="95.0">
        <line xMin="50.0" yMin="79.0" xMax="143.0" yMax="95.0">
          <word xMin="50.0" yMin="79.0" xMax="91.0" yMax="95.0">Hello</word>
          <word xMin="96.0" yMin="79.0" xMax="143.0" yMax="95.0">World</word>
        </line>
      </block>
      <block xMin="50.0" yMin="109.0" xMax="286.0" yMax="125.0">
        <line xMin="50.0" yMin="109.0" xMax="286.0" yMax="125.0">
          <word xMin="50.0" yMin="109.0" xMax="111.0" yMax="125.0">Second</word>
          <word xMin="116.0" yMin="109.0" xMax="144.0" yMax="125.0">&amp;</word>
          <word xMin="149.0" yMin="109.0" xMax="215.0" yMax="125.0">&lt;xml&gt;</word>
          <word xMin="220.0" yMin="109.0" xMax="286.0" yMax="125.0">&quot;İstanbul&quot;</word>
        </line>
      </block>
    </flow>
  </page>
</doc>
</body>
</html>"#;

    #[test]
    fn parses_bbox_layout_entities_lines_and_plain_text() {
        let layout = parse_bbox_layout(SAMPLE_XHTML).unwrap();
        assert_eq!((layout.width, layout.height), (612.0, 792.0));
        assert_eq!(layout.lines.len(), 2);
        assert_eq!(layout.words.len(), 6);
        assert_eq!(layout.plain_text, "Hello World\nSecond & <xml> \"İstanbul\"");
        for word in &layout.words {
            assert_eq!(&layout.plain_text[word.byte_range.clone()], word.text);
        }
    }

    #[test]
    fn hit_testing_selection_text_and_merged_rects_work_across_lines() {
        let layout = parse_bbox_layout(SAMPLE_XHTML).unwrap();
        assert_eq!(layout.hit_test(60.0, 85.0), Some(0));
        assert_eq!(layout.hit_test(93.0, 85.0), Some(0));
        assert_eq!(layout.hit_test(500.0, 700.0), None);
        assert_eq!(layout.hit_test_drag(500.0, 700.0), Some(5));
        assert_eq!(layout.line_word_range(3), Some(2..6));
        assert_eq!(layout.move_word_vertical(0, true), 2);
        assert_eq!(layout.move_word_vertical(2, false), 0);

        let sel = PageSelection {
            page: 0,
            anchor: 3,
            focus: 1,
            dragging: false,
        };
        assert_eq!(sel.word_range(), 1..4);
        assert_eq!(layout.selected_text(sel.word_range()), "World\nSecond &");
        let byte_range = layout.selected_byte_range(sel.word_range()).unwrap();
        assert_eq!(&layout.plain_text[byte_range], "World\nSecond &");

        let rects = layout.selection_rects(sel.word_range());
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0], PdfRect::new(96.0, 79.0, 143.0, 95.0).unwrap());
        assert_eq!(rects[1], PdfRect::new(50.0, 109.0, 144.0, 125.0).unwrap());
        for rect in rects {
            let (nx, ny, nw, nh) = rect.normalized(layout.width, layout.height).unwrap();
            assert!((0.0..=1.0).contains(&nx) && (0.0..=1.0).contains(&ny));
            assert!(nw > 0.0 && nh > 0.0 && nx + nw <= 1.0 && ny + nh <= 1.0);
        }
    }

    #[test]
    fn search_highlights_handle_case_folding_substrings_and_multiline_matches() {
        let layout = parse_bbox_layout(SAMPLE_XHTML).unwrap();
        let hits = layout.search_highlights("İSTANBUL");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rects.len(), 1);
        assert_eq!(&layout.plain_text[hits[0].byte_start..hits[0].byte_end], "İstanbul");
        let after_dotted = layout.search_highlights("bul");
        assert_eq!(after_dotted.len(), 1);
        assert_eq!(
            &layout.plain_text[after_dotted[0].byte_start..after_dotted[0].byte_end],
            "bul"
        );

        let sub = layout.search_highlights("ell");
        assert_eq!(sub.len(), 1);
        assert!(sub[0].rects[0].x_min > 50.0 && sub[0].rects[0].x_max < 91.0);

        let multi = layout.search_highlights("world\nsecond");
        assert_eq!(multi.len(), 1);
        assert_eq!(multi[0].rects.len(), 2);
    }

    #[test]
    fn scanned_page_and_malformed_inputs_are_handled_cleanly() {
        let empty = parse_bbox_layout(r#"<doc><page width="612" height="792"></page></doc>"#).unwrap();
        assert!(empty.is_empty());
        assert!(empty.hit_test(10.0, 10.0).is_none());
        assert!(empty.search_highlights("hello").is_empty());

        for bad in [
            "",
            "<doc></doc>",
            r#"<page width="0" height="792"></page>"#,
            r#"<page width="NaN" height="792"></page>"#,
            r#"<page width="612" height="792"><word xMin="0" yMin="0" xMax="10" yMax="10">unclosed"#,
        ] {
            assert!(parse_bbox_layout(bad).is_err(), "accepted {bad:?}");
        }
        assert_eq!(unescape_xml("a&#38;b&#x3C;c&apos;d"), "a&b<c'd");
    }
}
