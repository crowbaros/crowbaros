// SPDX-License-Identifier: MIT
use super::agent_workspaces::{id_of, open_drawer, open_threads_window_and_toplevel, reply, snapshot};
use crate::common::{self, Compositor, agent_ops::LeverOpsHarness, control::Control, json::Json};
use crowbar_compositor::InputSource;

const OK: &str = r#"{"reply":"ok"}"#;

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

fn ended(control: &mut Control, number: u64) {
    loop {
        let message = Json::read(&control.message());
        if message.get("event") == Some(&Json::String("workspace_preview_ended".into())) {
            assert_eq!(message.field("preview"), &Json::Number(number as i64));
            return;
        }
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
    ended(&mut control, 1);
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
    ended(&mut control, 1);
    refused(&mut control, &frame(1));
    refused(&mut control, &open(2, "one", &id));
    grant(&mut control, 2);
    let take = format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#);
    assert_eq!(reply(&mut other, &take), OK);
    ended(&mut control, 2);
    refused(&mut control, &frame(2));
    let put_back = format!(r#"{{"op":"return_window","id":"{id}"}}"#);
    assert_eq!(reply(&mut other, &put_back), OK);
    refused(&mut control, &frame(2));
    grant(&mut control, 3);
    assert_eq!(reply(&mut other, r#"{"op":"stop_agent"}"#), OK);
    ended(&mut control, 3);
    refused(&mut control, &frame(3));
    press(&compositor, InputSource::Human);
    assert_eq!(reply(&mut control, r#"{"op":"resume_agent"}"#), OK);
    refused(&mut control, &frame(3));
    grant(&mut control, 4);
    drop(owner);
    ended(&mut control, 4);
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
    ended(&mut control, 1);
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
    ended(&mut next, 9);
    let _replacement = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    refused(&mut next, &frame(9));
}
