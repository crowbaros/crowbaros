// SPDX-License-Identifier: MIT

use super::Tools;
use super::{AppearancePage, Palette, Settings, tab_focus};
use crowbar_actions::appearance;
use crowbar_theme::wallpaper::Status;
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px};

enum Choice {
    Pin(std::path::PathBuf),
    FollowSaved,
    FollowSelection,
}

impl Choice {
    fn stage(
        self,
        paths: &appearance::AppearancePaths,
        shown: Status,
    ) -> Result<appearance::PhotoEdit, appearance::AppearanceError> {
        let expected = appearance::load_wallpaper_for_edit(paths, shown)?;
        match self {
            Self::Pin(path) => Ok(appearance::PhotoEdit::Pin(appearance::PersonalPicture::read(&path)?)),
            Self::FollowSaved => appearance::PhotoEdit::follow(paths, &expected),
            Self::FollowSelection => Ok(appearance::PhotoEdit::FollowSelection),
        }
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

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Settings>) {
        window.focus(&self.pin, cx);
    }

    pub(super) fn render(
        &self,
        page: &AppearancePage,
        paged: bool,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        let state = &page.state;
        let source = crowbar_ui::wallpaper_label(state.wallpaper_status());
        let tools = Tools { palette: p, window, cx };
        let enabled = state.can_change_picture();
        let available = page.inspector.wallpaper_width(window, state.text_size());
        let compact = paged || available < 368.;
        let heading = div()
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
                    .child(if state.photo_lock() { "Pinned" } else { "Wallpapers" }),
            );
        let hint = "Preview a private picture across themes. Save changes to keep it. Ctrl+Shift+W";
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
                    .w(p.grow(if available < 248. {
                        if state.photo_lock() { 68. } else { 96. }
                    } else if state.photo_lock() {
                        94.
                    } else {
                        108.
                    }))
                    .px_0()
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
                        .aria_description("Preview the theme wallpaper. Save changes to release the pin. Ctrl Alt W"),
                )
            })
    }
}

pub(super) fn stage(state: &super::AppearanceState, shown: Status, follow: bool, cx: &mut Context<Settings>) {
    let paths = state.paths.clone();
    let preview_epoch = state.preview_epoch;
    let staged = state.selection.theme || state.selection.wallpaper;
    let selection = (!follow).then(|| crowbar_ui::choose_file("Use across themes", cx));
    cx.spawn(async move |this, cx| {
        let choice = match selection {
            None if staged => Ok(Some(Choice::FollowSelection)),
            None => Ok(Some(Choice::FollowSaved)),
            Some(picker) => match picker.await {
                Ok(path) => Ok(path.map(Choice::Pin)),
                Err(_) => Err(crowbar_actions::ActionError::unavailable(
                    "Could not choose a picture. Try Files or Viewer.",
                )),
            },
        };
        let result = match choice {
            Ok(Some(choice)) => Some(
                cx.background_executor()
                    .spawn(async move { choice.stage(&paths, shown) })
                    .await,
            ),
            Ok(None) => None,
            Err(e) => Some(Err(e.into())),
        };
        let _ = this.update(cx, |this, cx| {
            let page = &mut this.pages.appearance;
            page.state.finish_picture(result, preview_epoch);
            page.check_store(cx);
            cx.notify();
        });
    })
    .detach();
}
