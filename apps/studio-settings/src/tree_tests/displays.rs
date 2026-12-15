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
        assert_eq!(outputs.as_slice(), live);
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
    assert!(tree.find(Role::Button, "Display: DP-1").is_none());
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
    assert!(tree.find(Role::Button, "Display: DP-1").is_some());
    assert!(tree.find(Role::Button, "Position: Left of HDMI-A-1").is_some());
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Display: DP-1");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Display: DP-1");
    keypress(cx, "down");
    focused(cx, Role::RadioButton, "Display: HDMI-A-1");
    keypress(cx, "space");
    focused(cx, Role::Button, "Display: HDMI-A-1");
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
    assert!(assert_window_tree(cx).find(Role::Button, "Display: DP-1").is_some());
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
