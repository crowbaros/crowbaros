// SPDX-License-Identifier: MIT
//! Selectable text elements and cross-block selection state for the Agent's surface.

use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};

use gpui::{prelude::*, *};

use super::AgentSurface;
use crate::{composer::Composer, markdown, theme::Palette};

/// Open state of the floating Quote comment popover.
#[derive(Clone, Debug)]
pub(crate) struct QuotePopoverState {
    pub(crate) editing_id: Option<u64>,
    pub(crate) preview: String,
    pub(crate) markdown: String,
    pub(crate) is_code: bool,
    pub(crate) code_language: Option<String>,
    pub(crate) anchor: Option<Bounds<Pixels>>,
}

/// View-local state for thread text selection and the floating Quote comment popover,
/// owned by `AgentSurface` through one encapsulated field.
pub(crate) struct QuoteSelection {
    pub(crate) next_frame: Rc<RefCell<SelectionFrame>>,
    pub(crate) last_frame: Rc<RefCell<SelectionFrame>>,
    pub(crate) selection: Option<ThreadSelection>,
    pub(crate) selecting: bool,
    pub(crate) drag_origin: Option<Point<Pixels>>,
    pub(crate) pending_link: Option<(String, Point<Pixels>)>,
    pub(crate) copied: bool,
    pub(crate) popover: Option<QuotePopoverState>,
    pub(crate) comment_input: Entity<Composer>,
    _comment_sub: Subscription,
}

impl QuoteSelection {
    pub(crate) fn new(palette: Palette, cx: &mut Context<AgentSurface>) -> Self {
        let comment_input = cx.new(|cx| {
            let mut composer = Composer::new("Add a comment…", 4096, cx);
            composer.palette = palette;
            composer
        });
        let comment_sub = cx.observe(&comment_input, |_, _, cx| cx.notify());
        Self {
            next_frame: Rc::new(RefCell::new(SelectionFrame::default())),
            last_frame: Rc::new(RefCell::new(SelectionFrame::default())),
            selection: None,
            selecting: false,
            drag_origin: None,
            pending_link: None,
            copied: false,
            popover: None,
            comment_input,
            _comment_sub: comment_sub,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.selection = None;
        self.selecting = false;
        self.drag_origin = None;
        self.pending_link = None;
        self.copied = false;
        self.popover = None;
    }
}

/// A byte offset within one rendered segment of a selectable message scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SelectionPoint {
    pub(crate) segment: usize,
    pub(crate) offset: usize,
}

/// How drag-selection extends from the initial pointer press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SelectionGranularity {
    #[default]
    Char,
    Word,
    Segment,
}

/// Active text selection inside one message/turn scope of the thread view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThreadSelection {
    pub(crate) scope: String,
    pub(crate) anchor: SelectionPoint,
    pub(crate) head: SelectionPoint,
    pub(crate) granularity: SelectionGranularity,
    pub(crate) anchor_word: Range<usize>,
    pub(crate) anchor_snippet: Option<String>,
}

impl ThreadSelection {
    pub(crate) fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub(crate) fn ordered(&self) -> (SelectionPoint, SelectionPoint) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// Selected byte range within `(scope, segment_ix)`, clamped to valid UTF-8 boundaries.
    pub(crate) fn range_for_segment(&self, scope: &str, segment_ix: usize, text: &str) -> Option<Range<usize>> {
        if self.scope != scope || self.is_empty() {
            return None;
        }
        let (start, end) = self.ordered();
        if segment_ix < start.segment || segment_ix > end.segment {
            return None;
        }
        let from = if segment_ix == start.segment {
            clamp_char_boundary(text, start.offset)
        } else {
            0
        };
        let to = if segment_ix == end.segment {
            clamp_char_boundary(text, end.offset)
        } else {
            text.len()
        };
        (from < to).then_some(from..to)
    }
}

/// Inline styling span over a rendered segment's display text, used to reconstruct Markdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplaySpan {
    pub(crate) range: Range<usize>,
    pub(crate) look: markdown::Look,
    pub(crate) label_end: Option<usize>,
}

/// Structural role of a rendered text segment for Markdown reconstruction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum BlockKind {
    #[default]
    Plain,
    Heading(u8),
    ListItem {
        depth: usize,
        marker: String,
    },
    Quote,
    CodeLine {
        block_id: String,
        language: Option<String>,
    },
    TableCell {
        row_start: bool,
    },
}

/// Registered geometry and source metadata for one selectable segment painted in the latest frame.
#[derive(Clone)]
pub(crate) struct SegmentMeta {
    pub(crate) scope: String,
    pub(crate) segment_ix: usize,
    pub(crate) display_text: String,
    pub(crate) spans: Vec<DisplaySpan>,
    pub(crate) block_kind: BlockKind,
    pub(crate) join_plain: &'static str,
    pub(crate) join_markdown: &'static str,
    pub(crate) layout: TextLayout,
    pub(crate) bounds: Bounds<Pixels>,
}

/// Plain-text and Markdown projections of the current selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtractedSelection {
    pub(crate) plain: String,
    pub(crate) markdown: String,
    pub(crate) has_markdown: bool,
    pub(crate) is_code: bool,
    pub(crate) code_language: Option<String>,
}

/// Pure segment content without GPUI layout, used for extraction and unit tests.
#[derive(Clone, Debug)]
pub(crate) struct SegmentContent<'a> {
    pub(crate) segment_ix: usize,
    pub(crate) display_text: &'a str,
    pub(crate) spans: &'a [DisplaySpan],
    pub(crate) block_kind: &'a BlockKind,
    pub(crate) join_plain: &'static str,
    pub(crate) join_markdown: &'static str,
}

/// Per-frame registry of selectable segments laid out by `AgentSurface`.
#[derive(Default)]
pub(crate) struct SelectionFrame {
    pub(crate) segments: Vec<SegmentMeta>,
}

impl SelectionFrame {
    pub(crate) fn clear(&mut self) {
        self.segments.clear();
    }

    pub(crate) fn scope_segments(&self, scope: &str) -> Vec<&SegmentMeta> {
        let mut segs: Vec<&SegmentMeta> = self.segments.iter().filter(|s| s.scope == scope).collect();
        segs.sort_by_key(|s| s.segment_ix);
        segs
    }

    /// Validates that `selection` still matches the rendered segments (for streaming resilience).
    pub(crate) fn is_selection_valid(&self, selection: &ThreadSelection) -> bool {
        if selection.is_empty() {
            return true;
        }
        let segs = self.scope_segments(&selection.scope);
        let (start, end) = selection.ordered();
        let Some(first) = segs.iter().find(|s| s.segment_ix == start.segment) else {
            return false;
        };
        let Some(last) = segs.iter().find(|s| s.segment_ix == end.segment) else {
            return false;
        };
        if start.offset > first.display_text.len() || end.offset > last.display_text.len() {
            return false;
        }
        if let Some(expected) = selection.anchor_snippet.as_deref() {
            let Some(range) = selection.range_for_segment(&selection.scope, start.segment, &first.display_text) else {
                return false;
            };
            let actual = snippet_prefix(&first.display_text[range]);
            if actual != expected {
                return false;
            }
        }
        true
    }

    /// Extracts plain text and Markdown for `selection`.
    pub(crate) fn extract(&self, selection: &ThreadSelection) -> Option<ExtractedSelection> {
        if selection.is_empty() {
            return None;
        }
        let segs = self.scope_segments(&selection.scope);
        let content: Vec<SegmentContent<'_>> = segs
            .iter()
            .map(|s| SegmentContent {
                segment_ix: s.segment_ix,
                display_text: &s.display_text,
                spans: &s.spans,
                block_kind: &s.block_kind,
                join_plain: s.join_plain,
                join_markdown: s.join_markdown,
            })
            .collect();
        extract_from_segments(&content, selection)
    }

    /// Bounding box covering the selected text glyphs, used to anchor the floating pill.
    pub(crate) fn selection_bounds(&self, selection: &ThreadSelection) -> Option<Bounds<Pixels>> {
        if selection.is_empty() {
            return None;
        }
        let segs = self.scope_segments(&selection.scope);
        let mut combined: Option<Bounds<Pixels>> = None;
        for seg in segs {
            let Some(range) = selection.range_for_segment(&seg.scope, seg.segment_ix, &seg.display_text) else {
                continue;
            };
            for rect in selection_rects(&seg.layout, range) {
                combined = Some(match combined {
                    None => rect,
                    Some(prev) => prev.union(&rect),
                });
            }
        }
        combined
    }

    /// Bounding box of the first (top-most) visual highlight rectangle of `selection`.
    pub(crate) fn top_selection_rect(&self, selection: &ThreadSelection) -> Option<Bounds<Pixels>> {
        if selection.is_empty() {
            return None;
        }
        let segs = self.scope_segments(&selection.scope);
        for seg in segs {
            let Some(range) = selection.range_for_segment(&seg.scope, seg.segment_ix, &seg.display_text) else {
                continue;
            };
            if let Some(first) = selection_rects(&seg.layout, range).into_iter().next() {
                return Some(first);
            }
        }
        None
    }

    /// Hit-tests `position` within `scope`, handling points above, below, or between segments.
    pub(crate) fn hit_test_in_scope(&self, scope: &str, position: Point<Pixels>) -> Option<SelectionPoint> {
        let segs = self.scope_segments(scope);
        let first = segs.first()?;
        let last = segs.last()?;
        if position.y < first.bounds.top() {
            return Some(SelectionPoint {
                segment: first.segment_ix,
                offset: 0,
            });
        }
        if position.y > last.bounds.bottom() {
            return Some(SelectionPoint {
                segment: last.segment_ix,
                offset: last.display_text.len(),
            });
        }
        let mut prev: Option<&SegmentMeta> = None;
        for seg in &segs {
            if position.y >= seg.bounds.top() && position.y <= seg.bounds.bottom() {
                let raw = match seg.layout.index_for_position(position) {
                    Ok(ix) | Err(ix) => ix,
                };
                return Some(SelectionPoint {
                    segment: seg.segment_ix,
                    offset: clamp_char_boundary(&seg.display_text, raw),
                });
            }
            if position.y < seg.bounds.top() {
                if let Some(above) = prev {
                    let mid = (above.bounds.bottom() + seg.bounds.top()) / 2.;
                    if position.y <= mid {
                        return Some(SelectionPoint {
                            segment: above.segment_ix,
                            offset: above.display_text.len(),
                        });
                    }
                }
                return Some(SelectionPoint {
                    segment: seg.segment_ix,
                    offset: 0,
                });
            }
            prev = Some(seg);
        }
        Some(SelectionPoint {
            segment: last.segment_ix,
            offset: last.display_text.len(),
        })
    }

    /// Returns the display text of `(scope, segment_ix)` from the latest frame.
    pub(crate) fn segment_text(&self, scope: &str, segment_ix: usize) -> Option<&str> {
        self.segments
            .iter()
            .find(|s| s.scope == scope && s.segment_ix == segment_ix)
            .map(|s| s.display_text.as_str())
    }
}

/// Per-frame counter assigning deterministic `segment_ix` values during `AgentSurface::render`.
pub(crate) struct SelectionRenderCtx<'a> {
    pub(crate) surface: WeakEntity<AgentSurface>,
    pub(crate) frame: &'a Rc<RefCell<SelectionFrame>>,
    pub(crate) active: Option<&'a ThreadSelection>,
    pub(crate) highlight_bg: Hsla,
    counts: RefCell<HashMap<String, usize>>,
}

/// Specification for one selectable text segment rendered in a thread scope.
pub(crate) struct SelectableSegmentSpec {
    pub(crate) scope: String,
    pub(crate) text: StyledText,
    pub(crate) display_text: String,
    pub(crate) spans: Vec<DisplaySpan>,
    pub(crate) block_kind: BlockKind,
    pub(crate) join_plain: &'static str,
    pub(crate) join_markdown: &'static str,
    pub(crate) links: Vec<(Range<usize>, String)>,
}

impl<'a> SelectionRenderCtx<'a> {
    pub(crate) fn new(
        surface: WeakEntity<AgentSurface>,
        frame: &'a Rc<RefCell<SelectionFrame>>,
        active: Option<&'a ThreadSelection>,
        highlight_bg: Hsla,
    ) -> Self {
        Self {
            surface,
            frame,
            active,
            highlight_bg,
            counts: RefCell::new(HashMap::new()),
        }
    }

    pub(crate) fn next_segment(&self, scope: &str) -> usize {
        let mut counts = self.counts.borrow_mut();
        let next = counts.entry(scope.to_string()).or_insert(0);
        let ix = *next;
        *next += 1;
        ix
    }

    /// Wraps a `StyledText` element so it participates in thread text selection.
    pub(crate) fn selectable(&self, spec: SelectableSegmentSpec) -> AnyElement {
        let segment_ix = self.next_segment(&spec.scope);
        let active_range = self
            .active
            .and_then(|sel| sel.range_for_segment(&spec.scope, segment_ix, &spec.display_text));
        SelectableText {
            text: spec.text,
            scope: spec.scope,
            segment_ix,
            display_text: spec.display_text,
            spans: spec.spans,
            block_kind: spec.block_kind,
            join_plain: spec.join_plain,
            join_markdown: spec.join_markdown,
            links: spec.links,
            frame: self.frame.clone(),
            active_range,
            highlight_bg: self.highlight_bg,
            surface: self.surface.clone(),
        }
        .into_any_element()
    }

    /// Wraps plain text (no Markdown formatting) so it participates in thread selection.
    pub(crate) fn selectable_plain(&self, scope: &str, text: String, join: &'static str) -> AnyElement {
        let styled = StyledText::new(text.clone());
        self.selectable(SelectableSegmentSpec {
            scope: scope.to_string(),
            text: styled,
            display_text: text,
            spans: Vec::new(),
            block_kind: BlockKind::Plain,
            join_plain: join,
            join_markdown: join,
            links: Vec::new(),
        })
    }
}

/// Parameters for initiating a text selection from a pointer press.
pub(crate) struct SelectionStart {
    pub(crate) scope: String,
    pub(crate) segment_ix: usize,
    pub(crate) offset: usize,
    pub(crate) click_count: usize,
    pub(crate) position: Point<Pixels>,
    pub(crate) clicked_link: Option<String>,
}

/// Custom GPUI element wrapping `StyledText` with selection highlight painting and pointer hit-testing.
pub(crate) struct SelectableText {
    text: StyledText,
    scope: String,
    segment_ix: usize,
    display_text: String,
    spans: Vec<DisplaySpan>,
    block_kind: BlockKind,
    join_plain: &'static str,
    join_markdown: &'static str,
    links: Vec<(Range<usize>, String)>,
    frame: Rc<RefCell<SelectionFrame>>,
    active_range: Option<Range<usize>>,
    highlight_bg: Hsla,
    surface: WeakEntity<AgentSurface>,
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text.prepaint(None, inspector_id, bounds, state, window, cx);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.frame.borrow_mut().segments.push(SegmentMeta {
            scope: self.scope.clone(),
            segment_ix: self.segment_ix,
            display_text: self.display_text.clone(),
            spans: self.spans.clone(),
            block_kind: self.block_kind.clone(),
            join_plain: self.join_plain,
            join_markdown: self.join_markdown,
            layout: self.text.layout().clone(),
            bounds,
        });
        hitbox
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = self.text.layout().clone();
        let hovered_link = hitbox.is_hovered(window)
            && !self.links.is_empty()
            && layout
                .index_for_position(window.mouse_position())
                .ok()
                .is_some_and(|ix| self.links.iter().any(|(range, _)| range.contains(&ix)));
        window.set_cursor_style(
            if hovered_link {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            },
            hitbox,
        );

        let _ = layout.paint_background(window, cx);
        if let Some(range) = self.active_range.clone() {
            for rect in selection_rects(&layout, range) {
                window.paint_quad(fill(rect, self.highlight_bg));
            }
        }
        let _ = layout.paint_foreground(window, cx);

        let hitbox = hitbox.clone();
        let scope = self.scope.clone();
        let segment_ix = self.segment_ix;
        let display_text = self.display_text.clone();
        let links = self.links.clone();
        let surface = self.surface.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hitbox.is_hovered(window) {
                return;
            }
            let raw = match layout.index_for_position(event.position) {
                Ok(ix) | Err(ix) => ix,
            };
            let offset = clamp_char_boundary(&display_text, raw);
            let clicked_link = layout
                .index_for_position(event.position)
                .ok()
                .and_then(|ix| links.iter().find(|(range, _)| range.contains(&ix)))
                .map(|(_, url)| url.clone());
            let _ = surface.update(cx, |this, cx| {
                this.close_thread_menu(cx);
                this.begin_text_selection(
                    SelectionStart {
                        scope: scope.clone(),
                        segment_ix,
                        offset,
                        click_count: event.click_count,
                        position: event.position,
                        clicked_link: clicked_link.clone(),
                    },
                    window,
                    cx,
                );
            });
            cx.stop_propagation();
        });
    }
}

/// Computes visual highlight rectangles covering `range` across wrapped lines of `layout`.
pub(crate) fn selection_rects(layout: &TextLayout, range: Range<usize>) -> Vec<Bounds<Pixels>> {
    if range.is_empty() {
        return Vec::new();
    }
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let mut rects = Vec::new();
    let mut line_y = bounds.origin.y;
    let mut line_start_ix = 0usize;
    for wrapped in layout.line_layouts() {
        let line_len = wrapped.len();
        let mut breaks = vec![0usize];
        for boundary in wrapped.wrap_boundaries() {
            if let Some(glyph) = wrapped
                .unwrapped_layout
                .runs
                .get(boundary.run_ix)
                .and_then(|run| run.glyphs.get(boundary.glyph_ix))
            {
                breaks.push(glyph.index);
            }
        }
        for (row_ix, &row_start) in breaks.iter().enumerate() {
            let row_end = breaks.get(row_ix + 1).copied().unwrap_or(line_len);
            let row_abs_start = line_start_ix + row_start;
            let row_abs_end = line_start_ix + row_end;
            let sel_start = range.start.max(row_abs_start);
            let sel_end = range.end.min(row_abs_end);
            if sel_start < sel_end {
                let row_x0 = wrapped.unwrapped_layout.x_for_index(row_start);
                let x1 = bounds.origin.x + (wrapped.unwrapped_layout.x_for_index(sel_start - line_start_ix) - row_x0);
                let x2 = bounds.origin.x + (wrapped.unwrapped_layout.x_for_index(sel_end - line_start_ix) - row_x0);
                rects.push(Bounds::from_corners(
                    point(x1, line_y),
                    point(x2.max(x1 + px(2.)), line_y + line_height),
                ));
            }
            line_y += line_height;
        }
        line_start_ix += line_len + 1;
    }
    rects
}

/// Clamps `offset` to the nearest valid UTF-8 character boundary at or before `offset`.
pub(crate) fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    let mut idx = offset.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Short leading slice used to detect if a streaming block restructured under a selection.
pub(crate) fn snippet_prefix(text: &str) -> String {
    text.chars().take(24).collect()
}

/// Byte range of the `\n`-delimited line containing `offset` (or the entire segment if single-line).
pub(crate) fn line_bounds_at(text: &str, offset: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let idx = clamp_char_boundary(text, offset);
    let start = text[..idx].rfind('\n').map_or(0, |nl| nl + 1);
    let end = text[idx..].find('\n').map_or(text.len(), |nl| idx + nl);
    start..end
}

/// Byte range of the word or punctuation/whitespace run containing `offset`.
pub(crate) fn word_bounds(text: &str, offset: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let idx = clamp_char_boundary(text, offset);
    let classify = |c: char| -> u8 {
        if c.is_alphanumeric() || c == '_' {
            1
        } else if c.is_whitespace() {
            2
        } else {
            3
        }
    };
    let anchor_ix = if idx < text.len() {
        idx
    } else {
        text.char_indices().next_back().map_or(0, |(i, _)| i)
    };
    let Some(anchor_ch) = text[anchor_ix..].chars().next() else {
        return 0..0;
    };
    let kind = classify(anchor_ch);
    let mut start = anchor_ix;
    for (i, c) in text[..anchor_ix].char_indices().rev() {
        if classify(c) == kind {
            start = i;
        } else {
            break;
        }
    }
    let mut end = anchor_ix + anchor_ch.len_utf8();
    for (i, c) in text[end..].char_indices() {
        if classify(c) == kind {
            end = anchor_ix + anchor_ch.len_utf8() + i + c.len_utf8();
        } else {
            break;
        }
    }
    start..end
}

/// Returns a backtick fence longer than any consecutive backtick run inside `code`.
pub(crate) fn code_fence_for(code: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for b in code.bytes() {
        if b == b'`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

/// Formats `code` inside a fenced Markdown block with an optional language tag.
pub(crate) fn format_fenced_code(language: Option<&str>, code: &str) -> String {
    let fence = code_fence_for(code);
    let lang = language.map_or_default(str::trim);
    if lang.is_empty() {
        format!("{fence}\n{code}\n{fence}")
    } else {
        format!("{fence}{lang}\n{code}\n{fence}")
    }
}

fn wrap_inline_code(code: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for b in code.bytes() {
        if b == b'`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    if code.starts_with('`')
        || code.ends_with('`')
        || (code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty())
    {
        format!("{fence} {code} {fence}")
    } else {
        format!("{fence}{code}{fence}")
    }
}

/// Reconstructs inline Markdown for `range` within a segment's `display_text` and `spans`.
/// Returns `(markdown, touched_formatting)`.
pub(crate) fn reconstruct_inline_markdown(
    display_text: &str,
    spans: &[DisplaySpan],
    range: Range<usize>,
) -> (String, bool) {
    let mut out = String::new();
    let mut formatted = false;
    let mut cursor = range.start;

    for span in spans {
        if span.range.end <= range.start || span.range.start >= range.end {
            continue;
        }
        if span.range.start > cursor {
            out.push_str(&display_text[cursor..span.range.start]);
        }
        let overlap_start = range.start.max(span.range.start);
        let overlap_end = range.end.min(span.range.end);
        let look = &span.look;

        if let Some(url) = &look.link {
            formatted = true;
            let label_end = span.label_end.unwrap_or(span.range.end);
            let label_start = overlap_start.min(label_end);
            let label_slice_end = overlap_end.min(label_end);
            let label = &display_text[label_start..label_slice_end];
            if label.is_empty() {
                out.push_str(&display_text[overlap_start..overlap_end]);
            } else if label == url.as_str() {
                out.push_str(url);
            } else {
                let inner = apply_text_decorations(label, look);
                out.push('[');
                out.push_str(&inner);
                out.push_str("](");
                out.push_str(url);
                out.push(')');
            }
        } else {
            formatted = true;
            let chunk = &display_text[overlap_start..overlap_end];
            out.push_str(&apply_text_decorations(chunk, look));
        }
        cursor = overlap_end;
    }

    if cursor < range.end {
        out.push_str(&display_text[cursor..range.end]);
    }
    (out, formatted)
}

fn apply_text_decorations(chunk: &str, look: &markdown::Look) -> String {
    let mut s = if look.code {
        wrap_inline_code(chunk)
    } else {
        chunk.to_string()
    };
    if look.strike {
        s = format!("~~{s}~~");
    }
    if look.strong && look.emphasis {
        s = format!("***{s}***");
    } else if look.strong {
        s = format!("**{s}**");
    } else if look.emphasis {
        s = format!("*{s}*");
    }
    s
}

/// Extracts plain text and Markdown from ordered `segments` for `selection`.
pub(crate) fn extract_from_segments(
    segments: &[SegmentContent<'_>],
    selection: &ThreadSelection,
) -> Option<ExtractedSelection> {
    if selection.is_empty() {
        return None;
    }
    let mut selected: Vec<(&SegmentContent<'_>, Range<usize>)> = Vec::new();
    for seg in segments {
        if let Some(range) = selection.range_for_segment(&selection.scope, seg.segment_ix, seg.display_text) {
            selected.push((seg, range));
        }
    }
    if selected.is_empty() {
        return None;
    }

    let mut plain = String::new();
    for (idx, (seg, range)) in selected.iter().enumerate() {
        if idx > 0 {
            plain.push_str(seg.join_plain);
        }
        plain.push_str(&seg.display_text[range.clone()]);
    }

    let single_code_block = match &selected[0].0.block_kind {
        BlockKind::CodeLine { block_id, language }
            if selected.iter().all(
                |(seg, _)| matches!(&seg.block_kind, BlockKind::CodeLine { block_id: other, .. } if other == block_id),
            ) =>
        {
            Some(language.clone())
        }
        _ => None,
    };

    if let Some(language) = single_code_block {
        let markdown = format_fenced_code(language.as_deref(), &plain);
        return Some(ExtractedSelection {
            plain,
            markdown,
            has_markdown: true,
            is_code: true,
            code_language: language,
        });
    }

    let multi_segment = selected.len() > 1;
    let mut md = String::new();
    let mut has_markdown = false;
    let mut open_code: Option<(String, Option<String>, Vec<String>)> = None;

    let flush_code =
        |open_code: &mut Option<(String, Option<String>, Vec<String>)>, md: &mut String, has_markdown: &mut bool| {
            if let Some((_, language, lines)) = open_code.take() {
                *has_markdown = true;
                if !md.is_empty() {
                    md.push_str("\n\n");
                }
                md.push_str(&format_fenced_code(language.as_deref(), &lines.join("\n")));
            }
        };

    for (seg, range) in &selected {
        if let BlockKind::CodeLine { block_id, language } = seg.block_kind {
            let line = seg.display_text[range.clone()].to_string();
            match &mut open_code {
                Some((cur_id, _, lines)) if cur_id == block_id => lines.push(line),
                _ => {
                    flush_code(&mut open_code, &mut md, &mut has_markdown);
                    open_code = Some((block_id.clone(), language.clone(), vec![line]));
                }
            }
            continue;
        }

        flush_code(&mut open_code, &mut md, &mut has_markdown);
        if !md.is_empty() {
            md.push_str(seg.join_markdown);
        }

        let (inline_md, inline_formatted) = reconstruct_inline_markdown(seg.display_text, seg.spans, range.clone());
        if inline_formatted {
            has_markdown = true;
        }
        let whole_or_start = range.start == 0 && (multi_segment || range.end == seg.display_text.len());
        match seg.block_kind {
            BlockKind::Plain => md.push_str(&inline_md),
            BlockKind::Heading(level) => {
                if whole_or_start {
                    has_markdown = true;
                    for _ in 0..(*level).clamp(1, 6) {
                        md.push('#');
                    }
                    md.push(' ');
                }
                md.push_str(&inline_md);
            }
            BlockKind::ListItem { depth, marker } => {
                if whole_or_start {
                    has_markdown = true;
                    for _ in 0..*depth {
                        md.push_str("  ");
                    }
                    if marker == "•" {
                        md.push_str("- ");
                    } else {
                        md.push_str(marker);
                        md.push(' ');
                    }
                }
                md.push_str(&inline_md);
            }
            BlockKind::Quote => {
                if whole_or_start {
                    has_markdown = true;
                    md.push_str("> ");
                }
                md.push_str(&inline_md);
            }
            BlockKind::TableCell { row_start } => {
                if multi_segment {
                    has_markdown = true;
                    if *row_start {
                        md.push_str("| ");
                    }
                }
                md.push_str(&inline_md);
            }
            BlockKind::CodeLine { .. } => {}
        }
    }
    flush_code(&mut open_code, &mut md, &mut has_markdown);

    Some(ExtractedSelection {
        plain,
        markdown: md,
        has_markdown,
        is_code: false,
        code_language: None,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        BlockKind, DisplaySpan, SegmentContent, SelectionGranularity, SelectionPoint, ThreadSelection,
        extract_from_segments, format_fenced_code, line_bounds_at, reconstruct_inline_markdown, word_bounds,
    };
    use crate::markdown;

    #[test]
    fn word_bounds_handles_ascii_punctuation_and_utf8() {
        let s = "hello, world_2 — café!";
        assert_eq!(&s[word_bounds(s, 1)], "hello");
        assert_eq!(&s[word_bounds(s, 8)], "world_2");
        let cafe_at = s.find("café").unwrap();
        assert_eq!(&s[word_bounds(s, cafe_at + 2)], "café");
    }

    #[test]
    fn reconstructs_inline_markdown_including_links_without_duplicating_url() {
        let display = "See docs (https://example.org) and foo_bar now.";
        let spans = vec![
            DisplaySpan {
                range: 4..30,
                look: markdown::Look {
                    link: Some("https://example.org".into()),
                    ..Default::default()
                },
                label_end: Some(8),
            },
            DisplaySpan {
                range: 35..42,
                look: markdown::Look {
                    code: true,
                    ..Default::default()
                },
                label_end: None,
            },
        ];
        let (md, formatted) = reconstruct_inline_markdown(display, &spans, 0..display.len());
        assert!(formatted);
        assert_eq!(md, "See [docs](https://example.org) and `foo_bar` now.");

        let (plain_md, plain_formatted) = reconstruct_inline_markdown(display, &spans, 31..34);
        assert!(!plain_formatted);
        assert_eq!(plain_md, "and");
    }

    #[test]
    fn extracts_single_code_block_plain_and_fenced_markdown() {
        let block = BlockKind::CodeLine {
            block_id: "md-1-0".into(),
            language: Some("rust".into()),
        };
        let segs = vec![
            SegmentContent {
                segment_ix: 0,
                display_text: "fn main() {",
                spans: &[],
                block_kind: &block,
                join_plain: "\n\n",
                join_markdown: "\n\n",
            },
            SegmentContent {
                segment_ix: 1,
                display_text: "    println!(\"hi\");",
                spans: &[],
                block_kind: &block,
                join_plain: "\n",
                join_markdown: "\n",
            },
        ];
        let sel = ThreadSelection {
            scope: "turn-1".into(),
            anchor: SelectionPoint { segment: 0, offset: 0 },
            head: SelectionPoint {
                segment: 1,
                offset: segs[1].display_text.len(),
            },
            granularity: SelectionGranularity::Char,
            anchor_word: 0..0,
            anchor_snippet: None,
        };
        let extracted = extract_from_segments(&segs, &sel).unwrap();
        assert!(extracted.is_code);
        assert!(extracted.has_markdown);
        assert_eq!(extracted.code_language.as_deref(), Some("rust"));
        assert_eq!(extracted.plain, "fn main() {\n    println!(\"hi\");");
        assert_eq!(extracted.markdown, "```rust\nfn main() {\n    println!(\"hi\");\n```");
    }

    #[test]
    fn extracts_cross_block_heading_prose_and_code() {
        let heading = BlockKind::Heading(2);
        let plain_block = BlockKind::Plain;
        let code = BlockKind::CodeLine {
            block_id: "c1".into(),
            language: Some("sh".into()),
        };
        let bold = vec![DisplaySpan {
            range: 4..8,
            look: markdown::Look {
                strong: true,
                ..Default::default()
            },
            label_end: None,
        }];
        let segs = vec![
            SegmentContent {
                segment_ix: 0,
                display_text: "Setup",
                spans: &[],
                block_kind: &heading,
                join_plain: "",
                join_markdown: "",
            },
            SegmentContent {
                segment_ix: 1,
                display_text: "Run this first.",
                spans: &bold,
                block_kind: &plain_block,
                join_plain: "\n\n",
                join_markdown: "\n\n",
            },
            SegmentContent {
                segment_ix: 2,
                display_text: "cargo test",
                spans: &[],
                block_kind: &code,
                join_plain: "\n\n",
                join_markdown: "\n\n",
            },
        ];
        let sel = ThreadSelection {
            scope: "s".into(),
            anchor: SelectionPoint { segment: 0, offset: 0 },
            head: SelectionPoint { segment: 2, offset: 10 },
            granularity: SelectionGranularity::Char,
            anchor_word: 0..0,
            anchor_snippet: None,
        };
        let extracted = extract_from_segments(&segs, &sel).unwrap();
        assert!(!extracted.is_code);
        assert!(extracted.has_markdown);
        assert_eq!(extracted.plain, "Setup\n\nRun this first.\n\ncargo test");
        assert_eq!(
            extracted.markdown,
            "## Setup\n\nRun **this** first.\n\n```sh\ncargo test\n```"
        );
    }

    #[test]
    fn code_fence_widens_when_code_contains_backticks() {
        let fenced = format_fenced_code(Some("md"), "```\nhi\n```");
        assert_eq!(fenced, "````md\n```\nhi\n```\n````");
    }

    #[test]
    fn line_bounds_selects_single_line_in_multiline_text() {
        let code = "line one\nline two\nline three";
        assert_eq!(&code[line_bounds_at(code, 2)], "line one");
        assert_eq!(&code[line_bounds_at(code, 12)], "line two");
        assert_eq!(&code[line_bounds_at(code, 25)], "line three");
    }

    #[test]
    fn reversed_selection_orders_correctly_and_clamps_to_char_boundaries() {
        let sel = ThreadSelection {
            scope: "t".into(),
            anchor: SelectionPoint { segment: 0, offset: 8 },
            head: SelectionPoint { segment: 0, offset: 1 },
            granularity: SelectionGranularity::Char,
            anchor_word: 0..0,
            anchor_snippet: None,
        };
        let text = "a café b";
        let range = sel.range_for_segment("t", 0, text).unwrap();
        assert!(text.is_char_boundary(range.start));
        assert!(text.is_char_boundary(range.end));
        assert_eq!(&text[range], " café ");
    }
}
