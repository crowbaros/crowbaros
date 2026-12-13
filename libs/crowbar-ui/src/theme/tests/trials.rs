// SPDX-License-Identifier: MIT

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
    write_json_line(stream, &Reply::Accepted(TrialPalette { sequence, active })).unwrap();
}

#[test]
fn native_trials_follow_the_saved_studio_switch_and_cancel_to_the_latest_choice() {
    let fx = TempStore::new("native-preview");
    let socket = fx.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let (theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket));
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
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(path));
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
    let (_theme, rx) = UserTheme::prepare_with_socket(Ok(ThemeWatcher::new(fx.store.clone()).unwrap()), Some(socket));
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
    let pair = super::super::trials::Shared::new(watcher.revision(), watcher.current(), tx);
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
    assert!(pair.saved(None, ActiveTheme::fallback()));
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
