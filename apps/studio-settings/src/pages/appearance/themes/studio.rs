// SPDX-License-Identifier: MIT

use super::{AppearancePage, Tools, tab_focus};
use crate::{Settings, pages::AppStarter};
use crowbar_actions::apps::AppsStartArgs;
use crowbar_protocol::launcher::theme_link;
use crowbar_ui::{ButtonVariant, action_button, compact::focus_ring};
use gpui::{Context, Div, FocusHandle, Stateful, prelude::*, px};

pub(super) struct Studio {
    focus: FocusHandle,
    opening: bool,
    start_app: AppStarter,
}

impl Studio {
    pub(super) fn new(start_app: AppStarter, cx: &mut Context<Settings>) -> Self {
        Self {
            focus: tab_focus(cx),
            opening: false,
            start_app,
        }
    }

    pub(super) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub(super) fn button(&self, enabled: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let view = cx.weak_entity();
        let button = action_button(
            "customize-theme",
            &self.focus,
            if self.opening { "Opening…" } else { "Customize" },
            p,
            window,
            ButtonVariant::Primary,
            enabled && !self.opening,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| this.pages.wallpapers.appearance.open_studio(cx));
            },
        );
        let focused = self.focus.is_focused(window);
        crate::scroll::target(button, focused)
            .aria_label("Customize")
            .aria_description("Edit this theme in Theme Studio. Ctrl Shift E")
            .aria_keyshortcuts("Control+Shift+E")
            .flex_none()
            .h(p.grow(34.))
            .px(px(14.))
            .rounded(px(8.))
            .when(focused, |b| focus_ring(b, p))
    }
}

impl AppearancePage {
    pub(super) fn customizable(&self) -> bool {
        self.state.entry_on_show().is_some_and(|entry| !entry.listed.hidden)
    }

    pub(crate) fn open_studio(&mut self, cx: &mut Context<Settings>) {
        if self.themes.studio.opening || !self.customizable() {
            return;
        }
        let Some(link) = self.state.theme().map(|theme| theme_link(&theme.id)) else {
            return;
        };
        self.themes.studio.opening = true;
        self.state.clear_error();
        let start = self.themes.studio.start_app.clone();
        cx.notify();
        let launch = cx.background_executor().spawn(async move {
            start(&AppsStartArgs {
                id: "com.crowbaros.ThemeStudio.desktop".into(),
                files: Vec::new(),
                link: Some(link),
                start_for: None,
            })
        });
        cx.spawn(async move |this, cx| {
            let opened = launch.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers.appearance;
                page.themes.studio.opening = false;
                if let Err(error) = opened {
                    log::warn!("STUDIO event=customize-failed {error}");
                    page.state
                        .refuse("Theme Studio did not open. Try again, or open it from the launcher.");
                }
                cx.notify();
            });
        })
        .detach();
    }
}
