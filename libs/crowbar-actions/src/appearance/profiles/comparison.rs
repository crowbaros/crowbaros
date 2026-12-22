// SPDX-License-Identifier: MIT

use super::{AppearanceProfile, Picture, Prepared, SavedAppearance, StyleField, Summary, ThemeStore};
use crate::appearance::{Appearance, Wallpaper, WallpaperKind};
use crowbar_theme::{
    ThemeColors,
    applications::Application,
    personalization::{Accent, Source},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

fn wallpaper(picture: Option<(Wallpaper, Option<&str>)>, personal: bool, pinned: bool) -> String {
    let Some((preset, file)) = picture else {
        return if pinned { "Pinned picture" } else { "Current picture" }.into();
    };
    let label = match file {
        None => preset.label(),
        Some(name) if personal => name,
        Some(name) => Wallpaper::ALL
            .into_iter()
            .find(|choice| choice.background_filename() == name)
            .map_or(name, |choice| choice.label()),
    };
    if pinned {
        format!("Pinned picture · {label} underneath")
    } else {
        label.to_owned()
    }
}

fn app_designs(saved: &SavedAppearance) -> BTreeMap<Application, (String, String)> {
    Application::ALL
        .into_iter()
        .filter(|&app| saved.personalization().app(app).follows_tone())
        .filter_map(|app| {
            saved
                .app_theme(app)
                .map(|theme| (app, (theme.theme_name, theme.theme_id)))
        })
        .collect()
}

pub(super) struct Side {
    preview: Preview,
    colors: Option<ThemeColors>,
    apps: BTreeMap<Application, (String, String)>,
    theme_picture: bool,
    picture_updated: bool,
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
            wallpaper: wallpaper(picture, current.personal_theme(), appearance.wallpaper_pinned),
            appearance: Some(appearance),
            swatches: Some(swatches(current)),
            unavailable: None,
            review: None,
        };
        Self {
            preview,
            colors: Some(current.colors().clone()),
            apps: app_designs(current),
            theme_picture: matches!(picture, Some((_, Some(_)))),
            picture_updated: false,
        }
    }

    pub(super) fn profile(store: &ThemeStore, current: &SavedAppearance, profile: &AppearanceProfile) -> Self {
        let mut theme_picture = profile.background.is_some();
        let mut preview = Preview {
            summary: Summary::from(profile),
            renamed_from: None,
            is_current: false,
            wallpaper: wallpaper(
                profile.wallpaper.map(|preset| (preset, profile.background.as_deref())),
                profile.personal_theme,
                current.wallpaper_pinned(),
            ),
            appearance: None,
            swatches: None,
            unavailable: None,
            review: None,
        };
        let (colors, apps, picture_updated) = match Prepared::new(store, current, profile) {
            Err(error) => {
                preview.unavailable = Some(error.message);
                (None, BTreeMap::new(), false)
            }
            Ok(prepared) => {
                preview.is_current = prepared.is_current;
                let choice = prepared.plan.choice();
                let choice_picture = choice.profile_wallpaper();
                if profile.wallpaper.is_none() {
                    preview.wallpaper = wallpaper(choice_picture, choice.personal_theme(), current.wallpaper_pinned());
                    theme_picture = choice_picture.is_some_and(|(_, file)| file.is_some());
                } else if current.wallpaper_pinned() {
                    theme_picture = choice_picture.is_some_and(|(_, file)| file.is_some());
                }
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
                (
                    Some(choice.colors().clone()),
                    app_designs(choice),
                    prepared.picture_updated,
                )
            }
        };
        Self {
            preview,
            colors,
            apps,
            theme_picture,
            picture_updated,
        }
    }

    fn picture_labels(&self, other: &Self) -> (String, String) {
        let a = &self.preview;
        let b = &other.preview;
        let keep_picture = if a.wallpaper.starts_with("Pinned picture") {
            b.wallpaper == "Pinned picture"
        } else {
            b.wallpaper == "Current picture"
        };
        if a.review.is_none() && a.unavailable.is_none() && b.review.is_some() && keep_picture {
            return (a.wallpaper.clone(), a.wallpaper.clone());
        }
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
            if a.review.is_none() && a.unavailable.is_none() && other.picture_updated {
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
                if let (Some((before, old_id)), Some((after, new_id))) = (left.apps.get(&app), right.apps.get(&app)) {
                    if before == after && old_id != new_id {
                        compare(
                            app.label(),
                            format!("{before} · {old_id}"),
                            format!("{after} · {new_id}"),
                        );
                    } else {
                        compare(app.label(), before.clone(), after.clone());
                    }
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
