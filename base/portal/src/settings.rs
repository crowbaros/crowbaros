//! Appearance keys for `org.freedesktop.impl.portal.Settings`.

use crate::appearance::Appearance;
use std::collections::HashMap;
use zvariant::OwnedValue;

pub(crate) const APPEARANCE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME: &str = "color-scheme";
const CONTRAST: &str = "contrast";

impl Appearance {
    fn values(self) -> [(&'static str, u32); 2] {
        [(COLOR_SCHEME, self.scheme), (CONTRAST, self.contrast)]
    }

    pub(crate) fn changes_since(self, previous: Self) -> impl Iterator<Item = (&'static str, u32)> {
        self.values()
            .into_iter()
            .filter(move |pair| !previous.values().contains(pair))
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
    let mut all = HashMap::new();
    if asked_for(patterns, APPEARANCE) {
        all.insert(
            APPEARANCE.to_string(),
            HashMap::from(
                current
                    .values()
                    .map(|(key, value)| (key.to_string(), OwnedValue::from(value))),
            ),
        );
    }
    all
}

/// One key's value, or None for a key this backend does not have.
pub(crate) fn read(namespace: &str, key: &str, current: Appearance) -> Option<OwnedValue> {
    if namespace != APPEARANCE {
        return None;
    }
    current
        .values()
        .into_iter()
        .find_map(|(name, value)| (name == key).then(|| OwnedValue::from(value)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: Appearance = Appearance { scheme: 1, contrast: 0 };
    const LIGHT_HIGH: Appearance = Appearance { scheme: 2, contrast: 1 };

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
    fn read_all_gives_the_colour_scheme_for_the_appearance_namespace_alone() {
        let all = read_all(&[], DARK);
        assert_eq!(all.len(), 1);
        assert_eq!(u32::try_from(&all[APPEARANCE][COLOR_SCHEME]).unwrap(), 1);
        assert_eq!(
            u32::try_from(&read_all(&patterns(&["org.freedesktop.*"]), LIGHT_HIGH)[APPEARANCE][COLOR_SCHEME]).unwrap(),
            2
        );
        assert!(read_all(&patterns(&["org.gnome.desktop.interface"]), DARK).is_empty());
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
        assert!(read("org.gnome.desktop.interface", COLOR_SCHEME, LIGHT_HIGH).is_none());
    }
}
