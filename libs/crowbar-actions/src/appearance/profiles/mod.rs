// SPDX-License-Identifier: MIT

mod comparison;

use super::{
    AppearancePaths, SaveResult, history, pictures, projection::Projection, revision, store, themes::Background,
};
use crate::ActionError;
use comparison::Side;
pub use comparison::{Comparison, Difference, Preview};
use crowbar_theme::{
    ThemeStore,
    store::{AppearanceProfile, ProfilePlan, SavedAppearance},
    style::{StyleField, StyleSettings},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileListArgs {}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSaveArgs {
    pub name: String,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_revision: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileCompareArgs {
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub from: Option<String>,
    pub to: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileApplyArgs {
    pub name: String,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub review: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Summary {
    pub name: String,
    pub theme_id: String,
    pub theme_name: String,
    pub personal_theme: bool,
    pub variant: String,
    pub visuals: StyleSettings,
}

impl From<&AppearanceProfile> for Summary {
    fn from(profile: &AppearanceProfile) -> Self {
        Self {
            name: profile.name.clone(),
            theme_id: profile.theme_id.clone(),
            theme_name: profile.theme_name.clone(),
            personal_theme: profile.personal_theme,
            variant: profile.variant_label().into(),
            visuals: profile.visuals,
        }
    }
}

impl Summary {
    pub fn theme_label(&self) -> String {
        if self
            .theme_name
            .strip_suffix(&self.variant)
            .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with(' '))
        {
            self.theme_name.clone()
        } else {
            format!("{} · {}", self.theme_name, self.variant)
        }
    }

    pub fn style(&self) -> String {
        format!(
            "{} · {}",
            StyleField::Style.value(self.visuals),
            StyleField::Density.value(self.visuals)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Library {
    pub revision: u64,
    pub profiles: Vec<Summary>,
}

pub fn list(paths: &AppearancePaths) -> Result<Library, ActionError> {
    let store = paths.theme_store();
    Ok(Library {
        revision: store.display_appearance().map_err(revision::store_error)?.revision(),
        profiles: store
            .appearance_profiles()
            .map_err(revision::store_error)?
            .iter()
            .map(Summary::from)
            .collect(),
    })
}

pub fn save(paths: &AppearancePaths, args: &ProfileSaveArgs) -> Result<Summary, ActionError> {
    let lock = revision::lock_at(paths, args.expected_revision)?;
    let profile = lock.save_profile(&args.name).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => ActionError::conflict(error.to_string()),
        _ => revision::store_error(error),
    })?;
    Ok(Summary::from(&profile))
}

fn find<'a>(profiles: &'a [AppearanceProfile], name: &str) -> Result<&'a AppearanceProfile, ActionError> {
    let key = name.to_lowercase();
    profiles
        .iter()
        .find(|entry| entry.name.to_lowercase() == key)
        .ok_or_else(|| ActionError::invalid_input("Choose a name from the saved appearance profiles."))
}

enum Picture {
    Keep,
    Builtin([u8; 32]),
    Theme(Background),
}

impl Picture {
    fn prepare(store: &ThemeStore, plan: &ProfilePlan, profile: &AppearanceProfile) -> Result<Self, ActionError> {
        let Some(wallpaper) = profile.wallpaper else {
            return Ok(Self::Keep);
        };
        if plan.choice().wallpaper_pinned() {
            return Ok(Self::Keep);
        }
        if let Some(file) = &profile.background {
            let unavailable = || {
                ActionError::unavailable(format!(
                    "The wallpaper {file} is missing or damaged. Restore it before applying this profile."
                ))
            };
            let picture = Background::stage(store, plan.theme(), file.clone()).map_err(|_| unavailable())?;
            if !picture.belongs_to(plan.theme()) {
                return Err(unavailable());
            }
            Ok(Self::Theme(picture))
        } else {
            pictures::builtin_digest(&store.wallpaper_path(wallpaper))
                .map(Self::Builtin)
                .map_err(|_| {
                    ActionError::unavailable(format!(
                        "{} is missing or damaged. Restore it before applying this profile.",
                        wallpaper.label()
                    ))
                })
        }
    }

    fn unchanged(&self, store: &ThemeStore, current: &SavedAppearance) -> bool {
        match self {
            Self::Keep => true,
            Self::Builtin(_) => current.wallpaper_info().is_none(),
            Self::Theme(picture) => picture.is_displayed(store, current),
        }
    }

    fn digest(&self) -> Option<[u8; 32]> {
        match self {
            Self::Keep => None,
            Self::Builtin(digest) => Some(*digest),
            Self::Theme(background) => Some(background.digest),
        }
    }

    fn verify(
        &self,
        store: &ThemeStore,
        plan: &ProfilePlan,
        current: &SavedAppearance,
    ) -> Result<Option<&[u8]>, ActionError> {
        match self {
            Self::Keep => Ok(None),
            Self::Builtin(digest)
                if pictures::builtin_digest(&store.wallpaper_path(plan.choice().preferences().wallpaper))
                    .ok()
                    .as_ref()
                    == Some(digest) =>
            {
                Ok(None)
            }
            Self::Theme(background) if background.matches(store, plan.theme()) => {
                if background.is_displayed(store, current)
                    && plan.choice().profile_wallpaper() == current.profile_wallpaper()
                {
                    Ok(None)
                } else {
                    Ok(Some(&background.pixels))
                }
            }
            _ => Err(ActionError::conflict(
                "The wallpaper changed. Compare the profile again.",
            )),
        }
    }
}

struct Prepared {
    plan: ProfilePlan,
    picture: Picture,
    review: String,
    is_current: bool,
    picture_updated: bool,
}

impl Prepared {
    fn new(store: &ThemeStore, current: &SavedAppearance, profile: &AppearanceProfile) -> Result<Self, ActionError> {
        let plan = profile.plan(store, current).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => ActionError::unavailable(error.to_string()),
            _ => revision::store_error(error),
        })?;
        let picture = Picture::prepare(store, &plan, profile)?;
        if current.wallpaper_info().is_none()
            && !history::builtin_available(&store.wallpaper_path(current.preferences().wallpaper))
        {
            return Err(ActionError::unavailable(
                "Restore the current wallpaper first so you can undo this change.",
            ));
        }
        let data = serde_json::to_vec(&(
            profile,
            plan.choice(),
            revision::catalog_fingerprint(plan.theme())?,
            picture.digest(),
        ))
        .map_err(|_| ActionError::internal("Cannot identify the reviewed profile."))?;
        let choice = plan.choice();
        let picture_updated = !picture.unchanged(store, current);
        let picture_changed = choice.background() != current.background()
            || choice.preferences().wallpaper != current.preferences().wallpaper
            || picture_updated
            || (current.wallpaper_pinned() && choice.profile_wallpaper() != current.profile_wallpaper());
        let is_current =
            choice.same_design(current) && choice.personalization() == current.personalization() && !picture_changed;
        Ok(Self {
            plan,
            picture,
            review: format!("{:x}", Sha256::digest(data)),
            is_current,
            picture_updated,
        })
    }
}

/// Read two named combinations, or the saved desktop and one profile, without starting a desktop trial.
pub fn compare(paths: &AppearancePaths, args: &ProfileCompareArgs) -> Result<Comparison, ActionError> {
    let store = paths.theme_store();
    let current = store.display_appearance().map_err(revision::store_error)?;
    let profiles = store.appearance_profiles().map_err(revision::store_error)?;
    let from = match &args.from {
        Some(name) => Side::profile(&store, &current, find(&profiles, name)?),
        None => Side::desktop(&store, &current),
    };
    let to = Side::profile(&store, &current, find(&profiles, &args.to)?);
    Ok(Comparison::new(current.revision(), from, to))
}

/// Recheck the chosen side and commit its settings and picture in a single undoable revision.
pub fn apply(paths: &AppearancePaths, args: &ProfileApplyArgs) -> Result<SaveResult, ActionError> {
    if args.review.as_deref().is_some_and(|code| !super::hex(code, 64)) {
        return Err(ActionError::invalid_input("Use the review code from profile compare."));
    }
    let store = paths.theme_store();
    let current = store.display_appearance().map_err(revision::store_error)?;
    let profiles = store.appearance_profiles().map_err(revision::store_error)?;
    let prepared = Prepared::new(&store, &current, find(&profiles, &args.name)?)?;
    if args.review.as_ref().is_some_and(|code| *code != prepared.review) {
        return Err(ActionError::conflict(
            "The profile, desktop or theme changed. Compare again before applying.",
        ));
    }
    let mut lock = revision::lock_at(paths, Some(current.revision()))?;
    let pixels = prepared.picture.verify(&store, &prepared.plan, &current)?;
    if prepared.is_current {
        return Ok(store::saved(paths, lock, None));
    }
    lock.apply_profile(prepared.plan, pixels)
        .map_err(revision::store_error)?;
    Ok(store::saved(paths, lock, Some(Projection::All)))
}
