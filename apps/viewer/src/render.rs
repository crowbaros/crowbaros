// SPDX-License-Identifier: MIT
mod compare;
mod menu;
use super::app::{CANVAS_PADDING, Document, FOOTER_HEIGHT, INSPECTOR_WIDTH, ImageScale, Prompt, Viewer};
use super::*;
use crate::image_document::{TAKEN, taken};
use crowbar_actions::appearance::WallpaperTarget;
use crowbar_ui::{ButtonLabel, Icon};
use std::{cell::Cell, rc::Rc};

pub(crate) fn preview_slot() -> gpui::Div {
    div().relative().flex_1().min_h_0().w_full().overflow_hidden()
}

pub(crate) fn preview_image(image: Arc<RenderImage>) -> gpui::Img {
    img(image)
        .absolute()
        .inset_0()
        .size_full()
        .object_fit(ObjectFit::Contain)
}

fn pointer_to_pdf_points(
    position: Point<Pixels>,
    bounds: Bounds<Pixels>,
    page_width_pts: f32,
    page_height_pts: f32,
) -> Option<(f32, f32)> {
    let bw = f32::from(bounds.size.width);
    let bh = f32::from(bounds.size.height);
    if bw <= 0.0 || bh <= 0.0 || page_width_pts <= 0.0 || page_height_pts <= 0.0 {
        return None;
    }
    let nx = ((f32::from(position.x) - f32::from(bounds.origin.x)) / bw).clamp(0.0, 1.0);
    let ny = ((f32::from(position.y) - f32::from(bounds.origin.y)) / bh).clamp(0.0, 1.0);
    Some((nx * page_width_pts, ny * page_height_pts))
}

pub(crate) fn slider(
    mut element: gpui::Stateful<gpui::Div>,
    value: f64,
    maximum: f64,
    step: f64,
    cx: &Context<Viewer>,
    apply: impl Fn(&mut Viewer, f64, &mut Context<Viewer>) + Copy + 'static,
) -> gpui::Stateful<gpui::Div> {
    use gpui::accesskit::{Action, ActionData};
    for action in [Action::Increment, Action::Decrement, Action::SetValue] {
        let viewer = cx.weak_entity();
        element = element.on_a11y_action(action, move |data, _, cx| {
            let next = match (action, data) {
                (Action::Increment, _) => value + step,
                (Action::Decrement, _) => value - step,
                (Action::SetValue, Some(ActionData::NumericValue(n))) => *n,
                (Action::SetValue, Some(ActionData::Value(text))) => {
                    let Ok(n) = text.parse() else { return };
                    n
                }
                _ => return,
            };
            if next.is_finite() {
                let _ = viewer.update(cx, |view, cx| apply(view, next.clamp(0., maximum), cx));
            }
        });
    }
    element
        .role(Role::Slider)
        .aria_numeric_value(value)
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(maximum)
        .aria_numeric_value_step(step)
}

impl Viewer {
    fn symbol(
        &self,
        id: &'static str,
        symbol: Icon,
        label: &'static str,
        action: impl Action,
        enabled: bool,
        w: &Window,
    ) -> impl IntoElement {
        self.button(id, ButtonLabel::icon(symbol, label), action, enabled, w)
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(label).build(w, cx))
            .w(px(32.))
            .px_0()
    }

    fn toolbar(&self, pdf: bool, w: &Window) -> impl IntoElement {
        let (index, count) = self.position().unwrap_or_default();
        let ready = !self.busy && self.prompt.is_none();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .when(count > 1, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .mr(px(8.))
                        .child(self.symbol("prev", Icon::ArrowLeft, "Previous", PreviousPage, ready && index > 0, w))
                        .child(self.symbol(
                            "next",
                            Icon::ArrowRight,
                            "Next",
                            NextPage,
                            ready && index + 1 < count,
                            w,
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .mr(px(8.))
                    .child(self.symbol("minus", Icon::Minus, "Zoom out", ZoomOut, true, w))
                    .child(self.button("fit", "Fit", Fit, true, w))
                    .child(self.symbol("plus", Icon::Plus, "Zoom in", ZoomIn, true, w)),
            )
            .when(pdf, |d| {
                d.child(
                    self.button("thumbs", "Pages", Thumbnails, self.prompt.is_none(), w)
                        .aria_toggled(self.thumbnails.into())
                        .when(self.thumbnails, |button| button.bg(rgb(self.palette.surface_elevated))),
                )
                .child(
                    self.button("outline", "Outline", Outline, self.prompt.is_none(), w)
                        .aria_toggled(self.outline_open.into())
                        .when(self.outline_open, |button| {
                            button.bg(rgb(self.palette.surface_elevated))
                        }),
                )
                .child(self.button("find", "Find", Find, ready && !self.fill.active, w))
                .child(
                    self.button(
                        "text",
                        "Select text",
                        Text,
                        self.prompt.is_none() && !self.fill.active,
                        w,
                    )
                    .aria_toggled(self.text.into())
                    .when(self.text, |button| button.bg(rgb(self.palette.surface_elevated))),
                )
                .child(self.symbol(
                    "shortcuts",
                    Icon::Keyboard,
                    "Keyboard shortcuts",
                    Shortcuts,
                    ready,
                    w,
                ))
            })
            .when(!pdf, |d| {
                d.child(self.button("rotate", "Rotate", Rotate, ready, w))
                    .child(self.symbol("shortcuts", Icon::Keyboard, "Keyboard shortcuts", Shortcuts, ready, w))
                    .child(
                        self.button("info", "Image tools", Inspector, self.prompt.is_none(), w)
                            .aria_toggled(self.inspector.into())
                            .when(self.inspector, |button| button.bg(rgb(self.palette.surface_elevated))),
                    )
            })
    }
}

impl Render for Viewer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.retain_details();
        for image in self.retired.drain(..) {
            let _ = w.drop_image(image);
        }
        if self.slider_focus.is_focused(w)
            && self.lightbox.is_none()
            && (self.grid.visible
                || !self.layers().chrome_shown()
                || !matches!(self.document, Some(Document::Media(_))))
        {
            self.focus.focus(w, cx);
        }
        if std::mem::take(&mut self.refocus) {
            self.focus.focus(w, cx);
        }
        self.follow_menu(w, cx);
        let menu_open = self.menu.is_some();
        if let Some(confirmation) = self.fill_confirmation(w, cx) {
            self.menu = None;
            return confirmation;
        }
        if let Some(markup) = &self.markup {
            return self.render_markup(markup, w, cx);
        }
        if self.trim.is_some() {
            return trim::render(self, w, cx);
        }
        if let Some(session) = &self.lightbox {
            return session.render(self, w, cx);
        }
        if self.grid.visible {
            return self.render_grid(w, cx).into_any_element();
        }
        let scale_factor = w.scale_factor();
        if (scale_factor - self.window_scale_factor).abs() > 0.01 {
            self.window_scale_factor = scale_factor;
            let entity = cx.entity();
            cx.defer(move |cx| {
                entity.update(cx, Viewer::refresh_pdf_layout);
            });
        }
        let p = self.palette;
        let has = self.document.is_some();
        let playing_media = matches!(self.document, Some(Document::Media(_)));
        let frame_available = matches!(&self.document, Some(Document::Media(media)) if media.frame().is_some());
        let pdf = matches!(self.document, Some(Document::Pdf(_)));
        let title = self
            .path
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| "Viewer".into(), |p| p.to_string_lossy().to_string());
        if has {
            w.set_window_title(&format!("{title} — Viewer"));
        } else {
            w.set_window_title("Viewer");
        }
        let content: AnyElement = if let Some(Document::Media(media)) = &self.document {
            media_view::surface(self, media, w, cx)
        } else if let Some(Document::Pdf(doc)) = &self.document {
            let count = doc.page_count();
            let (width, height) = self.pdf_layout();
            let (pane_width, _) = self.pdf_pane_size();
            let pdf_scroll_x = self.pdf_scroll_x;
            let page_sizes = self.page_sizes.clone();
            let pages = self
                .pages
                .iter()
                .map(|(i, r)| (*i, (r.image.clone(), r.width, r.height)))
                .collect::<BTreeMap<_, _>>();
            let mut page_tiles: BTreeMap<usize, Vec<(pdf_document::PdfTileSpec, Arc<RenderImage>)>> = BTreeMap::new();
            for (spec, raster) in self.tile_cache.entries() {
                page_tiles
                    .entry(spec.page)
                    .or_default()
                    .push((*spec, raster.image.clone()));
            }
            let page_layouts = self.page_layouts.clone();
            let matches = self.matches.clone();
            let match_index = self.match_index;
            let page_selection = self.page_selection.and_then(|sel| {
                let layout = self.page_layouts.get(&sel.page)?;
                let rects = layout.selection_rects(sel.word_range());
                (!rects.is_empty()).then_some((sel.page, rects))
            });
            let citation = self.citation.clone();
            let page_entity = cx.entity();
            let failures = self.page_failures.clone();
            let match_bg = rgba((p.accent << 8) | 0x38);
            let active_match_bg = rgba((p.accent << 8) | 0x70);
            let active_match_border = rgb(p.focus);
            let selection_bg = rgba((p.accent << 8) | 0x4c);
            let signing = self.fill.active;
            let list = uniform_list("pages", count, move |range, _, cx| {
                range
                    .map(|i| {
                        let row_child: AnyElement = if let Some((image, iw, ih)) = pages.get(&i) {
                            let aspect = page_sizes
                                .get(&i)
                                .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0)
                                .map_or_else(|| (*iw as f32) / (*ih as f32).max(1.0), |(w, h)| w / h);
                            let placement =
                                view_model::compute_page_placement(aspect, width, height, pane_width, pdf_scroll_x);
                            let page_w = placement.page_w;
                            let page_h = placement.page_h;
                            let layout = page_layouts.get(&i).cloned();
                            let selectable = !signing && layout.as_ref().is_some_and(|l| !l.is_empty());
                            let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
                            let paint_bounds = bounds.clone();
                            let mut surface = div()
                                .id(("pdf-page", i))
                                .relative()
                                .w(px(page_w))
                                .h(px(page_h))
                                .overflow_hidden()
                                .when(selectable, |d| d.cursor(CursorStyle::IBeam))
                                .child(img(image.clone()).size_full());
                            if let Some(tiles) = page_tiles.get(&i) {
                                for (spec, tile_image) in tiles {
                                    let (nx, ny, nw, nh) = spec.normalized_rect();
                                    surface = surface.child(
                                        img(tile_image.clone())
                                            .absolute()
                                            .left(px(nx * page_w))
                                            .top(px(ny * page_h))
                                            .w(px(nw * page_w))
                                            .h(px(nh * page_h)),
                                    );
                                }
                            }
                            if let Some(citation) = citation.as_ref().filter(|c| c.page == i) {
                                for &(x, y, w, h) in citation.rects.iter() {
                                    surface = surface.child(
                                        div()
                                            .absolute()
                                            .left(px(x * page_w))
                                            .top(px(y * page_h))
                                            .w(px((w * page_w).max(2.)))
                                            .h(px((h * page_h).max(2.)))
                                            .rounded(px(2.))
                                            .bg(active_match_bg)
                                            .border_2()
                                            .border_color(active_match_border),
                                    );
                                }
                            }
                            if let Some(layout_ref) = layout.as_ref() {
                                let start = matches.partition_point(|hit| hit.page < i);
                                for (index, hit) in matches
                                    .iter()
                                    .enumerate()
                                    .skip(start)
                                    .take_while(|(_, hit)| hit.page == i)
                                {
                                    let is_active = match_index == index;
                                    for rect in &hit.highlight.rects {
                                        if let Some((nx, ny, nw, nh)) =
                                            rect.normalized(layout_ref.width, layout_ref.height)
                                        {
                                            surface = surface.child(
                                                div()
                                                    .absolute()
                                                    .left(px(nx * page_w))
                                                    .top(px(ny * page_h))
                                                    .w(px((nw * page_w).max(2.)))
                                                    .h(px((nh * page_h).max(2.)))
                                                    .rounded(px(2.))
                                                    .bg(if is_active { active_match_bg } else { match_bg })
                                                    .when(is_active, |d| {
                                                        d.border_1().border_color(active_match_border)
                                                    }),
                                            );
                                        }
                                    }
                                }
                                if let Some((sel_page, rects)) = &page_selection
                                    && *sel_page == i
                                {
                                    for rect in rects {
                                        if let Some((nx, ny, nw, nh)) =
                                            rect.normalized(layout_ref.width, layout_ref.height)
                                        {
                                            surface = surface.child(
                                                div()
                                                    .absolute()
                                                    .left(px(nx * page_w))
                                                    .top(px(ny * page_h))
                                                    .w(px((nw * page_w).max(2.)))
                                                    .h(px((nh * page_h).max(2.)))
                                                    .rounded(px(2.))
                                                    .bg(selection_bg),
                                            );
                                        }
                                    }
                                }
                            }
                            if let Some(layout_ref) = layout.as_ref().filter(|_| !signing) {
                                let down_bounds = bounds.clone();
                                let down_entity = page_entity.clone();
                                let down_dims = (layout_ref.width, layout_ref.height);
                                let move_bounds = bounds.clone();
                                let move_entity = page_entity.clone();
                                let move_dims = (layout_ref.width, layout_ref.height);
                                let up_entity = page_entity.clone();
                                let out_entity = page_entity.clone();
                                surface = surface
                                    .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, w, cx| {
                                        let Some(rect) = down_bounds.get() else {
                                            return;
                                        };
                                        let Some((x_pts, y_pts)) =
                                            pointer_to_pdf_points(e.position, rect, down_dims.0, down_dims.1)
                                        else {
                                            return;
                                        };
                                        down_entity.update(cx, |s, cx| {
                                            s.focus.focus(w, cx);
                                            s.start_page_selection(i, x_pts, y_pts, e.click_count, cx);
                                        });
                                    })
                                    .on_mouse_move(move |e: &MouseMoveEvent, _, cx| {
                                        if e.pressed_button != Some(MouseButton::Left) {
                                            return;
                                        }
                                        let Some(rect) = move_bounds.get() else {
                                            return;
                                        };
                                        let Some((x_pts, y_pts)) =
                                            pointer_to_pdf_points(e.position, rect, move_dims.0, move_dims.1)
                                        else {
                                            return;
                                        };
                                        move_entity.update(cx, |s, cx| {
                                            s.drag_page_selection(i, x_pts, y_pts, cx);
                                        });
                                    })
                                    .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                                        up_entity.update(cx, |s, _| s.end_page_selection());
                                    })
                                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                                        out_entity.update(cx, |s, _| s.end_page_selection());
                                    });
                            }
                            surface = surface.child(
                                canvas(move |b, _, _| paint_bounds.set(Some(b)), |_, (), _, _| ())
                                    .absolute()
                                    .inset_0(),
                            );
                            div()
                                .absolute()
                                .top(px(placement.top))
                                .left(px(placement.left))
                                .child(surface.child(page_entity.read(cx).fill_layer(
                                    i,
                                    page_w,
                                    page_h,
                                    page_entity.clone(),
                                    bounds,
                                )))
                                .into_any_element()
                        } else {
                            let aspect = page_sizes
                                .get(&i)
                                .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0)
                                .map_or(1.0 / 1.414, |(w, h)| w / h);
                            let placement =
                                view_model::compute_page_placement(aspect, width, height, pane_width, pdf_scroll_x);
                            div()
                                .absolute()
                                .top(px(placement.top))
                                .left(px(placement.left))
                                .w(px(placement.page_w))
                                .h(px(placement.page_h))
                                .bg(rgb(0xffffff))
                                .text_color(rgb(0x364957))
                                .p(px(16.))
                                .child(format!(
                                    "Page {} · {}",
                                    i + 1,
                                    failures.get(&i).map_or("Loading…", String::as_str)
                                ))
                                .into_any_element()
                        };
                        let page_entity = page_entity.clone();
                        div()
                            .relative()
                            .h(px(height))
                            .w_full()
                            .overflow_hidden()
                            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                                page_entity.update(cx, |s, cx| {
                                    if s.offers_menu() {
                                        s.point_at_page(i, cx);
                                    }
                                });
                            })
                            .child(row_child)
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&self.scroll)
            .h_full()
            .w_full();
            let chrome = self.layers().chrome_shown();
            let mut row = div().flex().size_full().min_h_0();
            if self.thumbnails && chrome {
                let active = self.page;
                let thumbs = self
                    .thumbnail_cache
                    .entries()
                    .iter()
                    .map(|(i, r)| (*i, r.image.clone()))
                    .collect::<BTreeMap<_, _>>();
                let entity = cx.entity();
                let failed = (0..count)
                    .filter(|page| self.thumbnail_cache.failed(*page))
                    .collect::<std::collections::BTreeSet<_>>();
                row = row.child(
                    div()
                        .id("thumbnail-scroll")
                        .role(Role::ListBox)
                        .aria_label("PDF pages")
                        .w(px(view_model::PDF_THUMBNAIL_RAIL_WIDTH))
                        .h_full()
                        .flex_shrink_0()
                        .bg(rgb(p.surface))
                        .on_scroll(cx.listener(|_, _, _, cx| {
                            let entity = cx.entity();
                            cx.defer(move |cx| {
                                entity.update(cx, |s, cx| {
                                    let Some(Document::Pdf(doc)) = &s.document else {
                                        return;
                                    };
                                    let scroll = s.thumbnail_scroll.0.borrow();
                                    let top = view_model::page_from_scroll(
                                        f32::from(scroll.base_handle.offset().y),
                                        160.,
                                        doc.page_count(),
                                    );
                                    drop(scroll);
                                    if top != s.thumbnail_top {
                                        s.thumbnail_top = top;
                                        s.fetch_thumbnails(cx);
                                        cx.notify();
                                    }
                                });
                            });
                        }))
                        .child(
                            uniform_list("thumbnails", count, move |range, _, _| {
                                range
                                    .map(|i| {
                                        let entity = entity.clone();
                                        div()
                                            .id(("thumb", i))
                                            .role(Role::ListBoxOption)
                                            .aria_label(format!("Page {}", i + 1))
                                            .aria_selected(i == active)
                                            .when(!thumbs.contains_key(&i), |d| {
                                                d.aria_value(if failed.contains(&i) {
                                                    "No preview"
                                                } else {
                                                    "Loading…"
                                                })
                                            })
                                            .h(px(160.))
                                            .w(px(140.))
                                            .p(px(8.))
                                            .border_2()
                                            .border_color(rgb(if i == active { p.focus } else { p.surface }))
                                            .cursor_pointer()
                                            .child(if let Some(r) = thumbs.get(&i) {
                                                img(r.clone())
                                                    .w(px(100.))
                                                    .h(px(120.))
                                                    .object_fit(ObjectFit::Contain)
                                                    .into_any_element()
                                            } else {
                                                div()
                                                    .w(px(100.))
                                                    .h(px(120.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(p.interface.px(11.))
                                                    .text_color(rgb(p.muted))
                                                    .child(if failed.contains(&i) {
                                                        "No preview"
                                                    } else {
                                                        "Loading…"
                                                    })
                                                    .into_any_element()
                                            })
                                            .child(
                                                div().text_size(p.interface.px(12.)).child(format!("Page {}", i + 1)),
                                            )
                                            .on_click(move |_, _, cx| entity.update(cx, |s, cx| s.select_page(i, cx)))
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .track_scroll(&self.thumbnail_scroll)
                            .w(px(view_model::PDF_THUMBNAIL_RAIL_WIDTH))
                            .h_full()
                            .flex_shrink_0()
                            .bg(rgb(p.surface)),
                        ),
                );
            }
            if self.outline_open && chrome {
                let outline_items = self.outline.items.clone();
                let cursor = self.outline.cursor.filter(|_| self.outline.focus.is_focused(w));
                let active_outline = pdf_outline::active_outline_index(&outline_items, self.page);
                let entity = cx.entity();
                row = row.child(
                    div()
                        .id("outline-rail")
                        .role(gpui::Role::ListBox)
                        .aria_label("PDF outline")
                        .when(!menu_open, |rail| rail.key_context("ViewerOutline"))
                        .track_focus(&self.outline.focus)
                        .on_action(cx.listener(|s, _: &PanUp, _, cx| {
                            s.outline.step(false);
                            cx.notify();
                        }))
                        .on_action(cx.listener(|s, _: &PanDown, _, cx| {
                            s.outline.step(true);
                            cx.notify();
                        }))
                        .on_action(cx.listener(|s, _: &Confirm, w, cx| {
                            if let Some(page) = s.outline.target() {
                                s.select_page(page, cx);
                                s.focus.focus(w, cx);
                            }
                        }))
                        .on_action(cx.listener(|s, _: &Dismiss, w, cx| {
                            s.focus.focus(w, cx);
                            cx.notify();
                        }))
                        .w(px(view_model::PDF_OUTLINE_RAIL_WIDTH))
                        .h_full()
                        .flex_shrink_0()
                        .bg(rgb(p.surface))
                        .border_r_1()
                        .border_color(rgb(p.line))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(8.))
                                .border_b_1()
                                .border_color(rgb(p.line))
                                .text_size(p.interface.px(12.))
                                .font_weight(p.interface.emphasis())
                                .text_color(rgb(p.muted))
                                .child("Outline"),
                        )
                        .child(if outline_items.is_empty() {
                            div()
                                .id("outline-notice")
                                .role(Role::Status)
                                .aria_label(self.outline.notice)
                                .p(px(12.))
                                .text_size(p.interface.px(12.))
                                .text_color(rgb(p.muted))
                                .child(self.outline.notice)
                                .into_any_element()
                        } else {
                            uniform_list("outline-list", outline_items.len(), move |range, _, _| {
                                range
                                    .map(|idx| {
                                        let item = &outline_items[idx];
                                        let is_active = active_outline == Some(idx);
                                        let indent = 10.0 + (item.depth.min(6) as f32) * 12.0;
                                        let target_page = item.page;
                                        let entity = entity.clone();
                                        let title = item.title.clone();
                                        let page_badge = target_page.map(|pg| format!("{}", pg + 1));
                                        div()
                                            .id(("outline-item", idx))
                                            .relative()
                                            .role(Role::ListBoxOption)
                                            .aria_label(target_page.map_or_else(
                                                || title.clone(),
                                                |page| format!("{title} · Page {}", page + 1),
                                            ))
                                            .aria_selected(is_active)
                                            .aria_disabled(target_page.is_none())
                                            .when(cursor == Some(idx), |d| {
                                                d.aria_active_descendant().child(
                                                    div()
                                                        .absolute()
                                                        .inset_0()
                                                        .border_2()
                                                        .border_dashed()
                                                        .border_color(rgb(p.focus)),
                                                )
                                            })
                                            .h(p.grow(30.))
                                            .w_full()
                                            .pl(px(indent))
                                            .pr(px(8.))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.))
                                            .border_l_2()
                                            .border_color(rgb(if is_active { p.focus } else { p.surface }))
                                            .when(is_active, |d| d.bg(rgba(p.selection_bg())))
                                            .when(target_page.is_some(), gpui::Styled::cursor_pointer)
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_size(p.interface.px(12.))
                                                    .text_color(rgb(if target_page.is_some() {
                                                        p.text
                                                    } else {
                                                        p.muted
                                                    }))
                                                    .when(is_active, |d| d.font_weight(p.interface.emphasis()))
                                                    .child(title),
                                            )
                                            .when_some(page_badge, |d, badge| {
                                                d.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .font(p.mono.font())
                                                        .text_size(p.mono.px(11.))
                                                        .text_color(rgb(p.muted))
                                                        .child(badge),
                                                )
                                            })
                                            .when_some(target_page, move |d, pg| {
                                                d.on_click(move |_, w, cx| {
                                                    entity.update(cx, |s, cx| {
                                                        s.select_page(pg, cx);
                                                        s.focus.focus(w, cx);
                                                    });
                                                })
                                            })
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .track_scroll(&self.outline.scroll)
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .into_any_element()
                        }),
                );
            }
            let active_placement = self.pdf_page_placement(self.page);
            let max_scroll_x = active_placement.max_scroll_x;
            let mut page_column = div().flex_1().min_w_0().h_full().flex().flex_col().child(
                div()
                    .id("page-scroll")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseDownEvent, w, cx| {
                            if e.click_count == 2 && !s.fill.active && s.page_selection.is_none() {
                                s.toggle_fullscreen(w, cx);
                            }
                        }),
                    )
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::shown_pointer))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .on_pinch(cx.listener(Self::pinch))
                    .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                        if s.wheel(e, false, cx) {
                            return;
                        }
                        let delta = e.delta.pixel_delta(px(32.));
                        let horizontal = if f32::from(delta.x).abs() > f32::EPSILON {
                            -f32::from(delta.x)
                        } else if e.modifiers.shift {
                            -f32::from(delta.y)
                        } else {
                            0.0
                        };
                        if horizontal.abs() > f32::EPSILON {
                            s.pan_pdf_horizontal(horizontal, cx);
                        }
                        let entity = cx.entity();
                        cx.defer(move |cx| {
                            entity.update(cx, Viewer::follow_pdf_scroll);
                        });
                    }))
                    .child(list),
            );
            if max_scroll_x > 0.0 {
                let content_w = active_placement.page_w + view_model::PDF_PAGE_PADDING * 2.0;
                let thumb_w = (pane_width * (pane_width / content_w).clamp(0.08, 1.0))
                    .max(32.0)
                    .min(pane_width);
                let travel = (pane_width - thumb_w).max(1.0);
                let thumb_left = (active_placement.scroll_x / max_scroll_x).clamp(0.0, 1.0) * travel;
                let track_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
                let paint_track = track_bounds.clone();
                let down_track = track_bounds.clone();
                let move_track = track_bounds.clone();
                page_column = page_column.child(
                    div()
                        .id("pdf-hscroll")
                        .role(Role::ScrollBar)
                        .aria_label("Horizontal page position")
                        .aria_orientation(gpui::accesskit::Orientation::Horizontal)
                        .aria_numeric_value(f64::from(active_placement.scroll_x))
                        .aria_min_numeric_value(0.)
                        .aria_max_numeric_value(f64::from(max_scroll_x))
                        .aria_keyshortcuts("ArrowLeft ArrowRight")
                        .relative()
                        .h(px(app::PDF_SCROLLBAR_HEIGHT))
                        .w_full()
                        .flex_shrink_0()
                        .bg(rgb(p.surface))
                        .border_t_1()
                        .border_color(rgb(p.line))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                                let Some(rect) = down_track.get() else {
                                    return;
                                };
                                let track_w = f32::from(rect.size.width).max(1.0);
                                let thumb_w = (track_w * (pane_width / content_w).clamp(0.08, 1.0))
                                    .max(32.0)
                                    .min(track_w);
                                let travel = (track_w - thumb_w).max(1.0);
                                let rel_x = f32::from(e.position.x) - f32::from(rect.origin.x);
                                let next = ((rel_x - thumb_w * 0.5) / travel).clamp(0.0, 1.0) * max_scroll_x;
                                s.pdf_hscroll_drag = Some((e.position.x, next));
                                s.set_pdf_scroll_x(next, cx);
                            }),
                        )
                        .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                            if e.pressed_button != Some(MouseButton::Left) {
                                return;
                            }
                            let Some((start_x, start_scroll)) = s.pdf_hscroll_drag else {
                                return;
                            };
                            let Some(rect) = move_track.get() else {
                                return;
                            };
                            let track_w = f32::from(rect.size.width).max(1.0);
                            let thumb_w = (track_w * (pane_width / content_w).clamp(0.08, 1.0))
                                .max(32.0)
                                .min(track_w);
                            let travel = (track_w - thumb_w).max(1.0);
                            let dx = f32::from(e.position.x) - f32::from(start_x);
                            s.set_pdf_scroll_x(start_scroll + (dx / travel) * max_scroll_x, cx);
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(|s, _, _, _| s.pdf_hscroll_drag = None))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(|s, _, _, _| s.pdf_hscroll_drag = None))
                        .child(
                            div()
                                .absolute()
                                .top(px(3.))
                                .left(px(thumb_left))
                                .w(px(thumb_w))
                                .h(px(8.))
                                .rounded(px(4.))
                                .bg(rgb(p.muted)),
                        )
                        .child(
                            canvas(move |b, _, _| paint_track.set(Some(b)), |_, (), _, _| ())
                                .absolute()
                                .inset_0(),
                        ),
                );
            }
            row = row.child(page_column);
            if self.text && chrome {
                row = row.child(
                    div()
                        .w(px(view_model::PDF_TEXT_PANEL_WIDTH))
                        .flex_shrink_0()
                        .h_full()
                        .p(px(16.))
                        .bg(rgb(p.surface))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_size(p.interface.px(16.)).child("Page text"))
                                .child(self.button(
                                    "copy-page-text",
                                    "Copy page",
                                    CopyPageText,
                                    self.text_page == Some(self.page) && !self.page_text.trim().is_empty(),
                                    w,
                                )),
                        )
                        .child(
                            div()
                                .text_size(p.interface.px(11.))
                                .text_color(rgb(p.muted))
                                .child("Select with Shift + arrows · Ctrl+C copies"),
                        )
                        .child(if self.text_page != Some(self.page) {
                            div()
                                .id("page-text-loading")
                                .track_focus(&gpui::Focusable::focus_handle(self.text_field.read(cx), cx))
                                .role(Role::Status)
                                .aria_label("Loading page text…")
                                .pt(px(12.))
                                .child("Loading page text…")
                                .into_any_element()
                        } else if self.page_text.trim().is_empty() {
                            let notice = "No selectable text on this page — scanned or image-only page.";
                            div()
                                .id("no-page-text")
                                .role(Role::Status)
                                .aria_label(notice)
                                .pt(px(12.))
                                .child(notice)
                                .into_any_element()
                        } else {
                            div()
                                .flex_1()
                                .min_h_0()
                                .capture_any_mouse_down(cx.listener(Self::text_pointer))
                                .child(
                                    // Use readonly instead of disabled so focus, selection, and copy remain enabled.
                                    Textarea::new(&self.text_field)
                                        .aria_label("Page text")
                                        .readonly(true)
                                        .appearance(false)
                                        .h_full()
                                        .text_color(rgb(p.text))
                                        .bg(rgb(p.surface)),
                                )
                                .into_any_element()
                        }),
                );
            }
            row.into_any_element()
        } else if let Some(r) = &self.raster {
            let (width, height) = r.dimensions();
            let width = width as f32 * self.view.zoom;
            let height = height as f32 * self.view.zoom;
            div()
                .id("image-scroll")
                .size_full()
                .overflow_scroll()
                .track_scroll(&self.image_scroll)
                .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                    s.wheel(e, true, cx);
                }))
                .on_pinch(cx.listener(Self::pinch))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, e: &MouseDownEvent, w, cx| {
                        s.focus.focus(w, cx);
                        if e.click_count == 2 {
                            s.drag = None;
                            s.toggle_fullscreen(w, cx);
                        } else {
                            s.drag = Some((e.position, s.image_scroll.offset()));
                        }
                    }),
                )
                .on_mouse_down(MouseButton::Right, cx.listener(Self::shown_pointer))
                .on_mouse_up(MouseButton::Left, cx.listener(|s, _, _, _| s.drag = None))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|s, _, _, _| s.drag = None))
                .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                    if e.pressed_button == Some(MouseButton::Left)
                        && let Some((start, offset)) = s.drag
                    {
                        s.image_scroll.set_offset(offset + e.position - start);
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .w(px(width + 2. * CANVAS_PADDING))
                        .h(px(height + 2. * CANVAS_PADDING))
                        .min_w_full()
                        .min_h_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(CANVAS_PADDING))
                        .child(
                            div()
                                .w(px(width))
                                .h(px(height))
                                .flex_shrink_0()
                                .child(self.picture_pixels(r, cx)),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .child(
                    div()
                        .text_size(p.interface.px(24.))
                        .font_weight(p.interface.emphasis())
                        .child("Images and PDFs"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            crowbar_ui::button(
                                "empty-open",
                                None,
                                "Open file…",
                                p,
                                w,
                                crowbar_ui::ButtonVariant::Primary,
                                !self.busy,
                            )
                            .h(p.grow(34.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .when(!self.busy, |b| b.on_click(cx.listener(|s, _, w, cx| s.choose(w, cx)))),
                        )
                        .child(crowbar_ui::compact::keycap("Ctrl+O", p))
                        .child(
                            self.button("compare", "Compare…", Compare, !self.busy, w)
                                .aria_keyshortcuts("Control+D"),
                        ),
                )
                .into_any_element()
        };
        let chrome = self.layers().chrome_shown();
        let mut body = div().relative().flex().flex_1().min_h_0().overflow_hidden().child(
            div()
                .id("canvas")
                .when(!menu_open, |canvas| {
                    canvas.key_context(if playing_media {
                        "ViewerCanvas ViewerMedia"
                    } else {
                        shortcuts::CANVAS
                    })
                })
                .track_focus(&self.focus)
                .role(Role::Group)
                .aria_label(if has { "Picture or page" } else { "No file open" })
                .flex_1()
                .min_w_0()
                .h_full()
                .child(content),
        );
        if self.inspector
            && chrome
            && let Some(Document::Image(image, _)) = &self.document
        {
            body = body.child(
                div()
                    .id("metadata")
                    .w(px(INSPECTOR_WIDTH))
                    .flex_shrink_0()
                    .h_full()
                    .overflow_y_scroll()
                    .bg(rgb(p.surface))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(div().font_weight(p.interface.emphasis()).child("Image tools"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(4.))
                            .child(self.button("actual", "Actual size", Actual, true, w))
                            .child(self.button("copy", "Copy image", CopyImage, !self.busy, w))
                            .children(wallpaper::pin_tools(self, w))
                            .child(
                                self.button(
                                    "create-theme",
                                    "Create theme in Theme Studio",
                                    CreateTheme,
                                    !self.busy && self.raster.is_some(),
                                    w,
                                )
                                .aria_keyshortcuts("Control+Shift+P"),
                            )
                            .children(wallpaper::follow_tools(self, w)),
                    )
                    .child(self.button("save-copy", "Save copy…", SaveCopy, !self.busy, w))
                    .child(
                        div()
                            .pt(px(8.))
                            .font_weight(p.interface.emphasis())
                            .child("Information"),
                    )
                    .children(image.metadata.iter().map(|(key, value)| {
                        let value = if key == TAKEN {
                            taken(value, crowbar_ui::time_format::current(cx))
                        } else {
                            value.clone()
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(p.interface.px(12.))
                                    .text_color(rgb(p.muted))
                                    .child(key.clone()),
                            )
                            .child(div().font(p.mono.font()).text_size(p.mono.px(11.)).child(value))
                    })),
            );
        }
        if self.previous.is_some() && self.can_change_file() {
            body = body.child(self.update_pill(w));
        }
        let weak = cx.weak_entity();
        let surface = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .relative()
            .when(menu_open, |root| crowbar_ui::spelling::menu_keys(root, cx))
            .key_context(if menu_open {
                "WritingMenu ViewerMenu"
            } else if self.sheet {
                "ViewerShortcuts"
            } else if self.fill.active {
                "Viewer Signing"
            } else {
                "Viewer"
            })
            .on_action(cx.listener(Self::toggle_fill))
            .when(!self.sheet, |root| root.capture_key_down(cx.listener(Self::fill_key)))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, w, cx| {
                s.fill_move(e, w, cx);
                if !s.layers().chrome_shown() && !s.sheet && s.prompt.is_none() {
                    let show =
                        e.pressed_button.is_none() && e.position.y <= px(if s.edge_controls { 56. } else { 12. });
                    if s.edge_controls != show {
                        s.edge_controls = show;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|s, _, _, _| s.end_fill_drag()))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|s, _, _, _| s.end_fill_drag()))
            .on_action(cx.listener(|s, _: &Compare, w, cx| lightbox::choose(s, w, cx)))
            .on_action(cx.listener(|s, _: &Hold, _, cx| lightbox::hold(s, cx)))
            .on_action(cx.listener(|s, _: &ComparePrevious, w, cx| {
                s.focus.focus(w, cx);
                lightbox::previous(s, cx);
            }))
            .on_action(cx.listener(Self::ask_agent))
            .on_action(cx.listener(Self::open_menu))
            .on_action(cx.listener(|s, _: &SmallPrevious, _, cx| media_view::seek_relative(s, -1000, cx)))
            .on_action(cx.listener(|s, _: &SmallNext, _, cx| media_view::seek_relative(s, 1000, cx)))
            .on_action(cx.listener(|s, a: &SeekTenth, _, cx| media_view::seek_tenth(s, a.0, cx)))
            .on_action(cx.listener(|s, _: &PlayNext, _, cx| {
                if matches!(&s.document, Some(Document::Media(media)) if media.ended()) {
                    s.step_file(true, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &ChapterPrevious, _, cx| media_view::chapter(s, false, cx)))
            .on_action(cx.listener(|s, _: &ChapterNext, _, cx| media_view::chapter(s, true, cx)))
            .on_action(cx.listener(|s, _: &SpeedDown, _, cx| media_view::speed(s, -1, cx)))
            .on_action(cx.listener(|s, _: &SpeedUp, _, cx| media_view::speed(s, 1, cx)))
            .on_action(cx.listener(|s, _: &SpeedReset, _, cx| media_view::speed(s, 0, cx)))
            .on_action(cx.listener(|s, _: &ToggleLoop, _, cx| media_view::loop_playback(s, cx)))
            .on_action(cx.listener(|s, _: &VolumeUp, _, cx| media_view::volume(s, true, cx)))
            .on_action(cx.listener(|s, _: &VolumeDown, _, cx| media_view::volume(s, false, cx)))
            .on_action(cx.listener(|s, _: &FocusSlider, w, cx| s.toggle_panel(quiet::Panel::Timeline, w, cx)))
            .on_action(cx.listener(|s, _: &ToggleMute, _, cx| media_view::mute(s, cx)))
            .on_action(cx.listener(|s, _: &CycleSubtitle, _, cx| media_view::cycle_subtitle(s, cx)))
            .on_action(cx.listener(|s, _: &CycleAudio, _, cx| media_view::cycle_audio(s, cx)))
            .on_action(cx.listener(|s, _: &ToggleGrid, w, cx| s.toggle_grid(w, cx)))
            .on_action(cx.listener(|s, _: &PreviousFile, _, cx| s.step_file(false, cx)))
            .on_action(cx.listener(|s, _: &NextFile, _, cx| s.step_file(true, cx)))
            .on_action(cx.listener(|s, _: &Delete, _, cx| s.delete_current(cx)))
            .on_action(cx.listener(|s, _: &Undo, _, cx| s.undo_delete(cx)))
            .on_action(cx.listener(|s, _: &MarkUp, w, cx| s.begin_markup(false, w, cx)))
            .on_action(cx.listener(|s, _: &AskArea, w, cx| s.begin_markup(true, w, cx)))
            .on_action(cx.listener(|s, _: &SaveCopy, w, cx| s.save_copy(w, cx)))
            .on_action(cx.listener(|s, _: &TrimVideo, _, cx| trim::begin(s, cx)))
            .on_action(cx.listener(|s, _: &Open, w, cx| s.choose(w, cx)))
            .on_action(cx.listener(|s, _: &Quit, w, cx| {
                if s.may_close(w, cx) {
                    w.remove_window();
                }
            }))
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.step_zoom(true, cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.step_zoom(false, cx)))
            .on_action(cx.listener(|s, _: &Fit, _, cx| {
                s.scale = ImageScale::Fit;
                s.view.actual_size();
                s.pdf_scroll_x = 0.0;
                s.fit_image();
                s.refresh_pdf_layout(cx);
                s.flash(s.view.percentage(), cx);
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &Actual, _, cx| {
                s.scale = ImageScale::Manual;
                s.view.actual_size();
                s.pdf_scroll_x = 0.0;
                s.refresh_pdf_layout(cx);
                s.flash(s.view.percentage(), cx);
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &Rotate, _, cx| s.rotate(true, cx)))
            .on_action(cx.listener(|s, _: &RotateBack, _, cx| s.rotate(false, cx)))
            .on_action(cx.listener(|s, _: &Inspector, w, cx| s.toggle_panel(quiet::Panel::Inspector, w, cx)))
            .on_action(cx.listener(|s, _: &Thumbnails, w, cx| s.toggle_panel(quiet::Panel::Thumbnails, w, cx)))
            .on_action(cx.listener(|s, _: &Outline, w, cx| s.toggle_panel(quiet::Panel::Outline, w, cx)))
            .on_action(cx.listener(|s, _: &Text, w, cx| s.toggle_panel(quiet::Panel::Text, w, cx)))
            .on_action(cx.listener(|s, _: &Previous, _, cx| s.step(false, cx)))
            .on_action(cx.listener(|s, _: &Next, _, cx| s.step(true, cx)))
            .on_action(cx.listener(|s, _: &PreviousPage, _, cx| s.step_page(false, cx)))
            .on_action(cx.listener(|s, _: &NextPage, _, cx| s.step_page(true, cx)))
            .on_action(cx.listener(|s, _: &PanUp, _, cx| {
                let (_, pane_h) = s.pdf_pane_size();
                s.pan_pdf_vertical(-(pane_h * 0.25).max(48.0), cx);
            }))
            .on_action(cx.listener(|s, _: &PanDown, _, cx| {
                let (_, pane_h) = s.pdf_pane_size();
                s.pan_pdf_vertical((pane_h * 0.25).max(48.0), cx);
            }))
            .on_action(cx.listener(|s, _: &First, _, cx| s.jump_to_end(false, cx)))
            .on_action(cx.listener(|s, _: &Last, _, cx| s.jump_to_end(true, cx)))
            .on_action(cx.listener(|s, _: &Find, w, cx| s.ask(Prompt::Find, w, cx)))
            .on_action(cx.listener(|s, _: &GoTo, w, cx| s.ask(Prompt::Page, w, cx)))
            .on_action(cx.listener(|s, _: &CopyImage, _, cx| s.copy(cx)))
            .on_action(cx.listener(|s, _: &SelectAll, _, cx| s.select_all_page_text(cx)))
            .on_action(cx.listener(|s, _: &SelectLeft, _, cx| s.extend_page_selection(-1, 0, cx)))
            .on_action(cx.listener(|s, _: &SelectRight, _, cx| s.extend_page_selection(1, 0, cx)))
            .on_action(cx.listener(|s, _: &SelectUp, _, cx| s.extend_page_selection(0, -1, cx)))
            .on_action(cx.listener(|s, _: &SelectDown, _, cx| s.extend_page_selection(0, 1, cx)))
            .on_action(cx.listener(|s, _: &SetWallpaper, _, cx| s.wallpaper(WallpaperTarget::Desktop, false, cx)))
            .on_action(cx.listener(|s, _: &FollowThemeWallpaper, _, cx| {
                s.wallpaper(WallpaperTarget::Desktop, true, cx);
            }))
            .on_action(cx.listener(|s, _: &PinLockScreen, _, cx| s.wallpaper(WallpaperTarget::Lock, false, cx)))
            .on_action(cx.listener(|s, _: &FollowDesktopWallpaper, _, cx| {
                s.wallpaper(WallpaperTarget::Lock, true, cx);
            }))
            .on_action(cx.listener(|s, _: &CreateTheme, w, cx| {
                if matches!(s.document, Some(Document::Media(_))) {
                    s.save_picture(true, w, cx);
                } else {
                    s.create_theme(w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &ToggleChrome, w, cx| s.toggle_chrome(w, cx)))
            .on_action(cx.listener(|s, _: &ToggleFullscreen, w, cx| s.toggle_fullscreen(w, cx)))
            .on_action(cx.listener(|s, _: &Shortcuts, w, cx| s.show_shortcuts(w, cx)))
            .on_action(cx.listener(|s, _: &TogglePlayback, _, cx| {
                if matches!(s.document, Some(Document::Media(_))) {
                    media_view::toggle(s, cx);
                } else {
                    s.toggle_playback(cx);
                }
            }))
            .on_action(cx.listener(|s, _: &NextFrame, _, cx| s.step_frame(true, cx)))
            .on_action(cx.listener(|s, _: &PreviousFrame, _, cx| s.step_frame(false, cx)))
            .on_action(cx.listener(|s, _: &CopyPageText, _, cx| {
                if s.text_page == Some(s.page) && !s.page_text.trim().is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(s.page_text.clone()));
                    s.report("Page text copied.", cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|s, _: &NextMatch, w, cx| s.move_match(false, w, cx)))
            .on_action(cx.listener(|s, _: &PreviousMatch, w, cx| s.move_match(true, w, cx)))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(|s, _: &Dismiss, w, cx| s.dismiss(w, cx)));
        let mut root = div()
            .id("viewer-content")
            .size_full()
            .flex()
            .flex_col()
            .when(self.sheet, |d| {
                d.role(Role::Group)
                    .aria_label("Viewer")
                    .a11y_synthetic_children(|builder| builder.parent_node().set_hidden())
            })
            .when(chrome, |root| {
                root.child(
                    crowbar_ui::titlebar(
                        title,
                        crowbar_ui::window_controls(p, w, move |w, cx| {
                            if weak.update(cx, |s, cx| s.may_close(w, cx)).unwrap_or(true) {
                                w.remove_window();
                            }
                        })
                        .focus(&self.window_controls_focus),
                        p,
                    )
                    .when(has, |bar| {
                        bar.leading(self.button("open", "Open…", Open, !self.busy && self.prompt.is_none(), w))
                            .trailing(if playing_media {
                                div()
                                    .flex()
                                    .gap(px(4.))
                                    .when_some(trim::offer(self), |tools, offer| {
                                        tools.child(
                                            self.button("trim", "Trim", TrimVideo, offer.enabled, w)
                                                .aria_keyshortcuts("Control+Shift+T")
                                                .when_some(offer.why_not, |button, why| {
                                                    button.aria_description(why).tooltip(move |w, cx| {
                                                        gpui_component::tooltip::Tooltip::new(why).build(w, cx)
                                                    })
                                                }),
                                        )
                                    })
                                    .child(
                                        self.button("media-info", "Media tools", Inspector, true, w)
                                            .aria_toggled(self.inspector.into())
                                            .aria_keyshortcuts("Control+I"),
                                    )
                                    .into_any_element()
                            } else {
                                self.toolbar(pdf, w).into_any_element()
                            })
                    }),
                )
            });
        if self.fill.active {
            root = root.child(self.fill_toolbar(w, cx));
        }
        if chrome && let Some(hit) = self.matches.get(self.match_index) {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(p.grow(view_model::MATCH_ROW_HEIGHT))
                    .flex_shrink_0()
                    .px(px(12.))
                    .bg(rgb(p.surface))
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .child(self.button("previous-match", "Previous match", PreviousMatch, true, w))
                    .child(self.button("next-match", "Next match", NextMatch, true, w))
                    .child(
                        div()
                            .font(p.mono.font())
                            .text_size(p.mono.px(12.))
                            .flex_shrink_0()
                            .child(format!("{} / {}", self.match_index + 1, self.matches.len())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(rgb(p.muted))
                            .id("match-excerpt")
                            .role(Role::Label)
                            .aria_label(hit.excerpt.clone())
                            .child(hit.excerpt.clone()),
                    ),
            );
        }
        if let Some(prompt) = self.prompt
            && !self.busy
        {
            if matches!(prompt, Prompt::FillText(..)) && self.focus.is_focused(w) {
                self.field.update(cx, |field, cx| field.focus(w, cx));
            }
            let label = match prompt {
                Prompt::Find => "Find in document",
                Prompt::Page => "Page number",
                Prompt::FillText(..) => "Text box",
            };
            root = root.child(
                div()
                    .id("viewer-prompt")
                    .role(Role::Dialog)
                    .aria_label(label)
                    .key_context("ViewerPrompt")
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .p(px(12.))
                    .child(label)
                    .child(crowbar_ui::component_input(&self.field, w, cx).aria_label(label))
                    .child(self.button(
                        "confirm",
                        if matches!(prompt, Prompt::FillText(..)) {
                            "Apply"
                        } else {
                            "Go"
                        },
                        Confirm,
                        true,
                        w,
                    ))
                    .child(self.button("cancel", "Cancel", Dismiss, true, w)),
            );
        }
        let footer_status = if !self.status.is_empty() {
            self.status.clone()
        } else if let Some(citation) = &self.citation {
            citation.label.clone()
        } else if self.is_current_page_scanned() {
            "Scanned page · No selectable text".into()
        } else {
            String::new()
        };
        let has_room_for_source = footer_status.is_empty() || self.has_roomy_footer();
        let hud = self
            .hud
            .text()
            .filter(|text| !chrome || *text == footer_status)
            .map(|text| {
                let bars = if !chrome {
                    px(0.)
                } else if playing_media {
                    p.grow(FOOTER_HEIGHT) + p.grow(media_view::CONTROLS_HEIGHT) + px(media_view::TIMELINE_HEIGHT)
                } else {
                    p.grow(FOOTER_HEIGHT)
                };
                hud_toast(text.to_owned(), bars, p)
            });
        let shown_status = if chrome && hud.is_some() {
            String::new()
        } else {
            footer_status.clone()
        };
        let sheet = self.sheet.then(|| self.shortcut_sheet(w, cx));
        let content = root
            .child(body)
            .when(chrome && (has || !footer_status.is_empty()), |root| {
                root.child(
                    div()
                        .h(p.grow(FOOTER_HEIGHT))
                        .flex_shrink_0()
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .bg(rgb(p.surface))
                        .text_color(rgb(p.muted))
                        .text_size(p.interface.px(12.))
                        .when(has && !self.fill.active, |footer| {
                            footer
                                .child(self.symbol(
                                    "hide-controls",
                                    Icon::PanelRight,
                                    "Hide controls",
                                    ToggleChrome,
                                    self.prompt.is_none(),
                                    w,
                                ))
                                .child(self.symbol(
                                    "fullscreen",
                                    Icon::Display,
                                    "Fullscreen",
                                    ToggleFullscreen,
                                    self.prompt.is_none(),
                                    w,
                                ))
                        })
                        .child(
                            div()
                                .id("viewer-status")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(!footer_status.is_empty(), |d| {
                                    let full = footer_status.clone();
                                    d.role(gpui::Role::Status)
                                        .aria_label(footer_status)
                                        .tooltip(move |w, cx| {
                                            gpui_component::tooltip::Tooltip::new(full.clone()).build(w, cx)
                                        })
                                })
                                .child(shown_status),
                        )
                        .when(self.trash.can_undo(), |footer| {
                            footer.child(
                                self.button("undo", "Undo", Undo, self.can_change_file(), w)
                                    .aria_keyshortcuts("Control+Z")
                                    .mr(px(8.)),
                            )
                        })
                        .when(self.has_collection() && !self.fill.active, |footer| {
                            footer.child(
                                self.button("grid", "Grid", ToggleGrid, self.can_change_file(), w)
                                    .aria_keyshortcuts("Control+M")
                                    .mr(px(8.)),
                            )
                        })
                        .when(has && !self.fill.active, |footer| {
                            let ready = (self.visible_raster().is_some() || frame_available)
                                && !self.busy
                                && self.prompt.is_none();
                            footer
                                .child(
                                    self.button(
                                        "hold",
                                        if self.held.is_some() { "Release" } else { "Hold" },
                                        Hold,
                                        ready || self.held.is_some() && self.can_change_file(),
                                        w,
                                    )
                                    .aria_keyshortcuts("Control+Shift+B")
                                    .aria_description(if self.held.is_some() {
                                        "Release the held image, page or frame"
                                    } else {
                                        "Hold this image, page or frame for comparison"
                                    }),
                                )
                                .child(
                                    self.button(
                                        "compare",
                                        if self.held.is_some() { "Compare" } else { "Compare…" },
                                        Compare,
                                        ready,
                                        w,
                                    )
                                    .aria_keyshortcuts("Control+D"),
                                )
                                .child(
                                    self.button("mark-up", "Mark up", MarkUp, ready, w)
                                        .aria_keyshortcuts("Control+E"),
                                )
                                .child(
                                    self.button("ask-area", "Select area", AskArea, ready, w)
                                        .aria_keyshortcuts("Control+Shift+L"),
                                )
                                .child(
                                    self.button(
                                        "ask-agent",
                                        "Ask Agent",
                                        AskAgent,
                                        !self.busy && self.prompt.is_none(),
                                        w,
                                    )
                                    .aria_keyshortcuts("Control+Shift+A")
                                    .mr(px(8.)),
                                )
                        })
                        .when_some(self.playback, |footer, playback| {
                            footer
                                .child(
                                    self.button(
                                        "playback",
                                        if playback.playing() { "Pause" } else { "Play" },
                                        TogglePlayback,
                                        true,
                                        w,
                                    )
                                    .aria_keyshortcuts("Space")
                                    .mr(px(4.)),
                                )
                                .child(
                                    div()
                                        .mr(px(12.))
                                        .font(p.mono.font())
                                        .text_size(p.mono.px(12.))
                                        .child(playback.position(playback.displayed())),
                                )
                        })
                        .when(
                            has_room_for_source
                                && (matches!(self.document, Some(Document::Image(..))) || frame_available),
                            |footer| {
                                footer.child(
                                    div()
                                        .mr(px(12.))
                                        .child(crowbar_ui::wallpaper_label(self.wallpaper_source)),
                                )
                            },
                        )
                        .when(pdf, |footer| {
                            let (_, count) = self.position().unwrap_or_default();
                            footer
                                .child(
                                    self.button(
                                        "fill-sign",
                                        "Fill & Sign",
                                        FillSign,
                                        !self.busy && self.prompt.is_none(),
                                        w,
                                    )
                                    .aria_keyshortcuts("Control+Shift+S")
                                    .aria_toggled(self.fill.active.into())
                                    .when(self.fill.active, |b| b.bg(rgb(p.surface_elevated))),
                                )
                                .child(
                                    self.button(
                                        "jump",
                                        "Go to page",
                                        GoTo,
                                        !self.busy && !matches!(self.prompt, Some(Prompt::FillText(..))),
                                        w,
                                    )
                                    .mr(px(4.)),
                                )
                                .child(
                                    div()
                                        .id("pdf-position")
                                        .role(Role::Status)
                                        .aria_label(format!("Page {} / {count}", self.page + 1))
                                        .mr(px(12.))
                                        .child(format!("{} / {}", self.page + 1, count)),
                                )
                        })
                        .when(has && !playing_media, |footer| {
                            footer.child(
                                div()
                                    .font(p.mono.font())
                                    .text_size(p.mono.px(12.))
                                    .child(self.view.percentage()),
                            )
                        }),
                )
            })
            .when(
                !chrome && self.edge_controls && !self.sheet && self.prompt.is_none(),
                |root| root.child(self.quiet_controls(w)),
            )
            .children(hud);
        let menu = self.menu.as_ref().map(|menu| menu.overlay(&cx.entity(), p, w));
        surface.child(content).children(sheet).children(menu).into_any_element()
    }
}

fn hud_toast(text: String, bars: Pixels, p: UiPalette) -> impl IntoElement {
    div()
        .absolute()
        .bottom(bars + px(24.))
        .px(px(16.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id("hud")
                .min_w_0()
                .when(bars == px(0.), |toast| {
                    toast.role(Role::Status).aria_label(text.clone())
                })
                .px(px(12.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(rgb(p.surface_elevated))
                .border_1()
                .border_color(rgb(p.line))
                .text_color(rgb(p.text))
                .text_size(p.interface.px(13.))
                .child(text),
        )
}

impl Viewer {
    fn quiet_controls(&self, w: &Window) -> impl IntoElement + use<> {
        let p = self.palette;
        div()
            .absolute()
            .top(px(8.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("quiet-controls")
                    .occlude()
                    .flex()
                    .items_center()
                    .p(px(4.))
                    .rounded(px(8.))
                    .bg(rgb(p.surface_elevated))
                    .border_1()
                    .border_color(rgb(p.line))
                    .when(!self.fullscreen, |bar| {
                        bar.child(self.button("show-controls", "Show controls", ToggleChrome, true, w))
                    })
                    .child(self.button(
                        "fullscreen",
                        if self.fullscreen {
                            "Exit fullscreen"
                        } else {
                            "Fullscreen"
                        },
                        ToggleFullscreen,
                        true,
                        w,
                    ))
                    .child(self.button("quiet-shortcuts", "Shortcuts", Shortcuts, true, w)),
            )
    }

    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let layers = self.layers();
        match layers.top() {
            Some(quiet::Layer::Sheet) => self.sheet = false,
            Some(quiet::Layer::Prompt) => self.prompt = None,
            _ if self.dismiss_fill(cx) => {}
            _ if self.citation.take().is_some() => {}
            _ if self.previous.is_some() => self.dismiss_previous(),
            Some(top) => {
                let next = layers.without(top);
                if next.fullscreen != layers.fullscreen {
                    self.toggle_fullscreen(w, cx);
                } else if next.chrome_hidden != layers.chrome_hidden {
                    self.toggle_chrome(w, cx);
                }
            }
            None => self.page_selection = None,
        }
        if self.prompt.is_some() {
            self.field.update(cx, |field, cx| field.focus(w, cx));
        } else {
            self.focus.focus(w, cx);
        }
        cx.notify();
    }

    fn shortcut_key(&mut self, e: &gpui::KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &e.keystroke;
        let scroll = &self.sheet_scroll;
        let page = scroll.bounds().size.height * 0.85;
        let y = scroll.offset().y;
        let bottom = -scroll.max_offset().y;
        let offset = match key.key.as_str() {
            "home" => px(0.),
            "end" => bottom,
            "up" => y + px(32.),
            "down" => y - px(32.),
            "pageup" => y + page,
            "pagedown" => y - page,
            "?" => return self.dismiss(w, cx),
            _ if key.key_char.as_deref() == Some("?") => return self.dismiss(w, cx),
            _ => return,
        };
        scroll.set_offset(gpui::point(px(0.), offset.clamp(bottom, px(0.))));
        cx.stop_propagation();
        cx.notify();
    }

    fn shortcut_sheet(&self, w: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette;
        let rows = shortcuts::rows().enumerate().map(|(index, (keys, does))| {
            div()
                .id(("shortcut", index))
                .role(Role::ListItem)
                .aria_label(format!("{keys}, {does}"))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .child(
                    div()
                        .font(p.mono.font())
                        .text_size(p.mono.px(12.))
                        .text_color(rgb(p.signal_fg()))
                        .child(keys),
                )
                .child(div().text_color(rgb(p.text)).child(does))
        });
        div()
            .id("shortcut-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000090))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, cx| s.dismiss(w, cx)))
            .child(
                div()
                    .id("shortcut-sheet")
                    .track_focus(&self.sheet_focus)
                    .on_key_down(cx.listener(Self::shortcut_key))
                    .role(Role::Dialog)
                    .aria_label("Keyboard shortcuts")
                    .w(px(460.))
                    .max_h(gpui::relative(0.9))
                    .p(px(20.))
                    .rounded(px(8.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.line))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .pb(px(8.))
                            .font_weight(p.interface.emphasis())
                            .text_size(p.interface.px(16.))
                            .child("Keyboard shortcuts")
                            .child(
                                self.button("close-shortcuts", "Close", Dismiss, true, w)
                                    .aria_keyshortcuts("Escape"),
                            ),
                    )
                    .child(
                        div()
                            .id("shortcut-rows")
                            .role(Role::List)
                            .aria_label("Shortcuts")
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .overflow_y_scroll()
                            .track_scroll(&self.sheet_scroll)
                            .children(rows),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .pt(px(8.))
                            .text_color(rgb(p.muted))
                            .text_size(p.interface.px(12.))
                            .child("Page Up and Page Down scroll · Esc closes"),
                    ),
            )
    }

    fn wheel(&mut self, e: &ScrollEvent, image: bool, cx: &mut Context<Self>) -> bool {
        let delta = e.delta.pixel_delta(px(1.));
        if !quiet::wheel_zooms(f32::from(delta.x), f32::from(delta.y), e.modifiers.control, image) {
            return false;
        }
        let factor = quiet::wheel_factor(f32::from(delta.y), e.delta.precise());
        if (factor - 1.).abs() > f32::EPSILON {
            self.zoom_at(factor, Some(e.position), cx);
        }
        cx.stop_propagation();
        true
    }
}
