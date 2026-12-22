// SPDX-License-Identifier: MIT

use super::{AppearanceProfile, Picture, Prepared, SavedAppearance, StyleField, Summary, ThemeStore};
use crate::appearance::{Appearance, WallpaperKind};
use crowbar_theme::{
    ThemeColors,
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

fn wallpaper(label: Option<&str>, pinned: bool) -> String {
    let Some(label) = label else {
        return if pinned { "Pinned picture" } else { "Current picture" }.into();
    };
    if pinned {
        format!("Pinned picture · {label} underneath")
    } else {
        label.to_owned()
    }
}

pub(super) struct Side {
    preview: Preview,
    colors: Option<ThemeColors>,
    theme_picture: bool,
    picture_changed: bool,
}

impl Side {
    pub(super) fn desktop(store: &ThemeStore, current: &SavedAppearance) -> Self {
        let active = current.active_without_path();
        let appearance = Appearance::from_saved(current, store);
        let picture = current.profile_wallpaper();
        let preview = Preview {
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
            wallpaper: wallpaper(
                picture.map(|(preset, file)| file.unwrap_or(preset.label())),
                appearance.wallpaper_pinned,
            ),
            appearance: Some(appearance),
            swatches: Some(swatches(current)),
            unavailable: None,
            review: None,
        };
        Self {
            preview,
            colors: Some(current.colors().clone()),
            theme_picture: matches!(picture, Some((_, Some(_)))),
            picture_changed: false,
        }
    }

    pub(super) fn profile(store: &ThemeStore, current: &SavedAppearance, profile: &AppearanceProfile) -> Self {
        let mut preview = Preview {
            summary: Summary::from(profile),
            renamed_from: None,
            is_current: false,
            wallpaper: wallpaper(
                profile
                    .wallpaper
                    .map(|preset| profile.background.as_deref().unwrap_or(preset.label())),
                current.wallpaper_pinned(),
            ),
            appearance: None,
            swatches: None,
            unavailable: None,
            review: None,
        };
        let (colors, picture_changed) = match Prepared::new(store, current, profile) {
            Err(error) => {
                preview.unavailable = Some(error.message);
                (None, false)
            }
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
                (Some(choice.colors().clone()), prepared.picture_changed)
            }
        };
        Self {
            preview,
            colors,
            theme_picture: profile.background.is_some(),
            picture_changed,
        }
    }

    fn picture_labels(&self, other: &Self) -> (String, String) {
        let a = &self.preview;
        let b = &other.preview;
        if a.wallpaper == b.wallpaper {
            if (self.theme_picture || other.theme_picture)
                && (self.theme_picture != other.theme_picture
                    || a.summary.theme_id != b.summary.theme_id
                    || a.summary.personal_theme != b.summary.personal_theme)
            {
                let source = |side: &Self| {
                    if side.theme_picture {
                        format!("{} · {}", side.preview.wallpaper, side.preview.design())
                    } else {
                        format!("{} · Built in", side.preview.wallpaper)
                    }
                };
                return (source(self), source(other));
            }
            if a.review.is_none() && a.unavailable.is_none() && other.picture_changed {
                return (
                    format!("{} · Current", a.wallpaper),
                    format!("{} · Updated", b.wallpaper),
                );
            }
        }
        (a.wallpaper.clone(), b.wallpaper.clone())
    }
}

impl Preview {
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
    pub(super) fn new(revision: u64, left: Side, right: Side) -> Self {
        let (before, after) = left.picture_labels(&right);
        let from = left.preview;
        let to = right.preview;
        let desktop = from.review.is_none() && from.unavailable.is_none();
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
        if left
            .colors
            .as_ref()
            .zip(right.colors.as_ref())
            .is_some_and(|(a, b)| a != b)
            && from.summary.theme_id == to.summary.theme_id
            && from.summary.personal_theme == to.summary.personal_theme
        {
            compare("Theme colors", "Current palette".into(), "Updated palette".into());
        }
        compare("Variant", from.summary.variant.clone(), to.summary.variant.clone());
        for field in StyleField::ALL {
            compare(
                field.label(),
                field.value(from.summary.visuals).into(),
                field.value(to.summary.visuals).into(),
            );
        }
        compare("Wallpaper", before, after);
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
        if desktop && to.review.is_some() && !to.is_current && differences.is_empty() {
            differences.push(Difference {
                label: "Theme adjustments".into(),
                from: "Current desktop".into(),
                to: to.summary.name.clone(),
            });
        }
        Self {
            revision,
            from,
            to,
            differences,
        }
    }
}
