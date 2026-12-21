// SPDX-License-Identifier: MIT

use super::{AppearancePage, AppearanceState, Palette, ReadState, Settings, accents, catalog, desktop, tab_focus};
use super::{Tools, editor::Editor, status};
use crate::pages::{AppStarter, choices::Choices};
use crowbar_actions::apps::AppsStartArgs;
use crowbar_theme::typography::TextSize;
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Window, div, prelude::*, px, rgb};

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Closed,
    Details,
    Editing(Section),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Style,
    Typography,
    Icons,
    Cursor,
    Applications,
}

pub(super) struct Inspector {
    pub(super) accents: accents::Controls,
    pub(super) styles: super::styles::Controls,
    pub(super) typography: super::typography::Controls,
    pub(super) icons: super::icons::Controls,
    applications: super::applications::Controls,
    pub(super) choices: Choices,
    fonts: FocusHandle,
    symbols: FocusHandle,
    programs: FocusHandle,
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

    pub(super) fn showing_details(&self) -> bool {
        self.view == View::Details
    }

    fn editing(&self) -> bool {
        matches!(self.view, View::Editing(_))
    }

    fn link(&self, section: Section) -> &FocusHandle {
        match section {
            Section::Style => &self.change_view,
            Section::Typography => &self.fonts,
            Section::Icons | Section::Cursor => &self.symbols,
            Section::Applications => &self.programs,
        }
    }

    pub(super) fn prepare_applications(
        &mut self,
        state: &AppearanceState,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        if self.view == View::Editing(Section::Applications) {
            self.applications.prepare(state, &mut self.choices, window, cx);
        }
    }

    pub(super) fn wallpaper_width(&self, window: &Window, text: TextSize) -> f32 {
        if self.editing() {
            super::content_width(window, text)
        } else {
            super::HeaderLayout::new(window, text).wallpaper_width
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
            || self.typography.focused(window)
            || self.icons.focused(window)
            || self.applications.focused(window)
            || [
                &self.details,
                &self.reset,
                &self.studio,
                &self.history,
                &self.change_view,
                &self.fonts,
                &self.symbols,
                &self.programs,
            ]
            .iter()
            .any(|focus| focus.is_focused(window))
    }

    pub(super) fn new(start_app: AppStarter, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            accents: accents::Controls::new(window, cx),
            styles: super::styles::Controls::new(cx),
            typography: super::typography::Controls::new(cx),
            icons: super::icons::Controls::new(cx),
            applications: super::applications::Controls::new(cx),
            choices: Choices::default(),
            fonts: tab_focus(cx),
            symbols: tab_focus(cx),
            programs: tab_focus(cx),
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

fn picture_description(state: &AppearanceState) -> (String, &'static str) {
    if state.photo_lock() {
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

fn details(
    state: &AppearanceState,
    accents: Div,
    (heading, tools): (Div, Div),
    reading: &FocusHandle,
    p: Palette,
    width: f32,
) -> Div {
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
                    .w(p.grow(70.))
                    .flex_shrink_0()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child(label),
            )
            .child(
                status(p, id, text, p.text)
                    .aria_label(format!("{label}: {value}"))
                    .when(!narrow, |item| item.flex_1().truncate())
                    .when(narrow, |item| item.w_full().line_height(p.interface.line(16.))),
            )
    };
    let reset = if state.photo_lock() {
        "Reset keeps your picture and locks."
    } else {
        "Reset keeps locks and global settings."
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
        .child(heading)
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
        .child(
            div()
                .text_size(p.interface.px(12.))
                .text_color(rgb(p.muted))
                .child(reset),
        )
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
        .child(accents.when(!stack, |d| d.min_w(p.grow(278.)).flex_1()))
        .child(sources)
}

impl AppearancePage {
    pub(crate) fn inspect(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.inspector.choices.close(window, cx);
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

    pub(crate) fn focus_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.inspector.expanded() {
            self.inspect(window, cx);
        }
        self.inspector.choices.hide();
        self.inspector.view = View::Editing(section);
        self.scroll.set_offset(Default::default());
        match section {
            Section::Style => self.inspector.styles.focus(window, cx),
            Section::Typography => self.inspector.typography.focus(window, cx),
            Section::Applications => self.inspector.applications.focus(window, cx),
            Section::Icons | Section::Cursor => {
                self.inspector
                    .icons
                    .open(section == Section::Cursor, self.settings_bridge.clone(), window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn keep_focus_on_save(&self, window: &Window) -> bool {
        match self.inspector.view {
            View::Editing(Section::Style) => self.inspector.styles.focused(window),
            View::Editing(Section::Applications) => self.inspector.applications.focused(window),
            View::Editing(Section::Typography) => self.inspector.typography.focused(window),
            View::Editing(Section::Icons | Section::Cursor) => self.inspector.icons.focused(window),
            _ => false,
        }
    }

    fn show_details(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.inspector.choices.hide();
        if let View::Editing(section) = self.inspector.view {
            window.focus(self.inspector.link(section), cx);
        }
        self.inspector.view = View::Details;
        cx.notify();
    }

    pub(super) fn dismiss_details(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if !self.inspector.expanded() {
            return false;
        }
        if self.inspector.editing() {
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
                let page = &mut this.pages.appearance;
                if opened {
                    page.pause_preview();
                }
                let inspector = &mut page.inspector;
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
                    .child(crate::layout::disclosure(p, inspector.expanded()))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if !event.keystroke.modifiers.modified() && event.keystroke.key == "down" {
                            cx.stop_propagation();
                            this.pages.appearance.focus_wallpaper(window, cx);
                        }
                    }))
                    .aria_description(
                        "Theme details. Ctrl I. Ctrl Shift I goes to Style. Ctrl Shift T goes to Typography. Ctrl Shift O goes to Icons. Ctrl Shift P goes to Cursors. Ctrl Shift A goes to Applications. \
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

    fn theme_tools(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> (Div, Div) {
        let inspector = &self.inspector;
        let tools = Tools { palette: p, window, cx };
        let heading = div().flex().flex_wrap().items_center().gap_1().justify_between().child(
            div()
                .text_size(p.interface.px(15.))
                .font_weight(p.interface.emphasis())
                .child("Theme details"),
        );
        let reset = tools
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
            .aria_description(
                "Reset this theme's accent, fonts, icons, cursor and wallpaper. Keep locks and global settings. Alt R",
            );
        let studio = tools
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
            .aria_description("Open Theme Studio in another window. Ctrl Shift E")
            .map(|b| crate::layout::small(p, b).bg(gpui::transparent_black()));
        let row = || div().flex().flex_wrap().items_center().gap_1();
        let (heading, links) = if tools.width() < 568. {
            (heading, row().child(reset).child(studio))
        } else {
            let actions = row()
                .child(crate::layout::small(p, reset).bg(gpui::transparent_black()))
                .child(studio);
            (heading.child(actions), row())
        };
        let links = links.children(
            [
                (
                    Section::Style,
                    "show-style",
                    "Style…",
                    "Choose a desktop style and density across themes. Ctrl Shift I",
                ),
                (
                    Section::Typography,
                    "show-typography",
                    "Typography…",
                    "Choose the text size and a font pair, or lock each font across themes. Ctrl Shift T",
                ),
                (
                    Section::Icons,
                    "show-icons",
                    "Icons & cursors…",
                    "Choose icons and folder color with Ctrl Shift O or cursor family and size with Ctrl Shift P.",
                ),
                (
                    Section::Applications,
                    "show-applications",
                    "Apps…",
                    "Choose colors for Editor, Foot or Ghostty. Ctrl Shift A",
                ),
            ]
            .into_iter()
            .map(|(section, id, label, description)| {
                tools
                    .link(id, inspector.link(section), label, true, move |this, w, cx| {
                        this.pages.appearance.focus_section(section, w, cx);
                        this.navigation.reveal = true;
                    })
                    .aria_description(description)
                    .map(|b| crate::layout::small(p, b).bg(gpui::transparent_black()))
            }),
        );
        (heading, links)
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
        let changed = state.has_unsaved_edits();
        let context = if neutral {
            format!("{variant} · Studio Mode · {label}")
        } else if state.photo_lock() && image.is_some() {
            format!("{variant} · {label} across themes")
        } else if changed && title.ends_with(variant) {
            label.clone()
        } else {
            format!("{variant} · {label}")
        };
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
        } = super::HeaderLayout::new(window, p.text_size());
        let editing = self.inspector.editing();
        let available = state.content_width(window);
        let compact = available < 456.;
        let sidebar = crate::layout::Layout::fit(window) == crate::layout::Layout::Sidebar;
        let short_scope = stack && sidebar && self.inspector.accents.custom_open();
        let stack_status = stack && !short_scope;
        let caption = if available < 336. && ready && !state.load_error && !changed {
            label.clone()
        } else {
            detail.clone()
        };
        let notice = p.contrast.notice().filter(|_| ready && !state.load_error);
        let show_context =
            !compact && !short_scope && changed && ready && !state.load_error && notice.is_none() && !neutral;
        let tight = compact && super::compact_content_height(state, window) < 96.;
        let width = if tight { width.min(56.) } else { width };
        let summary = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_1()
            .when(tight, |d| d.gap_0().line_height(p.interface.line(16.)))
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
                            .text_size(p.interface.px(if compact { 15. } else { 23. }))
                            .font_weight(FontWeight::BOLD)
                            .child(title.clone()),
                    )
                    .when(!narrow || (editing && !compact), |d| {
                        d.child(self.inspection_controls(p, window, cx))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h(p.grow(if tight { 16. } else { 22. }))
                    .when(stack_status, |d| d.flex_col().items_start().gap_1())
                    .when_some(state.preview_scope().filter(|_| sidebar), |d, preview| {
                        let scope = preview.label();
                        let text = if short_scope { preview.short() } else { scope };
                        let signal = crowbar_ui::compact::signal(p);
                        d.child(
                            status(p, "appearance-unsaved", text, signal)
                                .truncate()
                                .line_height(p.interface.line(18.))
                                .bg(gpui::rgba((signal << 8) | 0x16))
                                .rounded(px(6.))
                                .px_2()
                                .py(px(2.))
                                .flex_shrink_0()
                                .font_weight(p.interface.emphasis())
                                .aria_label(if state.accent_preview.is_some() {
                                    scope
                                } else {
                                    "Unsaved changes"
                                })
                                .aria_description(scope),
                        )
                    })
                    .when_some(notice, |d, note| {
                        d.child(
                            status(p, "contrast-notice", note, p.focus)
                                .when(!compact, gpui::Styled::flex_shrink_0)
                                .truncate()
                                .font_weight(p.interface.emphasis()),
                        )
                    })
                    .when(!compact || notice.is_none(), |row| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .min_w_0()
                                .when(stack_status, gpui::Styled::w_full)
                                .when(!stack_status, gpui::Styled::flex_1)
                                .when(show_context, |row| {
                                    row.child(
                                        status(p, "preview-context", context.clone(), p.muted)
                                            .truncate()
                                            .flex_1()
                                            .text_size(p.interface.px(13.))
                                            .tooltip(move |_, cx| {
                                                cx.new(|_| super::Hint(context.clone().into(), p)).into()
                                            }),
                                    )
                                })
                                .child(
                                    status(p, "active-design", caption.clone(), p.muted)
                                        .truncate()
                                        .when(show_context, |item| item.flex_shrink_0().max_w(gpui::relative(0.52)))
                                        .text_size(p.interface.px(if tight { 12. } else { 13. }))
                                        .aria_label(saved)
                                        .aria_description(caption)
                                        .tooltip(move |_, cx| cx.new(|_| super::Hint(detail.clone().into(), p)).into()),
                                ),
                        )
                    }),
            )
            .when(!editing && stack && !compact, |d| {
                d.child(self.inspection_controls(p, window, cx).mt_1())
            })
            .when(!editing && !stack, |d| d.child(self.wallpapers(p, window, cx)));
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
                    .when(!editing, |d| {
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
            .when(!editing && stack, |d| d.child(self.wallpapers(p, window, cx)))
            .when_some(self.inspector.notice, |d, message| {
                d.child(status(p, "studio-launch", message, p.text).truncate())
            })
            .when(self.inspector.expanded(), |d| {
                let panel = if let View::Editing(section) = self.inspector.view {
                    let editable = !state.in_flight() && !state.load_error;
                    let reader = &self.inspector.reading;
                    let editor = Editor {
                        state,
                        reader,
                        editable,
                        back: self.inspector.link(section),
                        tools: Tools { palette: p, window, cx },
                        rows: self
                            .inspector
                            .choices
                            .rows(
                                |this| &mut this.pages.appearance.inspector.choices,
                                editable,
                                p,
                                window,
                                cx,
                            )
                            .within(&self.scroll, reader),
                    };
                    match section {
                        Section::Style => self.inspector.styles.render(&editor, image),
                        Section::Applications => self.inspector.applications.render(&editor),
                        Section::Typography => self.inspector.typography.render(&editor),
                        Section::Icons | Section::Cursor => self.inspector.icons.render(&editor),
                    }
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
                let conflicts = state.personalization_conflicts();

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
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(crowbar_ui::compact::signal(p)))
                        .child(message)
                }))
                .child(panel.when(
                    self.inspector.reading.is_focused(window) && window.last_input_was_keyboard(),
                    |d| crowbar_ui::compact::focus_ring(d, p),
                ))
            })
            .when(editing, |d| d.child(self.wallpapers(p, window, cx)))
    }
}
