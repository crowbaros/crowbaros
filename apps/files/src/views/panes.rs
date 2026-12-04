// SPDX-License-Identifier: MIT
//! Center pane views (List, Grid, Miller Columns), inline rename/new-folder prompt bar, and footer
//! notice bar. Reads strictly from cached state snapshots with zero paint-time disk I/O.

use super::{GRID_GAP, GRID_PADDING, GRID_TILE};
use crate::{
    FilesApp,
    assets::{elide_end, icon},
    fs_model::{self, Entry},
    state::{ClipboardOp, Location, PromptMode, ViewMode},
    theme::{FONT_MONO, Palette, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL},
};
use gpui::{
    AnyElement, Context, Div, FontWeight, MouseButton, MouseDownEvent, ObjectFit, div, img, prelude::*, px, rgb, rgba,
};
use std::{collections::HashSet, path::Path};

fn drop_target<E: InteractiveElement>(
    element: E,
    dir: &Path,
    pane_idx: usize,
    p: Palette,
    cx: &mut Context<FilesApp>,
) -> E {
    let dir = dir.to_owned();
    element
        .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| s.bg(rgba(p.selection_bg())))
        .on_drop(cx.listener(move |this, files: &gpui::ExternalPaths, window, cx| {
            if this.controller.overlay.is_some() || this.controller.prompt.is_some() {
                return;
            }
            this.activate_pane(pane_idx, window, cx);
            if let Some(job) = this.controller.start_copy_paths(files.paths(), dir.clone()) {
                this.spawn_mutation(job, cx);
            }
            cx.notify();
        }))
}

/// List and Columns rows show an icon, never a thumbnail: each row would decode its image whole.
fn render_entry_icon(entry: &Entry, p: Palette, selected: bool, size_px: f32) -> Div {
    let color = if entry.is_dir || selected {
        p.signal_fg()
    } else {
        p.muted
    };
    div()
        .size(px(size_px + 2.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(icon(entry.icon_name(), color, size_px))
}

fn render_list_pane(app: &FilesApp, pane_idx: usize, p: Palette, cx: &mut Context<FilesApp>) -> AnyElement {
    let ctrl = &app.controller;
    let pane = &ctrl.panes[pane_idx];
    let is_active_pane = pane_idx == ctrl.active_pane;

    if let Some(err) = &pane.error {
        return div()
            .flex_1()
            .p(px(24.))
            .text_size(px(TEXT_BODY))
            .text_color(rgb(p.muted))
            .child(err.clone())
            .into_any_element();
    }
    if pane.entries.is_empty() {
        let msg = if pane.loading {
            match &pane.location {
                Location::Search { .. } => "Searching…",
                _ => "Loading…",
            }
        } else {
            match &pane.location {
                Location::Trash => "Trash is empty.",
                Location::Search { .. } => "No matching files found.",
                Location::Recents => "No recent files.",
                Location::Directory(_) => "This folder is empty.",
            }
        };
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(TEXT_BODY))
            .text_color(rgb(p.muted))
            .child(msg)
            .into_any_element();
    }

    let mut list = div()
        .id(("pane-list", pane_idx))
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&app.pane_scrolls[pane_idx])
        .px(px(12.))
        .py(px(10.))
        .flex()
        .flex_col()
        .gap(px(1.));

    let cut_paths: HashSet<_> = ctrl
        .clipboard
        .iter()
        .filter(|c| c.op == ClipboardOp::Cut)
        .map(|c| &c.path)
        .collect();
    for (row_idx, entry) in pane.entries.iter().enumerate() {
        let selected = is_active_pane && pane.is_selected(row_idx);
        let is_cut = cut_paths.contains(&entry.path);
        let meta_col = if entry.is_dir {
            fs_model::format_item_count(entry.child_count)
        } else {
            fs_model::format_size(entry.size)
        };
        let date_col = fs_model::format_short_date(entry.modified);
        let entry_open = entry.clone();
        let entry_ctx = entry.clone();

        list = list.child(
            div()
                .id(("row", pane_idx * 100_000 + row_idx))
                .when(entry.is_dir && !pane.location.is_trash(), |d| {
                    drop_target(d, &entry.path, pane_idx, p, cx)
                })
                .h(px(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(selected, |d| d.bg(rgba(p.selection_bg())))
                .when(!selected, |d| d.hover(move |s| s.bg(rgb(p.surface))))
                .when(is_cut, |d| d.opacity(0.5))
                .child(render_entry_icon(entry, p, selected, 15.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(TEXT_BODY))
                        .text_color(rgb(if selected { p.signal_fg() } else { p.text }))
                        .child(entry.name.clone()),
                )
                .child(
                    div()
                        .w(px(86.))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .font_family(FONT_MONO)
                        .text_size(px(TEXT_TECHNICAL))
                        .text_color(rgb(p.muted))
                        .child(meta_col),
                )
                .child(
                    div()
                        .w(px(72.))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .font_family(FONT_MONO)
                        .text_size(px(TEXT_TECHNICAL))
                        .text_color(rgb(p.muted))
                        .child(date_col),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                        this.on_entry_click(pane_idx, row_idx, event, entry_open.clone(), w, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        this.on_entry_context_menu(pane_idx, row_idx, entry_ctx.clone(), cx);
                    }),
                ),
        );
    }
    list.into_any_element()
}

fn render_grid_pane(app: &FilesApp, pane_idx: usize, p: Palette, cx: &mut Context<FilesApp>) -> AnyElement {
    let ctrl = &app.controller;
    let pane = &ctrl.panes[pane_idx];
    let is_active_pane = pane_idx == ctrl.active_pane;

    if pane.entries.is_empty() {
        return render_list_pane(app, pane_idx, p, cx);
    }

    // Chosen once a frame, before render, from cached probed dimensions.
    let none = HashSet::new();
    let thumbnails = ctrl.grid_thumbnails.get(pane_idx).unwrap_or(&none);
    let mut grid = div()
        .id(("pane-grid", pane_idx))
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&app.pane_scrolls[pane_idx])
        .p(px(GRID_PADDING))
        .flex()
        .flex_wrap()
        .content_start()
        .gap(px(GRID_GAP));

    for (idx, entry) in pane.entries.iter().enumerate() {
        let selected = is_active_pane && pane.is_selected(idx);
        let entry_open = entry.clone();
        let entry_ctx = entry.clone();
        let thumb = if thumbnails.contains(&entry.path) {
            div()
                .w(px(76.))
                .h(px(58.))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(4.))
                .child(
                    img(entry.path.clone())
                        .max_w(px(76.))
                        .max_h(px(58.))
                        .object_fit(ObjectFit::Contain),
                )
        } else {
            div()
                .w(px(76.))
                .h(px(58.))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(
                    entry.icon_name(),
                    if entry.is_dir { p.signal_fg() } else { p.muted },
                    40.,
                ))
        };

        grid = grid.child(
            div()
                .id(("grid-tile", pane_idx * 100_000 + idx))
                .when(entry.is_dir && !pane.location.is_trash(), |d| {
                    drop_target(d, &entry.path, pane_idx, p, cx)
                })
                .w(px(GRID_TILE))
                .h(px(106.))
                .p(px(8.))
                .flex()
                .flex_col()
                .items_center()
                .justify_between()
                .rounded(px(6.))
                .cursor_pointer()
                .when(selected, |d| {
                    d.bg(rgba(p.selection_bg())).border_1().border_color(rgb(p.focus))
                })
                .when(!selected, |d| {
                    d.border_1()
                        .border_color(rgb(p.canvas))
                        .hover(move |s| s.bg(rgb(p.surface)))
                })
                .child(thumb)
                .child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .flex()
                        .justify_center()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(if selected { p.signal_fg() } else { p.text }))
                        .child(elide_end(&entry.name, 15)),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                        this.on_entry_click(pane_idx, idx, event, entry_open.clone(), w, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        this.on_entry_context_menu(pane_idx, idx, entry_ctx.clone(), cx);
                    }),
                ),
        );
    }
    grid.into_any_element()
}

fn render_columns_pane(app: &FilesApp, pane_idx: usize, p: Palette, cx: &mut Context<FilesApp>) -> AnyElement {
    let ctrl = &app.controller;
    let pane = &ctrl.panes[pane_idx];
    let Location::Directory(current_dir) = &pane.location else {
        return render_list_pane(app, pane_idx, p, cx);
    };

    // Pure path arithmetic + pure in-memory cache lookups (no disk I/O during render).
    let ancestors = fs_model::miller_ancestors(current_dir, &ctrl.home);

    let mut strip = div()
        .id(("pane-cols", pane_idx))
        .flex_1()
        .min_h(px(0.))
        .flex()
        .overflow_x_scroll();

    // Ancestor columns
    for (col_i, anc_dir) in ancestors.iter().enumerate() {
        let next_in_chain = ancestors.get(col_i + 1).cloned().unwrap_or_else(|| current_dir.clone());
        let mut col = div()
            .id(("anc-col", pane_idx * 100 + col_i))
            .map(|d| drop_target(d, anc_dir, pane_idx, p, cx))
            .w(px(210.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .p(px(6.))
            .border_r_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .gap(px(1.));

        if let Some(entries) = ctrl.columns_cache.get(anc_dir) {
            for (i, entry) in entries.iter().enumerate() {
                let is_on_path = entry.path == next_in_chain;
                let target = entry.clone();
                col = col.child(
                    div()
                        .id(("anc-row", pane_idx * 1_000_000 + col_i * 10_000 + i))
                        .when(entry.is_dir && !pane.location.is_trash(), |d| {
                            drop_target(d, &entry.path, pane_idx, p, cx)
                        })
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .when(is_on_path, |d| d.bg(rgb(p.surface)))
                        .hover(move |s| s.bg(rgb(p.surface)))
                        .child(render_entry_icon(entry, p, is_on_path, 14.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(TEXT_BODY))
                                .text_color(rgb(if is_on_path { p.text } else { p.muted }))
                                .child(entry.name.clone()),
                        )
                        .when(entry.is_dir, |d| d.child(icon("chevron-right", p.muted, 12.)))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if target.is_dir {
                                this.navigate_in_pane(pane_idx, Location::Directory(target.path.clone()), None, w, cx);
                            } else {
                                this.activate_pane(pane_idx, w, cx);
                            }
                        })),
                );
            }
        } else if !ctrl.columns_cache.is_failed(anc_dir) {
            col = col.child(
                div()
                    .p(px(12.))
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child("Loading…"),
            );
        }
        strip = strip.child(col);
    }

    // Current directory column
    let is_active_pane = pane_idx == ctrl.active_pane;
    let mut active_col = div()
        .id(("cur-col", pane_idx))
        .w(px(240.))
        .flex_shrink_0()
        .h_full()
        .overflow_y_scroll()
        .track_scroll(&app.pane_scrolls[pane_idx])
        .p(px(6.))
        .border_r_1()
        .border_color(rgb(p.line))
        .flex()
        .flex_col()
        .gap(px(1.));

    if let Some(err) = &pane.error {
        active_col = active_col.child(
            div()
                .p(px(12.))
                .text_size(px(TEXT_BODY))
                .text_color(rgb(p.muted))
                .child(err.clone()),
        );
    } else if pane.entries.is_empty() && pane.loading {
        active_col = active_col.child(
            div()
                .p(px(12.))
                .text_size(px(TEXT_BODY))
                .text_color(rgb(p.muted))
                .child("Loading…"),
        );
    }

    for (row_idx, entry) in pane.entries.iter().enumerate() {
        let selected = is_active_pane && pane.is_selected(row_idx);
        let entry_open = entry.clone();
        let entry_ctx = entry.clone();
        active_col = active_col.child(
            div()
                .id(("col-row", pane_idx * 100_000 + row_idx))
                .when(entry.is_dir && !pane.location.is_trash(), |d| {
                    drop_target(d, &entry.path, pane_idx, p, cx)
                })
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(selected, |d| d.bg(rgba(p.selection_bg())))
                .when(!selected, |d| d.hover(move |s| s.bg(rgb(p.surface))))
                .child(render_entry_icon(entry, p, selected, 14.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(TEXT_BODY))
                        .text_color(rgb(if selected { p.signal_fg() } else { p.text }))
                        .child(entry.name.clone()),
                )
                .when(entry.is_dir, |d| {
                    d.child(icon(
                        "chevron-right",
                        if selected { p.signal_fg() } else { p.muted },
                        12.,
                    ))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                        this.on_entry_click(pane_idx, row_idx, event, entry_open.clone(), w, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        this.on_entry_context_menu(pane_idx, row_idx, entry_ctx.clone(), cx);
                    }),
                ),
        );
    }
    strip = strip.child(active_col);

    // Selected subfolder preview column
    if let Some(sel) = pane.selected_entry().filter(|e| e.is_dir) {
        let mut next_col = div()
            .id(("next-col", pane_idx))
            .map(|d| drop_target(d, &sel.path, pane_idx, p, cx))
            .w(px(230.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(1.));

        match ctrl.columns_cache.get(&sel.path) {
            None if !ctrl.columns_cache.is_failed(&sel.path) => {
                next_col = next_col.child(
                    div()
                        .p(px(12.))
                        .text_size(px(TEXT_BODY))
                        .text_color(rgb(p.muted))
                        .child("Loading…"),
                );
            }
            None | Some([]) => {
                next_col = next_col.child(
                    div()
                        .p(px(12.))
                        .text_size(px(TEXT_BODY))
                        .text_color(rgb(p.muted))
                        .child("No items"),
                );
            }
            Some(child_entries) => {
                let parent_dir = sel.path.clone();
                for (i, entry) in child_entries.iter().take(200).enumerate() {
                    let select_child = entry.path.clone();
                    let nav_dir = parent_dir.clone();
                    next_col = next_col.child(
                        div()
                            .id(("next-row", pane_idx * 100_000 + i))
                            .when(entry.is_dir && !pane.location.is_trash(), |d| {
                                drop_target(d, &entry.path, pane_idx, p, cx)
                            })
                            .h(px(28.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(render_entry_icon(entry, p, false, 14.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(TEXT_BODY))
                                    .text_color(rgb(p.muted))
                                    .child(entry.name.clone()),
                            )
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.navigate_in_pane(
                                    pane_idx,
                                    Location::Directory(nav_dir.clone()),
                                    Some(select_child.clone()),
                                    w,
                                    cx,
                                );
                            })),
                    );
                }
            }
        }
        strip = strip.child(next_col);
    }

    strip.into_any_element()
}

pub fn render_pane(app: &FilesApp, pane_idx: usize, p: Palette, cx: &mut Context<FilesApp>) -> Div {
    let ctrl = &app.controller;
    let is_split = ctrl.panes.len() > 1;
    let is_active = pane_idx == ctrl.active_pane;
    let content = match ctrl.saved.view_mode {
        ViewMode::List => render_list_pane(app, pane_idx, p, cx),
        ViewMode::Grid => render_grid_pane(app, pane_idx, p, cx),
        ViewMode::Columns => render_columns_pane(app, pane_idx, p, cx),
    };
    let mut wrap = div()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .flex()
        .flex_col()
        .when(pane_idx > 0, |d| d.border_l_1().border_color(rgb(p.line)));

    if is_split {
        let is_dir_path = matches!(ctrl.panes[pane_idx].location, Location::Directory(_));
        let label = ctrl.panes[pane_idx].location.title(&ctrl.home);
        wrap = wrap.child(
            div()
                .id(("split-hdr", pane_idx))
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .justify_between()
                .bg(rgb(if is_active { p.surface } else { p.canvas }))
                .border_b_1()
                .border_color(rgb(p.line))
                .when(is_dir_path, |d| d.font_family(FONT_MONO).text_size(px(TEXT_TECHNICAL)))
                .when(!is_dir_path, |d| {
                    d.text_size(px(TEXT_SUPPORTING)).font_weight(FontWeight::SEMIBOLD)
                })
                .text_color(rgb(if is_active { p.signal_fg() } else { p.muted }))
                .child(label)
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.activate_pane(pane_idx, w, cx);
                })),
        );
    }
    if let Location::Directory(dir) = &ctrl.panes[pane_idx].location {
        wrap = drop_target(wrap, dir, pane_idx, p, cx);
    }
    wrap.child(content)
}

pub fn render_center_bars(app: &FilesApp, p: Palette, cx: &mut Context<FilesApp>) -> Option<Div> {
    // Inline Rename / New Folder prompt bar
    if let Some(mode) = &app.controller.prompt
        && matches!(mode, PromptMode::Rename(_) | PromptMode::NewFolder(_))
    {
        let label = match mode {
            PromptMode::Rename(_) => "Rename",
            PromptMode::NewFolder(_) => "New folder",
            _ => "",
        };
        return Some(
            div()
                .px(px(14.))
                .py(px(8.))
                .bg(rgb(p.surface))
                .border_b_1()
                .border_color(rgb(p.line))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(TEXT_LABEL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.signal_fg()))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .bg(rgb(p.canvas))
                        .border_1()
                        .border_color(rgb(p.focus))
                        .text_size(px(TEXT_BODY))
                        .text_color(rgb(p.text))
                        .child(app.prompt_input.clone()),
                )
                .child(
                    div()
                        .id("prompt-ok")
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .bg(rgb(p.accent))
                        .text_color(rgb(p.on_accent))
                        .text_size(px(TEXT_SUPPORTING))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .child("Apply")
                        .on_click(cx.listener(|this, _, w, cx| this.submit_prompt(w, cx))),
                )
                .child(
                    div()
                        .id("prompt-cancel")
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .bg(rgb(p.canvas))
                        .border_1()
                        .border_color(rgb(p.line))
                        .text_color(rgb(p.muted))
                        .text_size(px(TEXT_SUPPORTING))
                        .cursor_pointer()
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, w, cx| this.close_prompt(w, cx))),
                ),
        );
    }
    None
}

pub fn render_footer_notice(app: &FilesApp, p: Palette, cx: &mut Context<FilesApp>) -> Option<Div> {
    let ctrl = &app.controller;
    let notice = if let Some(err) = &ctrl.error {
        Some((err.clone(), p.signal_fg()))
    } else if ctrl.active_operation.is_some() {
        None
    } else if let Some(clip) = ctrl.clipboard.first() {
        let verb = if clip.op == ClipboardOp::Copy { "Copied" } else { "Cut" };
        let name = clip.path.file_name().and_then(|n| n.to_str()).unwrap_or("item");
        let subject = if ctrl.clipboard.len() == 1 {
            format!("“{name}”")
        } else {
            format!("{} items", ctrl.clipboard.len())
        };
        Some((format!("{verb} {subject} · Ctrl+V to paste"), p.muted))
    } else {
        ctrl.status.clone().map(|msg| (msg, p.muted))
    };
    if ctrl.active_operation.is_none() && notice.is_none() {
        return None;
    }

    Some(
        div()
            .h(px(30.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .bg(rgb(p.surface))
            .border_t_1()
            .border_color(rgb(p.line))
            .text_size(px(TEXT_SUPPORTING))
            .text_color(rgb(p.muted))
            .when_some(ctrl.active_operation, |bar, operation| bar.child(operation))
            .when_some(ctrl.archive_progress.as_ref(), |bar, progress| {
                bar.child(fs_model::format_size(progress.bytes())).child(
                    div()
                        .id("cancel-archive")
                        .cursor_pointer()
                        .text_color(rgb(p.signal_fg()))
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, _, _| this.cancel_archive())),
                )
            })
            .when_some(notice, |bar, (msg, color)| {
                bar.child(div().flex_1().text_color(rgb(color)).child(msg)).child(
                    div()
                        .id("dismiss-notice")
                        .cursor_pointer()
                        .child(icon("close", p.muted, 12.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss_notice(cx);
                        })),
                )
            }),
    )
}
