// SPDX-License-Identifier: MIT
mod fill_sign;

use super::*;

#[derive(Clone)]
pub(crate) struct Raster {
    pub(crate) image: Arc<RenderImage>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}
impl Raster {
    pub(crate) fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        crowbar_ui::render_image_from_rgba(width, height, rgba).map(|image| Self { image, width, height })
    }
}
pub(crate) enum Document {
    Image(Arc<LoadedImage>, Vec<PathBuf>, Option<handoff::Fingerprint>),
    Pdf(Arc<PdfDocument>),
}
#[derive(Clone, Copy)]
pub(crate) enum Prompt {
    Find,
    Page,
    FillText(usize, Option<usize>),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageScale {
    ShrinkToFit,
    Fit,
    Manual,
}

pub(crate) const INSPECTOR_WIDTH: f32 = 240.;
pub(crate) const FOOTER_HEIGHT: f32 = 32.;
pub(crate) const PDF_SCROLLBAR_HEIGHT: f32 = 14.;
pub(crate) const CANVAS_PADDING: f32 = 16.;

pub(crate) struct Viewer {
    pub(crate) fill: fill_sign::Editor,
    pub(crate) focus: FocusHandle,
    pub(crate) window_controls_focus: crowbar_ui::WindowControlFocus,
    pub(crate) field: Entity<InputState>,
    pub(crate) text_field: Entity<TextareaState>,
    window: AnyWindowHandle,
    pub(crate) palette: UiPalette,
    pub(crate) wallpaper_source: Option<crowbar_theme::wallpaper::Status>,
    pub(crate) path: Option<PathBuf>,
    pub(crate) document: Option<Document>,
    pub(crate) raster: Option<Raster>,
    pub(crate) markup: Option<markup::Markup>,
    pub(crate) retired: Vec<Arc<RenderImage>>,
    pub(crate) pages: BTreeMap<usize, Raster>,
    pub(crate) page_sizes: BTreeMap<usize, (f32, f32)>,
    pub(crate) page_render_widths: BTreeMap<usize, u32>,
    pub(crate) page_layouts: BTreeMap<usize, Arc<pdf_layout::PageTextLayout>>,
    pub(crate) page_layout_failures: BTreeSet<usize>,
    pub(crate) page_selection: Option<pdf_layout::PageSelection>,
    pub(crate) page_failures: BTreeMap<usize, String>,
    pub(crate) tile_cache: view_model::TileCache<pdf_document::PdfTileSpec, Raster>,
    pub(crate) thumbnail_cache: view_model::PageCache<Raster>,
    pub(crate) thumbnail_scroll: UniformListScrollHandle,
    pub(crate) thumbnail_top: usize,
    pub(crate) outline: pdf_outline::Rail,
    pub(crate) outline_open: bool,
    pub(crate) view: ViewState,
    pub(crate) scale: ImageScale,
    pub(crate) page: usize,
    pub(crate) thumbnails: bool,
    pub(crate) inspector: bool,
    pub(crate) text: bool,
    pub(crate) page_text: String,
    pub(crate) text_page: Option<usize>,
    pub(crate) text_focus_pending: bool,
    pub(crate) search_query: String,
    pub(crate) matches: Arc<[SearchHit]>,
    pub(crate) match_index: usize,
    search_skipped_pages: usize,
    reveal_match: bool,
    pub(crate) prompt: Option<Prompt>,
    pub(crate) status: String,
    pub(crate) busy: bool,
    pub(crate) chrome_hidden: bool,
    pub(crate) edge_controls: bool,
    pending_panel: Option<quiet::Panel>,
    pub(crate) sheet: bool,
    pub(crate) sheet_focus: FocusHandle,
    pub(crate) sheet_scroll: ScrollHandle,
    pub(crate) fullscreen: bool,
    pub(crate) hud: quiet::Hud,
    pinch: quiet::Pinch,
    pub(crate) playback: Option<animation::Playback>,
    pub(crate) motion: fn() -> bool,
    generation: u64,
    pdf_busy: bool,
    viewport: Size<Pixels>,
    pub(crate) window_scale_factor: f32,
    _bounds: Subscription,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) pdf_scroll_x: f32,
    pub(crate) pdf_hscroll_drag: Option<(Pixels, f32)>,
    pub(crate) image_scroll: ScrollHandle,
    pub(crate) drag: Option<(Point<Pixels>, Point<Pixels>)>,
}
impl Viewer {
    pub(crate) fn new(path: Option<PathBuf>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let (_, palette) = watch_component_theme(cx, |s, _, palette, cx| {
            s.palette = palette;
            cx.notify();
        });
        let wallpaper_source = crowbar_ui::watch_user_wallpaper(cx, |viewer, source, cx| {
            viewer.wallpaper_source = source;
            cx.notify();
        });
        let mut s = Self {
            fill: Default::default(),
            wallpaper_source,
            focus: cx.focus_handle(),
            window_controls_focus: crowbar_ui::WindowControlFocus::new(cx),
            field: cx.new(|cx| InputState::new(w, cx)),
            text_field: cx.new(|cx| TextareaState::new(w, cx)),
            window: w.window_handle(),
            palette,
            path: None,
            document: None,
            raster: None,
            markup: None,
            retired: Vec::new(),
            pages: BTreeMap::new(),
            page_sizes: BTreeMap::new(),
            page_render_widths: BTreeMap::new(),
            page_layouts: BTreeMap::new(),
            page_layout_failures: BTreeSet::new(),
            page_selection: None,
            page_failures: BTreeMap::new(),
            tile_cache: view_model::TileCache::new(pdf_document::MAX_CACHED_TILES),
            thumbnail_cache: view_model::PageCache::new(),
            thumbnail_scroll: UniformListScrollHandle::new(),
            thumbnail_top: 0,
            outline: pdf_outline::Rail::new(cx.focus_handle()),
            outline_open: false,
            view: ViewState::default(),
            scale: ImageScale::ShrinkToFit,
            page: 0,
            thumbnails: true,
            inspector: false,
            text: false,
            page_text: String::new(),
            text_page: None,
            text_focus_pending: false,
            search_query: String::new(),
            matches: Default::default(),
            match_index: 0,
            search_skipped_pages: 0,
            reveal_match: false,
            prompt: None,
            status: String::new(),
            busy: false,
            chrome_hidden: false,
            edge_controls: false,
            pending_panel: None,
            sheet: false,
            sheet_focus: cx.focus_handle(),
            sheet_scroll: ScrollHandle::new(),
            fullscreen: w.is_fullscreen(),
            hud: quiet::Hud::default(),
            pinch: quiet::Pinch::default(),
            playback: None,
            motion: animation::saved_motion,
            generation: 0,
            pdf_busy: false,
            viewport: w.viewport_size(),
            window_scale_factor: w.scale_factor(),
            _bounds: cx.observe_window_bounds(w, |s, w, cx| {
                let (old_pane_w, _) = s.pdf_pane_size();
                let center_norm = view_model::horizontal_center_norm(s.pdf_page_placement(s.page), old_pane_w);
                s.viewport = w.viewport_size();
                s.window_scale_factor = w.scale_factor();
                s.sync_fullscreen(w, cx);
                s.fit_pdf_panels(s.outline.focus.is_focused(w));
                s.fit_image();
                s.reanchor_pdf_horizontal(center_norm);
                s.refresh_pdf_layout(cx);
                cx.notify();
            }),
            scroll: UniformListScrollHandle::new(),
            pdf_scroll_x: 0.0,
            pdf_hscroll_drag: None,
            image_scroll: ScrollHandle::new(),
            drag: None,
        };
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |viewer, cx| viewer.may_close(w, cx)).unwrap_or(true)
        });
        let panel = gpui::Focusable::focus_handle(s.text_field.read(cx), cx);
        cx.on_focus_in(&panel, w, |s, _, cx| {
            if s.page_selection.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        s.focus.focus(w, cx);
        if let Some(path) = path {
            s.open(path, cx);
        }
        s
    }
    fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let path = match view_model::parse_open_path(path.as_os_str())
            .and_then(|p| std::path::absolute(p).map_err(|e| e.to_string()))
        {
            Ok(p) => p,
            Err(e) => {
                self.report(e, cx);
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.status = "Opening…".into();
        let opening = path.clone();
        let chrome = self.layers().chrome_shown();
        let (display_width, _) = view_model::pdf_layout(
            f32::from(self.viewport.width),
            1.0,
            self.thumbnails && chrome,
            self.outline_open && chrome,
            self.text && chrome,
        );
        let scale_factor = self.window_scale_factor;
        let initial_width = pdf_document::base_render_width(display_width, scale_factor);
        let motion = self.motion;
        let task = cx.background_executor().spawn(async move {
            if is_pdf(&path) {
                let doc = Arc::new(PdfDocument::open(&path)?);
                let size = doc.page_size(0)?;
                let page = doc.render_page_viewport(0, display_width, scale_factor)?;
                let layout = doc.page_text_layout(0).map(Arc::new);
                let text = layout.as_ref().map_or_else(
                    |_| readable_pdf_text(doc.unpositioned_text(0)),
                    |layout| layout.plain_text.clone(),
                );
                let raster = Raster::new(page.width, page.height, page.rgba)
                    .ok_or_else(|| "Invalid page raster dimensions.".to_string())?;
                Ok::<_, String>((
                    Document::Pdf(doc),
                    raster,
                    text,
                    Some((size, initial_width, layout)),
                    None,
                ))
            } else {
                let before = handoff::Fingerprint::read(&path);
                let loaded = image_document::load_image(&path)?;
                let opened = before.filter(|before| handoff::Fingerprint::read(&path) == Some(*before));
                let raster = Raster::new(loaded.width, loaded.height, loaded.rgba.clone())
                    .ok_or_else(|| "Invalid image raster dimensions.".to_string())?;
                let siblings = image_document::sibling_images(&path).unwrap_or_default();
                let playback = loaded
                    .animation
                    .as_ref()
                    .map(|a| animation::Playback::new(a.frames.len(), motion(), a.repeats));
                Ok((
                    Document::Image(Arc::new(loaded), siblings, opened),
                    raster,
                    String::new(),
                    None,
                    playback,
                ))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok((doc, raster, text, pdf_page0, playback)) => {
                        s.replace_document(opening);
                        let pdf = matches!(doc, Document::Pdf(_));
                        s.playback = playback;
                        if pdf {
                            s.pages.insert(0, raster);
                            if let Some((size, width, layout)) = pdf_page0 {
                                s.page_sizes.insert(0, size);
                                s.page_render_widths.insert(0, width);
                                match layout {
                                    Ok(layout) => {
                                        s.page_layouts.insert(0, layout);
                                    }
                                    Err(_) => {
                                        s.page_layout_failures.insert(0);
                                    }
                                }
                            }
                        } else {
                            s.raster = Some(raster);
                        }
                        s.document = Some(doc);
                        s.fetch_outline(cx);
                        s.fit_image();
                        s.page_text = text;
                        s.text_page = Some(s.page);
                        s.update_text_field(cx);
                        s.status = String::new();
                        if !pdf && let Some((index, count)) = s.position() {
                            s.flash(format!("{} / {count}", index + 1), cx);
                        }
                        eprintln!("VIEWER loaded kind={}", if pdf { "pdf" } else { "image" });
                        s.fetch_pages(cx);
                        s.fetch_tiles(cx);
                        s.fetch_thumbnails(cx);
                        s.schedule_frame(cx);
                    }
                    Err(e) => s.report(format!("Could not open this file. {e}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn replace_document(&mut self, path: PathBuf) {
        self.generation += 1;
        self.fill.clear(&mut self.retired);
        self.prompt = None;
        self.path = Some(path);
        self.drag = None;
        self.pinch = quiet::Pinch::default();
        self.match_index = 0;
        self.search_skipped_pages = 0;
        self.reveal_match = false;
        self.text_page = None;
        self.text_focus_pending = false;
        self.search_query.clear();
        self.matches = Default::default();
        self.scroll = UniformListScrollHandle::new();
        self.pdf_scroll_x = 0.0;
        self.pdf_hscroll_drag = None;
        self.image_scroll = ScrollHandle::new();
        self.thumbnail_scroll = UniformListScrollHandle::new();
        self.thumbnail_top = 0;
        self.outline = pdf_outline::Rail::new(self.outline.focus.clone());
        for raster in self.thumbnail_cache.reset() {
            self.retired.push(raster.image);
        }
        for raster in self.tile_cache.reset() {
            self.retired.push(raster.image);
        }
        self.document = None;
        self.page_sizes.clear();
        self.page_render_widths.clear();
        self.page_layouts.clear();
        self.page_layout_failures.clear();
        self.page_selection = None;
        self.playback = None;
        self.page_failures.clear();
        if let Some(raster) = self.raster.take() {
            self.retired.push(raster.image);
        }
        for (_, raster) in std::mem::take(&mut self.pages) {
            self.retired.push(raster.image);
        }
        self.page = 0;
        self.page_text = String::new();
        self.view = ViewState::default();
        self.scale = ImageScale::ShrinkToFit;
    }

    pub(crate) fn may_leave_fill(&mut self, replacing: bool, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let field = self.field.read(cx);
        let writing = matches!(self.prompt, Some(Prompt::FillText(..))) && !field.value().is_empty();
        let blocked = self.busy || field.is_composing();
        self.fill.may_leave(writing, replacing, blocked, w, cx)
    }

    pub(crate) fn choose(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || matches!(self.prompt, Some(Prompt::Find | Prompt::Page)) {
            return;
        }
        if self.may_leave_fill(true, w, cx) {
            self.choose_replacement(w, cx);
        }
    }

    pub(crate) fn choose_replacement(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let request = crowbar_ui::choose_file("Open", cx);
        self.busy = true;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let answer = request.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                match answer {
                    Ok(Some(path)) => {
                        s.focus.focus(w, cx);
                        s.open(path, cx);
                    }
                    Ok(None) => (),
                    Err(error) => s.report(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fetch_outline(&self, cx: &mut Context<Self>) {
        let Some(Document::Pdf(doc)) = &self.document else {
            return;
        };
        let doc = doc.clone();
        let generation = self.generation;
        let task = cx.background_executor().spawn(async move { doc.outline() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.generation == generation {
                    s.outline.install(result, s.page);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn fetch_pages(&mut self, cx: &mut Context<Self>) {
        let Some(Document::Pdf(doc)) = &self.document else {
            return;
        };
        if self.pdf_busy {
            return;
        }
        let (width, height) = self.pdf_layout();
        let target_width = pdf_document::base_render_width(width, self.window_scale_factor);
        let top = self.first_visible_page(doc.page_count());
        let visible: Vec<_> =
            view_model::visible_pdf_pages(top, doc.page_count(), f32::from(self.viewport.height), height).collect();
        let missing: Vec<_> = visible
            .iter()
            .copied()
            .filter(|i| {
                !self.page_failures.contains_key(i)
                    && (!self.pages.contains_key(i)
                        || self.page_render_widths.get(i).copied().unwrap_or(0) < target_width
                        || !self.page_sizes.contains_key(i))
            })
            .collect();
        let missing_layouts: Vec<_> = visible
            .iter()
            .copied()
            .filter(|i| {
                !self.page_failures.contains_key(i)
                    && !self.page_layouts.contains_key(i)
                    && !self.page_layout_failures.contains(i)
            })
            .collect();
        if missing.is_empty() && missing_layouts.is_empty() && self.text_page == Some(self.page) {
            self.fetch_tiles(cx);
            return;
        }
        self.pdf_busy = true;
        let doc = doc.clone();
        let generation = self.generation;
        let page = self.page;
        let scale_factor = self.window_scale_factor;
        let needs_text = self.text_page != Some(page);
        let cached_layout = self.page_layouts.get(&page).cloned();
        let failed_layout = self.page_layout_failures.contains(&page);
        let task = cx.background_executor().spawn(async move {
            let pages: Vec<_> = missing
                .into_iter()
                .map(|index| {
                    let size = doc.page_size(index).ok();
                    let rendered = doc.render_page_viewport(index, width, scale_factor);
                    (index, size, rendered)
                })
                .collect();
            let layouts: Vec<_> = missing_layouts
                .into_iter()
                .map(|index| (index, doc.page_text_layout(index).map(Arc::new)))
                .collect();
            let text = needs_text.then(|| {
                if let Some(layout) = cached_layout {
                    return layout.plain_text.clone();
                }
                match layouts.iter().find(|(i, _)| *i == page) {
                    Some((_, Ok(layout))) => layout.plain_text.clone(),
                    Some((_, Err(_))) => readable_pdf_text(doc.unpositioned_text(page)),
                    None if failed_layout => readable_pdf_text(doc.unpositioned_text(page)),
                    None => readable_pdf_text(doc.page_text(page)),
                }
            });
            (pages, layouts, text)
        });
        cx.spawn(async move |this, cx| {
            let (pages, layouts, text) = task.await;
            let _ = this.update(cx, |s, cx| {
                s.pdf_busy = false;
                if generation != s.generation {
                    s.fetch_pages(cx);
                    return;
                }
                for (i, size, result) in pages {
                    if let Some(size) = size {
                        s.page_sizes.insert(i, size);
                    }
                    match result {
                        Ok(raster) => {
                            if let Some(raster) = Raster::new(raster.width, raster.height, raster.rgba) {
                                s.page_render_widths.insert(i, target_width);
                                if let Some(old) = s.pages.insert(i, raster) {
                                    cx.drop_image(old.image, None);
                                }
                            } else {
                                s.page_failures.insert(i, "Invalid page raster dimensions.".into());
                            }
                        }
                        Err(error) => {
                            s.page_failures.insert(i, error);
                        }
                    }
                }
                for (i, result) in layouts {
                    match result {
                        Ok(layout) => {
                            s.page_layouts.insert(i, layout);
                        }
                        Err(_) => {
                            s.page_layout_failures.insert(i);
                        }
                    }
                }
                if page == s.page
                    && let Some(text) = text
                {
                    s.page_text = text;
                    s.text_page = Some(s.page);
                    s.update_text_field(cx);
                }
                if let Some(Document::Pdf(doc)) = &s.document {
                    let (_, height) = s.pdf_layout();
                    let span = ((f32::from(s.viewport.height) / height).ceil() as usize + 2).clamp(4, 21);
                    let top = s.first_visible_page(doc.page_count());
                    let keep = top.saturating_sub(2)..top.saturating_add(span).min(doc.page_count());
                    s.page_failures.retain(|i, _| keep.contains(i));
                    s.page_render_widths.retain(|i, _| keep.contains(i));
                    s.page_layouts.retain(|i, _| keep.contains(i));
                    s.page_layout_failures.retain(|i| keep.contains(i));
                    s.pages.retain(|i, r| {
                        if keep.contains(i) {
                            true
                        } else {
                            cx.drop_image(r.image.clone(), None);
                            false
                        }
                    });
                }
                s.clamp_pdf_scroll_x();
                s.reveal_search_hit(cx);
                eprintln!("VIEWER page={}", page + 1);
                s.fetch_pages(cx);
                s.fetch_tiles(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn pdf_viewport(&self) -> view_model::PdfViewport {
        let (layout_width, row_height) = self.pdf_layout();
        let (pane_width, pane_height) = self.pdf_pane_size();
        let scroll_offset_y = f32::from(self.scroll.0.borrow().base_handle.offset().y);
        view_model::PdfViewport {
            scroll_offset_x: self.pdf_scroll_x,
            scroll_offset_y,
            pane_width,
            pane_height,
            layout_width,
            row_height,
        }
    }

    pub(crate) fn fetch_tiles(&mut self, cx: &mut Context<Self>) {
        let Some(Document::Pdf(doc)) = &self.document else {
            return;
        };
        let viewport = self.pdf_viewport();
        let view_model::PdfViewport {
            pane_height,
            pane_width,
            layout_width,
            row_height,
            ..
        } = viewport;
        let top = self.first_visible_page(doc.page_count());
        let visible = view_model::visible_pdf_pages(top, doc.page_count(), pane_height, row_height);
        let mut wanted = Vec::new();
        for index in visible {
            let Some(&size) = self.page_sizes.get(&index) else {
                continue;
            };
            let aspect = size.0 / size.1.max(1.0);
            let placement =
                view_model::compute_page_placement(aspect, layout_width, row_height, pane_width, self.pdf_scroll_x);
            let dpi = pdf_document::viewport_dpi(size, placement.page_w, self.window_scale_factor);
            if !pdf_document::needs_tiling(size, dpi) {
                continue;
            }
            let Some(rect) = view_model::visible_page_norm_rect(index, aspect, viewport) else {
                continue;
            };
            wanted.extend(pdf_document::visible_pdf_tiles(index, size, dpi, rect));
        }
        for raster in self.tile_cache.set_wanted(&wanted) {
            self.retired.push(raster.image);
        }
        let Some(request) = self.tile_cache.request(4) else {
            return;
        };
        let doc = doc.clone();
        let specs = request.keys.clone();
        let task = cx.background_executor().spawn(async move {
            doc.render_tiles(&specs)
                .into_iter()
                .map(|(spec, result)| {
                    let raster = result.and_then(|page| {
                        Raster::new(page.width, page.height, page.rgba)
                            .ok_or_else(|| "Invalid PDF tile raster dimensions.".to_string())
                    });
                    (spec, raster)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.tile_cache.finish(&request) {
                    for (spec, result) in results {
                        match result {
                            Ok(raster) => {
                                if let Some(old) = s.tile_cache.insert(spec, raster) {
                                    s.retired.push(old.image);
                                } else {
                                    eprintln!(
                                        "VIEWER tile page={} dpi={} zoom={:.0}",
                                        spec.page + 1,
                                        spec.dpi,
                                        s.view.zoom * 100.
                                    );
                                }
                            }
                            Err(_) => s.tile_cache.fail(spec),
                        }
                    }
                }
                s.fetch_tiles(cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn fetch_thumbnails(&mut self, cx: &mut Context<Self>) {
        let Some(Document::Pdf(doc)) = &self.document else {
            return;
        };
        let (wanted, retained) = if self.thumbnails {
            view_model::thumbnail_windows(self.thumbnail_top, doc.page_count(), f32::from(self.viewport.height))
        } else {
            (0..0, 0..0)
        };
        for raster in self.thumbnail_cache.set_window(wanted, retained) {
            self.retired.push(raster.image);
        }
        let Some(request) = self.thumbnail_cache.request(2) else {
            return;
        };
        let doc = doc.clone();
        let pages = request.pages.clone();
        let task = cx.background_executor().spawn(async move {
            doc.render_pages(&pages, 120)
                .into_iter()
                .map(|(page, result)| {
                    let raster = result.and_then(|r| {
                        Raster::new(r.width, r.height, r.rgba).ok_or_else(|| "Invalid thumbnail raster.".into())
                    });
                    (page, raster)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.thumbnail_cache.finish(&request) {
                    for (page, result) in results {
                        match result {
                            Ok(raster) => {
                                if let Some(old) = s.thumbnail_cache.insert(page, raster) {
                                    s.retired.push(old.image);
                                }
                                if s.thumbnail_cache.entries().contains_key(&page) {
                                    eprintln!("VIEWER thumbnail page={}", page + 1);
                                }
                            }
                            Err(_) => s.thumbnail_cache.fail(page),
                        }
                    }
                }
                s.fetch_thumbnails(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn update_text_field(&mut self, cx: &mut Context<Self>) {
        let field = self.text_field.clone();
        let text = self.page_text.clone();
        let offset = self
            .text_focus_pending
            .then(|| self.matches.get(self.match_index))
            .flatten()
            .filter(|hit| hit.page == self.page)
            .map(|hit| hit.highlight.byte_start);
        let focus = self.text_focus_pending && self.text && self.layers().chrome_shown() && !text.trim().is_empty();
        self.text_focus_pending = false;
        // Async completions run with the window unborrowed in App, so window.update succeeds cleanly.
        let _ = self.window.update(cx, |_, w, cx| {
            field.update(cx, |field, cx| {
                field.set_value(text, w, cx);
                if let Some(offset) = offset.filter(|_| focus) {
                    let position = field.text().offset_to_position(offset.min(field.text().len()));
                    field.set_cursor_position(position, w, cx);
                } else if focus {
                    field.focus(w, cx);
                }
            });
        });
    }

    fn focus_search_hit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.text || !self.layers().chrome_shown() {
            return;
        }
        let Some(hit) = self
            .matches
            .get(self.match_index)
            .filter(|hit| Some(hit.page) == self.text_page)
        else {
            return;
        };
        let offset = hit.highlight.byte_start;
        self.text_field.update(cx, |field, cx| {
            let position = field.text().offset_to_position(offset.min(field.text().len()));
            field.set_cursor_position(position, w, cx);
        });
        self.text_focus_pending = false;
    }

    fn show_match(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.matches.get(index) else {
            return;
        };
        let page = hit.page;
        self.match_index = index;
        self.page_selection = None;
        self.text_focus_pending = self.text;
        let total = self.matches.len();
        let hint = match (self.search_skipped_pages > 0, total == pdf_document::MAX_SEARCH_HITS) {
            (true, true) => "Some pages skipped · Limit reached",
            (true, false) => "Some pages skipped · F3 next",
            (false, true) => "Limit reached · F3 next",
            (false, false) => "F3 next · Shift+F3 previous",
        };
        eprintln!(
            "VIEWER search match={} page={} offset={}",
            index + 1,
            page + 1,
            hit.highlight.byte_start
        );
        self.navigate_to_page(page, true, cx);
        self.report(
            format!("Match {} / {total} · Page {} · {hint}", index + 1, page + 1),
            cx,
        );
    }

    fn reveal_search_hit(&mut self, cx: &mut Context<Self>) {
        if !self.reveal_match {
            return;
        }
        let page = self.page;
        let Some(hit) = self.matches.get(self.match_index).filter(|hit| hit.page == page) else {
            self.reveal_match = false;
            return;
        };
        let Some(layout) = self.page_layouts.get(&page) else {
            return;
        };
        self.reveal_match = false;
        if let Some(first) = hit.highlight.rects.first()
            && let Some(rect) = first.normalized(layout.width, layout.height)
        {
            self.reveal_pdf_rect(page, rect, cx);
        }
    }

    pub(crate) fn reveal_pdf_rect(
        &mut self,
        page: usize,
        (x, y, width, height): (f32, f32, f32, f32),
        cx: &mut Context<Self>,
    ) {
        let viewport = self.pdf_viewport();
        let placement = self.pdf_page_placement(page);
        let top = page as f32 * viewport.row_height;
        let y_start = placement.top + y * placement.page_h;
        let y_end = y_start + height * placement.page_h;
        let offset = -viewport.scroll_offset_y - top;
        if y_start < offset || y_end > offset + viewport.pane_height {
            let center = f32::midpoint(y_start, y_end);
            let max = (viewport.row_height - viewport.pane_height).max(0.);
            let target = top + (center - viewport.pane_height / 2.).clamp(0., max);
            let mut scroll = self.scroll.0.borrow_mut();
            scroll.deferred_scroll_to_item = None;
            scroll.base_handle.set_offset(Point::new(px(0.), px(-target)));
        }
        if placement.left + x * placement.page_w < 0.
            || placement.left + (x + width) * placement.page_w > viewport.pane_width
        {
            self.reanchor_pdf_horizontal(x + width / 2.);
        }
        self.fetch_tiles(cx);
    }

    pub(crate) fn move_match(&mut self, backwards: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = view_model::next_search_match(Some(self.match_index), self.matches.len(), backwards) {
            self.show_match(index, cx);
            self.focus_search_hit(w, cx);
        }
    }

    pub(crate) fn ask(&mut self, prompt: Prompt, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy
            || matches!(self.prompt, Some(Prompt::FillText(..)))
            || !matches!(self.document, Some(Document::Pdf(_)))
        {
            return;
        }
        self.page_selection = None;
        self.clear_panel_selection(cx);
        self.prompt = Some(prompt);
        self.field.update(cx, |f, cx| {
            f.set_value("", w, cx);
            f.focus(w, cx);
        });
        cx.notify();
    }
    pub(crate) fn confirm(&mut self, _: &Confirm, w: &mut Window, cx: &mut Context<Self>) {
        let value = self.field.read(cx).value().to_string();
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        self.focus.focus(w, cx);
        match prompt {
            Prompt::FillText(page, edit) => match self.fill.text(
                self.page_sizes.get(&page),
                self.visible_page_rect(page),
                page,
                edit,
                value,
            ) {
                Ok(message) => self.status = message,
                Err(error) => {
                    self.status = error;
                    self.prompt = Some(prompt);
                    self.field.update(cx, |f, cx| f.focus(w, cx));
                }
            },
            Prompt::Page => {
                if let Some(Document::Pdf(doc)) = &self.document {
                    match view_model::parse_page_number(&value, doc.page_count()) {
                        Ok(page) => self.select_page(page, cx),
                        Err(e) => self.report(e, cx),
                    }
                }
            }
            Prompt::Find => {
                let Some(Document::Pdf(doc)) = &self.document else {
                    return;
                };
                if self.busy {
                    return;
                }
                self.busy = true;
                self.status = "Searching…".into();
                let doc = doc.clone();
                let generation = self.generation;
                let query = value.trim().to_string();
                let task = cx.background_executor().spawn(async move { doc.search(&value) });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |s, cx| {
                        if generation != s.generation {
                            return;
                        }
                        s.busy = false;
                        match result {
                            Ok(results) => s.apply_search(query, results, cx),
                            Err(e) => s.report(e, cx),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }
    pub(crate) fn apply_search(&mut self, query: String, results: pdf_document::SearchResults, cx: &mut Context<Self>) {
        eprintln!("VIEWER search matches={}", results.hits.len());
        self.search_query = query;
        self.matches = results.hits.into();
        self.search_skipped_pages = results.skipped_pages;
        self.match_index = 0;
        if self.matches.is_empty() {
            let message = if self.search_skipped_pages > 0 {
                "No matches found · Some pages skipped"
            } else {
                "No matches in this document."
            };
            self.report(message, cx);
        } else {
            self.show_match(0, cx);
            if self.text_page == Some(self.page) {
                self.update_text_field(cx);
            }
        }
    }

    fn first_visible_page(&self, count: usize) -> usize {
        let offset = f32::from(self.scroll.0.borrow().base_handle.offset().y);
        view_model::page_from_scroll(offset, self.pdf_layout().1, count)
    }

    fn set_current_page(&mut self, page: usize) {
        if self.page != page {
            self.fill.leave_page();
            self.page = page;
            self.text_page = None;
            self.page_text.clear();
            self.page_selection = None;
            self.reveal_match = false;
            self.clamp_pdf_scroll_x();
        }
    }

    pub(crate) fn select_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.navigate_to_page(page, false, cx);
    }

    fn navigate_to_page(&mut self, page: usize, reveal_match: bool, cx: &mut Context<Self>) {
        if let Some(Document::Pdf(doc)) = &self.document {
            let count = doc.page_count();
            self.set_current_page(page.min(count - 1));
            self.scroll_pdf_to_page();
            self.reveal_match = reveal_match;
            self.reveal_search_hit(cx);
            if !reveal_match {
                self.flash(format!("Page {} / {count}", self.page + 1), cx);
            }
            self.thumbnail_scroll
                .scroll_to_item_strict(self.page, ScrollStrategy::Top);
            self.thumbnail_top = self.page;
            self.fetch_pages(cx);
            self.fetch_thumbnails(cx);
            cx.notify();
        }
    }
    pub(crate) fn position(&self) -> Option<(usize, usize)> {
        match &self.document {
            Some(Document::Pdf(doc)) => Some((self.page, doc.page_count())),
            Some(Document::Image(_, siblings, _)) => {
                let path = self.path.as_ref()?;
                let index = siblings
                    .binary_search_by(|p| p.file_name().cmp(&path.file_name()))
                    .ok()?;
                if siblings[index] != *path {
                    return None;
                }
                Some((index, siblings.len()))
            }
            None => None,
        }
    }

    pub(crate) fn step_page(&mut self, forward: bool, cx: &mut Context<Self>) {
        if matches!(self.document, Some(Document::Pdf(_))) {
            self.select_page(
                if forward {
                    self.page + 1
                } else {
                    self.page.saturating_sub(1)
                },
                cx,
            );
        } else {
            self.step(forward, cx);
        }
    }

    pub(crate) fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        match &self.document {
            Some(Document::Pdf(_)) => {
                if self.pdf_max_scroll_x() > 0.0 {
                    let (pane_w, _) = self.pdf_pane_size();
                    let delta = (pane_w * 0.25).max(48.0);
                    self.pan_pdf_horizontal(if forward { delta } else { -delta }, cx);
                } else {
                    self.step_page(forward, cx);
                }
            }
            Some(Document::Image(_, siblings, _)) => {
                if let Some((i, _)) = self.position()
                    && let Some(next) = if forward { i.checked_add(1) } else { i.checked_sub(1) }
                    && let Some(path) = siblings.get(next)
                {
                    self.open(path.clone(), cx);
                }
            }
            None => {}
        }
    }
    pub(crate) fn rotate(&mut self, clockwise: bool, cx: &mut Context<Self>) {
        if self.busy || !matches!(self.document, Some(Document::Image(..))) {
            return;
        }
        if clockwise {
            self.view.rotate_clockwise();
        } else {
            self.view.rotate_counterclockwise();
        }
        self.busy = true;
        self.present_frame(true, cx);
    }

    fn present_frame(&mut self, rotating: bool, cx: &mut Context<Self>) {
        let Some(Document::Image(loaded, _, _)) = &self.document else {
            return;
        };
        let loaded = loaded.clone();
        let frame = self.playback.map_or(0, animation::Playback::frame);
        let serial = self.playback.map(animation::Playback::serial);
        let revision = self.playback.map(animation::Playback::frame_revision);
        let turns = self.view.quarter_turns;
        let generation = self.generation;
        let task = cx.background_executor().spawn(async move {
            let data = rotated_pixels(&loaded, frame, turns)?;
            Raster::new(data.width(), data.height(), data.into_raw())
        });
        cx.spawn(async move |this, cx| {
            let raster = task.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.generation || turns != s.view.quarter_turns {
                    return;
                }
                if rotating {
                    s.busy = false;
                    s.fit_image();
                }
                if revision != s.playback.map(animation::Playback::frame_revision) {
                    cx.notify();
                    return;
                }
                if let Some(raster) = raster
                    && let Some(old) = s.raster.replace(raster)
                {
                    if let Some(playback) = &mut s.playback {
                        playback.presented();
                    }
                    cx.drop_image(old.image, None);
                }
                if serial == s.playback.map(animation::Playback::serial) {
                    s.schedule_frame(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn selected_page_text(&self) -> Option<String> {
        let sel = self.page_selection.filter(|sel| sel.page == self.page)?;
        let layout = self.page_layouts.get(&sel.page)?;
        let text = layout.selected_text(sel.word_range());
        (!text.is_empty()).then_some(text)
    }

    pub(crate) fn is_current_page_scanned(&self) -> bool {
        matches!(self.document, Some(Document::Pdf(_)))
            && self
                .page_layouts
                .get(&self.page)
                .is_some_and(|layout| layout.is_empty())
    }

    pub(crate) fn start_page_selection(
        &mut self,
        page: usize,
        x_pts: f32,
        y_pts: f32,
        click_count: usize,
        cx: &mut Context<Self>,
    ) {
        self.clear_panel_selection(cx);
        let Some(layout) = self.page_layouts.get(&page) else {
            return;
        };
        if layout.is_empty() {
            self.page_selection = None;
            self.report("No selectable text on this page — scanned or image-only page.", cx);
            cx.notify();
            return;
        }
        let Some(word) = layout.hit_test(x_pts, y_pts) else {
            if self.page_selection.take().is_some() {
                cx.notify();
            }
            return;
        };
        let selection = if click_count >= 3
            && let Some(line) = layout.line_word_range(word)
            && !line.is_empty()
        {
            Some(pdf_layout::PageSelection {
                page,
                anchor: line.start,
                focus: line.end - 1,
                dragging: false,
            })
        } else {
            Some(pdf_layout::PageSelection {
                page,
                anchor: word,
                focus: word,
                dragging: click_count < 2,
            })
        };
        self.set_current_page(page);
        self.page_selection = selection;
        self.reveal_match = false;
        self.text_focus_pending = false;
        self.fetch_pages(cx);
        cx.notify();
    }

    pub(crate) fn drag_page_selection(&mut self, page: usize, x_pts: f32, y_pts: f32, cx: &mut Context<Self>) {
        let Some(mut sel) = self.page_selection else {
            return;
        };
        if !sel.dragging || sel.page != page {
            return;
        }
        let Some(layout) = self.page_layouts.get(&page) else {
            return;
        };
        if let Some(word) = layout.hit_test_drag(x_pts, y_pts)
            && sel.focus != word
        {
            sel.focus = word;
            self.page_selection = Some(sel);
            cx.notify();
        }
    }

    pub(crate) fn end_page_selection(&mut self) {
        if let Some(sel) = &mut self.page_selection {
            sel.dragging = false;
        }
    }

    pub(crate) fn select_all_page_text(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.document, Some(Document::Pdf(_))) {
            return;
        }
        self.clear_panel_selection(cx);
        let Some(layout) = self.page_layouts.get(&self.page) else {
            return;
        };
        if layout.is_empty() {
            self.page_selection = None;
            self.report("No selectable text on this page — scanned or image-only page.", cx);
        } else {
            self.page_selection = Some(pdf_layout::PageSelection {
                page: self.page,
                anchor: 0,
                focus: layout.words.len() - 1,
                dragging: false,
            });
        }
        cx.notify();
    }

    pub(crate) fn extend_page_selection(&mut self, dx: i32, dy: i32, cx: &mut Context<Self>) {
        if !matches!(self.document, Some(Document::Pdf(_))) {
            return;
        }
        self.clear_panel_selection(cx);
        let Some(layout) = self.page_layouts.get(&self.page) else {
            return;
        };
        if layout.is_empty() {
            self.report("No selectable text on this page — scanned or image-only page.", cx);
            cx.notify();
            return;
        }
        let last = layout.words.len() - 1;
        let sel = match self.page_selection.filter(|s| s.page == self.page) {
            Some(mut existing) => {
                let next = if dy != 0 {
                    layout.move_word_vertical(existing.focus, dy > 0)
                } else if dx > 0 {
                    existing.focus.saturating_add(1).min(last)
                } else {
                    existing.focus.saturating_sub(1)
                };
                existing.focus = next;
                existing.dragging = false;
                existing
            }
            None => pdf_layout::PageSelection {
                page: self.page,
                anchor: 0,
                focus: 0,
                dragging: false,
            },
        };
        self.page_selection = Some(sel);
        if let Some(rect) = layout.words[sel.focus].bounds.normalized(layout.width, layout.height) {
            self.reveal_pdf_rect(self.page, rect, cx);
        }
        cx.notify();
    }

    fn clear_panel_selection(&self, cx: &mut Context<Self>) {
        let range = self.text_field.read(cx).selected_range();
        if !range.is_empty() {
            self.text_field
                .update(cx, |field, cx| field.set_selected_range(range.end..range.end, cx));
        }
    }

    pub(crate) fn page_text_range(&self) -> Option<(&str, std::ops::Range<usize>)> {
        let selection = self.page_selection.filter(|sel| sel.page == self.page)?;
        let layout = self.page_layouts.get(&self.page)?;
        Some((&layout.plain_text, layout.selected_byte_range(selection.word_range())?))
    }

    pub(crate) fn panel_selection<'a>(
        &self,
        cx: &'a gpui::App,
    ) -> Option<(&'a gpui_component::Rope, std::ops::Range<usize>)> {
        if !self.text || self.text_page != Some(self.page) {
            return None;
        }
        let input = self.text_field.read(cx);
        let range = input.selected_range();
        (!range.is_empty()).then(|| (input.text(), range))
    }

    fn schedule_frame(&mut self, cx: &mut Context<Self>) {
        let (Some(playback), Some(Document::Image(loaded, _, _))) = (self.playback, &self.document) else {
            return;
        };
        let Some(delay) = loaded
            .animation
            .as_ref()
            .and_then(|animation| animation.frames.get(playback.frame()))
            .map(|frame| frame.delay)
            .filter(|_| playback.playing())
        else {
            return;
        };
        let serial = playback.serial();
        let generation = self.generation;
        let timer = cx.background_executor().timer(delay);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |s, cx| {
                if generation == s.generation
                    && let Some(playback) = &mut s.playback
                {
                    if playback.tick(serial) {
                        s.present_frame(false, cx);
                    } else if !playback.playing() {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        let Some(playback) = &mut self.playback else {
            return;
        };
        let previous = playback.frame();
        playback.toggle();
        let playback = *playback;
        self.flash(
            if playback.playing() {
                "Playing".to_owned()
            } else {
                format!("Paused · frame {} / {}", playback.frame() + 1, playback.count())
            },
            cx,
        );
        if playback.frame() == previous {
            self.schedule_frame(cx);
        } else {
            self.present_frame(false, cx);
        }
        cx.notify();
    }

    pub(crate) fn step_frame(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(playback) = &mut self.playback else {
            return;
        };
        playback.step(forward);
        let playback = *playback;
        self.flash(format!("Frame {} / {}", playback.frame() + 1, playback.count()), cx);
        self.present_frame(false, cx);
        cx.notify();
    }

    pub(crate) fn quote(&self, cx: &gpui::App) -> Result<crowbar_ui::quote::QuoteRequest, String> {
        if let Some(markup) = &self.markup {
            return Ok(markup.request.clone());
        }
        let page = match self.document {
            Some(Document::Pdf(_)) => Some(u32::try_from(self.page + 1).map_err(|_| "Invalid page number.")?),
            Some(Document::Image(..)) => None,
            None => return Err("Open a document to quote it.".into()),
        };
        let rope;
        let selection = if page.is_none() {
            None
        } else if let Some((text, range)) = self.page_text_range() {
            rope = gpui_component::Rope::from(text);
            Some((&rope, range))
        } else {
            self.panel_selection(cx)
        };
        crowbar_ui::quote::document("com.crowbaros.Viewer", self.path.as_deref(), selection, page)
    }

    pub(crate) fn displayed_photo(&self) -> Option<(Arc<LoadedImage>, usize, u8)> {
        let Some(Document::Image(image, ..)) = &self.document else {
            return None;
        };
        let frame = self.playback.map_or(0, animation::Playback::displayed);
        Some((image.clone(), frame, self.view.quarter_turns))
    }

    pub(crate) fn copy(&mut self, cx: &mut Context<Self>) {
        if matches!(self.document, Some(Document::Pdf(_))) {
            if let Some(selected) = self.selected_page_text() {
                cx.write_to_clipboard(ClipboardItem::new_string(selected));
                self.report("Selection copied.", cx);
                cx.notify();
            }
            return;
        }
        if self.busy {
            return;
        }
        let Some((loaded, frame, turns)) = self.displayed_photo() else {
            return;
        };
        self.busy = true;
        let task = cx.background_executor().spawn(async move {
            let data =
                rotated_pixels(&loaded, frame, turns).ok_or_else(|| "Invalid image raster dimensions.".to_string())?;
            let mut bytes = Cursor::new(Vec::new());
            image::write_buffer_with_format(
                &mut bytes,
                data.as_raw(),
                data.width(),
                data.height(),
                image::ExtendedColorType::Rgba8,
                image::ImageFormat::Png,
            )
            .map_err(|e| e.to_string())?;
            Ok::<_, String>(bytes.into_inner())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(bytes) => {
                        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, bytes)));
                        s.report("Image copied.", cx);
                    }
                    Err(e) => s.report(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn pdf_layout(&self) -> (f32, f32) {
        let chrome = self.layers().chrome_shown();
        view_model::pdf_layout(
            f32::from(self.viewport.width),
            self.view.zoom,
            self.thumbnails && chrome,
            self.outline_open && chrome,
            self.text && chrome,
        )
    }

    fn pdf_pane_width(&self) -> f32 {
        let chrome = self.layers().chrome_shown();
        view_model::pdf_pane_width(
            f32::from(self.viewport.width),
            self.thumbnails && chrome,
            self.outline_open && chrome,
            self.text && chrome,
        )
    }

    pub(crate) fn pdf_pane_size(&self) -> (f32, f32) {
        let chrome = self.layers().chrome_shown();
        let bars = if chrome {
            crowbar_ui::TITLEBAR_HEIGHT + FOOTER_HEIGHT
        } else {
            0.
        };
        let scrollbar = if self.pdf_max_scroll_x() > 0. {
            PDF_SCROLLBAR_HEIGHT
        } else {
            0.
        };
        let pane_h = view_model::pdf_pane_height(
            f32::from(self.viewport.height),
            bars + scrollbar
                + if self.fill.active {
                    fill_sign::TOOLBAR_HEIGHT
                } else {
                    0.
                },
            chrome && !self.matches.is_empty(),
            self.prompt.is_some(),
        );
        (self.pdf_pane_width(), pane_h)
    }

    pub(crate) fn pdf_page_aspect(&self, page: usize) -> f32 {
        if let Some(&(w, h)) = self.page_sizes.get(&page)
            && w.is_finite()
            && h.is_finite()
            && w > 0.0
            && h > 0.0
        {
            return w / h;
        }
        if let Some(raster) = self.pages.get(&page)
            && raster.width > 0
            && raster.height > 0
        {
            return raster.width as f32 / raster.height as f32;
        }
        1.0 / 1.414
    }

    fn visible_page_rect(&self, page: usize) -> Option<(f32, f32, f32, f32)> {
        view_model::visible_page_norm_rect(page, self.pdf_page_aspect(page), self.pdf_viewport())
    }

    pub(crate) fn pdf_page_placement(&self, page: usize) -> view_model::PagePlacement {
        let (layout_width, row_height) = self.pdf_layout();
        view_model::compute_page_placement(
            self.pdf_page_aspect(page),
            layout_width,
            row_height,
            self.pdf_pane_width(),
            self.pdf_scroll_x,
        )
    }

    pub(crate) fn pdf_max_scroll_x(&self) -> f32 {
        if !matches!(self.document, Some(Document::Pdf(_))) {
            return 0.0;
        }
        self.pdf_page_placement(self.page).max_scroll_x
    }

    pub(crate) fn clamp_pdf_scroll_x(&mut self) {
        let max_x = self.pdf_max_scroll_x();
        if max_x == 0. {
            self.pdf_hscroll_drag = None;
        }
        self.pdf_scroll_x = if self.pdf_scroll_x.is_finite() {
            self.pdf_scroll_x.clamp(0.0, max_x)
        } else {
            0.0
        };
    }

    pub(crate) fn reanchor_pdf_horizontal(&mut self, center_norm: f32) {
        if !matches!(self.document, Some(Document::Pdf(_))) {
            self.pdf_scroll_x = 0.0;
            return;
        }
        let (pane_width, _) = self.pdf_pane_size();
        let placement = self.pdf_page_placement(self.page);
        self.pdf_scroll_x = view_model::scroll_x_for_center_norm(placement.page_w, pane_width, center_norm);
    }

    pub(crate) fn set_pdf_scroll_x(&mut self, value: f32, cx: &mut Context<Self>) {
        if !matches!(self.document, Some(Document::Pdf(_))) {
            return;
        }
        let max_x = self.pdf_max_scroll_x();
        let next = if value.is_finite() {
            value.clamp(0.0, max_x)
        } else {
            0.0
        };
        if (next - self.pdf_scroll_x).abs() > 0.25 {
            self.pdf_scroll_x = next;
            self.fetch_tiles(cx);
            cx.notify();
        }
    }

    pub(crate) fn pan_pdf_horizontal(&mut self, delta_px: f32, cx: &mut Context<Self>) {
        if !delta_px.is_finite() || delta_px == 0.0 {
            return;
        }
        self.set_pdf_scroll_x(self.pdf_scroll_x + delta_px, cx);
    }

    pub(crate) fn pan_pdf_vertical(&mut self, delta_px: f32, cx: &mut Context<Self>) {
        let Some(Document::Pdf(doc)) = &self.document else {
            return;
        };
        if !delta_px.is_finite() || delta_px == 0.0 {
            return;
        }
        let (_, row_height) = self.pdf_layout();
        let (_, pane_height) = self.pdf_pane_size();
        let count = doc.page_count();
        let total_height = count as f32 * row_height;
        let max_scroll_y = (total_height - pane_height).max(0.0);
        let current_y = f32::from(self.scroll.0.borrow().base_handle.offset().y);
        let next_y = (current_y - delta_px).clamp(-max_scroll_y, 0.0);
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(Point::new(px(0.), px(next_y)));
        self.follow_pdf_scroll(cx);
    }

    pub(crate) fn follow_pdf_scroll(&mut self, cx: &mut Context<Self>) {
        let Some(Document::Pdf(doc)) = &self.document else {
            return;
        };
        let top = self.first_visible_page(doc.page_count());
        if top != self.page
            && !self
                .page_selection
                .is_some_and(|selection| self.visible_page_rect(selection.page).is_some())
        {
            self.set_current_page(top);
        }
        self.fetch_pages(cx);
        self.fetch_tiles(cx);
        cx.notify();
    }

    pub(crate) fn fit_pdf_panels(&mut self, prefer_outline: bool) {
        if self.pdf_pane_width() < 200. && self.text && self.outline_open {
            self.outline_open = prefer_outline;
            self.text = !prefer_outline;
            self.text_focus_pending &= self.text;
        }
    }

    fn scroll_pdf_to_page(&self) {
        let Some(Document::Pdf(doc)) = &self.document else {
            return;
        };
        let (_, height) = self.pdf_layout();
        let max = (doc.page_count() as f32 * height - self.pdf_pane_size().1).max(0.);
        let top = (self.page as f32 * height).min(max);
        let mut scroll = self.scroll.0.borrow_mut();
        scroll.deferred_scroll_to_item = None;
        scroll.base_handle.set_offset(Point::new(px(0.), px(-top)));
    }

    pub(crate) fn refresh_pdf_layout(&mut self, cx: &mut Context<Self>) {
        if matches!(self.document, Some(Document::Pdf(_))) {
            self.clamp_pdf_scroll_x();
            self.scroll_pdf_to_page();
            self.fetch_pages(cx);
            self.fetch_tiles(cx);
            self.fetch_thumbnails(cx);
        }
    }
    pub(crate) fn step_zoom(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        let target = if matches!(self.document, Some(Document::Pdf(_))) {
            view_model::step_pdf_zoom(self.view.zoom, zoom_in)
        } else {
            self.view.zoom
                * if zoom_in {
                    quiet::ZOOM_STEP
                } else {
                    1. / quiet::ZOOM_STEP
                }
        };
        self.zoom_to(target, None, cx);
    }

    pub(crate) fn pinch(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.pinch.target(self.view.zoom, event.phase, event.delta) {
            self.zoom_to(target, Some(event.position), cx);
        }
        cx.stop_propagation();
    }

    pub(crate) fn zoom_at(&mut self, factor: f32, pointer: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if factor.is_finite() && factor > 0. {
            self.zoom_to(self.view.zoom * factor, pointer, cx);
        }
    }

    fn zoom_pdf_at(&mut self, target: f32, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Document::Pdf(doc)) = &self.document else {
            return;
        };
        let count = doc.page_count();
        let bounds = self.scroll.0.borrow().base_handle.bounds();
        let pane = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let at = pointer - bounds.origin;
        let at = (f32::from(at.x), f32::from(at.y));
        let (layout_width, row_height) = self.pdf_layout();
        let frame = view_model::PdfZoomFrame {
            layout_width,
            row_height,
            scroll_x: self.pdf_scroll_x,
            scroll_y: f32::from(self.scroll.0.borrow().base_handle.offset().y),
        };
        let Some(anchor) = view_model::pdf_anchor_at(frame, pane, at, count, |page| self.pdf_page_aspect(page)) else {
            return;
        };
        self.scale = ImageScale::Manual;
        self.view.zoom_by(target / self.view.zoom);
        let (layout_width, row_height) = self.pdf_layout();
        let (scroll_x, scroll_y) = view_model::pdf_scroll_for_anchor(
            anchor,
            layout_width,
            row_height,
            pane,
            at,
            count,
            self.pdf_page_aspect(anchor.page),
        );
        self.pdf_scroll_x = scroll_x;
        {
            let mut scroll = self.scroll.0.borrow_mut();
            scroll.deferred_scroll_to_item = None;
            scroll.base_handle.set_offset(Point::new(px(0.), px(scroll_y)));
        }
        let page = view_model::page_from_scroll(scroll_y, row_height, count);
        self.set_current_page(page);
        self.fetch_pages(cx);
        self.fetch_tiles(cx);
        self.fetch_thumbnails(cx);
        self.flash(format!("{:.0}%", self.view.zoom * 100.), cx);
        cx.notify();
    }

    fn zoom_to(&mut self, target: f32, pointer: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if let Some(pointer) = pointer
            && matches!(self.document, Some(Document::Pdf(_)))
            && f32::from(self.scroll.0.borrow().base_handle.bounds().size.width) > 0.
        {
            return self.zoom_pdf_at(target, pointer, cx);
        }
        let before = self.view.zoom;
        let (old_pane_w, _) = self.pdf_pane_size();
        let center_norm = view_model::horizontal_center_norm(self.pdf_page_placement(self.page), old_pane_w);
        self.scale = ImageScale::Manual;
        self.view.zoom_by(target / before);
        self.reanchor_pdf_horizontal(center_norm);
        if let Some(raster) = &self.raster
            && matches!(self.document, Some(Document::Image(..)))
        {
            let bounds = self.image_scroll.bounds();
            let pointer = pointer.map_or_else(|| bounds.size.center(), |at| at - bounds.origin);
            let offset = self.image_scroll.offset();
            let axis = |viewport: Pixels, extent: u32, pointer: Pixels, offset: Pixels| {
                px(quiet::anchored_offset(
                    f32::from(viewport),
                    CANVAS_PADDING,
                    extent as f32 * before,
                    extent as f32 * self.view.zoom,
                    f32::from(pointer),
                    f32::from(offset),
                ))
            };
            self.image_scroll.set_offset(Point::new(
                axis(bounds.size.width, raster.width, pointer.x, offset.x),
                axis(bounds.size.height, raster.height, pointer.y, offset.y),
            ));
        }
        self.refresh_pdf_layout(cx);
        self.flash(format!("{:.0}%", self.view.zoom * 100.), cx);
        cx.notify();
    }
    pub(crate) fn fit_image(&mut self) {
        let Some(Document::Image(image, _, _)) = &self.document else {
            return;
        };
        if self.scale == ImageScale::Manual {
            return;
        }
        let chrome = self.layers().chrome_shown();
        let inspector = if chrome && self.inspector { INSPECTOR_WIDTH } else { 0. };
        let bars = if chrome {
            crowbar_ui::TITLEBAR_HEIGHT + FOOTER_HEIGHT
        } else {
            0.
        };
        let width = f32::from(self.viewport.width) - inspector - 2. * CANVAS_PADDING;
        let height = f32::from(self.viewport.height) - bars - 2. * CANVAS_PADDING;
        self.view.fit((image.width, image.height), (width, height));
        if self.scale == ImageScale::ShrinkToFit {
            self.view.zoom = self.view.zoom.min(1.);
        }
        self.image_scroll.set_offset(Point::default());
    }
    pub(crate) fn wallpaper(&mut self, restore: bool, cx: &mut Context<Self>) {
        let (Some(shown), Some((image, frame, turns))) = (self.wallpaper_source, self.displayed_photo()) else {
            return;
        };
        if self.busy || self.prompt.is_some() || (restore && !shown.pinned()) {
            return;
        }
        let image = (!restore).then_some(image);
        self.busy = true;
        self.status = if restore {
            "Following theme wallpaper…"
        } else {
            "Saving wallpaper…"
        }
        .into();
        let task = cx
            .background_executor()
            .spawn(async move { crate::wallpaper::change(shown, image.as_deref().map(|image| (image, frame, turns))) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                let message = match result {
                    Ok(()) => {
                        eprintln!("VIEWER wallpaper={}", if restore { "restored" } else { "saved" });
                        if restore {
                            "Following theme wallpaper."
                        } else {
                            "Picture pinned across themes."
                        }
                        .into()
                    }
                    Err(error) => error,
                };
                s.report(message, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn layers(&self) -> quiet::Open {
        quiet::Open {
            sheet: self.sheet,
            prompt: self.prompt.is_some(),
            fullscreen: self.fullscreen,
            chrome_hidden: self.chrome_hidden,
        }
    }

    pub(crate) fn report(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        if !self.layers().chrome_shown() && !message.is_empty() {
            self.show_hud(message.clone(), cx);
        }
        self.status = message;
    }

    pub(crate) fn flash(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        if !self.layers().chrome_shown() {
            self.show_hud(message.into(), cx);
        }
    }

    fn show_hud(&mut self, message: String, cx: &mut Context<Self>) {
        let serial = self.hud.show(message);
        let timer = cx.background_executor().timer(quiet::HUD_DURATION);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |s, cx| {
                if s.hud.expire(serial) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn toggle_chrome(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edge_controls = false;
        self.focus.focus(w, cx);
        if self.fullscreen {
            self.chrome_hidden = false;
            self.toggle_fullscreen(w, cx);
            return;
        }
        self.chrome_hidden = !self.chrome_hidden;
        self.relayout(cx);
        if self.chrome_hidden {
            self.show_hud("Tab or move to the top to show controls".into(), cx);
        } else {
            self.hud.clear();
        }
        cx.notify();
    }

    pub(crate) fn toggle_fullscreen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        w.toggle_fullscreen();
        self.sync_fullscreen(w, cx);
    }

    fn sync_fullscreen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let fullscreen = w.is_fullscreen();
        if self.fullscreen == fullscreen {
            return;
        }
        self.fullscreen = fullscreen;
        self.edge_controls = false;
        if !self.sheet && self.prompt.is_none() && self.markup.is_none() {
            self.focus.focus(w, cx);
        }
        if fullscreen {
            self.show_hud("Esc or move to the top to leave fullscreen".into(), cx);
        } else {
            self.hud.clear();
            if let Some(panel) = self.pending_panel.take() {
                self.update_panel(panel, true, w, cx);
            }
        }
        self.relayout(cx);
        cx.notify();
    }

    pub(crate) fn toggle_panel(&mut self, panel: quiet::Panel, w: &mut Window, cx: &mut Context<Self>) {
        self.update_panel(panel, self.chrome_hidden, w, cx);
    }

    fn update_panel(&mut self, panel: quiet::Panel, reveal: bool, w: &mut Window, cx: &mut Context<Self>) {
        use quiet::Panel;
        let available = match panel {
            Panel::Inspector => matches!(self.document, Some(Document::Image(..))),
            _ => matches!(self.document, Some(Document::Pdf(_))) && (panel != Panel::Text || !self.fill.active),
        };
        if !available || self.prompt.is_some() {
            return;
        }
        if self.fullscreen {
            self.pending_panel = Some(panel);
            self.toggle_fullscreen(w, cx);
            return;
        }
        let (width, _) = self.pdf_pane_size();
        let center = view_model::horizontal_center_norm(self.pdf_page_placement(self.page), width);
        self.chrome_hidden = false;
        self.edge_controls = false;
        self.hud.clear();
        match panel {
            Panel::Inspector => {
                self.inspector = reveal || !self.inspector;
                self.fit_image();
            }
            Panel::Thumbnails => self.thumbnails = reveal || !self.thumbnails,
            Panel::Outline => {
                self.outline_open = reveal || !self.outline_open;
                if self.outline_open {
                    self.outline.locate(self.page);
                    self.outline.focus.focus(w, cx);
                } else {
                    self.focus.focus(w, cx);
                }
            }
            Panel::Text => {
                self.text = reveal || !self.text;
                self.text_focus_pending = self.text && self.text_page != Some(self.page);
                if self.text && !self.text_focus_pending && !self.page_text.trim().is_empty() {
                    self.text_field.update(cx, |field, cx| field.focus(w, cx));
                } else {
                    self.focus.focus(w, cx);
                }
            }
        }
        if panel != Panel::Inspector {
            self.fit_pdf_panels(self.outline.focus.is_focused(w));
            self.reanchor_pdf_horizontal(center);
            self.refresh_pdf_layout(cx);
        }
        cx.notify();
    }

    fn relayout(&mut self, cx: &mut Context<Self>) {
        self.fit_image();
        self.fit_pdf_panels(false);
        self.refresh_pdf_layout(cx);
    }

    pub(crate) fn show_shortcuts(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.sheet = true;
        self.sheet_scroll = ScrollHandle::new();
        self.sheet_focus.focus(w, cx);
        cx.notify();
    }

    pub(crate) fn jump_to_end(&mut self, last: bool, cx: &mut Context<Self>) {
        match &self.document {
            Some(Document::Pdf(doc)) => {
                let page = if last { doc.page_count().saturating_sub(1) } else { 0 };
                self.select_page(page, cx);
            }
            Some(Document::Image(_, siblings, _)) => {
                let target = if last { siblings.last() } else { siblings.first() };
                if let Some(path) = target.filter(|path| self.path.as_ref() != Some(*path)).cloned() {
                    self.open(path, cx);
                }
            }
            None => {}
        }
    }

    pub(crate) fn button(
        &self,
        id: &'static str,
        label: impl Into<crowbar_ui::ButtonLabel>,
        action: impl Action,
        enabled: bool,
        w: &Window,
    ) -> gpui::Stateful<gpui::Div> {
        crowbar_ui::button(
            id,
            None,
            label,
            self.palette,
            w,
            crowbar_ui::ButtonVariant::Ghost,
            enabled,
        )
        .h(px(32.))
        .rounded(px(7.))
        .px_2()
        .whitespace_nowrap()
        .when(enabled, |b| {
            b.on_click(move |_, w, cx| w.dispatch_action(action.boxed_clone(), cx))
        })
    }
}

pub(crate) fn rotated_pixels(loaded: &LoadedImage, frame: usize, turns: u8) -> Option<image::RgbaImage> {
    let data = image::RgbaImage::from_raw(loaded.width, loaded.height, loaded.frame(frame).to_vec())?;
    Some(match turns % 4 {
        1 => image::imageops::rotate90(&data),
        2 => image::imageops::rotate180(&data),
        3 => image::imageops::rotate270(&data),
        _ => data,
    })
}

pub(crate) fn readable_pdf_text(result: Result<String, String>) -> String {
    result.unwrap_or_else(|error| format!("Text is unavailable for this page. {error}"))
}

pub(crate) fn is_pdf(path: &Path) -> bool {
    path.extension().is_some_and(|s| s.eq_ignore_ascii_case("pdf")) || crate::pdf_document::has_pdf_header(path)
}
