// SPDX-License-Identifier: MIT

use super::{AppearancePage, AppearanceState, Picture, Tools, artwork_label, tab_focus};
use crate::{Settings, layout, pages::AppStarter, pages::appearance::state::origin};
use crowbar_actions::{appearance::WallpaperOrigin, apps::AppsStartArgs};
use crowbar_protocol::launcher::theme_link;
use gpui::{Context, Div, FocusHandle, Role, Stateful, Window, div, prelude::*, rgb};

pub(super) struct Studio {
    focus: FocusHandle,
    opening: bool,
    notice: Option<&'static str>,
    start_app: AppStarter,
}

impl Studio {
    pub(super) fn new(start_app: AppStarter, cx: &mut Context<Settings>) -> Self {
        Self {
            focus: tab_focus(cx),
            opening: false,
            notice: None,
            start_app,
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub(super) fn notice(&self) -> Option<&'static str> {
        self.notice
    }

    pub(super) fn clear_notice(&mut self) {
        self.notice = None;
    }

    fn link(&self, tools: &Tools<'_, '_>) -> Stateful<Div> {
        tools
            .link(
                "open-theme-studio",
                &self.focus,
                if self.opening { "Opening…" } else { "Theme Studio" },
                !self.opening,
                |this, _, cx| this.pages.appearance.open_studio(cx),
            )
            .aria_description("Edit this theme in Theme Studio. Ctrl Shift E")
            .map(|b| layout::small(tools.palette, b).bg(gpui::transparent_black()))
    }
}

pub(super) fn picture_name(state: &AppearanceState) -> String {
    match state.picture() {
        Picture::Personal(_) => return "Personal picture".into(),
        Picture::Saved if state.pinned() => {
            return if state.wallpaper_status().origin == Some(WallpaperOrigin::Ambiguous) {
                "Unverified picture"
            } else {
                "Personal picture"
            }
            .into();
        }
        _ => {}
    }
    match state.selected_background() {
        Some(name) => artwork_label(state.entry_on_show(), name),
        None if state.saved().wallpaper_info().is_some() && matches!(state.picture(), Picture::Saved) => {
            "Saved artwork".into()
        }
        None => state.saved().builtin_wallpaper().label().into(),
    }
}

fn picture_source(state: &AppearanceState) -> &'static str {
    if state.pinned() {
        return "Kept across themes";
    }
    match (state.picture(), state.selected_background()) {
        (Picture::Saved, Some(_)) => "Saved choice",
        (Picture::Saved, None) if state.saved().wallpaper_info().is_some() => "Not in this theme",
        (_, None) => "Built-in",
        (_, name) => {
            let first = state.theme().and_then(|theme| theme.backgrounds.first());
            if first.map(String::as_str) == name {
                "Theme default"
            } else {
                "Unsaved choice"
            }
        }
    }
}

pub(super) fn variant(state: &AppearanceState) -> &'static str {
    state
        .theme()
        .map_or_else(|| state.saved().variant_label(), |theme| theme.variant_label())
}

impl AppearancePage {
    pub(crate) fn open_studio(&mut self, cx: &mut Context<Settings>) {
        let studio = &mut self.themes.studio;
        if studio.opening {
            return;
        }
        studio.opening = true;
        studio.notice = None;
        cx.notify();
        let start = studio.start_app.clone();
        let link = self.state.theme().map(|theme| theme_link(&theme.id));
        let launch = cx.background_executor().spawn(async move {
            start(&AppsStartArgs {
                id: "com.crowbaros.ThemeStudio.desktop".into(),
                files: Vec::new(),
                link,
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
                let studio = &mut page.themes.studio;
                studio.opening = false;
                studio.notice = Some(match (opened, page.state.has_unsaved_edits()) {
                    (true, false) => "Theme Studio opened.",
                    (true, true) => "Theme Studio opened. Your changes are still in Settings.",
                    (false, false) => "Could not open Theme Studio.",
                    (false, true) => "Could not open Theme Studio. Your changes are still in Settings.",
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(in super::super) fn details(&self, reader: &FocusHandle, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let p = tools.palette;
        let state = &self.state;
        let narrow = tools.width() < 336.;
        let item = |id, label: &'static str, text: String| {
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
                    tools
                        .status(id, text.clone(), p.text)
                        .aria_label(format!("{label}: {text}"))
                        .when(!narrow, |item| item.flex_1().truncate())
                        .when(narrow, |item| item.w_full().line_height(p.interface.line(16.))),
                )
        };
        let source = state.entry_on_show().map_or_else(
            || "No longer in your library".to_owned(),
            |entry| format!("{} · {}", origin(entry), entry.theme.id),
        );
        div()
            .p_3()
            .when(tools.width() < 568., Styled::p_2)
            .bg(rgb(p.surface))
            .rounded(gpui::px(10.))
            .id("theme-details")
            .role(Role::Group)
            .aria_label("Theme details")
            .aria_description("Shift with Page Down or Page Up scrolls the details.")
            .track_focus(reader)
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .text_size(p.interface.px(15.))
                            .font_weight(p.interface.emphasis())
                            .child("Theme details"),
                    )
                    .child(self.themes.studio.link(tools)),
            )
            .child(item(
                "variant-source",
                "Variant",
                format!("{} · {source}", variant(state)),
            ))
            .child(item(
                "wallpaper-source",
                "Wallpaper",
                format!("{} · {}", picture_name(state), picture_source(state)),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(self.style.links(tools)),
            )
    }
}
