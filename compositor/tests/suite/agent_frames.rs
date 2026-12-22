//! The Agent's ring and sign: a window a thread opened wears them wherever
//! it goes and whoever holds the keyboard, and only the person's display and
//! the shell's picture of it show them.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use super::{
    agent_workspaces::{entry, id_of, open_drawer, open_threads_window_and_toplevel, reply, snapshot},
    gles::{both_kept, differences},
    xdg_foreign,
};
use crate::common::{
    Compositor, OUTPUT_SIZE, agent_ops::LeverOpsHarness, capture::ThreadWayland, control::Control, own_uid,
};
use crowbar_compositor::{
    CAPTURE_OUTLINE_INNER, FRAME_AGENT, FRAME_AGENT_ON_LIGHT, FRAME_FOCUSED, FRAME_UNFOCUSED, InputSource, State,
    backend::{Backend, Drawn},
    geometry::Rect,
    image::Image,
};
use crowbar_probe::{Client, LayerRequest, Toplevel};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        crowbar_agent_v1::crowbar_agent_ops_v1::button::LEFT,
        server_decoration::{org_kde_kwin_server_decoration as kde, org_kde_kwin_server_decoration_manager as manager},
        wayland::wl_surface,
        wlr_layer_shell_unstable_v1::{
            zwlr_layer_shell_v1::layer::OVERLAY,
            zwlr_layer_surface_v1::{
                self,
                anchor::{self, BOTTOM, TOP},
            },
        },
        wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as screencopy},
        xdg_foreign_unstable_v2::zxdg_imported_v2,
        xdg_shell::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base},
    },
};

const SUPER: u32 = 125;
const UP: u32 = 103;
const KEY_LEFT: u32 = 105;
const RIGHT: u32 = 106;
const F: u32 = 33;
const OK: &str = r#"{"reply":"ok"}"#;
const PERSON: u32 = 0xff20_4080;
const MENU: u32 = 0xff12_ab34;

type Shown = Arc<Mutex<HashMap<u64, Image>>>;

struct Displays(Shown);

impl Backend for Displays {
    fn draw(&mut self, state: &State, output: u64) -> Drawn {
        let image = state.render_output(output).unwrap();
        let mut shown = self.0.lock().unwrap();
        if shown.get(&output) == Some(&image) {
            return Drawn::Nothing;
        }
        shown.insert(output, image);
        Drawn::Sent
    }
}

struct Desk {
    shown: Shown,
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
        Self::on(1)
    }

    fn on(displays: u32) -> Self {
        let shown = Shown::default();
        let backend = Displays(shown.clone());
        let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
            for number in 1..=displays {
                state.add_output(&format!("TEST-{number}"), OUTPUT_SIZE, 60_000);
            }
            state.set_backend(backend);
        });
        let mut control = Control::connect(&compositor);
        let mut lever = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
        let mut person = compositor.app();
        person.listen_to_keyboard().unwrap();
        person.open_toplevel("Mine", "foot", (400, 300), PERSON).unwrap();
        let (agents, window) = open_threads_window_and_toplevel(&mut lever, "t-agent", "Page");
        let page = id_of(&snapshot(&mut control), "Page");
        let mut desk = Self {
            shown,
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
        let mut rect = self.rect(title);
        let display = rect.x / OUTPUT_SIZE.0;
        rect.x -= display * OUTPUT_SIZE.0;
        rings(&self.compositor.screen(display as usize), rect)
    }

    fn settled(&self) {
        self.compositor.wait_until_still();
        let current = self.compositor.with(|state| {
            let numbers: Vec<u64> = state.outputs().iter().map(|output| output.number).collect();
            numbers
                .into_iter()
                .map(|number| (number, state.render_output(number).unwrap()))
                .collect::<HashMap<_, _>>()
        });
        for (number, image) in &*self.shown.lock().unwrap() {
            assert!(current[number] == *image, "display {number} shows an old frame");
        }
    }

    fn reframed(&mut self, titles: &[&'static str], agent: bool, change: impl FnOnce(&mut Self)) {
        self.settled();
        change(self);
        self.settled();
        let told = snapshot(&mut self.control);
        for title in titles {
            let outer = if agent { FRAME_AGENT } else { FRAME_UNFOCUSED };
            assert_eq!(self.rings(title), [outer, FRAME_UNFOCUSED], "{title}");
            let entry = entry(&told, title);
            assert!(entry.contains(&format!(r#""thread":null,"agent":{agent}"#)), "{entry}");
        }
    }
}

fn set_parent(client: &mut Client, window: &Toplevel, parent: Option<&Toplevel>) {
    client
        .request(
            window.toplevel,
            xdg_toplevel::Request::SetParent {
                parent: parent.map(|parent| ObjectId(parent.toplevel)),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
}

fn import_as_parent(client: &mut Client, import: u32, window: &Toplevel) {
    client
        .request(
            import,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(window.surface),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
}

fn forget_import(client: &mut Client, import: u32) {
    client.request(import, zxdg_imported_v2::Request::Destroy).unwrap();
    client.roundtrip().unwrap();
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

fn both_agree(compositor: &Compositor, scale: u32, at: &str) {
    let Some((cpu, gpu)) = both_kept(compositor) else {
        return;
    };
    let pixel = |n: i32| (n * scale as i32 + 60) / 120;
    let windows = compositor.with(|state| state.window_rects());
    for (x, y, a, b) in differences(&cpu, &gpu) {
        let icon = windows.iter().any(|rect| {
            (pixel(rect.x + 10)..pixel(rect.x + 26)).contains(&x)
                && (pixel(rect.y - 23)..pixel(rect.y - 7)).contains(&y)
        });
        assert!(icon, "{at} ({x},{y}): {a:#x} and {b:#x}");
    }
}

fn luminance(argb: u32) -> f64 {
    let [_, r, g, b] = argb.to_be_bytes().map(|channel| {
        let channel = f64::from(channel) / 255.;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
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
fn a_threads_window_wears_the_agents_ring_and_sign_and_focus_still_reads_inside_it() {
    let mut desk = Desk::new();
    assert_eq!(desk.rings("Page"), [FRAME_AGENT, FRAME_UNFOCUSED]);
    assert_eq!(desk.rings("Mine"), [FRAME_FOCUSED; 2]);
    let (page, mine) = (desk.rect("Page"), desk.rect("Mine"));
    let shown = desk.screen();
    assert!(!blank(&slot(&shown, page, 0)), "the app keeps its icon");
    assert!(!blank(&slot(&shown, page, 1)), "with the Agent's sign beside it");
    assert!(blank(&slot(&shown, mine, 1)), "the person's window has no sign");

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
fn the_ring_and_sign_hold_at_each_scale_in_every_mode_on_both_renderers() {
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
            both_agree(&desk.compositor, scale, &at);
            if key == Some(F) {
                desk.compositor.chord(&[SUPER, F]);
            }
        }
        desk.compositor.chord(&[SUPER, RIGHT]);
        desk.agents.roundtrip().unwrap();
    }
}

#[test]
fn rounded_and_shadowed_rings_match_on_both_renderers_at_fractional_scales() {
    let mut desk = Desk::new();
    for scale in [150_u32, 180, 210] {
        desk.compositor
            .with(move |state| state.set_output_scale(state.outputs()[0].number, scale).unwrap());
        for (border, radius, shadow) in [(2, 14, 12), (1, 10, 8), (0, 14, 12), (0, 14, 0)] {
            desk.ask(&style(border, radius, shadow, "#11161c", ""));
            both_agree(
                &desk.compositor,
                scale,
                &format!("scale {scale}, border {border}, radius {radius}, shadow {shadow}"),
            );
        }
    }
}

#[test]
fn a_narrow_threads_window_shows_the_sign_in_the_icons_place() {
    let mut desk = Desk::new();
    let page = desk.rect("Page");
    let sign = slot(&desk.screen(), page, 1);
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
        assert_eq!(slot(&desk.screen(), rect, 0) == sign, title == "Slim", "{title}");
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

fn portal(desk: &mut Desk) -> (Client, u32) {
    let (_, handle) = xdg_foreign::export(&mut desk.agents, &desk.window);
    let mut portal = desk.compositor.app();
    let import = xdg_foreign::import(&mut portal, &handle);
    (portal, import)
}

fn plain(portal: &mut Client, title: &str) -> Toplevel {
    portal.open_toplevel(title, "test.dialog", (200, 150), PERSON).unwrap()
}

#[test]
fn a_dialog_wears_the_ring_while_it_belongs_to_a_threads_window() {
    let mut desk = Desk::new();
    let (mut portal, import) = portal(&mut desk);
    let picker = plain(&mut portal, "Picker");
    desk.drag_bar("Picker", (300, 500));
    desk.focus("Mine");
    desk.reframed(&["Picker"], true, |_| import_as_parent(&mut portal, import, &picker));
    desk.reframed(&["Picker"], false, |_| forget_import(&mut portal, import));
}

#[test]
fn a_window_given_and_denied_a_parent_by_its_own_app_is_drawn_again() {
    let mut desk = Desk::new();
    let (mut portal, import) = portal(&mut desk);
    let picker = xdg_foreign::open_dialog(&mut portal, import, "Picker", (200, 150));
    desk.drag_bar("Picker", (300, 500));
    let folder = plain(&mut portal, "Folder");
    desk.drag_bar("Folder", (700, 500));
    desk.focus("Mine");
    desk.reframed(&["Folder"], true, |_| set_parent(&mut portal, &folder, Some(&picker)));
    desk.reframed(&["Folder"], false, |_| set_parent(&mut portal, &folder, None));
}

#[test]
fn a_dialog_of_a_dialog_on_another_display_is_drawn_again_with_its_parent() {
    let mut desk = Desk::on(2);
    let (mut portal, import) = portal(&mut desk);
    let picker = plain(&mut portal, "Picker");
    desk.drag_bar("Picker", (300, 500));
    let folder = plain(&mut portal, "Folder");
    desk.drag_bar("Folder", (1500, 300));
    set_parent(&mut portal, &folder, Some(&picker));
    desk.focus("Mine");
    let both = ["Picker", "Folder"];
    desk.reframed(&both, true, |_| import_as_parent(&mut portal, import, &picker));
    desk.reframed(&both, false, |_| forget_import(&mut portal, import));
}

#[test]
fn a_dialog_on_another_display_loses_the_ring_with_the_window_it_belonged_to() {
    let mut desk = Desk::on(2);
    let (mut portal, import) = portal(&mut desk);
    let _picker = xdg_foreign::open_dialog(&mut portal, import, "Picker", (200, 150));
    desk.drag_bar("Picker", (1500, 300));
    desk.focus("Mine");
    assert_eq!(desk.rings("Picker"), [FRAME_AGENT, FRAME_UNFOCUSED]);
    desk.settled();
    desk.agents.show(desk.window.surface, None).unwrap();
    desk.agents.roundtrip().unwrap();
    desk.settled();
    assert_eq!(desk.rings("Picker"), [FRAME_UNFOCUSED; 2]);
}

fn stacked() -> (Desk, Client, u32, Toplevel) {
    let mut desk = Desk::on(2);
    desk.compositor.with(|state| {
        let below = state.outputs()[1].number;
        state.set_output_position(below, (0, OUTPUT_SIZE.1));
    });
    let (mut portal, import) = portal(&mut desk);
    let picker = plain(&mut portal, "Picker");
    desk.drag_bar("Picker", (300, OUTPUT_SIZE.1 + 10));
    (desk, portal, import, picker)
}

#[test]
fn a_titlebar_alone_on_the_display_above_is_drawn_again_with_its_dialog() {
    let (mut desk, mut portal, import, picker) = stacked();
    desk.focus("Mine");
    desk.settled();
    let above = |desk: &Desk| desk.compositor.screen(0).pixel(400, OUTPUT_SIZE.1 - 22);
    assert_eq!(above(&desk), Some(FRAME_UNFOCUSED));
    import_as_parent(&mut portal, import, &picker);
    desk.settled();
    assert_eq!(above(&desk), Some(FRAME_AGENT));
    forget_import(&mut portal, import);
    desk.settled();
    assert_eq!(above(&desk), Some(FRAME_UNFOCUSED));
}

#[test]
fn a_border_alone_on_the_display_beside_is_drawn_again_with_its_dialog() {
    let mut desk = Desk::on(2);
    let (mut portal, import) = portal(&mut desk);
    let picker = plain(&mut portal, "Picker");
    desk.drag_bar("Picker", (OUTPUT_SIZE.0, 300));
    desk.focus("Mine");
    desk.settled();
    let beside = |desk: &Desk| desk.compositor.screen(0).pixel(OUTPUT_SIZE.0 - 2, 350);
    for (agent, outer) in [(true, FRAME_AGENT), (false, FRAME_UNFOCUSED)] {
        if agent {
            import_as_parent(&mut portal, import, &picker);
        } else {
            forget_import(&mut portal, import);
        }
        desk.settled();
        assert_eq!(beside(&desk), Some(outer));
    }
}

#[test]
fn a_titlebar_is_drawn_again_when_its_app_is_off_every_display() {
    let mut desk = Desk::new();
    let (mut portal, import) = portal(&mut desk);
    let picker = plain(&mut portal, "Picker");
    desk.drag_bar("Picker", (300, OUTPUT_SIZE.1 + 10));
    desk.focus("Mine");
    desk.settled();
    import_as_parent(&mut portal, import, &picker);
    desk.settled();
    assert_eq!(desk.screen().pixel(400, OUTPUT_SIZE.1 - 22), Some(FRAME_AGENT));
}

#[test]
fn a_minimized_or_closed_window_leaves_the_display_its_titlebar_alone_was_on() {
    let (mut desk, mut portal, _, picker) = stacked();
    desk.focus("Mine");
    desk.settled();
    let id = desk.id("Picker");
    desk.ask(&format!(r#"{{"op":"minimize_window","id":"{id}"}}"#));
    desk.settled();
    desk.ask(&format!(r#"{{"op":"focus_window","id":"{id}"}}"#));
    desk.focus("Mine");
    desk.settled();
    portal.show(picker.surface, None).unwrap();
    portal.roundtrip().unwrap();
    desk.settled();
    let above = desk.compositor.screen(0).pixel(400, OUTPUT_SIZE.1 - 22);
    assert_eq!(above, Some(crowbar_compositor::BACKGROUND));
}

#[test]
fn focus_and_a_resize_draw_the_display_a_titlebar_alone_is_on_or_leaves() {
    let (mut desk, mut portal, _, picker) = stacked();
    desk.focus("Mine");
    desk.drag_bar("Mine", (700, 1000));
    let above = |desk: &Desk| desk.compositor.screen(0).pixel(400, OUTPUT_SIZE.1 - 22);
    assert_eq!(above(&desk), Some(FRAME_UNFOCUSED));
    let id = desk.id("Picker");
    desk.settled();
    desk.ask(&format!(r#"{{"op":"focus_window","id":"{id}"}}"#));
    desk.settled();
    assert_eq!(above(&desk), Some(FRAME_FOCUSED));

    const BTN_RIGHT: u32 = 0x111;
    desk.compositor.pointer(310, 820);
    desk.compositor.key(SUPER, true);
    desk.compositor.with(|state| state.pointer_button(BTN_RIGHT, true, 0));
    desk.compositor.pointer(360, 890);
    portal.roundtrip().unwrap();
    desk.settled();
    portal.redraw(&picker, (1, 1), PERSON).unwrap();
    portal.roundtrip().unwrap();
    desk.settled();
    assert_eq!(desk.rect("Picker"), Rect::new(350, 880, 150, 80));
    assert_eq!(above(&desk), Some(crowbar_compositor::BACKGROUND));
}

#[test]
fn a_dialog_handed_to_a_window_that_is_not_shown_loses_the_ring() {
    let mut desk = Desk::new();
    let (mut portal, import) = portal(&mut desk);
    let picker = plain(&mut portal, "Picker");
    desk.drag_bar("Picker", (300, 500));
    let hidden = desk
        .agents
        .open_toplevel("Hidden", "test.app", (100, 80), PERSON)
        .unwrap();
    let (_, handle) = xdg_foreign::export(&mut desk.agents, &hidden);
    let other = xdg_foreign::import(&mut portal, &handle);
    desk.agents.show(hidden.surface, None).unwrap();
    desk.agents.roundtrip().unwrap();
    desk.focus("Mine");
    desk.reframed(&["Picker"], true, |_| import_as_parent(&mut portal, import, &picker));
    desk.reframed(&["Picker"], false, |_| import_as_parent(&mut portal, other, &picker));
}

#[test]
fn a_borderless_rounded_corner_keeps_the_ring_as_strong_as_any_border() {
    let mut desk = Desk::new();
    for (radius, shadow) in [(14, 0), (14, 12), (6, 4)] {
        let mut corner = |border, agent, title| {
            desk.ask(&style(border, radius, shadow, "#11161c", agent));
            let rect = desk.rect(title);
            let image = desk.screen();
            (rect.y - 45..rect.y - 8)
                .flat_map(|y| (rect.x - 15..rect.x + 10).map(move |x| (x, y)))
                .map(|(x, y)| image.pixel(x, y).unwrap())
                .collect::<Vec<_>>()
        };
        let border = corner(1, "", "Mine");
        let ring = corner(0, r##","agent":"#49d7e8""##, "Page");
        assert!(border.contains(&FRAME_FOCUSED));
        assert!(ring == border, "radius {radius}, shadow {shadow}");
    }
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
    let (width, height) = OUTPUT_SIZE;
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
fn the_screenshot_picker_keeps_the_persons_picture_to_the_person() {
    let mut desk = Desk::new();
    let mut other = desk.compositor.app();
    let live = screencopy(&mut other);
    let mut shell = desk.compositor.shell();
    let mut frozen = screencopy(&mut shell);
    assert!(frozen.contains(&FRAME_AGENT) && !live.contains(&FRAME_AGENT));
    assert!(reply(&mut desk.control, r#"{"op":"prepare_screenshot"}"#).contains(r#""reply":"screenshot""#));
    let picker = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-capture",
                layer: OVERLAY,
                anchor: TOP | BOTTOM | anchor::LEFT | anchor::RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 0,
            },
            PERSON,
        )
        .unwrap();
    frozen[0] = MENU;
    let picture = shell
        .painted_buffer(OUTPUT_SIZE, |x, y| frozen[(y * OUTPUT_SIZE.0 + x) as usize])
        .unwrap();
    shell.show(picker.surface, Some(&picture)).unwrap();
    layer_popup(&mut shell, picker.layer_surface, MENU);
    let screen = desk.screen();
    assert_eq!(screen.pixel(0, 0), Some(MENU), "the person sees the picker");
    assert!(
        screen.pixels.iter().filter(|pixel| **pixel == MENU).count() > 1000,
        "and its menu"
    );
    assert!(screen.pixels.contains(&FRAME_AGENT));
    assert_eq!(screencopy(&mut shell), screen.pixels);
    assert!(screencopy(&mut other) == live, "an app sees the live desktop");

    let _drawer = open_drawer(&desk.compositor, &mut desk.control);
    desk.compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    desk.ask(r#"{"op":"grant_share","thread":"t-other","kind":"use_display","scope":"allowance","target":"TEST-1"}"#);
    desk.lever.thread("t-other");
    let path = desk.lever.sockets["t-other"].path.clone();
    let taken = ThreadWayland::connect(&path)
        .unwrap()
        .capture_display("TEST-1")
        .unwrap();
    for hidden in [MENU, FRAME_AGENT] {
        let [_, r, g, b] = hidden.to_be_bytes();
        let shown = (0..taken.height).any(|y| (0..taken.width).any(|x| taken.pixel_rgba(x, y) == [r, g, b, 0xff]));
        assert!(!shown, "a thread is not shown {hidden:#x}");
    }
}

fn layer_popup(shell: &mut Client, layer: u32, colour: u32) {
    let base = shell.bind(xdg_wm_base::NAME, 6).unwrap();
    let positioner = shell.new_id(xdg_positioner::NAME);
    shell
        .request(base, xdg_wm_base::Request::CreatePositioner { id: positioner })
        .unwrap();
    for request in [
        xdg_positioner::Request::SetSize { width: 120, height: 90 },
        xdg_positioner::Request::SetAnchorRect {
            x: 600,
            y: 600,
            width: 10,
            height: 10,
        },
    ] {
        shell.request(positioner.0, request).unwrap();
    }
    let surface = shell.create_surface().unwrap();
    let xdg = shell.new_id(xdg_surface::NAME);
    shell
        .request(
            base,
            xdg_wm_base::Request::GetXdgSurface {
                id: xdg,
                surface: ObjectId(surface),
            },
        )
        .unwrap();
    let popup = shell.new_id(xdg_popup::NAME);
    shell
        .request(
            xdg.0,
            xdg_surface::Request::GetPopup {
                id: popup,
                parent: None,
                positioner: ObjectId(positioner.0),
            },
        )
        .unwrap();
    shell
        .request(
            layer,
            zwlr_layer_surface_v1::Request::GetPopup {
                popup: ObjectId(popup.0),
            },
        )
        .unwrap();
    shell.request(surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();
    let buffer = shell.shm_buffer((120, 90), colour).unwrap();
    shell.show(surface, Some(&buffer)).unwrap();
    shell.roundtrip().unwrap();
}

#[test]
fn the_ring_wears_the_color_the_shell_sends_and_the_sign_stays_readable() {
    let mut desk = Desk::new();
    desk.focus("Page");
    for (background, agent, expected) in [
        ("#11161c", "", FRAME_AGENT),
        ("#11161c", r##","agent":"#ee66bb""##, 0xffee_66bb),
        ("#11161c", r##","agent":"#201820""##, 0xff20_1820),
        ("#f4f7f9", "", FRAME_AGENT_ON_LIGHT),
        ("#f4f7f9", r##","agent":"#ffe0f0""##, 0xffff_e0f0),
        ("#7f7f7f", r##","agent":"#060606""##, 0xff06_0606),
        ("#111111", r##","agent":"#7c7c7c""##, 0xff7c_7c7c),
    ] {
        desk.ask(&style(2, 0, 0, background, agent));
        assert_eq!(desk.rings("Page")[0], expected, "{background} {agent}");
        let page = desk.rect("Page");
        let screen = desk.screen();
        let bar = luminance(screen.pixel(page.x + 100, page.y - 15).unwrap());
        let clearest = slot(&screen, page, 1)
            .into_iter()
            .map(|pixel| (luminance(pixel).max(bar) + 0.05) / (luminance(pixel).min(bar) + 0.05))
            .fold(0., f64::max);
        assert!(clearest >= 2.7, "{background} {agent}: {clearest:.2}");
        desk.compositor.chord(&[SUPER, F]);
        desk.agents.roundtrip().unwrap();
        assert_eq!(
            desk.screen().pixel(0, 100),
            Some(expected),
            "{background} {agent} fullscreen"
        );
        desk.compositor.chord(&[SUPER, F]);
        desk.agents.roundtrip().unwrap();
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
