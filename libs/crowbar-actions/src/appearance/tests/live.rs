// SPDX-License-Identifier: MIT

use super::{Fixture, LiveEdit, LivePreview, ONE_BLUE_PIXEL_PNG, ONE_ORANGE_PIXEL_PNG, preview_fixture};
use crate::appearance::{
    AppearancePaths,
    library::{PictureUse, WorkingTheme},
};
use crowbar_theme::{Appearance, wallpaper};
use std::{fs, io::ErrorKind, os::unix::net::UnixListener, sync::mpsc, time::Duration};

fn studied(fx: &Fixture, paths: &AppearancePaths, name: &str, image: &[u8]) -> WorkingTheme {
    let mut theme = WorkingTheme::blank();
    theme
        .picture(paths, &fx.picture(name, image), PictureUse::Study)
        .unwrap();
    theme
}

#[test]
fn color_edits_reuse_the_displayed_wallpaper_and_another_picture_replaces_it() {
    let fx = Fixture::new();
    let path = fx.root.join("s");
    let listener = UnixListener::bind(&path).unwrap();
    let paths = fx.paths.clone().with_launcher_socket(path);
    let saved = fx.revision();
    let (tx, rx) = mpsc::channel();
    let mut preview = LivePreview::new(move || {
        let _ = tx.send(());
    });
    let mut show = |theme: &WorkingTheme| {
        let next = preview_fixture::receive(&listener);
        preview.update(&paths, Some(LiveEdit::design(theme)));
        rx.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(preview.showing());
        next.join().unwrap()
    };
    let mut theme = studied(&fx, &paths, "first.png", &ONE_BLUE_PIXEL_PNG);
    let mut prior: Option<preview_fixture::Preview> = None;
    for tone in [Appearance::Light, Appearance::Dark, Appearance::Light] {
        theme.set_tone(tone);
        let shown = show(&theme);
        assert_eq!(shown.edit.active.appearance, tone);
        assert!(shown.edit.active.background_revision.is_some());
        if let Some(last) = prior.take() {
            assert_eq!(
                last.edit.active.background_revision,
                shown.edit.active.background_revision
            );
            assert_eq!(last.pixels, shown.pixels);
            last.assert_released();
        }
        prior = Some(shown);
    }
    let shown = show(&studied(&fx, &paths, "second.png", &ONE_ORANGE_PIXEL_PNG));
    assert_eq!(wallpaper::decode(&shown.pixels).unwrap().1, [200, 100, 10, 255]);
    prior.unwrap().assert_released();
    assert_eq!(fx.revision().choice(), saved.choice());
}

#[test]
fn a_picture_whose_file_changed_before_it_was_shown_is_refused() {
    let fx = Fixture::new();
    let path = fx.root.join("s");
    let listener = UnixListener::bind(&path).unwrap();
    let paths = fx.paths.clone().with_launcher_socket(path);
    let saved = fx.revision();
    let (tx, rx) = mpsc::channel();
    let mut preview = LivePreview::new(move || {
        let _ = tx.send(());
    });
    let first = studied(&fx, &paths, "first.png", &ONE_BLUE_PIXEL_PNG);
    let changed = studied(&fx, &paths, "second.png", &ONE_ORANGE_PIXEL_PNG);
    fs::write(fx.root.join("second.png"), ONE_BLUE_PIXEL_PNG).unwrap();
    let next = preview_fixture::receive(&listener);
    preview.update(&paths, Some(LiveEdit::design(&first)));
    rx.recv_timeout(Duration::from_secs(30)).unwrap();
    let shown = next.join().unwrap();
    preview.update(&paths, Some(LiveEdit::design(&changed)));
    rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(!preview.showing());
    shown.assert_released();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert_eq!(fx.revision().choice(), saved.choice());
}

#[test]
fn a_newer_edit_and_cancel_interrupt_an_unanswered_launcher_request() {
    use crowbar_ipc::line::read_bounded_line;
    use std::io::Read;
    let fx = Fixture::new();
    let path = fx.root.join("s");
    let listener = UnixListener::bind(&path).unwrap();
    let paths = fx.paths.clone().with_launcher_socket(path);
    let saved = fx.revision();
    let mut theme = WorkingTheme::blank();
    let (tx, rx) = mpsc::channel();
    let mut preview = LivePreview::new(move || {
        let _ = tx.send(());
    });
    let mut waiting = |preview: &mut LivePreview, tone| {
        theme.set_tone(tone);
        preview.update(&paths, Some(LiveEdit::design(&theme)));
        let (socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        read_bounded_line(&socket, 512).unwrap();
        socket
    };
    let mut first = waiting(&mut preview, Appearance::Light);
    let mut second = waiting(&mut preview, Appearance::Dark);
    assert_eq!(first.read(&mut [0]).unwrap(), 0);
    preview.cancel();
    assert_eq!(second.read(&mut [0]).unwrap(), 0);
    let fresh = preview_fixture::receive(&listener);
    preview.update(&paths, Some(LiveEdit::design(&theme)));
    rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(preview.showing());
    let shown = fresh.join().unwrap();
    assert_eq!(shown.edit.active.colors, theme.colors());
    drop(preview);
    shown.assert_released();
    assert_eq!(fx.revision().choice(), saved.choice());
}
