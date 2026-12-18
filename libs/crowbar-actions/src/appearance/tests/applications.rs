// SPDX-License-Identifier: MIT

use super::*;
use crowbar_theme::{
    applications::{
        AppChoice, Application,
        Application::{Editor, Foot, Ghostty},
    },
    builtin,
    store::AppSupport,
};
use std::os::unix::fs::{MetadataExt, symlink};

fn edit<const N: usize>(apps: [(Application, AppChoice); N]) -> AppearanceSetArgs {
    AppearanceSetArgs {
        apps: apps.into(),
        ..Default::default()
    }
}

#[test]
fn independent_app_edits_change_only_the_requested_palettes() {
    let fx = Fixture::new("app-palettes");
    let dir = fx.paths.xdg_config_dir();
    for choice in [AppChoice::FollowDesktop, AppChoice::AlwaysLight] {
        let args = edit([(Editor, choice)]);
        set(&fx.paths, &args).unwrap();
        let repeat = set_with_motion(&fx.paths, &args, &NoAnimations).unwrap();
        assert_eq!(repeat.applications, None);
    }
    let result = get(&fx.paths).unwrap();
    assert_eq!(result.theme, Theme::Dark);
    assert_eq!(result.apps[&Editor].theme_id.as_deref(), Some("nullkeel-light"));
    assert_eq!(result.apps[&Foot].choice, AppChoice::FollowDesktop);
    for file in ["foot", "crowbaros/ghostty.conf", "gtk-3.0", "gtk-4.0"] {
        assert!(!dir.join(file).exists(), "{file}");
    }
    let saved = set_with_motion(&fx.paths, &edit([(Foot, AppChoice::AlwaysLight)]), &NoAnimations).unwrap();
    let report = saved.applications.unwrap();
    assert_eq!(report.foot, AppStatus::RestartRequired);
    assert_eq!(report.ghostty, AppStatus::Unchanged);
    assert!(!dir.join("gtk-4.0").exists());
    let palette = dir.join("foot/theme.ini");
    let light = fs::read_to_string(&palette).unwrap();
    let expected = crowbar_theme::ActiveTheme::from_theme(builtin::nullkeel_light(), false, None);
    assert_eq!(light, crowbar_theme::render_foot_ini(&expected));
    let inode = fs::metadata(&palette).unwrap().ino();
    let mut changes = edit([
        (Editor, AppChoice::AlwaysDark),
        (Ghostty, AppChoice::specific(&builtin::nord())),
    ]);
    changes.theme = Some(Theme::Light);
    let result = set(&fx.paths, &changes).unwrap();
    assert_eq!(result.theme, Theme::Light);
    assert_eq!(result.apps[&Editor].theme_id.as_deref(), Some("nullkeel-dark"));
    assert_eq!(result.apps[&Ghostty].theme_id.as_deref(), Some("nord"));
    assert_eq!(fs::metadata(&palette).unwrap().ino(), inode);
    assert_eq!(fs::read_to_string(&palette).unwrap(), light);
    assert_eq!(get(&fx.paths).unwrap(), result);
}

#[test]
fn missing_variants_are_refused_on_selection_and_follow_the_desktop_if_a_later_theme_lacks_one() {
    let fx = Fixture::new("app-variant");
    let first = set(&fx.paths, &edit([(Foot, AppChoice::AlwaysLight)])).unwrap();
    assert!(first.apps[&Foot].available);
    apply_theme(&fx.paths, "nord", None).unwrap();
    let missing = get(&fx.paths).unwrap();
    let foot = &missing.apps[&Foot];
    assert!(!foot.available && !foot.light_available && foot.dark_available);
    assert_eq!(foot.theme_id.as_deref(), Some("nord"));
    assert_eq!(foot.choice, AppChoice::AlwaysLight);
    let path = fx.paths.xdg_config_dir().join("foot/theme.ini");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        crowbar_theme::render_foot_ini(&load_active_theme(&fx.paths))
    );
    for choice in [
        AppChoice::AlwaysLight,
        AppChoice::Specific {
            id: "absent".into(),
            personal: true,
        },
        AppChoice::LeaveUnchanged,
    ] {
        let error = set(&fx.paths, &edit([(Editor, choice)])).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert_eq!(get(&fx.paths).unwrap(), missing);
    }
    apply_theme(&fx.paths, "nullkeel-dark", None).unwrap();
    let returned = get(&fx.paths).unwrap();
    assert_eq!(returned.apps[&Foot], first.apps[&Foot]);
}

#[test]
fn personal_entry_files_never_enroll_a_terminal_or_start_a_reload() {
    let fx = Fixture::new("app-personal");
    let dir = fx.paths.xdg_config_dir();
    let files = [
        ("foot/foot.ini", "font=monospace:size=13\n"),
        ("ghostty/config.ghostty", "theme = my-own\n"),
    ];
    for (path, text) in files {
        fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
        fs::write(dir.join(path), text).unwrap();
    }
    let initial = get(&fx.paths).unwrap();
    for app in [Foot, Ghostty] {
        assert_eq!(initial.apps[&app].support, AppSupport::PersonalConfig);
    }
    let choices = edit([(Foot, AppChoice::AlwaysDark), (Ghostty, AppChoice::AlwaysLight)]);
    let result = set_with_motion(&fx.paths, &choices, &NoAnimations).unwrap();
    for report in [result.applications.unwrap(), sync_apps(&fx.paths).unwrap()] {
        assert_eq!(report.foot, AppStatus::PersonalConfig);
        assert_eq!(report.ghostty, AppStatus::PersonalConfig);
    }
    for (path, text) in files {
        assert_eq!(fs::read_to_string(dir.join(path)).unwrap(), text);
    }
    assert!(!dir.join("foot/theme.ini").exists());
    assert!(!dir.join("crowbaros/ghostty.conf").exists());
}

#[test]
fn changes_to_generated_files_stop_projection_even_when_the_entry_still_includes_them() {
    let fx = Fixture::new("edited-palette");
    let dir = fx.paths.xdg_config_dir();
    let paths = fx
        .paths
        .clone()
        .with_session_bus(format!("unix:path={}", fx.root.join("missing").display()));
    fs::create_dir_all(dir.join("ghostty")).unwrap();
    fs::write(
        dir.join("ghostty/config"),
        "config-file = ../crowbaros/ghostty.conf\nfont-size = 13\n",
    )
    .unwrap();
    let first = apply_theme_result(&paths, "nord", None).unwrap();
    assert_eq!(first.applications.unwrap().ghostty, AppStatus::ReloadFailed);
    let palette = [dir.join("foot/theme.ini"), dir.join("crowbaros/ghostty.conf")];
    for path in &palette {
        fs::write(path, "my colors\n").unwrap();
    }
    let result = apply_theme_result(&paths, "nullkeel-light", None).unwrap();
    for report in [result.applications.unwrap(), sync_apps(&paths).unwrap()] {
        assert_eq!(report.ghostty, AppStatus::PersonalConfig);
        assert_eq!(report.foot, AppStatus::PersonalConfig);
    }
    for path in &palette {
        assert_eq!(fs::read_to_string(path).unwrap(), "my colors\n");
    }
    fs::remove_file(&palette[0]).unwrap();
    symlink(&palette[1], &palette[0]).unwrap();
    assert_eq!(sync_apps(&paths).unwrap().foot, AppStatus::WriteFailed);
    assert_eq!(fs::read_to_string(&palette[1]).unwrap(), "my colors\n");
}

#[test]
fn opting_out_freezes_both_palettes_through_sync_a_desktop_switch_and_recovery() {
    let fx = Fixture::new("opt-out");
    let dir = fx.paths.xdg_config_dir();
    let paths = fx
        .paths
        .clone()
        .with_session_bus(format!("unix:path={}", fx.root.join("missing").display()));
    fs::create_dir_all(dir.join("ghostty")).unwrap();
    let ghostty = "font-size = 16\nconfig-file = ../crowbaros/ghostty.conf\n";
    fs::write(dir.join("ghostty/config"), ghostty).unwrap();
    let first = apply_theme_result(&paths, "nord", None).unwrap();
    assert_eq!(first.applications.unwrap().ghostty, AppStatus::ReloadFailed);
    let foot = format!(
        "font=monospace:size=12\ninclude={}\n",
        dir.join("foot/theme.ini").display()
    );
    fs::write(dir.join("foot/foot.ini"), foot).unwrap();
    let files = || {
        [
            "foot/theme.ini",
            "foot/foot.ini",
            "crowbaros/ghostty.conf",
            "ghostty/config",
        ]
        .map(|name| {
            let path = dir.join(name);
            (fs::metadata(&path).unwrap().ino(), fs::read(path).unwrap())
        })
    };
    let initial = files();
    let opts = edit([(Foot, AppChoice::LeaveUnchanged), (Ghostty, AppChoice::LeaveUnchanged)]);
    let result = set_with_motion(&paths, &opts, &NoAnimations).unwrap();
    assert_eq!(result.appearance.apps[&Foot].theme_id, None);
    for report in [
        result.applications.unwrap(),
        sync_apps(&paths).unwrap(),
        apply_theme_result(&paths, "nullkeel-light", None)
            .unwrap()
            .applications
            .unwrap(),
        reset(&paths).unwrap().applications.unwrap(),
        sync_apps(&paths).unwrap(),
    ] {
        assert_eq!(report.foot, AppStatus::OptedOut);
        assert_eq!(report.ghostty, AppStatus::OptedOut);
    }
    assert_eq!(files(), initial);
    let result = set_with_motion(&paths, &edit([(Foot, AppChoice::FollowDesktop)]), &NoAnimations).unwrap();
    assert_eq!(result.applications.unwrap().foot, AppStatus::RestartRequired);
    assert_eq!(result.appearance.apps[&Ghostty].choice, AppChoice::LeaveUnchanged);
    let resumed = files();
    assert_ne!(resumed[0].1, initial[0].1);
    assert_eq!(resumed[1..], initial[1..]);
}

#[test]
fn independent_drafts_merge_but_a_later_edit_to_the_same_app_requires_review() {
    let fx = Fixture::new("app-draft");
    let (base, _) = load_for_edit(&fx.paths).unwrap();
    let save = |app, choice| {
        let mut draft = base.choice().personalization().draft();
        draft.values.set_app(app, choice);
        let edits = AppearanceEdits {
            personalization: Some(draft),
            ..Default::default()
        };
        save_checked(&fx.paths, base.preferences(), &base, edits, &NoAnimations)
    };
    save(Editor, AppChoice::AlwaysLight).unwrap();
    let merged = save(Foot, AppChoice::specific(&builtin::nord())).unwrap();
    assert_eq!(merged.appearance.apps[&Editor].choice, AppChoice::AlwaysLight);
    let error = save(Editor, AppChoice::AlwaysDark).unwrap_err();
    let AppearanceError::Conflict { fields, latest } = error else {
        panic!("{error}")
    };
    assert_eq!(fields, [AppearanceField::App(Editor)]);
    assert_eq!(latest.choice().revision(), merged.appearance.revision);
    assert_eq!(get(&fx.paths).unwrap(), merged.appearance);
}

#[test]
fn undo_and_restore_treat_each_app_as_a_separate_choice() {
    let fx = Fixture::new("app-history");
    let original = set(
        &fx.paths,
        &edit([(Editor, AppChoice::AlwaysLight), (Foot, AppChoice::AlwaysDark)]),
    )
    .unwrap();
    let later = set(
        &fx.paths,
        &edit([(Editor, AppChoice::AlwaysDark), (Ghostty, AppChoice::LeaveUnchanged)]),
    )
    .unwrap();
    let request = ThemeUndoArgs {
        revision: Some(original.revision),
        expected_revision: Some(later.revision),
        ..Default::default()
    };
    let review = undo(&fx.paths, &request).unwrap();
    assert_eq!(review.status, HistoryStatus::NeedsDecision);
    assert_eq!(review.fields, [AppearanceField::App(Foot)]);
    assert_eq!(review.conflicts, [AppearanceField::App(Editor)]);
    assert!(review.values.iter().any(|v| v.field == AppearanceField::App(Foot)
        && v.current == "Always dark"
        && v.proposed == "Follow desktop"));
    assert_eq!(get(&fx.paths).unwrap(), later);
    let applied = undo(
        &fx.paths,
        &ThemeUndoArgs {
            overlap: Some(Overlap::Keep),
            ..request
        },
    )
    .unwrap();
    assert_eq!(applied.appearance.apps[&Foot].choice, AppChoice::FollowDesktop);
    for app in [Editor, Ghostty] {
        assert_eq!(applied.appearance.apps[&app], later.apps[&app]);
    }
    let restored = restore(
        &fx.paths,
        &AppearanceRestoreArgs {
            revision: original.revision,
            expected_revision: Some(applied.appearance.revision),
        },
    )
    .unwrap();
    assert_eq!(restored.appearance.apps, original.apps);
    assert_eq!(get(&fx.paths).unwrap(), restored.appearance);
}

#[test]
fn removing_a_specific_theme_keeps_the_committed_palette_until_a_new_choice() {
    let fx = Fixture::new("app-removal");
    let design = save_custom_theme(
        &fx.paths,
        "Ink",
        builtin::nord().colors,
        crowbar_theme::Appearance::Dark,
        &[],
        false,
    )
    .unwrap();
    let mut args = edit([(Foot, AppChoice::specific(&design))]);
    args.theme = Some(Theme::Light);
    let original = set(&fx.paths, &args).unwrap();
    let palette = fx.paths.xdg_config_dir().join("foot/theme.ini");
    let before = fs::read(&palette).unwrap();
    delete_custom_theme(&fx.paths, &design.id).unwrap();
    let missing = get(&fx.paths).unwrap();
    assert!(!missing.apps[&Foot].available);
    assert_eq!(missing.apps[&Foot].theme_id, original.apps[&Foot].theme_id);
    assert_eq!(missing.revision, original.revision);
    sync_apps(&fx.paths).unwrap();
    assert_eq!(fs::read(&palette).unwrap(), before);
    save_custom_theme(&fx.paths, "Ink", design.colors.clone(), design.appearance, &[], false).unwrap();
    assert_eq!(get(&fx.paths).unwrap(), original);
    set(&fx.paths, &edit([(Foot, AppChoice::LeaveUnchanged)])).unwrap();
    delete_custom_theme(&fx.paths, &design.id).unwrap();
    assert_eq!(sync_apps(&fx.paths).unwrap().foot, AppStatus::OptedOut);
    assert_eq!(fs::read(&palette).unwrap(), before);
}

#[test]
fn a_resolved_app_conflict_no_longer_keeps_an_unchanged_draft_open() {
    let fx = Fixture::new("app-revert");
    let (base, _) = load_for_edit(&fx.paths).unwrap();
    let original = base.choice().personalization();
    for app in Application::ALL {
        let mut draft = original.draft();
        draft.values.set_app(app, AppChoice::AlwaysLight);
        let mut other = original.clone();
        other.set_app(app, AppChoice::AlwaysDark);
        draft.follow(&other);
        draft.values.set_app(app, AppChoice::FollowDesktop);
        draft.follow(&other);
        assert!(draft.changed());
        draft.follow(original);
        assert!(!draft.changed());
    }
}

#[test]
fn a_personal_override_cannot_hide_an_installed_app_palette_or_a_tone_companion() {
    let fx = Fixture::new("app-override");
    let store = fx.paths.theme_store();
    let installed = Theme::Dark.builtin();
    let mut copy = installed.clone();
    copy.colors = builtin::nord().colors;
    let folder = store.user_themes_dir().join(&copy.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&copy).unwrap()).unwrap();
    let personal = store.get_theme(&installed.id).unwrap();
    assert!(!personal.builtin);
    let mut args = edit([
        (Editor, AppChoice::AlwaysDark),
        (Ghostty, AppChoice::specific(&installed)),
        (Foot, AppChoice::specific(&personal)),
    ]);
    args.theme = Some(Theme::Light);
    let report = set(&fx.paths, &args).unwrap();
    let saved = store.display_appearance().unwrap();
    for app in [Editor, Ghostty, Foot] {
        assert!(report.apps[&app].available && report.apps[&app].dark_available);
        assert_eq!(
            saved.app_theme(app).unwrap().colors.canvas,
            if app == Foot {
                personal.colors.canvas
            } else {
                installed.colors.canvas
            }
        );
    }
}

#[test]
fn switching_and_undoing_the_desktop_does_not_reload_an_unchanged_ghostty_palette() {
    let fx = Fixture::new("independent-reload");
    let dir = fx.paths.xdg_config_dir().join("ghostty");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config"), "config-file = ../crowbaros/ghostty.conf").unwrap();
    let paths = fx
        .paths
        .clone()
        .with_session_bus(format!("unix:path={}", fx.root.join("missing").display()));
    let mut args = edit([(Ghostty, AppChoice::AlwaysDark)]);
    args.theme = Some(Theme::Light);
    set(&paths, &args).unwrap();
    let result = apply_theme_result(&paths, "warm-paper", None).unwrap();
    assert_eq!(result.applications.unwrap().ghostty, AppStatus::Unchanged);
    let undo = undo(&paths, &ThemeUndoArgs::default()).unwrap();
    assert_eq!(undo.appearance.theme, Theme::Light);
    assert_eq!(undo.applications.unwrap().ghostty, AppStatus::Unchanged);
    assert_eq!(sync_apps(&paths).unwrap().ghostty, AppStatus::ReloadFailed);
}

#[test]
fn choosing_a_desktop_and_an_app_together_sets_up_the_other_apps_on_a_fresh_account() {
    let fx = Fixture::new("app-first-desktop");
    let mut args = edit([(Editor, AppChoice::AlwaysLight)]);
    args.theme = Some(Theme::Dark);
    let result = set_with_motion(&fx.paths, &args, &NoAnimations).unwrap();
    assert_eq!(result.applications.unwrap().foot, AppStatus::RestartRequired);
    assert!(fx.paths.xdg_config_dir().join("gtk-4.0/colors.css").is_file());
}

#[test]
fn undo_resolves_tone_choices_against_the_desktop_that_remains() {
    for (first, switch, mode) in [
        (Theme::Light, Theme::Dark, AppChoice::AlwaysDark),
        (Theme::Dark, Theme::Light, AppChoice::AlwaysLight),
    ] {
        let fx = Fixture::new("undo-tone");
        let select = |theme| {
            set(
                &fx.paths,
                &AppearanceSetArgs {
                    theme: Some(theme),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let undo_revision = |revision| {
            undo(
                &fx.paths,
                &ThemeUndoArgs {
                    revision: Some(revision),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        select(first);
        let change = select(switch);
        let apps = set(&fx.paths, &edit([(Editor, mode.clone()), (Foot, mode.clone())])).unwrap();
        let reversed = undo_revision(change.revision);
        assert_eq!(reversed.status, HistoryStatus::Applied);
        assert_eq!(reversed.appearance.theme, first);
        for app in [Editor, Foot] {
            let report = &reversed.appearance.apps[&app];
            assert_eq!(report.choice, mode);
            assert_eq!(report.theme_id.as_deref(), Some(switch.theme_id()));
            assert!(report.available);
            assert!(!reversed.fields.contains(&AppearanceField::App(app)));
        }
        let original = undo_revision(apps.revision);
        assert_eq!(original.status, HistoryStatus::Applied);
        assert_eq!(original.appearance.apps[&Editor].choice, AppChoice::FollowDesktop);
        set(&fx.paths, &edit([(Editor, mode.clone())])).unwrap();
        let specific = set(&fx.paths, &edit([(Editor, AppChoice::specific(&builtin::nord()))])).unwrap();
        select(switch);
        let previous = undo_revision(specific.revision);
        let editor = &previous.appearance.apps[&Editor];
        assert_eq!(editor.choice, mode);
        assert!(editor.available);
        assert_eq!(editor.theme_id.as_deref(), Some(switch.theme_id()));
    }
}

#[test]
fn an_unreviewed_replacement_cannot_change_a_selected_tone_on_save() {
    let fx = Fixture::new("review-tone");
    let (base, _) = load_for_edit(&fx.paths).unwrap();
    let mut reviewed = builtin::nullkeel_light();
    reviewed.colors.accent ^= 0xffffff;
    let mut draft = base.choice().personalization().draft();
    draft.values.select_app(Editor, AppChoice::AlwaysLight, Some(&reviewed));
    let edits = AppearanceEdits {
        personalization: Some(draft),
        ..Default::default()
    };
    let error = save_checked(&fx.paths, base.preferences(), &base, edits, &NoAnimations).unwrap_err();
    assert!(error.to_string().contains("Refresh and review"), "{error}");
    assert_eq!(get(&fx.paths).unwrap().revision, 0);
}

#[test]
fn a_concurrent_palette_change_is_named_even_when_the_mode_is_unchanged() {
    let fx = Fixture::new("palette-conflict");
    set(&fx.paths, &edit([(Editor, AppChoice::AlwaysLight)])).unwrap();
    let (base, _) = load_for_edit(&fx.paths).unwrap();
    let mut draft = base.choice().personalization().draft();
    draft.values.set_app(Editor, AppChoice::specific(&builtin::nord()));
    apply_theme(&fx.paths, "nord", None).unwrap();
    let (latest, _) = load_for_edit(&fx.paths).unwrap();
    draft.follow(latest.choice().personalization());
    assert_eq!(
        draft.conflicting_fields(base.choice(), latest.choice()),
        [AppearanceField::App(Editor)]
    );
    let labels = draft.conflicts(latest.choice(), None);
    assert!(
        labels
            .iter()
            .any(|label| label.contains("Editor") && label.contains("Always light") && label.contains("nord")),
        "{labels:?}"
    );
    assert!(base.check(&latest, &[AppearanceField::App(Editor)]).is_err());
}

#[test]
fn a_first_motion_and_app_save_still_sets_up_the_desktop() {
    let fx = Fixture::new("app-first-motion");
    let mut args = edit([(Editor, AppChoice::AlwaysLight)]);
    args.reduced_motion = Some(false);
    let result = set_with_motion(&fx.paths, &args, &NoAnimations).unwrap();
    assert_eq!(result.applications.unwrap().foot, AppStatus::RestartRequired);
    assert!(fx.paths.xdg_config_dir().join("gtk-3.0").exists());
}

#[test]
fn replacing_an_overlapping_desktop_does_not_undo_later_app_choices() {
    let fx = Fixture::new("app-overlap");
    set(
        &fx.paths,
        &edit([(Foot, AppChoice::AlwaysLight), (Editor, AppChoice::AlwaysLight)]),
    )
    .unwrap();
    let change = set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::WarmPaper),
            ..Default::default()
        },
    )
    .unwrap();
    let mut args = edit([
        (Foot, AppChoice::LeaveUnchanged),
        (Editor, AppChoice::specific(&builtin::nord())),
    ]);
    args.theme = Some(Theme::Light);
    let later = set(&fx.paths, &args).unwrap();
    let file = fx.paths.xdg_config_dir().join("foot/theme.ini");
    let frozen = fs::read(&file).unwrap();
    let inode = fs::metadata(&file).unwrap().ino();
    let request = ThemeUndoArgs {
        revision: Some(change.revision),
        expected_revision: Some(later.revision),
        ..Default::default()
    };
    let review = undo(&fx.paths, &request).unwrap();
    assert_eq!(review.status, HistoryStatus::NeedsDecision);
    assert_eq!(review.conflicts, [AppearanceField::Theme]);
    let reversed = undo(
        &fx.paths,
        &ThemeUndoArgs {
            overlap: Some(Overlap::Replace),
            ..request
        },
    )
    .unwrap();
    assert_eq!(reversed.status, HistoryStatus::Applied);
    assert_eq!(reversed.appearance.theme, Theme::Dark);
    for app in [Foot, Editor] {
        assert_eq!(reversed.appearance.apps[&app].choice, later.apps[&app].choice);
        assert!(!reversed.fields.contains(&AppearanceField::App(app)));
    }
    assert_eq!(fs::read(&file).unwrap(), frozen);
    assert_eq!(fs::metadata(&file).unwrap().ino(), inode);
}

#[test]
fn app_conflicts_distinguish_editions_with_the_same_name_and_accent() {
    let first = builtin::nullkeel_dark();
    let mut colors = first.colors.clone();
    colors.canvas ^= 0x20202;
    for (palette, appearance, expected) in [
        (
            colors.clone(),
            first.appearance,
            [
                format!("#{:06x}", first.colors.canvas),
                format!("#{:06x}", colors.canvas),
            ],
        ),
        (
            first.colors.clone(),
            crowbar_theme::Appearance::Light,
            ["Light".to_owned(), "Dark".to_owned()],
        ),
    ] {
        let fx = Fixture::new("app-edition-conflict");
        let store = fx.paths.theme_store();
        let theme = store
            .save_custom_theme("Harbor", first.colors.clone(), first.appearance, &[])
            .unwrap();
        let (base, _) = load_for_edit(&fx.paths).unwrap();
        let mut draft = base.choice().personalization().draft();
        draft
            .values
            .select_app(Editor, AppChoice::specific(&theme), Some(&theme));
        store.delete_custom_theme("harbor").unwrap();
        let updated = store.save_custom_theme("Harbor", palette, appearance, &[]).unwrap();
        set(&fx.paths, &edit([(Editor, AppChoice::specific(&updated))])).unwrap();
        let (latest, _) = load_for_edit(&fx.paths).unwrap();
        let labels = draft.conflicts(latest.choice(), None);
        for text in expected {
            assert!(labels[0].contains(&text), "{labels:?}");
        }
    }
}

#[test]
fn an_identical_undo_overlap_reports_the_same_app_value() {
    let fx = Fixture::new("app-same-overlap");
    let first = edit([(Editor, AppChoice::specific(&builtin::nullkeel_light()))]);
    set(&fx.paths, &first).unwrap();
    let change = set(&fx.paths, &edit([(Editor, AppChoice::specific(&builtin::nord()))])).unwrap();
    set(&fx.paths, &first).unwrap();
    let review = undo(
        &fx.paths,
        &ThemeUndoArgs {
            revision: Some(change.revision),
            review: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(review.conflicts, [AppearanceField::App(Editor)]);
    let label = review.undo_overlaps().next().unwrap();
    assert!(label.ends_with("(same value)"), "{label}");
}
