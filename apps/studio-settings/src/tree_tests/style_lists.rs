// SPDX-License-Identifier: MIT
//! The lists of fonts and icon packs in Style & Text while rows come, go and move under the
//! keyboard and the pointer.

use super::compact::{focused, focused_control, repeated_click, resize};
use super::style_saving::{on, open, stocked};
use super::styles::{choose, reach};
use super::tests::{click_control, keypress, notify, set};
use super::typography::{Gate, Shop, chosen, font, says, until};
use crowbar_actions::appearance::{self, AppearancePaths, PreferenceEdits};
use crowbar_theme::icons::{AppIcons, IconEdits, PackName};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, VisualTestContext};
use std::sync::atomic::Ordering;

fn pack(id: &str) -> AppIcons {
    AppIcons::Pack(PackName::new(id).unwrap())
}

fn wear(paths: &AppearancePaths, apps: AppIcons) {
    let icons = IconEdits {
        apps: Some(apps),
        ..Default::default()
    };
    set(
        paths,
        PreferenceEdits {
            icons,
            ..Default::default()
        },
    );
}

fn double_click(cx: &mut VisualTestContext, name: &str) {
    use gpui::{MouseButton::Left, MouseDownEvent, MouseUpEvent};
    let scale = cx.update(|window, _| window.scale_factor());
    let tree = assert_window_tree(cx);
    let position = tree.find(Role::Button, name).unwrap().center_logical(scale).unwrap();
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position,
            click_count,
            button: Left,
            ..Default::default()
        });
        cx.simulate_event(MouseUpEvent {
            position,
            click_count,
            button: Left,
            ..Default::default()
        });
        cx.run_until_parked();
    }
}

fn held(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_double_click_on_a_bin_removes_one_font(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let shop = Shop {
        added: vec![font("Mine A"), font("Mine B")].into(),
        ..stocked(&["geist"])
    };
    let (_, shop, _, cx) = open(cx, &root, shop);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    double_click(cx, "Remove Mine A");
    assert_eq!(*shop.added.lock().unwrap(), [font("Mine B")]);
    assert!(says(cx, "Mine A is in the Trash."));
    double_click(cx, "Remove Mine B");
    assert!(shop.added.lock().unwrap().is_empty());
    assert_eq!(*shop.installed.lock().unwrap(), ["geist"]);
    double_click(cx, "Remove Geist");
    assert!(shop.installed.lock().unwrap().is_empty(), "nothing is downloaded");
    assert_eq!(chosen(cx, "Interface font"), "Manrope");
}

#[gpui::test]
fn a_double_click_on_remove_takes_one_icon_pack_and_changes_no_choice(cx: &mut TestAppContext) {
    for worn in [AppIcons::Own, pack("crowbaros-tela")] {
        let root = tempfile::tempdir().unwrap();
        let (paths, shop, view, cx) = open(cx, &root, stocked(&["papirus", "tela"]));
        wear(&paths, worn);
        notify(cx, &view);
        keypress(cx, "ctrl-shift-o");
        reach(cx, "Remove Tela");
        double_click(cx, "Remove Tela");
        assert_eq!(*shop.installed.lock().unwrap(), ["papirus"]);
        double_click(cx, "Remove Papirus");
        assert!(shop.installed.lock().unwrap().is_empty(), "nothing is downloaded");
        assert_eq!(appearance::get(&paths).unwrap().icons.apps, worn);
    }
}

#[gpui::test]
fn a_double_click_on_install_does_not_stop_it(cx: &mut TestAppContext) {
    for (keys, name) in [("ctrl-shift-t", "Inter"), ("ctrl-shift-o", "Tela")] {
        let root = tempfile::tempdir().unwrap();
        let shop = Shop {
            held: Some(Gate::default()),
            ..Default::default()
        };
        let (_, shop, _, cx) = open(cx, &root, shop);
        keypress(cx, keys);
        if name == "Inter" {
            keypress(cx, "enter");
        } else {
            reach(cx, "Install Tela");
        }
        double_click(cx, &format!("Install {name}"));
        shop.held.as_ref().unwrap().open();
        until(cx, name, |cx| says(cx, &format!("{name} is installed.")));
    }
}

#[gpui::test]
fn a_double_click_on_add_font_files_asks_for_files_once(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (_, _, _, cx) = open(cx, &root, Shop::default());
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    click_control(cx, Role::Button, "Add font files…");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    repeated_click(cx, Role::Button, "Add font files…");
    assert!(!cx.did_prompt_for_paths());
}

#[gpui::test]
fn a_held_key_acts_on_one_font(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let shop = Shop {
        added: vec![font("Mine A"), font("Mine B")].into(),
        held: Some(Gate::default()),
        ..Default::default()
    };
    let (_, shop, _, cx) = open(cx, &root, shop);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    cx.simulate_input("mine");
    keypress(cx, "down");
    keypress(cx, "up");
    focused(cx, Role::ListBoxOption, "Mine A");
    keypress(cx, "delete");
    focused(cx, Role::ListBoxOption, "Mine B");
    held(cx, "delete");
    assert_eq!(*shop.added.lock().unwrap(), [font("Mine B")]);
    keypress(cx, "escape");
    keypress(cx, "enter");
    cx.simulate_input("geist");
    cx.run_until_parked();
    keypress(cx, "enter");
    held(cx, "enter");
    shop.held.as_ref().unwrap().open();
    until(cx, "Geist", |cx| says(cx, "Geist is installed."));
}

#[gpui::test]
fn the_highlight_stays_beside_the_font_that_was_removed(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let shop = Shop {
        added: vec![font("Geist Mine"), font("Mine")].into(),
        ..Default::default()
    };
    let (_, shop, _, cx) = open(cx, &root, shop);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    for _ in 0..3 {
        keypress(cx, "down");
    }
    focused(cx, Role::ListBoxOption, "Mine");
    keypress(cx, "delete");
    focused(cx, Role::ListBoxOption, "Geist Mine");
    cx.simulate_input("geist");
    keypress(cx, "down");
    keypress(cx, "up");
    focused(cx, Role::ListBoxOption, "Geist Mine");
    keypress(cx, "delete");
    assert!(shop.added.lock().unwrap().is_empty());
    focused(cx, Role::ListBoxOption, "Geist");
    keypress(cx, "enter");
    until(cx, "Geist", |cx| says(cx, "Geist is installed."));
}

#[gpui::test]
fn the_highlighted_font_stays_in_view_when_the_rows_or_the_window_change_size(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let shop = Shop {
        many: 60,
        ..Default::default()
    };
    let (paths, _, _, cx) = open(cx, &root, shop);
    let highlighted = |cx: &mut VisualTestContext| {
        let (role, name) = focused_control(cx);
        assert_eq!(role, Role::ListBoxOption);
        name
    };
    for height in [700., 940., 1350.] {
        resize(cx, 1280., height);
        keypress(cx, "ctrl-shift-t");
        choose(cx, "Text size", "20 px");
        reach(cx, "Interface font: ");
        keypress(cx, "enter");
        for _ in 0..6 {
            keypress(cx, "pagedown");
        }
        let name = highlighted(cx);
        keypress(cx, "ctrl-z");
        assert_eq!(appearance::get(&paths).unwrap().text_size.px(), 13);
        focused(cx, Role::ListBoxOption, &name);
        keypress(cx, "pagedown");
        let name = highlighted(cx);
        for (width, height) in [(640., 640.), (1000., 480.), (1280., 940.)] {
            resize(cx, width, height);
            focused(cx, Role::ListBoxOption, &name);
        }
    }
}

#[gpui::test]
fn undo_leaves_the_desktop_while_a_font_is_searched_for(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, _, _, cx) = open(cx, &root, Shop::default());
    let size = || appearance::get(&paths).unwrap().text_size.px();
    for (list, field) in [
        ("Interface font: ", "Search interface fonts"),
        ("Monospace font: ", "Search monospace fonts"),
    ] {
        keypress(cx, "ctrl-shift-t");
        choose(cx, "Text size", "20 px");
        reach(cx, list);
        keypress(cx, "enter");
        for typed in ["", "s"] {
            cx.simulate_input(typed);
            focused(cx, Role::TextInput, field);
            keypress(cx, "ctrl-z");
            assert_eq!(size(), 20, "{field} with {typed:?}");
        }
        keypress(cx, "escape");
        keypress(cx, "ctrl-z");
        assert_eq!(size(), 13);
    }
}

#[gpui::test]
fn undo_takes_back_the_font_just_chosen_while_its_list_is_open(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, _, _, cx) = open(cx, &root, Shop::default());
    let family = || appearance::get(&paths).unwrap().typography.interface;
    let (before, other) = (font("Manrope"), font("Source Sans 3"));
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    click_control(cx, Role::ListBoxOption, "Source Sans 3");
    assert_eq!(family(), other);
    click_control(cx, Role::Button, "Install Geist");
    until(cx, "Geist", |cx| says(cx, "Geist is installed."));
    focused(cx, Role::TextInput, "Search interface fonts");
    keypress(cx, "ctrl-z");
    assert_eq!(family(), before);
    cx.simulate_input("source");
    cx.run_until_parked();
    keypress(cx, "enter");
    assert_eq!(family(), other);
    keypress(cx, "ctrl-z");
    assert_eq!(family(), before);
    cx.simulate_input("so");
    keypress(cx, "ctrl-z");
    assert_eq!(family(), before, "a new search has begun");
    keypress(cx, "escape");
    keypress(cx, "enter");
    click_control(cx, Role::ListBoxOption, "Source Sans 3");
    keypress(cx, "escape");
    keypress(cx, "enter");
    focused(cx, Role::TextInput, "Search interface fonts");
    keypress(cx, "ctrl-z");
    assert_eq!(family(), other, "the list was opened again");
}

#[gpui::test]
fn no_font_is_named_as_focused_while_the_page_has_the_keyboard(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (_, _, _, cx) = open(cx, &root, Shop::default());
    resize(cx, 640., 640.);
    keypress(cx, "ctrl-shift-t");
    reach(cx, "Monospace font: ");
    keypress(cx, "enter");
    keypress(cx, "tab");
    focused(cx, Role::Button, "5 more to install");
    keypress(cx, "pageup");
    assert_eq!(focused_control(cx).1, "Appearance settings");
    let tree = assert_window_tree(cx);
    let list = tree.find(Role::Button, "Monospace font: IBM Plex Mono").unwrap();
    assert_eq!(list.expanded, Some(true), "the list is still open");
}

#[gpui::test]
fn the_keyboard_stays_on_its_icon_pack_when_another_arrives_above_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let shop = Shop {
        unpacks: Some(Gate::default()),
        ..stocked(&["tela"])
    };
    let (paths, shop, _, cx) = open(cx, &root, shop);
    keypress(cx, "ctrl-shift-o");
    reach(cx, "Install Numix Circle");
    keypress(cx, "enter");
    let gate = shop.unpacks.as_ref().unwrap();
    until(cx, "the unpacking", |_| gate.waiting.load(Ordering::Acquire) == 1);
    keypress(cx, "ctrl-shift-o");
    reach(cx, "App icons: ");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "App icons: Tela");
    gate.open();
    until(cx, "Numix Circle", |cx| says(cx, "Numix Circle is installed."));
    focused(cx, Role::RadioButton, "App icons: Tela");
    keypress(cx, "space");
    assert_eq!(appearance::get(&paths).unwrap().icons.apps, pack("crowbaros-tela"));
    keypress(cx, "up");
    focused(cx, Role::RadioButton, "App icons: Numix Circle");
}

#[gpui::test]
fn the_keyboard_goes_to_the_icons_in_force_when_its_own_pack_is_gone(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, shop, view, cx) = open(cx, &root, stocked(&["tela"]));
    keypress(cx, "ctrl-shift-o");
    reach(cx, "App icons: ");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "App icons: Tela");
    *shop.installed.lock().unwrap() = vec!["numix-circle", "papirus"];
    wear(&paths, pack("crowbaros-numix-circle"));
    notify(cx, &view);
    focused(cx, Role::RadioButton, "App icons: Numix Circle");
}

#[gpui::test(iterations = 12)]
fn a_pack_installed_and_chosen_elsewhere_is_never_called_missing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, shop, view, cx) = open(cx, &root, Shop::default());
    keypress(cx, "ctrl-shift-o");
    assert!(!says(cx, "is not installed"));
    shop.installed.lock().unwrap().push("tela");
    wear(&paths, pack("crowbaros-tela"));
    cx.update(|_, cx| view.update(cx, |this, cx| this.pages.wallpapers.appearance.read_store(cx)));
    let mut frames = 0;
    while cx.executor().tick() {
        cx.refresh().unwrap();
        let tree = cx.last_a11y_tree_update().unwrap();
        let mut labels = tree.nodes.iter().filter_map(|(_, node)| node.label());
        assert!(!labels.any(|label| label.contains("is not installed")));
        frames += 1;
    }
    assert!(frames > 1);
    assert!(on(cx, "App icons: Tela"));
    assert!(assert_window_tree(cx).find(Role::Button, "Install Tela").is_none());
    shop.installed.lock().unwrap().clear();
    wear(&paths, pack("crowbaros-papirus"));
    notify(cx, &view);
    assert!(
        says(cx, "The icon pack Papirus is not installed."),
        "one that is missing still is"
    );
}

#[gpui::test]
fn a_pack_installed_elsewhere_is_listed_on_coming_back_to_the_page(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (_, shop, _, cx) = open(cx, &root, Shop::default());
    keypress(cx, "ctrl-shift-o");
    click_control(cx, Role::Tab, "Displays");
    shop.installed.lock().unwrap().push("tela");
    click_control(cx, Role::Tab, "Appearance");
    assert!(!on(cx, "App icons: Tela"));
}
