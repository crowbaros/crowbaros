// SPDX-License-Identifier: MIT
use super::*;
use gpui::{Role, TestAppContext, VisualTestContext, point};
use proptest::prelude::*;

fn photo(root: &Path, name: &str, color: u8) -> PathBuf {
    let path = root.join(name);
    image::RgbaImage::from_pixel(120, 90, image::Rgba([color, 64, 80, 255]))
        .save(&path)
        .unwrap();
    path
}

fn center(win: &mut VisualTestContext, role: Role, label: &str) -> Point<Pixels> {
    let scale = win.update(|w, _| w.scale_factor());
    crowbar_ui::assert_window_tree(win)
        .find(role, label)
        .unwrap_or_else(|| panic!("Missing {label}"))
        .center_logical(scale)
        .unwrap()
}

#[test]
fn comparison_options_preserve_order_and_bound_inputs() {
    for (name, mode) in [
        ("side-by-side", Mode::Side),
        ("onion", Mode::Onion),
        ("grid", Mode::Grid),
        ("swipe", Mode::Swipe),
    ] {
        let launch = Launch::parse(
            ["file:///work/A%20B", "C", "--mode", name, "--thread", "id"]
                .into_iter()
                .map(Into::into),
        )
        .unwrap();
        assert!(
            matches!(&launch.inputs[..], [Input::File(a, None), Input::File(b, None)]
                if a == Path::new("/work/A B") && b == Path::new("C"))
        );
        assert_eq!(launch.mode, mode);
        assert_eq!(launch.destination.unwrap().thread, "id");
    }
    for args in [
        "a",
        "a b --mode no",
        "a b --thread",
        "a --page 0 b",
        "https://example.org b",
        "a b --mode grid --mode onion",
        "a b --thread x --thread y",
        "--page 2 a b",
    ] {
        assert!(
            Launch::parse(args.split_whitespace().map(Into::into)).is_err(),
            "{args}"
        );
    }
    assert!(Launch::parse(std::iter::repeat_n("x".into(), source::LIMIT + 1)).is_err());
}

proptest! {
    #[test]
    fn every_review_keeps_one_valid_pair_and_never_rejects_the_winner(
        count in 2usize..=source::LIMIT, actions in prop::collection::vec((0u8..15,0usize..128),1..200)
    ) {
        let item = Item {
            path: "/work/one".into(),
            raster: Raster::new(1, 1, vec![0; 4]).unwrap(),
            position: None,
            revision: None,
            rejected: false,
        };
        let mut state = Lightbox::new(vec![item; count], Mode::Side, None);
        let viewport = size(px(720.), px(480.));
        for (op, n) in actions {
            state.apply(match op {
                0 => Command::Pick,
                1 => Command::Reject,
                2 => Command::Mode(Mode::Onion),
                3 => Command::Mode(Mode::Swipe),
                4 => Command::Blink,
                5 => Command::Adjust(n as f32 - 64.),
                6 => Command::Zoom(n as f32 / 10., point(px(n as f32), px(-10.))),
                7 => Command::Pan(n as f32 * 10. - 640., 320. - n as f32 * 5.),
                8 => Command::Mode(Mode::Grid),
                9 => Command::Mode(Mode::Side),
                10 => Command::Fit,
                _ => Command::Select(n)
            }, viewport, UiPalette::default());
            let (_, width, height) = state.panes(viewport, UiPalette::default());
            let edge = width.min(height) * state.zoom;
            prop_assert!(f32::from(state.pan.x).abs() <= ((edge - width) / 2.).max(0.));
            prop_assert!(f32::from(state.pan.y).abs() <= ((edge - height) / 2.).max(0.));
            prop_assert!(state.selected < count && (1..count).contains(&state.peer));
            prop_assert!(state.selected == 0 || state.selected == state.peer);
            prop_assert!(state.winner.is_none_or(|i| !state.items[i].rejected));
            prop_assert!((0.0..=1.).contains(&state.fraction()));
            prop_assert!((1.0..=16.).contains(&state.zoom));
        }
    }
}

#[gpui::test]
fn accessible_comparison_sliders_adjust_the_actual_blend_and_divider(cx: &mut TestAppContext) {
    use gpui::accesskit::{Action, ActionData, ActionRequest, TreeId};

    let dir = tempfile::tempdir().unwrap();
    let first = photo(dir.path(), "left.png", 10);
    let second = photo(dir.path(), "right.png", 20);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(first), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(vec![second]));
    win.run_until_parked();
    for (key, label) in [("2", "Swipe divider"), ("3", "Overlay opacity")] {
        win.simulate_keystrokes(key);
        win.run_until_parked();
        for variant in ["1 · left.png", "2 · right.png"] {
            assert!(
                crowbar_ui::assert_window_tree(win).find(Role::Image, variant).is_some(),
                "{key}: {variant}"
            );
        }
        for shortcut in ["ctrl-shift-w", "ctrl-shift-p"] {
            win.simulate_keystrokes(shortcut);
            win.run_until_parked();
            assert!(
                crowbar_ui::assert_window_tree(win)
                    .find(Role::Status, "Pick an image first.")
                    .is_some()
            );
        }
        win.simulate_keystrokes(key);
        win.run_until_parked();
        assert!(
            !crowbar_ui::assert_window_tree(win)
                .controls
                .iter()
                .any(|c| c.role == Role::Status)
        );
        let slider = crowbar_ui::assert_window_tree(win)
            .find(Role::Slider, label)
            .unwrap()
            .id;
        let act = |win: &mut VisualTestContext, action, data, expected: f32| {
            win.simulate_a11y_action(ActionRequest {
                action,
                data,
                target_node: slider,
                target_tree: TreeId::ROOT,
            });
            win.run_until_parked();
            let report = crowbar_ui::assert_window_tree(win);
            let node = report.find(Role::Slider, label).unwrap();
            assert_eq!(win.last_a11y_tree_update().unwrap().focus, slider);
            assert!((node.numeric_value.unwrap() - f64::from(expected)).abs() < 0.001);
            viewer.read_with(win, |v, _| {
                let proof = v.lightbox.as_ref().unwrap();
                assert!((proof.fraction() - expected / 100.).abs() < 0.001);
                assert_eq!(proof.blink, None);
            });
        };
        act(win, Action::Focus, None, 50.);
        act(win, Action::Increment, None, 55.);
        act(win, Action::Decrement, None, 50.);
        act(win, Action::SetValue, Some(ActionData::NumericValue(108.)), 100.);
        act(win, Action::SetValue, Some(ActionData::NumericValue(f64::NAN)), 100.);
        if key == "3" {
            win.simulate_keystrokes("space");
            win.run_until_parked();
            viewer.read_with(win, |v, _| assert!(v.lightbox.as_ref().unwrap().blink.is_some()));
        }
        act(win, Action::SetValue, Some(ActionData::Value("35".into())), 35.);
        win.simulate_keystrokes("f6");
        win.run_until_parked();
        win.update(|w, cx| assert!(viewer.read(cx).focus.is_focused(w)));
        win.simulate_keystrokes("f6 up");
        win.run_until_parked();
        assert_eq!(win.last_a11y_tree_update().unwrap().focus, slider);
        viewer.read_with(win, |v, _| {
            assert!((v.lightbox.as_ref().unwrap().fraction() - 0.4).abs() < 0.001);
        });
        let caption = center(win, Role::Button, "2 · right.png");
        win.simulate_click(caption, Default::default());
        win.run_until_parked();
        win.update(|w, cx| assert!(viewer.read(cx).focus.is_focused(w)));
        win.simulate_keystrokes("f6");
        win.run_until_parked();
        let at = center(win, Role::Image, "2 · right.png") + point(px(55.), px(0.));
        win.simulate_click(at, Default::default());
        win.run_until_parked();
        win.update(|w, cx| assert!(viewer.read(cx).focus.is_focused(w)));
        win.simulate_keystrokes("4");
        win.run_until_parked();
        win.update(|w, cx| assert!(viewer.read(cx).focus.is_focused(w)));
    }
}

#[gpui::test]
fn grid_announces_each_decision_and_ignores_scroll_beyond_the_last_variant(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = photo(dir.path(), "a.png", 10);
    let others = vec![photo(dir.path(), "b.png", 20), photo(dir.path(), "c.png", 30)];
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(first), w, cx));
    win.simulate_resize(size(px(720.), px(480.)));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(others));
    win.run_until_parked();
    for (keys, expected) in [
        ("right p", "Picked variant 2 of 3."),
        ("p", "Unpicked variant 2 of 3."),
        ("x", "Rejected variant 2 of 3."),
        ("x", "Restored variant 2 of 3."),
    ] {
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        assert!(
            crowbar_ui::assert_window_tree(win)
                .find(Role::Status, expected)
                .is_some(),
            "{expected}"
        );
    }
    let second = center(win, Role::Image, "2 · b.png");
    let third = center(win, Role::Image, "3 · c.png");
    for (at, factor) in [
        (point(second.x, third.y), 1.),
        (second, quiet::wheel_factor(0.5, false)),
    ] {
        win.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Lines(point(0., 0.5)),
            ..Default::default()
        });
        win.run_until_parked();
        viewer.read_with(win, |s, _| {
            let zoom = s.lightbox.as_ref().unwrap().zoom;
            assert!((zoom - factor).abs() < 0.001, "{zoom} != {factor}");
        });
    }
}

#[gpui::test]
fn precise_wheel_zoom_stays_under_the_pointer_in_either_pane(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = photo(dir.path(), "a.png", 10);
    let second = photo(dir.path(), "b.png", 20);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(first), w, cx));
    win.simulate_resize(size(px(720.), px(480.)));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(vec![second]));
    win.run_until_parked();
    for name in ["1 · a.png", "2 · b.png"] {
        win.simulate_keystrokes("ctrl-0");
        win.run_until_parked();
        let at = center(win, Role::Image, name) + point(px(75.), px(0.));
        for delta in [5., 40.] {
            win.simulate_event(gpui::ScrollEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(delta))),
                ..Default::default()
            });
            win.run_until_parked();
            viewer.read_with(win, |v, _| {
                let proof = v.lightbox.as_ref().unwrap();
                assert!(proof.zoom > 1. && proof.zoom <= 1.201);
                assert!((75. * proof.zoom + f32::from(proof.pan.x) - 75.).abs() < 0.5);
            });
        }
        viewer.read_with(win, |v, _| {
            assert!((v.lightbox.as_ref().unwrap().zoom - quiet::ZOOM_STEP).abs() < 0.001);
        });
    }
}

#[gpui::test]
fn files_picker_zoom_drag_blink_and_grid_work_in_both_palettes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = photo(dir.path(), "a.png", 10);
    let second = photo(dir.path(), "b.png", 20);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(first.clone()), w, cx));
    win.simulate_resize(size(px(720.), px(480.)));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|options| {
        assert!(options.multiple && options.files && !options.directories);
        Some(vec![second.clone()])
    });
    win.run_until_parked();
    win.simulate_keystrokes("shift-right");
    let start = center(win, Role::Image, "1 · a.png");
    let end = start - point(px(8.), px(4.));
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.simulate_keystrokes("ctrl-=");
    win.run_until_parked();
    viewer.read_with(win, |v, _| {
        assert_eq!(v.lightbox.as_ref().unwrap().pan, Point::default());
    });
    let pan = |win: &mut VisualTestContext| viewer.read_with(win, |v, _| v.lightbox.as_ref().unwrap().pan);
    win.simulate_keystrokes("shift-left shift-left shift-left shift-left");
    win.run_until_parked();
    let edge = pan(win);
    assert!(edge.x >= px(-45.) && edge.x < px(-32.), "{edge:?}");
    win.simulate_keystrokes("shift-right");
    win.run_until_parked();
    assert_eq!(pan(win).x, edge.x + px(32.));
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(start + point(px(220.), px(0.)), MouseButton::Left, Default::default());
    win.simulate_mouse_up(start + point(px(220.), px(0.)), MouseButton::Left, Default::default());
    win.run_until_parked();
    assert_eq!(pan(win).x, -edge.x);
    win.simulate_keystrokes("shift-left");
    win.run_until_parked();
    assert_eq!(pan(win).x, -edge.x - px(32.));
    for theme in [
        crowbar_theme::builtin::nullkeel_light(),
        crowbar_theme::builtin::nullkeel_dark(),
    ] {
        viewer.update(win, |v, cx| {
            v.palette = UiPalette::from_theme(&theme);
            cx.notify();
        });
        win.simulate_keystrokes("1 ctrl-0 ctrl-= shift-right");
        win.run_until_parked();
        viewer.read_with(win, |v, _| {
            let session = v.lightbox.as_ref().unwrap();
            assert_eq!(session.mode, Mode::Side);
            assert!((session.zoom - 1.25).abs() < f32::EPSILON);
            assert_eq!(session.pan.x, px(32.));
        });
        let start = center(win, Role::Image, "1 · a.png");
        let end = start - point(px(12.), px(4.));
        win.simulate_mouse_down(start, MouseButton::Left, Default::default());
        win.simulate_mouse_move(end, MouseButton::Left, Default::default());
        win.simulate_mouse_up(end, MouseButton::Left, Default::default());
        win.run_until_parked();
        viewer.read_with(win, |v, _| {
            assert_eq!(v.lightbox.as_ref().unwrap().pan, point(px(20.), px(-4.)));
        });
        let swipe = center(win, Role::Button, "Swipe");
        win.simulate_click(swipe, Default::default());
        win.run_until_parked();
        let at = center(win, Role::Slider, "Swipe divider");
        let to = point(px(168.), at.y);
        win.simulate_mouse_down(at, MouseButton::Left, Default::default());
        win.simulate_mouse_move(to, MouseButton::Left, Default::default());
        win.simulate_mouse_up(to, MouseButton::Left, Default::default());
        win.run_until_parked();
        viewer.read_with(win, |v, _| {
            assert!((v.lightbox.as_ref().unwrap().curtain - 160. / 704.).abs() < 0.01);
        });
        win.simulate_keystrokes("3");
        win.run_until_parked();
        let at = center(win, Role::Slider, "Overlay opacity");
        win.simulate_click(point(px(536.), at.y), Default::default());
        win.run_until_parked();
        viewer.read_with(win, |v, _| {
            assert!((v.lightbox.as_ref().unwrap().opacity - 0.75).abs() < 0.01);
        });
        win.simulate_keystrokes("space");
        win.run_until_parked();
        viewer.read_with(win, |v, _| assert_eq!(v.lightbox.as_ref().unwrap().blink, Some(1)));
        win.simulate_keystrokes("space up 4 right p");
        win.run_until_parked();
        for name in [
            "Pin as wallpaper",
            "Theme Studio",
            "Mark up",
            "Ask Agent",
            "2 · Picked · b.png",
        ] {
            let at = center(win, Role::Button, name);
            assert!(at.x > px(0.) && at.x < px(720.) && at.y < px(480.));
        }
        win.simulate_keystrokes("x left");
        win.run_until_parked();
        center(win, Role::Button, "2 · Rejected · b.png");
        win.simulate_keystrokes("right x left");
    }
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    viewer.read_with(win, |v, _| {
        assert!(v.lightbox.is_none() && v.path.as_ref() == Some(&first));
    });
}

#[gpui::test]
fn a_live_comparison_keeps_both_images_after_the_source_disappears(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = photo(dir.path(), "draft.png", 12);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
    win.run_until_parked();
    std::fs::remove_file(path).unwrap();
    let old = Raster::new(1, 1, vec![255, 0, 0, 255]).unwrap();
    viewer.update(win, |s, cx| {
        s.previous = Item::snapshot(s, old.clone());
        cx.notify();
    });
    win.run_until_parked();
    let pill = center(win, Role::Button, "Updated · Compare");
    win.simulate_click(pill, Default::default());
    win.run_until_parked();
    viewer.read_with(win, |s, _| {
        let session = s.lightbox.as_ref().unwrap();
        assert_eq!(session.mode, Mode::Swipe);
        assert!(Arc::ptr_eq(&old.image, &session.items[0].raster.image));
        assert!(Arc::ptr_eq(
            &s.raster.as_ref().unwrap().image,
            &session.items[1].raster.image
        ));
        let QuoteRequest::Submit { text, .. } = session.request().unwrap();
        assert!(text.unwrap().contains("Previous"));
    });
    win.simulate_keystrokes("p ctrl-shift-p");
    win.run_until_parked();
    assert!(win.did_prompt_for_new_path());
    win.simulate_new_path_selection(|_| None);
    win.run_until_parked();
    let saved = dir.path().join("prior.png");
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    win.simulate_new_path_selection(|_| Some(saved.clone()));
    win.run_until_parked();
    assert_eq!(image::open(saved).unwrap().to_rgba8(), old.pixels().unwrap());
}

#[gpui::test]
fn a_mixed_launch_preserves_pdf_page_and_exact_frame_provenance(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let image = photo(dir.path(), "photo.png", 32);
    let pdf = pdf_document::tests::fixture_with_sizes(&[300, 400]);
    let video = media::tests::fixture(dir.path(), "mp4");
    let args = [
        image.to_str().unwrap(),
        pdf.path().to_str().unwrap(),
        "--page",
        "2",
        video.to_str().unwrap(),
        "--at-ms",
        "1500",
        "--thread",
        "origin",
        "--mode",
        "grid",
    ];
    let launch = Launch::parse(args.into_iter().map(Into::into)).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| {
        let mut v = Viewer::new(None, w, cx);
        open(&mut v, launch, cx);
        v
    });
    win.run_until_parked();
    win.simulate_keystrokes("right");
    win.run_until_parked();
    viewer.read_with(win, |v, _| {
        let s = v.lightbox.as_ref().unwrap_or_else(|| panic!("{}", v.status));
        let QuoteRequest::Submit { metadata, images, .. } = s.request().unwrap();
        assert_eq!(metadata.page, Some(2));
        assert!(images.is_empty());
    });
    win.simulate_keystrokes("right 1 2 3 4 p");
    win.run_until_parked();
    viewer.read_with(win, |v, _| {
        let s = v.lightbox.as_ref().unwrap();
        let QuoteRequest::Submit {
            metadata,
            destination,
            images,
            text,
        } = s.request().unwrap();
        assert!(images.is_empty() && text.unwrap().contains("Picked variant 3"));
        assert_eq!(destination.unwrap().thread, "origin");
        assert_eq!(metadata.timestamp_ms, Some(1500));
        assert_eq!(metadata.file_path.as_deref(), video.to_str());
        let pixels = s.selected().raster.pixels().unwrap();
        assert!(pixels[(20, 20)][2] > 230);
        assert!(!s.image_winner());
    });
}

#[gpui::test]
fn quitting_a_comparison_closes_only_its_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = photo(dir.path(), "a.png", 10);
    let second = photo(dir.path(), "b.png", 20);
    cx.update(init);
    let (other, other_window) = cx.add_window_view(|w, cx| Viewer::new(Some(second.clone()), w, cx));
    other_window.run_until_parked();
    let (_viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(first), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(vec![second.clone()]));
    win.run_until_parked();
    center(win, Role::Button, "Swipe");
    win.simulate_keystrokes("ctrl-q");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    other.read_with(cx, |viewer, _| assert_eq!(viewer.path.as_ref(), Some(&second)));
}

#[gpui::test]
fn compare_keeps_the_held_picture_when_no_document_is_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = photo(dir.path(), "held.png", 10);
    let next = photo(dir.path(), "other.png", 20);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(None, w, cx));
    win.run_until_parked();
    let held = Input::File(first.clone(), None).load().unwrap();
    std::fs::remove_file(&first).unwrap();
    viewer.update(win, |v, _| v.held = Some(held.clone()));
    for response in [None, Some(vec![first]), Some(vec![next.clone()])] {
        win.simulate_keystrokes("ctrl-d");
        win.simulate_path_prompt_response(|_| response.clone());
        win.run_until_parked();
        viewer.read_with(win, |v, _| {
            if response.as_ref().is_some_and(|paths| paths[0] == next) {
                let session = v.lightbox.as_ref().unwrap();
                assert_eq!(session.items.len(), 2);
                assert!(Arc::ptr_eq(&session.items[0].raster.image, &held.raster.image));
                assert_eq!(session.items[1].path, next);
                assert!(v.held.is_none());
            } else {
                assert!(v.lightbox.is_none());
                assert!(Arc::ptr_eq(&v.held.as_ref().unwrap().raster.image, &held.raster.image));
            }
        });
    }
}

#[gpui::test]
fn releasing_a_hold_keeps_the_open_picture_until_it_is_replaced(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = photo(dir.path(), "current.png", 40);
    let next = photo(dir.path(), "next.png", 55);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([path, next], w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-b");
    win.run_until_parked();
    let current = viewer.read_with(win, |v, _| v.held.as_ref().unwrap().raster.image.clone());
    viewer.update(win, |v, cx| {
        hold(v, cx);
        assert!(v.held.is_none());
        assert!(Arc::ptr_eq(&v.raster.as_ref().unwrap().image, &current));
        assert!(!v.retired.iter().any(|image| Arc::ptr_eq(image, &current)));
    });
    win.simulate_keystrokes("ctrl-shift-b");
    win.run_until_parked();
    win.simulate_keystrokes("n");
    win.run_until_parked();
    viewer.update(win, |v, cx| {
        assert!(!Arc::ptr_eq(&v.raster.as_ref().unwrap().image, &current));
        hold(v, cx);
        assert!(v.retired.iter().any(|image| Arc::ptr_eq(image, &current)));
    });
}

#[gpui::test]
fn holding_and_comparing_freeze_the_displayed_animation_frame(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("animation.webp");
    std::fs::write(&path, include_bytes!("../testdata/two-frames.webp")).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| {
        let mut v = Viewer::new(None, w, cx);
        v.motion = || true;
        v
    });
    win.simulate_keystrokes("ctrl-o");
    win.simulate_path_prompt_response(|_| Some(vec![path]));
    win.run_until_parked();
    let playing = |win: &mut VisualTestContext| viewer.read_with(win, |v, _| v.playback.unwrap().playing());
    assert!(playing(win));
    win.simulate_keystrokes("ctrl-shift-b");
    win.run_until_parked();
    assert!(!playing(win));
    let held = viewer.read_with(win, |v, _| v.held.as_ref().unwrap().raster.image.clone());
    win.simulate_keystrokes(".");
    win.run_until_parked();
    win.simulate_keystrokes("space");
    win.run_until_parked();
    assert!(playing(win));
    let current = viewer.read_with(win, |v, _| v.raster.as_ref().unwrap().image.clone());
    assert!(!Arc::ptr_eq(&held, &current));
    win.simulate_keystrokes("ctrl-d");
    win.run_until_parked();
    assert!(!playing(win));
    win.executor().advance_clock(std::time::Duration::from_secs(2));
    win.run_until_parked();
    viewer.read_with(win, |v, _| {
        let session = v.lightbox.as_ref().unwrap();
        assert!(Arc::ptr_eq(&session.items[0].raster.image, &held));
        assert!(Arc::ptr_eq(&session.items[1].raster.image, &current));
        assert!(Arc::ptr_eq(&v.raster.as_ref().unwrap().image, &current));
    });
}

#[gpui::test]
fn holding_a_page_compares_two_views_of_the_same_pdf(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_sizes(&[300, 400]);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(pdf.path().to_path_buf()), w, cx));
    win.simulate_resize(size(px(720.), px(480.)));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-b");
    win.run_until_parked();
    let report = crowbar_ui::assert_window_tree(win);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    for label in [
        "Release",
        "Compare",
        "Grid",
        "Mark up",
        "Select area",
        "Ask Agent",
        "Fill & Sign",
        "Go to page",
    ] {
        let bounds = report.find(Role::Button, label).unwrap().bounds.unwrap();
        assert!(
            bounds.x0 >= 0. && bounds.x1 <= 720. * scale && bounds.y1 <= 480. * scale,
            "{label} {bounds:?}"
        );
    }
    win.simulate_keystrokes("right");
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-d");
    win.run_until_parked();
    assert!(!win.did_prompt_for_paths());
    for page in 1..=2 {
        viewer.read_with(win, |v, _| {
            assert!(v.held.is_none());
            let session = v.lightbox.as_ref().unwrap();
            let QuoteRequest::Submit { metadata, .. } = session.request().unwrap();
            assert_eq!(metadata.page, Some(page));
            assert!(Arc::ptr_eq(
                &session.selected().raster.image,
                &v.pages[&(page as usize - 1)].image
            ));
        });
        win.simulate_keystrokes("right");
    }
    win.update(|w, cx| {
        viewer.update(cx, |v, cx| {
            Lightbox::run(v, Command::Close, w, cx);
            assert!(v.lightbox.is_none());
            assert_eq!(v.pages.len(), 2);
            for page in v.pages.values() {
                assert!(!v.retired.iter().any(|image| Arc::ptr_eq(image, &page.image)));
            }
        });
    });
    win.run_until_parked();
    viewer.read_with(win, |v, _| assert_eq!(v.page, 1));
}

#[gpui::test]
fn the_largest_grid_keeps_every_variant_selectable_and_failed_loading_is_transactional(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = (0..source::LIMIT)
        .map(|i| photo(dir.path(), &format!("Draft {i}.png"), i as u8))
        .collect::<Vec<_>>();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(paths[0].clone()), w, cx));
    win.simulate_resize(size(px(720.), px(480.)));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(vec![paths[1].clone(), dir.path().join("missing.png")]));
    win.run_until_parked();
    viewer.read_with(win, |s, _| {
        assert!(s.lightbox.is_none() && s.status.contains("Item 3"));
        assert_eq!(s.path.as_ref(), Some(&paths[0]));
    });
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(paths.clone()));
    win.run_until_parked();
    viewer.read_with(win, |s, _| {
        assert!(s.lightbox.is_none());
        assert_eq!(s.status, "Choose up to 11 local files.");
    });
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(paths[1..].to_vec()));
    win.run_until_parked();
    for i in 0..paths.len() {
        let pos = center(win, Role::Image, &format!("{} · Draft {i}.png", i + 1));
        assert!(pos.x > px(0.) && pos.x < px(720.) && pos.y > px(0.) && pos.y < px(480.));
        win.simulate_click(pos, Default::default());
        win.run_until_parked();
        viewer.read_with(win, |s, _| {
            let session = s.lightbox.as_ref().unwrap();
            assert_eq!(session.mode, Mode::Grid);
            assert_eq!(session.selected, i);
            assert_eq!(session.selected().raster.pixels().unwrap()[(0, 0)][0], i as u8);
        });
    }
}

#[gpui::test]
fn a_symlinked_winner_can_be_saved_for_theme_studio(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = photo(dir.path(), "original.png", 32);
    let link = dir.path().join("link.png");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let second = photo(dir.path(), "second.png", 72);
    let launch = Launch::parse([link.into_os_string(), second.into_os_string()].into_iter()).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| {
        let mut v = Viewer::new(None, w, cx);
        open(&mut v, launch, cx);
        v
    });
    win.run_until_parked();
    win.simulate_keystrokes("p ctrl-shift-p");
    win.run_until_parked();
    assert!(win.did_prompt_for_new_path());
    win.simulate_new_path_selection(|_| None);
    win.run_until_parked();
    viewer.read_with(win, |s, _| assert_eq!(s.lightbox.as_ref().unwrap().winner, Some(0)));
}

#[gpui::test]
fn release_works_while_listening_to_audio(cx: &mut TestAppContext) {
    if !media_view::tests::in_player_session() {
        return;
    }
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let held = Input::File(photo(dir.path(), "hold.png", 35), None).load().unwrap();
    let audio = media::tests::fixture(dir.path(), "wav");
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| {
        let mut v = Viewer::new(Some(audio), w, cx);
        v.held = Some(held);
        v
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        win.run_until_parked();
        if viewer.read_with(win, |s, _| !s.busy && matches!(s.document, Some(Document::Media(_)))) {
            break;
        }
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let release = center(win, Role::Button, "Release");
    win.simulate_click(release, Default::default());
    win.run_until_parked();
    viewer.read_with(win, |v, _| assert!(v.held.is_none()));
}
