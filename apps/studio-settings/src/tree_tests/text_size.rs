// SPDX-License-Identifier: MIT

use super::compact::resize;
use super::tests::{click_control, fake_backends, keypress, notify, palette, search_theme, set};
use super::typography::{assert_text_size, step_to};
use crate::Settings;
use crowbar_actions::appearance::{self, PreferenceEdits, TextSize};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, VisualTestContext};

#[gpui::test]
fn each_stop_writes_the_text_size_and_nothing_else(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-shift-t");
    let mut expected = appearance::get(&paths).unwrap();
    for size in TextSize::STOPS.into_iter().rev() {
        step_to(cx, size);
        assert_eq!(palette(cx, &view).text_size(), size);
        let saved = appearance::get(&paths).unwrap();
        expected.text_size = size;
        expected.revision = saved.revision;
        expected.can_undo = true;
        assert_eq!(saved, expected);
    }
}

#[gpui::test]
fn a_theme_change_leaves_the_text_size_alone(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    let choose = |cx: &mut VisualTestContext, name: &str| {
        search_theme(cx, name);
        keypress(cx, "ctrl-shift-t");
    };
    for (size, name, id) in [(18, "nullkeel light", "nullkeel-light"), (11, "nord", "nord")] {
        let size = TextSize::new(size).unwrap();
        step_to(cx, size);
        choose(cx, name);
        assert_text_size(cx, size);
        let saved = appearance::get(&paths).unwrap();
        assert_eq!((saved.theme_id.as_str(), saved.text_size), (id, size));
        assert_text_size(cx, size);
    }
    for (name, id) in [("nullkeel dark", "nullkeel-dark"), ("tokyo night", "tokyo-night")] {
        choose(cx, name);
        assert_text_size(cx, TextSize::STOPS[0]);
        let saved = appearance::get(&paths).unwrap();
        assert_eq!((saved.theme_id.as_str(), saved.text_size), (id, TextSize::STOPS[0]));
    }
}

#[gpui::test]
fn a_text_size_chosen_elsewhere_is_followed_until_the_next_one_here(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    let elsewhere = |cx: &mut VisualTestContext, size: u8| {
        set(
            &paths,
            PreferenceEdits {
                text_size: TextSize::new(size),
                ..Default::default()
            },
        );
        notify(cx, &view);
        appearance::get(&paths).unwrap()
    };
    super::styles::choose(cx, "Density", "Compact");
    let other = elsewhere(cx, 18);
    assert_text_size(cx, other.text_size);
    super::styles::choose(cx, "Density", "Spacious");
    let merged = appearance::get(&paths).unwrap();
    assert_eq!(merged.text_size, other.text_size);
    let next = TextSize::new(15).unwrap();
    step_to(cx, next);
    assert_eq!(appearance::get(&paths).unwrap().text_size, next);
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

const FRAME: [Label; 12] = [
    label(Role::Tab, "Appearance", "Appearance", 13., 44.),
    label(Role::Tab, "Displays", "Displays", 13., 44.),
    label(Role::Tab, "Network", "Network", 13., 44.),
    label(Role::Tab, "Remote Access", "Remote Access", 13., 44.),
    label(Role::Tab, "Sound", "Sound", 13., 44.),
    label(Role::Tab, "Bluetooth", "Bluetooth", 13., 44.),
    label(Role::Tab, "Input", "Input", 13., 44.),
    label(Role::Tab, "Power", "Power", 13., 44.),
    label(Role::Tab, "Default Apps", "Default Apps", 13., 44.),
    label(Role::Tab, "MCP Servers", "MCP Servers", 13., 44.),
    label(Role::Tab, "About", "About", 13., 44.),
    label(Role::Tab, "Storage", "Storage", 13., 44.),
];

const STYLE_AND_TEXT: [Label; 8] = [
    label(Role::Tab, "Themes", "Themes", 14., 8.),
    label(Role::Tab, "Style & Text", "Style & Text", 14., 8.),
    label(Role::RadioButton, "Style: Crowbar", "Crowbar", 13., 22.),
    label(Role::RadioButton, "Density: Comfortable", "Comfortable", 13., 8.),
    label(Role::Button, "Fine-tune", "Fine-tune", 13., 34.),
    label(Role::RadioButton, "Text size: 13 px", "13", 11., 0.),
    label(Role::Button, "Interface font: Manrope", "Manrope", 14., 44.),
    label(Role::Button, "Monospace font: IBM Plex Mono", "IBM Plex Mono", 14., 44.),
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
        .filter(|item| !item.hidden && item.role != Role::Image)
        .filter_map(|item| Some((item, item.bounds?)))
        .collect();
    let (scale, width, height, face) = cx.update(|window, cx| {
        let page = &view.read(cx).pages.wallpapers.appearance;
        let size = window.viewport_size();
        (
            f64::from(window.scale_factor()),
            f64::from(f32::from(size.width)),
            f64::from(f32::from(size.height)),
            page.palette(&crowbar_ui::FontBook::current(cx)).interface,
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
            let cut = scrolled || area.y0 <= 1. || area.y1 >= height * scale - 1.;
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
            set(
                &paths,
                PreferenceEdits {
                    text_size: TextSize::new(size),
                    ..Default::default()
                },
            );
            notify(cx, &view);
            let mut heights = Vec::new();
            for (page, labels) in [
                ("Appearance", &STYLE_AND_TEXT[..]),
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
            compared >= FRAME.len() + STYLE_AND_TEXT.len(),
            "{compared} in {width}×{height}"
        );
    }
}
