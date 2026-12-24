// SPDX-License-Identifier: MIT

use super::{
    AppearancePage, AppearanceState,
    tools::{Hint, Tools},
};
use crate::{Settings, pages::common::tab_focus};
use crowbar_actions::{
    ActionError,
    appearance::{self, AppearancePaths, PersonalPicture},
};
use crowbar_theme::wallpaper::Status;
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px};
use std::path::Path;

pub(super) struct Controls {
    pin: FocusHandle,
    follow: FocusHandle,
}

fn read(paths: &AppearancePaths, shown: Status, path: &Path) -> Result<PersonalPicture, ActionError> {
    let picture = PersonalPicture::read(path)?;
    appearance::load_wallpaper_for_edit(paths, shown)?;
    Ok(picture)
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            pin: tab_focus(cx),
            follow: tab_focus(cx),
        }
    }

    pub(super) fn render(
        &self,
        state: &AppearanceState,
        (available, paged): (f32, bool),
        tools: &Tools<'_, '_>,
    ) -> Div {
        let p = tools.palette;
        let source = crowbar_ui::wallpaper_label(state.latest().map(|_| state.wallpaper_status()));
        let enabled = state.editable();
        let pinned = state.pinned();
        let compact = paged || available < 368.;
        let hint = "Preview a private picture across themes. Save changes to keep it. Ctrl+Shift+W";
        let (label, name, width) = match (pinned, available < 248.) {
            (true, true) => ("Replace…", "Replace pinned picture…", 68.),
            (true, false) => ("Replace…", "Replace pinned picture…", 94.),
            (false, true) => ("Choose image…", "Choose image…", 96.),
            (false, false) => ("Choose image…", "Choose image…", 108.),
        };
        div()
            .flex()
            .items_center()
            .gap(px(if compact { 8. } else { 12. }))
            .child(
                div()
                    .id("saved-picture-source")
                    .role(Role::Status)
                    .aria_label(source)
                    .flex_shrink_0()
                    .text_size(p.interface.px(13.))
                    .font_weight(p.interface.emphasis())
                    .child(if pinned { "Pinned" } else { "Wallpapers" }),
            )
            .child(
                tools
                    .link("pin-wallpaper", &self.pin, label, enabled, |this, window, cx| {
                        this.pages.appearance.pin_wallpaper(window, cx);
                    })
                    .w(p.grow(width))
                    .px_0()
                    .aria_label(name)
                    .aria_description(hint)
                    .tooltip(move |_, cx| cx.new(|_| Hint(hint.into(), p)).into()),
            )
            .when(pinned, |d| {
                d.child(
                    tools
                        .link(
                            "follow-wallpaper",
                            &self.follow,
                            "Unpin",
                            enabled,
                            |this, window, cx| this.pages.appearance.unpin_wallpaper(window, cx),
                        )
                        .aria_label("Unpin and follow theme wallpaper")
                        .aria_description("Preview the theme wallpaper. Save changes to release the pin. Ctrl Alt W"),
                )
            })
    }
}

impl AppearancePage {
    pub(crate) fn pin_wallpaper(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.state.editable() {
            return;
        }
        self.state.begin("Choose a picture to use across themes.");
        window.focus(&self.wallpaper.pin, cx);
        self.scroll.scroll_to_item(0);
        cx.notify();
        let paths = self.paths.clone();
        let shown = self.state.saved().wallpaper_status();
        let picker = crowbar_ui::choose_file("Use across themes", cx);
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Some(path)) => Some(
                    cx.background_executor()
                        .spawn(async move { read(&paths, shown, &path) })
                        .await,
                ),
                Ok(None) => None,
                Err(_) => Some(Err(ActionError::unavailable(
                    "Could not choose a picture. Try Files or Viewer.",
                ))),
            };
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                page.state.picked(result);
                page.catch_up(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn unpin_wallpaper(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.editable() && self.state.pinned() {
            self.state.unpin();
            window.focus(&self.wallpaper.pin, cx);
            cx.notify();
        }
    }
}
