// SPDX-License-Identifier: MIT

use crowbar_theme::typography::TextSize;
use proptest::prelude::*;

fn stop() -> impl Strategy<Value = TextSize> {
    proptest::sample::select(TextSize::STOPS.to_vec())
}

fn same(a: f32, b: f32) -> bool {
    (a - b).abs() < f32::EPSILON
}

proptest! {
    #[test]
    fn a_scaled_size_is_whole_ordered_and_never_smaller_than_the_legible_floor(
        size in stop(),
        other in stop(),
        designed in 8u8..=64,
        larger in 8u8..=64,
    ) {
        let designed = f32::from(designed);
        let scaled = size.scale(designed);
        prop_assert!(same(scaled.fract(), 0.));
        prop_assert!(scaled >= designed.min(9.));
        prop_assert!(same(TextSize::DEFAULT.scale(designed), designed));
        prop_assert!(same(size.scale(13.), f32::from(size.px())));
        prop_assert!(same(size.grow(designed), scaled.max(designed)));
        if size <= other {
            prop_assert!(scaled <= other.scale(designed));
        }
        if designed <= f32::from(larger) {
            prop_assert!(scaled <= size.scale(f32::from(larger)));
        }
    }

    #[test]
    fn only_the_stops_are_text_sizes_and_stepping_walks_them_in_order(px in any::<u8>()) {
        let known = TextSize::STOPS.iter().any(|stop| stop.px() == px);
        prop_assert_eq!(TextSize::new(px).is_some(), known);
        prop_assert_eq!(serde_json::from_str::<TextSize>(&px.to_string()).is_ok(), known);
        prop_assert_eq!(px.to_string().parse::<TextSize>().is_ok(), known);
        if let Some(size) = TextSize::new(px) {
            prop_assert_eq!(serde_json::to_string(&size).unwrap(), px.to_string());
            prop_assert_eq!(size.larger().and_then(TextSize::smaller).unwrap_or(size), size);
            prop_assert_eq!(size.smaller().and_then(TextSize::larger).unwrap_or(size), size);
            prop_assert_eq!(size.larger().is_none(), size == TextSize::STOPS[7]);
            prop_assert_eq!(size.smaller().is_none(), size == TextSize::STOPS[0]);
            prop_assert!((0. ..=1.).contains(&size.fraction()));
        }
    }
}

#[test]
fn the_stops_are_the_documented_sizes_around_a_13_pixel_default() {
    assert_eq!(TextSize::STOPS.map(TextSize::px), [11, 12, 13, 14, 15, 16, 18, 20]);
    assert_eq!(TextSize::default().px(), 13);
    assert_eq!(TextSize::default().to_string(), "13 px");
    assert!(TextSize::STOPS.is_sorted());
}
