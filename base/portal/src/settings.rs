//! Appearance keys for `org.freedesktop.impl.portal.Settings`.

use crate::appearance::Appearance;
use crowbar_theme::typography::TextSize;
use std::collections::HashMap;
use zvariant::OwnedValue;

pub(crate) const APPEARANCE: &str = "org.freedesktop.appearance";
pub(crate) const DESKTOP_INTERFACE: &str = "org.gnome.desktop.interface";
const COLOR_SCHEME: &str = "color-scheme";
const CONTRAST: &str = "contrast";
pub(crate) const TEXT_SCALING_FACTOR: &str = "text-scaling-factor";

/// The point size of GTK's own interface font, which a scaling factor multiplies.
const GTK_FONT_POINTS: f64 = 11.;

/// One key's value, as the portal sends it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Setting {
    Number(u32),
    Factor(f64),
}

impl From<Setting> for OwnedValue {
    fn from(setting: Setting) -> Self {
        match setting {
            Setting::Number(number) => Self::from(number),
            Setting::Factor(factor) => Self::from(factor),
        }
    }
}

/// GTK's text scaling for a text size, chosen so its interface font lands on a whole point.
pub(crate) fn text_scaling_factor(size: TextSize) -> f64 {
    let scale = f64::from(size.px()) / f64::from(TextSize::DEFAULT.px());
    (GTK_FONT_POINTS * scale).round() / GTK_FONT_POINTS
}

impl Appearance {
    fn values(self) -> [(&'static str, &'static str, Setting); 3] {
        [
            (APPEARANCE, COLOR_SCHEME, Setting::Number(self.scheme)),
            (APPEARANCE, CONTRAST, Setting::Number(self.contrast)),
            (
                DESKTOP_INTERFACE,
                TEXT_SCALING_FACTOR,
                Setting::Factor(text_scaling_factor(self.text_size)),
            ),
        ]
    }

    pub(crate) fn changes_since(
        self,
        previous: Self,
    ) -> impl Iterator<Item = (&'static str, &'static str, Setting)> {
        self.values()
            .into_iter()
            .filter(move |value| !previous.values().contains(value))
    }
}

/// Whether `namespace` is asked for by `patterns`, as `ReadAll` takes them:
/// none, or an empty one, asks for every namespace, and one that ends in
/// `.*` for every namespace below it.
fn asked_for(patterns: &[String], namespace: &str) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|pattern| {
            pattern.is_empty()
                || pattern == namespace
                || pattern
                    .strip_suffix('*')
                    .is_some_and(|prefix| prefix.ends_with('.') && namespace.starts_with(prefix))
        })
}

/// Every namespace `patterns` asks for, with its keys and values.
pub(crate) fn read_all(patterns: &[String], current: Appearance) -> HashMap<String, HashMap<String, OwnedValue>> {
    let mut all = HashMap::<String, HashMap<String, OwnedValue>>::new();
    for (namespace, key, value) in current.values() {
        if asked_for(patterns, namespace) {
            all.entry(namespace.to_string())
                .or_default()
                .insert(key.to_string(), OwnedValue::from(value));
        }
    }
    all
}

/// One key's value, or None for a key this backend does not have.
pub(crate) fn read(namespace: &str, key: &str, current: Appearance) -> Option<OwnedValue> {
    current
        .values()
        .into_iter()
        .find_map(|(space, name, value)| (space == namespace && name == key).then(|| OwnedValue::from(value)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: Appearance = Appearance {
        scheme: 1,
        contrast: 0,
        text_size: TextSize::DEFAULT,
    };
    const LIGHT_HIGH: Appearance = Appearance {
        scheme: 2,
        contrast: 1,
        text_size: TextSize::DEFAULT,
    };

    fn sized(px: u8) -> Appearance {
        Appearance {
            text_size: TextSize::new(px).unwrap(),
            ..DARK
        }
    }

    fn patterns(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn every_namespace_is_asked_for_by_none_or_an_empty_pattern() {
        assert!(asked_for(&[], APPEARANCE));
        assert!(asked_for(&patterns(&["org.gnome.desktop.interface", ""]), APPEARANCE));
    }

    #[test]
    fn a_namespace_is_asked_for_by_name_or_by_a_trailing_glob() {
        assert!(asked_for(&patterns(&[APPEARANCE]), APPEARANCE));
        assert!(asked_for(&patterns(&["org.freedesktop.*"]), APPEARANCE));
        assert!(asked_for(&patterns(&["org.*"]), APPEARANCE));
        assert!(!asked_for(&patterns(&["org.gnome.*"]), APPEARANCE));
        assert!(!asked_for(&patterns(&["org.freedesktop.appear*"]), APPEARANCE));
        assert!(!asked_for(&patterns(&["org.freedesktop.appearance.*"]), APPEARANCE));
        assert!(!asked_for(&patterns(&["org.freedesktop"]), APPEARANCE));
    }

    #[test]
    fn read_all_gives_each_namespace_its_own_keys() {
        let all = read_all(&[], DARK);
        assert_eq!(all.len(), 2);
        assert_eq!(all[APPEARANCE].len(), 2);
        assert_eq!(all[DESKTOP_INTERFACE].len(), 1);
        assert_eq!(u32::try_from(&all[APPEARANCE][COLOR_SCHEME]).unwrap(), 1);
        assert_eq!(
            u32::try_from(&read_all(&patterns(&["org.freedesktop.*"]), LIGHT_HIGH)[APPEARANCE][COLOR_SCHEME]).unwrap(),
            2
        );
        let interface = read_all(&patterns(&[DESKTOP_INTERFACE]), sized(18));
        assert_eq!(interface.len(), 1);
        assert_eq!(
            f64::try_from(&interface[DESKTOP_INTERFACE][TEXT_SCALING_FACTOR]).unwrap(),
            text_scaling_factor(TextSize::new(18).unwrap())
        );
        assert!(read_all(&patterns(&["org.gnome.desktop.wm.*"]), DARK).is_empty());
    }

    #[test]
    fn the_scaling_factor_is_one_at_the_default_and_keeps_gtks_font_on_a_whole_point() {
        assert_eq!(text_scaling_factor(TextSize::DEFAULT), 1.);
        let mut previous = 0.;
        for size in TextSize::STOPS {
            let factor = text_scaling_factor(size);
            let points = factor * GTK_FONT_POINTS;
            assert!((points - points.round()).abs() < 1e-9, "{size}");
            assert!(factor > previous, "{size}");
            let exact = f64::from(size.px()) / 13.;
            assert!((factor - exact).abs() <= 0.5 / GTK_FONT_POINTS, "{size}");
            previous = factor;
        }
    }

    #[test]
    fn only_the_text_size_key_changes_when_the_text_size_does() {
        let changes = sized(16).changes_since(DARK).collect::<Vec<_>>();
        assert_eq!(
            changes,
            [(
                DESKTOP_INTERFACE,
                TEXT_SCALING_FACTOR,
                Setting::Factor(text_scaling_factor(TextSize::new(16).unwrap()))
            )]
        );
        assert_eq!(DARK.changes_since(DARK).count(), 0);
        assert_eq!(LIGHT_HIGH.changes_since(DARK).count(), 2);
    }

    #[test]
    fn read_gives_the_scheme_and_contrast_only_in_the_appearance_namespace() {
        assert_eq!(
            u32::try_from(read(APPEARANCE, COLOR_SCHEME, LIGHT_HIGH).unwrap()).unwrap(),
            2
        );
        assert_eq!(
            u32::try_from(read(APPEARANCE, CONTRAST, LIGHT_HIGH).unwrap()).unwrap(),
            1
        );
        assert!(read(APPEARANCE, "something-else", DARK).is_none());
        assert!(read(DESKTOP_INTERFACE, COLOR_SCHEME, LIGHT_HIGH).is_none());
        assert!(read(APPEARANCE, TEXT_SCALING_FACTOR, LIGHT_HIGH).is_none());
        assert_eq!(
            f64::try_from(read(DESKTOP_INTERFACE, TEXT_SCALING_FACTOR, LIGHT_HIGH).unwrap()).unwrap(),
            1.
        );
    }
}
