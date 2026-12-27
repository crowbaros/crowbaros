// SPDX-License-Identifier: MIT
//! The Themes tab: the theme on the desktop, its wallpapers, and the gallery of every theme.

mod gallery;
mod header;
mod strip;
mod studio;

use super::{
    AppearancePage, AppearanceState, grid,
    state::{Entry, PictureFile},
    tools::{Hint, Tools},
};
use crate::{
    Settings,
    pages::{
        AppStarter,
        common::{tab_focus, toggled},
    },
};
use crowbar_actions::appearance::thumbnails::ThumbnailSize;
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*, px};
use header::Header;

pub(super) struct Themes {
    gallery: gallery::Gallery,
    strip: strip::Strip,
    studio: studio::Studio,
    links: [FocusHandle; 2],
    apply_edits: FocusHandle,
}

impl Themes {
    pub(super) fn new(start_app: AppStarter, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            gallery: gallery::Gallery::new(window, cx),
            strip: strip::Strip::new(cx),
            studio: studio::Studio::new(start_app, cx),
            links: std::array::from_fn(|_| tab_focus(cx)),
            apply_edits: tab_focus(cx),
        }
    }
}

impl AppearancePage {
    pub(in crate::pages) fn show_pictures(
        &mut self,
        preview: f32,
        others: Vec<(PictureFile, ThumbnailSize)>,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        let preview = ThumbnailSize::for_width((preview * window.scale_factor()) as u32);
        let mut sampled = Vec::new();
        for file in self.sample_files() {
            if !sampled.contains(file) {
                sampled.push(file.clone());
            }
        }
        let mut wanted: Vec<_> = sampled.iter().map(|file| (file.clone(), preview)).collect();
        wanted.extend(others);
        let motion = !self.state.preferences().reduced_motion;
        self.pictures.measure(sampled, cx);
        self.pictures.show(wanted, motion, window);
    }

    pub(super) fn prepare_themes(&mut self, tab_shown: bool, window: &mut Window, cx: &mut Context<Settings>) {
        self.prepare_gallery(window, cx);
        let text = self.state.preferences().text_size;
        let header = Header::fit(window, text);
        self.themes.strip.prepare(&self.state, header.room, window, cx);
        let scale = window.scale_factor();
        let sized = |width: f32| ThumbnailSize::for_width((width * scale) as u32);
        let mut wanted = Vec::new();
        if tab_shown {
            let strip = self.strip_files().map(|file| (file.clone(), sized(header.tile)));
            wanted.extend(strip);
            let card = sized(self.themes.gallery.grid().scene);
            wanted.extend(self.card_files().map(|file| (file.clone(), card)));
        }
        let preview = if tab_shown {
            header.preview
        } else {
            super::style::PICTURE_WIDTH
        };
        self.show_pictures(preview, wanted, window, cx);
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
