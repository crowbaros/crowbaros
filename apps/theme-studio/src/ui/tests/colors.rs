// SPDX-License-Identifier: MIT
use super::{ThemeStore, click, init, window};
use crowbar_actions::appearance::{AppearancePaths, drafts::open_draft};
use crowbar_theme::{
    Appearance,
    editing::{ColorFormat, Link, Role as Ink},
};
use crowbar_ui::assert_window_tree;
use gpui::{Modifiers, Role, TestAppContext, VisualTestContext, point, px};

#[gpui::test]
fn colors_accept_four_formats_and_restore_links_through_locks_and_companions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_keystrokes("ctrl-n b a y");
    click(cx, "Edit colors");
    let check = |cx: &mut VisualTestContext, tone, value, link| {
        cx.run_until_parked();
        cx.update(|_, cx| {
            let draft = studio.read(cx).design.as_ref().unwrap();
            assert_eq!(draft.variant, tone);
            assert_eq!(draft.colors().accent, value);
            assert_eq!(draft.plan.link(tone, Ink::Accent), link);
        });
    };
    let dark = Appearance::Dark;
    let initial = cx.update(|_, cx| studio.read(cx).design.as_ref().unwrap().colors().accent);
    for (format, text) in [
        (ColorFormat::Hex, "#ffaabb"),
        (ColorFormat::Rgb, "92 195 238"),
        (ColorFormat::Hsl, "222 74% 61%"),
        (ColorFormat::Oklch, "78% 0.13 120"),
    ] {
        click(cx, format.label());
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        check(cx, dark, format.parse(text).unwrap().rgb, Link::Custom);
    }
    let custom = ColorFormat::Oklch.parse("78% 0.13 120").unwrap().rgb;
    click(cx, "Relink");
    check(cx, dark, initial, Link::Linked);
    cx.simulate_keystrokes("ctrl-z");
    check(cx, dark, custom, Link::Custom);
    cx.simulate_keystrokes("ctrl-shift-z");
    check(cx, dark, initial, Link::Linked);
    cx.simulate_keystrokes("ctrl-z");
    click(cx, "Lock");
    check(cx, dark, custom, Link::Locked);
    click(cx, "Generate light");
    check(cx, Appearance::Light, custom, Link::Locked);
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    check(cx, dark, custom, Link::Custom);
    cx.simulate_keystrokes("ctrl-y ctrl-y");
    check(cx, Appearance::Light, custom, Link::Locked);
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let saved = open_draft(&paths, "bay").unwrap();
    assert_eq!(saved.plan.partner(saved.variant), Some(dark));
    assert_eq!(saved.plan.link(dark, Ink::Accent), Link::Locked);
    assert_eq!(saved.colors().accent, custom);
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn incomplete_values_are_cancellable_and_cannot_leak_into_a_different_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_keystrokes("ctrl-n a b c ctrl-s");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-e ctrl-a");
    cx.simulate_input("#ff");
    cx.simulate_keystrokes("enter ctrl-s ctrl-n ctrl-o");
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_paths());
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, ColorFormat::Hex.hint()).is_some());
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.draft.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().revision(), 1);
        assert_eq!(s.design.as_ref().unwrap().name, "abc");
    });
    cx.simulate_keystrokes("ctrl-q");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Keep editing").is_some());
    cx.simulate_keystrokes("escape escape");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "HEX").is_some());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("#bbffcc");
    cx.simulate_keystrokes("enter escape ctrl-s");
    cx.run_until_parked();
    assert_eq!(
        open_draft(&AppearancePaths::from(&store), "abc")
            .unwrap()
            .colors()
            .accent,
        0xbbffcc
    );
    cx.simulate_keystrokes("ctrl-n ctrl-e ctrl-z");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.design.as_ref().unwrap().plan.is_empty());
        assert!(!s.draft.is_dirty());
    });
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn role_arrows_keep_the_choice_visible_through_a_resize_and_do_not_lose_unfinished_input(cx: &mut TestAppContext) {
    use crowbar_theme::editing::Group;
    use gpui::{Toggled, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.simulate_keystrokes("ctrl-n ctrl-e ctrl-g");
    let check = |cx: &mut VisualTestContext, role: Ink| {
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        let item = tree
            .find(Role::Button, role.label())
            .unwrap_or_else(|| panic!("missing {}", role.label()));
        assert_eq!(item.toggled, Some(Toggled::True), "{}", role.label());
        let rect = item.bounds.unwrap();
        let (height, scale) = cx.update(|w, _| {
            (
                f64::from(f32::from(w.viewport_size().height)),
                f64::from(w.scale_factor()),
            )
        });
        assert!(
            rect.y0 >= 30. * scale && rect.y1 <= height * scale && rect.height() >= 28. * scale,
            "{} {rect:?}",
            role.label()
        );
    };
    check(cx, Ink::Accent);
    cx.simulate_keystrokes("end");
    check(cx, Ink::Ansi15);
    cx.simulate_resize(size(px(213.), px(133.)));
    check(cx, Ink::Ansi15);
    cx.simulate_keystrokes("home");
    for (i, group) in Group::ALL.into_iter().enumerate() {
        if i > 0 {
            cx.simulate_keystrokes("right");
        }
        for (k, role) in group.roles().enumerate() {
            if k > 0 {
                cx.simulate_keystrokes("down");
            }
            check(cx, role);
        }
    }
    cx.simulate_keystrokes("enter ctrl-2 ctrl-a");
    cx.simulate_input("18 29 46");
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let draft = studio.read(cx).design.as_ref().unwrap();
        assert_eq!(draft.colors().ansi[15], 0x121d2e);
        assert_eq!(draft.study, crowbar_theme::extract::Study::Natural);
    });
    cx.simulate_resize(size(px(960.), px(640.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("12 2");
    cx.simulate_keystrokes("ctrl-g down");
    cx.run_until_parked();
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, ColorFormat::Rgb.hint())
            .is_some()
    );
    cx.simulate_keystrokes("escape ctrl-g home right right");
    check(cx, Ink::Accent);
}

#[gpui::test]
fn the_eyedropper_samples_only_the_visible_draft_picture_with_the_keyboard_or_pointer(cx: &mut TestAppContext) {
    use gpui::size;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cove.png");
    let image = image::RgbaImage::from_fn(10, 6, |x, y| {
        if x == 0 && y == 0 {
            image::Rgba([200, 20, 40, 128])
        } else {
            image::Rgba([10 + x as u8, 100 + y as u8, 80, 255])
        }
    });
    image.save(&path).unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), Some(path.clone()));
    std::fs::remove_file(path).unwrap();
    cx.simulate_keystrokes("ctrl-e");
    let accent =
        |cx: &mut VisualTestContext| cx.update(|_, cx| studio.read(cx).design.as_ref().unwrap().colors().accent);
    let original = accent(cx);
    click(cx, "Eyedropper");
    cx.simulate_keystrokes("right down ctrl-l ctrl-s ctrl-o");
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_paths());
    assert_eq!(accent(cx), original);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Sample wallpaper").is_some());
    cx.simulate_keystrokes("escape");
    assert_eq!(accent(cx), original);
    click(cx, "Eyedropper");
    cx.simulate_keystrokes("right down enter");
    cx.run_until_parked();
    assert_eq!(accent(cx), 0x106850);
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(accent(cx), original);
    for (width, height) in [(920., 620.), (213., 133.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        click(cx, "Eyedropper");
        let tree = assert_window_tree(cx);
        let area = tree.find(Role::Button, "Sample wallpaper").unwrap().bounds.unwrap();
        let (scale, ground) = cx.update(|w, cx| (f64::from(w.scale_factor()), studio.read(cx).palette.canvas));
        let center = point(
            px((f64::midpoint(area.x0, area.x1) / scale) as f32),
            px((f64::midpoint(area.y0, area.y1) / scale) as f32),
        );
        cx.simulate_click(point(px(2.), center.y), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(accent(cx), original);
        assert!(assert_window_tree(cx).find(Role::Button, "Sample wallpaper").is_some());
        let at = point(
            px(((area.x0 + area.width() * 0.05) / scale) as f32),
            px(((area.y0 + area.height() / 12.) / scale) as f32),
        );
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked();
        let mixed = crowbar_theme::mix(ground, 0xc81428, 128. / 255.);
        let label = format!("Sample {}", crowbar_theme::hex(mixed));
        assert!(
            assert_window_tree(cx).find(Role::Status, &label).is_some(),
            "{label} at {width}"
        );
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(accent(cx), mixed, "{width}");
        let hue = assert_window_tree(cx)
            .find(Role::Slider, "Hue")
            .unwrap()
            .numeric_value
            .unwrap();
        assert!((hue - crowbar_theme::editing::rgb_to_oklch(mixed)[2]).abs() < 1e-6);
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(accent(cx), original);
    }
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn the_blank_draft_eyedropper_can_copy_a_role_without_changing_its_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.simulate_keystrokes("ctrl-n ctrl-e");
    click(cx, "Eyedropper");
    assert!(assert_window_tree(cx).find(Role::Button, "Sample palette").is_some());
    cx.simulate_keystrokes("home enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let d = studio.read(cx).design.as_ref().unwrap();
        assert_eq!(d.colors().accent, d.colors().canvas);
        assert_eq!(d.plan.link(d.variant, Ink::Canvas), Link::Linked);
        assert_eq!(d.plan.link(d.variant, Ink::Accent), Link::Custom);
    });
}

#[gpui::test]
fn the_working_example_and_pair_measurements_follow_the_selected_role_and_simulation(cx: &mut TestAppContext) {
    use crowbar_theme::editing::{Vision, measurements};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_keystrokes("ctrl-n ctrl-e");
    cx.run_until_parked();
    let initial = cx.update(|_, cx| studio.read(cx).design.as_ref().unwrap().colors());
    let check = |cx: &mut VisualTestContext, role: Ink, vision: Vision| {
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        let usage = format!("{} · {}", role.label(), role.usage());
        assert!(tree.find(Role::Status, &usage).is_some(), "{usage}");
        let sample = tree.find(Role::Group, "Working preview").unwrap();
        assert!(sample.value.as_ref().unwrap().contains(vision.label()));
        let pairs = measurements(&initial);
        for pair in pairs.iter().filter(|p| p.uses(role)) {
            let label = pair.simulate(vision).to_string();
            assert!(tree.find(Role::Status, &label).is_some(), "missing {label}");
        }
    };
    for vision in crowbar_theme::editing::Vision::ALL {
        check(cx, Ink::Accent, vision);
        click(cx, &format!("Vision · {}", vision.label()));
    }
    for (keys, role) in [
        ("home right", Ink::Text),
        ("right down", Ink::OnAccent),
        ("right right right", Ink::Keyword),
        ("right down down", Ink::Ansi2),
        ("end", Ink::Ansi15),
    ] {
        cx.simulate_keystrokes("ctrl-g");
        cx.simulate_keystrokes(keys);
        cx.simulate_keystrokes("enter");
        check(cx, role, Vision::Standard);
    }
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.design.as_ref().unwrap().colors(), initial);
        assert!(!s.draft.is_dirty());
    });
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn previewing_a_correction_keeps_the_original_until_accepted_and_is_one_undo_step(cx: &mut TestAppContext) {
    use crowbar_theme::{editing::measurements, hex};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_keystrokes("ctrl-n b a y ctrl-e");
    click(cx, "Lock");
    click(cx, "Text");
    let draft = |cx: &mut VisualTestContext| cx.update(|_, cx| studio.read(cx).design.clone().unwrap());
    let start = draft(cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&hex(start.colors().canvas));
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Status, "Contrast adjusted").is_some());
    assert_eq!(draft(cx).plan, start.plan);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let before = draft(cx);
    let proposed = before.correction().unwrap();
    let tree = assert_window_tree(cx);
    assert!(
        tree.find(Role::Status, "Text on Canvas · 1.000:1 (target 4.5:1)")
            .is_some()
    );
    click(cx, "Preview correction");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Use correction").is_some());
    let proposed_text = proposed.resolve(before.variant, before.colors()).text;
    let message = format!("Text · {} → {} · Custom", hex(before.colors().text), hex(proposed_text));
    assert!(tree.find(Role::Status, &message).is_some(), "{message}");
    cx.simulate_keystrokes("ctrl-s ctrl-l ctrl-z");
    assert_eq!(draft(cx).plan, before.plan);
    assert_eq!(draft(cx).revision(), 0);
    click(cx, "Cancel");
    assert_eq!(draft(cx).plan, before.plan);
    click(cx, "Preview correction");
    click(cx, "Use correction");
    let after = draft(cx);
    assert_eq!(after.plan, proposed);
    assert_eq!(after.colors().accent, start.colors().accent);
    assert_eq!(after.plan.link(after.variant, Ink::Accent), Link::Locked);
    assert!(measurements(&after.colors()).iter().all(|pair| pair.contrast.passes()));
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(draft(cx).plan, before.plan);
    cx.simulate_keystrokes("ctrl-shift-z");
    assert_eq!(draft(cx).plan, after.plan);
    assert!(!store.active_path().exists());
}

fn compact_colors(cx: &mut TestAppContext) -> &mut VisualTestContext {
    use crowbar_theme::typography::Weight;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(super::largest_text());
            s.palette.interface.weight = Weight::Bold;
            cx.notify();
        });
    });
    cx.simulate_keystrokes("f11");
    cx.simulate_resize(gpui::size(px(213.), px(133.)));
    cx.simulate_keystrokes("ctrl-n r e e f ctrl-e");
    cx.run_until_parked();
    cx
}

#[gpui::test]
fn compact_color_entry_keeps_role_format_value_and_feedback_together(cx: &mut TestAppContext) {
    let cx = compact_colors(cx);
    let check = |cx: &mut VisualTestContext, role: Ink, format: ColorFormat, message: Option<&str>| {
        cx.run_until_parked();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let tree = assert_window_tree(cx);
        let field = tree.find(Role::TextInput, "Color value").unwrap().bounds.unwrap();
        let choose = tree.find(Role::Button, "Choose role").unwrap();
        assert_eq!(choose.value.as_deref(), Some(role.label()));
        let format = tree.find(Role::Button, format.label()).unwrap();
        for control in [choose, format] {
            let bounds = control.bounds.unwrap();
            assert!(
                bounds.y0 >= 30. * scale && bounds.height() >= 24. * scale && bounds.y1 <= field.y0 + 1.,
                "{} {bounds:?} above {field:?}",
                role.label()
            );
            assert!(bounds.x0 >= 0. && bounds.x1 <= 213. * scale);
        }
        assert!(field.height() >= 18. * scale && field.y1 <= 133. * scale, "{field:?}");
        if let Some(message) = message {
            let bounds = tree.find(Role::Status, message).unwrap().bounds.unwrap();
            assert!(
                bounds.y0 >= field.y1 - 1. && bounds.y1 <= 133. * scale && bounds.height() >= 12. * scale,
                "{message} {bounds:?} under {field:?}"
            );
        } else {
            assert!(tree.find(Role::Status, "Chroma reduced to fit sRGB.").is_none());
        }
    };
    check(cx, Ink::Accent, ColorFormat::Hex, None);
    for (i, format) in ColorFormat::ALL.into_iter().enumerate() {
        cx.simulate_keystrokes(&format!("ctrl-{} ctrl-a", i + 1));
        cx.simulate_input("?");
        cx.simulate_keystrokes("enter");
        check(cx, Ink::Accent, format, Some(format.hint()));
        cx.simulate_keystrokes("escape");
    }
    cx.simulate_keystrokes("ctrl-g end enter ctrl-4 ctrl-a");
    cx.simulate_input("78% 0.29 188");
    check(cx, Ink::Ansi15, ColorFormat::Oklch, Some("Chroma reduced to fit sRGB."));
    cx.simulate_keystrokes("enter");
    check(cx, Ink::Ansi15, ColorFormat::Oklch, Some("Chroma reduced to fit sRGB."));
    click(cx, "OKLCH");
    check(cx, Ink::Ansi15, ColorFormat::Hex, None);
    cx.simulate_keystrokes("ctrl-4 ctrl-a");
    cx.simulate_input("78% 0.29 188");
    cx.simulate_keystrokes("ctrl-1");
    check(cx, Ink::Ansi15, ColorFormat::Hex, None);
}

#[gpui::test]
fn keeping_a_color_edit_after_paging_reveals_the_field_again(cx: &mut TestAppContext) {
    let cx = compact_colors(cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("#789abc");
    for _ in 0..7 {
        cx.simulate_keystrokes("shift-pagedown");
        cx.run_until_parked();
    }
    cx.simulate_keystrokes("ctrl-q");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Keep editing").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let field = tree.find(Role::TextInput, "Color value").unwrap();
    let bounds = field.bounds.unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        bounds.y0 >= 30. * scale && bounds.height() >= 18. * scale && bounds.y1 <= 133. * scale,
        "{bounds:?}"
    );
    assert_eq!(field.value.as_deref(), Some("#789abc"));
}

#[gpui::test]
fn the_tone_ramp_is_one_tab_stop_with_arrow_navigation(cx: &mut TestAppContext) {
    use crowbar_theme::editing::ramp;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.simulate_keystrokes("ctrl-n ctrl-e");
    cx.run_until_parked();
    let accent =
        |cx: &mut VisualTestContext| cx.update(|_, cx| studio.read(cx).design.as_ref().unwrap().colors().accent);
    let initial = accent(cx);
    for (keys, index) in [("right", 5), ("home right", 1), ("end left", 7)] {
        cx.simulate_keystrokes("tab tab");
        cx.simulate_keystrokes(keys);
        assert_eq!(accent(cx), initial);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(accent(cx), ramp(initial)[index], "{keys}");
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        assert_eq!(accent(cx), initial);
    }
    cx.simulate_keystrokes("tab tab left tab tab tab enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let draft = studio.read(cx).design.as_ref().unwrap();
        assert_eq!(draft.variant, Appearance::Light);
        assert_eq!(draft.plan.link(draft.variant, Ink::Accent), Link::Linked);
    });
}

#[gpui::test]
fn compact_colors_fit_a_complete_ramp_and_keep_the_role_visible_while_locked(cx: &mut TestAppContext) {
    let cx = compact_colors(cx);
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    for keys in ["", "tab tab end"] {
        if !keys.is_empty() {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
        }
        let tree = assert_window_tree(cx);
        let field = tree.find(Role::TextInput, "Color value").unwrap();
        let color = crowbar_theme::parse_hex(field.value.as_deref().unwrap()).unwrap();
        let role = tree.find(Role::Button, "Choose role").unwrap().bounds.unwrap();
        assert!(role.y0 >= 30. * scale && role.height() >= 24. * scale, "{role:?}");
        for (i, shade) in crowbar_theme::editing::ramp(color).into_iter().enumerate() {
            let label = format!("Tone {} · {}", (i + 1) * 10, crowbar_theme::hex(shade));
            let bounds = tree.find(Role::Button, &label).unwrap().bounds.unwrap();
            assert!(
                bounds.y1 <= 133. * scale && bounds.height() >= 23. * scale,
                "{label} {bounds:?}"
            );
        }
    }
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let button = tree.find(Role::Button, "Unlock").unwrap().bounds.unwrap();
    let role = tree.find(Role::Button, "Choose role").unwrap().bounds.unwrap();
    assert!(role.y0 >= 30. * scale && role.height() >= 24. * scale && role.y1 <= button.y0);
    assert!(button.y1 <= 133. * scale && button.height() >= 28. * scale);
}

#[gpui::test]
fn undoing_back_to_a_saved_palette_clears_only_the_color_edits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    let dirty = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|_, cx| studio.read(cx).draft.is_dirty())
    };
    cx.simulate_keystrokes("ctrl-n s a i l ctrl-s");
    assert!(!dirty(cx));
    cx.simulate_keystrokes("ctrl-e ctrl-l");
    assert!(dirty(cx));
    cx.simulate_keystrokes("ctrl-z");
    assert!(!dirty(cx));
    cx.simulate_keystrokes("ctrl-y ctrl-s");
    assert!(!dirty(cx));
    cx.simulate_keystrokes("ctrl-e ctrl-z");
    assert!(dirty(cx));
    cx.simulate_keystrokes("ctrl-y");
    assert!(!dirty(cx));
    cx.simulate_keystrokes("ctrl-shift-s");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Save theme").is_some());
    cx.simulate_keystrokes("escape");
    cx.update(|w, cx| studio.update(cx, |s, cx| s.focus_editor(w, cx)));
    cx.simulate_keystrokes("ctrl-a c o v e ctrl-e ctrl-l ctrl-z");
    assert!(dirty(cx));
    cx.simulate_keystrokes("ctrl-s");
    assert!(!dirty(cx));
    let draft = open_draft(&AppearancePaths::from(&store), "sail").unwrap();
    assert_eq!(draft.name, "cove");
    assert_eq!(draft.revision(), 3);
    assert_eq!(draft.variant, Appearance::Light);
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn linked_roles_identify_their_source_and_a_third_tone_explains_the_pair_change(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.simulate_keystrokes("ctrl-n ctrl-e");
    let status = |cx: &mut VisualTestContext, text: &str| {
        cx.run_until_parked();
        assert!(assert_window_tree(cx).find(Role::Status, text).is_some(), "{text}");
    };
    cx.simulate_keystrokes("ctrl-g home right right down down down enter");
    status(cx, "Linked to Accent");
    cx.simulate_keystrokes("ctrl-g right right right enter");
    status(cx, "Linked to Focus");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("#fce19a");
    cx.simulate_keystrokes("enter ctrl-l");
    status(cx, "Linked to Dark");
    cx.simulate_keystrokes("escape");
    click(cx, "Paper");
    cx.simulate_keystrokes("ctrl-e");
    status(
        cx,
        "Generating a companion replaces the Dark and Light link. Your custom colors stay.",
    );
    cx.simulate_keystrokes("ctrl-l");
    cx.run_until_parked();
    let pair = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let draft = studio.read(cx).design.as_ref().unwrap();
            assert_eq!(draft.plan.link(Appearance::Dark, Ink::Keyword), Link::Custom);
            draft.plan.partner(Appearance::Dark)
        })
    };
    assert_eq!(pair(cx), Some(Appearance::WarmPaper));
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(pair(cx), Some(Appearance::Light));
}

#[gpui::test]
fn adding_wallpaper_keeps_the_color_history_but_a_new_source_starts_fresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let picture = dir.path().join("Blue.png");
    image::RgbImage::from_pixel(12, 6, image::Rgb([14, 69, 185]))
        .save(&picture)
        .unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.simulate_keystrokes("ctrl-n ctrl-e ctrl-a");
    cx.simulate_input("#ea91ca");
    cx.simulate_keystrokes("enter escape ctrl-shift-o");
    cx.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
    cx.run_until_parked();
    let check = |cx: &mut VisualTestContext, link| {
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = studio.read(cx);
            let draft = s.design.as_ref().unwrap();
            assert_eq!(draft.pictures().len(), 1);
            assert_eq!(draft.plan.link(draft.variant, Ink::Accent), link);
            assert!(s.draft.is_dirty());
        });
    };
    cx.simulate_keystrokes("ctrl-e ctrl-z");
    check(cx, Link::Linked);
    cx.simulate_keystrokes("ctrl-y");
    check(cx, Link::Custom);
    cx.simulate_keystrokes("escape ctrl-o");
    cx.simulate_path_prompt_response(|_| Some(vec![picture]));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-e ctrl-z");
    check(cx, Link::Custom);
    cx.update(|_, cx| assert_eq!(studio.read(cx).design.as_ref().unwrap().accent.rgb(), 0x0e45b9));
}

#[gpui::test]
fn a_correction_keeps_the_display_notice_with_cancel_and_apply_at_minimum_size(cx: &mut TestAppContext) {
    use crowbar_theme::{accessibility::ContrastMode, typography::Weight};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette.contrast = ContrastMode::High;
            s.palette = s.palette.with_text_size(super::large_text());
            s.palette.interface.weight = Weight::Bold;
            cx.notify();
        });
    });
    cx.simulate_keystrokes("f11");
    cx.simulate_resize(gpui::size(px(213.), px(133.)));
    cx.simulate_keystrokes("ctrl-n ctrl-e ctrl-g home right enter ctrl-a");
    cx.simulate_input("#000000");
    cx.simulate_keystrokes("enter tab tab tab tab tab tab tab tab tab");
    cx.run_until_parked();
    click(cx, "Preview correction");
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let tree = assert_window_tree(cx);
    let warning = tree.find(Role::Status, "High contrast").unwrap().bounds.unwrap();
    let cancel = tree.find(Role::Button, "Cancel").unwrap().bounds.unwrap();
    let accept = tree.find(Role::Button, "Use correction").unwrap().bounds.unwrap();
    assert!(cancel.x1 <= warning.x0 && warning.x1 <= accept.x0);
    assert!(cancel.x0 >= 0. && accept.x1 <= 213. * scale);
    assert!(warning.height() >= 24. * scale && warning.y1 <= 34. * scale);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Choose role").is_some());
}

#[gpui::test]
fn unavailable_redo_keeps_pending_color_input_and_keyboard_focus(cx: &mut TestAppContext) {
    use crate::ui::{ColorCommand, StudioControl};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_keystrokes("ctrl-n ctrl-e ctrl-a");
    cx.simulate_input("#ffb877");
    cx.simulate_keystrokes("enter ctrl-z");
    for entry in ["#ba97eb", "#44"] {
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(entry);
        cx.simulate_keystrokes("tab");
        for key in ["ctrl-y", "ctrl-shift-z"] {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            let tree = assert_window_tree(cx);
            let field = tree.find(Role::TextInput, "Color value").unwrap();
            assert_eq!(field.value.as_deref(), Some(entry), "{key}");
            cx.update(|w, cx| {
                let s = studio.read(cx);
                assert!(
                    s.controls
                        .get(&StudioControl::Color(ColorCommand::Pick))
                        .unwrap()
                        .is_focused(w)
                );
                assert!(s.design.as_ref().unwrap().plan.is_empty());
            });
        }
        cx.simulate_keystrokes("escape");
    }
    cx.simulate_keystrokes("ctrl-y");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(studio.read(cx).design.as_ref().unwrap().colors().accent, 0xffb877));
    assert!(!store.active_path().exists());
}

#[gpui::test]
async fn a_valid_color_previews_before_enter_and_undo_or_saving_a_draft_releases_it(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::preview_fixture;
    use std::os::unix::net::UnixListener;
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let socket = dir.path().join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let paths = AppearancePaths::from(&store).with_launcher_socket(socket);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.update(|_, cx| studio.update(cx, |s, _| s.paths = paths.clone()));
    cx.simulate_keystrokes("ctrl-n b a y ctrl-s");
    cx.run_until_parked();
    let original = open_draft(&paths, "bay").unwrap();
    cx.simulate_keystrokes("ctrl-e ctrl-a");
    cx.simulate_input("#ab");
    cx.run_until_parked();
    assert!(!cx.read(|cx| studio.read(cx).desktop.showing()));
    let first = preview_fixture::receive(&listener);
    cx.simulate_input("cdef");
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    let shown = first.join().unwrap();
    cx.run_until_parked();
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Desktop preview · Colors")
            .is_some()
    );
    assert_eq!(shown.edit.active.theme_id, "draft-preview");
    assert_eq!(shown.edit.active.colors.accent, 0xabcdef);
    assert!(shown.edit.settings.editor.is_none());
    assert!(!shown.edit.keep_wallpaper);
    assert!(shown.edit.active.background.is_none());
    assert!(shown.pixels.is_empty());
    assert_eq!(
        cx.read(|cx| studio.read(cx).design.as_ref().unwrap().colors()),
        original.colors()
    );
    assert_eq!(open_draft(&paths, "bay").unwrap().colors(), original.colors());
    cx.simulate_keystrokes("enter ctrl-z");
    cx.run_until_parked();
    shown.assert_released();
    let second = preview_fixture::receive(&listener);
    cx.simulate_keystrokes("ctrl-y");
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    let shown = second.join().unwrap();
    assert_eq!(shown.edit.active.colors.accent, 0xabcdef);
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    shown.assert_released();
    assert_eq!(open_draft(&paths, "bay").unwrap().colors().accent, 0xabcdef);
    assert!(store.saved_appearance().unwrap().is_none());
}

fn slider(cx: &mut VisualTestContext, name: &str) -> gpui::Point<gpui::Pixels> {
    cx.run_until_parked();
    let scale = cx.update(|w, _| w.scale_factor());
    assert_window_tree(cx)
        .find(Role::Slider, name)
        .unwrap()
        .center_logical(scale)
        .unwrap()
}

fn color_value(cx: &mut VisualTestContext) -> String {
    assert_window_tree(cx)
        .find(Role::TextInput, "Color value")
        .unwrap()
        .value
        .clone()
        .unwrap()
}

#[gpui::test]
async fn dragging_previews_the_measured_role_locally_and_releases_one_desktop_edit(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::preview_fixture;
    use crowbar_theme::editing::{Vision, measurements};
    use gpui::MouseButton::Left;
    use std::os::unix::net::UnixListener;
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let socket = dir.path().join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let paths = AppearancePaths::from(&store).with_launcher_socket(socket);
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.update(|_, cx| studio.update(cx, |s, _| s.paths = paths));
    cx.simulate_keystrokes("ctrl-n b a y ctrl-s");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-e");
    let original = color_value(cx);
    let before = cx.read(|cx| studio.read(cx).design.clone().unwrap());
    click(cx, "Vision · Original");
    let center = slider(cx, "Lightness and chroma");
    let next = center + point(px(-49.), px(-20.));
    cx.simulate_mouse_down(center, Left, Modifiers::none());
    let first = color_value(cx);
    cx.simulate_mouse_move(next, Left, Modifiers::none());
    cx.run_until_parked();
    let second = color_value(cx);
    assert_ne!(first, second);
    let working = cx.read(|cx| {
        let s = studio.read(cx);
        assert!(!s.draft.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().plan, before.plan);
        s.colors.preview(&before, cx).colors()
    });
    assert_eq!(crowbar_theme::hex(working.accent), second);
    let tree = assert_window_tree(cx);
    for pair in measurements(&working).into_iter().filter(|pair| pair.uses(Ink::Accent)) {
        let label = pair.simulate(Vision::Protanopia).to_string();
        assert!(tree.find(Role::Status, &label).is_some(), "{label}");
    }
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(next, Left, Modifiers::none());
    assert_eq!(color_value(cx), original);
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    cx.simulate_mouse_down(center, Left, Modifiers::none());
    cx.simulate_mouse_move(next, Left, Modifiers::none());
    cx.run_until_parked();
    let chosen = color_value(cx);
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    listener.set_nonblocking(false).unwrap();
    let preview = preview_fixture::receive(&listener);
    cx.simulate_mouse_up(next, Left, Modifiers::none());
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    let shown = preview.join().unwrap();
    assert_eq!(crowbar_theme::hex(shown.edit.active.colors.accent), chosen);
    assert_eq!(color_value(cx), chosen);
    let rail = slider(cx, "Hue");
    cx.simulate_mouse_down(rail, Left, Modifiers::none());
    cx.run_until_parked();
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Theme Studio preview · Colors")
            .is_some()
    );
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(rail, Left, Modifiers::none());
    cx.run_until_parked();
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Desktop preview · Colors")
            .is_some()
    );
    assert_eq!(color_value(cx), chosen);
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    shown.assert_released();
    assert_eq!(color_value(cx), original);
    cx.read(|cx| {
        let s = studio.read(cx);
        assert_eq!(s.design.as_ref().unwrap().plan, before.plan);
        assert!(!s.draft.is_dirty());
    });
}

#[gpui::test]
fn a_window_close_checks_the_draft_without_the_drag_preview(cx: &mut TestAppContext) {
    use gpui::MouseButton::Left;
    let dir = tempfile::tempdir().unwrap();
    cx.update(init);
    let (studio, cx) = window(
        cx,
        ThemeStore::new(dir.path().join("config"), dir.path().join("system")),
        None,
    );
    let close = |cx: &mut VisualTestContext, clean| {
        let center = slider(cx, "Hue");
        cx.simulate_mouse_down(center, Left, Modifiers::none());
        cx.run_until_parked();
        assert!(cx.read(|cx| studio.read(cx).colors.picker.dragging()));
        let allowed = cx.update(|w, cx| studio.update(cx, |s, cx| s.can_leave(None, w, cx)));
        assert_eq!(allowed, clean);
        assert!(!cx.read(|cx| studio.read(cx).colors.picker.dragging()));
        cx.simulate_mouse_up(center, Left, Modifiers::none());
        cx.run_until_parked();
        if !allowed {
            click(cx, "Keep editing");
        }
    };
    cx.simulate_keystrokes("ctrl-n b a y ctrl-s");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-e");
    let original = color_value(cx);
    close(cx, true);
    assert_eq!(color_value(cx), original);
    click(cx, "HEX");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("#ab");
    close(cx, false);
    assert_eq!(color_value(cx), "#ab");
    cx.simulate_keystrokes("escape escape");
    click(cx, "Custom…");
    cx.simulate_keystrokes("shift-down");
    let committed = cx.read(|cx| studio.read(cx).design.as_ref().unwrap().accent);
    close(cx, false);
    assert_eq!(cx.read(|cx| studio.read(cx).design.as_ref().unwrap().accent), committed);
    assert!(cx.read(|cx| studio.read(cx).colors.starting_preview().is_none()));
}

#[gpui::test]
fn shrinking_to_one_row_during_a_pick_restores_the_sample_or_unfinished_entry(cx: &mut TestAppContext) {
    use gpui::MouseButton::Left;
    let dir = tempfile::tempdir().unwrap();
    cx.update(init);
    let (studio, cx) = window(
        cx,
        ThemeStore::new(dir.path().join("config"), dir.path().join("system")),
        None,
    );
    cx.simulate_keystrokes("ctrl-n");
    let size = cx.update(|w, _| w.viewport_size());
    let interrupt = |cx: &mut VisualTestContext| {
        let point = slider(cx, "Lightness and chroma");
        cx.simulate_mouse_down(point, Left, Modifiers::none());
        cx.run_until_parked();
        assert!(cx.read(|cx| studio.read(cx).colors.picker.dragging()));
        cx.simulate_resize(gpui::size(size.width, px(60.)));
        cx.run_until_parked();
        assert!(
            assert_window_tree(cx)
                .find(Role::Slider, "Lightness and chroma")
                .is_none()
        );
        cx.simulate_mouse_up(point, Left, Modifiers::none());
        cx.simulate_resize(size);
        cx.run_until_parked();
        assert!(!cx.read(|cx| studio.read(cx).colors.picker.dragging()));
    };
    click(cx, "Custom…");
    interrupt(cx);
    assert!(cx.read(|cx| studio.read(cx).colors.starting_preview().is_none()));
    cx.simulate_keystrokes("escape ctrl-e ctrl-a");
    cx.simulate_input("#ab");
    interrupt(cx);
    assert_eq!(color_value(cx), "#ab");
}

#[gpui::test]
fn dragging_over_pending_or_invalid_text_keeps_the_plane_under_the_pointer(cx: &mut TestAppContext) {
    use gpui::MouseButton::Left;
    let dir = tempfile::tempdir().unwrap();
    cx.update(init);
    let (_, cx) = window(
        cx,
        ThemeStore::new(dir.path().join("config"), dir.path().join("system")),
        None,
    );
    cx.simulate_keystrokes("ctrl-n ctrl-e");
    for text in ["#91cdee", "#abc"] {
        click(cx, "HEX");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(text);
        let center = slider(cx, "Lightness and chroma");
        for cancel in [true, false] {
            cx.simulate_mouse_down(center, Left, Modifiers::none());
            let moved = slider(cx, "Lightness and chroma");
            assert!((moved.y - center.y).abs() <= px(1.), "{center:?} to {moved:?}");
            let value = assert_window_tree(cx)
                .find(Role::Slider, "Lightness and chroma")
                .unwrap()
                .numeric_value
                .unwrap();
            assert!((value - 50.).abs() < 1., "{value}");
            if cancel {
                cx.simulate_keystrokes("escape");
            }
            cx.simulate_mouse_up(center, Left, Modifiers::none());
            let after = slider(cx, "Lightness and chroma");
            assert!((after.y - center.y).abs() <= px(1.), "{center:?} to {after:?}");
            if cancel {
                assert_eq!(color_value(cx), text);
            }
        }
    }
}

#[gpui::test]
fn typed_colors_tones_and_keyboard_picks_share_the_active_format_and_cursor(cx: &mut TestAppContext) {
    use crowbar_theme::editing::{ramp, rgb_to_oklch};
    let dir = tempfile::tempdir().unwrap();
    cx.update(init);
    let (studio, cx) = window(
        cx,
        ThemeStore::new(dir.path().join("config"), dir.path().join("system")),
        None,
    );
    cx.simulate_keystrokes("ctrl-n ctrl-e");
    let hue = |cx: &mut VisualTestContext| {
        assert_window_tree(cx)
            .find(Role::Slider, "Hue")
            .unwrap()
            .numeric_value
            .unwrap()
    };
    for (format, rgb) in ColorFormat::ALL
        .into_iter()
        .zip([0xff8800, 0x42aa61, 0x8222bc, 0x33ccff])
    {
        click(cx, format.label());
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(&format.format(rgb));
        cx.run_until_parked();
        assert!((hue(cx) - rgb_to_oklch(rgb)[2]).abs() < 1e-6);
        cx.simulate_keystrokes("enter tab tab right enter");
        cx.run_until_parked();
        let tone = ramp(rgb)[5];
        assert_eq!(color_value(cx), format.format(tone));
        assert!((hue(cx) - rgb_to_oklch(tone)[2]).abs() < 1e-6);
        cx.simulate_keystrokes("tab tab tab shift-down");
        cx.run_until_parked();
        let picked = cx.read(|cx| studio.read(cx).design.as_ref().unwrap().colors().accent);
        assert_ne!(picked, tone);
        assert_eq!(color_value(cx), format.format(picked));
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(color_value(cx), format.format(tone));
    }
}

#[gpui::test]
fn one_undo_reverts_a_held_picker_key_but_separate_presses_stay_distinct(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(init);
    let (studio, cx) = window(
        cx,
        ThemeStore::new(dir.path().join("config"), dir.path().join("system")),
        None,
    );
    cx.simulate_keystrokes("ctrl-n");
    for starting in [true, false] {
        if starting {
            click(cx, "Custom…");
        } else {
            cx.simulate_keystrokes("ctrl-e tab tab tab");
        }
        let current = |cx: &VisualTestContext| {
            cx.read(|cx| {
                let draft = studio.read(cx).design.as_ref().unwrap();
                if starting {
                    draft.accent.rgb()
                } else {
                    draft.colors().accent
                }
            })
        };
        let original = current(cx);
        cx.simulate_keystrokes("down");
        let single = current(cx);
        assert_ne!(original, single);
        let down = gpui::Keystroke::parse("down").unwrap();
        for is_held in [false, true, true, true] {
            let before = current(cx);
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: down.clone(),
                is_held,
                prefer_character_input: false,
            });
            cx.run_until_parked();
            assert_ne!(current(cx), before);
        }
        cx.simulate_event(gpui::KeyUpEvent { keystroke: down });
        let end = current(cx);
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(current(cx), single);
        cx.simulate_keystrokes("ctrl-y");
        assert_eq!(current(cx), end);
        cx.simulate_keystrokes("ctrl-z ctrl-z");
        assert_eq!(current(cx), original);
    }
    let center = slider(cx, "Lightness and chroma");
    let before = color_value(cx);
    cx.simulate_mouse_down(center, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(center, gpui::MouseButton::Left, Modifiers::none());
    let clicked = color_value(cx);
    assert_ne!(before, clicked);
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("down").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    assert_ne!(color_value(cx), clicked);
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(color_value(cx), clicked);
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(color_value(cx), before);
}

#[gpui::test]
fn dragging_a_sample_keeps_the_guide_still_and_measures_the_theme_accent(cx: &mut TestAppContext) {
    use crowbar_theme::editing::{ContrastTargets, measurements};
    use gpui::MouseButton::Left;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    cx.update(init);
    let (studio, cx) = window(
        cx,
        ThemeStore::new(dir.path().join("config"), dir.path().join("system")),
        None,
    );
    cx.simulate_keystrokes("ctrl-n ctrl-l");
    click(cx, "Custom…");
    let center = slider(cx, "Lightness and chroma");
    let plane = |cx: &VisualTestContext| cx.read(|cx| studio.read(cx).colors.picker.plane_for_test().unwrap());
    let original = plane(cx);
    let draft = cx.read(|cx| studio.read(cx).design.clone().unwrap());
    assert_eq!(draft.variant, Appearance::Light);
    let targets = ContrastTargets::accent(&draft.colors());
    let mut previous = targets.clone();
    cx.simulate_mouse_down(center, Left, Modifiers::none());
    for (x, offset) in [(-300., -40.), (0., 44.)] {
        cx.simulate_mouse_move(center + point(px(x), px(offset)), Left, Modifiers::none());
        cx.run_until_parked();
        let mut preview = draft.clone();
        preview.accent = cx.read(|cx| studio.read(cx).colors.starting_preview().unwrap());
        let colors = preview.colors();
        let current = ContrastTargets::accent(&colors);
        assert_ne!(current, previous);
        previous = current;
        assert!(Arc::ptr_eq(&original, &plane(cx)));
        let tree = assert_window_tree(cx);
        let passes = targets.passes(preview.accent.rgb());
        assert_eq!(passes, offset > 0.);
        let sample = if passes {
            "Sample meets 4.5:1"
        } else {
            "Sample below 4.5:1"
        };
        assert!(
            tree.controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.ends_with(sample))
        );
        let ratio = measurements(&colors)
            .into_iter()
            .filter(|pair| pair.ink == Ink::Accent)
            .map(|pair| pair.contrast.ratio())
            .reduce(f64::min)
            .unwrap();
        assert!(ratio >= 4.5);
        let result = format!(
            "Theme accent {} · {:.2}:1 · Passes contrast",
            crowbar_theme::hex(colors.accent),
            (ratio * 100.).floor() / 100.
        );
        assert!(tree.find(Role::Status, &result).is_some(), "{result}");
    }
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(center, Left, Modifiers::none());
    assert_eq!(
        cx.read(|cx| studio.read(cx).design.as_ref().unwrap().accent),
        draft.accent
    );
    cx.simulate_keystrokes("escape ctrl-e ctrl-a");
    cx.simulate_input("#ffffff");
    cx.simulate_keystrokes("enter escape");
    click(cx, "Custom…");
    assert!(assert_window_tree(cx).controls.iter().any(|c| {
        c.role == Role::Status && c.name.starts_with("Theme accent #ffffff") && c.name.ends_with("Below target")
    }));
}

#[gpui::test]
fn a_custom_starting_accent_can_be_cancelled_or_undone_without_overwriting_a_locked_role(cx: &mut TestAppContext) {
    use gpui::MouseButton::Left;
    let dir = tempfile::tempdir().unwrap();
    cx.update(init);
    let (studio, cx) = window(
        cx,
        ThemeStore::new(dir.path().join("config"), dir.path().join("system")),
        None,
    );
    let draft = |cx: &VisualTestContext| cx.read(|cx| studio.read(cx).design.clone().unwrap());
    cx.simulate_keystrokes("ctrl-n ctrl-e");
    click(cx, "Lock");
    assert!(assert_window_tree(cx).find(Role::Slider, "Hue").is_none());
    cx.simulate_keystrokes("escape");
    let locked = draft(cx);
    click(cx, "Custom…");
    let center = slider(cx, "Lightness and chroma");
    let tree = assert_window_tree(cx);
    let readout = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.starts_with("L "))
        .unwrap();
    assert!(!readout.name.contains('·'), "{}", readout.name);
    assert!(
        tree.controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.starts_with("Theme accent ") && c.name.contains(":1"))
    );
    cx.simulate_mouse_down(center, Left, Modifiers::none());
    assert_eq!(draft(cx).accent, locked.accent);
    cx.run_until_parked();
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Theme Studio preview")
            .is_some()
    );
    assert_ne!(
        cx.read(|cx| studio.read(cx).colors.starting_preview()),
        Some(locked.accent)
    );
    cx.simulate_mouse_move(center + point(px(-12.), px(-4.)), Left, Modifiers::none());
    cx.simulate_mouse_up(center, Left, Modifiers::none());
    assert_ne!(draft(cx).accent, locked.accent);
    assert_eq!(draft(cx).colors().accent, locked.colors().accent);
    cx.simulate_keystrokes("escape");
    assert_eq!(draft(cx).accent, locked.accent);
    assert!(assert_window_tree(cx).find(Role::Slider, "Hue").is_none());
    click(cx, "Custom…");
    cx.simulate_keystrokes("shift-down");
    assert_ne!(draft(cx).accent, locked.accent);
    click(cx, "Done");
    let edited = draft(cx);
    let tree = assert_window_tree(cx);
    let trigger = tree.find(Role::Button, "Custom…").unwrap();
    assert_eq!(trigger.value.as_deref(), Some(edited.accent.to_string().as_str()));
    let circles = tree
        .controls
        .iter()
        .filter(|node| node.role == Role::Button && node.name.starts_with("Accent #"))
        .count();
    assert_eq!(circles, edited.samples().len());
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(draft(cx).accent, locked.accent);
    assert_eq!(draft(cx).plan, locked.plan);
    cx.simulate_keystrokes("ctrl-e ctrl-z");
    assert_eq!(draft(cx).plan.link(locked.variant, Ink::Accent), Link::Linked);
}

#[gpui::test]
fn compact_color_navigation_reveals_both_picker_axes_and_returns_to_the_field_at_triple_scale(cx: &mut TestAppContext) {
    let cx = compact_colors(cx);
    cx.simulate_scale_factor_change(3.);
    cx.simulate_resize(gpui::size(px(213.), px(133.)));
    for (keys, role, name) in [
        ("tab tab tab tab", Role::Slider, "Lightness and chroma"),
        ("tab", Role::Slider, "Hue"),
        (
            "shift-tab shift-tab shift-tab shift-tab shift-tab",
            Role::TextInput,
            "Color value",
        ),
    ] {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let control = report.find(role, name).unwrap();
        assert_eq!(control.id, tree.focus, "{name}");
        let rect = control.bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(
            rect.x0 >= 0. && rect.x1 <= 213. * scale && rect.y0 >= 28. * scale && rect.y1 <= 133. * scale,
            "{name} {rect:?}"
        );
        assert!(rect.height() >= 18. * scale);
    }
}

#[gpui::test]
fn the_starting_accent_picker_is_reachable_by_keyboard_at_triple_scale(cx: &mut TestAppContext) {
    let cx = compact_colors(cx);
    cx.simulate_scale_factor_change(3.);
    cx.simulate_resize(gpui::size(px(213.), px(133.)));
    cx.simulate_keystrokes("escape");
    let focused = |cx: &mut VisualTestContext, role, label| {
        cx.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let ctrl = report.find(role, label).unwrap();
        if ctrl.id != tree.focus {
            return false;
        }
        let bounds = ctrl.bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(
            bounds.x0 >= 0. && bounds.x1 <= 213. * scale && bounds.y0 >= 28. * scale && bounds.y1 <= 133. * scale,
            "{label} {bounds:?}"
        );
        true
    };
    assert!((0..20).any(|_| {
        cx.simulate_keystrokes("tab");
        focused(cx, Role::Button, "Custom…")
    }));
    cx.simulate_keystrokes("enter");
    assert!(focused(cx, Role::Slider, "Lightness and chroma"));
    cx.simulate_keystrokes("shift-down tab");
    assert!(focused(cx, Role::Slider, "Hue"));
    cx.simulate_keystrokes("pageup escape");
    assert!(focused(cx, Role::Button, "Custom…"));
}
