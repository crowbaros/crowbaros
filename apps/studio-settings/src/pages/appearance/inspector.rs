// SPDX-License-Identifier: MIT

use super::{AppearancePage, AppearanceState, Palette, ReadState, Settings, accents, catalog, desktop, tab_focus};
use crate::pages::{
    AppStarter,
    common::{PageAction, page_action_button},
};
use crowbar_actions::apps::AppsStartArgs;
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Window, div, prelude::*, px, rgb};

pub(super) struct Inspector {
    pub(super) accents: accents::Controls,
    details: FocusHandle,
    reset: FocusHandle,
    studio: FocusHandle,
    history: FocusHandle,
    expanded: bool,
    opening: bool,
    notice: Option<&'static str>,
    start_app: AppStarter,
}

impl Inspector {
    pub(super) fn clear_notice(&mut self) {
        self.notice = None;
    }

    pub(super) fn history_handle(&self) -> &FocusHandle {
        &self.history
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.accents.focused(window)
            || [&self.details, &self.reset, &self.studio, &self.history]
                .iter()
                .any(|focus| focus.is_focused(window))
    }

    pub(super) fn new(start_app: AppStarter, cx: &mut Context<Settings>) -> Self {
        Self {
            accents: accents::Controls::new(cx),
            details: tab_focus(cx),
            reset: tab_focus(cx),
            studio: tab_focus(cx),
            history: tab_focus(cx),
            expanded: false,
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
        .truncate()
        .child(text)
}

fn picture_description(state: &AppearanceState) -> (&str, &'static str) {
    if state.photo_lock() && !state.selection.wallpaper {
        let name = if state
            .wallpaper_status()
            .is_some_and(|s| s.origin == Some(super::appearance::WallpaperOrigin::Ambiguous))
        {
            "Unverified picture"
        } else {
            "Personal picture"
        };
        return (name, "Locked across themes");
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
        return (catalog::picture_label(name), source);
    }
    if !state.selection.wallpaper
        && state.catalog_draft.is_none()
        && state
            .latest_revision()
            .is_some_and(|saved| saved.choice().wallpaper_info().is_some())
    {
        ("Saved artwork", "Outside this collection")
    } else {
        (state.displayed().wallpaper.label(), "Built-in")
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

fn details(state: &AppearanceState, accents: Div, p: Palette) -> Div {
    let (name, source) = picture_description(state);
    let prefs = state.displayed();
    let switch = |value, changed| {
        let value = if value { "On" } else { "Off" };
        let source = if changed {
            "Unsaved global setting"
        } else {
            "Global setting"
        };
        format!("{value} · {source}")
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .bg(rgb(p.surface))
        .rounded(px(8.))
        .child(accents)
        .child(status("variant-source", format!("Variant: {}", variant(state)), p.text))
        .child(status(
            "wallpaper-source",
            format!("Wallpaper: {name} · {source}"),
            p.text,
        ))
        .child(status(
            "studio-source",
            format!("Studio Mode: {}", switch(prefs.studio, state.selection.studio)),
            p.text,
        ))
        .child(status(
            "motion-source",
            format!(
                "Reduced motion: {}",
                switch(prefs.reduced_motion, state.selection.reduced_motion)
            ),
            p.text,
        ))
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(p.muted))
                .child("Reset theme keeps locks and global settings. Save to apply."),
        )
}

impl AppearancePage {
    pub(crate) fn inspect(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.inspector.expanded = !self.inspector.expanded;
        if self.inspector.expanded {
            if !self.gallery.themes_focused(window) {
                window.focus(&self.inspector.details, cx);
            }
            self.scroll.scroll_to_item(0);
        } else if self.inspector.accents.focused(window) {
            window.focus(&self.inspector.details, cx);
        }
        cx.notify();
    }

    pub(super) fn dismiss_details(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if !self.inspector.expanded {
            return false;
        }
        self.inspect(window, cx);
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
        let action = |id: &'static str, focus, label: &'static str, enabled| PageAction {
            id: id.into(),
            focus,
            label: label.into(),
            p,
            primary: false,
            enabled,
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                page_action_button(
                    action(
                        "inspect-theme",
                        &inspector.details,
                        if inspector.expanded { "Hide details" } else { "Inspect" },
                        true,
                    ),
                    window,
                    cx,
                    |this, window, cx| this.pages.appearance.inspect(window, cx),
                )
                .px_2()
                .h(px(32.))
                .text_size(px(12.))
                .aria_description("Show sources and locks. Ctrl I"),
            )
            .child(
                page_action_button(
                    action("reset-theme", &inspector.reset, "Reset theme", self.state.can_reset()),
                    window,
                    cx,
                    |this, _, cx| {
                        this.close_guard.keep_editing();
                        this.pages.appearance.reset_theme(cx);
                    },
                )
                .px_2()
                .h(px(32.))
                .text_size(px(12.))
                .aria_description("Reset this theme's accent and wallpaper. Keep locks and global settings. Alt R"),
            )
            .child(
                page_action_button(
                    action(
                        "open-theme-studio",
                        &inspector.studio,
                        if inspector.opening {
                            "Opening…"
                        } else {
                            "Theme Studio"
                        },
                        !inspector.opening,
                    ),
                    window,
                    cx,
                    |this, _, cx| this.pages.appearance.open_studio(cx),
                )
                .px_2()
                .h(px(32.))
                .text_size(px(12.))
                .aria_description("Open Theme Studio in another window. Ctrl Shift E"),
            )
            .child(
                page_action_button(
                    action(
                        "appearance-history",
                        &inspector.history,
                        "History",
                        !self.state.in_flight(),
                    ),
                    window,
                    cx,
                    |this, window, cx| {
                        if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                            this.pages.appearance.toggle_history(window, cx);
                        }
                    },
                )
                .px_2()
                .h(px(32.))
                .text_size(px(12.))
                .aria_description("Compare and restore saved appearances. Ctrl H"),
            )
    }

    pub(super) fn inspector(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let state = &self.state;
        let active = state.saved_name();
        let ready = state.read == ReadState::Ready;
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
            "Neutral canvas"
        } else if !ready {
            "Loading appearance"
        } else if state.load_error || picture.is_some_and(Option::is_none) {
            "Wallpaper unavailable"
        } else if image.is_none() {
            "Loading wallpaper"
        } else {
            picture_description(state).0
        };
        let context = if neutral {
            format!("{variant} · Studio Mode · {label}")
        } else if state.photo_lock() && !state.selection.wallpaper && image.is_some() {
            format!("{variant} · {label} locked")
        } else {
            format!("{variant} · {label}")
        };
        let summary = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(21.))
                            .font_weight(FontWeight::BOLD)
                            .child(title.clone()),
                    )
                    .when(state.has_unsaved_edits(), |d| {
                        d.child(status("appearance-unsaved", "Unsaved changes", p.focus))
                    }),
            )
            .child(status("active-design", saved, p.muted))
            .when(ready, |d| {
                d.child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(context),
                )
            })
            .child(self.inspection_controls(p, window, cx));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(desktop::preview(&title, label, image, p))
                    .child(summary),
            )
            .when_some(self.inspector.notice, |d, message| {
                d.child(status("studio-launch", message, p.text))
            })
            .when(self.inspector.expanded, |d| {
                d.child(details(state, self.inspector.accents.render(state, p, window, cx), p))
            })
    }
}
