//! The Agent's workspaces (CrowbarOS #533): a window a
//! client of a thread's Wayland socket opens is that thread's, opens in its
//! Agent's workspace without the person's keyboard, and is seen and used by
//! that thread alone with no share, locked or not. The person goes there,
//! works there, and brings a window beside their own and sends it back.

use std::time::{Duration, Instant};

use crate::common::{
    self, Compositor, WAIT,
    agent_ops::{ContextWatcher, LeverOpsHarness, OpOutcome},
    capture::{CaptureFailure, ThreadWayland},
    control::Control,
    keys_heard,
};
use crowbar_compositor::InputSource;
use fulcrum_wire::protocol::{crowbar_agent_v1::crowbar_agent_ops_v1, wayland::wl_surface};

const KEY_LEFTMETA: u32 = 125;
const KEY_LEFTSHIFT: u32 = 42;
const KEY_0: u32 = 11;
const KEY_2: u32 = 3;
const KEY_A: u32 = 30;

const PERSON: u32 = 0xff20_4080;
const AGENTS: u32 = 0xffd0_6010;
const LEFT: u32 = crowbar_agent_ops_v1::button::LEFT;

/// The control channel's answer to a request, past any event.
pub(super) fn reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let message = control.message();
        if message.starts_with(r#"{"reply":"#) {
            return message;
        }
    }
}

pub(super) fn entry<'a>(snapshot: &'a str, title: &str) -> &'a str {
    let at = snapshot
        .find(&format!(r#""title":"{title}""#))
        .unwrap_or_else(|| panic!("{title} in {snapshot}"));
    let start = snapshot[..at].rfind('{').unwrap();
    let end = at + snapshot[at..].find('}').unwrap() + 1;
    &snapshot[start..end]
}

pub(super) fn id_of(snapshot: &str, title: &str) -> String {
    let entry = entry(snapshot, title);
    entry
        .split(r#""id":""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap()
        .to_string()
}

pub(super) fn snapshot(control: &mut Control) -> String {
    reply(control, r#"{"op":"snapshot"}"#)
}

pub(super) fn open_threads_window(harness: &mut LeverOpsHarness, thread: &str, title: &str) -> crowbar_probe::Client {
    open_threads_window_and_toplevel(harness, thread, title).0
}

pub(super) fn open_threads_window_and_toplevel(
    harness: &mut LeverOpsHarness,
    thread: &str,
    title: &str,
) -> (crowbar_probe::Client, crowbar_probe::Toplevel) {
    harness.thread(thread);
    let path = harness.sockets[thread].path.clone();
    let mut client = common::connect(&path).unwrap();
    client.listen_to_keyboard().unwrap();
    let window = client
        .open_toplevel(title, "org.example.Page", (400, 300), AGENTS)
        .unwrap();
    client.roundtrip().unwrap();
    (client, window)
}

/// The shell shows the Agent's surface, as a share needs.
pub(super) fn open_drawer(compositor: &Compositor, control: &mut Control) -> crowbar_probe::Client {
    use crowbar_compositor::agent::AGENT_NAMESPACE;
    use crowbar_probe::LayerRequest;
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{RIGHT, TOP},
        keyboard_interactivity::ON_DEMAND,
    };
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    shell
        .open_layer(
            LayerRequest {
                layer: 3,
                namespace: AGENT_NAMESPACE,
                size: (300, 200),
                anchor: TOP | RIGHT,
                exclusive_zone: 0,
                keyboard: ON_DEMAND,
            },
            0xff10_1018,
        )
        .unwrap();
    assert_eq!(reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    shell
}

fn press(compositor: &Compositor, keys: &[u32]) {
    compositor.chord(keys);
}

fn has_colour(image: &crowbar_compositor::image::Image, colour: u32) -> bool {
    image.pixels.contains(&colour)
}

fn capture_ok(client: &mut ThreadWayland, id: &str) -> bool {
    client.capture_window(id).is_ok()
}

#[test]
fn a_threads_window_opens_in_its_agents_workspace_without_the_persons_keyboard() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();

    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let before = snapshot(&mut control);
    let mine = id_of(&before, "Mine");
    assert!(before.contains(&format!(r#""active":"{mine}""#)), "{before}");
    assert!(entry(&before, "Mine").contains(r#""thread":null"#), "{before}");
    keys_heard(&mut person);

    let mut agents = open_threads_window(&mut harness, "t-agent", "Page");
    let after = snapshot(&mut control);
    let page = entry(&after, "Page");
    assert!(page.contains(r#""workspace":0"#), "{after}");
    assert!(page.contains(r#""thread":"t-agent""#), "{after}");
    assert!(page.contains(r#""attention":false"#), "{after}");
    assert!(
        page.contains(r#""output":"""#),
        "an unseen Agent's workspace is on no display: {after}"
    );
    assert!(
        after.contains(&format!(r#""active":"{mine}""#)),
        "the person keeps the keyboard: {after}"
    );
    assert!(after.contains(r#""visiting":null"#), "{after}");

    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(keys_heard(&mut person), vec![KEY_A, KEY_A]);
    assert!(keys_heard(&mut agents).is_empty());

    let screen = compositor.screen(0);
    assert!(has_colour(&screen, PERSON));
    assert!(
        !has_colour(&screen, AGENTS),
        "the thread's window is not on the person's display"
    );

    let context = harness.thread("t-agent").refresh_context().unwrap().clone();
    let window = context.window_by_title("Page").unwrap();
    assert_eq!(window.thread.as_deref(), Some("t-agent"));
    assert_eq!(window.workspace, 0);
    assert_eq!(window.display, None);
    assert_eq!(context.window_by_title("Mine").unwrap().thread, None);
}

#[test]
fn the_thread_that_opened_a_window_sees_and_uses_it_with_no_share_and_no_other_thread_does() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut agents = open_threads_window(&mut harness, "t-agent", "Page");
    agents.listen_to_pointer().unwrap();
    let page = id_of(&snapshot(&mut control), "Page");

    let owner_path = harness.sockets["t-agent"].path.clone();
    let mut owner = ThreadWayland::connect(&owner_path).unwrap();
    assert_eq!(owner.visible_window_ids().unwrap(), vec![page.clone()]);
    let frame = owner.capture_window(&page).expect("the owner captures its own window");
    assert_eq!(frame.pixel_rgba(10, 10)[..3], [0xd0, 0x60, 0x10]);

    let clicked = harness.thread("t-agent").click(&page, 20, 20, LEFT, 1, 0).unwrap();
    assert!(clicked.is_done(), "{clicked:?}");
    agents.roundtrip().unwrap();
    assert!(
        !agents.take_pointer_events().unwrap().is_empty(),
        "the window heard the click"
    );
    let typed = harness.thread("t-agent").text(&page, "hi", 0).unwrap();
    assert!(typed.is_done(), "{typed:?}");
    assert!(!keys_heard(&mut agents).is_empty(), "the window heard the keys");

    harness.thread("t-other");
    let other_path = harness.sockets["t-other"].path.clone();
    let mut other = ThreadWayland::connect(&other_path).unwrap();
    assert!(other.visible_window_ids().unwrap().is_empty());
    assert!(matches!(other.capture_window(&page), Err(CaptureFailure::NotListed)));
    let refused = harness.thread("t-other").click(&page, 20, 20, LEFT, 1, 0).unwrap();
    assert_eq!(refused.reason_str(), Some("not_shared"), "{refused:?}");

    let shares = reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(shares.contains(r#""allowances":[]"#), "{shares}");
}

#[test]
fn while_locked_the_thread_goes_on_in_its_own_windows_and_the_persons_are_held() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut person = compositor.app();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let (mut agents, window) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Page");
    let snap = snapshot(&mut control);
    let (mine, page) = (id_of(&snap, "Mine"), id_of(&snap, "Page"));

    let _drawer = open_drawer(&compositor, &mut control);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    assert_eq!(
        reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-agent","kind":"use_window","scope":"allowance","target":"{mine}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    let path = harness.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    assert_eq!(thread.visible_window_ids().unwrap().len(), 2);

    compositor.with(|state| state.lock("test"));
    assert!(compositor.with(|state| state.locked()));

    assert_eq!(thread.visible_window_ids().unwrap(), vec![page.clone()]);
    assert!(
        capture_ok(&mut thread, &page),
        "the thread captures its own window while locked"
    );
    let typed = harness.thread("t-agent").text(&page, "go", 0).unwrap();
    assert!(typed.is_done(), "{typed:?}");
    assert!(!keys_heard(&mut agents).is_empty());

    let callback = agents.new_id("wl_callback");
    let surface = window.surface;
    agents
        .request(surface, wl_surface::Request::Frame { callback })
        .unwrap();
    agents.request(surface, wl_surface::Request::Commit).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    let mut answered = false;
    while std::time::Instant::now() < deadline && !answered {
        agents.wait_for_events(Duration::from_millis(50)).ok();
        answered = agents.callback_done(callback.0);
    }
    assert!(answered, "a thread's window draws on while the desktop is locked");

    assert!(matches!(thread.capture_window(&mine), Err(CaptureFailure::NotListed)));
    let held = harness.thread("t-agent").click(&mine, 20, 20, LEFT, 1, 0).unwrap();
    assert_eq!(held.reason_str(), Some("locked"), "{held:?}");
}

#[test]
fn the_person_goes_to_an_agents_workspace_works_there_and_leaves() {
    // Larger than the 1280x800 Agent workspace so its background edge is visible.
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), |state| {
        state.add_output("TEST-1", (1600, 1000), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut control = Control::connect(&compositor);
    assert_eq!(
        reply(
            &mut control,
            r##"{"op":"set_theme","focused":"#49d7e8","unfocused":"#30363d","background":"#112233"}"##
        ),
        r#"{"reply":"ok"}"#
    );
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let mut agents = open_threads_window(&mut harness, "t-agent", "Page");
    let page = id_of(&snapshot(&mut control), "Page");

    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-nobody"}"#),
        r#"{"reply":"error","message":"that thread has no Agent's workspace"}"#
    );
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"ok"}"#
    );
    let visiting = snapshot(&mut control);
    assert!(visiting.contains(r#""visiting":"t-agent""#), "{visiting}");
    assert!(
        visiting.contains(r#""workspace":1,"#),
        "the person's workspace stays beneath: {visiting}"
    );
    assert!(entry(&visiting, "Page").contains(r#""output":"TEST-1""#), "{visiting}");

    let screen = compositor.screen(0);
    assert!(has_colour(&screen, AGENTS), "the thread's window shows");
    assert!(!has_colour(&screen, PERSON), "the person's window does not");
    assert_eq!(
        screen.pixel(2, 2),
        Some(0xff11_2233),
        "the canvas fills the display around it"
    );
    assert!(
        !has_colour(&screen, 0xff49_d7e8),
        "no outline before the Agent works there"
    );

    agents.listen_to_pointer().unwrap();
    let started = std::time::Instant::now();
    let moved = harness.thread("t-agent").pointer_move(&page, 380, 280, 0).unwrap();
    assert!(moved.is_done(), "{moved:?}");
    let moved = harness.thread("t-agent").pointer_move(&page, 100, 100, 0).unwrap();
    assert!(moved.is_done(), "{moved:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(200),
        "two glides across a window the person sees are paced: {:?}",
        started.elapsed()
    );
    let window_rect = compositor.with(|state| state.window_rects())[0];
    let screen = compositor.screen(0);
    let edge: Vec<u32> = (0..4)
        .filter_map(|dx| screen.pixel(window_rect.x + dx, window_rect.y + window_rect.height / 2))
        .collect();
    assert!(
        edge.contains(&0xff49_d7e8),
        "the outline stands on the window's edge: {edge:x?}"
    );
    let near_pointer = crate::agent_input::shows_agent_pointer(&screen, (window_rect.x + 100, window_rect.y + 100));
    assert!(near_pointer, "the Agent's pointer is drawn where it is");

    keys_heard(&mut person);
    keys_heard(&mut agents);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert!(keys_heard(&mut person).is_empty(), "a window nobody sees takes no keys");
    assert!(keys_heard(&mut agents).is_empty());

    let rect = compositor.with(|state| state.window_rects());
    let at = rect.first().copied().unwrap();
    compositor.click(at.x + 10, at.y + 10);
    keys_heard(&mut person);
    keys_heard(&mut agents);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(keys_heard(&mut agents), vec![KEY_A, KEY_A]);
    assert!(keys_heard(&mut person).is_empty());

    let mine = id_of(&snapshot(&mut control), "Mine");
    reply(
        &mut control,
        &format!(r#"{{"op":"move_window","id":"{mine}","workspace":2}}"#),
    );
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(
        keys_heard(&mut agents),
        vec![KEY_A, KEY_A],
        "the keys stay in the thread's window"
    );
    reply(
        &mut control,
        &format!(r#"{{"op":"move_window","id":"{mine}","workspace":1}}"#),
    );

    let held = harness.thread("t-agent").text(&page, "x", 0).unwrap();
    assert_eq!(held.reason_str(), Some("stepped_in"), "{held:?}");

    let path = harness.sockets["t-agent"].path.clone();
    let mut actions = crate::common::windows::WindowsClient::connect(&path).unwrap();
    assert_eq!(actions.show_workspace(1).unwrap().name(), "typing");
    assert!(snapshot(&mut control).contains(r#""visiting":"t-agent""#));

    assert_eq!(
        reply(&mut control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );
    let left = snapshot(&mut control);
    assert!(left.contains(r#""visiting":null"#), "{left}");
    let screen = compositor.screen(0);
    assert!(has_colour(&screen, PERSON));
    assert!(!has_colour(&screen, AGENTS));
}

#[test]
fn the_person_brings_a_threads_window_beside_theirs_and_sends_it_back() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    let snap = snapshot(&mut control);
    let (mine, page) = (id_of(&snap, "Mine"), id_of(&snap, "Page"));
    let place = |harness: &mut LeverOpsHarness| {
        let context = harness.thread("t-agent").refresh_context().unwrap().clone();
        let window = context.window_by_title("Page").unwrap();
        (window.x, window.y, window.width, window.height)
    };
    let before = place(&mut harness);
    compositor.with(|state| state.hold_agent_pace_for_tests(true));
    let typed = harness
        .thread("t-agent")
        .text(&page, "twenty characters ok", 0)
        .unwrap();
    compositor.with(|state| state.hold_agent_pace_for_tests(false));
    assert!(typed.is_done(), "full speed out of sight: {typed:?}");

    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"move_window","id":"{page}","workspace":1}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let here = snapshot(&mut control);
    assert!(entry(&here, "Page").contains(r#""workspace":1"#), "{here}");
    assert!(entry(&here, "Page").contains(r#""thread":"t-agent""#), "{here}");
    assert!(here.contains(&format!(r#""active":"{mine}""#)), "{here}");
    assert_eq!(compositor.with(|state| state.window_rects()).len(), 2);
    assert!(has_colour(&compositor.screen(0), AGENTS));
    assert_eq!(place(&mut harness), before, "it keeps the place it had");

    let path = harness.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    assert_eq!(thread.visible_window_ids().unwrap(), vec![page.clone()]);
    let started = std::time::Instant::now();
    let typed = harness
        .thread("t-agent")
        .text(&page, "twenty characters ok", 0)
        .unwrap();
    assert!(typed.is_done(), "{typed:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(400),
        "paced while visible: {:?}",
        started.elapsed()
    );

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"return_window","id":"{mine}"}}"#)),
        r#"{"reply":"error","message":"no thread opened that window"}"#
    );

    compositor.click(
        compositor.with(|state| state.window_rects())[1].x + 5,
        compositor.with(|state| state.window_rects())[1].y + 5,
    );
    press(&compositor, &[KEY_LEFTMETA, KEY_LEFTSHIFT, KEY_0]);
    let back = snapshot(&mut control);
    assert!(entry(&back, "Page").contains(r#""workspace":0"#), "{back}");
    assert!(!has_colour(&compositor.screen(0), AGENTS));

    reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    let rects = compositor.with(|state| state.window_rects());
    compositor.click(rects[0].x + 5, rects[0].y + 5);
    press(&compositor, &[KEY_LEFTMETA, KEY_LEFTSHIFT, KEY_2]);
    let moved = snapshot(&mut control);
    assert!(entry(&moved, "Page").contains(r#""workspace":2"#), "{moved}");

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"return_window","id":"{page}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert!(entry(&snapshot(&mut control), "Page").contains(r#""workspace":0"#));
}

#[test]
fn an_agents_workspace_goes_with_its_threads_last_window() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let agents = open_threads_window(&mut harness, "t-agent", "Page");
    let path = &harness.sockets["t-agent"].path;
    let mut current = ContextWatcher::connect(path).unwrap();
    let mut old = ContextWatcher::connect_at(path, 2).unwrap();
    for watcher in [&current, &old] {
        let page = watcher.state.window_by_title("Page").unwrap();
        assert_eq!(page.thread.as_deref(), Some("t-agent"));
        assert_eq!(page.workspace, 0);
        assert_eq!(watcher.state.visiting, None);
    }
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(current.refresh().unwrap().visiting.as_deref(), Some("t-agent"));
    assert_eq!(old.refresh().unwrap().visiting, None);
    drop(agents);
    let snap = loop {
        let snap = snapshot(&mut control);
        if !snap.contains(r#""title":"Page""#) {
            break snap;
        }
    };
    assert!(snap.contains(r#""visiting":"t-agent""#), "{snap}");
    let mut fresh = ContextWatcher::connect(path).unwrap();
    assert_eq!(fresh.state.visiting.as_deref(), Some("t-agent"));
    assert!(fresh.state.windows.is_empty());
    let legacy = ContextWatcher::connect_at(path, 2).unwrap();
    assert_eq!(legacy.state.workspace, 1);
    assert_eq!(legacy.state.visiting, None);
    assert_eq!(current.refresh().unwrap().visiting.as_deref(), Some("t-agent"));
    assert!(current.state.windows.is_empty());
    assert_eq!(old.refresh().unwrap().visiting, None);
    assert!(old.state.windows.is_empty());
    assert_eq!(
        reply(&mut control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );
    assert!(fresh.wait_next_batch(WAIT).unwrap());
    assert_eq!(fresh.state.visiting, None);
    assert_eq!(current.refresh().unwrap().visiting, None);
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"error","message":"that thread has no Agent's workspace"}"#
    );
}

#[test]
fn an_agents_workspace_needs_no_display() {
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), |state| {
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut agents = open_threads_window(&mut harness, "t-agent", "Page");
    let page = id_of(&snapshot(&mut control), "Page");
    let path = harness.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    let frame = thread.capture_window(&page).expect("captured with no display");
    assert_eq!((frame.width, frame.height), (400, 300));
    let typed = harness.thread("t-agent").text(&page, "hi", 0).unwrap();
    assert!(matches!(typed, OpOutcome::Done { .. }), "{typed:?}");
    assert!(!keys_heard(&mut agents).is_empty());
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"error","message":"no display to show it on"}"#
    );
}

#[test]
fn locked_the_thread_clicks_its_own_window_under_the_lock_screen() {
    use crowbar_probe::LayerRequest;
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut agents = open_threads_window(&mut harness, "t-agent", "Page");
    agents.listen_to_pointer().unwrap();
    let page = id_of(&snapshot(&mut control), "Page");
    reply(
        &mut control,
        &format!(r#"{{"op":"move_window","id":"{page}","workspace":1}}"#),
    );
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: crowbar_compositor::lock::LOCK_NAMESPACE,
                layer: 3,
                anchor: 1 | 2 | 4 | 8,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 1,
            },
            0xff00_00ff,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    compositor.with(|state| state.lock("test"));
    agents.roundtrip().unwrap();
    agents.take_pointer_events().unwrap();

    let clicked = harness.thread("t-agent").click(&page, 20, 20, LEFT, 1, 0).unwrap();
    assert!(
        clicked.is_done(),
        "the lock screen does not cover a thread's own window: {clicked:?}"
    );
    agents.roundtrip().unwrap();
    assert!(
        !agents.take_pointer_events().unwrap().is_empty(),
        "the window heard the click"
    );
}

#[test]
fn a_threads_window_no_display_shows_goes_on_drawing() {
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), |state| {
        state.add_output("TEST-1", (1600, 1000), 60_000);
        state.add_output("TEST-2", (1600, 1000), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _first = open_threads_window(&mut harness, "t-agent", "Page");
    let (mut brought, window) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Brought");
    let id = id_of(&snapshot(&mut control), "Brought");
    reply(
        &mut control,
        &format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#),
    );
    compositor.pointer(10, 10);
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"ok"}"#
    );
    assert!(entry(&snapshot(&mut control), "Brought").contains(r#""workspace":1"#));

    let callback = brought.new_id("wl_callback");
    brought
        .request(window.surface, wl_surface::Request::Frame { callback })
        .unwrap();
    brought.request(window.surface, wl_surface::Request::Commit).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    let mut answered = false;
    while std::time::Instant::now() < deadline && !answered {
        brought.wait_for_events(Duration::from_millis(50)).ok();
        answered = brought.callback_done(callback.0);
    }
    assert!(answered, "a thread's window that no display shows still draws");
}

fn two_displays() -> Compositor {
    Compositor::start_with(common::own_uid(), common::own_uid(), |state| {
        state.add_output("TEST-1", (1600, 1000), 60_000);
        state.add_output("TEST-2", (1600, 1000), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    })
}

/// Asks for a frame and says whether it is answered.
fn frame_answered(client: &mut crowbar_probe::Client, surface: u32) -> bool {
    let callback = client.new_id("wl_callback");
    client
        .request(surface, wl_surface::Request::Frame { callback })
        .unwrap();
    client.request(surface, wl_surface::Request::Commit).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while std::time::Instant::now() < deadline {
        client.wait_for_events(Duration::from_millis(50)).ok();
        if client.callback_done(callback.0) {
            return true;
        }
    }
    false
}

#[test]
fn a_shared_window_a_visit_hides_goes_on_at_full_speed() {
    let compositor = two_displays();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    compositor.pointer(10, 10);
    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    let mine_window = person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    let mine = id_of(&snapshot(&mut control), "Mine");
    let _drawer = open_drawer(&compositor, &mut control);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    assert_eq!(
        reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-agent","kind":"use_window","scope":"allowance","target":"{mine}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    compositor.pointer(10, 10);
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"ok"}"#
    );
    let typed = harness.thread("t-agent").text(&mine, "go", 0).unwrap();
    assert!(typed.is_done(), "{typed:?}");
    assert!(
        frame_answered(&mut person, mine_window.surface),
        "the Agent's window under a visit goes on drawing"
    );
    compositor.with(|state| state.hold_agent_pace_for_tests(true));
    let typed = harness.thread("t-agent").text(&mine, "abcdefghij", 0).unwrap();
    compositor.with(|state| state.hold_agent_pace_for_tests(false));
    assert!(typed.is_done(), "out of sight, it types at full speed: {typed:?}");
}

#[test]
fn another_clients_window_left_in_an_agents_workspace_comes_back_to_the_person() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (mut agents, window) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Page");
    let (_export, handle) = super::xdg_foreign::export(&mut agents, &window);
    let mut person = compositor.app();
    let imported = super::xdg_foreign::import(&mut person, &handle);
    let _dialog = super::xdg_foreign::open_dialog(&mut person, imported, "Picker", (200, 150));
    let snap = snapshot(&mut control);
    let picker = entry(&snap, "Picker");
    assert!(picker.contains(r#""workspace":0"#), "{snap}");
    assert!(
        picker.contains(r#""thread":null"#),
        "the dialog is not the thread's: {snap}"
    );

    let picker_id = id_of(&snap, "Picker");
    reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{picker_id}"}}"#));
    assert!(snapshot(&mut control).contains(r#""visiting":"t-agent""#));
    reply(&mut control, r#"{"op":"focus_workspace","id":1}"#);

    drop(agents);
    let snap = loop {
        let snap = snapshot(&mut control);
        if !snap.contains(r#""title":"Page""#) {
            break snap;
        }
    };
    assert!(entry(&snap, "Picker").contains(r#""workspace":1"#), "{snap}");
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"error","message":"that thread has no Agent's workspace"}"#
    );
}

#[test]
fn a_tile_returned_from_another_display_joins_the_agent_workspaces_split() {
    let compositor = two_displays();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (mut left, a) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Left");
    let show = r#"{"op":"show_agent_workspace","thread":"t-agent"}"#;
    compositor.pointer(100, 100);
    reply(&mut control, show);
    let first = compositor.with(|s| s.window_rects()[0]);
    compositor.click(first.x + 20, first.y + 20);
    compositor.chord(&[KEY_LEFTMETA, 105]);
    left.roundtrip().unwrap();
    left.redraw(&a, (1, 1), AGENTS).unwrap();
    compositor.pointer(800, 300);
    compositor.with(|s| s.pointer_button(0x110, true, 0));
    compositor.pointer(720, 300);
    compositor.with(|s| s.pointer_button(0x110, false, 0));
    left.roundtrip().unwrap();
    left.redraw(&a, (1, 1), AGENTS).unwrap();
    assert_eq!(compositor.with(|s| s.window_rects()[0].width), 556);

    compositor.pointer(1700, 100);
    reply(&mut control, show);
    let (mut right, b) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Right");
    let id = id_of(&snapshot(&mut control), "Right");
    reply(
        &mut control,
        &format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#),
    );
    reply(&mut control, r#"{"op":"focus_workspace","id":1}"#);
    let second = compositor.with(|s| s.window_rects()[0]);
    assert!(second.x >= 1600);
    compositor.click(second.x + 20, second.y + 20);
    compositor.chord(&[KEY_LEFTMETA, 106]);
    right.roundtrip().unwrap();
    right.redraw(&b, (1, 1), AGENTS).unwrap();
    assert_eq!(compositor.with(|s| s.window_rects()[0].width), 796);
    reply(&mut control, &format!(r#"{{"op":"return_window","id":"{id}"}}"#));
    right.roundtrip().unwrap();
    right.redraw(&b, (1, 1), AGENTS).unwrap();
    compositor.pointer(100, 100);
    reply(&mut control, show);
    let mut rects = compositor.with(|s| s.window_rects());
    rects.sort_by_key(|r| r.x);
    assert_eq!(rects[1].x, rects[0].x + rects[0].width + 4);
    assert_eq!(rects[1].width, 716);
}

#[test]
fn the_last_resize_commit_follows_the_agent_workspace_to_the_next_display() {
    let compositor = two_displays();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (mut client, win) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Page");
    let show = r#"{"op":"show_agent_workspace","thread":"t-agent"}"#;
    compositor.pointer(100, 100);
    reply(&mut control, show);
    let before = compositor.with(|s| s.window_rects()[0]);
    compositor.pointer(before.x - 1, before.y + 10);
    compositor.with(|s| s.pointer_button(0x110, true, 0));
    compositor.pointer(before.x - 21, before.y + 10);
    compositor.with(|s| s.pointer_button(0x110, false, 0));
    client.roundtrip().unwrap();
    compositor.pointer(1700, 100);
    reply(&mut control, show);
    client.redraw(&win, (1, 1), AGENTS).unwrap();
    let after = compositor.with(|s| s.window_rects()[0]);
    assert_eq!(after.width, before.width + 20);
    assert_eq!(after.x + after.width, before.x + before.width + 1600);
}

#[test]
fn a_visit_ends_with_its_display_and_a_threads_windows_end_with_its_socket() {
    let compositor = two_displays();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    compositor.pointer(1700, 10);
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"ok"}"#
    );
    assert!(entry(&snapshot(&mut control), "Page").contains(r#""output":"TEST-2""#));
    let second = compositor.with(|state| state.outputs()[1].number);
    compositor.with(move |state| state.remove_output(second));
    let snap = snapshot(&mut control);
    assert!(snap.contains(r#""visiting":null"#), "{snap}");
    assert!(entry(&snap, "Page").contains(r#""workspace":0"#), "{snap}");
    assert!(entry(&snap, "Page").contains(r#""output":"""#), "{snap}");

    let socket = harness.sockets.remove("t-agent").unwrap();
    harness.lever.destroy_thread_socket(&socket).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while snapshot(&mut control).contains(r#""title":"Page""#) {
        assert!(
            std::time::Instant::now() < deadline,
            "the thread's window outlived its socket"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#),
        r#"{"reply":"error","message":"that thread has no Agent's workspace"}"#
    );
}

#[test]
fn a_window_that_opens_under_a_visit_does_not_take_the_persons_keys() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut agents = open_threads_window(&mut harness, "t-agent", "Page");
    reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    let rect = compositor.with(|state| state.window_rects())[0];
    compositor.click(rect.x + 10, rect.y + 10);
    keys_heard(&mut agents);

    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    person.open_toplevel("Late", "foot", (300, 200), PERSON).unwrap();
    let snap = snapshot(&mut control);
    assert!(entry(&snap, "Late").contains(r#""attention":true"#), "{snap}");
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(
        keys_heard(&mut agents),
        vec![KEY_A, KEY_A],
        "the keys stay where the person looks"
    );
    assert!(keys_heard(&mut person).is_empty());
}

#[test]
fn locked_a_capture_of_a_threads_window_shows_no_pointer_of_the_persons() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    let page = id_of(&snapshot(&mut control), "Page");
    reply(
        &mut control,
        &format!(r#"{{"op":"move_window","id":"{page}","workspace":1}}"#),
    );
    let rect = compositor.with(|state| state.window_rects())[0];
    compositor.pointer(rect.x + rect.width / 2, rect.y + rect.height / 2);
    compositor.with(|state| state.lock("test"));

    let path = harness.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    thread.capture_window(&page).unwrap();
    let still = compositor.wait_until_still();
    thread.capture_window(&page).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        compositor.drawing(),
        still,
        "a locked capture of a thread's window redraws no display"
    );
    let mut session = thread
        .open_window_session_with_options(
            &page,
            fulcrum_wire::protocol::ext_image_copy_capture_v1::ext_image_copy_capture_manager_v1::options::PAINT_CURSORS,
        )
        .unwrap();
    let frame = thread.take_frame(&mut session).unwrap();
    let all_page = (0..frame.height).step_by(4).all(|y| {
        (0..frame.width)
            .step_by(4)
            .all(|x| frame.pixel_rgba(x, y)[..3] == [0xd0, 0x60, 0x10])
    });
    assert!(all_page, "locked, the person's pointer is drawn into no capture");
}

#[test]
fn locked_another_threads_claim_does_not_keep_the_owner_out() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut agents = open_threads_window(&mut harness, "t-agent", "Page");
    let page = id_of(&snapshot(&mut control), "Page");
    let _drawer = open_drawer(&compositor, &mut control);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    assert_eq!(
        reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-other","kind":"use_window","scope":"allowance","target":"{page}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    let typed = harness.thread("t-other").text(&page, "b", 0).unwrap();
    assert!(typed.is_done(), "{typed:?}");
    keys_heard(&mut agents);

    compositor.with(|state| state.lock("test"));
    let held = harness.thread("t-other").text(&page, "b", 0).unwrap();
    assert_eq!(held.reason_str(), Some("locked"), "{held:?}");
    let owner = harness.thread("t-agent").text(&page, "a", 0).unwrap();
    assert!(
        owner.is_done(),
        "the lock frees the window for the thread that opened it: {owner:?}"
    );
    assert!(!keys_heard(&mut agents).is_empty());
}

#[test]
fn a_capture_of_a_window_a_visit_hides_is_drawn() {
    let compositor = two_displays();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    compositor.pointer(10, 10);
    let mut person = compositor.app();
    let mine_window = person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    let mine = id_of(&snapshot(&mut control), "Mine");
    let _drawer = open_drawer(&compositor, &mut control);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    assert_eq!(
        reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-agent","kind":"window","scope":"allowance","target":"{mine}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    compositor.pointer(10, 10);
    reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);

    let callback = person.new_id("wl_callback");
    person
        .request(mine_window.surface, wl_surface::Request::Frame { callback })
        .unwrap();
    person
        .request(mine_window.surface, wl_surface::Request::Commit)
        .unwrap();
    person.roundtrip().unwrap();
    let path = harness.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    thread.capture_window(&mine).expect("captured");
    let deadline = std::time::Instant::now() + WAIT;
    let mut answered = false;
    while std::time::Instant::now() < deadline && !answered {
        person.wait_for_events(Duration::from_millis(50)).ok();
        answered = person.callback_done(callback.0);
    }
    assert!(answered, "a capture lets a window a visit hides draw once");
}

#[test]
fn a_window_a_visit_hides_covers_nothing_the_person_sees() {
    let compositor = two_displays();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    compositor.pointer(10, 10);
    let mut agents = open_threads_window(&mut harness, "t-agent", "Page");
    agents.listen_to_pointer().unwrap();
    let mut person = compositor.app();
    person.open_toplevel("Big", "foot", (1500, 900), PERSON).unwrap();
    let page = id_of(&snapshot(&mut control), "Page");
    compositor.pointer(10, 10);
    reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);

    let started = std::time::Instant::now();
    let moved = harness.thread("t-agent").pointer_move(&page, 380, 280, 0).unwrap();
    assert!(moved.is_done(), "{moved:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(100),
        "the window the person looks at is paced, not taken for covered: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_display_share_pinned_to_a_workspace_does_not_see_a_visit_there() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _theirs = open_threads_window(&mut harness, "t-other", "Theirs");
    let _drawer = open_drawer(&compositor, &mut control);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    assert_eq!(
        reply(
            &mut control,
            r#"{"op":"grant_share","thread":"t-agent","kind":"use_display","scope":"allowance","target":"TEST-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    harness.thread("t-agent");
    let path = harness.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    assert!(
        thread.capture_display("TEST-1").is_ok(),
        "the share covers the display on workspace 1"
    );

    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-other"}"#),
        r#"{"reply":"ok"}"#
    );
    assert!(
        thread.capture_display("TEST-1").is_err(),
        "a share pinned to workspace 1 does not see another thread's Agent's workspace"
    );

    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 3);
        state.handle_key_from(InputSource::Human, 28, false, 4);
    });
    assert_eq!(
        reply(
            &mut control,
            r#"{"op":"grant_share","thread":"t-agent","kind":"display","scope":"once","target":"TEST-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    assert!(thread.capture_display("TEST-1").is_ok());
    assert!(thread.capture_display("TEST-1").is_err(), "a share for once is spent");
}

#[test]
fn a_window_the_person_drags_stays_in_its_agents_workspace() {
    const BTN_LEFT: u32 = 0x110;
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), |state| {
        state.add_output("TEST-1", (1600, 1000), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    let rect = compositor.with(|state| state.window_rects())[0];
    compositor.pointer(rect.x + 20, rect.y + 20);
    compositor.key(KEY_LEFTMETA, true);
    compositor.with(|state| state.pointer_button(BTN_LEFT, true, 0));
    compositor.pointer(1595, 995);
    compositor.with(|state| state.pointer_button(BTN_LEFT, false, 0));
    compositor.key(KEY_LEFTMETA, false);
    // Agent's workspace is fixed at 1280x800 and centered on the display.
    let (area_x, area_y) = ((1600 - 1280) / 2, (1000 - 800) / 2);
    let moved = compositor.with(|state| state.window_rects())[0];
    assert!(moved.x <= area_x + 1280 - 48, "{moved:?}");
    assert!(moved.y <= area_y + 800 - 48, "{moved:?}");
    assert!(moved.x > rect.x, "it moved: {moved:?}");
}

#[test]
fn a_thread_moves_its_own_window_to_the_persons_workspace_without_their_keyboard() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    let snap = snapshot(&mut control);
    let (mine, page) = (id_of(&snap, "Mine"), id_of(&snap, "Page"));
    let path = harness.sockets["t-agent"].path.clone();
    let mut actions = crate::common::windows::WindowsClient::connect(&path).unwrap();
    assert_eq!(actions.move_window(&page, 1).unwrap().name(), "done");
    let moved = snapshot(&mut control);
    assert!(entry(&moved, "Page").contains(r#""workspace":1"#), "{moved}");
    assert!(entry(&moved, "Page").contains(r#""thread":"t-agent""#), "{moved}");
    assert!(
        moved.contains(&format!(r#""active":"{mine}""#)),
        "the person keeps the keyboard: {moved}"
    );
}

#[test]
fn a_display_shared_during_a_visit_is_pinned_to_what_it_shows() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut person = compositor.app();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let _theirs = open_threads_window(&mut harness, "t-other", "Theirs");
    let mine = id_of(&snapshot(&mut control), "Mine");
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-other"}"#),
        r#"{"reply":"ok"}"#
    );
    let _drawer = open_drawer(&compositor, &mut control);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    assert_eq!(
        reply(
            &mut control,
            r#"{"op":"grant_share","thread":"t-agent","kind":"use_display","scope":"allowance","target":"TEST-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let typed = harness.thread("t-agent").text(&mine, "x", 0).unwrap();
    assert_eq!(typed.reason_str(), Some("not_shared"), "{typed:?}");
    let path = harness.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    assert!(thread.capture_window(&mine).is_err(), "the hidden window is not seen");

    let theirs = id_of(&snapshot(&mut control), "Theirs");
    let shown = harness.thread("t-agent").text(&theirs, "y", 0).unwrap();
    assert!(shown.is_done(), "{shown:?}");
    reply(&mut control, r#"{"op":"focus_workspace","id":1}"#);
    let left = harness.thread("t-agent").text(&theirs, "y", 0).unwrap();
    assert_eq!(left.reason_str(), Some("not_shared"), "{left:?}");
}

fn share_display_during_visit(compositor: &Compositor, control: &mut Control, thread: &str, to: &str) {
    assert_eq!(
        reply(
            control,
            &format!(r#"{{"op":"show_agent_workspace","thread":"{thread}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let _drawer = open_drawer(compositor, control);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    assert_eq!(
        reply(
            control,
            &format!(
                r#"{{"op":"grant_share","thread":"{to}","kind":"use_display","scope":"allowance","target":"TEST-1"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
}

#[test]
fn a_thread_no_longer_lists_what_a_display_showed_once_the_visit_ends() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _theirs = open_threads_window(&mut harness, "t-other", "Theirs");
    let theirs = id_of(&snapshot(&mut control), "Theirs");
    share_display_during_visit(&compositor, &mut control, "t-other", "t-agent");
    harness.thread("t-agent");
    let path = harness.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    assert_eq!(thread.visible_window_ids().unwrap(), vec![theirs.clone()]);

    reply(&mut control, r#"{"op":"focus_workspace","id":1}"#);
    assert!(
        thread.visible_window_ids().unwrap().is_empty(),
        "a live list lets go of what the display no longer shows"
    );
}

#[test]
fn focusing_a_window_a_display_shows_leaves_a_visit_on_another_alone() {
    let compositor = two_displays();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    compositor.pointer(1700, 10);
    let mut person = compositor.app();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    let mine = id_of(&snapshot(&mut control), "Mine");
    compositor.pointer(10, 10);
    reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{mine}"}}"#));
    let snap = snapshot(&mut control);
    assert!(
        snap.contains(r#""visiting":"t-agent""#),
        "the visit on the first display stays: {snap}"
    );
    assert!(snap.contains(&format!(r#""active":"{mine}""#)), "{snap}");
}

#[test]
fn a_threads_focus_on_its_own_window_takes_the_person_there_unless_they_type() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut person = compositor.app();
    person.listen_to_keyboard().unwrap();
    person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let _agents = open_threads_window(&mut harness, "t-agent", "Page");
    let page = id_of(&snapshot(&mut control), "Page");
    let path = harness.sockets["t-agent"].path.clone();
    let mut actions = crate::common::windows::WindowsClient::connect(&path).unwrap();

    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(actions.focus_window(&page).unwrap().name(), "typing");
    assert!(snapshot(&mut control).contains(r#""visiting":null"#));
}

/// Another client's picker over a thread's window goes with that window to
/// the person's workspace and back to its Agent's workspace.
#[test]
fn another_clients_dialog_goes_back_with_the_threads_window_it_belongs_to() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let (mut agents, window) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Page");
    let (_export, handle) = super::xdg_foreign::export(&mut agents, &window);
    let mut person = compositor.app();
    let imported = super::xdg_foreign::import(&mut person, &handle);
    let _dialog = super::xdg_foreign::open_dialog(&mut person, imported, "Picker", (200, 150));
    let page = id_of(&snapshot(&mut control), "Page");

    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"move_window","id":"{page}","workspace":1}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let moved = snapshot(&mut control);
    assert!(entry(&moved, "Page").contains(r#""workspace":1"#), "{moved}");
    assert!(entry(&moved, "Picker").contains(r#""workspace":1"#), "{moved}");

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"return_window","id":"{page}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let back = snapshot(&mut control);
    assert!(entry(&back, "Page").contains(r#""workspace":0"#), "{back}");
    assert!(
        entry(&back, "Picker").contains(r#""workspace":0"#),
        "the picker was left behind: {back}"
    );
}

#[test]
fn a_personal_opening_rule_does_not_resize_a_threads_window() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    assert_eq!(
        reply(
            &mut control,
            r#"{"op":"configure_window_default","x_bp":0,"y_bp":0,"width_bp":5000,"height_bp":5000}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let (client, window) = open_threads_window_and_toplevel(&mut harness, "t-placement", "Page");
    let event = client
        .events
        .iter()
        .find(|event| event.object == window.toplevel && event.name == "configure")
        .unwrap();
    assert!(matches!(
        event.args.as_slice(),
        [fulcrum_wire::Arg::Int(0), fulcrum_wire::Arg::Int(0), _]
    ));
}

#[test]
fn an_idle_threads_unseen_windows_are_asked_to_close_and_no_others() {
    use fulcrum_wire::{ObjectId, protocol::xdg_shell::xdg_toplevel};
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut person = compositor.app();
    let mine = person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let (mut other, others) = open_threads_window_and_toplevel(&mut harness, "t-other", "Theirs");
    let (mut agents, page) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Page");
    let brought = agents
        .open_toplevel("Brought", "org.example.Page", (300, 200), AGENTS)
        .unwrap();
    let dialog = agents
        .open_toplevel_then("Dialog", "org.example.Page", (200, 100), AGENTS, |client, window| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(page.toplevel)),
                },
            )
        })
        .unwrap();
    let hidden = agents
        .open_toplevel("Hidden", "org.example.Page", (300, 200), AGENTS)
        .unwrap();
    let id = id_of(&snapshot(&mut control), "Hidden");
    reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{id}"}}"#));
    let id = id_of(&snapshot(&mut control), "Brought");
    reply(
        &mut control,
        &format!(r#"{{"op":"move_window","id":"{id}","workspace":2}}"#),
    );

    let sent_back = agents
        .open_toplevel("Sent back", "org.example.Page", (300, 200), AGENTS)
        .unwrap();
    let now = snapshot(&mut control);
    let named = ["Mine", "Theirs", "Page", "Hidden", "Dialog", "Brought"]
        .map(|title| id_of(&now, title))
        .join("\n");
    let mut asked = |harness: &mut LeverOpsHarness| {
        harness.lever.close_unseen_windows("t-agent", &named).unwrap();
        agents.roundtrip().unwrap();
        [page.toplevel, hidden.toplevel, dialog.toplevel, brought.toplevel]
            .map(|toplevel| agents.take_event(toplevel, "close").is_some())
    };
    reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    assert_eq!(asked(&mut harness), [false; 4], "the person is there");
    reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-other"}"#);
    assert_eq!(asked(&mut harness), [true, true, false, false]);
    reply(&mut control, r#"{"op":"focus_workspace","id":1}"#);
    compositor.with(|state| state.lock("test"));
    assert_eq!(asked(&mut harness), [true, true, false, false], "locked");

    person.roundtrip().unwrap();
    other.roundtrip().unwrap();
    agents.roundtrip().unwrap();
    assert!(
        agents.take_event(sent_back.toplevel, "close").is_none(),
        "a window that came after Lever looked is not named"
    );
    assert!(person.take_event(mine.toplevel, "close").is_none());
    assert!(other.take_event(others.toplevel, "close").is_none());
}

#[test]
fn a_thread_that_is_to_end_has_its_named_windows_asked_to_close_wherever_they_are() {
    use fulcrum_wire::{ObjectId, protocol::xdg_shell::xdg_toplevel};
    let compositor = Compositor::start();
    compositor.with(|state| state.set_close_wait(Duration::from_millis(50)));
    let mut control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut person = compositor.app();
    let mine = person.open_toplevel("Mine", "foot", (300, 200), PERSON).unwrap();
    let (mut other, others) = open_threads_window_and_toplevel(&mut harness, "t-other", "Theirs");
    let (mut agents, notes) = open_threads_window_and_toplevel(&mut harness, "t-agent", "Notes");
    let dialog = agents
        .open_toplevel_then("Dialog", "org.example.Page", (200, 100), AGENTS, |client, window| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(notes.toplevel)),
                },
            )
        })
        .unwrap();
    let hidden = agents
        .open_toplevel("Hidden", "org.example.Page", (300, 200), AGENTS)
        .unwrap();
    let left = agents
        .open_toplevel("Left", "org.example.Page", (300, 200), AGENTS)
        .unwrap();
    let unnamed = agents
        .open_toplevel("Unnamed", "org.example.Page", (300, 200), AGENTS)
        .unwrap();
    for title in ["Notes", "Hidden", "Unnamed"] {
        let id = id_of(&snapshot(&mut control), title);
        reply(
            &mut control,
            &format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#),
        );
    }
    let hidden_id = id_of(&snapshot(&mut control), "Hidden");
    reply(
        &mut control,
        &format!(r#"{{"op":"minimize_window","id":"{hidden_id}"}}"#),
    );
    person.roundtrip().unwrap();
    let mine_id = id_of(&snapshot(&mut control), "Mine");
    reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{mine_id}"}}"#));
    let before = snapshot(&mut control);
    let named = ["Mine", "Theirs", "Notes", "Dialog", "Hidden", "Left"]
        .map(|title| id_of(&before, title))
        .join("\n");

    harness.lever.close_windows("t-agent", &named).unwrap();
    agents.roundtrip().unwrap();
    let asked =
        [notes, dialog, hidden, left, unnamed].map(|window| agents.take_event(window.toplevel, "close").is_some());
    assert_eq!(asked, [true, false, true, true, false]);
    person.roundtrip().unwrap();
    other.roundtrip().unwrap();
    assert!(person.take_event(mine.toplevel, "close").is_none());
    assert!(other.take_event(others.toplevel, "close").is_none());
    assert_eq!(snapshot(&mut control), before, "asking moves and focuses nothing");

    let until = Instant::now() + Duration::from_secs(5);
    while entry(&snapshot(&mut control), "Hidden").contains(r#""minimized":true"#) {
        assert!(
            Instant::now() < until,
            "a minimized window that stays open comes back with what its app asks"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
