// SPDX-License-Identifier: MIT
//! The sample of the desktop, on both pages and on the cards of the themes.

use super::{
    AppearancePage,
    state::{Entry, PictureFile},
    tools::Tools,
};
use crate::theme::Palette;
use crowbar_actions::appearance::{WallpaperTarget, thumbnails::ThumbnailSize};
use crowbar_theme::wallpaper::Fit;
use crowbar_ui::{SampleWallpaper, wallpaper_desktop_scene};
use gpui::{App, Div, Role, Stateful, Window, prelude::*};

impl AppearancePage {
    pub(in crate::pages) fn sample_files(&self) -> impl Iterator<Item = &PictureFile> {
        let state = &self.state;
        let shown = [WallpaperTarget::Desktop, WallpaperTarget::Lock]
            .into_iter()
            .flat_map(|target| [state.picture_file_on(target), state.listed_file_on(target)]);
        shown.flatten().chain(state.pictures_before())
    }

    fn picture_on_show(
        &self,
        target: WallpaperTarget,
        width: f32,
        scale: f32,
    ) -> Option<(&PictureFile, super::pictures::Shown)> {
        let size = ThumbnailSize::for_width((width * scale) as u32);
        let files = [self.state.picture_file_on(target), self.state.listed_file_on(target)];
        let shown = files
            .into_iter()
            .flatten()
            .filter_map(|file| Some((file, self.pictures.shown(file, size)?)));
        shown.min_by(|(_, one), (_, other)| other.opacity.total_cmp(&one.opacity))
    }

    #[cfg(test)]
    pub(crate) fn settled_picture(&self) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let (_, shown) = self.picture_on_show(WallpaperTarget::Desktop, 300., 1.)?;
        (shown.opacity >= 1.).then_some(shown.image)
    }

    #[cfg(test)]
    pub(crate) fn holds_only_pictures_on_show(&self) -> bool {
        self.pictures.holds_only_what_is_on_show()
    }

    pub(in crate::pages) fn sample_wallpaper(
        &self,
        target: WallpaperTarget,
        width: f32,
        window: &Window,
        cx: &App,
    ) -> SampleWallpaper {
        let (setup, colors) = (self.state.setup_on(target), self.state.colors().colors);
        let fit = setup.adjustments.fit;
        let picture = self
            .picture_on_show(target, width, window.scale_factor())
            .and_then(|(file, shown)| {
                let own_size = match fit {
                    Fit::Fill => shown.pixels(),
                    Fit::Fit | Fit::Center => self.pictures.own_size(file)?,
                };
                Some((shown, own_size))
            });
        SampleWallpaper {
            ground: setup.plain.map(|plain| plain.ground(&colors)),
            veil: setup.veil(&colors),
            fit,
            arriving: picture.as_ref().map(|(shown, _)| shown.opacity),
            image: picture.map(|(shown, own_size)| (shown.image, own_size)),
            display: window
                .display(cx)
                .and_then(|display| display.physical_size())
                .map(|size| size.width.0 as f32),
        }
    }

    pub(in crate::pages) fn shown_on_lock_screen(&self, width: f32, window: &Window) -> WallpaperTarget {
        let size = ThumbnailSize::for_width((width * window.scale_factor()) as u32);
        let own = self.state.picture_file_on(WallpaperTarget::Lock);
        if own.is_some_and(|own| self.pictures.missing(own, size)) {
            WallpaperTarget::Desktop
        } else {
            WallpaperTarget::Lock
        }
    }

    pub(in crate::pages) fn desktop_sample(&self, width: f32, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let state = &self.state;
        let wallpaper = self.sample_wallpaper(WallpaperTarget::Desktop, width, tools.window, tools.cx);
        let style = tools.palette.surface_style(state.preferences().visuals);
        wallpaper_desktop_scene(wallpaper, tools.palette, width, style)
            .id("desktop-preview")
            .role(Role::Image)
            .aria_label(format!(
                "Desktop preview: {} · {}",
                state.title(),
                state.wallpaper_name()
            ))
    }

    pub(super) fn theme_sample(&self, entry: &Entry, width: f32, tools: &Tools<'_, '_>) -> Div {
        let state = &self.state;
        let theme = entry.theme();
        let palette = Palette::from_theme(theme);
        let setup = state.setup();
        let on_show = state.theme().is_some_and(|shown| shown.id == theme.id);
        let shown = if setup.keep || on_show {
            self.picture_on_show(WallpaperTarget::Desktop, width, tools.window.scale_factor())
                .map(|(_, shown)| shown)
        } else {
            let size = ThumbnailSize::for_width((width * tools.window.scale_factor()) as u32);
            state.card_file(entry).and_then(|file| self.pictures.shown(file, size))
        };
        let colors = crowbar_theme::accessibility::display_colors(theme.appearance, &theme.colors).colors;
        let wallpaper = SampleWallpaper {
            ground: setup.plain.map(|plain| plain.ground(&colors)),
            veil: setup.veil(&colors),
            fit: match setup.adjustments.fit {
                Fit::Fit => Fit::Fit,
                Fit::Fill | Fit::Center => Fit::Fill,
            },
            arriving: shown.as_ref().map(|shown| shown.opacity),
            image: shown.map(|shown| {
                let pixels = shown.pixels();
                (shown.image, pixels)
            }),
            display: None,
        };
        let style = palette.surface_style(state.preferences().visuals);
        wallpaper_desktop_scene(wallpaper, palette, width, style)
    }
}
