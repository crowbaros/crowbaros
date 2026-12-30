// SPDX-License-Identifier: MIT
use super::agent_workspaces::{id_of, open_drawer, open_threads_window_and_toplevel, reply, snapshot};
use crate::common::{self, Compositor, agent_ops::LeverOpsHarness, control::Control, json::Json};
use crowbar_compositor::InputSource;

const OK: &str = r#"{"reply":"ok"}"#;
const KEY_SUPER: u32 = 125;
const KEY_SHIFT: u32 = 42;
const KEY_2: u32 = 3;
const KEY_M: u32 = 50;
const BTN_LEFT: u32 = 0x110;
const AGENT: u32 = 0xff20_6040;

pub(super) fn open(preview: u64, thread: &str, window: &str) -> String {
    format!(r#"{{"op":"open_workspace_preview","preview":{preview},"thread":"{thread}","window":"{window}"}}"#)
}

pub(super) fn frame(preview: u64) -> String {
    format!(r#"{{"op":"workspace_preview","preview":{preview},"width":160}}"#)
}

pub(super) fn press(compositor: &Compositor, source: InputSource) {
    compositor.with(move |state| {
        state.handle_key_from(source, 28, true, 1);
        state.handle_key_from(source, 28, false, 2);
    });
}

pub(super) fn refused(control: &mut Control, request: &str) {
    let answer = Json::read(&reply(control, request));
    assert_eq!(answer.field("reply").text(), "error");
    assert!(answer.get("rgb").is_none());
}

pub(super) fn check_pixels(control: &mut Control, preview: u64, wanted: &str, absent: &[&str]) {
    let answer = Json::read(&reply(control, &frame(preview)));
    assert_eq!(answer.field("reply").text(), "workspace_preview");
    assert_eq!(answer.field("preview"), &Json::Number(preview as i64));
    assert_eq!(answer.field("width"), &Json::Number(160));
    assert_eq!(answer.field("height"), &Json::Number(100));
    let pixels = answer.field("rgb").text().as_bytes();
    assert_eq!(pixels.len(), 160 * 100 * 6);
    assert!(pixels.as_chunks::<6>().0.iter().any(|rgb| rgb == wanted.as_bytes()));
    for colour in absent {
        assert!(
            !pixels.as_chunks::<6>().0.iter().any(|rgb| rgb == colour.as_bytes()),
            "{colour}"
        );
    }
}

#[test]
fn workspace_previews_follow_two_children_only_on_the_connection_and_press_that_opened_each() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut other = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (mut first, page) = open_threads_window_and_toplevel(&mut harness, "one", "First");
    harness.thread("two");
    let mut second = common::connect(&harness.sockets["two"].path).unwrap();
    second
        .open_toplevel("Second", "files", (400, 300), 0xff23_8430)
        .unwrap();
    second.roundtrip().unwrap();
    let mut mine = compositor.app();
    mine.open_toplevel("Mine", "foot", (600, 500), 0xff73_0618).unwrap();
    mine.roundtrip().unwrap();
    let desk = snapshot(&mut control);
    let one = id_of(&desk, "First");
    let two = id_of(&desk, "Second");
    let left = open(1, "one", &one);
    let right = open(2, "two", &two);
    refused(&mut control, &left);
    let _drawer = open_drawer(&compositor, &mut control);
    for source in [InputSource::Agent, InputSource::Virtual] {
        press(&compositor, source);
        refused(&mut control, &left);
    }
    for wrong in [open(1, "one", &two), open(1, "one", &id_of(&desk, "Mine"))] {
        press(&compositor, InputSource::Human);
        refused(&mut control, &wrong);
    }
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut control, &left), OK);
    refused(&mut control, &right);
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut control, &right), OK);
    refused(&mut other, &frame(1));
    refused(&mut other, &frame(2));
    check_pixels(&mut control, 1, "d06010", &["238430", "730618", "101018"]);
    check_pixels(&mut control, 2, "238430", &["d06010", "730618", "101018"]);
    let edited = first.shm_buffer((400, 300), 0xff74_0470).unwrap();
    first.show(page.surface, Some(&edited)).unwrap();
    first.roundtrip().unwrap();
    check_pixels(&mut control, 1, "740470", &["d06010", "238430", "730618"]);
    assert_eq!(
        reply(&mut control, r#"{"op":"close_workspace_preview","preview":1}"#),
        OK
    );
    refused(&mut control, &frame(1));
    check_pixels(&mut control, 2, "238430", &["740470", "730618"]);
    compositor.with(|state| state.lock("test"));
    refused(&mut control, &frame(2));
    compositor.with(crowbar_compositor::State::unlock);
    refused(&mut control, &frame(2));
    refused(&mut control, &right);
}

fn ended(control: &mut Control, number: u64, unavailable: bool) {
    loop {
        let message = Json::read(&control.message());
        if message.get("event") == Some(&Json::String("workspace_preview_ended".into())) {
            assert_eq!(message.field("preview"), &Json::Number(number as i64));
            assert_eq!(message.field("unavailable"), &Json::Bool(unavailable));
            return;
        }
    }
}

#[test]
fn workspace_preview_keeps_showing_permitted_windows_as_they_join_and_leave() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _page = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _drawer = open_drawer(&compositor, &mut control);
    let request = open(1, "one", &id_of(&snapshot(&mut control), "Page"));
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut control, &request), OK);
    let mut other = common::connect(&harness.sockets["one"].path).unwrap();
    other.open_toplevel("Notes", "files", (200, 100), 0xff23_8430).unwrap();
    other.roundtrip().unwrap();
    let id = id_of(&snapshot(&mut control), "Notes");
    check_pixels(&mut control, 1, "238430", &[]);
    for [hide, show] in [move_away_and_back(&id), minimize_and_restore(&id)] {
        assert_eq!(reply(&mut control, &hide), OK);
        check_pixels(&mut control, 1, "d06010", &["238430"]);
        assert_eq!(reply(&mut control, &show), OK);
        check_pixels(&mut control, 1, "238430", &[]);
    }
}

#[test]
fn workspace_preview_ends_when_a_foreign_dialog_joins_even_if_the_anchor_stays() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (mut owner, page) = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let (_, handle) = super::xdg_foreign::export(&mut owner, &page);
    let mut person = compositor.app();
    let imported = super::xdg_foreign::import(&mut person, &handle);
    let _drawer = open_drawer(&compositor, &mut control);
    let request = open(1, "one", &id_of(&snapshot(&mut control), "Page"));
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut control, &request), OK);
    check_pixels(&mut control, 1, "d06010", &["008000"]);
    let _dialog = super::xdg_foreign::open_dialog(&mut person, imported, "Picker", (200, 150));
    ended(&mut control, 1, true);
    refused(&mut control, &frame(1));
    assert_eq!(reply(&mut control, r#"{"op":"focus_agent"}"#), OK);
    press(&compositor, InputSource::Human);
    refused(&mut control, &request);
}

#[test]
fn workspace_preview_is_revocable_without_any_share_and_cannot_follow_a_window_out_or_back() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut other = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (owner, _page) = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _drawer = open_drawer(&compositor, &mut control);
    let id = id_of(&snapshot(&mut control), "Page");
    let before = reply(&mut control, r#"{"op":"list_shares"}"#);
    let grant = |control: &mut Control, number| {
        assert_eq!(reply(control, r#"{"op":"focus_agent"}"#), OK);
        press(&compositor, InputSource::Human);
        assert_eq!(reply(control, &open(number, "one", &id)), OK);
        check_pixels(control, number, "d06010", &[]);
    };
    grant(&mut control, 1);
    assert_eq!(reply(&mut control, r#"{"op":"list_shares"}"#), before);
    assert_eq!(reply(&mut other, r#"{"op":"revoke_share","thread":"one"}"#), OK);
    ended(&mut control, 1, false);
    refused(&mut control, &frame(1));
    refused(&mut control, &open(2, "one", &id));
    grant(&mut control, 2);
    let take = format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#);
    assert_eq!(reply(&mut other, &take), OK);
    ended(&mut control, 2, false);
    refused(&mut control, &frame(2));
    let put_back = format!(r#"{{"op":"return_window","id":"{id}"}}"#);
    assert_eq!(reply(&mut other, &put_back), OK);
    refused(&mut control, &frame(2));
    grant(&mut control, 3);
    assert_eq!(reply(&mut other, r#"{"op":"stop_agent"}"#), OK);
    ended(&mut control, 3, false);
    refused(&mut control, &frame(3));
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut control, r#"{"op":"resume_agent"}"#), OK);
    refused(&mut control, &frame(3));
    grant(&mut control, 4);
    drop(owner);
    ended(&mut control, 4, false);
    refused(&mut control, &frame(4));
}

#[test]
fn workspace_preview_only_answers_bounded_requests_until_the_drawer_disappears() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (_owner, _page) = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let drawer = open_drawer(&compositor, &mut control);
    let id = id_of(&snapshot(&mut control), "Page");
    press(&compositor, InputSource::Human);
    refused(&mut control, &open(0, "one", &id));
    assert_eq!(reply(&mut control, &open(1, "one", &id)), OK);
    for width in ["0", "7", "193", "2147483647", "null", "-1", r#""80""#] {
        refused(
            &mut control,
            &format!(r#"{{"op":"workspace_preview","preview":1,"width":{width}}}"#),
        );
    }
    refused(
        &mut control,
        r#"{"op":"workspace_preview","preview":1,"width":8,"thread":"one"}"#,
    );
    for width in [8, 9, 11, 12, 15, 191, 192] {
        let request = format!(r#"{{"op":"workspace_preview","preview":1,"width":{width}}}"#);
        let answer = Json::read(&reply(&mut control, &request));
        let height = (width * 5 + 4) / 8;
        assert_eq!(answer.field("width"), &Json::Number(width));
        assert_eq!(answer.field("height"), &Json::Number(height));
        assert_eq!(answer.field("rgb").text().len(), (width * height * 6) as usize);
    }
    drop(drawer);
    ended(&mut control, 1, false);
    let _another = open_drawer(&compositor, &mut control);
    refused(&mut control, &frame(1));
}

#[test]
fn workspace_preview_grants_are_bounded_and_do_not_survive_either_peer() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (_owner, _page) = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _drawer = open_drawer(&compositor, &mut control);
    let id = id_of(&snapshot(&mut control), "Page");
    for number in 1..=8 {
        press(&compositor, InputSource::Human);
        assert_eq!(reply(&mut control, &open(number, "one", &id)), OK);
    }
    press(&compositor, InputSource::Human);
    refused(&mut control, &open(9, "one", &id));
    assert_eq!(
        reply(&mut control, r#"{"op":"close_workspace_preview","preview":4}"#),
        OK
    );
    refused(&mut control, &open(1, "one", &id));
    assert_eq!(reply(&mut control, &open(9, "one", &id)), OK);
    check_pixels(&mut control, 9, "d06010", &[]);
    drop(control);
    let mut next = Control::connect(&compositor);
    refused(&mut next, &frame(9));
    refused(&mut next, &open(9, "one", &id));
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut next, &open(9, "one", &id)), OK);
    drop(harness);
    ended(&mut next, 9, false);
    let _replacement = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    refused(&mut next, &frame(9));
}

fn ended_before_refusal(control: &mut Control, preview: u64, mut successes: usize, unavailable: bool) {
    let mut events = 0;
    loop {
        let message = Json::read(&control.message());
        if let Some(answer) = message.get("reply") {
            if successes == 0 {
                assert_eq!(answer.text(), "error");
                assert!(message.get("rgb").is_none());
                assert_eq!(events, 1);
                return;
            }
            assert_eq!(answer.text(), "ok");
            successes -= 1;
        } else if message.get("event") == Some(&Json::String("workspace_preview_ended".into())) {
            assert_eq!(message.field("preview"), &Json::Number(preview as i64));
            assert_eq!(message.field("unavailable"), &Json::Bool(unavailable));
            events += 1;
        }
    }
}

#[test]
fn workspace_preview_revocation_by_lever_spares_a_sibling_with_no_shares() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _one = open_threads_window_and_toplevel(&mut harness, "one", "First");
    let _two = open_threads_window_and_toplevel(&mut harness, "two", "Second");
    let _drawer = open_drawer(&compositor, &mut control);
    let desk = snapshot(&mut control);
    for (number, thread, title) in [(1, "one", "First"), (2, "two", "Second")] {
        press(&compositor, InputSource::Human);
        assert_eq!(reply(&mut control, &open(number, thread, &id_of(&desk, title))), OK);
        check_pixels(&mut control, number, "d06010", &[]);
    }
    harness.lever.revoke_thread_shares("one").unwrap();
    control.send(&frame(1));
    ended_before_refusal(&mut control, 1, 0, false);
    check_pixels(&mut control, 2, "d06010", &[]);
}

pub(super) fn move_away_and_back(id: &str) -> [String; 2] {
    [
        format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#),
        format!(r#"{{"op":"return_window","id":"{id}"}}"#),
    ]
}

pub(super) fn minimize_and_restore(id: &str) -> [String; 2] {
    [
        format!(r#"{{"op":"minimize_window","id":"{id}"}}"#),
        format!(r#"{{"op":"focus_window","id":"{id}"}}"#),
    ]
}

#[test]
fn workspace_preview_cannot_survive_a_batched_move_away_and_back() {
    batched_loss(move_away_and_back);
}

#[test]
fn workspace_preview_cannot_survive_a_batched_minimize_and_restore() {
    batched_loss(minimize_and_restore);
}

fn batched_loss(actions: impl FnOnce(&str) -> [String; 2]) {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _owner = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _drawer = open_drawer(&compositor, &mut control);
    let id = id_of(&snapshot(&mut control), "Page");
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut control, &open(1, "one", &id)), OK);
    check_pixels(&mut control, 1, "d06010", &[]);
    batch_before_frame(&mut control, actions(&id), false);
}

pub(super) fn batch_before_frame(control: &mut Control, actions: [String; 2], unavailable: bool) {
    use std::io::Write;

    let mut batch = Vec::new();
    for request in actions.into_iter().chain([frame(1)]) {
        batch.extend_from_slice(&(request.len() as u32).to_be_bytes());
        batch.extend_from_slice(request.as_bytes());
    }
    control.stream.write_all(&batch).unwrap();
    ended_before_refusal(control, 1, 2, unavailable);
    refused(control, &frame(1));
}

pub(super) fn visibility(control: &mut Control, number: u64, visible: bool) {
    loop {
        let message = Json::read(&control.message());
        if message
            .get("event")
            .is_some_and(|name| name.text().starts_with("workspace_preview_"))
        {
            assert_eq!(message.field("event").text(), "workspace_preview_visibility");
            assert_eq!(message.field("preview"), &Json::Number(number as i64));
            assert_eq!(message.field("visible"), &Json::Bool(visible));
            return;
        }
    }
}

pub(super) fn paused(control: &mut Control, request: &str) {
    let answer = Json::read(&reply(control, request));
    assert_eq!(answer.field("reply").text(), "workspace_preview_paused");
    assert!(answer.get("rgb").is_none());
}

fn popped_agent(compositor: &Compositor) -> crowbar_probe::Client {
    let mut shell = compositor.shell();
    shell
        .open_toplevel("Agent", crowbar_compositor::agent::AGENT_APP_ID, (600, 500), AGENT)
        .unwrap();
    shell.roundtrip().unwrap();
    shell
}

fn picture(number: u64, x: i32, y: i32) -> String {
    format!(r#"{{"op":"workspace_preview_area","preview":{number},"x":{x},"y":{y},"width":160,"height":100}}"#)
}

fn popped_preview(compositor: &Compositor, control: &mut Control, number: u64, x: i32, y: i32) {
    let id = id_of(&snapshot(control), "Page");
    assert_eq!(reply(control, r#"{"op":"focus_agent"}"#), OK);
    press(compositor, InputSource::Human);
    assert_eq!(reply(control, &open(number, "one", &id)), OK);
    refused(control, &frame(number));
    assert_eq!(reply(control, &picture(number, x, y)), OK);
    check_pixels(control, number, "d06010", &[]);
}

#[test]
fn workspace_preview_cannot_survive_a_batched_switch_or_visit_that_hides_the_agent() {
    for away in [
        r#"{"op":"focus_workspace","id":2}"#,
        r#"{"op":"show_agent_workspace","thread":"one"}"#,
    ] {
        let compositor = Compositor::start();
        let mut control = Control::connect(&compositor);
        let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
        let _owner = open_threads_window_and_toplevel(&mut harness, "one", "Page");
        let _shell = popped_agent(&compositor);
        popped_preview(&compositor, &mut control, 1, 64, 56);
        batch_before_frame(
            &mut control,
            [away.into(), r#"{"op":"focus_workspace","id":1}"#.into()],
            false,
        );
        let page = id_of(&snapshot(&mut control), "Page");
        refused(&mut control, &open(2, "one", &page));
        popped_preview(&compositor, &mut control, 2, 64, 56);
    }
}

#[test]
fn workspace_preview_ends_when_the_popped_agent_is_minimized() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _owner = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _shell = popped_agent(&compositor);
    popped_preview(&compositor, &mut control, 1, 64, 56);
    compositor.chord(&[KEY_SUPER, KEY_M]);
    ended(&mut control, 1, false);
    assert!(compositor.with(|state| state.window_rects().is_empty()));
    assert_eq!(reply(&mut control, r#"{"op":"focus_agent"}"#), OK);
    refused(&mut control, &frame(1));
    popped_preview(&compositor, &mut control, 2, 64, 56);
}

#[test]
fn workspace_preview_cannot_follow_an_agent_moved_and_revealed_before_the_next_paint() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _owner = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _shell = popped_agent(&compositor);
    popped_preview(&compositor, &mut control, 1, 64, 56);
    compositor.with(|state| {
        let chord = [KEY_SUPER, KEY_SHIFT, KEY_2];
        for key in chord {
            state.handle_key(key, true, 1);
        }
        for key in chord.into_iter().rev() {
            state.handle_key(key, false, 2);
        }
        assert!(state.window_rects().is_empty());
        state.show_workspace(2);
        assert_eq!(state.window_rects().len(), 1);
    });
    control.send(&frame(1));
    ended_before_refusal(&mut control, 1, 0, false);
}

#[test]
fn workspace_preview_pauses_only_the_picture_on_the_display_showing_a_visit() {
    let compositor = Compositor::start();
    compositor.with(|state| state.add_output("TEST-2", common::OUTPUT_SIZE, 60_000));
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _owner = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _shell = popped_agent(&compositor);
    let edge = common::OUTPUT_SIZE.0;
    let start = compositor.with(|state| state.window_rects()[0]);
    compositor.pointer(start.x + 20, start.y + 20);
    compositor.key(KEY_SUPER, true);
    compositor.with(|state| state.pointer_button(BTN_LEFT, true, 0));
    compositor.pointer(edge - 280, start.y + 20);
    compositor.with(|state| state.pointer_button(BTN_LEFT, false, 0));
    compositor.key(KEY_SUPER, false);
    let drawer = compositor.with(|state| state.window_rects()[0]);
    assert_eq!(drawer.x, edge - 300);
    let y = drawer.y + 106;
    assert_eq!(compositor.screen(0).pixel(edge - 156, y), Some(AGENT));
    assert_eq!(compositor.screen(1).pixel(156, y), Some(AGENT));
    popped_preview(&compositor, &mut control, 1, 64, 56);
    popped_preview(&compositor, &mut control, 2, 376, 56);
    popped_preview(&compositor, &mut control, 3, 220, 240);
    compositor.pointer(edge - 210, y);
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"one"}"#),
        OK
    );
    assert!(!compositor.screen(0).pixels.contains(&AGENT));
    assert_eq!(compositor.screen(1).pixel(156, y), Some(AGENT));
    visibility(&mut control, 1, false);
    paused(&mut control, &frame(1));
    for number in [2, 3] {
        check_pixels(&mut control, number, "d06010", &[]);
    }
    assert_eq!(reply(&mut control, r#"{"op":"focus_workspace","id":1}"#), OK);
    visibility(&mut control, 1, true);
    assert_eq!(compositor.screen(0).pixel(edge - 156, y), Some(AGENT));
    check_pixels(&mut control, 1, "d06010", &[]);
}

#[test]
fn workspace_preview_pauses_when_another_window_covers_only_the_picture() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _owner = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _shell = popped_agent(&compositor);
    let area = |number, y| picture(number, 64, y);
    for (number, y) in [(1, 56), (2, 360)] {
        popped_preview(&compositor, &mut control, number, 64, y);
    }
    let mut other = Control::connect(&compositor);
    refused(&mut other, &area(1, 360));
    for bad in [
        area(1, -1),
        area(1, 65536),
        area(1, 56).replace("160", "0"),
        area(1, 56).replace("100", "null"),
    ] {
        refused(&mut control, &bad);
    }
    let mut app = compositor.app();
    app.open_toplevel("cover", "test.cover", (260, 180), 0xffc0_2020)
        .unwrap();
    app.roundtrip().unwrap();
    let rects = compositor.with(|state| state.window_rects());
    let drawer = rects[0];
    let overlap = drawer.intersection(&rects[1]);
    assert!(overlap.contains(drawer.x + 64, drawer.y + 56), "{rects:?}");
    assert!(overlap.contains(drawer.x + 223, drawer.y + 155), "{rects:?}");
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(drawer.x + 144, drawer.y + 106), Some(0xffc0_2020));
    assert_eq!(screen.pixel(drawer.x + 144, drawer.y + 410), Some(AGENT));
    visibility(&mut control, 1, false);
    paused(&mut control, &frame(1));
    check_pixels(&mut control, 2, "d06010", &["c02020"]);
    assert_eq!(reply(&mut control, &area(1, 280)), OK);
    visibility(&mut control, 1, true);
    check_pixels(&mut control, 1, "d06010", &["c02020"]);
    assert_eq!(reply(&mut control, &area(1, 56)), OK);
    visibility(&mut control, 1, false);
    drop(app);
    visibility(&mut control, 1, true);
    check_pixels(&mut control, 1, "d06010", &[]);
}

#[test]
fn workspace_preview_pauses_while_approval_is_covered() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _owner = open_threads_window_and_toplevel(&mut harness, "one", "Page");
    let _drawer = open_drawer(&compositor, &mut control);
    let id = id_of(&snapshot(&mut control), "Page");
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut control, &open(1, "one", &id)), OK);
    check_pixels(&mut control, 1, "d06010", &[]);
    compositor.with(|state| state.ask_set_covered(true));
    visibility(&mut control, 1, false);
    paused(&mut control, &frame(1));
    compositor.with(|state| state.ask_set_covered(false));
    visibility(&mut control, 1, true);
    check_pixels(&mut control, 1, "d06010", &[]);
}
