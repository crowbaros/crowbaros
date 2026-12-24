// SPDX-License-Identifier: MIT

use super::{AppearancePage, state::PictureFile, tools::Tools};
use crate::{Settings, pages::common::tab_focus};
use crowbar_actions::{
    ActionError,
    appearance::{self, AppearancePaths, PersonalPicture},
};
use crowbar_theme::wallpaper::Status;
use gpui::{Context, Div, FocusHandle, Stateful, prelude::*};
use std::path::PathBuf;

pub(super) struct Controls {
    focus: FocusHandle,
    choosing: bool,
}

fn read(
    paths: &AppearancePaths,
    shown: Option<Status>,
    path: PathBuf,
) -> Result<(PersonalPicture, PictureFile), ActionError> {
    if let Some(shown) = shown {
        appearance::load_wallpaper_for_edit(paths, shown)?;
    }
    Ok((PersonalPicture::read(&path)?, PictureFile::read(path)))
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            focus: tab_focus(cx),
            choosing: false,
        }
    }

    pub(super) fn choose(&self, enabled: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
        tools
            .link(
                "choose-picture",
                &self.focus,
                "Choose image…",
                enabled && !self.choosing,
                |this, _, cx| this.pages.appearance.pick_wallpaper(cx),
            )
            .aria_description("Use a picture of your own across themes. Ctrl Shift W")
            .aria_keyshortcuts("Control+Shift+W")
    }
}

impl AppearancePage {
    pub(crate) fn pick_wallpaper(&mut self, cx: &mut Context<Settings>) {
        if !self.state.editable() || self.wallpaper.choosing {
            return;
        }
        self.wallpaper.choosing = true;
        cx.notify();
        let picker = crowbar_ui::choose_file("Use across themes", cx);
        cx.spawn(async move |this, cx| {
            let picked = match picker.await {
                Ok(Some(path)) => {
                    let Ok((paths, shown)) = this.read_with(cx, |this, _| {
                        let page = &this.pages.appearance;
                        let state = &page.state;
                        let shown = (!state.sending()).then(|| state.saved().wallpaper_status());
                        (page.paths.clone(), shown)
                    }) else {
                        return;
                    };
                    let work = async move { read(&paths, shown, path) };
                    Some(cx.background_executor().spawn(work).await)
                }
                Ok(None) => None,
                Err(_) => Some(Err(ActionError::unavailable(
                    "Could not choose a picture. Try Files or Viewer.",
                ))),
            };
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                page.wallpaper.choosing = false;
                match picked {
                    Some(Ok((picture, file))) => {
                        page.state.choose_picture(picture, file);
                        page.send(cx);
                    }
                    Some(Err(error)) => {
                        page.state.error = Some(error.message);
                        page.read_store(cx);
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}
