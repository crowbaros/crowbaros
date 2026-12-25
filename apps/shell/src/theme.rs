// SPDX-License-Identifier: MIT
use crowbar_protocol::launcher::{AppearanceSnapshot, Themes};
pub(crate) use crowbar_theme::preferences::{AppearancePreferences as Preferences, Wallpaper};
use crowbar_theme::style::SurfaceStyle;

/// The themes installed and the one in use, as the launcher service reads them.
pub(crate) type ThemeCatalog = Themes<crowbar_theme::ActiveTheme, crowbar_theme::Theme>;
pub(crate) type Appearance = AppearanceSnapshot<Preferences, ThemeCatalog, crowbar_theme::wallpaper::Info>;

pub(crate) fn literal_font(face: crowbar_ui::Typeface) -> gpui::Font {
    static FEATURES: std::sync::LazyLock<gpui::FontFeatures> = std::sync::LazyLock::new(|| {
        gpui::FontFeatures(std::sync::Arc::new(
            ["calt", "liga", "clig", "dlig"].map(|tag| (tag.to_owned(), 0)).to_vec(),
        ))
    });
    gpui::Font {
        features: FEATURES.clone(),
        ..face.font()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub(crate) ui: crowbar_ui::UiPalette,
    pub(crate) style: SurfaceStyle,
    ansi: [u32; 16],
}

impl std::ops::Deref for Palette {
    type Target = crowbar_ui::UiPalette;

    fn deref(&self) -> &Self::Target {
        &self.ui
    }
}

impl std::ops::DerefMut for Palette {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.ui
    }
}

impl Palette {
    pub(crate) fn from_active(active: &crowbar_theme::ActiveTheme, fonts: &crowbar_ui::FontBook) -> Self {
        Self {
            ui: crowbar_ui::UiPalette::from_book(active, fonts),
            style: active.contrast.surface_style(active.visuals),
            ansi: active.colors.ansi,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_colors(c: &crowbar_theme::ThemeColors) -> Self {
        let is_dark =
            crowbar_theme::contrast_ratio(0xffffff, c.canvas) >= crowbar_theme::contrast_ratio(0x000000, c.canvas);
        Self {
            ui: crowbar_ui::UiPalette::from_colors(c, is_dark),
            style: SurfaceStyle::default(),
            ansi: c.ansi,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_theme(theme: &crowbar_theme::Theme) -> Self {
        Self::from_active(
            &crowbar_theme::ActiveTheme::from_theme(theme, None),
            &Default::default(),
        )
    }

    /// A surface raised over `surface`: a list above the message box.
    pub(crate) fn elevated(&self) -> u32 {
        self.ui.surface_elevated
    }

    pub(crate) fn danger(&self) -> u32 {
        self.ui.danger
    }

    pub(crate) fn warning(&self) -> u32 {
        self.ui.warning
    }

    pub(crate) fn success(&self) -> u32 {
        self.ui.success
    }

    pub(crate) fn is_dark(&self) -> bool {
        self.ui.is_dark
    }

    /// One of the theme's eight terminal colours, as a terminal numbers
    /// them: 1 red, 2 green, 3 yellow, 4 blue, 5 magenta, 6 cyan.
    pub(crate) fn terminal(&self, colour: usize) -> u32 {
        self.ansi[colour % 8]
    }

    pub(crate) fn to_ui_palette(self) -> crowbar_ui::UiPalette {
        self.ui
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::from_active(&crowbar_theme::ActiveTheme::fallback(), &Default::default())
    }
}

#[cfg(test)]
pub(crate) fn nullkeel_palettes() -> impl Iterator<Item = (String, Palette)> {
    crowbar_theme::builtin_themes()
        .into_iter()
        .filter(|theme| theme.id.starts_with("nullkeel-") || theme.id == "warm-paper")
        .map(|theme| (theme.id, Palette::from_colors(&theme.colors)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_deserializes_kebab_case_variants() {
        assert_eq!(
            serde_json::from_str::<Wallpaper>("\"signal-feather\"").unwrap(),
            Wallpaper::SignalFeather
        );
        assert_eq!(
            serde_json::from_str::<Wallpaper>("\"nightwatch\"").unwrap(),
            Wallpaper::Nightwatch
        );
        assert_eq!(
            serde_json::from_str::<Wallpaper>("\"quiet-signal\"").unwrap(),
            Wallpaper::QuietSignal
        );
        assert_eq!(Wallpaper::default(), Wallpaper::SignalFeather);
    }

    #[test]
    fn palette_preserves_every_colour_across_builtin_themes() {
        for theme in crowbar_theme::builtin_themes() {
            let (id, colors, expected_dark) = (theme.id, theme.colors, theme.appearance.is_dark());
            let p = Palette::from_colors(&colors);
            assert_eq!(p.canvas, colors.canvas, "{id} canvas");
            assert_eq!(p.surface, colors.surface, "{id} surface");
            assert_eq!(p.elevated(), colors.surface_elevated, "{id} surface_elevated");
            assert_eq!(p.text, colors.text, "{id} text");
            assert_eq!(p.muted, colors.muted, "{id} muted");
            assert_eq!(p.line, colors.line, "{id} line");
            assert_eq!(p.accent, colors.accent, "{id} accent");
            assert_eq!(p.on_accent, colors.on_accent, "{id} on_accent");
            assert_eq!(p.focus, colors.focus, "{id} focus");
            assert_eq!(p.danger(), colors.danger, "{id} danger");
            assert_eq!(p.warning(), colors.warning, "{id} warning");
            assert_eq!(p.success(), colors.success, "{id} success");
            assert_eq!(p.is_dark(), expected_dark, "{id} is_dark");
            for (idx, &expected_ansi) in colors.ansi.iter().enumerate().take(8) {
                assert_eq!(p.terminal(idx), expected_ansi, "{id} ansi[{idx}]");
                assert_eq!(p.terminal(idx + 8), expected_ansi, "{id} ansi[{idx}] wrap");
            }
            assert_eq!(
                p.to_ui_palette(),
                crowbar_ui::UiPalette::from_colors(&colors, expected_dark),
                "{id} to_ui_palette"
            );
        }

        let mid_dark = crowbar_theme::ThemeColors {
            canvas: 0x707070,
            ..crowbar_theme::builtin::nullkeel_mono().colors
        };
        assert!(Palette::from_colors(&mid_dark).is_dark());
        let mid_light = crowbar_theme::ThemeColors {
            canvas: 0x808080,
            ..crowbar_theme::builtin::nullkeel_mono().colors
        };
        assert!(!Palette::from_colors(&mid_light).is_dark());
    }
}
