//! What the backend's `org.freedesktop.impl.portal.Settings` answers: the
//! appearance namespace and its one key, `color-scheme`.

use std::collections::HashMap;
use zvariant::OwnedValue;

pub(crate) const APPEARANCE: &str = "org.freedesktop.appearance";
pub(crate) const COLOR_SCHEME: &str = "color-scheme";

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
pub(crate) fn read_all(patterns: &[String], scheme: u32) -> HashMap<String, HashMap<String, OwnedValue>> {
    let mut all = HashMap::new();
    if asked_for(patterns, APPEARANCE) {
        all.insert(
            APPEARANCE.to_string(),
            HashMap::from([(COLOR_SCHEME.to_string(), OwnedValue::from(scheme))]),
        );
    }
    all
}

/// One key's value, or None for a key this backend does not have.
pub(crate) fn read(namespace: &str, key: &str, scheme: u32) -> Option<OwnedValue> {
    (namespace == APPEARANCE && key == COLOR_SCHEME).then(|| OwnedValue::from(scheme))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let all = read_all(&[], 1);
        assert_eq!(all.len(), 1);
        assert_eq!(u32::try_from(&all[APPEARANCE][COLOR_SCHEME]).unwrap(), 1);
        assert_eq!(
            u32::try_from(&read_all(&patterns(&["org.freedesktop.*"]), 2)[APPEARANCE][COLOR_SCHEME]).unwrap(),
            2
        );
        assert!(read_all(&patterns(&["org.gnome.desktop.interface"]), 1).is_empty());
    }

    #[test]
    fn read_gives_the_colour_scheme_and_nothing_else() {
        assert_eq!(u32::try_from(read(APPEARANCE, COLOR_SCHEME, 2).unwrap()).unwrap(), 2);
        assert!(read(APPEARANCE, "contrast", 2).is_none());
        assert!(read("org.gnome.desktop.interface", COLOR_SCHEME, 2).is_none());
    }
}
