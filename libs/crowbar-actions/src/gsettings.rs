// SPDX-License-Identifier: MIT
//! What CrowbarOS knows of GLib's `gsettings`: the arguments of the commands
//! that read, set and reset GTK's fonts and text scaling factor, for the apps
//! that read them from GSettings and not from the portal.
//!
//! Nothing here runs a process or changes a setting. A caller takes the
//! program's name ([`PROGRAM`]) or its path ([`PROGRAM_PATH`]) from here, runs
//! it itself as the person on their session bus, and words its own errors.

use crowbar_theme::{
    GTK_FONT_KEY, GTK_INTERFACE_SETTINGS, GTK_MONOSPACE_FONT_KEY, GTK_TEXT_SCALING_KEY, gtk_font,
    gtk_text_scaling_factor,
    typography::{FontName, TextSize, Typography},
};

/// The program's name, for a caller that finds it on `PATH` or names it to
/// the person.
pub const PROGRAM: &str = "gsettings";

/// The program's path, for a caller that runs it by path.
pub const PROGRAM_PATH: &str = "/usr/bin/gsettings";

/// The variable, and its value, with which [`get_args`] prints a key's default and not what the
/// person has there.
pub const DEFAULTS: (&str, &str) = ("GSETTINGS_BACKEND", "memory");

/// The keys CrowbarOS gives values to, in the order of [`values`].
pub const KEYS: [&str; 3] = [GTK_TEXT_SCALING_KEY, GTK_FONT_KEY, GTK_MONOSPACE_FONT_KEY];

/// The value for each of [`KEYS`], written as `gsettings` prints it. `None` for what nobody chose,
/// so a value set there by other means stays.
pub fn values(size: TextSize, fonts: Typography) -> [Option<String>; 3] {
    let font = |name: FontName, bundled| (name != bundled).then(|| format!("'{}'", gtk_font(name)));
    [
        (!size.is_default()).then(|| format!("{:?}", gtk_text_scaling_factor(size))),
        font(fonts.interface, FontName::INTERFACE),
        font(fonts.monospace, FontName::MONOSPACE),
    ]
}

/// The arguments that print a key's value.
pub fn get_args(key: &str) -> [&str; 3] {
    ["get", GTK_INTERFACE_SETTINGS, key]
}

/// The arguments that set a key.
pub fn set_args<'a>(key: &'a str, value: &'a str) -> [&'a str; 4] {
    ["set", GTK_INTERFACE_SETTINGS, key, value]
}

/// The arguments that give a key its own default again.
pub fn reset_args(key: &str) -> [&str; 3] {
    ["reset", GTK_INTERFACE_SETTINGS, key]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chosen_text_size_is_one_double_gtk_can_parse_and_the_default_is_nobodys_choice() {
        for size in TextSize::STOPS {
            let [value, ..] = values(size, Typography::default());
            assert_eq!(value.is_none(), size.is_default());
            let Some(value) = value else { continue };
            assert!(value.contains('.'), "{value}");
            let parsed: f64 = value.parse().unwrap();
            assert!((parsed - gtk_text_scaling_factor(size)).abs() < f64::EPSILON, "{size}");
        }
    }

    #[test]
    fn each_chosen_font_is_one_quoted_string_with_its_size() {
        let fonts = Typography {
            interface: FontName::new("Source Sans 3").unwrap(),
            monospace: FontName::new("Hack").unwrap(),
        };
        let [_, interface, monospace] = values(TextSize::DEFAULT, fonts);
        assert_eq!(interface.as_deref(), Some("'Source Sans 3, 11'"));
        assert_eq!(monospace.as_deref(), Some("'Hack, 11'"));
        assert_eq!(KEYS, ["text-scaling-factor", "font-name", "monospace-font-name"]);
        assert_eq!(
            set_args(KEYS[1], "'x'").join(" "),
            "set org.gnome.desktop.interface font-name 'x'"
        );
    }
}
