// SPDX-License-Identifier: MIT
//! Selectable text elements and cross-block selection state for the Agent's surface.

use std::{
    borrow::Cow,
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use base64::Engine as _;
use crowbar_protocol::lever::{
    ForkMessage, ForkPoint, MAX_THUMBNAIL_PNG_BYTES, MAX_VIDEO_STILL_PNG_BYTES, MAX_VIEWED_COPY_PNG_BYTES,
    MAX_VIEWED_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE, VIDEO_STILL_MAX_EDGE, VIEWED_COPY_MAX_EDGE,
};
use gpui::{prelude::*, *};

use super::{
    AgentSurface, ControlFrame,
    lightbox::LightboxState,
    links::Link,
    previews::Previews,
    reading::{Highlight, Reading},
    thread_list::SearchHit,
};
pub(crate) use crate::model::{SelectionGranularity, SelectionPoint, ThreadSelection};
use crate::{
    agent::{
        AgentState,
        quote_place::{QuotePlace, sent_words},
        types::ThreadSummary,
    },
    markdown,
    model::QuotePopoverState,
    quote_card::QuoteCard,
    theme::Palette,
    ui::icon,
};

/// The scope of an archived thread's messages. They can be copied but not
/// quoted, since the thread takes no message until it is restored.
pub(crate) const ARCHIVED_SCOPE: &str = "archived-";

pub(crate) struct PressedLink {
    pub(super) link: Link,
    pub(super) at: Point<Pixels>,
    pub(super) writing: bool,
}

impl PressedLink {
    pub(super) fn holds(&self, position: Point<Pixels>) -> bool {
        (position - self.at).magnitude() <= 4.
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub(super) enum Copied {
    Text,
    Markdown,
}

/// Snapshot needed to render the floating selection pill.
#[derive(Clone, Debug)]
pub(crate) struct SelectionPillSnapshot {
    pub(crate) in_parent: bool,
    /// Whether a quote of the selection would take any words.
    pub(crate) quotable: bool,
    pub(crate) extracted: ExtractedSelection,
    pub(crate) anchor: Bounds<Pixels>,
    pub(crate) source: Option<Bounds<Pixels>>,
    pub(crate) thread_area: Option<Bounds<Pixels>>,
    pub(super) copied: Option<Copied>,
}

const MAX_PNG_DECODE_EDGE: u32 = 8192;
const MAX_PNG_DECODE_PIXELS: usize = 16 * 1024 * 1024;
const MAX_PNG_DECODE_ALLOC: u64 = 128 * 1024 * 1024;
const LIGHTBOX_MAX_EDGE: u32 = 1920;

/// The part of a picture `width` by `height` that fills a frame of `shape`
/// (its width over its height) about the picture's centre, as `(left, top,
/// width, height)`.
pub(crate) fn crop_to_shape(width: u32, height: u32, shape: f32) -> (u32, u32, u32, u32) {
    if width == 0 || height == 0 || shape <= 0. {
        return (0, 0, width, height);
    }
    if width as f32 / height as f32 > shape {
        let kept = ((height as f32 * shape).round() as u32).clamp(1, width);
        ((width - kept) / 2, 0, kept, height)
    } else {
        let kept = ((width as f32 / shape).round() as u32).clamp(1, height);
        (0, (height - kept) / 2, width, kept)
    }
}

fn decode_png_base64_bounded(
    data_base64: &str,
    max_edge: u32,
    shape: Option<f32>,
) -> Option<(u32, u32, Arc<RenderImage>)> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_base64.trim())
        .ok()?;
    decode_png_bounded(&bytes, max_edge, shape, MAX_PNG_DECODE_EDGE)
}

fn decode_png_bounded(
    bytes: &[u8],
    max_edge: u32,
    shape: Option<f32>,
    decode_edge: u32,
) -> Option<(u32, u32, Arc<RenderImage>)> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(decode_edge);
    limits.max_image_height = Some(decode_edge);
    limits.max_alloc = Some(MAX_PNG_DECODE_ALLOC);
    reader.limits(limits.clone());
    let (orig_w, orig_h) = reader.into_dimensions().ok()?;
    if orig_w.max(orig_h) > decode_edge || (orig_w as usize).saturating_mul(orig_h as usize) > MAX_PNG_DECODE_PIXELS {
        return None;
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    reader.limits(limits);
    let decoded = reader.decode().ok()?.into_rgba8();
    let decoded = match shape {
        Some(shape) => {
            let (left, top, width, height) = crop_to_shape(orig_w, orig_h, shape);
            image::imageops::crop_imm(&decoded, left, top, width, height).to_image()
        }
        None => decoded,
    };
    let (full_w, full_h) = decoded.dimensions();
    let rgba = if full_w > max_edge || full_h > max_edge {
        let scale = f64::from(max_edge) / f64::from(full_w.max(full_h));
        let dst_w = ((f64::from(full_w) * scale).round() as u32).max(1);
        let dst_h = ((f64::from(full_h) * scale).round() as u32).max(1);
        image::imageops::resize(&decoded, dst_w, dst_h, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let (width, height) = rgba.dimensions();
    let render = crowbar_ui::render_image_from_rgba(width, height, rgba.into_raw())?;
    Some((orig_w, orig_h, render))
}

/// Decodes a PNG of at most `max_bytes` and `max_edge`, which it never scales.
fn decode_kept_png(data_base64: &str, max_bytes: usize, max_edge: u32, shape: Option<f32>) -> Option<Arc<RenderImage>> {
    if data_base64.len() > max_bytes.div_ceil(3) * 4 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data_base64).ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    decode_png_bounded(&bytes, max_edge, shape, max_edge).map(|(_, _, render)| render)
}

pub(super) fn generated_thumbnail(data_base64: &str) -> Option<Arc<RenderImage>> {
    decode_kept_png(data_base64, MAX_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE, None)
}

/// The thumbnail of a picture the Agent looked at, cut to fill a frame of
/// `shape` when one is given.
pub(super) fn viewed_thumbnail(data_base64: &str, shape: Option<f32>) -> Option<Arc<RenderImage>> {
    decode_kept_png(data_base64, MAX_VIEWED_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE, shape)
}

/// The still of a video a reply embeds.
pub(crate) fn video_still(data_base64: &str) -> Option<Arc<RenderImage>> {
    decode_kept_png(data_base64, MAX_VIDEO_STILL_PNG_BYTES, VIDEO_STILL_MAX_EDGE, None)
}

/// The larger copy of a picture the Agent looked at.
pub(super) fn viewed_copy(data_base64: &str) -> Option<Arc<RenderImage>> {
    decode_kept_png(data_base64, MAX_VIEWED_COPY_PNG_BYTES, VIEWED_COPY_MAX_EDGE, None)
}

/// Decodes a base64-encoded PNG image with strict bounds for full-size lightbox display.
pub(crate) fn decode_png_base64(data_base64: &str) -> Option<Arc<RenderImage>> {
    decode_png_base64_bounded(data_base64, LIGHTBOX_MAX_EDGE, None).map(|(_, _, render)| render)
}

/// Decodes a base64-encoded PNG image with strict bounds, downscaled for compact tray/popover thumbnails.
pub(crate) fn decode_png_thumbnail_base64(data_base64: &str) -> Option<(u32, u32, Arc<RenderImage>)> {
    decode_png_base64_bounded(data_base64, THUMBNAIL_MAX_EDGE, None)
}

/// Decodes a base64-encoded PNG image as a thumbnail cut to fill a frame of
/// `shape`, so it can be drawn in that frame with rounded corners.
pub(crate) fn decode_png_thumbnail_shaped(data_base64: &str, shape: f32) -> Option<Arc<RenderImage>> {
    decode_png_base64_bounded(data_base64, THUMBNAIL_MAX_EDGE, Some(shape)).map(|(_, _, render)| render)
}

/// View-local state for thread text selection, the floating Quote comment popover,
/// thumbnail image decoding cache, and full-size image lightbox, owned by
/// `AgentSurface` through one encapsulated field.
pub(crate) struct QuoteSelection {
    pub(crate) next_frame: Rc<RefCell<SelectionFrame>>,
    pub(crate) last_frame: Rc<RefCell<SelectionFrame>>,
    pub(crate) selection: Option<ThreadSelection>,
    pub(crate) selecting: bool,
    pub(crate) drag_origin: Option<Point<Pixels>>,
    pub(crate) pending_link: Option<PressedLink>,
    pub(super) archived: Option<String>,
    pub(super) opening_link: Option<Task<()>>,
    pub(super) unopened_link: Option<super::links::Unopened>,
    pub(super) copied: Option<(Copied, Task<()>)>,
    pub(crate) popover: Option<QuotePopoverState>,
    /// The card for a quote being added or a staged quote being edited.
    pub(crate) card: QuoteCard,
    pub(super) copy_focus: FocusHandle,
    /// The person asked to see every staged quote, not the newest few.
    pub(crate) tray_unfolded: bool,
    pub(crate) tray_scroll: ScrollHandle,
    pub(crate) comment_blur: Option<Subscription>,
    pub(super) save_after_paste: Option<Subscription>,
    /// The sent quotes whose places the person opened to read in full.
    pub(crate) details_shown: std::collections::HashSet<String>,
    /// Ends the offer to put removed quotes back.
    pub(crate) undo_lapse: Option<Task<()>>,
    pub(crate) undo_focus: FocusHandle,
    pub(crate) undo_blur: Option<Subscription>,
    /// Counts removals, so each one's offer runs its own time.
    pub(crate) removals: u64,
    pub(super) previews: RefCell<Previews<Arc<RenderImage>>>,
    pub(crate) lightbox: Option<LightboxState>,
    pub(crate) picker_pointer: Option<Point<Pixels>>,
}

impl QuoteSelection {
    pub(crate) fn new(palette: Palette, cx: &mut Context<AgentSurface>) -> Self {
        Self {
            next_frame: Rc::new(RefCell::new(SelectionFrame::default())),
            last_frame: Rc::new(RefCell::new(SelectionFrame::default())),
            selection: None,
            selecting: false,
            drag_origin: None,
            pending_link: None,
            archived: None,
            opening_link: None,
            unopened_link: None,
            copied: None,
            popover: None,
            card: QuoteCard::new(palette, cx),
            copy_focus: cx.focus_handle().tab_stop(true),
            tray_unfolded: false,
            tray_scroll: ScrollHandle::new(),
            comment_blur: None,
            save_after_paste: None,
            details_shown: std::collections::HashSet::new(),
            undo_lapse: None,
            undo_focus: cx.focus_handle().tab_stop(true),
            undo_blur: None,
            removals: 0,
            previews: RefCell::default(),
            lightbox: None,
            picker_pointer: None,
        }
    }

    pub(super) fn leave_words(&mut self) {
        self.selection = None;
        self.selecting = false;
        self.drag_origin = None;
        self.pending_link = None;
        self.opening_link = None;
        self.unopened_link = None;
        self.copied = None;
    }

    pub(crate) fn reset(&mut self) {
        self.leave_words();
        self.tray_unfolded = false;
        self.details_shown.clear();
        self.lightbox = None;
    }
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
    pub(crate) location_start: Option<usize>,
}

impl DisplaySpan {
    fn copied_label<'a>(&self, display: &'a str, range: Range<usize>) -> Cow<'a, str> {
        let label = &display[range.clone()];
        let Some(start) = self.location_start.filter(|&at| at < range.end) else {
            return Cow::Borrowed(label);
        };
        let (title, location) = label.split_at(start.saturating_sub(range.start));
        Cow::Owned(format!("{title}{}", location.replace('\u{a0}', " ")))
    }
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
        table_ix: usize,
        row_ix: usize,
        col_ix: usize,
        col_count: usize,
        headed: bool,
    },
}

/// Registered geometry and source metadata for one selectable segment painted in the latest frame.
#[derive(Clone)]
pub(crate) struct SegmentMeta {
    pub(crate) scope: String,
    pub(crate) segment_ix: usize,
    pub(crate) display_text: String,
    pub(crate) spans: Vec<DisplaySpan>,
    /// What the drawer shows in the segment that is not the message's words.
    pub(crate) labels: Vec<Range<usize>>,
    pub(crate) block_kind: BlockKind,
    pub(crate) join_plain: Cow<'static, str>,
    pub(crate) join_markdown: Cow<'static, str>,
    pub(crate) layout: TextLayout,
    pub(crate) bounds: Bounds<Pixels>,
    links: Vec<(Range<usize>, Link)>,
    hitbox: Hitbox,
}

/// What a quote of a selection takes: its words and Markdown, and where in
/// its thread they are when that can be said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SelectedQuote {
    pub(crate) extracted: ExtractedSelection,
    pub(crate) place: Option<QuotePlace>,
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
    pub(crate) join_plain: &'a str,
    pub(crate) join_markdown: &'a str,
}

/// Per-frame registry of selectable segments laid out by `AgentSurface`.
#[derive(Default)]
pub(crate) struct SelectionFrame {
    pub(crate) segments: Vec<SegmentMeta>,
    /// The thread and the message whose words each scope shows.
    pub(crate) messages: HashMap<String, (String, ForkPoint, usize)>,
    pub(crate) parent_area: Option<Bounds<Pixels>>,
    pub(crate) thread_area: Option<Bounds<Pixels>>,
    pub(crate) subagent_area: Option<Bounds<Pixels>>,
}

impl SelectionFrame {
    pub(crate) fn clear(&mut self) {
        self.segments.clear();
        self.messages.clear();
        self.thread_area = None;
        self.parent_area = None;
        self.subagent_area = None;
    }

    pub(crate) fn area_for(&self, anchor: Option<Bounds<Pixels>>) -> Option<Bounds<Pixels>> {
        self.parent_area
            .filter(|area| anchor.is_some_and(|rect| rect.left() < area.right()))
            .or_else(|| {
                self.subagent_area
                    .filter(|area| anchor.is_some_and(|rect| rect.left() >= area.left()))
            })
            .or(self.thread_area)
    }

    pub(super) fn link_at(&self, position: Point<Pixels>, window: &Window) -> Option<(String, Link)> {
        let part = self
            .segments
            .iter()
            .find(|part| part.hitbox.bounds.contains(&position) && part.hitbox.is_hovered_at(position, window))?;
        let at = part.layout.index_for_position(position).ok()?;
        let index = part.links.iter().position(|(range, _)| range.contains(&at))?;
        Some((
            link_id(&part.scope, part.segment_ix, index),
            part.links[index].1.clone(),
        ))
    }

    pub(crate) fn scope_segments(&self, scope: &str) -> Vec<&SegmentMeta> {
        let mut segs: Vec<&SegmentMeta> = self.segments.iter().filter(|s| s.scope == scope).collect();
        segs.sort_by_key(|s| s.segment_ix);
        segs
    }

    /// Leading and trailing content snippets of the first and last non-empty selected slices.
    pub(crate) fn selection_snippets(&self, selection: &ThreadSelection) -> (Option<String>, Option<String>) {
        if selection.is_empty() {
            return (None, None);
        }
        let segs = self.scope_segments(&selection.scope);
        let mut first: Option<String> = None;
        let mut last: Option<String> = None;
        for seg in segs {
            let Some(range) = selection.range_for_segment(&selection.scope, seg.segment_ix, &seg.display_text) else {
                continue;
            };
            let slice = &seg.display_text[range];
            if first.is_none() {
                first = Some(snippet_prefix(slice));
            }
            last = Some(snippet_suffix(slice));
        }
        (first, last)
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
        if selection.anchor_snippet.is_some() || selection.tail_snippet.is_some() {
            let (head_now, tail_now) = self.selection_snippets(selection);
            if selection.anchor_snippet.is_some() && head_now != selection.anchor_snippet {
                return false;
            }
            if selection.tail_snippet.is_some() && tail_now != selection.tail_snippet {
                return false;
            }
        }
        true
    }

    fn scope_content(&self, scope: &str) -> Vec<SegmentContent<'_>> {
        self.scope_segments(scope)
            .into_iter()
            .map(|s| SegmentContent {
                segment_ix: s.segment_ix,
                display_text: &s.display_text,
                spans: &s.spans,
                block_kind: &s.block_kind,
                join_plain: s.join_plain.as_ref(),
                join_markdown: s.join_markdown.as_ref(),
            })
            .collect()
    }

    /// Extracts plain text and Markdown for `selection`.
    pub(crate) fn extract(&self, selection: &ThreadSelection) -> Option<ExtractedSelection> {
        if selection.is_empty() {
            return None;
        }
        extract_from_segments(&self.scope_content(&selection.scope), selection)
    }

    fn message_parts<'a>(&'a self, scopes: Vec<&'a str>) -> Vec<(&'a str, Vec<MessageSegment<'a>>)> {
        scopes
            .into_iter()
            .map(|scope| {
                let segments = self
                    .scope_segments(scope)
                    .into_iter()
                    .map(|s| MessageSegment {
                        segment_ix: s.segment_ix,
                        display_text: &s.display_text,
                        spans: &s.spans,
                        labels: &s.labels,
                        block_kind: &s.block_kind,
                        join_plain: s.join_plain.as_ref(),
                        join_markdown: s.join_markdown.as_ref(),
                    })
                    .collect();
                (scope, segments)
            })
            .collect()
    }

    /// Whether a quote of `selection` would take any words.
    pub(crate) fn quotable(&self, selection: &ThreadSelection) -> bool {
        !selection.scope.starts_with(ARCHIVED_SCOPE)
            && self
                .message_parts(vec![selection.scope.as_str()])
                .first()
                .is_some_and(|(_, segments)| quotable(segments, selection))
    }

    /// What a quote of `selection` takes, as [`quoted_words`] decides it,
    /// and where in its thread the words are: the thread, the message, and
    /// the message's text around them. A reply's text is all of its parts
    /// in order.
    pub(crate) fn quote(&self, selection: &ThreadSelection, state: &AgentState) -> Option<SelectedQuote> {
        if selection.scope.starts_with(ARCHIVED_SCOPE) {
            return None;
        }
        let (thread, point, scopes) = match self.messages.get(&selection.scope) {
            Some((thread, point, _)) => {
                let mut scopes: Vec<(&str, usize)> = self
                    .messages
                    .iter()
                    .filter(|(_, (other, at, _))| other == thread && at == point)
                    .map(|(scope, (_, _, order))| (scope.as_str(), *order))
                    .collect();
                scopes.sort_by_key(|(_, order)| *order);
                (
                    Some(thread.as_str()),
                    Some(*point),
                    scopes.into_iter().map(|(scope, _)| scope).collect(),
                )
            }
            None if selection.scope.starts_with("parent-") => (None, None, vec![selection.scope.as_str()]),
            None => (state.thread(), None, vec![selection.scope.as_str()]),
        };
        let parts = self.message_parts(scopes);
        let title = |thread: &str| {
            state
                .threads()
                .iter()
                .find(|row| row.thread == thread)
                .map_or_else(String::new, |row| row.title.clone())
        };
        let quoted = quoted_words(&parts, selection)?;
        let place = thread
            .and_then(|thread| QuotePlace::record(&quoted.text, quoted.words.clone(), thread, point, &title(thread)));
        Some(SelectedQuote {
            extracted: quoted.extracted,
            place,
        })
    }

    pub(crate) fn quote_source_bounds(&self, selection: &ThreadSelection) -> Option<Bounds<Pixels>> {
        let previous = selection.ordered().0.segment.checked_sub(1)?;
        self.segments
            .iter()
            .find(|s| {
                s.segment_ix == previous
                    && s.scope == selection.scope
                    && s.labels
                        .iter()
                        .any(|label| label.start == 0 && label.end == s.display_text.len())
            })
            .map(|s| s.bounds)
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

    /// Hit-tests `position` within `scope`, handling points above, below, or between segments,
    /// as well as side-by-side segments such as table cells on the same row.
    pub(crate) fn hit_test_in_scope(&self, scope: &str, position: Point<Pixels>) -> Option<SelectionPoint> {
        let segs = self.scope_segments(scope);
        let first = segs.first()?;
        let last = segs.last()?;
        let band: Vec<(usize, f32, f32)> = segs
            .iter()
            .enumerate()
            .filter(|(_, seg)| position.y >= seg.bounds.top() && position.y <= seg.bounds.bottom())
            .map(|(ix, seg)| (ix, seg.bounds.left().into(), seg.bounds.right().into()))
            .collect();
        if let Some(chosen) = pick_segment_in_band(&band, position.x.into()) {
            let seg = segs[chosen];
            let raw = match seg.layout.index_for_position(position) {
                Ok(ix) | Err(ix) => ix,
            };
            return Some(SelectionPoint {
                segment: seg.segment_ix,
                offset: clamp_char_boundary(&seg.display_text, raw),
            });
        }
        let min_top = segs.iter().map(|s| s.bounds.top()).min()?;
        if position.y < min_top {
            return Some(SelectionPoint {
                segment: first.segment_ix,
                offset: 0,
            });
        }
        let max_bottom = segs.iter().map(|s| s.bounds.bottom()).max()?;
        if position.y > max_bottom {
            return Some(SelectionPoint {
                segment: last.segment_ix,
                offset: last.display_text.len(),
            });
        }
        let mut prev: Option<&SegmentMeta> = None;
        for seg in &segs {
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
    state: &'a AgentState,
    thread: Option<&'a str>,
    pub(super) folder: Option<&'a str>,
    link_targets: OnceCell<HashMap<&'a str, &'a ThreadSummary>>,
    controls: &'a Rc<RefCell<ControlFrame>>,
    scroll: &'a ScrollHandle,
    pub(crate) frame: &'a Rc<RefCell<SelectionFrame>>,
    pub(crate) active: Option<&'a ThreadSelection>,
    pub(crate) highlight_bg: Hsla,
    counts: RefCell<HashMap<String, usize>>,
    search: Option<(&'a SearchHit, &'a Reading)>,
    match_scope: RefCell<Option<(String, &'a str)>>,
    matched: Cell<bool>,
}

/// Specification for one selectable text segment rendered in a thread scope.
pub(crate) struct SelectableSegmentSpec {
    pub(crate) scope: String,
    pub(crate) text: StyledText,
    pub(crate) display_text: String,
    pub(crate) spans: Vec<DisplaySpan>,
    /// What the drawer shows in the segment that is not the message's words.
    pub(crate) labels: Vec<Range<usize>>,
    pub(crate) block_kind: BlockKind,
    pub(crate) join_plain: Cow<'static, str>,
    pub(crate) join_markdown: Cow<'static, str>,
    pub(crate) links: Vec<(Range<usize>, Link)>,
}

impl<'a> SelectionRenderCtx<'a> {
    pub(crate) fn new(
        surface: WeakEntity<AgentSurface>,
        quotes: &'a QuoteSelection,
        controls: &'a Rc<RefCell<ControlFrame>>,
        state: &'a AgentState,
        scroll: &'a ScrollHandle,
        highlight_bg: Hsla,
    ) -> Self {
        Self {
            surface,
            state,
            thread: None,
            folder: None,
            link_targets: OnceCell::new(),
            scroll,
            controls,
            frame: &quotes.next_frame,
            active: quotes.selection.as_ref(),
            highlight_bg,
            counts: RefCell::new(HashMap::new()),
            search: None,
            match_scope: RefCell::default(),
            matched: Cell::default(),
        }
        .in_thread(state.thread(), state.cwd())
    }

    fn saved_folder(&self, thread: &str) -> Option<&'a str> {
        self.state
            .threads()
            .iter()
            .find(|row| row.thread == thread)
            .map(|row| row.cwd.as_str())
            .filter(|cwd| !cwd.is_empty())
    }

    pub(super) fn quote_folder(&self, thread: &str) -> Option<&str> {
        if self.thread == Some(thread) {
            self.folder
        } else {
            self.saved_folder(thread)
        }
    }

    pub(super) fn in_thread(mut self, thread: Option<&'a str>, cwd: Option<&'a str>) -> Self {
        self.thread = thread;
        self.folder = cwd.filter(|cwd| !cwd.is_empty()).or_else(|| self.saved_folder(thread?));
        self
    }

    pub(super) fn with_search(mut self, hit: Option<&'a SearchHit>, reading: &'a Reading) -> Self {
        self.search = hit.map(|hit| (hit, reading));
        self
    }

    pub(super) fn mark_prose(&self, scope: &str, point: ForkPoint, whole: &str, part: &str) {
        if let Some((hit, _)) = self.search
            && hit.point == point
            && let Some(range) = whole.substr_range(part)
            && let Ok(at) = usize::try_from(hit.position.offset)
            && range.start <= at
            && at.saturating_add(hit.position.text.len()) <= range.end
            && let Some(before) = self.message_text(point).and_then(|text| text.get(range.start..at))
        {
            self.match_scope.replace(Some((scope.to_owned(), before)));
        }
    }

    pub(super) fn unmatched_passage(
        &self,
        turn: u64,
        belongs: impl Fn(ForkMessage) -> bool,
    ) -> Option<(ForkPoint, AnyElement)> {
        let (hit, _) = self.search?;
        if self.matched.get() || hit.point.turn != turn || !belongs(hit.point.message) {
            return None;
        }
        let scope = format!("search-passage-{turn}");
        self.mark_message(&scope, self.state.thread(), hit.point);
        self.match_scope
            .replace(Some((scope.clone(), hit.excerpt_before_match())));
        Some((hit.point, self.selectable_plain(&scope, hit.excerpt().to_owned(), "")))
    }

    fn highlight(&self, spec: &SelectableSegmentSpec) -> Option<Highlight> {
        let (hit, reading) = self.search?;
        if self.matched.get() {
            return None;
        }
        let (scope, before) = self.match_scope.borrow_mut().take_if(|(name, _)| *name == spec.scope)?;
        let before = before.strip_prefix(spec.join_plain.as_ref())?;
        if let Some(rest) = before.strip_prefix(spec.display_text.as_str()) {
            self.match_scope.replace(Some((scope, rest)));
            return None;
        }
        if !spec.display_text.strip_prefix(before)?.starts_with(&hit.position.text) {
            return None;
        }
        let at = before.len();
        self.matched.set(true);
        Some(reading.highlight(hit.point, at..at + hit.position.text.len()))
    }

    pub(super) fn quotes_person(&self, place: &QuotePlace) -> bool {
        place.quotes_person() && !self.quotes_brief(place)
    }

    fn quotes_brief(&self, place: &QuotePlace) -> bool {
        let Some(point) = place.point.filter(|point| point.message == ForkMessage::Message) else {
            return false;
        };
        let open = self.state.thread() == Some(&place.thread);
        if open && let Some(turn) = self.state.turns().iter().rev().find(|t| t.turn == point.turn) {
            return self.state.is_assignment(turn);
        }
        let parent = if open {
            self.state.task_parent()
        } else {
            self.linked_thread(&place.thread).and_then(|row| row.parent.as_deref())
        };
        point.turn == 1 && parent.is_some()
    }

    pub(super) fn quoted_message(&self, place: &QuotePlace) -> Option<&str> {
        if self.state.thread()? != place.thread {
            return None;
        }
        self.message_text(place.point?)
    }

    fn message_text(&self, point: ForkPoint) -> Option<&'a str> {
        let turn = self.state.turns().iter().rev().find(|t| t.turn == point.turn)?;
        match point.message {
            ForkMessage::Message => Some(&turn.message),
            ForkMessage::Steer(index) => Some(&turn.steered.get(usize::try_from(index).ok()?)?.text),
            ForkMessage::Reply => Some(&turn.answer),
        }
    }

    pub(crate) fn linked_thread(&self, id: &str) -> Option<&ThreadSummary> {
        self.link_targets
            .get_or_init(|| {
                super::link_targets(self.state)
                    .map(|row| (row.thread.as_str(), row))
                    .collect()
            })
            .get(id)
            .copied()
    }

    /// Records that `scope` shows the words of `point` in `thread`, so a
    /// quote from it can say where it came from.
    pub(crate) fn mark_message(&self, scope: &str, thread: Option<&str>, point: ForkPoint) {
        if let Some(thread) = thread {
            if let Some((hit, _)) = self.search
                && hit.point == point
                && point.message != ForkMessage::Reply
                && let Ok(at) = usize::try_from(hit.position.offset)
                && let Some(before) = self.message_text(point).and_then(|text| text.get(..at))
            {
                self.match_scope.replace(Some((scope.to_owned(), before)));
            }
            let mut frame = self.frame.borrow_mut();
            let order = frame.messages.len();
            frame
                .messages
                .entry(scope.to_string())
                .or_insert_with(|| (thread.to_string(), point, order));
        }
    }

    pub(crate) fn can_follow(&self, row: &ThreadSummary, anchored: bool) -> bool {
        super::can_follow_thread(self.state, &row.thread, anchored)
    }

    pub(crate) fn current_conversation(&self, row: &ThreadSummary) -> bool {
        row.conversation && !row.archived && self.state.thread() == Some(row.thread.as_str())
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
        self.selectable_with_padding(spec, px(0.))
    }

    pub(crate) fn selectable_with_padding(&self, spec: SelectableSegmentSpec, padding: Pixels) -> AnyElement {
        let segment_ix = self.next_segment(&spec.scope);
        let active_range = self
            .active
            .and_then(|sel| sel.range_for_segment(&spec.scope, segment_ix, &spec.display_text));
        SelectableText {
            highlight: self.highlight(&spec),
            text: spec.text,
            padding,
            scope: spec.scope,
            segment_ix,
            display_text: spec.display_text,
            spans: spec.spans,
            labels: spec.labels,
            block_kind: spec.block_kind,
            join_plain: spec.join_plain,
            join_markdown: spec.join_markdown,
            links: spec.links,
            controls: self.controls.clone(),
            scroll: self.scroll.clone(),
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
            labels: Vec::new(),
            block_kind: BlockKind::Plain,
            join_plain: Cow::Borrowed(join),
            join_markdown: Cow::Borrowed(join),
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
    pub(crate) clicked_link: Option<(String, Link)>,
}

/// Custom GPUI element wrapping `StyledText` with selection highlight painting and pointer hit-testing.
pub(crate) struct SelectableText {
    text: StyledText,
    padding: Pixels,
    scope: String,
    segment_ix: usize,
    display_text: String,
    spans: Vec<DisplaySpan>,
    labels: Vec<Range<usize>>,
    block_kind: BlockKind,
    join_plain: Cow<'static, str>,
    join_markdown: Cow<'static, str>,
    links: Vec<(Range<usize>, Link)>,
    controls: Rc<RefCell<ControlFrame>>,
    scroll: ScrollHandle,
    frame: Rc<RefCell<SelectionFrame>>,
    active_range: Option<Range<usize>>,
    highlight: Option<Highlight>,
    highlight_bg: Hsla,
    surface: WeakEntity<AgentSurface>,
}

fn link_id(scope: &str, segment_ix: usize, index: usize) -> String {
    format!("link:{scope}:{segment_ix}:{index}")
}

impl SelectableText {
    fn link_controls(&self, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let mut controls = Vec::new();
        for (index, (range, link)) in self.links.iter().enumerate() {
            let rects = selection_rects(self.text.layout(), range.clone());
            let Some(area) = rects.iter().copied().reduce(|area, rect| area.union(&rect)) else {
                continue;
            };
            let id = link_id(&self.scope, self.segment_ix, index);
            let (key, tracked, role, name, menu_link) = match link {
                Link::Thread {
                    id: thread, name, goal, ..
                } => (
                    format!("thread-link-{}-{}-{index}-{thread}", self.scope, self.segment_ix),
                    goal.as_ref()
                        .map_or_else(|| format!("thread-link:{thread}"), |id| format!("goal-link:{id}")),
                    Role::Link,
                    name,
                    None,
                ),
                Link::File { path, name } => (format!("{id}-file-{path}"), id.clone(), Role::Link, name, Some(link)),
                Link::Web { url, name } => (format!("{id}-{url}"), id.clone(), Role::Link, name, Some(link)),
                Link::Copy { url, name } => (format!("{id}-{url}"), id.clone(), Role::Button, name, Some(link)),
            };
            if menu_link.is_some()
                && let Some(view) = self.surface.upgrade()
                && view.read(cx).is_copied(&id)
                && let Some(line) = rects.iter().find(|line| line.intersects(&self.scroll.bounds()))
            {
                let mut note = copied_note(*line, view.read(cx).palette(cx)).into_any_element();
                note.prepaint_as_root(area.origin, area.size.into(), window, cx);
                controls.push(note);
            }
            let focus = Hsla {
                a: 1.,
                ..self.highlight_bg
            };
            let view = self.surface.clone();
            let follow = {
                let (link, id) = (link.clone(), id.clone());
                move |w: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.follow_link(id.clone(), link.clone(), w, cx));
                }
            };
            let press = follow.clone();
            let menu = self.surface.clone();
            let (button, state) = super::focus::track_picker_focus(div().id(SharedString::from(key)), window, cx);
            let mut button = button
                .role(role)
                .aria_label(name.clone())
                .when(state.reveal, |d| {
                    d.child(super::focus::reveal_picker_row(&[&self.scroll]))
                })
                .w(area.size.width)
                .h(area.size.height)
                .children(rects.into_iter().enumerate().map(|(line, rect)| {
                    div()
                        .absolute()
                        .left(rect.left() - area.left())
                        .top(rect.top() - area.top())
                        .w(rect.size.width)
                        .h(rect.size.height)
                        .when(state.focused, |d| {
                            d.border_1().border_color(focus).rounded(px(super::style::RADIUS_S))
                        })
                        .when(line == 0, |d| {
                            d.child(super::tracked(&self.controls, tracked.clone(), true))
                        })
                }))
                .on_a11y_action(AccessibleAction::Click, move |_, w, cx| follow(w, cx))
                .on_key_down(move |event, w, cx| {
                    if crowbar_ui::is_activate_key(event) {
                        cx.stop_propagation();
                        press(w, cx);
                    }
                })
                .when_some(menu_link.cloned(), |d, link| {
                    d.aria_keyshortcuts("Shift+F10")
                        .on_key_down(move |event: &KeyDownEvent, w, cx| {
                            let key = &event.keystroke;
                            if key.key == "menu" || (key.key == "f10" && key.modifiers.shift) {
                                cx.stop_propagation();
                                let at = point(area.left(), area.bottom());
                                let _ = menu.update(cx, |this, cx| {
                                    this.open_link_menu(id.clone(), link.clone(), at, w, cx);
                                });
                            }
                        })
                })
                .into_any_element();
            button.prepaint_as_root(area.origin, area.size.into(), window, cx);
            controls.push(button);
        }
        controls
    }
}

fn copied_note(link: Bounds<Pixels>, p: Palette) -> impl IntoElement {
    deferred(
        anchored()
            .anchor(Anchor::BottomLeft)
            .attach(link, Anchor::TopLeft)
            .offset(point(px(0.), px(-4.)))
            .snap_to_window_with_margin(px(8.))
            .child(
                div()
                    .id("link-copied")
                    .debug_selector(|| "link-copied".into())
                    .role(Role::Status)
                    .aria_label("Copied")
                    .h(p.grow(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(super::style::RADIUS_M))
                    .bg(rgb(p.elevated()))
                    .border_1()
                    .border_color(rgb(p.line))
                    .shadow_md()
                    .text_size(p.interface.px(super::style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.text))
                    .child(icon("check", p.muted, 13.))
                    .child("Copied"),
            ),
    )
    .with_priority(1)
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = (Hitbox, Vec<AnyElement>);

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
        if let Some(highlight) = &self.highlight
            && let Some(line) = selection_rects(self.text.layout(), highlight.range.clone()).first()
        {
            highlight.locate(*line);
        }
        let mut target = bounds;
        target.origin.x -= self.padding;
        target.size.width += self.padding * 2.;
        let hitbox = window.insert_hitbox(target, HitboxBehavior::Normal);
        self.frame.borrow_mut().segments.push(SegmentMeta {
            scope: self.scope.clone(),
            segment_ix: self.segment_ix,
            display_text: self.display_text.clone(),
            spans: self.spans.clone(),
            labels: self.labels.clone(),
            block_kind: self.block_kind.clone(),
            join_plain: self.join_plain.clone(),
            join_markdown: self.join_markdown.clone(),
            layout: self.text.layout().clone(),
            bounds,
            links: self.links.clone(),
            hitbox: hitbox.clone(),
        });
        (hitbox, self.link_controls(window, cx))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        (hitbox, controls): &mut Self::PrepaintState,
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
        if let Some(range) = self
            .active_range
            .clone()
            .or_else(|| self.highlight.as_ref().map(|hit| hit.range.clone()))
        {
            for rect in selection_rects(&layout, range) {
                window.paint_quad(fill(rect, self.highlight_bg));
            }
        }
        let _ = layout.paint_foreground(window, cx);
        for control in controls {
            control.paint(window, cx);
        }

        let hitbox = hitbox.clone();
        let scope = self.scope.clone();
        let segment_ix = self.segment_ix;
        let display_text = self.display_text.clone();
        let surface = self.surface.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                return;
            }
            let clicked_link = surface.upgrade().and_then(|view| {
                let shown = &view.read(cx).quotes.last_frame;
                shown.borrow().link_at(event.position, window)
            });
            if event.button == MouseButton::Right
                && let Some((id, link @ (Link::Web { .. } | Link::Copy { .. } | Link::File { .. }))) = clicked_link
            {
                let _ = surface.update(cx, |this, cx| {
                    this.open_link_menu(id, link, event.position, window, cx);
                });
                cx.stop_propagation();
                return;
            }
            if event.button != MouseButton::Left {
                return;
            }
            let raw = match layout.index_for_position(event.position) {
                Ok(ix) | Err(ix) => ix,
            };
            let offset = clamp_char_boundary(&display_text, raw);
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

/// Short trailing slice used to detect if a streaming tail restructured under a selection.
pub(crate) fn snippet_suffix(text: &str) -> String {
    let mut chars: Vec<char> = text.chars().rev().take(24).collect();
    chars.reverse();
    chars.into_iter().collect()
}

/// Picks the candidate segment in a horizontal row band containing (or nearest to) `x`.
pub(crate) fn pick_segment_in_band(candidates: &[(usize, f32, f32)], x: f32) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for &(idx, left, right) in candidates {
        let dist = if x < left {
            left - x
        } else if x > right {
            x - right
        } else {
            0.
        };
        if best.is_none_or(|(_, best_dist)| dist < best_dist) {
            best = Some((idx, dist));
        }
    }
    best.map(|(idx, _)| idx)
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
    if lang.is_empty() || lang.contains('`') {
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum InlineMark {
    Strike,
    Strong,
    Emphasis,
}

impl InlineMark {
    const ALL: [Self; 3] = [Self::Strike, Self::Strong, Self::Emphasis];

    fn index(self) -> usize {
        match self {
            Self::Strike => 0,
            Self::Strong => 1,
            Self::Emphasis => 2,
        }
    }

    fn marker(self) -> &'static str {
        match self {
            Self::Strike => "~~",
            Self::Strong => "**",
            Self::Emphasis => "*",
        }
    }
}

struct InlinePiece {
    text: String,
    marks: [bool; 3],
    is_atom: bool,
}

fn split_outer_whitespace(text: &str) -> (&str, &str, &str) {
    let trimmed_start = text.trim_start();
    let lead_len = text.len() - trimmed_start.len();
    let core = trimmed_start.trim_end();
    let core_end = lead_len + core.len();
    (&text[..lead_len], core, &text[core_end..])
}

/// Reconstructs inline Markdown for `range` within a segment's `display_text` and `spans`.
/// Returns `(markdown, touched_formatting)`.
pub(crate) fn reconstruct_inline_markdown(
    display_text: &str,
    spans: &[DisplaySpan],
    range: Range<usize>,
) -> (String, bool) {
    let mut pieces: Vec<InlinePiece> = Vec::new();
    let mut formatted = false;
    let mut cursor = range.start;

    for span in spans {
        if span.range.end <= range.start || span.range.start >= range.end {
            continue;
        }
        if span.range.start > cursor {
            pieces.push(InlinePiece {
                text: display_text[cursor..span.range.start].to_string(),
                marks: [false; 3],
                is_atom: false,
            });
        }
        let overlap_start = range.start.max(span.range.start);
        let overlap_end = range.end.min(span.range.end);
        let look = &span.look;
        let marks = [look.strike, look.strong, look.emphasis];

        if let Some(url) = &look.link {
            formatted = true;
            let label_end = span.label_end.unwrap_or(span.range.end);
            let label_start = overlap_start.min(label_end);
            let label_slice_end = overlap_end.min(label_end);
            let label = span.copied_label(display_text, label_start..label_slice_end);
            let label = label.as_ref();
            let is_thread_chip =
                crowbar_protocol::lever::LinkTarget::parse(url) != crowbar_protocol::lever::LinkTarget::Other;
            let full_label = label_start == span.range.start && label_slice_end == label_end;
            if let Some(original) = &look.thread_label
                && full_label
            {
                pieces.push(InlinePiece {
                    text: format!("[{original}]({url})"),
                    marks,
                    is_atom: true,
                });
            } else if is_thread_chip && look.thread_label.is_none() && full_label {
                pieces.push(InlinePiece {
                    text: url.clone(),
                    marks,
                    is_atom: true,
                });
            } else if label.is_empty() {
                pieces.push(InlinePiece {
                    text: display_text[overlap_start..overlap_end].to_string(),
                    marks: [false; 3],
                    is_atom: false,
                });
            } else if label == url.as_str() && (url.starts_with("http://") || url.starts_with("https://")) {
                pieces.push(InlinePiece {
                    text: url.clone(),
                    marks,
                    is_atom: true,
                });
            } else {
                let inner = if look.thread_label.is_some() || is_thread_chip {
                    let mut escaped = String::new();
                    for ch in label.chars() {
                        if matches!(ch, '\\' | '[' | ']' | '*' | '_' | '~' | '`') {
                            escaped.push('\\');
                        }
                        escaped.push(ch);
                    }
                    escaped
                } else if look.code {
                    wrap_inline_code(label)
                } else {
                    label.to_string()
                };
                let destination = if markdown::destination_needs_brackets(url) {
                    Cow::Owned(format!("<{url}>"))
                } else {
                    Cow::Borrowed(url.as_str())
                };
                pieces.push(InlinePiece {
                    text: format!("[{inner}]({destination})"),
                    marks,
                    is_atom: true,
                });
            }
        } else {
            formatted = true;
            let chunk = &display_text[overlap_start..overlap_end];
            if look.code {
                pieces.push(InlinePiece {
                    text: wrap_inline_code(chunk),
                    marks,
                    is_atom: true,
                });
            } else {
                pieces.push(InlinePiece {
                    text: chunk.to_string(),
                    marks,
                    is_atom: false,
                });
            }
        }
        cursor = overlap_end;
    }

    if cursor < range.end {
        pieces.push(InlinePiece {
            text: display_text[cursor..range.end].to_string(),
            marks: [false; 3],
            is_atom: false,
        });
    }

    let mut out = String::new();
    let mut open: Vec<InlineMark> = Vec::new();
    let mut trailing_ws = String::new();

    let close_from = |open: &mut Vec<InlineMark>, from_ix: usize, out: &mut String| {
        while open.len() > from_ix {
            if let Some(mark) = open.pop() {
                out.push_str(mark.marker());
            }
        }
    };

    for (piece_ix, piece) in pieces.iter().enumerate() {
        let is_ws_only = !piece.is_atom && piece.text.trim().is_empty();
        if is_ws_only {
            let effective_marks = if open.is_empty() { [false; 3] } else { piece.marks };
            if let Some(drop_at) = open.iter().position(|m| !effective_marks[m.index()]) {
                close_from(&mut open, drop_at, &mut out);
            }
            if open.is_empty() {
                out.push_str(&trailing_ws);
                trailing_ws.clear();
                out.push_str(&piece.text);
            } else {
                trailing_ws.push_str(&piece.text);
            }
            continue;
        }

        if let Some(drop_at) = open.iter().position(|m| !piece.marks[m.index()]) {
            close_from(&mut open, drop_at, &mut out);
        }

        let mut to_open: Vec<(InlineMark, usize)> = InlineMark::ALL
            .into_iter()
            .filter(|m| piece.marks[m.index()] && !open.contains(m))
            .map(|m| {
                let run_len = pieces[piece_ix..].iter().take_while(|p| p.marks[m.index()]).count();
                (m, run_len)
            })
            .collect();
        to_open.sort_by(|(ma, la), (mb, lb)| lb.cmp(la).then_with(|| ma.index().cmp(&mb.index())));

        if !trailing_ws.is_empty() {
            out.push_str(&trailing_ws);
            trailing_ws.clear();
        }

        if piece.is_atom {
            for (m, _) in to_open {
                out.push_str(m.marker());
                open.push(m);
            }
            out.push_str(&piece.text);
        } else {
            let (lead_ws, core, trail_ws) = split_outer_whitespace(&piece.text);
            if !to_open.is_empty() {
                out.push_str(lead_ws);
                for (m, _) in to_open {
                    out.push_str(m.marker());
                    open.push(m);
                }
            } else {
                out.push_str(lead_ws);
            }
            out.push_str(core);
            if open.is_empty() {
                out.push_str(trail_ws);
            } else {
                trailing_ws.push_str(trail_ws);
            }
        }
    }

    close_from(&mut open, 0, &mut out);
    if !trailing_ws.is_empty() {
        out.push_str(&trailing_ws);
    }

    (out, formatted)
}

fn plain_join<'a>(prev: &BlockKind, kind: &BlockKind, join: &'a str) -> &'a str {
    match (prev, kind) {
        (
            BlockKind::TableCell {
                table_ix: prev_table,
                row_ix: prev_row,
                ..
            },
            BlockKind::TableCell { table_ix, row_ix, .. },
        ) if prev_table == table_ix => {
            if prev_row == row_ix {
                "\t"
            } else {
                "\n"
            }
        }
        _ => join,
    }
}

/// One selectable segment of a message as a quote reads it.
#[derive(Clone, Copy)]
pub(crate) struct MessageSegment<'a> {
    pub(crate) segment_ix: usize,
    pub(crate) display_text: &'a str,
    pub(crate) spans: &'a [DisplaySpan],
    /// What the drawer shows in the segment that is not the message's words.
    pub(crate) labels: &'a [Range<usize>],
    pub(crate) block_kind: &'a BlockKind,
    pub(crate) join_plain: &'a str,
    pub(crate) join_markdown: &'a str,
}

struct OwnSegment {
    segment_ix: usize,
    text: String,
    spans: Vec<DisplaySpan>,
    regions: Vec<(Range<usize>, Range<usize>)>,
}

impl OwnSegment {
    fn of(seg: &MessageSegment<'_>) -> Self {
        let display = seg.display_text;
        let thread_link = |span: &DisplaySpan| {
            span.look.thread_label.is_some()
                || span.look.link.as_deref().is_some_and(|url| {
                    crowbar_protocol::lever::LinkTarget::parse(url) != crowbar_protocol::lever::LinkTarget::Other
                })
        };
        let mut added: Vec<(Range<usize>, String)> =
            seg.labels.iter().map(|range| (range.clone(), String::new())).collect();
        for span in seg.spans {
            let Some(url) = &span.look.link else {
                continue;
            };
            if thread_link(span) {
                let words = span
                    .look
                    .thread_label
                    .as_deref()
                    .map_or_else(|| url.clone(), |label| markdown::line(label).text);
                added.push((span.range.clone(), words));
            } else if let Some(end) = span.label_end.filter(|end| *end < span.range.end) {
                added.push((end..span.range.end, String::new()));
            }
        }
        added.sort_by_key(|(range, _)| range.start);
        let mut own = Self {
            segment_ix: seg.segment_ix,
            text: String::with_capacity(display.len()),
            spans: Vec::new(),
            regions: Vec::new(),
        };
        let mut at = 0;
        for (range, words) in added {
            let start = clamp_char_boundary(display, range.start);
            let end = clamp_char_boundary(display, range.end);
            if start < at || start >= end {
                continue;
            }
            own.text.push_str(&display[at..start]);
            let from = own.text.len();
            own.text.push_str(&words);
            own.regions.push((start..end, from..own.text.len()));
            at = end;
        }
        own.text.push_str(&display[at..]);
        own.spans = seg
            .spans
            .iter()
            .filter_map(|span| {
                let range = own.at(span.range.start, false)..own.at(span.range.end, true);
                let label_end = if span.look.link.is_some() {
                    Some(range.end)
                } else {
                    span.label_end.map(|end| own.at(end, true))
                };
                (range.start < range.end).then(|| DisplaySpan {
                    range,
                    look: span.look.clone(),
                    label_end,
                    location_start: None,
                })
            })
            .collect();
        own
    }

    fn at(&self, offset: usize, ends: bool) -> usize {
        let mut after = (0, 0);
        for (shown, own) in &self.regions {
            if offset <= shown.start {
                return own.start - (shown.start - offset);
            }
            if offset < shown.end {
                return if ends { own.end } else { own.start };
            }
            after = (shown.end, own.end);
        }
        after.1 + (offset - after.0)
    }
}

/// What a quote of a selection takes: the words, the Markdown that sends
/// them, and where they are in the text of their message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuotedWords {
    /// Its `plain` is the words, and its `markdown` what the quote sends.
    pub(crate) extracted: ExtractedSelection,
    /// The message's own words, all of `scopes` in order.
    pub(crate) text: String,
    /// Where the words are in `text`.
    pub(crate) words: Range<usize>,
}

/// The one place a quote's words are decided. `selection` lies in one of
/// `scopes`, the parts of a message in order. Everything a quote takes
/// comes from one range of the message's own words: text the drawer adds
/// is never in it, a thread link it touches is taken whole, and its ends
/// are cut as [`sent_words`] says. The words, the Markdown sent and the
/// range the place records all come from that range.
pub(crate) fn quoted_words(
    scopes: &[(&str, Vec<MessageSegment<'_>>)],
    selection: &ThreadSelection,
) -> Option<QuotedWords> {
    if selection.is_empty() {
        return None;
    }
    let owned: Vec<Vec<OwnSegment>> = scopes
        .iter()
        .map(|(_, segments)| segments.iter().map(OwnSegment::of).collect())
        .collect();
    let (start, end) = selection.ordered();
    let mut text = String::new();
    let mut bases: Vec<Vec<usize>> = Vec::with_capacity(scopes.len());
    let mut prev: Option<(usize, &BlockKind)> = None;
    let (mut from, mut to) = (None, None);
    for (at, ((scope, segments), own)) in scopes.iter().zip(&owned).enumerate() {
        let mut scope_bases = Vec::with_capacity(segments.len());
        for (seg, own) in segments.iter().zip(own) {
            if !own.text.is_empty() {
                if let Some((prev_scope, prev_kind)) = prev {
                    text.push_str(if prev_scope == at {
                        plain_join(prev_kind, seg.block_kind, seg.join_plain)
                    } else {
                        "\n\n"
                    });
                }
                prev = Some((at, seg.block_kind));
            }
            let base = text.len();
            if *scope == selection.scope {
                if seg.segment_ix == start.segment {
                    from = Some(base + own.at(clamp_char_boundary(seg.display_text, start.offset), false));
                }
                if seg.segment_ix == end.segment {
                    to = Some(base + own.at(clamp_char_boundary(seg.display_text, end.offset), true));
                }
            }
            scope_bases.push(base);
            text.push_str(&own.text);
        }
        bases.push(scope_bases);
    }
    let selected = from?..to?;
    if selected.start >= selected.end {
        return None;
    }
    let at = scopes.iter().position(|(scope, _)| *scope == selection.scope)?;
    let core = sent_words(&text, selected.clone(), false)?;
    let within = |base: usize, own: &OwnSegment| base..base + own.text.len();
    let segments: Vec<(&MessageSegment<'_>, &OwnSegment, usize)> = scopes[at]
        .1
        .iter()
        .zip(&owned[at])
        .zip(&bases[at])
        .filter(|((_, own), _)| !own.text.is_empty())
        .map(|((seg, own), base)| (seg, own, *base))
        .collect();
    let overlapping = |range: Range<usize>| {
        segments.iter().filter(move |(_, own, base)| {
            let span = within(*base, own);
            span.start < range.end && range.start < span.end
        })
    };
    let block = |kind: &BlockKind| match kind {
        BlockKind::CodeLine { block_id, .. } => Some(block_id.clone()),
        _ => None,
    };
    let mut blocks = overlapping(core).map(|(seg, _, _)| block(seg.block_kind));
    let code_block = match blocks.next() {
        Some(Some(first)) if blocks.all(|other| other.as_ref() == Some(&first)) => Some(first),
        _ => None,
    };
    let mut words = sent_words(&text, selected.clone(), code_block.is_some())?;
    if let Some(first) = code_block
        .as_ref()
        .and_then(|id| overlapping(selected.clone()).find(|(seg, _, _)| block(seg.block_kind).as_ref() == Some(id)))
    {
        words.start = words.start.max(within(first.2, first.1).start);
    }
    let touched: Vec<_> = overlapping(words.clone()).collect();
    let point = |offset: usize, ends: bool| {
        touched.iter().find_map(|(_, own, base)| {
            let span = within(*base, own);
            let inside = if ends {
                span.start < offset && offset <= span.end
            } else {
                span.start <= offset && offset < span.end
            };
            inside.then(|| SelectionPoint {
                segment: own.segment_ix,
                offset: offset - base,
            })
        })
    };
    let resolved = ThreadSelection {
        scope: selection.scope.clone(),
        anchor: point(words.start, false)?,
        head: point(words.end, true)?,
        granularity: SelectionGranularity::Char,
        anchor_word: 0..0,
        anchor_snippet: None,
        tail_snippet: None,
    };
    let content: Vec<SegmentContent<'_>> = scopes[at]
        .1
        .iter()
        .zip(&owned[at])
        .map(|(seg, own)| SegmentContent {
            segment_ix: own.segment_ix,
            display_text: &own.text,
            spans: &own.spans,
            block_kind: seg.block_kind,
            join_plain: seg.join_plain,
            join_markdown: seg.join_markdown,
        })
        .collect();
    let mut extracted = extract_from_segments(&content, &resolved)?;
    extracted.plain = text[words.clone()].to_string();
    Some(QuotedWords { extracted, text, words })
}

/// Whether [`quoted_words`] would give `selection` a quote, reading only the
/// segments of its part, `segments`, that the selection spans. Those alone
/// decide it.
pub(crate) fn quotable(segments: &[MessageSegment<'_>], selection: &ThreadSelection) -> bool {
    let (start, end) = selection.ordered();
    let spanned: Vec<MessageSegment<'_>> = segments
        .iter()
        .filter(|seg| (start.segment..=end.segment).contains(&seg.segment_ix))
        .copied()
        .collect();
    quoted_words(&[(selection.scope.as_str(), spanned)], selection).is_some()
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
            plain.push_str(plain_join(
                selected[idx - 1].0.block_kind,
                seg.block_kind,
                seg.join_plain,
            ));
        }
        let mut from = range.start;
        for span in seg.spans {
            let is_thread_chip = span.look.thread_label.is_some()
                || span.look.link.as_deref().is_some_and(|url| {
                    crowbar_protocol::lever::LinkTarget::parse(url) != crowbar_protocol::lever::LinkTarget::Other
                });
            if is_thread_chip
                && let Some(end) = span.label_end
                && range.start < end
                && range.end > span.range.start
            {
                plain.push_str(&span.copied_label(seg.display_text, from..end.min(range.end)));
                from = span.range.end.min(range.end);
            }
        }
        plain.push_str(&seg.display_text[from..range.end]);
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
    let mut open_code: Option<(String, Option<String>, String)> = None;
    struct PendingTable {
        table_ix: usize,
        headed: bool,
        col_count: usize,
        join_before: String,
        cells: Vec<(usize, usize, String)>,
    }
    let mut open_table: Option<PendingTable> = None;

    let flush_code =
        |open_code: &mut Option<(String, Option<String>, String)>, md: &mut String, has_markdown: &mut bool| {
            if let Some((_, language, code)) = open_code.take() {
                *has_markdown = true;
                if !md.is_empty() {
                    md.push_str("\n\n");
                }
                md.push_str(&format_fenced_code(language.as_deref(), &code));
            }
        };

    let flush_table = |open_table: &mut Option<PendingTable>, md: &mut String, has_markdown: &mut bool| {
        let Some(table) = open_table.take() else {
            return;
        };
        if !md.is_empty() {
            md.push_str(if table.join_before.is_empty() {
                "\n\n"
            } else {
                &table.join_before
            });
        }
        if table.cells.len() == 1 {
            md.push_str(&table.cells[0].2);
            return;
        }
        *has_markdown = true;
        let mut rows: Vec<(usize, Vec<(usize, String)>)> = Vec::new();
        for (row_ix, col_ix, text) in table.cells {
            if let Some((_, cols)) = rows.last_mut().filter(|(r, _)| *r == row_ix) {
                cols.push((col_ix, text));
            } else {
                rows.push((row_ix, vec![(col_ix, text)]));
            }
        }
        let multi_row = rows.len() > 1;
        let (col_start, col_end) = if multi_row && table.col_count > 0 {
            (0usize, table.col_count)
        } else {
            let min_c = rows
                .iter()
                .flat_map(|(_, cols)| cols.iter().map(|(c, _)| *c))
                .min()
                .unwrap_or(0);
            let max_c = rows
                .iter()
                .flat_map(|(_, cols)| cols.iter().map(|(c, _)| *c))
                .max()
                .unwrap_or(0);
            (min_c, max_c + 1)
        };
        for (emitted_ix, (row_ix, cols)) in rows.iter().enumerate() {
            if emitted_ix > 0 {
                md.push('\n');
            }
            md.push('|');
            for col in col_start..col_end {
                let cell = cols
                    .iter()
                    .find(|(c, _)| *c == col)
                    .map_or("", |(_, text)| text.as_str());
                md.push(' ');
                if cell.contains('|') {
                    md.push_str(&cell.replace('|', "\\|"));
                } else {
                    md.push_str(cell);
                }
                md.push_str(" |");
            }
            if emitted_ix == 0 && *row_ix == 0 && table.headed && multi_row {
                md.push('\n');
                md.push('|');
                for _ in col_start..col_end {
                    md.push_str(" --- |");
                }
            }
        }
    };

    for (seg, range) in &selected {
        if let BlockKind::CodeLine { block_id, language } = seg.block_kind {
            flush_table(&mut open_table, &mut md, &mut has_markdown);
            let line = seg.display_text[range.clone()].to_string();
            match &mut open_code {
                Some((cur_id, _, code)) if cur_id == block_id => {
                    code.push_str(seg.join_markdown);
                    code.push_str(&line);
                }
                _ => {
                    flush_code(&mut open_code, &mut md, &mut has_markdown);
                    open_code = Some((block_id.clone(), language.clone(), line));
                }
            }
            continue;
        }

        if let BlockKind::TableCell {
            table_ix,
            row_ix,
            col_ix,
            col_count,
            headed,
        } = seg.block_kind
        {
            flush_code(&mut open_code, &mut md, &mut has_markdown);
            let (inline_md, inline_formatted) = reconstruct_inline_markdown(seg.display_text, seg.spans, range.clone());
            if inline_formatted {
                has_markdown = true;
            }
            match &mut open_table {
                Some(table) if table.table_ix == *table_ix => {
                    table.col_count = table.col_count.max(*col_count);
                    table.cells.push((*row_ix, *col_ix, inline_md));
                }
                _ => {
                    flush_table(&mut open_table, &mut md, &mut has_markdown);
                    open_table = Some(PendingTable {
                        table_ix: *table_ix,
                        headed: *headed,
                        col_count: *col_count,
                        join_before: seg.join_markdown.to_string(),
                        cells: vec![(*row_ix, *col_ix, inline_md)],
                    });
                }
            }
            continue;
        }

        flush_code(&mut open_code, &mut md, &mut has_markdown);
        flush_table(&mut open_table, &mut md, &mut has_markdown);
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
            BlockKind::ListItem { depth, marker } if whole_or_start => {
                has_markdown = true;
                let marker = if marker == "•" { "-" } else { marker };
                let prefix = format!("{}{marker} ", "  ".repeat(*depth));
                md.push_str(&prefix);
                for (i, line) in inline_md.split('\n').enumerate() {
                    if i > 0 {
                        md.push('\n');
                        md.extend(std::iter::repeat_n(' ', prefix.len()));
                    }
                    md.push_str(line);
                }
            }
            BlockKind::Quote if whole_or_start => {
                has_markdown = true;
                md.push_str("> ");
                md.push_str(&inline_md.replace('\n', "\n> "));
            }
            BlockKind::Quote | BlockKind::ListItem { .. } => md.push_str(&inline_md),
            BlockKind::TableCell { .. } | BlockKind::CodeLine { .. } => {}
        }
    }
    flush_code(&mut open_code, &mut md, &mut has_markdown);
    flush_table(&mut open_table, &mut md, &mut has_markdown);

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
        extract_from_segments, format_fenced_code, line_bounds_at, pick_segment_in_band, reconstruct_inline_markdown,
        snippet_suffix, word_bounds,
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
                location_start: None,
            },
            DisplaySpan {
                range: 35..42,
                look: markdown::Look {
                    code: true,
                    ..Default::default()
                },
                label_end: None,
                location_start: None,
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
    fn merges_shared_outer_markdown_marks_across_nested_inline_code_and_emphasis() {
        let roundtrip = |source: &str| {
            let line = markdown::line(source);
            let spans: Vec<DisplaySpan> = line
                .spans
                .iter()
                .map(|s| DisplaySpan {
                    range: s.range.clone(),
                    look: s.look.clone(),
                    label_end: None,
                    location_start: None,
                })
                .collect();
            let (md, formatted) = reconstruct_inline_markdown(&line.text, &spans, 0..line.text.len());
            assert!(formatted);
            md
        };

        assert_eq!(
            roundtrip("**The `crowbar` command line**: apps"),
            "**The `crowbar` command line**: apps"
        );
        assert_eq!(roundtrip("**run `foo` now**"), "**run `foo` now**");
        assert_eq!(roundtrip("**`a` `b`**"), "**`a` `b`**");
        assert_eq!(roundtrip("*hello **world** there*"), "*hello **world** there*");

        assert_eq!(
            roundtrip("[Plan](<docs/First draft.md:12>)"),
            "[Plan](<docs/First draft.md:12>)"
        );
        assert_eq!(roundtrip("[notes.md](notes.md)"), "[notes.md](notes.md)");
        for text in ["See https://example.org/50% now", "Visit http://reader@example.org/doc"] {
            assert_eq!(roundtrip(text), text);
        }
        assert_eq!(roundtrip("[Plan](<docs/plan).md>)"), "[Plan](<docs/plan).md>)");

        let overlap_text = "bold-italic just-italic";
        let overlap_spans = vec![
            DisplaySpan {
                range: 0..11,
                look: markdown::Look {
                    strong: true,
                    emphasis: true,
                    ..Default::default()
                },
                label_end: None,
                location_start: None,
            },
            DisplaySpan {
                range: 11..overlap_text.len(),
                look: markdown::Look {
                    emphasis: true,
                    ..Default::default()
                },
                label_end: None,
                location_start: None,
            },
        ];
        let (overlap_md, overlap_fmt) =
            reconstruct_inline_markdown(overlap_text, &overlap_spans, 0..overlap_text.len());
        assert!(overlap_fmt);
        assert_eq!(overlap_md, "***bold-italic** just-italic*");

        let line = markdown::line("**The `crowbar` command line**");
        let spans: Vec<DisplaySpan> = line
            .spans
            .iter()
            .map(|s| DisplaySpan {
                range: s.range.clone(),
                look: s.look.clone(),
                label_end: None,
                location_start: None,
            })
            .collect();
        let (partial_left, _) = reconstruct_inline_markdown(&line.text, &spans, 0..4);
        assert_eq!(partial_left, "**The** ");
        let (partial_right, _) = reconstruct_inline_markdown(&line.text, &spans, 11..line.text.len());
        assert_eq!(partial_right, " **command line**");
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
            tail_snippet: None,
        };
        let extracted = extract_from_segments(&segs, &sel).unwrap();
        assert!(extracted.is_code);
        assert!(extracted.has_markdown);
        assert_eq!(extracted.code_language.as_deref(), Some("rust"));
        assert_eq!(extracted.plain, "fn main() {\n    println!(\"hi\");");
        assert_eq!(extracted.markdown, "```rust\nfn main() {\n    println!(\"hi\");\n```");
    }

    #[test]
    fn copying_multiline_quotes_and_list_items_keeps_each_line_in_its_block() {
        let text = "one\ntwo";
        for (kind, expected) in [
            (BlockKind::Quote, "> one\n> two"),
            (
                BlockKind::ListItem {
                    depth: 1,
                    marker: "•".into(),
                },
                "  - one\n    two",
            ),
            (
                BlockKind::ListItem {
                    depth: 0,
                    marker: "12.".into(),
                },
                "12. one\n    two",
            ),
        ] {
            let segment = SegmentContent {
                segment_ix: 0,
                display_text: text,
                spans: &[],
                block_kind: &kind,
                join_plain: "",
                join_markdown: "",
            };
            let selection = ThreadSelection {
                scope: "s".into(),
                anchor: SelectionPoint { segment: 0, offset: 0 },
                head: SelectionPoint {
                    segment: 0,
                    offset: text.len(),
                },
                granularity: SelectionGranularity::Char,
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            };
            let copy = extract_from_segments(&[segment], &selection).unwrap();
            assert_eq!(copy.plain, text);
            assert_eq!(copy.markdown, expected);
        }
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
            location_start: None,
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
            tail_snippet: None,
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
    fn a_diff_in_a_longer_selection_keeps_its_signs_on_their_lines() {
        let code = BlockKind::CodeLine {
            block_id: "patch".into(),
            language: Some("diff".into()),
        };
        let segments = [
            ("Edit", &BlockKind::Plain, ""),
            ("-", &code, "\n\n"),
            ("old", &code, ""),
            ("+", &code, "\n"),
            ("new", &code, ""),
        ];
        let segments: Vec<_> = segments
            .into_iter()
            .enumerate()
            .map(|(segment_ix, (display_text, block_kind, join))| SegmentContent {
                segment_ix,
                display_text,
                spans: &[],
                block_kind,
                join_plain: join,
                join_markdown: join,
            })
            .collect();
        let selected = ThreadSelection {
            scope: "s".into(),
            anchor: SelectionPoint { segment: 0, offset: 0 },
            head: SelectionPoint { segment: 4, offset: 3 },
            granularity: SelectionGranularity::Char,
            anchor_word: 0..0,
            anchor_snippet: None,
            tail_snippet: None,
        };
        let quote = extract_from_segments(&segments, &selected).unwrap();
        assert_eq!(quote.plain, "Edit\n\n-old\n+new");
        assert_eq!(quote.markdown, "Edit\n\n```diff\n-old\n+new\n```");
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
            tail_snippet: None,
        };
        let text = "a café b";
        let range = sel.range_for_segment("t", 0, text).unwrap();
        assert!(text.is_char_boundary(range.start));
        assert!(text.is_char_boundary(range.end));
        assert_eq!(&text[range], " café ");
    }

    #[test]
    fn pick_segment_in_band_selects_containing_or_nearest_table_column() {
        let row = [(0, 10., 110.), (1, 120., 220.), (2, 230., 330.)];
        assert_eq!(pick_segment_in_band(&row, 5.), Some(0));
        assert_eq!(pick_segment_in_band(&row, 50.), Some(0));
        assert_eq!(pick_segment_in_band(&row, 150.), Some(1));
        assert_eq!(pick_segment_in_band(&row, 224.), Some(1));
        assert_eq!(pick_segment_in_band(&row, 227.), Some(2));
        assert_eq!(pick_segment_in_band(&row, 400.), Some(2));
    }

    #[test]
    fn extracts_headed_gfm_table_and_handles_empty_leading_cell() {
        let c00 = BlockKind::TableCell {
            table_ix: 0,
            row_ix: 0,
            col_ix: 0,
            col_count: 2,
            headed: true,
        };
        let c01 = BlockKind::TableCell {
            table_ix: 0,
            row_ix: 0,
            col_ix: 1,
            col_count: 2,
            headed: true,
        };
        let c11 = BlockKind::TableCell {
            table_ix: 0,
            row_ix: 1,
            col_ix: 1,
            col_count: 2,
            headed: true,
        };
        let segs = vec![
            SegmentContent {
                segment_ix: 0,
                display_text: "Name",
                spans: &[],
                block_kind: &c00,
                join_plain: "",
                join_markdown: "",
            },
            SegmentContent {
                segment_ix: 1,
                display_text: "Role",
                spans: &[],
                block_kind: &c01,
                join_plain: "\t",
                join_markdown: " | ",
            },
            SegmentContent {
                segment_ix: 2,
                display_text: "Admin",
                spans: &[],
                block_kind: &c11,
                join_plain: "\t",
                join_markdown: " | ",
            },
        ];
        let sel = ThreadSelection {
            scope: "t".into(),
            anchor: SelectionPoint { segment: 0, offset: 0 },
            head: SelectionPoint { segment: 2, offset: 5 },
            granularity: SelectionGranularity::Char,
            anchor_word: 0..0,
            anchor_snippet: None,
            tail_snippet: None,
        };
        let extracted = extract_from_segments(&segs, &sel).unwrap();
        assert!(extracted.has_markdown);
        assert_eq!(extracted.plain, "Name\tRole\nAdmin");
        assert_eq!(extracted.markdown, "| Name | Role |\n| --- | --- |\n|  | Admin |");

        let single_cell = ThreadSelection {
            scope: "t".into(),
            anchor: SelectionPoint { segment: 1, offset: 0 },
            head: SelectionPoint { segment: 1, offset: 4 },
            granularity: SelectionGranularity::Char,
            anchor_word: 0..0,
            anchor_snippet: None,
            tail_snippet: None,
        };
        let one = extract_from_segments(&segs, &single_cell).unwrap();
        assert!(!one.has_markdown);
        assert_eq!(one.plain, "Role");
        assert_eq!(one.markdown, "Role");
    }

    #[test]
    fn snippet_suffix_captures_trailing_utf8_chars() {
        assert_eq!(snippet_suffix("hello café"), "hello café");
        assert_eq!(
            snippet_suffix("0123456789abcdefghijklmnopqrstuvwxyz"),
            "cdefghijklmnopqrstuvwxyz"
        );
    }

    #[test]
    fn prose_into_empty_origin_table_and_adjacent_tables_stay_separated_and_escape_pipes() {
        let plain_block = BlockKind::Plain;
        let t1_01 = BlockKind::TableCell {
            table_ix: 1,
            row_ix: 0,
            col_ix: 1,
            col_count: 2,
            headed: true,
        };
        let t1_11 = BlockKind::TableCell {
            table_ix: 1,
            row_ix: 1,
            col_ix: 1,
            col_count: 2,
            headed: true,
        };
        let t2_00 = BlockKind::TableCell {
            table_ix: 3,
            row_ix: 0,
            col_ix: 0,
            col_count: 2,
            headed: false,
        };
        let t2_01 = BlockKind::TableCell {
            table_ix: 3,
            row_ix: 0,
            col_ix: 1,
            col_count: 2,
            headed: false,
        };
        let segs = vec![
            SegmentContent {
                segment_ix: 0,
                display_text: "Intro",
                spans: &[],
                block_kind: &plain_block,
                join_plain: "",
                join_markdown: "",
            },
            SegmentContent {
                segment_ix: 1,
                display_text: "Option A",
                spans: &[],
                block_kind: &t1_01,
                join_plain: "\n\n",
                join_markdown: "\n\n",
            },
            SegmentContent {
                segment_ix: 2,
                display_text: "a | b",
                spans: &[],
                block_kind: &t1_11,
                join_plain: "\t",
                join_markdown: " | ",
            },
            SegmentContent {
                segment_ix: 3,
                display_text: "X",
                spans: &[],
                block_kind: &t2_00,
                join_plain: "\n\n",
                join_markdown: "\n\n",
            },
            SegmentContent {
                segment_ix: 4,
                display_text: "Y",
                spans: &[],
                block_kind: &t2_01,
                join_plain: "\t",
                join_markdown: " | ",
            },
        ];
        let sel = ThreadSelection {
            scope: "t".into(),
            anchor: SelectionPoint { segment: 0, offset: 0 },
            head: SelectionPoint { segment: 4, offset: 1 },
            granularity: SelectionGranularity::Char,
            anchor_word: 0..0,
            anchor_snippet: None,
            tail_snippet: None,
        };
        let extracted = extract_from_segments(&segs, &sel).unwrap();
        assert_eq!(extracted.plain, "Intro\n\nOption A\na | b\n\nX\tY");
        assert_eq!(
            extracted.markdown,
            "Intro\n\n|  | Option A |\n| --- | --- |\n|  | a \\| b |\n\n| X | Y |"
        );
    }
}
