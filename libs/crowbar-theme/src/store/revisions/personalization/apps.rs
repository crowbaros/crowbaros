// SPDX-License-Identifier: MIT

use super::{Design, DesignKey, SavedAppearance};
use crate::ThemeStore;
use crate::{
    ActiveTheme, Theme,
    applications::{AppChoice, AppDesign, Application},
};
use std::io;

impl From<&Theme> for Design {
    fn from(theme: &Theme) -> Self {
        Self {
            theme_id: theme.id.clone(),
            personal_theme: !theme.builtin,
            theme_name: theme.name.clone(),
            appearance: theme.appearance,
            colors: theme.colors.clone(),
        }
    }
}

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

    pub(in crate::store::revisions) fn resolve_apps(
        &mut self,
        store: &ThemeStore,
        requested: &std::collections::BTreeSet<Application>,
        context_changed: impl Fn(Application) -> bool,
    ) -> io::Result<()> {
        let catalog = std::cell::LazyCell::new(|| store.app_themes());
        for app in Application::ALL {
            let Some(selection) = self.personalization.apps.get(&app) else {
                continue;
            };
            let choice = &selection.choice;
            let requested = requested.contains(&app);
            let follow = choice.follows_tone() && context_changed(app);
            if !requested && !follow {
                continue;
            }
            let palette = match choice {
                AppChoice::FollowDesktop | AppChoice::LeaveUnchanged => None,
                _ => match self.app_design(choice, None, &*catalog) {
                    AppDesign::Selected(theme) => {
                        if requested && !follow && selection.palette.as_ref().is_some_and(|p| !p.matches_theme(theme)) {
                            return Err(io::Error::new(
                                io::ErrorKind::WouldBlock,
                                "The app theme changed. Refresh and review its colors.",
                            ));
                        }
                        Some(Design::from(theme))
                    }
                    AppDesign::Unavailable if requested => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!(
                                "{} · {choice} is unavailable for this theme. Choose another appearance.",
                                app.label()
                            ),
                        ));
                    }
                    _ => None,
                },
            };
            if let Some(value) = self.personalization.apps.get_mut(&app) {
                value.palette = palette;
            }
        }
        Ok(())
    }

    /// Resolve the committed colors without reopening catalog files or loading artwork.
    pub fn app_theme(&self, app: Application) -> Option<ActiveTheme> {
        if self.personalization().app(app) == &AppChoice::LeaveUnchanged {
            return None;
        }
        let Some(design) = self
            .personalization
            .apps
            .get(&app)
            .and_then(|value| value.palette.as_ref())
        else {
            return Some(self.active_without_path());
        };
        let display = self.preferences().display_colors(
            design.appearance,
            &design.colors,
            self.personalization()
                .accents(DesignKey::new(&design.theme_id, design.personal_theme))
                .into(),
        );
        Some(ActiveTheme {
            theme_id: design.theme_id.clone(),
            theme_name: design.theme_name.clone(),
            appearance: design.appearance,
            colors: display.colors,
            contrast: display.contrast,
            background: None,
            background_revision: None,
            ..self.active_without_path()
        })
    }
}

impl super::Personalization {
    pub fn same_app(&self, app: Application, other: &Self) -> bool {
        self.apps.get(&app) == other.apps.get(&app)
    }

    /// Whether the catalog still offers the edition this program uses.
    pub fn app_matches(&self, app: Application, design: AppDesign<'_>) -> bool {
        let palette = self.apps.get(&app).and_then(|value| value.palette.as_ref());
        match design {
            AppDesign::Selected(theme) => palette.is_some_and(|saved| saved.matches_theme(theme)),
            AppDesign::Unavailable => false,
            _ => palette.is_none(),
        }
    }

    pub(super) fn app_label(&self, app: Application) -> String {
        let choice = self.app(app);
        let Some(palette) = self.apps.get(&app).and_then(|selection| selection.palette.as_ref()) else {
            return choice.to_string();
        };
        format!("{choice} · {} · #{:06x}", palette.theme_name, palette.colors.accent)
    }
}
