// SPDX-License-Identifier: MIT
use super::{
    Action, AddImage, Appearance, BackTab, CancelClose, ChooseImage, ControlSpec, Pick, Quit, RefreshThemes, SaveTheme,
    Studio, StudioControl as Control, Tab, ThemeColors, ToggleMode,
};
use crowbar_ui::{
    ButtonLabel, Icon, UiPalette, bind_activate, compact, confirm_bar, desktop_scene, status_footer, window_controls,
};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

const LIBRARY_WIDTH: f32 = 222.;

fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

fn swatches(p: UiPalette, c: &ThemeColors, width: f32, height: f32) -> Div {
    div().flex().gap(px(4.)).children(
        [c.canvas, c.surface, c.text, c.accent, c.danger, c.success]
            .into_iter()
            .map(|color| {
                compact::color_sample(p, color)
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(3.))
            }),
    )
}

fn heading(p: UiPalette, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(p.interface.px(15.))
        .font_weight(p.interface.emphasis())
        .child(text.into())
}

impl Studio {
    fn interactive(&self) -> bool {
        !self.busy && !self.draft.confirming_close && self.confirm_delete.is_none()
    }

    fn tab(&mut self, backwards: bool, w: &mut Window, cx: &mut Context<Self>) {
        let prompt = if self.draft.confirming_close {
            Some((Control::KeepEditing, Control::DiscardClose))
        } else if self.confirm_delete.is_some() {
            Some((Control::CancelDelete, Control::ConfirmDelete))
        } else {
            None
        };
        if let Some((cancel, confirm)) = prompt {
            let cancel = self.controls.handle(cancel, cx);
            if cancel.is_focused(w) {
                self.controls.handle(confirm, cx).focus(w, cx);
            } else {
                cancel.focus(w, cx);
            }
            return;
        }
        if backwards {
            w.focus_prev(cx);
        } else {
            w.focus_next(cx);
        }
        let focused = |key| self.controls.get(&key).is_some_and(|h| h.is_focused(w));
        if let Some(i) = (0..self.backgrounds.len()).find(|&i| focused(Control::Wallpaper(i))) {
            self.artwork_scroll.scroll_to_item(i);
        }
        if let Some(i) = self.themes.iter().position(|theme| {
            focused(Control::ApplyTheme(theme.id.clone()))
                || (!theme.builtin && focused(Control::DeleteTheme(theme.id.clone())))
        }) {
            self.library_scroll.scroll_to_item(i);
        }
    }

    fn library_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.interactive() || self.themes.is_empty() || e.keystroke.modifiers.modified() {
            return;
        }
        let last = self.themes.len() - 1;
        let i = match e.keystroke.key.as_str() {
            "up" => self.library_index.saturating_sub(1),
            "down" => (self.library_index + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        self.library_index = i;
        self.library_scroll.scroll_to_item(i);
        self.controls
            .handle(Control::ApplyTheme(self.themes[i].id.clone()), cx)
            .focus(w, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn library(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let height = w.viewport_size().height;
        let footer = self.confirm_delete.is_some() || !self.backgrounds.is_empty() || !self.message.is_empty();
        if let Some((old_height, had_footer)) = self.library_view.replace((height, footer))
            && (height < old_height || (footer && !had_footer))
        {
            self.library_scroll.scroll_to_item(self.library_index);
        }
        let enabled = self.interactive();
        let refresh = self
            .control(
                ControlSpec::new(
                    "refresh-themes",
                    Control::Refresh,
                    ButtonLabel::icon(Icon::Refresh, "Refresh themes"),
                    Action::Refresh,
                ),
                w,
                cx,
            )
            .w(px(32.))
            .px_0()
            .tooltip(|w, cx| Tooltip::new("Refresh themes · Ctrl+R").build(w, cx));
        let mut list = div()
            .id("themes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.library_scroll)
            .on_key_down(cx.listener(Self::library_key));
        for i in 0..self.themes.len() {
            let theme = &self.themes[i];
            let id = theme.id.clone();
            let name = theme.name.clone();
            let active = id == self.active;
            let key = Control::ApplyTheme(id.clone());
            let handle = self
                .controls
                .handle(key, cx)
                .tab_stop(enabled && i == self.library_index);
            let focused = handle.is_focused(w);
            let label = if active {
                format!("{name} · Active")
            } else {
                format!("Apply {name}")
            };
            let apply = div()
                .id(("theme-apply", i))
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_disabled(!enabled)
                .track_focus(&handle)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(5.))
                .px_2()
                .h(px(56.))
                .rounded(px(8.))
                .when(active, |d| d.bg(rgba(p.selection_bg())))
                .border_2()
                .border_color(if focused {
                    rgb(p.focus).into()
                } else {
                    transparent_black()
                })
                .when(enabled, |d| {
                    d.cursor_pointer().hover(move |h| h.bg(rgb(p.surface_elevated)))
                })
                .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .font_weight(p.interface.emphasis())
                                .child(name),
                        )
                        .when(active, |d| {
                            d.child(p.icon(Icon::Check, compact::signal(p), 15.).flex_none())
                        }),
                )
                .child(swatches(p, &theme.colors, 19., 9.));
            let target = cx.weak_entity();
            let selected = id.clone();
            let apply = bind_activate(apply, enabled, move |w, cx| {
                let _ = target.update(cx, |s, cx| {
                    s.library_index = i;
                    handle.focus(w, cx);
                    s.execute(Action::Apply(selected.clone()), w, cx);
                });
            });
            let mut row = div().flex().items_center().gap_1().pb_1().child(apply);
            if !theme.builtin {
                let remove = self
                    .control(
                        ControlSpec::new(
                            ("theme-delete", i),
                            Control::DeleteTheme(id.clone()),
                            ButtonLabel::icon(Icon::Trash, format!("Delete {}", self.themes[i].name)),
                            Action::Delete(id),
                        ),
                        w,
                        cx,
                    )
                    .w(px(28.))
                    .px_0()
                    .tooltip(|w, cx| Tooltip::new("Delete theme…").build(w, cx));
                row = row.child(remove);
            }
            list = list.child(row);
        }
        div()
            .flex_shrink_0()
            .w(px(LIBRARY_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(p.surface))
            .px_3()
            .pt_3()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl_2()
                    .child(heading(p, "Installed themes"))
                    .child(refresh),
            )
            .child(list)
    }

    fn choose_source(&mut self, empty: bool, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = if empty { "Choose image…" } else { "Change image…" };
        self.control(
            ControlSpec::new("extract-colors", Control::Extract, title, Action::Choose(Pick::Source)).primary(empty),
            w,
            cx,
        )
        .tooltip(|w, cx| Tooltip::new("Choose a picture and extract its colors · Ctrl+O").build(w, cx))
    }

    fn start(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .gap_3()
            .child(div().mb_2().child(desktop_scene(None, p, 252.)))
            .child(
                div()
                    .text_size(p.interface.px(23.))
                    .font_weight(p.interface.emphasis())
                    .child("Start with a picture"),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .child("Choose an image to build a palette from its colors."),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(self.choose_source(true, w, cx))
                    .child(compact::keycap("Ctrl+O", p)),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .text_size(p.interface.px(12.))
                    .child("PNG, JPEG, WebP, GIF, BMP or TIFF"),
            )
    }

    fn palette_editor(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut modes = div().flex().gap_1().rounded(px(9.)).p(px(3.)).bg(rgb(p.surface));
        for (id, mode, text) in [
            ("mode-dark", Appearance::Dark, "Dark"),
            ("mode-light", Appearance::Light, "Light"),
        ] {
            let active = mode == self.appearance;
            let label = if active {
                ButtonLabel::leading(Icon::Check, text)
            } else {
                text.into()
            };
            modes = modes.child(
                self.control(
                    ControlSpec::new(id, Control::Mode(mode), label, Action::Mode(mode)),
                    w,
                    cx,
                )
                .aria_toggled(toggled(active))
                .px_1()
                .w(p.interface.px(72.))
                .when(active, |b| {
                    b.bg(rgba(p.selection_bg())).text_color(rgb(compact::signal(p)))
                })
                .tooltip(|w, cx| Tooltip::new("Toggle light or dark · Ctrl+L").build(w, cx)),
            );
        }
        let mut accents = div().flex().flex_wrap().gap(px(3.));
        for (i, color) in self.candidates.iter().copied().enumerate() {
            let enabled = self.interactive();
            let handle = self.controls.handle(Control::Accent(color), cx).tab_stop(enabled);
            let selected = color == self.chosen_accent;
            let focused = handle.is_focused(w);
            let description = format!("Accent {}", crowbar_theme::hex(color));
            let swatch = div()
                .id(("accent", i))
                .role(Role::Button)
                .aria_label(description.clone())
                .aria_toggled(toggled(selected))
                .aria_disabled(!enabled)
                .track_focus(&handle)
                .size(px(28.))
                .p(px(2.))
                .rounded_full()
                .border_2()
                .border_color(if focused {
                    rgb(p.focus).into()
                } else {
                    transparent_black()
                })
                .when(enabled, |d| {
                    d.cursor_pointer().hover(move |d| d.bg(rgb(p.surface_elevated)))
                })
                .tooltip(move |w, cx| Tooltip::new(description.clone()).build(w, cx))
                .child(
                    compact::color_sample(p, color)
                        .size_full()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |d| {
                            let ink = crowbar_theme::ensure_contrast(crowbar_theme::contrast_fg(color), color, 4.5);
                            d.child(p.icon(Icon::Check, ink, 14.))
                        }),
                );
            let target = cx.weak_entity();
            accents = accents.child(bind_activate(swatch, enabled, move |w, cx| {
                let _ = target.update(cx, |s, cx| s.execute(Action::Accent(color), w, cx));
            }));
        }
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(heading(p, "Theme name"))
            .child(crowbar_ui::component_input(&self.name, w, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(p, "Appearance"))
                    .child(modes),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(p, "Accent"))
                    .child(
                        div()
                            .font(p.mono.font())
                            .text_size(p.mono.px(12.))
                            .text_color(rgb(p.muted))
                            .child(crowbar_theme::hex(self.colors.accent)),
                    ),
            )
            .child(accents)
    }

    fn wallpapers(&mut self, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let count = self.backgrounds.len();
        let enabled = self.interactive();
        let add = self
            .control(
                ControlSpec::new(
                    "add-background",
                    Control::AddBackground,
                    "Add image…",
                    Action::Choose(Pick::Extra),
                )
                .enabled(count < 16),
                w,
                cx,
            )
            .tooltip(|w, cx| Tooltip::new("Add a wallpaper · Ctrl+Shift+O").build(w, cx));
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(heading(p, "Wallpapers"))
            .child(div().text_color(rgb(p.muted)).child(format!("{count} / 16")))
            .child(div().flex_1())
            .when(count > 1, |d| {
                d.child(
                    self.control(
                        ControlSpec::new(
                            "remove-bg",
                            Control::RemoveBackground,
                            "Remove",
                            Action::Remove(self.selected),
                        ),
                        w,
                        cx,
                    )
                    .tooltip(|w, cx| Tooltip::new("Remove the selected wallpaper").build(w, cx)),
                )
            })
            .child(add);
        let mut strip = div()
            .id("wallpapers")
            .w_full()
            .flex()
            .gap_2()
            .overflow_x_scroll()
            .track_scroll(&self.artwork_scroll);
        let tile_width = ((width - 24.) / 4.).clamp(112., 164.);
        for (i, item) in self.backgrounds.iter().enumerate() {
            let handle = self.controls.handle(Control::Wallpaper(i), cx).tab_stop(enabled);
            let selected = self.selected == i;
            let name = item.name();
            let tile = div()
                .id(("wallpaper", i))
                .role(Role::Button)
                .aria_label(name.clone())
                .aria_toggled(toggled(selected))
                .aria_disabled(!enabled)
                .track_focus(&handle)
                .flex_shrink_0()
                .w(px(tile_width))
                .p(px(4.))
                .rounded(px(10.))
                .flex()
                .flex_col()
                .gap_1()
                .border_2()
                .border_color(if handle.is_focused(w) {
                    rgb(p.focus).into()
                } else {
                    transparent_black()
                })
                .when(enabled, |d| {
                    d.cursor_pointer().hover(move |d| d.bg(rgb(p.surface_elevated)))
                })
                .child(
                    img(item.preview.clone())
                        .w_full()
                        .h(px((tile_width - 12.) * 9. / 16.))
                        .rounded(px(6.))
                        .object_fit(ObjectFit::Cover),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(selected, |d| {
                            d.child(p.icon(Icon::Check, compact::signal(p), 14.).flex_none())
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(p.interface.px(12.))
                                .child(name),
                        ),
                );
            let target = cx.weak_entity();
            strip = strip.child(bind_activate(tile, enabled, move |w, cx| {
                let _ = target.update(cx, |s, cx| s.execute(Action::Show(i), w, cx));
            }));
        }
        div().flex().flex_col().gap_2().child(header).child(strip)
    }

    fn draft_editor(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let width = (f32::from(w.viewport_size().width) - LIBRARY_WIDTH - 48.).clamp(480., 920.);
        let scene_width = (width * 0.46).clamp(218., 406.);
        let palette = self.preview_palette();
        let notice = palette.contrast.notice().or(self.studio_mode.then_some("Studio Mode"));
        let scene = desktop_scene(
            Some(self.backgrounds[self.selected].preview.clone()),
            palette,
            scene_width,
        );
        let sample = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_3()
            .w(px(scene_width))
            .child(scene)
            .when_some(notice, |d, note| {
                d.child(div()
                    .id("preview-access")
                    .role(Role::Status)
                    .aria_label(note)
                    .aria_description("The desktop preview follows your display settings. Swatches show the theme's original colors.")
                    .text_size(self.palette.interface.px(12.))
                    .text_color(rgb(self.palette.muted))
                    .child(note))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(swatches(self.palette, &self.colors, 14., 14.))
                    .child(self.choose_source(false, w, cx)),
            );
        let controls = self.palette_editor(w, cx);
        div().w_full().flex().flex_col().items_center().p_6().child(
            div()
                .w(px(width))
                .flex()
                .flex_col()
                .gap_6()
                .child(div().flex().gap_6().child(sample).child(controls))
                .child(self.wallpapers(width, w, cx)),
        )
    }

    fn footer(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let footer = if self.draft.confirming_close {
            let keep = self.control(
                ControlSpec::new(
                    "keep-editing",
                    Control::KeepEditing,
                    "Keep editing",
                    Action::KeepEditing,
                ),
                w,
                cx,
            );
            let discard = self.control(
                ControlSpec::new(
                    "discard-close",
                    Control::DiscardClose,
                    "Discard & close",
                    Action::DiscardClose,
                ),
                w,
                cx,
            );
            confirm_bar("Discard this unsaved theme?", p, keep, discard)
        } else if let Some(id) = self.confirm_delete.clone() {
            let Some(theme) = self.themes.iter().find(|t| t.id == id) else {
                return div();
            };
            let question = format!("Delete “{}” and its copied wallpapers?", theme.name);
            let cancel = self.control(
                ControlSpec::new("cancel-delete", Control::CancelDelete, "Cancel", Action::CancelDelete),
                w,
                cx,
            );
            let delete = self.control(
                ControlSpec::new(
                    "confirm-delete",
                    Control::ConfirmDelete,
                    "Delete theme",
                    Action::Delete(id),
                ),
                w,
                cx,
            );
            confirm_bar(question, p, cancel, delete)
        } else {
            let has_draft = !self.backgrounds.is_empty();
            if !has_draft && self.message.is_empty() {
                return div();
            }
            status_footer(self.message.clone(), p)
                .when(self.error, |d| d.text_color(rgb(p.danger)))
                .when(has_draft, |d| {
                    d.child(
                        self.control(
                            ControlSpec::new("save-apply", Control::Save, "Save & apply", Action::Save)
                                .enabled(self.draft.is_dirty())
                                .primary(true),
                            w,
                            cx,
                        )
                        .tooltip(|w, cx| Tooltip::new("Save and apply to the desktop · Ctrl+S").build(w, cx)),
                    )
                })
        };
        footer.py_3().border_t_0().bg(rgb(p.surface))
    }

    pub(super) fn editor(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let library = self.library(w, cx);
        let content = if self.backgrounds.is_empty() {
            self.start(w, cx)
        } else {
            self.draft_editor(w, cx)
        };
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .relative()
            .child(library)
            .child(
                div()
                    .id("editor")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(content),
            )
            .when(self.draft.confirming_close || self.confirm_delete.is_some(), |d| {
                d.child(div().absolute().inset_0().occlude())
            });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(body)
            .child(self.footer(w, cx))
    }
}

impl Render for Studio {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let reviewing = self.review.is_some();
        let toggle = ControlSpec::new(
            "review-scenes",
            Control::Review,
            if reviewing { "Back to editor" } else { "Review scenes" },
            Action::Review,
        )
        .enabled(!self.draft.confirming_close);
        let mut toolbar = div().flex().gap_2().child(self.control(toggle, w, cx));
        if reviewing {
            for (id, title, forward) in [
                ("previous-theme", "Previous theme", false),
                ("next-theme", "Next theme", true),
            ] {
                let step = ControlSpec::new(id, Control::StepTheme(forward), title, Action::StepTheme(forward));
                toolbar = toolbar.child(self.control(step, w, cx).h(px(30.)));
            }
        }
        let (title, content) = if let Some(sheet) = &self.review {
            (sheet.title(), sheet.content(w, p, self.studio_mode).into_any_element())
        } else {
            ("Create a theme".into(), self.editor(w, cx).into_any_element())
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .key_context("ThemeStudio")
            .track_focus(&self.focus)
            .on_action(cx.listener(|s, _: &ChooseImage, w, cx| s.execute(Action::Choose(Pick::Source), w, cx)))
            .on_action(cx.listener(|s, _: &AddImage, w, cx| s.execute(Action::Choose(Pick::Extra), w, cx)))
            .on_action(cx.listener(|s, _: &SaveTheme, w, cx| s.execute(Action::Save, w, cx)))
            .on_action(cx.listener(|s, _: &RefreshThemes, w, cx| s.execute(Action::Refresh, w, cx)))
            .on_action(cx.listener(|s, _: &ToggleMode, w, cx| {
                let next = if s.appearance.is_dark() {
                    Appearance::Light
                } else {
                    Appearance::Dark
                };
                s.execute(Action::Mode(next), w, cx);
            }))
            .on_action(cx.listener(|s, _: &Quit, w, cx| s.execute(Action::Close, w, cx)))
            .on_action(cx.listener(|s, _: &CancelClose, w, cx| {
                if s.draft.confirming_close {
                    s.execute(Action::KeepEditing, w, cx);
                } else if s.confirm_delete.is_some() {
                    s.execute(Action::CancelDelete, w, cx);
                } else if s.review.is_some() {
                    s.execute(Action::Review, w, cx);
                }
            }))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                if !event.keystroke.modifiers.modified()
                    && let Some(sheet) = &mut s.review
                    && sheet.key(&event.keystroke.key)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|s, _: &Tab, w, cx| s.tab(false, w, cx)))
            .on_action(cx.listener(|s, _: &BackTab, w, cx| s.tab(true, w, cx)))
            .child(
                crowbar_ui::titlebar(
                    title,
                    window_controls(p, w, {
                        let entity = cx.weak_entity();
                        move |w, cx| {
                            let _ = entity.update(cx, |s, cx| s.execute(Action::Close, w, cx));
                        }
                    })
                    .focus(&self.window_controls_focus),
                    p,
                )
                .trailing(toolbar),
            )
            .child(content)
    }
}
