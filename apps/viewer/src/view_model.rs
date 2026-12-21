// SPDX-License-Identifier: MIT
//! Small state transitions shared by Viewer input and asynchronous page work.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::ops::Range;
use std::path::PathBuf;

/// One bounded batch belongs to a document generation, never to whichever
/// document happens to be visible when a worker finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PageRequest {
    generation: u64,
    serial: u64,
    pub(crate) pages: Vec<usize>,
}

#[derive(Default)]
pub(crate) struct PageCache<T> {
    generation: u64,
    serial: u64,
    pending: Option<PageRequest>,
    wanted: Range<usize>,
    retained: Range<usize>,
    entries: BTreeMap<usize, T>,
    failed: BTreeSet<usize>,
}

impl<T> PageCache<T> {
    pub(crate) fn new() -> Self {
        Self {
            generation: 0,
            serial: 0,
            pending: None,
            wanted: 0..0,
            retained: 0..0,
            entries: BTreeMap::new(),
            failed: BTreeSet::new(),
        }
    }

    pub(crate) fn reset(&mut self) -> Vec<T> {
        self.generation = self.generation.wrapping_add(1);
        self.wanted = 0..0;
        self.retained = 0..0;
        self.failed.clear();
        // Keep pending occupied until the old worker finishes so rapid switches cannot spawn unbounded jobs.
        std::mem::take(&mut self.entries).into_values().collect()
    }

    pub(crate) fn set_window(&mut self, wanted: Range<usize>, retained: Range<usize>) -> Vec<T> {
        self.wanted = wanted;
        self.retained = retained;
        self.failed.retain(|page| self.retained.contains(page));
        let removed: Vec<_> = self
            .entries
            .keys()
            .copied()
            .filter(|page| !self.retained.contains(page))
            .collect();
        removed
            .into_iter()
            .filter_map(|page| self.entries.remove(&page))
            .collect()
    }

    pub(crate) fn request(&mut self, batch_size: usize) -> Option<PageRequest> {
        if self.pending.is_some() {
            return None;
        }
        let pages: Vec<_> = self
            .wanted
            .clone()
            .filter(|page| !self.entries.contains_key(page) && !self.failed.contains(page))
            .take(batch_size)
            .collect();
        if pages.is_empty() {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        let request = PageRequest {
            generation: self.generation,
            serial: self.serial,
            pages,
        };
        self.pending = Some(request.clone());
        Some(request)
    }

    /// Release only this worker's slot. An old or duplicate completion cannot
    /// clear a newer request, and a previous document cannot populate this one.
    pub(crate) fn finish(&mut self, request: &PageRequest) -> bool {
        if self.pending.as_ref() != Some(request) {
            return false;
        }
        self.pending = None;
        request.generation == self.generation
    }

    /// Return the displaced or unwanted raster so its GPU allocation can be
    /// released as well as its CPU pixels.
    pub(crate) fn insert(&mut self, page: usize, value: T) -> Option<T> {
        if self.retained.contains(&page) {
            self.entries.insert(page, value)
        } else {
            Some(value)
        }
    }
    pub(crate) fn fail(&mut self, page: usize) {
        if self.retained.contains(&page) {
            self.failed.insert(page);
        }
    }
    pub(crate) fn failed(&self, page: usize) -> bool {
        self.failed.contains(&page)
    }
    pub(crate) fn entries(&self) -> &BTreeMap<usize, T> {
        &self.entries
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TileRequest<K> {
    generation: u64,
    serial: u64,
    pub(crate) keys: Vec<K>,
}

pub(crate) struct TileCache<K, T> {
    generation: u64,
    serial: u64,
    max_entries: usize,
    pending: Option<TileRequest<K>>,
    wanted: Vec<K>,
    wanted_set: BTreeSet<K>,
    entries: BTreeMap<K, T>,
    failed: BTreeSet<K>,
}

impl<K: Clone + Ord, T> TileCache<K, T> {
    pub(crate) fn new(max_entries: usize) -> Self {
        Self {
            generation: 0,
            serial: 0,
            max_entries: max_entries.max(1),
            pending: None,
            wanted: Vec::new(),
            wanted_set: BTreeSet::new(),
            entries: BTreeMap::new(),
            failed: BTreeSet::new(),
        }
    }

    pub(crate) fn reset(&mut self) -> Vec<T> {
        self.generation = self.generation.wrapping_add(1);
        self.wanted.clear();
        self.wanted_set.clear();
        self.failed.clear();
        std::mem::take(&mut self.entries).into_values().collect()
    }

    pub(crate) fn set_wanted(&mut self, wanted: &[K]) -> Vec<T> {
        self.wanted.clear();
        self.wanted_set.clear();
        for key in wanted {
            if self.wanted.len() >= self.max_entries {
                break;
            }
            if self.wanted_set.insert(key.clone()) {
                self.wanted.push(key.clone());
            }
        }
        self.failed.retain(|key| self.wanted_set.contains(key));
        let removed: Vec<K> = self
            .entries
            .keys()
            .filter(|key| !self.wanted_set.contains(*key))
            .cloned()
            .collect();
        removed
            .into_iter()
            .filter_map(|key| self.entries.remove(&key))
            .collect()
    }

    pub(crate) fn request(&mut self, batch_size: usize) -> Option<TileRequest<K>> {
        if self.pending.is_some() || batch_size == 0 {
            return None;
        }
        let keys: Vec<K> = self
            .wanted
            .iter()
            .filter(|key| !self.entries.contains_key(*key) && !self.failed.contains(*key))
            .take(batch_size)
            .cloned()
            .collect();
        if keys.is_empty() {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        let request = TileRequest {
            generation: self.generation,
            serial: self.serial,
            keys,
        };
        self.pending = Some(request.clone());
        Some(request)
    }

    pub(crate) fn finish(&mut self, request: &TileRequest<K>) -> bool {
        if self.pending.as_ref() != Some(request) {
            return false;
        }
        self.pending = None;
        request.generation == self.generation
    }

    pub(crate) fn insert(&mut self, key: K, value: T) -> Option<T> {
        if !self.wanted_set.contains(&key) {
            return Some(value);
        }
        if !self.entries.contains_key(&key) && self.entries.len() >= self.max_entries {
            return Some(value);
        }
        self.entries.insert(key, value)
    }

    pub(crate) fn fail(&mut self, key: K) {
        if self.wanted_set.contains(&key) {
            self.failed.insert(key);
        }
    }

    pub(crate) fn entries(&self) -> &BTreeMap<K, T> {
        &self.entries
    }
}

pub(crate) const PDF_PAGE_PADDING: f32 = 16.0;
pub(crate) const PDF_THUMBNAIL_RAIL_WIDTH: f32 = 144.0;
pub(crate) const PDF_OUTLINE_RAIL_WIDTH: f32 = 220.0;
pub(crate) const PDF_TEXT_PANEL_WIDTH: f32 = 320.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PagePlacement {
    pub(crate) page_w: f32,
    pub(crate) page_h: f32,
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) max_scroll_x: f32,
    pub(crate) scroll_x: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PdfViewport {
    pub(crate) scroll_offset_x: f32,
    pub(crate) scroll_offset_y: f32,
    pub(crate) pane_width: f32,
    pub(crate) pane_height: f32,
    pub(crate) layout_width: f32,
    pub(crate) row_height: f32,
}

pub(crate) fn pdf_pane_width(viewport_width: f32, thumbnails: bool, outline: bool, text: bool) -> f32 {
    if !viewport_width.is_finite() {
        return 200.0;
    }
    (viewport_width
        - if thumbnails { PDF_THUMBNAIL_RAIL_WIDTH } else { 0.0 }
        - if outline { PDF_OUTLINE_RAIL_WIDTH } else { 0.0 }
        - if text { PDF_TEXT_PANEL_WIDTH } else { 0.0 })
    .max(1.0)
}

pub(crate) const MATCH_ROW_HEIGHT: f32 = 40.;

pub(crate) fn pdf_pane_height(viewport_height: f32, chrome_height: f32, match_row: f32, has_prompt: bool) -> f32 {
    if !viewport_height.is_finite() || !chrome_height.is_finite() {
        return 120.0;
    }
    (viewport_height - chrome_height - match_row - if has_prompt { 56.0 } else { 0.0 }).max(120.0)
}

pub(crate) fn compute_page_placement(
    page_aspect: f32,
    layout_width: f32,
    row_height: f32,
    pane_width: f32,
    scroll_x: f32,
) -> PagePlacement {
    let aspect = if page_aspect.is_finite() && page_aspect > 0.0 {
        page_aspect
    } else {
        1.0 / 1.414
    };
    let width = if layout_width.is_finite() && layout_width > 0.0 {
        layout_width
    } else {
        200.0
    };
    let max_h = if row_height.is_finite() {
        (row_height - PDF_PAGE_PADDING * 2.0).max(1.0)
    } else {
        1.0
    };
    let (page_w, page_h) = if width / aspect <= max_h {
        (width, (width / aspect).max(1.0))
    } else {
        ((max_h * aspect).max(1.0), max_h)
    };
    let pane_w = if pane_width.is_finite() && pane_width > 0.0 {
        pane_width
    } else {
        200.0
    };
    let content_w = page_w + PDF_PAGE_PADDING * 2.0;
    let max_scroll_x = (content_w - pane_w).max(0.0);
    let clamped_scroll_x = if scroll_x.is_finite() {
        scroll_x.clamp(0.0, max_scroll_x)
    } else {
        0.0
    };
    let left = if max_scroll_x > 0.0 {
        PDF_PAGE_PADDING - clamped_scroll_x
    } else {
        (pane_w - page_w) * 0.5
    };
    PagePlacement {
        page_w,
        page_h,
        left,
        top: PDF_PAGE_PADDING,
        max_scroll_x,
        scroll_x: clamped_scroll_x,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PdfAnchor {
    pub(crate) page: usize,
    pub(crate) x_norm: f32,
    pub(crate) y_norm: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PdfZoomFrame {
    pub(crate) layout_width: f32,
    pub(crate) row_height: f32,
    pub(crate) scroll_x: f32,
    pub(crate) scroll_y: f32,
}

pub(crate) fn pdf_anchor_at(
    frame: PdfZoomFrame,
    pane: (f32, f32),
    pointer: (f32, f32),
    count: usize,
    aspect: impl Fn(usize) -> f32,
) -> Option<PdfAnchor> {
    let values = [
        frame.layout_width,
        frame.row_height,
        frame.scroll_x,
        frame.scroll_y,
        pane.0,
        pane.1,
        pointer.0,
        pointer.1,
    ];
    if count == 0 || frame.row_height <= 0.0 || !values.iter().all(|value| value.is_finite()) {
        return None;
    }
    let content_y = pointer.1 - frame.scroll_y;
    let page = ((content_y / frame.row_height).floor().max(0.0) as usize).min(count - 1);
    let placement = compute_page_placement(
        aspect(page),
        frame.layout_width,
        frame.row_height,
        pane.0,
        frame.scroll_x,
    );
    Some(PdfAnchor {
        page,
        x_norm: (pointer.0 - placement.left) / placement.page_w,
        y_norm: (content_y - page as f32 * frame.row_height - placement.top) / placement.page_h,
    })
}

pub(crate) fn pdf_scroll_for_anchor(
    anchor: PdfAnchor,
    layout_width: f32,
    row_height: f32,
    pane: (f32, f32),
    pointer: (f32, f32),
    count: usize,
    aspect: f32,
) -> (f32, f32) {
    let values = [
        layout_width,
        row_height,
        pane.0,
        pane.1,
        pointer.0,
        pointer.1,
        anchor.x_norm,
        anchor.y_norm,
    ];
    if count == 0 || row_height <= 0.0 || !values.iter().all(|value| value.is_finite()) {
        return (0.0, 0.0);
    }
    let unscrolled = compute_page_placement(aspect, layout_width, row_height, pane.0, 0.0);
    let scroll_x =
        (PDF_PAGE_PADDING + anchor.x_norm * unscrolled.page_w - pointer.0).clamp(0.0, unscrolled.max_scroll_x);
    let content_y = anchor.page as f32 * row_height + unscrolled.top + anchor.y_norm * unscrolled.page_h;
    let lowest = -(count as f32 * row_height - pane.1).max(0.0);
    (scroll_x, (pointer.1 - content_y).clamp(lowest, 0.0))
}

pub(crate) fn horizontal_center_norm(placement: PagePlacement, pane_width: f32) -> f32 {
    if placement.max_scroll_x <= 0.0 || placement.page_w <= 0.0 || !pane_width.is_finite() {
        return 0.5;
    }
    ((pane_width * 0.5 - placement.left) / placement.page_w).clamp(0.0, 1.0)
}

pub(crate) fn scroll_x_for_center_norm(page_w: f32, pane_width: f32, center_norm: f32) -> f32 {
    if !page_w.is_finite() || !pane_width.is_finite() || !center_norm.is_finite() || page_w <= 0.0 {
        return 0.0;
    }
    let max_scroll_x = (page_w + PDF_PAGE_PADDING * 2.0 - pane_width).max(0.0);
    if max_scroll_x <= 0.0 {
        return 0.0;
    }
    let target = PDF_PAGE_PADDING + center_norm.clamp(0.0, 1.0) * page_w - pane_width * 0.5;
    target.clamp(0.0, max_scroll_x)
}

pub(crate) fn visible_page_norm_rect(
    page: usize,
    page_aspect: f32,
    viewport: PdfViewport,
) -> Option<(f32, f32, f32, f32)> {
    if !viewport.scroll_offset_x.is_finite()
        || !viewport.scroll_offset_y.is_finite()
        || !viewport.pane_width.is_finite()
        || !viewport.pane_height.is_finite()
        || !viewport.layout_width.is_finite()
        || !viewport.row_height.is_finite()
        || !page_aspect.is_finite()
        || page_aspect <= 0.0
        || viewport.pane_width <= 0.0
        || viewport.pane_height <= 0.0
        || viewport.layout_width <= 0.0
        || viewport.row_height <= 0.0
    {
        return None;
    }
    let placement = compute_page_placement(
        page_aspect,
        viewport.layout_width,
        viewport.row_height,
        viewport.pane_width,
        viewport.scroll_offset_x,
    );
    let view_top = (-f64::from(viewport.scroll_offset_y)).max(0.0);
    let view_bottom = view_top + f64::from(viewport.pane_height);
    let img_top = page as f64 * f64::from(viewport.row_height) + f64::from(placement.top);
    let img_bottom = img_top + f64::from(placement.page_h);
    let iy0 = view_top.max(img_top);
    let iy1 = view_bottom.min(img_bottom);
    if iy1 <= iy0 {
        return None;
    }
    let y_min = ((iy0 - img_top) / f64::from(placement.page_h)).clamp(0.0, 1.0) as f32;
    let y_max = ((iy1 - img_top) / f64::from(placement.page_h)).clamp(0.0, 1.0) as f32;

    let img_left = f64::from(placement.left);
    let img_right = img_left + f64::from(placement.page_w);
    let ix0 = 0.0_f64.max(img_left);
    let ix1 = f64::from(viewport.pane_width).min(img_right);
    if ix1 <= ix0 {
        return None;
    }
    let x_min = ((ix0 - img_left) / f64::from(placement.page_w)).clamp(0.0, 1.0) as f32;
    let x_max = ((ix1 - img_left) / f64::from(placement.page_w)).clamp(0.0, 1.0) as f32;
    (x_max > x_min && y_max > y_min).then_some((x_min, y_min, x_max, y_max))
}

/// Thumbnail work follows the rail's viewport independently of the document
/// page. At most fourteen small rasters survive, even for a huge window.
pub(crate) fn thumbnail_windows(top: usize, count: usize, viewport_height: f32) -> (Range<usize>, Range<usize>) {
    if count == 0 {
        return (0..0, 0..0);
    }
    let visible = (viewport_height.max(0.0) / 160.0).ceil() as usize;
    let span = visible.saturating_add(1).clamp(3, 11).min(count);
    let top = top.min(count - span);
    let end = top + span;
    (
        top.saturating_sub(1)..end,
        top.saturating_sub(2)..end.saturating_add(1).min(count),
    )
}

/// The logical page is the anchor across a changed row height. Convert back
/// from the list's pixel offset only for a real scroll, not for a zoom/layout.
pub(crate) fn page_from_scroll(offset_y: f32, row_height: f32, count: usize) -> usize {
    if !offset_y.is_finite() || !row_height.is_finite() || row_height <= 0.0 {
        return 0;
    }
    ((-offset_y / row_height).floor().max(0.0) as usize).min(count.saturating_sub(1))
}

pub(crate) fn step_pdf_zoom(current: f32, zoom_in: bool) -> f32 {
    let levels = [
        0.01,
        0.05,
        0.1,
        0.125,
        0.16,
        0.2,
        0.25,
        1. / 3.,
        0.4,
        0.5,
        2. / 3.,
        0.8,
        1.,
        1.2,
        1.4,
        1.6,
        1.8,
        2.,
        2.5,
        3.,
        4.,
        5.,
        6.,
        8.,
        10.,
        12.,
        16.,
    ];
    if zoom_in {
        levels.into_iter().find(|&step| step > current).unwrap_or(16.)
    } else {
        levels.into_iter().rev().find(|&step| step < current).unwrap_or(0.01)
    }
}

pub(crate) fn pdf_layout(viewport_width: f32, zoom: f32, thumbnails: bool, outline: bool, text: bool) -> (f32, f32) {
    let pane = pdf_pane_width(viewport_width, thumbnails, outline, text);
    let margin = if thumbnails { 48. } else { 40. };
    let width = (pane - margin).max(200.) * zoom;
    (width, width * 1.414 + 32.0)
}

/// Pages worth requesting around the page in view. This always contains at
/// most four entries, even for an invalid index or a document with no pages.
pub(crate) fn desired_pdf_pages(page: usize, count: usize) -> Range<usize> {
    page_range(page, count, 1, 2)
}

fn page_range(page: usize, count: usize, before: usize, after: usize) -> Range<usize> {
    if count == 0 {
        return 0..0;
    }
    let page = page.min(count - 1);
    page.saturating_sub(before)..page.saturating_add(after).saturating_add(1).min(count)
}

/// Load every visible page plus neighbors without an unbounded raster cache.
pub(crate) fn visible_pdf_pages(page: usize, count: usize, viewport_height: f32, row_height: f32) -> Range<usize> {
    let visible = if viewport_height.is_finite() && row_height.is_finite() && row_height > 0.0 {
        (viewport_height.max(0.0) / row_height).ceil() as usize
    } else {
        1
    };
    let span = visible.saturating_add(1).clamp(3, 20);
    let base = desired_pdf_pages(page, count);
    base.start..base.end.max(page.saturating_add(span).min(count))
}

/// Return a zero-based page for the one-based value the person enters.
pub(crate) fn parse_page_number(value: &str, count: usize) -> Result<usize, String> {
    let page = value.trim().parse::<usize>().ok();
    match page {
        Some(page) if page > 0 && page <= count => Ok(page - 1),
        _ if count == 0 => Err("Open a PDF before choosing a page.".into()),
        _ => Err(format!("Enter a page number from 1 to {count}.")),
    }
}

/// Move through a finite search result list, wrapping at either end. A fresh
/// search starts at the first match (or last when moving backwards).
pub(crate) fn next_search_match(current: Option<usize>, count: usize, backwards: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match current.filter(|index| *index < count) {
        None => Some(if backwards { count - 1 } else { 0 }),
        Some(0) if backwards => Some(count - 1),
        Some(index) if backwards => Some(index - 1),
        Some(index) if index == count - 1 => Some(0),
        Some(index) => Some(index + 1),
    }
}

/// Accept a native pathname or a local `file:` URL from a desktop launcher.
/// Percent-decoding is limited to URLs: a literal `%20` in a normal filename
/// stays literal. Native non-UTF-8 names and percent-encoded Unix bytes survive.
/// Remote hosts, other URL schemes, URL queries/fragments, and NULs are refused.
pub(crate) fn parse_open_path(value: &OsStr) -> Result<PathBuf, String> {
    if value.is_empty() {
        return Err("Enter an image or PDF path.".into());
    }
    crowbar_fs::parse_open_path(value).map_err(|err| match err {
        crowbar_fs::FileUriError::RemoteScheme => "Viewer opens local files. Save this document first.".into(),
        crowbar_fs::FileUriError::RemoteHost => "Viewer opens file URLs on this machine only.".into(),
        crowbar_fs::FileUriError::QueryOrFragment => "A file URL must not contain a query or fragment.".into(),
        crowbar_fs::FileUriError::InvalidFileUri => "A file URL needs a valid absolute path.".into(),
        crowbar_fs::FileUriError::InvalidPercentEncoding => "The file URL contains an invalid escape.".into(),
        crowbar_fs::FileUriError::NullByte => "A file path cannot contain a NUL byte.".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf_document::{
        MAX_CACHED_TILES, MAX_RENDER_DPI, MAX_TILES_PER_VIEWPORT, MAX_VIRTUAL_EDGE, MIN_RENDER_DPI, TILE_SIZE,
        needs_tiling, page_pixel_size, viewport_dpi, visible_pdf_tiles,
    };
    use proptest::prelude::*;
    use std::os::unix::ffi::OsStrExt;

    #[derive(Clone, Debug)]
    enum CacheOp {
        SetWanted(Vec<u8>),
        Request(usize),
        FinishActive,
        FinishStale(usize),
        Insert(u8, u16),
        Fail(u8),
        Reset,
    }

    fn cache_op_strategy() -> impl Strategy<Value = CacheOp> {
        prop_oneof![
            prop::collection::vec(0u8..24, 0..16).prop_map(CacheOp::SetWanted),
            (0usize..6).prop_map(CacheOp::Request),
            Just(CacheOp::FinishActive),
            (0usize..4).prop_map(CacheOp::FinishStale),
            (0u8..24, any::<u16>()).prop_map(|(k, v)| CacheOp::Insert(k, v)),
            (0u8..24).prop_map(CacheOp::Fail),
            Just(CacheOp::Reset),
        ]
    }

    proptest! {
        #[test]
        fn pdf_zoom_keeps_the_page_point_under_the_pointer_where_it_can(
            viewport_w in 400.0f32..2400.0,
            pane_h in 200.0f32..1600.0,
            before in 0.1f32..6.0,
            factor in 0.2f32..5.0,
            count in 1usize..40,
            pointer_x in 0.0f32..=1.0,
            pointer_y in 0.0f32..=1.0,
            scroll_x_fraction in 0.0f32..=1.0,
            scroll_y_fraction in 0.0f32..=1.0,
            aspect in 0.4f32..2.5,
        ) {
            let pane_w = pdf_pane_width(viewport_w, false, false, false);
            let pane = (pane_w, pane_h);
            let (width, row) = pdf_layout(viewport_w, before, false, false, false);
            let max_x = compute_page_placement(aspect, width, row, pane_w, 0.0).max_scroll_x;
            let lowest = -(count as f32 * row - pane_h).max(0.0);
            let frame = PdfZoomFrame {
                layout_width: width,
                row_height: row,
                scroll_x: max_x * scroll_x_fraction,
                scroll_y: lowest * scroll_y_fraction,
            };
            let pointer = (pane_w * pointer_x, pane_h * pointer_y);
            let anchor = pdf_anchor_at(frame, pane, pointer, count, |_| aspect).unwrap();
            prop_assert!(anchor.page < count);

            let after = (before * factor).clamp(0.01, 16.0);
            let (width2, row2) = pdf_layout(viewport_w, after, false, false, false);
            let (scroll_x, scroll_y) = pdf_scroll_for_anchor(anchor, width2, row2, pane, pointer, count, aspect);
            let placement = compute_page_placement(aspect, width2, row2, pane_w, 0.0);
            let lowest2 = -(count as f32 * row2 - pane_h).max(0.0);
            prop_assert!((0.0..=placement.max_scroll_x).contains(&scroll_x));
            prop_assert!(scroll_y <= 0.0 && scroll_y >= lowest2 - 1e-2);

            let raw_x = PDF_PAGE_PADDING + anchor.x_norm * placement.page_w - pointer.0;
            let raw_y = pointer.1 - (anchor.page as f32 * row2 + placement.top + anchor.y_norm * placement.page_h);
            let free_x = placement.max_scroll_x > 0.0 && (0.0..=placement.max_scroll_x).contains(&raw_x);
            let free_y = (lowest2..=0.0).contains(&raw_y);
            let on_page = (0.0..=1.0).contains(&anchor.x_norm) && (0.0..=1.0).contains(&anchor.y_norm);
            if on_page && free_x && free_y {
                let frame2 = PdfZoomFrame { layout_width: width2, row_height: row2, scroll_x, scroll_y };
                let again = pdf_anchor_at(frame2, pane, pointer, count, |_| aspect).unwrap();
                prop_assert_eq!(again.page, anchor.page);
                prop_assert!((again.x_norm - anchor.x_norm).abs() < 1e-3, "{:?} {:?}", anchor, again);
                prop_assert!((again.y_norm - anchor.y_norm).abs() < 1e-3, "{:?} {:?}", anchor, again);
            }
        }

        #[test]
        fn pdf_zoom_stays_bounded_and_moves_toward_the_requested_endpoint(current in 0.01_f32..=16.) {
            let up = step_pdf_zoom(current, true);
            let down = step_pdf_zoom(current, false);
            prop_assert!((current..=16.).contains(&up));
            prop_assert!((0.01..=current).contains(&down));
            prop_assert!(up > current || current >= 16.);
            prop_assert!(down < current || current <= 0.01);
        }

        #[test]
        fn full_viewport_mapping_reaches_all_four_edges_across_offsets_resizes_rotations_and_zoom(
            raw_w in 200.0_f32..1400.0,
            raw_h in 200.0_f32..1400.0,
            quarter_rot in 0u8..4,
            viewport_w in 720.0_f32..2560.0,
            viewport_h in 480.0_f32..1600.0,
            zoom in 1.0_f32..4.5,
            scale_factor in 1.0_f32..3.0,
            thumbnails in any::<bool>(),
            outline in any::<bool>(),
            text in any::<bool>(),
            page in 0usize..12,
            pan_x_frac in 0.0_f32..=1.0,
            pan_y_frac in 0.0_f32..=1.0,
        ) {
            let page_size = if quarter_rot % 2 == 1 {
                (raw_h, raw_w)
            } else {
                (raw_w, raw_h)
            };
            let aspect = page_size.0 / page_size.1;
            let (layout_width, row_height) = pdf_layout(viewport_w, zoom, thumbnails, outline, text);
            let pane_width = pdf_pane_width(viewport_w, thumbnails, outline, text);
            let pane_height = pdf_pane_height(viewport_h, 72.0, 0., false);

            let base_placement = compute_page_placement(aspect, layout_width, row_height, pane_width, 0.0);
            prop_assert!(base_placement.page_w.is_finite() && base_placement.page_w >= 1.0);
            prop_assert!(base_placement.page_h.is_finite() && base_placement.page_h >= 1.0);
            prop_assert!(base_placement.page_h <= row_height - PDF_PAGE_PADDING * 2.0 + 1e-2);
            let actual_aspect = base_placement.page_w / base_placement.page_h;
            prop_assert!((actual_aspect - aspect).abs() <= aspect * 0.02 + 1e-2);

            let page_top_scroll = -(page as f32 * row_height);
            let page_bottom_scroll = -(page as f32 * row_height + base_placement.top + base_placement.page_h + PDF_PAGE_PADDING - pane_height).max(0.0);
            let scroll_x = base_placement.max_scroll_x * pan_x_frac;
            let scroll_y = page_top_scroll + (page_bottom_scroll - page_top_scroll) * pan_y_frac;

            let viewport = PdfViewport {
                scroll_offset_x: scroll_x,
                scroll_offset_y: scroll_y,
                pane_width,
                pane_height,
                layout_width,
                row_height,
            };
            let rect = visible_page_norm_rect(page, aspect, viewport);
            prop_assert!(rect.is_some());
            let (x0, y0, x1, y1) = rect.unwrap();
            prop_assert!(x0 >= 0.0 && x0 < x1 && x1 <= 1.0);
            prop_assert!(y0 >= 0.0 && y0 < y1 && y1 <= 1.0);

            let dpi = viewport_dpi(page_size, base_placement.page_w, scale_factor);
            prop_assert!((MIN_RENDER_DPI..=MAX_RENDER_DPI).contains(&dpi));
            let (full_w, full_h) = page_pixel_size(page_size, dpi);
            prop_assert!((1..=MAX_VIRTUAL_EDGE).contains(&full_w));
            prop_assert!((1..=MAX_VIRTUAL_EDGE).contains(&full_h));

            let tiles = visible_pdf_tiles(page, page_size, dpi, (x0, y0, x1, y1));
            prop_assert!(tiles.len() <= MAX_TILES_PER_VIEWPORT);
            for tile in &tiles {
                prop_assert_eq!(tile.page, page);
                prop_assert_eq!(tile.dpi, dpi);
                prop_assert!((1..=TILE_SIZE).contains(&tile.width));
                prop_assert!((1..=TILE_SIZE).contains(&tile.height));
                prop_assert!(tile.x + tile.width <= full_w);
                prop_assert!(tile.y + tile.height <= full_h);
                let (nx, ny, nw, nh) = tile.normalized_rect();
                prop_assert!((0.0..=1.0).contains(&nx) && (0.0..=1.0).contains(&ny));
                prop_assert!(nw > 0.0 && nh > 0.0 && nx + nw <= 1.0001 && ny + nh <= 1.0001);
            }
            if needs_tiling(page_size, dpi) {
                prop_assert!(!tiles.is_empty());
                if tiles.len() < MAX_TILES_PER_VIEWPORT {
                    let min_tx = tiles.iter().map(|t| t.x).min().unwrap();
                    let max_tx = tiles.iter().map(|t| t.x + t.width).max().unwrap();
                    let min_ty = tiles.iter().map(|t| t.y).min().unwrap();
                    let max_ty = tiles.iter().map(|t| t.y + t.height).max().unwrap();
                    let px0 = (x0 * full_w as f32).floor() as u32;
                    let py0 = (y0 * full_h as f32).floor() as u32;
                    let px1 = ((x1 * full_w as f32).ceil() as u32).clamp(px0.saturating_add(1), full_w);
                    let py1 = ((y1 * full_h as f32).ceil() as u32).clamp(py0.saturating_add(1), full_h);
                    prop_assert!(min_tx <= px0 && max_tx >= px1);
                    prop_assert!(min_ty <= py0 && max_ty >= py1);
                }
            }

            let left_rect = visible_page_norm_rect(
                page,
                aspect,
                PdfViewport {
                    scroll_offset_x: 0.0,
                    scroll_offset_y: page_top_scroll,
                    ..viewport
                },
            )
            .unwrap();
            prop_assert!(left_rect.0 <= 1e-4);
            prop_assert!(left_rect.1 <= 1e-4);

            let right_bottom_rect = visible_page_norm_rect(
                page,
                aspect,
                PdfViewport {
                    scroll_offset_x: base_placement.max_scroll_x,
                    scroll_offset_y: page_bottom_scroll,
                    ..viewport
                },
            )
            .unwrap();
            prop_assert!((right_bottom_rect.2 - 1.0).abs() <= 1e-4);
            prop_assert!((right_bottom_rect.3 - 1.0).abs() <= 1e-4);
            if needs_tiling(page_size, dpi) {
                let left_top_tiles = visible_pdf_tiles(page, page_size, dpi, left_rect);
                prop_assert!(!left_top_tiles.is_empty() && left_top_tiles.len() <= MAX_TILES_PER_VIEWPORT);
                if left_top_tiles.len() < MAX_TILES_PER_VIEWPORT {
                    prop_assert!(left_top_tiles.iter().any(|t| t.x == 0 && t.y == 0));
                }
                let right_bottom_tiles = visible_pdf_tiles(page, page_size, dpi, right_bottom_rect);
                prop_assert!(!right_bottom_tiles.is_empty() && right_bottom_tiles.len() <= MAX_TILES_PER_VIEWPORT);
                if right_bottom_tiles.len() < MAX_TILES_PER_VIEWPORT {
                    prop_assert!(
                        right_bottom_tiles
                            .iter()
                            .any(|t| t.x + t.width == full_w && t.y + t.height == full_h)
                    );
                }
            }

            let panned = compute_page_placement(aspect, layout_width, row_height, pane_width, scroll_x);
            let center = horizontal_center_norm(panned, pane_width);
            prop_assert!((0.0..=1.0).contains(&center));
            let round_trip = scroll_x_for_center_norm(panned.page_w, pane_width, center);
            prop_assert!((0.0..=panned.max_scroll_x + 1e-3).contains(&round_trip));
            if panned.max_scroll_x > 0.0 {
                prop_assert!((round_trip - panned.scroll_x).abs() <= 1.0);
            }
        }

        #[test]
        fn tile_cache_bounded_under_random_zoom_pan_switch_and_stale_completions(
            max_entries in 1usize..=MAX_CACHED_TILES,
            ops in prop::collection::vec(cache_op_strategy(), 1..80),
        ) {
            let mut cache = TileCache::<u8, u16>::new(max_entries);
            let mut active: Option<TileRequest<u8>> = None;
            let mut history: Vec<TileRequest<u8>> = Vec::new();
            let mut expected_wanted: BTreeSet<u8> = BTreeSet::new();

            for op in ops {
                match op {
                    CacheOp::SetWanted(keys) => {
                        expected_wanted.clear();
                        let mut capped = Vec::new();
                        for key in &keys {
                            if capped.len() >= max_entries {
                                break;
                            }
                            if expected_wanted.insert(*key) {
                                capped.push(*key);
                            }
                        }
                        let _dropped = cache.set_wanted(&keys);
                    }
                    CacheOp::Request(batch) => {
                        let req = cache.request(batch);
                        if active.is_some() {
                            prop_assert!(req.is_none());
                        } else if let Some(req) = req {
                            prop_assert!(req.keys.len() <= batch);
                            prop_assert!(req.keys.iter().all(|k| expected_wanted.contains(k)));
                            active = Some(req.clone());
                            history.push(req);
                        }
                    }
                    CacheOp::FinishActive => {
                        if let Some(req) = active.take() {
                            let _valid = cache.finish(&req);
                            prop_assert!(!cache.finish(&req));
                        }
                    }
                    CacheOp::FinishStale(idx) => {
                        if !history.is_empty() {
                            let req = &history[idx % history.len()];
                            if active.as_ref() != Some(req) {
                                prop_assert!(!cache.finish(req));
                            }
                        }
                    }
                    CacheOp::Insert(key, value) => {
                        let rejected = cache.insert(key, value);
                        if !expected_wanted.contains(&key) {
                            prop_assert_eq!(rejected, Some(value));
                        }
                    }
                    CacheOp::Fail(key) => {
                        cache.fail(key);
                    }
                    CacheOp::Reset => {
                        let _ = cache.reset();
                        expected_wanted.clear();
                    }
                }
                prop_assert!(cache.entries().len() <= max_entries);
                prop_assert!(cache.entries().keys().all(|k| expected_wanted.contains(k)));
            }
        }
    }

    #[test]
    fn thumbnail_requests_follow_the_rail_without_loading_document_pages() {
        let mut cache = PageCache::new();
        let (wanted, retained) = thumbnail_windows(30, 2000, 720.0);
        cache.set_window(wanted, retained);
        let first = cache.request(2).unwrap();
        assert_eq!(first.pages, vec![29, 30]);
        assert!(cache.request(2).is_none(), "only one worker may render thumbnails");
        assert!(cache.finish(&first));
        for page in first.pages {
            cache.insert(page, page);
        }
        assert_eq!(cache.request(2).unwrap().pages, vec![31, 32]);
    }

    #[test]
    fn jumping_to_the_last_page_loads_the_visible_thumbnails_above_it() {
        let (wanted, retained) = thumbnail_windows(11, 12, 750.0);
        for page in 8..12 {
            assert!(wanted.contains(&page), "missing thumbnail for page {}", page + 1);
            assert!(retained.contains(&page));
        }
        assert_eq!(thumbnail_windows(2, 3, 750.0), (0..3, 0..3));
    }

    #[test]
    fn switching_documents_rejects_late_thumbnails_without_releasing_a_new_worker() {
        let mut cache = PageCache::new();
        cache.set_window(0..3, 0..4);
        let old = cache.request(2).unwrap();
        cache.reset();
        cache.set_window(40..43, 39..44);
        assert!(cache.request(2).is_none(), "old worker still owns the concurrency slot");
        assert!(
            !cache.finish(&old),
            "pixels from the previous document must be rejected"
        );
        let new = cache.request(2).unwrap();
        assert_eq!(new.pages, vec![40, 41]);
        assert!(
            !cache.finish(&old),
            "duplicate completion must not release the new worker"
        );
        assert!(cache.request(2).is_none());
        assert!(cache.finish(&new));
        cache.insert(40, "new document");
        assert_eq!(cache.entries().get(&40), Some(&"new document"));
    }

    #[test]
    fn scrolling_while_a_batch_runs_discards_unwanted_pixels_and_bounds_memory() {
        let mut cache = PageCache::new();
        cache.set_window(0..5, 0..6);
        let old = cache.request(2).unwrap();
        let (wanted, retained) = thumbnail_windows(1500, 2000, 10000.0);
        cache.set_window(wanted, retained);
        assert!(cache.finish(&old));
        for page in old.pages {
            assert_eq!(cache.insert(page, page), Some(page));
        }
        assert!(cache.entries().is_empty());
        for top in [1500, 1499, 30, 0, 1999] {
            let (wanted, retained) = thumbnail_windows(top, 2000, 10000.0);
            assert!(retained.len() <= 14);
            cache.set_window(wanted, retained);
            while let Some(request) = cache.request(2) {
                assert!(cache.finish(&request));
                for page in request.pages {
                    cache.insert(page, page);
                }
            }
            assert!(cache.entries().len() <= 14);
            assert!(cache.entries().contains_key(&top));
        }
    }

    #[test]
    fn failed_thumbnails_do_not_retry_forever_or_block_other_pages() {
        let mut cache = PageCache::<usize>::new();
        cache.set_window(0..3, 0..4);
        let request = cache.request(2).unwrap();
        assert!(cache.finish(&request));
        cache.fail(0);
        cache.insert(1, 1);
        assert_eq!(cache.request(2).unwrap().pages, vec![2]);
        assert!(cache.failed(0));
        cache.reset();
        assert!(!cache.failed(0));
    }

    #[test]
    fn page_anchor_survives_zoom_and_sidebar_layouts() {
        let page = 17;
        for zoom in [0.1, 0.5, 1.0, 3.0] {
            for thumbnails in [false, true] {
                for outline in [false, true] {
                    for text in [false, true] {
                        let (_, height) = pdf_layout(1000.0, zoom, thumbnails, outline, text);
                        let anchored_offset = -(page as f32 * height);
                        assert_eq!(page_from_scroll(anchored_offset, height, 100), page);
                    }
                }
            }
        }
        assert_eq!(page_from_scroll(-100000.0, 160.0, 12), 11);
        assert_eq!(page_from_scroll(f32::NAN, 160.0, 12), 0);
        assert_eq!(page_from_scroll(-100.0, 0.0, 12), 0);
    }

    #[test]
    fn zoomed_out_pages_are_loaded_for_the_whole_viewport() {
        assert_eq!(visible_pdf_pages(10, 100, 900.0, 100.0), 9..20);
        assert_eq!(visible_pdf_pages(0, 100, 10000.0, 1.0), 0..20);
        assert_eq!(visible_pdf_pages(0, 2, 900.0, 100.0), 0..2);
        assert_eq!(visible_pdf_pages(0, 100, f32::NAN, 0.0), 0..3);
    }

    fn retained_pdf_pages(page: usize, count: usize) -> Range<usize> {
        page_range(page, count, 2, 3)
    }

    #[test]
    fn pdf_ranges_stay_in_document_and_bound_live_rasters() {
        assert_eq!(desired_pdf_pages(0, 100), 0..3);
        assert_eq!(desired_pdf_pages(50, 100), 49..53);
        assert_eq!(retained_pdf_pages(50, 100), 48..54);
        assert_eq!(desired_pdf_pages(99, 100), 98..100);
        assert_eq!(desired_pdf_pages(usize::MAX, 2), 0..2);
        assert_eq!(desired_pdf_pages(usize::MAX, 0), 0..0);
        for count in [0, 1, 2, 100, usize::MAX] {
            for page in [0, 1, 50, 99, usize::MAX] {
                let desired = desired_pdf_pages(page, count);
                let retained = retained_pdf_pages(page, count);
                assert!(desired.len() <= 4);
                assert!(retained.len() <= 6);
                assert!(desired.end <= count);
                assert!(retained.end <= count);
                assert!(desired.start >= retained.start && desired.end <= retained.end);
                if count != 0 {
                    assert!(desired.contains(&page.min(count - 1)));
                }
            }
        }
    }

    #[test]
    fn page_jump_rejects_zero_out_of_range_and_overflow() {
        assert_eq!(parse_page_number(" 2 ", 3).unwrap(), 1);
        for value in ["0", "4", "-1", "1.5", "page 2", "99999999999999999999999999999"] {
            assert!(parse_page_number(value, 3).is_err());
        }
        assert!(parse_page_number("1", 0).is_err());
    }

    #[test]
    fn search_navigation_wraps_and_resets_after_results_change() {
        assert_eq!(next_search_match(None, 3, false), Some(0));
        assert_eq!(next_search_match(None, 3, true), Some(2));
        assert_eq!(next_search_match(Some(2), 3, false), Some(0));
        assert_eq!(next_search_match(Some(0), 3, true), Some(2));
        assert_eq!(next_search_match(Some(1), 3, false), Some(2));
        assert_eq!(next_search_match(Some(1), 3, true), Some(0));
        assert_eq!(next_search_match(Some(15), 2, false), Some(0));
        assert_eq!(next_search_match(Some(0), 1, false), Some(0));
        assert_eq!(next_search_match(None, 0, false), None);
        assert_eq!(next_search_match(Some(usize::MAX - 1), usize::MAX, false), Some(0));
    }

    #[test]
    fn local_file_urls_decode_spaces_unicode_and_native_bytes() {
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/a%20b.png")).unwrap(),
            PathBuf::from("/tmp/a b.png")
        );
        assert_eq!(
            parse_open_path(OsStr::new("FILE://localhost/tmp/%C3%A9.pdf")).unwrap(),
            PathBuf::from("/tmp/é.pdf")
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:/tmp/a%23b%3Fc.png")).unwrap(),
            PathBuf::from("/tmp/a#b?c.png")
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/a+b.png")).unwrap(),
            PathBuf::from("/tmp/a+b.png")
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/%FF.png"))
                .unwrap()
                .as_os_str()
                .as_bytes(),
            b"/tmp/\xff.png"
        );
    }

    #[test]
    fn native_paths_are_not_url_decoded() {
        for value in ["./a%20b.png", "/tmp/a#b?.png", "notes:one.pdf"] {
            assert_eq!(parse_open_path(OsStr::new(value)).unwrap(), PathBuf::from(value));
        }
        let bytes = OsStr::from_bytes(b"/tmp/\xff.png");
        assert_eq!(parse_open_path(bytes).unwrap().as_os_str(), bytes);
    }

    #[test]
    fn tile_cache_drops_offscreen_tiles_and_respects_generation_and_capacity() {
        let mut cache = TileCache::new(3);
        assert!(cache.set_wanted(&[1, 2, 3, 4]).is_empty());
        let first = cache.request(2).unwrap();
        assert_eq!(first.keys, vec![1, 2]);
        assert!(cache.request(2).is_none());
        assert!(cache.finish(&first));
        assert_eq!(cache.insert(1, "t1"), None);
        assert_eq!(cache.insert(2, "t2"), None);
        assert_eq!(cache.insert(4, "t4"), Some("t4"));
        let second = cache.request(2).unwrap();
        assert_eq!(second.keys, vec![3]);
        assert!(cache.finish(&second));
        assert_eq!(cache.insert(3, "t3"), None);
        assert_eq!(cache.entries().len(), 3);

        let dropped = cache.set_wanted(&[2, 5]);
        assert_eq!(dropped, vec!["t1", "t3"]);
        assert_eq!(cache.entries().keys().copied().collect::<Vec<_>>(), vec![2]);

        let in_flight = cache.request(2).unwrap();
        assert_eq!(in_flight.keys, vec![5]);
        let reset = cache.reset();
        assert_eq!(reset, vec!["t2"]);
        assert!(cache.set_wanted(&[9]).is_empty());
        assert!(cache.request(2).is_none());
        assert!(!cache.finish(&in_flight));
        let next = cache.request(2).unwrap();
        assert_eq!(next.keys, vec![9]);
        assert!(cache.finish(&next));
        cache.fail(9);
        assert!(cache.request(2).is_none());
    }

    #[test]
    fn visible_page_norm_rect_computes_vertical_and_horizontal_pan_slices() {
        let vp = PdfViewport {
            scroll_offset_x: 0.0,
            scroll_offset_y: 0.0,
            pane_width: 856.0,
            pane_height: 700.0,
            layout_width: 800.0,
            row_height: 1164.0,
        };
        let aspect = 800.0 / 1132.0;
        let rect = visible_page_norm_rect(0, aspect, vp).unwrap();
        assert_eq!(rect.0, 0.0);
        assert_eq!(rect.2, 1.0);
        assert_eq!(rect.1, 0.0);
        assert!((rect.3 - ((700.0 - 16.0) / 1132.0)).abs() < 1e-3);
        assert!(visible_page_norm_rect(1, aspect, vp).is_none());

        let zoomed = PdfViewport {
            scroll_offset_x: 0.0,
            scroll_offset_y: -400.0,
            pane_width: 856.0,
            pane_height: 700.0,
            layout_width: 2400.0,
            row_height: 3426.0,
        };
        let placement = compute_page_placement(aspect, zoomed.layout_width, zoomed.row_height, zoomed.pane_width, 0.0);
        let left_rect = visible_page_norm_rect(0, aspect, zoomed).unwrap();
        assert_eq!(left_rect.0, 0.0);
        assert!(left_rect.2 < 0.4);
        assert!(left_rect.1 > 0.1 && left_rect.3 < 0.4);

        let right_vp = PdfViewport {
            scroll_offset_x: placement.max_scroll_x,
            ..zoomed
        };
        let right_rect = visible_page_norm_rect(0, aspect, right_vp).unwrap();
        assert!(right_rect.0 > 0.6);
        assert_eq!(right_rect.2, 1.0);

        assert!(
            visible_page_norm_rect(
                0,
                aspect,
                PdfViewport {
                    scroll_offset_y: f32::NAN,
                    ..vp
                }
            )
            .is_none()
        );
    }

    #[test]
    fn file_urls_reject_remote_hosts_malformed_escapes_and_nuls() {
        for value in [
            "",
            "https://example.org/a.pdf",
            "http:a.pdf",
            "sftp://example.org/a.pdf",
            "file://example.org/a.pdf",
            "file://localhost",
            "file:relative.pdf",
            "file:///tmp/a%",
            "file:///tmp/a%2",
            "file:///tmp/a%gg",
            "file:///tmp/%00.pdf",
            "file:///tmp/a.pdf#page=3",
            "file:///tmp/a.pdf?x=1",
            "/tmp/a\0.png",
        ] {
            assert!(parse_open_path(OsStr::new(value)).is_err(), "accepted {value:?}");
        }
    }
}
