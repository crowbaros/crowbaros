// SPDX-License-Identifier: MIT

use super::Tools;
use super::{AppearanceState, Palette, SavedAppearance, Settings, SettingsPage, tab_focus};
use crowbar_actions::appearance;
use crowbar_theme::wallpaper::Status;
use gpui::{Context, Div, FocusHandle, FontWeight, PathPromptOptions, Role, Window, div, prelude::*, px};

enum Choice {
    Pin(std::path::PathBuf),
    Follow,
}

impl Choice {
    fn save(
        self,
        paths: &appearance::AppearancePaths,
        shown: Status,
    ) -> Result<SavedAppearance, appearance::AppearanceError> {
        let expected = appearance::load_wallpaper_for_edit(paths, shown)?;
        match self {
            Self::Pin(path) => appearance::pin_wallpaper(paths, &expected, &path),
            Self::Follow => appearance::follow_theme_wallpaper(paths, &expected),
        }
        .map(SavedAppearance::from)
    }
}

pub(super) struct Controls {
    pin: FocusHandle,
    follow: FocusHandle,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            pin: tab_focus(cx),
            follow: tab_focus(cx),
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.pin.is_focused(window) || self.follow.is_focused(window)
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Settings>) {
        window.focus(&self.pin, cx);
    }

    pub(super) fn render(&self, state: &AppearanceState, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let source = crowbar_ui::wallpaper_label(state.wallpaper_status());
        let tools = Tools { palette: p, window, cx };
        let enabled = state.can_change_picture();
        let compact = super::narrow_window(window) && super::short_window(window);
        let heading = div()
            .flex()
            .items_center()
            .gap(px(if compact { 6. } else { 12. }))
            .child(
                div()
                    .id("saved-picture-source")
                    .role(Role::Status)
                    .aria_label(source)
                    .flex_shrink_0()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if state.photo_lock() { "Pinned" } else { "Wallpapers" }),
            );
        let hint = if state.has_unsaved_edits() {
            "Save or undo your changes before choosing an image."
        } else {
            "Save a private copy and use it across themes. Ctrl+Shift+W"
        };
        heading
            .child(
                tools
                    .link(
                        "pin-wallpaper",
                        &self.pin,
                        if state.photo_lock() {
                            "Replace…"
                        } else {
                            "Choose image…"
                        },
                        enabled,
                        |this, window, cx| this.pages.appearance.change_picture(false, window, cx),
                    )
                    .w(px(if state.photo_lock() { 106. } else { 116. }))
                    .px_0()
                    .when(state.has_unsaved_edits(), |button| {
                        button
                            .opacity(1.)
                            .flex_col()
                            .line_height(px(14.))
                            .text_size(px(12.))
                            .text_color(gpui::rgb(p.muted))
                            .child(
                                div()
                                    .id("wallpaper-prerequisite")
                                    .role(Role::Status)
                                    .aria_label("Save or undo first")
                                    .font_weight(FontWeight::NORMAL)
                                    .text_size(px(11.))
                                    .child("Save or undo first"),
                            )
                    })
                    .aria_label(if state.photo_lock() {
                        "Replace pinned picture…"
                    } else {
                        "Choose image…"
                    })
                    .aria_description(hint)
                    .tooltip(move |_, cx| cx.new(|_| super::Hint(hint.into(), p)).into()),
            )
            .when(state.photo_lock(), |d| {
                d.child(
                    tools
                        .link(
                            "follow-wallpaper",
                            &self.follow,
                            "Unpin",
                            enabled,
                            |this, window, cx| this.pages.appearance.change_picture(true, window, cx),
                        )
                        .aria_label("Unpin and follow theme wallpaper")
                        .aria_description("Release the pin and restore the saved theme background. Ctrl Alt W"),
                )
            })
    }
}

pub(super) fn save(paths: appearance::AppearancePaths, shown: Status, follow: bool, cx: &mut Context<Settings>) {
    let selection = (!follow).then(|| {
        cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use across themes".into()),
        })
    });
    cx.spawn(async move |this, cx| {
        let choice = match selection {
            None => Ok(Some(Choice::Follow)),
            Some(picker) => match picker.await {
                Ok(Ok(Some(mut files))) if files.len() == 1 => Ok(files.pop().map(Choice::Pin)),
                Ok(Ok(None)) => Ok(None),
                _ => Err(crowbar_actions::ActionError::unavailable(
                    "Could not choose a picture. Try Files or Viewer.",
                )),
            },
        };
        let result = match choice {
            Ok(Some(choice)) => Some(
                cx.background_executor()
                    .spawn(async move { choice.save(&paths, shown) })
                    .await,
            ),
            Ok(None) => None,
            Err(e) => Some(Err(e.into())),
        };
        let _ = this.update(cx, |this, cx| {
            let page = &mut this.pages.appearance;
            if page.state.finish_picture(result) {
                page.refresh(cx);
            }
            page.check_store(cx);
            cx.notify();
        });
    })
    .detach();
}
