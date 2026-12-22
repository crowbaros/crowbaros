//! A window's frame can reach a display its client is not on. Whatever
//! happens to the frame, no display keeps an old picture of it, and a commit
//! that leaves the frame alone asks nothing of the other displays.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::{
    agent_workspaces::{id_of, open_threads_window_and_toplevel, reply, snapshot},
    xdg_foreign,
};
use crate::common::{Compositor, agent_ops::LeverOpsHarness, control::Control, own_uid, windows::WindowsClient};
use crowbar_compositor::{
    FRAME_AGENT, State,
    backend::{Backend, Drawn, headless::Headless},
    geometry::Rect,
    image::Image,
};
use crowbar_probe::{Client, LayerRequest, Toplevel};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        server_decoration::{org_kde_kwin_server_decoration as kde, org_kde_kwin_server_decoration_manager as manager},
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            anchor::{LEFT as LEFT_EDGE, RIGHT as RIGHT_EDGE, TOP},
            keyboard_interactivity::EXCLUSIVE,
        },
        xdg_foreign_unstable_v2::zxdg_imported_v2,
        xdg_shell::xdg_toplevel,
    },
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const SUPER: u32 = 125;
const UP: u32 = 103;
const DOWN: u32 = 108;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const F: u32 = 33;
const PERSON: u32 = 0xff20_4080;

#[derive(Default)]
struct Seen {
    image: Option<Image>,
    passes: u32,
    frames: u32,
}

/// What each display was last sent, and how often it was asked to draw.
#[derive(Clone, Default)]
pub(super) struct Screens(Arc<Mutex<HashMap<u64, Seen>>>);

/// The headless backend, with what it sends kept in `screens`.
struct Watched {
    screens: Screens,
    headless: Headless,
}

impl Backend for Watched {
    fn draw(&mut self, state: &State, output: u64) -> Drawn {
        let drawn = self.headless.draw(state, output);
        let mut screens = self.screens.0.lock().unwrap();
        let seen = screens.entry(output).or_default();
        seen.passes += 1;
        if matches!(drawn, Drawn::Sent) {
            seen.image = state.render_output(output);
            seen.frames += 1;
        }
        drawn
    }
}

impl Screens {
    pub(super) fn watch(&self, state: &mut State) {
        state.set_backend(Watched {
            screens: self.clone(),
            headless: Headless::default(),
        });
    }

    fn stale(&self, compositor: &Compositor) -> Option<u64> {
        let screens = self.clone();
        compositor.with(move |state| {
            let screens = screens.0.lock().unwrap();
            state.outputs().iter().map(|output| output.number).find(|number| {
                screens.get(number).and_then(|seen| seen.image.as_ref()) != state.render_output(*number).as_ref()
            })
        })
    }

    /// Waits until every display shows what it would if drawn afresh.
    #[track_caller]
    pub(super) fn settled(&self, compositor: &Compositor, after: &str) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while let Some(number) = self.stale(compositor) {
            assert!(
                Instant::now() < deadline,
                "display {number} keeps an old picture {after}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn drawn(&self) -> Vec<(u32, u32)> {
        let screens = self.0.lock().unwrap();
        let mut numbers: Vec<&u64> = screens.keys().collect();
        numbers.sort_unstable();
        numbers
            .into_iter()
            .map(|number| (screens[number].passes, screens[number].frames))
            .collect()
    }
}

struct Room {
    screens: Screens,
    compositor: Compositor,
    control: Control,
    size: (i32, i32),
}

impl Room {
    fn new(size: (i32, i32), displays: i32) -> Self {
        let screens = Screens::default();
        let backend = screens.clone();
        let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
            backend.watch(state);
            for number in 0..displays {
                state.add_output(&format!("TEST-{number}"), size, 240_000);
            }
        });
        let control = Control::connect(&compositor);
        Self {
            screens,
            compositor,
            control,
            size,
        }
    }

    fn settled(&self, after: &str) {
        self.screens.settled(&self.compositor, after);
    }

    fn ask(&mut self, op: &str, title: &str) {
        let id = id_of(&snapshot(&mut self.control), title);
        let answer = reply(&mut self.control, &format!(r#"{{"op":"{op}","id":"{id}"}}"#));
        assert_eq!(answer, r#"{"reply":"ok"}"#, "{op} {title}");
    }

    fn rect(&self, title: &str) -> Option<Rect> {
        let title = title.to_owned();
        self.compositor.with(move |state| {
            let here = state.window_rects();
            let titles: Vec<String> = state.window_requests().into_iter().map(|window| window.title).collect();
            (titles.len() == here.len())
                .then(|| titles.iter().position(|name| *name == title).map(|at| here[at]))
                .flatten()
        })
    }

    fn drag(&self, button: u32, from: (i32, i32), to: (i32, i32)) {
        self.compositor.pointer(from.0, from.1);
        self.compositor.with(move |state| state.pointer_button(button, true, 0));
        self.compositor
            .pointer(i32::midpoint(from.0, to.0), i32::midpoint(from.1, to.1));
        self.compositor.pointer(to.0, to.1);
        self.compositor
            .with(move |state| state.pointer_button(button, false, 0));
    }

    fn put(&self, title: &str, to: (i32, i32)) {
        let rect = self.rect(title).unwrap();
        self.drag(BTN_LEFT, (rect.x + 5, rect.y - 15), (to.0 + 5, to.1 - 15));
        let rect = self.rect(title).unwrap();
        assert_eq!((rect.x, rect.y), to);
    }

    fn beside(&self) {
        let size = self.size;
        self.compositor.with(move |state| {
            state.add_output("TEST-ADDED", size, 240_000);
        });
    }
}

fn parent(client: &mut Client, import: u32, window: &Toplevel) {
    let surface = ObjectId(window.surface);
    client
        .request(import, zxdg_imported_v2::Request::SetParentOf { surface })
        .unwrap();
    client.roundtrip().unwrap();
}

fn unparent(client: &mut Client, window: &Toplevel) {
    client
        .request(window.toplevel, xdg_toplevel::Request::SetParent { parent: None })
        .unwrap();
    client.roundtrip().unwrap();
}

#[test]
fn a_display_added_beside_a_window_is_cleared_when_the_window_leaves_its_edge() {
    let room = Room::new((640, 400), 1);
    let mut app = room.compositor.app();
    let window = app
        .open_toplevel("Note", "org.example.Note", (200, 100), PERSON)
        .unwrap();
    room.put("Note", (440, 100));
    room.beside();
    room.settled("once the display is there");
    room.compositor.chord(&[SUPER, UP]);
    room.settled("after the maximize");
    app.redraw(&window, (1, 1), PERSON).unwrap();
    room.settled("at the size it was given");
}

#[test]
fn a_window_that_drew_on_a_hidden_workspace_leaves_nothing_behind_after_a_return() {
    let room = Room::new((640, 400), 2);
    let mut app = room.compositor.app();
    let window = app
        .open_toplevel("Note", "org.example.Note", (200, 100), PERSON)
        .unwrap();
    room.put("Note", (440, 100));
    room.settled("at the edge");
    room.compositor.with(|state| state.show_workspace(2));
    room.settled("on another workspace");
    let before = room.screens.drawn();
    app.redraw(&window, (180, 120), 0xff80_2040).unwrap();
    room.compositor.wait_until_still();
    assert_eq!(room.screens.drawn(), before, "a hidden window wakes no display");
    room.compositor.with(|state| state.show_workspace(1));
    room.settled("after the return");
    room.compositor.chord(&[SUPER, UP]);
    room.settled("after the maximize");
}

#[test]
fn a_maximized_window_still_at_its_old_size_is_framed_afresh_on_the_display_it_crosses() {
    let room = Room::new((640, 400), 2);
    let mut lever = LeverOpsHarness::connect(&room.compositor.agent_wayland_socket()).unwrap();
    let (mut agents, page) = open_threads_window_and_toplevel(&mut lever, "t-agent", "Page");
    let (_export, handle) = xdg_foreign::export(&mut agents, &page);
    let mut app = room.compositor.app();
    let import = xdg_foreign::import(&mut app, &handle);
    let window = app
        .open_toplevel("Wide", "org.example.Wide", (638, 100), PERSON)
        .unwrap();
    room.compositor.chord(&[SUPER, UP]);
    let rect = room
        .rect("Wide")
        .or_else(|| room.compositor.with(|state| state.window_rects()).first().copied());
    assert_eq!(rect.map(|rect| (rect.x, rect.width)), Some((2, 638)));
    room.settled("after the maximize");
    parent(&mut app, import, &window);
    room.settled("with a thread's parent");
    assert_eq!(room.compositor.screen(1).pixel(1, 100), Some(FRAME_AGENT));
    app.redraw(&window, (1, 1), PERSON).unwrap();
    room.settled("at the size it was given");
    assert_ne!(room.compositor.screen(1).pixel(1, 100), Some(FRAME_AGENT));
}

#[test]
fn a_commit_near_an_edge_draws_only_the_display_its_window_is_on() {
    let mut room = Room::new((640, 400), 2);
    let mut lever = LeverOpsHarness::connect(&room.compositor.agent_wayland_socket()).unwrap();
    let (mut agents, page) = open_threads_window_and_toplevel(&mut lever, "t-agent", "Page");
    let id = id_of(&snapshot(&mut room.control), "Page");
    reply(
        &mut room.control,
        &format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#),
    );
    for left in [230, 238, 240] {
        room.put("Page", (left, 60));
        room.settled("beside the edge");
        room.compositor.wait_until_still();
        let before = room.screens.drawn();
        for colour in [0xff10_2030, 0xff20_3040, 0xff30_4050] {
            agents.redraw(&page, (400, 300), colour).unwrap();
            room.compositor.wait_until_still();
        }
        let after = room.screens.drawn();
        assert_eq!(after[0], (before[0].0 + 3, before[0].1 + 3), "{left}");
        assert_eq!(after[1], before[1], "{left}: the display beside it is left alone");
    }
    room.compositor.with(|state| state.lock("test"));
    room.compositor.wait_until_still();
    let before = room.screens.drawn();
    for size in [(400, 300), (390, 280), (400, 300)] {
        agents.redraw(&page, size, 0xff40_5060).unwrap();
        room.compositor.wait_until_still();
    }
    assert_eq!(room.screens.drawn(), before, "a locked desktop is left alone");
}

#[test]
fn a_window_that_changes_size_away_from_an_edge_sends_the_other_display_nothing() {
    let room = Room::new((640, 400), 2);
    let mut app = room.compositor.app();
    let window = app
        .open_toplevel("Note", "org.example.Note", (200, 100), PERSON)
        .unwrap();
    room.settled("when it opens");
    room.compositor.wait_until_still();
    let before = room.screens.drawn();
    for width in [210, 220, 230] {
        app.redraw(&window, (width, 100), PERSON).unwrap();
        room.settled("at its new size");
        room.compositor.wait_until_still();
    }
    let after = room.screens.drawn();
    assert_eq!(after[0].1, before[0].1 + 3);
    assert_eq!(after[1].1, before[1].1);
}

#[test]
fn a_dialog_the_agents_workspace_leaves_to_another_threads_window_is_ringed_on_both_displays() {
    let mut room = Room::new((640, 400), 2);
    let mut lever = LeverOpsHarness::connect(&room.compositor.agent_wayland_socket()).unwrap();
    let (mut first, page) = open_threads_window_and_toplevel(&mut lever, "t-first", "Page");
    let (mut second, other) = open_threads_window_and_toplevel(&mut lever, "t-second", "Other");
    let mut app = room.compositor.app();
    let (_page_export, page_handle) = xdg_foreign::export(&mut first, &page);
    let import = xdg_foreign::import(&mut app, &page_handle);
    let dialog = xdg_foreign::open_dialog(&mut app, import, "Picker", (638, 100));
    let (_other_export, other_handle) = xdg_foreign::export(&mut second, &other);
    let import = xdg_foreign::import(&mut app, &other_handle);
    parent(&mut app, import, &dialog);
    assert!(room.rect("Picker").is_none_or(|rect| rect.width == 638));
    room.settled("on the hidden workspace");
    first.show(page.surface, None).unwrap();
    first.roundtrip().unwrap();
    room.settled("on the person's workspace");
    let picker = id_of(&snapshot(&mut room.control), "Picker");
    assert!(!picker.is_empty());
    let ringed = |screen: Image| {
        (0..400).any(|y| screen.pixel(1, y) == Some(FRAME_AGENT) || screen.pixel(0, y) == Some(FRAME_AGENT))
    };
    assert!(ringed(room.compositor.screen(1)), "the ring reaches the next display");
}

/// A window whose titlebar alone is on the second display, above the first.
fn under_a_display() -> (Room, Client, Toplevel) {
    let room = Room::new((640, 400), 2);
    room.compositor.with(|state| {
        let above = state.outputs()[1].number;
        state.set_output_position(above, (0, -400));
    });
    let mut app = room.compositor.app();
    app.listen_to_keyboard().unwrap();
    let window = app
        .open_toplevel("Note", "org.example.Note", (200, 100), PERSON)
        .unwrap();
    room.put("Note", (300, 5));
    room.settled("with a titlebar above");
    (room, app, window)
}

fn layer(shell: &mut Client, anchor: u32, zone: i32, keyboard: u32) {
    let request = LayerRequest {
        namespace: "crowbaros-launcher",
        layer: 2,
        anchor,
        size: (if anchor == TOP { 100 } else { 0 }, 30),
        exclusive_zone: zone,
        keyboard,
    };
    shell.open_layer(request, 0xff30_3030).unwrap();
    shell.roundtrip().unwrap();
}

#[test]
fn a_titlebar_on_another_display_follows_focus_icon_and_restoring() {
    let (mut room, _app, _window) = under_a_display();
    let mut shell = room.compositor.shell();
    layer(&mut shell, TOP, 0, EXCLUSIVE);
    room.settled("after a layer took the keyboard");
    let id = id_of(&snapshot(&mut room.control), "Note");
    let icon = format!(
        r#"{{"op":"window_icon","id":"{id}","rgba":"{}"}}"#,
        "f34113ff".repeat(256)
    );
    assert_eq!(reply(&mut room.control, &icon), r#"{"reply":"ok"}"#);
    room.settled("after its icon changed");
    room.ask("minimize_window", "Note");
    room.settled("after it was minimized");
    let mut person = WindowsClient::connect(&room.compositor.person_actions_socket()).unwrap();
    assert_eq!(person.unminimize_window(&id).unwrap().name(), "done");
    room.settled("after it was restored");
}

#[test]
fn a_titlebar_on_another_display_goes_with_its_window_or_its_apps_wish() {
    let (room, mut app, window) = under_a_display();
    app.open_toplevel("Other", "org.example.Other", (150, 100), PERSON)
        .unwrap();
    room.settled("with another window in use");
    app.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    app.roundtrip().unwrap();
    room.settled("after it closed");

    let (room, mut app, window) = under_a_display();
    let manager = app.bind(manager::NAME, 1).unwrap();
    let id = app.new_id(kde::NAME);
    let surface = ObjectId(window.surface);
    app.request(manager, manager::Request::Create { id, surface }).unwrap();
    app.request(
        id.0,
        kde::Request::RequestMode {
            mode: kde::mode::CLIENT,
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    room.settled("after its app drew a titlebar of its own");
}

#[test]
fn a_titlebar_on_another_display_rises_with_a_window_already_in_use() {
    let (mut room, _app, _window) = under_a_display();
    let mut lever = LeverOpsHarness::connect(&room.compositor.agent_wayland_socket()).unwrap();
    let (_agents, _page) = open_threads_window_and_toplevel(&mut lever, "t-agent", "Page");
    let id = id_of(&snapshot(&mut room.control), "Page");
    reply(
        &mut room.control,
        &format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#),
    );
    room.put("Page", (150, -150));
    room.ask("focus_window", "Note");
    room.ask("focus_window", "Page");
    let mut shell = room.compositor.shell();
    room.settled("with the thread's window over it");
    layer(&mut shell, TOP, 0, EXCLUSIVE);
    room.settled("with the keyboard elsewhere");
    room.ask("focus_window", "Note");
    room.settled("after it rose");
}

#[test]
fn a_dialog_of_a_hidden_window_loses_the_ring_on_every_display_when_that_closes() {
    let (room, mut app, window) = under_a_display();
    let mut lever = LeverOpsHarness::connect(&room.compositor.agent_wayland_socket()).unwrap();
    let (mut agents, page) = open_threads_window_and_toplevel(&mut lever, "t-agent", "Page");
    let (_export, handle) = xdg_foreign::export(&mut agents, &page);
    let import = xdg_foreign::import(&mut app, &handle);
    parent(&mut app, import, &window);
    room.settled("as the hidden window's dialog");
    assert_eq!(room.compositor.screen(1).pixel(400, 400 - 27), Some(FRAME_AGENT));
    agents.show(page.surface, None).unwrap();
    agents.roundtrip().unwrap();
    room.settled("after the hidden window closed");
    assert_ne!(room.compositor.screen(1).pixel(400, 400 - 27), Some(FRAME_AGENT));
}

#[test]
fn a_maximized_window_too_wide_for_its_display_makes_room_for_a_bar_on_the_next_one_too() {
    let room = Room::new((640, 400), 2);
    let mut app = room.compositor.app();
    app.open_toplevel("Wide", "org.example.Wide", (638, 100), PERSON)
        .unwrap();
    room.compositor.chord(&[SUPER, UP]);
    room.settled("after the maximize");
    let before = room.rect("Wide").unwrap();
    let mut shell = room.compositor.shell();
    layer(&mut shell, TOP | LEFT_EDGE | RIGHT_EDGE, 30, 0);
    room.settled("after the bar came");
    assert_eq!(room.rect("Wide").unwrap().y, before.y + 30);
}

#[test]
fn a_dialog_left_by_the_agents_workspace_casts_its_shadow_on_every_display_it_reaches() {
    let mut room = Room::new((640, 400), 2);
    let style = r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#364957","background":"#f4f7f9",
        "border":2,"radius":0,"shadow":12,"opacity":100}"##;
    assert_eq!(reply(&mut room.control, style), r#"{"reply":"ok"}"#);
    let mut lever = LeverOpsHarness::connect(&room.compositor.agent_wayland_socket()).unwrap();
    let (mut agents, page) = open_threads_window_and_toplevel(&mut lever, "t-agent", "Page");
    let (_export, handle) = xdg_foreign::export(&mut agents, &page);
    let mut app = room.compositor.app();
    let import = xdg_foreign::import(&mut app, &handle);
    let _dialog = xdg_foreign::open_dialog(&mut app, import, "Picker", (200, 150));
    let show = r#"{"op":"show_agent_workspace","thread":"t-agent"}"#;
    assert_eq!(reply(&mut room.control, show), r#"{"reply":"ok"}"#);
    let rects = room.compositor.with(|state| state.window_rects());
    let from = (rects[1].x + 5, rects[1].y - 15);
    room.drag(BTN_LEFT, from, (630, from.1));
    room.compositor.with(|state| state.show_workspace(1));
    room.settled("back on the person's workspace");
    let beside = room.compositor.screen(1);
    agents.show(page.surface, None).unwrap();
    agents.roundtrip().unwrap();
    room.settled("after the thread's window closed");
    assert_ne!(room.compositor.screen(1), beside, "the shadow reaches the next display");
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: i32) -> i32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 16) % sides as u64) as i32
    }
}

fn walk(seed: u64, steps: usize) {
    const SIZE: (i32, i32) = (400, 260);
    const TITLES: [&str; 3] = ["One", "Two", "Three"];
    let mut room = Room::new(SIZE, 3);
    room.compositor.with(|state| {
        let below = state.outputs()[2].number;
        state.set_output_position(below, (0, SIZE.1));
    });
    let mut lever = LeverOpsHarness::connect(&room.compositor.agent_wayland_socket()).unwrap();
    let (mut agents, page) = open_threads_window_and_toplevel(&mut lever, "t-agent", "Page");
    let id = id_of(&snapshot(&mut room.control), "Page");
    reply(
        &mut room.control,
        &format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#),
    );
    let (_export, handle) = xdg_foreign::export(&mut agents, &page);
    let mut app = room.compositor.app();
    app.listen_to_keyboard().unwrap();
    let import = xdg_foreign::import(&mut app, &handle);
    let open = |app: &mut Client, title| app.open_toplevel(title, "org.example.Walk", (170, 90), PERSON).unwrap();
    let mut windows: Vec<Toplevel> = TITLES.iter().map(|title| open(&mut app, title)).collect();
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut taken = String::new();
    room.settled(&format!("at the start of walk {seed}"));
    for _ in 0..steps {
        let at = dice.roll(3) as usize;
        let title = TITLES[at];
        let step = match dice.roll(16) {
            0..=3 => {
                let to = match dice.roll(4) {
                    0 => (SIZE.0 + dice.roll(5) - 2, 20 + dice.roll(SIZE.1)),
                    1 => (dice.roll(SIZE.0), SIZE.1 + dice.roll(40) - 4),
                    2 => (SIZE.0 - 170 + dice.roll(20) - 4, 40 + dice.roll(60)),
                    _ => (dice.roll(2 * SIZE.0), dice.roll(2 * SIZE.1)),
                };
                if let Some(rect) = room.rect(title) {
                    room.drag(BTN_LEFT, (rect.x + 5, rect.y - 15), to);
                }
                format!("drag {title} to {to:?}")
            }
            4 => {
                room.ask("focus_window", title);
                format!("focus {title}")
            }
            5 => {
                room.ask("minimize_window", title);
                format!("minimize {title}")
            }
            6..=8 => {
                let key = [UP, DOWN, LEFT, RIGHT, F][dice.roll(5) as usize];
                room.compositor.chord(&[SUPER, key]);
                format!("chord {key}")
            }
            9 => {
                parent(&mut app, import, &windows[at]);
                format!("give {title} the thread's parent")
            }
            10 => {
                unparent(&mut app, &windows[at]);
                format!("take {title}'s parent")
            }
            11 | 12 => {
                let size = (150 + dice.roll(60), 60 + dice.roll(80));
                if dice.roll(2) == 0 {
                    app.redraw(&windows[at], size, 0xff00_0000 | dice.roll(0xff_ffff) as u32)
                        .unwrap();
                } else {
                    let buffer = app.shm_buffer(size, PERSON).unwrap();
                    app.show(windows[at].surface, Some(&buffer)).unwrap();
                    app.roundtrip().unwrap();
                }
                format!("commit {title} at {size:?}")
            }
            13 => {
                let workspace = 1 + dice.roll(2) as u32;
                room.compositor.with(move |state| state.show_workspace(workspace));
                format!("workspace {workspace}")
            }
            14 => {
                app.request(windows[at].toplevel, xdg_toplevel::Request::Destroy)
                    .unwrap();
                app.roundtrip().unwrap();
                room.settled(&format!("on walk {seed} after {taken}close {title}"));
                windows[at] = open(&mut app, title);
                format!("close and open {title}")
            }
            _ => {
                let to = (dice.roll(30), dice.roll(30));
                if dice.roll(2) == 0 {
                    room.compositor.with(|state| {
                        if state.outputs().len() == 3 {
                            let last = state.outputs()[2].number;
                            state.remove_output(last);
                        } else {
                            let below = state.add_output("TEST-2", SIZE, 240_000);
                            state.set_output_position(below, (0, SIZE.1));
                        }
                    });
                    "add or remove a display".into()
                } else {
                    if let Some(rect) = room.rect(title) {
                        room.compositor.key(SUPER, true);
                        room.drag(
                            BTN_RIGHT,
                            (rect.x + 9, rect.y + 9),
                            (rect.x + 9 + to.0, rect.y + 9 + to.1),
                        );
                        room.compositor.key(SUPER, false);
                        app.redraw(&windows[at], (170, 90), PERSON).unwrap();
                    }
                    format!("resize {title} by {to:?}")
                }
            }
        };
        taken.push_str(&step);
        taken.push_str(", ");
        room.settled(&format!("on walk {seed} after {taken}"));
    }
}

#[test]
fn no_display_keeps_an_old_picture_on_a_random_walk() {
    for seed in 1..=8 {
        walk(seed, 40);
    }
}
