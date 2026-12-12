// SPDX-License-Identifier: MIT

#![cfg(feature = "validation")]

use crowbar_theme::{Appearance, review, validation};
use std::path::Path;

#[test]
fn afterglow_resolves_offline_and_passes_the_desktop_scenes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/afterglow");
    let family = validation::resolve_bundle(&root, &validation::LocalCatalog::new()).unwrap();
    assert_eq!(family.report.id, "afterglow");
    assert_eq!(family.report.default_variant, "dark");
    assert!(family.report.warnings.is_empty(), "{:?}", family.report.warnings);
    let artwork = ["last-light", "dry-river", "fold", "salt", "vesper"];
    assert_eq!(family.wallpapers.len(), artwork.len());
    for id in artwork {
        assert!(family.wallpapers.contains_key(id), "{id}");
    }
    assert_eq!(family.variants.len(), 2);
    assert!(family.report.export_restrictions.is_empty());
    assert_eq!(family.flatten(&artwork).unwrap().wallpapers.len(), artwork.len());
    for (name, appearance, default) in [
        ("dark", Appearance::Dark, "last-light"),
        ("daylight", Appearance::Light, "salt"),
    ] {
        let variant = &family.variants[name];
        assert_eq!(variant.appearance, appearance);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(default));
        assert_eq!(variant.wallpapers.len(), family.wallpapers.len());
        for pair in review::checks(&variant.colors) {
            assert!(pair.passes(), "{name} · {pair}");
        }
    }
}
