// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::styles::choose;
use super::tests::{apply_theme, click_control, fake_backends, keypress, notify, palettes, set};
use super::typography::text_app;
use crate::Settings;
use crowbar_actions::appearance::{self, PreferenceEdits};
use crowbar_theme::icons::{FolderColor, IconEdits, IconStyle, Treatment};
use crowbar_ui::{FontBook, assert_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext};

#[gpui::test]
fn preview_each_treatment_and_folder_ink_without_restyling_the_frame(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let original = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    let before = palettes(cx, &view).0;
    click_control(cx, Role::Button, "Customize");
    click_control(cx, Role::Button, "Icons & cursors…");
    focused(cx, Role::Button, "Icon treatment: Outline");
    for treatment in Treatment::ALL {
        choose(cx, "Icon treatment", &format!("{treatment:?}"));
        for folder in FolderColor::ALL {
            choose(cx, "Folder color", &format!("{folder:?}"));
            let (frame, preview) = palettes(cx, &view);
            assert_eq!(frame, before);
            assert_eq!(preview.icons.treatment, treatment);
            assert_eq!(preview.icons.folder, preview.folder_ink(folder));
            let label = format!("Icon preview: {treatment:?} · {folder:?} folders");
            assert!(assert_window_tree(cx).find(Role::Group, &label).is_some(), "{label}");
        }
    }
    assert_eq!(appearance::get(&paths).unwrap(), original);
    choose(cx, "Folder color", "Accent");
    assert_eq!(palettes(cx, &view).1.icons.folder, before.icons.folder);
    assert_eq!(palettes(cx, &view).1.icons.treatment, Treatment::Duotone);
    keypress(cx, "ctrl-z");
    assert_eq!(palettes(cx, &view), (before, before));
    keypress(cx, "escape");
    focused(cx, Role::Button, "Icons & cursors…");
}

#[gpui::test]
fn icons_and_folder_color_stay_when_the_theme_changes(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-o");
    focused(cx, Role::Button, "Icon treatment: Outline");
    choose(cx, "Icon treatment", "Solid");
    choose(cx, "Folder color", "Gold");
    click_control(cx, Role::Button, "Save changes");
    focused(cx, Role::Button, "Folder color: Gold");
    for key in ["ctrl-f", "enter", "right", "ctrl-s"] {
        keypress(cx, key);
    }
    let switched = appearance::get(&paths).unwrap();
    assert_eq!(switched.theme_id, "nullkeel-light");
    let chosen = IconStyle {
        treatment: Treatment::Solid,
        folder: FolderColor::Gold,
    };
    assert_eq!(switched.icons, chosen);
}

#[gpui::test]
fn a_treatment_chosen_here_stays_and_the_folder_follows_the_one_saved_elsewhere(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 900.);
    keypress(cx, "ctrl-shift-o");
    choose(cx, "Icon treatment", "Solid");
    set(
        &paths,
        PreferenceEdits {
            icons: IconEdits {
                treatment: Some(Treatment::Duotone),
                folder: Some(FolderColor::Rose),
            },
            ..Default::default()
        },
    );
    notify(cx, &view);
    let sample = |cx: &mut VisualTestContext, name| {
        assert!(assert_window_tree(cx).find(Role::Group, name).is_some(), "{name}");
    };
    sample(cx, "Icon preview: Solid · Rose folders");
    keypress(cx, "ctrl-z");
    sample(cx, "Icon preview: Duotone · Rose folders");
}

fn largest_text_that_fits(height: f32) -> u8 {
    if height >= 360. { 20 } else { 13 }
}

pub(super) fn large_text(paths: &appearance::AppearancePaths, px: u8, treatment: Option<Treatment>) {
    set(
        paths,
        PreferenceEdits {
            text_size: crowbar_theme::typography::TextSize::new(px),
            icons: IconEdits {
                treatment,
                folder: None,
            },
            ..Default::default()
        },
    );
}

#[test]
fn the_icon_caption_and_preview_scope_fit_above_and_beside_save_at_the_largest_text_a_small_window_holds() {
    let mut app = text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    for (width, height) in [(209., 129.), (213., 133.), (284., 205.)] {
        resize(cx, width, height);
        large_text(&paths, largest_text_that_fits(height), None);
        notify(cx, &view);
        for key in [
            "ctrl-shift-o",
            "enter",
            "end",
            "enter",
            "tab",
            "enter",
            "end",
            "enter",
            "shift-tab",
            "shift-tab",
        ] {
            keypress(cx, key);
        }
        focused(cx, Role::Group, "Icon preview: Duotone · Neutral folders");
        let viewport = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
        let sample = cx.debug_bounds("Icon sample").unwrap();
        let caption = cx.debug_bounds("Icon caption").unwrap();
        let scope = if width < 252. { "Local" } else { "Settings preview" };
        let footer = cx.debug_bounds(scope);
        assert!(
            sample.top() >= viewport.top() + gpui::px(4.)
                && sample.bottom() <= viewport.bottom() - gpui::px(4.)
                && caption.bottom() <= viewport.bottom()
                && footer.is_some(),
            "{width}×{height} viewport {viewport:?}, sample {sample:?}, caption {caption:?}, {scope} {footer:?}"
        );
        assert!(assert_window_tree(cx).find(Role::Status, "Settings preview").is_some());
        keypress(cx, "ctrl-z");
    }
}

#[test]
fn the_keyboard_reaches_the_preview_and_every_choice_at_large_type_and_small_window_sizes() {
    use gpui::px;
    let mut app = text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let nord = crowbar_theme::builtin::nord();
    let theme = paths
        .theme_store()
        .save_custom_theme(&"W".repeat(128), nord.colors, nord.appearance, &[])
        .unwrap();
    apply_theme(&paths, &theme.id, None);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    let in_view = |cx: &mut VisualTestContext, id: &'static str| {
        let vp = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
        let b = cx.debug_bounds(id).unwrap();
        assert!(
            b.left() >= vp.left()
                && b.right() <= vp.right() - px(8.)
                && b.top() >= vp.top()
                && b.bottom() <= vp.bottom(),
            "{id}: {b:?} outside {vp:?}"
        );
    };
    for (width, height) in [
        (209., 129.),
        (213., 133.),
        (284., 205.),
        (355., 190.),
        (356., 190.),
        (568., 360.),
        (704., 460.),
        (800., 640.),
        (980., 720.),
    ] {
        resize(cx, width, height);
        large_text(&paths, largest_text_that_fits(height), None);
        notify(cx, &view);
        keypress(cx, "ctrl-shift-o");
        focused(cx, Role::Button, "Icon treatment: Outline");
        in_view(cx, "Icon treatment");
        if width <= 568. {
            keypress(cx, "shift-tab");
            focused(cx, Role::Group, "Icon preview: Outline · Accent folders");
            in_view(cx, "Icon sample");
            keypress(cx, "tab");
        }
        for (field, choices) in [
            ("Icon treatment", &["Outline", "Solid", "Duotone"][..]),
            (
                "Folder color",
                &["Accent", "Blue", "Teal", "Gold", "Rose", "Violet", "Neutral"][..],
            ),
        ] {
            keypress(cx, "enter");
            for (index, value) in choices.iter().enumerate() {
                if index > 0 {
                    keypress(cx, "down");
                }
                focused(cx, Role::RadioButton, &format!("{field}: {value}"));
            }
            keypress(cx, "space");
            focused(cx, Role::Button, &format!("{field}: {}", choices.last().unwrap()));
            in_view(cx, field);
            keypress(cx, "tab");
        }
        keypress(cx, "escape");
        focused(cx, Role::Button, "Icons & cursors…");
        keypress(cx, "ctrl-z");
    }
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
        let page = &view.read(cx).pages.appearance;
        page.palettes(&FontBook::current(cx)).0.interface.px(24.)
    });
    for width in [704., 209.] {
        resize(cx, width, 640.);
        keypress(cx, "ctrl-l");
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        let report = assert_window_tree(cx);
        for (name, symbol) in [
            ("Appearance", "Button icon: palette"),
            ("Displays", "Button icon: display"),
            ("Windows", "Button icon: columns"),
            ("Network", "Button icon: wifi"),
            ("Sound", "Button icon: volume"),
            ("Bluetooth", "Button icon: bluetooth"),
            ("Input", "Button icon: keyboard"),
            ("Power", "Button icon: power"),
            ("Date & Time", "Button icon: clock"),
            ("Default Apps", "Button icon: apps"),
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

#[test]
fn the_cursor_sample_and_its_choices_are_reachable_on_a_compact_desktop() {
    use gpui::px;
    let mut app = text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let nord = crowbar_theme::builtin::nord();
    let theme = paths
        .theme_store()
        .save_custom_theme(&"W".repeat(128), nord.colors, nord.appearance, &[])
        .unwrap();
    apply_theme(&paths, &theme.id, None);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    for (width, height) in [
        (209., 129.),
        (213., 133.),
        (284., 205.),
        (355., 190.),
        (356., 190.),
        (568., 360.),
        (704., 460.),
        (800., 640.),
        (980., 720.),
    ] {
        resize(cx, width, height);
        large_text(&paths, largest_text_that_fits(height), None);
        notify(cx, &view);
        keypress(cx, "ctrl-shift-p");
        let check = |cx: &mut VisualTestContext, id: &'static str| {
            let vp = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
            let b = cx.debug_bounds(id).unwrap();
            assert!(
                b.left() >= vp.left()
                    && b.right() <= vp.right() - px(8.)
                    && b.top() >= vp.top()
                    && b.bottom() <= vp.bottom(),
                "{width}×{height} {id} {b:?} outside {vp:?}"
            );
        };
        for (field, current, values) in [
            ("Cursor family", "Outline", &["Outline", "Solid", "Duotone"][..]),
            (
                "Cursor size",
                "24 px",
                &["20 px", "24 px", "32 px", "40 px", "48 px"][..],
            ),
        ] {
            focused(cx, Role::Button, &format!("{field}: {current}"));
            check(cx, field);
            keypress(cx, "enter");
            keypress(cx, "home");
            focused(cx, Role::RadioButton, &format!("{field}: {}", values[0]));
            let values = &values[1..];
            for value in values {
                keypress(cx, "down");
                focused(cx, Role::RadioButton, &format!("{field}: {value}"));
            }
            keypress(cx, "enter");
            focused(cx, Role::Button, &format!("{field}: {}", values.last().unwrap()));
            check(cx, field);
            keypress(cx, "tab");
        }
        if width <= 568. {
            for _ in 0..3 {
                keypress(cx, "shift-tab");
            }
            focused(cx, Role::Group, "Cursor preview: Duotone · 48 px");
            check(cx, "Cursor sample");
            check(cx, "Cursor caption");
            let vp = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
            let b = cx.debug_bounds("Cursor sample").unwrap();
            assert!(
                b.top() >= vp.top() + px(4.) && b.bottom() <= vp.bottom() - px(4.),
                "{width}×{height} sample {b:?} viewport {vp:?}"
            );
        }
        keypress(cx, "escape");
        focused(cx, Role::Button, "Icons & cursors…");
        keypress(cx, "ctrl-z");
    }
}
