// SPDX-License-Identifier: MIT
//! Style & Text saves through the same queue as the Themes tab, and speaks in the same words.

use super::compact::{focused, focused_control, resize};
use super::styles::{choose, reach};
use super::tests::{click_control, fake_backends, keypress, notify, palette, search_theme, set};
use super::typography::{Gate, Shop, chosen, font, says, until};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearancePaths, PreferenceEdits};
use crowbar_theme::{
    icons::{AppIcons, IconEdits, PackName},
    style::{Density, StyleEdits},
    typography::{FontEdits, TextSize},
};
use crowbar_ui::assert_window_tree;
use gpui::{Entity, Keystroke, Role, TestAppContext, Toggled, VisualTestContext};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

const NOT_UNDONE: &str = "The desktop changed a moment ago, so nothing was undone.";

pub(super) fn open<'a>(
    cx: &'a mut TestAppContext,
    root: &tempfile::TempDir,
    shop: Shop,
) -> (AppearancePaths, Arc<Shop>, Entity<Settings>, &'a mut VisualTestContext) {
    let (paths, backends) = fake_backends(root);
    let shop = shop.open(cx);
    cx.update(crate::bind_settings_keys);
    let window_paths = paths.clone();
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(window_paths, backends, w, cx));
    resize(cx, 1280., 940.);
    (paths, shop, view, cx)
}

pub(super) fn stocked(ids: &[&'static str]) -> Shop {
    Shop {
        installed: ids.to_vec().into(),
        ..Default::default()
    }
}

fn at_once(cx: &mut VisualTestContext, keys: &[&'static str]) {
    cx.update(|window, cx| {
        for key in keys {
            window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
        }
    });
}

pub(super) fn on(cx: &mut VisualTestContext, option: &str) -> bool {
    let tree = assert_window_tree(cx);
    tree.find(Role::RadioButton, option).unwrap().toggled == Some(Toggled::True)
}

#[gpui::test]
fn quick_choices_show_before_they_are_written_and_each_undo_is_one_step(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, _, view, cx) = open(cx, &root, Shop::default());
    keypress(cx, "ctrl-shift-t");
    let before = appearance::get(&paths).unwrap();
    choose(cx, "Text size", "12 px");
    let first = appearance::get(&paths).unwrap();
    at_once(
        cx,
        &["right", "space", "right", "space", "right", "space", "right", "space"],
    );
    let largest_step = TextSize::new(16).unwrap();
    assert_eq!(palette(cx, &view).text_size(), largest_step);
    assert_eq!(appearance::get(&paths).unwrap(), first, "nothing is written yet");
    cx.run_until_parked();
    let last = appearance::get(&paths).unwrap();
    assert_eq!(last.text_size, largest_step);
    assert_eq!(last.revision, first.revision + 2, "the first and the last are written");
    for size in [13, 16, 13] {
        keypress(cx, "ctrl-z");
        assert_eq!(appearance::get(&paths).unwrap().text_size.px(), size);
        assert!(on(cx, &format!("Text size: {size} px")));
    }
    assert_eq!(before.text_size.px(), 13);
}

#[gpui::test]
fn a_refused_style_goes_back_and_says_why_where_a_refused_theme_does(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, _, view, cx) = open(cx, &root, Shop::default());
    let store = paths.theme_store();
    let held = store.lock_appearance().unwrap();
    search_theme(cx, "nord");
    let error =
        |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).pages.wallpapers.appearance.state.error.clone());
    let theme = error(cx).unwrap();
    let place = |cx: &mut VisualTestContext, words: &str| {
        let tree = assert_window_tree(cx);
        let item = tree.find(Role::Status, words).unwrap();
        assert!(!item.hidden);
        item.bounds.unwrap()
    };
    let beside_themes = place(cx, &theme);
    let why = theme.strip_prefix("Nord was not applied. ").unwrap();

    keypress(cx, "ctrl-shift-i");
    click_control(cx, Role::RadioButton, "Density: Compact");
    let refused = format!("Your change was not applied. {why}");
    assert_eq!(error(cx).as_deref(), Some(refused.as_str()));
    assert_eq!(place(cx, &refused), beside_themes);
    assert!(on(cx, "Density: Comfortable"));
    click_control(cx, Role::Tab, "Themes");
    assert_eq!(place(cx, &refused), beside_themes, "it stays until the next choice");
    drop(held);
    keypress(cx, "ctrl-shift-i");
    click_control(cx, Role::RadioButton, "Density: Compact");
    assert_eq!(error(cx), None);
    assert_eq!(appearance::get(&paths).unwrap().visuals.density, Density::Compact);

    set(
        &paths,
        PreferenceEdits {
            text_size: TextSize::new(18),
            ..Default::default()
        },
    );
    keypress(cx, "ctrl-z");
    place(cx, NOT_UNDONE);
    assert!(on(cx, "Text size: 18 px") && on(cx, "Density: Compact"));
}

#[gpui::test]
fn closing_waits_for_a_style_and_returns_to_it_when_it_is_refused(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, _, view, cx) = open(cx, &root, Shop::default());
    let close = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.request_window_close(window, cx)))
    };
    keypress(cx, "ctrl-shift-i");
    at_once(cx, &["right", "space"]);
    assert!(!close(cx));
    cx.run_until_parked();
    assert!(close(cx));
    let saved = appearance::get(&paths).unwrap();
    let store = paths.theme_store();
    let held = store.lock_appearance().unwrap();
    at_once(cx, &["right", "space"]);
    assert!(!close(cx));
    cx.run_until_parked();
    assert!(says(cx, "Your change was not applied. ") && on(cx, "Style: Sharp"));
    drop(held);
    assert!(close(cx));
    assert_eq!(appearance::get(&paths).unwrap(), saved);
}

#[gpui::test(iterations = 12)]
fn a_font_removed_while_its_choice_is_saved_stays_chosen_and_undo_brings_no_file_back(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, shop, view, cx) = open(cx, &root, stocked(&["geist"]));
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    cx.simulate_input("geist");
    keypress(cx, "down");
    focused(cx, Role::ListBoxOption, "Geist");
    at_once(cx, &["enter", "delete"]);
    cx.run_until_parked();
    assert!(shop.installed.lock().unwrap().is_empty());
    assert_eq!(chosen(cx, "Interface font"), "Geist");
    assert_eq!(
        appearance::get(&paths).unwrap().typography.interface,
        font("Geist"),
        "what was chosen last is what is saved"
    );
    assert!(says(cx, "Geist is not installed. Manrope is shown until it is."));
    assert!(says(cx, "Geist is removed."), "neither message hides the other");
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.wallpapers.appearance.state.error.clone()),
        None
    );
    keypress(cx, "ctrl-z");
    assert_eq!(chosen(cx, "Interface font"), "Manrope");
    assert_eq!(appearance::get(&paths).unwrap().typography.interface, font("Manrope"));
    assert!(
        shop.installed.lock().unwrap().is_empty(),
        "Undo takes back a choice only"
    );
}

#[gpui::test(iterations = 12)]
fn an_icon_pack_removed_while_its_choice_is_saved_stays_chosen(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, shop, _, cx) = open(cx, &root, stocked(&["tela"]));
    keypress(cx, "ctrl-shift-o");
    reach(cx, "App icons: ");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "App icons: Tela");
    at_once(cx, &["space", "tab"]);
    assert_eq!(appearance::get(&paths).unwrap().icons.apps, AppIcons::Own);
    at_once(cx, &["enter"]);
    cx.run_until_parked();
    assert!(shop.installed.lock().unwrap().is_empty());
    let pack = AppIcons::Pack(PackName::new("crowbaros-tela").unwrap());
    assert_eq!(appearance::get(&paths).unwrap().icons.apps, pack);
    assert!(says(
        cx,
        "The icon pack Tela is not installed. Apps show their own icons until it is."
    ));
    focused(cx, Role::Button, "Install Tela");
    keypress(cx, "enter");
    until(cx, "Tela", |cx| says(cx, "Tela is installed."));
    assert!(on(cx, "App icons: Tela"), "a pack that comes back is worn again");
    focused(cx, Role::Button, "Remove Tela");
}

#[gpui::test]
fn a_pack_that_arrives_while_a_choice_is_refused_takes_nothing_from_the_reason(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let shop = Shop {
        unpacks: Some(Gate::default()),
        ..Default::default()
    };
    let (paths, shop, _, cx) = open(cx, &root, shop);
    let before = appearance::get(&paths).unwrap();
    keypress(cx, "ctrl-shift-o");
    reach(cx, "Install Tela");
    keypress(cx, "enter");
    let gate = shop.unpacks.as_ref().unwrap();
    until(cx, "the unpacking", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        gate.waiting.load(Ordering::Acquire) == 1 && says_progress(cx, "Unpacking Tela")
    });
    focused(cx, Role::Button, "Cancel Tela");
    let store = paths.theme_store();
    let held = store.lock_appearance().unwrap();
    click_control(cx, Role::RadioButton, "Icon style: Solid");
    gate.open();
    until(cx, "Tela", |cx| says(cx, "Tela is installed."));
    assert!(says(cx, "Your change was not applied. "));
    assert!(on(cx, "App icons: Each app’s own"), "a pack that arrives is not chosen");
    drop(held);
    assert_eq!(appearance::get(&paths).unwrap(), before);
}

fn says_progress(cx: &mut VisualTestContext, name: &str) -> bool {
    assert_window_tree(cx)
        .find(Role::ProgressIndicator, name)
        .is_some_and(|item| !item.hidden)
}

#[gpui::test]
fn the_keyboard_stays_where_it_is_while_the_page_changes_under_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let shop = Shop {
        unpacks: Some(Gate::default()),
        ..Default::default()
    };
    let (paths, shop, view, cx) = open(cx, &root, shop);
    keypress(cx, "ctrl-shift-o");
    reach(cx, "Install Tela");
    keypress(cx, "enter");
    let gate = shop.unpacks.as_ref().unwrap();
    until(cx, "the unpacking", |_| gate.waiting.load(Ordering::Acquire) == 1);
    focused(cx, Role::Button, "Cancel Tela");
    gate.open();
    until(cx, "Tela", |cx| says(cx, "Tela is installed."));
    focused(cx, Role::Button, "Remove Tela");
    set(
        &paths,
        PreferenceEdits {
            visuals: StyleEdits {
                density: Some(Density::Spacious),
                ..Default::default()
            },
            typography: FontEdits {
                interface: Some(font("Source Sans 3")),
                monospace: None,
            },
            icons: IconEdits {
                apps: Some(AppIcons::Own),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    notify(cx, &view);
    assert_eq!(focused_control(cx).1, "Remove Tela");
}

#[gpui::test]
fn the_keyboard_returns_to_the_search_when_the_last_font_in_the_list_is_removed(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let shop = Shop {
        added: vec![font("Mine")].into(),
        ..Default::default()
    };
    let (_, shop, _, cx) = open(cx, &root, shop);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    cx.simulate_input("mine");
    keypress(cx, "down");
    focused(cx, Role::ListBoxOption, "Mine");
    keypress(cx, "delete");
    assert!(shop.added.lock().unwrap().is_empty());
    assert!(says(cx, "Mine is in the Trash."));
    focused(cx, Role::TextInput, "Search interface fonts");
}
