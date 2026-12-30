// SPDX-License-Identifier: MIT
mod browser;
mod detail;
mod fill_sign;
mod session;
mod watch;

use super::*;
use browser::{Collection, grid, trash};
use crowbar_actions::appearance::WallpaperTarget;
use crowbar_fs::FileTarget;
use session::{Loaded, Outcome, Request};

#[derive(Clone)]
pub(crate) struct Raster {
    pub(crate) original: Option<large_image::Original>,
    pub(crate) turns: u8,
    pub(crate) image: Arc<RenderImage>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}
impl Raster {
    pub(crate) fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        crowbar_ui::render_image_from_rgba(width, height, rgba).map(|image| Self {
            image,
            width,
            height,
            original: None,
            turns: 0,
        })
    }

    pub(crate) fn photo(loaded: &LoadedImage, frame: usize, turns: u8) -> Option<Self> {
        let data = rotated_pixels(loaded, frame, turns)?;
        let mut raster = Self::new(data.width(), data.height(), data.into_raw())?;
        raster.turns = turns;
        raster.original = loaded.original.as_ref().map(|image| image.rotated(turns));
        Some(raster)
    }

    pub(crate) fn dimensions(&self) -> (u32, u32) {
        self.original
            .as_ref()
            .map_or((self.width, self.height), large_image::Original::dimensions)
    }
}
pub(crate) enum Document {
    Image(Arc<LoadedImage>, Option<fingerprint::Fingerprint>),
    Pdf(Arc<PdfDocument>),
    Media(Box<media_view::Media>),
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
pub(crate) const ROOMY_FOOTER_WIDTH: f32 = 900.;
pub(crate) const ROOMY_WINDOW: f32 = 1000.;

pub(crate) fn fitted_palette(chosen: UiPalette, width: Pixels) -> UiPalette {
    if width < px(ROOMY_WINDOW) {
        chosen.cramped(crowbar_ui::crowbar_theme::typography::TextSize::DEFAULT)
    } else {
        chosen
    }
}
pub(crate) const PDF_SCROLLBAR_HEIGHT: f32 = 14.;
pub(crate) const CANVAS_PADDING: f32 = 16.;

struct FrameJob {
    work: animation::Job,
    rotating: bool,
}

pub(crate) struct Viewer {
    details: detail::Details,
    pub(crate) output_job: animation::Job,
    pub(crate) fill: fill_sign::Editor,
    pub(crate) focus: FocusHandle,
    pub(crate) slider_focus: FocusHandle,
    pub(crate) window_controls_focus: crowbar_ui::WindowControlFocus,
    pub(crate) field: Entity<InputState>,
    pub(crate) text_field: Entity<TextareaState>,
    window: AnyWindowHandle,
    pub(crate) palette: UiPalette,
    chosen: UiPalette,
    pub(crate) wallpaper_source: Option<crowbar_theme::wallpaper::Status>,
    pub(crate) path: Option<PathBuf>,
    collection: Collection,
    pub(crate) grid: grid::Grid,
    pub(crate) previous: Option<lightbox::Item>,
    watch: Option<crowbar_fs::dir_watcher::WatchHandle>,
    target: Option<FileTarget>,
    pub(crate) trash: trash::Trash,
    pending_reload: bool,
    pub(crate) document: Option<Document>,
    pub(crate) raster: Option<Raster>,
    pub(crate) lightbox: Option<lightbox::Lightbox>,
    pub(crate) held: Option<lightbox::Item>,
    pub(crate) markup: Option<markup::Markup>,
    pub(crate) trim: Option<trim::Trim>,
    pub(crate) menu: Option<crowbar_ui::spelling::EditMenu>,
    pub(crate) opening_trim: bool,
    /// Whether the next frame gives the focus back to the picture.
    pub(crate) refocus: bool,
    pub(crate) retired: Vec<Arc<RenderImage>>,
    pub(crate) pages: BTreeMap<usize, Raster>,
    pub(crate) page_sizes: BTreeMap<usize, (f32, f32)>,
    pub(crate) page_render_widths: BTreeMap<usize, u32>,
    pub(crate) page_layouts: BTreeMap<usize, Arc<pdf_layout::PageTextLayout>>,
    pub(crate) page_layout_failures: BTreeSet<usize>,
    pub(crate) citation: Option<jump::Citation>,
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
    opening_image: Option<animation::Job>,
    frame_job: Option<FrameJob>,
    pub(crate) motion: fn() -> bool,
    pub(crate) generation: u64,
    pub(crate) opening_media: Option<media::Playback>,
    pub(crate) media_muted: bool,
    pub(crate) timeline_hover: bool,
    pub(crate) scrub_at: Option<u64>,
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
    pub(crate) fn new(paths: impl IntoIterator<Item = PathBuf>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let (_, palette) = watch_component_theme(cx, |s, _, palette, cx| s.set_palette(palette, cx));
        let wallpaper_source = crowbar_ui::watch_user_wallpaper(cx, |viewer, source, cx| {
            viewer.wallpaper_source = source;
            cx.notify();
        });
        let chosen = palette;
        let palette = fitted_palette(chosen, w.viewport_size().width);
        if palette != chosen {
            crowbar_ui::sync_component_theme(palette, cx);
        }
        let mut s = Self {
            fill: Default::default(),
            wallpaper_source,
            focus: cx.focus_handle(),
            slider_focus: cx.focus_handle(),
            window_controls_focus: crowbar_ui::WindowControlFocus::new(cx),
            field: cx.new(|cx| InputState::new(w, cx)),
            text_field: cx.new(|cx| TextareaState::new(w, cx)),
            window: w.window_handle(),
            palette,
            chosen,
            path: None,
            collection: Collection::default(),
            grid: grid::Grid::default(),
            previous: None,
            watch: None,
            target: None,
            trash: trash::Trash::default(),
            document: None,
            raster: None,
            details: detail::Details::default(),
            output_job: animation::Job::default(),
            lightbox: None,
            held: None,
            markup: None,
            trim: None,
            menu: None,
            opening_trim: false,
            refocus: false,
            retired: Vec::new(),
            pages: BTreeMap::new(),
            page_sizes: BTreeMap::new(),
            page_render_widths: BTreeMap::new(),
            page_layouts: BTreeMap::new(),
            page_layout_failures: BTreeSet::new(),
            citation: None,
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
            pending_reload: false,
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
            opening_image: None,
            frame_job: None,
            motion: animation::saved_motion,
            generation: 0,
            opening_media: None,
            media_muted: false,
            timeline_hover: false,
            scrub_at: None,
            pdf_busy: false,
            viewport: w.viewport_size(),
            window_scale_factor: w.scale_factor(),
            _bounds: cx.observe_window_bounds(w, |s, w, cx| {
                let (old_pane_w, _) = s.pdf_pane_size();
                let center_norm = view_model::horizontal_center_norm(s.pdf_page_placement(s.page), old_pane_w);
                s.viewport = w.viewport_size();
                s.fit_palette(cx);
                if let Some(session) = &mut s.lightbox {
                    session.clamp_pan(s.viewport, s.palette);
                }
                s.window_scale_factor = w.scale_factor();
                s.sync_fullscreen(w, cx);
                s.fit_pdf_panels(s.outline.focus.is_focused(w));
                if s.grid.visible {
                    s.reveal_tile();
                }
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
        cx.on_release(|s, _| s.cancel_pdf()).detach();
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
        crowbar_ui::spelling::close_menu_on_shortcuts(OpenMenu, cx);
        s.focus.focus(w, cx);
        cx.observe_self(|s, cx| {
            if s.pending_reload && s.can_change_file() {
                s.reload_current(cx);
            }
        })
        .detach();
        let paths = paths.into_iter().collect::<Vec<_>>();
        if !paths.is_empty() {
            s.open_paths(paths, cx);
        }
        s
    }

    pub(crate) fn has_collection(&self) -> bool {
        self.collection.folder.is_some() || !self.collection.paths.is_empty() || self.trash.can_undo()
    }

    fn reset_tiles(&mut self) {
        self.retired.extend(self.grid.reset());
    }

    fn reveal_tile(&self) {
        self.grid.reveal(self.collection.selected, self.viewport.width);
    }
    fn show_grid(&mut self) {
        self.reset_tiles();
        self.grid.show();
        self.collection.selected = self.collection.current.unwrap_or(self.collection.selected);
        self.reveal_tile();
    }
    fn hide_grid(&mut self) {
        self.grid.visible = false;
        self.reset_tiles();
    }
    pub(crate) fn can_change_file(&self) -> bool {
        !self.busy
            && !self.sheet
            && self.prompt.is_none()
            && self.markup.is_none()
            && self.trim.is_none()
            && self.lightbox.is_none()
            && !self.fill.protects_document()
    }

    pub(crate) fn retire_image(&mut self, image: Arc<RenderImage>) {
        let shared = self
            .raster
            .iter()
            .chain(self.pages.values())
            .chain(self.held.iter().chain(&self.previous).map(|item| &item.raster))
            .any(|raster| Arc::ptr_eq(&raster.image, &image))
            || self
                .lightbox
                .as_ref()
                .is_some_and(|session| session.contains_image(&image))
            || self
                .markup
                .as_ref()
                .is_some_and(|markup| Arc::ptr_eq(&markup.preview, &image));
        if !shared {
            self.retired.push(image);
        }
    }

    pub(crate) fn dismiss_previous(&mut self) {
        if let Some(previous) = self.previous.take() {
            self.retire_image(previous.raster.image);
        }
    }

    fn open_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.open_at(paths, Location::Start, cx);
    }

    pub(crate) fn open_at(&mut self, paths: Vec<PathBuf>, location: Location, cx: &mut Context<Self>) {
        self.load(Request::Open(paths, location), cx);
    }

    pub(crate) fn can_step_file(&self, forward: bool) -> bool {
        self.collection.neighbor(forward).is_some()
    }

    pub(crate) fn step_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.collection.neighbor(forward) {
            let mut collection = self.collection.clone();
            collection.advance(index);
            self.load(Request::Select(collection, String::new()), cx);
        }
    }

    fn open_tile(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy || index >= self.collection.paths.len() {
            return;
        }
        self.collection.selected = index;
        if self.collection.current == Some(index) && self.document.is_some() {
            self.hide_grid();
            cx.notify();
            return;
        }
        let mut collection = self.collection.clone();
        collection.select(index);
        self.load(Request::Select(collection, String::new()), cx);
    }

    fn open_after_mutation(&mut self, status: String, cx: &mut Context<Self>) {
        self.clear_document();
        if self.collection.current.is_some() {
            self.load(Request::Select(self.collection.clone(), status), cx);
        } else {
            self.status = status;
            self.show_grid();
        }
    }

    /// Shows `path`, which took the open file's place, and says `status`.
    pub(crate) fn open_in_place(&mut self, path: PathBuf, status: String, cx: &mut Context<Self>) {
        let Some(current) = self.collection.current else { return };
        let mut collection = self.collection.clone();
        if let Some(place) = Arc::make_mut(&mut collection.paths).get_mut(current) {
            *place = path;
        }
        self.load(Request::Select(collection, status), cx);
    }

    /// Where the Trash is that a file of the person's goes to.
    pub(crate) fn trash_folder(&self) -> Result<PathBuf, String> {
        self.trash.root.clone()
    }

    pub(crate) fn reload_current(&mut self, cx: &mut Context<Self>) {
        if self.document.is_none() {
            return;
        }
        self.pending_reload = !self.can_change_file();
        if self.pending_reload {
            return;
        }
        self.load(
            Request::Reload(self.collection.clone(), self.page, self.view.quarter_turns),
            cx,
        );
    }

    fn load(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.busy || (!matches!(request, Request::Open(..)) && !self.can_change_file()) {
            return;
        }
        self.busy = true;
        let reload = matches!(request, Request::Reload(..));
        let requested_page = self.page;
        let start = match &request {
            Request::Open(_, Location::Time(ms)) => Some(*ms),
            _ => None,
        };
        let fresh = matches!(request, Request::Open(..));
        self.opening_trim = matches!(request, Request::Open(_, Location::Trim));
        if !reload {
            self.status = "Opening…".into();
        }
        let width = if reload {
            self.pdf_layout().0
        } else {
            let chrome = self.layers().chrome_shown();
            view_model::pdf_layout(
                f32::from(self.viewport.width),
                1.,
                self.thumbnails && chrome,
                self.outline_open && chrome,
                self.text && chrome,
            )
            .0
        };
        let scale_factor = self.window_scale_factor;
        let motion = self.motion;
        let job = animation::Job::default();
        let cancelled = job.token();
        self.opening_image = Some(job);
        let task = cx
            .background_executor()
            .spawn(async move { request.run_until(width, scale_factor, motion, cancelled) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.opening_image = None;
                s.busy = false;
                cx.notify();
                match result {
                    Err(e) => s.report(format!("Could not open this location. {e}"), cx),
                    Ok(Outcome::Folder(collection)) => {
                        s.clear_document();
                        s.collection = collection;
                        s.trash.clear();
                        s.status.clear();
                        s.show_grid();
                    }
                    Ok(Outcome::Media(collection, path, status, watch)) => {
                        let autoplay = !fresh
                            && !s.grid.visible
                            && matches!(&s.document, Some(Document::Media(media)) if media.advancing());
                        media_view::open(
                            s,
                            path,
                            autoplay,
                            start,
                            move |s, result, cx| {
                                if let Err(error) = result {
                                    s.open_failed(collection, error, &status, reload, fresh, cx);
                                    return;
                                }
                                if fresh {
                                    s.trash.clear();
                                }
                                if !reload {
                                    s.hide_grid();
                                }
                                s.collection = collection;
                                s.watch = watch.map(|watch| watch.listen(s.generation, cx));
                                if !reload && status.is_empty() {
                                    s.flash_position(cx);
                                }
                                s.report(status, cx);
                            },
                            cx,
                        );
                    }
                    Ok(Outcome::Document(collection, Err(error), status)) => {
                        s.open_failed(collection, error, &status, reload, fresh, cx);
                    }
                    Ok(Outcome::Document(_, Ok(_), _))
                        if reload && (requested_page != s.page || !s.can_change_file()) =>
                    {
                        s.reload_current(cx);
                    }
                    Ok(Outcome::Document(collection, Ok(loaded), status)) => {
                        if fresh {
                            s.trash.clear();
                        }
                        if !reload {
                            s.hide_grid();
                            s.collection = collection;
                        }
                        s.install(*loaded, reload, cx);
                        let message = if s.watch.is_none() {
                            format!("{status} Automatic reload unavailable.").trim().into()
                        } else {
                            status
                        };
                        s.report(message, cx);
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn open_failed(
        &mut self,
        collection: Collection,
        error: String,
        status: &str,
        reload: bool,
        fresh: bool,
        cx: &mut Context<Self>,
    ) {
        let message = if reload {
            format!("Could not reload. {error}")
        } else {
            format!("{status} Could not open this file. {error}").trim().into()
        };
        if !reload && !fresh && matches!(self.document, Some(Document::Media(_))) {
            self.clear_document();
            self.collection.current = None;
        }
        self.report(message, cx);
        if self.document.is_none() && !self.grid.visible {
            if !fresh || !self.has_collection() {
                self.collection = collection;
                self.collection.current = None;
            }
            self.show_grid();
        } else if !reload && !fresh && !self.grid.visible {
            self.show_grid();
            self.collection.selected = collection.selected;
            self.reveal_tile();
        }
    }

    fn install(&mut self, loaded: Loaded, reload: bool, cx: &mut Context<Self>) {
        if reload && loaded.target.is_some() && self.target == loaded.target {
            return;
        }
        let pending_reload = reload && self.pending_reload;
        let view = self.view;
        let scale = self.scale;
        let image_scroll = self.image_scroll.clone();
        let scroll = self.scroll.clone();
        let scroll_x = self.pdf_scroll_x;
        let page = self.page;
        let previous = if reload {
            self.raster
                .take()
                .or_else(|| self.pages.remove(&self.page))
                .and_then(|raster| lightbox::Item::snapshot(self, raster))
        } else {
            None
        };
        self.clear_document();
        self.pending_reload = pending_reload;
        self.previous = previous;
        self.target = loaded.target;
        self.path = self.collection.current.map(|i| self.collection.paths[i].clone());
        let pdf = matches!(loaded.document, Document::Pdf(_));
        self.page = loaded.page;
        if let Some(initial) = loaded.pdf {
            self.pages.insert(self.page, loaded.raster);
            self.page_sizes.insert(self.page, initial.size);
            self.page_render_widths.insert(self.page, initial.width);
            if let Some(layout) = initial.layout {
                self.page_layouts.insert(self.page, layout);
            } else {
                self.page_layout_failures.insert(self.page);
            }
        } else {
            self.playback = loaded.playback;
            self.raster = Some(loaded.raster);
        }
        self.document = Some(loaded.document);
        self.fetch_outline(cx);
        if reload {
            self.view = view;
            self.scale = scale;
            self.image_scroll = image_scroll;
            if pdf {
                self.pdf_scroll_x = scroll_x;
                self.clamp_pdf_scroll_x();
                if self.page == page {
                    self.scroll = scroll;
                } else {
                    self.scroll_pdf_to_page();
                }
                self.thumbnail_top = self.page;
                self.thumbnail_scroll
                    .scroll_to_item_strict(self.page, ScrollStrategy::Top);
            }
            self.reset_tiles();
        }
        self.fit_image();
        if pdf && !reload && self.page > 0 {
            self.scroll_pdf_to_page();
            self.thumbnail_top = self.page;
            self.thumbnail_scroll
                .scroll_to_item_strict(self.page, ScrollStrategy::Top);
        }
        self.page_text = loaded.text;
        self.text_page = Some(self.page);
        self.update_text_field(cx);
        if let Some(watch) = loaded.watch {
            self.watch = Some(watch.listen(self.generation, cx));
        }
        eprintln!("VIEWER loaded kind={}", if pdf { "pdf" } else { "image" });
        if !pdf && !reload {
            self.flash_position(cx);
        }
        self.fetch_pages(cx);
        self.fetch_tiles(cx);
        self.fetch_thumbnails(cx);
        self.schedule_frame(cx);
    }

    pub(crate) fn replace_document(&mut self, path: PathBuf, target: FileTarget) {
        self.clear_document();
        self.path = Some(path);
        self.target = Some(target);
    }

    pub(crate) fn playback_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.clear_document();
        self.collection.current = None;
        self.report(error, cx);
    }

    fn cancel_pdf(&self) {
        if let Some(Document::Pdf(doc)) = &self.document {
            doc.cancel();
        }
    }

    fn clear_document(&mut self) {
        self.cancel_pdf();
        self.citation = None;
        self.generation += 1;
        self.pending_reload = false;
        self.trim = None;
        self.menu = None;
        self.fill.clear(&mut self.retired);
        self.prompt = None;
        self.path = None;
        self.watch = None;
        self.target = None;
        self.dismiss_previous();
        self.drag = None;
        self.pinch = quiet::Pinch::default();
        self.timeline_hover = false;
        self.scrub_at = None;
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
        if let Some(Document::Media(media)) = self.document.take() {
            media.retire(&mut self.retired);
        }
        self.page_sizes.clear();
        self.page_render_widths.clear();
        self.page_layouts.clear();
        self.page_layout_failures.clear();
        self.page_selection = None;
        self.playback = None;
        self.frame_job = None;
        self.page_failures.clear();
        if let Some(raster) = self.raster.take() {
            self.retire_image(raster.image);
        }
        for (_, raster) in std::mem::take(&mut self.pages) {
            self.retire_image(raster.image);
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
        let request = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open".into()),
        });
        self.busy = true;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let answer = request.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                match answer {
                    Ok(Ok(Some(paths))) if !paths.is_empty() && paths.iter().all(|p| p.is_absolute()) => {
                        s.focus.focus(w, cx);
                        s.open_paths(paths, cx);
                    }
                    Ok(Ok(None)) => (),
                    _ => s.report("Could not choose files. Try again or open them from Files.", cx),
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
                                    s.retire_image(old.image);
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
                    let evicted = s.pages.extract_if(.., |i, _| !keep.contains(i)).collect::<Vec<_>>();
                    for (_, page) in evicted {
                        s.retire_image(page.image);
                    }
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
            if !pdf_document::needs_viewport_tiles(size, placement.page_w, self.window_scale_factor) {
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
        let page = (self.text_page == Some(self.page) && text.trim().is_empty()).then(|| self.focus.clone());
        // Async completions run with the window unborrowed in App, so window.update succeeds cleanly.
        let _ = self.window.update(cx, |_, w, cx| {
            if let Some(page) = page
                && gpui::Focusable::focus_handle(field.read(cx), cx).is_focused(w)
            {
                page.focus(w, cx);
            }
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
                    self.report(error, cx);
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
            self.citation = None;
            self.fill.leave_page();
            self.dismiss_previous();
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
            self.citation = None;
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
            Some(Document::Image(..)) => self.collection.position(),
            Some(Document::Media(_)) | None => None,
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
            self.step_file(forward, cx);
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
            Some(Document::Image(..)) => self.step_file(forward, cx),
            Some(Document::Media(media)) => media_view::control(self, media.step(forward), cx),
            None => {}
        }
    }
    pub(crate) fn rotate(&mut self, clockwise: bool, cx: &mut Context<Self>) {
        if self.busy || !matches!(self.document, Some(Document::Image(..))) {
            return;
        }
        self.dismiss_previous();
        if clockwise {
            self.view.rotate_clockwise();
        } else {
            self.view.rotate_counterclockwise();
        }
        self.busy = true;
        self.present_frame(true, cx);
    }

    fn present_frame(&mut self, rotating: bool, cx: &mut Context<Self>) {
        let Some(Document::Image(loaded, _)) = &self.document else {
            return;
        };
        if let Some(active) = &mut self.frame_job {
            active.work.cancel();
            active.rotating |= rotating;
            return;
        }
        let loaded = loaded.clone();
        let target = self
            .playback
            .map_or(animation::Target::Index(0), animation::Playback::target);
        let revision = self.playback.map(animation::Playback::frame_revision);
        let turns = self.view.quarter_turns;
        let generation = self.generation;
        let work = animation::Job::default();
        let cancelled = work.token();
        self.frame_job = Some(FrameJob { work, rotating });
        let task = cx.background_executor().spawn(async move {
            let loaded = loaded.at_frame(target, cancelled.clone())?;
            let frame = loaded.animation.as_ref().map_or(0, |animation| animation.index);
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return Err("Animation reading was cancelled.".to_owned());
            }
            let raster = Raster::photo(&loaded, frame, turns).ok_or("Invalid image raster.")?;
            Ok((loaded, raster))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.generation {
                    return;
                }
                let Some(job) = s.frame_job.take() else { return };
                if job.work.cancelled() {
                    if job.rotating || s.playback.is_some_and(animation::Playback::pending) {
                        s.present_frame(job.rotating, cx);
                    } else {
                        s.schedule_frame(cx);
                    }
                    return;
                }
                if rotating {
                    s.busy = false;
                    s.fit_image();
                }
                if revision != s.playback.map(animation::Playback::frame_revision) || turns != s.view.quarter_turns {
                    cx.notify();
                    return;
                }
                match result {
                    Ok((loaded, raster)) => {
                        if let (Some(playback), Some(animation)) = (&mut s.playback, &loaded.animation) {
                            let stepped = matches!(playback.target(), animation::Target::Step(_));
                            playback.show(animation);
                            if stepped {
                                let status = playback.position(playback.displayed());
                                s.flash(format!("Frame {status}"), cx);
                            }
                        }
                        if let Some(Document::Image(current, _)) = &mut s.document {
                            *current = loaded;
                        }
                        if let Some(old) = s.raster.replace(raster) {
                            s.retire_image(old.image);
                        }
                        s.schedule_frame(cx);
                    }
                    Err(error) => {
                        if let Some(playback) = &mut s.playback {
                            playback.freeze();
                        }
                        s.report(error, cx);
                    }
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

    pub(crate) fn point_at_page(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.page != page {
            self.clear_panel_selection(cx);
            self.set_current_page(page);
            self.fetch_pages(cx);
            cx.notify();
        }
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

    pub(crate) fn has_selection(&self, cx: &gpui::App) -> bool {
        self.page_text_range().is_some() || self.panel_selection(cx).is_some()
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
        let (Some(playback), Some(Document::Image(loaded, _))) = (self.playback, &self.document) else {
            return;
        };
        let Some(delay) = loaded
            .animation
            .as_ref()
            .filter(|animation| animation.index == playback.frame() && playback.playing() && self.frame_job.is_none())
            .map(|animation| animation.delay)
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
                format!("Paused · frame {}", playback.position(playback.frame()))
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
        if matches!(self.document, Some(Document::Media(_))) {
            media_view::frame(self, forward, cx);
            return;
        }
        let Some(playback) = &mut self.playback else {
            return;
        };
        playback.step(forward);
        let playback = *playback;
        if let animation::Target::Index(index) = playback.target() {
            self.flash(format!("Frame {}", playback.position(index)), cx);
        }
        self.present_frame(false, cx);
        cx.notify();
    }

    pub(crate) fn quote(&self, cx: &gpui::App) -> Result<crowbar_ui::quote::QuoteRequest, String> {
        if let Some(markup) = &self.markup {
            return Ok(markup.offer_request());
        }
        if let Some(session) = &self.lightbox {
            return session.request();
        }
        let page = match self.document {
            Some(Document::Pdf(_)) => Some(u32::try_from(self.page + 1).map_err(|_| "Invalid page number.")?),
            Some(Document::Image(..)) => None,
            Some(Document::Media(ref media)) => return media.request(self.path.as_deref()),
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

    pub(crate) fn retain_details(&mut self) {
        let images = if self.markup.is_some() || self.grid.visible {
            Vec::new()
        } else if let Some(session) = &self.lightbox {
            session.visible_images()
        } else {
            self.raster.iter().map(|r| r.image.id).collect()
        };
        self.details.retain(images, &mut self.retired);
    }

    pub(crate) fn picture_pixels(&self, raster: &Raster, cx: &Context<Self>) -> AnyElement {
        self.details.pixels(raster, cx)
    }

    pub(crate) fn visible_raster(&self) -> Option<&Raster> {
        if let Some(session) = &self.lightbox {
            return Some(&session.selected().raster);
        }
        match self.document.as_ref()? {
            Document::Pdf(_) => self.pages.get(&self.page),
            Document::Image(..) => self.raster.as_ref(),
            Document::Media(_) => None,
        }
    }

    pub(crate) fn output_raster(&self) -> Option<Raster> {
        let mut raster = self.visible_raster()?.clone();
        if self.lightbox.is_none()
            && let Some(Document::Pdf(doc)) = &self.document
            && let Some(&points) = self.page_sizes.get(&self.page)
        {
            let width = self.pdf_page_placement(self.page).page_w;
            let scale = self.window_scale_factor;
            if pdf_document::needs_viewport_tiles(points, width, scale) {
                let dpi = pdf_document::viewport_dpi(points, width, scale);
                let size = pdf_document::page_pixel_size(points, dpi);
                if (size.0 > raster.width || size.1 > raster.height)
                    && size.0.max(size.1) <= pdf_document::MAX_VIRTUAL_EDGE
                {
                    raster.original = Some(large_image::Original::page(doc.clone(), self.page, dpi, size));
                }
            }
        }
        Some(raster)
    }

    pub(crate) fn displayed_photo(&self) -> Option<(Arc<LoadedImage>, usize, u8)> {
        let Some(Document::Image(image, ..)) = &self.document else {
            return None;
        };
        let frame = self.playback.map_or(0, animation::Playback::displayed);
        Some((image.clone(), frame, self.view.quarter_turns))
    }

    pub(crate) fn copy(&mut self, cx: &mut Context<Self>) {
        if matches!(self.document, Some(Document::Media(_))) {
            media_view::capture(self, None, cx);
            return;
        }
        if matches!(self.document, Some(Document::Pdf(_))) {
            let selected = self.selected_page_text().or_else(|| {
                self.panel_selection(cx)
                    .map(|(text, range)| text.slice(range).to_string())
            });
            if let Some(selected) = selected {
                cx.write_to_clipboard(ClipboardItem::new_string(selected));
                self.report("Selection copied.", cx);
                cx.notify();
            }
            return;
        }
        if self.busy {
            return;
        }
        let Some(raster) = self.visible_raster().cloned() else {
            return;
        };
        self.busy = true;
        let cancelled = self.output_job.token();
        let write = cx.clipboard_writer();
        let task = cx
            .background_executor()
            .spawn(async move { raster.clipboard(&cancelled) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(bytes) => s.report(copy_png(write, bytes, "Image copied."), cx),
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
            f32::from(crowbar_ui::titlebar_height(self.palette) + self.palette.grow(FOOTER_HEIGHT))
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
                    self.palette.grow(fill_sign::TOOLBAR_HEIGHT).into()
                } else {
                    0.
                },
            if chrome && !self.matches.is_empty() {
                self.palette.grow(view_model::MATCH_ROW_HEIGHT).into()
            } else {
                0.
            },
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
        self.view.zoom_by(target.max(0.01) / self.view.zoom);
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
        self.flash(self.view.percentage(), cx);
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
        let minimum = if let Some(Document::Image(photo, _)) = &self.document {
            let (w, h) = photo.dimensions();
            (100. / w.max(h) as f32).min(0.01)
        } else {
            0.01
        };
        self.view.zoom_by(target.max(minimum) / before);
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
                axis(bounds.size.width, raster.dimensions().0, pointer.x, offset.x),
                axis(bounds.size.height, raster.dimensions().1, pointer.y, offset.y),
            ));
        }
        self.refresh_pdf_layout(cx);
        self.flash(self.view.percentage(), cx);
        cx.notify();
    }
    pub(crate) fn set_palette(&mut self, palette: UiPalette, cx: &mut Context<Self>) {
        self.chosen = palette;
        self.fit_palette(cx);
        crowbar_ui::sync_component_theme(self.palette, cx);
        cx.notify();
    }
    fn fit_palette(&mut self, cx: &mut Context<Self>) {
        let before = self.palette;
        self.palette = fitted_palette(self.chosen, self.viewport.width);
        if self.palette == before {
            return;
        }
        crowbar_ui::sync_component_theme(self.palette, cx);
        if before.text_size() != self.palette.text_size()
            || before.grow(FOOTER_HEIGHT) != self.palette.grow(FOOTER_HEIGHT)
        {
            if let Some(session) = &mut self.lightbox {
                session.clamp_pan(self.viewport, self.palette);
            }
            self.fit_image();
            self.refresh_pdf_layout(cx);
        }
    }
    pub(crate) fn fit_image(&mut self) {
        let Some(Document::Image(image, _)) = &self.document else {
            return;
        };
        if self.scale == ImageScale::Manual {
            return;
        }
        let chrome = self.layers().chrome_shown();
        let inspector = if chrome && self.inspector { INSPECTOR_WIDTH } else { 0. };
        let bars = if chrome {
            f32::from(crowbar_ui::titlebar_height(self.palette) + self.palette.grow(FOOTER_HEIGHT))
        } else {
            0.
        };
        let width = f32::from(self.viewport.width) - inspector - 2. * CANVAS_PADDING;
        let height = f32::from(self.viewport.height) - bars - 2. * CANVAS_PADDING;
        self.view.fit(image.dimensions(), (width, height));
        if self.scale == ImageScale::ShrinkToFit {
            self.view.zoom = self.view.zoom.min(1.);
        }
        self.image_scroll.set_offset(Point::default());
    }
    pub(crate) fn wallpaper(&mut self, target: WallpaperTarget, restore: bool, cx: &mut Context<Self>) {
        if matches!(self.document, Some(Document::Media(_))) && !restore {
            if let Some(shown) = self.wallpaper_source {
                media_view::capture(self, Some((target, shown)), cx);
            }
            return;
        }
        let Some(shown) = self.wallpaper_source else {
            return;
        };
        if self.busy || self.prompt.is_some() || (restore && !wallpaper::is_followable(target, shown)) {
            return;
        }
        let photo = match &self.document {
            Some(Document::Image(..)) if !restore => self.displayed_photo(),
            Some(Document::Image(..) | Document::Media(_)) if restore => None,
            _ => return,
        };
        self.busy = true;
        let (working, done) = match (target, restore) {
            (WallpaperTarget::Desktop, true) => ("Following theme wallpaper…", "Following theme wallpaper."),
            (WallpaperTarget::Desktop, false) => ("Saving wallpaper…", "Picture pinned across themes."),
            (WallpaperTarget::Lock, true) => ("Following desktop wallpaper…", "Following desktop wallpaper."),
            (WallpaperTarget::Lock, false) => ("Saving lock screen…", "Pinned to the lock screen."),
        };
        self.status = working.into();
        let cancelled = self.output_job.token();
        let task = cx.background_executor().spawn(async move {
            let pixels = photo
                .as_ref()
                .map(|(image, frame, turns)| wallpaper::Photo::Image(image, *frame, *turns));
            wallpaper::change(target, shown, pixels, &cancelled)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                let message = match result {
                    Ok(()) => {
                        let place = match target {
                            WallpaperTarget::Desktop => "wallpaper",
                            WallpaperTarget::Lock => "lock-screen",
                        };
                        eprintln!("VIEWER {place}={}", if restore { "restored" } else { "saved" });
                        done.into()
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
        if !message.is_empty() && !(self.layers().chrome_shown() && self.has_roomy_footer()) {
            self.show_hud_for(message.clone(), quiet::reading_time(&message), cx);
        }
        self.status = message;
    }

    pub(crate) fn has_roomy_footer(&self) -> bool {
        self.viewport.width >= self.palette.grow(ROOMY_FOOTER_WIDTH)
    }

    fn flash_position(&mut self, cx: &mut Context<Self>) {
        if let Some((index, count)) = self.collection.position() {
            self.flash(format!("{} / {count}", index + 1), cx);
        }
    }

    pub(crate) fn flash(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        if !self.layers().chrome_shown() {
            self.show_hud(message.into(), cx);
        }
    }

    fn show_hud(&mut self, message: String, cx: &mut Context<Self>) {
        self.show_hud_for(message, quiet::HUD_DURATION, cx);
    }

    fn show_hud_for(&mut self, message: String, duration: std::time::Duration, cx: &mut Context<Self>) {
        let serial = self.hud.show(message);
        let timer = cx.background_executor().timer(duration);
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
        if !self.sheet && self.prompt.is_none() && self.markup.is_none() && self.trim.is_none() {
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
            Panel::Timeline => matches!(self.document, Some(Document::Media(_))),
            Panel::Inspector => matches!(self.document, Some(Document::Image(..) | Document::Media(_))),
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
            Panel::Timeline => {
                if self.slider_focus.is_focused(w) {
                    self.focus.focus(w, cx);
                } else {
                    self.slider_focus.focus(w, cx);
                }
            }
            Panel::Inspector => {
                self.inspector = reveal || !self.inspector;
                media_view::previews(self, cx);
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
        if matches!(panel, Panel::Text | Panel::Outline | Panel::Thumbnails) {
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
        if self.busy || self.prompt.is_some() {
            return;
        }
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
            Some(Document::Media(media)) if !self.collection.is_playlist() => {
                if let Some(command) = media.boundary(last) {
                    media_view::control(self, command, cx);
                }
            }
            Some(Document::Image(..) | Document::Media(_)) => {
                if let Some(index) = self.collection.end(last)
                    && Some(index) != self.collection.current
                {
                    let mut collection = self.collection.clone();
                    collection.advance(index);
                    self.load(Request::Select(collection, String::new()), cx);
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
        .h(self.palette.grow(32.))
        .rounded(px(7.))
        .px(px(8.))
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

pub(crate) fn copy_png(
    write: impl FnOnce(ClipboardItem) -> bool,
    bytes: Vec<u8>,
    success: &'static str,
) -> &'static str {
    if write(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, bytes))) {
        success
    } else {
        "Clipboard unavailable. Try copying again."
    }
}

pub(crate) fn is_pdf(path: &Path) -> bool {
    path.extension().is_some_and(|s| s.eq_ignore_ascii_case("pdf")) || crate::pdf_document::has_pdf_header(path)
}
