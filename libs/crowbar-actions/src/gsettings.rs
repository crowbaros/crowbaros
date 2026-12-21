// SPDX-License-Identifier: MIT
//! What CrowbarOS knows of GLib's `gsettings`: the arguments of the command
//! that sets GTK's text scaling factor, for the apps that read it from
//! GSettings and not from the portal.
//!
//! Nothing here runs a process or changes a setting. A caller takes the
//! program's name ([`PROGRAM`]) or its path ([`PROGRAM_PATH`]) from here, runs
//! it itself as the person on their session bus, and words its own errors.

use crowbar_theme::{GTK_INTERFACE_SETTINGS, GTK_TEXT_SCALING_KEY, gtk_text_scaling_factor, typography::TextSize};

/// The program's name, for a caller that finds it on `PATH` or names it to
/// the person.
pub const PROGRAM: &str = "gsettings";

/// The program's path, for a caller that runs it by path.
pub const PROGRAM_PATH: &str = "/usr/bin/gsettings";

/// The arguments that set GTK's text scaling factor to the one for `size`.
pub fn text_scaling_args(size: TextSize) -> [String; 4] {
    [
        "set".to_owned(),
        GTK_INTERFACE_SETTINGS.to_owned(),
        GTK_TEXT_SCALING_KEY.to_owned(),
        format!("{:?}", gtk_text_scaling_factor(size)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_size_sets_one_double_gtk_can_parse_in_the_interface_schema() {
        for size in TextSize::STOPS {
            let [verb, schema, key, value] = text_scaling_args(size);
            assert_eq!(
                (verb.as_str(), schema.as_str(), key.as_str()),
                ("set", "org.gnome.desktop.interface", "text-scaling-factor")
            );
            assert!(value.contains('.'), "{value}");
            let parsed: f64 = value.parse().unwrap();
            assert!((parsed - gtk_text_scaling_factor(size)).abs() < f64::EPSILON, "{size}");
        }
        assert_eq!(text_scaling_args(TextSize::DEFAULT)[3], "1.0");
    }
}
