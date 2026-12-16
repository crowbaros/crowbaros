// SPDX-License-Identifier: MIT
use super::{Root, Studio, ThemeStore, init};
use gpui::{AppContext, Focusable, TestAppContext};

#[gpui::test]
fn choosing_artwork_is_cancellable_and_preserves_the_palette_on_failure(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let first = dir.path().join("Sea glass.png");
    let second = dir.path().join("Warm sand.png");
    let invalid = dir.path().join("Document.txt");
    std::fs::write(&invalid, "text").unwrap();
    for (path, color) in [(&first, [20, 176, 200]), (&second, [192, 120, 60])] {
        image::RgbImage::from_pixel(10, 5, image::Rgb(color))
            .save(path)
            .unwrap();
    }
    cx.update(init);
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new(store.clone(), w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    let studio = studio.unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-o");
    assert!(!cx.did_prompt_for_paths());
    cx.simulate_keystrokes("ctrl-o ctrl-o");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.multiple && !options.directories);
        None
    });
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_paths());
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.busy && !s.error && !s.draft.is_dirty());
        assert!(s.backgrounds.is_empty());
    });
    cx.simulate_keystrokes("ctrl-o");
    cx.simulate_path_prompt_response(|_| Some(vec![first.clone()]));
    cx.run_until_parked();
    let revision = cx.update(|w, cx| {
        let s = studio.read(cx);
        assert_eq!(s.backgrounds.len(), 1);
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(s.candidates, [0x14b0c8]);
        s.draft.revision()
    });
    for (keys, answer) in [
        ("ctrl-shift-o", None),
        ("ctrl-o", Some(vec![invalid])),
        ("ctrl-shift-o", Some(vec![first.clone()])),
    ] {
        cx.simulate_keystrokes(keys);
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| answer);
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = studio.read(cx);
            assert!(!s.busy && s.draft.is_dirty());
            assert_eq!(s.backgrounds.len(), 1);
            assert_eq!(s.candidates, [0x14b0c8]);
            assert_eq!(s.draft.revision(), revision);
        });
    }
    cx.simulate_keystrokes("ctrl-shift-o");
    cx.simulate_path_prompt_response(|_| Some(vec![second.clone()]));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.backgrounds.len(), 2);
        assert_eq!(s.candidates, [0x14b0c8]);
        assert!(!s.error && !s.busy);
    });
    cx.simulate_keystrokes("ctrl-q ctrl-o");
    assert!(!cx.did_prompt_for_paths());
    cx.update(|_, cx| assert!(studio.read(cx).draft.confirming_close));
    cx.simulate_keystrokes("escape ctrl-s");
    cx.update(|_, cx| assert!(studio.read(cx).error));
    cx.simulate_keystrokes("f o a m");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.error && !s.message.contains("before saving"), "{}", s.message);
    });
    std::fs::copy(&second, &first).unwrap();
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty() && s.error && !s.busy);
        assert_eq!(s.name.read(cx).value().as_str(), "foam");
        assert!(s.message.contains("changed"), "{}", s.message);
    });
    assert!(!store.active_path().exists());
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| s.execute(super::Action::Show(0), w, cx));
    });
    cx.simulate_keystrokes("ctrl-o");
    cx.simulate_path_prompt_response(|_| Some(vec![first]));
    cx.run_until_parked();
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| s.execute(super::Action::Show(1), w, cx));
    });
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.draft.is_dirty() && !s.error, "{}", s.message);
    });
    let active = store.load_active();
    assert_eq!(active.theme_id, "foam");
    assert_eq!(active.background.as_deref(), Some("warm-sand.png"));
    let theme = store.get_theme("foam").unwrap();
    assert_eq!(theme.backgrounds, ["warm-sand.png", "sea-glass.png"]);
    cx.simulate_keystrokes("ctrl-l");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(
            s.draft.is_dirty() && !s.message.starts_with("Saved and applied"),
            "{}",
            s.message
        );
    });
}

#[gpui::test]
fn the_current_library_row_survives_a_smaller_window(cx: &mut TestAppContext) {
    use gpui::{px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new(store, w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    let studio = studio.unwrap();
    cx.simulate_resize(size(px(1000.), px(710.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("shift-tab end");
    cx.run_until_parked();
    cx.simulate_resize(size(px(780.), px(520.)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library_index, s.themes.len() - 1);
        let list = &s.library_scroll;
        let child = list.bounds_for_item(s.library_index).unwrap();
        assert!(child.bottom() + list.offset().y <= list.bounds().bottom());
    });
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library_index, 0);
        assert!(!s.draft.is_dirty() && !s.busy);
    });
}

#[gpui::test]
fn keyboard_focus_reaches_every_wallpaper_and_stays_in_the_close_prompt(cx: &mut TestAppContext) {
    use super::StudioControl;
    use gpui::{px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new(store, w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    let studio = studio.unwrap();
    cx.simulate_resize(size(px(780.), px(520.)));
    cx.run_until_parked();
    for i in 0..6 {
        let path = dir.path().join(format!("Dune {i}.png"));
        image::RgbImage::from_pixel(10, 5, image::Rgb([12, i, 82]))
            .save(&path)
            .unwrap();
        cx.simulate_keystrokes(if i == 0 { "ctrl-o" } else { "ctrl-shift-o" });
        cx.simulate_path_prompt_response(|_| Some(vec![path]));
        cx.run_until_parked();
    }
    for i in 0..6 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = studio.read(cx);
            assert_eq!(s.selected, 5);
            assert!(s.controls.get(&StudioControl::Wallpaper(i)).unwrap().is_focused(w));
            let strip = &s.artwork_scroll;
            let tile = strip.bounds_for_item(i).unwrap();
            assert!(tile.left() + strip.offset().x >= strip.bounds().left());
            assert!(tile.right() + strip.offset().x <= strip.bounds().right());
        });
    }
    cx.simulate_keystrokes("shift-tab enter ctrl-q");
    for key in ["shift-tab", "tab", "tab", "tab"] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = studio.read(cx);
            assert_eq!(s.selected, 4);
            assert!(s.draft.confirming_close);
            assert!(
                [StudioControl::KeepEditing, StudioControl::DiscardClose]
                    .iter()
                    .any(|key| s.controls.get(key).unwrap().is_focused(w))
            );
        });
    }
    cx.simulate_keystrokes("escape");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert!(s.draft.is_dirty() && !s.draft.confirming_close);
    });
}

#[gpui::test]
fn the_editor_names_selected_controls_and_warns_when_a_private_preview_needs_help(cx: &mut TestAppContext) {
    use crowbar_theme::accessibility::ContrastMode;
    use crowbar_ui::{UiPalette, assert_window_tree};
    use gpui::{Role, Toggled, px, size};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let path = dir.path().join("Dune.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([20, 176, 200]))
        .save(&path)
        .unwrap();
    cx.update(init);
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new(store, w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    let studio = studio.unwrap();
    cx.simulate_resize(size(px(960.), px(640.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-o");
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    cx.run_until_parked();
    let mut private = crowbar_theme::builtin::nullkeel_dark().colors;
    private.text = private.canvas;
    for (mode, notice) in [
        (ContrastMode::Standard, "Contrast adjusted"),
        (ContrastMode::High, "High contrast"),
    ] {
        cx.update(|_, cx| {
            studio.update(cx, |s, cx| {
                s.colors = private.clone();
                s.palette = UiPalette {
                    contrast: mode,
                    ..UiPalette::default()
                };
                cx.notify();
            });
        });
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        assert!(report.find(Role::Status, notice).is_some(), "{notice}");
        for (name, selected) in [
            ("Dark", true),
            ("Light", false),
            ("Accent #14b0c8", true),
            ("Dune.png", true),
        ] {
            let control = report.find(Role::Button, name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(
                control.toggled,
                Some(if selected { Toggled::True } else { Toggled::False }),
                "{name}"
            );
        }
        cx.update(|w, cx| {
            studio.update(cx, |s, cx| {
                assert_eq!(s.colors, private);
                let sample = s.preview_palette();
                assert!(crowbar_theme::contrast_ratio(sample.text, sample.canvas) >= 4.5);
                s.execute(super::Action::Review, w, cx);
            });
        });
        cx.run_until_parked();
        let review = assert_window_tree(cx);
        assert!(review.find(Role::Button, "Back to editor").is_some());
        assert!(
            review
                .controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.contains("below target"))
        );
        if mode == ContrastMode::High {
            for theme in crowbar_theme::builtin_themes() {
                cx.simulate_keystrokes("right");
                cx.run_until_parked();
                cx.update(|w, cx| {
                    let sheet = studio.read(cx).review.as_ref().unwrap();
                    assert!(sheet.title().contains(&theme.name));
                    let surface = crowbar_theme::ThemeColors::high_contrast(theme.appearance, false).surface;
                    assert!(
                        w.painted_quads().iter().any(|q| {
                            q.background.as_solid() == Some(gpui::rgb(surface).into()) && q.bounds.size.width.0 > 200.
                        }),
                        "{}",
                        theme.name
                    );
                });
            }
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(assert_window_tree(cx).find(Role::Status, notice).is_some());
    }
}
