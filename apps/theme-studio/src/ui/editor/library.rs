// SPDX-License-Identifier: MIT
use super::super::{Action, ButtonLabel, ControlSpec, Start, Studio, StudioControl as Control, WorkingTheme};
use super::{swatches, toggled};
use crowbar_ui::{Icon, bind_activate, compact};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

pub(super) const WIDTH: f32 = 218.;

impl Studio {
    fn library_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let rows = self.library.rows().len();
        if !self.interactive() || rows == 0 || e.keystroke.modifiers.modified() {
            return;
        }
        self.library.index = match e.keystroke.key.as_str() {
            "up" => self.library.index.saturating_sub(1),
            "down" => (self.library.index + 1).min(rows - 1),
            "home" => 0,
            "end" => rows - 1,
            _ => return,
        };
        self.library.scroll.scroll_to_item(self.library.index);
        self.browse(w, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&mut self, i: usize, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let enabled = self.interactive();
        let entry = &self.library.rows()[i];
        let id = entry.theme.id.clone();
        let name = entry.theme.name.clone();
        let hidden = entry.hidden;
        let active = !hidden && self.active == id;
        let open = self.design.as_ref().and_then(WorkingTheme::id) == Some(&id);
        let note = if hidden {
            Some("Restore")
        } else {
            entry.modified.then_some("Edited")
        };
        let tone = entry.theme.appearance.label();
        let caption = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(swatches(p, &entry.theme.colors, 14., 9.))
            .when_some(note, |d, note| {
                d.child(
                    div()
                        .text_size(p.interface.px(11.))
                        .text_color(rgb(p.muted))
                        .child(note),
                )
            });
        let handle = self
            .controls
            .handle(Control::Row(id.clone()), cx)
            .tab_stop(enabled && self.library.index == i);
        let focused = handle.is_focused(w);
        let label = if hidden {
            format!("Restore {name}")
        } else if active {
            format!("{name} · Active")
        } else {
            format!("Open {name}")
        };
        let row = div()
            .id(("library-choice", i))
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_value(if entry.modified {
                format!("{tone} · Edited")
            } else {
                tone.to_owned()
            })
            .when(!hidden, |d| d.aria_toggled(toggled(open)))
            .aria_disabled(!enabled)
            .track_focus(&handle)
            .w_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(5.))
            .px(px(8.))
            .h(p.grow(54.))
            .rounded(px(8.))
            .when(open, |d| d.bg(rgba(p.selection_bg())))
            .border_2()
            .border_color(if focused {
                rgb(p.focus).into()
            } else {
                transparent_black()
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .when(!open, |d| d.hover(move |h| h.bg(rgb(p.surface_elevated))))
            })
            .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(p.interface.emphasis())
                            .child(name),
                    )
                    .when(active, |d| {
                        d.child(p.icon(Icon::Check, compact::signal(p), 15.).flex_none())
                    }),
            )
            .child(caption);
        let target = cx.weak_entity();
        bind_activate(row, enabled, move |w, cx| {
            let _ = target.update(cx, |s, cx| {
                s.library.index = i;
                handle.focus(w, cx);
                let action = if hidden {
                    Action::Restore(id.clone())
                } else {
                    Action::Start(Start::Open(id.clone()))
                };
                s.execute(action, w, cx);
                cx.notify();
            });
        })
    }

    fn library_icon(&mut self, spec: ControlSpec, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.control(spec, w, cx).w(px(28.)).px_0()
    }

    pub(super) fn library_view(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let height = w.viewport_size().height;
        let short = height < px(260.);
        let hidden = self.library.hidden;
        let footer =
            self.decision.is_some() || self.design.is_some() && self.library.sidebar || !self.message.is_empty();
        if let Some((old_height, had_footer)) = self.library.view.replace((height, footer))
            && (height < old_height || (footer && !had_footer))
        {
            self.library.scroll.scroll_to_item(self.library.index);
        }
        let mut header = div().flex().items_center().gap(px(4.)).flex_shrink_0();
        if hidden {
            header = header.child(
                self.library_icon(
                    ControlSpec::new(
                        "library-themes",
                        Control::Hidden,
                        ButtonLabel::icon(Icon::ArrowLeft, "Back to themes"),
                        Action::Hidden,
                    ),
                    w,
                    cx,
                )
                .tooltip(|w, cx| Tooltip::new("Back to themes · Esc").build(w, cx)),
            );
        } else if short && self.library.standalone() {
            header = header.child(
                self.library_icon(
                    ControlSpec::new(
                        "library-back",
                        Control::Library,
                        ButtonLabel::icon(Icon::ArrowLeft, "Back to editor"),
                        Action::Back,
                    ),
                    w,
                    cx,
                )
                .tooltip(|w, cx| Tooltip::new("Back to editor · Esc").build(w, cx)),
            );
        }
        let title = if hidden { "Hidden themes" } else { "Themes" };
        header = header.child(
            div()
                .id("library-title")
                .role(Role::Heading)
                .aria_label(title)
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(p.interface.emphasis())
                .child(title),
        );
        if !hidden {
            header = header.child(
                self.library_icon(
                    ControlSpec::new(
                        "install-theme",
                        Control::Install,
                        ButtonLabel::icon(Icon::FolderPlus, "Install theme…"),
                        Action::Install,
                    ),
                    w,
                    cx,
                )
                .aria_keyshortcuts("Control+I")
                .aria_description("Choose theme.json in a local folder for review.")
                .tooltip(|w, cx| Tooltip::new("Install theme… · Choose theme.json · Ctrl+I").build(w, cx)),
            );
        }
        header = header.child(
            self.library_icon(
                ControlSpec::new(
                    "refresh-themes",
                    Control::Refresh,
                    ButtonLabel::icon(Icon::Refresh, "Refresh library"),
                    Action::Refresh,
                ),
                w,
                cx,
            )
            .tooltip(|w, cx| Tooltip::new("Refresh library · Ctrl+R").build(w, cx)),
        );
        let mut list = div()
            .id("library")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.library.scroll)
            .on_key_down(cx.listener(Self::library_key));
        for i in 0..self.library.rows().len() {
            list = list.child(self.row(i, w, cx));
        }
        let deleted = self.library.deleted();
        div()
            .flex_shrink_0()
            .track_focus(&self.library_focus)
            .when(self.library.sidebar, |d| d.w(px(WIDTH)))
            .when(!self.library.sidebar, Styled::w_full)
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(p.surface))
            .when(short, |d| d.px(px(4.)).gap(px(2.)))
            .when(!short, |d| d.p(px(12.)).gap(px(8.)))
            .child(header)
            .child(list)
            .when(deleted > 0 && !hidden, |d| {
                d.child(
                    self.control(
                        ControlSpec::new(
                            "hidden-themes",
                            Control::Hidden,
                            format!("Hidden themes ({deleted})"),
                            Action::Hidden,
                        ),
                        w,
                        cx,
                    )
                    .tooltip(|w, cx| Tooltip::new("Restore a theme you deleted").build(w, cx)),
                )
            })
    }
}
