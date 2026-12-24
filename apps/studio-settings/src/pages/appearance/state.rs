// SPDX-License-Identifier: MIT
//! The saved desktop, the changes waiting for Save, and what the page shows of both.

mod choice;
mod desktop;
#[cfg(test)]
mod tests;

pub(super) use choice::{Picture, origin};
pub(super) use desktop::palette;

use crowbar_actions::{
    ActionError,
    appearance::{AppearanceChange, AppearancePreferences, AppearanceRevision, PreferenceEdits, SaveResult},
};
use crowbar_theme::{
    Theme,
    cursor::CursorEdits,
    icons::IconEdits,
    store::{LibraryTheme, SavedAppearance},
    style::StyleEdits,
    typography::FontEdits,
};
use std::sync::LazyLock;

static NOTHING_SAVED: LazyLock<SavedAppearance> = LazyLock::new(SavedAppearance::default);

const REOPEN: &str = "Reopen affected apps to see the new colors.";
const PREVIEW_ENDED: &str = "Desktop preview ended. Your changes are still in Settings.";

pub(super) struct Loaded {
    pub(super) latest: Result<AppearanceRevision, ActionError>,
    pub(super) library: Vec<LibraryTheme>,
    pub(super) favorites: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreviewScope {
    Desktop,
    Settings,
}

impl PreviewScope {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop preview",
            Self::Settings => "Settings preview",
        }
    }

    pub(crate) fn short(self) -> &'static str {
        match self {
            Self::Desktop => "Live",
            Self::Settings => "Local",
        }
    }
}

pub(crate) struct AppearanceState {
    latest: Option<AppearanceRevision>,
    pending: AppearanceChange,
    library: Vec<LibraryTheme>,
    favorites: Vec<String>,
    loading: bool,
    load_error: bool,
    pub(super) busy: bool,
    desktop_preview: bool,
    preview_paused: bool,
    interrupted: bool,
    pub(crate) error: Option<String>,
    pub(super) status: String,
}

fn change<T: PartialEq>(saved: T, wanted: T) -> Option<T> {
    (saved != wanted).then_some(wanted)
}

fn edits(saved: &AppearancePreferences, wanted: &AppearancePreferences) -> PreferenceEdits {
    let (style, next) = (saved.visuals, wanted.visuals);
    let (fonts, chosen) = (saved.typography, wanted.typography);
    PreferenceEdits {
        visuals: StyleEdits {
            style: change(style.style, next.style),
            density: change(style.density, next.density),
            bar_height: change(style.bar_height, next.bar_height),
            dock_icons: change(style.dock_icons, next.dock_icons),
            frame_border: change(style.frame_border, next.frame_border),
            corners: change(style.corners, next.corners),
            shadow: change(style.shadow, next.shadow),
        },
        typography: FontEdits {
            pairing: None,
            interface_family: change(fonts.interface.family, chosen.interface.family),
            interface_weight: change(fonts.interface.weight, chosen.interface.weight),
            monospace_family: change(fonts.monospace.family, chosen.monospace.family),
            monospace_weight: change(fonts.monospace.weight, chosen.monospace.weight),
        },
        icons: IconEdits {
            treatment: change(saved.icons.treatment, wanted.icons.treatment),
            folder: change(saved.icons.folder, wanted.icons.folder),
        },
        cursor: CursorEdits {
            family: change(saved.cursor.family, wanted.cursor.family),
            size: change(saved.cursor.size, wanted.cursor.size),
        },
        text_size: change(saved.text_size, wanted.text_size),
        reduced_motion: change(saved.reduced_motion, wanted.reduced_motion),
    }
}

impl AppearanceState {
    pub(super) fn new() -> Self {
        Self {
            latest: None,
            pending: AppearanceChange::default(),
            library: Vec::new(),
            favorites: Vec::new(),
            loading: true,
            load_error: false,
            busy: false,
            desktop_preview: false,
            preview_paused: false,
            interrupted: false,
            error: None,
            status: String::new(),
        }
    }

    pub(super) fn latest(&self) -> Option<&AppearanceRevision> {
        self.latest.as_ref()
    }

    pub(super) fn saved(&self) -> &SavedAppearance {
        self.latest.as_ref().map_or(&NOTHING_SAVED, AppearanceRevision::choice)
    }

    pub(super) fn library(&self) -> &[LibraryTheme] {
        &self.library
    }

    pub(super) fn favorite(&self, theme: &Theme) -> bool {
        self.favorites.contains(&theme.id)
    }

    pub(super) fn ready(&self) -> bool {
        !self.loading
    }

    pub(super) fn readable(&self) -> bool {
        !self.loading && !self.load_error
    }

    pub(super) fn in_flight(&self) -> bool {
        self.loading || self.busy
    }

    pub(super) fn editable(&self) -> bool {
        self.readable() && !self.busy
    }

    pub(crate) fn has_unsaved_edits(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn can_save(&self) -> bool {
        self.editable() && self.has_unsaved_edits()
    }

    pub(super) fn offers_undo(&self) -> bool {
        !self.has_unsaved_edits() && self.saved().can_undo()
    }

    pub(super) fn preferences(&self) -> AppearancePreferences {
        let mut preferences = *self.saved().preferences();
        self.pending.preferences.apply(&mut preferences);
        preferences
    }

    pub(super) fn motion_changed(&self) -> bool {
        self.pending.preferences.reduced_motion.is_some()
    }

    pub(crate) fn edit(&mut self, change: impl FnOnce(&mut AppearancePreferences)) {
        let mut wanted = self.preferences();
        change(&mut wanted);
        self.pending.preferences = edits(self.saved().preferences(), &wanted);
        self.changed();
    }

    fn changed(&mut self) {
        self.preview_paused = false;
        self.status.clear();
        if !self.load_error {
            self.error = None;
        }
    }

    pub(super) fn discard(&mut self) {
        self.pending = AppearanceChange::default();
        self.desktop_preview = false;
        self.changed();
    }

    pub(super) fn begin_save(&mut self) -> Option<AppearanceChange> {
        if !self.can_save() {
            return None;
        }
        self.begin("Saving…");
        Some(self.pending.clone())
    }

    pub(super) fn begin(&mut self, status: &str) {
        self.busy = true;
        self.interrupted = false;
        self.error = None;
        self.status = status.into();
    }

    pub(super) fn finish(&mut self, result: Result<SaveResult, ActionError>, done: &str, failed: &str) {
        self.busy = false;
        match result {
            Ok(saved) => {
                self.pending = AppearanceChange::default();
                self.desktop_preview = false;
                self.latest = Some(saved.revision);
                self.status = match saved.applications.restart_notice() {
                    Some(_) => format!("{done} {REOPEN}"),
                    None => done.into(),
                };
                self.error = saved.theme_sync_warning;
            }
            Err(error) => {
                self.status = failed.into();
                self.error = Some(error.message);
            }
        }
    }

    pub(super) fn reload(&mut self) -> bool {
        !self.in_flight() && {
            self.loading = true;
            true
        }
    }

    pub(super) fn preview_shown(&mut self, visible: bool) {
        if self.desktop_preview && !visible {
            self.pause_preview();
        } else {
            self.desktop_preview = visible && !self.preview_paused;
        }
    }

    pub(super) fn preview_ended(&mut self) {
        self.desktop_preview = false;
    }

    pub(super) fn pause_preview(&mut self) {
        if self.desktop_preview && self.can_save() && self.status.is_empty() {
            self.status = PREVIEW_ENDED.into();
        }
        self.desktop_preview = false;
        self.preview_paused = true;
        self.interrupted = self.busy;
    }

    pub(crate) fn preview_scope(&self) -> Option<PreviewScope> {
        self.has_unsaved_edits().then_some(if self.desktop_preview {
            PreviewScope::Desktop
        } else {
            PreviewScope::Settings
        })
    }

    pub(super) fn previewed_on_desktop(&self) -> bool {
        self.preview_scope() != Some(PreviewScope::Settings)
    }

    pub(super) fn needs_footer(&self) -> bool {
        self.in_flight() || self.has_unsaved_edits() || !self.status.is_empty()
    }
}
