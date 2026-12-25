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

const TIMEOUT: Duration = Duration::from_secs(15);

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
fn a_trial_keeps_its_theme_while_every_saved_preference_follows() {
    use crowbar_theme::{
        icons::{FolderColor, Treatment},
        style::Style,
        typography::{FontName, TextSize},
    };
    let fx = TempStore::new("trial-style");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket));
    let mut stream = connect(&listener);
    let mut trial = active(&builtin::nullkeel_light());
    trial.visuals.style = Style::Soft;
    event(&mut stream, 1, Some(trial.clone()));
    trial.visuals = Default::default();
    assert_eq!(next(&rx), trial);
    fx.store
        .lock_appearance()
        .unwrap()
        .save_preferences(|choices| {
            choices.visuals.style = Style::Minimal;
            choices.typography.interface = FontName::new("Inter").unwrap();
            choices.icons.treatment = Treatment::Duotone;
            choices.icons.folder = FolderColor::Violet;
            choices.cursor.size = 48.try_into().unwrap();
            choices.text_size = TextSize::new(18).unwrap();
        })
        .unwrap();
    let saved = fx.store.load_active();
    trial.follow_saved(&saved);
    assert_eq!(trial.typography.interface.as_str(), "Inter");
    assert_eq!(next(&rx), trial);
    event(&mut stream, 2, None);
    assert_eq!(next(&rx), saved);
}

#[test]
fn native_trials_ignore_stale_events_and_cancel_to_the_latest_choice() {
    let fx = TempStore::new("native-preview");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket));
    let mut stream = connect(&listener);
    let preview = active(&builtin::nullkeel_light());
    event(&mut stream, 7, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    assert!(!fx.store.appearance_directory().exists());
    event(&mut stream, 6, None);
    event(&mut stream, 7, None);
    for id in ["warm-paper", "nord"] {
        fx.store.apply_theme(id, None).unwrap();
    }
    event(&mut stream, 8, None);
    let latest = next(&rx);
    assert_eq!(latest, fx.store.load_active());
    assert_eq!((latest.theme_id.as_str(), latest.generation), ("nord", 2));
    drop(theme);
    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
}

#[test]
fn a_new_subscription_after_disconnect_resets_its_sequence_and_refuses_invalid_trials() {
    let fx = TempStore::new("trial-restart");
    let path = fx.root.join("launcher");
    let listener = UnixListener::bind(&path).unwrap();
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(path));
    let committed = fx.store.load_active();
    let mut stream = connect(&listener);
    let preview = active(&builtin::warm_paper());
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
    fx.store.apply_theme("warm-paper", None).unwrap();
    let head = fx.store.active_path();
    let stale = fs::read(&head).unwrap();
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket));
    let mut stream = connect(&listener);
    let preview = active(&builtin::nullkeel_light());
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    fx.store.apply_theme("nord", None).unwrap();
    let larger = crowbar_theme::typography::TextSize::new(18).unwrap();
    let mut lock = fx.store.lock_appearance().unwrap();
    lock.save_preferences(|choices| choices.text_size = larger).unwrap();
    drop(lock);
    let latest = fx.store.load_active();
    assert_eq!(next(&rx).text_size, larger);
    fs::write(&head, stale).unwrap();
    event(&mut stream, 2, None);
    assert_eq!(next(&rx), latest);
}

#[test]
fn an_unreadable_record_keeps_the_verified_palette_during_a_trial_and_cancel() {
    let fx = TempStore::new("trial-unreadable");
    fx.store.apply_theme("warm-paper", None).unwrap();
    let saved = fx.store.load_active();
    let head = fx.store.active_path();
    let before = fs::read(&head).unwrap();
    let watcher = ThemeWatcher::new(fx.store.clone()).unwrap();
    let (tx, rx) = async_channel::bounded(1);
    let pair = super::super::trials::Shared::new(Saved::resolve(&fx.store, watcher.saved()), tx);
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let _worker = pair.clone().follow(fx.store.clone(), socket).unwrap();
    let mut stream = connect(&listener);
    fs::write(&head, b"unreadable").unwrap();
    let preview = active(&builtin::nullkeel_light());
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    assert!(pair.saved(Saved::resolve(&fx.store, None)));
    assert!(rx.try_recv().is_err());
    event(&mut stream, 2, None);
    assert_eq!(next(&rx), saved);
    fs::write(&head, before).unwrap();
    fx.store.apply_theme("nord", None).unwrap();
    event(&mut stream, 3, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    event(&mut stream, 4, None);
    assert_eq!(next(&rx), fx.store.load_active());
}

#[test]
fn wallpaper_changes_reach_the_same_subscription_under_a_trial() {
    use crowbar_theme::{
        store::{DesktopChange, WallpaperEdit},
        wallpaper::{Origin, Status},
    };

    let fx = TempStore::new("live-wallpaper");
    fx.store.apply_theme("warm-paper", None).unwrap();
    let path = fx.root.join("launcher");
    let listener = UnixListener::bind(&path).unwrap();
    let (theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(path));
    let mut stream = connect(&listener);
    event(&mut stream, 1, Some(active(&builtin::nullkeel_light())));
    assert_eq!(next(&rx).theme_id, "nullkeel-light");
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
            origin: None,
            ..Status::default()
        })
    );
    for (i, origin) in [Some(Origin::Personal), Some(Origin::Ambiguous), None]
        .into_iter()
        .enumerate()
    {
        let bytes = origin.map(|value| value.encode(1, 1, [67; 16], &[29; 4]).unwrap());
        let wallpaper_edit = bytes.as_deref().map_or(WallpaperEdit::Builtin, WallpaperEdit::Personal);
        fx.store
            .lock_appearance()
            .unwrap()
            .publish(DesktopChange {
                wallpaper: wallpaper_edit,
                ..Default::default()
            })
            .unwrap();
        let saved = wallpaper().unwrap();
        assert_eq!(
            saved,
            Status {
                revision: i as u64 + 2,
                origin,
                keep: origin.is_some(),
                ..Status::default()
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
        ..Status::default()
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
            keep: source != Some(Origin::Bundled),
            ..Status::default()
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
fn a_high_contrast_theme_can_be_tried_and_keeps_its_strong_frame() {
    use crowbar_theme::style::Style;
    let fx = TempStore::new("trial-contrast");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket));
    let mut stream = connect(&listener);
    let preview = active(&builtin::high_contrast_light());
    event(&mut stream, 1, Some(preview.clone()));
    let shown = next(&rx);
    assert_eq!(shown, preview);
    let palette = UiPalette::from_active(&shown);
    assert_eq!((palette.canvas, palette.contrast), (0xffffff, ContrastMode::High));
    let style = palette.surface_style(StyleSettings {
        style: Style::Soft,
        ..Default::default()
    });
    assert_eq!((style.frame_border, style.shadow), (2, 0));
    event(&mut stream, 2, None);
    assert_eq!(next(&rx), fx.store.load_active());
}

#[test]
fn trial_publishers_cannot_claim_a_contrast_the_colors_do_not_have() {
    let fx = TempStore::new("trial-switch");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket));
    let mut stream = connect(&listener);
    let mut preview = active(&builtin::nullkeel_light());
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    preview.contrast = crowbar_theme::accessibility::ContrastMode::High;
    event(&mut stream, 2, Some(preview));
    assert_eq!(next(&rx), fx.store.load_active());
}

#[test]
fn an_unreadable_trial_cannot_replace_the_verified_palette() {
    let fx = TempStore::new("trial-unreadable");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket));
    let mut stream = connect(&listener);
    let mut preview = active(&builtin::nullkeel_light());
    event(&mut stream, 1, Some(preview.clone()));
    assert_eq!(next(&rx), preview);
    preview.colors.text = preview.colors.canvas;
    event(&mut stream, 2, Some(preview));
    let safe = next(&rx);
    assert_eq!(safe, fx.store.load_active());
}

#[test]
fn a_live_edit_shows_its_own_preferences_only_on_the_reviewed_revision() {
    use crowbar_protocol::launcher::EditSettings;
    use crowbar_theme::typography::{FontEdits, FontName};
    let fx = TempStore::new("editing-settings");
    fx.store.apply_theme("nullkeel-light", None).unwrap();
    let original = fx.store.display_appearance().unwrap();
    let path = fx.root.join("launcher");
    let listener = UnixListener::bind(&path).unwrap();
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(path));
    let mut socket = connect(&listener);
    let mut edited = active(&builtin::warm_paper());
    FontEdits {
        interface: FontName::new("Geist").ok(),
        ..Default::default()
    }
    .apply(&mut edited.typography);
    let edit = |socket: &mut UnixStream, sequence, base_revision| {
        write_json_line(
            socket,
            &Reply::Accepted(TrialPalette {
                active: Some(edited.clone()),
                sequence,
                edit: Some(EditSettings {
                    base_revision,
                    reduced_motion: true,
                }),
            }),
        )
        .unwrap();
    };
    edit(&mut socket, 1, original.revision());
    assert_eq!(next(&rx), edited);
    assert_eq!(fx.store.display_appearance().unwrap(), original);
    fx.store.apply_theme("nord", None).unwrap();
    let saved = fx.store.load_active();
    assert_eq!(next(&rx), saved);
    edit(&mut socket, 2, original.revision() + 1);
    assert_eq!(next(&rx), edited);
    drop(socket);
    assert_eq!(next(&rx), saved);
}
