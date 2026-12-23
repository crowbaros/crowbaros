// SPDX-License-Identifier: MIT
//! Modal and popover overlays: View menu, Sort menu, Context menu, Delete confirmation,
//! Quick Preview, and Keyboard Shortcuts help sheet.

use super::icons::icon_button;
use crate::{
    FilesApp,
    controller::FilesController,
    focus::ControlFocus,
    fs_model::{
        Entry, SortField,
        archive::{Action, Format},
    },
    layout::{MENU_MARGIN, beside_menu},
    state::{MenuAnchor, Overlay, QuickPreviewContent, ViewMode},
};
use crowbar_ui::{Icon, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette};
use gpui::{
    Anchor, AnyElement, Context, Div, FontWeight, MouseButton, MouseDownEvent, ObjectFit, Pixels, Role, Stateful,
    Window, anchored, div, img, point, prelude::*, px, rgb, rgba, size,
};

pub(crate) fn render_overlay(
    app: &mut FilesApp,
    w: &mut Window,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Option<Stateful<Div>> {
    let focus = &mut app.menu_focus;
    focus.begin();
    let ctrl = &app.controller;
    let overlay = match ctrl.overlay.as_ref()? {
        Overlay::ViewMenu => render_view_menu(ctrl, app.save_form.is_none(), focus, p, cx),
        Overlay::SortMenu => render_sort_menu(ctrl, focus, p, cx),
        Overlay::ContextMenu(entry, anchor) => {
            let menu = render_context_menu(ctrl, app.picker.is_some(), entry, focus, p, cx);
            open_menu(menu, p.grow(256.), *anchor, w, p, cx)
        }
        Overlay::Compress(items) => compression_menu(items.len(), focus, p, cx),
        Overlay::ConfirmDelete(entry) => render_confirm_delete(entry, focus, p, cx),
        Overlay::QuickPreview(entry, content) => render_quick_preview(ctrl, entry, content, focus, p, cx),
        Overlay::Help => render_help(focus, p, cx),
    };
    if !focus.contains_focus(w) {
        focus.focus_first(w, cx);
    }
    Some(
        overlay
            .key_context("FilesChoices")
            .on_key_down(cx.listener(|app, event, w, cx| {
                app.menu_focus.navigate(event, w, cx);
            })),
    )
}

fn render_view_menu(
    ctrl: &FilesController,
    can_split: bool,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let is_split = ctrl.panes.len() > 1;
    let modes: [(ViewMode, &'static str); 3] = [
        (ViewMode::Columns, "Ctrl+1"),
        (ViewMode::List, "Ctrl+2"),
        (ViewMode::Grid, "Ctrl+3"),
    ];
    let mut menu = div()
        .id("view-popover")
        .w(p.grow(224.))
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
                .map(|d| focus.track(mode.label(), d, p, cx))
                .role(Role::RadioButton)
                .aria_label(mode.label())
                .aria_toggled(active.into())
                .h(p.grow(30.))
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
    if can_split {
        menu = menu.child(div().my(px(4.)).h(px(1.)).bg(rgb(p.line))).child(
            div()
                .id("view-split-toggle")
                .map(|d| focus.track("view-split-toggle", d, p, cx))
                .role(Role::Switch)
                .aria_label("Split pane")
                .aria_toggled(is_split.into())
                .h(p.grow(30.))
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

fn render_sort_menu(
    ctrl: &FilesController,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let mut menu = div()
        .id("sort-popover")
        .w(p.grow(224.))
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
                .map(|d| focus.track(field.label(), d, p, cx))
                .h(p.grow(30.))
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
                .role(Role::RadioButton)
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
            .map(|d| focus.track("sort-hidden-toggle", d, p, cx))
            .role(Role::Switch)
            .aria_label("Show hidden")
            .aria_toggled(ctrl.saved.show_hidden.into())
            .h(p.grow(30.))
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

fn render_context_menu(
    ctrl: &FilesController,
    picking: bool,
    entry: &Entry,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let entry = entry.clone();
    let in_trash = ctrl.pane().location.is_trash();
    let is_pinned = ctrl.saved.pinned.iter().any(|x| x == &entry.path);
    let mut menu = div()
        .id("entry-actions")
        .overflow_y_scroll()
        .track_scroll(focus.scroll())
        .role(Role::Group)
        .aria_label(format!("Actions for {}", entry.name))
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
                .flex_shrink_0()
                .px(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(p.line))
                .mb(px(4.))
                .truncate()
                .text_size(p.interface.px(TEXT_LABEL))
                .font_weight(p.interface.emphasis())
                .text_color(rgb(p.signal_fg()))
                .child(entry.name.clone()),
        );

    focus.skip_label();
    let row = |cx: &mut Context<FilesApp>,
               focus: &mut ControlFocus,
               id: &'static str,
               label: &'static str,
               hint: &'static str| {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .aria_keyshortcuts(hint.replace("Ctrl+", "Control+").replace("Del", "Delete"))
            .map(|d| focus.track(id, d, p, cx))
            .h(p.grow(30.))
            .flex_shrink_0()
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
                row(cx, focus, "ctx-restore", "Restore", "Enter").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.restore_entry(&e1, cx);
                })),
            )
            .child(
                row(cx, focus, "ctx-del-perm", "Delete permanently", "Del").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.show_confirm_delete(e2.clone(), cx);
                    },
                )),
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
                row(
                    cx,
                    focus,
                    "ctx-open",
                    if entry.is_dir { "Open folder" } else { "Open" },
                    "Enter",
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.dismiss_overlay(cx);
                    this.open_entry(e_open.clone(), w, cx);
                })),
            )
            .child(
                row(cx, focus, "ctx-preview", "Quick preview", "Space").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.open_quick_preview_for(e_preview.clone(), cx);
                })),
            )
            .when(!picking, |menu| {
                menu.child(
                    row(cx, focus, "ctx-ask-agent", "Ask Agent", "Ctrl+Shift+A")
                        .on_click(cx.listener(|this, _, _, cx| this.ask_agent(cx))),
                )
            })
            .when_some(ctrl.theme_picture(picking), |menu, shown| {
                menu.child(
                    row(cx, focus, "ctx-theme", "Create theme…", "Ctrl+Shift+P").on_click(cx.listener(
                        move |this, _, _, cx| {
                            if this.controller.theme_picture(this.picker.is_some()).as_ref() == Some(&shown) {
                                this.create_theme(cx);
                            }
                        },
                    )),
                )
            })
            .when(ctrl.transfer_paths(picking).is_ok(), |menu| {
                menu.child(
                    row(cx, focus, "ctx-send-device", "Send to device…", "Ctrl+Shift+S")
                        .on_click(cx.listener(|this, _, _, cx| this.send_to_device(cx))),
                )
            })
            .map(|menu| {
                focus.skip_label();
                menu.child(div().my(px(4.)).h(px(1.)).flex_shrink_0().bg(rgb(p.line)))
            })
            .child(
                row(cx, focus, "ctx-rename", "Rename", "F2").on_click(cx.listener(move |this, _, w, cx| {
                    this.dismiss_overlay(cx);
                    this.rename_entry(e_rename.clone(), w, cx);
                })),
            )
            .child(
                row(cx, focus, "ctx-copy", "Copy", "Ctrl+C").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.copy_entry(e_copy.clone(), cx);
                })),
            )
            .when(!picking, |menu| {
                let entry = entry.clone();
                menu.child(
                    row(cx, focus, "ctx-copy-path", "Copy full path", "Ctrl+Alt+C").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.dismiss_overlay(cx);
                            this.copy_full_path(&entry, cx);
                        },
                    )),
                )
            })
            .child(
                row(cx, focus, "ctx-cut", "Cut", "Ctrl+X").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.cut_entry(e_cut.clone(), cx);
                })),
            )
            .child(
                row(cx, focus, "ctx-dup", "Duplicate", "Ctrl+D").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.duplicate_entry(e_dup.clone(), cx);
                })),
            )
            .when(Action::Extract.available(&entry), |menu| {
                menu.child(
                    row(cx, focus, "ctx-extract", "Extract here", "Ctrl+Shift+E").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.dismiss_overlay(cx);
                            this.run_archive(Action::Extract, vec![e_extract.path.clone()], cx);
                        },
                    )),
                )
            })
            .when(Action::Compress(Format::Zip).available(&entry), |menu| {
                menu.child(
                    row(cx, focus, "ctx-compress", "Compress…", "Ctrl+Shift+C").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.dismiss_overlay(cx);
                            this.choose_compression(e_compress.clone(), cx);
                        },
                    )),
                )
            })
            .when(ctrl.pane().location.directory().is_some(), |d| {
                d.child(
                    row(cx, focus, "ctx-paste", "Paste here", "Ctrl+V").on_click(cx.listener(|this, _, _, cx| {
                        this.dismiss_overlay(cx);
                        this.paste_into_active(cx);
                    })),
                )
            })
            .when(entry.is_dir, |d| {
                d.child(
                    row(
                        cx,
                        focus,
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
            .map(|menu| {
                focus.skip_label();
                menu.child(div().my(px(4.)).h(px(1.)).flex_shrink_0().bg(rgb(p.line)))
            })
            .child(
                row(cx, focus, "ctx-term", "Open terminal here", "Ctrl+Shift+T").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.dismiss_overlay(cx);
                        this.open_terminal_here(cx);
                    },
                )),
            )
            .child(
                row(cx, focus, "ctx-trash", "Move to Trash", "Del").on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.trash_entry(e_trash.clone(), cx);
                })),
            );
    }

    menu
}

/// Opens a `menu` of this `width` at its anchor, moved as little as keeps all of it in the window.
fn open_menu(
    menu: Stateful<Div>,
    width: Pixels,
    anchor: MenuAnchor,
    window: &Window,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let room = window.viewport_size() - size(px(2. * MENU_MARGIN), px(2. * MENU_MARGIN));
    let place = anchored().snap_to_window_with_margin(px(MENU_MARGIN));
    let place = match anchor {
        MenuAnchor::Pointer(at) => place.position(at),
        MenuAnchor::Beside(item) => place
            .attach(
                beside_menu(item, width, window.viewport_size().width, p),
                Anchor::TopRight,
            )
            .offset(point(px(MENU_MARGIN), px(0.))),
    };
    div()
        .id("ctx-backdrop")
        .occlude()
        .absolute()
        .inset_0()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, event: &MouseDownEvent, w, cx| this.move_context_menu(event.position, w, cx)),
        )
        .child(place.child(menu.occlude().w(width).max_w(room.width).max_h(room.height)))
}

fn compression_menu(count: usize, focus: &mut ControlFocus, p: UiPalette, cx: &mut Context<FilesApp>) -> Stateful<Div> {
    let title = format!("Compress {}", crate::fs_model::format_item_count(Some(count)));
    let mut card = div()
        .id("compression-format")
        .role(Role::Dialog)
        .aria_label(title.clone())
        .w(p.grow(320.))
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
        .child(div().font_weight(p.interface.emphasis()).child(title));
    for (id, label, key, format) in [
        ("archive-zip", "ZIP (.zip)", "Z", Format::Zip),
        ("archive-tar", "Zstandard tar (.tar.zst)", "T", Format::TarZst),
    ] {
        card = card.child(
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .aria_keyshortcuts(key)
                .map(|d| focus.track(id, d, p, cx))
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

fn render_confirm_delete(
    entry: &Entry,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let target = entry.clone();
    let message = format!("“{}” will be permanently removed and cannot be undone.", entry.name);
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
                .id("delete-question")
                .role(Role::AlertDialog)
                .aria_label(format!("Delete permanently? {message}"))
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
                        .child(message),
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
                                .role(Role::Button)
                                .aria_label("Cancel")
                                .map(|d| focus.track("del-cancel", d, p, cx))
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
                                .role(Role::Button)
                                .aria_label("Delete permanently")
                                .map(|d| focus.track("del-confirm", d, p, cx))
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
    ctrl: &FilesController,
    entry: &Entry,
    content: &QuickPreviewContent,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let body: AnyElement = if ctrl.can_preview_image(entry) {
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
    } else if entry.is_previewable_image() && !ctrl.image_probe.is_verified(&entry.path)
        || matches!(content, QuickPreviewContent::Loading)
    {
        div()
            .id("preview-loading")
            .role(Role::Status)
            .aria_label("Loading preview…")
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_size(p.interface.px(TEXT_BODY))
            .text_color(rgb(p.muted))
            .child("Loading preview…")
            .into_any_element()
    } else if let QuickPreviewContent::Ready(Some(text)) = content {
        div()
            .id("preview-text-scroll")
            .role(Role::Document)
            .aria_label("Text preview")
            .aria_value(text[..text.floor_char_boundary(2048)].to_owned())
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p(px(16.))
            .font(p.mono.font())
            .text_size(p.mono.px(TEXT_SUPPORTING))
            .text_color(rgb(p.text))
            .child(text.clone())
            .into_any_element()
    } else {
        div()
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
            .into_any_element()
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
                .id("quick-preview")
                .role(Role::Dialog)
                .aria_label(format!("Quick preview · {}", entry.name))
                .w(px(700.))
                .max_w_full()
                .h(px(520.))
                .max_h_full()
                .overflow_hidden()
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
                        .h(p.grow(40.))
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
                                        .id("preview-info")
                                        .role(Role::Status)
                                        .aria_label(entry.subtitle())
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
                            .map(|d| focus.track("close-preview", d, p, cx))
                            .aria_keyshortcuts("Escape")
                            .rounded(px(4.))
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx))),
                        ),
                )
                .child(body),
        )
}

fn render_help(focus: &mut ControlFocus, p: UiPalette, cx: &mut Context<FilesApp>) -> Stateful<Div> {
    let shortcuts = [
        ("Arrows, Enter", "Move and open"),
        ("F6", "Toolbar and sidebar"),
        ("Tab / Shift+Tab", "Next / previous control in menus"),
        ("Space", "Quick preview"),
        ("Backspace", "Parent folder"),
        ("Alt+Left / Alt+Right", "Back / Forward"),
        ("Ctrl+1 / 2 / 3", "Columns / List / Grid"),
        ("Ctrl+L", "Type a path"),
        ("/", "Search here and below"),
        ("Ctrl+C / X / V", "Copy, cut, paste"),
        ("Ctrl+Alt+C", "Copy full path"),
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
        ("Alt+Enter", "Menu beside the selected item"),
        ("Ctrl+Shift+S", "Send selection to a device"),
        ("Ctrl+Shift+A", "Ask Agent about selected paths"),
        ("Ctrl+Shift+T / Ctrl+Q", "Open terminal / Quit"),
    ];
    let mut rows = div()
        .id("shortcut-rows")
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(6.));
    for (keys, desc) in shortcuts {
        rows = rows.child(
            div()
                .id(keys)
                .role(Role::Label)
                .aria_label(format!("{keys} · {desc}"))
                .flex_shrink_0()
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
                .id("keyboard-shortcuts")
                .role(Role::Dialog)
                .aria_label("Keyboard shortcuts")
                .w(px(520.))
                .max_w_full()
                .max_h_full()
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
                            .map(|d| focus.track("close-help", d, p, cx))
                            .aria_keyshortcuts("Escape")
                            .rounded(px(4.))
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx))),
                        ),
                )
                .child(rows),
        )
}
