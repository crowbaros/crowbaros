use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::displays::{DisplayError, PartialApply};
use crate::fulcrum::FulcrumControl;
use crowbar_actions::displays::{DisplayMode, OutputDecision, OutputDraft, OutputInfo, OutputTrial};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled, VisualTestContext};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) struct Monitors(Mutex<Vec<OutputInfo>>, Mutex<Option<(OutputTrial, Vec<OutputInfo>)>>);

impl Monitors {
    fn new(outputs: Vec<OutputInfo>) -> Self {
        Self(Mutex::new(outputs), Mutex::new(None))
    }
}

impl Default for Monitors {
    fn default() -> Self {
        Self::new(vec![
            OutputInfo {
                name: "DP-1".into(),
                identity: "Dell U2723QE".into(),
                width: 1920,
                height: 1080,
                refresh: 60000,
                x: 0,
                y: 0,
                scale: 120,
                modes: vec![
                    DisplayMode {
                        width: 1920,
                        height: 1080,
                        refresh: 60000,
                    },
                    DisplayMode {
                        width: 2560,
                        height: 1440,
                        refresh: 60000,
                    },
                ],
            },
            OutputInfo {
                name: "HDMI-A-1".into(),
                identity: "Side Display".into(),
                width: 1920,
                height: 1080,
                refresh: 60000,
                x: 1920,
                y: 0,
                scale: 120,
                modes: vec![DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh: 60000,
                }],
            },
        ])
    }
}

impl FulcrumControl for Monitors {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn trial_output(&self, name: &str, mode: DisplayMode) -> Result<(OutputTrial, Duration), DisplayError> {
        let mut outputs = self.0.lock().unwrap();
        let trial = OutputTrial {
            name: name.into(),
            deadline_ns: 15_000_000_000,
        };
        assert!(
            self.1
                .lock()
                .unwrap()
                .replace((trial.clone(), outputs.clone()))
                .is_none()
        );
        let output = outputs.iter_mut().find(|output| output.name == name).unwrap();
        (output.width, output.height, output.refresh) = (mode.width, mode.height, mode.refresh);
        Ok((trial, Duration::from_secs(15)))
    }

    fn decide_output(&self, trial: &OutputTrial, decision: OutputDecision) -> Result<(), DisplayError> {
        let (pending, previous) = self.1.lock().unwrap().take().unwrap();
        assert_eq!(trial, &pending);
        if decision == OutputDecision::Revert {
            *self.0.lock().unwrap() = previous;
        }
        Ok(())
    }

    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
        let mut outputs = self.0.lock().unwrap();
        if outputs.as_slice() != live {
            return Err(PartialApply {
                applied: Vec::new(),
                error: DisplayError::Failed("Connected displays changed".into()),
            });
        }
        let mut applied = Vec::new();
        for index in 0..outputs.len().min(drafts.len()).min(live.len()) {
            let draft = &drafts[index];
            if draft.matches_output(&live[index]) {
                continue;
            }
            let old_width =
                crate::displays::logical_size(outputs[index].width, outputs[index].height, outputs[index].scale).0;
            let old_right = outputs[index].x + old_width;
            applied.push(outputs[index].name.clone());
            assert_eq!(draft.mode(), OutputDraft::from_output(&live[index]).mode());
            outputs[index].scale = draft.scale;
            outputs[index].x = draft.x;
            outputs[index].y = draft.y;
            let new_width =
                crate::displays::logical_size(outputs[index].width, outputs[index].height, outputs[index].scale).0;
            let shift = new_width - old_width;
            if shift != 0 {
                for (other_idx, other) in outputs.iter_mut().enumerate() {
                    if other_idx != index && other.x >= old_right {
                        other.x += shift;
                    }
                }
            }
        }
        Ok(applied)
    }
}

pub(super) fn change_scale(cx: &mut VisualTestContext, next: &str) {
    click_control(cx, Role::Button, &format!("Set scale to {next}"));
}

fn assert_scale(cx: &mut VisualTestContext, percent: u16) {
    let tree = assert_window_tree(cx);
    let scale = tree.find(Role::SpinButton, "Scale").unwrap();
    assert_eq!(scale.value, Some(format!("{percent}%")));
    assert_eq!(scale.numeric_value, Some(f64::from(percent)));
    assert_eq!(
        tree.find(Role::Button, "Decrease scale").unwrap().disabled,
        percent == 100
    );
    assert_eq!(
        tree.find(Role::Button, "Increase scale").unwrap().disabled,
        percent == 300
    );
    assert!(tree.find(Role::Button, "Keep").is_none());
    assert!(tree.find(Role::RadioGroup, "Scale").is_none());
}

#[gpui::test]
fn scale_and_position_apply_immediately_in_five_percent_steps_with_refresh_footer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let monitors = Arc::new(Monitors::new(backends.fulcrum.fetch_outputs().unwrap()));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Refresh").is_some());
    assert!(tree.find(Role::Button, "Apply changes").is_none());
    assert!(tree.find(Role::Button, "Undo").is_none());

    for percent in [105, 110, 115] {
        click_control(cx, Role::Button, "Increase scale");
        assert_scale(cx, percent);
    }
    assert_eq!(monitors.fetch_outputs().unwrap()[0].scale, 138);
    let after_scale = assert_window_tree(cx);
    assert!(after_scale.find(Role::Button, "Refresh").is_some());
    assert!(after_scale.find(Role::Button, "Apply changes").is_none());

    click_control(cx, Role::RadioButton, "Display Side Display · HDMI-A-1");
    click_control(cx, Role::Button, "Position: Right of DP-1");
    click_control(cx, Role::RadioButton, "Position: Below DP-1");
    let live = monitors.fetch_outputs().unwrap();
    assert_eq!((live[1].x, live[1].y), (0, 939));
    let after_pos = assert_window_tree(cx);
    assert!(after_pos.find(Role::Button, "Position: Below DP-1").is_some());
    assert!(after_pos.find(Role::Button, "Refresh").is_some());
    assert!(after_pos.find(Role::Button, "Keep").is_none());
}

#[gpui::test]
fn scale_buttons_keyboard_and_presets_apply_immediately_and_stop_at_the_limits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let fulcrum = backends.fulcrum.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    assert_scale(cx, 100);
    click_control(cx, Role::Button, "Decrease scale");
    assert_scale(cx, 100);
    click_control(cx, Role::Button, "Increase scale");
    assert_scale(cx, 105);
    for (tab, button, key) in [
        ("tab", "Increase scale", "down"),
        ("shift-tab", "Decrease scale", "end"),
    ] {
        click_control(cx, Role::SpinButton, "Scale");
        keypress(cx, tab);
        focused(cx, Role::Button, button);
        keypress(cx, key);
        assert_scale(cx, 105);
        assert_eq!(fulcrum.fetch_outputs().unwrap()[0].scale, 126);
    }
    click_control(cx, Role::Button, "Decrease scale");
    assert_scale(cx, 100);
    click_control(cx, Role::SpinButton, "Scale");
    for (key, percent) in [
        ("left", 100),
        ("right", 105),
        ("right", 110),
        ("left", 105),
        ("up", 110),
        ("down", 105),
        ("end", 300),
        ("right", 300),
        ("left", 295),
        ("home", 100),
    ] {
        keypress(cx, key);
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
        cx.run_until_parked();
        focused(cx, Role::SpinButton, "Scale");
        assert_scale(cx, percent);
        assert_eq!(fulcrum.fetch_outputs().unwrap()[0].scale, i32::from(percent) * 6 / 5);
    }
    for percent in [125, 150, 200, 100] {
        let label = format!("{percent}%");
        change_scale(cx, &label);
        assert_scale(cx, percent);
        let tree = assert_window_tree(cx);
        let preset = tree.find(Role::Button, &format!("Set scale to {label}")).unwrap();
        assert_eq!(preset.toggled, Some(Toggled::True));
        assert_eq!(fulcrum.fetch_outputs().unwrap()[0].scale, i32::from(percent) * 6 / 5);
    }
    change_scale(cx, "150%");
    visible(
        cx,
        Role::Group,
        "Dell U2723QE · DP-1, 150%, 1920×1080 · 60 Hz, Logical size 1280×720",
    );
}

#[gpui::test]
fn identical_monitor_names_lead_the_summary_and_both_selectors_with_distinct_connectors(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs[0].identity = "CRB Studio 27 SN0042".into();
    outputs[1].identity = "CRB Studio 27 SN0042 HDMI-A-1".into();
    backends.fulcrum = Arc::new(Monitors::new(outputs));
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    visible(
        cx,
        Role::Group,
        "Studio 27 · DP-1, 100%, 1920×1080 · 60 Hz, Logical size 1920×1080",
    );
    click_control(cx, Role::Button, "Display: 1 · Studio 27 · DP-1");
    focused(cx, Role::RadioButton, "Display: 1 · Studio 27 · DP-1");
    click_control(cx, Role::RadioButton, "Display: 2 · Studio 27 · HDMI-A-1");
    visible(
        cx,
        Role::Group,
        "Studio 27 · HDMI-A-1, 100%, 1920×1080 · 60 Hz, Logical size 1920×1080",
    );
    click_control(cx, Role::RadioButton, "Display Studio 27 · DP-1");
    focused(cx, Role::Button, "Display: 1 · Studio 27 · DP-1");
    let tree = assert_window_tree(cx);
    assert!(tree.controls.iter().all(|c| !c.name.contains("SN0042")));
}

#[gpui::test]
fn resolution_chooses_the_fastest_exact_mode_and_refresh_lists_only_the_selected_size(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    let mode = |width, height, refresh| DisplayMode { width, height, refresh };
    outputs[0].modes = vec![
        mode(1920, 1080, 60_000),
        mode(1920, 1080, 59_940),
        mode(1920, 1080, 60_000),
        mode(1920, 1080, 75_000),
        mode(2560, 1440, 59_951),
        mode(2560, 1440, 119_991),
    ];
    let monitors = Arc::new(Monitors::new(outputs));
    let live = || OutputDraft::from_output(&monitors.fetch_outputs().unwrap()[0]).mode();
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    let initial = "Resolution: 1920×1080";
    let next = "Resolution: 2560×1440";
    let choices = |cx: &mut VisualTestContext| {
        let mut names = assert_window_tree(cx)
            .controls
            .into_iter()
            .filter(|c| c.role == Role::RadioButton)
            .map(|c| c.name)
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    click_control(cx, Role::Button, initial);
    assert_eq!(choices(cx), [initial, next]);
    focused(cx, Role::RadioButton, initial);
    keypress(cx, "enter");
    assert_eq!(live(), mode(1920, 1080, 60_000));
    assert!(assert_window_tree(cx).find(Role::Button, "Keep").is_none());
    click_control(cx, Role::Button, "Refresh rate: 60 Hz");
    assert_eq!(
        choices(cx),
        ["Refresh rate: 59.94 Hz", "Refresh rate: 60 Hz", "Refresh rate: 75 Hz"]
    );
    keypress(cx, "escape");
    click_control(cx, Role::Button, initial);
    click_control(cx, Role::RadioButton, next);
    assert_eq!(live(), mode(2560, 1440, 119_991));
    focused(cx, Role::Button, "Revert");
    assert!(assert_window_tree(cx).find(Role::SpinButton, "Scale").unwrap().disabled);
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Keep");
    keypress(cx, "enter");
    focused(cx, Role::Button, next);
    assert_eq!(live(), mode(2560, 1440, 119_991));
    click_control(cx, Role::Button, "Refresh rate: 120 Hz");
    assert_eq!(choices(cx), ["Refresh rate: 120 Hz", "Refresh rate: 60 Hz"]);
    click_control(cx, Role::RadioButton, "Refresh rate: 60 Hz");
    assert_eq!(live(), mode(2560, 1440, 59_951));
    focused(cx, Role::Button, "Revert");
    keypress(cx, "space");
    assert_eq!(live(), mode(2560, 1440, 119_991));
    focused(cx, Role::Button, "Refresh rate: 120 Hz");
}

#[gpui::test]
fn mode_confirmation_keeps_revert_in_reach_when_the_desktop_shrinks_to_one_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let monitors = backends.fulcrum.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    for keep in [false, true] {
        resize(cx, 980., 720.);
        click_control(cx, Role::Button, "Resolution: 1920×1080");
        click_control(cx, Role::RadioButton, "Resolution: 2560×1440");
        if keep {
            let handle = cx.update(|w, _| w.window_handle());
            cx.simulate_window_decorations_change(
                handle,
                gpui::Decorations::Client {
                    tiling: Default::default(),
                },
            );
            resize(cx, 209., crowbar_ui::TITLEBAR_HEIGHT + 27.);
        } else {
            resize(cx, 209., 27.);
        }
        focused(cx, Role::Button, "Revert");
        visible(cx, Role::Button, "Keep");
        visible(cx, Role::Status, "Reverting in 15s");
        if keep {
            for label in ["Minimize", "Maximize", "Close", "Keep", "Revert"] {
                keypress(cx, "tab");
                focused(cx, Role::Button, label);
            }
            keypress(cx, "shift-tab");
            cx.executor().advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
            focused(cx, Role::Button, "Keep");
            visible(cx, Role::Status, "Reverting in 14s");
        }
        keypress(cx, "enter");
        focused(cx, Role::Button, "Full screen");
        assert_eq!(
            monitors.fetch_outputs().unwrap()[0].width,
            if keep { 2560 } else { 1920 }
        );
    }
}

#[gpui::test]
fn confirmation_closes_a_page_list_opened_while_the_mode_was_changing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let displays = backends.fulcrum.clone();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    resize(cx, 316., 94.);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.pages.displays.apply_mode(
                0,
                DisplayMode {
                    width: 2560,
                    height: 1440,
                    refresh: 60_000,
                },
                cx,
            );
            this.toggle_pages(window, cx);
            assert!(this.navigation.panel.is_some());
        });
    });
    cx.run_until_parked();
    assert_eq!(displays.fetch_outputs().unwrap()[0].width, 2560);
    focused(cx, Role::Button, "Revert");
    keypress(cx, "enter");
    assert_eq!(displays.fetch_outputs().unwrap()[0].width, 1920);
}

#[gpui::test]
fn refresh_change_applies_immediately_with_keep_revert_and_timeout(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    outputs[0].modes.push(DisplayMode {
        width: 1920,
        height: 1080,
        refresh: 59_940,
    });
    let monitors = Arc::new(Monitors::new(outputs));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");

    let initial = "Refresh rate: 60 Hz";
    let slower = "Refresh rate: 59.94 Hz";
    click_control(cx, Role::Button, initial);
    click_control(cx, Role::RadioButton, slower);

    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_940);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Keep").is_some());
    assert!(tree.find(Role::Button, "Revert").is_some());
    assert!(tree.find(Role::Button, "Refresh").unwrap().disabled);

    for (target, trial_invitation) in [
        (Some("crowbar-studio-settings://sound".into()), None),
        (None, Some("trial".into())),
    ] {
        use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};
        let reply = cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target,
                        trial_invitation,
                    },
                    window,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert_eq!(
            reply,
            ControlReply::Ok {
                outcome: NavigateOutcome::BlockedByDraft
            }
        );
        assert_eq!(cx.read(|cx| view.read(cx).page), crate::PageId::Displays);
        assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_940);
        focused(cx, Role::Button, "Revert");
    }
    keypress(cx, "enter");
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 60_000);
    let reverted = assert_window_tree(cx);
    assert!(reverted.find(Role::Button, "Keep").is_none());
    assert!(reverted.find(Role::Button, initial).is_some());

    click_control(cx, Role::Button, initial);
    click_control(cx, Role::RadioButton, slower);
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_940);
    click_control(cx, Role::Tab, "About");
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 60_000);

    click_control(cx, Role::Tab, "Displays");
    click_control(cx, Role::Button, initial);
    click_control(cx, Role::RadioButton, slower);
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_940);
    cx.executor().advance_clock(std::time::Duration::from_secs(16));
    cx.run_until_parked();
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 60_000);
    assert!(assert_window_tree(cx).find(Role::Button, "Keep").is_none());

    click_control(cx, Role::Button, initial);
    click_control(cx, Role::RadioButton, slower);
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_940);
    view.update(cx, |this, _| this.pages.displays.revert_pending_mode_sync());
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 60_000);

    keypress(cx, "f5");
    click_control(cx, Role::Button, initial);
    click_control(cx, Role::RadioButton, slower);
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_940);
    click_control(cx, Role::Button, "Keep");
    assert!(monitors.1.lock().unwrap().is_none());
    cx.executor().advance_clock(std::time::Duration::from_secs(20));
    cx.run_until_parked();
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_940);
    assert!(assert_window_tree(cx).find(Role::Button, "Keep").is_none());
    visible(cx, Role::Button, "Refresh");
}

#[gpui::test]
fn closely_spaced_rates_are_distinct_and_the_active_mode_is_still_available(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    let output = &mut outputs[0];
    output.refresh = 59_951;
    output.modes = vec![DisplayMode {
        width: 1920,
        height: 1080,
        refresh: 59_949,
    }];
    let monitors = Arc::new(Monitors::new(outputs));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    let current = "Refresh rate: 59.951 Hz";
    let other = "Refresh rate: 59.949 Hz";
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, current).is_some());
    click_control(cx, Role::Button, current);
    focused(cx, Role::RadioButton, current);
    click_control(cx, Role::RadioButton, other);
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_949);
    keypress(cx, "escape");
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_951);
    visible(cx, Role::Button, current);
    visible(cx, Role::Button, "Refresh");
}

#[test]
fn the_display_summary_controls_and_mode_confirm_fit_at_compact_300_scale() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs[0].name = "Virtual-1".into();
    outputs[0].identity = "LongDisplayNameWithNoSpacesToUseForALineBreak".into();
    outputs[0].refresh = 119_880;
    outputs[0].scale = 360;
    outputs[1].x = 640;
    backends.fulcrum = Arc::new(Monitors::new(outputs));
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [
        (209., 133.),
        (213., 133.),
        (284., 133.),
        (316., 94.),
        (356., 133.),
        (456., 133.),
        (640., 133.),
        (704., 480.),
        (980., 480.),
    ] {
        resize(cx, width, height);
        keypress(cx, "home");
        let viewport = scroll.bounds();
        let summary = cx.debug_bounds("Display summary").unwrap();
        assert!(
            summary.top() >= viewport.top() && summary.bottom() <= viewport.bottom(),
            "summary at {width}: {summary:?} in {viewport:?}"
        );
        for name in [
            "Display summary",
            "Display arrangement",
            "Display",
            "Scale",
            "Resolution",
            "Refresh rate",
            "Position",
        ] {
            let bounds = cx.debug_bounds(name).unwrap();
            assert!(
                bounds.left() >= viewport.left() && bounds.right() <= viewport.right() - gpui::px(16.),
                "{name} at {width}: {bounds:?} in {viewport:?}"
            );
        }
    }
    let in_view = |cx: &mut VisualTestContext, role, name: &str| {
        focused(cx, role, name);
        let tree = assert_window_tree(cx);
        let bounds = tree.find(role, name).unwrap().bounds.unwrap();
        let viewport = scroll.bounds();
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        let to_pixels = |v: gpui::Pixels| f64::from(f32::from(v)) * scale;
        assert!(
            bounds.x0 >= to_pixels(viewport.left())
                && bounds.x1 <= to_pixels(viewport.right() - gpui::px(16.))
                && bounds.y0 >= to_pixels(viewport.top())
                && bounds.y1 <= to_pixels(viewport.bottom())
                && bounds.height() >= 21. * scale,
            "{name}: {bounds:?} in {viewport:?}"
        );
    };

    let display = "Display: 1 · LongDisplayNameWithNoSpacesToUseForALineBreak · Virtual-1";
    for (width, height) in [
        (209., 133.),
        (213., 133.),
        (284., 133.),
        (356., 133.),
        (316., 94.),
        (209., 88.),
        (284., 110.),
    ] {
        resize(cx, width, height);
        keypress(cx, "ctrl-l");
        keypress(cx, "escape");
        keypress(cx, "tab");
        focused(cx, Role::Button, "Full screen");
        for (role, name) in [
            (Role::Button, display),
            (Role::Button, "Decrease scale"),
            (Role::SpinButton, "Scale"),
            (Role::Button, "Increase scale"),
            (Role::Button, "Set scale to 100%"),
            (Role::Button, "Set scale to 125%"),
            (Role::Button, "Set scale to 150%"),
            (Role::Button, "Set scale to 200%"),
            (Role::Button, "Resolution: 1920×1080"),
            (Role::Button, "Refresh rate: 120 Hz"),
            (Role::Button, "Position: Left of HDMI-A-1"),
        ] {
            keypress(cx, "tab");
            in_view(cx, role, name);
            if let Some((field, _)) = name.split_once(": ") {
                let target = cx.debug_bounds(field).unwrap();
                let viewport = scroll.bounds();
                assert!(
                    target.top() >= viewport.top() && target.bottom() <= viewport.bottom(),
                    "{field} at {width}×{height}: {target:?} in {viewport:?}"
                );
            }
            if name == display {
                keypress(cx, "enter");
                in_view(cx, Role::RadioButton, display);
                keypress(cx, "end");
                in_view(cx, Role::RadioButton, "Display: 2 · Side Display · HDMI-A-1");
                keypress(cx, "escape");
                in_view(cx, role, name);
            }
        }
        keypress(cx, "shift-tab");
        keypress(cx, "enter");
        in_view(cx, Role::RadioButton, "Refresh rate: 120 Hz");
        keypress(cx, "end");
        in_view(cx, Role::RadioButton, "Refresh rate: 60 Hz");
        keypress(cx, "escape");
        keypress(cx, "shift-tab");
        keypress(cx, "enter");
        in_view(cx, Role::RadioButton, "Resolution: 1920×1080");
        keypress(cx, "home");
        in_view(cx, Role::RadioButton, "Resolution: 2560×1440");
        if width < 213. {
            click_control(cx, Role::RadioButton, "Resolution: 2560×1440");
        } else {
            keypress(cx, "enter");
        }
        in_view(cx, Role::Button, "Revert");
        let legend = cx.debug_bounds("Mode confirmation").unwrap();
        let viewport = scroll.bounds();
        assert!(
            legend.top() >= viewport.top() && legend.bottom() <= viewport.bottom(),
            "countdown at {width}×{height}: {legend:?} in {viewport:?}"
        );
        visible(cx, Role::Button, "Keep");
        visible(cx, Role::Status, "Keep mode?");
        keypress(cx, "shift-tab");
        in_view(cx, Role::Button, "Keep");
        keypress(cx, "tab");
        in_view(cx, Role::Button, "Revert");
        keypress(cx, "space");
        in_view(cx, Role::Button, "Resolution: 1920×1080");
    }
    visible(cx, Role::Button, "Refresh");
}

#[gpui::test]
fn a_single_mode_can_be_chosen_when_the_current_resolution_is_missing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    outputs[0].width = 0;
    outputs[0].height = 0;
    outputs[0].refresh = 0;
    outputs[0].modes.truncate(1);
    let monitors = Arc::new(Monitors::new(outputs));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    change_scale(cx, "200%");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Resolution: 0×0");
    keypress(cx, "space");
    let mode = "Resolution: 1920×1080";
    focused(cx, Role::RadioButton, mode);
    keypress(cx, "enter");
    assert_eq!(monitors.fetch_outputs().unwrap()[0].width, 1920);
    visible(cx, Role::Button, "Keep");
    click_control(cx, Role::Button, "Keep");
    visible(cx, Role::Group, mode);
    visible(cx, Role::Group, "Refresh rate: 60 Hz");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Refresh rate: 60 Hz")
            .is_none()
    );
    focused(cx, Role::Button, "Refresh");
}

#[gpui::test]
fn fractional_scale_keeps_adjacent_displays_checked_without_moving_them(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs[0].width = 2560;
    outputs[0].height = 1440;
    outputs[0].scale = 180;
    outputs[1].x = 1707;
    let monitors = Arc::new(Monitors::new(outputs.clone()));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    click_control(cx, Role::RadioButton, "Display Side Display · HDMI-A-1");
    let right = "Position: Right of DP-1";
    visible(cx, Role::Button, right);
    click_control(cx, Role::Button, right);
    focused(cx, Role::RadioButton, right);
    assert_eq!(
        assert_window_tree(cx).find(Role::RadioButton, right).unwrap().toggled,
        Some(Toggled::True)
    );
    keypress(cx, "enter");
    visible(cx, Role::Button, "Refresh");
    assert_eq!(monitors.fetch_outputs().unwrap()[1].x, 1707);
}

#[gpui::test]
fn disconnecting_the_leftmost_screen_keeps_the_other_two_adjacent(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    let mut third = outputs[1].clone();
    third.name = "DP-2".into();
    third.identity = "Right Display".into();
    third.x = 3840;
    outputs.push(third);
    let monitors = Arc::new(Monitors::new(outputs));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    visible(cx, Role::RadioButton, "Display Dell U2723QE · DP-1");
    monitors.0.lock().unwrap().remove(0);
    keypress(cx, "f5");
    for (screen, position) in [
        ("Display Right Display · DP-2", "Position: Right of HDMI-A-1"),
        ("Display Side Display · HDMI-A-1", "Position: Left of DP-2"),
    ] {
        click_control(cx, Role::RadioButton, screen);
        visible(cx, Role::Button, position);
        click_control(cx, Role::Button, position);
        focused(cx, Role::RadioButton, position);
        assert_eq!(
            assert_window_tree(cx)
                .find(Role::RadioButton, position)
                .unwrap()
                .toggled,
            Some(Toggled::True)
        );
        keypress(cx, "enter");
        visible(cx, Role::Button, "Refresh");
        cx.read(|cx| {
            let data = view.read(cx).pages.displays.state.async_state.value().unwrap();
            assert_eq!((data.outputs[0].x, data.outputs[1].x), (1920, 3840));
        });
    }
}

#[gpui::test]
fn selecting_the_current_preset_sends_a_scale_request_and_focusing_the_readout_does_not(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    assert_scale(cx, 100);
    click_control(cx, Role::SpinButton, "Scale");
    let status = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).pages.displays.state.footer_status());
    assert_eq!(status(cx), "Display settings up to date");
    change_scale(cx, "100%");
    assert_eq!(status(cx), "Display scale updated.");
    assert_scale(cx, 100);
}

#[gpui::test]
fn external_scale_changes_refresh_on_reentry_and_reselecting_stale_scale_applies_to_fulcrum(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let monitors = Arc::new(Monitors::new(backends.fulcrum.fetch_outputs().unwrap()));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    assert_scale(cx, 100);

    monitors.0.lock().unwrap()[0].scale = 150;
    monitors.0.lock().unwrap()[1].x = crate::displays::logical_size(1920, 1080, 150).0;
    click_control(cx, Role::Tab, "About");
    click_control(cx, Role::Tab, "Displays");
    assert_scale(cx, 125);

    monitors.0.lock().unwrap()[0].scale = 168;
    monitors.0.lock().unwrap()[1].x = crate::displays::logical_size(1920, 1080, 168).0;
    click_control(cx, Role::SpinButton, "Scale");
    assert_eq!(monitors.fetch_outputs().unwrap()[0].scale, 168);
    change_scale(cx, "125%");
    assert_eq!(monitors.fetch_outputs().unwrap()[0].scale, 150);
    assert_scale(cx, 125);

    monitors.0.lock().unwrap()[0].scale = 240;
    monitors.0.lock().unwrap()[1].x = crate::displays::logical_size(1920, 1080, 240).0;
    click_control(cx, Role::RadioButton, "Display Side Display · HDMI-A-1");
    click_control(cx, Role::Button, "Position: Right of DP-1");
    click_control(cx, Role::RadioButton, "Position: Below DP-1");
    let live = monitors.fetch_outputs().unwrap();
    assert_eq!((live[1].x, live[1].y), (0, 540));
}

#[gpui::test]
fn mode_rollback_survives_reread_failure_in_flight_page_leave_and_rejected_revert(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FlakyModes {
        monitors: Monitors,
        fail_next_reread: AtomicBool,
        reject_revert: AtomicBool,
        saw_slower_applied: AtomicBool,
    }

    impl FulcrumControl for FlakyModes {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            let outputs = self.monitors.0.lock().unwrap();
            if outputs[0].refresh == 59_940 && self.fail_next_reread.swap(false, Ordering::SeqCst) {
                return Err(DisplayError::Failed("Reread unavailable".into()));
            }
            Ok(outputs.clone())
        }

        fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
            self.monitors.apply_outputs(live, drafts)
        }

        fn trial_output(&self, name: &str, mode: DisplayMode) -> Result<(OutputTrial, Duration), DisplayError> {
            assert_eq!(mode.refresh, 59_940);
            self.saw_slower_applied.store(true, Ordering::SeqCst);
            self.monitors.trial_output(name, mode)
        }

        fn decide_output(&self, trial: &OutputTrial, decision: OutputDecision) -> Result<(), DisplayError> {
            if self.reject_revert.load(Ordering::SeqCst) && decision == OutputDecision::Revert {
                return Err(DisplayError::Failed("Revert refused".into()));
            }
            self.monitors.decide_output(trial, decision)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    outputs[0].modes.push(DisplayMode {
        width: 1920,
        height: 1080,
        refresh: 59_940,
    });
    let flaky = Arc::new(FlakyModes {
        monitors: Monitors::new(outputs),
        fail_next_reread: AtomicBool::new(false),
        reject_revert: AtomicBool::new(false),
        saw_slower_applied: AtomicBool::new(false),
    });
    backends.fulcrum = flaky.clone();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");

    let initial = "Refresh rate: 60 Hz";
    let slower = "Refresh rate: 59.94 Hz";

    click_control(cx, Role::Button, initial);
    flaky.fail_next_reread.store(true, Ordering::SeqCst);
    click_control(cx, Role::RadioButton, slower);
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 59_940);
    visible(cx, Role::Button, "Keep");
    focused(cx, Role::Button, "Revert");
    cx.read(|cx| {
        assert_eq!(
            view.read(cx).pages.displays.state.async_state.error(),
            Some("Reread unavailable")
        );
    });
    cx.executor().advance_clock(std::time::Duration::from_secs(16));
    cx.run_until_parked();
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 60_000);
    assert!(assert_window_tree(cx).find(Role::Button, "Keep").is_none());

    click_control(cx, Role::Button, initial);
    click_control(cx, Role::RadioButton, slower);
    flaky.reject_revert.store(true, Ordering::SeqCst);
    keypress(cx, "enter");
    focused(cx, Role::Button, "Revert");
    assert!(assert_window_tree(cx).find(Role::Button, "Keep").unwrap().disabled);
    flaky.reject_revert.store(false, Ordering::SeqCst);
    cx.executor().advance_clock(Duration::from_secs(16));
    cx.run_until_parked();
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 60_000);
    assert!(assert_window_tree(cx).find(Role::Button, "Revert").is_none());

    click_control(cx, Role::Button, initial);
    flaky.reject_revert.store(true, Ordering::SeqCst);
    click_control(cx, Role::RadioButton, slower);
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 59_940);
    click_control(cx, Role::Button, "Revert");
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 59_940);
    visible(cx, Role::Button, "Revert");
    let closed_on_failed_revert =
        cx.update(|window, cx| view.update(cx, |this, cx| this.request_window_close(window, cx)));
    assert!(!closed_on_failed_revert);
    cx.run_until_parked();
    visible(cx, Role::Button, "Revert");
    flaky.reject_revert.store(false, Ordering::SeqCst);
    let closed_after_revert = cx.update(|window, cx| view.update(cx, |this, cx| this.request_window_close(window, cx)));
    assert!(closed_after_revert);
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 60_000);
    keypress(cx, "f5");

    flaky.saw_slower_applied.store(false, Ordering::SeqCst);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.pages.displays.apply_mode(
                0,
                DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh: 59_940,
                },
                cx,
            );
            assert!(this.pages.displays.state.async_state.busy);
            assert!(!flaky.saw_slower_applied.load(Ordering::SeqCst));
            this.select_page(crate::pages::PageId::About, window, cx);
            this.select_page(crate::pages::PageId::Displays, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(flaky.saw_slower_applied.load(Ordering::SeqCst));
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 60_000);
    assert!(assert_window_tree(cx).find(Role::Button, "Keep").is_none());

    click_control(cx, Role::Tab, "Appearance");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    click_control(cx, Role::Tab, "Displays");
    flaky.reject_revert.store(true, Ordering::SeqCst);
    click_control(cx, Role::Button, initial);
    click_control(cx, Role::RadioButton, slower);
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 59_940);
    let prompted = cx.update(|window, cx| view.update(cx, |this, cx| this.request_window_close(window, cx)));
    assert!(!prompted);
    cx.run_until_parked();
    visible(cx, Role::Button, "Discard & close");
    click_control(cx, Role::Button, "Discard & close");
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 59_940);
    visible(cx, Role::Button, "Revert");
    focused(cx, Role::Button, "Revert");
    flaky.reject_revert.store(false, Ordering::SeqCst);
    let prompted_again = cx.update(|window, cx| view.update(cx, |this, cx| this.request_window_close(window, cx)));
    assert!(!prompted_again);
    cx.run_until_parked();
    let discarded = cx.update(|window, cx| view.update(cx, |this, cx| this.discard_and_close(window, cx)));
    assert!(discarded);
    assert_eq!(flaky.monitors.0.lock().unwrap()[0].refresh, 60_000);
}
