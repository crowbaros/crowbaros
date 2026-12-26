// SPDX-License-Identifier: MIT
//! Opens, edits and saves the themes of the library, whoever made them.

mod actions;
mod applied;
mod artwork;
#[cfg(any(test, feature = "test-support"))]
pub mod artwork_fixture;
mod colors;
mod imports;
mod left;
mod pictures;
mod save;
mod source;
#[cfg(test)]
mod tests;

pub use actions::{
    ThemeCreateArgs, ThemeDetails, ThemeEditArgs, ThemeIdArgs, ThemeReceipt, ThemeVersionArgs, create, delete, edit,
    reset, restore, show,
};
pub use applied::OnDesktop;
pub use artwork::{ArtworkGeneration, ArtworkOffer, ArtworkResult, ThemeArtworkArgs, artwork_offer, generate_picture};
pub use colors::{ColorChange, ContrastReport, FailingPair, RoleColor, RoleColors};
pub use crowbar_theme::store::{LibraryTheme, ThemeOrigin};
pub use imports::{
    ImportFormat, ImportReport, ImportSource, Imported, LIGHT_PICTURES, Progress, Watch, import_listed, import_omarchy,
    import_palette,
    marketplace::{self, Marketplace},
    save_imported,
};
pub use left::{RemotePictures, WallpapersLeft};
pub use pictures::{PICTURE_LIMIT, Picture, PictureUse, PicturesAdded};
pub use save::{ThemeDeletion, delete_theme, open_theme, reset_theme, restore_theme, save_and_apply, save_theme};
pub use source::{Sourced, lacks_license, sourced};

use crate::ActionError;
use crowbar_theme::{
    Appearance, Theme, ThemeColors,
    color::Rgb,
    editing::{self, ColorPlan, Link, Role},
    extract::Study,
    slugify, validate_slug,
};
use std::{collections::BTreeSet, sync::Arc};

const SAMPLES: usize = 8;

/// A theme open for editing. Its changes live only here until [`save_theme`].
#[derive(Clone, Debug)]
pub struct WorkingTheme {
    pub name: String,
    appearance: Appearance,
    study: Study,
    accent: Rgb,
    plan: ColorPlan,
    own: Option<ThemeColors>,
    credits: Option<String>,
    samples: Vec<Rgb>,
    pictures: Vec<Picture>,
    selected: Option<usize>,
    chosen: bool,
    kept: Option<String>,
    kept_by_save: bool,
    names: BTreeSet<String>,
    saved: Option<Theme>,
    left: Option<Arc<RemotePictures>>,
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
            own: None,
            credits: None,
            samples: samples.into(),
            pictures: Vec::new(),
            selected: None,
            chosen: false,
            kept: None,
            kept_by_save: false,
            names: BTreeSet::new(),
            saved: None,
            left: None,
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
            own: Some(colors),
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
            chosen: self.chosen,
            kept: self.kept.clone(),
            left: self.left.clone(),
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

    /// The filename of the selected picture.
    pub fn wallpaper(&self) -> Option<&str> {
        self.pictures.get(self.selected?).map(Picture::name)
    }

    /// Whether the selected picture was chosen here, and is another one than the desktop has with this
    /// theme or than a theme without saved wallpapers has by itself.
    pub fn chose_wallpaper(&self) -> bool {
        self.chosen && self.selects_another()
    }

    fn selects_another(&self) -> bool {
        self.selected.is_some() && self.wallpaper() != self.kept.as_deref()
    }

    /// The theme as it was saved, if it has wallpapers. A theme without any gets its first one as a
    /// new theme does.
    fn illustrated(&self) -> Option<&Theme> {
        self.saved.as_ref().filter(|theme| !theme.backgrounds.is_empty())
    }

    /// Whether a save puts the selected picture first. One the desktop merely has stays in its place.
    pub(super) fn puts_first(&self) -> bool {
        let first = self.saved.as_ref().and_then(|theme| theme.backgrounds.first());
        self.illustrated().is_none() || self.selects_another() || self.wallpaper() == first.map(String::as_str)
    }

    /// The pictures in the order a save gives them.
    pub(super) fn arranged(&self) -> Vec<&Picture> {
        let mut pictures: Vec<_> = self.pictures.iter().collect();
        if let Some(selected) = self.selected.filter(|_| self.puts_first()) {
            pictures[..=selected].rotate_right(1);
        }
        pictures
    }

    /// Whether this still matches the version it was opened or last saved as.
    pub fn unchanged(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| {
            self.name.trim() == saved.name
                && self.appearance == saved.appearance
                && self
                    .arranged()
                    .iter()
                    .map(|picture| picture.name())
                    .eq(&saved.backgrounds)
                && self.colors() == saved.colors
        })
    }

    /// Whether both have the same name, colors and wallpapers, chosen in the same way.
    pub fn same_as(&self, other: &Self) -> bool {
        let pictures = |theme: &Self| theme.pictures.iter().map(Picture::digest).collect::<Vec<_>>();
        self.name == other.name
            && self.appearance == other.appearance
            && (self.study, self.accent) == (other.study, other.accent)
            && self.own == other.own
            && self.plan == other.plan
            && self.selected == other.selected
            && pictures(self) == pictures(other)
    }

    /// Go to another state of this theme, such as an earlier one. What is saved now stays saved, so
    /// the next save still expects the latest version, and a picture keeps the name it was saved under.
    /// Going back past a save that gave the desktop another wallpaper chooses the earlier one. If none
    /// was selected then, or the desktop now has a wallpaper that stays, this follows the desktop.
    pub fn returned_to(&self, other: &Self) -> Self {
        let known = |picture: &Picture| {
            let same = self.pictures.iter().find(|saved| saved.digest() == picture.digest());
            same.unwrap_or(picture).clone()
        };
        let (kept, chosen) = if self.illustrated().is_some() {
            let another = self.kept_by_save && other.selected.is_some() && other.kept != self.kept;
            (&self.kept, other.chose_wallpaper() || another)
        } else {
            (&other.kept, other.chosen)
        };
        let mut back = Self {
            pictures: other.pictures.iter().map(known).collect(),
            names: self.names.union(&other.names).cloned().collect(),
            credits: self.credits.clone(),
            kept: kept.clone(),
            kept_by_save: self.kept_by_save,
            chosen,
            saved: self.saved.clone(),
            left: self.left.clone(),
            ..other.clone()
        };
        let unselected = self.selected.is_some() && other.selected.is_none();
        if !back.chosen && (unselected || back.kept != other.kept) {
            back.selected = back.kept_or_first();
        }
        back
    }

    /// The picture the desktop has with this theme, or the first one if that is gone. None if the
    /// desktop has a wallpaper that stays.
    fn kept_or_first(&self) -> Option<usize> {
        let kept = self.kept.as_deref()?;
        let listed = self.pictures.iter().position(|picture| picture.name() == kept);
        listed.or((!self.pictures.is_empty()).then_some(0))
    }

    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// The study the palette is derived with, or none while the theme has the palette it came with.
    pub fn mood(&self) -> Option<Study> {
        self.own.is_none().then_some(self.study)
    }

    /// Replace the whole palette, colors set by hand included, with this study of the present accent.
    pub fn restudy(&mut self, study: Study) {
        self.choose_accent(self.accent_sample());
        self.study = study;
    }

    /// Replace the whole palette, colors set by hand included, with one in the other tone. The tone
    /// the theme already has changes nothing.
    pub fn set_tone(&mut self, tone: Appearance) {
        if tone != self.appearance {
            self.choose_accent(self.accent_sample());
            self.appearance = tone;
        }
    }

    /// Replace the whole palette, colors set by hand included, with one grown from this accent. To
    /// change the accent alone, set its role.
    pub fn choose_accent(&mut self, accent: Rgb) {
        self.own = None;
        self.plan = ColorPlan::default();
        self.accent = accent;
    }

    /// The accent the palette grew from, or the one it has if that was chosen by hand or came with it.
    pub fn accent_sample(&self) -> Rgb {
        if self.has_own_accent() {
            Rgb::from_color(self.colors().accent)
        } else {
            self.accent
        }
    }

    fn has_own_accent(&self) -> bool {
        self.own.is_some() || self.plan.link(Role::Accent) == Link::Custom
    }

    pub fn samples(&self) -> &[Rgb] {
        &self.samples
    }

    /// The samples worth offering, each with the accent it gives in the present tone and study, or
    /// has if it is the present one. Of those that would look alike only one is kept, the present
    /// one if it is among them.
    pub fn accents(&self) -> Vec<(Rgb, Rgb)> {
        let present = self.accent_sample();
        let given = |sample: Rgb| {
            if self.has_own_accent() && sample == present {
                sample
            } else {
                Rgb::from_color(self.study.palette(sample.rgb(), self.appearance).accent)
            }
        };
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
        self.plan.resolve(&self.base())
    }

    /// Whether this color was chosen by hand or follows its source.
    pub fn link(&self, role: Role) -> Link {
        self.plan.link(role)
    }

    /// The role that a linked color follows, if it follows one.
    pub fn follows(&self, role: Role) -> Option<Role> {
        self.plan.follows(role)
    }

    fn base(&self) -> ThemeColors {
        self.own
            .clone()
            .unwrap_or_else(|| self.study.palette(self.accent.rgb(), self.appearance))
    }

    /// The wallpapers that stayed on GitHub because of their size when this theme was imported, until
    /// one of them is in this working copy or in the theme as it was saved, wherever it came from.
    pub fn left(&self) -> Option<&Arc<RemotePictures>> {
        let left = self.left.as_ref()?;
        let has = |blob: &str| self.pictures.iter().any(|picture| picture.is_blob(blob));
        (!left.files.iter().any(|file| has(&file.blob))).then_some(left)
    }

    /// Whose colors these are, as the theme keeps it.
    pub fn credits(&self) -> Option<String> {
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
