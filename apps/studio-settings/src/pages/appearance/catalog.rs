// SPDX-License-Identifier: MIT

use super::{AppearanceRevision, AppearanceState, Palette, Theme, Wallpaper, appearance};
use crowbar_theme::Theme as Design;

#[derive(Clone)]
pub(super) struct Draft {
    pub(super) theme: Design,
    pub(super) background: Option<String>,
    pub(super) digest: Option<[u8; 32]>,
}

pub(super) fn preset(design: &Design) -> Option<Theme> {
    let theme = Theme::from(design.appearance);
    if !design.builtin || theme.theme_id() != design.id {
        return None;
    }
    let embedded = theme.builtin();
    (embedded.name == design.name && embedded.colors == design.colors).then_some(theme)
}

pub(super) fn ordered(mut catalog: Vec<Design>) -> Vec<Design> {
    let mut ordered = Vec::with_capacity(catalog.len());
    for theme in Theme::ALL {
        let entry = catalog
            .iter()
            .position(|t| preset(t) == Some(theme))
            .map_or_else(|| theme.builtin(), |index| catalog.remove(index));
        ordered.push(entry);
    }
    ordered.extend(catalog);
    ordered
}

impl AppearanceState {
    pub(super) fn swatch_palette(&self, theme: &Design) -> Palette {
        if self.displayed().studio {
            Palette::studio_neutral()
        } else {
            Palette::from_theme(theme)
        }
    }

    pub(super) fn latest_revision(&self) -> Option<&AppearanceRevision> {
        self.external.as_ref().or(self.revision.as_ref())
    }

    pub(super) fn chosen_design(&self) -> Option<&Design> {
        if let Some(choice) = &self.catalog_draft {
            return Some(&choice.theme);
        }
        if self.targets_theme() {
            return self
                .catalog
                .iter()
                .find(|entry| preset(entry) == Some(self.draft.theme));
        }
        let latest = self.latest_revision()?;
        self.catalog.iter().find(|entry| latest.choice().matches_theme(entry))
    }

    pub(super) fn selected_picture(&self) -> Option<&str> {
        if let Some(draft) = &self.catalog_draft {
            return draft.background.as_deref();
        }
        let design = self.chosen_design()?;
        let latest = self.latest_revision()?;
        let name =
            if preset(design).is_some() && (self.selection.wallpaper || latest.choice().wallpaper_info().is_none()) {
                Wallpaper::ALL
                    .into_iter()
                    .find(|wallpaper| self.wallpaper_selected(*wallpaper))?
                    .background_filename()
            } else if latest.choice().matches_theme(design) {
                latest.selected_background()?
            } else {
                return None;
            };
        design.backgrounds.iter().any(|bg| bg == name).then_some(name)
    }

    pub(super) fn choose_design(&mut self, index: usize) -> bool {
        let Some(theme) = self.catalog.get(index).cloned() else {
            return false;
        };
        if self.in_flight() {
            return false;
        }
        if let Some(preset) = preset(&theme) {
            return self.select_theme(preset);
        }
        if self.chosen_design() == Some(&theme) {
            return false;
        }
        let personal = self
            .latest_revision()
            .and_then(|rev| rev.choice().wallpaper_info())
            .is_some_and(|info| info.origin != appearance::WallpaperOrigin::Bundled);
        let background = if personal {
            None
        } else {
            self.latest_revision()
                .and_then(|rev| rev.choice().background_for(&theme))
                .map(str::to_owned)
                .or_else(|| theme.backgrounds.first().cloned())
        };
        if self
            .latest_revision()
            .is_some_and(|rev| rev.choice().matches_theme(&theme))
            && self
                .revision
                .as_ref()
                .is_some_and(|rev| rev.choice().matches_theme(&theme))
        {
            self.catalog_draft = None;
            self.selection.theme = false;
            self.selection.wallpaper = false;
            self.draft.theme = self.baseline().theme;
            self.draft.wallpaper = self.baseline().wallpaper;
        } else {
            self.stage_design(theme, background, None);
        }
        self.mark_changed();
        true
    }

    pub(super) fn choose_picture(&mut self, index: usize, digest: Option<[u8; 32]>) -> bool {
        if self.in_flight() {
            return false;
        }
        let Some(theme) = self.chosen_design().cloned() else {
            return false;
        };
        let Some(background) = theme.backgrounds.get(index).cloned() else {
            return false;
        };
        if preset(&theme).is_some()
            && let Some(wallpaper) = Wallpaper::ALL
                .into_iter()
                .find(|w| w.background_filename() == background)
        {
            return self.select_wallpaper(wallpaper);
        }
        self.stage_design(theme, Some(background), digest);
        self.mark_changed();
        true
    }

    fn stage_design(&mut self, theme: Design, background: Option<String>, digest: Option<[u8; 32]>) {
        self.draft.theme = theme.appearance.into();
        self.draft.wallpaper = self.baseline().wallpaper;
        self.selection.theme = true;
        self.selection.wallpaper = background.is_some();
        self.catalog_draft = Some(Draft {
            theme,
            background,
            digest,
        });
    }
}
