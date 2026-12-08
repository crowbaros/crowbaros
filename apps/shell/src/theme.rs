// SPDX-License-Identifier: MIT
use crowbar_protocol::launcher::Themes;
use serde::Deserialize;

/// The themes installed and the one in use, as the launcher service reads them.
pub(crate) type ThemeCatalog = Themes<crowbar_theme::ActiveTheme, crowbar_theme::Theme>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Theme {
    #[default]
    Dark,
    Light,
    WarmPaper,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Wallpaper {
    #[default]
    SignalFeather,
    Nightwatch,
    QuietSignal,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct Preferences {
    pub(crate) schema_version: u32,
    pub(crate) theme: Theme,
    pub(crate) studio: bool,
    pub(crate) reduced_motion: bool,
    #[serde(default)]
    pub(crate) wallpaper: Wallpaper,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            schema_version: 1,
            theme: Theme::Dark,
            studio: false,
            reduced_motion: false,
            wallpaper: Wallpaper::default(),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub(crate) canvas: u32,
    pub(crate) surface: u32,
    pub(crate) text: u32,
    pub(crate) muted: u32,
    pub(crate) line: u32,
    pub(crate) accent: u32,
    pub(crate) on_accent: u32,
    pub(crate) focus: u32,
    surface_elevated: u32,
    danger: u32,
    warning: u32,
    success: u32,
    ansi: [u32; 16],
    is_dark: bool,
}

impl Palette {
    pub(crate) fn from_colors(c: &crowbar_theme::ThemeColors) -> Self {
        let is_dark =
            crowbar_theme::contrast_ratio(0xffffff, c.canvas) >= crowbar_theme::contrast_ratio(0x000000, c.canvas);
        Self {
            canvas: c.canvas,
            surface: c.surface,
            text: c.text,
            muted: c.muted,
            line: c.line,
            accent: c.accent,
            on_accent: c.on_accent,
            focus: c.focus,
            surface_elevated: c.surface_elevated,
            danger: c.danger,
            warning: c.warning,
            success: c.success,
            ansi: c.ansi,
            is_dark,
        }
    }

    pub(crate) fn for_preferences(p: &Preferences) -> Self {
        if p.studio {
            Self::from_colors(&crowbar_theme::ThemeColors::studio_neutral())
        } else {
            let theme = match p.theme {
                Theme::Dark => crowbar_theme::builtin::nullkeel_dark(),
                Theme::Light => crowbar_theme::builtin::nullkeel_light(),
                Theme::WarmPaper => crowbar_theme::builtin::warm_paper(),
            };
            Self::from_colors(&theme.colors)
        }
    }

    /// A surface raised over `surface`: a list above the message box.
    pub(crate) fn elevated(&self) -> u32 {
        self.surface_elevated
    }

    pub(crate) fn danger(&self) -> u32 {
        self.danger
    }

    pub(crate) fn warning(&self) -> u32 {
        self.warning
    }

    pub(crate) fn success(&self) -> u32 {
        self.success
    }

    pub(crate) fn is_dark(&self) -> bool {
        self.is_dark
    }

    /// One of the theme's eight terminal colours, as a terminal numbers
    /// them: 1 red, 2 green, 3 yellow, 4 blue, 5 magenta, 6 cyan.
    pub(crate) fn terminal(&self, colour: usize) -> u32 {
        self.ansi[colour % 8]
    }

    pub(crate) fn to_ui_palette(self) -> crowbar_ui::UiPalette {
        crowbar_ui::UiPalette {
            canvas: self.canvas,
            surface: self.surface,
            surface_elevated: self.surface_elevated,
            text: self.text,
            muted: self.muted,
            line: self.line,
            accent: self.accent,
            on_accent: self.on_accent,
            focus: self.focus,
            danger: self.danger,
            warning: self.warning,
            success: self.success,
            is_dark: self.is_dark,
        }
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::for_preferences(&Preferences::default())
    }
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
    fn preferences_without_wallpaper_field_loads_with_default() {
        let legacy = r#"{"schema_version":1,"theme":"light","studio":false,"reduced_motion":true}"#;
        let prefs: Preferences = serde_json::from_str(legacy).unwrap();
        assert_eq!(
            prefs,
            Preferences {
                schema_version: 1,
                theme: Theme::Light,
                studio: false,
                reduced_motion: true,
                wallpaper: Wallpaper::SignalFeather,
            }
        );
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
}
