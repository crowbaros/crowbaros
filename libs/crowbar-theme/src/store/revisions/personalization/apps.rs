// SPDX-License-Identifier: MIT

use super::SavedAppearance;
use crate::{
    ActiveTheme, Theme,
    applications::{AppChoice, AppDesign, Application},
};

impl SavedAppearance {
    pub fn app_design<'a>(
        &self,
        choice: &AppChoice,
        preview: Option<&Theme>,
        catalog: impl IntoIterator<Item = &'a Theme> + Clone,
    ) -> AppDesign<'a> {
        let dark = match choice {
            AppChoice::FollowDesktop => return AppDesign::Desktop,
            AppChoice::LeaveUnchanged => return AppDesign::Unchanged,
            AppChoice::Specific { id, personal } => {
                return catalog
                    .into_iter()
                    .find(|theme| theme.id == *id && theme.builtin != *personal)
                    .map_or(AppDesign::Unavailable, AppDesign::Selected);
            }
            AppChoice::AlwaysDark => true,
            AppChoice::AlwaysLight => false,
        };
        let (id, personal, tone) = preview.map_or_else(
            || (self.theme_id(), self.personal_theme(), self.tone()),
            |theme| (theme.id.as_str(), !theme.builtin, theme.appearance),
        );
        if tone.is_dark() == dark {
            return AppDesign::Desktop;
        }
        if personal {
            return AppDesign::Unavailable;
        }
        let mut choices = catalog
            .clone()
            .into_iter()
            .filter(|theme| theme.builtin && theme.appearance.is_dark() == dark);
        let companion = if matches!(
            id,
            "nullkeel-dark" | "nullkeel-light" | "nullkeel-paper" | "nullkeel-black" | "nullkeel-mono" | "warm-paper"
        ) {
            let target = if dark { "nullkeel-dark" } else { "nullkeel-light" };
            choices.find(|theme| theme.id == target)
        } else {
            let root = preview
                .or_else(|| catalog.into_iter().find(|theme| self.matches_theme(theme)))
                .and_then(|theme| theme.root_dir.as_ref());
            choices.find(|theme| root.is_some_and(|root| theme.root_dir.as_ref() == Some(root)))
        };
        companion.map_or(AppDesign::Unavailable, AppDesign::Selected)
    }

    /// Resolve a program's colors without changing the desktop's other settings or loading artwork.
    pub fn app_theme(&self, app: Application, catalog: &[Theme]) -> Option<ActiveTheme> {
        match self.app_design(self.personalization().app(app), None, catalog) {
            AppDesign::Desktop | AppDesign::Unavailable => Some(self.active_without_path()),
            AppDesign::Unchanged => None,
            AppDesign::Selected(theme) => {
                let display = self.preferences().display_colors(
                    theme.appearance,
                    &theme.colors,
                    self.personalization().accents(theme).into(),
                );
                Some(ActiveTheme {
                    theme_id: theme.id.clone(),
                    theme_name: theme.name.clone(),
                    appearance: theme.appearance,
                    colors: display.colors,
                    contrast: display.contrast,
                    background: None,
                    background_revision: None,
                    ..self.active_without_path()
                })
            }
        }
    }
}
