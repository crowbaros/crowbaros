//! The Agent's ring and mark: a window a thread opened wears them wherever
//! it goes and whoever holds the keyboard, and only the person's display and
//! the shell's picture of it show them.

use super::{
    agent_workspaces::{id_of, open_drawer, open_threads_window_and_toplevel, reply, snapshot},
    gles::{both_kept, differences},
    xdg_foreign,
};
use crate::common::{Compositor, agent_ops::LeverOpsHarness, capture::ThreadWayland, control::Control};
use crowbar_compositor::{
    CAPTURE_OUTLINE_INNER, FRAME_AGENT, FRAME_AGENT_ON_LIGHT, FRAME_FOCUSED, FRAME_UNFOCUSED, InputSource,
    geometry::Rect, image::Image,
};
use crowbar_probe::{Client, Toplevel};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        crowbar_agent_v1::crowbar_agent_ops_v1::button::LEFT,
        server_decoration::{org_kde_kwin_server_decoration as kde, org_kde_kwin_server_decoration_manager as manager},
        wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as screencopy},
    },
};

const SUPER: u32 = 125;
const UP: u32 = 103;
const KEY_LEFT: u32 = 105;
const RIGHT: u32 = 106;
const F: u32 = 33;
const OK: &str = r#"{"reply":"ok"}"#;
const PERSON: u32 = 0xff20_4080;

struct Desk {
    compositor: Compositor,
    control: Control,
    lever: LeverOpsHarness,
    _person: Client,
    agents: Client,
    window: Toplevel,
    page: String,
}

impl Desk {
    fn new() -> Self {
        let mut desk = Self::untouched();
        desk.drag_bar("Page", (700, 100));
        desk.focus("Mine");
        desk
    }

    fn untouched() -> Self {
        let compositor = Compositor::start();
        let mut control = Control::connect(&compositor);
        let mut lever = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
        let mut person = compositor.app();
        person.listen_to_keyboard().unwrap();
        person.open_toplevel("Mine", "foot", (400, 300), PERSON).unwrap();
        let (agents, window) = open_threads_window_and_toplevel(&mut lever, "t-agent", "Page");
        let page = id_of(&snapshot(&mut control), "Page");
        let mut desk = Self {
            compositor,
            control,
            lever,
            _person: person,
            agents,
            window,
            page,
        };
        desk.bring("Page");
        desk
    }

    fn ask(&mut self, request: &str) {
        assert_eq!(reply(&mut self.control, request), OK, "{request}");
    }

    fn id(&mut self, title: &str) -> String {
        id_of(&snapshot(&mut self.control), title)
    }

    fn bring(&mut self, title: &str) {
        let id = self.id(title);
        self.ask(&format!(r#"{{"op":"move_window","id":"{id}","workspace":1}}"#));
    }

    fn focus(&mut self, title: &str) {
        let id = self.id(title);
        self.ask(&format!(r#"{{"op":"focus_window","id":"{id}"}}"#));
    }

    fn rect(&self, title: &'static str) -> Rect {
        self.compositor.with(move |state| {
            let titles = state.window_requests().into_iter().map(|window| window.title);
            let rects = state.window_rects();
            assert_eq!(titles.len(), rects.len());
            titles
                .zip(rects)
                .find(|(name, _)| name == title)
                .unwrap_or_else(|| panic!("{title} is not shown"))
                .1
        })
    }

    fn drag_bar(&self, title: &'static str, to: (i32, i32)) {
        const BTN_LEFT: u32 = 0x110;
        let rect = self.rect(title);
        self.compositor.pointer(rect.x + 5, rect.y - 15);
        self.compositor.with(|state| state.pointer_button(BTN_LEFT, true, 0));
        self.compositor.pointer(to.0 + 5, to.1 - 15);
        self.compositor.with(|state| state.pointer_button(BTN_LEFT, false, 0));
        self.compositor.pointer(1200, 780);
        assert_eq!((self.rect(title).x, self.rect(title).y), to);
    }

    fn screen(&self) -> Image {
        self.compositor.screen(0)
    }

    fn rings(&self, title: &'static str) -> [u32; 2] {
        let rect = self.rect(title);
        rings(&self.screen(), rect)
    }
}

fn rings(image: &Image, rect: Rect) -> [u32; 2] {
    let y = rect.y + rect.height / 2;
    let left = [2, 1].map(|out| image.pixel(rect.x - out, y).unwrap());
    let right = [2, 1].map(|out| image.pixel(rect.x + rect.width - 1 + out, y).unwrap());
    let below = [2, 1].map(|out| {
        image
            .pixel(rect.x + rect.width / 2, rect.y + rect.height - 1 + out)
            .unwrap()
    });
    assert_eq!((left, left), (right, below), "the ring goes all the way round");
    left
}

fn slot(image: &Image, rect: Rect, index: i32) -> Vec<u32> {
    let (x, y) = (rect.x + 10 + 24 * index, rect.y - 23);
    (y..y + 16)
        .flat_map(|y| (x..x + 16).map(move |x| (x, y)))
        .map(|(x, y)| image.pixel(x, y).unwrap())
        .collect()
}

fn blank(pixels: &[u32]) -> bool {
    pixels.iter().all(|pixel| *pixel == pixels[0])
}

fn style(border: u8, radius: u8, shadow: u8, background: &str, agent: &str) -> String {
    format!(
        r##"{{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#364957","background":"{background}",
            "border":{border},"radius":{radius},"shadow":{shadow},"opacity":100{agent}}}"##
    )
}

#[test]
fn a_threads_window_wears_the_agents_ring_and_mark_and_focus_still_reads_inside_it() {
    let mut desk = Desk::new();
    assert_eq!(desk.rings("Page"), [FRAME_AGENT, FRAME_UNFOCUSED]);
    assert_eq!(desk.rings("Mine"), [FRAME_FOCUSED; 2]);
    let (page, mine) = (desk.rect("Page"), desk.rect("Mine"));
    let shown = desk.screen();
    assert!(!blank(&slot(&shown, page, 0)), "the app keeps its icon");
    assert!(!blank(&slot(&shown, page, 1)), "with the Agent's mark beside it");
    assert!(blank(&slot(&shown, mine, 1)), "the person's window has no mark");

    desk.focus("Page");
    assert_eq!(desk.rings("Page"), [FRAME_AGENT, FRAME_FOCUSED]);
    assert_eq!(desk.rings("Mine"), [FRAME_UNFOCUSED; 2]);

    let page = desk.page.clone();
    desk.ask(&format!(r#"{{"op":"minimize_window","id":"{page}"}}"#));
    assert!(!desk.screen().pixels.contains(&FRAME_AGENT));
    desk.focus("Page");
    assert_eq!(desk.rings("Page"), [FRAME_AGENT, FRAME_FOCUSED]);

    desk.ask(&format!(r#"{{"op":"return_window","id":"{page}"}}"#));
    assert!(!desk.screen().pixels.contains(&FRAME_AGENT));
    desk.ask(r#"{"op":"show_agent_workspace","thread":"t-agent"}"#);
    let there = desk.compositor.with(|state| state.window_rects()[0]);
    assert_eq!(rings(&desk.screen(), there)[0], FRAME_AGENT);
}

#[test]
fn every_frame_style_keeps_the_agents_ring_and_shows_focus_apart_from_it() {
    let mut desk = Desk::new();
    let agent = 0xffee_66bb;
    for (border, radius, shadow) in [
        (2, 0, 0),
        (1, 0, 0),
        (0, 0, 0),
        (2, 14, 12),
        (1, 10, 8),
        (0, 14, 12),
        (0, 0, 12),
    ] {
        desk.ask(&style(border, radius, shadow, "#11161c", r##","agent":"#ee66bb""##));
        for (title, state) in [("Mine", FRAME_UNFOCUSED), ("Page", FRAME_FOCUSED)] {
            desk.focus(title);
            let at = format!("border {border}, radius {radius}, shadow {shadow}, {title} focused");
            let rings = desk.rings("Page");
            if border == 0 {
                assert_eq!(rings[1], agent, "{at}");
                assert_ne!(rings[0], agent, "{at}");
                let page = desk.rect("Page");
                let line = desk.screen().pixel(page.x + 200, page.y - 1);
                assert_eq!(line == Some(FRAME_FOCUSED), title == "Page", "{at}");
            } else {
                assert_eq!(rings, [agent, state], "{at}");
            }
            assert!(!desk.rings("Mine").contains(&agent), "{at}");
        }
    }
}

#[test]
fn the_ring_and_mark_hold_at_each_scale_in_every_mode_on_both_renderers() {
    let mut desk = Desk::new();
    desk.focus("Page");
    for scale in [120_u32, 150, 180, 240] {
        desk.compositor
            .with(move |state| state.set_output_scale(state.outputs()[0].number, scale).unwrap());
        for key in [None, Some(UP), Some(KEY_LEFT), Some(RIGHT), Some(F)] {
            if let Some(key) = key {
                desk.compositor.chord(&[SUPER, key]);
            }
            desk.agents.roundtrip().unwrap();
            let at = format!("scale {scale}, key {key:?}");
            let window = desk.rect("Page");
            let image = desk.screen();
            let pixel = |n: i32| (n * scale as i32 + 60) / 120;
            let y = pixel(window.y + 40);
            let [outer, inner] = if key == Some(F) {
                [0, 1].map(|n| image.pixel(pixel(window.x + n), y).unwrap())
            } else {
                [2, 1].map(|n| image.pixel(pixel(window.x - n), y).unwrap())
            };
            assert_eq!([outer, inner], [FRAME_AGENT, FRAME_FOCUSED], "{at}");
            if key != Some(F) {
                let (left, right) = (pixel(window.x + 34), pixel(window.x + 50));
                let (top, bottom) = (pixel(window.y - 23), pixel(window.y - 7));
                let surface = image.pixel(right + 4, top);
                let inked = (top..bottom)
                    .flat_map(|y| (left..right).map(move |x| (x, y)))
                    .filter(|(x, y)| image.pixel(*x, *y) != surface)
                    .count() as i32;
                assert!(inked * 6 > (right - left) * (bottom - top), "{at}: {inked}");
            }
            if let Some((cpu, gpu)) = both_kept(&desk.compositor) {
                let icon = pixel(window.x + 10)..pixel(window.x + 26);
                let mine = desk.compositor.with(|state| state.window_rects());
                let icons: Vec<_> = mine.iter().map(|r| pixel(r.x + 10)..pixel(r.x + 26)).collect();
                for (x, y, a, b) in differences(&cpu, &gpu) {
                    assert!(
                        icon.contains(&x) || icons.iter().any(|icon| icon.contains(&x)),
                        "{at} ({x},{y}): {a:#x} and {b:#x}"
                    );
                }
            }
            if key == Some(F) {
                desk.compositor.chord(&[SUPER, F]);
            }
        }
        desk.compositor.chord(&[SUPER, RIGHT]);
        desk.agents.roundtrip().unwrap();
    }
}

#[test]
fn a_narrow_threads_window_shows_the_mark_in_the_icons_place() {
    let mut desk = Desk::new();
    let page = desk.rect("Page");
    let mark = slot(&desk.screen(), page, 1);
    for (title, width, left) in [("Slim", 160, 700), ("Sliver", 100, 900)] {
        desk.agents
            .open_toplevel(title, "chromium", (width, 80), PERSON)
            .unwrap();
        desk.bring(title);
        desk.drag_bar(title, (left, 500));
        desk.focus("Mine");
        let rect = desk.rect(title);
        assert_eq!(rect.width, width);
        assert_eq!(desk.rings(title), [FRAME_AGENT, FRAME_UNFOCUSED]);
        assert_eq!(slot(&desk.screen(), rect, 0) == mark, title == "Slim", "{title}");
    }
}

#[test]
fn an_app_that_draws_its_own_titlebar_gets_the_ring_alone() {
    let mut desk = Desk::new();
    let manager = desk.agents.bind(manager::NAME, 1).unwrap();
    let id = desk.agents.new_id(kde::NAME);
    desk.agents
        .request(
            manager,
            manager::Request::Create {
                id,
                surface: ObjectId(desk.window.surface),
            },
        )
        .unwrap();
    desk.agents
        .request(
            id.0,
            kde::Request::RequestMode {
                mode: kde::mode::CLIENT,
            },
        )
        .unwrap();
    desk.agents.roundtrip().unwrap();
    let rect = desk.rect("Page");
    let image = desk.screen();
    assert_eq!(desk.rings("Page"), [FRAME_AGENT, FRAME_UNFOCUSED]);
    assert_eq!(image.pixel(rect.x + 200, rect.y - 2), Some(FRAME_AGENT));
    assert_eq!(image.pixel(rect.x + 200, rect.y - 1), Some(FRAME_UNFOCUSED));
}

#[test]
fn a_dialog_wears_the_ring_while_it_belongs_to_a_threads_window() {
    let mut desk = Desk::new();
    let (_export, handle) = xdg_foreign::export(&mut desk.agents, &desk.window);
    let mut portal = desk.compositor.app();
    let import = xdg_foreign::import(&mut portal, &handle);
    let _dialog = xdg_foreign::open_dialog(&mut portal, import, "Picker", (200, 150));
    desk.focus("Mine");
    assert_eq!(desk.rings("Picker"), [FRAME_AGENT, FRAME_UNFOCUSED]);
    let (drawn, _) = desk.compositor.wait_until_still();
    portal
        .request(
            import,
            fulcrum_wire::protocol::xdg_foreign_unstable_v2::zxdg_imported_v2::Request::Destroy,
        )
        .unwrap();
    portal.roundtrip().unwrap();
    assert_eq!(desk.rings("Picker"), [FRAME_UNFOCUSED; 2]);
    assert!(desk.compositor.wait_until_still().0 > drawn, "the display is redrawn");
}

#[test]
fn the_use_and_capture_outlines_stay_whole_beside_the_ring() {
    let mut desk = Desk::untouched();
    desk.agents.listen_to_pointer().unwrap();
    desk.agents.roundtrip().unwrap();
    let page = desk.page.clone();
    let done = desk.lever.thread("t-agent").click(&page, 60, 60, LEFT, 1, 0).unwrap();
    assert!(done.is_done(), "{done:?}");
    let rect = desk.rect("Page");
    let across = |image: &Image| {
        (-2..5)
            .map(|x| image.pixel(rect.x + x, rect.y + 200).unwrap())
            .collect::<Vec<_>>()
    };
    let canvas = crowbar_compositor::BACKGROUND;
    let using = across(&desk.screen());
    assert_eq!(
        using,
        [
            FRAME_AGENT,
            FRAME_UNFOCUSED,
            FRAME_FOCUSED,
            FRAME_FOCUSED,
            canvas,
            FRAME_FOCUSED,
            FRAME_FOCUSED
        ]
    );
    let path = desk.lever.sockets["t-agent"].path.clone();
    let mut thread = ThreadWayland::connect(&path).unwrap();
    thread.capture_window(&page).unwrap();
    let taken = across(&desk.screen());
    assert_eq!(taken[..4], [FRAME_FOCUSED; 4]);
    assert_eq!(taken[4..6], [CAPTURE_OUTLINE_INNER; 2]);
}

fn screencopy(client: &mut Client) -> Vec<u32> {
    let (width, height) = crate::common::OUTPUT_SIZE;
    let manager = client.bind(screencopy::NAME, 1).unwrap();
    let output = client.bind("wl_output", 4).unwrap();
    let id = client.new_id(frame::NAME);
    client
        .request(
            manager,
            screencopy::Request::CaptureOutput {
                frame: id,
                overlay_cursor: 0,
                output: ObjectId(output),
            },
        )
        .unwrap();
    let buffer = client.shm_buffer((width, height), 0).unwrap();
    client
        .request(
            id.0,
            frame::Request::Copy {
                buffer: ObjectId(buffer.buffer),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    assert!(client.take_event(id.0, "ready").is_some());
    let mut bytes = vec![0; (width * height * 4) as usize];
    assert_eq!(rustix::io::pread(&buffer.file, &mut bytes[..], 0).unwrap(), bytes.len());
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| u32::from_le_bytes(*pixel))
        .collect()
}

#[test]
fn only_the_person_and_the_shells_picture_learn_whose_window_it_is() {
    let mut desk = Desk::new();
    let screen = desk.screen();
    assert!(screen.pixels.contains(&FRAME_AGENT));
    assert_eq!(screencopy(&mut desk.compositor.shell()), screen.pixels);

    let agents = desk.rect("Page");
    let apps = screencopy(&mut desk.compositor.app());
    assert!(!apps.contains(&FRAME_AGENT), "an app is not told");
    let picture = Image {
        width: screen.width,
        height: screen.height,
        pixels: apps,
    };
    assert_eq!(rings(&picture, agents), [FRAME_UNFOCUSED; 2]);
    assert!(blank(&slot(&picture, agents, 1)));
    assert_eq!(slot(&picture, agents, 0), slot(&screen, agents, 0));

    let _drawer = open_drawer(&desk.compositor, &mut desk.control);
    desk.compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    desk.ask(r#"{"op":"grant_share","thread":"t-other","kind":"use_display","scope":"allowance","target":"TEST-1"}"#);
    desk.lever.thread("t-other");
    let path = desk.lever.sockets["t-other"].path.clone();
    let mut other = ThreadWayland::connect(&path).unwrap();
    let taken = other.capture_display("TEST-1").unwrap();
    let rgba = |x: i32, y: i32| taken.pixel_rgba(x as u32, y as u32);
    let [_, r, g, b] = FRAME_UNFOCUSED.to_be_bytes();
    for out in [1, 2] {
        assert_eq!(rgba(agents.x - out, agents.y + 150), [r, g, b, 0xff], "nor a thread");
    }
    let surface = rgba(agents.x + 100, agents.y - 15);
    for y in agents.y - 23..agents.y - 7 {
        for x in agents.x + 34..agents.x + 50 {
            assert_eq!(rgba(x, y), surface);
        }
    }

    desk.control.send(r#"{"op":"lock"}"#);
    while !desk.control.message().starts_with(r#"{"reply""#) {}
    assert!(
        !desk.screen().pixels.contains(&FRAME_AGENT),
        "nor anyone at the lock screen"
    );
}

#[test]
fn the_titlebar_keeps_a_readable_agents_color_whatever_the_shell_sends() {
    let mut desk = Desk::new();
    for (background, agent, expected) in [
        ("#11161c", "", FRAME_AGENT),
        ("#11161c", r##","agent":"#ee66bb""##, 0xffee_66bb),
        ("#11161c", r##","agent":"#201820""##, FRAME_AGENT),
        ("#f4f7f9", "", FRAME_AGENT_ON_LIGHT),
        ("#f4f7f9", r##","agent":"#ffe0f0""##, FRAME_AGENT_ON_LIGHT),
    ] {
        desk.ask(&style(2, 0, 0, background, agent));
        assert_eq!(desk.rings("Page")[0], expected, "{background} {agent}");
    }
    let before = desk.screen();
    for bad in [
        r#","agent":"pink""#,
        r##","agent":"#ee66bb80""##,
        r#","agent":null"#,
        r#","agent":7"#,
    ] {
        let refused = reply(&mut desk.control, &style(2, 0, 0, "#11161c", bad));
        assert!(refused.contains("agent must be an opaque #rrggbb color"), "{refused}");
    }
    assert_eq!(desk.screen(), before);
}
