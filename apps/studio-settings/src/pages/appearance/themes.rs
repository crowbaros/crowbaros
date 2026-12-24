// SPDX-License-Identifier: MIT
//! The theme on show, its details and wallpapers, and the gallery of themes.

mod details;
mod gallery;
mod header;
mod layout;
mod pictures;

use super::{
    AppearancePage, AppearanceState, Panel,
    state::Picture,
    tools::{Hint, Tools, choice_hover, compact_height, content_width},
};
use crate::{
    Settings,
    pages::{
        AppStarter,
        common::{tab_focus, toggled},
    },
};
use crowbar_theme::store::{LibraryTheme, ThemeOrigin};
use gpui::{Context, FocusHandle, RenderImage, Window};
use std::sync::Arc;

pub(super) struct Themes {
    gallery: gallery::Gallery,
    pictures: pictures::Pictures,
    studio: details::Studio,
    customize: FocusHandle,
    undo: FocusHandle,
}

impl Themes {
    pub(super) fn new(start_app: AppStarter, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            gallery: gallery::Gallery::new(window, cx),
            pictures: pictures::Pictures::default(),
            studio: details::Studio::new(start_app, cx),
            customize: tab_focus(cx),
            undo: tab_focus(cx),
        }
    }

    pub(super) fn customize(&self) -> &FocusHandle {
        &self.customize
    }

    pub(super) fn desktop_picture(&self) -> Option<Arc<RenderImage>> {
        self.pictures.desktop().cloned().flatten()
    }

    pub(super) fn first_choice(&self) -> &FocusHandle {
        self.gallery.first_choice()
    }

    pub(super) fn browsing(&self, window: &Window) -> bool {
        self.gallery.themes_focused(window)
    }

    pub(super) fn tools_focused(&self, window: &Window) -> bool {
        self.customize.is_focused(window) || self.undo.is_focused(window) || self.studio.focused(window)
    }

    pub(super) fn clear_notice(&mut self) {
        self.studio.clear_notice();
    }

    pub(super) fn refresh(&mut self) {
        self.gallery.refresh();
        self.pictures.invalidate();
    }
}

fn artwork_label(entry: Option<&LibraryTheme>, name: &str) -> String {
    if entry.is_some_and(|entry| entry.origin != ThemeOrigin::Personal) {
        crowbar_ui::artwork_title(name)
    } else {
        name.to_owned()
    }
}
