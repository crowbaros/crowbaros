// SPDX-License-Identifier: MIT

use super::{AppRequest, Design, DesignKey, SavedAppearance};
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
        requested: &std::collections::BTreeMap<Application, AppRequest>,
        context_changed: impl Fn(Application) -> bool,
    ) -> io::Result<()> {
        let catalog = std::cell::LazyCell::new(|| store.app_themes());
        for app in Application::ALL {
            let Some(selection) = self.personalization.apps.get(&app) else {
                continue;
            };
            let choice = &selection.choice;
            let request = requested.get(&app);
            if request.is_none() && !(choice.follows_tone() && context_changed(app)) {
                continue;
            }
            let design = match choice {
                AppChoice::FollowDesktop | AppChoice::LeaveUnchanged => continue,
                _ => self.app_design(choice, None, &*catalog),
            };
            if request.is_some() && design == AppDesign::Unavailable {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "{} · {choice} is unavailable for this theme. Choose another appearance.",
                        app.label()
                    ),
                ));
            }
            if request == Some(&AppRequest::Reviewed) && !self.personalization.app_matches(app, design) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "The app theme changed. Refresh and review its colors.",
                ));
            }
            let palette = match design {
                AppDesign::Selected(theme) => Some(Design::from(theme)),
                _ => None,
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
