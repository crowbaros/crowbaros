// SPDX-License-Identifier: MIT
mod library;
use super::{
    Action, AddImage, Appearance, BackTab, BrowseDrafts, BrowseThemes, CancelClose, ChooseImage, ControlSpec, Draft,
    Duplicate, Job, Monochrome, Muted, Natural, Pick, Quit, RefreshThemes, SaveDraft, SaveTheme, Section, Start,
    StartBlank, Studio, StudioControl as Control, Study, Tab, ToggleMode, Vivid,
};
use crowbar_actions::appearance::drafts::PICTURE_LIMIT;
use crowbar_theme::ThemeColors;
use crowbar_ui::{ButtonLabel, Icon, UiPalette, bind_activate, compact, confirm_bar, desktop_scene, window_controls};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use library::WIDTH as LIBRARY_WIDTH;

pub(super) fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

pub(super) fn swatches(p: UiPalette, c: &ThemeColors, width: f32, height: f32) -> Div {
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
    pub(super) fn drop_picture(&mut self, files: &ExternalPaths, w: &mut Window, cx: &mut Context<Self>) {
        if !self.interactive() || self.review.is_some() {
            return;
        }
        let [path] = files.paths() else {
            self.message = "Drop one picture at a time. Your draft is unchanged.".into();
            self.error = true;
            cx.notify();
            return;
        };
        self.run_job(Job::Picture(path.clone(), Pick::Study), w, cx);
    }

    fn tab(&mut self, backwards: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.naming_theme {
            let fields = [
                self.theme_name.read(cx).focus_handle(cx),
                self.controls.handle(Control::CancelTheme, cx),
                self.controls.handle(Control::CreateTheme, cx),
            ];
            let index = fields.iter().position(|h| h.is_focused(w)).unwrap_or(0);
            fields[(index + if backwards { 2 } else { 1 }) % 3].focus(w, cx);
            return;
        }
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
        if let Some(i) = (0..self.previews.len()).find(|&i| focused(Control::Wallpaper(i))) {
            self.artwork_scroll.scroll_to_item(i);
        }
    }

    fn choose_source(&mut self, empty: bool, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = if empty { "Choose image…" } else { "Change image…" };
        self.control(
            ControlSpec::new("extract-colors", Control::Extract, title, Action::Choose(Pick::Study)).primary(empty),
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
                    .child("Create a theme"),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .child("Drop a picture here or duplicate a theme from the library."),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(self.choose_source(true, w, cx))
                    .child(
                        self.control(
                            ControlSpec::new(
                                "start-blank",
                                Control::Blank,
                                "Start blank",
                                Action::Start(Start::Blank),
                            ),
                            w,
                            cx,
                        )
                        .tooltip(|w, cx| Tooltip::new("Start a blank draft · Ctrl+N").build(w, cx)),
                    ),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .text_size(p.interface.px(12.))
                    .child("PNG, JPEG, WebP, GIF, BMP or TIFF"),
            )
    }

    fn studies(&mut self, draft: &Draft, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let enabled = self.interactive();
        let mut row = div().flex().w_full().gap_2();
        for (i, study) in Study::ALL.into_iter().enumerate() {
            let selected = draft.study == study;
            let handle = self.controls.handle(Control::Study(study), cx).tab_stop(enabled);
            let focused = handle.is_focused(w);
            let mut sample = draft.clone();
            sample.study = study;
            let colors = sample.colors();
            let shortcut = format!("{} · Ctrl+{}", study.label(), i + 1);
            let tile = div()
                .id(("study", i))
                .role(Role::Button)
                .aria_label(study.label())
                .aria_toggled(toggled(selected))
                .aria_disabled(!enabled)
                .track_focus(&handle)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_center()
                .py_2()
                .gap_1()
                .rounded(px(8.))
                .border_2()
                .border_color(if focused {
                    rgb(p.focus).into()
                } else {
                    transparent_black()
                })
                .when(focused, Styled::border_dashed)
                .when(selected, |b| b.bg(rgba(p.selection_bg())))
                .when(enabled, |b| {
                    b.cursor_pointer()
                        .when(!selected, |b| b.hover(move |h| h.bg(rgb(p.surface))))
                })
                .tooltip(move |w, cx| Tooltip::new(shortcut.clone()).build(w, cx))
                .child(swatches(p, &colors, 12., 11.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(p.interface.px(12.))
                        .when(selected, |d| {
                            d.font_weight(p.interface.emphasis())
                                .child(p.icon(Icon::Check, compact::signal(p), 14.).flex_none())
                        })
                        .child(study.label()),
                );
            let target = cx.weak_entity();
            row = row.child(bind_activate(tile, enabled, move |w, cx| {
                let _ = target.update(cx, |s, cx| s.execute(Action::Study(study), w, cx));
            }));
        }
        row
    }

    fn palette_editor(&mut self, draft: &Draft, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut modes = div().flex().gap_1().rounded(px(9.)).p(px(3.)).bg(rgb(p.surface));
        for (i, mode) in Appearance::ALL.into_iter().enumerate() {
            let text = if mode == Appearance::WarmPaper {
                "Paper"
            } else {
                mode.label()
            };
            let id = ("mode", i);
            let active = mode == draft.variant;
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
                .flex_1()
                .min_w_0()
                .when(active, |b| {
                    b.bg(rgba(p.selection_bg())).text_color(rgb(compact::signal(p)))
                })
                .tooltip(|w, cx| Tooltip::new("Toggle light or dark · Ctrl+L").build(w, cx)),
            );
        }
        let mut accents = div().flex().flex_wrap().gap(px(3.));
        let mut samples = draft.samples().to_vec();
        if !samples.contains(&draft.accent) {
            samples.insert(0, draft.accent);
        }
        for (i, accent) in samples.into_iter().enumerate() {
            let color = accent.rgb();
            let enabled = self.interactive();
            let handle = self.controls.handle(Control::Accent(color), cx).tab_stop(enabled);
            let selected = accent == draft.accent;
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
                let _ = target.update(cx, |s, cx| s.execute(Action::Accent(accent), w, cx));
            }));
        }
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(heading(p, "Draft name"))
            .child(crowbar_ui::component_input(&self.name, w, cx).disabled(!self.interactive()))
            .child(modes)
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
                            .child(crowbar_theme::hex(draft.colors().accent)),
                    ),
            )
            .child(accents)
    }

    fn wallpapers(&mut self, draft: &Draft, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let count = self.previews.len();
        let enabled = self.interactive();
        let add = self
            .control(
                ControlSpec::new(
                    "add-background",
                    Control::AddBackground,
                    "Add image…",
                    Action::Choose(Pick::Add),
                )
                .enabled(count < PICTURE_LIMIT),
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
            .when(count > 0, |d| {
                d.child(
                    self.control(
                        ControlSpec::new("remove-bg", Control::RemoveBackground, "Remove", Action::Remove),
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
        for (i, item) in draft.pictures().iter().enumerate() {
            let handle = self.controls.handle(Control::Wallpaper(i), cx).tab_stop(enabled);
            let selected = draft.selected() == Some(i);
            let name = item.name().to_owned();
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
                    img(self.previews[i].clone())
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

    fn draft_editor(&mut self, draft: &Draft, w: &Window, cx: &mut Context<Self>) -> Div {
        let width = (f32::from(w.viewport_size().width) - LIBRARY_WIDTH - 48.).clamp(480., 920.);
        let scene_width = (width * 0.46).clamp(218., 406.);
        let palette = self.preview_palette();
        let notice = palette.contrast.notice().or(self.studio_mode.then_some("Studio Mode"));
        let scene = desktop_scene(
            draft.selected().and_then(|i| self.previews.get(i)).cloned(),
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
                    .child(self.choose_source(self.previews.is_empty(), w, cx)),
            );
        let controls = self.palette_editor(draft, w, cx);
        div().w_full().flex().flex_col().items_center().py_4().child(
            div()
                .w(px(width))
                .flex()
                .flex_col()
                .gap_3()
                .child(div().flex().gap_5().child(sample).child(controls))
                .child(self.studies(draft, w, cx))
                .child(self.wallpapers(draft, width, w, cx)),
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
            let title = match self.pending {
                Some(Start::Blank) => "Discard & start",
                Some(Start::Open(_)) => "Discard & open",
                Some(Start::Duplicate(_)) => "Discard & duplicate",
                None => "Discard & close",
            };
            let discard = self.control(
                ControlSpec::new("discard-close", Control::DiscardClose, title, Action::Discard),
                w,
                cx,
            );
            confirm_bar("Discard unsaved changes?", p, keep, discard)
        } else if self.naming_theme {
            let cancel = self.control(
                ControlSpec::new("cancel-theme", Control::CancelTheme, "Cancel", Action::CancelTheme),
                w,
                cx,
            );
            let save = self.control(
                ControlSpec::new("create-theme", Control::CreateTheme, "Save theme", Action::CreateTheme).primary(true),
                w,
                cx,
            );
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap_2()
                .px_4()
                .when(self.error, |d| {
                    d.child(
                        div()
                            .id("theme-name-error")
                            .role(Role::Status)
                            .aria_label(self.message.clone())
                            .text_color(rgb(p.danger))
                            .child(self.message.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child("New theme name")
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .on_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                                    if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
                                        cx.stop_propagation();
                                        s.execute(Action::CreateTheme, w, cx);
                                    }
                                }))
                                .child(crowbar_ui::component_input(&self.theme_name, w, cx).disabled(self.busy)),
                        )
                        .child(cancel)
                        .child(save),
                )
        } else if let Some(id) = self.confirm_delete.clone() {
            let Some(theme) = self.library.themes.iter().find(|t| t.id == id) else {
                return div();
            };
            let question = if theme.id == self.active {
                format!(
                    "Delete “{}” and its wallpapers? The desktop returns to the installed theme or Nullkeel Dark.",
                    theme.name
                )
            } else {
                format!("Delete “{}” and its copied wallpapers?", theme.name)
            };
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
            let has_draft = self.design.is_some();
            if !has_draft && self.message.is_empty() {
                return div();
            }
            let clean = !self.draft.is_dirty() && self.design.as_ref().and_then(Draft::id).is_some();
            let message = if !self.message.is_empty() {
                self.message.clone()
            } else if clean {
                "Saved draft".into()
            } else if self.draft.is_dirty() {
                "Unsaved changes".into()
            } else {
                "Choose an accent and name your draft.".into()
            };
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .px_5()
                .gap_3()
                .child(
                    div()
                        .id("draft-status")
                        .role(Role::Status)
                        .aria_label(message.clone())
                        .flex_1()
                        .min_w_0()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(if self.error { p.danger } else { p.muted }))
                        .child(message),
                )
                .when(has_draft, |d| {
                    if clean {
                        d.child(
                            self.control(
                                ControlSpec::new(
                                    "name-theme",
                                    Control::NameTheme,
                                    "Save as new theme…",
                                    Action::NameTheme,
                                )
                                .primary(true),
                                w,
                                cx,
                            )
                            .tooltip(|w, cx| Tooltip::new("Create a personal theme · Ctrl+Shift+S").build(w, cx)),
                        )
                    } else {
                        d.child(
                            self.control(
                                ControlSpec::new("save-draft", Control::Save, "Save draft", Action::Save)
                                    .enabled(self.draft.is_dirty())
                                    .primary(true),
                                w,
                                cx,
                            )
                            .tooltip(|w, cx| Tooltip::new("Save without applying · Ctrl+S").build(w, cx)),
                        )
                    }
                })
        };
        footer.py_3().border_t_0().bg(rgb(p.surface))
    }

    pub(super) fn editor(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let library = self.library_view(w, cx);
        let content = if let Some(draft) = self.design.clone() {
            self.draft_editor(&draft, w, cx)
        } else {
            self.start(w, cx)
        };
        let p = self.palette;
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .relative()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(rgba(p.selection_bg())))
            .on_drop(cx.listener(Self::drop_picture))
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
            .when(
                self.draft.confirming_close || self.confirm_delete.is_some() || self.naming_theme,
                |d| d.child(div().absolute().inset_0().occlude()),
            );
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
        let mut toolbar = div()
            .flex()
            .gap_2()
            .when(!reviewing && self.design.is_some(), |bar| {
                bar.child(
                    self.control(
                        ControlSpec::new(
                            "new-draft",
                            Control::Blank,
                            ButtonLabel::leading(Icon::Plus, "New draft"),
                            Action::Start(Start::Blank),
                        ),
                        w,
                        cx,
                    )
                    .tooltip(|w, cx| Tooltip::new("Start a blank draft · Ctrl+N").build(w, cx)),
                )
            })
            .child(self.control(toggle, w, cx));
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
            ("Theme Studio".into(), self.editor(w, cx).into_any_element())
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
            .on_action(cx.listener(|s, _: &ChooseImage, w, cx| s.execute(Action::Choose(Pick::Study), w, cx)))
            .on_action(cx.listener(|s, _: &AddImage, w, cx| s.execute(Action::Choose(Pick::Add), w, cx)))
            .on_action(cx.listener(|s, _: &SaveDraft, w, cx| s.execute(Action::Save, w, cx)))
            .on_action(cx.listener(|s, _: &SaveTheme, w, cx| s.execute(Action::NameTheme, w, cx)))
            .on_action(cx.listener(|s, _: &StartBlank, w, cx| s.execute(Action::Start(Start::Blank), w, cx)))
            .on_action(cx.listener(|s, _: &BrowseDrafts, w, cx| s.execute(Action::Browse(Section::Drafts), w, cx)))
            .on_action(cx.listener(|s, _: &BrowseThemes, w, cx| s.execute(Action::Browse(Section::Themes), w, cx)))
            .on_action(cx.listener(|s, _: &Duplicate, w, cx| s.duplicate_selected(w, cx)))
            .on_action(cx.listener(|s, _: &Natural, w, cx| s.execute(Action::Study(Study::Natural), w, cx)))
            .on_action(cx.listener(|s, _: &Muted, w, cx| s.execute(Action::Study(Study::Muted), w, cx)))
            .on_action(cx.listener(|s, _: &Vivid, w, cx| s.execute(Action::Study(Study::Vivid), w, cx)))
            .on_action(cx.listener(|s, _: &Monochrome, w, cx| s.execute(Action::Study(Study::Monochrome), w, cx)))
            .on_action(cx.listener(|s, _: &RefreshThemes, w, cx| s.execute(Action::Refresh, w, cx)))
            .on_action(cx.listener(|s, _: &ToggleMode, w, cx| {
                let next = if s.design.as_ref().is_some_and(|d| d.variant.is_dark()) {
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
                } else if s.naming_theme {
                    s.execute(Action::CancelTheme, w, cx);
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
