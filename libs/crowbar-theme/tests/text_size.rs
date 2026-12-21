// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ThemeStore,
    preferences::AppearancePreferences,
    store::{AppearanceField, WallpaperEdit},
    typography::{Font, Interface, TextSize, Weight},
};
use proptest::prelude::*;

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

fn stop() -> impl Strategy<Value = TextSize> {
    proptest::sample::select(TextSize::STOPS.to_vec())
}

fn set(store: &ThemeStore, size: TextSize) -> std::io::Result<()> {
    let mut writer = store.lock_appearance()?;
    let prefs = AppearancePreferences {
        text_size: size,
        ..writer.current().preferences()
    };
    writer.commit(&prefs, None, WallpaperEdit::Keep)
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

#[test]
fn text_size_survives_a_theme_change_until_recovery_restores_the_default() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let large = TextSize::new(18).unwrap();
    set(&store, large).unwrap();
    assert_eq!(store.load_active().text_size, large);

    let mut writer = store.lock_appearance().unwrap();
    let (active, prefs) = store.prepare_selection("nord", None, None, None).unwrap();
    assert_eq!(active.text_size, large);
    writer.commit(&prefs, Some(active), WallpaperEdit::Keep).unwrap();
    drop(writer);
    let saved = store.display_appearance().unwrap();
    assert_eq!(saved.theme_id(), "nord");
    assert_eq!(saved.preferences().text_size, large);
    assert_eq!(saved.active(&store).text_size, large);

    let mut writer = store.lock_appearance().unwrap();
    writer
        .commit_builtin(
            &AppearancePreferences {
                text_size: large,
                ..Default::default()
            },
            WallpaperEdit::Restore,
        )
        .unwrap();
    drop(writer);
    assert_eq!(store.load_active().text_size, large);

    store.reset_appearance(false).unwrap();
    assert_eq!(store.load_active().text_size, TextSize::DEFAULT);
    let history = store.appearance_history().unwrap();
    assert!(history[0].fields.contains(&AppearanceField::TextSize));
    assert_eq!(history[0].before.text_size, large);
}

#[test]
fn history_names_a_text_size_change_and_undo_restores_the_earlier_size() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let [small, large] = [11, 20].map(|px| TextSize::new(px).unwrap());
    set(&store, small).unwrap();
    set(&store, large).unwrap();
    let history = store.appearance_history().unwrap();
    assert_eq!(history[0].fields, [AppearanceField::TextSize]);
    assert_eq!(history[0].before.text_size, small);
    assert_eq!(history[0].after.text_size, large);
    assert_eq!(AppearanceField::TextSize.label(), "text size");
    assert_eq!(
        serde_json::to_value(AppearanceField::TextSize).unwrap(),
        serde_json::json!("text-size")
    );

    let mut writer = store.lock_appearance().unwrap();
    let earlier = writer.prepare_undo(1).unwrap();
    assert_eq!(earlier.conflicts(), [AppearanceField::TextSize]);
    let undo = writer.prepare_undo(2).unwrap();
    assert_eq!(undo.fields(), [AppearanceField::TextSize]);
    assert!(undo.conflicts().is_empty());
    writer.apply_history(undo).unwrap();
    assert_eq!(writer.current().preferences().text_size, small);
    drop(writer);
    assert_eq!(store.load_active().text_size, small);
}

#[test]
fn a_default_text_size_is_left_out_of_what_is_saved_and_sent() {
    let prefs = serde_json::to_value(AppearancePreferences::default()).unwrap();
    assert!(prefs.get("text_size").is_none());
    let active = serde_json::to_value(crowbar_theme::ActiveTheme::fallback()).unwrap();
    assert!(active.get("text_size").is_none());
    let mut sized = crowbar_theme::ActiveTheme::fallback();
    sized.text_size = TextSize::new(16).unwrap();
    let json = serde_json::to_value(&sized).unwrap();
    assert_eq!(json["text_size"], 16);
    assert_eq!(
        serde_json::from_value::<crowbar_theme::ActiveTheme>(json).unwrap(),
        sized
    );
}

#[test]
fn a_font_saved_with_a_size_of_its_own_still_loads_without_it() {
    let expected = Font {
        family: Interface::Inter,
        weight: Weight::Bold,
    };
    for saved in [
        r#"{"family":"inter","size":"large","weight":"bold"}"#,
        r#"{"family":"inter","weight":"bold"}"#,
    ] {
        assert_eq!(serde_json::from_str::<Font<Interface>>(saved).unwrap(), expected);
    }
    assert_eq!(
        serde_json::to_string(&expected).unwrap(),
        r#"{"family":"inter","weight":"bold"}"#
    );
    assert!(serde_json::from_str::<Font<Interface>>(r#"{"family":"inter","weight":"bold","tracking":1}"#).is_err());
}
