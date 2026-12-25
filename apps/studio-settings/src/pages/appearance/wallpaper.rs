// SPDX-License-Identifier: MIT

use super::{
    AppearancePage,
    state::{AppearanceState, PictureFile},
    tools::Tools,
};
use crate::{Settings, pages::common::tab_focus};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{self, AppearancePaths, PersonalPicture},
};
use crowbar_theme::wallpaper::Status;
use gpui::{Context, Div, FocusHandle, Stateful, prelude::*};
use std::path::PathBuf;

pub(super) struct Controls {
    focus: FocusHandle,
    choosing: bool,
}

pub(super) fn moved(paths: &AppearancePaths, shown: Status) -> Option<ActionError> {
    let error = appearance::load_wallpaper_for_edit(paths, shown).err()?;
    (error.kind == ErrorKind::Conflict)
        .then(|| ActionError::conflict("The desktop changed a moment ago, so choose it again."))
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            focus: tab_focus(cx),
            choosing: false,
        }
    }

    pub(super) fn choose(&self, state: &AppearanceState, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let opening = state.opening_picture();
        tools
            .link(
                "choose-picture",
                &self.focus,
                if opening { "Opening…" } else { "Choose image…" },
                state.editable() && !self.choosing && !opening,
                |this, _, cx| this.pages.appearance.pick_wallpaper(cx),
            )
            .aria_label(if opening {
                "Opening your picture"
            } else {
                "Choose image…"
            })
            .aria_description("Use a picture of your own across themes. Ctrl Shift W")
            .aria_keyshortcuts("Control+Shift+W")
    }
}

impl AppearancePage {
    pub(crate) fn pick_wallpaper(&mut self, cx: &mut Context<Settings>) {
        if !self.state.editable() || self.wallpaper.choosing || self.state.opening_picture() {
            return;
        }
        self.wallpaper.choosing = true;
        self.state.clear_error();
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
                    Err(_) => page.state.refuse("Could not choose a picture. Try Files or Viewer."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn use_picture(&mut self, path: PathBuf, cx: &mut Context<Settings>) {
        let opening = self.state.open_picture();
        cx.notify();
        let reading = cx
            .background_executor()
            .spawn(async move { Ok((PersonalPicture::read(&path)?, PictureFile::read(path))) });
        cx.spawn(async move |this, cx| {
            let picture = reading.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                page.state.picture_opened(opening, picture);
                page.go_on(cx);
            });
        })
        .detach();
    }
}
