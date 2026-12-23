use super::compact::{focused, resize, visible, wheel};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::sound::AudioBackend;
use crowbar_actions::ActionError;
use crowbar_actions::sound::{self, AudioEndpoint, SoundSetArgs, SoundSnapshot};
use crowbar_ui::assert_window_tree;
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, Role, TestAppContext, Toggled, VisualTestContext, point, px,
};
use std::sync::{Arc, Mutex, mpsc::Sender};

#[derive(Clone, Debug, PartialEq)]
enum Change {
    Volume(u32, u32),
    Mute(u32, bool),
    Default(u32),
}

struct Devices {
    snapshot: Mutex<SoundSnapshot>,
    changes: Mutex<Vec<Change>>,
    failure: Mutex<Option<ActionError>>,
    read_failure: Mutex<Option<ActionError>>,
    late: Mutex<Option<SoundSnapshot>>,
}

impl Devices {
    fn record(&self, change: Change) -> Result<(), ActionError> {
        self.changes.lock().unwrap().push(change);
        if let Some(error) = self.failure.lock().unwrap().take() {
            return Err(error);
        }
        Ok(())
    }

    fn update(&self, id: u32, update: impl FnOnce(&mut AudioEndpoint)) {
        let mut state = self.snapshot.lock().unwrap();
        let SoundSnapshot { outputs, inputs } = &mut *state;
        update(outputs.iter_mut().chain(inputs).find(|ep| ep.id == id).unwrap());
    }

    fn sync(&self, view: &Entity<Settings>, cx: &mut VisualTestContext) {
        let snapshot = self.fetch().unwrap();
        view.update(cx, |settings, cx| settings.sync_sound(snapshot, cx));
        cx.run_until_parked();
    }

    fn changes(&self) -> Vec<Change> {
        self.changes.lock().unwrap().clone()
    }
}

impl AudioBackend for Devices {
    fn fetch(&self) -> Result<SoundSnapshot, ActionError> {
        if let Some(error) = self.read_failure.lock().unwrap().take() {
            return Err(error);
        }
        Ok(self.snapshot.lock().unwrap().clone())
    }

    fn set(&self, args: &SoundSetArgs) -> Result<SoundSnapshot, ActionError> {
        if let Some(late) = self.late.lock().unwrap().take() {
            return Ok(late);
        }
        sound::set_with(
            args,
            || self.fetch(),
            |id, change| {
                match change {
                    sound::Change::Default {} => {
                        self.record(Change::Default(id))?;
                        let mut snapshot = self.snapshot.lock().unwrap();
                        let endpoints = match args.target.kind {
                            sound::EndpointKind::Output => &mut snapshot.outputs,
                            sound::EndpointKind::Input => &mut snapshot.inputs,
                        };
                        for device in endpoints {
                            device.is_default = device.id == id;
                        }
                    }
                    sound::Change::Volume { percent } => {
                        self.record(Change::Volume(id, percent))?;
                        self.update(id, |ep| ep.volume_percent = percent);
                    }
                    sound::Change::Mute { muted } => {
                        self.record(Change::Mute(id, muted))?;
                        self.update(id, |ep| ep.muted = muted);
                    }
                }
                Ok(())
            },
        )
    }

    fn spawn_watcher(&self, _: Sender<SoundSnapshot>) {}
}

fn open<'a>(
    app: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
) -> (Arc<Devices>, Entity<Settings>, &'a mut VisualTestContext) {
    open_with(app, dir, None)
}

fn open_with<'a>(
    app: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
    read_failure: Option<ActionError>,
) -> (Arc<Devices>, Entity<Settings>, &'a mut VisualTestContext) {
    let (paths, mut backends) = fake_backends(dir);
    let devices = Arc::new(Devices {
        snapshot: Mutex::new(backends.audio.fetch().unwrap()),
        changes: Mutex::default(),
        failure: Mutex::default(),
        read_failure: Mutex::new(read_failure),
        late: Mutex::default(),
    });
    backends.audio = devices.clone();
    app.update(crate::bind_settings_keys);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Sound");
    (devices, view, cx)
}

fn volume(cx: &mut VisualTestContext, device: &str) -> f64 {
    assert_window_tree(cx)
        .find(Role::Slider, &format!("{device} volume"))
        .unwrap()
        .numeric_value
        .unwrap()
}

fn at(cx: &mut VisualTestContext, role: Role, name: &str, fraction: f32) -> Point<Pixels> {
    let bounds = assert_window_tree(cx).find(role, name).unwrap().bounds.unwrap();
    let scale = cx.update(|w, _| w.scale_factor());
    point(
        px((bounds.x0 as f32 + bounds.width() as f32 * fraction) / scale),
        px(f64::midpoint(bounds.y0, bounds.y1) as f32 / scale),
    )
}

fn press(cx: &mut VisualTestContext, pos: Point<Pixels>) {
    cx.simulate_mouse_move(pos, None, Modifiers::none());
    cx.simulate_mouse_down(pos, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn release(cx: &mut VisualTestContext, pos: Point<Pixels>) {
    cx.simulate_mouse_up(pos, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn the_first_output_is_ready_at_high_scale_and_the_keyboard_can_operate_every_control(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, _, cx) = open(cx, &dir);
    resize(cx, 213., 133.);
    visible(cx, Role::Group, "Default output: Speakers");
    visible(cx, Role::Slider, "Speakers volume");
    visible(cx, Role::Switch, "Mute Speakers");
    visible(cx, Role::Status, "Changes are live");
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Slider, "Speakers volume");
    for (key, expected) in [
        ("left", 70),
        ("up", 75),
        ("home", 0),
        ("end", 100),
        ("right", 100),
        ("down", 95),
    ] {
        keypress(cx, key);
        assert_eq!(volume(cx, "Speakers"), f64::from(expected));
        focused(cx, Role::Slider, "Speakers volume");
    }
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Mute Speakers");
    keypress(cx, "space");
    assert_eq!(
        assert_window_tree(cx)
            .find(Role::Switch, "Mute Speakers")
            .unwrap()
            .toggled,
        Some(Toggled::True)
    );
    keypress(cx, "tab");
    focused(cx, Role::Slider, "HDMI Output volume");
    keypress(cx, "right");
    assert_eq!(volume(cx, "HDMI Output"), 125.);
    keypress(cx, "left");
    assert_eq!(volume(cx, "HDMI Output"), 120.);
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Mute HDMI Output");
    keypress(cx, "enter");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Set HDMI Output as default");
    keypress(cx, "space");
    focused(cx, Role::Slider, "HDMI Output volume");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Set HDMI Output as default")
            .is_none()
    );
    assert_eq!(
        devices.changes(),
        vec![
            Change::Volume(1, 70),
            Change::Volume(1, 75),
            Change::Volume(1, 0),
            Change::Volume(1, 100),
            Change::Volume(1, 95),
            Change::Mute(1, true),
            Change::Volume(2, 120),
            Change::Mute(2, false),
            Change::Default(2),
        ]
    );
}

#[gpui::test]
fn a_volume_drag_previews_the_level_and_commits_once_on_release(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, _, cx) = open(cx, &dir);
    let slider = "Speakers volume";
    let halfway = at(cx, Role::Slider, slider, 0.5);
    let beyond = at(cx, Role::Slider, slider, 1.04);
    press(cx, halfway);
    focused(cx, Role::Slider, slider);
    assert_eq!(volume(cx, "Speakers"), 50.);
    cx.simulate_mouse_move(beyond, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(volume(cx, "Speakers"), 100.);
    assert!(devices.changes().is_empty());
    release(cx, beyond);
    assert_eq!(devices.changes(), vec![Change::Volume(1, 100)]);
    press(cx, halfway);
    keypress(cx, "escape");
    release(cx, halfway);
    assert_eq!(volume(cx, "Speakers"), 100.);
    assert_eq!(devices.changes().len(), 1);
    click_control(cx, Role::Slider, "USB Mic volume");
    click_control(cx, Role::Switch, "Mute USB Mic");
    assert_eq!(volume(cx, "USB Mic"), 50.);
    assert_eq!(
        devices.changes(),
        vec![Change::Volume(1, 100), Change::Volume(3, 50), Change::Mute(3, true)]
    );
}

#[gpui::test]
fn a_replacement_device_cannot_inherit_a_drag_or_a_focused_switch(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    let slider = "Speakers volume";
    let halfway = at(cx, Role::Slider, slider, 0.5);
    press(cx, halfway);
    devices.update(1, |ep| ep.name = "Headphones".into());
    devices.sync(&view, cx);
    release(cx, halfway);
    focused(cx, Role::Button, "Refresh");
    assert_eq!(volume(cx, "Headphones"), 75.);
    assert!(devices.changes().is_empty());
    click_control(cx, Role::Switch, "Mute Headphones");
    focused(cx, Role::Switch, "Mute Headphones");
    devices.snapshot.lock().unwrap().outputs.swap(0, 1);
    devices.sync(&view, cx);
    focused(cx, Role::Switch, "Mute Headphones");
    devices.snapshot.lock().unwrap().outputs.pop();
    devices.sync(&view, cx);
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "space");
    assert_eq!(devices.changes(), vec![Change::Mute(1, true)]);
}

#[gpui::test]
fn a_reused_audio_id_is_checked_before_a_watch_update_arrives(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, _, cx) = open(cx, &dir);
    devices.update(2, |ep| ep.name = "Other output".into());
    click_control(cx, Role::Button, "Set HDMI Output as default");
    assert!(devices.changes().is_empty());
    visible(cx, Role::Status, "Audio devices changed. Choose Refresh and try again.");
    keypress(cx, "f5");
    click_control(cx, Role::Button, "Set Other output as default");
    assert_eq!(devices.changes(), vec![Change::Default(2)]);
    focused(cx, Role::Slider, "Other output volume");
}

#[gpui::test]
fn a_failed_mute_can_be_retried_and_a_watch_update_does_not_discard_the_error(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    *devices.failure.lock().unwrap() = Some(ActionError::io("Could not mute the microphone."));
    click_control(cx, Role::Switch, "Mute USB Mic");
    focused(cx, Role::Switch, "Mute USB Mic");
    devices.update(3, |ep| ep.volume_percent = 35);
    devices.sync(&view, cx);
    visible(cx, Role::Status, "Could not mute the microphone.");
    assert_eq!(volume(cx, "USB Mic"), 35.);
    keypress(cx, "space");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Could not mute the microphone.")
            .is_none()
    );
    assert_eq!(devices.changes(), vec![Change::Mute(3, true), Change::Mute(3, true)]);
}

#[gpui::test]
fn a_change_made_elsewhere_during_the_pages_own_is_not_lost_to_its_late_answer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    click_control(cx, Role::Switch, "Mute USB Mic");
    let mut late = devices.fetch().unwrap();
    late.inputs[0].muted = false;
    devices.update(3, |ep| {
        ep.muted = false;
        ep.volume_percent = 70;
    });
    assert_ne!(late.inputs[0].volume_percent, 70);
    *devices.late.lock().unwrap() = Some(late);
    let changed = devices.fetch().unwrap();
    cx.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("space").unwrap(), cx);
        view.update(cx, |settings, cx| settings.sync_sound(changed, cx));
    });
    cx.run_until_parked();
    assert!(devices.late.lock().unwrap().is_none(), "the page made its change");
    assert_eq!(volume(cx, "USB Mic"), 70.);
}

#[gpui::test]
fn empty_audio_lists_and_scrolling_off_a_slider_leave_no_hidden_actions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Slider, "Speakers volume");
    wheel(cx, -50.);
    keypress(cx, "up");
    assert!(devices.changes().is_empty());
    devices.snapshot.lock().unwrap().outputs.clear();
    devices.sync(&view, cx);
    keypress(cx, "home");
    visible(cx, Role::Slider, "USB Mic volume");
    devices.snapshot.lock().unwrap().inputs.clear();
    devices.sync(&view, cx);
    resize(cx, 980., 720.);
    visible(cx, Role::Status, "No outputs or microphones connected.");
    visible(cx, Role::Button, "Refresh");
    assert!(
        !assert_window_tree(cx)
            .controls
            .iter()
            .any(|node| node.role == Role::Slider || node.role == Role::Switch)
    );
}

#[gpui::test]
fn releasing_a_switch_over_a_replacement_does_not_mute_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    let at_mute = at(cx, Role::Switch, "Mute Speakers", 0.5);
    press(cx, at_mute);
    devices.update(1, |ep| ep.name = "Replacement".into());
    devices.sync(&view, cx);
    release(cx, at_mute);
    assert!(devices.changes().is_empty());
    let replacement = assert_window_tree(cx);
    assert_eq!(
        replacement.find(Role::Switch, "Mute Replacement").unwrap().toggled,
        Some(Toggled::False)
    );
}

#[gpui::test]
fn moving_focus_and_refresh_both_cancel_an_unfinished_drag(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, _, cx) = open(cx, &dir);
    let center = at(cx, Role::Slider, "Speakers volume", 0.5);
    for key in ["tab", "f5", "ctrl-l"] {
        press(cx, center);
        assert_eq!(volume(cx, "Speakers"), 50.);
        keypress(cx, key);
        release(cx, center);
        assert_eq!(volume(cx, "Speakers"), 75.);
        assert!(devices.changes().is_empty());
    }
}

#[gpui::test]
fn a_microphone_can_be_selected_without_changing_the_default_output(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    devices.snapshot.lock().unwrap().inputs.push(AudioEndpoint {
        id: 4,
        name: "Headset mic".into(),
        muted: true,
        is_default: false,
        volume_percent: 45,
    });
    devices.sync(&view, cx);
    click_control(cx, Role::Button, "Set Headset mic as default");
    focused(cx, Role::Slider, "Headset mic volume");
    keypress(cx, "up");
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Mute Headset mic");
    keypress(cx, "space");
    assert_eq!(
        devices.changes(),
        vec![Change::Default(4), Change::Volume(4, 50), Change::Mute(4, false)]
    );
    assert_eq!(
        devices
            .fetch()
            .unwrap()
            .outputs
            .iter()
            .find(|e| e.is_default)
            .unwrap()
            .id,
        1
    );
}

#[test]
fn long_device_names_wrap_and_the_focused_controls_fit_above_refresh() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(&mut app, &dir);
    let name = "StudioMicrophoneWithAnExtendedNameAndNoWordBreaksForTheLayout";
    devices.update(3, |ep| ep.name = name.into());
    devices.sync(&view, cx);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for width in [209., 213., 268., 356., 400., 640., 704., 980.] {
        resize(cx, width, if width < 704. { 129. } else { 480. });
        keypress(cx, "home");
        let area = scroll.bounds();
        if width < 704. {
            super::device_pages::compact_status_fits(cx, "Output: Speakers · 75%");
        }
        let tree = assert_window_tree(cx);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        for (role, control) in [
            (Role::Group, "Default output: Speakers"),
            (Role::Slider, "Speakers volume"),
            (Role::Switch, "Mute Speakers"),
        ] {
            let bounds = tree.find(role, control).unwrap().bounds.unwrap();
            assert!(
                bounds.y0 >= f64::from(f32::from(area.top())) * scale
                    && bounds.y1 <= f64::from(f32::from(area.bottom())) * scale,
                "{control} at {width}: {bounds:?} in {area:?}"
            );
            assert!(
                bounds.x0 >= f64::from(f32::from(area.left())) * scale
                    && bounds.x1 <= f64::from(f32::from(area.right()) - 16.) * scale,
                "{control} at {width}: {bounds:?} in {area:?}"
            );
        }
        keypress(cx, "end");
        let group = format!("Default microphone: {name}");
        let tree = assert_window_tree(cx);
        let bounds = tree.find(Role::Group, &group).unwrap().bounds.unwrap();
        assert!(
            bounds.x1 <= f64::from(f32::from(area.right()) - 16.) * scale,
            "{group} at {width}: {bounds:?} in {area:?}"
        );
        if width < 356. {
            let title = cx.debug_bounds("Default microphone name").unwrap();
            assert!(title.size.height >= px(32.), "{width}: {title:?}");
        }
        visible(cx, Role::Slider, &format!("{name} volume"));
        visible(cx, Role::Switch, &format!("Mute {name}"));
    }
}

#[gpui::test]
fn the_sidebar_reaches_output_volume_and_mute_in_order(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    devices.update(1, |ep| ep.volume_percent = 65);
    devices.sync(&view, cx);
    focused(cx, Role::Tab, "Sound");
    for page in [
        "Bluetooth",
        "Input",
        "Power",
        "Date & Time",
        "Default Apps",
        "About",
        "Storage",
    ] {
        keypress(cx, "tab");
        focused(cx, Role::Tab, page);
    }
    keypress(cx, "tab");
    focused(cx, Role::Slider, "Speakers volume");
    keypress(cx, "left");
    assert_eq!(volume(cx, "Speakers"), 60.);
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Mute Speakers");
    keypress(cx, "space");
    assert_eq!(devices.changes(), vec![Change::Volume(1, 60), Change::Mute(1, true)]);
}

#[gpui::test]
fn a_live_device_update_replaces_the_last_completed_action_in_the_footer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    click_control(cx, Role::Switch, "Mute Speakers");
    let status = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).pages.sound.state.footer_status());
    assert_eq!(status(cx), "Mute state updated.");
    devices.update(1, |ep| {
        ep.muted = false;
        ep.volume_percent = 45;
    });
    devices.sync(&view, cx);
    assert_eq!(status(cx), "Output: Speakers · 45%");
    focused(cx, Role::Switch, "Mute Speakers");
    resize(cx, 213., 133.);
    visible(cx, Role::Status, "Changes are live");
    assert_eq!(devices.changes(), vec![Change::Mute(1, true)]);
}

#[gpui::test]
fn the_focused_output_stays_in_view_when_another_becomes_default(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    resize(cx, 213., 133.);
    click_control(cx, Role::Switch, "Mute Speakers");
    focused(cx, Role::Switch, "Mute Speakers");
    devices.update(1, |ep| ep.is_default = false);
    devices.update(2, |ep| ep.is_default = true);
    devices.sync(&view, cx);
    focused(cx, Role::Switch, "Mute Speakers");
    keypress(cx, "space");
    assert_eq!(devices.changes(), vec![Change::Mute(1, true), Change::Mute(1, false)]);
    keypress(cx, "tab");
    focused(cx, Role::Button, "Set Speakers as default");
    devices.update(1, |ep| ep.is_default = true);
    devices.update(2, |ep| ep.is_default = false);
    devices.sync(&view, cx);
    focused(cx, Role::Slider, "Speakers volume");
}

#[gpui::test]
fn audio_read_errors_offer_a_retry_and_keep_loaded_devices_visible(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let failure = ActionError::io("Could not read the device list.");
    let (devices, _, cx) = open_with(cx, &dir, Some(failure.clone()));
    visible(cx, Role::Status, &failure.message);
    assert!(assert_window_tree(cx).find(Role::Slider, "Speakers volume").is_none());
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    focused(cx, Role::Button, "Back");
    click_control(cx, Role::Button, "Refresh");
    visible(cx, Role::Slider, "Speakers volume");
    visible(cx, Role::Status, "Changes are live");
    *devices.read_failure.lock().unwrap() = Some(failure);
    keypress(cx, "f5");
    visible(cx, Role::Button, "Error details");
    visible(cx, Role::Switch, "Mute Speakers");
    *devices.read_failure.lock().unwrap() = Some(ActionError::unavailable("PipeWire is offline."));
    keypress(cx, "f5");
    visible(cx, Role::Status, "Unavailable");
    assert!(assert_window_tree(cx).find(Role::Slider, "Speakers volume").is_none());
    keypress(cx, "f5");
    visible(cx, Role::Slider, "Speakers volume");
    assert!(devices.changes().is_empty());
}

#[gpui::test]
fn disappearing_audio_controls_during_close_return_to_keep_editing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    click_control(cx, Role::Tab, "Appearance");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    click_control(cx, Role::Tab, "Sound");
    keypress(cx, "ctrl-q");
    focused(cx, Role::Button, "Keep editing");
    click_control(cx, Role::Switch, "Mute Speakers");
    focused(cx, Role::Switch, "Mute Speakers");
    devices.snapshot.lock().unwrap().outputs.remove(0);
    devices.sync(&view, cx);
    focused(cx, Role::Button, "Keep editing");
    keypress(cx, "enter");
    focused(cx, Role::Tab, "Sound");
    assert_eq!(devices.changes(), vec![Change::Mute(1, true)]);
}

#[test]
fn reversing_through_audio_devices_keeps_the_name_with_the_controls() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (_, view, cx) = open(&mut app, &dir);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(209., 129.), (213., 133.), (356., 133.), (640., 178.)] {
        resize(cx, width, height);
        click_control(cx, Role::Button, "Refresh");
        for (role, control, label) in [
            (Role::Switch, "Mute USB Mic", "Default microphone name"),
            (Role::Slider, "USB Mic volume", "Default microphone name"),
            (Role::Button, "Set HDMI Output as default", "Output name"),
            (Role::Switch, "Mute HDMI Output", "Output name"),
            (Role::Slider, "HDMI Output volume", "Output name"),
            (Role::Switch, "Mute Speakers", "Default output name"),
            (Role::Slider, "Speakers volume", "Default output name"),
        ] {
            keypress(cx, "shift-tab");
            focused(cx, role, control);
            let title = cx.debug_bounds(label).unwrap();
            let area = scroll.bounds();
            assert!(
                title.top() >= area.top() && title.bottom() <= area.bottom(),
                "{control} at {width}: {title:?} in {area:?}"
            );
        }
    }
}

fn add_usb_mic(devices: &Devices, view: &Entity<Settings>, cx: &mut VisualTestContext) -> &'static str {
    let name = "USB Conference Microphone with Echo Cancellation";
    devices.snapshot.lock().unwrap().inputs.push(AudioEndpoint {
        id: 4,
        name: name.into(),
        muted: false,
        is_default: false,
        volume_percent: 32,
    });
    devices.sync(view, cx);
    name
}

#[gpui::test]
fn a_clipped_device_name_stays_in_the_footer_while_its_control_has_focus(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    let name = add_usb_mic(&devices, &view, cx);
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, &format!("Set {name} as default"));
    visible(cx, Role::Status, name);
    keypress(cx, "shift-tab");
    focused(cx, Role::Switch, &format!("Mute {name}"));
    visible(cx, Role::Status, name);
    keypress(cx, "shift-tab");
    focused(cx, Role::Slider, &format!("{name} volume"));
    visible(cx, Role::Status, name);
    resize(cx, 213., 395.);
    focused(cx, Role::Slider, &format!("{name} volume"));
    visible(cx, Role::Status, "Changes are live");
    resize(cx, 213., 133.);
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    visible(cx, Role::Status, "Changes are live");
    assert!(devices.changes().is_empty());
}

#[gpui::test]
fn dragging_into_the_sidebar_previews_the_level_that_release_will_set(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, _, cx) = open(cx, &dir);
    let center = at(cx, Role::Slider, "Speakers volume", 0.5);
    press(cx, center);
    let outside = point(px(40.), center.y);
    cx.simulate_mouse_move(outside, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(volume(cx, "Speakers"), 0.);
    assert!(devices.changes().is_empty());
    release(cx, outside);
    assert_eq!(devices.changes(), vec![Change::Volume(1, 0)]);
    focused(cx, Role::Slider, "Speakers volume");
}

#[gpui::test]
fn a_long_name_keeps_volume_mute_and_default_together_when_tabbing_forward(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    let name = add_usb_mic(&devices, &view, cx);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(213., 133.), (209., 129.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-l");
        keypress(cx, "escape");
        keypress(cx, "home");
        for _ in 0..9 {
            keypress(cx, "tab");
        }
        let slider = format!("{name} volume");
        focused(cx, Role::Slider, &slider);
        visible(cx, Role::Status, name);
        let tree = assert_window_tree(cx);
        let area = scroll.bounds();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        for (role, label) in [
            (Role::Slider, slider),
            (Role::Switch, format!("Mute {name}")),
            (Role::Button, format!("Set {name} as default")),
        ] {
            let bounds = tree.find(role, &label).unwrap().bounds.unwrap();
            assert!(
                bounds.y0 >= f64::from(f32::from(area.top())) * scale
                    && bounds.y1 <= f64::from(f32::from(area.bottom())) * scale
                    && bounds.height() >= 24. * scale,
                "{label} at {width}: {bounds:?} in {area:?}"
            );
        }
        let offset = scroll.offset();
        for key in ["tab", "tab", "shift-tab", "shift-tab"] {
            keypress(cx, key);
            assert_eq!(scroll.offset(), offset);
        }
    }
    assert!(devices.changes().is_empty());
}

#[gpui::test]
fn clicking_set_default_keeps_the_device_name_and_level_with_the_slider(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, device) in [(213., "HDMI Output"), (209., "Speakers")] {
        resize(cx, width, 133.);
        keypress(cx, "ctrl-l");
        keypress(cx, "escape");
        for _ in 0..6 {
            keypress(cx, "tab");
        }
        let button = format!("Set {device} as default");
        focused(cx, Role::Button, &button);
        click_control(cx, Role::Button, &button);
        focused(cx, Role::Slider, &format!("{device} volume"));
        let title = cx.debug_bounds("Default output name").unwrap();
        let area = scroll.bounds();
        assert!(
            title.top() >= area.top() && title.bottom() <= area.bottom(),
            "{device}: {title:?} in {area:?}"
        );
        visible(cx, Role::Switch, &format!("Mute {device}"));
        visible(cx, Role::Status, "Updated");
    }
    assert_eq!(devices.changes(), vec![Change::Default(2), Change::Default(1)]);
}

#[gpui::test]
fn a_reorder_reveals_the_whole_device_after_a_click_but_a_volume_update_keeps_the_scroll_position(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 213., 133.);
    for _ in 0..5 {
        keypress(cx, "tab");
    }
    click_control(cx, Role::Switch, "Mute HDMI Output");
    focused(cx, Role::Switch, "Mute HDMI Output");
    devices.update(1, |ep| ep.is_default = false);
    devices.update(2, |ep| ep.is_default = true);
    devices.sync(&view, cx);
    focused(cx, Role::Switch, "Mute HDMI Output");
    let area = scroll.bounds();
    let title = cx.debug_bounds("Default output name").unwrap();
    assert!(
        title.top() >= area.top() && title.bottom() <= area.bottom(),
        "{title:?} in {area:?}"
    );
    wheel(cx, -1.);
    focused(cx, Role::Switch, "Mute HDMI Output");
    let offset = scroll.offset();
    assert!(offset.y < px(0.));
    devices.update(2, |ep| ep.volume_percent = 45);
    devices.sync(&view, cx);
    assert_eq!(scroll.offset(), offset);
    assert_eq!(volume(cx, "HDMI Output"), 45.);
    devices.update(2, |ep| ep.muted = true);
    devices.sync(&view, cx);
    assert_eq!(scroll.offset(), offset);
    assert_eq!(devices.changes(), vec![Change::Mute(2, false)]);
}

#[test]
fn wide_audio_rows_keep_their_volume_bars_and_switches_aligned() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(&mut app, &dir);
    add_usb_mic(&devices, &view, cx);
    for width in [704., 980., 1280.] {
        resize(cx, width, 720.);
        for _ in 0..2 {
            let tree = assert_window_tree(cx);
            let left = tree.find(Role::Slider, "Speakers volume").unwrap().bounds.unwrap();
            let mute = tree.find(Role::Switch, "Mute Speakers").unwrap().bounds.unwrap();
            for node in &tree.controls {
                let expected = match node.role {
                    Role::Slider => left,
                    Role::Switch => mute,
                    _ => continue,
                };
                let actual = node.bounds.unwrap();
                assert_eq!(
                    (actual.x0, actual.x1),
                    (expected.x0, expected.x1),
                    "{} at {width}",
                    node.name
                );
            }
            click_control(cx, Role::Switch, "Mute Speakers");
        }
    }
}

#[gpui::test]
fn the_compact_device_name_keeps_the_audio_change_announcement(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    let name = add_usb_mic(&devices, &view, cx);
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    keypress(cx, "shift-tab");
    focused(cx, Role::Switch, &format!("Mute {name}"));
    keypress(cx, "space");
    assert_eq!(devices.changes(), vec![Change::Mute(4, true)]);
    let tree = crowbar_ui::capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let status = report.find(Role::Status, name).unwrap();
    let node = tree.nodes.iter().find(|(id, _)| *id == status.id).unwrap();
    assert_eq!(node.1.description(), Some("Mute state updated."));
}

#[test]
fn opening_sound_with_a_long_default_name_keeps_the_level_and_controls_in_view() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(&mut app, &dir);
    let name = "USB Audio Interface with Front and Rear Line Out and Digital Stereo";
    devices.update(1, |ep| ep.name = name.into());
    devices.sync(&view, cx);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(213., 133.), (209., 129.), (356., 145.), (213., 395.)] {
        resize(cx, width, height);
        keypress(cx, "home");
        let area = scroll.bounds();
        let title = cx.debug_bounds("Default output name").unwrap();
        if height > 300. {
            assert!(title.size.height >= px(48.));
        }
        assert!(
            title.top() >= area.top() && title.top() + px(16.) <= area.bottom(),
            "{width}: {title:?}"
        );
        let tree = assert_window_tree(cx);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        for (role, label) in [
            (Role::Slider, format!("{name} volume")),
            (Role::Switch, format!("Mute {name}")),
        ] {
            let control = tree.find(role, &label).unwrap();
            let bounds = control
                .bounds
                .unwrap_or_else(|| panic!("{label} at {width}: {title:?} in {area:?}"));
            assert!(
                bounds.height() >= 24. * scale && bounds.y1 <= f64::from(f32::from(area.bottom())) * scale,
                "{label}: {bounds:?}"
            );
        }
        assert_eq!(volume(cx, name), 75.);
    }
    assert!(devices.changes().is_empty());
}

#[gpui::test]
fn a_live_default_change_during_a_drag_cannot_commit_a_level_from_the_old_bar(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(cx, &dir);
    resize(cx, 213., 133.);
    for _ in 0..4 {
        keypress(cx, "tab");
    }
    let slider = "HDMI Output volume";
    focused(cx, Role::Slider, slider);
    let middle = at(cx, Role::Slider, slider, 0.5);
    press(cx, middle);
    assert_eq!(volume(cx, "HDMI Output"), 50.);
    devices.update(1, |ep| ep.is_default = false);
    devices.update(2, |ep| ep.is_default = true);
    devices.sync(&view, cx);
    focused(cx, Role::Slider, slider);
    let end = at(cx, Role::Slider, slider, 1.);
    release(cx, end);
    assert_eq!(devices.changes(), vec![]);
    assert_eq!(volume(cx, "HDMI Output"), 125.);
}

#[gpui::test]
fn resizing_a_window_during_a_drag_discards_the_preview(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (devices, _, cx) = open(cx, &dir);
    let slider = "Speakers volume";
    let middle = at(cx, Role::Slider, slider, 0.5);
    press(cx, middle);
    assert_eq!(volume(cx, "Speakers"), 50.);
    resize(cx, 640., 330.);
    let end = at(cx, Role::Slider, slider, 1.);
    release(cx, end);
    assert_eq!(devices.changes(), vec![]);
    assert_eq!(volume(cx, "Speakers"), 75.);
}

#[test]
fn the_bar_stays_still_as_the_volume_preview_gains_or_loses_digits() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (devices, _, cx) = open(&mut app, &dir);
    resize(cx, 213., 133.);
    for _ in 0..4 {
        keypress(cx, "tab");
    }
    let slider = "HDMI Output volume";
    focused(cx, Role::Slider, slider);
    let middle = at(cx, Role::Slider, slider, 0.5);
    let end = at(cx, Role::Slider, slider, 1.);
    let start = at(cx, Role::Slider, slider, 0.);
    press(cx, middle);
    assert_eq!(volume(cx, "HDMI Output"), 50.);
    for (position, level) in [(end, 100.), (start, 0.), (middle, 50.)] {
        cx.simulate_mouse_move(position, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(volume(cx, "HDMI Output"), level);
        assert_eq!(at(cx, Role::Slider, slider, 1.), end);
    }
    release(cx, middle);
    assert_eq!(devices.changes(), vec![Change::Volume(2, 50)]);
}

#[test]
fn the_first_device_keeps_its_default_action_in_view_when_none_is_selected() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (devices, view, cx) = open(&mut app, &dir);
    let name = "Conference Speakers with Echo Cancellation";
    devices.update(1, |ep| {
        ep.is_default = false;
        ep.name = name.into();
    });
    devices.sync(&view, cx);
    for (width, height) in [(209., 129.), (213., 133.)] {
        resize(cx, width, height);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        for (role, label) in [
            (Role::Slider, format!("{name} volume")),
            (Role::Switch, format!("Mute {name}")),
            (Role::Button, format!("Set {name} as default")),
        ] {
            visible(cx, role, &label);
            let bounds = assert_window_tree(cx).find(role, &label).unwrap().bounds.unwrap();
            assert!(bounds.height() >= 24. * scale, "{label}: {bounds:?}");
        }
    }
    assert!(devices.changes().is_empty());
}
