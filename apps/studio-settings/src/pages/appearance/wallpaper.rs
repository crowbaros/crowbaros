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
    pub(super) reading: bool,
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
            reading: false,
        }
    }

    fn busy(&self) -> bool {
        self.choosing || self.reading
    }

    pub(super) fn choose(&self, enabled: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
        tools
            .link(
                "choose-picture",
                &self.focus,
                "Choose image…",
                enabled && !self.busy(),
                |this, _, cx| this.pages.appearance.pick_wallpaper(cx),
            )
            .aria_description("Use a picture of your own across themes. Ctrl Shift W")
            .aria_keyshortcuts("Control+Shift+W")
    }
}

impl AppearancePage {
    pub(crate) fn pick_wallpaper(&mut self, cx: &mut Context<Settings>) {
        if !self.state.editable() || self.wallpaper.busy() {
            return;
        }
        self.wallpaper.choosing = true;
        cx.notify();
        let picker = crowbar_ui::choose_file("Use across themes", cx);
        cx.spawn(async move |this, cx| {
            let picked = picker.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                page.wallpaper.choosing = false;
                match picked {
                    Ok(Some(path)) => page.use_picture(path, cx),
                    Ok(None) => {}
                    Err(_) => page.state.error = Some("Could not choose a picture. Try Files or Viewer.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn use_picture(&mut self, path: PathBuf, cx: &mut Context<Settings>) {
        self.wallpaper.reading = true;
        let paths = self.paths.clone();
        let shown = (!self.state.sending()).then(|| self.state.saved().wallpaper_status());
        let reading = cx.background_executor().spawn(async move { read(&paths, shown, path) });
        cx.spawn(async move |this, cx| {
            let picture = reading.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                page.wallpaper.reading = false;
                match picture {
                    Ok((picture, file)) => {
                        page.state.choose_picture(picture, file);
                        page.send(cx);
                    }
                    Err(error) => {
                        page.state.error = Some(error.message);
                        page.read_store(cx);
                    }
                }
                page.closing &= page.unsaved();
                cx.notify();
            });
        })
        .detach();
    }
}
