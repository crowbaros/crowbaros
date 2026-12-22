// SPDX-License-Identifier: MIT

use super::{AppearanceProfile, Picture, Prepared, SavedAppearance, StyleField, Summary, ThemeStore};
use crate::appearance::{Appearance, WallpaperKind};
use crowbar_theme::{
    applications::Application,
    personalization::{Accent, Source},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Preview {
    pub summary: Summary,
    pub is_current: bool,
    pub renamed_from: Option<String>,
    pub appearance: Option<Appearance>,
    pub swatches: Option<[u32; 5]>,
    pub wallpaper: String,
    pub unavailable: Option<String>,
    pub review: Option<String>,
}

fn swatches(saved: &SavedAppearance) -> [u32; 5] {
    let colors = saved.effective_colors();
    [colors.canvas, colors.surface, colors.text, colors.accent, colors.focus]
}

fn wallpaper(name: Option<&str>, fallback: &str, pinned: bool) -> String {
    let label = name.unwrap_or(fallback);
    if pinned {
        format!("Pinned picture · {label} underneath")
    } else {
        label.to_owned()
    }
}

impl Preview {
    pub(super) fn desktop(store: &ThemeStore, current: &SavedAppearance) -> Self {
        let active = current.active_without_path();
        let appearance = Appearance::from_saved(current, store);
        let picture = if appearance.wallpaper_pinned {
            appearance.background.as_deref()
        } else if appearance.wallpaper_origin == WallpaperKind::Bundled {
            appearance.selected_background.as_deref()
        } else {
            None
        };
        Self {
            is_current: true,
            summary: Summary {
                name: "Current desktop".into(),
                theme_id: active.theme_id,
                theme_name: active.theme_name,
                personal_theme: current.personal_theme(),
                variant: current.variant_label().into(),
                visuals: active.visuals,
            },
            renamed_from: None,
            wallpaper: if appearance.wallpaper_origin == WallpaperKind::Bundled && picture.is_none() {
                "Current picture".into()
            } else {
                wallpaper(picture, appearance.wallpaper.label(), appearance.wallpaper_pinned)
            },
            appearance: Some(appearance),
            swatches: Some(swatches(current)),
            unavailable: None,
            review: None,
        }
    }

    pub(super) fn profile(store: &ThemeStore, current: &SavedAppearance, profile: &AppearanceProfile) -> Self {
        let mut preview = Self {
            summary: Summary::from(profile),
            renamed_from: None,
            is_current: false,
            wallpaper: profile.wallpaper.map_or_else(
                || "Current picture".into(),
                |fallback| {
                    wallpaper(
                        profile.background.as_deref(),
                        fallback.label(),
                        current.wallpaper_pinned(),
                    )
                },
            ),
            appearance: None,
            swatches: None,
            unavailable: None,
            review: None,
        };
        match Prepared::new(store, current, profile) {
            Err(error) => preview.unavailable = Some(error.message),
            Ok(prepared) => {
                preview.is_current = prepared.is_current;
                let choice = prepared.plan.choice();
                let theme = prepared.plan.theme();
                if theme.name != profile.theme_name {
                    preview.renamed_from = Some(profile.theme_name.clone());
                    preview.summary.theme_name.clone_from(&theme.name);
                }
                let mut appearance = Appearance::from_saved(choice, store);
                if matches!(prepared.picture, Picture::Theme(_)) {
                    appearance.wallpaper_origin = WallpaperKind::Bundled;
                    appearance.custom_wallpaper = true;
                    appearance.selected_background.clone_from(&profile.background);
                }
                preview.appearance = Some(appearance);
                preview.swatches = Some(swatches(choice));
                preview.review = Some(prepared.review);
            }
        }
        preview
    }

    pub fn design(&self) -> String {
        let info = &self.summary;
        let source = if info.personal_theme { "Personal" } else { "Installed" };
        format!("{} · {source} · {}", info.theme_name, info.theme_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Difference {
    pub label: String,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Comparison {
    pub revision: u64,
    pub from: Preview,
    pub to: Preview,
    pub differences: Vec<Difference>,
}

fn accent(appearance: &Appearance) -> String {
    let mut value = appearance.accent.explanation();
    if appearance.accent.choice_source == Source::Locked {
        value.push_str(" · ");
        value.push_str(&Accent::adjustment_label(appearance.theme_accent));
    }
    value
}

impl Comparison {
    pub(super) fn new(revision: u64, from: Preview, to: Preview) -> Self {
        let mut differences = Vec::new();
        let mut compare = |label: &str, from: String, to: String| {
            if from != to {
                differences.push(Difference {
                    label: label.to_owned(),
                    from,
                    to,
                });
            }
        };
        compare("Theme", from.design(), to.design());
        compare("Variant", from.summary.variant.clone(), to.summary.variant.clone());
        for field in StyleField::ALL {
            compare(
                field.label(),
                field.value(from.summary.visuals).into(),
                field.value(to.summary.visuals).into(),
            );
        }
        compare("Wallpaper", from.wallpaper.clone(), to.wallpaper.clone());
        if let (Some(a), Some(b)) = (&from.appearance, &to.appearance) {
            compare("Accent", accent(a), accent(b));
            compare(
                "Interface font",
                a.typography.interface.to_string(),
                b.typography.interface.to_string(),
            );
            compare(
                "Monospace font",
                a.typography.monospace.to_string(),
                b.typography.monospace.to_string(),
            );
            compare("Icons", a.icons.treatment_label(), b.icons.treatment_label());
            compare("Folder color", a.icons.folder_label(), b.icons.folder_label());
            compare("Cursor", a.cursor.family_label(), b.cursor.family_label());
            compare("Cursor size", a.cursor.size_label(), b.cursor.size_label());
            for app in Application::ALL {
                if let (Some(before), Some(after)) = (a.apps.get(&app), b.apps.get(&app))
                    && before.choice.follows_tone()
                {
                    compare(
                        app.label(),
                        before.theme_id.clone().unwrap_or_default(),
                        after.theme_id.clone().unwrap_or_default(),
                    );
                }
            }
        }
        Self {
            revision,
            from,
            to,
            differences,
        }
    }
}
