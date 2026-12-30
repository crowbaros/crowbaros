//! `xdg_activation_v1`: the window that answers the person's launch comes to
//! them, whichever process opened it, and nothing else does.

use std::time::Duration;

use crowbar_compositor::image::Image;
use crowbar_probe::{Client, Error, Toplevel};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        crowbar_agent_v1::crowbar_agent_ops_v1,
        wayland::wl_surface,
        xdg_activation_v1::{xdg_activation_token_v1, xdg_activation_v1},
        xdg_shell::{xdg_surface, xdg_toplevel},
    },
};

use super::{focus::configure_activated_states, virtual_input::Hands};
use crate::common::{
    self, Compositor, OUTPUT_SIZE,
    agent_ops::{LeverOpsHarness, OpOutcome},
    control::{Control, launch_token},
    json::Json,
    keys_heard,
    windows::WindowsClient,
};

const BTN_LEFT: u32 = 0x110;
const LEFT: u32 = crowbar_agent_ops_v1::button::LEFT;
const KEY_ESC: u32 = 1;
const KEY_A: u32 = 30;
const KEY_LEFTMETA: u32 = 125;
const PERSON: u32 = 0xff20_4080;
const AGENTS: u32 = 0xffd0_6010;
const LAUNCHED: u32 = 0xff10_b050;
const APP: &str = "org.example.Browser";

type Act = fn(&mut Desk);

struct Desk {
    compositor: Compositor,
    control: Control,
    person: Client,
    agents: Client,
    page: Toplevel,
    other: Toplevel,
    lever: LeverOpsHarness,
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
    agents.listen_to_pointer().unwrap();
    let page = agents.open_toplevel("Page", APP, (400, 300), LAUNCHED).unwrap();
    let other = agents.open_toplevel("Other", APP, (400, 300), AGENTS).unwrap();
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
        other,
        lever,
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

    desk.agents.open_toplevel("Later", APP, (400, 300), AGENTS).unwrap();
    is_at(&windows(&mut desk.control), "Later", 0);
    types_into(&desk.compositor, &mut desk.agents, &mut desk.person);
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

fn act_on(control: &mut Control, op: &str, title: &str) {
    let id = window(&windows(control), title).field("id").text().to_string();
    assert_eq!(
        reply(control, &format!(r#"{{"op":"{op}","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
}

/// The person visits the Agent's workspace, drags Page sideways, and leaves.
fn drag_page(desk: &mut Desk, to_x: i32) {
    reply(&mut desk.control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    let rect = desk.compositor.with(|state| state.window_rects())[0];
    desk.compositor.pointer(rect.x + 20, rect.y + 20);
    desk.compositor.key(KEY_LEFTMETA, true);
    desk.compositor.with(|state| state.pointer_button(BTN_LEFT, true, 0));
    desk.compositor.pointer(to_x, rect.y + 20);
    desk.compositor.with(|state| state.pointer_button(BTN_LEFT, false, 0));
    desk.compositor.key(KEY_LEFTMETA, false);
    assert_ne!(desk.compositor.with(|state| state.window_rects())[0].x, rect.x);
    reply(&mut desk.control, r#"{"op":"focus_workspace","id":1}"#);
}

#[test]
fn a_launched_window_comes_to_the_display_the_pointer_is_on() {
    let maximize: Act = |desk| {
        desk.agents
            .request(desk.page.toplevel, xdg_toplevel::Request::SetMaximized)
            .unwrap();
        desk.agents.roundtrip().unwrap();
        desk.agents.redraw(&desk.page, (400, 300), LAUNCHED).unwrap();
    };
    let cases: [(&str, (i32, i32), Act); 5] = [
        ("as it opened", (1920, 1080), |_| {}),
        ("maximized", (1920, 1080), maximize),
        ("past the left edge", (1280, 800), |desk| drag_page(desk, 1)),
        ("past a narrow display", (1080, 1920), |desk| drag_page(desk, 1270)),
        ("maximized onto a small display", (800, 600), maximize),
    ];
    for (case, size, arrange) in cases {
        let mut desk = desk();
        arrange(&mut desk);
        desk.compositor.with(move |state| {
            state.add_output("TEST-2", size, 60_000);
        });
        desk.compositor.pointer(OUTPUT_SIZE.0 + 600, 400);
        let token = launch(&mut desk.control);
        answer(&mut desk.agents, &token, &desk.page);
        desk.agents.redraw(&desk.page, (400, 300), LAUNCHED).unwrap();

        let now = windows(&mut desk.control);
        is_at(&now, "Page", 1);
        assert_eq!(window(&now, "Page").field("output").text(), "TEST-2", "{case}");
        assert!(has_colour(&desk.compositor.screen(1), LAUNCHED), "{case}");
        assert!(!has_colour(&desk.compositor.screen(0), LAUNCHED), "{case}");
    }
}

/// A small display and one beside it, with the pointer on the small one and
/// Page, which has a shadow of 10, dragged to `to_x` in the Agent's workspace.
fn small_desk(to_x: i32) -> Desk {
    let mut desk = desk();
    desk.agents
        .request(
            desk.page.xdg_surface,
            xdg_surface::Request::SetWindowGeometry {
                x: 10,
                y: 10,
                width: 380,
                height: 280,
            },
        )
        .unwrap();
    desk.agents
        .request(desk.page.surface, wl_surface::Request::Commit)
        .unwrap();
    desk.agents.roundtrip().unwrap();
    drag_page(&mut desk, to_x);
    desk.compositor.with(|state| {
        let first = state.outputs()[0].number;
        state.add_output("SMALL", (800, 600), 60_000);
        state.remove_output(first);
        state.add_output("BESIDE", (1280, 800), 60_000);
    });
    desk.compositor.pointer(400, 300);
    reply(&mut desk.control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    desk
}

#[test]
fn a_launched_window_out_of_view_in_a_visited_workspace_is_brought_into_view() {
    for (to_x, in_view) in [(1100, false), (825, false), (700, true)] {
        let mut desk = small_desk(to_x);
        let token = launch(&mut desk.control);
        answer(&mut desk.agents, &token, &desk.page);

        let now = windows(&mut desk.control);
        is_at(&now, "Page", if in_view { 0 } else { 1 });
        is_at(&now, "Other", 0);
        assert_eq!(now.field("visiting") == &Json::Null, !in_view, "{to_x}");
        assert_eq!(window(&now, "Page").field("output").text(), "SMALL", "{to_x}");
        assert_eq!(&active(&now), window(&now, "Page").field("id"), "{to_x}");
        assert!(has_colour(&desk.compositor.screen(0), LAUNCHED), "{to_x}");
    }
}

#[test]
fn a_launched_windows_first_configure_says_whether_it_will_have_the_keyboard() {
    for locked in [false, true] {
        let mut desk = desk();
        let token = launch(&mut desk.control);
        if locked {
            desk.compositor.with(|state| state.lock("test"));
        }
        let new = desk
            .agents
            .open_toplevel_then("New", APP, (400, 300), LAUNCHED, |client, window| {
                activate(client, &token, window)
            })
            .unwrap();
        desk.agents.roundtrip().unwrap();
        let activated = configure_activated_states(&mut desk.agents, new.toplevel);
        assert!(!activated.is_empty());
        assert!(activated.iter().all(|state| *state != locked), "{activated:?}");
    }
}

#[test]
fn a_launched_window_that_reaches_another_display_still_ends_the_visit_over_it() {
    let mut desk = small_desk(1100);
    let token = launch(&mut desk.control);
    desk.agents
        .open_toplevel_then("New", APP, (1100, 500), LAUNCHED, |client, window| {
            activate(client, &token, window)
        })
        .unwrap();

    let now = windows(&mut desk.control);
    is_at(&now, "New", 1);
    assert_eq!(now.field("visiting"), &Json::Null);
    assert_eq!(&active(&now), window(&now, "New").field("id"));
    assert!(has_colour(&desk.compositor.screen(0), LAUNCHED));
}

#[test]
fn with_no_display_a_launched_window_stays_in_its_agents_workspace() {
    let mut desk = desk();
    let (old, new) = (launch(&mut desk.control), launch(&mut desk.control));
    desk.compositor.with(|state| {
        let output = state.outputs()[0].number;
        state.remove_output(output);
    });
    answer(&mut desk.agents, &old, &desk.page);
    desk.agents
        .open_toplevel_then("New", APP, (400, 300), LAUNCHED, |client, window| {
            activate(client, &new, window)
        })
        .unwrap();

    let now = windows(&mut desk.control);
    for title in ["Page", "New"] {
        is_at(&now, title, 0);
        assert_ne!(&active(&now), window(&now, title).field("id"), "{title}");
    }
}

#[test]
fn a_minimized_window_that_answers_a_launch_comes_back_with_its_dialog() {
    let mut desk = desk();
    let page = desk.page.toplevel;
    desk.agents
        .open_toplevel_then("Dialog", APP, (200, 100), LAUNCHED, |client, window| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(page)),
                },
            )
        })
        .unwrap();
    act_on(&mut desk.control, "minimize_window", "Page");
    let token = launch(&mut desk.control);
    answer(&mut desk.agents, &token, &desk.page);

    let now = windows(&mut desk.control);
    for title in ["Page", "Dialog"] {
        is_at(&now, title, 1);
        assert_eq!(window(&now, title).field("minimized"), &Json::Bool(false), "{title}");
    }
    is_at(&now, "Other", 0);
    assert_eq!(&active(&now), window(&now, "Page").field("id"));
}

#[test]
fn a_launch_answered_by_a_new_window_ends_a_visit_to_an_agents_workspace() {
    let mut desk = desk();
    reply(&mut desk.control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    let token = launch(&mut desk.control);
    desk.agents
        .open_toplevel_then("New", APP, (400, 300), LAUNCHED, |client, window| {
            activate(client, &token, window)
        })
        .unwrap();

    let now = windows(&mut desk.control);
    is_at(&now, "New", 1);
    assert_eq!(now.field("visiting"), &Json::Null);
    assert_eq!(&active(&now), window(&now, "New").field("id"));
}

#[test]
fn a_window_may_answer_a_launch_after_its_first_configure() {
    let mut desk = desk();
    desk.compositor.with(|state| {
        state.add_output("TEST-2", (1920, 1080), 60_000);
    });
    desk.compositor.pointer(OUTPUT_SIZE.0 + 600, 400);
    let token = launch(&mut desk.control);
    let new = desk
        .agents
        .open_toplevel_then("New", APP, (400, 300), LAUNCHED, |client, window| {
            client.request(window.toplevel, xdg_toplevel::Request::SetMaximized)?;
            client.request(window.surface, wl_surface::Request::Commit)?;
            client.roundtrip()?;
            activate(client, &token, window)
        })
        .unwrap();
    desk.agents.roundtrip().unwrap();
    desk.agents.redraw(&new, (400, 300), LAUNCHED).unwrap();

    let now = windows(&mut desk.control);
    is_at(&now, "New", 1);
    assert_eq!(&active(&now), window(&now, "New").field("id"));
    let rects = desk.compositor.with(|state| state.window_rects());
    assert!(rects.last().unwrap().width > 1900, "{rects:?}");
}

#[test]
fn an_open_window_that_answers_while_locked_is_restored_and_wants_attention() {
    let mut desk = desk();
    act_on(&mut desk.control, "minimize_window", "Page");
    let token = launch(&mut desk.control);
    desk.compositor.with(|state| state.lock("test"));
    answer(&mut desk.agents, &token, &desk.page);
    keys_heard(&mut desk.agents);
    desk.compositor.key(KEY_A, true);
    desk.compositor.key(KEY_A, false);
    assert!(keys_heard(&mut desk.agents).is_empty());

    desk.compositor.with(crowbar_compositor::State::unlock);
    let now = windows(&mut desk.control);
    is_at(&now, "Page", 1);
    assert_eq!(window(&now, "Page").field("minimized"), &Json::Bool(false));
    assert_eq!(window(&now, "Page").field("attention"), &Json::Bool(true));
    assert!(has_colour(&desk.compositor.screen(0), LAUNCHED));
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

/// The person works in Page on their own workspace, and their last key there
/// is long past.
fn working_in_page() -> Desk {
    let mut desk = desk();
    let token = launch(&mut desk.control);
    answer(&mut desk.agents, &token, &desk.page);
    types_into(&desk.compositor, &mut desk.agents, &mut desk.person);
    desk.compositor
        .with(|state| state.set_human_hold_duration(Duration::from_millis(1)));
    desk.compositor.key(KEY_A, true);
    desk.compositor.key(KEY_A, false);
    std::thread::sleep(Duration::from_millis(20));
    desk.compositor
        .with(|state| state.set_human_hold_duration(Duration::from_secs(60)));
    keys_heard(&mut desk.agents);
    desk
}

fn press_a_key(desk: &mut Desk) {
    desk.compositor.key(KEY_A, true);
    desk.compositor.key(KEY_A, false);
}

fn page_id(desk: &mut Desk) -> String {
    window(&windows(&mut desk.control), "Page")
        .field("id")
        .text()
        .to_string()
}

#[test]
fn a_window_the_person_opens_from_a_threads_window_opens_for_them() {
    let click: Act = |desk| {
        let rect = *desk.compositor.with(|state| state.window_rects()).last().unwrap();
        desk.compositor.click(rect.x + 50, rect.y + 50);
    };
    for (input, act) in [("a key", press_a_key as Act), ("a click", click)] {
        let mut desk = working_in_page();
        act(&mut desk);
        let new = desk.agents.open_toplevel("New", APP, (400, 300), LAUNCHED).unwrap();
        desk.agents.roundtrip().unwrap();

        let now = windows(&mut desk.control);
        is_at(&now, "New", 1);
        is_at(&now, "Other", 0);
        assert_eq!(&active(&now), window(&now, "New").field("id"), "{input}");
        assert_eq!(window(&now, "New").field("thread").text(), "t-agent", "{input}");
        assert!(
            configure_activated_states(&mut desk.agents, new.toplevel)
                .iter()
                .all(|state| *state),
            "{input}"
        );
        types_into(&desk.compositor, &mut desk.agents, &mut desk.person);
    }
}

#[test]
fn a_window_the_person_did_not_open_stays_in_its_agents_workspace() {
    let cases: [(&str, Act); 7] = [
        ("no input", |_| {}),
        ("the Agent's key", |desk| {
            let page = page_id(desk);
            desk.lever.thread("t-agent").key(&page, "a", 0).unwrap();
            assert_eq!(keys_heard(&mut desk.agents), vec![KEY_A, KEY_A]);
        }),
        ("the Agent's click", |desk| {
            let page = page_id(desk);
            let outcome = desk.lever.thread("t-agent").click(&page, 50, 50, LEFT, 1, 0).unwrap();
            assert!(matches!(outcome, OpOutcome::Done { .. }), "{outcome:?}");
        }),
        ("a virtual keyboard", |desk| {
            let page = page_id(desk);
            let mut hands = Hands::connect(&desk.lever.sockets["t-agent"].path);
            let keyboard = hands.keyboard();
            assert_eq!(hands.give_keyboard(&page), None);
            hands.tap(keyboard, KEY_ESC);
        }),
        ("the person's key in another app", |desk| {
            act_on(&mut desk.control, "focus_window", "Mine");
            press_a_key(desk);
        }),
        ("the person's keyboard gone to another app", |desk| {
            press_a_key(desk);
            act_on(&mut desk.control, "focus_window", "Mine");
        }),
        ("a visit to the Agent's workspace", |desk| {
            reply(&mut desk.control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
            act_on(&mut desk.control, "focus_window", "Other");
            press_a_key(desk);
        }),
    ];
    for (case, act) in cases {
        let mut desk = working_in_page();
        act(&mut desk);
        let before = active(&windows(&mut desk.control));
        desk.agents.open_toplevel("New", APP, (400, 300), LAUNCHED).unwrap();
        desk.agents.roundtrip().unwrap();

        let now = windows(&mut desk.control);
        assert_eq!(window(&now, "New").field("workspace"), &Json::Number(0), "{case}");
        assert_eq!(active(&now), before, "{case}");
    }
}

/// A window's first commit, before the person or the app does anything else.
fn commit_first(client: &mut Client, window: &Toplevel) -> Result<(), Error> {
    client.request(window.surface, wl_surface::Request::Commit)?;
    client.roundtrip()
}

#[test]
fn a_window_that_maps_after_the_person_left_the_app_stays_in_its_agents_workspace() {
    for gone in [
        r#"{"op":"focus_window","id":"MINE"}"#,
        r#"{"op":"focus_workspace","id":2}"#,
        r#"{"op":"show_agent_workspace","thread":"t-agent"}"#,
    ] {
        let mut desk = working_in_page();
        let mine = window(&windows(&mut desk.control), "Mine")
            .field("id")
            .text()
            .to_string();
        press_a_key(&mut desk);
        let mut left = Json::Null;
        desk.agents
            .open_toplevel_then("New", APP, (400, 300), LAUNCHED, |client, window| {
                commit_first(client, window)?;
                reply(&mut desk.control, &gone.replace("MINE", &mine));
                left = windows(&mut desk.control);
                Ok(())
            })
            .unwrap();
        desk.agents.roundtrip().unwrap();

        let now = windows(&mut desk.control);
        is_at(&now, "New", 0);
        assert_eq!(active(&now), active(&left), "{gone}");
        assert_eq!(now.field("workspace"), left.field("workspace"), "{gone}");
        assert_eq!(now.field("visiting"), left.field("visiting"), "{gone}");
    }
}

#[test]
fn a_slow_window_opens_for_the_person_who_stays_in_the_app() {
    let mut desk = working_in_page();
    press_a_key(&mut desk);
    desk.agents
        .open_toplevel_then("New", APP, (400, 300), LAUNCHED, |client, window| {
            commit_first(client, window)?;
            desk.compositor
                .with(|state| state.set_human_hold_duration(Duration::ZERO));
            Ok(())
        })
        .unwrap();
    is_at(&windows(&mut desk.control), "New", 1);
    desk.agents.open_toplevel("Later", APP, (400, 300), AGENTS).unwrap();
    is_at(&windows(&mut desk.control), "Later", 0);
}

#[test]
fn a_window_that_may_be_from_the_agents_own_press_stays_in_its_agents_workspace() {
    let presses: [Act; 4] = [
        |desk| {
            let other = window(&windows(&mut desk.control), "Other")
                .field("id")
                .text()
                .to_string();
            super::trees::complete_act(&mut desk.agents, &desk.other, &mut desk.lever, "t-agent", &other, false);
        },
        |desk| {
            let other = window(&windows(&mut desk.control), "Other")
                .field("id")
                .text()
                .to_string();
            let outcome = desk.lever.thread("t-agent").key(&other, "Ctrl+n", 0).unwrap();
            assert!(matches!(outcome, OpOutcome::Done { .. }), "{outcome:?}");
        },
        |desk| {
            let other = window(&windows(&mut desk.control), "Other")
                .field("id")
                .text()
                .to_string();
            let outcome = desk.lever.thread("t-agent").click(&other, 50, 50, LEFT, 1, 0).unwrap();
            assert!(matches!(outcome, OpOutcome::Done { .. }), "{outcome:?}");
        },
        |desk| {
            let other = window(&windows(&mut desk.control), "Other")
                .field("id")
                .text()
                .to_string();
            let mut hands = Hands::connect(&desk.lever.sockets["t-agent"].path);
            let keyboard = hands.keyboard();
            assert_eq!(hands.give_keyboard(&other), None);
            hands.tap(keyboard, KEY_ESC);
            assert!(!keys_heard(&mut desk.agents).is_empty());
        },
    ];
    for press in presses {
        let mut desk = working_in_page();
        press(&mut desk);
        press_a_key(&mut desk);
        let before = active(&windows(&mut desk.control));
        desk.agents.open_toplevel("New", APP, (400, 300), LAUNCHED).unwrap();
        let now = windows(&mut desk.control);
        is_at(&now, "New", 0);
        assert_eq!(active(&now), before);
    }
}

#[test]
fn a_dialog_named_after_its_first_commit_goes_to_its_parent_and_brings_nothing() {
    let mut desk = working_in_page();
    let parent = desk.other.toplevel;
    press_a_key(&mut desk);
    let before = active(&windows(&mut desk.control));
    desk.agents
        .open_toplevel_then("Dialog", APP, (200, 100), LAUNCHED, |client, window| {
            commit_first(client, window)?;
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(parent)),
                },
            )
        })
        .unwrap();
    let now = windows(&mut desk.control);
    is_at(&now, "Dialog", 0);
    is_at(&now, "Other", 0);
    assert_eq!(active(&now), before);
}

#[test]
fn a_window_that_may_be_from_a_threads_start_stays_in_its_agents_workspace() {
    for thread in ["t-agent", "t-other"] {
        let mut desk = working_in_page();
        desk.lever.thread(thread);
        let mut actions = WindowsClient::connect(&desk.lever.sockets[thread].path).unwrap();
        press_a_key(&mut desk);
        assert_eq!(actions.starting_app().unwrap().name(), "done");
        desk.agents.open_toplevel("New", APP, (400, 300), LAUNCHED).unwrap();
        is_at(&windows(&mut desk.control), "New", 0);
    }
}

#[test]
fn a_visit_on_another_display_does_not_hide_a_window_the_person_opens() {
    let mut desk = working_in_page();
    desk.compositor.with(|state| {
        state.add_output("TEST-2", (1920, 1080), 60_000);
    });
    desk.compositor.pointer(OUTPUT_SIZE.0 + 600, 400);
    reply(&mut desk.control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    desk.compositor.pointer(600, 400);
    act_on(&mut desk.control, "focus_window", "Page");
    press_a_key(&mut desk);
    desk.agents.open_toplevel("New", APP, (400, 300), LAUNCHED).unwrap();
    let now = windows(&mut desk.control);
    is_at(&now, "New", 1);
    assert_eq!(window(&now, "New").field("output").text(), "TEST-1");
    assert_eq!(now.field("visiting").text(), "t-agent");
}

#[test]
fn another_client_of_the_thread_opens_no_window_for_the_person() {
    let mut desk = working_in_page();
    press_a_key(&mut desk);
    let mut other = common::connect(&desk.lever.sockets["t-agent"].path).unwrap();
    other.open_toplevel("New", APP, (400, 300), LAUNCHED).unwrap();
    other.roundtrip().unwrap();
    is_at(&windows(&mut desk.control), "New", 0);
}

#[test]
fn a_window_opened_as_the_desktop_locks_stays_in_its_agents_workspace() {
    let mut desk = working_in_page();
    press_a_key(&mut desk);
    desk.compositor.with(|state| state.lock("test"));
    desk.agents.open_toplevel("New", APP, (400, 300), LAUNCHED).unwrap();
    desk.compositor.with(crowbar_compositor::State::unlock);
    is_at(&windows(&mut desk.control), "New", 0);
}

#[test]
fn an_app_that_cannot_present_a_token_has_the_persons_launch_answered_for_it_once() {
    let mut desk = desk();
    desk.compositor.with(|state| {
        state.add_output("TEST-2", (1920, 1080), 60_000);
    });
    desk.compositor.pointer(OUTPUT_SIZE.0 + 600, 400);
    let mut actions = WindowsClient::connect(&desk.compositor.person_actions_socket()).unwrap();
    let token = launch(&mut desk.control);
    let before = windows(&mut desk.control);
    let page = window(&before, "Page").field("id").text().to_string();
    for (window, token, expected) in [
        (page.as_str(), "0123456789abcdef0123456789abcdef", "invalid_request"),
        (page.as_str(), "", "invalid_request"),
        ("0xffff", token.as_str(), "not_found"),
    ] {
        assert_eq!(actions.activate_window(window, token).unwrap().name(), expected);
        assert_eq!(windows(&mut desk.control), before);
    }

    desk.compositor.with(|state| state.lock("test"));
    assert_eq!(actions.activate_window(&page, &token).unwrap().name(), "locked");
    desk.compositor.with(crowbar_compositor::State::unlock);
    is_at(&windows(&mut desk.control), "Page", 0);

    assert_eq!(actions.activate_window(&page, &token).unwrap().name(), "done");
    let now = windows(&mut desk.control);
    is_at(&now, "Page", 1);
    is_at(&now, "Other", 0);
    assert_eq!(&active(&now), window(&now, "Page").field("id"));
    assert_eq!(window(&now, "Page").field("output").text(), "TEST-2");

    act_on(&mut desk.control, "return_window", "Page");
    assert_eq!(
        actions.activate_window(&page, &token).unwrap().name(),
        "invalid_request"
    );
    is_at(&windows(&mut desk.control), "Page", 0);
}
