use std::{
    collections::{HashMap, VecDeque},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::net::{UnixListener, UnixStream},
    },
    time::{Duration, Instant},
};

use crate::{
    event_loop::{EventLoop, TimerId, Token},
    frames::{self, Unread},
    geometry::Rect,
    image::Image,
    log,
    model::{
        ask_act::{AskAct, AskFace, AskTone},
        identity_check::IdentityCheck,
        yolo::YoloDuration,
    },
    text::{ShapedText, TrustedFonts},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AskCaller {
    Person,
    Thread(String),
}

impl AskCaller {
    pub(crate) fn is_thread(&self) -> bool {
        matches!(self, Self::Thread(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AskButton {
    Yes,
    No,
    /// On a thread's ask: raise Fulcrum's own ask for that thread's root
    /// allowance.
    Allow,
}

/// An ask of Fulcrum's own: what a yes to it allows. Its answer goes to no
/// connection. One raised from the shell draws as the person's own ask does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OwnAsk {
    /// YOLO mode, for as long as the person picked.
    YoloMode(YoloDuration),
    /// A root allowance for the thread, asked while Lever's connection
    /// `session` was the one Fulcrum had. A yes after Lever restarted gives
    /// nothing.
    RootAllowance { thread: String, session: u64 },
    /// The microphone of one recording a thread asked for, by the
    /// recording's number. It is a thread's ask, and waits as one.
    Microphone { recording: u64 },
}

/// The thread's root allowances and YOLO mode, as the shell is told of them.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RootState {
    pub yolo: bool,
    /// When a timed YOLO mode ends, in Unix seconds.
    pub until: Option<i64>,
    pub allowances: Vec<String>,
}

pub(crate) struct RootHelperListener {
    pub(crate) listener: UnixListener,
    pub(crate) uid: u32,
}

pub(crate) struct RootHelperConnection {
    pub(crate) versioned: bool,
    pub(crate) stream: UnixStream,
    pub(crate) input: Unread,
    pub(crate) output: Vec<u8>,
    pub(crate) writing: bool,
}

pub(crate) struct PendingAsk {
    pub(crate) tone: Option<AskTone>,
    pub(crate) conn_id: u64,
    pub(crate) id: String,
    pub(crate) act: AskAct,
    pub(crate) caller: AskCaller,
    pub(crate) own: Option<OwnAsk>,
}

/// One run of text on the card, shaped, and where it sits in logical
/// pixels: from the card's corner in its head and foot, or from the top of
/// what scrolls in its body.
pub(crate) struct CardText {
    pub(crate) at: (i32, i32),
    pub(crate) size: (i32, i32),
    pub(crate) face: AskFace,
    pub(crate) colour: u32,
    /// Its type size, in logical pixels, for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) font_size: f32,
    pub(crate) shaped: ShapedText,
}

/// A button of the foot: where it sits on the card, and its word and key.
pub(crate) struct CardButton {
    pub(crate) rect: Rect,
    pub(crate) texts: Vec<CardText>,
}

/// The card laid out, in logical pixels from its corner.
pub(crate) struct CardLayout {
    /// Whether the ask turns asks off: YOLO mode's or a root allowance's.
    pub(crate) heavy: bool,
    /// The card's side padding.
    pub(crate) pad: i32,
    /// The card's shadow, drawn once for its size and scale, with room for
    /// the card in the middle.
    pub(crate) shadow: Image,
    /// Where the authority mark sits, at the head's right.
    pub(crate) authority: Rect,
    /// The title, the line beneath it, and the count of asks waiting.
    pub(crate) head: Vec<CardText>,
    /// The chip the count of asks waiting sits on, placed as the head is.
    pub(crate) count_chip: Option<Rect>,
    /// Whether the head scrolls with the act, on a card too short to hold
    /// it apart.
    pub(crate) head_scrolls: bool,
    /// How far down the card the head's ground goes.
    pub(crate) head_height: i32,
    /// The act, from the top of what scrolls.
    pub(crate) body: Vec<CardText>,
    /// The grounds of the act's rows, from the top of what scrolls.
    pub(crate) panels: Vec<Rect>,
    /// The part of the card that scrolls.
    pub(crate) viewport: Rect,
    /// How tall what scrolls is.
    pub(crate) content_height: i32,
    /// Where the foot starts.
    pub(crate) foot_top: i32,
    pub(crate) no: CardButton,
    pub(crate) yes: CardButton,
    pub(crate) allow: Option<CardButton>,
}

pub(crate) struct ActiveAsk {
    pub(crate) tone: AskTone,
    pub(crate) conn_id: u64,
    pub(crate) id: String,
    pub(crate) act: AskAct,
    pub(crate) caller: AskCaller,
    pub(crate) own: Option<OwnAsk>,
    /// Scroll offset into the act box, in logical pixels.
    pub(crate) scroll_y: i32,
    /// Maximum scroll offset in logical pixels (`0` when the whole act fits).
    pub(crate) max_scroll: i32,
    /// The draw of the ask's display that first holds the card as it is now.
    /// The wait starts when the display has shown that frame, not when the
    /// card was drawn into its image.
    pub(crate) shown_from: Option<u64>,
    /// When a display first showed the ask unchanged, uncovered, and at its
    /// end.
    pub(crate) dwell_started: Option<Instant>,
    pub(crate) dwell_generation: u64,
    pub(crate) dwell_timer: Option<TimerId>,
    pub(crate) progress_timer: Option<TimerId>,
    pub(crate) ready: bool,
    pub(crate) hovered: Option<AskButton>,
    pub(crate) pressed: Option<AskButton>,
    pub(crate) dragging_scrollbar: bool,
    pub(crate) output_number: Option<u64>,
    pub(crate) output_origin: (i32, i32),
    pub(crate) output_logical_size: (i32, i32),
    pub(crate) scale_120: u32,
    /// Where the ask darkens and draws, in output-local logical coordinates.
    pub(crate) region_local: Rect,
    /// Card rectangle in output-local logical coordinates.
    pub(crate) card_rect_local: Rect,
    /// Card rectangle in desktop logical coordinates.
    pub(crate) card_rect_desktop: Rect,
    pub(crate) yes_rect_desktop: Rect,
    pub(crate) no_rect_desktop: Rect,
    /// "Allow this thread…", on a thread's ask alone.
    pub(crate) allow_rect_desktop: Option<Rect>,
    pub(crate) act_box_desktop: Rect,
    pub(crate) scrollbar_rect_desktop: Option<Rect>,
    /// The card laid out (rebuilt only when the act, the count of asks
    /// waiting, or the display's layout changes).
    pub(crate) card: Option<CardLayout>,
    /// How many asks waited behind this one when its card was laid out.
    pub(crate) waiting: usize,
    pub(crate) cached_image: Option<Image>,
    pub(crate) serial: u64,
}

/// The most threads' titles Fulcrum keeps.
pub(crate) const MAX_THREAD_TITLES: usize = 64;

/// Maximum queued outbound bytes per root helper connection.
pub const MAX_ASK_PENDING: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Asks {
    listener: Option<RootHelperListener>,
    connections: HashMap<u64, RootHelperConnection>,
    next_conn: u64,
    next_serial: u64,
    active: Option<ActiveAsk>,
    /// The person's asks waiting behind the one shown.
    queue: VecDeque<PendingAsk>,
    /// Threads' asks waiting for the Agent's surface to show, or behind the
    /// one shown.
    thread_queue: VecDeque<PendingAsk>,
    /// True while no display shows the ask though the desktop is unlocked:
    /// another virtual terminal is showing. The wait stops and starts afresh.
    covered: bool,
    /// The wait before a real yes counts, where a test sets another than
    /// `ASK_DWELL`.
    dwell: Option<Duration>,
    /// Lazily loaded root-owned system fonts (`TrustedFonts`).
    fonts: Option<TrustedFonts>,
    /// The threads that hold a root allowance, in Fulcrum's memory alone.
    root_allowances: std::collections::BTreeSet<String>,
    /// Threads' titles as the shell last told them, the newest last.
    thread_titles: VecDeque<(String, String)>,
    identity_check: Option<IdentityCheck>,
}

impl Asks {
    pub(crate) fn fonts(&mut self) -> &mut TrustedFonts {
        self.fonts.get_or_insert_with(TrustedFonts::load_system)
    }

    /// The ask that shows, and where the fonts are kept once they are
    /// loaded, to lay the one out and draw it with the other.
    pub(crate) fn active_and_font_store(&mut self) -> (Option<&mut ActiveAsk>, &mut Option<TrustedFonts>) {
        (self.active.as_mut(), &mut self.fonts)
    }

    /// The wait before a real yes counts, where a test set another.
    pub(crate) fn dwell(&self) -> Option<Duration> {
        self.dwell
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_dwell(&mut self, dwell: Duration) {
        self.dwell = Some(dwell);
    }

    /// Drops every font, as on a machine with no root-owned system font.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn forget_fonts(&mut self) {
        self.fonts = Some(TrustedFonts::none());
    }

    pub(crate) fn next_serial(&mut self) -> u64 {
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        self.next_serial
    }

    /// The ask that shows.
    pub(crate) fn active(&self) -> Option<&ActiveAsk> {
        self.active.as_ref()
    }

    pub(crate) fn active_mut(&mut self) -> Option<&mut ActiveAsk> {
        self.active.as_mut()
    }

    /// Shows `ask` in place of the one that shows.
    pub(crate) fn show(&mut self, ask: ActiveAsk) {
        self.active = Some(ask);
        self.hide_identity_check();
    }

    pub(crate) fn identity_check(&self) -> Option<&IdentityCheck> {
        self.identity_check.as_ref()
    }

    pub(crate) fn identity_check_mut(&mut self) -> Option<&mut IdentityCheck> {
        self.identity_check.as_mut()
    }

    pub(crate) fn set_identity_check(&mut self, check: IdentityCheck) {
        self.identity_check = Some(check);
    }

    pub(crate) fn take_identity_check(&mut self) -> Option<IdentityCheck> {
        self.identity_check.take()
    }

    fn hide_identity_check(&mut self) {
        if let Some(check) = &mut self.identity_check {
            check.hidden();
        }
    }

    /// Shows no ask, and hands back the one that showed.
    pub(crate) fn take_active(&mut self) -> Option<ActiveAsk> {
        self.active.take()
    }

    /// Whether the ask that shows is a thread's.
    pub(crate) fn shows_thread_ask(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.caller.is_thread())
    }

    /// Whether the ask that shows is the one `conn_id` named `id`.
    pub(crate) fn shows(&self, conn_id: u64, id: &str) -> bool {
        self.active.as_ref().is_some_and(|a| a.conn_id == conn_id && a.id == id)
    }

    /// The wait of the ask that shows starts afresh: its timers are let go,
    /// and it is not ready.
    pub(crate) fn reset_dwell(&mut self, event_loop: &mut EventLoop) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if let Some(timer) = active.dwell_timer.take() {
            event_loop.cancel_timer(timer);
        }
        if let Some(timer) = active.progress_timer.take() {
            event_loop.cancel_timer(timer);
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

    /// Whether no display shows the ask though the desktop is unlocked.
    pub(crate) fn covered(&self) -> bool {
        self.covered
    }

    pub(crate) fn set_covered(&mut self, covered: bool) {
        self.covered = covered;
        if covered {
            self.hide_identity_check();
        }
    }

    /// How many of the person's asks wait.
    pub(crate) fn person_asks_waiting(&self) -> usize {
        self.queue.len()
    }

    /// How many threads' asks wait.
    pub(crate) fn thread_asks_waiting(&self) -> usize {
        self.thread_queue.len()
    }

    /// An ask of the person's waits, last in line.
    pub(crate) fn person_ask_waits(&mut self, ask: PendingAsk) {
        self.queue.push_back(ask);
    }

    /// A thread's ask waits, last in line.
    pub(crate) fn thread_ask_waits(&mut self, ask: PendingAsk) {
        self.thread_queue.push_back(ask);
    }

    /// A thread's ask waits again, first in line.
    pub(crate) fn thread_ask_waits_first(&mut self, ask: PendingAsk) {
        self.thread_queue.push_front(ask);
    }

    /// The person's ask that waited longest, which waits no more.
    pub(crate) fn next_person_ask(&mut self) -> Option<PendingAsk> {
        self.queue.pop_front()
    }

    /// The thread's ask that waited longest, which waits no more.
    pub(crate) fn next_thread_ask(&mut self) -> Option<PendingAsk> {
        self.thread_queue.pop_front()
    }

    /// Every thread's ask that waits, which wait no more.
    pub(crate) fn take_thread_asks(&mut self) -> Vec<PendingAsk> {
        self.thread_queue.drain(..).collect()
    }

    /// Every root helper's ask that waits from a caller `passes` names,
    /// which wait no more.
    pub(crate) fn take_waiting_asks(&mut self, passes: impl Fn(&AskCaller) -> bool) -> Vec<PendingAsk> {
        let mut answered = Vec::new();
        for queue in [&mut self.queue, &mut self.thread_queue] {
            let mut kept = VecDeque::with_capacity(queue.len());
            for ask in queue.drain(..) {
                if ask.act.sent().is_some_and(|act| !act.requires_person()) && passes(&ask.caller) {
                    answered.push(ask);
                } else {
                    kept.push_back(ask);
                }
            }
            *queue = kept;
        }
        answered
    }

    /// The asks of Fulcrum's own that wait and that `matches` names wait no
    /// more.
    pub(crate) fn withdraw_waiting_own(&mut self, matches: impl Fn(&OwnAsk) -> bool) {
        self.queue.retain(|q| !q.own.as_ref().is_some_and(&matches));
        self.thread_queue.retain(|q| !q.own.as_ref().is_some_and(&matches));
    }

    /// Whether the ask of Fulcrum's own that shows is one `matches` names.
    pub(crate) fn shows_own(&self, matches: impl Fn(&OwnAsk) -> bool) -> bool {
        self.active.as_ref().and_then(|a| a.own.as_ref()).is_some_and(&matches)
    }

    /// Whether an ask of Fulcrum's own that `matches` names waits or shows.
    pub(crate) fn own_ask_open(&self, matches: impl Fn(&OwnAsk) -> bool) -> bool {
        self.active.as_ref().and_then(|a| a.own.as_ref()).is_some_and(&matches)
            || self
                .queue
                .iter()
                .chain(&self.thread_queue)
                .filter_map(|q| q.own.as_ref())
                .any(&matches)
    }

    /// Whether the ask `conn_id` named `id` waits or shows.
    pub(crate) fn has_ask(&self, conn_id: u64, id: &str) -> bool {
        self.active.as_ref().is_some_and(|a| a.conn_id == conn_id && a.id == id)
            || self
                .queue
                .iter()
                .chain(self.thread_queue.iter())
                .any(|q| q.conn_id == conn_id && q.id == id)
    }

    /// The waiting ask `conn_id` named `id`.
    pub(crate) fn waiting_mut(&mut self, conn_id: u64, id: &str) -> Option<&mut PendingAsk> {
        self.queue
            .iter_mut()
            .chain(self.thread_queue.iter_mut())
            .find(|q| q.conn_id == conn_id && q.id == id)
    }

    /// The waiting ask `conn_id` named `id` waits no more. False if none
    /// did.
    pub(crate) fn forget_waiting(&mut self, conn_id: u64, id: &str) -> bool {
        let before = self.queue.len() + self.thread_queue.len();
        self.queue.retain(|q| !(q.conn_id == conn_id && q.id == id));
        self.thread_queue.retain(|q| !(q.conn_id == conn_id && q.id == id));
        self.queue.len() + self.thread_queue.len() != before
    }

    pub(crate) fn waiting_ask_owners(&self) -> impl Iterator<Item = &String> {
        self.active
            .iter()
            .map(|ask| &ask.caller)
            .chain(self.thread_queue.iter().map(|ask| &ask.caller))
            .filter_map(|caller| match caller {
                AskCaller::Thread(thread) => Some(thread),
                AskCaller::Person => None,
            })
    }

    /// The thread IDs whose asks wait or show, in order, each once.
    pub(crate) fn waiting_threads(&self) -> Vec<String> {
        let mut threads = Vec::new();
        for thread in self.waiting_ask_owners() {
            if !threads.contains(thread) {
                threads.push(thread.clone());
            }
        }
        threads
    }

    /// Whether `thread` holds a root allowance.
    pub(crate) fn holds_root_allowance(&self, thread: &str) -> bool {
        self.root_allowances.contains(thread)
    }

    /// The threads that hold a root allowance.
    pub(crate) fn root_allowances(&self) -> Vec<String> {
        self.root_allowances.iter().cloned().collect()
    }

    pub(crate) fn any_root_allowance(&self) -> bool {
        !self.root_allowances.is_empty()
    }

    /// `thread`'s title as the shell last told it.
    pub(crate) fn thread_title(&self, thread: &str) -> Option<&str> {
        self.thread_titles
            .iter()
            .find(|(named, _)| named == thread)
            .map(|(_, title)| title.as_str())
    }

    /// Keeps `title` as `thread`'s, or forgets the thread's title when
    /// `title` is empty, keeping no more than [`MAX_THREAD_TITLES`]. Whether
    /// the thread's title changed.
    pub(crate) fn set_thread_title(&mut self, thread: &str, title: &str) -> bool {
        let changed = self.thread_title(thread) != Some(title).filter(|title| !title.is_empty());
        self.thread_titles.retain(|(named, _)| named != thread);
        if !title.is_empty() {
            if self.thread_titles.len() >= MAX_THREAD_TITLES {
                self.thread_titles.pop_front();
            }
            self.thread_titles.push_back((thread.to_string(), title.to_string()));
        }
        changed
    }

    /// Gives every ask for `thread`'s root allowance, the one that shows and
    /// those waiting, the act `act`. Whether the one that shows is one.
    pub(crate) fn reword_root_allowance(&mut self, thread: &str, act: &AskAct) -> bool {
        let is_for = |own: &Option<OwnAsk>| matches!(own, Some(OwnAsk::RootAllowance { thread: t, .. }) if t == thread);
        for pending in &mut self.queue {
            if is_for(&pending.own) {
                pending.act = act.clone();
            }
        }
        match self.active.as_mut() {
            Some(active) if is_for(&active.own) => {
                active.act = act.clone();
                true
            }
            _ => false,
        }
    }

    pub(crate) fn give_root_allowance(&mut self, thread: String) {
        self.root_allowances.insert(thread);
    }

    /// Ends `thread`'s root allowance. False if it held none.
    pub(crate) fn end_root_allowance(&mut self, thread: &str) -> bool {
        self.root_allowances.remove(thread)
    }

    pub(crate) fn end_every_root_allowance(&mut self) {
        self.root_allowances.clear();
    }

    /// Takes the root helper's listener.
    pub(crate) fn listen(&mut self, listener: RootHelperListener) {
        self.listener = Some(listener);
    }

    pub(crate) fn listener(&self) -> Option<&RootHelperListener> {
        self.listener.as_ref()
    }

    /// How many root helper connections there are.
    pub(crate) fn connections_held(&self) -> usize {
        self.connections.len()
    }

    /// The number of the next root helper connection.
    pub(crate) fn next_connection_id(&mut self) -> u64 {
        self.next_conn += 1;
        self.next_conn
    }

    pub(crate) fn add_connection(&mut self, id: u64, connection: RootHelperConnection) {
        self.connections.insert(id, connection);
    }

    pub(crate) fn connection_mut(&mut self, id: u64) -> Option<&mut RootHelperConnection> {
        self.connections.get_mut(&id)
    }

    /// Queues a message for a root helper connection, as one frame.
    pub(crate) fn queue_reply(&mut self, id: u64, message: &str) {
        if let Some(connection) = self.connections.get_mut(&id) {
            let frame = frames::frame(message);
            connection.output.extend_from_slice(&frame);
        }
    }

    /// Writes what waits for a root helper connection. False if it must be
    /// closed.
    pub(crate) fn flush(&mut self, event_loop: &mut EventLoop, id: u64) -> bool {
        let Some(connection) = self.connections.get_mut(&id) else {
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
            let _ = event_loop.set_writable(connection.stream.as_fd(), Token::RootHelper(id), waiting);
        }
        true
    }

    /// Lets go of a root helper connection, and of every ask of its that
    /// waits.
    pub(crate) fn close_connection(&mut self, event_loop: &mut EventLoop, id: u64) {
        if let Some(connection) = self.connections.remove(&id) {
            event_loop.remove(connection.stream.as_fd());
            log::info!("root helper disconnected id={id}");
        }
        self.queue.retain(|q| q.conn_id != id);
        self.thread_queue.retain(|q| q.conn_id != id);
    }

    /// Whether the ask that shows is from the root helper connection `id`.
    pub(crate) fn shows_ask_from(&self, id: u64) -> bool {
        self.active.as_ref().is_some_and(|a| a.conn_id == id)
    }
}

/// The room around the card its shadow takes, in logical pixels: the card's
/// image is this much larger on every side.
pub(crate) const CARD_SHADOW: i32 = 24;
