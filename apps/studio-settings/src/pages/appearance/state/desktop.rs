// SPDX-License-Identifier: MIT

use super::{AppearanceState, Loaded, PREVIEW_ENDED, Picture, PreviewScope};
use crate::theme::Palette;
use crowbar_actions::{
    ErrorKind,
    appearance::{AppearancePreferences, LiveEdit},
};
use crowbar_theme::{
    ActiveTheme,
    accessibility::{ContrastMode, DisplayColors, display_colors},
    store::SavedAppearance,
};
use crowbar_ui::FontBook;

fn look(saved: &SavedAppearance) -> ActiveTheme {
    ActiveTheme {
        generation: 0,
        ..saved.active_without_path()
    }
}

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
        self.pending_theme().map_or_else(
            || self.saved().display_colors(),
            |theme| display_colors(theme.appearance, &theme.colors),
        )
    }

    pub(in super::super) fn observe(&mut self, read: Loaded) {
        let opening = std::mem::take(&mut self.loading);
        let reloaded = opening && (self.latest.is_some() || self.load_error);
        self.library = read.library;
        self.library.retain(|entry| !entry.hidden);
        self.favorites = read.favorites;
        let latest = match read.latest {
            Ok(latest) => latest,
            Err(error) => {
                self.load_error = true;
                self.error = Some(match error.kind {
                    ErrorKind::CorruptState => format!("{} Press Super+Ctrl+Shift+R to reset it.", error.message),
                    _ => error.message,
                });
                self.status.clear();
                return;
            }
        };
        let before = self.latest.replace(latest);
        let after = self.saved();
        let (replaced, restyled) = before.as_ref().map_or((false, false), |before| {
            let before = before.choice();
            (before != after, look(before) != look(after))
        });
        if opening {
            self.discard();
        }
        if std::mem::take(&mut self.load_error) || (restyled && !self.has_unsaved_edits()) {
            self.error = None;
        }
        if reloaded {
            self.status = "Reloaded saved preferences.".into();
        }
        self.settle();
        if replaced && self.has_unsaved_edits() {
            self.pause_preview();
        }
    }

    pub(in super::super) fn live_edit(&self) -> Option<LiveEdit> {
        if self.load_error || self.preview_paused || !self.has_unsaved_edits() {
            return None;
        }
        let saved = self.saved();
        let mut active = saved.active_without_path();
        if let Some(theme) = self.pending_theme() {
            active = ActiveTheme::from_theme(theme, None);
        }
        let AppearancePreferences {
            visuals,
            typography,
            text_size,
            icons,
            cursor,
            reduced_motion,
        } = self.preferences();
        let picture = self.picture();
        active = ActiveTheme {
            visuals,
            typography,
            text_size,
            icons,
            cursor,
            background: match picture {
                Picture::Saved => active.background,
                Picture::Theme(_, name) => Some(name.into()),
                Picture::Personal(_) | Picture::Builtin => None,
            },
            ..active
        };
        let edit = LiveEdit::settings(saved.revision(), active, reduced_motion);
        Some(match picture {
            Picture::Saved => edit,
            Picture::Builtin => edit.builtin(),
            Picture::Personal(picture) => edit.personal(picture),
            Picture::Theme(theme, name) => edit.catalog(theme, name, None),
        })
    }

    pub(in super::super) fn log(&self, event: &str) {
        log::info!(
            "STUDIO event={event} theme={} reduced_motion={} wallpaper={}",
            self.theme().map_or(self.saved().theme_id(), |theme| &theme.id),
            self.preferences().reduced_motion,
            self.selected_background().unwrap_or("none"),
        );
    }

    pub(crate) fn compact_notice(&self) -> Option<&str> {
        if !self.readable() {
            return None;
        }
        if let Some(saved) = self.status.strip_suffix(" to see the new colors.") {
            return Some(saved);
        }
        match self.status.as_str() {
            "" if self.has_unsaved_edits() && self.colors().contrast == ContrastMode::Adjusted => Some("Safer colors"),
            "" => None,
            PREVIEW_ENDED => Some("Preview ended"),
            status if self.has_unsaved_edits() => Some(status),
            _ => None,
        }
    }

    pub(in super::super) fn footer_status(&self) -> String {
        if self.loading {
            "Loading appearance…".into()
        } else if self.load_error {
            "Cannot read the saved appearance.".into()
        } else if !self.status.is_empty() {
            self.status.clone()
        } else {
            match self.preview_scope() {
                None => "All changes saved".into(),
                Some(PreviewScope::Desktop) => {
                    format!("Previewing on your desktop. Undo returns to {}.", self.saved_name())
                }
                Some(PreviewScope::Settings) => "Preview in Settings. Save to keep your changes.".into(),
            }
        }
    }
}
