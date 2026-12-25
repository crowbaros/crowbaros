// SPDX-License-Identifier: MIT

use super::{Desktop, PersonRequest, Request, TrialCommand, TrialLock, next, write_json_line};
use crowbar_actions::appearance::{
    self, LiveEdit, LivePreview, PreferenceEdits,
    library::{PictureUse, WorkingTheme, save_and_apply},
};
use crowbar_theme::{
    ActiveTheme, Appearance,
    icons::{AppIcons, IconEdits, PackName},
    wallpaper,
};
use std::{io::Read, sync::mpsc, time::Duration};

fn controller() -> (LivePreview, impl Fn()) {
    let (tx, rx) = mpsc::channel();
    let live = LivePreview::new(move || {
        let _ = tx.send(());
    });
    (live, move || rx.recv_timeout(Duration::from_secs(30)).unwrap())
}

fn pixels(desktop: &Desktop, revision: &str) -> Vec<u8> {
    let mut stream = desktop.shell(Request::WallpaperPixels {
        revision: revision.into(),
    });
    let reply = next(&mut stream);
    assert_eq!(reply["ok"], true);
    let mut record = Vec::new();
    stream.read_to_end(&mut record).unwrap();
    assert_eq!(reply["bytes"], record.len());
    let (info, rgba) = wallpaper::decode(&record).unwrap();
    assert_eq!(info.revision, revision);
    rgba.to_vec()
}

#[test]
fn a_design_replaces_the_live_palette_and_reuses_its_wallpaper_without_publishing_a_revision() {
    let d = Desktop::new();
    let mut shell = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let (paths, server) = d.endpoint(2);
    let (mut live, changed) = controller();
    let store = d.home.store();
    let mut theme = WorkingTheme::blank();
    theme
        .picture(&paths, &d.home.path().join("west.png"), PictureUse::Study)
        .unwrap();
    let mut picture = None;
    for tone in [Appearance::Light, Appearance::Dark] {
        theme.set_tone(tone);
        live.update(&paths, Some(LiveEdit::design(&theme)));
        changed();
        assert!(live.showing());
        live.update(&paths, Some(LiveEdit::design(&theme)));
        assert_eq!(next(&mut shell)["revision"], 0);
        let notice = next(&mut native);
        assert_eq!(notice["active"]["theme_id"], "theme-preview");
        let shown = d.snapshot();
        assert_eq!(shown["active"], notice["active"]);
        assert_eq!(shown["active"]["colors"], serde_json::to_value(theme.colors()).unwrap());
        let revision = shown["wallpaper"]["revision"].as_str().unwrap();
        assert_eq!(picture.get_or_insert_with(|| revision.to_owned()), revision);
        assert_eq!(pixels(&d, revision), [170, 30, 60, 255].repeat(2));
        assert_eq!(appearance::get(&paths).unwrap().revision, 0);
        assert!(!store.appearance_directory().exists());
        assert!(!d.home.folder().join("ghostty.conf").exists());
    }
    let current = d.command(TrialCommand::Current {});
    let id = current["trial"]["trial_id"].as_str().unwrap();
    assert_eq!(
        d.command(TrialCommand::Apply {
            id: "theme-preview".into(),
            background: None,
            trial_id: Some(id.into()),
        })["ok"],
        false
    );
    live.cancel();
    assert!(next(&mut native)["active"].is_null());
    assert!(!live.showing());
    server.join().unwrap();
    assert!(d.snapshot()["trial_sequence"].is_null());
    assert!(!store.appearance_directory().exists());
}

#[test]
fn a_shell_shortcut_respects_a_live_edit_only_until_the_next_save_even_before_notification() {
    let d = Desktop::new();
    d.shell.writes.trials.set_locked(false);
    let (paths, server) = d.endpoint(1);
    let (mut live, changed) = controller();
    live.update(&paths, Some(LiveEdit::design(&WorkingTheme::blank())));
    changed();
    assert!(live.showing());
    assert_eq!(next(&mut d.shell(Request::CycleBackground {}))["ok"], false);
    assert_eq!(d.snapshot()["revision"], 0);
    d.apply("harbor", Some("west.png"));
    assert!(d.snapshot()["trial_sequence"].is_null());
    let reply = next(&mut d.shell(Request::CycleBackground {}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["revision"], 2);
    assert_eq!(d.snapshot()["active"]["background"], "east.png");
    changed();
    assert!(!live.showing());
    server.join().unwrap();
}

#[test]
fn an_unsaved_design_shows_its_picture_respects_the_pinned_photo_and_ends_on_save_or_lock() {
    let d = Desktop::new();
    let mut watch = d.watch();
    let (paths, server) = d.endpoint(2);
    let (mut live, changed) = controller();
    let mut theme = WorkingTheme::blank();
    theme
        .picture(&paths, &d.home.path().join("east.png"), PictureUse::Study)
        .unwrap();
    theme.set_tone(Appearance::Light);
    live.update(&paths, Some(LiveEdit::design(&theme)));
    changed();
    assert!(live.showing());
    let before = d.set(PreferenceEdits {
        reduced_motion: Some(false),
        ..Default::default()
    });
    let shown = d.snapshot();
    assert_eq!(shown["active"]["theme_id"], "theme-preview");
    assert_eq!(shown["active_in_catalog"], false);
    assert_eq!(shown["active"]["appearance"], "light");
    assert_eq!(shown["active"]["colors"], serde_json::to_value(theme.colors()).unwrap());
    assert_eq!(shown["preferences"]["reduced_motion"], false);
    assert_eq!(
        pixels(&d, shown["wallpaper"]["revision"].as_str().unwrap()),
        [35, 30, 60, 255].repeat(2)
    );
    assert_eq!(appearance::get(&paths).unwrap(), before);
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &base, (1, 1), 1, 1, &[42; 4]).unwrap();
    changed();
    assert!(!live.showing());
    let pinned = d.snapshot();
    assert!(pinned["trial_sequence"].is_null());
    theme.set_tone(Appearance::Dark);
    live.update(&paths, Some(LiveEdit::design(&theme)));
    changed();
    assert!(live.showing());
    assert_eq!(d.snapshot()["wallpaper"], pinned["wallpaper"]);
    write_json_line(watch.get_mut(), &TrialLock { locked: true }).unwrap();
    changed();
    assert!(!live.showing());
    server.join().unwrap();
    assert_eq!(d.snapshot(), pinned);
    assert_eq!(theme.id(), None);
}

#[test]
fn an_icon_pack_saved_while_a_design_is_shown_reaches_the_launcher_entries() {
    let d = Desktop::new();
    let _watch = d.watch();
    let share = d.home.path().join(".local/share");
    let write = |path: &str, text: &str| {
        let path = share.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let square = |color| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><rect width="48" height="48" fill="{color}"/></svg>"#
        )
    };
    write(
        "applications/drawn.desktop",
        "[Desktop Entry]\nType=Application\nName=Drawn\nExec=true\nIcon=drawn\n",
    );
    write("icons/hicolor/scalable/apps/drawn.svg", &square("blue"));
    write(
        "icons/pack/index.theme",
        "[Icon Theme]\nName=Pack\nDirectories=apps\n[apps]\nSize=48\nType=Scalable\nContext=Applications\n",
    );
    write("icons/pack/apps/drawn.svg", &square("red"));
    let icon = || next(&mut d.shell(Request::LauncherEntries {}))["icons"]["drawn"].clone();
    let own = icon();
    assert!(own.is_object(), "{own}");
    let (paths, server) = d.endpoint(1);
    let (mut live, changed) = controller();
    live.update(&paths, Some(LiveEdit::design(&WorkingTheme::blank())));
    changed();
    d.set(PreferenceEdits {
        icons: IconEdits {
            apps: Some(AppIcons::Pack(PackName::new("pack").unwrap())),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(d.snapshot()["trial_sequence"].is_number());
    let packed = icon();
    assert_ne!(packed, own);
    live.cancel();
    server.join().unwrap();
    assert_eq!(icon(), packed);
}

#[test]
fn a_design_without_artwork_previews_the_same_wallpaper_as_apply() {
    let d = Desktop::new();
    d.apply("harbor", Some("west.png"));
    let _watch = d.watch();
    let (paths, server) = d.endpoint(1);
    let (mut live, changed) = controller();
    let saved = d.snapshot();
    assert!(saved["wallpaper"].is_object());
    let mut theme = WorkingTheme::blank();
    theme.name = "Seabird".into();
    live.update(&paths, Some(LiveEdit::design(&theme)));
    changed();
    assert!(live.showing());
    let preview = d.snapshot();
    assert_eq!(preview["revision"], saved["revision"]);
    live.cancel();
    server.join().unwrap();
    assert_eq!(d.snapshot(), saved);
    let (_, shown) = save_and_apply(&d.paths(), &theme, saved["revision"].as_u64()).unwrap();
    shown.unwrap();
    let applied = d.snapshot();
    assert!(applied["wallpaper"].is_null());
    assert_eq!(preview["wallpaper"], applied["wallpaper"]);
    assert_eq!(
        preview["active"]["builtin_wallpaper"],
        applied["active"]["builtin_wallpaper"]
    );
    assert_eq!(preview["active"]["colors"], applied["active"]["colors"]);
    assert_eq!(preview["active"]["background"], applied["active"]["background"]);
}

#[test]
fn the_launcher_rejects_stale_path_bearing_and_oversized_live_edits() {
    use crowbar_protocol::launcher::EditPreview;
    let d = Desktop::new();
    let _watch = d.watch();
    let active = d.home.store().display_appearance().unwrap().active_without_path();
    let mut edit = EditPreview {
        base_revision: 0,
        active,
        keep_wallpaper: false,
        wallpaper_bytes: 0,
    };
    let refuse = |edit: &EditPreview<ActiveTheme>| {
        let mut stream = d.person(PersonRequest::ThemeTrial {
            command: TrialCommand::PreviewEdit {},
        });
        assert_eq!(next(&mut stream)["ok"], true);
        write_json_line(stream.get_mut(), edit).unwrap();
        assert_eq!(next(&mut stream)["ok"], false);
        assert!(d.snapshot()["trial_sequence"].is_null());
    };
    edit.base_revision = 99;
    refuse(&edit);
    edit.base_revision = 0;
    edit.active.background_path = Some("private.png".into());
    refuse(&edit);
    edit.active.background_path = None;
    edit.wallpaper_bytes = u32::MAX;
    refuse(&edit);
    assert!(!d.home.store().appearance_directory().exists());
}
