// SPDX-License-Identifier: MIT
//! The Themes tab: the theme on the desktop, its wallpapers, and the gallery of every theme.

mod gallery;
mod grid;
mod header;
mod pictures;
mod strip;
mod studio;

use super::{
    AppearancePage, AppearanceState,
    state::{Entry, Picture, PictureFile},
    tools::{Hint, Tools},
};
use crate::{
    Settings,
    pages::{
        AppStarter,
        common::{tab_focus, toggled},
    },
};
use crowbar_actions::appearance::{AppearancePaths, thumbnails::ThumbnailSize};
use crowbar_theme::store::ThemeOrigin;
use gpui::{Context, Div, FocusHandle, RenderImage, Window, div, prelude::*, px};
use header::Header;
use std::sync::Arc;

pub(super) struct Themes {
    gallery: gallery::Gallery,
    strip: strip::Strip,
    pictures: pictures::Pictures,
    studio: studio::Studio,
    links: [FocusHandle; 2],
    apply_edits: FocusHandle,
}

impl Themes {
    pub(super) fn new(
        start_app: AppStarter,
        pictures: Option<&AppearancePaths>,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        Self {
            gallery: gallery::Gallery::new(window, cx),
            strip: strip::Strip::new(cx),
            pictures: pictures::Pictures::new(pictures, cx),
            studio: studio::Studio::new(start_app, cx),
            links: std::array::from_fn(|_| tab_focus(cx)),
            apply_edits: tab_focus(cx),
        }
    }

    pub(super) fn keep_picture(&mut self, picked: &PictureFile, saved: &PictureFile) {
        self.pictures.keep(picked, saved);
    }
}

fn artwork_label(entry: Option<&Entry>, name: &str) -> String {
    if entry.is_some_and(|entry| entry.listed.origin != ThemeOrigin::Personal) {
        crowbar_ui::artwork_title(name)
    } else {
        name.to_owned()
    }
}

fn picture_name(state: &AppearanceState) -> String {
    if state.unidentified() {
        return "Unverified picture".into();
    }
    if state.pinned() {
        return "Your picture".into();
    }
    match state.selected_background() {
        Some(name) => artwork_label(state.entry_on_show(), name),
        None if state.picture() == Picture::Saved && state.record().wallpaper_info().is_some() => {
            "Saved wallpaper".into()
        }
        None => state.builtin().into(),
    }
}

impl AppearancePage {
    pub(crate) fn desktop_picture(&self) -> Option<Arc<RenderImage>> {
        self.themes.pictures.render_image(self.state.picture_file()?)
    }

    pub(super) fn prepare_themes(&mut self, tab_shown: bool, window: &mut Window, cx: &mut Context<Settings>) {
        self.prepare_gallery(window, cx);
        let text = self.state.preferences().text_size;
        let header = Header::fit(window, text);
        self.themes.strip.prepare(&self.state, header.room, window, cx);
        let scale = window.scale_factor();
        let sized = |width: f32| ThumbnailSize::for_width((width * scale) as u32);
        let shown = self.state.picture_file().into_iter();
        let across = if tab_shown {
            sized(header.preview)
        } else {
            ThumbnailSize::Dense
        };
        let mut wanted: Vec<_> = shown.map(|file| (file.clone(), across)).collect();
        if tab_shown {
            let strip = self.strip_files().map(|file| (file.clone(), sized(header.tile)));
            wanted.extend(strip);
            let card = sized(self.themes.gallery.grid().scene);
            wanted.extend(self.card_files().map(|file| (file.clone(), card)));
        }
        let before = self.state.picture_before();
        wanted.extend(before.map(|file| (file.clone(), across)));
        let motion = !self.state.preferences().reduced_motion;
        self.themes.pictures.show(wanted, motion, window);
    }

    pub(super) fn themes(&self, tools: &Tools<'_, '_>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(if tools.width() < 336. { 6. } else { 10. }))
            .child(self.header(tools))
            .child(self.gallery(tools))
    }
}
