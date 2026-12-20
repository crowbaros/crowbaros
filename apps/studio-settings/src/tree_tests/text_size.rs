// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::tests::{click_control, fake_backends, keypress, notify};
use super::typography::{assert_text_size, step_to};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearanceField, AppearanceSetArgs, TextSize};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, VisualTestContext};

fn hold(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_buttons_and_the_keyboard_walk_exactly_the_eight_stops_and_stop_at_both_ends(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let original = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-shift-t");
    assert_text_size(cx, TextSize::DEFAULT);
    let [smallest, .., largest] = TextSize::STOPS;
    let walk = |cx: &mut VisualTestContext, press: &dyn Fn(&mut VisualTestContext, bool)| {
        step_to(cx, smallest);
        press(cx, false);
        assert_text_size(cx, smallest);
        for size in TextSize::STOPS.into_iter().skip(1) {
            press(cx, true);
            assert_text_size(cx, size);
        }
        press(cx, true);
        assert_text_size(cx, largest);
        for size in TextSize::STOPS.into_iter().rev().skip(1) {
            press(cx, false);
            assert_text_size(cx, size);
        }
    };
    walk(cx, &|cx, larger| {
        let name = if larger {
            "Increase text size"
        } else {
            "Decrease text size"
        };
        let tree = assert_window_tree(cx);
        if !tree.find(Role::Button, name).unwrap().disabled {
            click_control(cx, Role::Button, name);
            focused(cx, Role::Button, name);
        }
    });
    for (smaller, larger) in [("left", "right"), ("down", "up")] {
        click_control(cx, Role::SpinButton, "Text size");
        walk(cx, &|cx, grow| {
            let key = if grow { larger } else { smaller };
            keypress(cx, key);
            hold(cx, key);
            focused(cx, Role::SpinButton, "Text size");
        });
    }
    click_control(cx, Role::SpinButton, "Text size");
    for (key, size) in [
        ("end", largest),
        ("end", largest),
        ("home", smallest),
        ("home", smallest),
    ] {
        keypress(cx, key);
        hold(cx, key);
        focused(cx, Role::SpinButton, "Text size");
        assert_text_size(cx, size);
    }
    assert_eq!(appearance::get(&paths).unwrap(), original);
    keypress(cx, "ctrl-z");
    assert_text_size(cx, TextSize::DEFAULT);
    assert!(assert_window_tree(cx).find(Role::Button, "Save changes").is_none());
}

#[gpui::test]
fn save_writes_each_stop_as_the_text_size_and_nothing_else(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-shift-t");
    let mut expected = appearance::get(&paths).unwrap();
    for size in TextSize::STOPS.into_iter().rev() {
        step_to(cx, size);
        let (frame, preview) = cx.read(|cx| {
            view.read(cx)
                .pages
                .appearance
                .palettes(&crowbar_ui::FontBook::current(cx))
        });
        assert_eq!((frame.text_size(), preview.text_size()), (size, size));
        assert_eq!(appearance::get(&paths).unwrap(), expected);
        keypress(cx, "ctrl-s");
        expected.text_size = size;
        expected.revision += 1;
        assert_eq!(appearance::get(&paths).unwrap(), expected);
        let history = appearance::history(&paths, &Default::default()).unwrap();
        assert_eq!(history.entries[0].fields, [AppearanceField::TextSize]);
        assert_text_size(cx, size);
        assert!(assert_window_tree(cx).find(Role::Button, "Save changes").is_none());
    }
}

#[gpui::test]
fn a_theme_change_in_the_same_draft_leaves_the_text_size_alone(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    let choose = |cx: &mut VisualTestContext, name: &str| {
        keypress(cx, "ctrl-f");
        keypress(cx, "ctrl-a");
        cx.simulate_input(name);
        keypress(cx, "enter");
    };
    let top_fields = || {
        appearance::history(&paths, &Default::default()).unwrap().entries[0]
            .fields
            .clone()
    };
    for (size, name, id) in [(18, "nullkeel light", "nullkeel-light"), (11, "nord", "nord")] {
        let size = TextSize::new(size).unwrap();
        step_to(cx, size);
        choose(cx, name);
        assert_text_size(cx, size);
        keypress(cx, "ctrl-s");
        let saved = appearance::get(&paths).unwrap();
        assert_eq!((saved.theme_id.as_str(), saved.text_size), (id, size));
        assert!(top_fields().contains(&AppearanceField::TextSize));
        assert_text_size(cx, size);
    }
    for (name, id) in [("nullkeel dark", "nullkeel-dark"), ("tokyo night", "tokyo-night")] {
        choose(cx, name);
        assert_text_size(cx, TextSize::STOPS[0]);
        keypress(cx, "ctrl-s");
        let saved = appearance::get(&paths).unwrap();
        assert_eq!((saved.theme_id.as_str(), saved.text_size), (id, TextSize::STOPS[0]));
        assert!(!top_fields().contains(&AppearanceField::TextSize));
    }
    keypress(cx, "alt-r");
    assert_text_size(cx, TextSize::STOPS[0]);
}

#[gpui::test]
fn a_text_size_chosen_elsewhere_is_followed_until_the_draft_disagrees_with_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    let elsewhere = |cx: &mut VisualTestContext, size: u8| {
        let saved = appearance::set(
            &paths,
            &AppearanceSetArgs {
                text_size: TextSize::new(size),
                ..Default::default()
            },
        )
        .unwrap();
        notify(cx, &view, &paths);
        saved
    };
    click_control(cx, Role::Switch, "Lock interface font");
    let other = elsewhere(cx, 18);
    assert_text_size(cx, other.text_size);
    keypress(cx, "ctrl-s");
    let merged = appearance::get(&paths).unwrap();
    assert_eq!(merged.text_size, other.text_size);
    assert_eq!(merged.revision, other.revision + 1);

    let draft = TextSize::new(15).unwrap();
    step_to(cx, draft);
    let other = elsewhere(cx, 12);
    assert_text_size(cx, draft);
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    let report = assert_window_tree(cx);
    assert!(
        report
            .controls
            .iter()
            .any(|item| item.role == Role::Status && item.name.contains("text size")),
        "{:?}",
        report.controls.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
    assert_text_size(cx, draft);
    keypress(cx, "ctrl-z");
    assert_text_size(cx, other.text_size);
    assert_eq!(appearance::get(&paths).unwrap(), other);
}

#[gpui::test]
async fn a_step_shows_the_draft_size_on_the_desktop_until_it_is_undone_or_saved(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::preview_fixture;
    use std::os::unix::net::UnixListener;
    cx.executor().allow_parking();
    cx.update(crate::bind_settings_keys);
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let before = appearance::get(&paths).unwrap();
    let socket = root.path().join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let paths = paths.with_launcher_socket(socket);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-shift-t");
    let showing = |s: &Settings| {
        matches!(
            s.pages.appearance.state.preview_scope(),
            Some(crate::pages::appearance::PreviewScope::Desktop)
        )
    };
    let larger = TextSize::DEFAULT.larger().unwrap();
    for end in ["ctrl-z", "ctrl-s"] {
        let peer = preview_fixture::receive(&listener);
        click_control(cx, Role::Button, "Increase text size");
        cx.condition(&view, |s, _| showing(s)).await;
        let shown = peer.join().unwrap();
        assert_eq!(shown.edit.active.text_size, larger);
        assert_eq!(shown.edit.settings.editor.as_ref(), Some(&shown.edit.active));
        assert_eq!(shown.edit.active.theme_id, before.theme_id);
        assert!(shown.edit.keep_wallpaper);
        assert_eq!(appearance::get(&paths).unwrap(), before);
        keypress(cx, end);
        shown.assert_released();
    }
    assert_eq!(appearance::get(&paths).unwrap().text_size, larger);
}

struct Label {
    role: Role,
    name: &'static str,
    text: &'static str,
    designed: f32,
    beside: f32,
}

const fn label(role: Role, name: &'static str, text: &'static str, designed: f32, beside: f32) -> Label {
    Label {
        role,
        name,
        text,
        designed,
        beside,
    }
}

const FRAME: [Label; 10] = [
    label(Role::Tab, "Appearance", "Appearance", 13., 44.),
    label(Role::Tab, "Displays", "Displays", 13., 44.),
    label(Role::Tab, "Network", "Network", 13., 44.),
    label(Role::Tab, "Sound", "Sound", 13., 44.),
    label(Role::Tab, "Bluetooth", "Bluetooth", 13., 44.),
    label(Role::Tab, "Input", "Input", 13., 44.),
    label(Role::Tab, "Power", "Power", 13., 44.),
    label(Role::Tab, "Default Apps", "Default Apps", 13., 44.),
    label(Role::Tab, "About", "About", 13., 44.),
    label(Role::Tab, "Storage", "Storage", 13., 44.),
];

const TYPOGRAPHY: [Label; 9] = [
    label(Role::Button, "Customize", "Customize", 13., 40.),
    label(Role::Button, "History", "History", 13., 20.),
    label(Role::Button, "Theme details", "Theme details", 13., 40.),
    label(Role::Button, "Font pair: Crowbar", "Font pairCrowbar", 13., 44.),
    label(Role::Switch, "Lock interface font", "Lock", 13., 62.),
    label(Role::Button, "Interface family: Manrope", "FamilyManrope", 13., 44.),
    label(Role::Button, "Interface weight: Regular", "WeightRegular", 13., 44.),
    label(
        Role::Status,
        "Interface: CrowbarOS default",
        "CrowbarOS default",
        12.,
        16.,
    ),
    label(Role::Switch, "Lock monospace font", "Lock", 13., 62.),
];

const DISPLAYS: [Label; 10] = [
    label(Role::Heading, "Displays", "Displays", 28., 0.),
    label(Role::Button, "Display: 1 · Dell U2723QE · DP-1", "Display", 13., 44.),
    label(Role::SpinButton, "Scale", "100%", 13., 4.),
    label(Role::Button, "Set scale to 100%", "100%", 12., 28.),
    label(Role::Button, "Set scale to 125%", "125%", 12., 14.),
    label(Role::Button, "Set scale to 150%", "150%", 12., 14.),
    label(Role::Button, "Set scale to 200%", "200%", 12., 14.),
    label(Role::Button, "Resolution: 1920×1080", "Resolution1920×1080", 13., 44.),
    label(
        Role::Button,
        "Position: Left of HDMI-A-1",
        "PositionLeft of HDMI-A-1",
        13.,
        44.,
    ),
    label(Role::Button, "Refresh", "Refresh", 13., 20.),
];

const SOUND: [Label; 6] = [
    label(Role::Heading, "Sound", "Sound", 28., 0.),
    label(Role::Switch, "Mute Speakers", "Mute", 12., 48.),
    label(Role::Switch, "Mute HDMI Output", "Muted", 12., 48.),
    label(Role::Button, "Set HDMI Output as default", "Set default", 12., 10.),
    label(Role::Switch, "Mute USB Mic", "Mute", 12., 48.),
    label(Role::Button, "Refresh", "Refresh", 13., 20.),
];

fn heights_of_labels_that_fit_without_overlap(
    cx: &mut VisualTestContext,
    view: &gpui::Entity<Settings>,
    labels: &[&[Label]],
    place: &str,
) -> Vec<(&'static str, Option<f64>)> {
    let report = assert_window_tree(cx);
    let shown: Vec<_> = report
        .controls
        .iter()
        .filter(|item| !item.hidden)
        .filter_map(|item| Some((item, item.bounds?)))
        .collect();
    let (scale, width, height, face) = cx.update(|window, cx| {
        let page = &view.read(cx).pages.appearance;
        let size = window.viewport_size();
        (
            f64::from(window.scale_factor()),
            f64::from(f32::from(size.width)),
            f64::from(f32::from(size.height)),
            page.palettes(&crowbar_ui::FontBook::current(cx)).0.interface,
        )
    });
    for (item, area) in &shown {
        assert!(
            area.x0 >= 0. && area.y0 >= 0. && area.x1 <= width * scale && area.y1 <= height * scale,
            "{place}: {} leaves the window at {area:?}",
            item.name
        );
        for (other, beside) in &shown {
            let nested = |a: &gpui::accesskit::Rect, b: &gpui::accesskit::Rect| {
                a.x0 >= b.x0 - 1. && a.y0 >= b.y0 - 1. && a.x1 <= b.x1 + 1. && a.y1 <= b.y1 + 1.
            };
            let across = area.x1.min(beside.x1) - area.x0.max(beside.x0);
            let down = area.y1.min(beside.y1) - area.y0.max(beside.y0);
            assert!(
                item.id == other.id || across <= 1. || down <= 1. || nested(area, beside) || nested(beside, area),
                "{place}: {} at {area:?} overlaps {} at {beside:?}",
                item.name,
                other.name
            );
        }
    }
    labels
        .iter()
        .flat_map(|group| group.iter())
        .map(|label| {
            let item = report
                .find(label.role, label.name)
                .unwrap_or_else(|| panic!("{place}: {} is missing", label.name));
            let Some(area) = item.bounds.filter(|_| !item.hidden) else {
                return (label.name, None);
            };
            let (needed_width, needed_height) = cx.update(|window, _| {
                let system = window.text_system();
                let em = face.px(label.designed);
                let font = gpui::Font {
                    weight: face.emphasis(),
                    ..face.font()
                };
                let id = system.resolve_font(&font);
                let run = gpui::TextRun {
                    font,
                    len: label.text.len(),
                    ..Default::default()
                };
                let line = system.shape_line(label.text.into(), em, &[run], None);
                (
                    f64::from(f32::from(line.width()) + label.beside) * scale,
                    f64::from(f32::from(system.ascent(id, em) - system.descent(id, em))) * scale,
                )
            });
            let scrolled = shown.iter().any(|(outer, view)| {
                outer.id != item.id && (view.y1 - area.y1).abs() <= 1. && view.height() >= 2. * area.height()
            });
            let cut = scrolled || area.y1 >= height * scale - 1.;
            assert!(
                area.width() + 1. >= needed_width && (cut || area.height() + 1. >= needed_height),
                "{place}: {} needs {needed_width}×{needed_height}, has {area:?}",
                label.name
            );
            (label.name, (!cut).then_some(area.height()))
        })
        .collect()
}

#[test]
fn at_the_smallest_default_and_largest_text_every_label_fits_its_control_and_none_overlap() {
    let mut app = super::typography::text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    for (width, height) in [(800., 640.), (980., 720.), (1280., 900.)] {
        resize(cx, width, height);
        let mut measured = Vec::new();
        for size in [11, 13, 20] {
            appearance::set(
                &paths,
                &AppearanceSetArgs {
                    text_size: TextSize::new(size),
                    ..Default::default()
                },
            )
            .unwrap();
            notify(cx, &view, &paths);
            let mut heights = Vec::new();
            for (page, labels) in [
                ("Appearance", &TYPOGRAPHY[..]),
                ("Displays", &DISPLAYS[..]),
                ("Sound", &SOUND[..]),
            ] {
                click_control(cx, Role::Tab, page);
                if page == "Appearance" {
                    keypress(cx, "ctrl-shift-t");
                    assert_text_size(cx, TextSize::new(size).unwrap());
                }
                let place = format!("{page} at {size} px in {width}×{height}");
                heights.extend(heights_of_labels_that_fit_without_overlap(
                    cx,
                    &view,
                    &[&FRAME, labels],
                    &place,
                ));
                if page == "Appearance" {
                    keypress(cx, "escape");
                    keypress(cx, "escape");
                }
            }
            measured.push(heights);
        }
        let [smallest, default, largest] = measured.try_into().unwrap();
        let mut compared = 0;
        for ((small, medium), large) in smallest.iter().zip(&default).zip(&largest) {
            if let ((name, Some(small)), (_, Some(medium)), (_, Some(large))) = (small, medium, large) {
                assert!(
                    small <= medium && medium < large,
                    "{name} is {small}, {medium} and {large} tall in {width}×{height}"
                );
                compared += 1;
            }
        }
        assert!(
            compared >= FRAME.len() + TYPOGRAPHY.len(),
            "{compared} in {width}×{height}"
        );
    }
}
