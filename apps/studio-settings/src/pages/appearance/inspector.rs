// SPDX-License-Identifier: MIT

use super::Tools;
use super::{AppearancePage, AppearanceState, Palette, ReadState, Settings, accents, catalog, desktop, tab_focus};
use crate::pages::AppStarter;
use crowbar_actions::apps::AppsStartArgs;
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Window, div, prelude::*, px, rgb};

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Closed,
    Details,
    Style,
}

pub(super) struct Inspector {
    pub(super) accents: accents::Controls,
    pub(super) styles: super::styles::Controls,
    details: FocusHandle,
    reading: FocusHandle,
    reset: FocusHandle,
    studio: FocusHandle,
    history: FocusHandle,
    view: View,
    change_view: FocusHandle,
    from_gallery: bool,
    opening: bool,
    notice: Option<&'static str>,
    start_app: AppStarter,
}

impl Inspector {
    pub(super) fn expanded(&self) -> bool {
        self.view != View::Closed
    }

    pub(super) fn wallpaper_width(&self, window: &Window) -> f32 {
        if self.view == View::Style {
            super::content_width(window)
        } else {
            super::HeaderLayout::new(window).wallpaper_width
        }
    }

    pub(super) fn clear_notice(&mut self) {
        self.notice = None;
    }

    pub(super) fn history_handle(&self) -> &FocusHandle {
        &self.history
    }

    pub(super) fn controls_focused(&self, window: &Window) -> bool {
        self.accents.focused(window)
            || self.styles.focused(window)
            || [
                &self.details,
                &self.reset,
                &self.studio,
                &self.history,
                &self.change_view,
            ]
            .iter()
            .any(|focus| focus.is_focused(window))
    }

    pub(super) fn new(start_app: AppStarter, cx: &mut Context<Settings>) -> Self {
        Self {
            accents: accents::Controls::new(cx),
            styles: super::styles::Controls::new(cx),
            details: tab_focus(cx),
            reading: cx.focus_handle(),
            reset: tab_focus(cx),
            studio: tab_focus(cx),
            history: tab_focus(cx),
            view: View::Closed,
            change_view: tab_focus(cx),
            from_gallery: false,
            opening: false,
            notice: None,
            start_app,
        }
    }
}

fn status(id: &'static str, text: impl Into<String>, color: u32) -> gpui::Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .text_size(px(12.))
        .text_color(rgb(color))
        .min_w_0()
        .child(text)
}

fn picture_description(state: &AppearanceState) -> (String, &'static str) {
    if state.photo_lock() && !state.selection.wallpaper {
        let name = if state
            .wallpaper_status()
            .is_some_and(|s| s.origin == Some(super::appearance::WallpaperOrigin::Ambiguous))
        {
            "Unverified picture"
        } else {
            "Personal picture"
        };
        return (name.into(), "Locked across themes");
    }
    if let Some(name) = state.selected_picture() {
        let source = if !state.selection.wallpaper {
            "Saved choice"
        } else if state
            .chosen_design()
            .and_then(|theme| theme.backgrounds.first())
            .is_some_and(|first| first == name)
        {
            "Theme default"
        } else {
            "Unsaved choice"
        };
        return (
            catalog::picture_label(state.chosen_design().is_some_and(|d| d.builtin), name),
            source,
        );
    }
    if !state.selection.wallpaper
        && state.catalog_draft.is_none()
        && state
            .latest_revision()
            .is_some_and(|saved| saved.choice().wallpaper_info().is_some())
    {
        ("Saved artwork".into(), "Outside this collection")
    } else {
        (state.displayed().wallpaper.label().into(), "Built-in")
    }
}

fn variant_label(state: &AppearanceState) -> &'static str {
    if let Some(design) = state.chosen_design() {
        return design.variant_label();
    }
    state.latest_revision().map_or_else(
        || state.live_theme.fallback.theme.label(),
        |saved| saved.choice().variant_label(),
    )
}

fn variant(state: &AppearanceState) -> String {
    state.chosen_design().map_or_else(
        || format!("{} · Saved design · {}", variant_label(state), state.live_theme.id),
        |theme| format!("{} · {} · {}", theme.variant_label(), catalog::origin(theme), theme.id),
    )
}

fn details(state: &AppearanceState, accents: Div, tools: Div, reading: &FocusHandle, p: Palette, width: f32) -> Div {
    let stack = width < 568.;
    let narrow = width < 336.;
    let (name, source) = picture_description(state);
    let wallpaper = format!("{name} · {source}");
    let item = |id, label: &'static str, (text, value): (String, String)| {
        div()
            .flex()
            .gap_2()
            .items_center()
            .when(narrow, |row| row.flex_col().items_start().gap_0())
            .child(
                div()
                    .w(px(70.))
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(label),
            )
            .child(
                status(id, text, p.text)
                    .aria_label(format!("{label}: {value}"))
                    .when(!narrow, |item| item.flex_1().truncate())
                    .when(narrow, |item| item.w_full().line_height(px(16.))),
            )
    };
    let reset = match (
        state.photo_lock(),
        state.accents(state.chosen_design()).locked.is_some(),
    ) {
        (true, true) => "Reset keeps your picture and locked accent.",
        (true, false) => "Reset changes only the theme’s accent.",
        (false, true) => "Reset keeps your locked accent.",
        (false, false) => "Reset restores the original accent and wallpaper.",
    };
    let sources = div()
        .id("theme-details")
        .role(Role::Group)
        .aria_label("Theme details")
        .aria_description("Shift with Page Down or Page Up scrolls the details. Tab moves to Reset theme.")
        .track_focus(reading)
        .flex_1()
        .when(stack, gpui::Styled::flex_none)
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Theme details"),
        )
        .child(item(
            "variant-source",
            "Variant",
            (
                format!(
                    "{} · {}",
                    variant_label(state),
                    state.chosen_design().map_or("Saved design", catalog::origin)
                ),
                variant(state),
            ),
        ))
        .child(item("wallpaper-source", "Wallpaper", (wallpaper.clone(), wallpaper)))
        .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(reset))
        .child(div().flex_1())
        .child(tools);
    div()
        .flex()
        .gap(px(24.))
        .px_3()
        .py(px(10.))
        .bg(rgb(p.surface))
        .rounded(px(10.))
        .when(stack, |d| d.flex_col().gap_3().px_2())
        .child(accents.when(!stack, |d| d.min_w(px(278.)).flex_1()))
        .child(sources)
}

impl AppearancePage {
    pub(crate) fn inspect(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.inspector.styles.choices.close(window, cx);
        self.inspector.view = if self.inspector.expanded() {
            View::Closed
        } else {
            View::Details
        };
        if self.inspector.expanded() {
            self.inspector.from_gallery = self.gallery.themes_focused(window);
            window.focus(&self.inspector.details, cx);
            self.scroll.set_offset(gpui::Point::default());
        } else if self.inspector.from_gallery && self.inspector.details.is_focused(window) {
            self.focus_choice(window, cx);
        } else if self.inspector.controls_focused(window) || self.inspector.reading.is_focused(window) {
            window.focus(&self.inspector.details, cx);
        }
        cx.notify();
    }

    pub(crate) fn focus_style(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.inspector.expanded() {
            self.inspect(window, cx);
        }
        self.inspector.view = View::Style;
        self.scroll.set_offset(Default::default());
        self.inspector.styles.focus(window, cx);
        cx.notify();
    }

    pub(super) fn show_details(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.inspector.styles.choices.hide();
        self.inspector.view = View::Details;
        window.focus(&self.inspector.change_view, cx);
        cx.notify();
    }

    pub(super) fn dismiss_details(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if !self.inspector.expanded() {
            return false;
        }
        if self.inspector.view == View::Style {
            self.show_details(window, cx);
        } else {
            self.inspect(window, cx);
        }
        true
    }

    pub(crate) fn reset_theme(&mut self, cx: &mut Context<Settings>) {
        if self.state.reset_selection() {
            self.state.log_preview();
            cx.notify();
        }
    }

    pub(crate) fn open_studio(&mut self, cx: &mut Context<Settings>) {
        if self.inspector.opening {
            return;
        }
        self.inspector.opening = true;
        self.inspector.notice = None;
        cx.notify();
        let start = self.inspector.start_app.clone();
        let launch = cx.background_executor().spawn(async move {
            start(&AppsStartArgs {
                id: "com.crowbaros.ThemeStudio.desktop".into(),
                files: Vec::new(),
                link: None,
                start_for: None,
            })
        });
        cx.spawn(async move |this, cx| {
            let opened = launch.await.is_ok();
            let _ = this.update(cx, |this, cx| {
                let inspector = &mut this.pages.appearance.inspector;
                inspector.opening = false;
                inspector.notice = Some(if opened {
                    "Theme Studio opened. Your draft stays in Settings."
                } else {
                    "Could not open Theme Studio. Your draft stays in Settings."
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn inspection_controls(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let inspector = &self.inspector;
        let tools = Tools { palette: p, window, cx };
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                tools
                    .link(
                        "inspect-theme",
                        &inspector.details,
                        "Customize",
                        true,
                        |this, window, cx| this.pages.appearance.inspect(window, cx),
                    )
                    .aria_expanded(inspector.expanded())
                    .when(inspector.expanded(), |d| {
                        d.bg(gpui::rgba((crowbar_ui::compact::signal(p) << 8) | 0x24))
                    })
                    .gap_2()
                    .child(crate::layout::disclosure(inspector.expanded()))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if !event.keystroke.modifiers.modified() && event.keystroke.key == "down" {
                            cx.stop_propagation();
                            this.pages.appearance.focus_wallpaper(window, cx);
                        }
                    }))
                    .aria_description(
                        "Accent, theme details and desktop style. Ctrl I. Ctrl Shift I goes to Style. \
                        When open, hold Shift with Page Down or Page Up to scroll.",
                    ),
            )
            .child(
                tools
                    .link(
                        "appearance-history",
                        &inspector.history,
                        "History",
                        !self.state.in_flight(),
                        |this, window, cx| {
                            if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                                this.pages.appearance.toggle_history(window, cx);
                            }
                        },
                    )
                    .aria_description("Compare and restore saved appearances. Ctrl H"),
            )
    }

    fn theme_tools(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let inspector = &self.inspector;
        let tools = Tools { palette: p, window, cx };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                tools
                    .link(
                        "reset-theme",
                        &inspector.reset,
                        "Reset theme",
                        self.state.can_reset(),
                        |this, _, cx| {
                            this.close_guard.keep_editing();
                            this.pages.appearance.reset_theme(cx);
                        },
                    )
                    .aria_description("Reset this theme's accent and wallpaper. Keep locks and global settings. Alt R"),
            )
            .child(
                tools
                    .link(
                        "open-theme-studio",
                        &inspector.studio,
                        if inspector.opening {
                            "Opening…"
                        } else {
                            "Theme Studio"
                        },
                        !inspector.opening,
                        |this, _, cx| this.pages.appearance.open_studio(cx),
                    )
                    .aria_description("Open Theme Studio in another window. Ctrl Shift E"),
            )
            .child(
                tools
                    .link("show-style", &inspector.change_view, "Style…", true, |this, w, cx| {
                        this.pages.appearance.focus_style(w, cx);
                        this.navigation.reveal = true;
                    })
                    .aria_description("Choose a desktop style and density across themes. Ctrl Shift I"),
            )
    }

    pub(super) fn inspector(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let state = &self.state;
        let active = state.saved_name();
        let ready = state.read == ReadState::Ready;
        let favorite = ready
            && state
                .chosen_design()
                .is_some_and(|design| self.gallery.favorite(design));
        let title = if ready {
            state
                .chosen_design()
                .map_or_else(|| active.clone(), |theme| state.design_name(theme))
        } else {
            "Appearance".to_owned()
        };
        let saved = if state.load_error {
            "Saved appearance unavailable".to_owned()
        } else if !ready {
            "Loading saved appearance…".to_owned()
        } else {
            format!("Active theme: {active}")
        };
        let variant = variant_label(state);
        let neutral = state.displayed().studio;
        let picture = self.pictures.desktop();
        let image = picture
            .and_then(Option::as_ref)
            .filter(|_| !neutral && ready && !state.load_error);
        let label = if neutral {
            "Neutral canvas".into()
        } else if !ready {
            "Loading appearance".into()
        } else if state.load_error || picture.is_some_and(Option::is_none) {
            "Wallpaper unavailable".into()
        } else if image.is_none() {
            "Loading wallpaper".into()
        } else {
            picture_description(state).0
        };
        let context = if neutral {
            format!("{variant} · Studio Mode · {label}")
        } else if state.photo_lock() && !state.selection.wallpaper && image.is_some() {
            format!("{variant} · {label} across themes")
        } else {
            format!("{variant} · {label}")
        };
        let changed = state.has_unsaved_edits();
        let detail = if !ready || state.load_error {
            saved.clone()
        } else if changed {
            format!("Saved: {active}")
        } else {
            format!("{context} · Active")
        };
        let super::HeaderLayout {
            narrow,
            short,
            stack,
            width,
            ..
        } = super::HeaderLayout::new(window);
        let editing_style = self.inspector.view == View::Style;
        let available = super::content_width(window);
        let compact = available < 456.;
        let sidebar = crate::layout::Layout::fit(window) == crate::layout::Layout::Sidebar;
        let caption = if available < 336. && ready && !state.load_error && !changed {
            label.clone()
        } else {
            detail.clone()
        };
        let tight = compact && super::compact_content_height(state, window) < 96.;
        let width = if tight { width.min(56.) } else { width };
        let summary = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_1()
            .when(tight, |d| d.gap_0().line_height(px(16.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(favorite, |row| row.child(crowbar_ui::compact::favorite_star(p)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(if compact { 15. } else { 23. }))
                            .font_weight(FontWeight::BOLD)
                            .child(title.clone()),
                    )
                    .when(!narrow || (editing_style && !compact), |d| {
                        d.child(self.inspection_controls(p, window, cx))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h(px(if tight { 16. } else { 22. }))
                    .when(stack, |d| d.flex_col().items_start().gap_1())
                    .when_some(state.preview_scope().filter(|_| sidebar), |d, preview| {
                        let scope = preview.label();
                        let signal = crowbar_ui::compact::signal(p);
                        d.child(
                            status("appearance-unsaved", scope, signal)
                                .truncate()
                                .bg(gpui::rgba((signal << 8) | 0x16))
                                .rounded(px(6.))
                                .px_2()
                                .py(px(2.))
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .aria_label("Unsaved changes")
                                .aria_description(scope),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .min_w_0()
                            .when(stack, gpui::Styled::w_full)
                            .when(!stack, gpui::Styled::flex_1)
                            .when(!compact && changed && ready && !state.load_error, |row| {
                                row.child(
                                    status("preview-context", context.clone(), p.muted)
                                        .truncate()
                                        .flex_1()
                                        .text_size(px(13.))
                                        .tooltip(move |_, cx| {
                                            cx.new(|_| super::Hint(context.clone().into(), p)).into()
                                        }),
                                )
                            })
                            .child(
                                status("active-design", caption.clone(), p.muted)
                                    .truncate()
                                    .when(!compact && changed && ready && !state.load_error, |item| {
                                        item.flex_shrink_0().max_w(gpui::relative(0.52))
                                    })
                                    .text_size(px(if tight { 12. } else { 13. }))
                                    .aria_label(saved)
                                    .aria_description(caption)
                                    .tooltip(move |_, cx| cx.new(|_| super::Hint(detail.clone().into(), p)).into()),
                            ),
                    ),
            )
            .when(!editing_style && stack && !compact, |d| {
                d.child(self.inspection_controls(p, window, cx).mt_1())
            })
            .when(!editing_style && !stack, |d| d.child(self.wallpapers(p, window, cx)));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(tight, gpui::Styled::gap_1)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .when(compact, gpui::Styled::gap_2)
                    .when(!editing_style, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .child(desktop::preview(
                                    &title,
                                    &label,
                                    image,
                                    p,
                                    width,
                                    p.surface_style(state.visuals()),
                                ))
                                .when(short, |d| d.child(self.inspection_controls(p, window, cx))),
                        )
                    })
                    .child(summary),
            )
            .when(compact, |d| d.child(self.inspection_controls(p, window, cx)))
            .when(!editing_style && stack, |d| d.child(self.wallpapers(p, window, cx)))
            .when_some(self.inspector.notice, |d, message| {
                d.child(status("studio-launch", message, p.text).truncate())
            })
            .when(self.inspector.expanded(), |d| {
                let panel = if editing_style {
                    self.inspector.styles.render(
                        state,
                        &self.scroll,
                        image,
                        &self.inspector.reading,
                        &self.inspector.change_view,
                        Tools { palette: p, window, cx },
                    )
                } else {
                    details(
                        state,
                        self.inspector.accents.render(state, p, window, cx),
                        self.theme_tools(p, window, cx),
                        &self.inspector.reading,
                        p,
                        available,
                    )
                };
                let conflicts = state
                    .external
                    .as_ref()
                    .zip(state.selection.personalization.as_ref())
                    .map_or_default(|(latest, draft)| draft.conflicts(latest.choice(), state.chosen_design()));

                d.on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, w, cx| {
                    let page = &this.pages.appearance;
                    let offset = page.scroll.offset();
                    if !this.close_guard.confirming_close
                        && !this.pages.any_save_busy()
                        && crate::scroll::page(&page.scroll, event)
                        && page.scroll.offset() != offset
                    {
                        w.focus(&page.inspector.reading, cx);
                        this.navigation.browsing = true;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .children(conflicts.into_iter().enumerate().map(|(index, message)| {
                    div()
                        .id(("personalization-conflict", index))
                        .role(Role::Status)
                        .aria_label(message.clone())
                        .text_size(px(12.))
                        .text_color(rgb(crowbar_ui::compact::signal(p)))
                        .child(message)
                }))
                .child(panel.when(
                    self.inspector.reading.is_focused(window) && window.last_input_was_keyboard(),
                    |d| crowbar_ui::compact::focus_ring(d, p),
                ))
            })
            .when(editing_style, |d| d.child(self.wallpapers(p, window, cx)))
    }
}
