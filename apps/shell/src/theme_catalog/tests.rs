// SPDX-License-Identifier: MIT

use super::*;
use crate::theme::{Preferences, ThemeCatalog};
use crowbar_ipc::line::{read_request_line, write_json_line};
use crowbar_protocol::launcher::{MAX_SHELL_REQUEST_BYTES, Reply, Request};
use crowbar_theme::{
    ThemeColors,
    builtin::{high_contrast_light, nullkeel_dark, nullkeel_light, warm_paper},
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::json;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::sync::mpsc;

const TIMEOUT: Duration = Duration::from_secs(20);

struct Service {
    _dir: tempfile::TempDir,
    listener: UnixListener,
    client: LauncherClient,
}

impl Service {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("launcher.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        Self {
            _dir: dir,
            listener,
            client: LauncherClient::with_socket(socket),
        }
    }

    fn ready(&self, duration: Duration) -> bool {
        let limit = Timespec::try_from(duration).unwrap();
        poll(&mut [PollFd::new(&self.listener, PollFlags::IN)], Some(&limit)).unwrap() != 0
    }

    fn request(&self, expected: Request) -> UnixStream {
        assert!(self.ready(TIMEOUT), "missing {expected:?}");
        let (mut connection, _) = self.listener.accept().unwrap();
        connection.set_read_timeout(Some(TIMEOUT)).unwrap();
        connection.set_write_timeout(Some(TIMEOUT)).unwrap();
        let mut request = std::io::BufReader::with_capacity(1, &mut connection);
        let line = crowbar_ipc::line::read_buffered_request_line(&mut request, MAX_SHELL_REQUEST_BYTES).unwrap();
        assert_eq!(serde_json::from_slice::<Request>(&line).unwrap(), expected);
        connection
    }

    fn reply(&self, appearance: &Appearance) {
        let mut stream = self.request(Request::Appearance {});
        write_json_line(&mut stream, &Reply::Accepted(appearance)).unwrap();
    }

    fn start(&self) -> (Watch, UnixStream, mpsc::Receiver<ThemeColors>) {
        let (frames, rx) = mpsc::channel();
        let watcher = watch(
            self.client.clone(),
            move |theme| {
                frames.send(theme.colors.clone()).unwrap();
                Ok(())
            },
            |_| {},
        )
        .unwrap()
        .unwrap();
        (watcher, self.request(Request::WatchAppearance {}), rx)
    }
}

fn choice(revision: u64, theme: crowbar_theme::Theme) -> Appearance {
    Appearance {
        trial_sequence: None,
        requires_receipt: false,
        revision,
        preferences: Preferences::default(),
        catalog: ThemeCatalog {
            active_in_catalog: false,
            active: crowbar_theme::ActiveTheme::from_theme(&theme, None),
            themes: Vec::new(),
            shipped_backgrounds: Vec::new(),
            original_family: None,
            lock_original_family: None,
        },
        wallpaper: None,
        lock_wallpaper: None,
    }
}

fn assert_canceled(socket: &mut UnixStream) {
    match socket.read(&mut [0]) {
        Ok(0) => {}
        Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
        other => panic!("Expected the shell to close the obsolete transfer, got {other:?}"),
    }
}

fn picture_header(socket: &mut UnixStream, bytes: &[u8]) {
    write_json_line(
        socket,
        &Reply::Accepted(crowbar_protocol::launcher::WallpaperPixels {
            bytes: bytes.len(),
            original: None,
        }),
    )
    .unwrap();
}

fn picture(socket: &mut UnixStream, bytes: &[u8]) {
    picture_header(socket, bytes);
    socket.write_all(bytes).unwrap();
    socket.shutdown(std::net::Shutdown::Write).unwrap();
}

fn event(stream: &mut UnixStream, sequence: u64, revision: u64) {
    write_json_line(stream, &json!({"ok": true, "sequence": sequence, "revision": revision})).unwrap();
}

#[test]
fn the_shell_subscribes_before_reading_the_initial_snapshot() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    assert!(!service.ready(Duration::from_millis(50)));
    event(&mut stream, 1, 0);
    let light = choice(1, nullkeel_light());
    service.reply(&light);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), light.catalog.active.colors);
    assert_eq!(watcher.initial().unwrap().saved, light);
    assert!(!service.ready(Duration::from_millis(1150)));
    assert!(watcher.initial().is_none());
    assert!(frames.try_recv().is_err());
    drop(watcher);
    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
}

#[test]
fn a_style_change_reaches_the_frames_without_a_palette_change() {
    let service = Service::new();
    let (frames, rx) = mpsc::channel();
    let watcher = watch(
        service.client.clone(),
        move |theme| {
            frames.send(theme.clone()).unwrap();
            Ok(())
        },
        |_| {},
    )
    .unwrap()
    .unwrap();
    let mut stream = service.request(Request::WatchAppearance {});
    event(&mut stream, 1, 1);
    let mut saved = choice(1, nullkeel_light());
    service.reply(&saved);
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active);
    saved.revision += 1;
    saved.catalog.active.visuals.style = crowbar_theme::style::Style::Sharp;
    event(&mut stream, 2, saved.revision);
    service.reply(&saved);
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active);
    saved.revision += 1;
    saved.catalog.active.contrast = crowbar_theme::accessibility::ContrastMode::High;
    event(&mut stream, 3, saved.revision);
    service.reply(&saved);
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active);
    assert_eq!(watcher.initial().unwrap().saved, saved);
}

#[gpui::test]
fn a_font_only_update_changes_the_shell_without_sending_fonts_to_fulcrum(cx: &mut gpui::TestAppContext) {
    use crate::{apply_appearance, tests::test_model};
    use crowbar_theme::typography::{FontEdits, FontName, TextSize};

    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let model = test_model(service.client.clone(), cx);
    let mut saved = choice(1, nullkeel_light());
    event(&mut stream, 1, 1);
    service.reply(&saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    cx.update(|cx| assert!(apply_appearance(&model, take(&watcher), cx)));
    let before = model.read_with(cx, |m, _| m.palette().ui);
    saved.revision += 1;
    FontEdits {
        interface: FontName::new("Nowhere Sans").ok(),
        monospace: FontName::new("Nowhere Mono").ok(),
    }
    .apply(&mut saved.catalog.active.typography);
    saved.catalog.active.text_size = TextSize::new(20).unwrap();
    event(&mut stream, 2, 2);
    service.reply(&saved);
    cx.update(|cx| assert!(apply_appearance(&model, take(&watcher), cx)));
    let after = model.read_with(cx, |m, _| m.palette().ui);
    assert_eq!(after.interface.text_size, TextSize::new(20).unwrap());
    assert_eq!(after.mono.text_size, after.interface.text_size);
    assert_eq!(after.interface.family, crowbar_ui::FONT_UI);
    assert_eq!(after.mono.family, crowbar_ui::FONT_MONO);
    assert_eq!(after.canvas, before.canvas);
    event(&mut stream, 3, 3);
    service.reply(&choice(3, nullkeel_light()));
    cx.update(|cx| assert!(apply_appearance(&model, take(&watcher), cx)));
    assert_eq!(model.read_with(cx, |m, _| m.palette().ui), before);
    assert!(frames.recv_timeout(Duration::from_millis(100)).is_err());
}

#[test]
fn duplicate_and_stale_notifications_do_no_work_but_a_gap_rereads_the_latest_choice() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    event(&mut stream, 1, 3);
    service.reply(&choice(3, nullkeel_dark()));
    frames.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(watcher.initial().unwrap().saved.revision, 3);
    event(&mut stream, 1, 3);
    assert!(!service.ready(Duration::from_millis(100)));
    event(&mut stream, 2, 2);
    assert!(!service.ready(Duration::from_millis(100)));
    event(&mut stream, 9, 12);
    let latest = choice(13, nullkeel_light());
    service.reply(&latest);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), latest.catalog.active.colors);
    assert_eq!(watcher.initial().unwrap().saved, latest);
}

fn take(watcher: &Watch) -> Update {
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        if let Some(update) = watcher.initial() {
            return update;
        }
        assert!(std::time::Instant::now() < deadline, "missing shell update");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn an_icon_pack_or_a_font_that_comes_or_goes_is_told_once_even_across_a_reconnect() {
    let service = Service::new();
    let (heard, packs) = mpsc::channel();
    let _watcher = watch(
        service.client.clone(),
        |_| Ok(()),
        move |news| heard.send(news).unwrap(),
    )
    .unwrap()
    .unwrap();
    let mut stream = service.request(Request::WatchAppearance {});
    let saved = choice(1, nullkeel_dark());
    let mut sequence = 0;
    let mut say = |stream: &mut UnixStream, packs: u64, fonts: u64| {
        sequence += 1;
        let line = json!({"ok": true, "sequence": sequence, "revision": 1, "icon_packs": packs, "fonts": fonts});
        write_json_line(stream, &line).unwrap();
        service.reply(&saved);
    };
    let quiet = || packs.recv_timeout(Duration::from_millis(100)).is_err();
    say(&mut stream, 7, 3);
    say(&mut stream, 7, 3);
    assert!(quiet());
    say(&mut stream, 8, 3);
    assert_eq!(packs.recv_timeout(TIMEOUT).unwrap(), News::IconPacks);
    say(&mut stream, 8, 4);
    assert_eq!(packs.recv_timeout(TIMEOUT).unwrap(), News::Fonts);
    drop(stream);
    let mut stream = service.request(Request::WatchAppearance {});
    say(&mut stream, 9, 5);
    assert_eq!(
        [(); 2].map(|()| packs.recv_timeout(TIMEOUT).unwrap()),
        [News::IconPacks, News::Fonts]
    );
    say(&mut stream, 9, 5);
    assert!(quiet());
}

#[test]
fn reconnect_arms_a_new_watch_before_recovering_the_latest_committed_snapshot() {
    use std::io::Write;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    event(&mut stream, 12, 2);
    service.reply(&choice(2, nullkeel_dark()));
    frames.recv_timeout(TIMEOUT).unwrap();
    drop(stream);
    let mut stream = service.request(Request::WatchAppearance {});
    event(&mut stream, 1, 6);
    let latest = choice(6, nullkeel_light());
    service.reply(&latest);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), latest.catalog.active.colors);
    assert_eq!(take(&watcher).saved, latest);
    assert!(watcher.initial().is_none());
    stream
        .write_all(&[b'x'; crowbar_protocol::launcher::MAX_APPEARANCE_EVENT_BYTES + 1])
        .unwrap();
    let mut stream = service.request(Request::WatchAppearance {});
    event(&mut stream, 1, 6);
    service.reply(&latest);
    assert!(!service.ready(Duration::from_millis(100)));
    assert!(watcher.initial().is_none());
    assert!(frames.try_recv().is_err());
}

#[test]
fn returning_to_an_override_after_a_compositor_failure_revokes_the_painter() {
    let service = Service::new();
    let (frames, rx) = mpsc::channel();
    let watcher = watch(
        service.client.clone(),
        move |theme| {
            frames.send(theme.colors.clone()).unwrap();
            anyhow::bail!("unavailable");
        },
        |_| {},
    )
    .unwrap()
    .unwrap();
    let mut stream = service.request(Request::WatchAppearance {});
    let mut original = choice(7, nullkeel_dark());
    original.catalog.active.theme_id = "ember".into();
    original.catalog.active.background = Some("open-vein.webp".into());
    original.catalog.original_family = Some("ember".into());
    let mut personal = original.clone();
    personal.catalog.original_family = None;
    for (index, snapshot) in [&personal, &original, &personal].into_iter().enumerate() {
        event(&mut stream, index as u64 + 1, 7);
        service.reply(snapshot);
        assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), snapshot.catalog.active.colors);
        assert_eq!(take(&watcher).saved, *snapshot);
    }
}

#[test]
fn retrying_the_compositor_does_not_repeat_catalog_events_or_launcher_reads() {
    let service = Service::new();
    let (frames, rx) = mpsc::channel();
    let mut failed = false;
    let watcher = watch(
        service.client.clone(),
        move |theme| {
            frames.send(theme.colors.clone()).unwrap();
            if !failed {
                failed = true;
                anyhow::bail!("unavailable");
            }
            Ok(())
        },
        |_| {},
    )
    .unwrap()
    .unwrap();
    let mut stream = service.request(Request::WatchAppearance {});
    event(&mut stream, 1, 7);
    let expected = choice(7, nullkeel_light());
    service.reply(&expected);
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), expected.catalog.active.colors);
    assert_eq!(take(&watcher).saved, expected);
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), expected.catalog.active.colors);
    assert!(!service.ready(Duration::from_millis(100)));
    assert!(watcher.initial().is_none());
}

#[test]
fn changing_only_motion_keeps_the_picture_without_fetching_it_again() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let bytes = wallpaper::encode(1, 1, [0x4a; 16], &[30, 60, 90, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    let mut selection = choice(1, nullkeel_light());
    selection.wallpaper = Some(info.clone());
    event(&mut stream, 1, 1);
    service.reply(&selection);
    let mut download = service.request(Request::WallpaperPixels {
        revision: info.revision.clone(),
    });
    picture(&mut download, &bytes);
    frames.recv_timeout(TIMEOUT).unwrap();
    let first = take(&watcher).image.unwrap();
    selection.revision = 2;
    selection.preferences.reduced_motion = false;
    event(&mut stream, 2, 2);
    service.reply(&selection);
    let latest = take(&watcher);
    assert_eq!(latest.saved, selection);
    assert!(std::sync::Arc::ptr_eq(&first.image, &latest.image.unwrap().image));
    selection.revision = 3;
    event(&mut stream, 3, 3);
    service.reply(&selection);
    let next = take(&watcher);
    assert_eq!(next.saved, selection);
    assert!(std::sync::Arc::ptr_eq(&first.image, &next.image.unwrap().image));
    assert!(!service.ready(Duration::from_millis(100)));
    assert!(frames.try_recv().is_err());
}

#[test]
fn an_unavailable_picture_does_not_block_the_palette_or_trigger_an_idle_snapshot_loop() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let bytes = wallpaper::encode(1, 1, [0x4a; 16], &[30, 60, 90, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    let mut selection = choice(1, nullkeel_light());
    selection.wallpaper = Some(info.clone());
    event(&mut stream, 1, 1);
    service.reply(&selection);
    let refuse = || {
        let mut download = service.request(Request::WallpaperPixels {
            revision: info.revision.clone(),
        });
        write_json_line(&mut download, &json!({"ok":false, "error":"Damaged wallpaper"})).unwrap();
    };
    refuse();
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), selection.catalog.active.colors);
    let update = take(&watcher);
    assert_eq!(update.saved, selection);
    assert!(update.image.is_none());
    refuse();
    assert!(!service.ready(Duration::from_millis(1100)));
    assert!(watcher.initial().is_none());
}

#[test]
fn the_lock_screens_picture_is_read_once_and_shared_with_a_desktop_that_shows_the_same() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, _frames) = service.start();
    let made = |mark: u8| {
        let bytes = wallpaper::encode(1, 1, [mark; 16], &[mark, 60, 90, 255]).unwrap();
        (wallpaper::decode(&bytes).unwrap().0, bytes)
    };
    let serve = |(info, bytes): &(wallpaper::Info, Vec<u8>)| {
        let mut download = service.request(Request::WallpaperPixels {
            revision: info.revision.clone(),
        });
        picture(&mut download, bytes);
    };
    let (desktop, own) = (made(1), made(2));
    let mut selection = choice(1, nullkeel_light());
    selection.wallpaper = Some(desktop.0.clone());
    selection.lock_wallpaper = Some(own.0.clone());
    event(&mut stream, 1, 1);
    service.reply(&selection);
    serve(&desktop);
    serve(&own);
    let first = take(&watcher);
    let (shown, kept) = (first.image.unwrap(), first.lock_image.unwrap());
    assert_eq!((&shown.info, &kept.info), (&desktop.0, &own.0));

    selection.revision = 2;
    selection.wallpaper = Some(own.0.clone());
    event(&mut stream, 2, 2);
    service.reply(&selection);
    let second = take(&watcher);
    for image in [second.image, second.lock_image] {
        assert!(std::sync::Arc::ptr_eq(&image.unwrap().image, &kept.image));
    }

    selection.revision = 3;
    selection.lock_wallpaper = None;
    event(&mut stream, 3, 3);
    service.reply(&selection);
    assert!(take(&watcher).lock_image.is_none());
    assert!(!service.ready(Duration::from_millis(100)));
}

#[test]
fn a_damaged_lock_screen_picture_leaves_the_desktops_on_show_and_is_asked_for_once_more() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, _frames) = service.start();
    let desktop = wallpaper::encode(1, 1, [1; 16], &[30, 60, 90, 255]).unwrap();
    let own = wallpaper::encode(1, 1, [2; 16], &[90, 60, 30, 255]).unwrap();
    let info = |bytes: &[u8]| wallpaper::decode(bytes).unwrap().0;
    let ask = |bytes: &[u8]| {
        service.request(Request::WallpaperPixels {
            revision: info(bytes).revision,
        })
    };
    let mut selection = choice(1, nullkeel_light());
    selection.wallpaper = Some(info(&desktop));
    selection.lock_wallpaper = Some(info(&own));
    event(&mut stream, 1, 1);
    service.reply(&selection);
    picture(&mut ask(&desktop), &desktop);
    write_json_line(&mut ask(&own), &json!({"ok":false, "error":"Damaged wallpaper"})).unwrap();
    let update = take(&watcher);
    assert_eq!(update.saved, selection);
    assert!(update.image.is_some() && update.lock_image.is_none());
    picture(&mut ask(&own), &own);
    let update = take(&watcher);
    assert!(update.image.is_some() && update.lock_image.is_some());
    assert!(!service.ready(Duration::from_millis(1100)));
}

#[gpui::test]
fn the_shell_draws_changed_appearances_and_leaves_the_wallpaper_asleep_while_idle(cx: &mut gpui::TestAppContext) {
    use crate::{chrome, follow_appearance, tests::test_model};
    let service = Service::new();
    let (mut watcher, mut stream, frames) = service.start();
    let (foreground, updates) = async_channel::bounded(1);
    let worker = std::mem::replace(&mut watcher.updates, updates);
    let model = test_model(service.client.clone(), cx);
    event(&mut stream, 1, 0);
    service.reply(&choice(0, nullkeel_dark()));
    frames.recv_timeout(TIMEOUT).unwrap();
    foreground.try_send(worker.try_recv().unwrap()).unwrap();
    let background = cx.update(|cx| {
        follow_appearance(model.clone(), watcher, cx);
        chrome::open_backgrounds(&model, cx);
        cx.windows()[0]
    });
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.palette().is_dark()));
    event(&mut stream, 2, 1);
    let light = choice(1, nullkeel_light());
    service.reply(&light);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), light.catalog.active.colors);
    foreground.try_send(worker.try_recv().unwrap()).unwrap();
    cx.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.preferences), light.preferences);
    assert!(!model.read_with(cx, |m, _| m.palette().is_dark()));
    let wakes = cx.frame_wake_count(background);
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert!(!service.ready(Duration::from_millis(100)));
    assert_eq!(cx.frame_wake_count(background), wakes);
    assert!(worker.try_recv().is_err());
    assert!(frames.try_recv().is_err());
}

#[test]
fn a_duplicate_notice_during_transfer_does_not_publish_a_missing_picture() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let bytes = wallpaper::encode(1, 1, [8; 16], &[1, 2, 3, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    let mut selection = choice(7, nullkeel_light());
    selection.wallpaper = Some(info.clone());
    let request = Request::WallpaperPixels {
        revision: info.revision,
    };
    event(&mut stream, 1, 7);
    service.reply(&selection);
    let mut interrupted = service.request(request.clone());
    event(&mut stream, 1, 7);
    assert_canceled(&mut interrupted);
    let mut retry = service.request(request);
    assert!(frames.try_recv().is_err());
    assert!(watcher.initial().is_none());
    picture(&mut retry, &bytes);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), selection.catalog.active.colors);
    assert!(take(&watcher).image.is_some());
}

#[test]
fn a_duplicate_notice_during_the_only_retry_keeps_the_picture_pending() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let bytes = wallpaper::encode(1, 1, [8; 16], &[1, 2, 3, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    let mut selection = choice(7, nullkeel_light());
    selection.wallpaper = Some(info.clone());
    let request = Request::WallpaperPixels {
        revision: info.revision,
    };
    event(&mut stream, 1, 7);
    service.reply(&selection);
    drop(service.request(request.clone()));
    frames.recv_timeout(TIMEOUT).unwrap();
    assert!(take(&watcher).image.is_none());
    let mut interrupted = service.request(request.clone());
    event(&mut stream, 1, 7);
    assert_canceled(&mut interrupted);
    picture(&mut service.request(request), &bytes);
    assert!(take(&watcher).image.is_some());
    assert!(frames.try_recv().is_err());
}

#[test]
fn a_delayed_picture_cannot_publish_over_a_newer_trial_of_the_same_revision() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let trial = |sequence: u8, theme| {
        let bytes = wallpaper::encode(1, 1, [sequence; 16], &[sequence, 20, 30, 255]).unwrap();
        let info = wallpaper::decode(&bytes).unwrap().0;
        let mut selected = choice(7, theme);
        selected.trial_sequence = Some(u64::from(sequence));
        selected.wallpaper = Some(info.clone());
        let request = Request::WallpaperPixels {
            revision: info.revision,
        };
        (selected, request, bytes)
    };
    let (first, request, delayed) = trial(11, nullkeel_light());
    event(&mut stream, 1, 7);
    service.reply(&first);
    let mut waiting = service.request(request);
    picture_header(&mut waiting, &delayed);
    waiting.write_all(&delayed[..delayed.len() - 1]).unwrap();
    event(&mut stream, 2, 7);
    assert_canceled(&mut waiting);
    let (last, request, ready) = trial(12, nullkeel_dark());
    service.reply(&last);
    let mut download = service.request(request);
    assert!(watcher.initial().is_none());
    assert!(frames.try_recv().is_err());
    picture(&mut download, &ready);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), last.catalog.active.colors);
    let update = take(&watcher);
    assert_eq!(update.saved, last);
    let picture = update.image.unwrap();
    assert_eq!(Some(picture.info), last.wallpaper);
    assert_eq!(picture.image.as_bytes(0).unwrap()[..4], [30, 20, 12, 255]);
    assert!(frames.try_recv().is_err());
}

#[test]
fn an_image_that_arrives_after_cancel_never_reaches_the_shell_or_the_frames() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let bytes = wallpaper::encode(1, 1, [0x08; 16], &[42, 43, 44, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    let mut trial = choice(9, nullkeel_light());
    trial.trial_sequence = Some(10);
    trial.wallpaper = Some(info.clone());
    event(&mut stream, 1, 9);
    service.reply(&trial);
    let mut download = service.request(Request::WallpaperPixels {
        revision: info.revision.clone(),
    });
    event(&mut stream, 2, 9);
    assert_canceled(&mut download);
    let committed = choice(9, nullkeel_dark());
    service.reply(&committed);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), committed.catalog.active.colors);
    let update = take(&watcher);
    assert_eq!(update.saved, committed);
    assert!(update.image.is_none());
    assert!(frames.try_recv().is_err());
}

#[test]
fn losing_the_launcher_drops_a_trial_before_reconnecting_and_reading_the_new_save() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let saved = choice(3, warm_paper());
    event(&mut stream, 1, 3);
    service.reply(&saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    assert_eq!(take(&watcher).saved, saved);
    let mut trial = choice(3, nullkeel_light());
    trial.trial_sequence = Some(27);
    event(&mut stream, 2, 3);
    service.reply(&trial);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), trial.catalog.active.colors);
    assert_eq!(take(&watcher).saved, trial);
    drop(stream);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    assert_eq!(take(&watcher).saved, saved);
    let mut stream = service.request(Request::WatchAppearance {});
    let latest = choice(4, nullkeel_dark());
    event(&mut stream, 1, 4);
    service.reply(&latest);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), latest.catalog.active.colors);
    assert_eq!(take(&watcher).saved, latest);
}

#[test]
fn recovery_counts_both_buffered_bytes_and_unread_socket_notices() {
    use std::io::Write;
    let service = Service::new();
    let mut stream = service.client.watch_appearance().unwrap();
    let mut source = service.request(Request::WatchAppearance {});
    source
        .write_all(b"{\"ok\":true,\"sequence\":1,\"revision\":5}\n{\"ok\":")
        .unwrap();
    assert_eq!(stream.next().unwrap().revision, Some(5));
    assert!(stream.buffered());
    source.write_all(b"true,\"sequence\":2,\"revision\":6}\n").unwrap();
    let mut burst = Vec::new();
    for revision in 7..=320 {
        writeln!(burst, "{{\"ok\":true,\"sequence\":{revision},\"revision\":{revision}}}").unwrap();
    }
    source.write_all(&burst).unwrap();
    event(&mut source, 321, 5);
    assert_eq!(stream.retire_pending(), 320);
    assert!(!stream.buffered());
    event(&mut source, 322, 321);
    assert_eq!(stream.next().unwrap().revision, Some(321));
}

#[test]
fn watch_peer_retains_a_lock_report_queued_with_the_subscription() {
    use crowbar_protocol::launcher::TrialLock;
    let service = Service::new();
    let stream = service.client.watch_appearance().unwrap();
    let report = TrialLock { locked: true };
    write_json_line(&mut stream.socket(), &report).unwrap();
    stream.socket().shutdown(std::net::Shutdown::Write).unwrap();
    let mut watch = service.request(Request::WatchAppearance {});
    let line = read_request_line(&mut watch, 128).unwrap();
    assert_eq!(serde_json::from_slice::<TrialLock>(&line).unwrap(), report);
}

#[test]
fn a_blocked_snapshot_cannot_hide_lock_and_unlock_or_lose_the_state_on_reconnect() {
    use crowbar_protocol::launcher::TrialLock;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let read = |reader: &mut std::io::BufReader<UnixStream>| {
        let bytes = crowbar_ipc::line::read_buffered_request_line(reader, 128).unwrap();
        serde_json::from_slice::<TrialLock>(&bytes).unwrap().locked
    };
    event(&mut stream, 1, 2);
    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
    let mut slow = service.request(Request::Appearance {});
    watcher.locks.set(false);
    assert!(!read(&mut reader));
    watcher.locks.set(false);
    watcher.locks.set(true);
    watcher.locks.set(false);
    assert!(read(&mut reader));
    assert!(!read(&mut reader));
    let saved = choice(2, nullkeel_dark());
    write_json_line(&mut slow, &Reply::Accepted(saved.clone())).unwrap();
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    drop(reader);
    drop(stream);
    let next = service.request(Request::WatchAppearance {});
    assert!(!read(&mut std::io::BufReader::new(next)));
}

#[gpui::test]
fn compositor_liveness_and_lock_events_reach_the_shared_watch(cx: &mut gpui::TestAppContext) {
    use crate::{compositor::Snapshot, events::Event, follow_appearance, handle_events, tests::test_model};
    use crowbar_protocol::launcher::TrialLock;
    let service = Service::new();
    let (watcher, stream, _frames) = service.start();
    let model = test_model(service.client.clone(), cx);
    cx.update(|cx| follow_appearance(model.clone(), watcher, cx));
    let mut reader = std::io::BufReader::new(stream);
    let mut check = |event: Event, locked| {
        cx.update(|cx| {
            handle_events(&model, vec![event], cx);
        });
        let bytes = crowbar_ipc::line::read_buffered_request_line(&mut reader, 128).unwrap();
        assert_eq!(
            serde_json::from_slice::<TrialLock>(&bytes).unwrap(),
            TrialLock { locked }
        );
    };
    check(Event::Snapshot(Snapshot::default()), true);
    check(
        Event::Snapshot(Snapshot {
            connected: true,
            ..Default::default()
        }),
        false,
    );
    check(Event::Lock(true), true);
    check(Event::Lock(false), false);
    check(Event::Snapshot(Snapshot::default()), true);
}

#[test]
fn losing_the_launcher_during_a_trial_preserves_the_latest_motion_choice() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let mut saved = choice(1, warm_paper());
    saved.preferences.reduced_motion = false;
    event(&mut stream, 1, 1);
    service.reply(&saved);
    frames.recv_timeout(TIMEOUT).unwrap();
    take(&watcher);
    let mut trial = choice(2, nullkeel_light());
    trial.trial_sequence = Some(1);
    trial.preferences.reduced_motion = true;
    event(&mut stream, 2, 2);
    service.reply(&trial);
    frames.recv_timeout(TIMEOUT).unwrap();
    take(&watcher);
    drop(stream);
    let fallback = take(&watcher);
    assert!(fallback.saved.preferences.reduced_motion);
    assert_eq!(fallback.saved.catalog.active, ActiveTheme::fallback());
    assert!(fallback.saved.trial_sequence.is_none());
}

#[test]
fn a_stale_reference_on_cancel_drops_the_trial_without_rolling_back_the_desktop() {
    for (event_revision, snapshot_revision) in [(3, None), (6, Some(3)), (7, Some(6))] {
        let service = Service::new();
        let (watcher, mut stream, frames) = service.start();
        let saved = choice(6, warm_paper());
        event(&mut stream, 1, 6);
        service.reply(&saved);
        assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
        assert_eq!(take(&watcher).saved, saved);
        let mut trial = choice(6, nullkeel_light());
        trial.trial_sequence = Some(8);
        event(&mut stream, 2, 6);
        service.reply(&trial);
        assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), trial.catalog.active.colors);
        assert_eq!(take(&watcher).saved, trial);
        event(&mut stream, 3, event_revision);
        if let Some(revision) = snapshot_revision {
            service.reply(&choice(revision, nullkeel_dark()));
        }
        assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
        assert_eq!(take(&watcher).saved, saved);
    }
}

#[test]
fn a_stale_reference_during_a_wallpaper_transfer_also_discards_the_pending_trial() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let saved = choice(5, warm_paper());
    event(&mut stream, 1, 5);
    service.reply(&saved);
    frames.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(take(&watcher).saved, saved);
    let mut trial = choice(5, nullkeel_light());
    trial.trial_sequence = Some(9);
    let bytes = wallpaper::encode(1, 1, [0x08; 16], &[42, 43, 44, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    trial.wallpaper = Some(info.clone());
    event(&mut stream, 2, 5);
    service.reply(&trial);
    let mut download = service.request(Request::WallpaperPixels {
        revision: info.revision,
    });
    event(&mut stream, 3, 4);
    assert_canceled(&mut download);
    assert!(frames.recv_timeout(Duration::from_millis(200)).is_err());
    event(&mut stream, 4, 6);
    let latest = choice(6, nullkeel_dark());
    service.reply(&latest);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), latest.catalog.active.colors);
    assert_eq!(take(&watcher).saved, latest);
    assert!(frames.try_recv().is_err());
}

fn refuse_reset(service: &Service, watcher: &Watch, stream: &UnixStream) {
    refuse_reset_with(service, watcher, stream, json!("Could not save"));
}

fn refuse_reset_with(service: &Service, watcher: &Watch, stream: &UnixStream, error: serde_json::Value) {
    let mut reports = std::io::BufReader::new(stream.try_clone().unwrap());
    reports.get_ref().set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut report = || crowbar_ipc::line::read_buffered_request_line(&mut reports, 128).unwrap();
    watcher.locks.set(false);
    let initial = report();
    watcher.recovery.request(
        ActiveTheme::fallback(),
        service.client.clone(),
        Some(watcher.locks.clone()),
    );
    let mut reset = service.request(Request::ResetAppearance {});
    write_json_line(&mut reset, &json!({"ok":false, "error":error})).unwrap();
    assert_eq!(report(), initial);
}

fn queued_during_recovery(picture: bool) {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let initial = choice(5, nullkeel_light());
    event(&mut stream, 1, 5);
    service.reply(&initial);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), initial.catalog.active.colors);
    assert_eq!(take(&watcher).saved, initial);
    event(&mut stream, 2, 5);
    let mut blocked = service.request(Request::Appearance {});
    let bytes = wallpaper::encode(1, 1, [0x27; 16], &[22, 43, 61, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    if picture {
        let mut loading = initial.clone();
        loading.wallpaper = Some(info.clone());
        write_json_line(&mut blocked, &Reply::Accepted(loading)).unwrap();
        blocked = service.request(Request::WallpaperPixels {
            revision: info.revision.clone(),
        });
    }
    if picture {
        picture_header(&mut blocked, &bytes);
    }
    event(&mut stream, 3, 6);
    if picture {
        assert_canceled(&mut blocked);
        blocked = service.request(Request::Appearance {});
    }
    refuse_reset(&service, &watcher, &stream);
    assert_eq!(
        frames.recv_timeout(TIMEOUT).unwrap(),
        crowbar_theme::ActiveTheme::fallback().colors
    );
    write_json_line(&mut blocked, &Reply::Accepted(&initial)).unwrap();
    event(&mut stream, 4, 6);
    service.reply(&choice(6, warm_paper()));
    assert!(frames.recv_timeout(Duration::from_millis(150)).is_err());
    assert!(watcher.initial().is_none());
    event(&mut stream, 5, 7);
    let latest = choice(7, nullkeel_light());
    service.reply(&latest);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), latest.catalog.active.colors);
    assert_eq!(take(&watcher).saved, latest);
}

#[test]
fn failed_recovery_retires_notices_queued_behind_a_snapshot() {
    queued_during_recovery(false);
}

#[test]
fn failed_recovery_retires_notices_queued_behind_a_picture() {
    queued_during_recovery(true);
}

#[test]
fn failed_recovery_discards_the_newer_picture_already_in_flight() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    event(&mut stream, 1, 5);
    service.reply(&choice(5, nullkeel_light()));
    frames.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(take(&watcher).saved.revision, 5);
    let bytes = wallpaper::encode(1, 1, [0x4a; 16], &[30, 60, 90, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    let mut incoming = choice(6, warm_paper());
    incoming.wallpaper = Some(info.clone());
    event(&mut stream, 2, 5);
    service.reply(&incoming);
    let mut download = service.request(Request::WallpaperPixels {
        revision: info.revision.clone(),
    });
    refuse_reset(&service, &watcher, &stream);
    picture(&mut download, &bytes);
    let safe = crowbar_theme::ActiveTheme::fallback().colors;
    while let Ok(painted) = frames.recv_timeout(Duration::from_millis(150)) {
        assert_eq!(painted, safe);
    }
    assert!(watcher.initial().is_none());
    event(&mut stream, 3, 7);
    let new = choice(7, nullkeel_light());
    service.reply(&new);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), new.catalog.active.colors);
    assert_eq!(take(&watcher).saved, new);
}

#[test]
fn failed_recovery_allows_a_subsequent_save_read_by_a_pre_gesture_request() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    event(&mut stream, 1, 5);
    service.reply(&choice(5, nullkeel_light()));
    frames.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(take(&watcher).saved.revision, 5);
    event(&mut stream, 2, 5);
    let mut slow = service.request(Request::Appearance {});
    event(&mut stream, 3, 6);
    refuse_reset(&service, &watcher, &stream);
    assert_eq!(
        frames.recv_timeout(TIMEOUT).unwrap(),
        crowbar_theme::ActiveTheme::fallback().colors
    );
    let saved = choice(7, warm_paper());
    write_json_line(&mut slow, &Reply::Accepted(&saved)).unwrap();
    event(&mut stream, 4, 6);
    service.reply(&choice(6, nullkeel_light()));
    assert!(frames.recv_timeout(Duration::from_millis(150)).is_err());
    assert!(watcher.initial().is_none());
    event(&mut stream, 5, 7);
    service.reply(&saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    assert_eq!(take(&watcher).saved, saved);
}

#[test]
fn failed_recovery_discards_a_snapshot_requested_before_the_gesture() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    event(&mut stream, 1, 5);
    service.reply(&choice(5, nullkeel_light()));
    frames.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(take(&watcher).saved.revision, 5);
    event(&mut stream, 2, 5);
    let mut slow = service.request(Request::Appearance {});
    refuse_reset_with(
        &service,
        &watcher,
        &stream,
        json!({"revision": 6, "message": "Cannot save"}),
    );
    let older = choice(6, warm_paper());
    write_json_line(&mut slow, &Reply::Accepted(&older)).unwrap();
    event(&mut stream, 3, 6);
    service.reply(&older);
    while let Ok(painted) = frames.recv_timeout(Duration::from_millis(150)) {
        assert_eq!(painted, crowbar_theme::ActiveTheme::fallback().colors);
    }
    assert!(watcher.initial().is_none());
    event(&mut stream, 4, 7);
    let new = choice(7, nullkeel_dark());
    service.reply(&new);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), new.catalog.active.colors);
    assert_eq!(take(&watcher).saved, new);
}

#[test]
fn failed_recovery_retries_a_refused_frame_once_without_repeating_the_save() {
    let service = Service::new();
    let (frames, rx) = mpsc::channel();
    let mut first = true;
    let watcher = watch(
        service.client.clone(),
        move |theme| {
            frames.send(theme.colors.clone()).unwrap();
            if std::mem::take(&mut first) {
                anyhow::bail!("Compositor busy");
            }
            Ok(())
        },
        |_| {},
    )
    .unwrap()
    .unwrap();
    let stream = service.request(Request::WatchAppearance {});
    refuse_reset(&service, &watcher, &stream);
    let safe = crowbar_theme::ActiveTheme::fallback().colors;
    assert_eq!(rx.try_recv().unwrap(), safe);
    assert_eq!(rx.try_recv().unwrap(), safe);
    assert!(rx.try_recv().is_err());
    assert!(!service.ready(Duration::from_millis(100)));
}

#[test]
fn failed_recovery_finishes_with_default_frames_after_a_delayed_color_command() {
    let service = Service::new();
    let (frames, rx) = mpsc::channel();
    let (started, writing) = mpsc::sync_channel(1);
    let (release, delayed) = mpsc::channel();
    let mut first = true;
    let watcher = watch(
        service.client.clone(),
        move |theme| {
            if std::mem::take(&mut first) {
                started.send(()).unwrap();
                delayed.recv_timeout(TIMEOUT).unwrap();
            }
            frames.send(theme.colors.clone()).unwrap();
            Ok(())
        },
        |_| {},
    )
    .unwrap()
    .unwrap();
    let mut stream = service.request(Request::WatchAppearance {});
    event(&mut stream, 1, 5);
    let light = choice(5, nullkeel_light());
    service.reply(&light);
    writing.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(take(&watcher).saved, light);
    watcher
        .recovery
        .request(ActiveTheme::fallback(), service.client.clone(), None);
    release.send(()).unwrap();
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), light.catalog.active.colors);
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        crowbar_theme::ActiveTheme::fallback().colors
    );
    let mut reset = service.request(Request::ResetAppearance {});
    write_json_line(&mut reset, &json!({"ok":false, "error":"Could not save"})).unwrap();
    assert!(watcher.initial().is_none());
}

#[gpui::test]
fn recovery_gesture_is_immediate_and_an_older_picture_cannot_come_back(cx: &mut gpui::TestAppContext) {
    use crate::{events::Event, follow_appearance, handle_events, tests::test_model};

    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let model = test_model(service.client.clone(), cx);
    watcher.locks.set(false);
    let mut reports = std::io::BufReader::new(stream.try_clone().unwrap());
    let mut read_lock = || crowbar_ipc::line::read_buffered_request_line(&mut reports, 128).unwrap();
    let first = read_lock();
    let mut light = choice(5, nullkeel_light());
    light.trial_sequence = Some(7);
    light.preferences.reduced_motion = false;
    crowbar_theme::typography::FontEdits {
        interface: crowbar_theme::typography::FontName::new("Nowhere Sans").ok(),
        ..Default::default()
    }
    .apply(&mut light.catalog.active.typography);
    light.catalog.active.text_size = crowbar_theme::typography::TextSize::new(20).unwrap();
    crowbar_theme::icons::IconEdits {
        treatment: Some(crowbar_theme::icons::Treatment::Solid),
        folder: Some(crowbar_theme::icons::FolderColor::Gold),
        apps: None,
    }
    .apply(&mut light.catalog.active.icons);
    event(&mut stream, 1, 5);
    service.reply(&light);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), light.catalog.active.colors);
    cx.update(|cx| follow_appearance(model.clone(), watcher, cx));
    assert!(!model.read_with(cx, |m, _| m.palette().is_dark()));
    assert_eq!(model.read_with(cx, |m, _| m.palette().mono.text_size.px()), 20);
    assert_eq!(
        model.read_with(cx, |m, _| m.palette().icons.treatment),
        crowbar_theme::icons::Treatment::Solid
    );
    event(&mut stream, 2, 5);
    let mut slow = service.request(Request::Appearance {});
    let incoming = crate::compositor::Event::ResetAppearance;
    cx.update(|cx| {
        handle_events(&model, vec![Event::from(incoming)], cx);
    });
    assert_eq!(
        frames.recv_timeout(TIMEOUT).unwrap(),
        crowbar_theme::ActiveTheme::fallback().colors
    );
    let mut reset = service.request(Request::ResetAppearance {});
    assert!(model.read_with(cx, |m, _| m.palette().is_dark()));
    assert!(!model.read_with(cx, |m, _| m.preferences.reduced_motion));
    assert!(model.read_with(cx, |m, _| m.wallpaper.is_none()));
    assert_eq!(
        model.read_with(cx, |m, _| m.palette().mono),
        crowbar_ui::UiPalette::default().mono
    );
    assert_eq!(
        model.read_with(cx, |m, _| m.palette().icons),
        crowbar_ui::UiPalette::from_active(&crowbar_theme::ActiveTheme::fallback()).icons
    );
    let older = choice(5, warm_paper());
    write_json_line(&mut slow, &Reply::Accepted(older)).unwrap();
    assert!(frames.recv_timeout(Duration::from_millis(100)).is_err());
    write_json_line(
        &mut reset,
        &json!({"ok":true, "theme_id":"nullkeel-dark", "revision":6}),
    )
    .unwrap();
    assert_eq!(read_lock(), first);
    let dark = choice(6, nullkeel_dark());
    event(&mut stream, 3, 6);
    service.reply(&dark);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), dark.catalog.active.colors);
    event(&mut stream, 4, 5);
    assert!(!service.ready(Duration::from_millis(100)));
    cx.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.preferences), dark.preferences);
}

#[test]
#[ignore = "peer for the saved appearance journey"]
fn appearance_journey_shell() {
    use crate::compositor::{
        Adapter, Compositor,
        test_support::{exchange_versions, framed, read_frame},
    };
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let (_, mut driver) = crowbar_theme::saved_appearance_fixtures::journey_account().unwrap();
    let (ours, mut peer) = UnixStream::pair().unwrap();
    let (frames, delivered) = mpsc::channel();
    std::thread::spawn(move || {
        exchange_versions(&mut peer);
        assert_eq!(read_frame(&mut peer), r#"{"op":"frame_capabilities"}"#);
        peer.write_all(&framed(include_str!(
            "../../../../compositor/tests/fixtures/shell-control/frame_capabilities.reply.json"
        )))
        .unwrap();
        loop {
            let message = read_frame(&mut peer);
            frames
                .send(serde_json::from_str::<serde_json::Value>(&message).unwrap())
                .unwrap();
            peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        }
    });
    let compositor = Compositor::new(ours, None).unwrap();
    let launcher = LauncherClient::with_socket(std::env::current_dir().unwrap().join("shell"));
    let watcher = watch(launcher, move |theme| compositor.set_frames(theme), |_| {})
        .unwrap()
        .unwrap();
    watcher.locks.set(false);
    let mut last = None;
    while let Ok(update) = watcher.updates.recv_blocking() {
        let state = update.saved;
        let active = state.catalog.active;
        let icons = active.icons.treatment;
        let cursor = active.cursor;
        let current = (active.colors.clone(), active.contrast, active.visuals, icons, cursor);
        if last.as_ref() != Some(&current) {
            let colors = &active.colors;
            let frame = active.contrast.surface_style(active.visuals);
            assert_eq!(
                delivered.recv_timeout(TIMEOUT).unwrap(),
                json!({
                    "op": "set_frame_style", "version": 1, "focused": crowbar_theme::hex(colors.focus),
                    "unfocused": crowbar_theme::hex(colors.line), "background": crowbar_theme::hex(colors.canvas),
                    "agent": crowbar_theme::hex(colors.agent()),
                    "border": frame.frame_border, "radius": frame.corners, "shadow": frame.shadow,
                    "opacity": 100, "icons": icons,
                    "cursor_family": cursor.family, "cursor_size": cursor.size,
                })
            );
            last = Some(current);
        }
        assert_eq!(state.wallpaper.as_ref(), update.image.as_ref().map(|image| &image.info));
        let pixels = update
            .image
            .map(|image| format!("{:x}", Sha256::digest(image.image.as_bytes(0).unwrap())));
        let report = json!({
            "revision": state.revision, "trial": state.trial_sequence.is_some(),
            "motion": state.preferences.reduced_motion, "active": active, "pixels": pixels,
        });
        writeln!(driver, "{report}").unwrap();
    }
}

#[test]
fn a_retired_trial_already_in_the_queue_cannot_reach_the_shell() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    event(&mut stream, 1, 3);
    let saved = choice(3, nullkeel_dark());
    service.reply(&saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    assert_eq!(take(&watcher).saved, saved);
    let mut earlier = choice(3, nullkeel_light());
    earlier.trial_sequence = Some(4);
    let preview = watcher.recovery.preview();
    preview.recorder().record(4);
    event(&mut stream, 2, 3);
    service.reply(&earlier);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), earlier.catalog.active.colors);
    drop(preview);
    assert!(watcher.initial().is_none());
    event(&mut stream, 3, 3);
    service.reply(&saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    assert_eq!(take(&watcher).saved, saved);
}

#[test]
fn retiring_a_trial_interrupts_its_download_before_the_next_watch_event() {
    use crowbar_theme::wallpaper;
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    event(&mut stream, 1, 3);
    let saved = choice(3, nullkeel_dark());
    service.reply(&saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    assert_eq!(take(&watcher).saved, saved);
    let bytes = wallpaper::encode(1, 1, [9; 16], &[10, 20, 30, 255]).unwrap();
    let info = wallpaper::decode(&bytes).unwrap().0;
    let mut trial = choice(3, nullkeel_light());
    trial.trial_sequence = Some(10);
    trial.wallpaper = Some(info.clone());
    let preview = watcher.recovery.preview();
    preview.recorder().record(10);
    event(&mut stream, 2, 3);
    service.reply(&trial);
    let mut download = service.request(Request::WallpaperPixels {
        revision: info.revision.clone(),
    });
    drop(preview);
    assert_canceled(&mut download);
    assert!(frames.recv_timeout(Duration::from_millis(100)).is_err());
    assert!(watcher.initial().is_none());
    let mut external = choice(3, warm_paper());
    external.trial_sequence = Some(11);
    event(&mut stream, 3, 3);
    service.reply(&external);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), external.catalog.active.colors);
    assert_eq!(take(&watcher).saved, external);
}

#[test]
fn a_retired_trial_from_an_old_watch_cannot_hide_the_first_trial_after_restart() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    event(&mut stream, 1, 3);
    let saved = choice(3, nullkeel_dark());
    service.reply(&saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    assert_eq!(take(&watcher).saved, saved);
    let old = watcher.recovery.preview();
    old.recorder().record(18);
    assert!(!watcher.recovery.accepts_trial(1, false));
    assert!(old.current());
    drop(stream);
    let mut fresh = service.request(Request::WatchAppearance {});
    event(&mut fresh, 1, 3);
    let mut new_trial = choice(3, nullkeel_light());
    new_trial.trial_sequence = Some(1);
    let mut request = service.request(Request::Appearance {});
    assert!(!old.current());
    drop(old);
    assert!(watcher.recovery.accepts_trial(1, false));
    write_json_line(&mut request, &Reply::Accepted(&new_trial)).unwrap();
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), new_trial.catalog.active.colors);
    assert_eq!(take(&watcher).saved, new_trial);
}

#[test]
fn a_retired_trial_recorded_after_dismissal_blocks_retries_and_preserves_a_newer_preview() {
    let gate = Recovery::default();
    let earlier = gate.preview();
    let recorder = earlier.recorder();
    drop(earlier);
    recorder.record(4);
    assert!(!gate.accepts_trial(4, false));
    let next = gate.preview();
    next.recorder().record(8);
    assert!(!gate.accepts_trial(7, false));
    assert!(gate.accepts_trial(8, false));
    drop(next);
    assert!(!gate.accepts_trial(8, false));
    assert!(gate.accepts_trial(9, false));
}

#[test]
fn a_retired_trial_and_pending_request_expire_as_soon_as_the_watch_disconnects() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let saved = choice(3, nullkeel_dark());
    event(&mut stream, 1, 3);
    service.reply(&saved);
    assert_eq!(take(&watcher).saved, saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    let old = watcher.recovery.preview();
    old.recorder().record(20);
    let pending = watcher.recovery.preview();
    let mut shown = choice(3, nullkeel_light());
    shown.trial_sequence = Some(20);
    event(&mut stream, 2, 3);
    service.reply(&shown);
    assert_eq!(take(&watcher).saved, shown);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), shown.catalog.active.colors);
    drop(stream);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    assert_eq!(take(&watcher).saved, saved);
    assert!(!old.current());
    assert!(!pending.current());
    let replacement = watcher.recovery.preview();
    replacement.recorder().record(1);
    assert!(replacement.current());
    let mut fresh = service.request(Request::WatchAppearance {});
    shown.trial_sequence = Some(1);
    shown.requires_receipt = true;
    event(&mut fresh, 1, 3);
    service.reply(&shown);
    assert_eq!(take(&watcher).saved, shown);
    assert!(replacement.current());
    drop(old);
    assert!(watcher.recovery.accepts_trial(1, false));
}

#[test]
fn an_early_switcher_publication_waits_for_a_receipt_then_rereads_the_current_choice() {
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    watcher.locks.set(false);
    let read_refresh = |stream: &mut UnixStream| {
        let msg = read_request_line(stream, 128).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&msg).unwrap(),
            json!({"locked":false})
        );
    };
    read_refresh(&mut stream);
    event(&mut stream, 1, 3);
    let saved = choice(3, nullkeel_dark());
    service.reply(&saved);
    assert_eq!(take(&watcher).saved, saved);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), saved.catalog.active.colors);
    let first = watcher.recovery.preview();
    first.recorder().record(1);
    let pending = watcher.recovery.preview();
    let mut earlier = choice(3, nullkeel_light());
    earlier.trial_sequence = Some(2);
    earlier.requires_receipt = true;
    event(&mut stream, 2, 3);
    service.reply(&earlier);
    assert!(frames.recv_timeout(Duration::from_millis(100)).is_err());
    assert!(watcher.initial().is_none());
    let until = std::time::Instant::now() + TIMEOUT;
    while first.current() {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(Duration::from_millis(1));
    }
    pending.recorder().record(2);
    read_refresh(&mut stream);
    event(&mut stream, 3, 3);
    let mut current = earlier;
    current.preferences.reduced_motion = false;
    service.reply(&current);
    assert_eq!(take(&watcher).saved, current);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), current.catalog.active.colors);
    assert!(pending.current());
    assert!(!service.ready(Duration::from_millis(100)));
}

#[test]
fn a_retired_trial_in_the_old_watch_queue_cannot_advance_the_new_watch_counter() {
    let gate = Recovery::default();
    let mut queued = choice(7, nullkeel_light());
    queued.trial_sequence = Some(28);
    queued.requires_receipt = true;
    assert!(!gate.accepts_snapshot(&queued));
    let fresh = gate.preview();
    fresh.recorder().record(1);
    assert!(fresh.current());
    queued.trial_sequence = Some(1);
    assert!(gate.accepts_snapshot(&queued));
}

#[gpui::test]
fn icon_choices_reach_the_shell_and_clear_with_the_saved_choice(cx: &mut gpui::TestAppContext) {
    use crate::{apply_appearance, tests::test_model};
    use crowbar_theme::icons::{FolderColor, IconEdits, Treatment};

    let service = Service::new();
    let (watcher, mut stream, _frames) = service.start();
    let model = test_model(service.client.clone(), cx);
    let mut saved = choice(1, nullkeel_dark());
    IconEdits {
        treatment: Some(Treatment::Duotone),
        folder: Some(FolderColor::Rose),
        apps: None,
    }
    .apply(&mut saved.catalog.active.icons);
    event(&mut stream, 1, 1);
    service.reply(&saved);
    cx.update(|cx| assert!(apply_appearance(&model, take(&watcher), cx)));
    let palette = model.read_with(cx, |m, _| m.palette().ui);
    assert_eq!(palette.icons.treatment, Treatment::Duotone);
    assert_eq!(palette.icons.folder, palette.folder_ink(FolderColor::Rose));
    event(&mut stream, 2, 2);
    service.reply(&choice(2, nullkeel_dark()));
    cx.update(|cx| assert!(apply_appearance(&model, take(&watcher), cx)));
    let reset = model.read_with(cx, |m, _| m.palette().ui);
    assert_eq!(reset.icons.treatment, Treatment::Outline);
    assert_eq!(reset.icons.folder, reset.folder_ink(FolderColor::Accent));
}

fn check_frame_changes<E>(steps: impl IntoIterator<Item = (u64, E, bool)>, apply: impl Fn(&mut ActiveTheme, E)) {
    let service = Service::new();
    let (writer, frames) = mpsc::channel();
    let watcher = watch(
        service.client.clone(),
        move |theme| {
            writer.send(theme.clone()).unwrap();
            Ok(())
        },
        |_| {},
    )
    .unwrap()
    .unwrap();
    let mut stream = service.request(Request::WatchAppearance {});
    let mut saved = choice(1, nullkeel_dark());
    let mut expected = Vec::new();
    for (step, edit, changed) in steps {
        apply(&mut saved.catalog.active, edit);
        saved.revision = step;
        event(&mut stream, step, step);
        service.reply(&saved);
        assert_eq!(take(&watcher).saved, saved);
        if changed {
            expected.push(saved.catalog.active.clone());
        }
    }
    drop(watcher);
    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    assert_eq!(frames.try_iter().collect::<Vec<_>>(), expected);
}

#[test]
fn frames_follow_only_the_symbol_treatment() {
    use crowbar_theme::icons::{FolderColor, IconEdits, Treatment};

    let steps = [
        (1, IconEdits::default(), true),
        (
            2,
            IconEdits {
                folder: Some(FolderColor::Blue),
                ..Default::default()
            },
            false,
        ),
        (
            3,
            IconEdits {
                treatment: Some(Treatment::Solid),
                ..Default::default()
            },
            true,
        ),
        (
            4,
            IconEdits {
                treatment: Some(Treatment::Solid),
                folder: Some(FolderColor::Gold),
                apps: None,
            },
            false,
        ),
    ];
    check_frame_changes(steps, |active, edit| edit.apply(&mut active.icons));
}

#[test]
fn fulcrum_receives_only_cursor_changes() {
    use crowbar_theme::cursor::{CursorEdits, Family, Size};

    let steps = [
        (1, CursorEdits::default(), true),
        (
            2,
            CursorEdits {
                family: Some(Family::Solid),
                ..Default::default()
            },
            true,
        ),
        (
            3,
            CursorEdits {
                family: Some(Family::Solid),
                ..Default::default()
            },
            false,
        ),
        (
            4,
            CursorEdits {
                size: Some(Size::try_from(32).unwrap()),
                ..Default::default()
            },
            true,
        ),
    ];
    check_frame_changes(steps, |active, edit| edit.apply(&mut active.cursor));
}

#[gpui::test]
fn recovery_shows_nullkeel_dark_and_keeps_the_motion_choice_before_the_launcher_can_answer(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{events::Event, follow_appearance, handle_events, tests::test_model};
    let service = Service::new();
    let (watcher, mut stream, frames) = service.start();
    let model = test_model(service.client.clone(), cx);
    let mut light = choice(1, high_contrast_light());
    light.preferences.reduced_motion = false;
    event(&mut stream, 1, 1);
    service.reply(&light);
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), light.catalog.active.colors);
    cx.update(|cx| follow_appearance(model.clone(), watcher, cx));
    cx.update(|cx| handle_events(&model, vec![Event::ResetAppearance], cx));
    let expected = nullkeel_dark().colors;
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), expected);
    let mut reset = service.request(Request::ResetAppearance {});
    model.read_with(cx, |m, _| {
        assert!(!m.preferences.reduced_motion);
        assert_eq!(m.palette().canvas, expected.canvas);
        assert_eq!(m.palette().focus, expected.focus);
    });
    write_json_line(&mut reset, &json!({"ok":false,"error":"Unavailable"})).unwrap();
}

#[gpui::test]
fn a_replaced_picture_leaves_the_lock_screen_before_the_next_one_has_arrived(cx: &mut gpui::TestAppContext) {
    use crate::{
        apply_appearance,
        events::Event,
        handle_events,
        lock::{set_lock_screen, sign_in_screen},
        tests::test_model,
    };
    use crowbar_theme::wallpaper::{self, Info};
    let made = |mark: u8| {
        let bytes = wallpaper::encode(1, 1, [mark; 16], &[mark, 60, 90, 255]).unwrap();
        (wallpaper::decode(&bytes).unwrap().0, bytes)
    };
    let (private, next) = (made(1), made(2));
    for (own, locked_before, last, preview) in [
        (false, false, 4, false),
        (false, true, 4, false),
        (true, false, 4, false),
        (true, true, 4, false),
        (false, false, 0, false),
        (false, false, 4, true),
        (false, true, 4, true),
    ] {
        let service = Service::new();
        let (heard, news) = mpsc::channel();
        let watcher = watch(
            service.client.clone(),
            |_| Ok(()),
            move |news| heard.send(news).unwrap(),
        );
        let watcher = watcher.unwrap().unwrap();
        let mut stream = service.request(Request::WatchAppearance {});
        let model = test_model(service.client.clone(), cx);
        model.update(cx, |m, _| m.snapshot.connected = true);
        cx.update(|cx| cx.set_global(watcher.recovery.clone()));
        let ask = |info: &Info| {
            service.request(Request::WallpaperPixels {
                revision: info.revision.clone(),
            })
        };
        let shown = |cx: &gpui::TestAppContext| {
            model.read_with(cx, |m, _| {
                let image = m.lock_faces.face((1920., 1080.), 1920.)?.wallpaper.image.clone();
                Some(image?.0.as_bytes(0).unwrap()[2])
            })
        };
        let settle = |cx: &mut gpui::TestAppContext, update: Update, revision: u64| {
            assert_eq!(update.saved.revision, revision);
            cx.update(|cx| {
                assert!(apply_appearance(&model, update, cx));
                cx.refresh_windows();
            });
            cx.run_until_parked();
        };
        let mut selection = choice(1, nullkeel_light());
        if own {
            selection.catalog.active.lock_screen.wallpaper = Some(crowbar_theme::lock_screen::LockWallpaper::default());
        }
        let select = |selection: &mut Appearance, info: &Info| {
            selection.revision += 1;
            *(if own {
                &mut selection.lock_wallpaper
            } else {
                &mut selection.wallpaper
            }) = Some(info.clone());
        };
        select(&mut selection, &private.0);
        event(&mut stream, 1, 2);
        service.reply(&selection);
        picture(&mut ask(&private.0), &private.1);
        settle(cx, take(&watcher), 2);
        assert_eq!(shown(cx), Some(1));
        if locked_before {
            cx.update(|cx| set_lock_screen(&model, true, cx));
            cx.run_until_parked();
        }
        selection.revision = 3;
        selection.preferences.reduced_motion = false;
        event(&mut stream, 2, 3);
        service.reply(&selection);
        assert_eq!(news.recv_timeout(TIMEOUT).unwrap(), News::Saved);
        let queued = take(&watcher);
        select(&mut selection, &next.0);
        selection.revision = last;
        selection.catalog.active.colors = warm_paper().colors;
        if preview {
            event(&mut stream, 3, last);
            service.reply(&Appearance {
                trial_sequence: Some(1),
                wallpaper: None,
                ..selection.clone()
            });
            assert_eq!(news.recv_timeout(TIMEOUT).unwrap(), News::Saved);
        }
        event(&mut stream, 4, last);
        service.reply(&selection);
        let mut held = ask(&next.0);
        assert_eq!(news.recv_timeout(TIMEOUT).unwrap(), News::Saved);
        cx.update(|cx| {
            if locked_before {
                handle_events(&model, vec![Event::AppearanceSaved], cx);
            } else {
                set_lock_screen(&model, true, cx);
            }
        });
        assert_eq!(shown(cx), None);
        settle(cx, queued, 3);
        assert_eq!(shown(cx), None, "own: {own}, locked before: {locked_before}");
        let window = cx.update(|cx| sign_in_screen(&model, cx)).unwrap().into();
        cx.simulate_window_resize(window, gpui::size(gpui::px(1920.), gpui::px(1080.)));
        let quads = cx.update(|cx| {
            let draw = |_, window: &mut gpui::Window, cx: &mut gpui::App| {
                window.draw(cx).clear(cx);
                window.painted_quads()
            };
            window.update(cx, draw).unwrap()
        });
        let canvas = gpui::rgb(warm_paper().colors.canvas).into();
        assert_eq!(quads[0].background.as_solid(), Some(canvas));
        picture(&mut held, &next.1);
        let mut arrived = take(&watcher);
        while arrived.saved.trial_sequence.is_some() {
            settle(cx, arrived, last);
            assert_eq!(shown(cx), None);
            arrived = take(&watcher);
        }
        settle(cx, arrived, last);
        assert_eq!(shown(cx), Some(2));
        cx.update(|cx| set_lock_screen(&model, false, cx));
    }
}
