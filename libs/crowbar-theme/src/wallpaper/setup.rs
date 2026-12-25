// SPDX-License-Identifier: MIT

use crate::{ThemeColors, color, json::present, validate_filename, validate_slug};
use color::Rgb;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::{fmt, str::FromStr};

/// How a picture is laid over a display of another size or shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fit {
    /// Cover the display and crop what does not fit.
    #[default]
    Fill,
    /// Show the whole picture on the theme's canvas.
    Fit,
    /// Show the picture at its own size on the theme's canvas.
    Center,
}

/// Where a picture lies on a display, in the display's own units. It may reach past the edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Fit {
    pub const ALL: [Self; 3] = [Self::Fill, Self::Fit, Self::Center];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fill => "Fill",
            Self::Fit => "Fit",
            Self::Center => "Center",
        }
    }

    /// Place a picture on a display. Both sizes are in the same unit.
    pub fn place(self, picture: (f32, f32), display: (f32, f32)) -> Placement {
        let across = display.0 / picture.0;
        let down = display.1 / picture.1;
        let scale = match self {
            Self::Fill => across.max(down),
            Self::Fit => across.min(down),
            Self::Center => 1.,
        };
        let (width, height) = (picture.0 * scale, picture.1 * scale);
        Placement {
            x: (display.0 - width) / 2.,
            y: (display.1 - height) / 2.,
            width,
            height,
        }
    }
}

/// How much the wallpaper is darkened, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Dim(u8);

impl Dim {
    pub const MOST: Self = Self(80);

    pub fn new(percent: u8) -> Option<Self> {
        (percent <= Self::MOST.0).then_some(Self(percent))
    }

    pub const fn percent(self) -> u8 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Dim {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(u8::deserialize(deserializer)?).ok_or_else(|| de::Error::custom("Dim is a percentage from 0 to 80."))
    }
}

/// What the desktop does to every wallpaper it shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Adjustments {
    pub fit: Fit,
    pub dim: Dim,
    /// Draw the wallpaper toward the theme's own colors.
    pub tint: bool,
}

const TINT: f64 = 0.34;
const TINT_ACCENT: f64 = 0.3;

/// One translucent layer over the whole wallpaper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Veil {
    pub color: Rgb,
    pub opacity: f32,
}

impl Adjustments {
    /// The tint and the dimming as one layer, so a display draws it at no cost per picture.
    fn veil(self, colors: &ThemeColors) -> Option<Veil> {
        let tint = if self.tint { TINT } else { 0. };
        let dim = f64::from(self.dim.0) / 100.;
        let opacity = 1. - (1. - tint) * (1. - dim);
        if opacity == 0. {
            return None;
        }
        let toward = color::mix(colors.canvas, colors.accent, TINT_ACCENT);
        let share = tint * (1. - dim) / opacity;
        Some(Veil {
            color: Rgb::from_color(color::mix(0, toward, share)),
            opacity: opacity as f32,
        })
    }
}

/// A wallpaper drawn from the theme's colors, at any size and without a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Plain {
    Solid,
    Gradient,
}

/// The top and bottom color of a plain wallpaper. A solid one has the same twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ground {
    pub top: Rgb,
    pub bottom: Rgb,
}

const GRADIENT_ACCENT: f64 = 0.24;

impl Plain {
    pub const ALL: [Self; 2] = [Self::Solid, Self::Gradient];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
            Self::Gradient => "Gradient",
        }
    }

    pub fn ground(self, colors: &ThemeColors) -> Ground {
        let bottom = match self {
            Self::Solid => colors.canvas,
            Self::Gradient => color::mix(colors.canvas, colors.accent, GRADIENT_ACCENT),
        };
        Ground {
            top: Rgb::from_color(colors.canvas),
            bottom: Rgb::from_color(bottom),
        }
    }
}

impl Ground {
    /// Draw opaque RGBA8 pixels, with an ordered dither that hides the steps between colors.
    pub fn pixels(self, width: u32, height: u32) -> Vec<u8> {
        const DITHER: [[f64; 4]; 4] = [
            [0., 8., 2., 10.],
            [12., 4., 14., 6.],
            [3., 11., 1., 9.],
            [15., 7., 13., 5.],
        ];
        let channels = |color: Rgb| <[u8; 3]>::from(color::rgb_components(color.rgb())).map(f64::from);
        let (top, bottom) = (channels(self.top), channels(self.bottom));
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            let down = (f64::from(y) + 0.5) / f64::from(height);
            for x in 0..width {
                let threshold = (DITHER[y as usize % 4][x as usize % 4] + 0.5) / 16.;
                let channel = |i: usize| (top[i] + (bottom[i] - top[i]) * down + threshold).floor() as u8;
                pixels.extend_from_slice(&[channel(0), channel(1), channel(2), 255]);
            }
        }
        pixels
    }
}

/// A plain wallpaper, with the colors it was kept in or none while it follows the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlainWallpaper {
    pub kind: Plain,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Ground>,
}

impl PlainWallpaper {
    pub fn ground(self, colors: &ThemeColors) -> Ground {
        self.kept.unwrap_or_else(|| self.kind.ground(colors))
    }
}

/// Where a picture on the desktop came from. It reads and is written as `nord/fjord.webp`,
/// `@added/photo.jpg` or `@generated/misty-coast.png`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    /// A wallpaper of a theme in the library.
    Theme { id: String, file: String },
    /// A picture the person added to their wallpapers.
    Added(String),
    /// A picture the Agent made for the person.
    Generated(String),
}

const ADDED: &str = "@added";
const GENERATED: &str = "@generated";

impl Source {
    pub fn file(&self) -> &str {
        match self {
            Self::Theme { file, .. } | Self::Added(file) | Self::Generated(file) => file,
        }
    }

    /// Whether the person added this picture or had it made.
    pub fn is_own(&self) -> bool {
        !matches!(self, Self::Theme { .. })
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let folder = match self {
            Self::Theme { id, .. } => id,
            Self::Added(_) => ADDED,
            Self::Generated(_) => GENERATED,
        };
        write!(f, "{folder}/{}", self.file())
    }
}

impl FromStr for Source {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let unknown = || format!("Unknown wallpaper '{}'.", text.escape_debug());
        let (folder, file) = text.split_once('/').ok_or_else(unknown)?;
        validate_filename(file).map_err(|_| unknown())?;
        let file = file.to_owned();
        match folder {
            ADDED => Ok(Self::Added(file)),
            GENERATED => Ok(Self::Generated(file)),
            id => {
                validate_slug(id).map_err(|_| unknown())?;
                Ok(Self::Theme {
                    id: id.to_owned(),
                    file,
                })
            }
        }
    }
}

impl Serialize for Source {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Source {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(de::Error::custom)
    }
}

/// What the desktop shows as its wallpaper besides the pixels, and how.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub adjustments: Adjustments,
    /// Whether the wallpaper stays when the theme changes.
    pub keep: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plain: Option<PlainWallpaper>,
    /// Where the pixels came from, unless they are the applied theme's own background.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl Setup {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Forget the wallpaper on show and leave the adjustments and whether it stays.
    pub fn clear(&mut self) {
        self.plain = None;
        self.source = None;
    }

    /// The one layer over this wallpaper. A plain one has the theme's colors already, so it is
    /// dimmed but never tinted.
    pub fn veil(&self, colors: &ThemeColors) -> Option<Veil> {
        let tint = self.adjustments.tint && self.plain.is_none();
        Adjustments {
            tint,
            ..self.adjustments
        }
        .veil(colors)
    }
}

/// The adjustments a change names. Every other one stays as it is saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SetupEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub fit: Option<Fit>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub dim: Option<Dim>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub tint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub keep: Option<bool>,
}

impl SetupEdits {
    /// What turns the saved setup into the wanted one, and nothing else.
    pub fn between(saved: &Setup, wanted: &Setup) -> Self {
        fn change<T: PartialEq>(saved: T, wanted: T) -> Option<T> {
            (saved != wanted).then_some(wanted)
        }
        let (shown, next) = (saved.adjustments, wanted.adjustments);
        Self {
            fit: change(shown.fit, next.fit),
            dim: change(shown.dim, next.dim),
            tint: change(shown.tint, next.tint),
            keep: change(saved.keep, wanted.keep),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Make these edits, then the later ones over them.
    pub fn then(self, later: Self) -> Self {
        Self {
            fit: later.fit.or(self.fit),
            dim: later.dim.or(self.dim),
            tint: later.tint.or(self.tint),
            keep: later.keep.or(self.keep),
        }
    }

    pub fn apply(self, to: &mut Setup) {
        let adjustments = &mut to.adjustments;
        adjustments.fit = self.fit.unwrap_or(adjustments.fit);
        adjustments.dim = self.dim.unwrap_or(adjustments.dim);
        adjustments.tint = self.tint.unwrap_or(adjustments.tint);
        to.keep = self.keep.unwrap_or(to.keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{builtin_themes, contrast_ratio};
    use proptest::prelude::*;

    fn blend(under: u32, veil: Option<Veil>) -> [f64; 3] {
        let channels = |color: u32| <[u8; 3]>::from(color::rgb_components(color)).map(f64::from);
        let under = channels(under);
        let Some(veil) = veil else { return under };
        let over = channels(veil.color.rgb());
        std::array::from_fn(|i| under[i] + (over[i] - under[i]) * f64::from(veil.opacity))
    }

    proptest! {
        #[test]
        fn a_picture_keeps_its_shape_and_its_middle_wherever_it_is_placed(
            picture in (1_f32..5000., 1_f32..5000.),
            display in (200_f32..8000., 200_f32..8000.),
        ) {
            for fit in Fit::ALL {
                let at = fit.place(picture, display);
                let near = |a: f32, b: f32| (a - b).abs() <= 0.001 * a.abs().max(b.abs()).max(1.);
                prop_assert!(near(at.width * picture.1, at.height * picture.0));
                prop_assert!(near(at.x + at.width / 2., display.0 / 2.));
                prop_assert!(near(at.y + at.height / 2., display.1 / 2.));
                let (over, under) = (at.width.max(display.0), at.height.max(display.1));
                match fit {
                    Fit::Fill => prop_assert!(near(over, at.width) && near(under, at.height)
                        && (near(at.width, display.0) || near(at.height, display.1))),
                    Fit::Fit => prop_assert!(near(over, display.0) && near(under, display.1)
                        && (near(at.width, display.0) || near(at.height, display.1))),
                    Fit::Center => prop_assert_eq!((at.width, at.height), picture),
                }
            }
        }

        #[test]
        fn one_veil_looks_like_the_tint_and_then_the_dimming(
            under in 0_u32..=0x00ff_ffff,
            percent in 0_u8..=80,
            theme in 0_usize..46,
        ) {
            let themes = builtin_themes();
            let colors = &themes[theme % themes.len()].colors;
            let veil = |tint, percent| Adjustments {
                tint, dim: Dim::new(percent).unwrap(), ..Default::default()
            }.veil(colors);
            let tinted = blend(under, veil(true, 0));
            let both = blend(under, veil(true, percent));
            let dimmed = blend(under, veil(false, percent));
            let light = 1. - f64::from(percent) / 100.;
            let plain = blend(under, None);
            for i in 0..3 {
                prop_assert!((both[i] - tinted[i] * light).abs() < 1.6);
                prop_assert!((dimmed[i] - plain[i] * light).abs() < 0.01);
            }
        }

        #[test]
        fn a_source_reads_back_as_it_was_written(
            id in "[a-z0-9]([a-z0-9-]{0,20}[a-z0-9])?",
            file in "[A-Za-z0-9 _-]{1,30}\\.(png|webp|jpg)",
        ) {
            for source in [
                Source::Theme { id: id.clone(), file: file.clone() },
                Source::Added(file.clone()),
                Source::Generated(file.clone()),
            ] {
                prop_assert_eq!(source.to_string().parse::<Source>().unwrap(), source.clone());
                let json = serde_json::to_string(&source).unwrap();
                prop_assert_eq!(serde_json::from_str::<Source>(&json).unwrap(), source);
            }
        }
    }

    #[test]
    fn a_source_never_names_a_path() {
        for bad in [
            "",
            "nord",
            "nord/",
            "/nord.png",
            "nord/../x.png",
            "nord/a/b.png",
            "@added/.hidden.png",
            "@other/a.png",
            "Nord/a.png",
            "../a.png",
            "@added",
        ] {
            assert!(bad.parse::<Source>().is_err(), "{bad}");
        }
    }

    #[test]
    fn an_untouched_wallpaper_has_no_veil_and_a_percentage_outside_the_range_is_refused() {
        let colors = &builtin_themes()[0].colors;
        assert_eq!(Adjustments::default().veil(colors), None);
        assert!(serde_json::from_str::<Dim>("80").is_ok());
        for bad in ["81", "255", "-1", "\"20\""] {
            assert!(serde_json::from_str::<Dim>(bad).is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<SetupEdits>("{\"dim\":null}").is_err());
    }

    #[test]
    fn a_plain_wallpaper_is_the_canvas_and_a_gradient_stays_calm_in_every_theme() {
        for theme in builtin_themes() {
            let canvas = theme.colors.canvas;
            let solid = Plain::Solid.ground(&theme.colors);
            assert_eq!((solid.top.rgb(), solid.bottom.rgb()), (canvas, canvas), "{}", theme.id);
            let gentle = Plain::Gradient.ground(&theme.colors);
            assert_eq!(gentle.top.rgb(), canvas);
            assert_ne!(gentle.bottom, gentle.top, "{}", theme.id);
            assert!(contrast_ratio(canvas, gentle.bottom.rgb()) < 2.6, "{}", theme.id);
        }
    }

    #[test]
    fn a_tint_leaves_a_plain_wallpaper_in_its_own_colors() {
        for (kind, dim) in Plain::ALL.into_iter().zip([0, 30]) {
            let mut active = crate::ActiveTheme::fallback();
            active.wallpaper.plain = Some(PlainWallpaper { kind, kept: None });
            active.wallpaper.adjustments.dim = Dim(dim);
            let plain = active.veil();
            active.wallpaper.adjustments.tint = true;
            assert_eq!(active.veil(), plain, "{kind:?}");
            assert_eq!(plain.is_some(), dim > 0);
            active.wallpaper.plain = None;
            assert_ne!(active.veil(), plain);
        }
    }

    #[test]
    fn a_drawn_gradient_never_shows_a_step_between_rows() {
        let ground = Plain::Gradient.ground(&builtin_themes()[0].colors);
        let (width, height) = (64_u32, 512_u32);
        let pixels = ground.pixels(width, height);
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        let mean = |row: u32, channel: usize| {
            let start = (row * width) as usize * 4;
            let cells = pixels[start..start + width as usize * 4]
                .iter()
                .skip(channel)
                .step_by(4);
            cells.map(|&value| f64::from(value)).sum::<f64>() / f64::from(width)
        };
        for channel in 0..3 {
            for row in (0..height - 8).step_by(4) {
                let block = |from: u32| (0..4).map(|i| mean(from + i, channel)).sum::<f64>() / 4.;
                assert!((block(row) - block(row + 4)).abs() <= 0.75, "row {row}");
            }
        }
        let flat = Plain::Solid.ground(&builtin_themes()[0].colors).pixels(8, 8);
        let (pixels, _) = flat.as_chunks::<4>();
        assert!(pixels.iter().all(|pixel| pixel == &pixels[0]));
    }
}
