// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::styles::{choose, reach};
use super::tests::{apply_theme, click_control, fake_backends, keypress, notify, set};
use super::typography::{Shop, says, text_app, until};
use crate::Settings;
use crowbar_actions::appearance::{self, PreferenceEdits};
use crowbar_theme::icons::{AppIcons, FolderColor, IconEdits, PackName, Treatment};
use crowbar_ui::{FontBook, assert_window_tree};
use gpui::{Role, TestAppContext, Toggled};

const OWN: &str = "App icons: Each app’s own";

#[gpui::test]
fn every_icon_style_and_folder_tint_is_chosen_from_the_keyboard_and_holds_for_every_theme(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-o");
    focused(cx, Role::RadioButton, "Icon style: Outline");
    for (treatment, folder) in Treatment::ALL.into_iter().cycle().zip(FolderColor::ALL) {
        keypress(cx, "ctrl-shift-o");
        choose(cx, "Icon style", &treatment.to_string());
        choose(cx, "Folder tint", &folder.to_string());
        let saved = appearance::get(&paths).unwrap().icons;
        assert_eq!((saved.treatment, saved.folder), (treatment, folder));
    }
    let before = appearance::get(&paths).unwrap().icons;
    apply_theme(&paths, "nullkeel-light", None);
    assert_eq!(appearance::get(&paths).unwrap().icons, before);
}

#[gpui::test]
fn an_icon_style_saved_elsewhere_shows_and_the_next_tint_here_keeps_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-o");
    choose(cx, "Folder tint", "Gold");
    set(
        &paths,
        PreferenceEdits {
            icons: IconEdits {
                treatment: Some(Treatment::Duotone),
                folder: None,
                apps: None,
            },
            ..Default::default()
        },
    );
    notify(cx, &view);
    choose(cx, "Folder tint", "Rose");
    let saved = appearance::get(&paths).unwrap().icons;
    assert_eq!((saved.treatment, saved.folder), (Treatment::Duotone, FolderColor::Rose));
}

#[gpui::test]
fn an_icon_pack_is_installed_chosen_and_removed_and_the_choice_is_kept(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let shop = Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 2400., 1350.);
    keypress(cx, "ctrl-shift-o");
    let tree = assert_window_tree(cx);
    assert_eq!(tree.find(Role::RadioButton, OWN).unwrap().toggled, Some(Toggled::True));
    assert!(tree.find(Role::RadioButton, "App icons: Tela").is_none());
    assert!(shop.installed.lock().unwrap().is_empty());
    reach(cx, "Install Tela");
    keypress(cx, "enter");
    until(cx, "Tela", |cx| says(cx, "Tela is installed."));
    assert_eq!(*shop.installed.lock().unwrap(), ["tela"]);
    click_control(cx, Role::RadioButton, "App icons: Tela");
    for key in [
        "ctrl-home",
        "shift-up",
        "alt-up",
        "home",
        "ctrl-end",
        "shift-down",
        "down",
    ] {
        let at = if ["home", "ctrl-end", "shift-down"].contains(&key) {
            OWN
        } else {
            "App icons: Tela"
        };
        keypress(cx, key);
        focused(cx, Role::RadioButton, at);
    }
    let pack = AppIcons::Pack(PackName::new("crowbaros-tela").unwrap());
    assert_eq!(appearance::get(&paths).unwrap().icons.apps, pack);
    click_control(cx, Role::Button, "Remove Tela");
    assert!(shop.installed.lock().unwrap().is_empty());
    let note = "The icon pack Tela is not installed. Apps show their own icons until it is.";
    assert!(assert_window_tree(cx).find(Role::Status, note).is_some());
    assert_eq!(appearance::get(&paths).unwrap().icons.apps, pack);
    click_control(cx, Role::RadioButton, OWN);
    assert_eq!(appearance::get(&paths).unwrap().icons.apps, AppIcons::Own);
}

pub(super) fn large_text(paths: &appearance::AppearancePaths, px: u8, treatment: Option<Treatment>) {
    set(
        paths,
        PreferenceEdits {
            text_size: crowbar_theme::typography::TextSize::new(px),
            icons: IconEdits {
                treatment,
                folder: None,
                apps: None,
            },
            ..Default::default()
        },
    );
}

#[test]
fn both_page_lists_pair_every_label_with_its_symbol_at_large_type() {
    use gpui::px;
    let mut app = text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    large_text(&paths, 20, Some(Treatment::Duotone));
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let line = cx.read(|cx| {
        let page = &view.read(cx).pages.wallpapers.appearance;
        page.palette(&FontBook::current(cx)).interface.px(24.)
    });
    for width in [704., 209.] {
        resize(cx, width, 760.);
        keypress(cx, "ctrl-l");
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        let report = assert_window_tree(cx);
        for (name, symbol) in [
            ("Appearance", "Button icon: palette"),
            ("Wallpapers", "Button icon: image"),
            ("Displays", "Button icon: display"),
            ("Windows", "Button icon: columns"),
            ("Network", "Button icon: wifi"),
            ("Remote Access", "Button icon: link"),
            ("Sound", "Button icon: volume"),
            ("Bluetooth", "Button icon: bluetooth"),
            ("Input", "Button icon: keyboard"),
            ("Power", "Button icon: power"),
            ("Date & Time", "Button icon: clock"),
            ("Default Apps", "Button icon: apps"),
            ("MCP Servers", "Button icon: terminal"),
            ("About", "Button icon: info"),
            ("Storage", "Button icon: drive"),
        ] {
            let tab = report.find(Role::Tab, name).unwrap().bounds.unwrap();
            let icon = cx
                .debug_bounds(symbol)
                .unwrap_or_else(|| panic!("{symbol} missing at {width}"));
            assert_eq!(icon.size.width, px(16.));
            assert_eq!(icon.size.height, px(16.));
            let at = |value| f64::from(f32::from(value)) * scale;
            assert!(
                at(icon.left()) > tab.x0
                    && at(icon.right()) < tab.x1
                    && at(icon.top()) > tab.y0
                    && at(icon.bottom()) < tab.y1,
                "{name} at {width}: {icon:?} outside {tab:?}"
            );
            let title = cx.debug_bounds(name).unwrap();
            assert!(
                title.left() >= icon.right() + px(4.) && at(title.right()) <= tab.x1 && title.size.height <= line,
                "{name} at {width}: {title:?} {icon:?} {tab:?}"
            );
        }
    }
}
