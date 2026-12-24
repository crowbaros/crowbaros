// SPDX-License-Identifier: MIT

use super::{ThemeStore, click, init, keys, open, window};
use crowbar_actions::appearance::{AppearancePaths, library::open_theme};
use crowbar_theme::artwork::{Composition, Generator, Level, Recipe, Settings};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled, VisualTestContext, px, size};

#[gpui::test]
fn a_generated_wallpaper_reopens_at_the_same_settings_and_can_be_varied_without_replacing_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_resize(size(px(1040.), px(710.)));
    keys(cx, "ctrl-n d u n e ctrl-s");
    let colors = open_theme(&paths, "dune").unwrap().colors();
    keys(cx, "ctrl-shift-g");
    let tree = assert_window_tree(cx);
    for style in Generator::ALL {
        let item = tree
            .find(Role::Button, style.label())
            .unwrap_or_else(|| panic!("missing {style:?}"));
        assert_eq!(
            item.toggled,
            Some(if style == Generator::Landscape {
                Toggled::True
            } else {
                Toggled::False
            })
        );
    }
    keys(cx, "right right tab ctrl-a");
    cx.simulate_input("104729");
    keys(cx, "tab tab right tab left tab right");
    keys(cx, "ctrl-enter");
    let settings = Settings {
        generator: Generator::Waves,
        seed: 104729,
        composition: Composition::Left,
        contrast: Level::Low,
        complexity: Level::High,
    };
    let first = Recipe::new(settings, &colors);
    let preview = cx.update(|w, cx| {
        let s = studio.read(cx);
        let d = s.design.as_ref().unwrap();
        assert_eq!(d.selected(), Some(0));
        assert_eq!(d.pictures()[0].recipe(), Some(first));
        assert!(
            s.controls
                .get(&crate::ui::StudioControl::Wallpaper(0))
                .unwrap()
                .is_focused(w)
        );
        assert_eq!(d.colors(), colors);
        assert!(s.guard.is_dirty());
        d.pictures()[0].preview().rgba.clone()
    });
    assert!(open_theme(&paths, "dune").unwrap().pictures().is_empty());
    keys(cx, "ctrl-s ctrl-n");
    open(&studio, cx, "dune");
    keys(cx, "ctrl-shift-g");
    let tree = assert_window_tree(cx);
    assert_eq!(tree.find(Role::Button, "Waves").unwrap().toggled, Some(Toggled::True));
    assert!(tree.find(Role::Button, "Update wallpaper").unwrap().disabled);
    click(cx, "Next seed");
    click(cx, "Add as new");
    keys(cx, "ctrl-s");
    let saved = open_theme(&paths, "dune").unwrap();
    assert_eq!(saved.selected(), Some(0));
    assert_eq!(saved.pictures().len(), 2);
    assert_eq!(saved.pictures()[1].recipe(), Some(first));
    assert_eq!(saved.pictures()[1].preview().rgba, preview);
    let second = Recipe::new(
        Settings {
            seed: 104730,
            ..settings
        },
        &colors,
    );
    assert_eq!(saved.pictures()[0].recipe(), Some(second));
    assert_ne!(saved.pictures()[0].preview().rgba, preview);
    keys(cx, "ctrl-shift-g");
    click(cx, "Patterns");
    click(cx, "Update wallpaper");
    keys(cx, "ctrl-s");
    let saved = open_theme(&paths, "dune").unwrap();
    assert_eq!(saved.pictures().len(), 2);
    assert_eq!(saved.pictures()[1].recipe(), Some(first));
    let update = Recipe::new(
        Settings {
            generator: Generator::Patterns,
            ..second.settings
        },
        &colors,
    );
    assert_eq!(saved.pictures()[0].recipe(), Some(update));
    assert_eq!(saved.colors(), colors);
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn invalid_seeds_and_unaccepted_studies_do_not_escape_the_workspace(cx: &mut TestAppContext) {
    use crate::ui::{ArtCommand, StudioControl};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-n r i l l ctrl-s");
    keys(cx, "ctrl-shift-g tab");
    for seed in ["4294967296", "1.5", "-3", ""] {
        keys(cx, "ctrl-a backspace");
        if !seed.is_empty() {
            cx.simulate_input(seed);
        }
        keys(
            cx,
            "ctrl-enter ctrl-s ctrl-shift-a ctrl-n ctrl-e ctrl-d ctrl-o ctrl-shift-o ctrl-r ctrl-l ctrl-b ctrl-shift-g",
        );
        assert!(!cx.did_prompt_for_paths());
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Button, "Add wallpaper").unwrap().disabled);
        assert!(tree.find(Role::Status, "Enter a seed from 0 to 4294967295.").is_some());
        assert_eq!(
            tree.find(Role::TextInput, "Seed")
                .unwrap()
                .value
                .as_deref()
                .unwrap_or_default(),
            seed
        );
        keys(cx, "ctrl-q");
        assert!(assert_window_tree(cx).find(Role::Button, "Keep editing").is_some());
        keys(cx, "escape");
    }
    keys(cx, "ctrl-a");
    cx.simulate_input("4294967295");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    assert!(
        tree.find(Role::Image, "Landscape wallpaper · seed 4294967295")
            .is_some()
    );
    click(cx, "Next seed");
    assert!(
        assert_window_tree(cx)
            .find(Role::Image, "Landscape wallpaper · seed 0")
            .is_some()
    );
    keys(cx, "ctrl-q escape");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(
            s.controls
                .get(&StudioControl::Artwork(ArtCommand::NextSeed))
                .unwrap()
                .is_focused(w)
        );
        assert!(s.art.open());
        assert!(!s.guard.is_dirty());
    });
    keys(cx, "escape");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(
            s.controls
                .get(&StudioControl::Artwork(ArtCommand::Open))
                .unwrap()
                .is_focused(w)
        );
        assert!(!s.art.open() && !s.guard.is_dirty());
        assert!(s.previews.is_empty());
    });
    let theme = open_theme(&paths, "rill").unwrap();
    assert!(theme.pictures().is_empty());
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn compact_wallpaper_controls_reveal_focus_and_keep_the_preview_in_view(cx: &mut TestAppContext) {
    use crate::ui::{ArtCommand, StudioControl};
    use crowbar_theme::typography::Weight;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(super::largest_text());
            s.palette.interface.weight = Weight::Bold;
            cx.notify();
        });
    });
    keys(cx, "f11");
    cx.simulate_resize(size(px(213.), px(133.)));
    keys(cx, "ctrl-n k e l p ctrl-shift-g");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let check = |cx: &mut VisualTestContext, role, name: &str| {
        let tree = assert_window_tree(cx);
        let control = tree.find(role, name).unwrap_or_else(|| panic!("no {name}"));
        let art = tree
            .controls
            .iter()
            .find(|n| n.role == Role::Image && n.name.contains("wallpaper"))
            .unwrap()
            .bounds
            .unwrap();
        let rect = control.bounds.unwrap_or_else(|| panic!("{name} hidden"));
        assert!(
            rect.height() >= (if role == Role::TextInput { 20. } else { 24. }) * scale
                && rect.y0 >= art.y1 - 1.
                && rect.y1 <= 133. * scale
                && rect.x0 >= 0.
                && rect.x1 <= 213. * scale,
            "{name} {rect:?} art={art:?}"
        );
        assert!(art.height() >= 36. * scale, "{art:?}");
    };
    check(cx, Role::Button, "Style");
    keys(cx, "left tab");
    check(cx, Role::TextInput, "Seed");
    keys(cx, "ctrl-a");
    cx.simulate_input("9");
    keys(cx, "tab");
    check(cx, Role::Button, "Next seed");
    for (command, name) in [
        (ArtCommand::Composition, "Composition"),
        (ArtCommand::Contrast, "Contrast"),
        (ArtCommand::Complexity, "Complexity"),
    ] {
        keys(cx, "tab left");
        check(cx, Role::Button, name);
        cx.update(|w, cx| {
            assert!(
                studio
                    .read(cx)
                    .controls
                    .get(&StudioControl::Artwork(command))
                    .unwrap()
                    .is_focused(w)
            );
        });
    }
    keys(cx, "ctrl-enter");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        let d = s.design.as_ref().unwrap();
        assert_eq!(
            d.pictures()[0].recipe().unwrap().settings,
            Settings {
                generator: Generator::Contours,
                seed: 9,
                composition: Composition::Center,
                contrast: Level::Low,
                complexity: Level::Low
            }
        );
    });
    keys(cx, "ctrl-shift-g");
    for title in ["Back to theme", "Add as new", "Update wallpaper", "Exit full screen"] {
        let tree = assert_window_tree(cx);
        let rect = tree.find(Role::Button, title).unwrap().bounds.unwrap();
        assert!(
            rect.width() >= 24. * scale && rect.x0 >= 0. && rect.x1 <= 213. * scale,
            "{title} {rect:?}"
        );
    }
    keys(cx, "right");
    click(cx, "Add as new");
    cx.update(|_, cx| assert_eq!(studio.read(cx).previews.len(), 2));
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn a_study_keeps_its_inks_until_recolored_and_leaves_color_undo_intact(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-n s e a ctrl-shift-g");
    keys(cx, "ctrl-enter ctrl-l ctrl-shift-g");
    let (saved, recolored) = cx.update(|_, cx| {
        let d = studio.read(cx).design.as_ref().unwrap();
        let first = d.pictures()[0].recipe().unwrap();
        let current = Recipe::new(first.settings, &d.colors());
        assert_ne!(first, current);
        (first, current)
    });
    click(cx, "Use theme colors");
    click(cx, "Use saved colors");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Update wallpaper")
            .unwrap()
            .disabled
    );
    click(cx, "Use theme colors");
    click(cx, "Add as new");
    let tree = assert_window_tree(cx);
    for (number, state) in [(1, Toggled::False), (2, Toggled::True)] {
        let name = format!("Landscape · 37 · {number} of 2");
        assert_eq!(
            tree.find(Role::Button, &name)
                .unwrap_or_else(|| panic!("missing {name}"))
                .toggled,
            Some(state)
        );
    }
    keys(cx, "ctrl-e ctrl-z escape");
    cx.update(|_, cx| {
        let d = studio.read(cx).design.as_ref().unwrap();
        assert_eq!(d.pictures().len(), 2);
        assert_eq!(d.pictures()[0].recipe(), Some(saved));
        assert_eq!(d.pictures()[1].recipe(), Some(recolored));
        assert_eq!(saved, Recipe::new(saved.settings, &d.colors()));
    });
    keys(cx, "ctrl-shift-g");
    click(cx, "Use theme colors");
    click(cx, "Update wallpaper");
    let tree = assert_window_tree(cx);
    assert!(
        tree.find(Role::Status, "This wallpaper is already in the theme.")
            .is_some()
    );
    keys(cx, "escape");
    cx.update(|_, cx| {
        assert_eq!(
            studio.read(cx).design.as_ref().unwrap().pictures()[1].recipe(),
            Some(recolored)
        );
    });
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn ten_digit_seeds_and_the_selected_wallpaper_fit_above_the_compact_footer(cx: &mut TestAppContext) {
    use crowbar_theme::typography::Weight;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(super::large_text());
            s.palette.interface.weight = Weight::Bold;
            cx.notify();
        });
    });
    keys(cx, "f11");
    cx.simulate_resize(size(px(213.), px(133.)));
    keys(cx, "ctrl-n a c r e ctrl-shift-g tab ctrl-a");
    cx.simulate_input("4294967295");
    cx.run_until_parked();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let tree = assert_window_tree(cx);
    let seed = tree.find(Role::TextInput, "Seed").unwrap();
    assert_eq!(seed.value.as_deref(), Some("4294967295"));
    let entry = seed.bounds.unwrap().width() / scale;
    keys(cx, "ctrl-enter");
    let (view, item) = cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.previews.len(), 1);
        (s.editor_scroll.bounds(), s.artwork_scroll.bounds_for_item(0).unwrap())
    });
    assert!(
        entry >= 112. && item.top() >= view.top() && item.bottom() <= view.bottom(),
        "seed field {entry}, selected tile {item:?}, editor {view:?}"
    );
    let tile = assert_window_tree(cx);
    assert!(
        tile.find(Role::Button, "Landscape · 4294967295")
            .unwrap()
            .bounds
            .is_some()
    );
}

#[gpui::test]
fn a_seed_error_remains_visible_with_the_field_after_a_resize(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (_, cx) = window(cx, store, None);
    keys(cx, "ctrl-n g l e n ctrl-shift-g tab ctrl-a backspace");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    for (width, height) in [
        (1040., 710.),
        (688., 344.),
        (640., 400.),
        (412., 260.),
        (213., 380.),
        (213., 133.),
    ] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        for (role, name) in [
            (Role::Status, "Enter a seed from 0 to 4294967295."),
            (Role::TextInput, "Seed"),
        ] {
            let rect = tree
                .find(role, name)
                .unwrap()
                .bounds
                .unwrap_or_else(|| panic!("{name} hidden at {width} × {height}"));
            assert!(
                rect.height() >= 14. * scale
                    && rect.y0 >= 0.
                    && rect.y1 <= f64::from(height) * scale
                    && rect.x0 >= 0.
                    && rect.x1 <= f64::from(width) * scale,
                "{name} at {width} × {height}: {rect:?}"
            );
        }
    }
}

#[gpui::test]
async fn an_edit_previews_the_themes_picture_and_a_study_replaces_it_until_it_is_left(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::preview_fixture;
    use std::os::unix::net::UnixListener;

    cx.executor().allow_parking();
    cx.update(init);
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let picture = dir.path().join("Sea.png");
    image::RgbImage::from_pixel(32, 18, image::Rgb([25, 146, 184]))
        .save(&picture)
        .unwrap();
    let (studio, cx) = window(cx, store.clone(), Some(picture));
    keys(cx, "s e a ctrl-s");
    let socket = dir.path().join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let paths = AppearancePaths::from(&store).with_launcher_socket(socket);
    cx.update(|_, cx| studio.update(cx, |s, _| s.paths = paths));
    let peer = preview_fixture::receive(&listener);
    keys(cx, "ctrl-l");
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    let shown = peer.join().unwrap();
    let (_, pixels) = crowbar_theme::wallpaper::decode(&shown.pixels).unwrap();
    assert_eq!(pixels, [25, 146, 184, 255].repeat(32 * 18));
    let peer = preview_fixture::receive(&listener);
    keys(cx, "ctrl-shift-g");
    let study = peer.join().unwrap();
    assert_ne!(study.pixels, shown.pixels);
    shown.assert_released();
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    let peer = preview_fixture::receive(&listener);
    keys(cx, "escape");
    let back = peer.join().unwrap();
    study.assert_released();
    let (_, pixels) = crowbar_theme::wallpaper::decode(&back.pixels).unwrap();
    assert_eq!(pixels, [25, 146, 184, 255].repeat(32 * 18));
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    keys(cx, "ctrl-s");
    back.assert_released();
    assert!(store.saved_appearance().unwrap().is_none());
}
