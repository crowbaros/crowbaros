// SPDX-License-Identifier: MIT

use crowbar_theme::typography::{Family, Font, FontEdits, Interface, Monospace, Pairing, Typography, Weight};

#[test]
fn each_pairing_keeps_the_weights_and_falls_back_only_for_the_missing_face() {
    let mut fonts = Typography::default();
    fonts.interface.weight = Weight::Bold;
    fonts.monospace.weight = Weight::Semibold;
    for (pair, ui, mono) in [
        (Pairing::Crowbar, "Manrope", "IBM Plex Mono"),
        (Pairing::Modern, "Inter", "JetBrains Mono"),
        (Pairing::Industrial, "IBM Plex Sans", "IBM Plex Mono"),
        (Pairing::Geometric, "Space Grotesk", "Space Mono"),
        (Pairing::Traditional, "Source Sans 3", "Source Code Pro"),
    ] {
        FontEdits {
            pairing: Some(pair),
            ..Default::default()
        }
        .apply(&mut fonts);
        assert_eq!(
            (fonts.interface.family.name(), fonts.monospace.family.name()),
            (ui, mono)
        );
        assert_eq!(
            (fonts.interface.weight, fonts.monospace.weight),
            (Weight::Bold, Weight::Semibold)
        );
        assert_eq!(fonts.pairing(), Some(pair));
        assert_eq!(fonts.shown(|_| true), fonts);
        let one = fonts.shown(|family| family == mono);
        assert_eq!(one.interface.family, Interface::Manrope);
        assert_eq!(one.interface.weight, Weight::Bold);
        assert_eq!(one.monospace, fonts.monospace);
        let other = fonts.shown(|family| family == ui);
        assert_eq!(other.monospace.family, Monospace::IbmPlexMono);
        assert_eq!(other.monospace.weight, Weight::Semibold);
        assert_eq!(other.interface, fonts.interface);
    }
}

#[test]
fn a_family_named_beside_a_pairing_wins_and_other_choices_stay() {
    let mut fonts = Typography::default();
    fonts.monospace.weight = Weight::Bold;
    FontEdits {
        pairing: Some(Pairing::Modern),
        monospace_family: Some(Monospace::SpaceMono),
        interface_weight: Some(Weight::Semibold),
        ..Default::default()
    }
    .apply(&mut fonts);
    assert_eq!(
        (fonts.interface.family, fonts.interface.weight),
        (Interface::Inter, Weight::Semibold)
    );
    assert_eq!(
        (fonts.monospace.family, fonts.monospace.weight),
        (Monospace::SpaceMono, Weight::Bold)
    );
    assert_eq!(fonts.pairing(), None);
    let before = fonts;
    FontEdits::default().apply(&mut fonts);
    assert_eq!(fonts, before);
}

#[test]
fn every_family_is_saved_by_its_name_and_chosen_by_its_slug() {
    fn check<F: Family + std::fmt::Debug + serde::Serialize + serde::de::DeserializeOwned>() {
        for &family in F::ALL {
            let font = Font {
                family,
                weight: Weight::Bold,
            };
            let saved = serde_json::to_value(font).unwrap();
            assert_eq!(saved, serde_json::json!({"family": family.name(), "weight": "bold"}));
            assert_eq!(serde_json::from_value::<Font<F>>(saved).unwrap(), font);
            let slug = serde_json::to_value(family).unwrap();
            assert_ne!(slug, family.name());
            assert_eq!(serde_json::from_value::<F>(slug).unwrap(), family);
        }
        let unknown = serde_json::json!({"family": "Gone", "weight": "semibold"});
        let font: Font<F> = serde_json::from_value(unknown).unwrap();
        assert_eq!((font.family, font.weight), (F::default(), Weight::Semibold));
    }
    check::<Interface>();
    check::<Monospace>();
}
