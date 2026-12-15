use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::displays::{DisplayError, PartialApply};
use crate::fulcrum::FulcrumControl;
use crowbar_actions::displays::{DisplayMode, OutputDraft, OutputInfo};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled, VisualTestContext};
use std::sync::{Arc, Mutex};

struct Monitors(Mutex<Vec<OutputInfo>>);

impl FulcrumControl for Monitors {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        Ok(self.0.lock().unwrap().clone())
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
        for (output, draft) in outputs.iter_mut().zip(drafts) {
            if !draft.matches_output(output) {
                applied.push(output.name.clone());
                output.width = draft.width;
                output.height = draft.height;
                output.refresh = draft.refresh;
                output.scale = draft.scale;
                output.x = draft.x;
                output.y = draft.y;
            }
        }
        Ok(applied)
    }
}

pub(super) fn change_scale(cx: &mut VisualTestContext, next: &str) {
    click_control(cx, Role::Button, "Scale: 100%");
    click_control(cx, Role::RadioButton, &format!("Scale: {next}"));
}

#[gpui::test]
fn a_single_display_shows_the_mode_and_scale_without_an_arrangement(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    outputs[0].modes.push(DisplayMode {
        width: 1920,
        height: 1080,
        refresh: 59_940,
    });
    let monitors = Arc::new(Monitors(Mutex::new(outputs)));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    let tree = assert_window_tree(cx);
    assert!(!tree.controls.iter().any(|c| c.role == Role::RadioButton));
    assert!(tree.find(Role::Button, "Display: 1 · DP-1").is_none());
    assert!(tree.find(Role::Button, "Scale: 100%").is_some());
    let mode = "Resolution: 1920×1080 · 60 Hz";
    assert!(tree.find(Role::Button, mode).is_some());
    resize(cx, 213., 133.);
    visible(cx, Role::Group, "DP-1, 100%, 1920×1080 · 60 Hz");
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Scale: 100%");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Scale: 100%");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "Scale: 300%");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Scale: 100%");
    keypress(cx, "tab");
    focused(cx, Role::Button, mode);
    keypress(cx, "space");
    focused(cx, Role::RadioButton, mode);
    keypress(cx, "down");
    let slower = "Resolution: 1920×1080 · 59.94 Hz";
    focused(cx, Role::RadioButton, slower);
    assert_eq!(
        assert_window_tree(cx).find(Role::RadioButton, mode).unwrap().toggled,
        Some(Toggled::True)
    );
    keypress(cx, "enter");
    focused(cx, Role::Button, slower);
    assert_eq!(
        summary_description(cx, "DP-1, 100%, 1920×1080 · 59.94 Hz").as_deref(),
        Some("Pending changes. Active · 60 Hz")
    );
    visible(cx, Role::Status, "Not applied");
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 60_000);
    keypress(cx, "f5");
    focused(cx, Role::Button, slower);
    click_control(cx, Role::Button, "Apply changes");
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_940);
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "home");
    visible(cx, Role::Group, "DP-1, 100%, 1920×1080 · 59.94 Hz");
}

#[gpui::test]
fn switch_displays_and_place_them_with_keys_or_the_map(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Display: 1 · DP-1").is_some());
    assert!(tree.find(Role::Button, "Position: Left of HDMI-A-1").is_some());
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Display: 1 · DP-1");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Display: 1 · DP-1");
    keypress(cx, "down");
    focused(cx, Role::RadioButton, "Display: 2 · HDMI-A-1");
    keypress(cx, "space");
    focused(cx, Role::Button, "Display: 2 · HDMI-A-1");
    assert!(assert_window_tree(cx).find(Role::Button, "Refresh").is_some());
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Resolution: 1920×1080 · 60 Hz")
            .is_some()
    );
    keypress(cx, "tab");
    focused(cx, Role::Button, "Scale: 100%");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Position: Right of DP-1");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Position: Right of DP-1");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "Position: Below DP-1");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Position: Below DP-1");
    cx.read(|cx| {
        let data = view.read(cx).pages.displays.state.async_state.value().unwrap();
        assert_eq!((data.drafts[1].x, data.drafts[1].y), (0, 1080));
        assert_eq!((data.outputs[1].x, data.outputs[1].y), (1920, 0));
    });
    resize(cx, 980., 720.);
    keypress(cx, "home");
    click_control(cx, Role::RadioButton, "Display DP-1");
    assert!(assert_window_tree(cx).find(Role::Button, "Display: 1 · DP-1").is_some());
    click_control(cx, Role::Button, "Position: Above HDMI-A-1");
    click_control(cx, Role::RadioButton, "Position: Right of HDMI-A-1");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Position: Right of HDMI-A-1")
            .is_some()
    );
    click_control(cx, Role::Button, "Undo");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Position: Left of HDMI-A-1")
            .is_some()
    );
    visible(cx, Role::Button, "Refresh");
}

#[gpui::test]
fn undo_while_browsing_scale_closes_the_list_and_keeps_the_active_value(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    assert!(assert_window_tree(cx).find(Role::Button, "Scale: 100%").is_some());
    change_scale(cx, "150%");
    focused(cx, Role::Button, "Scale: 150%");
    keypress(cx, "space");
    focused(cx, Role::RadioButton, "Scale: 150%");
    keypress(cx, "end");
    keypress(cx, "ctrl-z");
    focused(cx, Role::Button, "Scale: 100%");
    assert!(assert_window_tree(cx).find(Role::RadioButton, "Scale: 300%").is_none());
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
    let monitors = Arc::new(Monitors(Mutex::new(outputs)));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    let current = "Resolution: 1920×1080 · 59.951 Hz";
    let other = "Resolution: 1920×1080 · 59.949 Hz";
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, current).is_some());
    click_control(cx, Role::Button, current);
    focused(cx, Role::RadioButton, current);
    click_control(cx, Role::RadioButton, other);
    focused(cx, Role::Button, other);
    assert_eq!(monitors.fetch_outputs().unwrap()[0].refresh, 59_951);
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, other);
    keypress(cx, "home");
    focused(cx, Role::RadioButton, current);
    keypress(cx, "space");
    focused(cx, Role::Button, current);
    visible(cx, Role::Button, "Refresh");
}

#[test]
fn the_display_summary_and_focused_rows_fit_above_the_footer() {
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
    backends.fulcrum = Arc::new(Monitors(Mutex::new(outputs)));
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for width in [209., 213., 284., 356., 456., 640., 704., 980.] {
        resize(cx, width, if width < 704. { 133. } else { 480. });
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
            "Position",
        ] {
            let bounds = cx.debug_bounds(name).unwrap();
            assert!(
                bounds.left() >= viewport.left() && bounds.right() <= viewport.right() - gpui::px(16.),
                "{name} at {width}: {bounds:?} in {viewport:?}"
            );
        }
    }
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    for name in ["Display", "Scale", "Resolution", "Position"] {
        keypress(cx, "tab");
        let bounds = cx.debug_bounds(name).unwrap();
        let viewport = scroll.bounds();
        assert!(
            bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
            "{name}: {bounds:?} in {viewport:?}"
        );
    }
}

pub(super) fn summary_description(cx: &mut VisualTestContext, name: &str) -> Option<String> {
    let id = assert_window_tree(cx).find(Role::Group, name).unwrap().id;
    let tree = crowbar_ui::capture_window_tree(cx).unwrap();
    let (_, node) = tree.nodes.iter().find(|(node, _)| *node == id).unwrap();
    node.description().map(str::to_owned)
}

#[test]
fn a_scale_draft_shows_only_the_active_scale_above_the_footer() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    outputs[0].name = "Virtual-1".into();
    outputs[0].scale = 360;
    backends.fulcrum = Arc::new(Monitors(Mutex::new(outputs)));
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    click_control(cx, Role::Button, "Scale: 300%");
    keypress(cx, "up");
    keypress(cx, "enter");
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    let title = "Virtual-1, 275%, 1920×1080 · 60 Hz";
    for width in [209., 213., 356.] {
        resize(cx, width, 133.);
        keypress(cx, "home");
        let tree = assert_window_tree(cx);
        let bounds = tree.find(Role::Group, title).unwrap().bounds.unwrap();
        let viewport = scroll.bounds();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(
            bounds.y0 >= f64::from(f32::from(viewport.top())) * scale
                && bounds.y1 <= f64::from(f32::from(viewport.bottom())) * scale,
            "draft summary at {width}: {bounds:?} in {viewport:?}"
        );
        assert_eq!(
            summary_description(cx, title).as_deref(),
            Some("Pending changes. Active · 300%")
        );
        let comparison = cx.debug_bounds("Display comparison").unwrap();
        assert!(
            comparison.bottom() <= viewport.bottom(),
            "{comparison:?} in {viewport:?}"
        );
        visible(cx, Role::Status, "Not applied");
    }
    keypress(cx, "ctrl-z");
    keypress(cx, "home");
    assert_eq!(summary_description(cx, "Virtual-1, 300%, 1920×1080 · 60 Hz"), None);
}

#[gpui::test]
fn the_display_list_identifies_numbered_screens_with_pending_edits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    change_scale(cx, "150%");
    click_control(cx, Role::RadioButton, "Display HDMI-A-1");
    let second = "Display: 2 · HDMI-A-1";
    focused(cx, Role::Button, second);
    keypress(cx, "space");
    focused(cx, Role::RadioButton, second);
    keypress(cx, "up");
    focused(cx, Role::RadioButton, "Display: 1 · DP-1 · Pending");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Display: 1 · DP-1");
    visible(cx, Role::Button, "Scale: 150%");
    keypress(cx, "ctrl-z");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Display: 1 · DP-1");
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Display: 1 · DP-1 · Pending")
            .is_none()
    );
}

#[gpui::test]
fn apply_while_browsing_ignores_the_highlight_and_refresh_closes_a_vanished_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let monitors = Arc::new(Monitors(Mutex::new(backends.fulcrum.fetch_outputs().unwrap())));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    change_scale(cx, "150%");
    let current = "Resolution: 1920×1080 · 60 Hz";
    click_control(cx, Role::Button, current);
    keypress(cx, "home");
    focused(cx, Role::RadioButton, "Resolution: 2560×1440 · 60 Hz");
    keypress(cx, "ctrl-s");
    focused(cx, Role::Button, current);
    let live = monitors.fetch_outputs().unwrap();
    assert_eq!((live[0].scale, live[0].width, live[0].height), (180, 1920, 1080));
    visible(cx, Role::Button, "Refresh");
    keypress(cx, "space");
    focused(cx, Role::RadioButton, current);
    monitors.0.lock().unwrap().remove(0);
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    let tree = assert_window_tree(cx);
    assert!(tree.controls.iter().all(|c| c.role != Role::RadioButton));
    assert!(tree.find(Role::Group, current).is_some());
    visible(cx, Role::Group, "HDMI-A-1, 100%, 1920×1080 · 60 Hz");
}

#[test]
fn the_active_mode_and_rate_fit_with_the_draft_in_a_short_window() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    outputs[0].name = "Virtual-1".into();
    outputs[0].width = 3840;
    outputs[0].height = 2160;
    outputs[0].refresh = 119_880;
    backends.fulcrum = Arc::new(Monitors(Mutex::new(outputs)));
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    click_control(cx, Role::Button, "Resolution: 3840×2160 · 119.88 Hz");
    keypress(cx, "end");
    keypress(cx, "enter");
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (scale, previous) in [
        ("100%", "Active settings\n3840×2160 · 119.88 Hz"),
        ("150%", "Active · 100%\n3840×2160 · 119.88 Hz"),
    ] {
        if scale == "150%" {
            resize(cx, 980., 720.);
            change_scale(cx, scale);
        }
        resize(cx, 209., 129.);
        keypress(cx, "home");
        let summary = format!("Virtual-1, {scale}, 1920×1080 · 60 Hz");
        assert_eq!(
            summary_description(cx, &summary),
            Some(format!("Pending changes. {previous}"))
        );
        let comparison = cx.debug_bounds("Display comparison").unwrap();
        let area = scroll.bounds();
        assert!(
            comparison.bottom() <= area.bottom(),
            "{scale}: {comparison:?} in {area:?}"
        );
        visible(cx, Role::Status, "Not applied");
    }
}

#[gpui::test]
fn the_remaining_display_shows_its_pending_position_after_a_disconnect(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let monitors = Arc::new(Monitors(Mutex::new(backends.fulcrum.fetch_outputs().unwrap())));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    click_control(cx, Role::RadioButton, "Display HDMI-A-1");
    click_control(cx, Role::Button, "Position: Right of DP-1");
    click_control(cx, Role::RadioButton, "Position: Below DP-1");
    click_control(cx, Role::RadioButton, "Display DP-1");
    change_scale(cx, "150%");
    monitors.0.lock().unwrap().remove(0);
    click_control(cx, Role::Button, "Apply changes");
    let title = "HDMI-A-1, 100%, 1920×1080 · 60 Hz";
    let coordinates = "Side Display · Logical size 1920×1080 · Position (0, 1080)";
    for (width, height) in [(980., 720.), (213., 133.)] {
        resize(cx, width, height);
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Button, "Apply changes").is_some());
        keypress(cx, "end");
        visible(cx, Role::Group, coordinates);
        assert_eq!(
            summary_description(cx, title).as_deref(),
            Some("Pending changes. Active · Position (1920, 0)")
        );
    }
    keypress(cx, "ctrl-z");
    assert_eq!(summary_description(cx, title), None);
    assert!(assert_window_tree(cx).find(Role::Group, coordinates).is_none());
    visible(cx, Role::Button, "Refresh");
    let remaining = monitors.fetch_outputs().unwrap();
    assert_eq!((remaining[0].x, remaining[0].y), (1920, 0));
}

#[gpui::test]
fn an_acknowledged_scale_is_unverified_until_a_successful_read(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct MissedRead {
        monitors: Monitors,
        skip: AtomicBool,
    }

    impl FulcrumControl for MissedRead {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            if self.skip.swap(false, Ordering::SeqCst) {
                return Err(DisplayError::Failed("No reply".into()));
            }
            self.monitors.fetch_outputs()
        }

        fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
            let applied = self.monitors.apply_outputs(live, drafts)?;
            self.skip.store(true, Ordering::SeqCst);
            Ok(applied)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let mut outputs = backends.fulcrum.fetch_outputs().unwrap();
    outputs.truncate(1);
    backends.fulcrum = Arc::new(MissedRead {
        monitors: Monitors(Mutex::new(outputs)),
        skip: AtomicBool::new(false),
    });
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    change_scale(cx, "150%");
    click_control(cx, Role::Button, "Apply changes");
    visible(cx, Role::Status, "No reply");
    let draft = "DP-1, 125%, 1920×1080 · 60 Hz";
    for kind in ["Unverified", "Active"] {
        click_control(cx, Role::Button, "Scale: 150%");
        click_control(cx, Role::RadioButton, "Scale: 125%");
        assert_eq!(
            summary_description(cx, draft),
            Some(format!("Pending changes. {kind} · 150%"))
        );
        keypress(cx, "ctrl-z");
        keypress(cx, "f5");
        visible(cx, Role::Button, "Scale: 150%");
        assert!(assert_window_tree(cx).find(Role::Status, "No reply").is_none());
    }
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
    backends.fulcrum = Arc::new(Monitors(Mutex::new(outputs)));
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    click_control(cx, Role::Button, "Scale: 100%");
    keypress(cx, "escape");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Resolution: 0×0 · Default");
    keypress(cx, "space");
    let mode = "Resolution: 1920×1080 · 60 Hz";
    focused(cx, Role::RadioButton, mode);
    keypress(cx, "enter");
    visible(cx, Role::Group, mode);
    focused(cx, Role::Button, "Undo");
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
    backends.fulcrum = Arc::new(Monitors(Mutex::new(outputs.clone())));
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    click_control(cx, Role::RadioButton, "Display HDMI-A-1");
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
    click_control(cx, Role::Button, right);
    click_control(cx, Role::RadioButton, "Position: Below DP-1");
    visible(cx, Role::Button, "Apply changes");
    click_control(cx, Role::Button, "Position: Below DP-1");
    click_control(cx, Role::RadioButton, right);
    visible(cx, Role::Button, "Refresh");
    cx.read(|cx| {
        let state = &view.read(cx).pages.displays.state;
        assert!(!state.dirty());
        assert_eq!(
            state.async_state.value().unwrap().drafts[1],
            OutputDraft::from_output(&outputs[1])
        );
    });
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
    let monitors = Arc::new(Monitors(Mutex::new(outputs)));
    backends.fulcrum = monitors.clone();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    visible(cx, Role::RadioButton, "Display DP-1");
    monitors.0.lock().unwrap().remove(0);
    keypress(cx, "f5");
    for (screen, position) in [
        ("Display DP-2", "Position: Right of HDMI-A-1"),
        ("Display HDMI-A-1", "Position: Left of DP-2"),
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
            let state = &view.read(cx).pages.displays.state;
            assert!(!state.dirty());
            let data = state.async_state.value().unwrap();
            assert_eq!((data.drafts[0].x, data.drafts[1].x), (1920, 3840));
        });
    }
}
