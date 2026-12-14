// SPDX-License-Identifier: MIT

use super::{AppearanceState, Palette, SavedAppearance, Settings, SettingsPage, tab_focus};
use crate::pages::common::{PageAction, page_action_button};
use crowbar_actions::appearance;
use crowbar_theme::wallpaper::Status;
use gpui::{Context, Div, FocusHandle, PathPromptOptions, Role, Window, div, prelude::*, px, rgb};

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
        let button = |id: &'static str, label: &'static str, focus, follow| {
            page_action_button(
                PageAction {
                    id: id.into(),
                    focus,
                    label: label.into(),
                    p,
                    primary: false,
                    enabled: state.can_change_picture(),
                },
                window,
                cx,
                move |this, window, cx| this.pages.appearance.change_picture(follow, window, cx),
            )
            .px_2()
            .h(px(30.))
            .text_size(px(12.))
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("saved-picture-source")
                    .role(Role::Status)
                    .aria_label(source)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(source),
            )
            .child(
                button("pin-wallpaper", "Pin a picture…", &self.pin, false)
                    .aria_description("Pin a personal picture immediately across themes. Ctrl Shift W"),
            )
            .when(state.photo_lock(), |d| {
                d.child(
                    button("follow-wallpaper", "Follow theme wallpaper", &self.follow, true)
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
            prompt: Some("Pin as wallpaper".into()),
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
