// SPDX-License-Identifier: MIT
use super::*;
use crate::{
    compositor::{DisplayBounds, Summon, WindowBounds},
    recorder::{Frame, Sight, Watching},
};
use crowbar_protocol::recorder::{Bubble, Shown, Stage};
use gpui::{Point, ScrollDelta, ScrollEvent};

const ONE: &[(&str, &str)] = &[("a", "Lab Camera")];
const TWO: &[(&str, &str)] = &[("a", "Lab Camera"), ("b", "Desk Camera")];

fn seen(cameras: &[(&str, &str)], cx: &mut TestAppContext) -> (Entity<Model>, Receiver<Request>) {
    let (model, _) = desk(cx);
    let (client, sent) = Client::capture_with(cameras);
    model.update(cx, |m, _| {
        m.recording.camera.there = client.cameras();
        m.recording.client = client;
    });
    (model, sent)
}

fn turn(model: &Entity<Model>, cx: &TestAppContext) -> u64 {
    model.read_with(cx, |m, _| m.recording.camera.mirror.as_ref().unwrap().turn)
}

/// What the camera that is held says.
fn says(model: &Entity<Model>, sight: Sight, cx: &mut TestAppContext) {
    let turn = turn(model, cx);
    says_of(model, turn, sight, cx);
}

fn says_of(model: &Entity<Model>, turn: u64, sight: Sight, cx: &mut TestAppContext) {
    cx.update(|cx| crate::record::heard(model, Event::Camera(turn, sight), cx));
    cx.run_until_parked();
}

fn gives_a_frame(model: &Entity<Model>, cx: &mut TestAppContext) {
    model.read_with(cx, |m, _| {
        let pixels = vec![200; 8 * 8 * 4];
        m.recording
            .camera
            .mirror
            .as_ref()
            .unwrap()
            .give_frame(Frame { side: 8, pixels });
    });
    says(model, Sight::Frame, cx);
}

fn camera(model: &Entity<Model>, cx: &TestAppContext) -> Option<Watching> {
    model.read_with(cx, |m, _| m.recording.flow.camera())
}

/// Whether the sign of the camera is up.
fn signed(model: &Entity<Model>, cx: &TestAppContext) -> bool {
    model.read_with(cx, |m, _| {
        m.recording.flow.watches() && m.recording.flow.mark().is_some()
    })
}

fn holds(model: &Entity<Model>, cx: &TestAppContext) -> bool {
    model.read_with(cx, |m, _| m.recording.camera.mirror.is_some())
}

fn placed(model: &Entity<Model>, cx: &TestAppContext) -> Shown {
    model.read_with(cx, |m, _| m.recording.camera.mirror.as_ref().unwrap().shown().unwrap())
}

fn view(model: &Entity<Model>, cx: &TestAppContext) -> Option<VisualTestContext> {
    let (window, _) = model.read_with(cx, |m, _| m.recording.camera.window)?;
    Some(VisualTestContext::from_window(window, cx))
}

/// Where the bubble's window is on the display.
fn on_display(win: &mut VisualTestContext) -> Bounds<Pixels> {
    let asked = win.update(|w, _| w.bounds().size);
    win.simulate_resize(asked);
    win.run_until_parked();
    win.update(|w, _| {
        let (top, _, _, left) = w.layer_margin().unwrap();
        Bounds::new(point(left, top), w.viewport_size())
    })
}

fn counts_with(cameras: &[(&str, &str)], keys: &str, cx: &mut TestAppContext) -> (Entity<Model>, Receiver<Request>) {
    let (model, sent) = seen(cameras, cx);
    let mut win = choosing(&model, on(&["0x1", "0x2"]), cx);
    win.simulate_keystrokes(keys);
    win.run_until_parked();
    (model, sent)
}

/// A display's recording that runs with the camera on.
fn runs(cx: &mut TestAppContext) -> (Entity<Model>, Receiver<Request>) {
    let (model, sent) = counts_with(ONE, "b ctrl-a", cx);
    gives_a_frame(&model, cx);
    let mut win = counting(&model, cx).unwrap();
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    hear(&model, recording(0), cx);
    while sent.try_recv().is_ok() {}
    (model, sent)
}

#[gpui::test]
fn the_picker_has_a_switch_for_a_camera_a_choice_of_two_and_nothing_for_none(cx: &mut TestAppContext) {
    for (cameras, keys, wanted) in [
        (&[][..], "b shift-b ctrl-a", None),
        (ONE, "ctrl-a", None),
        (ONE, "b shift-b ctrl-a", Some("a")),
        (TWO, "b ctrl-a", Some("a")),
        (TWO, "shift-b down enter ctrl-a", Some("b")),
        (TWO, "shift-b down enter b ctrl-a", None),
        (TWO, "shift-b down escape ctrl-a", None),
    ] {
        let (model, sent) = seen(cameras, cx);
        let mut win = choosing(&model, on(&[]), cx);
        let tree = assert_window_tree(&mut win);
        let switch = tree.find(Role::CheckBox, "Record the camera");
        assert_eq!(switch.is_some(), !cameras.is_empty());
        assert!(
            switch.is_none_or(|switch| switch.toggled == Some(Toggled::False)),
            "it starts on"
        );
        assert_eq!(tree.find(Role::Button, "Choose a camera").is_some(), cameras.len() > 1);
        if cameras.len() > 1 {
            let choice = win.debug_bounds("Choose a camera").expect("the chooser is not drawn");
            assert!(
                choice.size.width >= px(24.) && choice.size.height >= px(24.),
                "{choice:?}"
            );
        }
        for key in keys.split(' ') {
            win.simulate_keystrokes(key);
            win.run_until_parked();
            if key == "shift-b" && cameras.len() > 1 {
                let tree = assert_window_tree(&mut win);
                assert!(tree.find(Role::Menu, "Choose a camera").is_some());
                for (_, name) in cameras {
                    assert!(tree.find(Role::MenuItemRadio, name).is_some(), "{name}");
                }
            }
        }
        assert!(waits_for(&model, Layer::Countdown, cx), "{keys}");
        let target = Recorded::Display { output: OUTPUT.into() };
        match (wanted, sent.try_recv()) {
            (None, Err(_)) => assert!(!holds(&model, cx)),
            (Some(id), Ok(Request::Camera { camera, stage, shown })) => {
                assert_eq!((camera.as_str(), stage), (id, Stage::Before { target, pointer: true }));
                let Bubble { x, y, side, of } = shown.bubble;
                assert_eq!((x + side, y + side, of), (776, 576, [800, 600]));
            }
            other => panic!("{keys}: {other:?}"),
        }
    }
}

#[gpui::test]
fn the_camera_shows_before_the_count_ends_with_its_sign_and_goes_with_the_count(cx: &mut TestAppContext) {
    for way in ["escape", "the lock", "another recording"] {
        let (model, sent) = counts_with(ONE, "b ctrl-a", cx);
        assert_eq!(camera(&model, cx), Some(Watching::Opening), "{way}");
        assert!(view(&model, cx).is_none(), "nothing is seen yet");
        let mark = model.read_with(cx, |m, _| m.recording.flow.mark());
        assert_eq!(mark, Some(Mark::Ready), "the sign waits for a frame");
        assert!(marked(&model, cx).is_some());
        gives_a_frame(&model, cx);
        let mut shown = view(&model, cx).expect("the person does not see themselves");
        assert_eq!(on_display(&mut shown).size, size(px(200.), px(200.)));
        assert!(matches!(sent.try_recv(), Ok(Request::Camera { .. })));
        let turn = turn(&model, cx);
        match way {
            "escape" => counting(&model, cx).unwrap().simulate_keystrokes("escape"),
            "the lock" => cx.update(|cx| {
                crate::handle_events(&model, vec![crate::events::Event::Lock(true)], cx);
            }),
            _ => hear(&model, recording(0), cx),
        }
        cx.run_until_parked();
        assert!(!holds(&model, cx) && camera(&model, cx).is_none(), "{way}");
        assert!(view(&model, cx).is_none(), "{way}");
        assert!(
            signed(&model, cx) && marked(&model, cx).is_some() == (way != "the lock"),
            "{way}: the sign goes before the camera is closed"
        );
        says_of(&model, turn, Sight::Closed(None), cx);
        assert!(!signed(&model, cx), "{way}");
        assert_eq!(marked(&model, cx).is_some(), way == "another recording");
    }
}

#[gpui::test]
fn the_count_waits_for_the_camera_for_five_seconds_and_says_so(cx: &mut TestAppContext) {
    let waiting = "Waiting for the camera";
    for (after, sight) in [(0, Some(Sight::Frame)), (4, Some(Sight::Lost)), (6, None), (1, None)] {
        let (model, sent) = counts_with(ONE, "b ctrl-a", cx);
        assert!(matches!(sent.try_recv(), Ok(Request::Camera { .. })));
        let pass = |seconds: u32, cx: &mut TestAppContext| {
            for _ in 0..seconds {
                cx.executor().advance_clock(Duration::from_secs(1));
                cx.run_until_parked();
            }
        };
        pass(3, cx);
        let mut win = counting(&model, cx).expect("it does not wait");
        let tree = assert_window_tree(&mut win);
        assert!(tree.find(Role::Timer, waiting).is_some(), "{:?}", tree.controls);
        assert!(sent.try_recv().is_err());
        pass(after, cx);
        match sight {
            Some(Sight::Frame) => gives_a_frame(&model, cx),
            Some(sight) => says(&model, sight, cx),
            None if after == 1 => win.simulate_keystrokes("enter"),
            None => {}
        }
        cx.run_until_parked();
        assert!(matches!(sent.try_recv(), Ok(Request::Start { .. })), "after {after} s");
        assert!(counting(&model, cx).is_none() && holds(&model, cx));
    }
}

#[gpui::test]
fn the_camera_goes_on_from_the_count_into_the_recording_until_that_is_over(cx: &mut TestAppContext) {
    for end in [State::Saving, State::Idle] {
        let (model, sent) = runs(cx);
        assert!(holds(&model, cx) && view(&model, cx).is_some());
        let (_, mut mark) = marked(&model, cx).unwrap();
        settle(&mut mark, 800.);
        let tree = assert_window_tree(&mut mark);
        assert!(
            tree.find(Role::Button, "Recording, 00:00, camera on").is_some(),
            "{:?}",
            tree.controls
        );
        assert!(mark.debug_bounds("Camera sign").is_some() && mark.debug_bounds("Recording dot").is_none());
        hear(&model, heard(1000, false, Source::On), cx);
        settle(&mut mark, 800.);
        assert!(mark.debug_bounds("Camera sign").is_some() && mark.debug_bounds("Microphone sign").is_some());
        hear(&model, heard(1000, true, Source::On), cx);
        settle(&mut mark, 800.);
        assert!(
            mark.debug_bounds("Camera sign").is_some() && mark.debug_bounds("Pause sign").is_some(),
            "the sign goes before the camera says that it rests"
        );
        says(&model, Sight::Resting, cx);
        assert!(view(&model, cx).is_none(), "it is seen while it rests");
        assert!(holds(&model, cx));
        settle(&mut mark, 800.);
        assert!(mark.debug_bounds("Camera sign").is_none());
        says(&model, Sight::Opening(4), cx);
        settle(&mut mark, 800.);
        assert!(mark.debug_bounds("Camera sign").is_some(), "it opens with no sign");
        assert!(view(&model, cx).is_none());
        gives_a_frame(&model, cx);
        assert!(view(&model, cx).is_some());
        hear(&model, end, cx);
        assert!(!holds(&model, cx) && view(&model, cx).is_none());
        assert!(sent.try_recv().is_err());
    }
}

#[gpui::test]
fn the_menu_turns_the_camera_on_and_off_and_tries_a_lost_one_again(cx: &mut TestAppContext) {
    let (model, sent) = seen(TWO, cx);
    model.update(cx, |m, _| {
        m.recording.area = Some(Area {
            display: size(px(800.), px(600.)),
            recorded: None,
        });
        m.recording.target = Some(Recorded::Display { output: OUTPUT.into() });
        m.recording.camera.chosen = Some("b".into());
    });
    hear(&model, recording(0), cx);
    cx.update(|cx| crate::record::toggle_menu(&model, cx));
    cx.run_until_parked();
    let menu = model
        .read_with(cx, |m, _| m.popover::<crate::record::menu::Menu>())
        .unwrap();
    let mut win = window(*menu, size(px(800.), px(600.)), cx);
    let row = |win: &mut VisualTestContext, name: &str| {
        let tree = assert_window_tree(win);
        let row = tree.find(Role::MenuItemCheckBox, name);
        row.unwrap_or_else(|| panic!("{name}: {:?}", tree.controls)).toggled
    };
    let asked = |sent: &Receiver<Request>| match sent.try_recv() {
        Ok(Request::Camera { camera, stage, .. }) => (camera, stage),
        other => panic!("{other:?}"),
    };
    let during = Stage::During { id: 1 };
    assert_eq!(row(&mut win, "Camera"), Some(Toggled::False));
    win.simulate_keystrokes("down down down enter");
    win.run_until_parked();
    assert_eq!(
        asked(&sent),
        ("b".into(), during.clone()),
        "it is not the one chosen last"
    );
    assert_eq!(row(&mut win, "Camera"), Some(Toggled::True));
    gives_a_frame(&model, cx);
    assert!(
        assert_window_tree(&mut win)
            .find(Role::MenuItem, "Move camera")
            .is_some()
    );
    says(&model, Sight::Lost, cx);
    assert!(view(&model, cx).is_none());
    assert_eq!(row(&mut win, "Camera lost. Try again"), Some(Toggled::False));
    model.update(cx, |m, _| {
        m.recording.camera.there.retain(|there| there.id == "a");
    });
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(asked(&sent), ("b".into(), during.clone()), "another camera is taken");
    let why = (Refusal::NoTarget, "That camera is not there.".to_owned());
    says(&model, Sight::Closed(Some(why)), cx);
    assert_eq!(
        row(&mut win, "Camera"),
        Some(Toggled::False),
        "it is for the person to choose again"
    );
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let said = assert_window_tree(&mut window(notice, size(px(384.), px(72.)), cx));
    assert!(said.find(Role::Status, "That camera is not there.").is_some());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(asked(&sent), ("b".into(), during));
    let turn = turn(&model, cx);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(row(&mut win, "Camera"), Some(Toggled::False));
    assert!(!holds(&model, cx) && sent.try_recv().is_err());
    assert!(
        signed(&model, cx),
        "the switch takes the sign down before the camera is closed"
    );
    says_of(&model, turn, Sight::Closed(None), cx);
    assert!(!signed(&model, cx));
}

#[gpui::test]
fn a_camera_that_goes_while_it_is_moved_gives_the_keys_back_to_the_menu(cx: &mut TestAppContext) {
    for sight in [Sight::Lost, Sight::Resting, Sight::Opening(1)] {
        let (model, _sent) = runs(cx);
        cx.update(|cx| crate::record::toggle_menu(&model, cx));
        cx.run_until_parked();
        let menu = model
            .read_with(cx, |m, _| m.popover::<crate::record::menu::Menu>())
            .unwrap();
        let mut win = window(*menu, size(px(800.), px(600.)), cx);
        win.simulate_keystrokes("down down down down enter");
        win.run_until_parked();
        assert!(model.read_with(cx, |m, _| m.recording.camera.placing));
        says(&model, sight.clone(), cx);
        assert!(!model.read_with(cx, |m, _| m.recording.camera.placing), "{sight:?}");
        let before = placed(&model, cx);
        win.simulate_keystrokes("left");
        win.run_until_parked();
        assert_eq!(placed(&model, cx), before, "{sight:?}: it moves unseen");
        assert_eq!(
            focused(&mut win),
            Some((Role::MenuItemCheckBox, row_of(&sight).to_owned()))
        );
    }
}

fn row_of(sight: &Sight) -> &'static str {
    if *sight == Sight::Lost {
        "Camera lost. Try again"
    } else {
        "Camera"
    }
}

/// The role and the name of what has the keys.
fn focused(win: &mut VisualTestContext) -> Option<(Role, String)> {
    let update = crowbar_ui::capture_window_tree(win)?;
    let (_, node) = update.nodes.iter().find(|(id, _)| *id == update.focus)?;
    Some((node.role(), node.label()?.to_owned()))
}

#[gpui::test]
fn the_choice_of_a_camera_has_the_keys(cx: &mut TestAppContext) {
    let (model, _sent) = seen(TWO, cx);
    let mut win = choosing(&model, on(&[]), cx);
    for (keys, name) in [("shift-b", "Lab Camera"), ("down", "Desk Camera")] {
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        assert_eq!(focused(&mut win), Some((Role::MenuItemRadio, name.to_owned())));
    }
}

#[gpui::test]
fn a_menu_that_looks_for_cameras_leaves_the_one_that_opens_alone(cx: &mut TestAppContext) {
    let (model, sent) = seen(ONE, cx);
    let mut other = recording(0);
    if let State::Recording { target, .. } = &mut other {
        *target = Recorded::Display { output: OTHER.into() };
    }
    hear(&model, other, cx);
    let _displays = second_display(&model, 1, cx);
    cx.update(|cx| {
        crate::record::tell(&model, Input::Camera(Some("a".into())), cx);
        crate::record::toggle_menu(&model, cx);
    });
    cx.run_until_parked();
    assert!(matches!(sent.try_recv(), Ok(Request::Camera { .. })));
}

/// The displays that [`second_display`] makes, as Fulcrum tells of them.
fn two_displays(cx: &mut TestAppContext) -> Vec<DisplayBounds> {
    let first = cx.update(|cx| cx.primary_display().unwrap().bounds());
    let first = [first.origin.x, first.origin.y, first.size.width, first.size.height];
    let of = |output: &str, bounds| DisplayBounds {
        output: output.into(),
        bounds,
    };
    vec![
        of(OUTPUT, first.map(|length| f32::from(length) as i32)),
        of(OTHER, [2560, 0, 1280, 800]),
    ]
}

#[gpui::test]
fn the_camera_is_on_the_display_that_has_it_while_its_window_lies_across_two(cx: &mut TestAppContext) {
    let (model, _sent) = counts_with(ONE, "b w enter", cx);
    gives_a_frame(&model, cx);
    let [first, other] = second_display(&model, 1, cx);
    let mut displays = two_displays(cx);
    displays[0].bounds = [1760, 0, 800, 600];
    let place = Bounds::new(point(px(1760.), px(0.)), size(px(800.), px(600.)));
    cx.simulate_display_geometry_change(first, place, None);
    let across = WindowBounds {
        id: "0x1".into(),
        output: OUTPUT.into(),
        bounds: Some([600, 100, 600, 400]),
        displays,
    };
    cx.update(|cx| crate::record::window_moved(&model, across, cx));
    cx.run_until_parked();
    let shown = |cx: &mut TestAppContext| {
        let mut win = view(&model, cx).unwrap();
        (
            win.update(|w, cx| w.display(cx).unwrap().id()),
            on_display(&mut win).origin,
        )
    };
    let bubble = placed(&model, cx).bubble;
    assert!(bubble.x > 200, "it starts on the far side: {bubble:?}");
    let far = point(px((bubble.x - 200) as f32), px((100 + bubble.y) as f32));
    assert_eq!(shown(cx), (other, far));
    cx.update(|cx| crate::record::camera::arrange(&model, |spot, area| spot.move_to(point(px(0.), px(0.)), area), cx));
    cx.run_until_parked();
    assert_eq!(shown(cx), (first, point(px(600.), px(100.))));

    let mut win = view(&model, cx).unwrap();
    win.simulate_mouse_down(point(px(50.), px(50.)), MouseButton::Left, Modifiers::default());
    win.simulate_mouse_move(point(px(400.), px(50.)), Some(MouseButton::Left), Modifiers::default());
    win.run_until_parked();
    assert_eq!(shown(cx).0, first, "a drag loses its bubble at the edge");
    win.simulate_mouse_up(point(px(400.), px(50.)), MouseButton::Left, Modifiers::default());
    win.run_until_parked();
    assert_eq!(shown(cx), (other, point(px(150.), px(100.))));

    let mut win = view(&model, cx).unwrap();
    win.simulate_mouse_down(point(px(50.), px(50.)), MouseButton::Left, Modifiers::default());
    win.simulate_mouse_up(point(px(-130.), px(50.)), MouseButton::Left, Modifiers::default());
    win.run_until_parked();
    assert_eq!(
        shown(cx),
        (other, point(px(0.), px(100.))),
        "part of it is past the edge"
    );
}

#[gpui::test]
fn a_camera_that_cannot_be_shown_is_let_go_of_with_its_sign_up_until_it_is_closed(cx: &mut TestAppContext) {
    for during in [false, true] {
        let (model, sent) = if during {
            runs(cx)
        } else {
            counts_with(ONE, "b ctrl-a", cx)
        };
        if during {
            says(&model, Sight::Resting, cx);
            says(&model, Sight::Opening(1), cx);
        }
        let turn = turn(&model, cx);
        model.update(cx, |m, _| m.recording.area = None);
        gives_a_frame(&model, cx);
        assert!(view(&model, cx).is_none());
        assert!(!holds(&model, cx), "it films a person who does not see themselves");
        assert_eq!(camera(&model, cx), None);
        assert!(signed(&model, cx), "during {during}: it is open with no sign");
        let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
        let said = assert_window_tree(&mut window(notice, size(px(384.), px(72.)), cx));
        assert!(
            said.find(Role::Status, "The camera could not be shown. Try again.")
                .is_some()
        );
        says_of(&model, turn, Sight::Closed(None), cx);
        assert!(!signed(&model, cx) || during && camera(&model, cx).is_some());
        assert_eq!(waits_for(&model, Layer::Countdown, cx), !during);
        drop(sent);
    }
}

#[gpui::test]
fn a_frame_shows_nobody_once_their_camera_is_lost(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    says(&model, Sight::Lost, cx);
    gives_a_frame(&model, cx);
    assert_eq!(camera(&model, cx), Some(Watching::Lost));
    assert!(view(&model, cx).is_none());
}

#[gpui::test]
fn the_recorder_is_told_once_the_sign_is_drawn(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    let signed_for =
        |cx: &TestAppContext| model.read_with(cx, |m, _| m.recording.camera.mirror.as_ref().unwrap().last_signed());
    says(&model, Sight::Resting, cx);
    let (_, mut mark) = marked(&model, cx).unwrap();
    settle(&mut mark, 800.);
    let turn = turn(&model, cx);
    cx.update(|cx| {
        crate::record::heard(&model, Event::Camera(turn, Sight::Opening(7)), cx);
        let mirror = model.read(cx).recording.camera.mirror.as_ref();
        assert_eq!(
            mirror.unwrap().last_signed(),
            None,
            "it is told before the sign is drawn"
        );
    });
    cx.run_until_parked();
    settle(&mut mark, 800.);
    assert!(mark.debug_bounds("Camera sign").is_some());
    for _ in 0..3 {
        mark.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.refresh();
        });
        cx.run_until_parked();
    }
    assert_eq!(
        signed_for(cx),
        None,
        "it is told of a sign that was drawn and not shown"
    );
    mark.simulate_presentation();
    assert_eq!(signed_for(cx), None, "it is told before the compositor asks for more");
    mark.simulate_presentation();
    assert_eq!(signed_for(cx), Some(7));
}

#[gpui::test]
fn a_camera_lost_in_the_countdown_leaves_what_is_recorded_known(cx: &mut TestAppContext) {
    let (model, _sent) = counts_with(ONE, "b w enter", cx);
    assert!(marked(&model, cx).is_some());
    says(&model, Sight::Lost, cx);
    assert!(marked(&model, cx).is_none() && waits_for(&model, Layer::Countdown, cx));
    model.read_with(cx, |m, _| {
        assert_eq!(m.recording.target, Some(Recorded::Window { id: "0x1".into() }));
        assert!(m.recording.place.is_some() && m.recording.area.is_some());
    });
}

#[gpui::test]
fn a_camera_whose_display_could_not_be_read_can_be_tried_again(cx: &mut TestAppContext) {
    let (model, sent) = seen(ONE, cx);
    hear(&model, recording(0), cx);
    cx.update(|cx| crate::record::toggle_menu(&model, cx));
    cx.run_until_parked();
    let menu = model
        .read_with(cx, |m, _| m.popover::<crate::record::menu::Menu>())
        .unwrap();
    let mut win = window(*menu, size(px(800.), px(600.)), cx);
    win.simulate_keystrokes("down down down enter");
    win.run_until_parked();
    assert_eq!(camera(&model, cx), Some(Watching::Lost), "the display could be read");
    assert!(sent.try_recv().is_err());
    model.update(cx, |m, _| {
        m.recording.area = Some(Area {
            display: size(px(800.), px(600.)),
            recorded: None,
        });
    });
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(matches!(sent.try_recv(), Ok(Request::Camera { camera, .. }) if camera == "a"));
}

#[gpui::test]
fn the_keyboard_stays_in_the_menu_when_the_row_it_is_on_goes(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    cx.update(|cx| crate::record::toggle_menu(&model, cx));
    cx.run_until_parked();
    let menu = model
        .read_with(cx, |m, _| m.popover::<crate::record::menu::Menu>())
        .unwrap();
    let mut win = window(*menu, size(px(800.), px(600.)), cx);
    win.simulate_keystrokes("down down down down");
    win.run_until_parked();
    assert_eq!(focused(&mut win), Some((Role::MenuItem, "Move camera".to_owned())));
    says(&model, Sight::Resting, cx);
    assert_eq!(focused(&mut win), Some((Role::MenuItemCheckBox, "Camera".to_owned())));
    win.simulate_keystrokes("up");
    win.run_until_parked();
    assert_eq!(
        focused(&mut win),
        Some((Role::MenuItemCheckBox, "Microphone".to_owned()))
    );
}

#[gpui::test]
fn the_camera_goes_with_a_window_to_another_display(cx: &mut TestAppContext) {
    let (model, _sent) = counts_with(ONE, "b w enter", cx);
    gives_a_frame(&model, cx);
    let [first, other] = second_display(&model, 1, cx);
    let shown_on =
        |cx: &mut TestAppContext| view(&model, cx).map(|mut win| win.update(|w, cx| w.display(cx).unwrap().id()));
    assert_eq!(shown_on(cx), Some(first));
    let moved = WindowBounds {
        id: "0x1".into(),
        output: OTHER.into(),
        bounds: Some([60, 70, 320, 240]),
        displays: two_displays(cx),
    };
    cx.update(|cx| crate::record::window_moved(&model, moved, cx));
    let on = shown_on(cx);
    assert!(on.is_none_or(|on| on == other), "it is on the wrong display meanwhile");
    cx.run_until_parked();
    assert_eq!(shown_on(cx), Some(other));
    let bubble = placed(&model, cx).bubble;
    let at = on_display(&mut view(&model, cx).unwrap());
    assert_eq!(at.origin, point(px((60 + bubble.x) as f32), px((70 + bubble.y) as f32)));
}

#[gpui::test]
fn a_machine_with_no_camera_has_no_row_for_one(cx: &mut TestAppContext) {
    let (model, _sent) = seen(&[], cx);
    hear(&model, recording(0), cx);
    cx.update(|cx| crate::record::toggle_menu(&model, cx));
    cx.run_until_parked();
    let menu = model
        .read_with(cx, |m, _| m.popover::<crate::record::menu::Menu>())
        .unwrap();
    let mut win = window(*menu, size(px(800.), px(600.)), cx);
    let tree = assert_window_tree(&mut win);
    assert!(tree.find(Role::MenuItemCheckBox, "Microphone").is_some());
    assert!(tree.find(Role::MenuItemCheckBox, "Camera").is_none());
}

#[gpui::test]
fn the_keyboard_moves_and_resizes_the_camera_on_the_display_and_in_the_video(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    cx.update(|cx| crate::record::toggle_menu(&model, cx));
    cx.run_until_parked();
    let menu = model
        .read_with(cx, |m, _| m.popover::<crate::record::menu::Menu>())
        .unwrap();
    let mut win = window(*menu, size(px(800.), px(600.)), cx);
    win.simulate_keystrokes("down down down down enter");
    win.run_until_parked();
    let tree = assert_window_tree(&mut win);
    assert!(tree.find(Role::Group, "Move camera").is_some(), "{:?}", tree.controls);
    let mut shown = view(&model, cx).unwrap();
    assert!(shown.debug_bounds("Camera ring").is_some(), "nothing shows what moves");
    for (keys, wanted) in [
        ("left", (566, 376, 200)),
        ("shift-up", (566, 316, 200)),
        ("shift-right", (600, 316, 200)),
        ("down", (600, 326, 200)),
        ("-", (608, 334, 184)),
    ] {
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        let Bubble { x, y, side, of } = placed(&model, cx).bubble;
        assert_eq!(((x, y, side), of), (wanted, [800, 600]), "{keys}");
        let at = on_display(&mut shown);
        assert_eq!(at.origin, point(px(x as f32), px(y as f32)), "{keys}");
        assert_eq!(at.size.width, px(side as f32), "{keys}");
    }
    let place = "Camera 184 wide, 608 from the left and 334 from the top";
    assert!(assert_window_tree(&mut win).find(Role::Status, place).is_some());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none() && !m.recording.camera.placing));
    shown.simulate_event(gpui::MouseExitEvent::default());
    on_display(&mut shown);
    assert!(shown.debug_bounds("Camera ring").is_none());
}

#[gpui::test]
fn a_drag_moves_the_camera_under_the_pointer_and_its_rim_resizes_it(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    let mut win = view(&model, cx).unwrap();
    assert!(win.debug_bounds("Camera ring").is_none(), "it is ringed at rest");
    win.simulate_mouse_move(point(px(100.), px(100.)), None, Modifiers::default());
    assert!(win.debug_bounds("Camera ring").is_some());
    win.simulate_mouse_move(point(px(3.), px(3.)), None, Modifiers::default());
    assert!(win.debug_bounds("Camera ring").is_none(), "its corner is not it");
    let grip = point(px(90.), px(110.));
    let pressed = on_display(&mut win).origin;
    win.simulate_mouse_down(grip, MouseButton::Left, Modifiers::default());
    for wanted in [(300., 200.), (120., 130.), (400., 300.), (110., 130.)] {
        let pointer = point(px(wanted.0), px(wanted.1));
        win.simulate_mouse_move(pointer - pressed, Some(MouseButton::Left), Modifiers::default());
        win.run_until_parked();
        assert_eq!(
            on_display(&mut win).origin + grip,
            pointer,
            "it is not under the pointer"
        );
        let bubble = placed(&model, cx).bubble;
        assert_eq!(
            on_display(&mut win).origin,
            point(px(bubble.x as f32), px(bubble.y as f32))
        );
    }
    let far = point(px(9000.), px(-9000.));
    win.simulate_mouse_up(far - pressed, MouseButton::Left, Modifiers::default());
    win.run_until_parked();
    let at = on_display(&mut win);
    assert_eq!(at.origin, point(px(600.), px(0.)), "it leaves what is recorded");
    win.simulate_mouse_move(point(px(50.), px(50.)), None, Modifiers::default());
    win.run_until_parked();
    assert_eq!(on_display(&mut win), at, "it follows a pointer that let go");

    win.simulate_mouse_down(point(px(100.), px(196.)), MouseButton::Left, Modifiers::default());
    win.simulate_mouse_move(point(px(100.), px(170.)), Some(MouseButton::Left), Modifiers::default());
    win.run_until_parked();
    win.simulate_mouse_up(point(px(100.), px(150.)), MouseButton::Left, Modifiers::default());
    win.run_until_parked();
    let shrunk = on_display(&mut win);
    assert_eq!((shrunk.size.width, shrunk.center()), (px(100.), at.center()));
    win.simulate_event(ScrollEvent {
        position: point(px(50.), px(50.)),
        delta: ScrollDelta::Lines(point(0., 3.)),
        ..Default::default()
    });
    win.run_until_parked();
    assert!(on_display(&mut win).size.width > shrunk.size.width);
}

#[gpui::test]
fn the_camera_stays_in_a_window_that_moves_and_resizes_and_in_a_region(cx: &mut TestAppContext) {
    let (model, sent) = counts_with(ONE, "b w enter", cx);
    let target = Recorded::Window { id: "0x1".into() };
    let Ok(Request::Camera { stage, shown, .. }) = sent.try_recv() else {
        panic!("no camera is asked for");
    };
    assert_eq!(
        stage,
        Stage::Before {
            target: target.clone(),
            pointer: true
        }
    );
    assert_eq!(shown.bubble.of, [320, 240]);
    gives_a_frame(&model, cx);
    let moves = |bounds: Option<[i32; 4]>, cx: &mut TestAppContext| {
        for id in ["0x9", "0x1"] {
            let bounds = if id == "0x1" { bounds } else { Some([1, 1, 1, 1]) };
            let output = OUTPUT.into();
            let window = WindowBounds {
                id: id.into(),
                output,
                bounds,
                displays: Vec::new(),
            };
            cx.update(|cx| crate::record::window_moved(&model, window, cx));
        }
        cx.run_until_parked();
    };
    let mut win = view(&model, cx).unwrap();
    for [x, y, width, height] in [
        [100, 80, 320, 240],
        [300, 200, 320, 240],
        [300, 200, 90, 400],
        [10, 0, 500, 60],
    ] {
        moves(Some([x, y, width, height]), cx);
        let bubble = placed(&model, cx).bubble;
        assert_eq!(bubble.of, [width, height]);
        assert!(bubble.x >= 0 && bubble.y >= 0);
        assert!(
            bubble.x + bubble.side <= width && bubble.y + bubble.side <= height,
            "{bubble:?}"
        );
        let at = on_display(&mut win);
        assert_eq!(at.origin, point(px((x + bubble.x) as f32), px((y + bubble.y) as f32)));
    }
    let before = on_display(&mut win);
    moves(None, cx);
    assert_eq!(on_display(&mut win), before);

    let (model, sent) = seen(ONE, cx);
    let region = Recorded::Region {
        output: OUTPUT.into(),
        x: 40,
        y: 50,
        width: 300,
        height: 100,
    };
    let mut running = recording(0);
    if let State::Recording { target, .. } = &mut running {
        *target = region;
    }
    hear(&model, running, cx);
    model.update(cx, |m, _| {
        m.recording.area = Some(Area {
            display: size(px(800.), px(600.)),
            recorded: None,
        });
    });
    cx.update(|cx| crate::record::tell(&model, Input::Camera(Some("a".into())), cx));
    gives_a_frame(&model, cx);
    let Ok(Request::Camera { shown, .. }) = sent.try_recv() else {
        panic!("no camera is asked for");
    };
    assert_eq!(shown.bubble.of, [300, 100]);
    let at = on_display(&mut view(&model, cx).unwrap());
    let inside = Bounds::new(point(px(40.), px(50.)), size(px(300.), px(100.)));
    assert_eq!(at.intersect(&inside), at);
}

#[gpui::test]
fn what_an_earlier_camera_says_is_not_heard(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    let turn = turn(&model, cx);
    for sight in [Sight::Lost, Sight::Closed(None), Sight::Resting] {
        cx.update(|cx| crate::record::heard(&model, Event::Camera(turn - 1, sight), cx));
        cx.run_until_parked();
        assert_eq!(camera(&model, cx), Some(Watching::On));
    }
    says(&model, Sight::Closed(None), cx);
    assert!(camera(&model, cx).is_none() && view(&model, cx).is_none());
}

#[gpui::test]
fn both_signs_fit_the_mark_beside_its_time_and_stop_on_every_display(cx: &mut TestAppContext) {
    for (width, seconds) in [
        (320., 5),
        (320., 4000),
        (480., 4000),
        (800., 5),
        (800., 4000),
        (1920., 4000),
    ] {
        for pixels in text_sizes::WALK {
            let (model, _sent) = runs(cx);
            text_sizes::set(&model, pixels, cx);
            hear(&model, heard(seconds * 1000, false, Source::On), cx);
            let _bar = bar(&model, width, cx);
            let (_, mut mark) = marked(&model, cx).unwrap();
            settle(&mut mark, width);
            let case = format!("{seconds} s, {pixels} px at {width}");
            let parts = ["Camera sign", "Microphone sign", "Recorded time", "Stop pill"];
            let parts = parts.map(|part| mark.debug_bounds(part).unwrap_or_else(|| panic!("no {part}, {case}")));
            let pill = mark.debug_bounds("Recording mark").unwrap();
            for pair in parts.windows(2) {
                assert!(pair[0].right() <= pair[1].left(), "{case}: {parts:?}");
            }
            assert!(
                parts[0].left() >= pill.left() + px(2.) && parts[3].right() <= pill.right(),
                "{case}: {parts:?} in {pill:?}"
            );
        }
    }
}

#[gpui::test]
fn the_camera_is_as_sharp_as_its_display_as_soon_as_that_is_known(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    let win = view(&model, cx).unwrap();
    for (scale, pixels) in [(1., 200), (1.5, 300), (3., 600)] {
        win.simulate_scale_factor_change(scale);
        win.run_until_parked();
        assert_eq!(placed(&model, cx).pixels, pixels, "at {scale}");
    }
}

#[gpui::test]
fn a_picture_of_the_camera_counts_as_seen_once_it_was_shown(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    let unseen =
        |cx: &TestAppContext| model.read_with(cx, |m, _| m.recording.camera.mirror.as_ref().unwrap().has_unseen());
    let mut win = view(&model, cx).unwrap();
    for _ in 0..3 {
        win.simulate_presentation();
    }
    assert!(!unseen(cx));
    gives_a_frame(&model, cx);
    for _ in 0..3 {
        win.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.refresh();
        });
        cx.run_until_parked();
    }
    assert!(unseen(cx), "it was drawn and not shown");
    for _ in 0..2 {
        win.simulate_presentation();
    }
    assert!(!unseen(cx));
    gives_a_frame(&model, cx);
    assert!(unseen(cx));
    model.update(cx, |m, _| {
        let camera = &mut m.recording.camera;
        camera.window = camera.window.map(|(window, _)| (window, Some(DisplayId::new(99))));
    });
    cx.update(|cx| crate::record::camera::arrange(&model, |_, _| {}, cx));
    cx.run_until_parked();
    assert!(view(&model, cx).is_some());
    assert!(!unseen(cx), "a bubble that went leaves its picture owed");
    gives_a_frame(&model, cx);
    says(&model, Sight::Lost, cx);
    gives_a_frame(&model, cx);
    assert!(!unseen(cx), "a picture nobody shows is owed");
}

#[gpui::test]
fn the_camera_stays_on_a_display_that_changes_its_scale_and_where_it_is_in_the_video(cx: &mut TestAppContext) {
    let region = Recorded::Region {
        output: OUTPUT.into(),
        x: 900,
        y: 100,
        width: 1000,
        height: 900,
    };
    for (target, now) in [
        (Recorded::Display { output: OUTPUT.into() }, [0, 0, 1280, 720]),
        (region, [900, 100, 380, 620]),
    ] {
        let (model, _sent) = seen(ONE, cx);
        let mut running = recording(0);
        if let State::Recording { target: recorded, .. } = &mut running {
            *recorded = target;
        }
        hear(&model, running, cx);
        model.update(cx, |m, _| {
            m.recording.area = Some(Area {
                display: size(px(1920.), px(1080.)),
                recorded: None,
            });
        });
        cx.update(|cx| crate::record::tell(&model, Input::Camera(Some("a".into())), cx));
        gives_a_frame(&model, cx);
        let share = |cx: &TestAppContext| {
            let Bubble { x, y, side, of } = placed(&model, cx).bubble;
            [
                f64::from(x) / f64::from(of[0] - side),
                f64::from(y) / f64::from(of[1] - side),
            ]
        };
        let (_, mut mark) = marked(&model, cx).unwrap();
        settle(&mut mark, 1920.);
        cx.run_until_parked();
        let before = share(cx);
        let reply = json!({"reply": "outputs", "outputs": [{
            "name": OUTPUT, "width": 1920, "height": 1080, "refresh": 60000, "x": 0, "y": 0, "scale": 180,
        }]});
        let replies: &'static [&'static str] = Box::leak(Box::new([&*reply.to_string().leak()]));
        let (adapter, _peer) = scripted(vec![(r#"{"op":"outputs"}"#, replies)]);
        model.update(cx, |m, _| {
            m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
        });
        settle(&mut mark, 1280.);
        cx.run_until_parked();
        let bubble = placed(&model, cx).bubble;
        assert_eq!(bubble.of, [now[2], now[3]], "the video is told of another place");
        let after = share(cx);
        for (before, after) in before.into_iter().zip(after) {
            assert!((before - after).abs() < 0.01, "{before} and {after}");
        }
        let at = on_display(&mut view(&model, cx).unwrap());
        assert_eq!(
            at.origin,
            point(px((now[0] + bubble.x) as f32), px((now[1] + bubble.y) as f32))
        );
        let display = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(720.)));
        assert_eq!(at.intersect(&display), at, "it is off the display");
    }
}

#[gpui::test]
fn a_camera_with_no_display_to_go_on_is_let_go_of_once_that_was_looked_up(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    says(&model, Sight::Resting, cx);
    says(&model, Sight::Opening(1), cx);
    let _displays = second_display(&model, 1, cx);
    model.update(cx, |m, cx| {
        m.recording.place = Some(crate::recorder::Place {
            output: OUTPUT.into(),
            display: None,
        });
        m.recording.finding = Some(cx.background_executor().spawn(std::future::pending()));
    });
    gives_a_frame(&model, cx);
    assert!(
        holds(&model, cx) && view(&model, cx).is_none(),
        "it does not wait for the lookup"
    );
    model.update(cx, |m, _| m.recording.finding = None);
    gives_a_frame(&model, cx);
    assert!(!holds(&model, cx), "it films a person who does not see themselves");
    assert!(signed(&model, cx));
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let said = assert_window_tree(&mut window(notice, size(px(384.), px(72.)), cx));
    assert!(
        said.find(Role::Status, "The camera could not be shown. Try again.")
            .is_some()
    );
}

#[gpui::test]
fn the_agents_recording_has_no_camera_and_the_persons_has_it_as_soon_as_theirs_runs(cx: &mut TestAppContext) {
    let (model, sent) = seen(ONE, cx);
    titled(&model, "Fix the login", cx);
    let mut win = choosing(&model, on(&[]), cx);
    hear(&model, for_a_thread(recording(5_000)), cx);
    for key in ["b", "ctrl-a"] {
        win.simulate_keystrokes(key);
        win.run_until_parked();
    }
    assert!(waits_for(&model, Layer::Countdown, cx));
    assert!(
        !holds(&model, cx) && sent.try_recv().is_err(),
        "it asks for a camera that is refused"
    );
    counting(&model, cx).unwrap().simulate_keystrokes("escape");
    cx.run_until_parked();

    cx.update(|cx| crate::record::toggle_menu(&model, cx));
    cx.run_until_parked();
    let mut rows = menu(&model, 1280., cx).unwrap();
    let tree = assert_window_tree(&mut rows);
    let names: Vec<_> = tree.controls.iter().map(|control| control.name.as_str()).collect();
    assert!(names.contains(&"Stop and save"), "{names:?}");
    assert!(
        !names.iter().any(|name| name.to_lowercase().contains("camera")),
        "{names:?}"
    );
    rows.simulate_keystrokes("escape");
    cx.run_until_parked();

    let mut win = choosing_beside(&model, on(&[]), cx);
    for key in ["b", "ctrl-a"] {
        win.simulate_keystrokes(key);
        win.run_until_parked();
    }
    counting(&model, cx).unwrap().simulate_keystrokes("enter");
    cx.run_until_parked();
    let request = sent.try_recv().unwrap();
    assert!(matches!(request, Request::Start { .. }), "{request:?}");
    for state in [State::Saving, State::Idle, recording(0)] {
        assert!(sent.try_recv().is_err());
        hear(&model, state, cx);
    }
    cx.update(|cx| crate::record::heard(&model, Event::Answered(request, Ok(())), cx));
    cx.run_until_parked();
    let request = sent.try_recv().unwrap();
    let Request::Camera { camera, stage, .. } = request else {
        panic!("{request:?}");
    };
    assert_eq!((camera.as_str(), stage), ("a", Stage::During { id: 1 }));
    gives_a_frame(&model, cx);
    assert!(view(&model, cx).is_some(), "the person does not see themselves");
}

fn beside_the_drawer(model: &Entity<Model>, fraction: Option<f64>, popped: bool, cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let display = cx.update(|cx| cx.primary_display().unwrap().id());
    let place = Bounds::new(Point::default(), size(px(800.), px(600.)));
    cx.simulate_display_geometry_change(display, place, None);
    model.update(cx, |m, _| {
        m.drawer_place.fraction = fraction;
        m.drawer_place.popped = popped;
    });
    toggle_the_drawer(model, cx);
    assert!(model.read_with(cx, |m, _| m.agent_window.is_some()));
}

fn toggle_the_drawer(model: &Entity<Model>, cx: &mut TestAppContext) {
    let summon = Summon {
        output: OUTPUT.into(),
        width: 800.,
        keyboard: true,
    };
    cx.update(|cx| crate::drawer::summoned(model, summon, cx));
    cx.run_until_parked();
}

fn records_with_the_camera(model: &Entity<Model>, target: Recorded, cx: &mut TestAppContext) {
    let mut running = recording(0);
    if let State::Recording { target: recorded, .. } = &mut running {
        *recorded = target;
    }
    hear(model, running, cx);
    model.update(cx, |m, _| {
        m.recording.area = Some(Area {
            display: size(px(800.), px(600.)),
            recorded: None,
        });
    });
    cx.update(|cx| crate::record::tell(model, Input::Camera(Some("a".into())), cx));
}

fn starts(model: &Entity<Model>, corner: (i32, i32), cx: &mut TestAppContext) -> (i32, i32, i32) {
    gives_a_frame(model, cx);
    let Bubble { x, y, side, .. } = placed(model, cx).bubble;
    let at = on_display(&mut view(model, cx).expect("the person does not see themselves"));
    let wanted = point(px((corner.0 + x) as f32), px((corner.1 + y) as f32));
    assert_eq!((at.origin, at.size.width), (wanted, px(side as f32)));
    (x + side, y + side, side)
}

#[gpui::test]
fn the_camera_starts_clear_of_the_drawer_at_any_width_and_stays_when_that_goes(cx: &mut TestAppContext) {
    for (fraction, popped, right) in [
        (None, false, 436),
        (Some(0.5), false, 376),
        (Some(0.75), false, 200),
        (Some(0.85), false, 776),
        (None, true, 776),
    ] {
        let (model, sent) = seen(ONE, cx);
        beside_the_drawer(&model, fraction, popped, cx);
        let mut win = choosing(&model, on(&[]), cx);
        win.simulate_keystrokes("b");
        win.simulate_keystrokes("ctrl-a");
        win.run_until_parked();
        let Ok(Request::Camera { shown, .. }) = sent.try_recv() else {
            panic!("no camera is asked for");
        };
        let case = format!("{fraction:?}, popped out {popped}");
        assert_eq!(
            (shown.bubble.x + shown.bubble.side, shown.bubble.y),
            (right, 376),
            "{case}"
        );
        assert_eq!(starts(&model, (0, 0), cx), (right, 576, 200), "{case}");
        counting(&model, cx).unwrap().simulate_keystrokes("enter");
        cx.run_until_parked();
        hear(&model, recording(0), cx);
        toggle_the_drawer(&model, cx);
        assert_eq!(
            starts(&model, (0, 0), cx),
            (right, 576, 200),
            "{case}: it follows the drawer"
        );
    }
}

#[gpui::test]
fn a_camera_that_shows_already_stays_where_it_is_when_the_drawer_opens(cx: &mut TestAppContext) {
    let (model, _sent) = runs(cx);
    beside_the_drawer(&model, None, false, cx);
    assert_eq!(starts(&model, (0, 0), cx), (776, 576, 200));
    says(&model, Sight::Resting, cx);
    assert_eq!(starts(&model, (0, 0), cx), (776, 576, 200), "a pause moves it");
}

#[gpui::test]
fn a_drawer_that_goes_before_the_camera_gives_a_picture_leaves_it_the_usual_corner(cx: &mut TestAppContext) {
    let (model, _sent) = seen(ONE, cx);
    beside_the_drawer(&model, None, false, cx);
    records_with_the_camera(&model, Recorded::Display { output: OUTPUT.into() }, cx);
    toggle_the_drawer(&model, cx);
    assert_eq!(starts(&model, (0, 0), cx), (776, 576, 200));
}

#[gpui::test]
fn a_camera_whose_display_is_found_late_has_one_place_on_the_desktop_and_in_the_video(cx: &mut TestAppContext) {
    let (model, _sent) = seen(ONE, cx);
    beside_the_drawer(&model, None, false, cx);
    let [first, _] = second_display(&model, 2, cx);
    records_with_the_camera(&model, Recorded::Display { output: OUTPUT.into() }, cx);
    let place = |display| crate::recorder::Place {
        output: OUTPUT.into(),
        display,
    };
    model.update(cx, |m, cx| {
        m.recording.place = Some(place(None));
        m.recording.finding = Some(cx.background_executor().spawn(std::future::pending()));
    });
    gives_a_frame(&model, cx);
    assert!(view(&model, cx).is_none(), "it does not wait for the lookup");
    toggle_the_drawer(&model, cx);
    model.update(cx, |m, _| {
        m.recording.finding = None;
        m.recording.place = Some(place(Some(first)));
    });
    let (on_the_desktop, in_the_video) = cx.update(|cx| {
        crate::record::camera::place(&model, cx);
        let (window, _) = model.read(cx).recording.camera.window.unwrap();
        let (top, _, _, left) = window.update(cx, |_, w, _| w.layer_margin().unwrap()).unwrap();
        let bubble = model
            .read(cx)
            .recording
            .camera
            .mirror
            .as_ref()
            .unwrap()
            .shown()
            .unwrap()
            .bubble;
        (point(left, top), point(px(bubble.x as f32), px(bubble.y as f32)))
    });
    assert_eq!(on_the_desktop, in_the_video);
    cx.run_until_parked();
    assert_eq!(starts(&model, (0, 0), cx), (776, 576, 200));
}

#[gpui::test]
fn a_camera_turned_on_again_is_clear_of_the_drawer_or_where_the_person_put_it(cx: &mut TestAppContext) {
    for (moved, wanted) in [(false, (436, 576, 200)), (true, (766, 576, 200))] {
        let (model, _sent) = seen(ONE, cx);
        records_with_the_camera(&model, Recorded::Display { output: OUTPUT.into() }, cx);
        assert_eq!(starts(&model, (0, 0), cx), (776, 576, 200));
        cx.update(|cx| {
            let by = if moved { px(10.) } else { px(0.) };
            crate::record::camera::arrange(
                &model,
                |spot, area| spot.move_to(spot.bounds(area).origin - point(by, px(0.)), area),
                cx,
            );
            crate::record::tell(&model, Input::Camera(None), cx);
        });
        cx.run_until_parked();
        beside_the_drawer(&model, None, false, cx);
        cx.update(|cx| crate::record::tell(&model, Input::Camera(Some("a".into())), cx));
        cx.run_until_parked();
        assert_eq!(starts(&model, (0, 0), cx), wanted, "moved by the person: {moved}");
    }
}

#[gpui::test]
fn a_recording_of_something_else_does_not_keep_the_place_of_the_last_camera(cx: &mut TestAppContext) {
    let (model, _sent) = counts_with(ONE, "b ctrl-a", cx);
    assert_eq!(starts(&model, (0, 0), cx), (776, 576, 200));
    beside_the_drawer(&model, None, false, cx);
    let region = Recorded::Region {
        output: OUTPUT.into(),
        x: 100,
        y: 80,
        width: 640,
        height: 500,
    };
    records_with_the_camera(&model, region, cx);
    assert_eq!(starts(&model, (100, 80), cx), (336, 476, 166));
}

#[gpui::test]
fn a_drawer_that_opens_before_the_camera_gives_a_picture_does_not_hide_it(cx: &mut TestAppContext) {
    let (model, _sent) = seen(ONE, cx);
    records_with_the_camera(&model, Recorded::Display { output: OUTPUT.into() }, cx);
    beside_the_drawer(&model, None, false, cx);
    assert_eq!(starts(&model, (0, 0), cx), (436, 576, 200));
}

#[gpui::test]
fn the_camera_in_a_region_or_a_window_starts_clear_of_the_drawer_where_there_is_room(cx: &mut TestAppContext) {
    for ([x, y, width, height], wanted) in [
        ([100, 80, 640, 500], (336, 476, 166)),
        ([40, 50, 300, 300], (276, 276, 100)),
        ([420, 50, 300, 300], (276, 276, 100)),
        ([300, 400, 480, 480], (160, 176, 160)),
        ([-200, 80, 800, 300], (636, 276, 100)),
    ] {
        let region = Recorded::Region {
            output: OUTPUT.into(),
            x,
            y,
            width,
            height,
        };
        let on_it = x >= 0 && x + width <= 800 && y + height <= 600;
        for target in [region, Recorded::Window { id: "0x1".into() }] {
            let is_window = matches!(target, Recorded::Window { .. });
            if !is_window && !on_it {
                continue;
            }
            let (model, _sent) = seen(ONE, cx);
            beside_the_drawer(&model, None, false, cx);
            records_with_the_camera(&model, target, cx);
            if is_window {
                let there = WindowBounds {
                    id: "0x1".into(),
                    output: OUTPUT.into(),
                    bounds: Some([x, y, width, height]),
                    displays: Vec::new(),
                };
                cx.update(|cx| crate::record::window_moved(&model, there, cx));
            }
            assert_eq!(
                starts(&model, (x, y), cx),
                wanted,
                "{x},{y} {width}x{height}, a window: {is_window}"
            );
        }
    }
}

#[gpui::test]
fn a_window_across_two_displays_has_the_camera_clear_of_a_drawer_on_the_one_it_starts_on(cx: &mut TestAppContext) {
    for (window, corner, wanted) in [
        ([200, 100, 620, 400], (200, 100), (236, 376, 133)),
        ([600, 100, 600, 400], (-200, 100), (576, 376, 133)),
    ] {
        let (model, _sent) = seen(ONE, cx);
        beside_the_drawer(&model, None, false, cx);
        let [first, _] = second_display(&model, 2, cx);
        let place = Bounds::new(point(px(1760.), px(0.)), size(px(800.), px(600.)));
        cx.simulate_display_geometry_change(first, place, None);
        records_with_the_camera(&model, Recorded::Window { id: "0x1".into() }, cx);
        let mut displays = two_displays(cx);
        displays[0].bounds = [1760, 0, 800, 600];
        let across = WindowBounds {
            id: "0x1".into(),
            output: OUTPUT.into(),
            bounds: Some(window),
            displays,
        };
        cx.update(|cx| crate::record::window_moved(&model, across, cx));
        cx.run_until_parked();
        assert_eq!(starts(&model, corner, cx), wanted, "{window:?}");
    }
}

#[gpui::test]
fn a_click_on_the_camera_in_a_window_of_another_size_does_not_move_it(cx: &mut TestAppContext) {
    let (model, _sent) = seen(ONE, cx);
    records_with_the_camera(&model, Recorded::Window { id: "0x1".into() }, cx);
    for width in 400..440 {
        let there = WindowBounds {
            id: "0x1".into(),
            output: OUTPUT.into(),
            bounds: Some([0, 0, width, 300]),
            displays: Vec::new(),
        };
        cx.update(|cx| {
            crate::record::window_moved(&model, there, cx);
            crate::record::camera::arrange(&model, |spot, area| spot.move_to(spot.bounds(area).origin, area), cx);
        });
        assert!(!model.read_with(cx, |m, _| m.recording.camera.arranged), "{width}");
    }
}

#[gpui::test]
fn a_drawer_on_another_display_leaves_the_camera_in_its_corner(cx: &mut TestAppContext) {
    let (model, _sent) = seen(ONE, cx);
    beside_the_drawer(&model, None, false, cx);
    let _displays = second_display(&model, 2, cx);
    let mut other = recording(0);
    if let State::Recording { target, .. } = &mut other {
        *target = Recorded::Display { output: OTHER.into() };
    }
    hear(&model, other, cx);
    cx.update(|cx| crate::record::tell(&model, Input::Camera(Some("a".into())), cx));
    cx.run_until_parked();
    assert_eq!(starts(&model, (0, 0), cx), (1256, 776, 200));
}
