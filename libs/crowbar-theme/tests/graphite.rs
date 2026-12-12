// SPDX-License-Identifier: MIT

#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, review,
    validation::{LocalCatalog, resolve_bundle},
};
use std::path::Path;

#[test]
fn graphite_resolves_offline_and_passes_desktop_review() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/graphite");
    let family = resolve_bundle(&path, &LocalCatalog::new()).unwrap();
    assert_eq!(family.report.id, "graphite");
    assert_eq!(family.report.default_variant, "dark");
    assert!(family.report.export_restrictions.is_empty());
    assert!(family.report.warnings.is_empty(), "{:?}", family.report.warnings);
    assert_eq!(family.variants.len(), 2);
    let artwork = ["lightwell", "quarry", "lathe", "fold", "index"];
    assert_eq!(family.wallpapers.len(), artwork.len());
    for (name, appearance, default) in [
        ("dark", Appearance::Dark, "lightwell"),
        ("daylight", Appearance::Light, "quarry"),
    ] {
        let variant = &family.variants[name];
        assert_eq!(variant.appearance, appearance);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(default));
        assert_eq!(variant.wallpapers, artwork);
        for pair in review::checks(&variant.colors) {
            assert!(pair.passes(), "Graphite {name}: {pair}");
        }
    }

    let draft = family.flatten(&artwork).unwrap();
    assert_eq!(
        draft.wallpapers.keys().map(String::as_str).collect::<Vec<_>>(),
        ["fold.webp", "index.webp", "lathe.webp", "lightwell.webp", "quarry.webp"]
    );
}
