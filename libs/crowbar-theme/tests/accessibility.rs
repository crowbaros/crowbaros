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

#[test]
fn saving_high_contrast_keeps_the_design_and_adjustments_through_switches_and_recovery() {
    use crowbar_theme::{
        accessibility::ContrastMode,
        personalization::Source,
        store::{AppearanceField, WallpaperEdit},
        style::{Border, Effects, Opacity, Style, StyleSettings},
    };

    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let theme = store
        .save_custom_theme("Aurora", builtin::nord().colors, Appearance::Dark, &[])
        .unwrap();
    store.apply_theme(&theme.id, None, Some(false)).unwrap();
    let mut edit = store.lock_appearance().unwrap();
    let original = edit.current().clone();
    let mut draft = original.personalization().draft();
    let locked = "#ff8c42".parse().unwrap();
    draft.values.locked_accent = Some(locked);
    draft.values.visuals = StyleSettings {
        style: Style::Glass,
        opacity: Opacity::Glass,
        frame_border: Border::None,
        effects: Effects::Full,
        ..Default::default()
    };
    edit.stage_personalization(&original, &draft).unwrap();
    let mut prefs = original.preferences();
    prefs.reduced_motion = false;
    edit.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let normal = edit.current().active_without_path();
    prefs.high_contrast = true;
    edit.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let high = edit.current().active_without_path();
    assert!(edit.current().matches_theme(&theme));
    assert_eq!(high.contrast, ContrastMode::High);
    assert_eq!(high.colors.canvas, 0);
    assert_eq!(high.colors.text, 0xffffff);
    assert_eq!(high.visuals, normal.visuals);
    assert_eq!(edit.current().accent().choice, locked);
    assert_eq!(edit.current().accent().source, Source::Accessibility);
    assert_eq!(edit.current().accent().value.rgb(), high.colors.accent);
    for translucent in [false, true] {
        let style = high.contrast.surface_style(high.visuals, translucent);
        assert_eq!((style.opacity.value, style.opacity.choice), (100, 90));
        assert_eq!(style.opacity.source, Source::Accessibility);
        assert_eq!((style.frame_border, style.shadow), (2, 0));
    }
    let undo = edit.prepare_undo(3).unwrap();
    assert_eq!(undo.fields(), [AppearanceField::HighContrast]);
    edit.apply_history(undo).unwrap();
    assert!(!edit.current().preferences().high_contrast);
    assert_eq!(edit.current().effective_colors(), normal.colors);
    let restore = edit.prepare_restore(3).unwrap();
    edit.apply_history(restore).unwrap();
    assert_eq!(edit.current().effective_colors(), high.colors);
    assert!(
        edit.prepare_undo(4)
            .unwrap()
            .conflicts()
            .contains(&AppearanceField::HighContrast)
    );
    drop(edit);

    let paper = store.apply_theme("warm-paper", None, Some(false)).unwrap();
    assert_eq!(paper.colors.canvas, 0xffffff);
    assert_eq!(paper.colors.text, 0);
    let neutral = store.apply_theme("warm-paper", None, Some(true)).unwrap();
    assert_eq!(neutral.colors.canvas, 0);
    assert_eq!(neutral.colors.accent, neutral.colors.text);
    store.reset_appearance(false).unwrap();
    let reset = store.display_appearance().unwrap();
    assert!(reset.preferences().high_contrast);
    assert!(!reset.preferences().reduced_motion);
    assert_eq!(reset.active_without_path().contrast, ContrastMode::High);
    assert_eq!(reset.colors(), &builtin::nullkeel_dark().colors);
    assert_eq!(store.get_theme(&theme.id).unwrap().colors, theme.colors);
}

#[test]
fn a_theme_or_app_request_cannot_reenable_motion_or_replace_high_contrast_ink() {
    use crowbar_theme::{
        personalization::{Field, Source},
        preferences::AppearancePreferences,
    };

    let mut prefs = AppearancePreferences::default();
    let mut motion = Field {
        app: Some(true),
        profile: Some(true),
        author: Some(true),
        ..Default::default()
    };
    let mut ink = Field {
        app: Some("#ffc370".parse().unwrap()),
        profile: Some("#b9caff".parse().unwrap()),
        author: Some("#ffbbbb".parse().unwrap()),
        ..Default::default()
    };
    for source in [Source::App, Source::Profile, Source::Author] {
        for high in [false, true] {
            for reduced in [true, false] {
                prefs.high_contrast = high;
                prefs.reduced_motion = reduced;
                let value = prefs.motion(motion.clone());
                assert_eq!(value.value, !(reduced || high));
                assert_eq!(value.choice_source, source);
                assert!(value.choice);
                let shown = prefs.display_colors(Appearance::Dark, &builtin::nord().colors, ink.clone());
                assert_eq!(shown.accent.choice_source, source);
                if high {
                    assert_eq!(shown.accent.source, Source::Accessibility);
                    assert_ne!(shown.accent.value, shown.accent.choice);
                    assert_eq!(shown.accent.value.rgb(), shown.colors.accent);
                } else {
                    assert_eq!(shown.accent.value, shown.accent.choice);
                }
            }
        }
        if source == Source::App {
            motion.app = None;
            ink.app = None;
        } else {
            motion.profile = None;
            ink.profile = None;
        }
    }
}

#[test]
fn high_contrast_has_readable_selections_and_boundaries_in_every_tone() {
    use crowbar_theme::{accessibility::ContrastMode, preferences::AppearancePreferences};

    for studio in [false, true] {
        let prefs = AppearancePreferences {
            studio,
            high_contrast: true,
            ..Default::default()
        };
        for tone in Appearance::ALL {
            let view = prefs.display_colors(tone, &builtin::nord().colors, Default::default());
            let c = view.colors;
            assert_eq!(view.contrast, ContrastMode::High);
            readable(&c);
            for ground in [c.canvas, c.surface, c.surface_elevated] {
                for row in [ground, review::selection(&c, ground)] {
                    for ink in [c.text, c.muted, c.focus] {
                        assert!(contrast_ratio(ink, row) >= 7., "{ink:06x} on {row:06x}");
                    }
                    assert!(contrast_ratio(c.line, row) >= 3.);
                }
            }
            for pair in review::checks(&c) {
                assert!(pair.passes(), "{pair}");
            }
        }
    }
}

#[test]
fn a_dim_focus_on_a_selected_row_can_be_repaired_without_replacing_the_private_design() {
    use crowbar_theme::{accessibility::ContrastMode, preferences::AppearancePreferences};
    let mut colors = builtin::nullkeel_dark().colors;
    colors.canvas = 0x130d10;
    colors.focus = 0x939393;
    let bg = colors.surface_elevated;
    assert!(contrast_ratio(colors.focus, bg) >= 4.5);
    assert!(contrast_ratio(colors.focus, review::selection(&colors, bg)) < 4.5);
    let live = AppearancePreferences::default().display_colors(Appearance::Dark, &colors, Default::default());
    assert_eq!(live.contrast, ContrastMode::Adjusted);
    assert_eq!(live.colors.canvas, colors.canvas);
    assert_ne!(live.colors.focus, colors.focus);
    for bg in [colors.canvas, colors.surface, colors.surface_elevated] {
        assert!(contrast_ratio(live.colors.focus, review::selection(&live.colors, bg)) >= 4.5);
    }
    colors.focus = live.colors.focus;
    assert_eq!(live.colors, colors);
}

#[test]
fn a_protected_value_outranks_high_contrast_and_keeps_the_lower_choice() {
    use crowbar_theme::{
        personalization::{Field, Source},
        preferences::AppearancePreferences,
    };
    let prefs = AppearancePreferences {
        high_contrast: true,
        studio: true,
        ..Default::default()
    };
    let accent = Field {
        protected: Some("#ffeeaa".parse().unwrap()),
        locked: Some("#91d2ff".parse().unwrap()),
        ..Default::default()
    };
    let displayed = prefs.display_colors(Appearance::Light, &builtin::nord().colors, accent);
    assert_eq!(displayed.accent.choice_source, Source::Locked);
    assert_eq!(displayed.accent.source, Source::Protected);
    assert_eq!(displayed.colors.accent, 0xffeeaa);
    assert_eq!(displayed.accent.choice.rgb(), 0x91d2ff);
    readable(&displayed.colors);
    let motion = prefs.motion(Field {
        protected: Some(false),
        app: Some(true),
        ..Default::default()
    });
    assert_eq!(motion.source, Source::Protected);
    assert!(!motion.value && motion.choice);
}

#[test]
fn an_unreadable_palette_uses_same_tone_defaults_without_losing_the_author_or_locked_accent() {
    use crowbar_theme::{
        accessibility::ContrastMode,
        personalization::{Field, Source},
        preferences::AppearancePreferences,
    };

    let prefs = AppearancePreferences::default();
    for palette in [builtin::nullkeel_dark(), builtin::nullkeel_light()] {
        let tone = palette.appearance;
        let fill = if tone.is_dark() { 0 } else { 0xffffff };
        let solid = |fill| ThemeColors {
            details: crowbar_theme::details::Details::LINKED,
            canvas: fill,
            surface: fill,
            surface_elevated: fill,
            text: fill,
            muted: fill,
            line: fill,
            accent: fill,
            on_accent: fill,
            focus: fill,
            danger: fill,
            warning: fill,
            success: fill,
            ansi: [fill; 16],
        };
        let source = solid(fill);
        let live = prefs.display_colors(tone, &source, Field::default());
        assert_eq!(live.contrast, ContrastMode::Adjusted);
        assert_eq!(live.colors, palette.colors);
        readable(&live.colors);
        assert!(contrast_ratio(live.colors.text, live.colors.canvas) >= 7.);
        assert_eq!(live.accent.choice_source, Source::Author);
        assert_eq!(live.accent.choice.rgb(), fill);
        assert_eq!(live.accent.source, Source::Accessibility);
        assert_eq!(live.accent.value.rgb(), live.colors.accent);

        let locked = if tone.is_dark() { "#ffbf55" } else { "#6a083a" }.parse().unwrap();
        let custom = prefs.display_colors(
            tone,
            &source,
            Field {
                locked: Some(locked),
                ..Default::default()
            },
        );
        assert_eq!(custom.colors.canvas, palette.colors.canvas);
        assert_eq!(custom.accent.choice_source, Source::Locked);
        assert_eq!(custom.colors.accent, locked.rgb());
        readable(&custom.colors);
        assert_eq!(custom.accent.source, Source::Locked);
        let opposite = prefs.display_colors(
            tone,
            &solid(0xffffff - fill),
            Field {
                locked: Some(locked),
                ..Default::default()
            },
        );
        assert_eq!(opposite, custom);
    }
}
