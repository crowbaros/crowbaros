// SPDX-License-Identifier: MIT

use super::super::trials::Saved;
use super::*;
use crowbar_ipc::line::{read_request_line, write_json_line};
use crowbar_protocol::launcher::{MAX_TRIAL_PALETTE_BYTES, PersonRequest, Reply, TrialPalette};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::{Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(3);

fn connect(listener: &UnixListener) -> UnixStream {
    let mut fds = [PollFd::new(listener, PollFlags::IN)];
    assert_eq!(
        poll(&mut fds, Some(&Timespec::try_from(TIMEOUT).unwrap())).unwrap(),
        1,
        "missing subscription"
    );
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(TIMEOUT)).unwrap();
    let request = read_request_line(&mut stream, 512).unwrap();
    assert_eq!(
        serde_json::from_slice::<PersonRequest>(&request).unwrap(),
        PersonRequest::WatchThemeTrial {}
    );
    stream
}

fn next(rx: &async_channel::Receiver<ActiveTheme>) -> ActiveTheme {
    let end = Instant::now() + TIMEOUT;
    loop {
        if let Ok(active) = rx.try_recv() {
            return active;
        }
        assert!(Instant::now() < end, "missing palette");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn event(stream: &mut UnixStream, sequence: u64, active: Option<ActiveTheme>) {
    write_json_line(
        stream,
        &Reply::Accepted(TrialPalette {
            sequence,
            active,
            edit: None,
        }),
    )
    .unwrap();
}

#[test]
fn a_palette_trial_follows_saved_style_changes_even_if_its_snapshot_has_an_older_style() {
    use crowbar_theme::style::Style;
    let fx = TempStore::new("trial-style");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (tx, rx) = async_channel::bounded(1);
    let mut saved = fx.store.load_active();
    let pair = super::super::trials::Shared::new(
        None,
        Saved {
            revision: Some(0),
            active: saved.clone(),
            follows_desktop: true,
        },
        tx,
    );
    let _worker = pair.clone().follow(fx.store.clone(), socket).unwrap();
    let mut stream = connect(&listener);
    let mut trial = make_active(builtin::nullkeel_light(), false);
    trial.visuals.style = Style::Glass;
    event(&mut stream, 1, Some(trial.clone()));
    trial.visuals = saved.visuals;
    assert_eq!(next(&rx), trial);
    saved.visuals.style = Style::Minimal;
    assert!(pair.saved(Saved {
        revision: Some(1),
        active: saved.clone(),
        follows_desktop: true
    }));
    trial.visuals = saved.visuals;
    assert_eq!(next(&rx), trial);
}

#[test]
fn native_trials_follow_the_saved_studio_switch_and_cancel_to_the_latest_choice() {
    let fx = TempStore::new("native-preview");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (theme, rx) =
        UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket), None);
    let mut stream = connect(&listener);
    let preview = make_active(builtin::nullkeel_light(), false);
    event(&mut stream, 7, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    assert!(!fx.store.appearance_directory().exists());
    event(&mut stream, 6, None);
    event(&mut stream, 7, None);
    fx.store.apply_theme("nord", None, Some(true)).unwrap();
    let masked = next(&rx);
    assert_eq!(masked.theme_id, preview.theme_id);
    assert!(masked.studio);
    assert_eq!(masked.colors, ThemeColors::studio_neutral());
    fx.store.apply_theme("warm-paper", None, Some(false)).unwrap();
    assert_eq!(next(&rx), preview);
    fx.store.apply_theme("nord", None, Some(false)).unwrap();
    event(&mut stream, 8, None);
    let latest = next(&rx);
    assert_eq!(latest, fx.store.load_active());
    assert_eq!(latest.theme_id, "nord");
    assert_eq!(fx.store.appearance_history().unwrap().len(), 3);
    drop(theme);
    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
}

#[test]
fn a_new_subscription_after_disconnect_resets_its_sequence_and_refuses_invalid_trials() {
    let fx = TempStore::new("trial-restart");
    let path = fx.root.join("launcher");
    let listener = UnixListener::bind(&path).unwrap();
    let (_theme, rx) =
        UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(path), None);
    let committed = fx.store.load_active();
    let mut stream = connect(&listener);
    let preview = make_active(builtin::warm_paper(), false);
    event(&mut stream, 99, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    drop(stream);
    assert_eq!(next(&rx), committed);
    let mut stream = connect(&listener);
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    let mut invalid = preview.clone();
    invalid.background_path = Some("/private/file.png".into());
    event(&mut stream, 2, Some(invalid));
    assert_eq!(next(&rx), committed);
    let mut stream = connect(&listener);
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    stream.write_all(&vec![b'x'; MAX_TRIAL_PALETTE_BYTES + 1]).unwrap();
    assert_eq!(next(&rx), committed);
    assert!(!fx.store.appearance_directory().exists());
}

#[test]
fn a_stale_reference_during_cancel_cannot_roll_back_the_most_recent_saved_palette() {
    let fx = TempStore::new("trial-stale");
    fx.store.apply_theme("warm-paper", None, Some(false)).unwrap();
    let head = fx.store.active_path();
    let stale = fs::read(&head).unwrap();
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) =
        UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket), None);
    let mut stream = connect(&listener);
    let preview = make_active(builtin::nullkeel_light(), false);
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    fx.store.apply_theme("nord", None, Some(true)).unwrap();
    let latest = fx.store.load_active();
    assert!(next(&rx).studio);
    fs::write(&head, stale).unwrap();
    event(&mut stream, 2, None);
    assert_eq!(next(&rx), latest);
}

#[test]
fn an_unreadable_reference_keeps_the_verified_studio_palette_during_a_trial_and_cancel() {
    let fx = TempStore::new("trial-unreadable");
    fx.store.apply_theme("warm-paper", None, Some(true)).unwrap();
    let saved = fx.store.load_active();
    let head = fx.store.active_path();
    let before = fs::read(&head).unwrap();
    let watcher = ThemeWatcher::new(fx.store.clone()).unwrap();
    let (tx, rx) = async_channel::bounded(1);
    let pair = super::super::trials::Shared::new(None, Saved::resolve(&fx.store, watcher.saved(), None), tx);
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let _worker = pair.clone().follow(fx.store.clone(), socket).unwrap();
    let mut stream = connect(&listener);
    fs::write(&head, b"unreadable").unwrap();
    event(&mut stream, 1, Some(make_active(builtin::nullkeel_light(), false)));
    let masked = next(&rx);
    assert!(masked.studio);
    assert_eq!(masked.colors, ThemeColors::studio_neutral());
    assert_ne!(masked.theme_id, saved.theme_id);
    assert!(pair.saved(Saved::resolve(&fx.store, None, None)));
    assert!(rx.try_recv().is_err());
    event(&mut stream, 2, None);
    assert_eq!(next(&rx), saved);
    fs::write(&head, before).unwrap();
    fx.store.apply_theme("nord", None, Some(false)).unwrap();
    event(&mut stream, 3, Some(make_active(builtin::nullkeel_light(), false)));
    assert!(!next(&rx).studio);
    event(&mut stream, 4, None);
    assert_eq!(next(&rx), fx.store.load_active());
}

#[test]
fn wallpaper_changes_reach_the_same_subscription_under_a_trial_and_a_studio_mask() {
    use crowbar_theme::{
        store::WallpaperEdit,
        wallpaper::{Origin, Status},
    };

    let fx = TempStore::new("live-wallpaper");
    fx.store.apply_theme("warm-paper", None, Some(true)).unwrap();
    let path = fx.root.join("launcher");
    let listener = UnixListener::bind(&path).unwrap();
    let (theme, rx) =
        UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(path), None);
    let mut stream = connect(&listener);
    event(&mut stream, 1, Some(make_active(builtin::nullkeel_light(), false)));
    assert!(next(&rx).studio);
    let wallpaper = || {
        let end = Instant::now() + TIMEOUT;
        loop {
            if let Ok(status) = theme.wallpapers.try_recv() {
                return status;
            }
            assert!(Instant::now() < end, "missing wallpaper source");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    assert_eq!(
        wallpaper(),
        Some(Status {
            revision: 1,
            origin: None
        })
    );
    for (i, origin) in [Some(Origin::Personal), Some(Origin::Ambiguous), None]
        .into_iter()
        .enumerate()
    {
        let bytes = origin.map(|value| value.encode(1, 1, [67; 16], &[29; 4]).unwrap());
        let edit = bytes.as_deref().map_or(WallpaperEdit::Restore, WallpaperEdit::Replace);
        let mut lock = fx.store.lock_appearance().unwrap();
        lock.commit(&lock.current().preferences(), None, edit).unwrap();
        let saved = wallpaper().unwrap();
        assert_eq!(
            saved,
            Status {
                revision: i as u64 + 2,
                origin
            }
        );
        assert_eq!(saved.pinned(), origin.is_some());
        assert!(rx.try_recv().is_err());
    }
    fs::write(fx.store.active_path(), b"damaged").unwrap();
    assert!(wallpaper().is_none());
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn open_views_agree_on_the_saved_source_without_redrawing_the_palette(cx: &mut gpui::TestAppContext) {
    use crowbar_theme::wallpaper::{Origin, Status};
    use gpui::AppContext;

    let (send, updates) = async_channel::bounded(1);
    let (_palette, changes) = async_channel::bounded(1);
    let initial = UserTheme {
        active: ActiveTheme::fallback(),
        wallpapers: updates,
        _watch: None,
        _trials: None,
    };
    let initial_source = Some(Status {
        revision: 0,
        origin: None,
    });
    send.force_send(initial_source).unwrap();
    cx.update(|cx| initial.install(changes, cx));
    let view = |cx: &mut gpui::Context<Vec<&'static str>>| {
        let _ = watch_user_palette(cx, |_, _, _| panic!("unexpected palette change"));
        let first = watch_user_wallpaper(cx, |labels, source, _| labels.push(wallpaper_label(source)));
        vec![wallpaper_label(first)]
    };
    let a = cx.new(view);
    let b = cx.new(view);
    for (revision, source) in [Some(Origin::Bundled), Some(Origin::Personal), Some(Origin::Ambiguous)]
        .into_iter()
        .enumerate()
    {
        send.force_send(Some(Status {
            revision: revision as u64 + 1,
            origin: source,
        }))
        .unwrap();
        cx.run_until_parked();
    }
    send.force_send(None).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(a.read(cx), b.read(cx));
        assert_eq!(
            b.read(cx),
            &[
                "Built-in wallpaper",
                "Theme wallpaper",
                "Personal picture · Pinned",
                "Unverified picture · Pinned",
                "Wallpaper unavailable"
            ]
        );
    });
}

#[test]
fn a_font_and_icon_trial_follows_live_locks_but_keeps_the_reviewed_design_until_cancel() {
    use crowbar_theme::typography::Pairing;
    let fx = TempStore::new("trial-fonts");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) =
        UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket), None);
    let mut stream = connect(&listener);
    let mut trial = make_active(builtin::nullkeel_light(), false);
    trial.typography.adjustment.pair(Pairing::Modern);
    trial.icons.adjustment.treatment = Some(crowbar_theme::icons::Treatment::Solid);
    event(&mut stream, 1, Some(trial.clone()));
    assert_eq!(next(&rx), trial);
    let mut writer = fx.store.lock_appearance().unwrap();
    let base = writer.current().clone();
    let mut draft = base.personalization().draft();
    draft.apply_icons(
        &base,
        None,
        crowbar_theme::icons::IconEdits {
            treatment: Some(crowbar_theme::icons::Treatment::Duotone),
            folder: Some(crowbar_theme::icons::FolderColor::Violet),
            lock: Some(true),
            ..Default::default()
        },
    );
    draft.apply_fonts(
        &base,
        None,
        crowbar_theme::typography::FontEdits {
            pairing: Some(Pairing::Traditional),
            lock_monospace: Some(true),
            ..Default::default()
        },
    );
    writer.stage_personalization(&base, &draft).unwrap();
    writer
        .commit(&base.preferences(), None, crowbar_theme::store::WallpaperEdit::Keep)
        .unwrap();
    drop(writer);
    let saved = fx.store.load_active();
    trial.typography.locked = saved.typography.locked;
    trial.icons.locked = saved.icons.locked;
    assert_eq!(next(&rx), trial);
    event(&mut stream, 2, None);
    assert_eq!(next(&rx), saved);
}

#[test]
fn a_live_trial_keeps_the_saved_accessibility_policy_through_studio_and_cancel() {
    use crowbar_theme::{accessibility::ContrastMode, store::WallpaperEdit, style::Style};

    let fx = TempStore::new("trial-contrast");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) =
        UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket), None);
    let mut stream = connect(&listener);
    let preview = make_active(builtin::nullkeel_light(), false);
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    let save = |high_contrast, studio| {
        let mut lock = fx.store.lock_appearance().unwrap();
        let mut prefs = lock.current().preferences();
        prefs.high_contrast = high_contrast;
        prefs.studio = studio;
        lock.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    };
    for studio in [false, true] {
        save(true, studio);
        let shown = next(&rx);
        assert_eq!(shown.theme_id, preview.theme_id);
        assert_eq!(shown.contrast, ContrastMode::High);
        let palette = UiPalette::from_active(&shown);
        assert_eq!(palette.canvas, if studio { 0 } else { 0xffffff });
        let style = palette.surface_style(StyleSettings {
            style: Style::Glass,
            ..Default::default()
        });
        assert_eq!((style.frame_border, style.opacity.value, style.shadow), (2, 100, 0));
    }
    save(false, false);
    assert_eq!(next(&rx), preview);
    save(true, false);
    assert_eq!(next(&rx).contrast, ContrastMode::High);
    event(&mut stream, 2, None);
    let latest = next(&rx);
    assert_eq!(latest, fx.store.load_active());
    assert_eq!(latest.colors.canvas, 0);
}

#[test]
fn trial_publishers_cannot_supply_the_persons_accessibility_switch() {
    let fx = TempStore::new("trial-switch");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) =
        UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket), None);
    let mut stream = connect(&listener);
    let mut preview = make_active(builtin::nullkeel_light(), false);
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    preview.contrast = crowbar_theme::accessibility::ContrastMode::High;
    event(&mut stream, 2, Some(preview));
    assert_eq!(next(&rx), fx.store.load_active());
}

#[test]
fn an_unreadable_trial_cannot_replace_the_verified_app_palette() {
    let fx = TempStore::new("trial-unreadable");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) =
        UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket), None);
    let mut stream = connect(&listener);
    let mut preview = make_active(builtin::nullkeel_light(), false);
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    preview.colors.text = preview.colors.canvas;
    event(&mut stream, 2, Some(preview));
    let safe = next(&rx);
    assert_eq!(safe, fx.store.load_active());
}

#[test]
fn editor_switches_between_its_palette_and_the_desktop_during_a_trial() {
    use crowbar_theme::{
        applications::{AppChoice, Application},
        store::WallpaperEdit,
    };
    let fx = TempStore::new("editor");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    fx.store.apply_theme("nullkeel-light", None, Some(false)).unwrap();
    let change = |choice: AppChoice| {
        let mut lock = fx.store.lock_appearance().unwrap();
        let saved = lock.current().clone();
        let mut draft = saved.personalization().draft();
        draft.values.set_app(Application::Editor, choice);
        lock.stage_personalization(&saved, &draft).unwrap();
        lock.commit(&saved.preferences(), None, WallpaperEdit::Keep).unwrap();
    };
    change(AppChoice::AlwaysDark);
    let (theme, rx) = UserTheme::prepare_with_socket(
        Ok(ThemeWatcher::new(fx.store.clone()).unwrap()),
        Some(socket),
        Some(Application::Editor),
    );
    assert_eq!(theme.active.theme_id, "nullkeel-dark");
    let mut stream = connect(&listener);
    let preview = make_active(builtin::warm_paper(), false);
    event(&mut stream, 1, Some(preview.clone()));
    change(AppChoice::specific(&builtin::nord()));
    assert_eq!(next(&rx).theme_id, "nord");
    change(AppChoice::FollowDesktop);
    assert_eq!(next(&rx), preview);
    event(&mut stream, 2, None);
    assert_eq!(next(&rx), fx.store.load_active());
    assert_eq!(fx.store.load_active().theme_id, "nullkeel-light");
}

#[test]
fn editing_removing_and_restoring_an_editor_theme_keeps_its_committed_palette() {
    use crowbar_theme::{
        applications::{AppChoice, Application},
        store::WallpaperEdit,
    };
    let fx = TempStore::new("editor-catalog");
    let design = fx
        .store
        .save_custom_theme("Ink", builtin::nord().colors, Appearance::Dark, &[])
        .unwrap();
    let mut lock = fx.store.lock_appearance().unwrap();
    let base = lock.current().clone();
    let mut draft = base.personalization().draft();
    draft.values.set_app(Application::Editor, AppChoice::specific(&design));
    lock.stage_personalization(&base, &draft).unwrap();
    lock.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    drop(lock);
    let (theme, rx) = UserTheme::prepare_with_socket(
        Ok(ThemeWatcher::new(fx.store.clone()).unwrap()),
        None,
        Some(Application::Editor),
    );
    assert_eq!(theme.active.theme_id, design.id);
    let manifest = fx.store.user_themes_dir().join(&design.id).join("theme.json");
    let hidden = fx.root.join("outside.json");
    fs::rename(&manifest, &hidden).unwrap();
    let check = || {
        let saved = fx.store.display_appearance().unwrap();
        let resolved = Saved::resolve(&fx.store, Some(&saved), Some(Application::Editor));
        assert_eq!(resolved.active, theme.active);
        assert!(rx.try_recv().is_err());
    };
    check();
    let mut changed = design.clone();
    changed.colors = builtin::nullkeel_light().colors;
    fs::write(&manifest, serde_json::to_vec(&changed).unwrap()).unwrap();
    assert_ne!(fx.store.get_theme(&design.id).unwrap().colors, design.colors);
    check();
    fs::rename(&hidden, &manifest).unwrap();
    check();
    assert_eq!(fx.store.display_appearance().unwrap().revision(), 1);
}

#[test]
fn settings_edits_override_editor_colors_and_fonts_only_on_the_reviewed_revision() {
    use crowbar_protocol::launcher::EditSettings;
    use crowbar_theme::{
        applications::{AppChoice, Application},
        store::WallpaperEdit,
        typography::{FontEdits, Pairing},
    };
    let fx = TempStore::new("editing-settings");
    fx.store.apply_theme("nullkeel-light", None, Some(false)).unwrap();
    {
        let mut lock = fx.store.lock_appearance().unwrap();
        let saved = lock.current().clone();
        let mut draft = saved.personalization().draft();
        draft.values.set_app(Application::Editor, AppChoice::AlwaysDark);
        lock.stage_personalization(&saved, &draft).unwrap();
        lock.commit(&saved.preferences(), None, WallpaperEdit::Keep).unwrap();
    }
    let original = fx.store.display_appearance().unwrap();
    let path = fx.root.join("launcher");
    let listener = UnixListener::bind(&path).unwrap();
    let (editor, rx) = UserTheme::prepare_with_socket(
        Ok(ThemeWatcher::new(fx.store.clone()).unwrap()),
        Some(path),
        Some(Application::Editor),
    );
    assert_eq!(editor.active.theme_id, "nullkeel-dark");
    let mut socket = connect(&listener);
    let mut active = make_active(builtin::warm_paper(), false);
    FontEdits {
        pairing: Some(Pairing::Industrial),
        ..Default::default()
    }
    .apply(&mut active.typography);
    let edit = |socket: &mut UnixStream, sequence, chosen| {
        write_json_line(
            socket,
            &Reply::Accepted(TrialPalette {
                active: Some(active.clone()),
                sequence,
                edit: Some(EditSettings {
                    base_revision: original.revision(),
                    editor: chosen,
                    reduced_motion: true,
                }),
            }),
        )
        .unwrap();
    };
    let mut selected = make_active(builtin::nord(), false);
    selected.typography = active.typography;
    assert!(selected.valid_preview());
    assert!(active.valid_preview());
    edit(&mut socket, 1, Some(selected.clone()));
    assert_eq!(next(&rx), selected);
    edit(&mut socket, 2, None);
    assert_eq!(next(&rx), editor.active);
    edit(&mut socket, 3, Some(active.clone()));
    assert_eq!(next(&rx), active);
    assert_eq!(fx.store.display_appearance().unwrap(), original);
    fx.store.apply_theme("nord", None, Some(false)).unwrap();
    let saved = fx
        .store
        .display_appearance()
        .unwrap()
        .app_theme(Application::Editor)
        .unwrap();
    assert_eq!(next(&rx), saved);
    edit(&mut socket, 4, Some(active.clone()));
    let mut updated = make_active(builtin::nullkeel_light(), false);
    updated.typography = active.typography;
    assert!(updated.valid_preview());
    write_json_line(
        &mut socket,
        &Reply::Accepted(TrialPalette {
            active: Some(active.clone()),
            sequence: 5,
            edit: Some(EditSettings {
                base_revision: original.revision() + 1,
                editor: Some(updated.clone()),
                reduced_motion: true,
            }),
        }),
    )
    .unwrap();
    assert_eq!(next(&rx), updated);
    drop(socket);
    assert_eq!(next(&rx), saved);
}
