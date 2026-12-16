// SPDX-License-Identifier: MIT
use crowbar_theme::{
    Appearance,
    extract::{Study, dominant_colors, palette_from_accent},
    rgb_to_hsl,
};

#[test]
fn four_offline_studies_keep_the_source_hue_or_explore_its_tone() {
    let pixels = [78, 140, 169, 255, 232, 112, 46, 156, 0, 0, 0, 0];
    let choices = dominant_colors(&pixels).unwrap();
    assert_eq!(choices, [0x4e8ca9, 0xe8702e]);
    for variant in Appearance::ALL {
        for accent in choices.iter().copied().chain([0, 0xffffff, 0xff0000]) {
            let studies = Study::ALL.map(|s| s.palette(accent, variant));
            let [natural, muted, vivid, monochrome] = &studies;
            assert_eq!(natural, &palette_from_accent(accent, variant));
            for (i, palette) in studies.iter().enumerate() {
                assert!(!studies[..i].contains(palette));
                assert_eq!(palette, &Study::ALL[i].palette(accent, variant));
            }
            if choices.contains(&accent) {
                let (h, s, _) = rgb_to_hsl(natural.accent);
                assert!(rgb_to_hsl(muted.accent).1 < s);
                assert!(rgb_to_hsl(vivid.accent).1 > s);
                assert!((rgb_to_hsl(vivid.accent).0 - h).abs() < 3.);
            }
            assert!(monochrome.ansi.iter().all(|&color| rgb_to_hsl(color).1 == 0.));
            assert_ne!(monochrome.danger, monochrome.success);
        }
        assert_ne!(
            Study::Monochrome.palette(0, variant).accent,
            Study::Monochrome.palette(0xffffff, variant).accent
        );
    }
}
