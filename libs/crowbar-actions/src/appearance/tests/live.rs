// SPDX-License-Identifier: MIT

use super::{Fixture, LiveEdit, LivePreview, preview_background, preview_fixture, revision, save_own_themes};
use std::{os::unix::net::UnixListener, sync::mpsc, time::Duration};

#[test]
fn a_thumbnail_arriving_during_a_subsequent_edit_reuses_the_displayed_wallpaper() {
    let fx = Fixture::new("cache");
    save_own_themes(&fx);
    let path = fx.root.join("s");
    let listener = UnixListener::bind(&path).unwrap();
    let paths = fx.paths.clone().with_launcher_socket(path);
    let saved = revision(&fx);
    let active = saved.choice().active_without_path();
    let theme = paths.theme_store().get_theme("fixture").unwrap();
    let name = "first.png";
    let digest = preview_background(&paths, &theme, name).unwrap().digest;
    let (tx, rx) = mpsc::channel();
    let mut preview = LivePreview::new(move || {
        let _ = tx.send(());
    });
    let mut prior: Option<preview_fixture::Preview> = None;
    for (index, review) in [None, Some(digest), None, Some(digest)].into_iter().enumerate() {
        let next = preview_fixture::receive(&listener);
        let edit = LiveEdit::settings(
            saved.choice().revision(),
            active.clone(),
            active.clone(),
            index % 2 == 0,
        )
        .catalog(&theme, name, review);
        preview.update(&paths, Some(edit));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(preview.showing());
        let show = next.join().unwrap();
        assert_eq!(show.edit.settings.reduced_motion, index % 2 == 0);
        assert!(show.edit.active.background_revision.is_some());
        if let Some(last) = prior.take() {
            assert_eq!(
                last.edit.active.background_revision,
                show.edit.active.background_revision
            );
            assert_eq!(last.pixels, show.pixels);
            last.assert_released();
        }
        prior = Some(show);
    }
    preview.update(
        &paths,
        Some(
            LiveEdit::settings(saved.choice().revision(), active.clone(), active, true).catalog(
                &theme,
                name,
                Some([0; 32]),
            ),
        ),
    );
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!preview.showing());
    prior.unwrap().assert_released();
    assert_eq!(revision(&fx).choice(), saved.choice());
}

#[test]
fn a_newer_edit_and_cancel_interrupt_an_unanswered_launcher_request() {
    use crowbar_ipc::line::read_bounded_line;
    use std::io::Read;
    let fx = Fixture::new("burst");
    let path = fx.root.join("s");
    let listener = UnixListener::bind(&path).unwrap();
    let paths = fx.paths.clone().with_launcher_socket(path);
    let saved = revision(&fx);
    let mut active = saved.choice().active_without_path();
    let (tx, rx) = mpsc::channel();
    let mut preview = LivePreview::new(move || {
        let _ = tx.send(());
    });
    let mut waiting = |preview: &mut LivePreview| {
        active.generation += 1;
        let edit = LiveEdit::settings(saved.choice().revision(), active.clone(), active.clone(), true);
        preview.update(&paths, Some(edit));
        let (socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        read_bounded_line(&socket, 512).unwrap();
        socket
    };
    let mut first = waiting(&mut preview);
    let mut second = waiting(&mut preview);
    assert_eq!(first.read(&mut [0]).unwrap(), 0);
    preview.cancel();
    assert_eq!(second.read(&mut [0]).unwrap(), 0);
    let fresh = preview_fixture::receive(&listener);
    let edit = LiveEdit::settings(saved.choice().revision(), active.clone(), active.clone(), false);
    preview.update(&paths, Some(edit));
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(preview.showing());
    let shown = fresh.join().unwrap();
    assert!(!shown.edit.settings.reduced_motion);
    assert_eq!(shown.edit.active, active);
    drop(preview);
    shown.assert_released();
    assert_eq!(revision(&fx).choice(), saved.choice());
}
