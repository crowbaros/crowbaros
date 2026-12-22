// SPDX-License-Identifier: MIT
mod camera;

use std::{sync::Arc, time::Duration};

use crowbar_protocol::recorder::{Refusal, Request, Source, State, Target as Recorded};
use crowbar_ui::{TreeReport, assert_window_tree};
use gpui::{
    AnyWindowHandle, Bounds, DisplayId, Entity, Modifiers, MouseButton, Pixels, Role, TestAppContext,
    VisualTestContext, accesskit::Toggled, point, px, size,
};
use proptest::prelude::*;
use serde_json::json;

use super::{choose, countdown, mark};
use crate::{
    capture::{FrozenOutput, Selection},
    channel::Receiver,
    chrome::Bar,
    compositor::{
        AGENT_WORKSPACE, Client as WindowClient, CompositorClient, Target, Workspace, test_support::scripted,
    },
    launcher_client::LauncherClient,
    model::{Model, close_active_popover},
    recorder::{Area, Client, Event, Form, Input, Layer, Mark},
    tests::test_model,
    ui::{bar_strip, text_sizes},
};

const OUTPUT: &str = "Virtual-1";

fn on(window_ids: &[&str]) -> Target {
    Target {
        output: OUTPUT.into(),
        width: 800,
        height: 600,
        scale_120: 180,
        pointer: Some((200., 200.)),
        windows: vec![[100, 80, 320, 240], [100, 80, 320, 240]],
        window_ids: window_ids.iter().map(ToString::to_string).collect(),
    }
}

fn desk(cx: &mut TestAppContext) -> (Entity<Model>, Receiver<Request>) {
    cx.update(crowbar_ui::load_fonts);
    let model = test_model(LauncherClient::default(), cx);
    let (client, sent) = Client::capture();
    model.update(cx, |m, _| {
        m.recording.client = client;
        m.snapshot.connected = true;
        m.snapshot.workspace = 1;
        m.clock = "Wed, Sep 30 · 11:59 PM".into();
        m.lock_time = "11:59 PM".into();
    });
    (model, sent)
}

pub(super) const OTHER: &str = "Virtual-2";

/// Adds a second display and gives it to Fulcrum as [`OTHER`], for `lookups` questions.
pub(super) fn second_display(model: &Entity<Model>, lookups: usize, cx: &mut TestAppContext) -> [DisplayId; 2] {
    let first = cx.update(|cx| cx.primary_display().unwrap());
    let other = DisplayId::new(7);
    let place = Bounds::new(point(px(2560.), px(0.)), size(px(1280.), px(800.)));
    cx.simulate_display_added(other, None);
    cx.simulate_display_geometry_change(other, place, None);
    let output = |name: &str, bounds: Bounds<Pixels>| {
        json!({
            "name": name, "width": 1280, "height": 800, "refresh": 60000,
            "x": f32::from(bounds.origin.x) as i32, "y": f32::from(bounds.origin.y) as i32, "scale": 120,
        })
    };
    let reply = json!({"reply": "outputs", "outputs": [output("Virtual-1", first.bounds()), output(OTHER, place)]});
    let replies: &'static [&'static str] = Box::leak(Box::new([&*reply.to_string().leak()]));
    let (adapter, _peer) = scripted(vec![(r#"{"op":"outputs"}"#, replies); lookups]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
    });
    [first.id(), other]
}

fn choosing(model: &Entity<Model>, target: Target, cx: &mut TestAppContext) -> VisualTestContext {
    let now = cx.executor().now();
    model.update(cx, |m, _| m.recording.flow.step(Input::Toggle, now));
    choosing_beside(model, target, cx)
}

/// The picker, opened while a recording of the Agent's may run, which Super+Print would end.
fn choosing_beside(model: &Entity<Model>, target: Target, cx: &mut TestAppContext) -> VisualTestContext {
    model.update(cx, |m, _| m.recording.flow.prepare_for_tests());
    let preview = crowbar_ui::render_image_from_bgra(1200, 900, vec![90; 1200 * 900 * 4]).unwrap();
    let frozen = Arc::new(FrozenOutput::from_bgra(preview, (800., 600.)).unwrap());
    let view = cx.update(|cx| {
        let view = super::pick::show(model, target, frozen, cx).unwrap();
        super::tell(model, Input::Opened, cx);
        view
    });
    window(*view, size(px(800.), px(600.)), cx)
}

fn window(handle: AnyWindowHandle, size: gpui::Size<Pixels>, cx: &TestAppContext) -> VisualTestContext {
    let win = VisualTestContext::from_window(handle, cx);
    win.simulate_resize(size);
    win.run_until_parked();
    win
}

fn counting(model: &Entity<Model>, cx: &TestAppContext) -> Option<VisualTestContext> {
    let view = model.read_with(cx, |m, _| m.popover::<countdown::Countdown>())?;
    Some(window(*view, size(px(336.), px(56.)), cx))
}

fn waits_for(model: &Entity<Model>, layer: Layer, cx: &TestAppContext) -> bool {
    model.read_with(cx, |m, _| m.recording.flow.waits_for(layer))
}

fn hear(model: &Entity<Model>, state: State, cx: &mut TestAppContext) {
    cx.update(|cx| super::heard(model, Event::State(state), cx));
    cx.run_until_parked();
}

fn recording(elapsed_ms: u64) -> State {
    heard(elapsed_ms, false, Source::Off)
}

fn heard(elapsed_ms: u64, paused: bool, microphone: Source) -> State {
    State::Recording {
        id: 1,
        target: Recorded::Display { output: OUTPUT.into() },
        elapsed_ms,
        paused,
        desktop_sound: Source::On,
        microphone,
        camera: Source::Off,
        thread: None,
    }
}

const TITLE: &str = "Record how the export of a long report behaves";

/// The same recording, for the thread that [`titled`] names.
fn for_a_thread(state: State) -> State {
    match state {
        State::Recording {
            id,
            target,
            elapsed_ms,
            paused,
            desktop_sound,
            microphone,
            ..
        } => State::Recording {
            id,
            target,
            elapsed_ms,
            paused,
            desktop_sound,
            microphone,
            thread: Some("t-1".into()),
            camera: Source::Off,
        },
        State::Starting { id, target, .. } => State::Starting {
            id,
            target,
            thread: Some("t-1".into()),
        },
        other => other,
    }
}

fn titled(model: &Entity<Model>, title: &str, cx: &mut TestAppContext) {
    let resumed = serde_json::json!({ "reply": "resumed", "thread": "t-1", "title": title, "turns": [] });
    let event = crate::agent::wire::parse_agent_event(&resumed).unwrap();
    model.update(cx, |m, _| {
        use crate::agent::{AgentIntent, controller::ThreadAction};
        m.agent = crate::agent::connected_controller();
        let _ = m.agent.handle_intent(AgentIntent::DrawerOpened);
        let _ = m
            .agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
        let _ = m.agent.handle_event(event);
        let _ = m.agent.handle_intent(AgentIntent::DrawerClosed);
    });
}

fn start(target: Recorded, pointer: bool) -> Request {
    Request::Start {
        target,
        pointer,
        desktop_sound: true,
        microphone: false,
    }
}

const STOP: Request = Request::Stop { id: Some(1) };

fn bar(model: &Entity<Model>, width: f32, cx: &mut TestAppContext) -> VisualTestContext {
    let handle = cx.add_window(|_, _| Bar { model: model.clone() });
    window(*handle, size(px(width), px(24.)), cx)
}

fn marked(model: &Entity<Model>, cx: &TestAppContext) -> Option<(Form, VisualTestContext)> {
    let shown = model.read_with(cx, |m, _| m.recording.marks.first().copied())?;
    Some((shown.form, VisualTestContext::from_window(shown.window, cx)))
}

fn settle(win: &mut VisualTestContext, width: f32) {
    let height = win.update(|w, _| w.viewport_size().height);
    win.simulate_resize(size(px(width), height));
    win.run_until_parked();
    for _ in 0..2 {
        let asked = win.update(|w, _| w.bounds().size);
        win.simulate_resize(asked);
        win.run_until_parked();
    }
}

fn bounds(win: &mut VisualTestContext, report: &TreeReport, role: Role, name: &str) -> Bounds<Pixels> {
    let scale = win.update(|w, _| w.scale_factor());
    let rect = report
        .find(role, name)
        .unwrap_or_else(|| panic!("Missing {name}: {:?}", report.controls))
        .bounds
        .unwrap();
    let at = |along: f64| px(along as f32 / scale);
    Bounds::from_corners(point(at(rect.x0), at(rect.y0)), point(at(rect.x1), at(rect.y1)))
}

#[gpui::test]
fn the_keyboard_alone_picks_counts_down_and_starts(cx: &mut TestAppContext) {
    let (model, sent) = desk(cx);
    let mut win = choosing(&model, on(&[]), cx);
    let tree = assert_window_tree(&mut win);
    assert!(tree.find(Role::Group, "Recording controls").is_some());
    let pointer = tree.find(Role::CheckBox, "Show pointer").unwrap();
    assert_eq!(pointer.toggled, Some(Toggled::True));
    win.simulate_keystrokes("m");
    win.run_until_parked();
    let tree = assert_window_tree(&mut win);
    assert!(tree.find(Role::Menu, "Record mode").is_some());
    let modes: Vec<_> = tree
        .controls
        .iter()
        .filter(|control| control.role == Role::MenuItemRadio)
        .map(|control| control.name.as_str())
        .collect();
    assert_eq!(modes, ["Region", "Window", "Display"]);
    win.simulate_keystrokes("escape d p");
    win.run_until_parked();
    assert!(assert_window_tree(&mut win).find(Role::Button, "Record").is_some());
    win.simulate_keystrokes("enter");
    win.run_until_parked();

    let mut win = counting(&model, cx).unwrap();
    for left in [3, 2, 1] {
        let tree = assert_window_tree(&mut win);
        assert!(tree.find(Role::Timer, &format!("Recording starts in {left}")).is_some());
        assert!(tree.find(Role::Button, "Start recording now").is_some());
        assert!(tree.find(Role::Button, "Cancel recording").is_some());
        assert!(sent.try_recv().is_err());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
    let target = Recorded::Display { output: OUTPUT.into() };
    assert_eq!(sent.try_recv(), Ok(start(target, false)));
    assert!(sent.try_recv().is_err());
}

#[gpui::test]
fn a_countdown_starts_or_ends_by_each_way_out_of_it(cx: &mut TestAppContext) {
    for (way, starts) in [
        ("Enter", true),
        ("Start recording now", true),
        ("Escape", false),
        ("Cancel recording", false),
        ("Super+Print", false),
        ("the lock", false),
        ("another popover", false),
    ] {
        let (model, sent) = desk(cx);
        let mut win = choosing(&model, on(&[]), cx);
        win.simulate_keystrokes("ctrl-a");
        win.run_until_parked();
        let mut win = counting(&model, cx).unwrap();
        match way {
            "Enter" | "Escape" => win.simulate_keystrokes(&way.to_lowercase()),
            "Super+Print" => cx.update(|cx| super::toggle(&model, cx)),
            "the lock" => cx.update(|cx| {
                crate::handle_events(&model, vec![crate::events::Event::Lock(true)], cx);
                super::toggle(&model, cx);
            }),
            "another popover" => cx.update(|cx| close_active_popover(&model, cx)),
            button => {
                let at = win.debug_bounds(button).unwrap().center();
                win.simulate_click(at, Modifiers::default());
            }
        }
        cx.run_until_parked();
        assert!(counting(&model, cx).is_none(), "{way}");
        assert_eq!(sent.try_recv().is_ok(), starts, "{way}");
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        assert!(sent.try_recv().is_err(), "{way}");
    }
}

#[gpui::test]
fn the_countdown_fits_small_displays_and_large_text(cx: &mut TestAppContext) {
    for (width, height) in [
        (0., 0.),
        (213., 160.),
        (320., 240.),
        (359., 240.),
        (360., 240.),
        (480., 320.),
        (800., 600.),
        (1920., 1080.),
    ] {
        for pixels in text_sizes::WALK {
            for camera in [false, true] {
                let (model, _sent) = desk(cx);
                text_sizes::set(&model, pixels, cx);
                let mut target = on(&[]);
                (target.width, target.height) = (width as i32, height as i32);
                if camera {
                    model.update(cx, |m, _| {
                        m.recording.client = Client::capture_with(&[("a", "Lab Camera")]).0;
                        m.recording.camera.there = m.recording.client.cameras();
                    });
                }
                let mut win = choosing(&model, target, cx);
                win.simulate_keystrokes(if camera { "b ctrl-a" } else { "ctrl-a" });
                win.run_until_parked();
                let view = model.read_with(cx, |m, _| m.popover::<countdown::Countdown>()).unwrap();
                let mut win = VisualTestContext::from_window(*view, cx);
                let card = win.update(|w, _| w.bounds().size);
                assert!(card.width >= px(1.) && card.height >= px(1.), "{card:?}");
                if width < 1. {
                    continue;
                }
                assert!(card.width <= px(width) && card.height <= px(height), "{card:?}");
                settle(&mut win, card.width.into());
                let waiting = "Waiting for the camera";
                if camera {
                    for _ in 0..3 {
                        cx.executor().advance_clock(Duration::from_secs(1));
                        cx.run_until_parked();
                    }
                }
                let tree = assert_window_tree(&mut win);
                text_sizes::assert_apart(&mut win, &tree, &[Role::Timer, Role::Button]);
                for (role, name) in [
                    (Role::Timer, if camera { waiting } else { "Recording starts in 3" }),
                    (Role::Button, "Start recording now"),
                    (Role::Button, "Cancel recording"),
                ] {
                    let shown = bounds(&mut win, &tree, role, name);
                    assert!(shown.size.width >= px(16.), "{name}, {pixels} px at {width}: {shown:?}");
                }
                let start = if win.debug_bounds("Start").is_some() {
                    "Start"
                } else {
                    "or click to start"
                };
                let edge = Bounds::new(point(px(0.), px(0.)), card);
                let labels = ["Enter key", start, "Esc key", "Cancel"]
                    .into_iter()
                    .chain(camera.then_some(waiting));
                let shown: Vec<_> = labels
                    .map(|label| {
                        let shown = win
                            .debug_bounds(label)
                            .unwrap_or_else(|| panic!("no {label}, {pixels} px at {width}"));
                        assert!(
                            shown.left() >= edge.left() + px(4.)
                                && shown.right() <= edge.right() - px(4.)
                                && shown.top() >= edge.top()
                                && shown.bottom() <= edge.bottom(),
                            "{label} is clipped, {pixels} px at {width}: {shown:?} in {card:?}"
                        );
                        shown
                    })
                    .collect();
                for (index, one) in shown.iter().enumerate() {
                    assert!(shown[..index].iter().all(|other| !one.intersects(other)), "{shown:?}");
                }
            }
        }
    }
}

#[gpui::test]
fn a_click_on_the_number_starts_on_every_display(cx: &mut TestAppContext) {
    for width in [213, 800] {
        let (model, sent) = desk(cx);
        let mut target = on(&[]);
        target.width = width;
        let mut win = choosing(&model, target, cx);
        win.simulate_keystrokes("ctrl-a");
        win.run_until_parked();
        let view = model.read_with(cx, |m, _| m.popover::<countdown::Countdown>()).unwrap();
        let mut win = VisualTestContext::from_window(*view, cx);
        let card = win.update(|w, _| w.bounds().size);
        settle(&mut win, card.width.into());
        let at = win.debug_bounds("Seconds left").unwrap().center();
        win.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
        assert!(matches!(sent.try_recv(), Ok(Request::Start { .. })), "{width}");
    }
}

#[gpui::test]
fn a_held_enter_does_not_skip_the_countdown(cx: &mut TestAppContext) {
    let (model, sent) = desk(cx);
    let mut win = choosing(&model, on(&[]), cx);
    win.simulate_keystrokes("ctrl-a");
    win.run_until_parked();
    let mut win = counting(&model, cx).unwrap();
    win.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    win.run_until_parked();
    assert!(waits_for(&model, Layer::Countdown, cx) && sent.try_recv().is_err());
}

#[gpui::test]
fn super_print_closes_the_picker_and_so_does_the_lock(cx: &mut TestAppContext) {
    for locks in [false, true] {
        let (model, _sent) = desk(cx);
        let _win = choosing(&model, on(&[]), cx);
        assert!(waits_for(&model, Layer::Picker, cx));
        cx.update(|cx| {
            if locks {
                super::lock(&model, true, cx);
            } else {
                super::toggle(&model, cx);
            }
        });
        cx.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(m.active_popover.is_none() && !m.recording.flow.waits_for(Layer::Picker));
        });
    }
}

#[gpui::test]
fn a_window_is_recorded_by_the_id_of_the_one_chosen(cx: &mut TestAppContext) {
    let (model, sent) = desk(cx);
    let mut win = choosing(&model, on(&["0x1", "0x2"]), cx);
    win.simulate_keystrokes("w right enter");
    win.run_until_parked();
    counting(&model, cx).unwrap().simulate_keystrokes("enter");
    cx.run_until_parked();
    let target = Recorded::Window { id: "0x2".into() };
    assert_eq!(sent.try_recv(), Ok(start(target, true)));

    let (model, _sent) = desk(cx);
    let mut win = choosing(&model, on(&[]), cx);
    win.simulate_keystrokes("w enter");
    win.run_until_parked();
    assert!(waits_for(&model, Layer::Picker, cx));
    let tree = assert_window_tree(&mut win);
    let why = "This window cannot be recorded. Choose Region or Display.";
    assert!(tree.find(Role::Status, why).is_some());
}

#[gpui::test]
fn what_stops_a_recording_from_starting_is_said_in_the_notice(cx: &mut TestAppContext) {
    let unreadable = "The display could not be read. Try again.";
    let unreached = "Screen recording is unavailable. Try again.";
    let refused = "There is too little room on the disk to record. Free some space and try again.";
    for said in [unreadable, unreached, refused] {
        let (model, _sent) = desk(cx);
        if said == unreadable {
            cx.update(|cx| super::toggle(&model, cx));
        } else {
            if said == unreached {
                model.update(cx, |m, _| m.recording.client = Client::disconnected());
            }
            let mut win = choosing(&model, on(&[]), cx);
            win.simulate_keystrokes("ctrl-a");
            win.run_until_parked();
            counting(&model, cx).unwrap().simulate_keystrokes("enter");
            cx.run_until_parked();
            if said == refused {
                let request = Request::Start {
                    target: Recorded::Display { output: OUTPUT.into() },
                    pointer: true,
                    desktop_sound: true,
                    microphone: false,
                };
                let why = Some((Refusal::LowDisk, refused.to_owned()));
                cx.update(|cx| super::heard(&model, Event::Answered(request, Err(why)), cx));
            }
        }
        cx.run_until_parked();
        let notice = model.read_with(cx, |m, _| {
            assert_eq!(m.recording.flow.mark(), None);
            assert!(m.recording.marks.is_empty());
            m.screenshot_notice.unwrap()
        });
        let mut win = window(notice, size(px(384.), px(72.)), cx);
        let tree = assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, said).is_some(), "{said}");
    }
}

#[gpui::test]
fn the_mark_counts_and_stops_from_super_print_and_the_pointer(cx: &mut TestAppContext) {
    for keyboard in [true, false] {
        let (model, sent) = desk(cx);
        let _bar = bar(&model, 1280., cx);
        hear(&model, recording(1500), cx);
        let (form, mut win) = marked(&model, cx).unwrap();
        assert_eq!(form, Form::Desktop);
        settle(&mut win, 1280.);
        let tree = assert_window_tree(&mut win);
        assert!(tree.find(Role::Group, "Screen recording").is_some());
        assert!(tree.find(Role::Button, "Recording, 00:01").is_some());
        assert!(tree.find(Role::Button, "Stop recording").is_some());
        let update = crowbar_ui::capture_window_tree(&mut win).unwrap();
        let keys: Vec<_> = update
            .nodes
            .iter()
            .filter_map(|(_, node)| node.keyboard_shortcut())
            .collect();
        assert_eq!(keys, ["Meta+Shift+Print", "Meta+Print"]);
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        assert!(
            assert_window_tree(&mut win)
                .find(Role::Button, "Recording, 00:02")
                .is_some()
        );
        if keyboard {
            cx.update(|cx| {
                crate::handle_events(&model, vec![crate::events::Event::RecordScreen], cx);
            });
        } else {
            let at = win.debug_bounds("Stop recording").unwrap().center();
            win.simulate_click(at, Modifiers::default());
        }
        cx.run_until_parked();
        assert_eq!(sent.try_recv(), Ok(STOP), "keyboard {keyboard}");
        let tree = assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, "Saving the recording").is_some());
        assert!(tree.find(Role::Button, "Stop recording").is_none());
        hear(&model, State::Saving, cx);
        assert!(marked(&model, cx).is_some());
        assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
        cx.update(|cx| {
            crate::handle_events(&model, vec![crate::events::Event::RecordScreen], cx);
        });
        cx.run_until_parked();
        let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
        let mut said = window(notice, size(px(384.), px(72.)), cx);
        let saving = "The last recording is still being saved.";
        assert!(assert_window_tree(&mut said).find(Role::Status, saving).is_some());
        hear(&model, State::Idle, cx);
        assert!(marked(&model, cx).is_none() && sent.try_recv().is_err());
        model.read_with(cx, |m, _| {
            assert!(m.recording.ticking.is_none() && m.recording.place.is_none());
        });
    }
}

#[gpui::test]
fn the_mark_goes_with_the_connection_and_comes_back_with_the_time(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    let mut bar = bar(&model, 1280., cx);
    let kept = |bar: &mut VisualTestContext| bar.debug_bounds("Recording space").is_some();
    assert!(!kept(&mut bar));
    hear(&model, recording(5_000), cx);
    assert!(marked(&model, cx).is_some() && kept(&mut bar));
    cx.update(|cx| super::heard(&model, Event::Lost, cx));
    cx.run_until_parked();
    assert!(marked(&model, cx).is_none() && !kept(&mut bar));
    hear(&model, recording(3_599_000), cx);
    let (_, mut win) = marked(&model, cx).unwrap();
    settle(&mut win, 1280.);
    assert!(
        assert_window_tree(&mut win)
            .find(Role::Button, "Recording, 59:59")
            .is_some()
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(
        assert_window_tree(&mut win)
            .find(Role::Button, "Recording, 1:00:00")
            .is_some()
    );
}

#[gpui::test]
fn a_late_tick_past_the_hour_still_widens_the_space_in_a_small_bar(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    let mut bar = bar(&model, 400., cx);
    hear(&model, recording(3_598_500), cx);
    settle(&mut bar, 400.);
    let space = |bar: &mut VisualTestContext| bar.debug_bounds("Recording space").unwrap().size.width;
    let before = space(&mut bar);
    cx.update(|cx| {
        let late = cx.background_executor().now() + Duration::from_secs(5);
        super::tick_at(&model, late, cx);
    });
    cx.run_until_parked();
    let mark = model.read_with(cx, |m, _| m.recording.flow.mark());
    assert_eq!(mark, Some(Mark::Recording(3_603)));
    assert!(space(&mut bar) > before);
}

#[gpui::test]
fn the_bar_makes_the_room_the_mark_takes_as_soon_as_it_changes(cx: &mut TestAppContext) {
    let starting = || State::Starting {
        id: 1,
        target: Recorded::Display { output: OUTPUT.into() },
        thread: None,
    };
    for width in [400., 1280.] {
        let (model, _sent) = desk(cx);
        let mut bar = bar(&model, width, cx);
        hear(&model, starting(), cx);
        settle(&mut bar, width);
        let (_, mut win) = marked(&model, cx).unwrap();
        settle(&mut win, width);
        let mut widths = Vec::new();
        for state in [
            starting(),
            recording(4_000_000),
            State::Saving,
            recording(4_000_000),
            starting(),
        ] {
            let at = format!("{state:?} at {width}");
            hear(&model, state, cx);
            let space = bar.debug_bounds("Recording space").unwrap();
            let mark = win.debug_bounds("Recording mark").unwrap();
            assert!((space.left() - mark.left()).abs() < px(0.6), "{at}: {space:?} {mark:?}");
            assert!(
                (space.right() - mark.right()).abs() < px(0.6),
                "{at}: {space:?} {mark:?}"
            );
            widths.push(space.size.width);
        }
        assert_eq!(widths[1] > widths[0], width < 600., "{widths:?}");
        assert_eq!([widths[2], widths[3], widths[4]], [widths[0], widths[1], widths[0]]);
    }
}

#[gpui::test]
fn a_mark_with_no_width_yet_asks_for_no_size(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    hear(&model, recording(0), cx);
    let (_, mut win) = marked(&model, cx).unwrap();
    let unplaced = size(px(0.), px(24.));
    win.simulate_resize(unplaced);
    win.run_until_parked();
    assert_eq!(win.update(|w, _| w.bounds().size), unplaced);
    settle(&mut win, 1280.);
    assert!(win.debug_bounds("Recording mark").is_some());
}

#[gpui::test]
fn the_mark_covers_the_space_its_bar_keeps_and_nothing_else(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    model.update(cx, |m, cx| {
        m.timer.toggle(cx.background_executor().now());
        let _ = m.agent.handle_event(crate::agent::AgentEvent::Activity {
            working: vec!["notes".into()],
            waiting: Vec::new(),
        });
    });
    let mut bar = bar(&model, 1280., cx);
    titled(&model, TITLE, cx);
    let (mut kept, mut named) = (0, 0);
    let states = [recording(0), recording(4_000_000), for_a_thread(recording(599_000))];
    for (state, pixels, width) in states.into_iter().flat_map(|state| {
        text_sizes::WALK.into_iter().flat_map(move |pixels| {
            let state = state.clone();
            [213., 320., 400., 520., 640., 800., 940., 1280., 1920.].map(move |width| (state.clone(), pixels, width))
        })
    }) {
        let at = format!("{state:?}, {pixels} px at {width}");
        hear(&model, State::Idle, cx);
        hear(&model, state.clone(), cx);
        text_sizes::set(&model, pixels, cx);
        settle(&mut bar, width);
        let (_, mut win) = marked(&model, cx).unwrap();
        settle(&mut win, width);
        let space = bar.debug_bounds("Recording space");
        let mark = win.debug_bounds("Recording mark").unwrap();
        let tree = assert_window_tree(&mut win);
        text_sizes::assert_apart(&mut win, &tree, &[Role::Button]);
        let stop = bounds(&mut win, &tree, Role::Button, "Stop recording");
        assert!(stop.size.width >= px(18.) && mark.contains(&stop.center()), "{at}");
        if let Some(title) = win.debug_bounds("Recording thread") {
            named += 1;
            assert!(state.thread().is_some(), "{at}: the person's own names a thread");
            let time = win.debug_bounds("Recorded time").unwrap();
            assert!(
                title.size.width >= px(40.) && title.left() >= mark.left(),
                "{at}: {title:?}"
            );
            assert!(
                title.right() <= time.left() && time.right() <= stop.left(),
                "{at}: {title:?} {time:?}"
            );
        } else {
            assert!(
                state.thread().is_none() || width < 1280.,
                "{at}: there is room for the thread's title"
            );
        }
        let region = win.update(|w, cx| {
            let view = w.root::<mark::MarkView>().unwrap().unwrap();
            view.read(cx).input().to_vec()
        });
        assert!(region.len() == 1 && region[0].contains(&mark.center()), "{at}");
        if let Some(space) = space {
            kept += 1;
            assert!((space.left() - mark.left()).abs() < px(0.6), "{at}: {space:?} {mark:?}");
            assert!(
                (space.right() - mark.right()).abs() < px(0.6),
                "{at}: {space:?} {mark:?}"
            );
            assert!(
                space.right() <= px(width) && region[0].right() <= space.right() + px(0.6),
                "{at}"
            );
            let tree = assert_window_tree(&mut bar);
            for control in &tree.controls {
                if matches!(control.role, Role::Button | Role::Status | Role::Tab) {
                    let other = bounds(&mut bar, &tree, control.role, &control.name);
                    let slack = px(0.6);
                    let apart = other.left() >= space.right() - slack || other.right() <= space.left() + slack;
                    assert!(apart, "{at}: {control:?} is under the mark");
                }
            }
        } else {
            let p = model.read_with(cx, |m, _| m.palette());
            let strip = px(bar_strip(crate::ui::display_palette(p, width).text_size(), width));
            assert!(region[0].top() >= strip, "{at}");
        }
    }
    assert!(kept > 45 && named > 10, "{kept} {named}");
}

#[gpui::test]
fn stop_can_be_hit_in_24_pixels_each_way_and_is_drawn_no_larger(cx: &mut TestAppContext) {
    use crowbar_theme::{style::Size as Height, typography::TextSize};
    let (mut small, mut whole, mut low) = (0, 0, 0);
    for (height, floats) in [
        (Height::Large, false),
        (Height::Medium, false),
        (Height::Small, false),
        (Height::Large, true),
    ] {
        for (pixels, width) in text_sizes::WALK
            .into_iter()
            .flat_map(|pixels| [213., 400., 700., 1280.].map(|width| (pixels, width)))
        {
            for place in ["bar", "below", "alone"] {
                let differs = match place {
                    "below" => !floats && width < 300.,
                    "alone" => !floats && height == Height::Large,
                    _ => true,
                };
                if !differs {
                    continue;
                }
                let at = format!("{height:?}, floats {floats}, {place}, {pixels} px at {width}");
                let (model, sent) = desk(cx);
                text_sizes::set(&model, pixels, cx);
                model.update(cx, |m, cx| {
                    m.themes.as_mut().unwrap().active.visuals.bar_height = height;
                    if place == "below" {
                        m.timer.toggle(cx.background_executor().now());
                        let _ = m.agent.handle_event(crate::agent::AgentEvent::Activity {
                            working: vec!["notes".into()],
                            waiting: Vec::new(),
                        });
                    }
                    m.snapshot.clients = vec![WindowClient {
                        address: "0x1".into(),
                        fullscreen: floats,
                        output: OUTPUT.into(),
                        workspace: Workspace { id: 1 },
                        ..Default::default()
                    }];
                });
                let bar = (place != "alone").then(|| bar(&model, width, cx));
                hear(&model, recording(0), cx);
                let (form, mut win) = marked(&model, cx).unwrap();
                assert_eq!(form == Form::Floating, floats, "{at}");
                if floats {
                    let asked = win.update(|w, _| w.bounds().size);
                    win.simulate_resize(asked);
                    win.run_until_parked();
                } else {
                    settle(&mut win, width);
                }
                let tree = assert_window_tree(&mut win);
                let stop = bounds(&mut win, &tree, Role::Button, "Stop recording");
                let state = bounds(&mut win, &tree, Role::Button, "Recording, 00:00");
                let of = |name: &'static str, win: &mut VisualTestContext| win.debug_bounds(name).unwrap();
                let (mark, pill) = (of("Recording mark", &mut win), of("Stop pill", &mut win));
                let window = win.update(|w, _| w.viewport_size());
                let slack = px(0.1);
                assert!(stop.size.width >= px(24.) - slack, "{at}: {stop:?}");
                assert!(stop.size.height >= px(24.) - slack, "{at}: {stop:?}");
                if let Some(space) = bar
                    .clone()
                    .filter(|_| !floats)
                    .and_then(|mut bar| bar.debug_bounds("Recording space"))
                {
                    low += usize::from(height != Height::Large);
                    let strip = px(bar_strip(TextSize::new(pixels).unwrap(), width));
                    assert!((window.height - strip).abs() < slack, "{at}: {window:?}");
                    assert!(
                        (mark.center().y - space.center().y).abs() < px(0.6),
                        "{at}: {mark:?} {space:?}"
                    );
                }
                assert!(
                    stop.top() >= -slack && stop.bottom() <= window.height + slack,
                    "{at}: {stop:?}"
                );
                assert!(stop.right() <= mark.right() + slack, "{at}: {stop:?} {mark:?}");
                assert!(state.right() <= stop.left() + slack, "{at}: {state:?} {stop:?}");

                let p = crate::ui::display_palette(
                    model.read_with(cx, |m, _| m.palette()),
                    if floats { 1280. } else { width },
                );
                assert!((mark.size.height - p.grow(18.)).abs() < slack, "{at}: {mark:?}");
                assert!((pill.size.height - p.grow(18.)).abs() < slack, "{at}: {pill:?}");
                assert!(place != "below" || mark.top() >= px(24.), "{at}: {mark:?}");
                assert!((pill.top() - mark.top()).abs() < slack && (pill.right() - mark.right()).abs() < slack);
                let (dot, time) = (of("Recording dot", &mut win), of("Recorded time", &mut win));
                let (before, after) = (dot.left() - mark.left(), pill.left() - time.right());
                assert!((before - after).abs() < px(0.6), "{at}: {before:?} {after:?}");
                if mark.size.width < p.grow(100.) {
                    small += 1;
                    assert!((pill.size.width - p.grow(22.)).abs() < slack, "{at}: {pill:?}");
                } else {
                    whole += 1;
                }

                if !floats {
                    let region = win.update(|w, cx| {
                        let view = w.root::<mark::MarkView>().unwrap().unwrap();
                        view.read(cx).input().to_vec()
                    });
                    let [region] = region[..] else {
                        panic!("{at}: {region:?}")
                    };
                    assert!(
                        region.left() <= stop.left() && region.right() >= stop.right() - slack,
                        "{at}"
                    );
                    assert!(
                        region.top() <= stop.top() + slack && region.bottom() >= stop.bottom() - slack,
                        "{at}"
                    );
                    assert!(place != "bar" || region.right() <= mark.right() + slack, "{at}");
                }
                win.simulate_click(point(stop.left() - px(0.5), stop.center().y), Modifiers::default());
                cx.run_until_parked();
                assert!(sent.try_recv().is_err(), "{at}");
                let corner = if pixels == 11 {
                    point(stop.left() + px(0.5), stop.top() + px(0.5))
                } else {
                    point(stop.right() - px(0.5), stop.bottom() - px(0.5))
                };
                win.simulate_click(corner, Modifiers::default());
                cx.run_until_parked();
                assert_eq!(sent.try_recv(), Ok(STOP), "{at}");
                drop(bar);
            }
        }
    }
    assert!(small > 5 && whole > 5 && low > 5, "{small} {whole} {low}");
}

#[gpui::test]
fn the_mark_floats_only_while_a_fullscreen_window_is_on_its_display(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    let _bar = bar(&model, 1280., cx);
    hear(&model, recording(0), cx);
    let form = |cx: &TestAppContext| marked(&model, cx).map(|(form, _)| form);
    assert_eq!(form(cx), Some(Form::Desktop));
    for (output, workspace, minimized, floats) in [
        (OUTPUT, 1, false, true),
        ("Virtual-2", 1, false, false),
        (OUTPUT, 2, false, false),
        (OUTPUT, 1, true, false),
    ] {
        model.update(cx, |m, _| {
            m.snapshot.clients = vec![WindowClient {
                address: "0x1".into(),
                fullscreen: true,
                minimized,
                output: output.into(),
                workspace: Workspace { id: workspace },
                ..Default::default()
            }];
        });
        cx.update(|cx| super::sync(&model, cx));
        cx.run_until_parked();
        let wanted = if floats { Form::Floating } else { Form::Desktop };
        assert_eq!(form(cx), Some(wanted), "{output} {workspace} {minimized}");
    }
    let (_, mut win) = {
        model.update(cx, |m, _| m.snapshot.clients[0].minimized = false);
        cx.update(|cx| super::sync(&model, cx));
        cx.run_until_parked();
        marked(&model, cx).unwrap()
    };
    assert!(
        assert_window_tree(&mut win)
            .find(Role::Button, "Stop recording")
            .is_some()
    );
    cx.update(|cx| super::lock(&model, true, cx));
    cx.run_until_parked();
    assert_eq!(form(cx), None);
    cx.update(|cx| super::lock(&model, false, cx));
    cx.run_until_parked();
    assert_eq!(form(cx), Some(Form::Floating));
}

#[gpui::test]
fn a_mark_stays_in_sight_through_a_visit_to_an_agents_workspace(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    let _bar = bar(&model, 1280., cx);
    hear(&model, recording(0), cx);
    let other = "Virtual-2";
    let window = |workspace: i32, fullscreen: bool, output: &str| WindowClient {
        address: format!("0x{workspace}"),
        fullscreen,
        output: output.into(),
        workspace: Workspace { id: workspace },
        thread: (workspace == AGENT_WORKSPACE).then(|| "t-1".into()),
        ..Default::default()
    };
    let desktop: &[Form] = &[Form::Desktop];
    let floating: &[Form] = &[Form::Floating];
    let both: &[Form] = &[Form::Desktop, Form::Floating];
    for (mine, agents, visit, wanted) in [
        (false, false, None, desktop),
        (true, false, None, floating),
        (false, true, None, desktop),
        (true, true, None, floating),
        (false, false, Some(OUTPUT), desktop),
        (true, false, Some(OUTPUT), desktop),
        (false, true, Some(OUTPUT), floating),
        (true, true, Some(OUTPUT), floating),
        (false, false, Some(other), desktop),
        (true, false, Some(other), floating),
        (false, true, Some(other), desktop),
        (true, true, Some(other), floating),
    ] {
        model.update(cx, |m, _| {
            m.snapshot.visiting = visit.map(|_| "t-1".into());
            m.snapshot.clients = vec![
                window(1, mine, OUTPUT),
                window(AGENT_WORKSPACE, agents, visit.unwrap_or_default()),
            ];
        });
        cx.update(|cx| super::sync(&model, cx));
        cx.run_until_parked();
        let shown = model.read_with(cx, |m, _| {
            m.recording.marks.iter().map(|mark| mark.form).collect::<Vec<_>>()
        });
        assert_eq!(shown, wanted, "mine {mine}, the Agent's {agents}, visiting {visit:?}");
    }
    for (mine, wanted) in [(false, desktop), (true, both)] {
        model.update(cx, |m, _| m.snapshot.clients = vec![window(1, mine, OUTPUT)]);
        cx.update(|cx| super::sync(&model, cx));
        cx.run_until_parked();
        let shown = model.read_with(cx, |m, _| {
            m.recording.marks.iter().map(|mark| mark.form).collect::<Vec<_>>()
        });
        assert_eq!(shown, wanted, "an empty workspace visited, mine {mine}");
    }
    hear(&model, State::Idle, cx);
    assert!(model.read_with(cx, |m, _| m.recording.marks.is_empty()));
}

fn on_the_second(state: State) -> State {
    match state {
        State::Recording {
            id,
            elapsed_ms,
            paused,
            desktop_sound,
            microphone,
            thread,
            camera,
            ..
        } => State::Recording {
            id,
            target: Recorded::Display { output: OTHER.into() },
            elapsed_ms,
            paused,
            desktop_sound,
            microphone,
            thread,
            camera,
        },
        other => other,
    }
}

#[gpui::test]
fn a_recording_begun_elsewhere_is_marked_on_its_own_display(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    let mut bar = bar(&model, 1280., cx);
    let [_, other] = second_display(&model, 1, cx);
    hear(&model, on_the_second(recording(0)), cx);
    cx.run_until_parked();
    let (form, mut win) = marked(&model, cx).unwrap();
    assert_eq!(form, Form::Desktop);
    assert_eq!(win.update(|w, cx| w.display(cx).unwrap().id()), other);
    assert!(bar.debug_bounds("Recording space").is_none());
    assert_eq!(model.read_with(cx, |m, _| m.recording.in_bar()), None);
}

#[gpui::test]
fn the_mark_stays_with_the_agents_recording_until_the_persons_starts_on_their_display(cx: &mut TestAppContext) {
    for (way, refused) in [("escape", false), ("enter", false), ("enter", true)] {
        let (model, sent) = desk(cx);
        let _bar = bar(&model, 1280., cx);
        let [_, other] = second_display(&model, 2, cx);
        let agents = |elapsed| on_the_second(for_a_thread(recording(elapsed)));
        let place = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            model.read_with(cx, |m, _| {
                let place = m.recording.place.as_ref().unwrap();
                (place.output.clone(), place.display)
            })
        };
        let its_own = (OTHER.to_owned(), Some(other));
        let mut win = choosing(&model, on(&[]), cx);
        hear(&model, agents(5_000), cx);
        win.simulate_keystrokes("ctrl-a");
        cx.run_until_parked();
        hear(&model, agents(6_000), cx);
        let mut count = counting(&model, cx).unwrap();
        assert_ne!(count.update(|w, cx| w.display(cx).unwrap().id()), other);
        assert_eq!(place(cx), its_own, "the Agent's mark is on the person's display");
        count.simulate_keystrokes(way);
        cx.run_until_parked();
        if way == "escape" {
            assert_eq!(place(cx), its_own);
            continue;
        }
        let request = sent.try_recv().unwrap();
        hear(&model, agents(7_000), cx);
        assert_eq!(place(cx).0, OUTPUT, "the person's mark is on the Agent's display");
        if refused {
            let why = Some((Refusal::Unavailable, "Why not.".to_owned()));
            cx.update(|cx| super::heard(&model, Event::Answered(request, Err(why)), cx));
            assert_eq!(place(cx), its_own, "the Agent's mark is left on the person's display");
            continue;
        }
        hear(&model, State::Idle, cx);
        let target = Recorded::Display { output: OUTPUT.into() };
        hear(
            &model,
            State::Starting {
                id: 2,
                target,
                thread: None,
            },
            cx,
        );
        let started = model.read_with(cx, |m, _| m.recording.started.as_ref().unwrap().place.output.clone());
        assert_eq!((place(cx).0.as_str(), started.as_str()), (OUTPUT, OUTPUT));
    }
}

#[gpui::test]
fn the_picker_gives_way_to_a_recording_begun_elsewhere(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    let _win = choosing(&model, on(&[]), cx);
    hear(&model, recording(0), cx);
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert_eq!(m.recording.flow.mark(), Some(Mark::Recording(0)));
    });
}

#[gpui::test]
fn a_threads_recording_leaves_the_person_picking_and_counting_and_makes_way_when_theirs_begins(
    cx: &mut TestAppContext,
) {
    for (picking, refused) in [(true, false), (false, false), (true, true)] {
        let (model, sent) = desk(cx);
        titled(&model, "Fix the login", cx);
        let _bar = bar(&model, 1280., cx);
        let mut win = choosing(&model, on(&[]), cx);
        let agents = for_a_thread(recording(5_000));
        let named = |cx: &mut TestAppContext| {
            let (_, mut mark) = marked(&model, cx).expect("the Agent's recording has no mark");
            settle(&mut mark, 1280.);
            let told = "Recording by the Agent for Fix the login, 00:05";
            assert_window_tree(&mut mark).find(Role::Button, told).is_some()
        };
        if picking {
            hear(&model, agents.clone(), cx);
            assert!(
                waits_for(&model, Layer::Picker, cx) && named(cx),
                "it closed the picker"
            );
        }
        win.simulate_keystrokes("ctrl-a");
        cx.run_until_parked();
        let mut count = counting(&model, cx).expect("nothing counts down");
        if !picking {
            hear(&model, agents.clone(), cx);
        }
        assert!(
            waits_for(&model, Layer::Countdown, cx) && named(cx),
            "it ended the countdown"
        );
        assert!(sent.try_recv().is_err());
        count.simulate_keystrokes("enter");
        cx.run_until_parked();
        let request = sent.try_recv().unwrap();
        assert!(matches!(request, Request::Start { .. }) && sent.try_recv().is_err());
        let notice = model.read_with(cx, |m, _| m.screenshot_notice.expect("nothing is said"));
        let mut notice = window(notice, size(px(384.), px(72.)), cx);
        let said = "Stopped the Agent's recording to begin yours.";
        assert!(assert_window_tree(&mut notice).find(Role::Status, said).is_some());
        assert!(model.read_with(cx, |m, _| m.recording.flow.thread().is_none()));
        if refused {
            let why = Some((Refusal::Unavailable, "Why not.".to_owned()));
            cx.update(|cx| super::heard(&model, Event::Answered(request, Err(why)), cx));
            cx.run_until_parked();
            assert!(named(cx), "the Agent's recording lost its mark");
        } else {
            hear(&model, State::Saving, cx);
            hear(&model, State::Idle, cx);
            hear(&model, recording(0), cx);
            assert!(model.read_with(cx, |m, _| m.recording.flow.thread().is_none()));
            assert!(marked(&model, cx).is_some());
        }
    }
}

#[gpui::test]
fn a_dragged_region_is_recorded_where_it_was_drawn(cx: &mut TestAppContext) {
    let (model, sent) = desk(cx);
    let mut win = choosing(&model, on(&[]), cx);
    win.simulate_mouse_down(point(px(150.), px(140.)), MouseButton::Left, Modifiers::default());
    win.simulate_mouse_move(point(px(450.), px(340.)), MouseButton::Left, Modifiers::default());
    win.simulate_mouse_up(point(px(450.), px(340.)), MouseButton::Left, Modifiers::default());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    counting(&model, cx).unwrap().simulate_keystrokes("enter");
    cx.run_until_parked();
    let target = Recorded::Region {
        output: OUTPUT.into(),
        x: 150,
        y: 140,
        width: 300,
        height: 200,
    };
    assert_eq!(sent.try_recv(), Ok(start(target, true)));
}

fn menu(model: &Entity<Model>, width: f32, cx: &TestAppContext) -> Option<VisualTestContext> {
    let view = model.read_with(cx, |m, _| m.popover::<super::menu::Menu>())?;
    Some(window(*view, size(px(width), px(600.)), cx))
}

fn focused(win: &mut VisualTestContext) -> String {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let node = tree.nodes.iter().find(|(id, _)| *id == tree.focus);
    node.and_then(|(_, node)| node.label()).unwrap_or_default().to_owned()
}

#[gpui::test]
fn the_picker_starts_with_desktop_sound_and_no_microphone_and_keys_turn_each(cx: &mut TestAppContext) {
    for (keys, desktop_sound, microphone) in [
        ("", true, false),
        ("s", false, false),
        ("v", true, true),
        ("s v", false, true),
    ] {
        let (model, sent) = desk(cx);
        let mut win = choosing(&model, on(&[]), cx);
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        let tree = assert_window_tree(&mut win);
        for (name, is_on) in [
            ("Record desktop sound", desktop_sound),
            ("Record the microphone", microphone),
        ] {
            let switch = tree.find(Role::CheckBox, name).unwrap();
            assert_eq!(switch.toggled, Some(is_on.into()), "{keys}: {name}");
        }
        win.simulate_keystrokes("ctrl-a");
        win.run_until_parked();
        counting(&model, cx).unwrap().simulate_keystrokes("enter");
        cx.run_until_parked();
        let request = Request::Start {
            target: Recorded::Display { output: OUTPUT.into() },
            pointer: true,
            desktop_sound,
            microphone,
        };
        assert_eq!(sent.try_recv(), Ok(request), "{keys}");
    }
}

#[gpui::test]
fn every_control_of_the_picker_is_in_its_card_and_clear_of_the_others(cx: &mut TestAppContext) {
    for (pixels, width) in text_sizes::WALK
        .into_iter()
        .flat_map(|pixels| [213., 257., 320., 345., 380., 446., 560., 620., 800., 1280.].map(|width| (pixels, width)))
    {
        let at = format!("{pixels} px at {width}");
        let (model, _sent) = desk(cx);
        text_sizes::set(&model, pixels, cx);
        let mut target = on(&[]);
        target.width = width as i32;
        let mut win = choosing(&model, target, cx);
        win.simulate_resize(size(px(width), px(600.)));
        win.simulate_keystrokes("d");
        win.run_until_parked();
        let card = win.debug_bounds("Capture controls").unwrap();
        assert!(card.left() >= px(0.) && card.right() <= px(width), "{at}: {card:?}");
        let shown = [
            "Record mode",
            "Show pointer",
            "Record desktop sound",
            "Record the microphone",
            "Shortcuts",
            "Cancel",
            "Record",
        ]
        .map(|name| {
            (
                name,
                win.debug_bounds(name).unwrap_or_else(|| panic!("{at}: no {name}")),
            )
        });
        for (index, (name, one)) in shown.iter().enumerate() {
            let slack = px(0.6);
            assert!(
                one.left() >= card.left() - slack
                    && one.right() <= card.right() + slack
                    && one.top() >= card.top() - slack
                    && one.bottom() <= card.bottom() + slack,
                "{at}: {name} is outside its card: {one:?} in {card:?}"
            );
            assert!(one.size.width >= px(16.), "{at}: {name} is {one:?}");
            for (other, two) in &shown[..index] {
                let shared = one.intersect(two).size;
                assert!(
                    shared.width <= slack || shared.height <= slack,
                    "{at}: {name} covers {other}"
                );
            }
        }
    }
}

#[gpui::test]
fn the_menu_does_each_thing_by_keyboard_and_by_pointer(cx: &mut TestAppContext) {
    let id = Some(1);
    for (state, name, steps, request, stays) in [
        (recording(0), "Stop and save", 0, STOP, false),
        (recording(0), "Pause", 1, Request::Pause { id }, false),
        (heard(0, true, Source::Off), "Resume", 1, Request::Resume { id }, false),
        (
            recording(0),
            "Microphone",
            2,
            Request::Microphone { id, on: true },
            true,
        ),
        (
            heard(0, false, Source::On),
            "Microphone",
            2,
            Request::Microphone { id, on: false },
            true,
        ),
        (
            heard(0, false, Source::Lost),
            "Microphone lost. Try again",
            2,
            Request::Microphone { id, on: true },
            true,
        ),
        (recording(0), "Discard", 3, Request::Discard { id }, false),
    ] {
        for keyboard in [true, false] {
            let (model, sent) = desk(cx);
            let _bar = bar(&model, 1280., cx);
            hear(&model, state.clone(), cx);
            if keyboard {
                cx.update(|cx| {
                    crate::handle_events(&model, vec![crate::events::Event::RecordingMenu], cx);
                });
            } else {
                let (_, mut mark) = marked(&model, cx).unwrap();
                settle(&mut mark, 1280.);
                let at = mark.debug_bounds("Recorded time").unwrap().center();
                mark.simulate_click(at, Modifiers::default());
            }
            cx.run_until_parked();
            let mut win = menu(&model, 1280., cx).unwrap();
            assert_eq!(focused(&mut win), "Stop and save");
            let tree = assert_window_tree(&mut win);
            let row = tree
                .controls
                .iter()
                .find(|control| control.name == name)
                .unwrap_or_else(|| panic!("no {name}: {:?}", tree.controls));
            assert_eq!(row.role == Role::MenuItemCheckBox, stays, "{name}");
            if keyboard {
                for _ in 0..steps {
                    win.simulate_keystrokes("down");
                }
                assert_eq!(focused(&mut win), name);
                win.simulate_keystrokes("enter");
            } else {
                let role = row.role;
                let at = bounds(&mut win, &tree, role, name).center();
                win.simulate_click(at, Modifiers::default());
            }
            cx.run_until_parked();
            assert_eq!(sent.try_recv(), Ok(request.clone()), "{name}, keyboard {keyboard}");
            assert!(sent.try_recv().is_err());
            assert_eq!(menu(&model, 1280., cx).is_some(), stays, "{name}");
        }
    }
}

#[gpui::test]
fn the_menu_goes_with_its_recording_and_by_each_way_out(cx: &mut TestAppContext) {
    let open = |model: &Entity<Model>, cx: &mut TestAppContext| {
        cx.update(|cx| super::toggle_menu(model, cx));
        cx.run_until_parked();
    };
    let (model, _sent) = desk(cx);
    open(&model, cx);
    assert!(menu(&model, 800., cx).is_none(), "there is no recording");
    for way in [
        "the chord",
        "Escape",
        "a click outside",
        "the lock",
        "the end",
        "the recorder",
    ] {
        cx.update(|cx| super::lock(&model, false, cx));
        hear(&model, State::Idle, cx);
        hear(&model, recording(0), cx);
        open(&model, cx);
        let mut win = menu(&model, 800., cx).unwrap_or_else(|| panic!("{way}"));
        win.simulate_keystrokes("up");
        assert_eq!(focused(&mut win), "Discard");
        win.simulate_keystrokes("tab");
        assert_eq!(focused(&mut win), "Stop and save");
        match way {
            "the chord" => open(&model, cx),
            "Escape" => {
                cx.update(crate::ui::bind_keys);
                win.update(|w, cx| w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx));
            }
            "a click outside" => {
                win.simulate_mouse_down(point(px(790.), px(590.)), MouseButton::Left, Modifiers::default());
            }
            "the lock" => cx.update(|cx| super::lock(&model, true, cx)),
            "the end" => hear(&model, State::Saving, cx),
            _ => cx.update(|cx| super::heard(&model, Event::Lost, cx)),
        }
        cx.run_until_parked();
        assert!(menu(&model, 800., cx).is_none(), "{way}");
        assert!(model.read_with(cx, |m, _| m.active_popover.is_none()), "{way}");
    }
}

#[gpui::test]
fn the_menu_fits_every_display_under_its_mark(cx: &mut TestAppContext) {
    for (pixels, width) in text_sizes::WALK
        .into_iter()
        .flat_map(|pixels| [213., 360., 800., 1920.].map(|width| (pixels, width)))
    {
        let at = format!("{pixels} px at {width}");
        let (model, _sent) = desk(cx);
        text_sizes::set(&model, pixels, cx);
        let _bar = bar(&model, width, cx);
        hear(&model, heard(0, false, Source::Lost), cx);
        cx.update(|cx| super::toggle_menu(&model, cx));
        cx.run_until_parked();
        let mut win = menu(&model, width, cx).unwrap();
        let tree = assert_window_tree(&mut win);
        text_sizes::assert_apart(&mut win, &tree, &[Role::MenuItem, Role::MenuItemCheckBox]);
        let card = win.debug_bounds("Recording menu").unwrap();
        assert!(
            card.left() >= px(0.) && card.right() <= px(width) && card.bottom() <= px(600.),
            "{at}: {card:?}"
        );
        let (_, mut mark) = marked(&model, cx).unwrap();
        settle(&mut mark, width);
        let mark = mark.debug_bounds("Recording mark").unwrap();
        assert!(card.top() >= mark.bottom(), "{at}: {card:?} {mark:?}");
        assert!(
            card.left() <= mark.center().x && card.right() >= mark.center().x,
            "{at}"
        );
    }
}

#[gpui::test]
fn the_mark_says_when_it_is_paused_and_when_the_microphone_hears(cx: &mut TestAppContext) {
    let (model, _sent) = desk(cx);
    let _bar = bar(&model, 1280., cx);
    hear(&model, recording(5_000), cx);
    let (_, mut win) = marked(&model, cx).unwrap();
    settle(&mut win, 1280.);
    let width = win.debug_bounds("Recording mark").unwrap().size.width;
    for (state, name) in [
        (recording(5_000), "Recording, 00:05"),
        (heard(5_000, false, Source::On), "Recording, 00:05, microphone on"),
        (heard(5_000, false, Source::Lost), "Recording, 00:05"),
        (heard(5_000, true, Source::On), "Recording paused, 00:05"),
    ] {
        let paused = name.contains("paused");
        hear(&model, state, cx);
        assert!(
            assert_window_tree(&mut win).find(Role::Button, name).is_some(),
            "{name}"
        );
        assert_eq!(win.debug_bounds("Recording mark").unwrap().size.width, width, "{name}");
        cx.executor().advance_clock(Duration::from_millis(1100));
        cx.run_until_parked();
        let seconds = if paused { 5 } else { 6 };
        let mark = model.read_with(cx, |m, _| m.recording.flow.mark());
        assert_eq!(mark, Some(Mark::Recording(seconds)), "{name}");
    }
}

#[gpui::test]
fn a_threads_recording_names_it_and_can_only_be_stopped_silenced_or_discarded(cx: &mut TestAppContext) {
    let id = Some(1);
    let (off, on) = (heard(5_000, false, Source::Off), heard(5_000, false, Source::On));
    let lost = heard(5_000, false, Source::Lost);
    let quiet = ["Stop and save", "Discard"].as_slice();
    let silence = Request::Microphone { id, on: false };
    for (state, rows, name, request, stays) in [
        (off, quiet, "Stop and save", STOP, false),
        (lost, quiet, "Discard", Request::Discard { id }, false),
        (
            on,
            ["Stop and save", "Turn microphone off", "Discard"].as_slice(),
            "Turn microphone off",
            silence,
            true,
        ),
    ] {
        for (title, called) in [("Fix the login", "Fix the login"), ("", "New thread")] {
            let (model, sent) = desk(cx);
            titled(&model, title, cx);
            let _bar = bar(&model, 1280., cx);
            hear(&model, for_a_thread(state.clone()), cx);
            let (_, mut mark) = marked(&model, cx).unwrap();
            settle(&mut mark, 1280.);
            let microphone = if rows.len() == 3 { ", microphone on" } else { "" };
            let told = format!("Recording by the Agent for {called}, 00:05{microphone}");
            assert!(
                assert_window_tree(&mut mark).find(Role::Button, &told).is_some(),
                "{told}"
            );
            cx.update(|cx| super::toggle_menu(&model, cx));
            cx.run_until_parked();
            let mut win = menu(&model, 1280., cx).unwrap();
            let tree = assert_window_tree(&mut win);
            let whose = format!("The Agent is recording for {called}");
            assert!(tree.find(Role::Status, &whose).is_some(), "{whose}");
            let items: Vec<_> = tree
                .controls
                .iter()
                .filter(|control| matches!(control.role, Role::MenuItem | Role::MenuItemCheckBox))
                .map(|item| (item.role, item.name.as_str()))
                .collect();
            let plain: Vec<_> = rows.iter().map(|row| (Role::MenuItem, *row)).collect();
            assert_eq!(items, plain, "a row that only turns something off is no switch");
            for row in rows.iter().take_while(|row| **row != name) {
                assert_eq!(focused(&mut win), *row);
                win.simulate_keystrokes("down");
            }
            assert_eq!(focused(&mut win), name);
            win.simulate_keystrokes("enter");
            cx.run_until_parked();
            assert_eq!(sent.try_recv(), Ok(request.clone()), "{name}");
            assert!(sent.try_recv().is_err());
            if stays {
                hear(&model, for_a_thread(heard(6_000, false, Source::Off)), cx);
                let mut win = menu(&model, 1280., cx).expect("the menu closed");
                assert_eq!(focused(&mut win), "Stop and save", "the focus went with the row");
                hear(&model, State::Saving, cx);
                settle(&mut mark, 1280.);
                let told = format!("Saving the Agent's recording for {called}");
                assert!(
                    assert_window_tree(&mut mark).find(Role::Status, &told).is_some(),
                    "{told}"
                );
            }
        }
    }
}

#[gpui::test]
fn a_microphone_that_goes_leaves_the_menu_a_focused_row(cx: &mut TestAppContext) {
    for gone in [Source::Off, Source::Lost] {
        for (downs, kept) in [(0, "Stop and save"), (1, "Stop and save"), (2, "Discard")] {
            let (model, sent) = desk(cx);
            hear(&model, for_a_thread(heard(5_000, false, Source::On)), cx);
            cx.update(|cx| super::toggle_menu(&model, cx));
            cx.run_until_parked();
            let mut win = menu(&model, 1280., cx).unwrap();
            for _ in 0..downs {
                win.simulate_keystrokes("down");
            }
            hear(&model, for_a_thread(heard(6_000, false, gone)), cx);
            assert_eq!(focused(&mut win), kept, "{gone:?} after {downs}");
            win.simulate_keystrokes("down");
            let next = if kept == "Discard" { "Stop and save" } else { "Discard" };
            assert_eq!(focused(&mut win), next, "{gone:?} after {downs}");
            assert!(sent.try_recv().is_err());
        }
    }
}

#[gpui::test]
fn the_mark_is_clear_of_the_drawer_and_names_the_thread_once_that_is_away(cx: &mut TestAppContext) {
    for width in [1280., 1920.] {
        let (model, _sent) = desk(cx);
        titled(&model, TITLE, cx);
        let mut bar = bar(&model, width, cx);
        hear(&model, for_a_thread(recording(5_000)), cx);
        for up in [true, false] {
            model.update(cx, |m, _| {
                use crate::agent::AgentIntent;
                let intent = if up {
                    AgentIntent::DrawerOpened
                } else {
                    AgentIntent::DrawerClosed
                };
                let _ = m.agent.handle_intent(intent);
            });
            cx.update(gpui::App::refresh_windows);
            settle(&mut bar, width);
            let (_, mut win) = marked(&model, cx).unwrap();
            settle(&mut win, width);
            let mark = win.debug_bounds("Recording mark").unwrap();
            let space = bar.debug_bounds("Recording space").unwrap();
            assert!(
                (mark.right() - space.right()).abs() < px(0.6),
                "{width}: {mark:?} {space:?}"
            );
            let edge = width - crate::drawer_place::drawer_width(width, None);
            assert!(!up || mark.right() <= px(edge), "{width}: the drawer covers {mark:?}");
            let named = win.debug_bounds("Recording thread").is_some();
            assert_eq!(named, !up || width > 1500., "{width}, drawer {up}");
        }
    }
}

#[gpui::test]
fn super_print_stops_a_threads_recording_says_so_and_then_records_for_the_person(cx: &mut TestAppContext) {
    let (model, sent) = desk(cx);
    hear(&model, for_a_thread(recording(5_000)), cx);
    cx.update(|cx| super::toggle(&model, cx));
    cx.run_until_parked();
    assert_eq!(sent.try_recv(), Ok(STOP));
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut win = window(notice, size(px(384.), px(72.)), cx);
    let said = "Stopped the Agent's recording. Press Super+Print again to record.";
    assert!(assert_window_tree(&mut win).find(Role::Status, said).is_some());
    hear(&model, State::Saving, cx);
    cx.update(|cx| super::toggle(&model, cx));
    assert!(waits_for(&model, Layer::Preparation, cx) && sent.try_recv().is_err());
}

#[gpui::test]
fn a_recording_in_the_trash_is_said_and_a_change_that_failed_is_too(cx: &mut TestAppContext) {
    let refused = Err(Some((
        Refusal::Unavailable,
        "The recorder did not do that in time.".to_owned(),
    )));
    let pause = Request::Pause { id: Some(1) };
    for (event, said) in [
        (Event::Discarded, "Recording moved to Trash"),
        (Event::Answered(pause, refused), "The recorder did not do that in time."),
    ] {
        let (model, _sent) = desk(cx);
        cx.update(|cx| super::heard(&model, event, cx));
        cx.run_until_parked();
        let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
        let mut win = window(notice, size(px(384.), px(72.)), cx);
        assert!(
            assert_window_tree(&mut win).find(Role::Status, said).is_some(),
            "{said}"
        );
    }
}

proptest! {
    #[test]
    fn a_region_in_whole_pixels_holds_the_one_drawn_and_stays_on_its_display(
        a in (-20f64..820., -20f64..620.),
        b in (-20f64..820., -20f64..620.),
    ) {
        let on = on(&[]);
        let Some(Recorded::Region { x, y, width, height, .. }) =
            choose::target(Selection::Region { start: a, end: b }, &on)
        else {
            unreachable!()
        };
        for (from, length, limit, a, b) in [(x, width, on.width, a.0, b.0), (y, height, on.height, a.1, b.1)] {
            prop_assert!(from >= 0 && length > 0 && from + length <= limit);
            let most = f64::from(limit);
            let (low, high) = (a.min(b).clamp(0., most), a.max(b).clamp(0., most));
            let (from, to) = (f64::from(from), f64::from(from + length));
            prop_assert!(from <= low && high <= to);
            prop_assert!(low - from <= 1. && to - high <= 1.);
        }
    }

    #[test]
    fn the_countdown_stays_on_the_display_and_clear_of_what_is_recorded_where_it_can(
        display in (160f32..2560., 100f32..1440.),
        region in prop::option::of((0f32..1., 0f32..1., 0.01f32..1., 0.01f32..1.)),
    ) {
        let display = size(px(display.0), px(display.1));
        let recorded = region.map(|(x, y, w, h)| {
            let at = point(display.width * x, display.height * y);
            Bounds::new(at, size((display.width - at.x) * w, (display.height - at.y) * h))
        });
        let (card, bar) = (size(px(150.), px(56.)), px(24.));
        let at = countdown::place(Area { display, recorded }, card, bar);
        let shown = Bounds::new(at, card);
        prop_assert!(shown.left() >= px(0.) && shown.right() <= display.width + px(0.01));
        prop_assert!(shown.top() >= px(0.) && shown.bottom() <= display.height + px(0.01));
        if display.height >= card.height + bar {
            prop_assert!(shown.top() >= bar);
        }
        if let Some(recorded) = recorded {
            let need = px(12.);
            let clear = display.height - recorded.bottom() >= card.height + need
                || recorded.top() - bar >= card.height + need
                || (display.width - recorded.right() >= card.width + need && display.height >= card.height + bar)
                || (recorded.left() >= card.width + need && display.height >= card.height + bar);
            prop_assert!(!clear || !shown.intersects(&recorded), "{shown:?} {recorded:?}");
        }
    }

    #[test]
    fn the_time_reads_back_as_the_seconds_it_was_made_from(seconds in 0u64..400_000) {
        let shown = mark::clock(seconds);
        let parts: Vec<u64> = shown.split(':').map(|part| part.parse().unwrap()).collect();
        prop_assert_eq!(parts.iter().fold(0, |sum, part| sum * 60 + part), seconds);
        prop_assert!(parts[1..].iter().all(|&part| part < 60));
        prop_assert!(shown.split(':').skip(1).all(|part| part.len() == 2) && shown.len() >= 5);
    }
}
