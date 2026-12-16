// SPDX-License-Identifier: MIT
use super::{ThemeStore, init, window};
use crowbar_actions::appearance::{AppearancePaths, drafts::open_draft};
use crowbar_theme::{
    Appearance,
    editing::{ColorFormat, Link, Role as Ink},
};
use crowbar_ui::assert_window_tree;
use gpui::{Modifiers, Role, TestAppContext, VisualTestContext, point, px};

fn click(cx: &mut VisualTestContext, name: &str) {
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let button = tree
        .find(Role::Button, name)
        .unwrap_or_else(|| panic!("missing {name}"));
    let rect = button.bounds.unwrap_or_else(|| panic!("hidden {name}"));
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let p = point(
        px((f64::midpoint(rect.x0, rect.x1) / scale) as f32),
        px((f64::midpoint(rect.y0, rect.y1) / scale) as f32),
    );
    cx.simulate_click(p, Modifiers::none());
    cx.run_until_parked();
}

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
