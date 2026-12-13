// SPDX-License-Identifier: MIT

use super::{
    AppearancePage, AppearanceState, Palette, SaveOutcome, SavedAppearance, Settings, SettingsPage, tab_focus,
};
use crate::pages::common::{PageAction, page_action_button};
use crowbar_actions::appearance;
use crowbar_theme::wallpaper::Status;
use gpui::{Context, Div, FocusHandle, PathPromptOptions, Role, Window, div, prelude::*, px, rgb};

enum Choice {
    Pin(std::path::PathBuf),
    Follow,
}

impl Choice {
    fn save(self, paths: &appearance::AppearancePaths, shown: Status) -> Result<SavedAppearance, String> {
        let expected = appearance::load_wallpaper_for_edit(paths, shown).map_err(|e| e.message)?;
        match self {
            Self::Pin(path) => appearance::pin_wallpaper(paths, &expected, &path),
            Self::Follow => appearance::follow_theme_wallpaper(paths, &expected),
        }
        .map(SavedAppearance::from)
        .map_err(|e| e.to_string())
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
}

impl AppearanceState {
    pub(super) fn wallpaper_status(&self) -> Option<Status> {
        if self.load_error {
            return None;
        }
        Some(self.latest_revision()?.choice().wallpaper_status())
    }

    fn can_change_picture(&self) -> bool {
        !self.in_flight() && !self.has_unsaved_edits() && self.wallpaper_status().is_some()
    }

    fn finish_picture(&mut self, result: Option<Result<SavedAppearance, String>>) -> bool {
        if result.as_ref().is_none_or(Result::is_err)
            && let Some(current) = self.external.take()
        {
            self.adopt(current);
        }
        if let Some(result) = result {
            return self.finish_save(result) == SaveOutcome::Refresh;
        }
        self.busy = false;
        self.status.clear();
        false
    }
}

impl AppearancePage {
    pub(crate) fn change_picture(&mut self, follow: bool, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.state.can_change_picture() {
            if !self.state.in_flight() && self.state.has_unsaved_edits() {
                self.state.status = "Save or undo your draft before changing the pinned picture.".into();
                cx.notify();
            }
            return;
        }
        let Some(shown) = self
            .state
            .wallpaper_status()
            .filter(|status| !follow || status.pinned())
        else {
            return;
        };
        let paths = self.state.paths.clone();
        self.state.busy = true;
        self.state.status = if follow {
            "Following theme wallpaper…"
        } else {
            "Choose a picture to pin."
        }
        .into();
        window.focus(&self.wallpaper.pin, cx);
        self.scroll.scroll_to_item(2);
        cx.notify();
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
                    _ => Err("Could not choose a picture. Try Files or Viewer.".to_owned()),
                },
            };
            let result = match choice {
                Ok(Some(choice)) => Some(
                    cx.background_executor()
                        .spawn(async move { choice.save(&paths, shown) })
                        .await,
                ),
                Ok(None) => None,
                Err(e) => Some(Err(e)),
            };
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                if page.state.finish_picture(result) {
                    page.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn picture_controls(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let source = crowbar_ui::wallpaper_label(self.state.wallpaper_status());
        let button = |id: &'static str, label: &'static str, focus, follow| {
            page_action_button(
                PageAction {
                    id: id.into(),
                    focus,
                    label: label.into(),
                    p,
                    primary: false,
                    enabled: self.state.can_change_picture(),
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
                button("pin-wallpaper", "Pin a picture…", &self.wallpaper.pin, false)
                    .aria_description("Pin a personal picture immediately across themes. Ctrl Shift W"),
            )
            .when(self.state.photo_lock(), |d| {
                d.child(
                    button(
                        "follow-wallpaper",
                        "Follow theme wallpaper",
                        &self.wallpaper.follow,
                        true,
                    )
                    .aria_description("Release the pin and restore the saved theme background. Ctrl Alt W"),
                )
            })
    }
}
