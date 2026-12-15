use super::compact::{focused, resize};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled};

#[gpui::test]
fn input_and_power_show_the_current_values_as_one_tab_stop_per_setting(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (page, labels) in [
        (
            "Input",
            &[
                "Keyboard layout: English (US)",
                "Repeat rate: 25 keys/s",
                "Repeat delay: 200 ms",
                "Pointer speed: Default",
            ][..],
        ),
        ("Power", &["Screen lock: 5 minutes", "Suspend: Never"][..]),
    ] {
        for (width, height) in [(980., 720.), (640., 240.), (213., 133.)] {
            resize(cx, 980., 720.);
            click_control(cx, Role::Tab, page);
            resize(cx, width, height);
            let tree = assert_window_tree(cx);
            assert!(!tree.controls.iter().any(|control| control.role == Role::RadioButton));
            if height < 196. {
                keypress(cx, "tab");
                focused(cx, Role::Button, "Full screen");
            }
            if width >= 704. {
                focused(cx, Role::Tab, page);
                for _ in crate::pages::PageId::ALL.iter().rev().take_while(|p| p.label() != page) {
                    keypress(cx, "tab");
                }
            }
            for &label in labels {
                keypress(cx, "tab");
                focused(cx, Role::Button, label);
                let tree = assert_window_tree(cx);
                assert_eq!(tree.find(Role::Button, label).unwrap().expanded, Some(false));
            }
            if page == "Input" {
                keypress(cx, "tab");
                focused(cx, Role::Switch, "Natural scrolling");
                keypress(cx, "tab");
                focused(cx, Role::Switch, "Check spelling as I type");
            }
            keypress(cx, "tab");
            focused(cx, Role::Button, "Refresh");
        }
    }
}

#[gpui::test]
fn browse_layouts_at_high_scale_and_cancel_without_a_write(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let input = crowbar_actions::input::InputPaths::in_dir(paths.config_dir().to_owned());
    let bridge = backends.settings_bridge.clone();
    let before = bridge.load_input_config().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    let field = "Keyboard layout: English (US)";
    focused(cx, Role::Button, field);
    let original = cx.debug_bounds("Keyboard layout").unwrap();
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, field);
    let tree = assert_window_tree(cx);
    assert_eq!(tree.find(Role::Button, field).unwrap().expanded, Some(true));
    assert_eq!(
        tree.find(Role::RadioButton, field).unwrap().toggled,
        Some(Toggled::True)
    );
    assert_eq!(tree.controls.iter().filter(|c| c.role == Role::RadioButton).count(), 8);
    for (key, name) in [
        ("down", "English (UK)"),
        ("end", "Japanese"),
        ("up", "Swedish"),
        ("home", "English (US)"),
        ("end", "Japanese"),
    ] {
        keypress(cx, key);
        focused(cx, Role::RadioButton, &format!("Keyboard layout: {name}"));
        let tree = assert_window_tree(cx);
        assert_eq!(
            tree.find(Role::RadioButton, field).unwrap().toggled,
            Some(Toggled::True)
        );
    }
    keypress(cx, "escape");
    focused(cx, Role::Button, field);
    assert_eq!(cx.debug_bounds("Keyboard layout"), Some(original));
    assert!(assert_window_tree(cx).find(Role::RadioButton, field).is_none());
    keypress(cx, "space");
    keypress(cx, "down");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Repeat rate: 25 keys/s");
    assert!(assert_window_tree(cx).find(Role::RadioButton, field).is_none());
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, field);
    assert_eq!(bridge.load_input_config().unwrap(), before);
    assert!(crowbar_actions::input::load_saved(&input).unwrap().is_none());
}

#[gpui::test]
fn choosing_a_preset_applies_only_that_value_and_returns_to_its_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let input = crowbar_actions::input::InputPaths::in_dir(paths.config_dir().to_owned());
    let power = crowbar_actions::power::PowerPaths::in_dir(paths.config_dir().to_owned());
    let bridge = backends.settings_bridge.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    let mut current = bridge.load_input_config().unwrap();
    for (field, value, keys) in [
        ("Keyboard layout: English (US)", "Keyboard layout: English (UK)", "down"),
        ("Repeat rate: 25 keys/s", "Repeat rate: 65 keys/s", "end"),
        ("Repeat delay: 200 ms", "Repeat delay: 150 ms", "home"),
        ("Pointer speed: Default", "Pointer speed: Faster", "down"),
    ] {
        click_control(cx, Role::Button, field);
        focused(cx, Role::RadioButton, field);
        keypress(cx, keys);
        focused(cx, Role::RadioButton, value);
        assert_eq!(bridge.load_input_config().unwrap(), current);
        keypress(cx, "enter");
        match value {
            "Keyboard layout: English (UK)" => current.layout = "gb".into(),
            "Repeat rate: 65 keys/s" => current.repeat_rate = 65,
            "Repeat delay: 150 ms" => current.repeat_delay = 150,
            "Pointer speed: Faster" => current.pointer_speed = 4,
            _ => unreachable!(),
        }
        assert_eq!(bridge.load_input_config().unwrap(), current);
        assert_eq!(
            crowbar_actions::input::load_saved(&input).unwrap().as_ref(),
            Some(&current)
        );
        focused(cx, Role::Button, value);
        assert!(assert_window_tree(cx).find(Role::RadioButton, value).is_none());
    }
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Natural scrolling");
    keypress(cx, "space");
    current.natural_scroll = !current.natural_scroll;
    assert_eq!(bridge.load_input_config().unwrap(), current);
    assert_eq!(crowbar_actions::input::load_saved(&input).unwrap(), Some(current));
    click_control(cx, Role::Tab, "Power");
    let mut timers = bridge.load_power_config().unwrap();
    click_control(cx, Role::Button, "Screen lock: 5 minutes");
    focused(cx, Role::RadioButton, "Screen lock: 5 minutes");
    click_control(cx, Role::RadioButton, "Screen lock: 15 minutes");
    focused(cx, Role::Button, "Screen lock: 15 minutes");
    timers.lock_after_secs = 900;
    assert_eq!(bridge.load_power_config().unwrap(), timers);
    keypress(cx, "tab");
    focused(cx, Role::Button, "Suspend: Never");
    keypress(cx, "space");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "Suspend: 2 hours");
    assert_eq!(bridge.load_power_config().unwrap(), timers);
    keypress(cx, "space");
    timers.suspend_after_secs = 7200;
    assert_eq!(bridge.load_power_config().unwrap(), timers);
    assert_eq!(crowbar_actions::power::load_saved(&power).unwrap(), Some(timers));
    focused(cx, Role::Button, "Suspend: 2 hours");
}

#[gpui::test]
fn values_between_presets_are_shown_without_selecting_a_neighbor(cx: &mut TestAppContext) {
    use crowbar_actions::{input::InputSettings, power::PowerSettings};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let bridge = backends.settings_bridge.clone();
    let keyboard = InputSettings {
        layout: "pt".into(),
        repeat_delay: 375,
        repeat_rate: 41,
        pointer_speed: -2,
        ..InputSettings::default()
    };
    let timers = PowerSettings {
        lock_after_secs: 90,
        suspend_after_secs: 2700,
        ..PowerSettings::default()
    };
    bridge.configure_input(&keyboard).unwrap();
    bridge.configure_power(&timers).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    for (page, values) in [
        (
            "Input",
            &[
                ("Keyboard layout: pt", 8),
                ("Repeat rate: 41 keys/s", 5),
                ("Repeat delay: 375 ms", 5),
                ("Pointer speed: Custom (-2)", 5),
            ][..],
        ),
        (
            "Power",
            &[("Screen lock: 90 seconds", 6), ("Suspend: 45 minutes", 5)][..],
        ),
    ] {
        click_control(cx, Role::Tab, page);
        for &(name, count) in values {
            click_control(cx, Role::Button, name);
            let tree = assert_window_tree(cx);
            let options: Vec<_> = tree.controls.iter().filter(|n| n.role == Role::RadioButton).collect();
            assert_eq!(options.len(), count);
            assert!(options.iter().all(|item| item.toggled == Some(Toggled::False)));
            keypress(cx, "escape");
            focused(cx, Role::Button, name);
        }
    }
    assert_eq!(bridge.load_input_config().unwrap(), keyboard);
    assert_eq!(bridge.load_power_config().unwrap(), timers);
}

#[gpui::test]
fn a_watcher_can_change_the_selected_value_without_moving_the_highlight(cx: &mut TestAppContext) {
    use crate::pages::SettingsPage;
    use crowbar_actions::watch::InputSnapshot;
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let bridge = backends.settings_bridge.clone();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    click_control(cx, Role::Button, "Repeat rate: 25 keys/s");
    keypress(cx, "down");
    focused(cx, Role::RadioButton, "Repeat rate: 35 keys/s");
    let mut external = bridge.load_input_config().unwrap();
    external.repeat_rate = 50;
    bridge.configure_input(&external).unwrap();
    view.update(cx, |settings, cx| {
        let page = &mut settings.pages.input;
        assert!(page.state.should_refresh_for_external_snapshot(InputSnapshot {
            settings: Ok(Some(external.clone()))
        }));
        assert!(page.refresh(cx));
    });
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let selected = tree.find(Role::RadioButton, "Repeat rate: 50 keys/s").unwrap();
    assert_eq!(selected.toggled, Some(Toggled::True));
    focused(cx, Role::RadioButton, "Repeat rate: 35 keys/s");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Repeat rate: 50 keys/s");
    assert_eq!(bridge.load_input_config().unwrap(), external);
}

#[gpui::test]
fn an_unsaved_choice_keeps_the_last_live_value_and_offers_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let input = crowbar_actions::input::InputPaths::in_dir(paths.config_dir().to_owned());
    let bridge = backends.settings_bridge.clone();
    let before = bridge.load_input_config().unwrap();
    std::fs::write(input.input_path(), "invalid").unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 640., 320.);
    let field = "Keyboard layout: English (US)";
    click_control(cx, Role::Button, field);
    keypress(cx, "down");
    keypress(cx, "enter");
    focused(cx, Role::Button, field);
    assert_eq!(bridge.load_input_config().unwrap(), before);
    assert_eq!(std::fs::read_to_string(input.input_path()).unwrap(), "invalid");
    click_control(cx, Role::Button, "Error details");
    keypress(cx, "f5");
    focused(cx, Role::Button, "Settings pages: Input");
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
}

fn in_view(cx: &mut gpui::VisualTestContext, scroll: &gpui::ScrollHandle, role: Role, label: &'static str) {
    focused(cx, role, label);
    if role == Role::Button {
        let (name, _) = label.split_once(':').unwrap();
        let row = cx.debug_bounds(name).unwrap();
        let viewport = scroll.bounds();
        assert!(
            row.top() >= viewport.top() - gpui::px(1.) && row.bottom() <= viewport.bottom() + gpui::px(1.),
            "{label} at {row:?} in {viewport:?}"
        );
    }
    let scale = cx.update(|window, _| f64::from(window.scale_factor()));
    let viewport = scroll.bounds();
    let bounds = assert_window_tree(cx).find(role, label).unwrap().bounds.unwrap();
    let top = f64::from(f32::from(viewport.top())) * scale;
    let bottom = f64::from(f32::from(viewport.bottom())) * scale;
    let right = f64::from(f32::from(viewport.right() - gpui::px(16.))) * scale;
    assert!(
        bounds.y0 >= top - 1. && bounds.y1 <= bottom + 1. && bounds.x1 <= right + 1.,
        "{label} at {bounds:?} in {viewport:?}, scale {scale}"
    );
}

#[test]
fn the_switch_and_each_setting_fit_above_the_footer_at_high_scale() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for width in [209., 213., 284., 356., 520.] {
        for (page, rows) in [
            (
                "Input",
                &[
                    "Keyboard layout: English (US)",
                    "Repeat rate: 25 keys/s",
                    "Repeat delay: 200 ms",
                    "Pointer speed: Default",
                ][..],
            ),
            ("Power", &["Screen lock: 5 minutes", "Suspend: Never"][..]),
        ] {
            resize(cx, 980., 720.);
            click_control(cx, Role::Tab, page);
            resize(cx, width, 133.);
            keypress(cx, "tab");
            for &label in rows {
                keypress(cx, "tab");
                in_view(cx, &scroll, Role::Button, label);
                let original = scroll.offset();
                click_control(cx, Role::Button, label);
                in_view(cx, &scroll, Role::RadioButton, label);
                keypress(cx, "end");
                keypress(cx, "escape");
                in_view(cx, &scroll, Role::Button, label);
                assert_eq!(scroll.offset(), original, "{label} at {width}");
            }
            if page == "Input" {
                keypress(cx, "tab");
                in_view(cx, &scroll, Role::Switch, "Natural scrolling");
                keypress(cx, "tab");
                in_view(cx, &scroll, Role::Switch, "Check spelling as I type");
            }
        }
    }
}

#[gpui::test]
fn browsing_away_from_a_choice_cannot_apply_it_or_hide_the_way_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let input = crowbar_actions::input::InputPaths::in_dir(paths.config_dir().to_owned());
    let bridge = backends.settings_bridge.clone();
    let before = bridge.load_input_config().unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    let field = "Keyboard layout: English (US)";
    let original = cx.debug_bounds("Keyboard layout").unwrap();
    click_control(cx, Role::Button, field);
    keypress(cx, "end");
    in_view(cx, &scroll, Role::RadioButton, "Keyboard layout: Japanese");
    super::compact::wheel(cx, 50.);
    assert_eq!(scroll.offset().y, gpui::px(0.));
    keypress(cx, "enter");
    assert_eq!(bridge.load_input_config().unwrap(), before);
    keypress(cx, "escape");
    in_view(cx, &scroll, Role::Button, field);
    assert_eq!(cx.debug_bounds("Keyboard layout"), Some(original));
    keypress(cx, "space");
    keypress(cx, "end");
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    assert_eq!(cx.debug_bounds("Keyboard layout"), Some(original));
    assert!(assert_window_tree(cx).find(Role::RadioButton, field).is_none());
    resize(cx, 980., 720.);
    click_control(cx, Role::Button, field);
    keypress(cx, "down");
    click_control(cx, Role::Tab, "Power");
    click_control(cx, Role::Tab, "Input");
    assert!(assert_window_tree(cx).find(Role::RadioButton, field).is_none());
    assert_eq!(bridge.load_input_config().unwrap(), before);
    assert!(crowbar_actions::input::load_saved(&input).unwrap().is_none());
}

#[gpui::test]
fn holding_enter_or_reselecting_the_current_value_never_writes_a_preference(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let power = crowbar_actions::power::PowerPaths::in_dir(paths.config_dir().to_owned());
    let bridge = backends.settings_bridge.clone();
    let before = bridge.load_power_config().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Power");
    let field = "Screen lock: 5 minutes";
    click_control(cx, Role::Button, field);
    keypress(cx, "end");
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    cx.run_until_parked();
    focused(cx, Role::RadioButton, "Screen lock: 30 minutes");
    click_control(cx, Role::RadioButton, field);
    focused(cx, Role::Button, field);
    keypress(cx, "space");
    keypress(cx, "enter");
    focused(cx, Role::Button, field);
    assert_eq!(bridge.load_power_config().unwrap(), before);
    assert!(crowbar_actions::power::load_saved(&power).unwrap().is_none());
}

#[gpui::test]
fn an_initial_read_error_does_not_offer_unverified_input_or_power_defaults(cx: &mut TestAppContext) {
    use crate::async_state::AsyncState;
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (page, label) in [
        ("Input", "Keyboard layout: English (US)"),
        ("Power", "Screen lock: 5 minutes"),
    ] {
        resize(cx, 980., 720.);
        click_control(cx, Role::Tab, page);
        resize(cx, 213., 133.);
        view.update(cx, |settings, cx| {
            if page == "Input" {
                settings.pages.input.state.async_state = AsyncState::new();
                settings
                    .pages
                    .input
                    .state
                    .finish_refresh(Err("Could not read Input.".into()));
            } else {
                settings.pages.power.state.async_state = AsyncState::new();
                settings
                    .pages
                    .power
                    .state
                    .finish_refresh(Err("Could not read Power.".into()));
            }
            cx.notify();
        });
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        assert!(
            tree.find(Role::Button, label).is_none(),
            "{page} offers a fabricated value"
        );
        assert!(tree.find(Role::Status, "Saved locally").is_none());
        assert!(tree.find(Role::Switch, "Natural scrolling").is_none());
        click_control(cx, Role::Button, "Error details");
        keypress(cx, "f5");
        focused(cx, Role::Button, &format!("Settings pages: {page}"));
        assert!(assert_window_tree(cx).find(Role::Button, label).is_some());
    }
}

#[test]
fn compact_choices_keep_their_scope_in_the_footer_and_the_first_value_in_view() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (page, label) in [
        ("Input", "Keyboard layout: English (US)"),
        ("Power", "Screen lock: 5 minutes"),
    ] {
        resize(cx, 980., 720.);
        click_control(cx, Role::Tab, page);
        for width in [209., 213., 284.] {
            resize(cx, width, 133.);
            keypress(cx, "home");
            let tree = assert_window_tree(cx);
            let scope = tree.find(Role::Status, "Live via Fulcrum").unwrap();
            let scale = cx.update(|w, _| f64::from(w.scale_factor()));
            let footer_top = f64::from(f32::from(scroll.bounds().bottom())) * scale;
            assert!(
                scope.bounds.unwrap().y0 >= footer_top - 1.,
                "{page} scope at {:?}",
                scope.bounds
            );
            assert!(tree.find(Role::Button, label).is_some());
            let (name, _) = label.split_once(':').unwrap();
            let first = cx.debug_bounds(name).unwrap();
            assert!(
                first.bottom() <= scroll.bounds().bottom() + gpui::px(1.),
                "{label} at {first:?} with footer at {:?}",
                scroll.bounds().bottom()
            );
            keypress(cx, "end");
            super::compact::visible(cx, Role::Status, "Live via Fulcrum");
        }
    }
}

#[test]
fn opening_a_list_keeps_the_heading_with_the_first_selected_option() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    backends
        .settings_bridge
        .configure_power(&crowbar_actions::power::PowerSettings {
            lock_after_secs: 0,
            suspend_after_secs: 0,
            ..Default::default()
        })
        .unwrap();
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (page, label, steps) in [
        ("Input", "Keyboard layout: English (US)", 2),
        ("Power", "Screen lock: Never", 2),
        ("Power", "Suspend: Never", 3),
    ] {
        for width in [209., 213., 284.] {
            resize(cx, 980., 720.);
            click_control(cx, Role::Tab, page);
            resize(cx, width, 133.);
            for _ in 0..steps {
                keypress(cx, "tab");
            }
            focused(cx, Role::Button, label);
            keypress(cx, "enter");
            in_view(cx, &scroll, Role::RadioButton, label);
            let (name, _) = label.split_once(':').unwrap();
            let row = cx.debug_bounds(name).unwrap();
            assert!(
                row.top() >= scroll.bounds().top() - gpui::px(1.),
                "{label} at {row:?} in {:?}",
                scroll.bounds()
            );
            keypress(cx, "escape");
            in_view(cx, &scroll, Role::Button, label);
        }
    }
}

#[gpui::test]
fn pointer_speed_labels_progress_from_slowest_to_fastest(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let bridge = backends.settings_bridge.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    let mut current = "Default";
    for (key, value, name) in [
        ("home", -6, "Very slow"),
        ("down", -3, "Slower"),
        ("down", 0, "Default"),
        ("down", 4, "Faster"),
        ("down", 8, "Very fast"),
    ] {
        click_control(cx, Role::Button, &format!("Pointer speed: {current}"));
        keypress(cx, key);
        let label = format!("Pointer speed: {name}");
        focused(cx, Role::RadioButton, &label);
        keypress(cx, "enter");
        focused(cx, Role::Button, &label);
        assert_eq!(bridge.load_input_config().unwrap().pointer_speed, value);
        current = name;
    }
}

#[gpui::test]
fn a_second_click_on_a_newly_opened_list_cannot_apply_a_timer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let power = crowbar_actions::power::PowerPaths::in_dir(paths.config_dir().to_owned());
    let bridge = backends.settings_bridge.clone();
    let before = bridge.load_power_config().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Power");
    click_control(cx, Role::Button, "Screen lock: 5 minutes");
    super::compact::repeated_click(cx, Role::RadioButton, "Screen lock: Never");
    focused(cx, Role::RadioButton, "Screen lock: 5 minutes");
    assert_eq!(bridge.load_power_config().unwrap(), before);
    assert!(crowbar_actions::power::load_saved(&power).unwrap().is_none());
    keypress(cx, "shift-tab");
    focused(cx, Role::Tab, "Storage");
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Screen lock: Never")
            .is_none()
    );
}

#[test]
fn a_long_custom_layout_can_be_read_without_choosing_a_preset() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let bridge = backends.settings_bridge.clone();
    let mut input = bridge.load_input_config().unwrap();
    input.layout = "a_long_custom_layout_identifier_".into();
    bridge.configure_input(&input).unwrap();
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    let name = format!("Keyboard layout: {}", input.layout);
    for width in [209., 213., 284., 356., 640.] {
        resize(cx, width, 133.);
        keypress(cx, "home");
        let row = cx.debug_bounds("Keyboard layout").unwrap();
        assert!(row.right() <= scroll.bounds().right() - gpui::px(16.));
        if width < 250. {
            assert!(
                row.size.height > gpui::px(64.),
                "missing wrapped layout at {width}: {row:?}"
            );
        }
        while cx.debug_bounds("Keyboard layout").unwrap().bottom() > scroll.bounds().bottom() {
            let before = scroll.offset().y;
            keypress(cx, "down");
            assert!(scroll.offset().y < before);
        }
        click_control(cx, Role::Button, &name);
        focused(cx, Role::RadioButton, "Keyboard layout: English (US)");
        let tree = assert_window_tree(cx);
        assert!(
            tree.controls
                .iter()
                .filter(|n| n.role == Role::RadioButton)
                .all(|n| n.toggled == Some(Toggled::False))
        );
        keypress(cx, "escape");
        focused(cx, Role::Button, &name);
    }
    assert_eq!(bridge.load_input_config().unwrap(), input);
}

#[gpui::test]
fn the_check_mark_stays_beside_the_selected_option_on_a_wide_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 800.);
    for (page, field) in [
        ("Input", "Keyboard layout: English (US)"),
        ("Power", "Screen lock: 5 minutes"),
    ] {
        click_control(cx, Role::Tab, page);
        click_control(cx, Role::Button, field);
        let name = field.split_once(':').unwrap().0;
        let row = cx.debug_bounds(name).unwrap();
        let mark = cx.debug_bounds("Selected option mark").unwrap();
        assert!(
            mark.left() >= row.left() && mark.right() - row.left() <= gpui::px(40.),
            "{field}: {mark:?} in {row:?}"
        );
        keypress(cx, "down");
        assert_eq!(cx.debug_bounds("Selected option mark").unwrap(), mark);
        let tree = assert_window_tree(cx);
        assert_eq!(
            tree.find(Role::RadioButton, field).unwrap().toggled,
            Some(Toggled::True)
        );
        keypress(cx, "escape");
        focused(cx, Role::Button, field);
    }
}

#[gpui::test]
fn compact_input_and_power_explain_saved_choices_when_offline(cx: &mut TestAppContext) {
    use crowbar_actions::{fulcrum::SocketFulcrumBridge, input, power};
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let config = paths.config_dir().to_owned();
    backends.settings_bridge = std::sync::Arc::new(SocketFulcrumBridge::disabled());
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (page, field, updated, steps) in [
        ("Input", "Repeat rate: 25 keys/s", "Repeat rate: 35 keys/s", 3),
        ("Power", "Screen lock: 5 minutes", "Screen lock: 10 minutes", 2),
    ] {
        resize(cx, 980., 720.);
        click_control(cx, Role::Tab, page);
        super::compact::visible(cx, Role::Status, "Saved locally");
        resize(cx, 213., 133.);
        for _ in 0..steps {
            keypress(cx, "tab");
        }
        focused(cx, Role::Button, field);
        keypress(cx, "enter");
        keypress(cx, "down");
        focused(cx, Role::RadioButton, updated);
        keypress(cx, "enter");
        focused(cx, Role::Button, updated);
        super::compact::visible(cx, Role::Status, "Saved locally");
        keypress(cx, "f5");
        focused(cx, Role::Button, "Refresh");
        super::compact::visible(cx, Role::Status, "Saved locally");
        assert!(assert_window_tree(cx).find(Role::Button, updated).is_some());
    }
    assert_eq!(
        input::load_saved(&input::InputPaths::in_dir(config.clone()))
            .unwrap()
            .unwrap()
            .repeat_rate,
        35
    );
    assert_eq!(
        power::load_saved(&power::PowerPaths::in_dir(config))
            .unwrap()
            .unwrap()
            .lock_after_secs,
        600
    );
}

#[gpui::test]
fn returning_from_navigation_or_a_close_prompt_leaves_the_choices_ready_to_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let bridge = backends.settings_bridge.clone();
    let input = bridge.load_input_config().unwrap();
    let power = bridge.load_power_config().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    super::displays::change_scale(cx, "150%");
    for (page, field) in [
        ("Input", "Keyboard layout: English (US)"),
        ("Power", "Screen lock: 5 minutes"),
    ] {
        resize(cx, 980., 720.);
        click_control(cx, Role::Tab, page);
        resize(cx, 213., 133.);
        for key in ["ctrl-l", "ctrl-q"] {
            keypress(cx, "tab");
            keypress(cx, "tab");
            focused(cx, Role::Button, field);
            let name = field.split_once(':').unwrap().0;
            let original = cx.debug_bounds(name).unwrap();
            keypress(cx, "enter");
            focused(cx, Role::RadioButton, field);
            keypress(cx, "end");
            keypress(cx, key);
            if key == "ctrl-l" {
                focused(cx, Role::Tab, page);
            } else {
                focused(cx, Role::Button, "Keep editing");
            }
            keypress(cx, "escape");
            focused(cx, Role::Button, &format!("Settings pages: {page}"));
            let tree = assert_window_tree(cx);
            assert_eq!(
                tree.find(Role::Button, field).unwrap().expanded,
                Some(false),
                "{page} after {key}"
            );
            assert_eq!(cx.debug_bounds(name), Some(original), "{page} after {key}");
            keypress(cx, "tab");
            keypress(cx, "tab");
            focused(cx, Role::Button, field);
            keypress(cx, "enter");
            focused(cx, Role::RadioButton, field);
            keypress(cx, "escape");
            keypress(cx, "shift-tab");
            keypress(cx, "shift-tab");
        }
    }
    assert_eq!(bridge.load_input_config().unwrap(), input);
    assert_eq!(bridge.load_power_config().unwrap(), power);
}

#[gpui::test]
fn tab_leaves_the_list_even_after_the_wheel_moves_focus_to_the_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let input = crowbar_actions::input::InputPaths::in_dir(paths.config_dir().to_owned());
    let bridge = backends.settings_bridge.clone();
    let before = bridge.load_input_config().unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    let field = "Keyboard layout: English (US)";
    for (key, next, back) in [
        ("tab", "Repeat rate: 25 keys/s", "shift-tab"),
        ("shift-tab", "Full screen", "tab"),
    ] {
        focused(cx, Role::Button, field);
        keypress(cx, "enter");
        keypress(cx, "end");
        in_view(cx, &scroll, Role::RadioButton, "Keyboard layout: Japanese");
        super::compact::wheel(cx, 50.);
        focused(cx, Role::Group, "Input settings");
        assert_eq!(
            assert_window_tree(cx).find(Role::Button, field).unwrap().expanded,
            Some(true)
        );
        keypress(cx, key);
        assert_eq!(
            assert_window_tree(cx).find(Role::Button, field).unwrap().expanded,
            Some(false),
            "{key}"
        );
        focused(cx, Role::Button, next);
        keypress(cx, back);
        in_view(cx, &scroll, Role::Button, field);
    }
    assert_eq!(bridge.load_input_config().unwrap(), before);
    assert!(crowbar_actions::input::load_saved(&input).unwrap().is_none());
}

#[gpui::test]
fn suspend_explains_the_saved_preference_before_and_after_selection(cx: &mut TestAppContext) {
    use crowbar_ui::capture_window_tree;
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let bridge = backends.settings_bridge.clone();
    let mut prefs = bridge.load_power_config().unwrap();
    prefs.lock_after_secs = 0;
    bridge.configure_power(&prefs).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Power");
    for (name, compact) in [("Suspend: Never", false), ("Suspend: 15 minutes", true)] {
        if compact {
            resize(cx, 213., 133.);
            keypress(cx, "tab");
            keypress(cx, "tab");
            keypress(cx, "tab");
            focused(cx, Role::Button, "Suspend: Never");
            keypress(cx, "enter");
            keypress(cx, "down");
            keypress(cx, "enter");
            focused(cx, Role::Button, name);
            super::compact::visible(cx, Role::Status, "Saved");
        }
        let report = assert_window_tree(cx);
        let button = report.find(Role::Button, name).unwrap();
        let tree = capture_window_tree(cx).unwrap();
        let node = tree.nodes.iter().find(|(id, _)| *id == button.id).unwrap();
        assert_eq!(
            node.1.description(),
            Some("CrowbarOS saves your choice. Automatic suspend is unavailable.")
        );
    }
    prefs.suspend_after_secs = 900;
    assert_eq!(bridge.load_power_config().unwrap(), prefs);
}

#[gpui::test]
fn changing_lists_with_the_pointer_keeps_the_second_row_in_view_after_dismissal(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let bridge = backends.settings_bridge.clone();
    let before = bridge.load_input_config().unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 213., 133.);
    let first = "Keyboard layout: English (US)";
    let second = "Repeat rate: 25 keys/s";
    for key in ["f5", "ctrl-l", "escape"] {
        keypress(cx, "home");
        click_control(cx, Role::Button, first);
        keypress(cx, "end");
        let viewport = scroll.bounds();
        while cx.debug_bounds("Repeat rate").unwrap().bottom() > viewport.bottom() {
            let before = scroll.offset();
            super::compact::wheel(cx, -0.5);
            assert_ne!(scroll.offset(), before);
        }
        let original = cx.debug_bounds("Repeat rate").unwrap();
        assert!(original.top() >= viewport.top());
        click_control(cx, Role::Button, second);
        in_view(cx, &scroll, Role::RadioButton, second);
        keypress(cx, key);
        match key {
            "ctrl-l" => {
                keypress(cx, "escape");
                focused(cx, Role::Button, "Settings pages: Input");
            }
            "escape" => focused(cx, Role::Button, second),
            _ => focused(cx, Role::Button, "Refresh"),
        }
        let current = cx.debug_bounds("Repeat rate").unwrap();
        assert!(
            current.top() >= viewport.top() && current.bottom() <= viewport.bottom(),
            "{key}: {current:?} in {viewport:?}, was {original:?}"
        );
        assert!(
            !assert_window_tree(cx)
                .controls
                .iter()
                .any(|c| c.role == Role::RadioButton)
        );
    }
    assert_eq!(bridge.load_input_config().unwrap(), before);
}
