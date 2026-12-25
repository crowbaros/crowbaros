// SPDX-License-Identifier: MIT
//! Opens, edits and saves the themes of the library, whoever made them.

mod actions;
mod applied;
mod artwork;
#[cfg(any(test, feature = "test-support"))]
pub mod artwork_fixture;
mod colors;
mod imports;
mod pictures;
mod save;
#[cfg(test)]
mod tests;

pub use actions::{
    GenerateArgs, ThemeCreateArgs, ThemeDetails, ThemeEditArgs, ThemeIdArgs, ThemeReceipt, ThemeVersionArgs, create,
    delete, edit, reset, restore, show,
};
pub use applied::is_applied;
pub use artwork::{ArtworkGeneration, ArtworkOffer, ArtworkResult, ThemeArtworkArgs, artwork_offer, generate_picture};
pub use colors::{ColorChange, ContrastReport, FailingPair, RoleColor, RoleColors};
pub use crowbar_theme::store::{LibraryTheme, ThemeOrigin};
pub use imports::{ImportFormat, ImportReport, ImportSource, Imported, import_omarchy, import_palette};
pub use pictures::{PICTURE_LIMIT, Picture, PictureUse, WallpaperStudy};
pub use save::{ThemeDeletion, delete_theme, open_theme, reset_theme, restore_theme, save_and_apply, save_theme};

use crate::ActionError;
use crowbar_theme::{
    Appearance, Theme, ThemeColors,
    color::Rgb,
    editing::{self, ColorPlan, Link, Role},
    extract::Study,
    slugify, validate_slug,
};
use std::{borrow::Cow, collections::BTreeSet};

const SAMPLES: usize = 8;

/// A theme open for editing. Its changes live only here until [`save_theme`].
#[derive(Clone, Debug)]
pub struct WorkingTheme {
    pub name: String,
    pub appearance: Appearance,
    /// How the palette is derived from the accent, unless the theme still has the one it started from.
    pub study: Study,
    pub accent: Rgb,
    pub plan: ColorPlan,
    opened_in: Appearance,
    start: Option<ThemeColors>,
    credits: Option<String>,
    samples: Vec<Rgb>,
    pictures: Vec<Picture>,
    selected: usize,
    chosen: bool,
    names: BTreeSet<String>,
    saved: Option<Theme>,
}

impl WorkingTheme {
    pub fn blank() -> Self {
        let samples = [
            (73, 215, 232),
            (102, 158, 255),
            (159, 124, 242),
            (220, 107, 152),
            (234, 116, 71),
            (231, 181, 75),
            (83, 186, 132),
            (141, 161, 178),
        ]
        .map(|(r, g, b)| Rgb::from_rgb(r, g, b));
        Self {
            name: String::new(),
            appearance: Appearance::Dark,
            study: Study::Natural,
            accent: samples[0],
            plan: ColorPlan::default(),
            opened_in: Appearance::Dark,
            start: None,
            credits: None,
            samples: samples.into(),
            pictures: Vec::new(),
            selected: 0,
            chosen: false,
            names: BTreeSet::new(),
            saved: None,
        }
    }

    fn from_palette(name: String, appearance: Appearance, mut colors: ThemeColors, credits: Option<String>) -> Self {
        let mut samples = Vec::new();
        for color in [
            colors.accent,
            colors.focus,
            colors.success,
            colors.warning,
            colors.danger,
        ]
        .into_iter()
        .chain(colors.ansi)
        .map(Rgb::from_color)
        {
            if samples.len() < SAMPLES && !samples.contains(&color) {
                samples.push(color);
            }
        }
        let plan = ColorPlan::from_palette(&mut colors);
        Self {
            name,
            appearance,
            accent: Rgb::from_color(colors.accent),
            plan,
            opened_in: appearance,
            start: Some(colors),
            credits,
            samples,
            ..Self::blank()
        }
    }

    /// The colors of a theme without its pictures, to show while [`open_theme`] reads them.
    pub fn colors_of(theme: &Theme) -> Self {
        Self {
            saved: Some(theme.clone()),
            ..Self::from_palette(theme.name.clone(), theme.appearance, theme.colors.clone(), None)
        }
    }

    /// A new theme with the same colors, pictures and credits.
    pub fn duplicate(&self) -> Self {
        Self {
            name: renamed(&self.name, "copy"),
            credits: self.credits(),
            saved: None,
            ..self.clone()
        }
    }

    /// A new theme in the opposite tone, with this one's hues, pictures and credits.
    pub fn counterpart(&self) -> Self {
        let tone = self.appearance.opposite();
        let colors = editing::counterpart(&self.colors(), self.appearance);
        Self {
            pictures: self.pictures.clone(),
            selected: self.selected,
            ..Self::from_palette(renamed(&self.name, tone.label()), tone, colors, self.credits())
        }
    }

    /// The library ID, or none until the theme is saved for the first time.
    pub fn id(&self) -> Option<&str> {
        self.saved.as_ref().map(|theme| theme.id.as_str())
    }

    /// The version this was opened or last saved as, which the next save expects to find.
    pub fn version(&self) -> Option<String> {
        self.saved.as_ref().map(Theme::version)
    }

    /// Whether this still matches the version it was opened or last saved as.
    pub fn unchanged(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| {
            self.name.trim() == saved.name
                && self.appearance == saved.appearance
                && self.selected == 0
                && self.pictures.iter().map(Picture::name).eq(&saved.backgrounds)
                && self.colors() == saved.colors
        })
    }

    /// Go back to an earlier state of this theme. What is saved now stays saved, so the next save
    /// still expects the latest version.
    pub fn returned_to(&self, earlier: &Self) -> Self {
        Self {
            names: self.names.union(&earlier.names).cloned().collect(),
            saved: self.saved.clone(),
            ..earlier.clone()
        }
    }

    /// The study the palette is derived with, or none while the theme has the palette it came with.
    pub fn mood(&self) -> Option<Study> {
        (!self.has_own_palette()).then_some(self.study)
    }

    /// Derive a new palette with this study from the accent the person sees or sampled, even if the
    /// study is the one the theme has. Colors set by hand since the theme was opened stay.
    pub fn restudy(&mut self, study: Study) {
        if self.has_own_palette() || self.plan.link(Role::Accent) == Link::Custom {
            self.accent = Rgb::from_color(self.colors().accent);
            self.plan.relink(Role::Accent);
        }
        self.start = None;
        self.study = study;
    }

    /// Change the accent. A derived palette grows again from it. A theme with a palette of its own
    /// keeps every color that does not follow the accent.
    pub fn choose_accent(&mut self, accent: Rgb) {
        if self.has_own_palette() {
            self.plan.set(Role::Accent, accent);
        } else {
            self.plan.relink(Role::Accent);
            self.accent = accent;
        }
    }

    /// The accent to start from in a picker: the sample a derived palette grew from, or the theme's own.
    pub fn accent_sample(&self) -> Rgb {
        if self.has_own_palette() || self.plan.link(Role::Accent) == Link::Custom {
            Rgb::from_color(self.colors().accent)
        } else {
            self.accent
        }
    }

    pub fn samples(&self) -> &[Rgb] {
        &self.samples
    }

    /// The samples worth offering, each with the accent it gives in the present tone and study. Of
    /// those that would look alike only one is kept, the present one if it is among them.
    pub fn accents(&self) -> Vec<(Rgb, Rgb)> {
        let own = self.has_own_palette();
        let given = |sample: Rgb| {
            if own {
                sample
            } else {
                Rgb::from_color(self.study.palette(sample.rgb(), self.appearance).accent)
            }
        };
        let present = self.accent_sample();
        let offered: Vec<_> = self.samples.iter().map(|&sample| (sample, given(sample))).collect();
        let first = offered.iter().position(|(sample, _)| *sample == present);
        let mut kept: Vec<usize> = Vec::new();
        for index in first.into_iter().chain(0..offered.len()) {
            if !kept
                .iter()
                .any(|&other| editing::look_alike(offered[other].1.rgb(), offered[index].1.rgb()))
            {
                kept.push(index);
            }
        }
        kept.sort_unstable();
        kept.into_iter().map(|index| offered[index]).collect()
    }

    pub fn colors(&self) -> ThemeColors {
        self.choices().resolve(&self.base())
    }

    /// Whether this color was chosen by hand. A new tone or study drops the choices the theme was opened with.
    pub fn link(&self, role: Role) -> Link {
        self.choices().link(role)
    }

    /// The role that a linked color follows, if it follows one.
    pub fn follows(&self, role: Role) -> Option<Role> {
        self.choices().follows(role)
    }

    fn choices(&self) -> Cow<'_, ColorPlan> {
        if self.has_own_palette() {
            Cow::Borrowed(&self.plan)
        } else {
            Cow::Owned(self.plan.since_opened())
        }
    }

    fn base(&self) -> ThemeColors {
        match &self.start {
            Some(colors) if self.has_own_palette() => colors.clone(),
            _ => self.study.palette(self.accent.rgb(), self.appearance),
        }
    }

    fn has_own_palette(&self) -> bool {
        self.start.as_ref().is_some_and(|colors| {
            self.study == Study::Natural && self.appearance == self.opened_in && self.accent.rgb() == colors.accent
        })
    }

    fn credits(&self) -> Option<String> {
        match &self.saved {
            Some(theme) => credit(theme),
            None => self.credits.clone(),
        }
    }
}

/// Whose colors a theme has, for a copy or an edit of it.
pub(super) fn credit(theme: &Theme) -> Option<String> {
    let known = theme.palette_credit().ok().flatten();
    known.or_else(|| {
        let credit = format!("{} · {}", theme.name, theme.author);
        (theme.builtin && !theme.author.is_empty() && credit.chars().count() <= 128).then_some(credit)
    })
}

fn check_name(name: &str) -> Result<String, ActionError> {
    let name = name.trim();
    if name.contains("..") {
        return Err(ActionError::invalid_input("Remove consecutive dots."));
    }
    let slug = slugify(name);
    if name.len() > 80
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
        || validate_slug(&slug).is_err()
    {
        return Err(ActionError::invalid_input(
            "Use a name up to 80 bytes with letters or digits and no path separators.",
        ));
    }
    Ok(slug)
}

fn renamed(name: &str, suffix: &str) -> String {
    let own = slugify(name);
    let ending = format!("-{}", slugify(suffix));
    let mut stem = &name[..name.floor_char_boundary(79 - suffix.len())];
    while !stem.is_empty() {
        let id = slugify(&format!("{stem} {suffix}"));
        if id != own && id.ends_with(&ending) {
            break;
        }
        stem = &stem[..stem.floor_char_boundary(stem.len() - 1)];
    }
    format!("{} {suffix}", stem.trim_end())
}
