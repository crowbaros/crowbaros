//! Fulcrum's self-rendered, unthemed asks and the root helper's socket
//! (ADR 0054, ADR 0055).
//!
//! The root helper connects to `--root-helper-socket`, checked with
//! `SO_PEERCRED` against `--root-helper-uid` (0 in Base). It sends the exact
//! canonical act bytes it will run. Fulcrum draws the ask itself above every
//! surface on the active display using root-owned system fonts (`text.rs`),
//! never trusting any client buffer or user font.
//!
//! A `yes` counts only from a real human `Ctrl+Alt+Enter` confirm chord or a
//! real human pointer click on the Yes button after the ask — and, for a
//! scrolling ask, its end — has been shown unchanged and uncovered for
//! [`ASK_DWELL`] (500 ms). `Escape` or the No button refuses immediately.
//! Nothing from the Agent's pointer, virtual input, or any client counts.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs, io,
    io::{Read, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use cosmic_text::Weight;

use crate::{
    State,
    connections::peer_uid,
    event_loop::{Readiness, TimerId, TimerKey, Token},
    frames::{self, TooLong, Unread},
    geometry::Rect,
    image::Image,
    json::{Value, parse_object, quote},
    log,
    text::{TrustedFonts, sanitize_for_ask},
};

/// Protocol version spoken on the root helper's ask socket.
pub const VERSION: u32 = 1;
/// Minimum unchanged, uncovered display time before a real yes counts (ADR 0054).
pub const ASK_DWELL: Duration = Duration::from_millis(500);
/// Visual progress repaint interval while the half-second wait is running.
const ASK_PROGRESS_TICK: Duration = Duration::from_millis(50);
/// Longest request frame accepted from the root helper (256 KiB).
pub const MAX_ASK_FRAME: usize = 256 * 1024;
/// Maximum queued outbound bytes per root helper connection.
pub const MAX_ASK_PENDING: usize = 2 * 1024 * 1024;
/// Maximum concurrent root helper connections.
pub const MAX_ROOT_CONNECTIONS: usize = 16;
/// Maximum asks waiting behind the one shown, across every connection.
pub const MAX_QUEUED_ASKS: usize = 64;
/// Maximum length of an ask identifier.
const MAX_ID_BYTES: usize = 128;
/// Maximum length of the canonical act text in one ask.
const MAX_ACT_BYTES: usize = 128 * 1024;
/// Logical scroll step per keyboard arrow or wheel tick.
const SCROLL_STEP_LOGICAL: i32 = 36;
/// Evdev button code for the left pointer button.
const BTN_LEFT: u32 = 0x110;

// Unthemed, fixed high-contrast palette for trusted asks (DESIGN.md, ADR 0054).
// `set_theme` can never change any of these colours.
/// Semi-transparent backdrop scrim over the active display (55% black, premultiplied).
pub const ASK_SCRIM: u32 = 0x8c00_0000;
/// Opaque card ground.
pub const ASK_CARD_BG: u32 = 0xff11_161c;
/// Crisp high-contrast outer card border.
pub const ASK_CARD_BORDER: u32 = 0xfff5_fafc;
/// Top authority stripe (amber/gold, visually distinct from desktop Ice).
pub const ASK_AUTHORITY_STRIPE: u32 = 0xffe8_a838;
/// Title text colour.
const ASK_TITLE_TEXT: u32 = 0xfff5_fafc;
/// Subtitle text colour.
const ASK_SUBTITLE_TEXT: u32 = 0xffb8_c7d4;
/// Recessed canonical act box ground.
pub const ASK_ACT_BG: u32 = 0xff0a_0e12;
/// Canonical act box border.
const ASK_ACT_BORDER: u32 = 0xff3b_4a58;
/// Canonical act monospace text colour.
const ASK_ACT_TEXT: u32 = 0xffe6_f0f5;
/// Supporting hint text colour.
const ASK_HINT_TEXT: u32 = 0xff9f_b2c2;
/// Scrollbar track colour.
const ASK_SCROLL_TRACK: u32 = 0xff1b_232c;
/// Scrollbar thumb colour.
const ASK_SCROLL_THUMB: u32 = 0xff6e_8294;
/// No button ground.
pub const ASK_NO_BG: u32 = 0xff22_2b35;
/// No button hover ground.
const ASK_NO_HOVER_BG: u32 = 0xff2e_3a47;
/// No button border.
const ASK_NO_BORDER: u32 = 0xff5a_6d7e;
/// No button label colour.
const ASK_NO_TEXT: u32 = 0xfff5_fafc;
/// Yes button disabled/waiting ground.
pub const ASK_YES_DISABLED_BG: u32 = 0xff1d_242c;
/// Yes button dwell progress fill.
const ASK_YES_PROGRESS_BG: u32 = 0xff23_5242;
/// Yes button disabled border.
const ASK_YES_DISABLED_BORDER: u32 = 0xff38_4654;
/// Yes button disabled label colour.
const ASK_YES_DISABLED_TEXT: u32 = 0xff8f_a3b4;
/// Yes button armed/ready ground.
pub const ASK_YES_READY_BG: u32 = 0xff21_8a62;
/// Yes button armed/ready hover ground.
const ASK_YES_READY_HOVER_BG: u32 = 0xff29_a676;
/// Yes button armed/ready border.
const ASK_YES_READY_BORDER: u32 = 0xff6b_e0b2;
/// Yes button armed/ready label colour.
const ASK_YES_READY_TEXT: u32 = 0xffff_ffff;

/// Test snapshot of the currently active ask card.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskTestState {
    pub id: String,
    pub act: String,
    pub ready: bool,
    pub scrollable: bool,
    pub scroll_y: i32,
    pub max_scroll: i32,
    pub card_rect: Rect,
    pub yes_rect: Rect,
    pub no_rect: Rect,
    pub act_box_rect: Rect,
    pub output: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskCaller {
    Person,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AskOutputInfo {
    number: u64,
    origin: (i32, i32),
    logical_size: (i32, i32),
    scale_120: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskButton {
    Yes,
    No,
}

struct RootHelperListener {
    listener: UnixListener,
    uid: u32,
}

struct RootHelperConnection {
    versioned: bool,
    stream: UnixStream,
    input: Unread,
    output: Vec<u8>,
    writing: bool,
}

struct PendingAsk {
    conn_id: u64,
    id: String,
    act: String,
    caller: AskCaller,
}

struct AskChrome {
    title: crate::text::ShapedText,
    subtitle: crate::text::ShapedText,
    hint_scroll: crate::text::ShapedText,
    hint_wait: crate::text::ShapedText,
    hint_ready: crate::text::ShapedText,
    no_label: crate::text::ShapedText,
    yes_scroll: crate::text::ShapedText,
    yes_wait: crate::text::ShapedText,
    yes_ready: crate::text::ShapedText,
}

struct ActiveAsk {
    conn_id: u64,
    id: String,
    act: String,
    caller: AskCaller,
    /// Scroll offset into the canonical act viewport, in logical pixels.
    scroll_y: i32,
    /// Maximum scroll offset in logical pixels (`0` when the whole act fits).
    max_scroll: i32,
    /// The draw of the ask's display that first holds the card as it is now.
    /// The wait starts when the display has shown that frame, not when the
    /// card was drawn into its image.
    shown_from: Option<u64>,
    /// When a display first showed the ask unchanged, uncovered, and at its
    /// end.
    dwell_started: Option<Instant>,
    dwell_generation: u64,
    dwell_timer: Option<TimerId>,
    progress_timer: Option<TimerId>,
    ready: bool,
    hovered: Option<AskButton>,
    pressed: Option<AskButton>,
    dragging_scrollbar: bool,
    output_number: Option<u64>,
    output_origin: (i32, i32),
    output_logical_size: (i32, i32),
    scale_120: u32,
    /// Card rectangle in output-local logical coordinates.
    card_rect_local: Rect,
    /// Card rectangle in desktop logical coordinates.
    card_rect_desktop: Rect,
    yes_rect_desktop: Rect,
    no_rect_desktop: Rect,
    act_box_desktop: Rect,
    scrollbar_rect_desktop: Option<Rect>,
    /// Cached shaped canonical act (rebuilt only on act text or display layout change).
    shaped_act: Option<crate::text::ShapedText>,
    /// Cached shaped static chrome labels (rebuilt only on layout/scale change).
    chrome: Option<AskChrome>,
    cached_image: Option<Image>,
    serial: u64,
}

#[derive(Default)]
pub(crate) struct Asks {
    listener: Option<RootHelperListener>,
    connections: HashMap<u64, RootHelperConnection>,
    next_conn: u64,
    next_serial: u64,
    active: Option<ActiveAsk>,
    queue: VecDeque<PendingAsk>,
    /// True while no display shows the ask though the desktop is unlocked:
    /// another virtual terminal is showing. The wait stops and starts afresh.
    covered: bool,
    /// Lazily loaded root-owned system fonts (`TrustedFonts`).
    fonts: Option<TrustedFonts>,
}

impl Asks {
    fn fonts(&mut self) -> &mut TrustedFonts {
        self.fonts.get_or_insert_with(TrustedFonts::load_system)
    }

    fn next_serial(&mut self) -> u64 {
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        self.next_serial
    }
}

impl State {
    /// Listens for the root helper's ask socket at `socket`, accepting `uid`
    /// alone (UID 0 in Base, checked via `SO_PEERCRED`).
    pub fn listen_for_root_helper(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        let listener = root_helper_listener(socket)?;
        // Read the fonts now, so the first ask does not hold the event loop
        // while it reads them, and a machine with none says so as it starts.
        if !self.asks.fonts().has_fonts() {
            log::error!("no root-owned system font could be loaded: every ask is refused");
        }
        self.event_loop
            .add(listener.as_fd(), Token::RootHelperListener, false)?;
        self.asks.listener = Some(RootHelperListener { listener, uid });
        Ok(())
    }

    pub(crate) fn accept_root_helper(&mut self) {
        loop {
            let Some(listener) = &self.asks.listener else {
                return;
            };
            let expected_uid = listener.uid;
            let (stream, _) = match listener.listener.accept() {
                Ok(accepted) => accepted,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    log::warning!("the root helper ask channel could not accept: {error}");
                    return;
                }
            };
            match peer_uid(&stream) {
                Ok(peer) if peer == expected_uid => {}
                Ok(peer) => {
                    log::warning!("refused a peer with the wrong user ID {peer} (root helper)");
                    continue;
                }
                Err(error) => {
                    log::warning!("could not read a root helper peer's user ID: {error}");
                    continue;
                }
            }
            if self.asks.connections.len() >= MAX_ROOT_CONNECTIONS {
                log::warning!("refused a root helper connection: already at {MAX_ROOT_CONNECTIONS}");
                continue;
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            self.asks.next_conn += 1;
            let id = self.asks.next_conn;
            if self
                .event_loop
                .add(stream.as_fd(), Token::RootHelper(id), false)
                .is_err()
            {
                continue;
            }
            log::info!("root helper connected id={id}");
            self.asks.connections.insert(
                id,
                RootHelperConnection {
                    versioned: false,
                    stream,
                    input: Unread::default(),
                    output: Vec::new(),
                    writing: false,
                },
            );
        }
    }

    pub(crate) fn root_helper_ready(&mut self, id: u64, readiness: Readiness) {
        let mut close = readiness.hung_up && !readiness.readable;
        if let Some(connection) = self.asks.connections.get_mut(&id) {
            let mut buffer = [0u8; 4096];
            loop {
                if connection.input.len() >= MAX_ASK_FRAME * 2 {
                    break;
                }
                match connection.stream.read(&mut buffer) {
                    Ok(0) => {
                        close = true;
                        break;
                    }
                    Ok(read) => connection.input.extend(&buffer[..read]),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        close = true;
                        break;
                    }
                }
            }
        }
        if self.drain_root_helper_input(id) {
            close = true;
        }
        if !close {
            close = !self.flush_root_helper(id);
        }
        if close {
            self.close_root_helper(id);
        }
    }

    fn drain_root_helper_input(&mut self, id: u64) -> bool {
        loop {
            let message = {
                let Some(connection) = self.asks.connections.get_mut(&id) else {
                    return false;
                };
                match connection.input.take(MAX_ASK_FRAME) {
                    Ok(Some(message)) => message,
                    Ok(None) => return false,
                    Err(TooLong(length)) => {
                        log::warning!(
                            "closed root helper connection id={id}: frame of {length} bytes exceeds {MAX_ASK_FRAME}"
                        );
                        return true;
                    }
                }
            };
            let Some(connection) = self.asks.connections.get_mut(&id) else {
                return false;
            };
            if !connection.versioned {
                if frames::stated_version(&message) != Some(i64::from(VERSION)) {
                    log::warning!("closed root helper connection id={id}: first frame did not state version {VERSION}");
                    return true;
                }
                connection.versioned = true;
                self.send_root_helper(id, &frames::version(VERSION));
                continue;
            }
            match std::str::from_utf8(&message) {
                Ok(text) => {
                    if let Some(reply) = self.handle_root_helper_request(id, text) {
                        self.send_root_helper(id, &reply);
                    }
                }
                Err(_) => self.send_root_helper(id, &error_reply("the request is not UTF-8")),
            }
        }
    }

    fn handle_root_helper_request(&mut self, conn_id: u64, message: &str) -> Option<String> {
        let request = match parse_object(message) {
            Ok(req) => req,
            Err(error) => return Some(error_reply(&format!("not a request: {error}"))),
        };
        let op = match request.get("op") {
            Some(Value::String(op)) => op.as_str(),
            _ => return Some(error_reply("a request names its op")),
        };
        let only = |fields: &[&str], req: &BTreeMap<String, Value>| -> Result<(), String> {
            match req.keys().find(|key| *key != "op" && !fields.contains(&key.as_str())) {
                Some(key) => Err(format!("{op} takes no field {key:?}")),
                None => Ok(()),
            }
        };
        match op {
            "ask" => {
                if let Err(err) = only(&["id", "caller", "act"], &request) {
                    return Some(error_reply(&err));
                }
                let id = match request.get("id") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ID_BYTES => s.clone(),
                    _ => return Some(error_reply("ask requires a non-empty string id")),
                };
                let caller = match request.get("caller") {
                    Some(Value::String(s)) if s == "person" => AskCaller::Person,
                    _ => return Some(error_reply("ask requires caller \"person\"")),
                };
                let act = match request.get("act") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ACT_BYTES => s.clone(),
                    _ => return Some(error_reply("ask requires a non-empty canonical act")),
                };
                if self.has_ask(conn_id, &id) {
                    return Some(error_reply("an ask with that id is already open"));
                }
                // With no trusted font the card would show no act, and a yes
                // would be for something the person never saw.
                if !self.asks.fonts().has_fonts() {
                    return Some(decision_reply(&id, "no", Some("no-trusted-fonts"), &act));
                }
                if self.asks.active.is_some() && self.asks.queue.len() >= MAX_QUEUED_ASKS {
                    return Some(error_reply("too many asks are waiting"));
                }
                let pending = PendingAsk {
                    conn_id,
                    id,
                    act,
                    caller,
                };
                if self.asks.active.is_none() {
                    self.activate_ask(pending);
                } else {
                    self.asks.queue.push_back(pending);
                }
                // Reply is deferred until the person answers yes or no.
                None
            }
            "update" => {
                if let Err(err) = only(&["id", "act"], &request) {
                    return Some(error_reply(&err));
                }
                let id = match request.get("id") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ID_BYTES => s.as_str(),
                    _ => return Some(error_reply("update requires a non-empty string id")),
                };
                let act = match request.get("act") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ACT_BYTES => s.clone(),
                    _ => return Some(error_reply("update requires a non-empty canonical act")),
                };
                if self
                    .asks
                    .active
                    .as_ref()
                    .is_some_and(|a| a.conn_id == conn_id && a.id == id)
                {
                    self.reset_active_ask_dwell();
                    if let Some(active) = self.asks.active.as_mut() {
                        active.act = act;
                        active.scroll_y = 0;
                        active.pressed = None;
                        active.dragging_scrollbar = false;
                    }
                    self.rebuild_active_ask_layout_and_render();
                    self.reconcile_ask_dwell();
                    self.queue_redraw_all();
                    return Some(ok_reply());
                }
                if let Some(queued) = self.asks.queue.iter_mut().find(|q| q.conn_id == conn_id && q.id == id) {
                    queued.act = act;
                    return Some(ok_reply());
                }
                Some(error_reply("no such ask"))
            }
            "cancel" => {
                if let Err(err) = only(&["id"], &request) {
                    return Some(error_reply(&err));
                }
                let id = match request.get("id") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ID_BYTES => s.as_str(),
                    _ => return Some(error_reply("cancel requires a non-empty string id")),
                };
                if self.cancel_ask(conn_id, id) {
                    Some(ok_reply())
                } else {
                    Some(error_reply("no such ask"))
                }
            }
            _ => Some(error_reply(&format!("no op {op:?}"))),
        }
    }

    fn has_ask(&self, conn_id: u64, id: &str) -> bool {
        self.asks
            .active
            .as_ref()
            .is_some_and(|a| a.conn_id == conn_id && a.id == id)
            || self.asks.queue.iter().any(|q| q.conn_id == conn_id && q.id == id)
    }

    fn cancel_ask(&mut self, conn_id: u64, id: &str) -> bool {
        if self
            .asks
            .active
            .as_ref()
            .is_some_and(|a| a.conn_id == conn_id && a.id == id)
        {
            self.dismiss_active_ask();
            return true;
        }
        let before = self.asks.queue.len();
        self.asks.queue.retain(|q| !(q.conn_id == conn_id && q.id == id));
        self.asks.queue.len() != before
    }

    fn send_root_helper(&mut self, id: u64, message: &str) {
        if let Some(connection) = self.asks.connections.get_mut(&id) {
            let frame = frames::frame(message);
            connection.output.extend_from_slice(&frame);
        }
    }

    fn flush_root_helper(&mut self, id: u64) -> bool {
        let Some(connection) = self.asks.connections.get_mut(&id) else {
            return true;
        };
        while !connection.output.is_empty() {
            match connection.stream.write(&connection.output) {
                Ok(0) => return false,
                Ok(written) => {
                    connection.output.drain(..written);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        if connection.output.len() > MAX_ASK_PENDING {
            log::warning!("closed root helper connection id={id} that reads no replies");
            return false;
        }
        let waiting = !connection.output.is_empty();
        if waiting != connection.writing {
            connection.writing = waiting;
            let _ = self
                .event_loop
                .set_writable(connection.stream.as_fd(), Token::RootHelper(id), waiting);
        }
        true
    }

    fn close_root_helper(&mut self, id: u64) {
        if let Some(connection) = self.asks.connections.remove(&id) {
            self.event_loop.remove(connection.stream.as_fd());
            log::info!("root helper disconnected id={id}");
        }
        self.asks.queue.retain(|q| q.conn_id != id);
        if self.asks.active.as_ref().is_some_and(|a| a.conn_id == id) {
            self.dismiss_active_ask();
        }
    }

    fn activate_ask(&mut self, pending: PendingAsk) {
        let serial = self.asks.next_serial();
        self.asks.active = Some(ActiveAsk {
            conn_id: pending.conn_id,
            id: pending.id,
            act: pending.act,
            caller: pending.caller,
            scroll_y: 0,
            max_scroll: 0,
            shown_from: None,
            dwell_started: None,
            dwell_generation: 0,
            dwell_timer: None,
            progress_timer: None,
            ready: false,
            hovered: None,
            pressed: None,
            dragging_scrollbar: false,
            output_number: None,
            output_origin: (0, 0),
            output_logical_size: (0, 0),
            scale_120: crate::output::SCALE_ONE,
            card_rect_local: Rect::default(),
            card_rect_desktop: Rect::default(),
            yes_rect_desktop: Rect::default(),
            no_rect_desktop: Rect::default(),
            act_box_desktop: Rect::default(),
            scrollbar_rect_desktop: None,
            shaped_act: None,
            chrome: None,
            cached_image: None,
            serial,
        });
        if !self.locked() {
            self.input_taken_by_ask();
        }
        self.rebuild_active_ask_layout_and_render();
        self.reconcile_ask_dwell();
        self.queue_redraw_all();
    }

    fn dismiss_active_ask(&mut self) {
        self.reset_active_ask_dwell();
        self.asks.active = None;
        if let Some(next) = self.asks.queue.pop_front() {
            self.activate_ask(next);
        } else {
            self.refresh_keyboard_focus();
            self.refresh_pointer_focus();
            self.queue_redraw_all();
        }
    }

    /// Cancels dwell timers and clears `dwell_started` / `ready` on the active ask.
    fn reset_active_ask_dwell(&mut self) {
        let Some(active) = self.asks.active.as_mut() else {
            return;
        };
        if let Some(timer) = active.dwell_timer.take() {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(timer) = active.progress_timer.take() {
            self.event_loop.cancel_timer(timer);
        }
        active.shown_from = None;
        active.dwell_started = None;
        active.ready = false;
        // A press on Yes belongs to the wait it was made in.
        if active.pressed == Some(AskButton::Yes) {
            active.pressed = None;
        }
        active.dwell_generation = active.dwell_generation.wrapping_add(1);
    }

    /// Starts or updates the half-second wait when the active ask is visible,
    /// unchanged, uncovered, and scrolled to its end.
    fn reconcile_ask_dwell(&mut self) {
        let visible = !self.locked() && !self.asks.covered;
        let Some(active) = self.asks.active.as_mut() else {
            return;
        };
        let can_dwell = visible && active.output_number.is_some() && active.scroll_y >= active.max_scroll;
        if !can_dwell {
            self.reset_active_ask_dwell();
            self.render_active_ask_card(Instant::now());
            return;
        }
        if active.dwell_started.is_some() || active.shown_from.is_some() {
            return;
        }
        // The half second is time the person could see the card. So the
        // clock starts when the display has shown a frame drawn from here on
        // (`ask_frame_presented`), not now: a frame that is slow to reach the
        // display, or never does, takes nothing from the wait.
        let output = active.output_number;
        let next_draw = self
            .outputs
            .iter()
            .find(|candidate| Some(candidate.number) == output)
            .map(|output| output.draws + 1);
        if let Some(active) = self.asks.active.as_mut() {
            active.shown_from = next_draw;
            active.ready = false;
        }
        self.render_active_ask_card(Instant::now());
        self.queue_redraw_all();
    }

    /// The display `number` has shown a frame. If it is the first to hold the
    /// ask as it is now, the half-second wait starts here.
    pub(crate) fn ask_frame_presented(&mut self, number: u64) {
        if self.locked() || self.asks.covered {
            return;
        }
        let presented = self
            .outputs
            .iter()
            .find(|output| output.number == number)
            .map_or(0, |output| output.presented);
        let Some(active) = self.asks.active.as_mut() else {
            return;
        };
        if active.output_number != Some(number)
            || active.dwell_started.is_some()
            || active.shown_from.is_none_or(|draw| presented < draw)
        {
            return;
        }
        active.shown_from = None;
        active.dwell_generation = active.dwell_generation.wrapping_add(1);
        let generation = active.dwell_generation;
        let start = Instant::now();
        active.dwell_started = Some(start);
        active.ready = false;
        active.dwell_timer = Some(
            self.event_loop
                .set_timer(start + ASK_DWELL, TimerKey::AskDwell(generation)),
        );
        active.progress_timer = Some(
            self.event_loop
                .set_timer(start + ASK_PROGRESS_TICK, TimerKey::AskProgress(generation)),
        );
    }

    pub(crate) fn ask_dwell_timer(&mut self, generation: u64) {
        let now = Instant::now();
        let matches = self
            .asks
            .active
            .as_ref()
            .is_some_and(|a| a.dwell_generation == generation);
        if !matches {
            return;
        }
        if self.ask_is_ready(now) {
            if let Some(active) = self.asks.active.as_mut() {
                active.dwell_timer = None;
                if let Some(progress) = active.progress_timer.take() {
                    self.event_loop.cancel_timer(progress);
                }
                active.ready = true;
            }
            self.render_active_ask_card(now);
            self.queue_redraw_all();
        } else if let Some(active) = self.asks.active.as_mut()
            && let Some(start) = active.dwell_started
        {
            let remaining = ASK_DWELL.saturating_sub(now.saturating_duration_since(start));
            let timer = self.event_loop.set_timer(
                now + remaining.max(Duration::from_millis(1)),
                TimerKey::AskDwell(generation),
            );
            active.dwell_timer = Some(timer);
        }
    }

    pub(crate) fn ask_progress_timer(&mut self, generation: u64) {
        let now = Instant::now();
        let Some(active) = self.asks.active.as_mut() else {
            return;
        };
        if active.dwell_generation != generation {
            return;
        }
        active.progress_timer = None;
        if active.ready || active.dwell_started.is_none() || self.lock.locked || self.asks.covered {
            return;
        }
        if let Some(start) = active.dwell_started {
            if now.saturating_duration_since(start) >= ASK_DWELL {
                active.ready = true;
                if let Some(dwell) = active.dwell_timer.take() {
                    self.event_loop.cancel_timer(dwell);
                }
            } else {
                let timer = self
                    .event_loop
                    .set_timer(now + ASK_PROGRESS_TICK, TimerKey::AskProgress(generation));
                if let Some(active) = self.asks.active.as_mut() {
                    active.progress_timer = Some(timer);
                }
            }
        }
        self.render_active_ask_card(now);
        self.queue_redraw_all();
    }

    /// Whether an ask is open on the unlocked desktop, taking its input.
    pub(crate) fn ask_active_unlocked(&self) -> bool {
        self.asks.active.is_some() && !self.locked()
    }

    /// Whether the active ask has met every condition for a real yes at `now`.
    pub(crate) fn ask_is_ready(&self, now: Instant) -> bool {
        if self.locked() || self.asks.covered {
            return false;
        }
        let Some(active) = self.asks.active.as_ref() else {
            return false;
        };
        active.output_number.is_some()
            && active.scroll_y >= active.max_scroll
            && active
                .dwell_started
                .is_some_and(|start| now.saturating_duration_since(start) >= ASK_DWELL)
    }

    /// Called when the desktop locks: hides the ask and resets its dwell wait.
    pub(crate) fn ask_on_lock(&mut self) {
        if self.asks.active.is_some() {
            self.reset_active_ask_dwell();
            if let Some(active) = self.asks.active.as_mut() {
                active.hovered = None;
                active.pressed = None;
                active.dragging_scrollbar = false;
            }
        }
    }

    /// Called when the desktop unlocks: re-shows any active ask with a fresh
    /// half-second wait.
    pub(crate) fn ask_on_unlock(&mut self) {
        if self.asks.active.is_some() {
            // An ask that arrived while the desktop was locked takes its
            // input here, as one that arrives unlocked does when it appears.
            self.input_taken_by_ask();
            self.rebuild_active_ask_layout_and_render();
            self.reconcile_ask_dwell();
            self.queue_redraw_all();
        }
    }

    /// Called when outputs are added, removed, moved, resized, or rescaled.
    pub(crate) fn ask_on_outputs_changed(&mut self) {
        let Some(active) = self.asks.active.as_ref() else {
            return;
        };
        let target = self.active_ask_output_info();
        let changed = match target {
            Some(info) => {
                active.output_number != Some(info.number)
                    || active.output_origin != info.origin
                    || active.output_logical_size != info.logical_size
                    || active.scale_120 != info.scale_120
            }
            None => active.output_number.is_some(),
        };
        if changed {
            self.reset_active_ask_dwell();
            self.rebuild_active_ask_layout_and_render();
            self.reconcile_ask_dwell();
            self.queue_redraw_all();
        }
    }

    /// Attempts to confirm the active ask from a real human confirm chord or
    /// Yes click. Returns `true` only when the ask was ready and answered `yes`.
    pub(crate) fn ask_try_confirm(&mut self) -> bool {
        let now = Instant::now();
        if !self.ask_is_ready(now) {
            return false;
        }
        let Some(active) = self.asks.active.as_ref() else {
            return false;
        };
        let conn_id = active.conn_id;
        let reply = decision_reply(&active.id, "yes", None, &active.act);
        self.send_root_helper(conn_id, &reply);
        if !self.flush_root_helper(conn_id) {
            self.close_root_helper(conn_id);
            return true;
        }
        self.dismiss_active_ask();
        true
    }

    /// Refuses the active ask immediately (real human Escape or No click).
    pub(crate) fn ask_refuse(&mut self) -> bool {
        if !self.ask_active_unlocked() {
            return false;
        }
        let Some(active) = self.asks.active.as_ref() else {
            return false;
        };
        let conn_id = active.conn_id;
        let reply = decision_reply(&active.id, "no", Some("refused"), &active.act);
        self.send_root_helper(conn_id, &reply);
        if !self.flush_root_helper(conn_id) {
            self.close_root_helper(conn_id);
            return true;
        }
        self.dismiss_active_ask();
        true
    }

    /// Scrolls the active ask's act viewport by `delta` logical pixels.
    pub(crate) fn ask_scroll_by(&mut self, delta: i32) {
        if !self.ask_active_unlocked() || delta == 0 {
            return;
        }
        let Some(active) = self.asks.active.as_mut() else {
            return;
        };
        if active.max_scroll <= 0 {
            return;
        }
        let next = active.scroll_y.saturating_add(delta).clamp(0, active.max_scroll);
        if next == active.scroll_y {
            return;
        }
        active.scroll_y = next;
        self.reset_active_ask_dwell();
        self.reconcile_ask_dwell();
        self.queue_redraw_all();
    }

    /// Jumps the active ask's scroll offset directly to `target` logical pixels.
    pub(crate) fn ask_scroll_to(&mut self, target: i32) {
        if !self.ask_active_unlocked() {
            return;
        }
        let Some(active) = self.asks.active.as_mut() else {
            return;
        };
        let next = target.clamp(0, active.max_scroll);
        if next == active.scroll_y {
            return;
        }
        active.scroll_y = next;
        self.reset_active_ask_dwell();
        self.reconcile_ask_dwell();
        self.queue_redraw_all();
    }

    /// Handles real human scroll keys (`Up`, `Down`, `PageUp`, `PageDown`,
    /// `Home`, `End`, `Space`) while an ask is shown.
    pub(crate) fn ask_handle_scroll_key(&mut self, key: u32) -> bool {
        let page = self
            .asks
            .active
            .as_ref()
            .map_or(160, |a| (a.act_box_desktop.height - 24).max(SCROLL_STEP_LOGICAL));
        match key {
            108 => self.ask_scroll_by(SCROLL_STEP_LOGICAL),  // KEY_DOWN
            103 => self.ask_scroll_by(-SCROLL_STEP_LOGICAL), // KEY_UP
            109 | 57 => self.ask_scroll_by(page),            // KEY_PAGEDOWN | KEY_SPACE
            104 => self.ask_scroll_by(-page),                // KEY_PAGEUP
            102 => self.ask_scroll_to(0),                    // KEY_HOME
            107 => {
                let max = self.asks.active.as_ref().map_or(0, |a| a.max_scroll);
                self.ask_scroll_to(max);
            } // KEY_END
            _ => return false,
        }
        true
    }

    /// Handles real human pointer motion while an ask is active.
    pub(crate) fn ask_pointer_motion(&mut self) {
        if !self.ask_active_unlocked() {
            return;
        }
        let (px, py) = (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32);
        let scrollbar_target = self.asks.active.as_ref().and_then(|active| {
            if !active.dragging_scrollbar {
                return None;
            }
            let track = active.scrollbar_rect_desktop?;
            if track.height <= 0 || active.max_scroll <= 0 {
                return Some(0);
            }
            let rel = (py - track.y).clamp(0, track.height);
            Some((i64::from(rel) * i64::from(active.max_scroll) / i64::from(track.height)) as i32)
        });
        if let Some(target) = scrollbar_target {
            self.ask_scroll_to(target);
            return;
        }
        let hovered = self.ask_button_at(px, py);
        let changed = self.asks.active.as_mut().is_some_and(|active| {
            if active.hovered != hovered {
                active.hovered = hovered;
                true
            } else {
                false
            }
        });
        if changed {
            self.render_active_ask_card(Instant::now());
            self.queue_redraw_all();
        }
    }

    /// Handles a real human pointer button event while an ask is active.
    pub(crate) fn ask_pointer_button(&mut self, button: u32, pressed: bool) {
        if !self.ask_active_unlocked() || button != BTN_LEFT {
            return;
        }
        let (px, py) = (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32);
        if pressed {
            if let Some(track) = self.asks.active.as_ref().and_then(|a| a.scrollbar_rect_desktop)
                && rect_contains(track, px, py)
            {
                if let Some(active) = self.asks.active.as_mut() {
                    active.dragging_scrollbar = true;
                    active.pressed = None;
                }
                let max = self.asks.active.as_ref().map_or(0, |a| a.max_scroll);
                if track.height > 0 && max > 0 {
                    let rel = (py - track.y).clamp(0, track.height);
                    let target = (i64::from(rel) * i64::from(max) / i64::from(track.height)) as i32;
                    self.ask_scroll_to(target);
                }
                return;
            }
            let hit = self.ask_button_at(px, py);
            // A press on Yes before the wait is over starts no click: letting
            // go after the wait must not count as a yes.
            let ready = self.ask_is_ready(Instant::now());
            if let Some(active) = self.asks.active.as_mut() {
                active.pressed = hit.filter(|button| *button == AskButton::No || ready);
                active.hovered = hit;
            }
            self.render_active_ask_card(Instant::now());
            self.queue_redraw_all();
        } else {
            let was_dragging = self.asks.active.as_mut().is_some_and(|active| {
                let d = active.dragging_scrollbar;
                active.dragging_scrollbar = false;
                d
            });
            if was_dragging {
                return;
            }
            let hit = self.ask_button_at(px, py);
            let clicked = self
                .asks
                .active
                .as_mut()
                .and_then(|active| active.pressed.take())
                .filter(|pressed_btn| Some(*pressed_btn) == hit);
            match clicked {
                Some(AskButton::No) => {
                    self.ask_refuse();
                }
                Some(AskButton::Yes) => {
                    if !self.ask_try_confirm() {
                        self.render_active_ask_card(Instant::now());
                        self.queue_redraw_all();
                    }
                }
                None => {
                    self.render_active_ask_card(Instant::now());
                    self.queue_redraw_all();
                }
            }
        }
    }

    /// Handles a real human pointer wheel event while an ask is active.
    pub(crate) fn ask_pointer_axis(&mut self, vertical: f64) {
        if !self.ask_active_unlocked() || vertical == 0.0 {
            return;
        }
        let sign = if self.seat.input.natural_scroll { -1.0 } else { 1.0 };
        let pixels = (vertical * sign * 3.0).round() as i32;
        let step = if pixels == 0 {
            if vertical * sign > 0.0 {
                SCROLL_STEP_LOGICAL
            } else {
                -SCROLL_STEP_LOGICAL
            }
        } else {
            pixels
        };
        self.ask_scroll_by(step);
    }

    fn ask_button_at(&self, x: i32, y: i32) -> Option<AskButton> {
        let active = self.asks.active.as_ref()?;
        if rect_contains(active.yes_rect_desktop, x, y) {
            Some(AskButton::Yes)
        } else if rect_contains(active.no_rect_desktop, x, y) {
            Some(AskButton::No)
        } else {
            None
        }
    }

    /// Returns display geometry for the active display where a person's ask
    /// should draw.
    fn active_ask_output_info(&self) -> Option<AskOutputInfo> {
        let (px, py) = (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32);
        let output = self
            .outputs
            .iter()
            .find(|o| rect_contains(o.rect(), px, py))
            .or_else(|| self.outputs.first())?;
        Some(AskOutputInfo {
            number: output.number,
            origin: output.position,
            logical_size: output.logical_size(),
            scale_120: output.scale_120,
        })
    }

    /// Returns the ask scene elements (backdrop scrim + card) for `output_number`,
    /// if the active ask is shown on that output and unlocked/uncovered.
    pub(crate) fn ask_scene_elements(&self, output_number: u64) -> Option<(Rect, Rect, u64)> {
        if self.locked() || self.asks.covered {
            return None;
        }
        let active = self.asks.active.as_ref()?;
        if active.output_number != Some(output_number) {
            return None;
        }
        let scrim = Rect::new(0, 0, active.output_logical_size.0, active.output_logical_size.1);
        Some((scrim, active.card_rect_local, active.serial))
    }

    /// Returns the current rendered physical-pixel card image for CPU/GLES drawing.
    pub(crate) fn ask_rendered_image(&self) -> Option<(u64, &Image)> {
        let active = self.asks.active.as_ref()?;
        let image = active.cached_image.as_ref()?;
        Some((active.serial, image))
    }

    /// Computes card & button geometry on the active display, shapes the exact
    /// canonical act to determine `max_scroll`, and renders the card image.
    fn rebuild_active_ask_layout_and_render(&mut self) {
        let output_info = self.active_ask_output_info();
        let Some(active) = self.asks.active.as_mut() else {
            return;
        };
        let Some(info) = output_info else {
            active.output_number = None;
            active.cached_image = None;
            return;
        };
        let (output_number, origin, logical_size, scale_120) =
            (info.number, info.origin, info.logical_size, info.scale_120);
        active.output_number = Some(output_number);
        active.output_origin = origin;
        active.output_logical_size = logical_size;
        active.scale_120 = scale_120;

        let margin = 24;
        let max_card_w = (logical_size.0 - margin * 2).max(240).min(logical_size.0.max(1));
        let max_card_h = (logical_size.1 - margin * 2).max(200).min(logical_size.1.max(1));
        let card_w = 580.min(max_card_w);

        let scale = f32::from(scale_120 as u16) / 120.0;
        let pad_x = 20;
        let act_pad_x = 12;
        let act_pad_y = 10;
        let scrollbar_w = 12;
        let header_h = 68; // 4px stripe + 16px top pad + title + subtitle + gap
        let footer_h = 84; // hint line + button row + bottom pad

        let inner_w_no_bar = (card_w - pad_x * 2 - act_pad_x * 2).max(120);
        let inner_w_with_bar = (inner_w_no_bar - scrollbar_w).max(100);
        let max_act_box_h = (max_card_h - header_h - footer_h).max(72);

        let sanitized = sanitize_for_ask(&active.act);
        let fonts = self.asks.fonts.get_or_insert_with(TrustedFonts::load_system);
        let mono_size = (13.0 * scale).max(10.0);
        let mono_line = (19.0 * scale).max(14.0);

        let shaped_no_bar = fonts.shape(
            &sanitized,
            mono_size,
            mono_line,
            inner_w_no_bar as f32 * scale,
            true,
            Weight::NORMAL,
        );
        let content_h_no_bar_logical = ((shaped_no_bar.height as f32) / scale).ceil() as i32;
        let needs_scroll = content_h_no_bar_logical + act_pad_y * 2 > max_act_box_h;

        let (act_box_h, max_scroll, shaped_act) = if needs_scroll {
            let shaped_bar = fonts.shape(
                &sanitized,
                mono_size,
                mono_line,
                inner_w_with_bar as f32 * scale,
                true,
                Weight::NORMAL,
            );
            let content_h_logical = ((shaped_bar.height as f32) / scale).ceil() as i32;
            let viewport_h = (max_act_box_h - act_pad_y * 2).max(24);
            (max_act_box_h, (content_h_logical - viewport_h).max(1), shaped_bar)
        } else {
            let desired = (content_h_no_bar_logical + act_pad_y * 2).max(76);
            (desired.min(max_act_box_h), 0, shaped_no_bar)
        };

        let card_h = (header_h + act_box_h + footer_h).min(max_card_h);
        let local_x = ((logical_size.0 - card_w) / 2).max(0);
        let local_y = ((logical_size.1 - card_h) / 2).max(0);
        let card_local = Rect::new(local_x, local_y, card_w, card_h);
        let card_desktop = Rect::new(origin.0 + local_x, origin.1 + local_y, card_w, card_h);

        let act_box_local = Rect::new(pad_x, header_h, card_w - pad_x * 2, act_box_h);
        let act_box_desktop = Rect::new(
            card_desktop.x + act_box_local.x,
            card_desktop.y + act_box_local.y,
            act_box_local.width,
            act_box_local.height,
        );
        let scrollbar_desktop = (max_scroll > 0).then(|| {
            Rect::new(
                act_box_desktop.x + act_box_desktop.width - scrollbar_w + 2,
                act_box_desktop.y + 4,
                scrollbar_w - 4,
                (act_box_desktop.height - 8).max(8),
            )
        });

        let btn_h = 38;
        let btn_y = card_h - 18 - btn_h;
        let yes_w = 196.min((card_w - pad_x * 2 - 12) * 2 / 3);
        let no_w = 116.min(card_w - pad_x * 2 - 12 - yes_w);
        let yes_x = card_w - pad_x - yes_w;
        let no_x = yes_x - 12 - no_w;

        let px = |logical: i32| -> i32 { ((i64::from(logical) * i64::from(scale_120) + 60) / 120) as i32 };
        let card_w_px = px(card_w).max(1);
        let pad_x_px = px(pad_x);
        let no_w_px = px(no_w);
        let yes_w_px = px(yes_w);
        let subtitle_str = match active.caller {
            AskCaller::Person => "Requested by your desktop",
        };
        let chrome = AskChrome {
            title: fonts.shape(
                "Confirm root action",
                (18.0 * scale).max(12.0),
                (24.0 * scale).max(16.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::BOLD,
            ),
            subtitle: fonts.shape(
                subtitle_str,
                (12.0 * scale).max(10.0),
                (16.0 * scale).max(12.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::SEMIBOLD,
            ),
            hint_scroll: fonts.shape(
                "Scroll to the bottom to review the entire act before confirming.",
                (11.5 * scale).max(9.0),
                (15.0 * scale).max(12.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::NORMAL,
            ),
            hint_wait: fonts.shape(
                "Review the exact act above. Yes enables after half a second.",
                (11.5 * scale).max(9.0),
                (15.0 * scale).max(12.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::NORMAL,
            ),
            hint_ready: fonts.shape(
                "Press Ctrl+Alt+Enter or click Yes to allow. Press Escape or click No to refuse.",
                (11.5 * scale).max(9.0),
                (15.0 * scale).max(12.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::NORMAL,
            ),
            no_label: fonts.shape(
                "No (Esc)",
                (13.0 * scale).max(10.0),
                (18.0 * scale).max(14.0),
                (no_w_px - px(8)).max(1) as f32,
                false,
                Weight::SEMIBOLD,
            ),
            yes_scroll: fonts.shape(
                "Scroll to end",
                (13.0 * scale).max(10.0),
                (18.0 * scale).max(14.0),
                (yes_w_px - px(8)).max(1) as f32,
                false,
                Weight::BOLD,
            ),
            yes_wait: fonts.shape(
                "Wait…",
                (13.0 * scale).max(10.0),
                (18.0 * scale).max(14.0),
                (yes_w_px - px(8)).max(1) as f32,
                false,
                Weight::BOLD,
            ),
            yes_ready: fonts.shape(
                "Yes (Ctrl+Alt+Enter)",
                (13.0 * scale).max(10.0),
                (18.0 * scale).max(14.0),
                (yes_w_px - px(8)).max(1) as f32,
                false,
                Weight::BOLD,
            ),
        };

        let active = self.asks.active.as_mut().expect("active ask exists");
        active.max_scroll = max_scroll;
        active.scroll_y = active.scroll_y.clamp(0, max_scroll);
        active.card_rect_local = card_local;
        active.card_rect_desktop = card_desktop;
        active.act_box_desktop = act_box_desktop;
        active.scrollbar_rect_desktop = scrollbar_desktop;
        active.shaped_act = Some(shaped_act);
        active.chrome = Some(chrome);
        active.yes_rect_desktop = Rect::new(card_desktop.x + yes_x, card_desktop.y + btn_y, yes_w, btn_h);
        active.no_rect_desktop = Rect::new(card_desktop.x + no_x, card_desktop.y + btn_y, no_w, btn_h);

        self.render_active_ask_card(Instant::now());
    }

    fn render_active_ask_card(&mut self, now: Instant) {
        let is_locked = self.locked();
        let is_covered = self.asks.covered;
        let serial = self.asks.next_serial();
        let Some(active) = self.asks.active.as_mut() else {
            return;
        };
        if active.output_number.is_none() || active.card_rect_local.is_empty() {
            active.cached_image = None;
            active.serial = serial;
            return;
        }
        let scale_120 = active.scale_120;
        let px = |logical: i32| -> i32 { ((i64::from(logical) * i64::from(scale_120) + 60) / 120) as i32 };

        let card_w_log = active.card_rect_local.width;
        let card_h_log = active.card_rect_local.height;
        let card_w = px(card_w_log).max(1);
        let card_h = px(card_h_log).max(1);

        let at_end = active.scroll_y >= active.max_scroll;
        let progress = if !is_locked && !is_covered && at_end {
            match active.dwell_started {
                Some(start) => {
                    let elapsed = now.saturating_duration_since(start).as_secs_f32();
                    (elapsed / ASK_DWELL.as_secs_f32()).clamp(0.0, 1.0)
                }
                None => 0.0,
            }
        } else {
            0.0
        };
        let ready = !is_locked && !is_covered && at_end && progress >= 1.0;
        active.ready = ready;

        let mut image = Image::new(card_w, card_h);
        // Card ground
        image.fill(Rect::new(0, 0, card_w, card_h), ASK_CARD_BG);
        // 2px outer high-contrast border
        let border = px(2).max(1);
        image.fill(Rect::new(0, 0, card_w, border), ASK_CARD_BORDER);
        image.fill(Rect::new(0, card_h - border, card_w, border), ASK_CARD_BORDER);
        image.fill(Rect::new(0, 0, border, card_h), ASK_CARD_BORDER);
        image.fill(Rect::new(card_w - border, 0, border, card_h), ASK_CARD_BORDER);
        // Top authority stripe inside border
        let stripe_h = px(4).max(2);
        image.fill(
            Rect::new(border, border, card_w - border * 2, stripe_h),
            ASK_AUTHORITY_STRIPE,
        );

        let pad_x = px(20);
        let act_pad_x = px(12);
        let act_pad_y = px(10);
        let scrollbar_w = px(12);
        let header_h = px(68);

        let fonts = self.asks.fonts.get_or_insert_with(TrustedFonts::load_system);

        // Title & subtitle (from cached shaped chrome)
        if let Some(chrome) = active.chrome.as_ref() {
            fonts.draw(
                &mut image,
                &chrome.title,
                (pad_x, border + stripe_h + px(12)),
                Rect::new(pad_x, border + stripe_h, card_w - pad_x * 2, header_h),
                0,
                ASK_TITLE_TEXT,
            );
            fonts.draw(
                &mut image,
                &chrome.subtitle,
                (pad_x, border + stripe_h + px(38)),
                Rect::new(pad_x, border + stripe_h, card_w - pad_x * 2, header_h),
                0,
                ASK_SUBTITLE_TEXT,
            );
        }

        // Act viewport box
        let act_box_local_log = Rect::new(
            active.act_box_desktop.x - active.card_rect_desktop.x,
            active.act_box_desktop.y - active.card_rect_desktop.y,
            active.act_box_desktop.width,
            active.act_box_desktop.height,
        );
        let act_box = Rect::new(
            px(act_box_local_log.x),
            px(act_box_local_log.y),
            px(act_box_local_log.width),
            px(act_box_local_log.height),
        );
        image.fill(act_box, ASK_ACT_BG);
        draw_rect_border(&mut image, act_box, px(1).max(1), ASK_ACT_BORDER);

        let text_w = if active.max_scroll > 0 {
            (act_box.width - act_pad_x * 2 - scrollbar_w).max(60)
        } else {
            (act_box.width - act_pad_x * 2).max(60)
        };
        let act_clip = Rect::new(
            act_box.x + act_pad_x,
            act_box.y + act_pad_y,
            text_w,
            (act_box.height - act_pad_y * 2).max(1),
        );
        if let Some(act_shaped) = active.shaped_act.as_ref() {
            fonts.draw(
                &mut image,
                act_shaped,
                (act_clip.x, act_clip.y),
                act_clip,
                px(active.scroll_y),
                ASK_ACT_TEXT,
            );
        }

        // Scrollbar when scrollable
        if active.max_scroll > 0 {
            let track_x = act_box.x + act_box.width - scrollbar_w + px(2);
            let track_y = act_box.y + px(4);
            let track_w = (scrollbar_w - px(4)).max(4);
            let track_h = (act_box.height - px(8)).max(8);
            image.fill(Rect::new(track_x, track_y, track_w, track_h), ASK_SCROLL_TRACK);

            let total_h = (act_clip.height + px(active.max_scroll)).max(1);
            let thumb_h = ((i64::from(track_h) * i64::from(act_clip.height)) / i64::from(total_h))
                .clamp(i64::from(px(20).max(8)), i64::from(track_h)) as i32;
            let travel = (track_h - thumb_h).max(0);
            let thumb_y =
                track_y + ((i64::from(travel) * i64::from(active.scroll_y)) / i64::from(active.max_scroll)) as i32;
            image.fill(Rect::new(track_x, thumb_y, track_w, thumb_h), ASK_SCROLL_THUMB);
        }

        // Hint line
        let hint_y = act_box.y + act_box.height + px(10);
        if let Some(chrome) = active.chrome.as_ref() {
            let hint_shaped = if !at_end {
                &chrome.hint_scroll
            } else if !ready {
                &chrome.hint_wait
            } else {
                &chrome.hint_ready
            };
            fonts.draw(
                &mut image,
                hint_shaped,
                (pad_x, hint_y),
                Rect::new(pad_x, hint_y, card_w - pad_x * 2, px(24)),
                0,
                ASK_HINT_TEXT,
            );
        }

        // No button
        let no_rect = Rect::new(
            px(active.no_rect_desktop.x - active.card_rect_desktop.x),
            px(active.no_rect_desktop.y - active.card_rect_desktop.y),
            px(active.no_rect_desktop.width),
            px(active.no_rect_desktop.height),
        );
        let no_bg = if active.hovered == Some(AskButton::No) {
            ASK_NO_HOVER_BG
        } else {
            ASK_NO_BG
        };
        image.fill(no_rect, no_bg);
        draw_rect_border(&mut image, no_rect, px(1).max(1), ASK_NO_BORDER);
        if let Some(chrome) = active.chrome.as_ref() {
            let no_tx = no_rect.x + ((no_rect.width - chrome.no_label.width) / 2).max(px(4));
            let no_ty = no_rect.y + ((no_rect.height - chrome.no_label.height) / 2).max(px(2));
            fonts.draw(&mut image, &chrome.no_label, (no_tx, no_ty), no_rect, 0, ASK_NO_TEXT);
        }

        // Yes button
        let yes_rect = Rect::new(
            px(active.yes_rect_desktop.x - active.card_rect_desktop.x),
            px(active.yes_rect_desktop.y - active.card_rect_desktop.y),
            px(active.yes_rect_desktop.width),
            px(active.yes_rect_desktop.height),
        );
        let (yes_bg, yes_border, yes_text_colour) = if !at_end || !ready {
            (ASK_YES_DISABLED_BG, ASK_YES_DISABLED_BORDER, ASK_YES_DISABLED_TEXT)
        } else if active.hovered == Some(AskButton::Yes) {
            (ASK_YES_READY_HOVER_BG, ASK_YES_READY_BORDER, ASK_YES_READY_TEXT)
        } else {
            (ASK_YES_READY_BG, ASK_YES_READY_BORDER, ASK_YES_READY_TEXT)
        };
        image.fill(yes_rect, yes_bg);
        if at_end && !ready && progress > 0.0 {
            let fill_w = ((yes_rect.width as f32) * progress).round() as i32;
            if fill_w > 0 {
                image.fill(
                    Rect::new(yes_rect.x, yes_rect.y, fill_w.min(yes_rect.width), yes_rect.height),
                    ASK_YES_PROGRESS_BG,
                );
            }
        }
        draw_rect_border(&mut image, yes_rect, px(1).max(1), yes_border);
        if let Some(chrome) = active.chrome.as_ref() {
            let yes_label = if !at_end {
                &chrome.yes_scroll
            } else if !ready {
                &chrome.yes_wait
            } else {
                &chrome.yes_ready
            };
            let yes_tx = yes_rect.x + ((yes_rect.width - yes_label.width) / 2).max(px(4));
            let yes_ty = yes_rect.y + ((yes_rect.height - yes_label.height) / 2).max(px(2));
            fonts.draw(&mut image, yes_label, (yes_tx, yes_ty), yes_rect, 0, yes_text_colour);
        }

        active.cached_image = Some(image);
        active.serial = serial;
    }

    /// Snapshot of the active ask card for integration tests.
    #[doc(hidden)]
    pub fn ask_test_state(&self) -> Option<AskTestState> {
        let active = self.asks.active.as_ref()?;
        Some(AskTestState {
            id: active.id.clone(),
            act: active.act.clone(),
            ready: active.ready && self.ask_is_ready(Instant::now()),
            scrollable: active.max_scroll > 0,
            scroll_y: active.scroll_y,
            max_scroll: active.max_scroll,
            card_rect: active.card_rect_desktop,
            yes_rect: active.yes_rect_desktop,
            no_rect: active.no_rect_desktop,
            act_box_rect: active.act_box_desktop,
            output: active.output_number,
        })
    }

    /// The ask is covered while no display shows it though the desktop is
    /// unlocked: the backend says so when another virtual terminal takes the
    /// displays, and again when they are back. The wait stops while it is
    /// covered and starts afresh when it is shown again.
    pub fn ask_set_covered(&mut self, covered: bool) {
        if self.asks.covered == covered {
            return;
        }
        self.asks.covered = covered;
        if covered {
            self.reset_active_ask_dwell();
            if let Some(active) = self.asks.active.as_mut() {
                active.hovered = None;
                active.pressed = None;
                active.dragging_scrollbar = false;
            }
        } else {
            self.reconcile_ask_dwell();
        }
        self.render_active_ask_card(Instant::now());
        self.queue_redraw_all();
    }

    /// Drops every font, as on a machine with no root-owned system font.
    #[doc(hidden)]
    pub fn ask_forget_fonts_for_tests(&mut self) {
        self.asks.fonts = Some(TrustedFonts::none());
    }

    /// Returns the root-owned font file paths loaded for ask rendering.
    #[doc(hidden)]
    pub fn ask_loaded_font_paths(&mut self) -> Vec<PathBuf> {
        self.asks.fonts().loaded_paths().to_vec()
    }
}

fn draw_rect_border(image: &mut Image, rect: Rect, width: i32, colour: u32) {
    if rect.is_empty() || width <= 0 {
        return;
    }
    let w = width.min(rect.width).min(rect.height);
    image.fill(Rect::new(rect.x, rect.y, rect.width, w), colour);
    image.fill(Rect::new(rect.x, rect.y + rect.height - w, rect.width, w), colour);
    image.fill(Rect::new(rect.x, rect.y, w, rect.height), colour);
    image.fill(Rect::new(rect.x + rect.width - w, rect.y, w, rect.height), colour);
}

fn rect_contains(rect: Rect, x: i32, y: i32) -> bool {
    x >= rect.x && y >= rect.y && x < rect.x.saturating_add(rect.width) && y < rect.y.saturating_add(rect.height)
}

fn root_helper_listener(socket: &Path) -> io::Result<UnixListener> {
    match fs::remove_file(socket) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o660))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Fulcrum's answer to an ask: the `id` and the exact `act` it was for.
fn decision_reply(id: &str, decision: &str, reason: Option<&str>, act: &str) -> String {
    let reason = reason.map_or(String::new(), |reason| format!(",\"reason\":{}", quote(reason)));
    format!(
        "{{\"reply\":\"ask\",\"id\":{},\"decision\":{}{reason},\"act\":{}}}",
        quote(id),
        quote(decision),
        quote(act)
    )
}

fn ok_reply() -> String {
    r#"{"reply":"ok"}"#.into()
}

fn error_reply(message: &str) -> String {
    format!(r#"{{"reply":"error","message":{}}}"#, quote(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dwell_threshold_is_strictly_half_a_second() {
        assert_eq!(ASK_DWELL, Duration::from_millis(500));
        let start = Instant::now();
        assert!((start + Duration::from_millis(499)).saturating_duration_since(start) < ASK_DWELL);
        assert!((start + Duration::from_millis(500)).saturating_duration_since(start) >= ASK_DWELL);
    }

    #[test]
    fn rect_contains_checks_half_open_bounds() {
        let r = Rect::new(10, 20, 100, 40);
        assert!(rect_contains(r, 10, 20));
        assert!(rect_contains(r, 109, 59));
        assert!(!rect_contains(r, 110, 59));
        assert!(!rect_contains(r, 109, 60));
        assert!(!rect_contains(r, 9, 20));
    }
}
