// SPDX-License-Identifier: MIT

use crate::{app::*, media_worker};
use crowbar_fs::FileTarget;
use gpui::{Role, UniformListDecoration, WeakEntity};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

const SIZES: [usize; 5] = [112, 144, 184, 240, 304];
const MAX_TILES: usize = 192;
const PREVIEW: u32 = 224;

pub(crate) struct Grid {
    pub(crate) visible: bool,
    size: usize,
    scroll: UniformListScrollHandle,
    cache: view_model::PageCache<Tile>,
    visible_items: Range<usize>,
    cancelled: Arc<AtomicBool>,
    hover: Option<Hover>,
    decoding: bool,
}

struct Hover {
    index: usize,
    fraction: f32,
    cancelled: Arc<AtomicBool>,
    frames: Option<Vec<Raster>>,
}

impl Hover {
    fn frame(&self) -> Option<&Raster> {
        let frames = self.frames.as_ref()?;
        let i = (self.fraction * frames.len() as f32) as usize;
        frames.get(i.min(frames.len().saturating_sub(1)))
    }
}

impl Drop for Hover {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

fn hover_frames(target: &FileTarget, cancelled: &AtomicBool) -> Option<Vec<Raster>> {
    target.verify().ok()?;
    let source = media_worker::Source::open(target.path(), cancelled).ok()?;
    let frames = source.strip(cancelled).ok()?;
    target.verify().ok()?;
    frames
        .into_iter()
        .map(|(_, frame)| Raster::new(frame.width(), frame.height(), frame.into_raw()))
        .collect()
}

struct Tile {
    target: FileTarget,
    raster: Option<Raster>,
}

impl Tile {
    fn load(path: &Path, cancelled: &Arc<AtomicBool>) -> Option<Self> {
        let target = FileTarget::inspect(path).ok().filter(FileTarget::exists)?;
        let raster = preview(path, cancelled);
        target.verify().ok()?;
        Some(Self { target, raster })
    }
}

impl Grid {
    pub(super) fn target(&self, index: usize) -> Option<&FileTarget> {
        self.cache.entries().get(&index).map(|t| &t.target)
    }

    pub(super) fn columns(&self, width: Pixels) -> usize {
        ((f32::from(width) as usize).saturating_sub(24) / SIZES[self.size]).max(1)
    }

    pub(in crate::app) fn reset(&mut self) -> impl Iterator<Item = Arc<RenderImage>> + use<> {
        self.cancelled.store(true, Ordering::Release);
        self.cancelled = Arc::default();
        self.visible_items = 0..0;
        let frames = self.clear_hover();
        self.cache
            .reset()
            .into_iter()
            .filter_map(|t| t.raster.map(|r| r.image))
            .chain(frames)
    }

    fn clear_hover(&mut self) -> impl Iterator<Item = Arc<RenderImage>> + use<> {
        self.hover
            .take()
            .and_then(|mut hover| hover.frames.take())
            .into_iter()
            .flatten()
            .map(|r| r.image)
    }

    pub(in crate::app) fn reveal(&self, index: usize, width: Pixels) {
        self.scroll
            .scroll_to_item(index / self.columns(width), ScrollStrategy::Nearest);
    }

    pub(in crate::app) fn show(&mut self) {
        self.visible = true;
        self.scroll = UniformListScrollHandle::new();
    }
}

impl Drop for Grid {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            visible: false,
            size: 2,
            scroll: UniformListScrollHandle::new(),
            cache: view_model::PageCache::new(),
            visible_items: 0..0,
            cancelled: Arc::default(),
            hover: None,
            decoding: false,
        }
    }
}

fn tile_window(rows: Range<usize>, columns: usize, count: usize, selected: usize) -> Range<usize> {
    let first = rows.start.saturating_mul(columns).min(count);
    let end = rows.end.saturating_mul(columns).min(count);
    let start = if (first..end).contains(&selected) {
        selected
            .saturating_sub(MAX_TILES / 2)
            .min(end.saturating_sub(MAX_TILES))
            .max(first)
    } else {
        first
    };
    start..end.min(start.saturating_add(MAX_TILES))
}

struct TileWindow {
    viewer: WeakEntity<Viewer>,
    columns: usize,
    count: usize,
    selected: usize,
}

impl UniformListDecoration for TileWindow {
    fn compute(
        &self,
        rows: Range<usize>,
        _: Bounds<Pixels>,
        _: Point<Pixels>,
        _: Pixels,
        _: usize,
        _: &mut Window,
        cx: &mut gpui::App,
    ) -> AnyElement {
        let items = tile_window(rows, self.columns, self.count, self.selected);
        let viewer = self.viewer.clone();
        cx.defer(move |cx| {
            let _ = viewer.update(cx, |s, cx| {
                if s.grid.visible && items != s.grid.visible_items && items.end <= s.collection.paths.len() {
                    if s.grid.hover.as_ref().is_some_and(|hover| !items.contains(&hover.index)) {
                        s.retired.extend(s.grid.clear_hover());
                        cx.notify();
                    }
                    s.grid.visible_items = items.clone();
                    for old in s.grid.cache.set_window(items.clone(), items) {
                        if let Some(raster) = old.raster {
                            cx.drop_image(raster.image, None);
                        }
                    }
                    s.fetch_grid_tiles(cx);
                }
            });
        });
        div().into_any_element()
    }
}

fn preview(path: &Path, cancelled: &Arc<AtomicBool>) -> Option<Raster> {
    match browser::kind(path) {
        browser::Kind::Video => {
            let source = media_worker::Source::open(path, cancelled).ok()?;
            let image = source.thumbnail(PREVIEW, cancelled).ok()?;
            return Raster::new(image.width(), image.height(), image.into_raw());
        }
        browser::Kind::Audio => return None,
        _ => {}
    }
    let (width, height, rgba) = if is_pdf(path) {
        let page = PdfDocument::open_until(path, cancelled.clone())
            .ok()?
            .render_page(0, PREVIEW)
            .ok()?;
        (page.width, page.height, page.rgba)
    } else {
        let image = image_document::load_image_until(path, cancelled.clone()).ok()?;
        (image.width, image.height, image.rgba)
    };
    let image = image::RgbaImage::from_raw(width, height, rgba)?;
    let small = image::DynamicImage::ImageRgba8(image)
        .thumbnail(PREVIEW, PREVIEW)
        .into_rgba8();
    Raster::new(small.width(), small.height(), small.into_raw())
}

impl Viewer {
    fn hover_tile(&mut self, index: usize, fraction: f32, cx: &mut Context<Self>) {
        if !self.grid.visible || !self.grid.visible_items.contains(&index) {
            return;
        }
        if let Some(hover) = &mut self.grid.hover
            && hover.index == index
        {
            let before = hover.frame().map(|f| f.image.clone());
            hover.fraction = fraction;
            if let (Some(old), Some(new)) = (before, hover.frame())
                && !Arc::ptr_eq(&old, &new.image)
            {
                cx.notify();
            }
            return;
        }
        self.retired.extend(self.grid.clear_hover());
        self.grid.hover = Some(Hover {
            index,
            fraction,
            cancelled: Arc::default(),
            frames: None,
        });
        self.fetch_hover(cx);
        cx.notify();
    }

    fn fetch_hover(&mut self, cx: &mut Context<Self>) {
        let Some(hover) = &self.grid.hover else { return };
        if self.grid.decoding || hover.frames.is_some() {
            return;
        }
        let index = hover.index;
        let Some(target) = self.grid.target(index).cloned() else {
            return;
        };
        let cancelled = hover.cancelled.clone();
        self.grid.decoding = true;
        let task = cx.background_executor().spawn(async move {
            let frames = hover_frames(&target, &cancelled).unwrap_or_default();
            (target, cancelled, frames)
        });
        cx.spawn(async move |this, cx| {
            let (target, cancelled, frames) = task.await;
            let _ = this.update(cx, |s, cx| {
                s.grid.decoding = false;
                if s.grid.visible
                    && s.grid.target(index) == Some(&target)
                    && let Some(hover) = &mut s.grid.hover
                    && Arc::ptr_eq(&cancelled, &hover.cancelled)
                {
                    hover.frames = Some(frames);
                    cx.notify();
                } else if cancelled.load(Ordering::Acquire) {
                    s.fetch_hover(cx);
                }
            });
        })
        .detach();
    }

    fn fetch_grid_tiles(&mut self, cx: &mut Context<Self>) {
        if !self.grid.visible {
            return;
        }
        let Some(batch) = self.grid.cache.request(3) else {
            return;
        };
        let paths = self.collection.paths.clone();
        let cancelled = self.grid.cancelled.clone();
        let task = cx.background_executor().spawn(async move {
            let results = batch
                .pages
                .iter()
                .take_while(|_| !cancelled.load(Ordering::Acquire))
                .map(|&i| (i, Tile::load(&paths[i], &cancelled)))
                .collect::<Vec<_>>();
            (batch, results)
        });
        cx.spawn(async move |this, cx| {
            let (batch, results) = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.grid.cache.finish(&batch) {
                    for (i, result) in results {
                        if let Some(tile) = result {
                            if let Some(old) = s.grid.cache.insert(i, tile).and_then(|t| t.raster) {
                                cx.drop_image(old.image, None);
                            }
                        } else {
                            s.grid.cache.fail(i);
                        }
                    }
                }
                s.fetch_grid_tiles(cx);
                s.fetch_hover(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn toggle_grid(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_file() || (!self.grid.visible && !self.has_collection()) {
            return;
        }
        if self.grid.visible {
            self.hide_grid();
        } else {
            self.show_grid();
        }
        self.focus.focus(w, cx);
        cx.notify();
    }

    fn resize_tiles(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.retired.extend(self.grid.clear_hover());
        self.grid.size = self.grid.size.saturating_add_signed(delta).min(SIZES.len() - 1);
        self.reveal_tile();
        cx.notify();
    }

    fn grid_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.collection.paths.is_empty() || event.keystroke.modifiers.modified() {
            return;
        }
        let cols = self.grid.columns(self.viewport.width);
        let index = self.collection.selected;
        let last = self.collection.paths.len() - 1;
        let rows = (f32::from(self.viewport.height) as usize).saturating_sub(80) / (SIZES[self.grid.size] + 16);
        self.collection.selected = match event.keystroke.key.as_str() {
            "left" => index.saturating_sub(1),
            "right" => (index + 1).min(last),
            "up" => index.saturating_sub(cols),
            "down" => (index + cols).min(last),
            "home" => 0,
            "end" => last,
            "pagedown" => (index + cols * rows.max(1)).min(last),
            "pageup" => index.saturating_sub(cols * rows.max(1)),
            "space" => {
                self.open_tile(index, cx);
                return;
            }
            _ => return,
        };
        self.reveal_tile();
        cx.stop_propagation();
        cx.notify();
    }

    fn tiles(&self, cx: &mut Context<Self>) -> AnyElement {
        let paths = self.collection.paths.clone();
        let count = paths.len();
        if count == 0 {
            let message = "No images, PDFs or media in this folder.";
            return div()
                .id("empty-grid")
                .role(Role::Status)
                .aria_label(message)
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(message)
                .into_any_element();
        }
        let columns = self.grid.columns(self.viewport.width);
        let width = SIZES[self.grid.size] as f32;
        let selected = self.collection.selected;
        let p = self.palette;
        let viewer = cx.weak_entity();
        let window = TileWindow {
            viewer: viewer.clone(),
            columns,
            count,
            selected,
        };
        let mut images = self
            .grid
            .cache
            .entries()
            .iter()
            .filter_map(|(&i, tile)| tile.raster.as_ref().map(|r| (i, r.image.clone())))
            .collect::<BTreeMap<_, _>>();
        if let Some(hover) = &self.grid.hover
            && let Some(frame) = hover.frame()
        {
            images.insert(hover.index, frame.image.clone());
        }
        let pending = self
            .grid
            .visible_items
            .clone()
            .filter(|&i| !self.grid.cache.failed(i) && self.grid.target(i).is_none())
            .collect::<std::collections::BTreeSet<_>>();
        uniform_list("viewer-tiles", count.div_ceil(columns), move |rows, _, _| {
            rows.map(|row| {
                let start = row * columns;
                div()
                    .h(px(width + 16.))
                    .flex()
                    .px(px(12.))
                    .children((start..(start + columns).min(count)).map(|i| {
                        let name = paths[i].file_name().unwrap_or_default().to_string_lossy().into_owned();
                        let viewer = viewer.clone();
                        let caption = if i == selected {
                            format!("✓ {name}")
                        } else {
                            name.clone()
                        };
                        let content = if let Some(image) = images.get(&i) {
                            render::preview_image(image.clone()).into_any_element()
                        } else {
                            let label = match browser::kind(&paths[i]) {
                                browser::Kind::Audio => "Audio",
                                browser::Kind::Video => "Video",
                                _ if pending.contains(&i) => "Loading…",
                                _ => "No preview",
                            };
                            div()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(rgb(p.muted))
                                .child(label)
                                .into_any_element()
                        };
                        div().w(px(width)).h_full().p(px(4.)).child(
                            div()
                                .id(("viewer-tile", i))
                                .role(Role::ListBoxOption)
                                .aria_label(name.clone())
                                .aria_selected(i == selected)
                                .when(i == selected, gpui::StatefulInteractiveElement::aria_active_descendant)
                                .cursor_pointer()
                                .relative()
                                .size_full()
                                .p(px(8.))
                                .rounded(px(10.))
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .border_2()
                                .border_color(rgb(if i == selected { p.focus } else { p.canvas }))
                                .hover(move |style| style.bg(rgb(p.surface)).underline())
                                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx))
                                .when(browser::kind(&paths[i]) == browser::Kind::Video, |tile| {
                                    let motion = viewer.clone();
                                    let exit = viewer.clone();
                                    let bounds = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
                                    let paint = bounds.clone();
                                    tile.child(
                                        canvas(move |b, _, _| paint.set(Some(b)), |_, (), _, _| ())
                                            .absolute()
                                            .inset_0(),
                                    )
                                    .on_mouse_move(move |event, _, cx| {
                                        if let Some(b) = bounds.get() {
                                            let x = f32::from(event.position.x - b.origin.x);
                                            let fraction = (x / f32::from(b.size.width).max(1.)).clamp(0., 1.);
                                            let _ = motion.update(cx, |s, cx| s.hover_tile(i, fraction, cx));
                                        }
                                    })
                                    .on_hover(move |inside, _, cx| {
                                        if *inside {
                                            return;
                                        }
                                        let _ = exit.update(cx, |s, cx| {
                                            if s.grid.hover.as_ref().is_some_and(|hover| hover.index == i) {
                                                s.retired.extend(s.grid.clear_hover());
                                                cx.notify();
                                            }
                                        });
                                    })
                                })
                                .on_click(move |_, _, cx| {
                                    let _ = viewer.update(cx, |s, cx| s.open_tile(i, cx));
                                })
                                .child(render::preview_slot().child(content))
                                .child(div().w_full().truncate().child(caption))
                                .when(i == selected, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .inset(px(4.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_dashed()
                                            .border_color(rgb(p.focus)),
                                    )
                                }),
                        )
                    }))
            })
            .collect()
        })
        .track_scroll(&self.grid.scroll)
        .with_decoration(window)
        .size_full()
        .into_any_element()
    }

    pub(crate) fn render_grid(&self, w: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let p = self.palette;
        let title = self.collection.folder.as_deref().map_or_else(
            || "Playlist".into(),
            |path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            },
        );
        w.set_window_title(&format!("{title} — Viewer"));
        let count = self.collection.paths.len();
        let ready = count > 0 && !self.busy;
        let status = if self.status.is_empty() && count > 0 {
            format!("{} / {} · Enter to open", self.collection.selected + 1, count)
        } else {
            self.status.clone()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .id("viewer-grid")
            .role(Role::Group)
            .aria_label("Viewer")
            .key_context("ViewerGrid")
            .on_mouse_exit(cx.listener(|s, _, _, cx| {
                s.retired.extend(s.grid.clear_hover());
                cx.notify();
            }))
            .track_focus(&self.focus)
            .on_action(cx.listener(|s, _: &Open, w, cx| s.choose(w, cx)))
            .on_action(cx.listener(|s, _: &Quit, w, cx| {
                if s.may_close(w, cx) {
                    w.remove_window();
                }
            }))
            .on_action(cx.listener(|s, _: &ToggleGrid, w, cx| s.toggle_grid(w, cx)))
            .on_action(cx.listener(|s, _: &Dismiss, w, cx| s.toggle_grid(w, cx)))
            .on_action(cx.listener(|s, _: &OpenTile, _, cx| s.open_tile(s.collection.selected, cx)))
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.resize_tiles(1, cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.resize_tiles(-1, cx)))
            .on_action(cx.listener(|s, _: &Delete, _, cx| s.delete_current(cx)))
            .on_action(cx.listener(|s, _: &Undo, _, cx| s.undo_delete(cx)))
            .on_key_down(cx.listener(Self::grid_key))
            .child(
                crowbar_ui::titlebar(
                    title,
                    crowbar_ui::window_controls(p, w, |w, _| w.remove_window()).focus(&self.window_controls_focus),
                    p,
                )
                .leading(self.button("open", "Open…", Open, !self.busy, w))
                .trailing(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(self.button("smaller", "Smaller", ZoomOut, self.grid.size > 0, w))
                        .child(self.button("larger", "Larger", ZoomIn, self.grid.size + 1 < SIZES.len(), w))
                        .child(self.button(
                            "return",
                            if self.document.is_some() { "Back" } else { "Close grid" },
                            ToggleGrid,
                            !self.busy,
                            w,
                        )),
                ),
            )
            .child(
                div()
                    .id("folder-grid")
                    .role(Role::ListBox)
                    .aria_label("Viewer files")
                    .flex_1()
                    .min_h_0()
                    .child(self.tiles(cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(12.))
                    .h(p.grow(40.))
                    .flex_shrink_0()
                    .bg(rgb(p.surface))
                    .child(
                        div()
                            .id("grid-status")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(!status.is_empty(), |d| d.role(Role::Status).aria_label(status.clone()))
                            .child(status),
                    )
                    .when(self.trash.can_undo(), |d| {
                        d.child(self.button("undo", "Undo", Undo, !self.busy, w))
                    })
                    .child(self.button(
                        "trash",
                        "Move to Trash",
                        Delete,
                        ready && self.grid.target(self.collection.selected).is_some(),
                        w,
                    ))
                    .child(self.button("view", "View", OpenTile, ready, w)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_or_replacing_the_grid_cancels_just_its_readers() {
        let mut grid = Grid::default();
        let first = grid.cancelled.clone();
        assert!(!first.load(Ordering::Acquire));
        drop(grid.reset());
        let second = grid.cancelled.clone();
        assert!(first.load(Ordering::Acquire));
        assert!(!second.load(Ordering::Acquire));
        drop(grid);
        assert!(second.load(Ordering::Acquire));
    }

    #[test]
    fn tile_requests_never_leave_the_viewport_or_exceed_the_cache() {
        for count in [0, 1, 31, 10000, usize::MAX] {
            for columns in [1, 2, 7, 50, usize::MAX] {
                for rows in [0..3, 10..25, 970..990, 0..usize::MAX, usize::MAX - 1..usize::MAX] {
                    for selected in [0, 1, 192, 512, 9999, usize::MAX - 1] {
                        let window = tile_window(rows.clone(), columns, count, selected);
                        if selected < count && rows.contains(&(selected / columns)) {
                            assert!(window.contains(&selected));
                        }
                        assert!(window.end <= count && window.len() <= MAX_TILES);
                        for i in window {
                            assert!(rows.contains(&(i / columns)));
                        }
                    }
                }
            }
        }
    }

    #[gpui::test]
    fn an_empty_folder_can_be_dismissed_and_reopened(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(init);
        let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(dir.path().to_owned()), w, cx));
        win.run_until_parked();
        let empty = "No images, PDFs or media in this folder.";
        crowbar_ui::assert_window_tree(win).assert_visible(Role::Status, empty);
        for (key, visible) in [("escape", false), ("ctrl-m", true), ("ctrl-m", false)] {
            win.simulate_keystrokes(key);
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(win);
            assert_eq!(tree.find(Role::Status, empty).is_some(), visible);
            win.update(|w, cx| {
                let s = view.read(cx);
                assert_eq!(s.grid.visible, visible, "{key}");
                assert!(s.focus.is_focused(w));
            });
        }
    }

    #[gpui::test]
    fn the_folder_bar_holds_its_buttons_at_every_text_size(cx: &mut gpui::TestAppContext) {
        use crowbar_ui::crowbar_theme::typography::TextSize;

        let dir = tempfile::tempdir().unwrap();
        for i in 0..4 {
            image::RgbaImage::new(8, 4)
                .save(dir.path().join(format!("{i}.png")))
                .unwrap();
        }
        cx.update(init);
        let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(dir.path().to_owned()), w, cx));
        win.simulate_resize(size(px(crate::app::ROOMY_WINDOW), px(720.)));
        win.run_until_parked();
        win.update(|_, cx| assert!(view.read(cx).grid.visible));
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        let mut heights = Vec::new();
        for text in TextSize::STOPS {
            let palette = UiPalette::default().with_text_size(text);
            view.update(win, |viewer, cx| viewer.set_palette(palette, cx));
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(win);
            let button = tree
                .find(Role::Button, "Move to Trash")
                .and_then(|control| control.bounds)
                .unwrap();
            assert!(button.y1 <= 720. * scale, "{} px: {button:?}", text.px());
            assert_eq!(button.height(), f64::from(f32::from(palette.grow(32.))) * scale);
            heights.push(button.height());
        }
        assert!(heights.first() < heights.last(), "{heights:?}");
    }

    #[gpui::test]
    fn keyboard_selection_scrolls_and_reaches_the_accessibility_tree(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..64 {
            image::RgbaImage::new(8, 4)
                .save(dir.path().join(format!("{i:02}.png")))
                .unwrap();
        }
        cx.update(init);
        let (viewer, cx) = cx.add_window_view(|w, cx| Viewer::new(Some(dir.path().to_owned()), w, cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let grid = &viewer.read(cx).grid;
            assert!(grid.visible);
            assert!(grid.cache.entries().contains_key(&0));
            assert!(grid.cache.entries().len() < 64);
        });
        cx.simulate_keystrokes("right ctrl-= end");
        cx.run_until_parked();
        let update = crowbar_ui::capture_window_tree(cx).unwrap();
        let tree = crowbar_ui::audit_tree(Some(&update)).unwrap();
        tree.assert_visible(Role::Status, "64 / 64 · Enter to open");
        let last = tree.find(Role::ListBoxOption, "63.png").unwrap();
        assert_eq!(last.selected, Some(true));
        assert_eq!(last.id, update.focus);
        cx.update(|_, cx| {
            let grid = &viewer.read(cx).grid;
            assert_eq!(grid.size, 3);
            assert!(grid.cache.entries().contains_key(&63));
            assert!(!grid.cache.entries().contains_key(&0));
        });
        cx.simulate_keystrokes("ctrl-- left enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(!s.grid.visible);
            assert_eq!(s.path.as_deref(), Some(dir.path().join("62.png").as_path()));
            assert!(s.grid.cache.entries().is_empty());
        });
        cx.simulate_keystrokes("ctrl-m home escape");
        cx.run_until_parked();
        cx.update(|_, cx| assert!(!viewer.read(cx).grid.visible));
    }

    #[gpui::test]
    fn scrubbing_video_tiles_is_silent_and_leaving_releases_the_strip(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let clip = crate::media::tests::fixture(root.path(), "mp4");
        let still = root.path().join("poster.png");
        image::RgbaImage::new(8, 4).save(&still).unwrap();
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([root.path().to_owned()], w, cx));
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        let bounds = tree.find(Role::ListBoxOption, "a clip.mp4").unwrap().bounds.unwrap();
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let point = |fraction: f64| {
            gpui::point(
                px(((bounds.x0 + fraction * (bounds.x1 - bounds.x0)) / scale) as f32),
                px((bounds.y0.midpoint(bounds.y1) / scale) as f32),
            )
        };
        win.simulate_mouse_move(point(0.1), None, Default::default());
        win.run_until_parked();
        let (first, flag) = win.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.document.is_none() && s.opening_media.is_none());
            let hover = s
                .grid
                .hover
                .as_ref()
                .unwrap_or_else(|| panic!("bounds {bounds:?} scale {scale} visible {:?}", s.grid.visible_items));
            assert!((2..=6).contains(&hover.frames.as_ref().unwrap().len()));
            let frame = hover.frame().unwrap();
            assert!(frame.width <= 144 && frame.height <= 90);
            (frame.image.clone(), hover.cancelled.clone())
        });
        win.simulate_mouse_move(point(0.9), None, Default::default());
        win.run_until_parked();
        win.update(|_, cx| {
            let s = viewer.read(cx);
            let last = s.grid.hover.as_ref().unwrap().frame().unwrap();
            assert!(first.as_bytes(0).unwrap()[2] > 200);
            assert!(last.image.as_bytes(0).unwrap()[0] > 200);
            assert!(s.document.is_none() && s.opening_media.is_none());
        });
        win.simulate_mouse_move(gpui::point(px(3.), px(3.)), None, Default::default());
        win.run_until_parked();
        assert!(flag.load(Ordering::Acquire));
        win.update(|_, cx| assert!(viewer.read(cx).grid.hover.is_none()));
        let target = FileTarget::inspect(&clip).unwrap();
        std::fs::write(clip, b"replaced").unwrap();
        assert!(hover_frames(&target, &AtomicBool::new(false)).is_none());
    }

    #[gpui::test]
    fn compact_grid_controls_and_selection_fit_both_themes_at_scale(cx: &mut gpui::TestAppContext) {
        use crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.gif", "b.webp"] {
            image::RgbaImage::new(8, 4).save(dir.path().join(name)).unwrap();
        }
        for name in ["c.heic", "d.avif", "e.jxl"] {
            std::fs::write(dir.path().join(name), []).unwrap();
        }
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([dir.path().to_owned()], w, cx));
        win.simulate_resize(size(px(720.), px(480.)));
        for theme in [nullkeel_light(), nullkeel_dark()] {
            for scale in [1.5, 2.] {
                win.simulate_scale_factor_change(scale);
                win.update(|_, cx| {
                    viewer.update(cx, |s, cx| {
                        s.palette = UiPalette::from_theme(&theme);
                        cx.notify();
                    });
                });
                win.run_until_parked();
                let tree = crowbar_ui::assert_window_tree(win);
                for name in ["Open…", "Smaller", "Larger", "Move to Trash", "View"] {
                    let b = tree
                        .find(Role::Button, name)
                        .and_then(|n| n.bounds)
                        .unwrap_or_else(|| panic!("{name}"));
                    assert!(
                        b.x0 >= 0. && b.y0 >= 0. && b.x1 <= 720. * f64::from(scale) && b.y1 <= 480. * f64::from(scale),
                        "{name}: {b:?}"
                    );
                }
                assert_eq!(tree.find(Role::ListBoxOption, "a.gif").unwrap().selected, Some(true));
                win.update(|_, cx| {
                    let s = viewer.read(cx);
                    assert_eq!(s.collection.paths.len(), 5);
                    for i in 0..2 {
                        assert!(s.grid.cache.entries()[&i].raster.is_some());
                    }
                });
            }
        }
    }
}
