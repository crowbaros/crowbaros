// SPDX-License-Identifier: MIT
mod footer;
mod library;
use super::{
    Action, AddImage, Appearance, ArtCommand, BackTab, BrowseColors, BrowseDrafts, BrowseThemes, CancelClose,
    ChooseImage, ColorCommand, CompareCommand, ControlSpec, Draft, Duplicate, EditColors, ExportCommand, ImportPalette,
    Job, Monochrome, Muted, Natural, Pick, Quit, RedoColor, RefreshThemes, SaveDraft, SaveTheme, Section, Start,
    StartBlank, Studio, StudioControl as Control, Study, Tab, ToggleMode, UndoColor, Vivid, swatches, toggled,
};
use crowbar_actions::appearance::drafts::{ImportReport, PICTURE_LIMIT};
use crowbar_theme::editing::{ColorFormat, Link, Role as Ink, measurements};
use crowbar_ui::{
    AccentGuide, ButtonLabel, Icon, UiPalette, bind_activate, compact, desktop_scene, scroll, window_controls,
};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use library::WIDTH as LIBRARY_WIDTH;

fn heading(p: UiPalette, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(p.interface.px(15.))
        .font_weight(p.interface.emphasis())
        .child(text.into())
}

fn accent_result(p: UiPalette, colors: &crowbar_theme::ThemeColors) -> Option<Stateful<Div>> {
    let worst = measurements(colors)
        .into_iter()
        .filter(|pair| pair.ink == Ink::Accent)
        .map(|pair| pair.contrast)
        .min_by(|a, b| a.ratio().total_cmp(&b.ratio()))?;
    let hex = crowbar_theme::hex(colors.accent);
    let ratio = (worst.ratio() * 100.).floor() / 100.;
    let (status, badge) = if worst.passes() {
        ("Passes contrast", p.icon(Icon::Check, compact::signal(p), 14.))
    } else {
        ("Below target", p.icon(Icon::Info, p.danger, 14.))
    };
    Some(
        div()
            .id("theme-accent-contrast")
            .role(Role::Status)
            .aria_label(format!("Theme accent {hex} · {ratio:.2}:1 · {status}"))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(4.))
            .text_size(p.interface.px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child("Theme accent")
                    .child(compact::color_sample(p, colors.accent).size(px(14.)).rounded_full())
                    .child(div().font(p.mono.font()).child(hex)),
            )
            .child(
                div().flex().items_center().gap(px(4.)).child(badge).child(
                    div()
                        .font(p.mono.font())
                        .child(format!("{ratio:.2}:1 / {:.1}:1", worst.minimum)),
                ),
            )
            .tooltip(move |w, cx| Tooltip::new(worst.to_string()).build(w, cx)),
    )
}

fn import_details(report: &ImportReport, p: UiPalette, width: f32) -> Stateful<Div> {
    let stacked = width < 415.;
    div()
        .id("import-details")
        .role(Role::Group)
        .aria_label("Import details")
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(10.))
        .bg(rgb(p.surface))
        .children(report.rows().into_iter().map(|(label, detail)| {
            div()
                .id(label)
                .role(Role::Status)
                .aria_label(format!("{label} · {detail}"))
                .flex()
                .flex_none()
                .w_full()
                .text_size(p.interface.px(13.))
                .line_height(p.interface.line(21.))
                .when(stacked, Styled::flex_col)
                .child(
                    div()
                        .flex_none()
                        .when(!stacked, |d| d.w(px(92.)))
                        .font_weight(p.interface.emphasis())
                        .child(label),
                )
                .child(div().min_w_0().when(!stacked, Styled::flex_1).child(detail.to_owned()))
        }))
}

impl Studio {
    pub(super) fn drop_picture(&mut self, files: &ExternalPaths, w: &mut Window, cx: &mut Context<Self>) {
        if !self.interactive()
            || self.review.is_some()
            || self.comparison.is_some()
            || self.export.is_some()
            || self.colors.open()
            || self.art.open()
        {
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

    fn number_key(&mut self, study: Study, format: ColorFormat, w: &mut Window, cx: &mut Context<Self>) {
        let action = if self.colors.open() {
            Action::Color(ColorCommand::Format(format))
        } else {
            Action::Study(study)
        };
        self.execute(action, w, cx);
    }

    fn tab(&mut self, backwards: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !Self::single_row_only(w)
            && let Some(page) = &self.import
        {
            page.tab(backwards, &mut self.controls, w, cx);
            return;
        }
        if !Self::single_row_only(w)
            && let Some(page) = &self.versions
        {
            page.tab(backwards, &mut self.controls, w, cx);
            return;
        }
        if !Self::single_row_only(w)
            && let Some(page) = &self.generation
        {
            self.browsing = false;
            page.tab(backwards, &mut self.controls, w, cx);
            return;
        }
        if !Self::single_row_only(w)
            && let Some(export) = &self.export
        {
            self.browsing = false;
            export.tab(backwards, &mut self.controls, w, cx);
            return;
        }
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
        } else if self.decision.is_some() {
            Some((Control::CancelDecision, Control::ConfirmDecision))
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
        let gallery = self.design.is_none() && self.show_suggestions(w);
        self.control(
            ControlSpec::new("extract-colors", Control::Extract, title, Action::Choose(Pick::Study))
                .primary(empty && !gallery),
            w,
            cx,
        )
        .tooltip(|w, cx| Tooltip::new("Choose a picture and extract its colors · Ctrl+O").build(w, cx))
    }

    fn import_palette(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.control(
            ControlSpec::new(
                "import-palette",
                Control::Import,
                "Import colors…",
                Action::Start(Start::Import),
            ),
            w,
            cx,
        )
        .aria_keyshortcuts("Control+P")
        .aria_description("Preview Omarchy from GitHub or a local Omarchy, Ghostty, Base16 or Base24 file.")
        .tooltip(|w, cx| Tooltip::new("Omarchy from GitHub or a local palette · Ctrl+P").build(w, cx))
    }

    fn check_artwork(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.control(
            ControlSpec::new(
                "check-artwork",
                Control::CheckArtwork,
                "Agent artwork…",
                Action::CheckArtwork,
            ),
            w,
            cx,
        )
        .aria_keyshortcuts("Control+Shift+I")
        .tooltip(|w, cx| Tooltip::new("Check image generation without sharing anything · Ctrl+Shift+I").build(w, cx))
    }

    fn show_suggestions(&self, w: &Window) -> bool {
        w.viewport_size().height >= px(320.) && self.library.sidebar && self.library.request().is_some()
    }

    fn start(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let width = f32::from(w.viewport_size().width) - if self.library.sidebar { LIBRARY_WIDTH } else { 0. };
        let short = w.viewport_size().height < px(320.);
        let suggestions = self.show_suggestions(w);
        div()
            .min_h_full()
            .w_full()
            .p(px(8.))
            .text_center()
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .gap(px(12.))
            .when(suggestions, |d| d.child(self.suggestions(width, w, cx)))
            .when(!short && !suggestions, |d| {
                d.child(div().mb(px(8.)).child(desktop_scene(None, p, 252_f32.min(width - 24.))))
            })
            .when(!short && !suggestions, |d| {
                d.child(
                    div()
                        .text_size(p.interface.px(23.))
                        .font_weight(p.interface.emphasis())
                        .child("Create a theme"),
                )
            })
            .when(!short && !suggestions, |d| {
                d.child(
                    div()
                        .text_color(rgb(p.muted))
                        .child("Drop a picture here or duplicate a theme from the library."),
                )
            })
            .child(
                div()
                    .when(!short, |d| d.mt(px(8.)))
                    .flex()
                    .when(width < 320., Styled::flex_col)
                    .gap(px(12.))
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
                    .flex()
                    .when(width < 380., Styled::flex_col)
                    .gap(px(8.))
                    .items_center()
                    .child(self.import_palette(w, cx))
                    .child(self.check_artwork(w, cx)),
            )
            .when(!short && !suggestions, |d| {
                d.child(div().text_color(rgb(p.muted)).text_size(p.interface.px(12.)).child(
                    "PNG, JPEG, WebP, GIF, BMP, TIFF\nGhostty · Base16 or Base24 YAML · Omarchy files or GitHub URLs",
                ))
            })
    }

    fn studies(&mut self, draft: &Draft, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let enabled = self.interactive();
        let tile_width = p.text_size().grow(126.);
        let columns = if width >= 4. * tile_width + 24. {
            4
        } else if width >= 2. * tile_width + 8. {
            2
        } else {
            1
        };
        let mut row = div().grid().grid_cols(columns).w_full().gap(px(8.));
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
                .map(|d| scroll::target(d, focused))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .items_center()
                .py(px(8.))
                .gap(px(4.))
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
                        .gap(px(4.))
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

    fn palette_editor(&mut self, draft: &Draft, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let narrow = width < 244.;
        let mut modes = div()
            .flex()
            .when(narrow, Styled::flex_col)
            .gap(px(4.))
            .rounded(px(9.))
            .p(px(3.))
            .bg(rgb(p.surface));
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
                .px(px(4.))
                .when(!narrow, |d| d.flex_1().min_w_0())
                .when(active, |b| {
                    b.bg(rgba(p.selection_bg())).text_color(rgb(compact::signal(p)))
                })
                .tooltip(|w, cx| Tooltip::new("Toggle light or dark · Ctrl+L").build(w, cx)),
            );
        }
        let mut accents = div().flex().flex_wrap().gap(px(3.));
        let custom = self.colors.customizing();
        let samples = draft.samples();
        for (i, &accent) in samples.iter().enumerate() {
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
                .map(|d| scroll::target(d, focused))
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
        accents = accents.child(
            self.control(
                ControlSpec::new(
                    "custom-accent",
                    Control::Color(ColorCommand::Custom),
                    if custom { "Done" } else { "Custom…" },
                    Action::Color(ColorCommand::Custom),
                ),
                w,
                cx,
            )
            .h(px(28.))
            .px(px(8.))
            .gap(px(4.))
            .key_context("ThemeStudioColors")
            .aria_expanded(custom)
            .aria_description("Choose a starting accent for this study")
            .aria_value(crowbar_theme::hex(draft.accent.rgb()))
            .when(custom || !samples.contains(&draft.accent), |button| {
                button.child(
                    compact::color_sample(p, draft.accent.rgb())
                        .size(px(14.))
                        .rounded_full(),
                )
            }),
        );
        let colors = draft.colors();
        let result = if custom { draft.accent.rgb() } else { colors.accent };
        let label = if custom { "Sample" } else { "Theme accent" };
        let linked = draft.plan.link(draft.variant, Ink::Accent) == Link::Linked;
        let edit = self
            .control(
                ControlSpec::new(
                    "edit-colors",
                    Control::Color(ColorCommand::Open),
                    if narrow {
                        ButtonLabel::from("Edit colors")
                    } else {
                        ButtonLabel::leading(Icon::Palette, "Edit colors")
                    },
                    Action::Color(ColorCommand::Open),
                ),
                w,
                cx,
            )
            .px(px(4.))
            .aria_keyshortcuts("Control+E")
            .tooltip(|w, cx| Tooltip::new("Edit colors · Ctrl+E").build(w, cx));
        let naming = self.name.read(cx).focus_handle(cx).is_focused(w);
        div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(scroll::target(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(if w.viewport_size().height < px(180.) { 1. } else { 9. }))
                    .child(heading(p, "Draft name").line_height(p.interface.line(21.)))
                    .child(crowbar_ui::component_input(&self.name, w, cx).disabled(!self.interactive())),
                naming,
            ))
            .child(modes)
            .child(
                div().flex().items_center().justify_between().child(edit).child(
                    div()
                        .id("resulting-accent")
                        .role(Role::Status)
                        .aria_label(format!("{label} {}", crowbar_theme::hex(result)))
                        .flex()
                        .gap(px(4.))
                        .items_center()
                        .when(custom && !narrow, |d| d.child("Sample"))
                        .child(compact::color_sample(p, result).size(px(14.)).rounded_full())
                        .font(p.mono.font())
                        .text_size(p.mono.px(12.))
                        .text_color(rgb(p.muted))
                        .child(crowbar_theme::hex(result))
                        .tooltip(move |w, cx| Tooltip::new(label).build(w, cx)),
                ),
            )
            .child(accents)
            .when(custom && self.interactive(), |d| {
                let surfaces = self.design.as_ref().filter(|_| linked).map(Draft::colors);
                d.child(
                    self.colors
                        .picker
                        .expanded(
                            draft.accent.rgb(),
                            surfaces.as_ref().map(AccentGuide::Sample),
                            p,
                            w,
                            cx.listener(Studio::pick_color),
                        )
                        .key_context("ThemeStudioColors"),
                )
                .children(accent_result(p, &colors))
            })
            .when(!linked, |d| {
                d.child(
                    div()
                        .text_color(rgb(p.muted))
                        .text_size(p.interface.px(12.))
                        .child("These samples change the study. The accent is set separately."),
                )
            })
    }

    fn wallpapers(&mut self, draft: &Draft, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let count = self.previews.len();
        let narrow = width < 520.;
        let tiny = width < 280.;
        let icon = if tiny { 28. } else { 32. };
        let editing = draft.selected().is_some_and(|i| draft.pictures()[i].recipe().is_some());
        let generate = if editing {
            "Edit wallpaper"
        } else {
            "Generate wallpaper"
        };
        let make = self
            .control(
                ControlSpec::new(
                    "generate-wallpaper",
                    Control::Artwork(ArtCommand::Open),
                    if narrow {
                        ButtonLabel::icon(if editing { Icon::Pencil } else { Icon::Pictures }, generate)
                    } else if editing {
                        "Edit wallpaper".into()
                    } else {
                        "Generate".into()
                    },
                    Action::Artwork(ArtCommand::Open),
                )
                .enabled(editing || count < PICTURE_LIMIT),
                w,
                cx,
            )
            .aria_label(generate)
            .aria_keyshortcuts("Control+Shift+G")
            .when(narrow, |d| d.w(px(icon)).px_0())
            .tooltip(move |w, cx| Tooltip::new(format!("{generate} · Ctrl+Shift+G")).build(w, cx));
        let enabled = self.interactive();
        let add = self
            .control(
                ControlSpec::new(
                    "add-background",
                    Control::AddBackground,
                    if narrow {
                        ButtonLabel::icon(Icon::Plus, "Add image…")
                    } else {
                        "Add image…".into()
                    },
                    Action::Choose(Pick::Add),
                )
                .enabled(count < PICTURE_LIMIT),
                w,
                cx,
            )
            .when(narrow, |d| d.w(px(icon)).px_0())
            .tooltip(|w, cx| Tooltip::new("Add a wallpaper without changing colors · Ctrl+Shift+O").build(w, cx));
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(tiny, Styled::gap_0)
            .child(heading(p, "Wallpapers").when(tiny, |d| d.text_size(p.interface.px(13.))))
            .when(!tiny, |d| {
                d.child(div().text_color(rgb(p.muted)).child(format!("{count} / 16")))
            })
            .child(div().flex_1())
            .when(count > 0, |d| {
                d.child(
                    self.control(
                        ControlSpec::new(
                            "remove-bg",
                            Control::RemoveBackground,
                            if narrow {
                                ButtonLabel::icon(Icon::Trash, "Remove")
                            } else {
                                "Remove".into()
                            },
                            Action::Remove,
                        ),
                        w,
                        cx,
                    )
                    .when(narrow, |d| d.w(px(icon)).px_0())
                    .tooltip(|w, cx| Tooltip::new("Remove the selected wallpaper").build(w, cx)),
                )
            })
            .child(make)
            .child(add);
        let mut strip = div()
            .id("wallpapers")
            .w_full()
            .flex()
            .gap(px(8.))
            .overflow_x_scroll()
            .track_scroll(&self.artwork_scroll);
        let short = w.viewport_size().height < px(210.);
        let tile_width = if short {
            width.min(198.)
        } else {
            ((width - 24.) / 4.).clamp(112., 164.)
        };
        let review = self.reviewing_artwork();
        let picture_width = if !short {
            tile_width - 12.
        } else if review && w.viewport_size().height >= px(130.) {
            78.
        } else {
            56.
        };
        for (i, item) in draft.pictures().iter().enumerate() {
            let handle = self.controls.handle(Control::Wallpaper(i), cx).tab_stop(enabled);
            let selected = draft.selected() == Some(i);
            let name = item.recipe().map_or_else(
                || item.name().to_owned(),
                |r| format!("{} · {}", r.settings.generator.label(), r.settings.seed),
            );
            let tile = div()
                .id(("wallpaper", i))
                .role(Role::Button)
                .aria_label(if count > 1 && item.recipe().is_some() {
                    format!("{name} · {} of {count}", i + 1)
                } else {
                    name.clone()
                })
                .when_some(item.recipe(), |d, r| {
                    let s = r.settings;
                    let [canvas, _, accent, ..] = r.swatches();
                    d.aria_description(format!(
                        "{} composition, {} contrast, {} complexity. Canvas {}, accent {}. Edit with Ctrl+Shift+G.",
                        s.composition.label(),
                        s.contrast.label(),
                        s.complexity.label(),
                        crowbar_theme::hex(canvas),
                        crowbar_theme::hex(accent)
                    ))
                })
                .aria_toggled(toggled(selected))
                .aria_disabled(!enabled)
                .track_focus(&handle)
                .map(|d| scroll::target(d, handle.is_focused(w)))
                .flex_shrink_0()
                .w(px(tile_width))
                .p(px(if short { 2. } else { 4. }))
                .rounded(px(10.))
                .flex()
                .when(short, Styled::items_center)
                .when(!short, Styled::flex_col)
                .gap(px(4.))
                .border_2()
                .when(handle.is_focused(w), Styled::border_dashed)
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
                        .flex_none()
                        .w(px(picture_width))
                        .h(px(picture_width * 9. / 16.))
                        .rounded(px(6.))
                        .object_fit(if review { ObjectFit::Contain } else { ObjectFit::Cover }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .min_w_0()
                        .when(short, Styled::flex_1)
                        .when(selected, |d| {
                            d.child(p.icon(Icon::Check, compact::signal(p), 14.).flex_none())
                        })
                        .child({
                            let label = div().flex_1().min_w_0().text_size(p.interface.px(12.));
                            if short && let Some(recipe) = item.recipe() {
                                label
                                    .flex()
                                    .flex_col()
                                    .line_height(p.interface.line(17.))
                                    .child(recipe.settings.generator.label())
                                    .child(recipe.settings.seed.to_string())
                            } else {
                                label.truncate().child(name)
                            }
                        }),
                );
            let target = cx.weak_entity();
            strip = strip.child(bind_activate(tile, enabled, move |w, cx| {
                let _ = target.update(cx, |s, cx| s.execute(Action::Show(i), w, cx));
            }));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(header)
            .when(count == 0, |d| {
                d.child(
                    div()
                        .text_color(rgb(p.muted))
                        .child("Add a picture or generate one from your colors."),
                )
            })
            .child(strip)
            .child(div().flex().child(self.check_artwork(w, cx)))
    }

    fn compare_button(&mut self, width: f32, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let small = width < 274.;
        let label = if small {
            ButtonLabel::icon(Icon::Columns, "Compare drafts")
        } else {
            ButtonLabel::leading(Icon::Columns, "Compare")
        };
        self.control(
            ControlSpec::new(
                "compare-drafts",
                Control::Compare(CompareCommand::Open),
                label,
                Action::Compare(CompareCommand::Open),
            ),
            w,
            cx,
        )
        .px(px(8.))
        .when(small, |button| button.w(px(32.)).px_0())
        .aria_label("Compare drafts")
        .aria_keyshortcuts("Control+Shift+C")
        .tooltip(|w, cx| Tooltip::new("Compare drafts · Ctrl+Shift+C").build(w, cx))
    }

    fn draft_editor(&mut self, draft: &Draft, w: &Window, cx: &mut Context<Self>) -> Div {
        let space = f32::from(w.viewport_size().width) - if self.library.sidebar { LIBRARY_WIDTH } else { 0. };
        let width = (space - if space < 500. { 16. } else { 48. }).clamp(1., 920.);
        let stacked = width < self.palette.text_size().grow(492.);
        let scene_width = if stacked {
            width.min(340.)
        } else {
            (width * 0.46).min(406.)
        };
        let panel_width = if stacked { width } else { width - scene_width - 20. };
        let palette = self.preview_palette();
        let notice = self.samples.notice(palette.contrast);
        let scene = desktop_scene(
            draft.selected().and_then(|i| self.previews.get(i)).cloned(),
            palette,
            scene_width,
        );
        let sample = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(12.))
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
                    .child(self.choose_source(self.previews.is_empty(), w, cx))
                    .child(self.compare_button(scene_width, w, cx)),
            )
            .child(self.import_palette(w, cx));
        let controls = self.palette_editor(draft, panel_width, w, cx);
        div().w_full().flex().flex_col().items_center().py(px(16.)).child(
            div()
                .w(px(width))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .gap(px(20.))
                        .when(stacked, |d| d.flex_col().items_center().gap(px(8.)))
                        .child(sample)
                        .child(controls),
                )
                .when_some(draft.import_report(), |d, report| {
                    d.child(import_details(report, self.palette, width))
                })
                .child(self.studies(draft, width, w, cx))
                .child(self.wallpapers(draft, width, w, cx)),
        )
    }

    fn screen_button(&self, single: bool, w: &Window) -> Stateful<Div> {
        let (label, name) = if w.is_fullscreen() {
            ("Exit", "Exit full screen")
        } else {
            ("Expand", "Full screen")
        };
        let tiny = (self.colors.open()
            || self.comparison.is_some()
            || self.art.open()
            || self.export.is_some()
            || self.generation.is_some())
            && !single
            && w.viewport_size().width < px(340.);
        let label = if tiny {
            ButtonLabel::icon(Icon::Display, name)
        } else {
            label.into()
        };
        crowbar_ui::action_button(
            "studio-fullscreen",
            &self.fullscreen,
            label,
            self.palette,
            w,
            if single {
                crowbar_ui::ButtonVariant::Primary
            } else {
                crowbar_ui::ButtonVariant::Ghost
            },
            true,
            |w, _| w.toggle_fullscreen(),
        )
        .aria_label(name)
        .aria_keyshortcuts("F11")
        .px(px(8.))
        .when(tiny, |d| d.px_0().w(px(30.)))
        .h(px(26.))
        .tooltip(move |w, cx| Tooltip::new(format!("{name} · F11")).build(w, cx))
    }

    fn single_row(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let trying = self.comparison.as_ref().is_some_and(super::compare::Comparison::trying);
        let running = self
            .generation
            .as_ref()
            .is_some_and(super::generation::Workspace::running);
        let stopping = self
            .generation
            .as_ref()
            .is_some_and(super::generation::Workspace::stopping);
        let cancel = if running {
            Control::Generation(super::generation::Command::Cancel)
        } else {
            Control::Compare(CompareCommand::Try)
        };
        if !(self.fullscreen.is_focused(w)
            || !stopping && (running || trying) && self.controls.get(&cancel).is_some_and(|h| h.is_focused(w)))
        {
            self.compact_focus = w.focused(cx);
            self.fullscreen.focus(w, cx);
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .px(px(4.))
            .gap(px(4.))
            .when(trying || running, |row| {
                let action = if running {
                    Action::Generation(super::generation::Command::Cancel)
                } else {
                    Action::Compare(CompareCommand::Try)
                };
                row.child(
                    self.control(
                        ControlSpec::new("cancel-small-trial", cancel, "Cancel", action).enabled(!stopping),
                        w,
                        cx,
                    )
                    .when(trying, |button| button.aria_label("Cancel desktop preview"))
                    .px(px(4.))
                    .h(px(26.)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(if trying { "Live" } else { "Theme Studio" }),
            )
            .child(self.screen_button(true, w))
    }

    pub(super) fn editor(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .relative()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(rgba(p.selection_bg())))
            .on_drop(cx.listener(Self::drop_picture))
            .when(self.library.sidebar || self.library.open, |d| {
                d.child(self.library_view(w, cx))
            })
            .when(!self.library.standalone(), |d| {
                let content = if let Some(mut draft) = self.design.clone() {
                    if let Some(accent) = self.colors.starting_preview() {
                        draft.accent = accent;
                    }
                    self.draft_editor(&draft, w, cx)
                } else {
                    self.start(w, cx)
                };
                let view = scroll::follow(
                    div().child(content),
                    &self.editor_scroll,
                    !self.browsing,
                    Some(&self.focus),
                )
                .id("editor")
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .track_scroll(&self.editor_scroll)
                .on_scroll(cx.listener(|s, _, _, _| s.browsing = true));
                d.child(view)
            })
            .when(
                self.draft.confirming_close || self.decision.is_some() || self.naming_theme,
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
        let single = Self::single_row_only(w);
        if single {
            self.cancel_color_drag(w, cx);
        }
        let picking = self.colors.picker.dragging();
        if !picking {
            let edit = self.live_edit(cx);
            self.desktop.update(&self.paths, edit);
        }
        let p = self.palette;
        let width = w.viewport_size().width;
        let short = w.viewport_size().height < px(260.);
        if !single && let Some(focus) = self.compact_focus.take() {
            focus.focus(w, cx);
        }
        let sidebar = width >= px(p.text_size().grow(764.));
        if sidebar != self.library.sidebar {
            self.library.sidebar = sidebar;
            self.library.open = self.library_focus.contains_focused(w, cx)
                || self.decision.as_ref().is_some_and(super::Decision::in_library);
            if self.controls.get(&Control::Library).is_some_and(|h| h.is_focused(w)) {
                self.focus_editor(w, cx);
            }
        }
        let reviewing = self.review.is_some();
        let comparing = self.comparison.is_some();
        let prompting = self.draft.confirming_close || self.decision.is_some() || self.naming_theme;
        if self.colors.open() {
            self.with_colors(|e| e.color_layout(w));
        }
        let editing_colors = self.colors.open();
        let generating = self.art.open();
        let workspace = editing_colors
            || generating
            || comparing
            || self.import.is_some()
            || self.export.is_some()
            || self.versions.is_some()
            || self.generation.is_some();
        let minimal = (short || workspace) && prompting;
        let icons = width < px(600.) || reviewing && width < px(760.);
        let button = |icon, name: &'static str| {
            if icons {
                ButtonLabel::icon(icon, name)
            } else {
                ButtonLabel::leading(icon, name)
            }
        };
        let back = self.library.standalone();
        let review_title = if reviewing { "Back to editor" } else { "Review scenes" };
        let toggle = ControlSpec::new(
            "review-scenes",
            Control::Review,
            if icons {
                button(if reviewing { Icon::ArrowLeft } else { Icon::Display }, review_title)
            } else {
                review_title.into()
            },
            Action::Review,
        );
        let mut toolbar = div().flex().items_center().gap(px(4.));
        if !workspace && !reviewing && !sidebar {
            let (icon, title, action) = if back {
                (Icon::ArrowLeft, "Back to editor", Action::Back)
            } else {
                (Icon::Folder, "Library", Action::Browse(self.library.section))
            };
            toolbar = toolbar.child(
                self.control(
                    ControlSpec::new("library-toggle", Control::Library, button(icon, title), action),
                    w,
                    cx,
                )
                .when(icons, |b| b.px_0().w(px(32.)))
                .tooltip(move |w, cx| {
                    Tooltip::new(if back {
                        "Back to editor · Esc"
                    } else {
                        "Drafts · Ctrl+B   Themes · Ctrl+Shift+B"
                    })
                    .build(w, cx)
                }),
            );
        }
        if !workspace && !reviewing && self.design.is_some() {
            toolbar = toolbar.child(
                self.control(
                    ControlSpec::new(
                        "new-draft",
                        Control::Blank,
                        button(Icon::Plus, "New draft"),
                        Action::Start(Start::Blank),
                    ),
                    w,
                    cx,
                )
                .when(icons, |b| b.px_0().w(px(32.)))
                .tooltip(|w, cx| Tooltip::new("Start a blank draft · Ctrl+N").build(w, cx)),
            );
        }
        let page = if single || minimal {
            None
        } else if let Some(import) = &self.import {
            Some((
                "Import colors",
                import.panel(&mut self.controls, p, self.browsing, &self.focus, w, cx),
            ))
        } else if self.versions.is_some() {
            Some(("Theme versions", super::versions::panel(self, w, cx)))
        } else if self.generation.is_some() {
            Some(("Agent artwork", super::generation::panel(self, w, cx)))
        } else if self.export.is_some() {
            Some(("Export theme", super::export::panel(self, w, cx)))
        } else if let Some(view) = &self.comparison {
            Some((
                "Compare drafts",
                view.view(&mut self.controls, self.palette, self.samples, w, cx),
            ))
        } else if generating {
            self.art
                .view(&mut self.controls, self.palette, &self.focus, self.browsing, w, cx)
                .map(|page| ("Theme Studio · Wallpaper", page))
        } else if editing_colors {
            self.with_colors(|e| e.color_workspace(w, cx))
                .map(|page| ("Theme Studio · Colors", page))
        } else {
            None
        };
        let mut workspace_panel = None;
        let preview_panel = (picking && editing_colors) || (self.desktop.showing() && (editing_colors || generating));
        if let Some((title, (bar, panel))) = page {
            toolbar = bar;
            let title = match (preview_panel, picking, generating) {
                (true, true, _) => "Theme Studio preview · Colors",
                (true, _, true) => "Desktop preview · Wallpaper",
                (true, _, _) => "Desktop preview · Colors",
                _ => title,
            };
            workspace_panel = Some((title, panel));
        } else if !back && !workspace {
            toolbar = toolbar.child(
                self.control(toggle, w, cx)
                    .when(icons, |b| b.px_0().w(px(32.)))
                    .tooltip(move |w, cx| Tooltip::new(review_title).build(w, cx)),
            );
        }
        if reviewing {
            for (id, title, icon, forward) in [
                ("previous-theme", "Previous theme", Icon::ArrowLeft, false),
                ("next-theme", "Next theme", Icon::ArrowRight, true),
            ] {
                let label = if icons { button(icon, title) } else { title.into() };
                let step = ControlSpec::new(id, Control::StepTheme(forward), label, Action::StepTheme(forward));
                toolbar = toolbar.child(
                    self.control(step, w, cx)
                        .when(icons, |b| b.px_0().w(px(32.)))
                        .tooltip(move |w, cx| Tooltip::new(title).build(w, cx)),
                );
            }
        }
        if short || w.is_fullscreen() {
            toolbar = toolbar.child(self.screen_button(false, w));
        }
        let (title, content) = if single {
            ("Theme Studio".into(), self.single_row(w, cx).into_any_element())
        } else if minimal {
            (
                "Theme Studio".into(),
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(self.footer(w, cx))
                    .into_any_element(),
            )
        } else if let Some((title, panel)) = workspace_panel {
            (title.into(), panel.into_any_element())
        } else if let Some(sheet) = &self.review {
            (
                sheet.title(),
                sheet.content(w, p, self.samples.studio).into_any_element(),
            )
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
            .when(w.is_fullscreen(), |d| d.py(px(2.)))
            .key_context(
                if comparing && (!single || self.comparison.as_ref().is_some_and(super::compare::Comparison::trying)) {
                    "ThemeStudio ThemeStudioCompare"
                } else if generating && !minimal && !single {
                    "ThemeStudio ThemeStudioArtwork"
                } else if editing_colors && !minimal && !single {
                    "ThemeStudio ThemeStudioColors"
                } else {
                    "ThemeStudio"
                },
            )
            .on_action(cx.listener(|s, _: &super::CompareDrafts, w, cx| {
                s.execute(Action::Compare(CompareCommand::Open), w, cx);
            }))
            .on_action(
                cx.listener(|s, _: &super::TryDraft, w, cx| s.execute(Action::Compare(CompareCommand::Try), w, cx)),
            )
            .on_action(
                cx.listener(|s, _: &super::MakeWallpaper, w, cx| s.execute(Action::Artwork(ArtCommand::Open), w, cx)),
            )
            .on_action(
                cx.listener(|s, _: &super::UseWallpaper, w, cx| s.execute(Action::Artwork(ArtCommand::Use), w, cx)),
            )
            .on_action(cx.listener(|s, _: &super::CheckArtwork, w, cx| s.execute(Action::CheckArtwork, w, cx)))
            .on_action(cx.listener(|s, _: &EditColors, w, cx| s.execute(Action::Color(ColorCommand::Open), w, cx)))
            .on_action(cx.listener(|s, _: &UndoColor, w, cx| s.execute(Action::Color(ColorCommand::Undo), w, cx)))
            .on_action(cx.listener(|s, _: &RedoColor, w, cx| s.execute(Action::Color(ColorCommand::Redo), w, cx)))
            .on_action(cx.listener(|s, _: &BrowseColors, w, cx| s.execute(Action::Color(ColorCommand::Browse), w, cx)))
            .capture_action(
                cx.listener(|s, _: &gpui_component::input::Undo, w, cx| s.color_history_key(ColorCommand::Undo, w, cx)),
            )
            .capture_action(
                cx.listener(|s, _: &gpui_component::input::Redo, w, cx| s.color_history_key(ColorCommand::Redo, w, cx)),
            )
            .on_action(cx.listener(|_, _: &super::FullScreen, w, cx| {
                w.toggle_fullscreen();
                cx.notify();
            }))
            .track_focus(&self.focus)
            .on_action(cx.listener(|s, _: &super::InstallTheme, w, cx| s.execute(Action::Install, w, cx)))
            .on_action(cx.listener(|s, _: &super::ThemeVersions, w, cx| {
                s.execute(Action::Version(super::versions::Command::Open), w, cx);
            }))
            .on_action(cx.listener(|s, _: &ImportPalette, w, cx| s.execute(Action::Start(Start::Import), w, cx)))
            .on_action(cx.listener(|s, _: &ChooseImage, w, cx| s.execute(Action::Choose(Pick::Study), w, cx)))
            .on_action(cx.listener(|s, _: &AddImage, w, cx| s.execute(Action::Choose(Pick::Add), w, cx)))
            .on_action(cx.listener(|s, _: &SaveDraft, w, cx| s.execute(Action::Save, w, cx)))
            .on_action(cx.listener(|s, _: &SaveTheme, w, cx| s.execute(Action::NameTheme, w, cx)))
            .on_action(
                cx.listener(|s, _: &super::ExportTheme, w, cx| s.execute(Action::Export(ExportCommand::Open), w, cx)),
            )
            .on_action(cx.listener(|s, _: &StartBlank, w, cx| s.execute(Action::Start(Start::Blank), w, cx)))
            .on_action(cx.listener(|s, _: &BrowseDrafts, w, cx| s.execute(Action::Browse(Section::Drafts), w, cx)))
            .on_action(cx.listener(|s, _: &BrowseThemes, w, cx| s.execute(Action::Browse(Section::Themes), w, cx)))
            .on_action(cx.listener(|s, _: &Duplicate, w, cx| s.duplicate_selected(w, cx)))
            .on_action(cx.listener(|s, _: &super::Suggest, w, cx| s.execute(Action::Suggest, w, cx)))
            .on_action(cx.listener(|s, _: &super::ApplyDraft, w, cx| s.execute(Action::ReviewDraft, w, cx)))
            .on_action(cx.listener(|s, _: &Natural, w, cx| s.number_key(Study::Natural, ColorFormat::Hex, w, cx)))
            .on_action(cx.listener(|s, _: &Muted, w, cx| s.number_key(Study::Muted, ColorFormat::Rgb, w, cx)))
            .on_action(cx.listener(|s, _: &Vivid, w, cx| s.number_key(Study::Vivid, ColorFormat::Hsl, w, cx)))
            .on_action(
                cx.listener(|s, _: &Monochrome, w, cx| s.number_key(Study::Monochrome, ColorFormat::Oklch, w, cx)),
            )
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
                } else if s.decision.is_some() {
                    s.execute(Action::CancelDecision, w, cx);
                } else if s.import.is_some() {
                    s.execute(Action::Import(super::import::Command::Cancel), w, cx);
                } else if s.generation.is_some() {
                    s.execute(Action::Generation(super::generation::Command::Cancel), w, cx);
                } else if s.versions.is_some() {
                    s.execute(Action::Version(super::versions::Command::Back), w, cx);
                } else if s.export.is_some() {
                    s.execute(Action::Export(ExportCommand::Back), w, cx);
                } else if s.art.open() {
                    s.execute(Action::Artwork(ArtCommand::Back), w, cx);
                } else if s.colors.open() || s.colors.customizing() {
                    s.execute(Action::Color(ColorCommand::Back), w, cx);
                } else if s.comparison.is_some() {
                    s.execute(Action::Compare(CompareCommand::Back), w, cx);
                } else if s.review.is_some() {
                    s.execute(Action::Review, w, cx);
                } else if s.library.standalone() {
                    s.execute(Action::Back, w, cx);
                }
            }))
            .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                s.browsing = false;
                if let Some(page) = &s.import {
                    if !Self::single_row_only(w) && page.scroll(event, w, cx) {
                        s.browsing = true;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if (s.decision.is_some() || s.versions.is_some()) && !Self::single_row_only(w) {
                    if scroll::read(&s.decision_scroll, event) {
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if s.generation.is_some() || s.export.is_some() {
                    if !s.busy
                        && !Self::single_row_only(w)
                        && (s.generation.as_ref().is_some_and(|view| view.scroll(event, w, cx))
                            || s.export.as_ref().is_some_and(|view| view.scroll(event, w, cx)))
                    {
                        s.browsing = true;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if s.interactive()
                    && let Some(view) = &mut s.comparison
                {
                    if Self::single_row_only(w) {
                        return;
                    }
                    if let Some(command) = view.key(event) {
                        s.execute(Action::Compare(command), w, cx);
                    } else if !view.scroll(event) {
                        return;
                    }
                    cx.stop_propagation();
                    cx.notify();
                } else if s.art.open() && s.interactive() {
                    if Self::single_row_only(w) {
                        return;
                    }
                    if let Some((command, forward)) = s.art.key(event, &s.controls, w) {
                        s.artwork_command(command, forward, w, cx);
                    } else if s.art.page(event) {
                        s.browsing = true;
                        cx.notify();
                    } else {
                        return;
                    }
                    cx.stop_propagation();
                } else if s.colors.open() && s.interactive() {
                    s.with_colors(|e| e.color_key(event, w, cx));
                } else if s.interactive()
                    && s.review.is_none()
                    && !s.library.standalone()
                    && scroll::page(&s.editor_scroll, event)
                {
                    s.browsing = true;
                    cx.stop_propagation();
                    cx.notify();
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
            .when(!single && !minimal && !(short && back), |root| {
                let controls = window_controls(p, w, {
                    let entity = cx.weak_entity();
                    move |w, cx| {
                        let _ = entity.update(cx, |s, cx| s.execute(Action::Close, w, cx));
                    }
                })
                .focus(&self.window_controls_focus);
                let preview_title = || {
                    div()
                        .id("live-panel-status")
                        .role(Role::Status)
                        .aria_label(title.clone())
                        .min_w_0()
                        .truncate()
                        .child(if width >= px(500.) {
                            title.clone()
                        } else if picking {
                            "Local".into()
                        } else {
                            "Live".into()
                        })
                };
                if short || width < px(330.) {
                    root.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_none()
                            .px(px(4.))
                            .bg(rgb(p.surface))
                            .when(width >= px(300.), |d| {
                                if preview_panel {
                                    d.child(preview_title())
                                } else {
                                    d.child(div().flex_1().min_w_0().truncate().child(title.clone()))
                                }
                            })
                            .child(toolbar),
                    )
                } else {
                    let bar = crowbar_ui::titlebar(title.clone(), controls, p).trailing(toolbar);
                    root.child(if preview_panel {
                        bar.title_content(preview_title())
                    } else {
                        bar
                    })
                }
            })
            .child(content)
    }
}
