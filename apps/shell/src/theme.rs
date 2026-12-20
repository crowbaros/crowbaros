// SPDX-License-Identifier: MIT
use crowbar_protocol::launcher::{AppearanceSnapshot, Themes};
pub(crate) use crowbar_theme::preferences::{AppearancePreferences as Preferences, Theme, Wallpaper};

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

pub(crate) fn before_any_is_read() -> Preferences {
    Preferences::default()
}

pub(crate) fn embedded(prefs: &Preferences) -> crowbar_theme::ActiveTheme {
    let mut theme = crowbar_theme::ActiveTheme::from_theme(prefs.theme.builtin(), false, None);
    let display = prefs.display_colors(theme.appearance, &theme.colors, Default::default());
    theme.studio = prefs.studio;
    theme.text_size = prefs.text_size;
    theme.colors = display.colors;
    theme.contrast = display.contrast;
    theme
}

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub(crate) ui: crowbar_ui::UiPalette,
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
            ansi: active.colors.ansi,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_colors(c: &crowbar_theme::ThemeColors) -> Self {
        let is_dark =
            crowbar_theme::contrast_ratio(0xffffff, c.canvas) >= crowbar_theme::contrast_ratio(0x000000, c.canvas);
        Self {
            ui: crowbar_ui::UiPalette::from_colors(c, is_dark),
            ansi: c.ansi,
        }
    }

    pub(crate) fn for_preferences(p: &Preferences) -> Self {
        Self::from_active(&embedded(p), &crowbar_ui::FontBook::default())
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
        Self::for_preferences(&before_any_is_read())
    }
}

#[cfg(test)]
pub(crate) fn nullkeel_palettes() -> impl Iterator<Item = (String, Palette)> {
    crowbar_theme::builtin_themes()
        .into_iter()
        .filter(|theme| theme.id.starts_with("nullkeel-") || theme.id == "warm-paper")
        .map(|theme| (theme.id, Palette::from_colors(&theme.colors)))
        .chain([(
            "Studio Mode".into(),
            Palette::from_colors(&crowbar_theme::ThemeColors::studio_neutral()),
        )])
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
    fn preferences_with_wallpaper_field_loads_selected_wallpaper() {
        let json = r#"{"schema_version":1,"theme":"warm-paper","studio":true,"reduced_motion":false,"wallpaper":"quiet-signal"}"#;
        let prefs: Preferences = serde_json::from_str(json).unwrap();
        assert_eq!(prefs.theme, Theme::WarmPaper);
        assert!(prefs.studio);
        assert_eq!(prefs.wallpaper, Wallpaper::QuietSignal);
        assert_eq!(Palette::for_preferences(&prefs).canvas, 0x111111);

        let light = Palette::for_preferences(&Preferences {
            theme: Theme::Light,
            ..Default::default()
        })
        .to_ui_palette();
        let expected = crowbar_ui::UiPalette::from_theme(&crowbar_theme::builtin::nullkeel_light());
        assert_eq!(light, expected);
    }

    #[test]
    fn high_contrast_overrides_the_initial_fallback_and_studio_palette() {
        for studio in [false, true] {
            let prefs = Preferences {
                theme: Theme::Light,
                studio,
                high_contrast: true,
                ..Default::default()
            };
            let shown = Palette::for_preferences(&prefs);
            assert_eq!(shown.canvas, if studio { 0 } else { 0xffffff });
            assert_eq!(shown.contrast, crowbar_theme::accessibility::ContrastMode::High);
        }
    }

    #[test]
    fn palette_preserves_every_colour_across_builtin_themes_and_studio() {
        let mut cases: Vec<(String, crowbar_theme::ThemeColors, bool)> = crowbar_theme::builtin::builtin_themes()
            .into_iter()
            .map(|theme| {
                let dark = theme.appearance.is_dark();
                (theme.id, theme.colors, dark)
            })
            .collect();
        cases.push((
            String::from("studio-neutral"),
            crowbar_theme::ThemeColors::studio_neutral(),
            true,
        ));

        for (id, colors, expected_dark) in cases {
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
            ..crowbar_theme::ThemeColors::studio_neutral()
        };
        assert!(Palette::from_colors(&mid_dark).is_dark());
        let mid_light = crowbar_theme::ThemeColors {
            canvas: 0x808080,
            ..crowbar_theme::ThemeColors::studio_neutral()
        };
        assert!(!Palette::from_colors(&mid_light).is_dark());
    }
}
