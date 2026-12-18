// SPDX-License-Identifier: MIT

use super::{Desktop, PersonRequest, Request, TrialCommand, TrialLock, next, write_json_line};
use crowbar_actions::appearance::{
    self, AppearanceSetArgs, LiveEdit, LivePreview,
    drafts::{Draft, PictureUse},
};
use crowbar_theme::{
    ActiveTheme, Appearance,
    style::Style,
    typography::{FontEdits, Pairing},
    wallpaper,
};
use std::{io::Read, sync::mpsc, time::Duration};

fn controller() -> (LivePreview, impl Fn()) {
    let (tx, rx) = mpsc::channel();
    let live = LivePreview::new(move || {
        let _ = tx.send(());
    });
    (live, move || rx.recv_timeout(Duration::from_secs(4)).unwrap())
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
fn settings_replaces_the_live_palette_and_reuses_wallpaper_without_publishing_a_revision() {
    let d = Desktop::new();
    let mut shell = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let (paths, server) = d.endpoint(2);
    let (mut live, changed) = controller();
    let store = d.home.store();
    let theme = store.get_theme("harbor").unwrap();
    let mut active = ActiveTheme::from_theme(theme.clone(), false, Some("west.png".into()));
    let editor = store.display_appearance().unwrap().active_without_path();
    let mut picture = None;
    for pairing in [Pairing::Modern, Pairing::Industrial] {
        FontEdits {
            pairing: Some(pairing),
            ..Default::default()
        }
        .apply(&mut active.typography);
        active.visuals.style = Style::Sharp;
        let edit = LiveEdit::settings(0, active.clone(), editor.clone(), true).catalog(&theme, "west.png", None);
        live.update(&paths, Some(edit.clone()));
        changed();
        assert!(live.showing());
        live.update(&paths, Some(edit));
        assert_eq!(next(&mut shell)["revision"], 0);
        let notice = next(&mut native);
        assert_eq!(notice["active"]["theme_id"], "harbor");
        assert_eq!(notice["edit"]["editor"], serde_json::to_value(&editor).unwrap());
        let shown = d.snapshot();
        assert_eq!(shown["active"], notice["active"]);
        assert_eq!(shown["active"]["visuals"]["style"], "sharp");
        assert_eq!(
            shown["active"]["typography"],
            serde_json::to_value(active.typography).unwrap()
        );
        assert_eq!(shown["preferences"]["reduced_motion"], true);
        let revision = shown["wallpaper"]["revision"].as_str().unwrap();
        assert_eq!(picture.get_or_insert_with(|| revision.to_owned()), revision);
        assert_eq!(pixels(&d, revision), [170, 30, 60, 255].repeat(2));
        assert_eq!(appearance::get(&paths).unwrap().revision, 0);
        assert!(!store.appearance_directory().exists());
        assert!(!d.home.folder().join("ghostty.conf").exists());
        assert!(!d.home.folder().join("appearance.lock").exists());
    }
    let current = d.command(TrialCommand::Current {});
    let id = current["trial"]["trial_id"].as_str().unwrap();
    assert_eq!(
        d.command(TrialCommand::Apply {
            id: "harbor".into(),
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
    live.update(&paths, Some(LiveEdit::design(&Draft::blank(), None)));
    changed();
    assert!(live.showing());
    assert_eq!(next(&mut d.shell(Request::CycleBackground {}))["ok"], false);
    assert_eq!(d.snapshot()["revision"], 0);
    appearance::apply_theme(&paths, "harbor", Some("west.png")).unwrap();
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
    let mut draft = Draft::blank();
    draft
        .picture(&d.home.path().join("east.png"), PictureUse::Study)
        .unwrap();
    draft.variant = Appearance::Light;
    let before = appearance::set(
        &paths,
        &AppearanceSetArgs {
            accent: Some(appearance::AccentEdit::Set("#ff8c42".parse().unwrap())),
            lock_accent: Some(true),
            high_contrast: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let edit = LiveEdit::design(&draft, None);
    live.update(&paths, Some(edit));
    changed();
    assert!(live.showing());
    let shown = d.snapshot();
    assert_eq!(shown["active"]["theme_id"], "draft-preview");
    assert_eq!(shown["active"]["contrast"], "high");
    assert_eq!(shown["active"]["colors"]["canvas"], "#ffffff");
    assert_eq!(
        pixels(&d, shown["wallpaper"]["revision"].as_str().unwrap()),
        [35, 30, 60, 255].repeat(2)
    );
    assert_eq!(appearance::get(&paths).unwrap(), before);
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &base, 1, 1, &[42; 4]).unwrap();
    changed();
    assert!(!live.showing());
    let pinned = d.snapshot();
    assert!(pinned["trial_sequence"].is_null());
    draft.variant = Appearance::Dark;
    live.update(&paths, Some(LiveEdit::design(&draft, None)));
    changed();
    assert!(live.showing());
    assert_eq!(d.snapshot()["wallpaper"], pinned["wallpaper"]);
    write_json_line(watch.get_mut(), &TrialLock { locked: true }).unwrap();
    changed();
    assert!(!live.showing());
    server.join().unwrap();
    assert_eq!(d.snapshot(), pinned);
    assert!(appearance::drafts::summaries(&paths).unwrap().is_empty());
}

#[test]
fn a_design_without_artwork_previews_the_same_wallpaper_as_apply() {
    let d = Desktop::new();
    appearance::apply_theme(&d.paths(), "harbor", Some("west.png")).unwrap();
    let _watch = d.watch();
    let (paths, server) = d.endpoint(1);
    let (mut live, changed) = controller();
    let saved = d.snapshot();
    assert!(saved["wallpaper"].is_object());
    let mut draft = Draft::blank();
    draft.name = "Seabird".into();
    live.update(&paths, Some(LiveEdit::design(&draft, None)));
    changed();
    assert!(live.showing());
    let preview = d.snapshot();
    assert_eq!(preview["revision"], saved["revision"]);
    live.cancel();
    server.join().unwrap();
    assert_eq!(d.snapshot(), saved);
    let draft = appearance::drafts::save_draft(&d.paths(), &draft).unwrap();
    appearance::apply_saved_draft(&d.paths(), &draft, saved["revision"].as_u64().unwrap()).unwrap();
    let applied = d.snapshot();
    assert!(applied["wallpaper"].is_null());
    assert_eq!(preview["wallpaper"], applied["wallpaper"]);
    assert_eq!(preview["preferences"]["wallpaper"], applied["preferences"]["wallpaper"]);
    assert_eq!(preview["active"]["background"], applied["active"]["background"]);
}

#[test]
fn the_launcher_rejects_stale_path_bearing_and_oversized_live_edits() {
    use crowbar_protocol::launcher::{EditPreview, EditSettings};
    let d = Desktop::new();
    let _watch = d.watch();
    let active = d.home.store().display_appearance().unwrap().active_without_path();
    let mut edit = EditPreview {
        active,
        settings: EditSettings {
            base_revision: 0,
            reduced_motion: false,
            editor: None,
        },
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
    edit.settings.base_revision = 99;
    refuse(&edit);
    edit.settings.base_revision = 0;
    edit.active.background_path = Some("private.png".into());
    refuse(&edit);
    edit.active.background_path = None;
    edit.wallpaper_bytes = u32::MAX;
    refuse(&edit);
    assert!(!d.home.store().appearance_directory().exists());
}
