// SPDX-License-Identifier: MIT

use super::compact::{focused, resize, visible, wheel};
use super::styles::choose;
use super::tests::{MOTION, apply_theme, click_control, fake_backends, keypress, notify, search_theme};
use crate::Settings;
use crowbar_actions::appearance;
use crowbar_theme::style::Density;
use crowbar_ui::{assert_window_tree, bind_text_input_keys};
use gpui::{Role, TestAppContext, Toggled, VisualTestContext, px};

const UNDO: &str = "Undo the last change";

fn undo_offered(cx: &mut VisualTestContext) -> bool {
    assert_window_tree(cx).find(Role::Button, UNDO).is_some()
}

#[gpui::test]
fn the_two_tabs_open_by_pointer_and_arrows_and_start_at_the_top(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let shown = |cx: &mut VisualTestContext, open: &str| {
        let tree = assert_window_tree(cx);
        for tab in ["Themes", "Style & Text"] {
            assert_eq!(tree.find(Role::Tab, tab).unwrap().selected, Some(tab == open), "{tab}");
        }
        assert_eq!(tree.find(Role::Switch, MOTION).is_some(), open != "Themes");
        assert_eq!(tree.find(Role::Button, "Customize").is_some(), open == "Themes");
    };
    for (width, height) in [(980., 720.), (213., 133.)] {
        resize(cx, width, height);
        focused(cx, Role::Tab, "Themes");
        shown(cx, "Themes");
        keypress(cx, "right");
        focused(cx, Role::Tab, "Style & Text");
        shown(cx, "Style & Text");
        wheel(cx, -30.);
        let scroll = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.offset());
        assert!(scroll.y < px(0.));
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.pages
                    .wallpapers
                    .appearance
                    .open_tab(crate::pages::appearance::Tab::Themes, window, cx);
                assert_eq!(this.pages.wallpapers.appearance.scroll.offset().y, px(0.));
            });
        });
        cx.run_until_parked();
    }
}

#[gpui::test]
fn undo_shows_only_when_there_is_a_change_and_a_second_one_brings_it_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    assert!(!undo_offered(cx));
    keypress(cx, "ctrl-z");
    let theme = || appearance::get(&paths).unwrap().theme_id;
    assert_eq!(theme(), "nullkeel-dark");
    search_theme(cx, "warm");
    assert_eq!(theme(), "warm-paper");
    keypress(cx, "ctrl-z");
    assert_eq!(theme(), "nullkeel-dark");
    assert!(undo_offered(cx));
    click_control(cx, Role::Button, UNDO);
    assert_eq!(theme(), "warm-paper");
    apply_theme(&paths, "nord", None);
    notify(cx, &view);
    click_control(cx, Role::Tab, "Style & Text");
    click_control(cx, Role::Button, UNDO);
    assert_eq!(theme(), "warm-paper", "a change made elsewhere can be undone here");
}

#[gpui::test]
fn a_style_is_applied_at_once_and_undone_from_the_same_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 1700.);
    keypress(cx, "ctrl-shift-i");
    choose(cx, "Density", "Compact");
    let density = || appearance::get(&paths).unwrap().visuals.density;
    assert_eq!(density(), Density::Compact);
    keypress(cx, "ctrl-z");
    assert_eq!(density(), Density::Comfortable);
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Density: Comfortable")
            .is_some_and(|option| option.toggled == Some(Toggled::True))
    );
    click_control(cx, Role::Switch, MOTION);
    let tree = assert_window_tree(cx);
    assert_eq!(tree.find(Role::Switch, MOTION).unwrap().toggled, Some(Toggled::False));
    assert!(tree.find(Role::Status, "Reduced motion: Off").is_some());
    assert!(!appearance::get(&paths).unwrap().reduced_motion);
}

#[gpui::test]
fn undo_leaves_the_keyboard_on_the_tab_when_a_reset_store_offers_none(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    search_theme(cx, "warm");
    click_control(cx, Role::Tab, "Themes");
    keypress(cx, "tab");
    focused(cx, Role::Button, UNDO);
    let folder = paths.theme_store().appearance_directory();
    std::fs::rename(&folder, folder.with_extension("away")).unwrap();
    apply_theme(&paths, "nullkeel-dark", None);
    notify(cx, &view);
    assert!(!undo_offered(cx));
    focused(cx, Role::Tab, "Themes");
}

#[gpui::test]
fn the_tabs_stay_in_view_while_the_page_scrolls_unless_the_window_is_short(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (width, height, stays) in
        [(980., 720.), (360., 560.), (1920., 330.), (640., 280.), (213., 133.)].map(|(w, h)| (w, h, h >= 330.))
    {
        resize(cx, width, height);
        let scroll = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.clone());
        assert!(scroll.max_offset().y > px(0.), "{width}×{height}");
        let top = |cx: &mut VisualTestContext| {
            let tree = assert_window_tree(cx);
            let tab = tree.find(Role::Tab, "Themes").unwrap();
            tab.bounds.filter(|_| !tab.hidden).map(|b| b.y0)
        };
        let before = top(cx);
        wheel(cx, -20.);
        assert_eq!(top(cx) == before, stays, "{width}×{height}");
        wheel(cx, 40.);
        visible(cx, Role::Tab, "Themes");
    }
}
