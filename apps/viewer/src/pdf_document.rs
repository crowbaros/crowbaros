// SPDX-License-Identifier: MIT
mod source;

pub(crate) use source::PdfSource;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const PDF_INPUT: &str = "/proc/self/fd/0";
const MAX_PAGES: usize = 2_000;
const MAX_TEXT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OUTLINE_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_SPLASH_PAGE_PIXELS: u64 = 64_000_000;
const MAX_EDGE: u32 = 4096;
pub(crate) const MAX_SEARCH_HITS: usize = 1000;
const SEARCH_BATCH_PAGES: usize = 32;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);
const TOOL_TIMEOUT: Duration = Duration::from_secs(12);

pub(crate) const MIN_RENDER_DPI: u32 = 36;
pub(crate) const MAX_RENDER_DPI: u32 = 1440;
pub(crate) const DPI_STEP: u32 = 12;
pub(crate) const FULL_PAGE_MAX_EDGE: u32 = 2048;
pub(crate) const TILE_SIZE: u32 = 1024;
pub(crate) const MAX_VIRTUAL_EDGE: u32 = 16_384;
pub(crate) const MAX_TILES_PER_VIEWPORT: usize = 16;
pub(crate) const MAX_CACHED_TILES: usize = 32;

#[derive(Debug)]
pub(crate) struct PdfDocument {
    pub(crate) source: PdfSource,
    pages: usize,
    pub(crate) encrypted: bool,
    pub(crate) metadata: BTreeMap<String, String>,
    page_sizes: Mutex<BTreeMap<usize, (f32, f32)>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct PdfTileSpec {
    pub(crate) page: usize,
    pub(crate) dpi: u32,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) full_width: u32,
    pub(crate) full_height: u32,
}

impl PdfTileSpec {
    pub(crate) fn normalized_rect(&self) -> (f32, f32, f32, f32) {
        if self.full_width == 0 || self.full_height == 0 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let fw = self.full_width as f32;
        let fh = self.full_height as f32;
        let x = (self.x as f32 / fw).clamp(0.0, 1.0);
        let y = (self.y as f32 / fh).clamp(0.0, 1.0);
        let w = (self.width as f32 / fw).clamp(0.0, 1.0 - x);
        let h = (self.height as f32 / fh).clamp(0.0, 1.0 - y);
        (x, y, w, h)
    }
}

pub(crate) fn viewport_dpi(page_size_pts: (f32, f32), display_width_px: f32, scale_factor: f32) -> u32 {
    let (pw, ph) = page_size_pts;
    if !pw.is_finite()
        || !ph.is_finite()
        || pw <= 0.0
        || ph <= 0.0
        || !display_width_px.is_finite()
        || display_width_px <= 0.0
        || !scale_factor.is_finite()
        || scale_factor <= 0.0
    {
        return 72;
    }
    let scale = scale_factor.clamp(1.0, 4.0);
    let target_px = (display_width_px * scale).min(MAX_VIRTUAL_EDGE as f32);
    let max_edge_dpi = (MAX_VIRTUAL_EDGE as f32 * 72.0 / pw.max(ph)).max(MIN_RENDER_DPI as f32);
    let raw = (target_px * 72.0 / pw).clamp(MIN_RENDER_DPI as f32, (MAX_RENDER_DPI as f32).min(max_edge_dpi));
    let mut dpi = ((raw / DPI_STEP as f32).ceil() as u32 * DPI_STEP).clamp(MIN_RENDER_DPI, MAX_RENDER_DPI);
    while dpi > MIN_RENDER_DPI {
        let (w, h) = page_pixel_size(page_size_pts, dpi);
        if w <= MAX_VIRTUAL_EDGE && h <= MAX_VIRTUAL_EDGE {
            break;
        }
        dpi = dpi.saturating_sub(DPI_STEP).max(MIN_RENDER_DPI);
    }
    dpi
}

pub(crate) fn page_pixel_size(page_size_pts: (f32, f32), dpi: u32) -> (u32, u32) {
    let (pw, ph) = page_size_pts;
    if !pw.is_finite() || !ph.is_finite() || pw <= 0.0 || ph <= 0.0 || dpi == 0 {
        return (1, 1);
    }
    let pixels = |points| (f64::from(points) * f64::from(dpi) / 72.).ceil().max(1.) as u32;
    (pixels(pw), pixels(ph))
}

pub(crate) fn needs_tiling(page_size_pts: (f32, f32), dpi: u32) -> bool {
    let (w, h) = page_pixel_size(page_size_pts, dpi);
    w > FULL_PAGE_MAX_EDGE
        || h > FULL_PAGE_MAX_EDGE
        || u64::from(w) * u64::from(h) > u64::from(FULL_PAGE_MAX_EDGE) * u64::from(FULL_PAGE_MAX_EDGE)
}

pub(crate) fn needs_viewport_tiles((width, height): (f32, f32), display_width: f32, scale_factor: f32) -> bool {
    let pixels = f64::from(display_width) * f64::from(scale_factor.clamp(1., 4.));
    pixels > f64::from(FULL_PAGE_MAX_EDGE) || pixels * f64::from(height) > f64::from(width) * f64::from(MAX_EDGE)
}

pub(crate) fn base_render_width(display_width_px: f32, scale_factor: f32) -> u32 {
    if !display_width_px.is_finite() || display_width_px <= 0.0 || !scale_factor.is_finite() || scale_factor <= 0.0 {
        return 1024;
    }
    let raw = (display_width_px * scale_factor.clamp(1.0, 4.0)).ceil() as u32;
    let quantized = raw.div_ceil(128).saturating_mul(128);
    quantized.clamp(640, FULL_PAGE_MAX_EDGE)
}

pub(crate) fn visible_pdf_tiles(
    page: usize,
    page_size_pts: (f32, f32),
    dpi: u32,
    visible_norm: (f32, f32, f32, f32),
) -> Vec<PdfTileSpec> {
    if !(MIN_RENDER_DPI..=MAX_RENDER_DPI).contains(&dpi) || !needs_tiling(page_size_pts, dpi) {
        return Vec::new();
    }
    let (nx0, ny0, nx1, ny1) = visible_norm;
    if !nx0.is_finite() || !ny0.is_finite() || !nx1.is_finite() || !ny1.is_finite() {
        return Vec::new();
    }
    let x0 = nx0.clamp(0.0, 1.0);
    let y0 = ny0.clamp(0.0, 1.0);
    let x1 = nx1.clamp(0.0, 1.0);
    let y1 = ny1.clamp(0.0, 1.0);
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let (full_width, full_height) = page_pixel_size(page_size_pts, dpi);
    if full_width > MAX_VIRTUAL_EDGE || full_height > MAX_VIRTUAL_EDGE {
        return Vec::new();
    }
    let px0 = (x0 * full_width as f32).floor() as u32;
    let py0 = (y0 * full_height as f32).floor() as u32;
    let px1 = ((x1 * full_width as f32).ceil() as u32).clamp(px0.saturating_add(1), full_width);
    let py1 = ((y1 * full_height as f32).ceil() as u32).clamp(py0.saturating_add(1), full_height);

    let col_start = px0 / TILE_SIZE;
    let col_end = px1.saturating_sub(1) / TILE_SIZE;
    let row_start = py0 / TILE_SIZE;
    let row_end = py1.saturating_sub(1) / TILE_SIZE;

    let center_x = f64::midpoint(f64::from(px0), f64::from(px1));
    let center_y = f64::midpoint(f64::from(py0), f64::from(py1));

    let mut tiles = Vec::new();
    for row in row_start..=row_end {
        let y = row.saturating_mul(TILE_SIZE);
        if y >= full_height {
            continue;
        }
        let height = (full_height - y).min(TILE_SIZE);
        for col in col_start..=col_end {
            let x = col.saturating_mul(TILE_SIZE);
            if x >= full_width {
                continue;
            }
            let width = (full_width - x).min(TILE_SIZE);
            tiles.push(PdfTileSpec {
                page,
                dpi,
                x,
                y,
                width,
                height,
                full_width,
                full_height,
            });
        }
    }
    if tiles.len() > MAX_TILES_PER_VIEWPORT {
        tiles.sort_by(|a, b| {
            let dist = |t: &PdfTileSpec| {
                let dx = f64::from(t.x) + f64::from(t.width) * 0.5 - center_x;
                let dy = f64::from(t.y) + f64::from(t.height) * 0.5 - center_y;
                dx * dx + dy * dy
            };
            dist(a).total_cmp(&dist(b))
        });
        tiles.truncate(MAX_TILES_PER_VIEWPORT);
        tiles.sort();
    }
    tiles
}

#[derive(Debug)]
pub(crate) struct RenderedPage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SearchHit {
    /// Zero-based page index.
    pub(crate) page: usize,
    pub(crate) highlight: crate::pdf_layout::SearchMatchHighlight,
    pub(crate) matched: String,
    pub(crate) excerpt: String,
}

#[derive(Default)]
pub(crate) struct SearchResults {
    pub(crate) hits: Vec<SearchHit>,
    pub(crate) skipped_pages: usize,
}

/// MIME launchers may pass a PDF with no suffix. Sniff only a bounded header
/// from a regular descriptor; a named pipe must never make opening a file wait.
pub(crate) fn has_pdf_header(path: &Path) -> bool {
    let Ok(header) = crowbar_fs::read_regular_prefix(path, 1024) else {
        return false;
    };
    header.windows(5).any(|bytes| bytes == b"%PDF-")
}

impl PdfDocument {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        Self::open_until(path, Arc::default())
    }

    pub(crate) fn open_until(path: &Path, cancelled: Arc<AtomicBool>) -> Result<Self, String> {
        let source = PdfSource::open(path, cancelled)?;
        let info = source.run_pdf_tool("pdfinfo", &[PDF_INPUT.into()], 1024 * 1024)?;
        let info = String::from_utf8_lossy(&info);
        let pages = parse_page_count(&info)?;
        let encrypted = info
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("Encrypted:"))
            .is_some_and(|value| value.split_whitespace().next() == Some("yes"));
        Ok(Self {
            source,
            pages,
            encrypted,
            metadata: info
                .lines()
                .filter_map(|line| line.split_once(':'))
                .filter(|(name, _)| {
                    matches!(
                        *name,
                        "Title" | "Author" | "Subject" | "Keywords" | "Creator" | "Producer" | "PDF version"
                    )
                })
                .map(|(k, v)| (k.to_owned(), v.trim().to_owned()))
                .collect(),
            page_sizes: Mutex::new(BTreeMap::new()),
        })
    }

    pub(crate) fn into_session(mut self) -> Self {
        self.source.cancelled = Arc::default();
        self
    }

    pub(crate) fn cancel(&self) {
        self.source.cancelled.store(true, Ordering::Release);
    }

    pub(crate) fn page_count(&self) -> usize {
        self.pages
    }

    /// Media-box size in PDF points, with the page's rotation applied.
    pub(crate) fn page_size(&self, index: usize) -> Result<(f32, f32), String> {
        self.page_size_from(index, &self.source)
    }

    fn page_size_from(&self, index: usize, source: &PdfSource) -> Result<(f32, f32), String> {
        let page = page_number(index, self.pages)?;
        source.verify()?;
        if let Some(&cached) = self
            .page_sizes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&index)
        {
            return Ok(cached);
        }
        let output = source.run_pdf_tool(
            "pdfinfo",
            &[
                "-box".into(),
                "-f".into(),
                page.clone().into(),
                "-l".into(),
                page.into(),
                PDF_INPUT.into(),
            ],
            1024 * 1024,
        )?;
        let size = parse_page_size(&String::from_utf8_lossy(&output))?;
        self.page_sizes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(index, size);
        Ok(size)
    }

    /// Render only one page. `width` is the desired pixel width; very tall or
    /// wide pages are reduced to fit a 4096-by-4096 pixel box. No raster cache
    /// is retained here, so the UI can bound the pages it keeps alive.
    pub(crate) fn render_page(&self, index: usize, width: u32) -> Result<RenderedPage, String> {
        let page = page_number(index, self.pages)?;
        let (page_width, page_height) = self.page_size(index)?;
        let desired_edge = f64::from(width.clamp(1, MAX_EDGE)) * f64::from(page_width.max(page_height) / page_width);
        let edge = desired_edge.ceil().clamp(1.0, f64::from(MAX_EDGE)) as u32;
        self.source.render_pdf_raster(
            "pdftoppm",
            &[
                "-f".into(),
                page.clone().into(),
                "-l".into(),
                page.into(),
                "-singlefile".into(),
                "-png".into(),
                "-scale-to".into(),
                edge.to_string().into(),
                PDF_INPUT.into(),
            ],
            MAX_EDGE,
            MAX_PIXELS,
        )
    }

    pub(crate) fn render_page_viewport(
        &self,
        index: usize,
        display_width_px: f32,
        scale_factor: f32,
    ) -> Result<RenderedPage, String> {
        let size = self.page_size(index)?;
        let dpi = viewport_dpi(size, display_width_px, scale_factor);
        if needs_tiling(size, dpi) {
            self.render_page(index, FULL_PAGE_MAX_EDGE)
        } else {
            self.render_page_at_dpi(index, dpi)
        }
    }

    pub(crate) fn render_page_at_dpi(&self, index: usize, dpi: u32) -> Result<RenderedPage, String> {
        let page = page_number(index, self.pages)?;
        if !(MIN_RENDER_DPI..=MAX_RENDER_DPI).contains(&dpi) {
            return Err("Requested PDF render DPI is out of bounds.".into());
        }
        let size = self.page_size(index)?;
        let (w, h) = page_pixel_size(size, dpi);
        if w > MAX_EDGE || h > MAX_EDGE || u64::from(w) * u64::from(h) > MAX_PIXELS {
            return Err("This PDF page exceeds the whole-page DPI budget; use crop tiling.".into());
        }
        self.source.render_pdf_raster(
            "pdftoppm",
            &[
                "-f".into(),
                page.clone().into(),
                "-l".into(),
                page.into(),
                "-singlefile".into(),
                "-png".into(),
                "-r".into(),
                dpi.to_string().into(),
                PDF_INPUT.into(),
            ],
            MAX_EDGE,
            MAX_PIXELS,
        )
    }

    pub(crate) fn render_tile(&self, tile: PdfTileSpec) -> Result<RenderedPage, String> {
        self.render_crop(tile, TILE_SIZE, &self.source)
    }

    pub(crate) fn region(
        &self,
        page: usize,
        dpi: u32,
        [x, y, width, height]: [u32; 4],
    ) -> Result<RenderedPage, String> {
        let (full_width, full_height) = page_pixel_size(self.page_size(page)?, dpi);
        self.render_crop(
            PdfTileSpec {
                page,
                dpi,
                x,
                y,
                width,
                height,
                full_width,
                full_height,
            },
            MAX_EDGE,
            &self.source,
        )
    }

    pub(crate) fn export_crop(&self, tile: PdfTileSpec, cancelled: Arc<AtomicBool>) -> Result<RenderedPage, String> {
        let mut source = self.source.for_export()?;
        source.cancelled = cancelled;
        self.render_crop(tile, MAX_VIRTUAL_EDGE, &source)
    }

    fn render_crop(&self, tile: PdfTileSpec, edge: u32, source: &PdfSource) -> Result<RenderedPage, String> {
        let page = page_number(tile.page, self.pages)?;
        if !(MIN_RENDER_DPI..=MAX_RENDER_DPI).contains(&tile.dpi) {
            return Err("Requested PDF tile DPI is out of bounds.".into());
        }
        if tile.width == 0
            || tile.height == 0
            || tile.width > edge
            || tile.height > edge
            || u64::from(tile.width) * u64::from(tile.height) > MAX_PIXELS
        {
            return Err("Requested PDF tile dimensions are out of bounds.".into());
        }
        let size = self.page_size_from(tile.page, source)?;
        let (full_w, full_h) = page_pixel_size(size, tile.dpi);
        if full_w > MAX_VIRTUAL_EDGE
            || full_h > MAX_VIRTUAL_EDGE
            || tile.full_width != full_w
            || tile.full_height != full_h
            || tile.x.saturating_add(tile.width) > full_w
            || tile.y.saturating_add(tile.height) > full_h
        {
            return Err("Requested PDF tile falls outside the page bounds.".into());
        }
        let mut args = vec![
            "-f".into(),
            page.clone().into(),
            "-l".into(),
            page.into(),
            "-singlefile".into(),
            "-png".into(),
            "-r".into(),
            tile.dpi.to_string().into(),
            "-x".into(),
            tile.x.to_string().into(),
            "-y".into(),
            tile.y.to_string().into(),
            "-W".into(),
            tile.width.to_string().into(),
            "-H".into(),
            tile.height.to_string().into(),
            PDF_INPUT.into(),
        ];
        let renderer = if u64::from(full_w) * u64::from(full_h) > MAX_SPLASH_PAGE_PIXELS {
            args.push("-".into());
            "pdftocairo"
        } else {
            "pdftoppm"
        };
        let pixels = u64::from(tile.width) * u64::from(tile.height);
        let rendered = source.render_pdf_raster(renderer, &args, edge, pixels)?;
        if (rendered.width, rendered.height) != (tile.width, tile.height) {
            return Err("The PDF renderer returned an incomplete region.".into());
        }
        Ok(rendered)
    }

    pub(crate) fn render_tiles(&self, tiles: &[PdfTileSpec]) -> Vec<(PdfTileSpec, Result<RenderedPage, String>)> {
        tiles.iter().map(|&tile| (tile, self.render_tile(tile))).collect()
    }

    pub(crate) fn page_text(&self, index: usize) -> Result<String, String> {
        self.page_text_layout(index)
            .map(|layout| layout.plain_text)
            .or_else(|_| self.unpositioned_text(index))
    }

    pub(crate) fn unpositioned_text(&self, index: usize) -> Result<String, String> {
        let page = page_number(index, self.pages)?;
        let bytes = self.source.run_pdf_tool(
            "pdftotext",
            &[
                "-f".into(),
                page.clone().into(),
                "-l".into(),
                page.into(),
                "-enc".into(),
                "UTF-8".into(),
                "-layout".into(),
                "-nopgbrk".into(),
                PDF_INPUT.into(),
                "-".into(),
            ],
            MAX_TEXT_BYTES,
        )?;
        String::from_utf8(bytes).map_err(|_| "The PDF text is not valid UTF-8.".into())
    }

    pub(crate) fn page_text_layout(&self, index: usize) -> Result<crate::pdf_layout::PageTextLayout, String> {
        let xml = self.text_layout_xml(index, index)?;
        let layout = crate::pdf_layout::parse_bbox_layout(&xml)?;
        let (width, height) = self.page_size(index)?;
        Ok(layout.with_page_size(width, height))
    }

    pub(crate) fn outline(&self) -> Result<Vec<crate::pdf_outline::OutlineItem>, String> {
        let bytes = self.source.run_pdf_tool(
            "qpdf",
            &[
                "--json".into(),
                "--json-key=outlines".into(),
                "--warning-exit-0".into(),
                "--no-warn".into(),
                PDF_INPUT.into(),
            ],
            MAX_OUTLINE_JSON_BYTES,
        )?;
        let json = String::from_utf8(bytes).map_err(|_| "The PDF outline JSON is not valid UTF-8.".to_string())?;
        crate::pdf_outline::parse_qpdf_outlines_json(&json, self.pages)
    }

    /// A malformed neighboring page must not discard readable pages in a
    /// viewport batch. Keep each failure attached to its own page.
    pub(crate) fn render_pages(&self, pages: &[usize], width: u32) -> Vec<(usize, Result<RenderedPage, String>)> {
        pages
            .iter()
            .map(|&page| (page, self.render_page(page, width)))
            .collect()
    }

    pub(crate) fn text_layout_xml(&self, start: usize, end: usize) -> Result<String, String> {
        page_number(start, self.pages)?;
        page_number(end, self.pages)?;
        self.layout_xml(start..end + 1, MAX_TEXT_BYTES, TOOL_TIMEOUT)?
            .ok_or_else(|| "This PDF exceeds the output limit.".into())
    }

    fn layout_xml(&self, pages: Range<usize>, limit: u64, timeout: Duration) -> Result<Option<String>, String> {
        let bytes = bounded_pdf_tool(
            Some(&self.source),
            "pdftotext",
            &[
                "-f".into(),
                (pages.start + 1).to_string().into(),
                "-l".into(),
                pages.end.to_string().into(),
                "-enc".into(),
                "UTF-8".into(),
                "-bbox-layout".into(),
                PDF_INPUT.into(),
                "-".into(),
            ],
            limit,
            timeout,
        )?;
        bytes
            .map(String::from_utf8)
            .transpose()
            .map_err(|_| "The PDF text layout is not valid UTF-8.".to_string())
    }

    /// Returns up to 1000 hits in page order, counting pages whose layout is unreadable.
    pub(crate) fn search(&self, query: &str) -> Result<SearchResults, String> {
        let deadline = Instant::now() + SEARCH_TIMEOUT;
        let results = SearchResults::from_batches(self.pages, query, |pages| {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or("Searching this document took too long.")?;
            self.layout_xml(pages, MAX_TEXT_BYTES, remaining.min(TOOL_TIMEOUT))
        });
        self.source.verify()?;
        results
    }
}

fn decode_bounded_png(bytes: &[u8], max_edge: u32, max_pixels: u64) -> Result<RenderedPage, String> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let dimensions = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png)
        .into_dimensions()
        .map_err(|error| format!("Cannot read this PDF page: {error}"))?;
    if dimensions.0 == 0
        || dimensions.1 == 0
        || dimensions.0 > max_edge
        || dimensions.1 > max_edge
        || u64::from(dimensions.0) * u64::from(dimensions.1) > max_pixels
    {
        return Err("This PDF page exceeds the rendering limit.".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_edge);
    limits.max_image_height = Some(max_edge);
    limits.max_alloc = Some(max_pixels * 8);
    reader.limits(limits);
    let rgba = reader
        .decode()
        .map_err(|error| format!("Cannot render this PDF page: {error}"))?
        .into_rgba8();
    Ok(RenderedPage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

fn io_error(error: std::io::Error) -> String {
    format!("Cannot read this PDF: {error}")
}

fn page_number(index: usize, count: usize) -> Result<String, String> {
    if index >= count {
        return Err(format!("Choose a page from 1 to {count}."));
    }
    Ok((index + 1).to_string())
}

fn parse_page_count(info: &str) -> Result<usize, String> {
    let count = info
        .lines()
        .find_map(|line| line.strip_prefix("Pages:")?.trim().parse::<usize>().ok());
    match count {
        Some(count) if (1..=MAX_PAGES).contains(&count) => Ok(count),
        _ => Err(format!("Choose a PDF with 1 to {MAX_PAGES} pages.")),
    }
}

fn parse_page_size(info: &str) -> Result<(f32, f32), String> {
    let dimensions = info.lines().find_map(|line| {
        if !line.starts_with("Page") {
            return None;
        }
        let (_, size) = line.split_once("size:")?;
        let mut values = size.split_whitespace();
        let width = values.next()?.parse::<f32>().ok()?;
        if values.next()? != "x" {
            return None;
        }
        let height = values.next()?.parse::<f32>().ok()?;
        Some((width, height))
    });
    let media = info
        .lines()
        .filter(|line| line.starts_with("Page"))
        .find_map(|line| line.split_once("MediaBox:"));
    let dimensions = if let Some((_, rect)) = media {
        let values = rect
            .split_whitespace()
            .map(str::parse::<f64>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "Invalid PDF media box.")?;
        let [l, b, r, t] = values.as_slice() else {
            return Err("Invalid PDF media box.".into());
        };
        Some(((r - l).abs() as f32, (t - b).abs() as f32))
    } else {
        dimensions
    };
    let Some((width, height)) = dimensions else {
        return Err("This PDF has no readable page dimensions.".into());
    };
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || width > 1_000_000.0
        || height > 1_000_000.0
    {
        return Err("This PDF has invalid page dimensions.".into());
    }
    let rotation = info
        .lines()
        .find_map(|line| {
            if !line.starts_with("Page") {
                return None;
            }
            line.split_once("rot:")?.1.trim().parse::<i32>().ok()
        })
        .unwrap_or(0);
    if rotation.rem_euclid(180) == 90 {
        Ok((height, width))
    } else {
        Ok((width, height))
    }
}

impl SearchResults {
    fn from_batches(
        count: usize,
        query: &str,
        mut load: impl FnMut(Range<usize>) -> Result<Option<String>, String>,
    ) -> Result<Self, String> {
        let mut results = Self::default();
        if query.trim().is_empty() {
            return Ok(results);
        }
        if query.len() > 4096 {
            return Err("Use a search phrase shorter than 4096 bytes.".into());
        }
        let mut first = 0;
        let mut batch = SEARCH_BATCH_PAGES;
        while first < count && results.hits.len() < MAX_SEARCH_HITS {
            let pages = first..(first + batch).min(count);
            match load(pages.clone()) {
                Ok(Some(xml)) => {
                    first = pages.end;
                    results.append_pages(&xml, query, pages);
                    batch = (batch * 2).min(SEARCH_BATCH_PAGES);
                }
                Ok(None) if pages.len() > 1 => batch = pages.len() / 2,
                Ok(None) => {
                    results.skipped_pages += 1;
                    first += 1;
                }
                Err(error) if first == 0 => return Err(error),
                Err(_) => {
                    results.skipped_pages += count - first;
                    break;
                }
            }
        }
        Ok(results)
    }

    fn append_pages(&mut self, xml: &str, query: &str, pages: Range<usize>) {
        let mut sections = xml.split_inclusive("</page>");
        let end_page = pages.end;
        for page in pages {
            let Some(section) = sections.next().filter(|s| s.ends_with("</page>")) else {
                self.skipped_pages += end_page - page;
                return;
            };
            let Ok(layout) = crate::pdf_layout::parse_bbox_layout(section) else {
                self.skipped_pages += 1;
                continue;
            };
            let text = &layout.plain_text;
            for highlight in layout.search_highlights(query) {
                let offset = highlight.byte_start;
                let begin = text[..offset].char_indices().rev().nth(32).map_or(0, |(i, _)| i);
                let end = text[offset..]
                    .char_indices()
                    .nth(96)
                    .map_or(text.len(), |(i, _)| offset + i);
                let excerpt = text[begin..end].split_whitespace().collect::<Vec<_>>().join(" ");
                self.hits.push(SearchHit {
                    page,
                    matched: text[highlight.byte_start..highlight.byte_end].to_owned(),
                    highlight,
                    excerpt,
                });
                if self.hits.len() == MAX_SEARCH_HITS {
                    return;
                }
            }
        }
    }
}

impl PdfSource {
    fn render_pdf_raster(
        &self,
        program: &str,
        args: &[OsString],
        max_edge: u32,
        max_pixels: u64,
    ) -> Result<RenderedPage, String> {
        let permit = crate::render_queue::reserve(&self.cancelled)?;
        let bytes = self.run_pdf_tool(program, args, max_pixels * 4 + 1024 * 1024)?;
        drop(permit);
        let raster = decode_bounded_png(&bytes, max_edge, max_pixels)?;
        self.verify()?;
        Ok(raster)
    }

    pub(crate) fn verify_copy(&self, file: &std::fs::File, pages: usize) -> Result<(), String> {
        let copy = Self::snapshot(file.try_clone().map_err(io_error)?);
        let info = copy.run_pdf_tool("pdfinfo", &[PDF_INPUT.into()], 1024 * 1024)?;
        if parse_page_count(&String::from_utf8_lossy(&info))? != pages {
            return Err("The signed copy does not contain every page.".into());
        }
        self.verify()
    }

    pub(crate) fn run_pdf_tool(&self, program: &str, args: &[OsString], output_limit: u64) -> Result<Vec<u8>, String> {
        bounded_pdf_tool(Some(self), program, args, output_limit, TOOL_TIMEOUT)?
            .ok_or_else(|| "This PDF exceeds the output limit.".to_string())
    }

    pub(crate) fn write_pdf(&self, args: &[OsString], output: &std::fs::File, limit: u64) -> Result<(), String> {
        let limits = pdf_limits(limit, TOOL_TIMEOUT);
        let result = self.read(|input| {
            crate::child::run_bounded_to_file("qpdf", args, limits, Some(input), output, &self.cancelled)
        })?;
        pdf_result("qpdf", result)?.ok_or_else(|| "The signed PDF exceeds the output limit.".into())
    }
}

#[cfg(test)]
pub(crate) fn run_pdf_tool(program: &str, args: &[OsString], output_limit: u64) -> Result<Vec<u8>, String> {
    bounded_pdf_tool(None, program, args, output_limit, TOOL_TIMEOUT)?
        .ok_or_else(|| "This PDF exceeds the output limit.".to_string())
}

fn pdf_limits(output: u64, wall: Duration) -> crate::child::Limits {
    crate::child::Limits {
        memory: 1 << 30,
        cpu_seconds: 10,
        output,
        wall,
    }
}

fn bounded_pdf_tool(
    source: Option<&PdfSource>,
    program: &str,
    args: &[OsString],
    output_limit: u64,
    timeout: Duration,
) -> Result<Option<Vec<u8>>, String> {
    use crate::child::{run_bounded, run_bounded_with_input};
    let limits = pdf_limits(output_limit, timeout);
    let result = match source {
        Some(source) => {
            source.read(|file| run_bounded_with_input(program, args, limits, Some(file), &source.cancelled))?
        }
        None => run_bounded(program, args, limits),
    };
    pdf_result(program, result)
}

fn pdf_result<T>(program: &str, result: Result<T, crate::child::Failure>) -> Result<Option<T>, String> {
    use crate::child::Failure;
    match result {
        Ok(bytes) => Ok(Some(bytes)),
        Err(Failure::TooLarge) => Ok(None),
        Err(Failure::Start(error)) => Err(format!("Cannot start {program}. Viewer needs the PDF tools. {error}")),
        Err(Failure::Exit) => {
            Err("Cannot read this PDF. It may be damaged, password protected, or exceed a rendering limit.".into())
        }
        Err(Failure::Timeout) => Err("Reading this PDF took too long. Try a simpler document.".into()),
        Err(Failure::Wait(error)) => Err(format!("Cannot finish reading this PDF: {error}")),
        Err(Failure::Io(error)) => Err(io_error(error)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;
    use std::io::{Seek, SeekFrom, Write};
    use tempfile::NamedTempFile;

    #[test]
    fn validates_page_count_and_page_navigation() {
        assert_eq!(parse_page_count("Title: Test\nPages: 12\n").unwrap(), 12);
        for info in ["", "Pages: 0", "Pages: -1", "Pages: 2001", "Pages: banana"] {
            assert!(parse_page_count(info).is_err());
        }
        assert_eq!(page_number(0, 3).unwrap(), "1");
        assert_eq!(page_number(2, 3).unwrap(), "3");
        assert!(page_number(3, 3).is_err());
        assert!(page_number(usize::MAX, 3).is_err());
    }

    #[test]
    fn parses_size_and_rotation_and_refuses_invalid_dimensions() {
        assert_eq!(
            parse_page_size("Page    2 size: 612 x 792 pts\nPage    2 rot: 90").unwrap(),
            (792.0, 612.0)
        );
        assert_eq!(
            parse_page_size("Page size: 612 x 792 pts (letter)").unwrap(),
            (612.0, 792.0)
        );
        for info in [
            "Page size: 0 x 20",
            "Page size: NaN x 2",
            "Page size: 10 x inf",
            "Page size: 999999999 x 2",
            "Title: size: 2 x 3",
        ] {
            assert!(parse_page_size(info).is_err());
        }
    }

    #[test]
    fn search_tracks_pages_unicode_offsets_and_caps_results() {
        let page = |text: &str| {
            format!(
                r#"<page width="612" height="792"><word xMin="2" yMin="3" xMax="27" yMax="48">{text}</word></page>"#
            )
        };
        let search_pages = |xml: &str, query: &str, count| {
            SearchResults::from_batches(count, query, |_| Ok(Some(xml.to_string()))).unwrap()
        };
        let xml = page("Été: HELLO") + &page("İstanbul says hello");
        let hits = search_pages(&xml, "hello", 2).hits;
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].page, hits[0].highlight.byte_start), (0, "Été: ".len()));
        assert_eq!(
            (hits[1].page, hits[1].highlight.byte_start),
            (1, "İstanbul says ".len())
        );
        assert!(hits[1].excerpt.contains("İstanbul"));
        assert_eq!(
            search_pages(&page(&"a ".repeat(2_000)), "a", 1).hits.len(),
            MAX_SEARCH_HITS
        );
        assert!(search_pages(&xml, "", 1).hits.is_empty());
        assert!(search_pages(&xml, "İstanbul", 1).hits.is_empty());
        assert!(search_pages(&xml, "Hello İstanbul", 2).hits.is_empty());
        let partial = search_pages(&xml, "hello", 3);
        assert_eq!(partial.hits, hits);
        assert_eq!(partial.skipped_pages, 1);
        let mut results = SearchResults::default();
        let damaged = page("hello") + "<page></page>" + &page("hello");
        results.append_pages(&damaged, "hello", 7..10);
        assert_eq!(results.skipped_pages, 1);
        assert_eq!(results.hits.iter().map(|hit| hit.page).collect::<Vec<_>>(), [7, 9]);
    }

    #[test]
    fn find_keeps_the_last_hit_when_the_document_layout_exceeds_one_call() {
        let marker = "BT /F1 12 Tf 40 200 Td (Needle) Tj ET";
        let mut streams = vec!["BT /F1 12 Tf 40 200 Td (Haystack) Tj ET"; 216];
        streams[0] = marker;
        streams[215] = marker;
        let file = fixture_with_streams(&streams);
        let doc = PdfDocument::open(file.path()).unwrap();
        let limit = 32 * 1024;
        assert!(doc.layout_xml(0..streams.len(), limit, TOOL_TIMEOUT).unwrap().is_none());
        let results = SearchResults::from_batches(doc.page_count(), "needle", |pages| {
            doc.layout_xml(pages, limit, TOOL_TIMEOUT)
        })
        .unwrap();
        assert_eq!(results.skipped_pages, 0);
        assert_eq!(results.hits.iter().map(|hit| hit.page).collect::<Vec<_>>(), [0, 215]);
    }

    #[gpui::test]
    fn quiet_pdf_prompts_report_missing_text_and_invalid_input(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_streams(&["BT /F1 12 Tf 40 200 Td (Needle) Tj ET"]);
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.run_until_parked();
        win.simulate_keystrokes("tab");
        for (keys, query, expected) in [
            ("ctrl-f", "Absent".to_owned(), "No matches in this document."),
            (
                "ctrl-f",
                "x".repeat(4097),
                "Use a search phrase shorter than 4096 bytes.",
            ),
            ("ctrl-g", "2".to_owned(), "Enter a page number from 1 to 1."),
        ] {
            win.simulate_keystrokes(keys);
            win.update(|w, cx| {
                let field = view.read(cx).field.clone();
                field.update(cx, |f, cx| f.set_value(query, w, cx));
            });
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            win.update(|_, cx| {
                let s = view.read(cx);
                assert_eq!(s.status, expected);
                assert_eq!(s.hud.text(), Some(expected));
            });
        }
    }

    #[gpui::test]
    fn a_failed_later_batch_preserves_hits_and_warns_the_reader(cx: &mut gpui::TestAppContext) {
        let count = SEARCH_BATCH_PAGES + 4;
        let file = fixture_with_streams(&vec!["BT /F1 12 Tf 40 200 Td (Needle) Tj ET"; count]);
        let doc = PdfDocument::open(file.path()).unwrap();
        let mut load = |pages: Range<usize>| {
            if pages.start == 0 {
                doc.layout_xml(pages, MAX_TEXT_BYTES, TOOL_TIMEOUT)
            } else {
                Err("Search timed out.".to_string())
            }
        };
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.run_until_parked();
        win.simulate_keystrokes("tab");
        for (query, expected) in [("Needle", SEARCH_BATCH_PAGES), ("Absent", 0)] {
            let results = SearchResults::from_batches(count, query, &mut load).unwrap();
            assert_eq!(results.skipped_pages, 4);
            assert_eq!(results.hits.len(), expected);
            win.update(|_, cx| view.update(cx, |s, cx| s.apply_search(query.into(), results, cx)));
            win.run_until_parked();
            if expected > 0 {
                win.simulate_keystrokes("f3");
                win.run_until_parked();
                win.update(|_, cx| assert_eq!(view.read(cx).page, 1));
            }
            win.update(|_, cx| {
                let viewer = view.read(cx);
                assert!(viewer.status.contains("skipped"));
                let hud = viewer.hud.text().unwrap();
                assert!(hud.contains("skipped"), "{hud}");
                if expected > 0 {
                    assert!(hud.contains("Match 2 /"), "{hud}");
                    assert!(hud.contains("Page 2"), "{hud}");
                }
            });
        }
        assert!(SearchResults::from_batches(count, "Needle", |_| Err("No reader".into())).is_err());
    }

    #[test]
    fn splitting_a_full_batch_only_skips_the_single_page_that_cannot_fit() {
        let marker = "BT /F1 12 Tf 40 200 Td (Needle) Tj ET";
        let dense = format!("BT /F1 4 Tf 6 295 Td ({} ) Tj ET", "word ".repeat(24));
        let file = fixture_with_streams(&[marker, marker, &dense, marker, marker]);
        let doc = PdfDocument::open(file.path()).unwrap();
        let one = doc.layout_xml(0..1, MAX_TEXT_BYTES, TOOL_TIMEOUT).unwrap().unwrap();
        let results = SearchResults::from_batches(doc.page_count(), "needle", |pages| {
            doc.layout_xml(pages, one.len() as u64 + 8, TOOL_TIMEOUT)
        })
        .unwrap();
        assert_eq!(results.skipped_pages, 1);
        assert_eq!(results.hits.iter().map(|h| h.page).collect::<Vec<_>>(), [0, 1, 3, 4]);
    }

    #[test]
    fn document_matches_and_page_highlights_agree_across_line_breaks_and_spacing() {
        let file = fixture_with_streams(&["BT /F1 18 Tf 40 240 Td (Hello Viewer) Tj 0 -30 Td (Hello again) Tj ET"]);
        let doc = PdfDocument::open(file.path()).unwrap();
        let layout = doc.page_text_layout(0).unwrap();
        for query in [" viewer Hello ", "VIEWER\nHELLO", "viewer     hello"] {
            let matches = doc.search(query).unwrap().hits;
            let highlights = layout.search_highlights(query);
            assert_eq!(matches.len(), 1, "{query}");
            assert_eq!(highlights.len(), matches.len());
            assert_eq!(highlights[0].rects.len(), 2);
            assert_eq!(
                &layout.plain_text[highlights[0].byte_start..highlights[0].byte_end],
                "Viewer\nHello"
            );
            assert!(doc.page_text(0).unwrap()[matches[0].highlight.byte_start..].starts_with("Viewer"));
        }
    }

    #[test]
    fn rejects_special_files_and_invalid_pdfs_of_any_size() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_pdf_header(dir.path()));
        assert!(PdfDocument::open(dir.path()).is_err());
        let fifo = dir.path().join("fifo.pdf");
        assert_eq!(
            rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::from_raw_mode(0o600)),
            Ok(())
        );
        assert!(!has_pdf_header(&fifo));
        assert!(PdfDocument::open(&fifo).is_err());
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(b"This is not PDF").unwrap();
        assert!(!has_pdf_header(file.path()));
        assert!(PdfDocument::open(file.path()).is_err());
        file.as_file().set_len((256 << 30) + 1).unwrap();
        assert!(PdfDocument::open(file.path()).unwrap_err().contains("PDF header"));
    }

    fn fixture() -> NamedTempFile {
        fixture_with_sizes(&[300])
    }

    pub(crate) fn fixture_with_large_scan() -> NamedTempFile {
        let mut file = NamedTempFile::new().unwrap();
        let text = "BT /F1 18 Tf 40 240 Td (Original text) Tj ET";
        let scan = "q 8192 0 0 8192 0 0 cm /Scan Do Q";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8192 8192] /Resources << /XObject << /Scan 10 0 R >> >> /Contents 7 0 R >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()),
            format!("<< /Length {} >>\nstream\n{scan}\nendstream", scan.len()),
            "<< /Type /Outlines /First 9 0 R /Last 9 0 R /Count 1 >>".into(),
            "<< /Title (Scan) /Parent 8 0 R /Dest [4 0 R /Fit] >>".into(),
        ];
        writeln!(file, "%PDF-1.4").unwrap();
        let mut offsets = Vec::new();
        for object in objects {
            offsets.push(file.stream_position().unwrap());
            writeln!(file, "{} 0 obj\n{object}\nendobj", offsets.len()).unwrap();
        }
        offsets.push(file.stream_position().unwrap());
        writeln!(file, "10 0 obj\n<< /Type /XObject /Subtype /Image /Width 8192 /Height 8192 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 67108864 >>\nstream").unwrap();
        file.seek(SeekFrom::Current(8192 * (8192 - 8))).unwrap();
        file.write_all(&[255; 8192 * 8]).unwrap();
        writeln!(file, "\nendstream\nendobj").unwrap();
        let xref = file.stream_position().unwrap();
        let size = offsets.len() + 1;
        writeln!(file, "xref\n0 {size}\n0000000000 65535 f ").unwrap();
        for offset in offsets {
            writeln!(file, "{offset:010} 00000 n ").unwrap();
        }
        writeln!(
            file,
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )
        .unwrap();
        file
    }

    #[test]
    fn large_pdf_opens_with_text_bookmarks_a_preview_and_native_detail() {
        let file = fixture_with_large_scan();
        assert!(file.as_file().metadata().unwrap().len() > 64 << 20);
        let original = crate::fingerprint::Fingerprint::read(file.path());
        let doc = PdfDocument::open(file.path()).unwrap();
        assert_eq!(doc.page_count(), 2);
        assert_eq!(doc.outline().unwrap()[0].page, Some(1));
        assert_eq!(doc.search("Original").unwrap().hits[0].page, 0);
        let preview = doc.render_page(1, 128).unwrap();
        assert_eq!((preview.width, preview.height), (128, 128));
        let detail = doc.region(1, 72, [8176, 8176, 16, 16]).unwrap();
        assert_eq!((detail.width, detail.height), (16, 16));
        for (index, &pixel) in detail.rgba.as_chunks::<4>().0.iter().enumerate() {
            let gray = if index / 16 < 8 { 0 } else { 255 };
            assert_eq!(pixel, [gray, gray, gray, 255], "pixel {index}");
        }
        assert_eq!(crate::fingerprint::Fingerprint::read(file.path()), original);
    }

    pub(crate) fn fixture_with_sizes(sizes: &[u32]) -> NamedTempFile {
        let boxes = sizes
            .iter()
            .map(|edge| format!("/MediaBox [0 0 {edge} {edge}]"))
            .collect::<Vec<_>>();
        pages_with_boxes(&boxes, "BT /F1 20 Tf 40 240 Td (Hello Viewer) Tj ET")
    }

    fn pages_with_boxes(boxes: &[String], stream: &str) -> NamedTempFile {
        let mut file = NamedTempFile::new().unwrap();
        let kids = (0..boxes.len())
            .map(|i| format!("{} 0 R", i + 5))
            .collect::<Vec<_>>()
            .join(" ");
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", boxes.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        ];
        objects.extend(boxes.iter().map(|layout| {
            format!("<< /Type /Page /Parent 2 0 R {layout} /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>")
        }));
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            write!(bytes, "{} 0 obj\n{object}\nendobj\n", index + 1).unwrap();
        }
        let xref = bytes.len();
        write!(bytes, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).unwrap();
        for offset in offsets {
            writeln!(bytes, "{offset:010} 00000 n ").unwrap();
        }
        write!(
            bytes,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    #[test]
    fn both_crop_renderers_place_rotated_ink_relative_to_the_offset_media_box() {
        let boxes = [0, 90, 180, 270]
            .map(|rotation| format!("/MediaBox [10 20 610 420] /CropBox [25 50 600 400] /Rotate {rotation}"));
        let file = pages_with_boxes(&boxes, "0 0 1 rg 50 90 10 20 re f");
        let doc = PdfDocument::open(file.path()).unwrap();
        for (page, (x, y)) in [(40, 310), (70, 40), (550, 70), (310, 550)].into_iter().enumerate() {
            for dpi in [144, 1440] {
                let scale = dpi / 72;
                let crop = doc.region(page, dpi, [x * scale - 1, y * scale - 1, 4, 4]).unwrap();
                for (index, &pixel) in crop.rgba.as_chunks::<4>().0.iter().enumerate() {
                    let ink = index >= 4 && index % 4 != 0;
                    assert_eq!(
                        pixel,
                        if ink { [0, 0, 255, 255] } else { [255; 4] },
                        "{page} {dpi} {index}"
                    );
                }
            }
        }
    }

    #[test]
    fn poppler_opens_renders_extracts_and_searches_an_immutable_snapshot() {
        let file = fixture();
        assert_ne!(file.path().extension(), Some(std::ffi::OsStr::new("pdf")));
        assert!(has_pdf_header(file.path()));
        let document = PdfDocument::open(file.path()).unwrap();
        assert_eq!(document.page_count(), 1);
        assert_eq!(document.page_size(0).unwrap(), (300.0, 300.0));
        fs::write(file.path(), b"replaced source").unwrap();
        let rendered = document.render_page(0, 240).unwrap();
        assert_eq!((rendered.width, rendered.height), (240, 240));
        assert_eq!(rendered.rgba.len(), 240 * 240 * 4);
        assert!(rendered.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[0] < 200));
        assert!(document.page_text(0).unwrap().contains("Hello Viewer"));
        assert_eq!(document.search("viewer").unwrap().hits.len(), 1);
        assert!(document.render_page(1, 240).is_err());
        assert!(document.page_text(usize::MAX).is_err());
    }

    #[test]
    fn subprocess_output_is_bounded() {
        let result = run_pdf_tool("printf", &["0123456789".into()], 5);
        assert!(result.is_err());
        let file = fixture();
        let doc = PdfDocument::open(file.path()).unwrap();
        let staged = tempfile::tempfile().unwrap();
        let error = doc
            .source
            .write_pdf(&[PDF_INPUT.into(), "-".into()], &staged, 256)
            .unwrap_err();
        assert!(error.contains("output limit"), "{error}");
        assert!(staged.metadata().unwrap().len() <= 256);
    }

    #[test]
    fn a_bad_neighbor_does_not_block_other_pages_or_their_text() {
        let file = fixture_with_sizes(&[300, 999_999_999, 300]);
        let doc = PdfDocument::open(file.path()).unwrap();
        let pages = doc.render_pages(&[0, 1, 2], 120);
        assert_eq!(pages.len(), 3);
        assert!(pages[0].1.is_ok());
        assert!(pages[1].1.is_err());
        assert!(pages[2].1.is_ok());
        assert!(doc.page_text(2).unwrap().contains("Hello Viewer"));
    }

    #[test]
    fn hidpi_letter_tiles_cover_the_display_pixels_at_each_reading_zoom() {
        let size = (612., 792.);
        for scale in [1., 1.5, 2.] {
            for zoom in [2., 3., 4.] {
                let width = 1200. * zoom;
                let dpi = viewport_dpi(size, width, scale);
                let (w, h) = page_pixel_size(size, dpi);
                assert!(w >= (width * scale) as u32, "zoom {zoom} scale {scale} got {w}px");
                assert!(h <= MAX_VIRTUAL_EDGE);
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn the_preview_covers_the_viewport_until_either_pixel_dimension_outgrows_it(
            width in 1..=MAX_VIRTUAL_EDGE,
            height in 1..=MAX_VIRTUAL_EDGE,
            display in 1..=MAX_VIRTUAL_EDGE,
            scale in 1..=4u32,
        ) {
            let required_width = display * scale;
            let required_height = (u64::from(required_width) * u64::from(height)).div_ceil(u64::from(width));
            let covered = required_width <= FULL_PAGE_MAX_EDGE && required_height <= u64::from(MAX_EDGE);
            proptest::prop_assert_eq!(
                needs_viewport_tiles((width as f32, height as f32), display as f32, scale as f32),
                !covered
            );
        }
    }

    #[test]
    fn tile_coordinates_match_poppler_even_at_fractional_pixel_boundaries() {
        let file = fixture_with_sizes(&[601]);
        let document = PdfDocument::open(file.path()).unwrap();
        for dpi in [96, 120, 144] {
            let raster = document.render_page_at_dpi(0, dpi).unwrap();
            assert_eq!(page_pixel_size((601., 601.), dpi), (raster.width, raster.height));
        }
    }

    #[test]
    fn large_page_tiles_keep_the_true_aspect_ratio_or_fall_back_to_the_page() {
        for size in [(1600., 4200.), (22_000., 28_000.), (450_000., 650_000.)] {
            let dpi = viewport_dpi(size, 7200., 2.);
            let tiles = visible_pdf_tiles(0, size, dpi, (0.9, 0.9, 1., 1.));
            if size.1 * MIN_RENDER_DPI as f32 > MAX_VIRTUAL_EDGE as f32 * 72. {
                assert!(tiles.is_empty());
            } else {
                assert!(!tiles.is_empty());
                for tile in tiles {
                    assert_eq!(
                        tile.full_height,
                        (f64::from(size.1) * f64::from(dpi) / 72.).ceil() as u32
                    );
                    assert!(tile.full_height <= MAX_VIRTUAL_EDGE);
                }
            }
        }
    }

    #[test]
    fn viewport_dpi_and_tile_grid_stay_bounded_and_cover_visible_region() {
        let letter = (612.0, 792.0);
        for width in [200.0, 800.0, 1600.0, 3200.0, 10_000.0, f32::NAN, -5.0] {
            for scale in [1.0, 1.5, 2.0, 3.0, f32::INFINITY] {
                let dpi = viewport_dpi(letter, width, scale);
                assert!((MIN_RENDER_DPI..=MAX_RENDER_DPI).contains(&dpi));
                let (pw, ph) = page_pixel_size(letter, dpi);
                assert!((1..=MAX_VIRTUAL_EDGE).contains(&pw));
                assert!((1..=MAX_VIRTUAL_EDGE).contains(&ph));
            }
        }
        assert_eq!(base_render_width(800.0, 1.0), 896);
        assert_eq!(base_render_width(800.0, 2.0), 1664);
        assert_eq!(base_render_width(3200.0, 2.0), FULL_PAGE_MAX_EDGE);
        assert!(!needs_viewport_tiles((8192., 8192.), 1024., 2.));
        assert!(needs_viewport_tiles((8192., 8192.), 1025., 2.));
        assert!(!needs_viewport_tiles((300., 1200.), 512., 2.));
        assert!(needs_viewport_tiles((300., 1200.), 513., 2.));
        assert!(!needs_tiling(letter, 96));
        assert!(needs_tiling(letter, 288));

        let tiles = visible_pdf_tiles(0, letter, 288, (0.25, 0.25, 0.75, 0.75));
        assert!(!tiles.is_empty());
        assert!(tiles.len() <= MAX_TILES_PER_VIEWPORT);
        let (fw, fh) = page_pixel_size(letter, 288);
        for tile in &tiles {
            assert_eq!(tile.page, 0);
            assert_eq!(tile.dpi, 288);
            assert!(tile.width >= 1 && tile.width <= TILE_SIZE);
            assert!(tile.height >= 1 && tile.height <= TILE_SIZE);
            assert!(tile.x + tile.width <= fw);
            assert!(tile.y + tile.height <= fh);
            let (nx, ny, nw, nh) = tile.normalized_rect();
            assert!((0.0..=1.0).contains(&nx) && (0.0..=1.0).contains(&ny));
            assert!(nw > 0.0 && nh > 0.0 && nx + nw <= 1.0001 && ny + nh <= 1.0001);
        }
        assert!(visible_pdf_tiles(0, letter, 96, (0.0, 0.0, 1.0, 1.0)).is_empty());
        assert!(visible_pdf_tiles(0, letter, 288, (0.5, 0.5, 0.5, 0.5)).is_empty());
        let huge = visible_pdf_tiles(0, (2000.0, 2000.0), 432, (0.0, 0.0, 1.0, 1.0));
        assert_eq!(huge.len(), MAX_TILES_PER_VIEWPORT);
    }

    #[test]
    fn poppler_renders_viewport_dpi_pages_and_cropped_tiles_within_bounds() {
        let file = fixture_with_sizes(&[612]);
        let doc = PdfDocument::open(file.path()).unwrap();
        let whole = doc.render_page_at_dpi(0, 144).unwrap();
        assert_eq!((whole.width, whole.height), page_pixel_size((612.0, 612.0), 144));
        assert!(doc.render_page_at_dpi(0, 10).is_err());

        let dpi = 288;
        let tiles = visible_pdf_tiles(0, (612.0, 612.0), dpi, (0.0, 0.0, 0.45, 0.45));
        assert!(!tiles.is_empty());
        let results = doc.render_tiles(&tiles);
        assert_eq!(results.len(), tiles.len());
        for (spec, result) in results {
            let rendered = result.unwrap();
            assert_eq!((rendered.width, rendered.height), (spec.width, spec.height));
            assert_eq!(rendered.rgba.len(), (spec.width * spec.height * 4) as usize);
        }

        let mut bad = tiles[0];
        bad.x = bad.full_width;
        assert!(doc.render_tile(bad).is_err());
        let mut oversized = tiles[0];
        oversized.width = TILE_SIZE + 1;
        assert!(doc.render_tile(oversized).is_err());
    }

    #[gpui::test]
    fn switching_away_from_a_zoomed_scan_and_closing_the_window_stop_pdf_readers(cx: &mut gpui::TestAppContext) {
        let scan = fixture_with_large_scan();
        let other = fixture();
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(None, w, cx));
        win.simulate_resize(gpui::size(gpui::px(1080.), gpui::px(720.)));
        win.run_until_parked();
        view.update(win, |s, cx| {
            s.open_at(vec![scan.path().into()], crate::Location::Page(1), cx);
        });
        win.run_until_parked();
        let original = view.update(win, |s, cx| {
            let Some(crate::app::Document::Pdf(doc)) = &s.document else {
                panic!("{}", s.status)
            };
            let doc = doc.clone();
            assert_eq!(s.page, 1);
            assert!(s.tile_cache.entries().is_empty());
            s.zoom_at(8192. / s.pdf_page_placement(1).page_w, None, cx);
            doc
        });
        win.run_until_parked();
        view.update(win, |s, cx| {
            assert!(
                s.tile_cache
                    .entries()
                    .keys()
                    .any(|tile| tile.page == 1 && tile.dpi >= 72)
            );
            s.pdf_scroll_x = s.pdf_max_scroll_x();
            s.fetch_tiles(cx);
        });
        win.run_until_parked();
        view.update(win, |s, cx| {
            let tiles = s.tile_cache.entries();
            assert!(tiles.len() <= MAX_CACHED_TILES);
            assert!(
                tiles
                    .keys()
                    .any(|tile| tile.page == 1 && tile.x + tile.width == tile.full_width)
            );
            s.open_at(vec![other.path().into()], crate::Location::Start, cx);
        });
        win.run_until_parked();
        assert!(original.source.verify().is_err());
        let replacement = view.read_with(win, |s, _| {
            assert!(s.tile_cache.entries().is_empty());
            assert_eq!(s.path.as_deref(), Some(other.path()));
            let Some(crate::app::Document::Pdf(doc)) = &s.document else {
                panic!("{}", s.status)
            };
            doc.clone()
        });
        replacement.source.verify().unwrap();
        drop(view);
        win.update(|w, _| w.remove_window());
        cx.run_until_parked();
        assert!(replacement.source.verify().is_err());
    }

    #[gpui::test]
    fn zooming_a_pdf_renders_viewport_tiles_and_drops_them_when_zooming_out(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_sizes(&[612, 612]);
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();
        for _ in 0..8 {
            win.simulate_keystrokes("ctrl-=");
        }
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.view.zoom > 3.0);
            let entries = viewer.tile_cache.entries();
            assert!(!entries.is_empty());
            assert!(entries.len() <= MAX_CACHED_TILES);
            assert!(entries.keys().all(|spec| spec.page == 0 && spec.dpi >= 288));
        });
        win.simulate_keystrokes("pagedown");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            let entries = viewer.tile_cache.entries();
            assert!(!entries.is_empty());
            assert!(entries.keys().all(|spec| spec.page == 1));
        });
        for _ in 0..14 {
            win.simulate_keystrokes("ctrl--");
        }
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.tile_cache.entries().is_empty());
        });
    }

    #[gpui::test]
    fn zoom_on_a_later_page_fetches_the_settled_viewport_without_another_input(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_sizes(&[612; 12]);
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(700.)));
        win.run_until_parked();
        win.update(|_, cx| view.update(cx, |s, cx| s.select_page(11, cx)));
        for (steps, zoom) in [(7, 3.), (1, 4.)] {
            for _ in 0..steps {
                win.simulate_keystrokes("ctrl-=");
            }
            win.run_until_parked();
            win.update(|_, cx| {
                let s = view.read(cx);
                assert_eq!(s.page, 11);
                assert_eq!(s.view.zoom, zoom);
                let size = s.page_sizes[&11];
                let dpi = viewport_dpi(size, s.pdf_page_placement(11).page_w, s.window_scale_factor);
                let visible = crate::view_model::visible_page_norm_rect(11, 1., s.pdf_viewport()).unwrap();
                let wanted = visible_pdf_tiles(11, size, dpi, visible);
                assert!(!wanted.is_empty());
                assert_eq!(s.tile_cache.entries().len(), wanted.len());
                assert!(wanted.iter().all(|tile| s.tile_cache.entries().contains_key(tile)));
            });
        }
    }

    #[gpui::test]
    fn a_narrow_window_keeps_every_footer_and_titlebar_control_in_reach_at_every_text_size(
        cx: &mut gpui::TestAppContext,
    ) {
        use crowbar_ui::crowbar_theme::typography::TextSize;

        const LABELLED: [&str; 14] = [
            "Fit",
            "Go to page",
            "Open…",
            "Pages",
            "Outline",
            "Find",
            "Select text",
            "Grid",
            "Hold",
            "Compare…",
            "Mark up",
            "Select area",
            "Ask Agent",
            "Fill & Sign",
        ];
        let file = fixture_with_sizes(&[612; 3]);
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        for width in [720_f32, crate::app::ROOMY_WINDOW - 1., crate::app::ROOMY_WINDOW, 1280.] {
            win.simulate_resize(gpui::size(gpui::px(width), gpui::px(560.)));
            for size in TextSize::STOPS {
                let chosen = crowbar_ui::UiPalette::default().with_text_size(size);
                view.update(win, |viewer, cx| {
                    crowbar_ui::sync_component_theme(chosen, cx);
                    viewer.set_palette(chosen, cx);
                });
                win.run_until_parked();
                let at = format!("{} px in {width}", size.px());
                let face = crate::app::fitted_palette(chosen, gpui::px(width)).interface;
                let tree = crowbar_ui::assert_window_tree(win);
                let crossings: Vec<_> = tree.crossings().iter().map(|(a, b)| (&a.name, &b.name)).collect();
                assert!(crossings.is_empty(), "{at}: {crossings:?}");
                let buttons: Vec<_> = tree
                    .controls
                    .iter()
                    .filter(|control| control.role == gpui::Role::Button && !control.hidden)
                    .collect();
                assert!(buttons.iter().any(|control| control.name == "Fill & Sign"), "{at}");
                for control in buttons {
                    let b = control
                        .bounds
                        .unwrap_or_else(|| panic!("{at}: {} is not drawn", control.name));
                    assert!(
                        b.x0 >= 0. && b.x1 <= f64::from(width) * scale && b.y1 <= 560. * scale,
                        "{at}: {} {b:?}",
                        control.name
                    );
                    if LABELLED.contains(&control.name.as_str()) {
                        let label = win.update(|w, _| {
                            let run = gpui::TextRun {
                                len: control.name.len(),
                                font: gpui::Font {
                                    weight: face.emphasis(),
                                    ..face.font()
                                },
                                ..Default::default()
                            };
                            w.text_system()
                                .shape_line(
                                    control.name.clone().into(),
                                    face.px(crowbar_ui::TEXT_LABEL),
                                    &[run],
                                    None,
                                )
                                .width()
                        });
                        assert!(
                            b.width() >= f64::from(f32::from(label)) * scale,
                            "{at}: {} needs {label:?} in {b:?}",
                            control.name
                        );
                    }
                }
            }
        }
    }

    #[gpui::test]
    fn the_page_pane_ends_where_the_search_row_begins_at_every_text_size(cx: &mut gpui::TestAppContext) {
        use crowbar_ui::crowbar_theme::typography::TextSize;

        let file = fixture_with_streams(&["BT /F1 18 Tf 40 240 Td (Hello Viewer) Tj ET", ""]);
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(650.)));
        win.simulate_keystrokes("ctrl-f");
        win.simulate_input("Hello");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let mut heights = Vec::new();
        for size in TextSize::STOPS {
            let palette = crowbar_ui::UiPalette::default().with_text_size(size);
            view.update(win, |viewer, cx| {
                crowbar_ui::sync_component_theme(palette, cx);
                viewer.set_palette(palette, cx);
            });
            win.run_until_parked();
            win.update(|_, cx| {
                let viewer = view.read(cx);
                assert!(!viewer.matches.is_empty() && viewer.prompt.is_none());
                let drawn = f32::from(viewer.scroll.0.borrow().base_handle.bounds().size.height);
                let measured = viewer.pdf_pane_size().1;
                assert!(
                    (measured - drawn).abs() < 0.5,
                    "{} px: {measured} against {drawn}",
                    size.px()
                );
                heights.push(drawn);
            });
        }
        assert!(heights.first() > heights.last(), "{heights:?}");
    }

    #[gpui::test]
    fn toolbar_turns_pages_while_arrows_pan_a_zoomed_page(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_sizes(&[612; 2]);
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.run_until_parked();
        for _ in 0..7 {
            win.simulate_keystrokes("ctrl-=");
        }
        win.run_until_parked();
        let initial = win.update(|_, cx| view.read(cx).pdf_scroll_x);
        win.simulate_keystrokes("right");
        win.run_until_parked();
        win.update(|_, cx| assert!(view.read(cx).pdf_scroll_x > initial));
        for (label, page) in [("Next", 1), ("Previous", 0)] {
            let tree = crowbar_ui::assert_window_tree(win);
            let button = tree.find(gpui::Role::Button, label).unwrap();
            let scale = win.update(|w, _| w.scale_factor());
            win.simulate_click(button.center_logical(scale).unwrap(), Default::default());
            win.run_until_parked();
            win.update(|_, cx| assert_eq!(view.read(cx).page, page));
        }
    }

    #[gpui::test]
    fn selecting_on_an_adjacent_page_refreshes_the_text_without_scrolling(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_streams(&[
            "BT /F1 18 Tf 40 240 Td (First) Tj ET",
            "BT /F1 18 Tf 40 240 Td (Second) Tj ET",
        ]);
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(960.), gpui::px(840.)));
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-t escape ctrl-- ctrl--");
        win.run_until_parked();
        let top = win.update(|_, cx| {
            view.update(cx, |s, cx| {
                let viewport = s.pdf_viewport();
                assert!(viewport.row_height < viewport.pane_height);
                let word = s.page_layouts[&1].words[0].bounds;
                s.start_page_selection(1, word.center_x(), f32::midpoint(word.y_min, word.y_max), 2, cx);
                viewport.scroll_offset_y
            })
        });
        win.run_until_parked();
        win.update(|_, cx| {
            let s = view.read(cx);
            assert_eq!(s.selected_page_text().as_deref(), Some("Second"));
            assert_eq!(s.pdf_viewport().scroll_offset_y, top);
            assert_eq!(s.text_page, Some(1));
            assert_eq!(s.page_text.trim(), "Second");
            assert_eq!(s.text_field.read(cx).text().to_string().trim(), "Second");
        });
        win.simulate_keystrokes("ctrl-shift-c");
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap().trim(), "Second"));
        win.simulate_event(gpui::ScrollEvent {
            position: gpui::point(gpui::px(340.), gpui::px(380.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-12.))),
            modifiers: gpui::Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::default(),
        });
        win.run_until_parked();
        win.update(|_, cx| {
            let s = view.read(cx);
            assert!(s.pdf_viewport().scroll_offset_y < top);
            assert_eq!(s.selected_page_text().as_deref(), Some("Second"));
            assert_eq!(s.text_page, Some(1));
        });
    }

    #[test]
    fn column_search_uses_the_same_reading_order_for_hits_text_and_geometry() {
        let file = fixture_with_streams(&[
            "BT /F1 12 Tf 10 240 Td (First cat) Tj 0 -16 Td (Second cat) Tj 170 16 Td (Third cat) Tj 0 -16 Td (Last cat) Tj ET",
        ]);
        let doc = PdfDocument::open(file.path()).unwrap();
        let layout = doc.page_text_layout(0).unwrap();
        assert_eq!(layout.plain_text, "First cat\nSecond cat\nThird cat\nLast cat");
        let page = doc.page_text(0).unwrap();
        assert_eq!(page.trim(), layout.plain_text);
        for query in ["cat", "cat Second", "cat Third", "cat Last"] {
            let hits = doc.search(query).unwrap().hits;
            let highlights = layout.search_highlights(query);
            assert_eq!(hits.len(), highlights.len());
            assert!(!hits.is_empty());
            for (hit, highlight) in hits.iter().zip(highlights) {
                assert_eq!(hit.highlight, highlight);
                assert!(page[hit.highlight.byte_start..].starts_with("cat"));
            }
        }
    }

    #[test]
    fn a_partial_match_uses_the_exact_bounds_of_its_proportional_word() {
        let file = fixture_with_streams(&["BT /F1 18 Tf 40 240 Td (WWWiii) Tj ET"]);
        let doc = PdfDocument::open(file.path()).unwrap();
        let layout = doc.page_text_layout(0).unwrap();
        let hit = &layout.search_highlights("iii")[0];
        assert_eq!(&layout.plain_text[hit.byte_start..hit.byte_end], "iii");
        assert_eq!(hit.rects, [layout.words[0].bounds]);
    }

    #[gpui::test]
    fn ctrl_wheel_zooms_a_pdf_around_the_pointer_in_the_real_pane(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_sizes(&[612, 612, 612]);
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();
        for _ in 0..3 {
            win.simulate_keystrokes("ctrl-=");
        }
        win.run_until_parked();
        let anchor = |win: &mut gpui::VisualTestContext, at: gpui::Point<gpui::Pixels>| {
            win.update(|_, cx| {
                let viewer = view.read(cx);
                let handle = viewer.scroll.0.borrow();
                let bounds = handle.base_handle.bounds();
                let (layout_width, row_height) = viewer.pdf_layout();
                let frame = crate::view_model::PdfZoomFrame {
                    layout_width,
                    row_height,
                    scroll_x: viewer.pdf_scroll_x,
                    scroll_y: f32::from(handle.base_handle.offset().y),
                };
                let rel = at - bounds.origin;
                let pane = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                crate::view_model::pdf_anchor_at(frame, pane, (f32::from(rel.x), f32::from(rel.y)), 3, |p| {
                    viewer.pdf_page_aspect(p)
                })
                .unwrap()
            })
        };
        let bounds = win.update(|_, cx| view.read(cx).scroll.0.borrow().base_handle.bounds());
        assert!(f32::from(bounds.size.width) > 0.0, "the page pane has been laid out");
        let at = bounds.origin + gpui::point(bounds.size.width * 0.7, bounds.size.height * 0.45);
        let before = anchor(win, at);
        let zoom = win.update(|_, cx| {
            let viewer = view.read(cx);
            viewer.scroll.scroll_to_item(2, gpui::ScrollStrategy::Top);
            viewer.view.zoom
        });
        win.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Lines(gpui::point(0., 1.)),
            modifiers: gpui::Modifiers::control(),
            ..Default::default()
        });
        win.run_until_parked();
        let after = anchor(win, at);
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.view.zoom > zoom * 1.1, "a Ctrl+wheel notch zooms in");
            assert!(viewer.pdf_scroll_x > 0.0, "the zoomed page scrolls toward the pointer");
        });
        assert_eq!(after.page, before.page);
        assert!((after.x_norm - before.x_norm).abs() < 0.01, "{before:?} {after:?}");
        assert!((after.y_norm - before.y_norm).abs() < 0.01, "{before:?} {after:?}");

        let plain = anchor(win, at);
        win.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Lines(gpui::point(0., -1.)),
            ..Default::default()
        });
        win.run_until_parked();
        let zoom_now = win.update(|_, cx| view.read(cx).view.zoom);
        assert!(
            (zoom_now - zoom * crate::quiet::ZOOM_STEP).abs() < 1e-3,
            "a plain wheel scrolls pages"
        );
        assert_ne!(anchor(win, at), plain, "the page moved under the pointer instead");
    }

    pub(crate) fn fixture_with_streams(streams: &[&str]) -> NamedTempFile {
        let mut file = NamedTempFile::new().unwrap();
        let page_count = streams.len();
        let first_page_obj = 4 + page_count;
        let kids = (0..page_count)
            .map(|i| format!("{} 0 R", first_page_obj + i))
            .collect::<Vec<_>>()
            .join(" ");
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {page_count} >>"),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        ];
        for stream in streams {
            objects.push(format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()));
        }
        for i in 0..page_count {
            let content_obj = 4 + i;
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_obj} 0 R >>"
            ));
        }
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            write!(bytes, "{} 0 obj\n{object}\nendobj\n", index + 1).unwrap();
        }
        let xref = bytes.len();
        write!(bytes, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).unwrap();
        for offset in offsets {
            writeln!(bytes, "{offset:010} 00000 n ").unwrap();
        }
        write!(
            bytes,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    #[test]
    fn poppler_bbox_layout_extracts_word_bounds_and_detects_scanned_pages() {
        let file = fixture_with_streams(&[
            "BT /F1 18 Tf 40 240 Td (Hello Viewer) Tj 0 -30 Td (Hello again) Tj ET",
            "",
        ]);
        let doc = PdfDocument::open(file.path()).unwrap();
        let layout = doc.page_text_layout(0).unwrap();
        assert_eq!((layout.width, layout.height), (300.0, 300.0));
        assert_eq!(layout.words.len(), 4);
        assert_eq!(layout.plain_text, "Hello Viewer\nHello again");
        let hits = layout.search_highlights("hello");
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|h| h.rects.len() == 1));
        assert!(layout.search_highlights("viewer").len() == 1);

        let scanned = doc.page_text_layout(1).unwrap();
        assert!(scanned.is_empty());
    }

    #[gpui::test]
    fn quoting_uses_only_the_latest_visible_text_selection(cx: &mut gpui::TestAppContext) {
        use crowbar_ui::quote::QuoteRequest;

        let file = fixture_with_streams(&["BT /F1 18 Tf 40 240 Td (Hello Viewer) Tj ET"]);
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-t ctrl-a");
        win.run_until_parked();
        win.update(|w, cx| {
            let viewer = view.read(cx);
            assert!(!viewer.text_field.read(cx).selected_range().is_empty());
            viewer.focus.clone().focus(w, cx);
        });
        win.simulate_keystrokes("shift-right");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            let QuoteRequest::Submit { text, metadata, .. } = viewer.quote(cx).unwrap();
            assert_eq!(text.as_deref(), Some("Hello"));
            assert_eq!(metadata.page, Some(1));
            assert!(viewer.text_field.read(cx).selected_range().is_empty());
        });
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|_, cx| {
            let QuoteRequest::Submit { text, .. } = view.read(cx).quote(cx).unwrap();
            assert_eq!(text.as_deref(), file.path().to_str());
        });
        win.simulate_keystrokes("shift-right ctrl-f");
        win.simulate_input("Hello");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        win.update(|_, cx| assert!(view.read(cx).page_selection.is_none()));
    }

    #[gpui::test]
    fn on_page_text_selection_copies_quotes_highlights_matches_and_notices_scanned_pages(
        cx: &mut gpui::TestAppContext,
    ) {
        use crowbar_ui::quote::QuoteRequest;

        let file = fixture_with_streams(&[
            "BT /F1 18 Tf 40 240 Td (Hello Viewer) Tj 0 -30 Td (Hello again) Tj ET",
            "",
        ]);
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();

        win.simulate_keystrokes("shift-right shift-right");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert_eq!(viewer.selected_page_text().as_deref(), Some("Hello Viewer"));
            let QuoteRequest::Submit { text, metadata, .. } = viewer.quote(cx).unwrap();
            assert_eq!(text.as_deref(), Some("Hello Viewer"));
            assert_eq!(metadata.page, Some(1));
        });

        win.simulate_keystrokes("tab ctrl-c");
        win.run_until_parked();
        win.update(|_, cx| {
            assert_eq!(view.read(cx).hud.text(), Some("Selection copied."));
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                Some("Hello Viewer".into())
            );
        });

        win.simulate_keystrokes("tab escape");
        win.run_until_parked();
        win.update(|_, cx| assert!(view.read(cx).selected_page_text().is_none()));

        win.simulate_keystrokes("ctrl-f");
        win.simulate_input("Hello");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert_eq!(viewer.search_query, "Hello");
            assert_eq!(viewer.matches.len(), 2);
            assert_eq!(viewer.match_index, 0);
            let layout = viewer.page_layouts.get(&0).unwrap();
            let expected = layout.search_highlights(&viewer.search_query);
            assert_eq!(expected.len(), 2);
            for (hit, highlight) in viewer.matches.iter().zip(expected) {
                assert_eq!(hit.page, 0);
                assert_eq!(hit.highlight, highlight);
            }
        });

        win.simulate_keystrokes("f3");
        win.run_until_parked();
        win.update(|_, cx| {
            assert_eq!(view.read(cx).match_index, 1);
        });

        win.simulate_keystrokes("ctrl-f");
        win.simulate_input("Missing");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.matches.is_empty());
        });

        win.simulate_keystrokes("pagedown");
        win.run_until_parked();
        win.update(|_, cx| {
            assert!(view.read(cx).is_current_page_scanned());
        });
        win.simulate_keystrokes("tab ctrl-a");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.status.contains("scanned"));
            assert_eq!(viewer.hud.text(), Some(viewer.status.as_str()));
        });
    }

    pub(crate) fn fixture_with_outlines() -> NamedTempFile {
        let mut file = NamedTempFile::new().unwrap();
        let stream = "BT /F1 18 Tf 40 240 Td (Outlined Page) Tj ET";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R >>".to_string(),
            "<< /Type /Pages /Kids [5 0 R 6 0 R 7 0 R] /Count 3 >>".to_string(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>".to_string(),
            "<< /Type /Outlines /First 9 0 R /Last 11 0 R /Count 3 >>".to_string(),
            "<< /Title (Chapter 1) /Parent 8 0 R /Next 11 0 R /First 10 0 R /Last 10 0 R /Count 1 /Dest [5 0 R /XYZ 0 300 null] >>".to_string(),
            "<< /Title (Section 1.1) /Parent 9 0 R /Dest [6 0 R /Fit] >>".to_string(),
            "<< /Title (Chapter 2) /Parent 8 0 R /Prev 9 0 R /A << /S /GoTo /D [7 0 R /Fit] >> >>".to_string(),
        ];
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            write!(bytes, "{} 0 obj\n{object}\nendobj\n", index + 1).unwrap();
        }
        let xref = bytes.len();
        write!(bytes, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).unwrap();
        for offset in offsets {
            writeln!(bytes, "{offset:010} 00000 n ").unwrap();
        }
        write!(
            bytes,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    #[test]
    fn qpdf_parses_nested_outlines_and_handles_documents_without_outlines() {
        let outlined = fixture_with_outlines();
        let doc = PdfDocument::open(outlined.path()).unwrap();
        let items = doc.outline().unwrap();
        assert_eq!(
            items,
            vec![
                crate::pdf_outline::OutlineItem {
                    title: "Chapter 1".into(),
                    page: Some(0),
                    depth: 0,
                },
                crate::pdf_outline::OutlineItem {
                    title: "Section 1.1".into(),
                    page: Some(1),
                    depth: 1,
                },
                crate::pdf_outline::OutlineItem {
                    title: "Chapter 2".into(),
                    page: Some(2),
                    depth: 0,
                },
            ]
        );

        let plain = fixture();
        let plain_doc = PdfDocument::open(plain.path()).unwrap();
        assert!(plain_doc.outline().unwrap().is_empty());
    }

    #[gpui::test]
    fn quiet_pdf_panels_reveal_the_focused_control(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_outlines();
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(700.)));
        win.run_until_parked();
        win.simulate_keystrokes("tab ctrl-shift-o");
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        assert!(tree.find(gpui::Role::ListBox, "PDF outline").is_some());
        win.update(|w, cx| assert!(view.read(cx).outline.focus.is_focused(w)));
        win.simulate_keystrokes("down enter f ctrl-t");
        win.run_until_parked();
        win.update(|w, cx| {
            let s = view.read(cx);
            assert_eq!(s.page, 1);
            assert!(!w.is_fullscreen() && s.layers().chrome_shown() && s.text);
        });
        win.simulate_keystrokes("escape tab ctrl-shift-o");
        win.run_until_parked();
        win.update(|w, cx| {
            let s = view.read(cx);
            assert!(s.layers().chrome_shown() && s.outline_open && s.outline.focus.is_focused(w));
        });
        for key in ["tab", "f"] {
            win.simulate_keystrokes(key);
            win.run_until_parked();
            win.update(|w, cx| {
                let s = view.read(cx);
                assert!(!s.layers().chrome_shown() && s.focus.is_focused(w));
            });
            win.simulate_keystrokes("escape");
            win.run_until_parked();
            win.update(|w, cx| {
                let s = view.read(cx);
                assert!(s.layers().chrome_shown() && s.focus.is_focused(w));
            });
            win.simulate_keystrokes("ctrl-shift-o ctrl-shift-o");
            win.run_until_parked();
            win.update(|w, cx| assert!(view.read(cx).outline.focus.is_focused(w)));
        }
    }

    #[gpui::test]
    fn double_clicking_a_pdf_selects_a_word_or_toggles_fullscreen_in_blank_space(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_streams(&["BT /F1 18 Tf 40 240 Td (Reading) Tj ET"]);
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(920.), gpui::px(650.)));
        win.run_until_parked();
        win.simulate_keystrokes("tab");
        win.run_until_parked();
        let word = win.update(|_, cx| {
            let s = view.read(cx);
            let page = s.pdf_page_placement(0);
            let layout = &s.page_layouts[&0];
            let word = layout.words[0].bounds;
            gpui::point(
                gpui::px(page.left + page.page_w * word.center_x() / layout.width),
                gpui::px(page.top + page.page_h * f32::midpoint(word.y_min, word.y_max) / layout.height),
            )
        });
        let mut double_click = |position| {
            win.simulate_click(position, Default::default());
            win.simulate_event(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 2,
                first_mouse: false,
            });
            win.simulate_event(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 2,
            });
            win.run_until_parked();
            win.update(|w, cx| (w.is_fullscreen(), view.read(cx).selected_page_text()))
        };
        assert_eq!(double_click(word), (false, Some("Reading".into())));
        let blank = gpui::point(gpui::px(460.), gpui::px(340.));
        assert_eq!(double_click(blank), (true, None));
        assert_eq!(double_click(blank), (false, None));
    }

    #[gpui::test]
    fn quiet_pointer_controls_work_with_a_pdf_at_minimum_width(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_outlines();
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(720.), gpui::px(480.)));
        win.run_until_parked();
        for (label, fullscreen, hidden) in [
            ("Hide controls", false, true),
            ("Fullscreen", true, true),
            ("Exit fullscreen", false, true),
            ("Show controls", false, false),
            ("Fullscreen", true, false),
            ("Exit fullscreen", false, false),
        ] {
            win.simulate_mouse_move(gpui::point(gpui::px(360.), gpui::px(1.)), None, Default::default());
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(win);
            let button = tree
                .find(gpui::Role::Button, label)
                .unwrap_or_else(|| panic!("no {label}"));
            let scale = win.update(|w, _| w.scale_factor());
            let point = button.center_logical(scale).unwrap();
            win.simulate_mouse_move(point, None, Default::default());
            win.simulate_click(point, Default::default());
            win.run_until_parked();
            win.update(|w, cx| {
                let s = view.read(cx);
                assert_eq!(w.is_fullscreen(), fullscreen, "{label}");
                assert_eq!(s.chrome_hidden, hidden, "{label}");
                assert!(s.focus.is_focused(w));
            });
            win.simulate_mouse_move(gpui::point(gpui::px(360.), gpui::px(240.)), None, Default::default());
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(win);
            assert!(tree.find(gpui::Role::Button, "Exit fullscreen").is_none());
            assert!(tree.find(gpui::Role::Button, "Show controls").is_none());
        }
    }

    #[gpui::test]
    fn opening_thumbnails_preserves_the_focused_outline_in_a_narrow_window(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_outlines();
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(840.), gpui::px(480.)));
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-b ctrl-t escape ctrl-shift-o");
        win.run_until_parked();
        win.update(|w, cx| {
            let s = view.read(cx);
            assert!(s.text && s.outline_open && !s.thumbnails && s.outline.focus.is_focused(w));
        });
        win.simulate_keystrokes("ctrl-b");
        win.run_until_parked();
        win.update(|w, cx| {
            let s = view.read(cx);
            assert!(!s.text && s.outline_open && s.thumbnails && s.outline.focus.is_focused(w));
        });
        win.simulate_keystrokes("down down enter");
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(view.read(cx).page, 2));
    }

    #[gpui::test]
    fn bookmark_navigation_keeps_a_fill_entry_in_place(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_outlines();
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-shift-s d");
        win.run_until_parked();
        let entry = |win: &mut gpui::VisualTestContext| {
            crowbar_ui::assert_window_tree(win)
                .controls
                .into_iter()
                .find(|control| control.role == gpui::Role::Group && control.name.ends_with(", page 1, item 1"))
                .unwrap()
        };
        let before = entry(win);
        assert!(before.bounds.is_some());
        win.simulate_keystrokes("ctrl-shift-o down enter");
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(view.read(cx).page, 1));
        win.simulate_keystrokes("ctrl-shift-o pageup");
        win.run_until_parked();
        let after = entry(win);
        assert_eq!(before.name, after.name);
        assert_eq!(before.bounds, after.bounds);
    }

    #[gpui::test]
    fn hiding_pdf_controls_gives_the_full_pane_to_the_page_and_tiles(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_outlines();
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(700.)));
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-shift-o enter");
        win.run_until_parked();
        for (keys, shown) in [("tab", false), ("ctrl-=", false), ("escape", true)] {
            win.simulate_keystrokes(keys);
            win.run_until_parked();
            win.update(|_, cx| {
                let viewer = view.read(cx);
                assert!(viewer.thumbnails && viewer.outline_open);
                assert_eq!(viewer.layers().chrome_shown(), shown);
                let bounds = viewer.scroll.0.borrow().base_handle.bounds();
                let (width, height) = viewer.pdf_pane_size();
                assert!(
                    (width - f32::from(bounds.size.width)).abs() < 1.,
                    "{width} vs {bounds:?}"
                );
                assert!(
                    (height - f32::from(bounds.size.height)).abs() < 1.,
                    "{height} vs {bounds:?}"
                );
            });
            let tree = crowbar_ui::assert_window_tree(win);
            assert_eq!(
                tree.find(gpui::Role::ListBoxOption, "Chapter 2 · Page 3").is_some(),
                shown
            );
        }
    }

    #[gpui::test]
    fn outline_rail_loads_bookmarks_toggles_and_jumps_to_target_page(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_outlines();
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(!viewer.outline_open);
            assert_eq!(viewer.outline.items.len(), 3);
            assert_eq!(
                crate::pdf_outline::active_outline_index(&viewer.outline.items, viewer.page),
                Some(0)
            );
        });
        win.simulate_keystrokes("ctrl-shift-o");
        win.run_until_parked();
        win.update(|_, cx| assert!(view.read(cx).outline_open));
        win.simulate_keystrokes("down down");
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(view.read(cx).page, 0));
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert_eq!(viewer.page, 2);
            assert_eq!(
                crate::pdf_outline::active_outline_index(&viewer.outline.items, viewer.page),
                Some(2)
            );
        });
        let tree = crowbar_ui::assert_window_tree(win);
        assert_eq!(
            tree.find(gpui::Role::ListBoxOption, "Chapter 2 · Page 3")
                .unwrap()
                .selected,
            Some(true)
        );
        win.simulate_keystrokes("ctrl-shift-o");
        win.run_until_parked();
        win.update(|_, cx| assert!(!view.read(cx).outline_open));
    }

    #[gpui::test]
    fn a_tall_scan_keeps_native_rows_even_when_its_overview_has_the_same_width(cx: &mut gpui::TestAppContext) {
        let file = fixture_rotated(1, 14400, 0, "", "0 g 0 0 1 10 re f");
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.run_until_parked();
        view.read_with(win, |viewer, _| {
            let raster = viewer.output_raster().unwrap();
            assert_eq!((raster.width, raster.height), (1, MAX_EDGE));
            assert_eq!(raster.dimensions(), (1, 14400));
        });
    }

    fn fixture_rotated(media_w: u32, media_h: u32, rot: i32, crop: &str, stream: &str) -> NamedTempFile {
        let layout = format!("/MediaBox [0 0 {media_w} {media_h}] /Rotate {rot} {crop}");
        pages_with_boxes(&[layout], stream)
    }

    fn fixture_corner_outlines() -> NamedTempFile {
        let mut file = NamedTempFile::new().unwrap();
        let stream = concat!(
            "BT /F1 18 Tf 36 740 Td (LeftTop) Tj ET\n",
            "BT /F1 18 Tf 470 740 Td (RightTop) Tj ET\n",
            "BT /F1 18 Tf 36 48 Td (LeftBottom) Tj ET\n",
            "BT /F1 18 Tf 450 48 Td (RightBottom) Tj ET",
        );
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R >>".to_string(),
            "<< /Type /Pages /Kids [5 0 R 6 0 R 7 0 R] /Count 3 >>".to_string(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>".to_string(),
            "<< /Type /Outlines /First 9 0 R /Last 11 0 R /Count 3 >>".to_string(),
            "<< /Title (Start) /Parent 8 0 R /Next 10 0 R /Dest [5 0 R /Fit] >>".to_string(),
            "<< /Title (Middle) /Parent 8 0 R /Prev 9 0 R /Next 11 0 R /Dest [6 0 R /Fit] >>".to_string(),
            "<< /Title (End) /Parent 8 0 R /Prev 10 0 R /Dest [7 0 R /Fit] >>".to_string(),
        ];
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            write!(bytes, "{} 0 obj\n{object}\nendobj\n", index + 1).unwrap();
        }
        let xref = bytes.len();
        write!(bytes, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).unwrap();
        for offset in offsets {
            writeln!(bytes, "{offset:010} 00000 n ").unwrap();
        }
        write!(
            bytes,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    fn ink_bounds(rendered: &RenderedPage) -> Option<(u32, u32, u32, u32)> {
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        for y in 0..rendered.height {
            for x in 0..rendered.width {
                let idx = ((y * rendered.width + x) * 4) as usize;
                if rendered.rgba[idx] < 200 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        (min_x <= max_x && min_y <= max_y).then_some((min_x, min_y, max_x, max_y))
    }

    #[test]
    fn poppler_rotated_portrait_and_landscape_pages_align_text_and_300_percent_tiles_with_ink() {
        for (media_w, media_h) in [(612u32, 792u32), (792u32, 612u32)] {
            let stream = format!("BT /F1 18 Tf 50 {} Td (Rotated Ink) Tj ET", media_h - 90);
            for (rot, crop) in [0, 90, 180, 270].into_iter().flat_map(|rot| {
                ["", "/CropBox [25 15 600 600]"]
                    .into_iter()
                    .map(move |crop| (rot, crop))
            }) {
                let file = fixture_rotated(media_w, media_h, rot, crop, &stream);
                let doc = PdfDocument::open(file.path()).unwrap();
                let expected = if rot % 180 == 90 {
                    (media_h as f32, media_w as f32)
                } else {
                    (media_w as f32, media_h as f32)
                };
                assert_eq!(doc.page_size(0).unwrap(), expected);

                let layout = doc.page_text_layout(0).unwrap();
                assert_eq!((layout.width, layout.height), expected);
                assert_eq!(layout.words.len(), 2);
                assert_eq!(layout.plain_text, "Rotated Ink");
                let highlights = layout.search_highlights("ink");
                assert_eq!(highlights.len(), 1);

                let word_union = layout.words[0].bounds.union(layout.words[1].bounds);
                let (nx, ny, nw, nh) = word_union.normalized(layout.width, layout.height).unwrap();

                let rendered = doc.render_page_at_dpi(0, 72).unwrap();
                assert_eq!(
                    (rendered.width, rendered.height),
                    (expected.0 as u32, expected.1 as u32)
                );
                let (ix0, iy0, ix1, iy1) = ink_bounds(&rendered).unwrap();
                let bx0 = nx * rendered.width as f32;
                let by0 = ny * rendered.height as f32;
                let bx1 = (nx + nw) * rendered.width as f32;
                let by1 = (ny + nh) * rendered.height as f32;
                assert!(
                    (ix0 as f32) >= bx0 - 4.0
                        && (iy0 as f32) >= by0 - 4.0
                        && (ix1 as f32) <= bx1 + 4.0
                        && (iy1 as f32) <= by1 + 4.0,
                    "rot={rot} media={media_w}x{media_h}: ink=({ix0},{iy0},{ix1},{iy1}) bbox=({bx0:.1},{by0:.1},{bx1:.1},{by1:.1})"
                );

                let dpi = viewport_dpi(expected, 2400.0, 1.0);
                assert!(needs_tiling(expected, dpi));
                let tiles = visible_pdf_tiles(0, expected, dpi, (nx, ny, nx + nw, ny + nh));
                assert!(!tiles.is_empty());
                let tile_results = doc.render_tiles(&tiles);
                let has_ink = tile_results
                    .iter()
                    .any(|(_, res)| ink_bounds(res.as_ref().unwrap()).is_some());
                assert!(has_ink, "300% zoom tiles covering text had no ink for rot={rot}");

                let hit = layout.hit_test(
                    f32::midpoint(layout.words[0].bounds.x_min, layout.words[0].bounds.x_max),
                    f32::midpoint(layout.words[0].bounds.y_min, layout.words[0].bounds.y_max),
                );
                assert_eq!(hit, Some(0));
            }
        }
    }

    #[gpui::test]
    fn finding_a_corner_at_high_zoom_reveals_its_words_even_when_the_next_layout_is_pending(
        cx: &mut gpui::TestAppContext,
    ) {
        let file = fixture_corner_outlines();
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(720.), gpui::px(480.)));
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-shift-o ctrl-t escape");
        win.run_until_parked();
        win.update(|_, cx| {
            let s = view.read(cx);
            let width = 720.
                - if s.thumbnails { 144. } else { 0. }
                - if s.outline_open { 220. } else { 0. }
                - if s.text { 320. } else { 0. };
            assert!(s.text && width >= 200.);
            assert_eq!(s.pdf_pane_size().0, width);
        });
        win.simulate_keystrokes("ctrl-t ctrl-shift-o");
        for _ in 0..7 {
            win.simulate_keystrokes("ctrl-=");
        }
        win.simulate_keystrokes("ctrl-f");
        win.simulate_input("RightBottom");
        win.simulate_keystrokes("enter");
        for (step, page) in [("", 0), ("f3", 1), ("shift-f3", 0)] {
            if !step.is_empty() {
                win.update(|_, cx| view.update(cx, |s, _| s.page_layouts.remove(&page)));
                win.simulate_keystrokes(step);
            }
            win.run_until_parked();
            win.update(|_, cx| {
                let s = view.read(cx);
                assert_eq!(s.page, page);
                assert!(!s.text);
                let layout = &s.page_layouts[&page];
                let rect = layout.search_highlights("RightBottom")[0].rects[0];
                let (x, y, w, h) = rect.normalized(layout.width, layout.height).unwrap();
                let visible =
                    crate::view_model::visible_page_norm_rect(page, s.pdf_page_aspect(page), s.pdf_viewport()).unwrap();
                assert!(
                    visible.0 <= x && visible.1 <= y && x + w <= visible.2 && y + h <= visible.3,
                    "page {page} match {:?} viewport {visible:?}",
                    (x, y, w, h)
                );
            });
        }
    }

    #[gpui::test]
    fn zoomed_300_percent_pdf_reaches_all_four_edges_keeps_tiles_selection_and_outline_aligned(
        cx: &mut gpui::TestAppContext,
    ) {
        use crowbar_ui::quote::QuoteRequest;

        let file = fixture_corner_outlines();
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();

        for _ in 0..7 {
            win.simulate_keystrokes("ctrl-=");
        }
        win.run_until_parked();

        let (max_x, aspect) = win.update(|_, cx| {
            let viewer = view.read(cx);
            assert_eq!(viewer.view.zoom, 3.0);
            let max_x = viewer.pdf_max_scroll_x();
            assert!(max_x > 400.0);
            (max_x, viewer.pdf_page_aspect(0))
        });

        for _ in 0..20 {
            win.simulate_keystrokes("left");
        }
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert_eq!(viewer.pdf_scroll_x, 0.0);
            let (layout_width, row_height) = viewer.pdf_layout();
            let (pane_width, pane_height) = viewer.pdf_pane_size();
            let scroll_y = f32::from(viewer.scroll.0.borrow().base_handle.offset().y);
            let rect = crate::view_model::visible_page_norm_rect(
                0,
                aspect,
                crate::view_model::PdfViewport {
                    scroll_offset_x: viewer.pdf_scroll_x,
                    scroll_offset_y: scroll_y,
                    pane_width,
                    pane_height,
                    layout_width,
                    row_height,
                },
            )
            .unwrap();
            assert_eq!(rect.0, 0.0);
            assert_eq!(rect.1, 0.0);
            assert!(
                viewer
                    .tile_cache
                    .entries()
                    .keys()
                    .any(|t| t.page == 0 && t.x == 0 && t.y == 0)
            );
        });

        for _ in 0..20 {
            win.simulate_keystrokes("right");
        }
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!((viewer.pdf_scroll_x - max_x).abs() <= 0.5);
            let (layout_width, row_height) = viewer.pdf_layout();
            let (pane_width, pane_height) = viewer.pdf_pane_size();
            let scroll_y = f32::from(viewer.scroll.0.borrow().base_handle.offset().y);
            let rect = crate::view_model::visible_page_norm_rect(
                0,
                aspect,
                crate::view_model::PdfViewport {
                    scroll_offset_x: viewer.pdf_scroll_x,
                    scroll_offset_y: scroll_y,
                    pane_width,
                    pane_height,
                    layout_width,
                    row_height,
                },
            )
            .unwrap();
            assert_eq!(rect.2, 1.0);
            assert!(
                viewer
                    .tile_cache
                    .entries()
                    .keys()
                    .any(|t| t.page == 0 && t.x + t.width == t.full_width)
            );
        });

        win.update(|_, cx| {
            view.update(cx, |s, cx| {
                let placement = s.pdf_page_placement(0);
                let (_, pane_h) = s.pdf_pane_size();
                let bottom_delta =
                    (placement.top + placement.page_h + crate::view_model::PDF_PAGE_PADDING - pane_h).max(0.0);
                s.pan_pdf_vertical(bottom_delta, cx);
            });
        });
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert_eq!(viewer.page, 0);
            let (layout_width, row_height) = viewer.pdf_layout();
            let (pane_width, pane_height) = viewer.pdf_pane_size();
            let scroll_y = f32::from(viewer.scroll.0.borrow().base_handle.offset().y);
            let rect = crate::view_model::visible_page_norm_rect(
                0,
                aspect,
                crate::view_model::PdfViewport {
                    scroll_offset_x: viewer.pdf_scroll_x,
                    scroll_offset_y: scroll_y,
                    pane_width,
                    pane_height,
                    layout_width,
                    row_height,
                },
            )
            .unwrap();
            assert_eq!(rect.2, 1.0);
            assert_eq!(rect.3, 1.0);
            assert!(
                viewer
                    .tile_cache
                    .entries()
                    .keys()
                    .any(|t| t.page == 0 && t.x + t.width == t.full_width && t.y + t.height == t.full_height)
            );
            assert!(viewer.tile_cache.entries().len() <= MAX_CACHED_TILES);
        });

        win.simulate_keystrokes("ctrl-a");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            let selected = viewer.selected_page_text().unwrap();
            assert!(selected.contains("LeftTop") && selected.contains("RightBottom"));
            let QuoteRequest::Submit { text, metadata, .. } = viewer.quote(cx).unwrap();
            assert!(text.unwrap().contains("RightBottom"));
            assert_eq!(metadata.page, Some(1));
        });

        win.simulate_keystrokes("ctrl-shift-o");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.outline_open);
            assert!(viewer.pdf_scroll_x <= viewer.pdf_max_scroll_x());
            view.update(cx, |s, cx| {
                let target = s.outline.items[2].page.unwrap();
                s.select_page(target, cx);
            });
        });
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert_eq!(viewer.page, 2);
            assert_eq!(
                crate::pdf_outline::active_outline_index(&viewer.outline.items, viewer.page),
                Some(2)
            );
            assert!(viewer.tile_cache.entries().len() <= MAX_CACHED_TILES);
        });
    }

    #[gpui::test]
    fn releasing_a_scrollbar_drag_outside_the_track_frees_the_page(cx: &mut gpui::TestAppContext) {
        let file = fixture();
        cx.update(crate::init);
        let (view, win) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().into()), w, cx));
        win.simulate_resize(gpui::size(gpui::px(920.), gpui::px(650.)));
        win.run_until_parked();
        let height = win.update(|_, cx| view.read(cx).pdf_pane_size().1);
        win.simulate_keystrokes("ctrl-=");
        win.run_until_parked();
        let track = gpui::point(gpui::px(300.), gpui::px(650. - crate::app::FOOTER_HEIGHT - 7.));
        let page = gpui::point(gpui::px(360.), gpui::px(340.));
        win.simulate_mouse_down(track, gpui::MouseButton::Left, Default::default());
        win.run_until_parked();
        win.update(|_, cx| assert!(view.read(cx).pdf_hscroll_drag.is_some()));
        win.simulate_mouse_move(page, gpui::MouseButton::Left, Default::default());
        win.simulate_mouse_up(page, gpui::MouseButton::Left, Default::default());
        win.run_until_parked();
        let x = win.update(|_, cx| {
            let s = view.read(cx);
            assert!(s.pdf_hscroll_drag.is_none());
            assert_eq!(s.pdf_pane_size().1, height - 14.);
            s.pdf_scroll_x
        });
        let end = gpui::point(gpui::px(600.), page.y);
        win.simulate_mouse_down(page, gpui::MouseButton::Left, Default::default());
        win.simulate_mouse_move(end, gpui::MouseButton::Left, Default::default());
        win.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(view.read(cx).pdf_scroll_x, x));
    }

    #[gpui::test]
    fn horizontal_panning_via_wheel_shift_wheel_and_layout_failure_guard(cx: &mut gpui::TestAppContext) {
        let file = fixture_corner_outlines();
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();
        for _ in 0..7 {
            win.simulate_keystrokes("ctrl-=");
        }
        win.run_until_parked();

        win.update(|_, cx| {
            view.update(cx, |s, cx| s.set_pdf_scroll_x(0.0, cx));
        });
        win.run_until_parked();

        let target_point = win.update(|w, _| {
            let size = w.viewport_size();
            gpui::Point::new(size.width * 0.5, size.height * 0.5)
        });
        win.simulate_event(gpui::ScrollEvent {
            position: target_point,
            delta: gpui::ScrollDelta::Pixels(gpui::Point::new(gpui::px(-180.0), gpui::px(0.0))),
            modifiers: gpui::Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::default(),
        });
        win.run_until_parked();
        let after_wheel_x = win.update(|_, cx| {
            let x = view.read(cx).pdf_scroll_x;
            assert!(x >= 179.0);
            x
        });

        win.simulate_event(gpui::ScrollEvent {
            position: target_point,
            delta: gpui::ScrollDelta::Pixels(gpui::Point::new(gpui::px(0.0), gpui::px(-120.0))),
            modifiers: gpui::Modifiers::shift(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::default(),
        });
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.pdf_scroll_x >= after_wheel_x + 119.0);
            assert!(viewer.pdf_scroll_x <= viewer.pdf_max_scroll_x());
        });

        win.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.page_layouts.remove(&0);
                s.page_layout_failures.insert(0);
                s.fetch_pages(cx);
            });
        });
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.page_layout_failures.contains(&0));
            assert!(!viewer.page_layouts.contains_key(&0));
        });
    }

    #[gpui::test]
    fn viewer_quotes_only_selected_page_text_or_the_path_of_the_displayed_document(cx: &mut gpui::TestAppContext) {
        use crowbar_ui::quote::QuoteRequest;

        let file = fixture_with_sizes(&[300, 310]);
        cx.update(crate::init);
        let (view, win) =
            cx.add_window_view(|window, cx| crate::Viewer::new(Some(file.path().to_path_buf()), window, cx));
        win.run_until_parked();
        win.simulate_keystrokes("pagedown");
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-t ctrl-home shift-right shift-right shift-right shift-right shift-right");
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            let QuoteRequest::Submit {
                text, images, metadata, ..
            } = viewer.quote(cx).unwrap();
            assert_eq!(metadata.app.as_deref(), Some("com.crowbaros.Viewer"));
            assert_eq!(metadata.page, Some(2));
            assert_eq!(metadata.file_path.as_deref(), file.path().to_str());
            assert_eq!(text.as_deref(), Some("Hello"));
            assert!(metadata.line_start.is_none() && images.is_empty());
        });
        win.update(|w, cx| view.update(cx, |s, cx| s.begin_markup(false, w, cx)));
        win.run_until_parked();
        win.update(|_, cx| {
            let viewer = view.read(cx);
            assert!(viewer.markup.is_some());
            assert!(!viewer.text_field.read(cx).selected_range().is_empty());
            let QuoteRequest::Submit {
                text,
                images,
                metadata,
                destination,
            } = viewer.quote(cx).unwrap();
            assert!(destination.is_none());
            assert_eq!(text.as_deref(), file.path().to_str());
            assert_eq!(metadata.page, Some(2));
            assert!(images.is_empty());
        });
        win.simulate_keystrokes("escape ctrl-t");
        win.run_until_parked();
        win.update(|_, cx| {
            let QuoteRequest::Submit { text, metadata, .. } = view.read(cx).quote(cx).unwrap();
            assert_eq!(text.as_deref(), file.path().to_str());
            assert_eq!(metadata.page, Some(2));
        });
    }

    #[gpui::test]
    fn reloaded_pdf_retains_zoom_and_page_and_clamps_shorter_documents(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_sizes(&[300, 310, 320]);
        cx.update(crate::init);
        let (viewer, cx) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().to_owned()), w, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("pagedown ctrl-=");
        cx.run_until_parked();
        let old = cx.update(|_, cx| {
            viewer.update(cx, |s, _| {
                assert!(s.pdf_max_scroll_x() > 12.);
                s.pdf_scroll_x = 12.;
                s.pages[&1].image.clone()
            })
        });
        for (sizes, expected) in [(&[200, 250][..], 1), (&[400][..], 0)] {
            let next = fixture_with_sizes(sizes);
            fs::copy(next.path(), file.path()).unwrap();
            cx.update(|_, cx| viewer.update(cx, crate::Viewer::reload_current));
            cx.run_until_parked();
            cx.update(|_, cx| {
                let s = viewer.read(cx);
                assert_eq!(s.page, expected);
                assert_eq!(s.text_page, Some(expected));
                assert!(s.pages.contains_key(&expected));
                assert_eq!(s.view.zoom, 1.2);
                assert_eq!(s.pdf_scroll_x, 12.);
                if expected == 1 {
                    assert!(std::sync::Arc::ptr_eq(&old, &s.previous.as_ref().unwrap().raster.image));
                }
            });
            cx.simulate_keystrokes("ctrl-shift-d");
            cx.run_until_parked();
            for (key, original_page) in [(None, 2), (Some("right"), expected as u32 + 1)] {
                if let Some(key) = key {
                    cx.simulate_keystrokes(key);
                    cx.run_until_parked();
                }
                cx.update(|_, cx| {
                    let s = viewer.read(cx);
                    assert!(s.lightbox.is_some());
                    let crowbar_ui::quote::QuoteRequest::Submit { metadata, .. } = s.quote(cx).unwrap();
                    assert_eq!(metadata.page, Some(original_page));
                });
            }
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_page_turn_during_reload_keeps_the_new_anchor(cx: &mut gpui::TestAppContext) {
        let file = fixture_with_sizes(&[300, 310, 320]);
        cx.update(crate::init);
        let (viewer, cx) = cx.add_window_view(|w, cx| crate::Viewer::new(Some(file.path().to_owned()), w, cx));
        cx.run_until_parked();
        let old = cx.update(|_, cx| viewer.read(cx).pages[&1].image.clone());
        fs::copy(fixture_with_sizes(&[301, 311, 321]).path(), file.path()).unwrap();
        cx.update(|_, cx| {
            viewer.update(cx, |s, cx| {
                s.reload_current(cx);
                s.select_page(1, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = viewer.read(cx);
            assert_eq!(s.page, 1);
            assert_eq!(s.text_page, Some(1));
            assert!(std::sync::Arc::ptr_eq(&old, &s.previous.as_ref().unwrap().raster.image));
        });
    }
}
