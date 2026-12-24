// SPDX-License-Identifier: MIT

use super::{AppearanceState, Loaded, Unreadable};
use crate::theme::Palette;
use crowbar_actions::{ErrorKind, appearance::AppearancePreferences};
use crowbar_theme::accessibility::{DisplayColors, display_colors};
use crowbar_ui::FontBook;

pub(in super::super) fn palette(
    colors: &DisplayColors,
    preferences: &AppearancePreferences,
    book: &FontBook,
) -> Palette {
    Palette::from_display(colors)
        .with_fonts(book.shown(preferences.typography))
        .with_text_size(preferences.text_size)
        .with_icons(preferences.icons)
}

impl AppearanceState {
    pub(in super::super) fn colors(&self) -> DisplayColors {
        self.wanted_look().map_or_else(
            || self.saved().display_colors(),
            |theme| display_colors(theme.appearance, &theme.colors),
        )
    }

    pub(in super::super) fn observe(&mut self, read: Loaded) {
        self.loading = false;
        self.library = read.library;
        self.favorites = read.favorites;
        match read.latest {
            Ok(latest) => {
                self.latest = Some(latest);
                self.unreadable = None;
            }
            Err(error) => {
                self.unreadable = Some(Unreadable {
                    resets: error.kind == ErrorKind::CorruptState,
                    message: error.message,
                });
            }
        }
    }

    pub(in super::super) fn log(&self, event: &str) {
        log::info!(
            "STUDIO event={event} theme={} reduced_motion={} wallpaper={}",
            self.saved().theme_id(),
            self.saved().preferences().reduced_motion,
            self.latest()
                .and_then(crowbar_actions::appearance::AppearanceRevision::selected_background)
                .unwrap_or("none"),
        );
    }
}
