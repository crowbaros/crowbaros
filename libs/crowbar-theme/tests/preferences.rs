// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ActiveTheme, ThemeStore, builtin,
    cursor::{Cursor, CursorEdits, Family, Size},
    icons::{AppIcons, FolderColor, IconEdits, IconStyle, PackName, Treatment},
    preferences::{AppearancePreferences, PreferenceEdits},
    style::Style,
    typography::{FontName, TextSize},
};
use serde_json::json;

fn chosen() -> AppearancePreferences {
    let edits: PreferenceEdits = serde_json::from_value(json!({
        "visuals": {"style": "soft", "density": "compact"},
        "typography": {"interface": "Inter", "monospace": "JetBrainsMono Nerd Font"},
        "icons": {"treatment": "solid", "folder": "rose", "apps": "Papirus-Dark"},
        "cursor": {"family": "duotone", "size": 32},
        "text_size": 18,
        "reduced_motion": false,
    }))
    .unwrap();
    let mut choices = AppearancePreferences::default();
    edits.apply(&mut choices);
    choices
}

#[test]
fn an_edit_changes_only_what_it_names_and_refuses_what_it_does_not_know() {
    let choices = chosen();
    assert_eq!(choices.visuals.style, Style::Soft);
    assert_eq!(choices.typography.interface, FontName::new("Inter").unwrap());
    assert_eq!(choices.icons.apps.pack(), PackName::new("Papirus-Dark").ok());
    assert_eq!(choices.text_size.px(), 18);
    assert!(!choices.reduced_motion);
    for (edits, expected) in [
        (
            PreferenceEdits {
                icons: IconEdits {
                    folder: Some(FolderColor::Teal),
                    apps: Some(AppIcons::Own),
                    treatment: None,
                },
                ..Default::default()
            },
            AppearancePreferences {
                icons: IconStyle {
                    treatment: Treatment::Solid,
                    folder: FolderColor::Teal,
                    apps: AppIcons::Own,
                },
                ..choices
            },
        ),
        (
            PreferenceEdits {
                cursor: CursorEdits {
                    family: Some(Family::Outline),
                    size: None,
                },
                ..Default::default()
            },
            AppearancePreferences {
                cursor: Cursor {
                    family: Family::Outline,
                    size: 32.try_into().unwrap(),
                },
                ..choices
            },
        ),
        (PreferenceEdits::default(), choices),
    ] {
        let mut next = choices;
        edits.apply(&mut next);
        assert_eq!(next, expected);
        assert_eq!(edits.is_empty(), expected == choices);
        let wire = serde_json::to_value(edits).unwrap();
        assert_eq!(wire == json!({}), edits.is_empty());
        assert_eq!(serde_json::from_value::<PreferenceEdits>(wire).unwrap(), edits);
    }
    for refused in [
        json!({"studio": true}),
        json!({"high_contrast": true}),
        json!({"text_size": 17}),
        json!({"text_size": null}),
        json!({"reduced_motion": null}),
        json!({"typography": {"lock_interface": true}}),
        json!({"typography": {"interface": null}}),
        json!({"typography": {"monospace": "Mono\ninclude=/etc/passwd"}}),
        json!({"icons": {"apps": "../../etc"}}),
        json!({"icons": {"lock": true}}),
        json!({"icons": {"folder": "orange"}}),
        json!({"cursor": {"lock_size": true}}),
        json!({"cursor": {"size": 25}}),
        json!({"visuals": {"effects": "minimal"}}),
    ] {
        assert!(
            serde_json::from_value::<PreferenceEdits>(refused.clone()).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn only_supported_logical_cursor_sizes_cross_the_boundary() {
    for pixels in 0..=u8::MAX {
        let known = Size::ALL.iter().any(|size| size.pixels() == pixels);
        assert_eq!(Size::try_from(pixels).is_ok(), known);
        assert_eq!(
            serde_json::from_value::<Cursor>(json!({"family": "solid", "size": pixels})).is_ok(),
            known
        );
    }
    assert_eq!(Cursor::default().size.pixels(), 24);
}

#[test]
fn choices_hold_across_themes_trials_and_restarts_until_recovery() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"));
    let choices = chosen();
    let mut lock = store.lock_appearance().unwrap();
    assert!(lock.save_preferences(|saved| *saved = choices).unwrap());
    drop(lock);
    for id in ["nord", "nullkeel-light", "high-contrast-dark"] {
        let active = store.apply_theme(id, None).unwrap();
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.preferences(), &choices);
        assert_eq!(active.generation, saved.revision());
        let mut trial = ActiveTheme::from_theme(&builtin::warm_paper(), None);
        assert_eq!(trial.visuals, Default::default());
        trial.follow_saved(&active);
        assert!(trial.valid_preview());
        assert_eq!(trial.colors, builtin::warm_paper().colors);
        let shown = (
            trial.visuals,
            trial.typography,
            trial.icons,
            trial.cursor,
            trial.text_size,
        );
        let expected = (
            choices.visuals,
            choices.typography,
            choices.icons,
            choices.cursor,
            choices.text_size,
        );
        assert_eq!(shown, expected);
        let wire = serde_json::to_vec(&trial).unwrap();
        assert_eq!(serde_json::from_slice::<ActiveTheme>(&wire).unwrap(), trial);
    }
    store.reset_appearance(false).unwrap();
    assert_eq!(
        store.display_appearance().unwrap().preferences(),
        &AppearancePreferences {
            reduced_motion: false,
            ..Default::default()
        }
    );
}

#[test]
fn a_preview_cannot_carry_a_path_unreadable_ink_or_a_contrast_it_does_not_have() {
    use crowbar_theme::accessibility::ContrastMode;
    let good = ActiveTheme::from_theme(&builtin::nord(), None);
    assert!(good.valid_preview());
    let high = ActiveTheme::from_theme(&builtin::high_contrast_light(), None);
    assert!(high.valid_preview() && high.contrast == ContrastMode::High);
    let mut dim = builtin::nord();
    dim.colors.text = dim.colors.canvas;
    let repaired = ActiveTheme::from_theme(&dim, None);
    assert!(repaired.valid_preview() && repaired.contrast == ContrastMode::Adjusted);
    for edit in [
        (|active: &mut ActiveTheme| active.background_path = Some("/private/file.png".into())) as fn(&mut ActiveTheme),
        |active| active.colors.text = active.colors.canvas,
        |active| active.contrast = ContrastMode::High,
        |active| active.theme_id = "../nord".into(),
        |active| active.theme_name = String::new(),
        |active| active.background = Some("../sky.png".into()),
        |active| active.background_revision = Some("short".into()),
        |active| active.schema_version = 2,
    ] {
        let mut bad = good.clone();
        edit(&mut bad);
        assert!(!bad.valid_preview());
    }
    let mut hidden = high;
    hidden.contrast = ContrastMode::Standard;
    assert!(!hidden.valid_preview());
}

#[test]
fn defaults_are_left_out_of_what_is_sent() {
    let active = serde_json::to_value(ActiveTheme::fallback()).unwrap();
    for key in ["text_size", "visuals", "typography", "icons", "cursor", "studio"] {
        assert!(active.get(key).is_none(), "{key}");
    }
    let mut sized = ActiveTheme::fallback();
    sized.text_size = TextSize::new(16).unwrap();
    let json = serde_json::to_value(&sized).unwrap();
    assert_eq!(json["text_size"], 16);
    assert_eq!(serde_json::from_value::<ActiveTheme>(json).unwrap(), sized);
}

#[test]
fn the_difference_between_two_sets_of_preferences_is_what_turns_one_into_the_other() {
    let sets = [AppearancePreferences::default(), chosen()];
    for saved in sets {
        for wanted in sets {
            let edits = PreferenceEdits::between(&saved, &wanted);
            assert_eq!(edits.is_empty(), saved == wanted);
            let mut next = saved;
            edits.apply(&mut next);
            assert_eq!(next, wanted);
        }
    }
}
