// SPDX-License-Identifier: MIT

use crowbar_theme::{Appearance, ThemeColors, ThemeStore, builtin, contrast_ratio, review};

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

fn readable(c: &ThemeColors) {
    for surface in [c.canvas, c.surface, c.surface_elevated] {
        assert!(contrast_ratio(c.line, surface) >= 3.);
        assert!(contrast_ratio(c.accent, surface) >= 3.);
        for ground in [surface, review::selection(c, surface)] {
            for ink in [c.text, c.muted, c.danger, c.warning, c.success] {
                assert!(contrast_ratio(ink, ground) >= 4.5, "{ink:06x} on {ground:06x}");
            }
            assert!(contrast_ratio(c.focus, ground) >= 3.);
        }
    }
    assert!(contrast_ratio(c.on_accent, c.accent) >= 4.5);
}

#[test]
fn a_private_experiment_keeps_its_source_but_cannot_hide_the_controls_to_get_back() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    for (name, tone) in [("Fog", Appearance::Light), ("Midnight", Appearance::Dark)] {
        let mut colors = builtin::nullkeel_dark().colors;
        colors.canvas = 0;
        colors.surface = 0xffffff;
        colors.surface_elevated = 0x777777;
        colors.text = colors.canvas;
        colors.muted = colors.surface;
        colors.line = colors.surface_elevated;
        colors.focus = colors.canvas;
        colors.on_accent = colors.accent;
        let design = store.save_custom_theme(name, colors.clone(), tone, &[]).unwrap();
        let active = store.apply_theme(&design.id, None, None).unwrap();
        let saved = store.display_appearance().unwrap();
        assert!(saved.matches_theme(&design));
        assert_eq!(*saved.colors(), colors);
        assert_eq!(active.colors, saved.effective_colors());
        readable(&active.colors);
        assert_eq!(store.load_active(), active);
        assert_eq!(store.get_theme(&design.id).unwrap().colors, colors);
    }
}

#[test]
fn a_private_muted_label_is_checked_on_the_selected_row_after_compositing() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut colors = builtin::nullkeel_dark().colors;
    colors.muted = 0x939393;
    assert!(contrast_ratio(colors.muted, colors.surface_elevated) >= 4.5);
    assert!(contrast_ratio(colors.muted, review::selection(&colors, colors.surface_elevated)) < 4.5);
    let design = store
        .save_custom_theme("Selected", colors.clone(), Appearance::Dark, &[])
        .unwrap();
    let active = store.apply_theme(&design.id, None, None).unwrap();
    readable(&active.colors);
    assert_ne!(colors.muted, active.colors.muted);
    colors.muted = active.colors.muted;
    assert_eq!(active.colors, colors);
}
