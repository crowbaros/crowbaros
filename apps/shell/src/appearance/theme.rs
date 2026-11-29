// SPDX-License-Identifier: MIT
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    WarmPaper,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Wallpaper {
    #[default]
    SignalFeather,
    Nightwatch,
    QuietSignal,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Preferences {
    pub schema_version: u32,
    pub theme: Theme,
    pub studio: bool,
    pub reduced_motion: bool,
    #[serde(default)]
    pub wallpaper: Wallpaper,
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
pub struct Palette {
    pub canvas: u32,
    pub surface: u32,
    pub text: u32,
    pub muted: u32,
    pub line: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub focus: u32,
}

impl Palette {
    pub fn from_colors(c: &crowbar_theme::ThemeColors) -> Self {
        Self {
            canvas: c.canvas,
            surface: c.surface,
            text: c.text,
            muted: c.muted,
            line: c.line,
            accent: c.accent,
            on_accent: c.on_accent,
            focus: c.focus,
        }
    }

    pub fn for_preferences(p: &Preferences) -> Self {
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

    pub fn to_ui_palette(self) -> crowbar_ui::UiPalette {
        let mut p = crowbar_ui::UiPalette::default();
        p.canvas = self.canvas;
        p.surface = self.surface;
        p.text = self.text;
        p.muted = self.muted;
        p.line = self.line;
        p.accent = self.accent;
        p.on_accent = self.on_accent;
        p.focus = self.focus;
        p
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
        let legacy =
            r#"{"schema_version":1,"theme":"light","studio":false,"reduced_motion":true}"#;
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
    }
}
