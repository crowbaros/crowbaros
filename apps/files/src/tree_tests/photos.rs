// SPDX-License-Identifier: MIT
use super::{
    named::{browser, press},
    *,
};
use crate::{
    fs_model::test_support::wait_for_a_later_time,
    photo::{
        PhotoJob,
        test_support::{PHOTO, Reader, photo_sized},
    },
};
use crowbar_ui::assert_window_tree;
use gpui::{TestAppContext, VisualTestContext, size};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::channel,
    },
    time::{Duration, Instant},
};

const SHOWN: &str = "Preview of beach.HEIC";
const LOADING: &str = "Loading preview…";

fn photos(folder: &Path, files: &[(&str, &[u8])]) {
    fs::write(folder.join("a.txt"), "Text").unwrap();
    for (name, file) in files {
        fs::write(folder.join(name), file).unwrap();
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    folder: &Path,
) -> (gpui::Entity<FilesApp>, Arc<Reader>, &'a mut VisualTestContext) {
    let (app, win) = browser(cx, folder);
    let reader = Arc::new(Reader::default());
    win.update(|_, cx| app.update(cx, |app, _| app.controller.set_launcher(reader.clone())));
    click_control(win, Role::Button, "Inspector");
    (app, reader, win)
}

fn started(app: &gpui::Entity<FilesApp>, win: &mut VisualTestContext, change: impl FnOnce(&mut FilesApp)) -> PhotoJob {
    win.update(|_, cx| {
        app.update(cx, |app, cx| {
            change(app);
            cx.notify();
            app.controller.sync_photo_job().unwrap()
        })
    })
}

fn finish(app: &gpui::Entity<FilesApp>, win: &mut VisualTestContext, job: PhotoJob) {
    let (serial, outcome) = (job.serial, job.run());
    win.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(app.controller.photo.finish(serial, outcome));
            cx.notify();
        });
    });
}

fn drawn(win: &mut VisualTestContext, place: &'static str) -> (f32, f32) {
    let place = win.debug_bounds(place).unwrap().size;
    (f32::from(place.width), f32::from(place.height))
}

#[gpui::test]
fn a_heic_photo_shows_in_the_inspector_and_in_quick_preview(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    photos(dir.path(), &[("beach.HEIC", PHOTO), ("cliff.heic", PHOTO)]);
    let (app, reader, win) = open(cx, dir.path());
    assert!(assert_window_tree(win).find(Role::Image, SHOWN).is_none());

    click_control(win, Role::ListBoxOption, "beach.HEIC");
    let tree = assert_window_tree(win);
    tree.assert_visible(Role::Image, SHOWN);
    assert!(
        tree.find(Role::Button, "Pin as wallpaper").is_none(),
        "a photo cannot be pinned"
    );
    assert_eq!(reader.paths(), [dir.path().join("beach.HEIC")]);
    let picture = win.update(|_, cx| {
        let photo = &app.read(cx).controller.photo;
        photo.picture(&dir.path().join("beach.HEIC")).unwrap()
    });
    assert_eq!(picture.size(0), size(960.into(), 1280.into()), "as Viewer turned it");

    press(win, "space");
    assert_window_tree(win).assert_visible(Role::Image, SHOWN);
    assert_eq!(reader.paths().len(), 1, "the inspector's copy is shown again");
    press(win, "escape");
    press(win, "down");
    let tree = assert_window_tree(win);
    tree.assert_visible(Role::Image, "Preview of cliff.heic");
    assert!(tree.find(Role::Image, SHOWN).is_none());
    press(win, "home");
    let tree = assert_window_tree(win);
    assert!(tree.controls.iter().all(|control| control.role != Role::Image));
}

#[gpui::test]
fn quick_preview_reads_a_photo_with_the_inspector_closed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    photos(dir.path(), &[("beach.HEIC", PHOTO)]);
    let (app, reader, win) = open(cx, dir.path());
    press(win, "ctrl-i");
    press(win, "end");
    assert!(reader.paths().is_empty());
    press(win, "space");
    assert_window_tree(win).assert_visible(Role::Image, SHOWN);
    assert_eq!(reader.paths(), [dir.path().join("beach.HEIC")]);
    press(win, "escape");
    assert!(assert_window_tree(win).find(Role::Image, SHOWN).is_none());

    let job = started(&app, win, |app| {
        assert!(app.controller.toggle_quick_preview().is_none());
    });
    assert_window_tree(win).assert_visible(Role::Status, LOADING);
    finish(&app, win, job);
    let ready = assert_window_tree(win);
    assert!(ready.find(Role::Status, LOADING).is_none());
    ready.assert_visible(Role::Image, SHOWN);
}

#[gpui::test]
fn the_inspector_says_a_photo_is_loading_until_it_shows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    photos(dir.path(), &[("beach.HEIC", PHOTO), ("text.heic", b"Text")]);
    let (app, _, win) = open(cx, dir.path());
    for (row, name, shows) in [(1, "beach.HEIC", true), (2, "text.heic", false)] {
        let job = started(&app, win, |app| app.controller.pane_mut().select(row, false, false));
        let loading = assert_window_tree(win);
        loading.assert_visible(Role::Status, LOADING);
        assert!(loading.find(Role::Image, SHOWN).is_none());
        finish(&app, win, job);
        let ready = assert_window_tree(win);
        assert!(ready.find(Role::Status, LOADING).is_none(), "{name}");
        assert_eq!(ready.find(Role::Image, SHOWN).is_some(), shows, "{name}");
    }
}

#[gpui::test]
fn a_photo_that_could_not_be_read_is_read_again_only_once_its_file_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    photos(dir.path(), &[("beach.HEIC", PHOTO)]);
    let (app, _, win) = open(cx, dir.path());
    let failing = Arc::new(Reader {
        size: (9000, 9000),
        ..Reader::default()
    });
    win.update(|_, cx| app.update(cx, |app, _| app.controller.set_launcher(failing.clone())));
    for key in ["down", "f5", "ctrl-h", "f5"] {
        press(win, key);
        let tree = assert_window_tree(win);
        assert!(tree.find(Role::Status, LOADING).is_none(), "{key}");
        assert!(tree.find(Role::Image, SHOWN).is_none(), "{key}");
        assert_eq!(failing.paths().len(), 1, "{key}");
    }
    let job = started(&app, win, |app| app.controller.photo.recheck());
    assert!(assert_window_tree(win).find(Role::Status, LOADING).is_none());
    finish(&app, win, job);

    let photo = dir.path().join("beach.HEIC");
    wait_for_a_later_time(&photo);
    fs::write(&photo, photo_sized(48, 48)).unwrap();
    let working = Arc::new(Reader::default());
    win.update(|_, cx| app.update(cx, |app, _| app.controller.set_launcher(working.clone())));
    press(win, "f5");
    assert_window_tree(win).assert_visible(Role::Image, SHOWN);
    assert_eq!(working.paths().len(), 1);
}

#[gpui::test]
fn wallpaper_and_theme_shortcuts_say_what_a_heic_photo_cannot_be(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    photos(dir.path(), &[("beach.HEIC", PHOTO)]);
    let (_, _, win) = open(cx, dir.path());
    press(win, "down");
    for (key, reason) in [
        (
            "ctrl-shift-w",
            "HEIC photos cannot be pinned as wallpaper. Choose a JPEG or PNG picture.",
        ),
        (
            "ctrl-shift-p",
            "HEIC photos cannot be made into a theme. Choose a JPEG or PNG picture.",
        ),
    ] {
        press(win, key);
        let tree = assert_window_tree(win);
        tree.assert_visible(Role::Alert, reason);
        tree.assert_visible(Role::Image, SHOWN);
    }
}

#[gpui::test]
fn quitting_stops_the_read_and_waits_for_it_to_end(cx: &mut TestAppContext) {
    for close_window in [false, true] {
        quit_during_a_read(&mut cx.new_app(), close_window);
    }
}

fn quit_during_a_read(cx: &mut TestAppContext, close_window: bool) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    photos(dir.path(), &[("beach.HEIC", PHOTO)]);
    let (app, _, win) = open(cx, dir.path());
    let (begun, begins) = channel();
    let ended = Arc::new(AtomicBool::new(false));
    let ending = Arc::clone(&ended);
    let reader = Reader {
        meanwhile: Box::new(move |cancelled| {
            begun.send(()).unwrap();
            let by = Instant::now() + Duration::from_secs(30);
            while !cancelled.load(Ordering::Acquire) && Instant::now() < by {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(100));
            ending.store(cancelled.load(Ordering::Acquire), Ordering::Release);
        }),
        ..Reader::default()
    };
    let job = started(&app, win, |app| {
        app.controller.set_launcher(Arc::new(reader));
        app.controller.pane_mut().select(1, false, false);
    });
    let read = std::thread::spawn(move || job.run());
    begins.recv_timeout(Duration::from_secs(30)).unwrap();
    drop(app);
    if close_window {
        win.update(|window, _| window.remove_window());
        assert!(!ended.load(Ordering::Acquire));
    }
    win.cx.quit();
    assert!(ended.load(Ordering::Acquire), "closed the window: {close_window}");
    read.join().unwrap();
}

#[gpui::test]
fn a_photo_that_cannot_be_shown_keeps_its_icon(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut sequence = PHOTO.to_vec();
    sequence[8..12].copy_from_slice(b"msf1");
    let files: [(&str, &[u8]); 4] = [
        ("damaged.heic", &PHOTO[..200]),
        ("huge.heic", &photo_sized(9000, 9000)),
        ("sequence.heic", &sequence),
        ("text.heic", b"Text"),
    ];
    photos(dir.path(), &files);
    let (_, reader, win) = open(cx, dir.path());
    for (name, _) in files {
        press(win, "down");
        let tree = assert_window_tree(win);
        assert_eq!(
            tree.assert_visible(Role::ListBoxOption, name).selected,
            Some(true),
            "{name}"
        );
        press(win, "space");
        let tree = assert_window_tree(win);
        assert!(
            tree.controls.iter().all(|control| control.role != Role::Image),
            "{name}"
        );
        assert!(tree.find(Role::Status, LOADING).is_none(), "{name}");
        press(win, "escape");
    }
    assert!(reader.paths().is_empty(), "none of these is handed to a decoder");
}

#[gpui::test]
fn a_picture_of_another_kind_named_as_a_photo_is_shown_and_an_animation_is_not(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    photos(
        dir.path(),
        &[("animation.heic", b"GIF89a\x04\x00\x03\x00\x00\x00\x00;")],
    );
    let picture = dir.path().join("beach.HEIC");
    image::RgbaImage::new(48, 64)
        .save_with_format(&picture, image::ImageFormat::Png)
        .unwrap();
    let (_, reader, win) = open(cx, dir.path());
    press(win, "down");
    assert!(reader.paths().is_empty());
    press(win, "down");
    assert_window_tree(win).assert_visible(Role::Image, SHOWN);
    assert_eq!(reader.paths(), [picture]);
}

#[gpui::test]
fn a_grid_of_photos_reads_only_the_selected_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let names: Vec<String> = (0..40).map(|n| format!("photo-{n:02}.heic")).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), PHOTO)).collect();
    photos(dir.path(), &files);
    let (_, reader, win) = open(cx, dir.path());
    press(win, "ctrl-3");
    assert!(reader.paths().is_empty());
    press(win, "right");
    assert_window_tree(win).assert_visible(Role::Image, "Preview of photo-00.heic");
    assert_eq!(reader.paths(), [dir.path().join("photo-00.heic")]);
}

#[gpui::test]
fn a_tall_wide_or_small_picture_stays_inside_its_place(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    photos(dir.path(), &[("beach.HEIC", PHOTO)]);
    let pictures = [
        ("beach.HEIC", 960, 1280),
        ("cliff.png", 300, 900),
        ("dunes.png", 900, 300),
        ("egg.png", 20, 30),
    ];
    for (name, width, height) in &pictures[1..] {
        image::RgbImage::new(*width, *height)
            .save(dir.path().join(name))
            .unwrap();
    }
    let (_, _, win) = open(cx, dir.path());
    for (name, width, height) in pictures {
        press(win, "down");
        let small = drawn(win, "Inspector picture");
        press(win, "space");
        let large = drawn(win, "Quick preview picture");
        press(win, "escape");
        assert!(small.0 <= 244. && small.1 <= 164., "{name} {small:?}");
        assert!(large.0 <= 640. && large.1 <= 420., "{name} {large:?}");
        let scale = |place: (f32, f32)| (place.0 / width as f32).min(place.1 / height as f32);
        let (small, large) = (scale(small), scale(large));
        if name == "egg.png" {
            assert_eq!((small, large), (1., 1.), "a small picture is not enlarged");
        } else {
            assert!(
                small > 0.1 && large > 2. * small && large < 1.,
                "{name} {small} {large}"
            );
        }
    }
}
