// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::styles::choose;
use super::tests::{click_control, fake_backends, keypress, notify};
use super::typography::text_app;
use crate::Settings;
use crowbar_actions::appearance;
use crowbar_theme::{
    icons::{FolderColor, IconEdits, Treatment},
    personalization::Source,
};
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
    let palettes =
        |cx: &VisualTestContext| cx.read(|cx| view.read(cx).pages.appearance.palettes(&FontBook::current(cx)));
    let before = palettes(cx).0;
    click_control(cx, Role::Button, "Customize");
    click_control(cx, Role::Button, "Icons & cursors…");
    focused(cx, Role::Button, "Icon treatment: Inherit");
    for treatment in Treatment::ALL {
        choose(cx, "Icon treatment", &format!("{treatment:?}"));
        for folder in FolderColor::ALL {
            choose(cx, "Folder color", &format!("{folder:?}"));
            let (frame, preview) = palettes(cx);
            assert_eq!(frame, before);
            assert_eq!(preview.icons.treatment, treatment);
            assert_eq!(preview.icons.folder, preview.folder_ink(folder));
            let label = format!("Icon preview: {treatment:?} · {folder:?} folders");
            assert!(assert_window_tree(cx).find(Role::Group, &label).is_some(), "{label}");
        }
    }
    assert_eq!(appearance::get(&paths).unwrap(), original);
    choose(cx, "Folder color", "Inherit");
    assert_eq!(palettes(cx).1.icons.folder, before.icons.folder);
    assert_eq!(palettes(cx).1.icons.treatment, Treatment::Duotone);
    keypress(cx, "ctrl-z");
    assert_eq!(palettes(cx), (before, before));
    keypress(cx, "escape");
    focused(cx, Role::Button, "Icons & cursors…");
}

#[gpui::test]
fn locking_an_icon_pair_survives_switching_and_resetting_a_theme(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-o");
    focused(cx, Role::Button, "Icon treatment: Inherit");
    choose(cx, "Icon treatment", "Solid");
    choose(cx, "Folder color", "Gold");
    click_control(cx, Role::Switch, "Lock icons");
    click_control(cx, Role::Button, "Save changes");
    focused(cx, Role::Switch, "Lock icons");
    for key in ["ctrl-f", "enter", "right", "ctrl-s", "ctrl-shift-o"] {
        keypress(cx, key);
    }
    let switched = appearance::get(&paths).unwrap();
    assert_eq!(switched.theme, appearance::Theme::Light);
    assert_eq!(switched.icons.treatment.source, Source::Locked);
    assert_eq!(switched.icons.treatment.value, Treatment::Solid);
    assert_eq!(switched.icons.folder.value, FolderColor::Gold);
    assert_eq!(switched.icons.adjustment, Default::default());
    choose(cx, "Icon treatment", "Duotone");
    choose(cx, "Folder color", "Teal");
    let tree = assert_window_tree(cx);
    assert!(
        tree.find(Role::Status, "Unlock icons to use this theme’s choices.")
            .is_some()
    );
    assert!(tree.find(Role::Group, "Icon preview: Solid · Gold folders").is_some());
    keypress(cx, "ctrl-s");
    let icons = appearance::get(&paths).unwrap().icons;
    assert_eq!(icons.adjustment.folder, Some(FolderColor::Teal));
    assert_eq!(icons.treatment.value, Treatment::Solid);
    keypress(cx, "alt-r");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().icons, switched.icons);
    click_control(cx, Role::Switch, "Lock icons");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().icons, Default::default());
}

#[gpui::test]
fn studio_mode_masks_only_the_folder_color_and_keeps_the_choice(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    click_control(cx, Role::Switch, "Studio Mode");
    keypress(cx, "ctrl-shift-o");
    choose(cx, "Icon treatment", "Duotone");
    choose(cx, "Folder color", "Violet");
    let report = assert_window_tree(cx);
    assert!(
        report
            .find(Role::Group, "Icon preview: Duotone · Neutral folders")
            .is_some()
    );
    assert!(
        report
            .find(Role::Status, "Studio Mode uses neutral folders and keeps Violet.")
            .is_some()
    );
    keypress(cx, "ctrl-s");
    let icons = appearance::get(&paths).unwrap().icons;
    assert_eq!(icons.folder.source, Source::Studio);
    assert_eq!(icons.folder.choice, FolderColor::Violet);
    assert_eq!(icons.treatment.value, Treatment::Duotone);
}

#[gpui::test]
fn a_competing_treatment_preserves_the_draft_and_follows_the_saved_folder(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 900.);
    keypress(cx, "ctrl-shift-o");
    choose(cx, "Icon treatment", "Solid");
    let other = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            icons: IconEdits {
                treatment: Some(Treatment::Duotone),
                folder: Some(FolderColor::Rose),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    notify(cx, &view, &paths);
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Group, "Icon preview: Solid · Rose folders").is_some());
    assert!(report.controls.iter().any(|item| item.role == Role::Status
        && item.name.contains("Saved Duotone")
        && item.name.contains("Draft Solid")));
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    keypress(cx, "ctrl-z");
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Icon preview: Duotone · Rose folders")
            .is_some()
    );
}

fn largest_text_that_fits(height: f32) -> u8 {
    if height >= 360. { 20 } else { 13 }
}

pub(super) fn large_text(paths: &appearance::AppearancePaths, px: u8, treatment: Option<Treatment>) {
    appearance::set(
        paths,
        &appearance::AppearanceSetArgs {
            text_size: crowbar_theme::typography::TextSize::new(px),
            icons: IconEdits {
                treatment,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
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
        notify(cx, &view, &paths);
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
    appearance::apply_theme(&paths, &theme.id, None).unwrap();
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
        notify(cx, &view, &paths);
        keypress(cx, "ctrl-shift-o");
        focused(cx, Role::Button, "Icon treatment: Inherit");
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
            focused(cx, Role::RadioButton, &format!("{field}: Inherit"));
            for value in choices {
                keypress(cx, "down");
                focused(cx, Role::RadioButton, &format!("{field}: {value}"));
            }
            keypress(cx, "space");
            focused(cx, Role::Button, &format!("{field}: {}", choices.last().unwrap()));
            in_view(cx, field);
            keypress(cx, "tab");
        }
        focused(cx, Role::Switch, "Lock icons");
        keypress(cx, "space");
        focused(cx, Role::Switch, "Lock icons");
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
fn the_cursor_sample_and_both_locks_are_reachable_on_a_compact_desktop() {
    use gpui::px;
    let mut app = text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let nord = crowbar_theme::builtin::nord();
    let theme = paths
        .theme_store()
        .save_custom_theme(&"W".repeat(128), nord.colors, nord.appearance, &[])
        .unwrap();
    appearance::apply_theme(&paths, &theme.id, None).unwrap();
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
        notify(cx, &view, &paths);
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
        for (field, values) in [
            ("Cursor family", &["Outline", "Solid", "Duotone"][..]),
            ("Cursor size", &["20 px", "24 px", "32 px", "40 px", "48 px"][..]),
        ] {
            focused(cx, Role::Button, &format!("{field}: Inherit"));
            check(cx, field);
            keypress(cx, "enter");
            for value in values {
                keypress(cx, "down");
                focused(cx, Role::RadioButton, &format!("{field}: {value}"));
            }
            keypress(cx, "enter");
            focused(cx, Role::Button, &format!("{field}: {}", values.last().unwrap()));
            check(cx, field);
            keypress(cx, "tab");
        }
        focused(cx, Role::Switch, "Lock cursor family");
        keypress(cx, "space");
        keypress(cx, "tab");
        focused(cx, Role::Switch, "Lock cursor size");
        keypress(cx, "space");
        if width <= 568. {
            for _ in 0..4 {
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

#[gpui::test]
fn a_pending_icon_lock_checks_the_folder_color_that_it_captured(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-o");
    click_control(cx, Role::Switch, "Lock icons");
    let other = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            icons: IconEdits {
                folder: Some(FolderColor::Rose),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    notify(cx, &view, &paths);
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().revision, other.revision);
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.role == Role::Status
                && item.name.contains("Folder color")
                && item.name.contains("Saved Rose"))
    );
}
