// SPDX-License-Identifier: MIT
use super::*;
use gpui::{TestAppContext, point};

#[gpui::test]
fn saving_a_rotation_or_crop_uses_the_picker_and_preserves_the_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.png");
    let copy = dir.path().join("photo-edited.png");
    let source = image::RgbaImage::from_fn(160, 120, |x, y| image::Rgba([x as u8, y as u8, 49, 255]));
    source.save(&path).unwrap();
    let original = std::fs::read(&path).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-r");
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    assert!(win.did_prompt_for_new_path());
    win.simulate_new_path_selection(|_| Some(path.clone()));
    win.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    win.simulate_keystrokes("ctrl-e");
    win.run_until_parked();
    win.simulate_keystrokes("k");
    let mut at = |x, y| {
        win.update(|w, cx| {
            let viewport = viewer.read(cx).markup.as_ref().unwrap().editor.viewport(canvas(w));
            let pos = viewport.screen(Pt::from_xy(x, y));
            point(px(pos.x), px(pos.y))
        })
    };
    let (a, b) = (at(10., 10.), at(100., 120.));
    win.simulate_mouse_down(a, MouseButton::Left, Default::default());
    win.simulate_mouse_move(b, MouseButton::Left, Default::default());
    win.simulate_mouse_up(b, MouseButton::Left, Default::default());
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    win.simulate_new_path_selection(|_| Some(copy.clone()));
    win.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let rotated = image::imageops::rotate90(&source);
    let expected = image::imageops::crop_imm(&rotated, 10, 10, 90, 110).to_image();
    assert_eq!(image::open(&copy).unwrap().into_rgba8(), expected);
}

#[test]
fn saving_a_copy_refuses_existing_files_links_and_special_files() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.png");
    let link = dir.path().join("link.png");
    let alias = dir.path().join("alias.png");
    let fifo = dir.path().join("pipe.png");
    std::fs::write(&source, b"source").unwrap();
    std::os::unix::fs::symlink(&source, &link).unwrap();
    std::fs::hard_link(&source, &alias).unwrap();
    rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::RUSR).unwrap();
    for path in [&source, &link, &alias, &fifo] {
        assert!(save_copy(path, &image::RgbaImage::new(2, 2)).is_err());
    }
    assert_eq!(std::fs::read(source).unwrap(), b"source");
}
