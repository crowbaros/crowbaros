// SPDX-License-Identifier: MIT
//! Modal and popover overlays: View menu, Sort menu, Context menu, Delete confirmation,
//! Quick Preview, and Keyboard Shortcuts help sheet.

use super::icons::icon_button;
use crate::{
    FilesApp,
    fs_model::{
        Entry, SortField,
        archive::{Action, Format},
    },
    state::{Overlay, QuickPreviewContent, ViewMode},
};
use crowbar_ui::{Icon, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette};
use gpui::{
    AnyElement, Context, Div, FontWeight, MouseButton, ObjectFit, Stateful, div, img, prelude::*, px, rgb, rgba,
};

pub(crate) fn render_overlay(app: &FilesApp, p: UiPalette, cx: &mut Context<FilesApp>) -> Option<Stateful<Div>> {
    let overlay = app.controller.overlay.as_ref()?;
    match overlay {
        Overlay::ViewMenu => Some(render_view_menu(app, p, cx)),
        Overlay::SortMenu => Some(render_sort_menu(app, p, cx)),
        Overlay::ContextMenu(entry) => Some(render_context_menu(app, entry, p, cx)),
        Overlay::Compress(items) => Some(compression_menu(items.len(), p, cx)),
        Overlay::ConfirmDelete(entry) => Some(render_confirm_delete(entry, p, cx)),
        Overlay::QuickPreview(entry, content) => Some(render_quick_preview(app, entry, content, p, cx)),
        Overlay::Help => Some(render_help(p, cx)),
    }
}

fn render_view_menu(app: &FilesApp, p: UiPalette, cx: &mut Context<FilesApp>) -> Stateful<Div> {
    let ctrl = &app.controller;
    let is_split = ctrl.panes.len() > 1;
    let modes: [(ViewMode, &'static str); 3] = [
        (ViewMode::Columns, "Ctrl+1"),
        (ViewMode::List, "Ctrl+2"),
        (ViewMode::Grid, "Ctrl+3"),
    ];
    let mut menu = div()
        .id("view-popover")
        .w(px(224.))
        .p(px(6.))
        .rounded(px(6.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.line))
        .flex()
        .flex_col()
        .gap(px(2.));
    for (mode, hint) in modes {
        let active = ctrl.saved.view_mode == mode;
        menu = menu.child(
            div()
                .id(("view-opt", mode as usize))
                .role(gpui::Role::RadioButton)
                .aria_label(mode.label())
                .aria_toggled(active.into())
                .h(px(30.))
                .px(px(10.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .when(active, |d| d.bg(rgba(p.selection_bg())))
                .hover(move |s| s.bg(rgb(p.canvas)))
                .text_size(p.interface.px(TEXT_BODY))
                .text_color(rgb(if active { p.signal_fg() } else { p.text }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(p.icon(mode.icon(), if active { p.signal_fg() } else { p.muted }, 13.5))
                        .child(mode.label()),
                )
                .child(
                    div()
                        .font(p.mono.font())
                        .text_size(p.mono.px(TEXT_TECHNICAL))
                        .text_color(rgb(p.muted))
                        .child(hint),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_view_mode(mode, cx);
                })),
        );
    }
    if app.save_form.is_none() {
        menu = menu.child(div().my(px(4.)).h(px(1.)).bg(rgb(p.line))).child(
            div()
                .id("view-split-toggle")
                .role(gpui::Role::Switch)
                .aria_label("Split pane")
                .aria_toggled(is_split.into())
                .h(px(30.))
                .px(px(10.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(p.canvas)))
                .text_size(p.interface.px(TEXT_BODY))
                .text_color(rgb(p.text))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(p.icon(Icon::Split, if is_split { p.signal_fg() } else { p.muted }, 13.5))
                        .child("Split pane"),
                )
                .child(
                    div()
                        .text_size(p.interface.px(TEXT_SUPPORTING))
                        .text_color(rgb(if is_split { p.signal_fg() } else { p.muted }))
                        .child(if is_split { "On" } else { "Off" }),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.toggle_split(cx);
                })),
        );
    }

    div()
        .id("view-backdrop")
        .occlude()
        .absolute()
        .inset_0()
        .flex()
        .justify_end()
        .items_start()
        .pt(px(46.))
        .pr(px(48.))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)),
        )
        .child(menu.on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        }))
}

fn render_sort_menu(app: &FilesApp, p: UiPalette, cx: &mut Context<FilesApp>) -> Stateful<Div> {
    let ctrl = &app.controller;
    let mut menu = div()
        .id("sort-popover")
        .w(px(224.))
        .p(px(6.))
        .rounded(px(6.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.line))
        .flex()
        .flex_col()
        .gap(px(2.));
    let (arrow, order) = ctrl.sort_order.indicator();
    for field in SortField::ALL {
        let active = ctrl.sort_field == field;
        menu = menu.child(
            div()
                .id(("sort-opt", field as usize))
                .h(px(30.))
                .px(px(10.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .when(active, |d| d.bg(rgba(p.selection_bg())))
                .hover(move |s| s.bg(rgb(p.canvas)))
                .text_size(p.interface.px(TEXT_BODY))
                .text_color(rgb(if active { p.signal_fg() } else { p.text }))
                .role(gpui::Role::RadioButton)
                .aria_label(field.label())
                .aria_toggled(active.into())
                .child(field.label())
                .when(active, |row| {
                    row.aria_description(order).child(p.icon(arrow, p.signal_fg(), 15.))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_sort(field, cx);
                    this.dismiss_overlay(cx);
                })),
        );
    }
    menu = menu.child(div().my(px(4.)).h(px(1.)).bg(rgb(p.line))).child(
        div()
            .id("sort-hidden-toggle")
            .role(gpui::Role::Switch)
            .aria_label("Show hidden")
            .aria_toggled(ctrl.saved.show_hidden.into())
            .h(px(30.))
            .px(px(10.))
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(p.canvas)))
            .text_size(p.interface.px(TEXT_BODY))
            .text_color(rgb(p.text))
            .child("Show hidden")
            .child(
                div()
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(if ctrl.saved.show_hidden { p.signal_fg() } else { p.muted }))
                    .child(if ctrl.saved.show_hidden { "On" } else { "Off" }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_hidden(cx);
                this.dismiss_overlay(cx);
            })),
    );

    div()
        .id("sort-backdrop")
        .occlude()
        .absolute()
        .inset_0()
        .flex()
        .justify_end()
        .items_start()
        .pt(px(46.))
        .pr(px(16.))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)),
        )
        .child(menu.on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        }))
}

fn render_context_menu(app: &FilesApp, entry: &Entry, p: UiPalette, cx: &mut Context<FilesApp>) -> Stateful<Div> {
    let ctrl = &app.controller;
    let entry = entry.clone();
    let in_trash = ctrl.pane().location.is_trash();
    let is_pinned = ctrl.saved.pinned.iter().any(|x| x == &entry.path);
    let mut menu = div()
        .w(px(256.))
        .p(px(6.))
        .rounded(px(6.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.line))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .px(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(p.line))
                .mb(px(4.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(p.interface.px(TEXT_LABEL))
                .font_weight(p.interface.emphasis())
                .text_color(rgb(p.signal_fg()))
                .child(entry.name.clone()),
        );

    let row = |id: &'static str, label: &'static str, hint: &'static str| {
        div()
            .id(id)
            .h(px(30.))
            .px(px(10.))
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(p.canvas)))
            .text_size(p.interface.px(TEXT_BODY))
            .text_color(rgb(p.text))
            .child(label)
            .child(
                div()
                    .font(p.mono.font())
                    .text_size(p.mono.px(TEXT_TECHNICAL))
                    .text_color(rgb(p.muted))
                    .child(hint),
            )
    };

    if in_trash {
        let e1 = entry.clone();
        let e2 = entry.clone();
        menu = menu
            .child(
                row("ctx-restore", "Restore", "Enter").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.restore_entry(&e1, cx);
                })),
            )
            .child(
                row("ctx-del-perm", "Delete permanently", "Del").on_click(cx.listener(move |this, _, _, cx| {
                    this.show_confirm_delete(e2.clone(), cx);
                })),
            );
    } else {
        let e_open = entry.clone();
        let e_preview = entry.clone();
        let e_rename = entry.clone();
        let e_copy = entry.clone();
        let e_cut = entry.clone();
        let e_dup = entry.clone();
        let e_compress = entry.clone();
        let e_extract = entry.clone();
        let e_pin = entry.clone();
        let e_trash = entry.clone();
        menu = menu
            .child(
                row("ctx-open", if entry.is_dir { "Open folder" } else { "Open" }, "Enter").on_click(cx.listener(
                    move |this, _, w, cx| {
                        this.dismiss_overlay(cx);
                        this.open_entry(e_open.clone(), w, cx);
                    },
                )),
            )
            .child(
                row("ctx-preview", "Quick preview", "Space").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.open_quick_preview_for(e_preview.clone(), cx);
                })),
            )
            .when(app.picker.is_none(), |menu| {
                menu.child(
                    row("ctx-ask-agent", "Ask Agent", "Ctrl+Shift+A")
                        .role(gpui::Role::Button)
                        .aria_label("Ask Agent")
                        .aria_keyshortcuts("Control+Shift+A")
                        .on_click(cx.listener(|this, _, _, cx| this.ask_agent(cx))),
                )
            })
            .when_some(ctrl.theme_picture(app.picker.is_some()), |menu, shown| {
                menu.child(
                    row("ctx-theme", "Create theme…", "Ctrl+Shift+P")
                        .role(gpui::Role::Button)
                        .aria_label("Create theme…")
                        .aria_keyshortcuts("Control+Shift+P")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.controller.theme_picture(this.picker.is_some()).as_ref() == Some(&shown) {
                                this.create_theme(cx);
                            }
                        })),
                )
            })
            .when(ctrl.transfer_paths(app.picker.is_some()).is_ok(), |menu| {
                menu.child(
                    row("ctx-send-device", "Send to device…", "Ctrl+Shift+S")
                        .role(gpui::Role::Button)
                        .aria_label("Send to device…")
                        .aria_keyshortcuts("Control+Shift+S")
                        .on_click(cx.listener(|this, _, _, cx| this.send_to_device(cx))),
                )
            })
            .child(div().my(px(4.)).h(px(1.)).bg(rgb(p.line)))
            .child(
                row("ctx-rename", "Rename", "F2").on_click(cx.listener(move |this, _, w, cx| {
                    this.dismiss_overlay(cx);
                    this.rename_entry(e_rename.clone(), w, cx);
                })),
            )
            .child(
                row("ctx-copy", "Copy", "Ctrl+C").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.copy_entry(e_copy.clone(), cx);
                })),
            )
            .child(
                row("ctx-cut", "Cut", "Ctrl+X").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.cut_entry(e_cut.clone(), cx);
                })),
            )
            .child(
                row("ctx-dup", "Duplicate", "Ctrl+D").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.duplicate_entry(e_dup.clone(), cx);
                })),
            )
            .when(Action::Extract.available(&entry), |menu| {
                menu.child(row("ctx-extract", "Extract here", "Ctrl+Shift+E").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.dismiss_overlay(cx);
                        this.run_archive(Action::Extract, vec![e_extract.path.clone()], cx);
                    },
                )))
            })
            .when(Action::Compress(Format::Zip).available(&entry), |menu| {
                menu.child(row("ctx-compress", "Compress…", "Ctrl+Shift+C").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.dismiss_overlay(cx);
                        this.choose_compression(e_compress.clone(), cx);
                    },
                )))
            })
            .when(ctrl.pane().location.directory().is_some(), |d| {
                d.child(
                    row("ctx-paste", "Paste here", "Ctrl+V").on_click(cx.listener(|this, _, _, cx| {
                        this.dismiss_overlay(cx);
                        this.paste_into_active(cx);
                    })),
                )
            })
            .when(entry.is_dir, |d| {
                d.child(
                    row(
                        "ctx-pin",
                        if is_pinned { "Unpin folder" } else { "Pin folder" },
                        "Ctrl+P",
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dismiss_overlay(cx);
                        this.toggle_pin_current(Some(e_pin.path.clone()), cx);
                    })),
                )
            })
            .child(div().my(px(4.)).h(px(1.)).bg(rgb(p.line)))
            .child(
                row("ctx-term", "Open terminal here", "Ctrl+Shift+T").on_click(cx.listener(|this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.open_terminal_here(cx);
                })),
            )
            .child(
                row("ctx-trash", "Move to Trash", "Del").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.trash_entry(e_trash.clone(), cx);
                })),
            );
    }

    div()
        .id("ctx-backdrop")
        .occlude()
        .absolute()
        .inset_0()
        .bg(rgba(0x00000055))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)),
        )
        .child(menu.on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        }))
}

fn compression_menu(count: usize, p: UiPalette, cx: &mut Context<FilesApp>) -> Stateful<Div> {
    let mut card = div()
        .w(px(320.))
        .p(px(16.))
        .rounded(px(8.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.line))
        .text_color(rgb(p.text))
        .flex()
        .flex_col()
        .gap(px(8.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .font_weight(p.interface.emphasis())
                .child(format!("Compress {}", crate::fs_model::format_item_count(Some(count)))),
        );
    for (id, label, key, format) in [
        ("archive-zip", "ZIP (.zip)", "Z", Format::Zip),
        ("archive-tar", "Zstandard tar (.tar.zst)", "T", Format::TarZst),
    ] {
        card = card.child(
            div()
                .id(id)
                .px(px(10.))
                .py(px(6.))
                .flex()
                .justify_between()
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(p.canvas)))
                .child(label)
                .child(
                    div()
                        .font(p.mono.font())
                        .text_size(p.mono.px(TEXT_TECHNICAL))
                        .text_color(rgb(p.muted))
                        .child(key),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.compress_as(format, cx))),
        );
    }
    div()
        .id("compress-menu")
        .occlude()
        .absolute()
        .inset_0()
        .bg(rgba(0x00000080))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)),
        )
        .child(card)
}

fn render_confirm_delete(entry: &Entry, p: UiPalette, cx: &mut Context<FilesApp>) -> Stateful<Div> {
    let target = entry.clone();
    div()
        .id("del-backdrop")
        .occlude()
        .absolute()
        .inset_0()
        .bg(rgba(0x00000080))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)),
        )
        .child(
            div()
                .w(px(420.))
                .p(px(20.))
                .rounded(px(8.))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.line))
                .flex()
                .flex_col()
                .gap(px(12.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_size(p.interface.px(TEXT_SECTION))
                        .text_color(rgb(p.text))
                        .child("Delete permanently?"),
                )
                .child(
                    div()
                        .text_size(p.interface.px(TEXT_BODY))
                        .text_color(rgb(p.muted))
                        .child(format!(
                            "“{}” will be permanently removed and cannot be undone.",
                            entry.name
                        )),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("del-cancel")
                                .px(px(14.))
                                .py(px(7.))
                                .rounded(px(4.))
                                .bg(rgb(p.canvas))
                                .border_1()
                                .border_color(rgb(p.line))
                                .text_size(p.interface.px(TEXT_LABEL))
                                .text_color(rgb(p.text))
                                .cursor_pointer()
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx))),
                        )
                        .child(
                            div()
                                .id("del-confirm")
                                .px(px(14.))
                                .py(px(7.))
                                .rounded(px(4.))
                                .bg(rgb(p.accent))
                                .text_size(p.interface.px(TEXT_LABEL))
                                .font_weight(p.interface.emphasis())
                                .text_color(rgb(p.on_accent))
                                .cursor_pointer()
                                .child("Delete permanently")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm_delete_permanent(&target, cx);
                                })),
                        ),
                ),
        )
}

fn render_quick_preview(
    app: &FilesApp,
    entry: &Entry,
    content: &QuickPreviewContent,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let body: AnyElement = if app.controller.can_preview_image(entry) {
        div()
            .flex_1()
            .min_h(px(0.))
            .p(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(entry.path.clone())
                    .max_w(px(640.))
                    .max_h(px(420.))
                    .object_fit(ObjectFit::Contain)
                    .rounded(px(4.)),
            )
            .into_any_element()
    } else if entry.is_previewable_image() && !app.controller.image_probe.is_verified(&entry.path) {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_size(p.interface.px(TEXT_BODY))
            .text_color(rgb(p.muted))
            .child("Loading preview…")
            .into_any_element()
    } else {
        match content {
            QuickPreviewContent::Loading => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(p.interface.px(TEXT_BODY))
                .text_color(rgb(p.muted))
                .child("Loading preview…")
                .into_any_element(),
            QuickPreviewContent::Ready(Some(text)) => div()
                .id("preview-text-scroll")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .p(px(16.))
                .font(p.mono.font())
                .text_size(p.mono.px(TEXT_SUPPORTING))
                .text_color(rgb(p.text))
                .child(text.clone())
                .into_any_element(),
            QuickPreviewContent::Ready(None) => div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(entry.icon(p, p.signal_fg(), 56.))
                .child(
                    div()
                        .text_size(p.interface.px(TEXT_BODY))
                        .text_color(rgb(p.muted))
                        .child(entry.subtitle()),
                )
                .into_any_element(),
        }
    };

    div()
        .id("preview-backdrop")
        .occlude()
        .absolute()
        .inset_0()
        .bg(rgba(0x00000099))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)),
        )
        .child(
            div()
                .w(px(700.))
                .h(px(520.))
                .rounded(px(8.))
                .bg(rgb(p.canvas))
                .border_1()
                .border_color(rgb(p.line))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .h(px(40.))
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(rgb(p.line))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .text_size(p.interface.px(TEXT_SECTION))
                                        .font_weight(p.interface.emphasis())
                                        .text_color(rgb(p.text))
                                        .child(entry.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(p.interface.px(TEXT_SUPPORTING))
                                        .text_color(rgb(p.muted))
                                        .child(entry.subtitle()),
                                ),
                        )
                        .child(
                            icon_button(
                                "close-preview",
                                "Close quick preview",
                                24.,
                                p.icon(Icon::Close, p.muted, 14.),
                            )
                            .aria_keyshortcuts("Escape")
                            .rounded(px(4.))
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx))),
                        ),
                )
                .child(body),
        )
}

fn render_help(p: UiPalette, cx: &mut Context<FilesApp>) -> Stateful<Div> {
    let shortcuts = [
        ("Arrows, Enter", "Move and open"),
        ("Space", "Quick preview"),
        ("Backspace", "Parent folder"),
        ("Alt+Left / Alt+Right", "Back / Forward"),
        ("Ctrl+1 / 2 / 3", "Columns / List / Grid"),
        ("Ctrl+L", "Type a path"),
        ("/", "Search here and below"),
        ("Ctrl+C / X / V", "Copy, cut, paste"),
        ("Ctrl+D", "Duplicate item"),
        ("Ctrl+Shift+C / E", "Compress / Extract here"),
        ("Ctrl+Esc", "Cancel archive operation"),
        ("F2", "Rename"),
        ("Delete / Shift+Del", "Trash / Delete permanently"),
        ("Ctrl+Shift+N", "New folder"),
        ("Ctrl+P", "Pin or unpin folder"),
        ("Ctrl+H", "Show or hide dotfiles"),
        ("Ctrl+I", "Toggle inspector pane"),
        ("Ctrl+Shift+P", "Create theme from selected picture"),
        ("Ctrl+Shift+W", "Pin selected picture as wallpaper"),
        ("Ctrl+Alt+W", "Follow theme wallpaper"),
        ("Ctrl+Alt+N / Tab", "Split pane / Switch pane"),
        ("Alt+Enter", "Context menu"),
        ("Ctrl+Shift+S", "Send selection to a device"),
        ("Ctrl+Shift+A", "Ask Agent about selected paths"),
        ("Ctrl+Shift+T / Ctrl+Q", "Open terminal / Quit"),
    ];
    let mut rows = div().flex().flex_col().gap(px(6.));
    for (keys, desc) in shortcuts {
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .child(
                    div()
                        .font(p.mono.font())
                        .text_size(p.mono.px(TEXT_TECHNICAL))
                        .text_color(rgb(p.signal_fg()))
                        .child(keys),
                )
                .child(
                    div()
                        .text_size(p.interface.px(TEXT_BODY))
                        .text_color(rgb(p.text))
                        .child(desc),
                ),
        );
    }
    div()
        .id("help-backdrop")
        .occlude()
        .absolute()
        .inset_0()
        .bg(rgba(0x00000090))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)),
        )
        .child(
            div()
                .w(px(520.))
                .p(px(20.))
                .rounded(px(8.))
                .bg(rgb(p.canvas))
                .border_1()
                .border_color(rgb(p.line))
                .flex()
                .flex_col()
                .gap(px(14.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_size(p.interface.px(TEXT_SECTION))
                                .text_color(rgb(p.text))
                                .child("Keyboard Shortcuts"),
                        )
                        .child(
                            icon_button(
                                "close-help",
                                "Close keyboard shortcuts",
                                24.,
                                p.icon(Icon::Close, p.muted, 14.),
                            )
                            .aria_keyshortcuts("Escape")
                            .rounded(px(4.))
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx))),
                        ),
                )
                .child(rows),
        )
}
