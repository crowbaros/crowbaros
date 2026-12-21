//! `xdg_activation_v1`: the window that answers the person's launch comes to
//! them, whichever process opened it, and nothing else does.

use crowbar_compositor::image::Image;
use crowbar_probe::{Client, Error, Toplevel};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        xdg_activation_v1::{xdg_activation_token_v1, xdg_activation_v1},
        xdg_shell::xdg_toplevel,
    },
};

use crate::common::{
    self, Compositor, OUTPUT_SIZE,
    agent_ops::LeverOpsHarness,
    control::{Control, launch_token},
    json::Json,
    keys_heard,
};

const KEY_A: u32 = 30;
const PERSON: u32 = 0xff20_4080;
const AGENTS: u32 = 0xffd0_6010;
const LAUNCHED: u32 = 0xff10_b050;
const APP: &str = "org.example.Browser";

struct Desk {
    compositor: Compositor,
    control: Control,
    person: Client,
    agents: Client,
    page: Toplevel,
    _lever: LeverOpsHarness,
}

/// The person's window with the keyboard, and a thread's two windows of an
/// app in its Agent's workspace.
fn desk() -> Desk {
    let compositor = Compositor::start();
    let control = Control::connect(&compositor);
    let mut lever = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    lever.thread("t-agent");
    let mut agents = common::connect(&lever.sockets["t-agent"].path).unwrap();
    agents.listen_to_keyboard().unwrap();
    let page = agents.open_toplevel("Page", APP, (400, 300), LAUNCHED).unwrap();
    agents.open_toplevel("Other", APP, (400, 300), AGENTS).unwrap();
    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    keys_heard(&mut person);
    keys_heard(&mut agents);
    Desk {
        compositor,
        control,
        person,
        agents,
        page,
        _lever: lever,
    }
}

fn reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let message = control.message();
        if message.starts_with(r#"{"reply":"#) {
            return message;
        }
    }
}

fn launch(control: &mut Control) -> String {
    launch_token(&reply(control, r#"{"op":"launching"}"#)).to_string()
}

fn activate(client: &mut Client, token: &str, window: &Toplevel) -> Result<(), Error> {
    let activation = client.bind(xdg_activation_v1::NAME, 1)?;
    client.request(
        activation,
        xdg_activation_v1::Request::Activate {
            token: token.into(),
            surface: ObjectId(window.surface),
        },
    )
}

fn answer(client: &mut Client, token: &str, window: &Toplevel) {
    activate(client, token, window).unwrap();
    client.roundtrip().unwrap();
}

fn windows(control: &mut Control) -> Json {
    Json::read(&reply(control, r#"{"op":"snapshot"}"#))
}

fn window(snapshot: &Json, title: &str) -> Json {
    snapshot
        .field("windows")
        .items()
        .iter()
        .find(|window| window.field("title").text() == title)
        .unwrap_or_else(|| panic!("{title} in {snapshot:?}"))
        .clone()
}

fn active(snapshot: &Json) -> Json {
    snapshot.field("active").clone()
}

fn is_at(snapshot: &Json, title: &str, workspace: i64) {
    assert_eq!(
        window(snapshot, title).field("workspace"),
        &Json::Number(workspace),
        "{title}"
    );
}

fn has_colour(image: &Image, colour: u32) -> bool {
    image.pixels.contains(&colour)
}

fn types_into(compositor: &Compositor, heard: &mut Client, silent: &mut Client) {
    keys_heard(heard);
    keys_heard(silent);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(keys_heard(heard), vec![KEY_A, KEY_A]);
    assert!(keys_heard(silent).is_empty());
}

#[test]
fn a_launch_answered_by_a_threads_window_brings_it_alone_to_the_person() {
    let mut desk = desk();
    reply(&mut desk.control, r#"{"op":"focus_workspace","id":3}"#);
    let token = launch(&mut desk.control);
    answer(&mut desk.agents, &token, &desk.page);

    let now = windows(&mut desk.control);
    let page = window(&now, "Page");
    is_at(&now, "Page", 3);
    is_at(&now, "Other", 0);
    is_at(&now, "Mine", 1);
    assert_eq!(now.field("workspace"), &Json::Number(3));
    assert_eq!(now.field("visiting"), &Json::Null);
    assert_eq!(&active(&now), page.field("id"));
    assert_eq!(page.field("thread"), &Json::String("t-agent".into()));
    let screen = desk.compositor.screen(0);
    assert!(has_colour(&screen, LAUNCHED));
    assert!(!has_colour(&screen, AGENTS));
    types_into(&desk.compositor, &mut desk.agents, &mut desk.person);
}

#[test]
fn a_launch_answered_by_a_new_window_of_a_threads_app_opens_it_for_the_person() {
    let mut desk = desk();
    let token = launch(&mut desk.control);
    desk.agents
        .open_toplevel_then("New", APP, (400, 300), LAUNCHED, |client, window| {
            activate(client, &token, window)
        })
        .unwrap();
    desk.agents.roundtrip().unwrap();

    let now = windows(&mut desk.control);
    let new = window(&now, "New");
    is_at(&now, "New", 1);
    is_at(&now, "Page", 0);
    is_at(&now, "Other", 0);
    assert_eq!(&active(&now), new.field("id"));
    assert_eq!(new.field("thread"), &Json::String("t-agent".into()));
    assert!(has_colour(&desk.compositor.screen(0), LAUNCHED));
    types_into(&desk.compositor, &mut desk.agents, &mut desk.person);

    desk.agents.open_toplevel("Later", APP, (400, 300), AGENTS).unwrap();
    is_at(&windows(&mut desk.control), "Later", 0);
}

#[test]
fn only_a_launchs_own_token_brings_a_window_and_only_once() {
    let mut desk = desk();
    let before = windows(&mut desk.control);
    let activation = desk.agents.bind(xdg_activation_v1::NAME, 1).unwrap();
    let asked = desk.agents.new_id(xdg_activation_token_v1::NAME);
    desk.agents
        .request(activation, xdg_activation_v1::Request::GetActivationToken { id: asked })
        .unwrap();
    desk.agents
        .request(
            asked.0,
            xdg_activation_token_v1::Request::SetSurface {
                surface: ObjectId(desk.page.surface),
            },
        )
        .unwrap();
    desk.agents
        .request(asked.0, xdg_activation_token_v1::Request::Commit)
        .unwrap();
    desk.agents.roundtrip().unwrap();
    let done = desk.agents.take_event(asked.0, "done").expect("the token");
    let Some(Arg::String(Some(own))) = done.args.first() else {
        panic!("{done:?}");
    };
    launch(&mut desk.control);
    for token in [own.as_str(), "", "0123456789abcdef0123456789abcdef"] {
        answer(&mut desk.agents, token, &desk.page);
        assert_eq!(windows(&mut desk.control), before);
    }

    let token = launch(&mut desk.control);
    answer(&mut desk.agents, &token, &desk.page);
    let page = window(&windows(&mut desk.control), "Page");
    let id = page.field("id").text();
    reply(&mut desk.control, &format!(r#"{{"op":"return_window","id":"{id}"}}"#));
    let returned = windows(&mut desk.control);
    is_at(&returned, "Page", 0);
    answer(&mut desk.agents, &token, &desk.page);
    assert_eq!(windows(&mut desk.control), returned);
}

#[test]
fn a_token_is_committed_once() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let activation = client.bind(xdg_activation_v1::NAME, 1).unwrap();
    let token = client.new_id(xdg_activation_token_v1::NAME);
    client
        .request(activation, xdg_activation_v1::Request::GetActivationToken { id: token })
        .unwrap();
    client
        .request(token.0, xdg_activation_token_v1::Request::Commit)
        .unwrap();
    client.roundtrip().unwrap();
    client
        .request(token.0, xdg_activation_token_v1::Request::Commit)
        .unwrap();
    assert!(client.roundtrip().is_err());
}

#[test]
fn a_launch_answered_by_the_persons_window_shows_its_workspace() {
    let mut desk = desk();
    let theirs = desk.person.open_toplevel("Theirs", APP, (300, 200), LAUNCHED).unwrap();
    reply(&mut desk.control, r#"{"op":"focus_workspace","id":5}"#);
    let token = launch(&mut desk.control);
    answer(&mut desk.person, &token, &theirs);

    let now = windows(&mut desk.control);
    is_at(&now, "Theirs", 1);
    assert_eq!(now.field("workspace"), &Json::Number(1));
    assert_eq!(&active(&now), window(&now, "Theirs").field("id"));
}

#[test]
fn a_launch_answered_where_the_person_is_visiting_leaves_the_window_there() {
    let mut desk = desk();
    reply(&mut desk.control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    let token = launch(&mut desk.control);
    answer(&mut desk.agents, &token, &desk.page);

    let now = windows(&mut desk.control);
    is_at(&now, "Page", 0);
    assert_eq!(now.field("visiting"), &Json::String("t-agent".into()));
    assert_eq!(&active(&now), window(&now, "Page").field("id"));
}

#[test]
fn a_launched_window_comes_to_the_display_the_pointer_is_on() {
    for maximized in [false, true] {
        let mut desk = desk();
        if maximized {
            desk.agents
                .request(desk.page.toplevel, xdg_toplevel::Request::SetMaximized)
                .unwrap();
            desk.agents.roundtrip().unwrap();
            desk.agents.redraw(&desk.page, (400, 300), LAUNCHED).unwrap();
        }
        desk.compositor.with(|state| {
            state.add_output("TEST-2", (1920, 1080), 60_000);
        });
        desk.compositor.pointer(OUTPUT_SIZE.0 + 600, 400);
        let token = launch(&mut desk.control);
        answer(&mut desk.agents, &token, &desk.page);
        desk.agents.redraw(&desk.page, (400, 300), LAUNCHED).unwrap();

        let now = windows(&mut desk.control);
        is_at(&now, "Page", 1);
        assert_eq!(
            window(&now, "Page").field("output"),
            &Json::String("TEST-2".into()),
            "maximized: {maximized}"
        );
        assert!(has_colour(&desk.compositor.screen(1), LAUNCHED));
        assert!(!has_colour(&desk.compositor.screen(0), LAUNCHED));
    }
}

#[test]
fn a_launch_answered_while_locked_waits_for_the_person_without_the_keyboard() {
    let mut desk = desk();
    let token = launch(&mut desk.control);
    desk.compositor.with(|state| state.lock("test"));
    desk.agents
        .open_toplevel_then("New", APP, (400, 300), LAUNCHED, |client, window| {
            activate(client, &token, window)
        })
        .unwrap();
    keys_heard(&mut desk.agents);
    desk.compositor.key(KEY_A, true);
    desk.compositor.key(KEY_A, false);
    assert!(keys_heard(&mut desk.agents).is_empty());
    assert!(!has_colour(&desk.compositor.screen(0), LAUNCHED));

    desk.compositor.with(crowbar_compositor::State::unlock);
    let now = windows(&mut desk.control);
    is_at(&now, "New", 1);
    assert_eq!(window(&now, "New").field("attention"), &Json::Bool(true));
}
