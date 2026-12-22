// SPDX-License-Identifier: MIT
use super::{Frame, LauncherClient, Overlay, Screen, Target, open, pixels, test_model, window};
use gpui::{MouseButton, Role, TestAppContext, point, px, size};

#[gpui::test]
fn the_first_frame_uses_the_pointer_on_the_selected_output_without_motion(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let pointer = (459.5, 324.25);
    let target = Target {
        output: "Virtual-1".into(),
        width: 800,
        height: 600,
        scale_120: 180,
        pointer: Some(pointer),
        windows: vec![],
        window_ids: Vec::new(),
    };
    let frame = Frame::from_pixels(target, pixels(1200, 900)).unwrap();
    cx.update(|cx| open(&model, frame, cx).unwrap());
    let mut win = window(&model, cx);
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "689, 486").is_some());
    assert!(win.debug_bounds("Capture guides").is_some());
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Pick(picker) = &view.read(cx).screen else {
            panic!("not picking")
        };
        assert_eq!(picker.pointer(), pointer);
    });
}

fn center(win: &mut gpui::VisualTestContext) -> ((u32, u32), Option<u8>) {
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Pick(picker) = &view.read(cx).screen else {
            panic!("not picking")
        };
        (picker.sampled(), picker.loupe_scale())
    })
}

fn selected(win: &mut gpui::VisualTestContext) -> crate::capture::PixelRect {
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Pick(picker) = &view.read(cx).screen else {
            panic!("not picking")
        };
        picker.pixels().unwrap()
    })
}

#[gpui::test]
fn the_painted_guides_cross_on_the_sampled_pixel_before_and_after_nudging(cx: &mut TestAppContext) {
    for (scale, width, height, pointer, start) in [
        (120, 800, 600, (103.75, 161.75), (103, 161)),
        (150, 1000, 750, (103., 163.), (128, 203)),
    ] {
        let model = test_model(LauncherClient::default(), cx);
        let target = Target {
            output: "Virtual-1".into(),
            width: 800,
            height: 600,
            scale_120: scale,
            pointer: Some(pointer),
            windows: vec![],
            window_ids: Vec::new(),
        };
        let frame = Frame::from_pixels(target, pixels(width, height)).unwrap();
        cx.update(|cx| open(&model, frame, cx).unwrap());
        let mut win = window(&model, cx);
        win.simulate_scale_factor_change(scale as f32 / 120.);
        win.run_until_parked();
        let check = |win: &mut gpui::VisualTestContext, expected| {
            let (x, y) = center(win).0;
            assert_eq!((x, y), expected);
            win.update(|w, _| {
                let quads = w.painted_quads();
                for (l, t, dx, dy) in [(x, 0, 1, height), (0, y, width, 1)] {
                    let line = gpui::Bounds::new(point(px(l as f32), px(t as f32)), size(px(dx as f32), px(dy as f32)))
                        .scale(1.);
                    assert!(quads.iter().any(|q| q.bounds == line), "{scale} {line:?}");
                }
            });
        };
        check(&mut win, start);
        win.simulate_keystrokes("right down");
        check(&mut win, (start.0 + 1, start.1 + 1));
        win.simulate_mouse_move(point(px(799.9), px(599.9)), None, Default::default());
        win.run_until_parked();
        check(&mut win, (width - 1, height - 1));
        win.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn guides_cover_both_axes_follow_the_ratio_corner_and_hide_in_explicit_modes(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    assert!(win.debug_bounds("Capture guides").is_some());
    assert!(win.debug_bounds("Pointer coordinates").is_some());
    win.simulate_mouse_move(point(px(200.), px(180.)), None, Default::default());
    win.run_until_parked();
    assert!(win.debug_bounds("Selection dimensions").is_some());
    win.simulate_keystrokes("w");
    assert!(win.debug_bounds("Capture guides").is_none());
    win.simulate_keystrokes("d");
    assert!(win.debug_bounds("Capture guides").is_none());
    win.simulate_keystrokes("r tab");
    win.simulate_mouse_down(point(px(220.), px(150.)), MouseButton::Left, Default::default());
    win.simulate_mouse_move(point(px(380.), px(170.)), MouseButton::Left, Default::default());
    win.run_until_parked();
    assert_eq!(center(&mut win).0, (570, 465));
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "240 × 240 px").is_some());
    win.update(|w, _| {
        let quads = w.painted_quads();
        let hairline = 1. / w.scale_factor();
        for (x, y, width, height) in [(380., 0., hairline, 600.), (0., 310., 800., hairline)] {
            let line = gpui::Bounds::new(point(px(x), px(y)), size(px(width), px(height))).scale(w.scale_factor());
            assert!(quads.iter().any(|q| q.bounds == line));
        }
    });
    win.simulate_keystrokes("z");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        tree.find(Role::Status, "8× · 570, 465 · 240 × 240 px · #64AAD2")
            .is_some()
    );
}

#[gpui::test]
fn region_enter_and_arrows_can_capture_a_single_native_pixel_at_fractional_scale(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_mouse_move(point(px(103.), px(161.)), None, Default::default());
    win.simulate_keystrokes("e r left shift-up");
    assert_eq!(center(&mut win), ((153, 231), Some(8)));
    win.simulate_keystrokes("enter right down");
    assert_eq!(center(&mut win), ((154, 232), Some(8)));
    let rect = selected(&mut win);
    assert_eq!((rect.x, rect.y, rect.width, rect.height), (153, 231, 1, 1));
    win.simulate_keystrokes("enter");
    super::editing(&mut win).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(v.origin, (153, 231));
        assert_eq!(e.picture().source.dimensions(), (1, 1));
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn an_anchored_square_shrinks_one_native_pixel_on_either_axis(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_mouse_move(point(px(200.), px(160.)), None, Default::default());
    win.simulate_keystrokes("e r tab enter shift-right");
    for (key, edge) in [("left", 9), ("up", 8), ("right", 9), ("down", 10)] {
        win.simulate_keystrokes(key);
        let rect = selected(&mut win);
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (300, 240, edge, edge));
        assert_eq!(center(&mut win).0, (300 + edge, 240 + edge));
    }
    win.simulate_keystrokes("up enter");
    super::editing(&mut win).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.picture().source.dimensions(), (9, 9));
    });
}

#[gpui::test]
fn a_fresh_mouse_drag_starts_at_the_pointer_after_keyboard_aiming(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_mouse_move(point(px(100.), px(100.)), None, Default::default());
    win.simulate_keystrokes("r enter shift-right shift-up");
    win.simulate_mouse_move(point(px(200.), px(180.)), None, Default::default());
    super::drag(&mut win, (200., 180.), (280., 240.));
    let rect = selected(&mut win);
    assert_eq!((rect.x, rect.y, rect.width, rect.height), (300, 270, 120, 90));
}

#[gpui::test]
fn a_reversed_portrait_drag_can_shrink_before_and_after_release(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_keystrokes("r tab tab");
    let end = point(px(240.), px(200.));
    win.simulate_mouse_down(point(px(300.), px(280.)), MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    let original = selected(&mut win);
    assert_eq!((original.width, original.height), (90, 120));
    win.simulate_keystrokes("shift-right");
    let smaller = selected(&mut win);
    assert_eq!((smaller.width, smaller.height), (80, 107));
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    assert_eq!(selected(&mut win), smaller);
    win.simulate_keystrokes("shift-left");
    assert_eq!(selected(&mut win), original);
    win.simulate_keystrokes("shift-down");
    let adjusted = selected(&mut win);
    assert_eq!((adjusted.width, adjusted.height), (83, 110));
    assert_eq!((adjusted.x + adjusted.width, adjusted.y + adjusted.height), (450, 420));
    assert!(win.debug_bounds("Capture").is_some());
}

#[gpui::test]
fn smart_arrows_change_the_window_under_the_crosshair_without_anchoring(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_mouse_move(point(px(420.), px(120.)), None, Default::default());
    win.simulate_keystrokes("e left");
    assert_eq!(center(&mut win), ((629, 180), Some(8)));
    win.simulate_keystrokes("enter");
    super::editing(&mut win).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(v.origin, (150, 120));
        assert_eq!(e.picture().source.dimensions(), (480, 360));
    });
}

#[gpui::test]
fn the_loupe_flips_inside_the_display_and_samples_the_frozen_native_pixel(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let target = Target {
        output: "Virtual-1".into(),
        width: 800,
        height: 600,
        scale_120: 180,
        pointer: Some((0., 0.)),
        windows: vec![],
        window_ids: Vec::new(),
    };
    let mut image = pixels(1200, 900);
    image.put_pixel(1197, 899, image::Rgba([0x08, 0x0d, 0x12, 255]));
    image.put_pixel(1198, 899, image::Rgba([0xfc, 0xfd, 0xfe, 255]));
    image.put_pixel(1199, 899, image::Rgba([0x1a, 0x6f, 0xd9, 255]));
    let frame = Frame::from_pixels(target, image).unwrap();
    cx.update(|cx| open(&model, frame, cx).unwrap());
    let mut win = window(&model, cx);
    win.simulate_keystrokes("z");
    for (width, height) in [(213., 133.), (800., 600.)] {
        win.simulate_resize(size(px(width), px(height)));
        for (x, y) in [
            (0., 0.),
            (width, 0.),
            (0., height),
            (width, height),
            (width / 2., height / 2.),
        ] {
            win.simulate_mouse_move(point(px(x), px(y)), None, Default::default());
            win.run_until_parked();
            let b = win.debug_bounds("Pixel loupe").unwrap();
            assert!(b.left() >= px(0.) && b.right() <= px(width));
            assert!(b.top() >= px(0.) && b.bottom() <= px(height));
            assert_eq!(b.size.width, b.size.height);
            assert!(!b.contains(&point(px(x), px(y))));
        }
    }
    win.simulate_mouse_move(point(px(799.8), px(599.8)), None, Default::default());
    win.run_until_parked();
    assert_eq!(center(&mut win), ((1199, 899), Some(8)));
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "8× · 1199, 899 · #1A6FD9").is_some());
    win.update(|w, _| {
        let quads = w.painted_quads();
        for color in [0x080d12, 0xfcfdfe] {
            let tile = quads
                .iter()
                .find(|q| {
                    q.bounds.size == size(px(8.), px(8.)).scale(w.scale_factor())
                        && q.border_widths != gpui::Edges::default()
                        && q.background.as_solid() == Some(gpui::rgb(color).into())
                })
                .unwrap();
            assert_eq!(tile.border_widths.left, gpui::ScaledPixels(1.));
            assert_eq!(tile.border_widths.top, gpui::ScaledPixels(1.));
            let ink = u32::from(tile.border_color.to_rgb()) >> 8;
            assert!(crowbar_theme::contrast_ratio(ink, color) >= 4.5);
            assert!((0.1..0.3).contains(&tile.border_color.a));
        }
    });
    win.simulate_keystrokes("c");
    assert_eq!(
        cx.read_from_clipboard(),
        Some(gpui::ClipboardItem::new_string("#1A6FD9".into()))
    );
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()
        && m.screenshots.recent().is_empty()));
}

#[gpui::test]
fn alt_wheel_toggle_and_nudging_work_before_and_during_a_drag(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    for dragging in [false, true] {
        if dragging {
            win.simulate_mouse_down(point(px(250.), px(240.)), MouseButton::Left, Default::default());
            win.simulate_mouse_move(point(px(290.), px(370.)), MouseButton::Left, Default::default());
        }
        for alt in [true, false] {
            win.simulate_event(gpui::ModifiersChangedEvent {
                modifiers: gpui::Modifiers {
                    alt,
                    ..Default::default()
                },
                ..Default::default()
            });
            win.run_until_parked();
            assert_eq!(win.debug_bounds("Pixel loupe").is_some(), alt);
        }
        for (delta, zoom) in [
            (1., Some(8)),
            (1., Some(16)),
            (1., Some(16)),
            (-1., Some(8)),
            (-1., Some(4)),
            (-1., None),
        ] {
            win.simulate_event(gpui::ScrollEvent {
                position: point(px(290.), px(370.)),
                delta: gpui::ScrollDelta::Lines(point(0., delta)),
                ..Default::default()
            });
            win.run_until_parked();
            assert_eq!(center(&mut win).1, zoom);
        }
        win.simulate_keystrokes("right");
        assert!(win.debug_bounds("Pixel loupe").is_some());
        win.simulate_keystrokes("z");
        assert!(win.debug_bounds("Pixel loupe").is_none());
    }
}

#[gpui::test]
fn a_fine_scroll_accumulates_and_reverses_without_skipping_loupe_levels(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    for (pixels, zoom) in [
        (8., None),
        (8., None),
        (8., Some(8)),
        (5., Some(8)),
        (-12., Some(8)),
        (-12., Some(4)),
        (-23., Some(4)),
        (-1., None),
    ] {
        win.simulate_event(gpui::ScrollEvent {
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(pixels))),
            ..Default::default()
        });
        win.run_until_parked();
        assert_eq!(center(&mut win).1, zoom);
    }
}

#[gpui::test]
fn empty_recall_keeps_a_pending_region_available(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_keystrokes("r e");
    super::drag(&mut win, (100., 100.), (200., 180.));
    let original = selected(&mut win);
    cx.update(|cx| super::super::edit_last(&model, cx));
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some() && m.screenshot_notice.is_none()));
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "No recent screenshot").is_some());
    cx.executor().advance_clock(std::time::Duration::from_secs(4));
    win.simulate_keystrokes("h");
    cx.executor().advance_clock(std::time::Duration::from_secs(2));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "No recent screenshot").is_some());
    cx.executor().advance_clock(std::time::Duration::from_secs(5));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "No recent screenshot").is_none());
    assert_eq!(selected(&mut win), original);
}

#[gpui::test]
fn beginning_a_selection_clears_the_empty_recall_status(cx: &mut TestAppContext) {
    for input in ["canvas", "guide", "keyboard"] {
        let model = test_model(LauncherClient::default(), cx);
        let mut win = super::show(&model, cx);
        win.simulate_keystrokes("r h");
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, "No recent screenshot").is_some());
        if input == "keyboard" {
            win.simulate_keystrokes("enter right down");
        } else {
            let start = if input == "guide" {
                point(px(360.), win.debug_bounds("Region aspect ratio").unwrap().center().y)
            } else {
                point(px(120.), px(90.))
            };
            win.simulate_mouse_down(start, MouseButton::Left, Default::default());
            win.simulate_mouse_move(point(px(270.), px(160.)), Some(MouseButton::Left), Default::default());
        }
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, "No recent screenshot").is_none(), "{input}");
        win.simulate_keystrokes("escape escape");
    }
}

#[gpui::test]
fn empty_recall_leaves_the_capture_displays_preview_for_the_result(cx: &mut TestAppContext) {
    let (_dir, path) = super::TempSocketDir::new("empty-recall-display");
    let server = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    cx.simulate_display_added(gpui::DisplayId::new(2), None);
    cx.simulate_display_geometry_change(
        gpui::DisplayId::new(2),
        gpui::Bounds::new(point(px(800.), px(0.)), size(px(640.), px(480.))),
        None,
    );
    let mut win = super::show(&model, cx);
    cx.update(|cx| super::super::edit_last(&model, cx));
    win.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
    win.simulate_event(gpui::MouseExitEvent {
        position: point(px(800.), px(250.)),
        pressed_button: None,
        modifiers: Default::default(),
    });
    let peer = super::saves_one_png(server);
    win.simulate_keystrokes("ctrl-a");
    win.run_until_parked();
    assert_eq!(peer.join().unwrap(), super::clipboard(cx));
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some() && m.active_popover.is_none()));
}

#[gpui::test]
fn arrows_fine_tune_a_pending_region_and_enter_confirms_it(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_keystrokes("r e");
    super::drag(&mut win, (100., 100.), (200., 180.));
    let original = selected(&mut win);
    win.simulate_mouse_move(point(px(500.), px(400.)), None, Default::default());
    win.simulate_keystrokes("right shift-up");
    let adjusted = selected(&mut win);
    assert!(win.debug_bounds("Capture").is_some());
    assert_eq!((adjusted.x, adjusted.y), (original.x, original.y));
    assert_eq!(
        (adjusted.width, adjusted.height),
        (original.width + 1, original.height - 10)
    );
    win.simulate_keystrokes("enter");
    super::editing(&mut win).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.picture().source.dimensions(), (adjusted.width, adjusted.height));
    });
}

#[gpui::test]
fn space_slides_both_drag_corners_and_release_keeps_the_nudged_corner(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_keystrokes("r");
    let start = point(px(420.), px(320.));
    let end = point(px(240.), px(210.));
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    let original = selected(&mut win);
    let space = gpui::Keystroke::parse("space").unwrap();
    win.simulate_event(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    let moved = point(px(40.), px(60.));
    win.simulate_mouse_move(moved, MouseButton::Left, Default::default());
    let slide = selected(&mut win);
    assert_eq!((slide.width, slide.height), (original.width, original.height));
    assert_eq!((slide.x, slide.y), (60, 90));
    win.simulate_event(gpui::KeyUpEvent { keystroke: space });
    win.simulate_keystrokes("right");
    win.simulate_mouse_up(moved, MouseButton::Left, Default::default());
    let confirmed = selected(&mut win);
    assert_eq!(confirmed.x, slide.x + 1);
    assert_eq!(confirmed.width, slide.width - 1);
}

#[gpui::test]
fn sliding_after_a_ratio_change_moves_only_along_the_nudged_axis(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_keystrokes("r");
    let end = point(px(200.), px(140.));
    win.simulate_mouse_down(point(px(100.), px(100.)), MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    let space = gpui::Keystroke::parse("space").unwrap();
    win.simulate_event(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    win.simulate_keystrokes("tab");
    let mut expected = selected(&mut win);
    assert_eq!((expected.width, expected.height), (150, 150));
    win.simulate_keystrokes("right");
    expected.x += 1;
    assert_eq!(selected(&mut win), expected);
    win.simulate_event(gpui::KeyUpEvent { keystroke: space });
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    assert_eq!(selected(&mut win), expected);
}

#[gpui::test]
fn scrolling_below_four_hides_the_loupe_even_while_alt_is_held(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    let alt = gpui::Modifiers {
        alt: true,
        ..Default::default()
    };
    win.simulate_event(gpui::ModifiersChangedEvent {
        modifiers: alt,
        ..Default::default()
    });
    for expected in [Some(4), None] {
        win.simulate_event(gpui::ScrollEvent {
            delta: gpui::ScrollDelta::Lines(point(0., -1.)),
            modifiers: alt,
            ..Default::default()
        });
        win.run_until_parked();
        assert_eq!(center(&mut win).1, expected);
    }
}

#[gpui::test]
fn nudging_a_fractional_mouse_corner_preserves_the_other_edge(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = super::show(&model, cx);
    win.simulate_keystrokes("r");
    win.simulate_mouse_down(point(px(100.), px(100.)), MouseButton::Left, Default::default());
    win.simulate_mouse_move(point(px(201.), px(185.)), MouseButton::Left, Default::default());
    let original = selected(&mut win);
    win.simulate_keystrokes("right");
    let moved = selected(&mut win);
    assert_eq!(moved.height, original.height);
    assert_eq!(moved.width, original.width + 1);
    win.simulate_keystrokes("left");
    assert_eq!(selected(&mut win), original);
}
