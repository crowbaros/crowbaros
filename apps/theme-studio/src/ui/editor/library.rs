// SPDX-License-Identifier: MIT
use super::super::{Action, ButtonLabel, ControlSpec, Section, Start, Studio, StudioControl as Control};
use super::{swatches, toggled};
use crowbar_ui::{Icon, UiPalette, bind_activate, compact};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

pub(super) const WIDTH: f32 = 218.;

impl Studio {
    pub(super) fn duplicate_selected(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.library.section == Section::Themes
            && let Some(theme) = self.library.themes.get(self.library.index)
        {
            self.execute(Action::Start(Start::Duplicate(theme.id.clone())), w, cx);
        }
    }

    fn library_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.interactive() || self.library.row_count() == 0 || e.keystroke.modifiers.modified() {
            return;
        }
        let last = self.library.row_count() - 1;
        self.library.index = match e.keystroke.key.as_str() {
            "up" => self.library.index.saturating_sub(1),
            "down" => (self.library.index + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        self.library.scroll.scroll_to_item(self.library.index);
        self.browse(self.library.section, w, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&mut self, i: usize, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let enabled = self.interactive();
        let current = self.library.index == i;
        let (id, name, caption, active) = match self.library.section {
            Section::Themes => {
                let theme = &self.library.themes[i];
                (
                    theme.id.clone(),
                    theme.name.clone(),
                    swatches(p, &theme.colors, 19., 9.),
                    self.is_active(theme),
                )
            }
            Section::Drafts => {
                let summary = &self.library.drafts[i];
                let info = &summary.info;
                let caption = if info.suggestion.is_some() {
                    let colors = summary.colors_for(info.variant);
                    let group = self.library.suggestions(i);
                    let caption = if self.library.sidebar {
                        "Suggestion".to_owned()
                    } else {
                        format!("{} of {}", i - group.start + 1, group.len())
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(swatches(p, &colors, 10., 10.))
                        .child(
                            div()
                                .text_size(p.interface.px(11.))
                                .text_color(rgb(p.muted))
                                .child(caption),
                        )
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            compact::color_sample(p, summary.result_accent.rgb())
                                .size(px(10.))
                                .rounded_full(),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(p.interface.px(12.))
                                .text_color(rgb(p.muted))
                                .child(if info.artwork {
                                    "Review artwork".into()
                                } else {
                                    format!("{} · {}", info.study.label(), info.variant.label())
                                }),
                        )
                };
                (
                    info.id.clone(),
                    info.name.clone(),
                    caption,
                    self.design.as_ref().and_then(|d| d.id()) == Some(&info.id),
                )
            }
        };
        let key = Control::Row(self.library.section, id.clone());
        let handle = self.controls.handle(key, cx).tab_stop(enabled && current);
        let focused = handle.is_focused(w);
        let label = match self.library.section {
            Section::Themes if active => format!("{name} · Active"),
            Section::Themes => format!("Select {name}"),
            Section::Drafts => format!("Open draft {name}"),
        };
        let row = div()
            .id(("library-choice", i))
            .role(Role::Button)
            .aria_label(label.clone())
            .when(self.library.section == Section::Drafts, |d| {
                let row = &self.library.drafts[i];
                d.aria_value(format!(
                    "{} · {} · {}",
                    if row.info.artwork {
                        "Review artwork"
                    } else if row.info.suggestion.is_some() {
                        "Suggestion"
                    } else {
                        row.info.study.label()
                    },
                    row.info.variant.label(),
                    row.result_accent
                ))
            })
            .aria_toggled(toggled(current))
            .aria_disabled(!enabled)
            .track_focus(&handle)
            .w_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(5.))
            .px(px(8.))
            .h(px(54.))
            .rounded(px(8.))
            .when(current, |d| d.bg(rgba(p.selection_bg())))
            .border_2()
            .border_color(if focused {
                rgb(p.focus).into()
            } else {
                transparent_black()
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .when(!current, |d| d.hover(move |h| h.bg(rgb(p.surface_elevated))))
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
                if s.library.section == Section::Drafts {
                    s.execute(Action::Start(Start::Open(id.clone())), w, cx);
                }
                cx.notify();
            });
        })
    }

    pub(super) fn suggestions(&mut self, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let enabled = self.interactive();
        let group = self.library.suggestions(self.library.index);
        let tile_width = ((width - 48.) / group.len().max(1) as f32).min(284.);
        let mut tiles = div().flex().gap(px(8.)).items_center();
        for (slot, i) in group.enumerate() {
            let row = &self.library.drafts[i];
            let info = &row.info;
            let name = info.name.clone();
            let id = info.id.clone();
            let colors = row.colors_for(info.variant);
            let display = self.samples.display(p, info.variant, &colors);
            let label = format!("Edit {name}");
            let value = format!(
                "{} · Canvas {} · Accent {}",
                info.variant.label(),
                crowbar_theme::hex(colors.canvas),
                crowbar_theme::hex(colors.accent)
            );
            let handle = self.controls.handle(Control::Suggestion(slot), cx).tab_stop(enabled);
            let focused = handle.is_focused(w);
            let current = self.library.index == i;
            let tile = div()
                .id(("suggestion", slot))
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_value(value)
                .aria_toggled(toggled(current))
                .aria_disabled(!enabled)
                .track_focus(&handle)
                .map(|d| crowbar_ui::scroll::target(d, focused))
                .w(px(tile_width))
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .p(px(4.))
                .gap(px(8.))
                .rounded(px(10.))
                .map(|d| compact::choice_frame(d, p, current, focused))
                .when(enabled, |d| d.cursor_pointer().hover(|h| h.bg(rgb(p.surface))))
                .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
                .child(crowbar_ui::desktop_scene(
                    None,
                    UiPalette::from_display(&display),
                    tile_width - 12.,
                ))
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .font_weight(p.interface.emphasis())
                        .child(name),
                )
                .child(swatches(p, &colors, 15., 10.));
            let target = cx.weak_entity();
            tiles = tiles.child(bind_activate(tile, enabled, move |w, cx| {
                let _ = target.update(cx, |s, cx| {
                    s.library.reveal(Section::Drafts, Some(&id));
                    s.execute(Action::Start(Start::Open(id.clone())), w, cx);
                });
            }));
        }
        let notice = self.samples.notice(p.contrast);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .text_size(p.interface.px(23.))
                    .font_weight(p.interface.emphasis())
                    .child("Warmer versions"),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .child("Choose a draft to edit or compare. Your fonts stay in place."),
            )
            .child(tiles)
            .when_some(notice, |d, note| {
                d.child(
                    div()
                        .text_color(rgb(p.muted))
                        .text_size(p.interface.px(12.))
                        .child(format!("{note} · Swatches show the draft colors.")),
                )
            })
    }

    fn theme_actions(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let Some(theme) = self.library.themes.get(self.library.index) else {
            return div();
        };
        let (id, personal) = (theme.id.clone(), !theme.builtin);
        let active = self.is_active(theme);
        let installed = self.paths.theme_store().release_id(theme).is_some();
        let small = w.viewport_size().width < px(340.) || self.library.sidebar;
        let duplicate = self
            .control(
                ControlSpec::new(
                    "duplicate-theme",
                    Control::Duplicate,
                    if small {
                        ButtonLabel::icon(Icon::Copy, "Duplicate")
                    } else {
                        ButtonLabel::leading(Icon::Copy, "Duplicate")
                    },
                    Action::Start(Start::Duplicate(id.clone())),
                ),
                w,
                cx,
            )
            .px(px(4.))
            .when(small, |d| d.w(px(28.)).px_0())
            .tooltip(|w, cx| Tooltip::new("Duplicate the selected theme · Ctrl+D").build(w, cx));
        let warmer = self
            .control(
                ControlSpec::new("suggest-themes", Control::Suggest, "Warmer", Action::Suggest),
                w,
                cx,
            )
            .aria_label("Three warmer versions")
            .aria_keyshortcuts("Control+Shift+D")
            .px(px(4.))
            .tooltip(|w, cx| Tooltip::new("Three warmer drafts · Ctrl+Shift+D").build(w, cx));
        let apply = self
            .control(
                ControlSpec::new("apply-theme", Control::Apply, "Apply", Action::Apply(id.clone())).enabled(!active),
                w,
                cx,
            )
            .px(px(4.));
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(px(4.))
            .child(duplicate)
            .child(apply)
            .child(warmer)
            .when(installed, |d| {
                let action = super::super::versions::Command::Open;
                d.child(
                    self.control(
                        ControlSpec::new(
                            "theme-versions",
                            Control::Version(action),
                            if small {
                                ButtonLabel::icon(Icon::Clock, "Theme versions…")
                            } else {
                                ButtonLabel::leading(Icon::Clock, "Theme versions…")
                            },
                            Action::Version(action),
                        ),
                        w,
                        cx,
                    )
                    .when(small, |b| b.w(px(28.)).px_0())
                    .aria_keyshortcuts("Control+U")
                    .tooltip(|w, cx| Tooltip::new("Review updates, pin or roll back · Ctrl+U").build(w, cx)),
                )
            })
            .when(personal, |d| {
                d.child(
                    self.control(
                        ControlSpec::new(
                            "delete-theme",
                            Control::Delete,
                            ButtonLabel::icon(Icon::Trash, "Delete selected theme"),
                            Action::Delete(id),
                        ),
                        w,
                        cx,
                    )
                    .w(px(28.))
                    .px_0()
                    .tooltip(|w, cx| Tooltip::new("Delete theme…").build(w, cx)),
                )
            })
    }

    pub(super) fn library_view(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let height = w.viewport_size().height;
        let short = height < px(260.);
        let small = w.viewport_size().width < px(420.) || self.library.sidebar;
        let tight = w.viewport_size().width < px(260.) || self.library.sidebar;
        let footer =
            self.decision.is_some() || self.design.is_some() && self.library.sidebar || !self.message.is_empty();
        if let Some((old_height, had_footer)) = self.library.view.replace((height, footer))
            && (height < old_height || (footer && !had_footer))
        {
            self.library.scroll.scroll_to_item(self.library.index);
        }
        let mut tabs = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .when(tight, |d| d.gap(px(1.)))
            .flex_shrink_0();
        if short && self.library.standalone() {
            tabs = tabs.child(
                self.control(
                    ControlSpec::new(
                        "library-back",
                        Control::Library,
                        ButtonLabel::icon(Icon::ArrowLeft, "Back to editor"),
                        Action::Back,
                    ),
                    w,
                    cx,
                )
                .w(px(26.))
                .px_0()
                .tooltip(|w, cx| Tooltip::new("Back to editor · Esc").build(w, cx)),
            );
        }
        for (key, section, title, help) in [
            (
                "themes-section",
                Section::Themes,
                "Themes",
                "Installed themes · Ctrl+Shift+B",
            ),
            ("drafts-section", Section::Drafts, "Drafts", "Saved drafts · Ctrl+B"),
        ] {
            let selected = section == self.library.section;
            tabs = tabs.child(
                self.control(
                    ControlSpec::new(key, Control::Section(section), title, Action::Browse(section)),
                    w,
                    cx,
                )
                .px(px(8.))
                .when(small, |d| d.px(px(4.)).text_size(p.interface.px(12.)))
                .when(tight, |d| d.px(px(2.)))
                .aria_toggled(toggled(selected))
                .when(selected, |b| {
                    b.bg(rgb(p.surface_elevated)).text_color(rgb(compact::signal(p)))
                })
                .tooltip(move |w, cx| Tooltip::new(help).build(w, cx)),
            );
        }
        tabs = tabs.child(div().flex_1());
        if self.library.section == Section::Themes {
            let install = self
                .control(
                    ControlSpec::new(
                        "install-theme",
                        Control::Install,
                        if small {
                            ButtonLabel::icon(Icon::FolderPlus, "Install theme…")
                        } else {
                            ButtonLabel::leading(Icon::FolderPlus, "Install theme…")
                        },
                        Action::Install,
                    ),
                    w,
                    cx,
                )
                .when(small, |d| d.w(px(26.)).px_0())
                .aria_keyshortcuts("Control+I")
                .aria_description("Choose theme.json in a local folder for review.")
                .tooltip(|w, cx| Tooltip::new("Install theme… · Choose theme.json · Ctrl+I").build(w, cx));
            tabs = tabs.child(install);
        }
        let refresh = self
            .control(
                ControlSpec::new(
                    "refresh-themes",
                    Control::Refresh,
                    ButtonLabel::icon(Icon::Refresh, "Refresh library"),
                    Action::Refresh,
                ),
                w,
                cx,
            )
            .w(px(if tight { 26. } else { 30. }))
            .px_0()
            .tooltip(|w, cx| Tooltip::new("Refresh library · Ctrl+R").build(w, cx));
        let mut list = div()
            .id("library")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.library.scroll)
            .on_key_down(cx.listener(Self::library_key));
        for i in 0..self.library.row_count() {
            list = list.child(self.row(i, w, cx));
        }
        if self.library.section == Section::Drafts && self.library.drafts.is_empty() {
            let notice = "Your saved drafts will appear here.";
            list = list.child(
                div()
                    .id("empty-drafts")
                    .role(Role::Status)
                    .aria_label(notice)
                    .p(px(8.))
                    .text_color(rgb(p.muted))
                    .child(notice),
            );
        }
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
            .child(tabs.child(refresh))
            .child(list)
            .when(self.library.section == Section::Themes, |d| {
                d.child(self.theme_actions(w, cx))
            })
            .when(self.library.request().is_some(), |d| {
                d.child(
                    self.control(
                        ControlSpec::new("dismiss-suggestions", Control::Dismiss, "Dismiss set…", Action::Dismiss),
                        w,
                        cx,
                    )
                    .aria_label("Dismiss suggestions…")
                    .tooltip(|w, cx| Tooltip::new("Dismiss the remaining suggestions in this set").build(w, cx)),
                )
            })
    }
}
