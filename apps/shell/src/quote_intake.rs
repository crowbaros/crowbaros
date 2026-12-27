// SPDX-License-Identifier: MIT
//! The shell's quote intake socket: a `SO_PEERCRED`-checked Unix socket at
//! `CROWBAR_QUOTE_SOCKET` (default `/run/crowbar-quote/socket`) that accepts
//! framed `crowbar_protocol::quote` submissions from the person's account
//! (`CROWBAR_QUOTE_UID`) or the shell itself, decodes and normalizes images
//! off the UI thread, and routes prepared submissions into the floating Quote
//! popover. An app's request to the Agent's surface comes in here too, with
//! whether the person's own program made it.

use crate::channel::Sender;
use base64::Engine as _;
use crowbar_ipc::cgroup::{CgroupCaller, DEFAULT_LEVER_CGROUP_PATH, caller_for_peer_under};
use crowbar_ipc::frames::{FrameError, FramedStream, VERSION_1, states_version};
use crowbar_protocol::quote::agent::{AgentReply, AgentRequest, IntakeRequest};
use crowbar_protocol::quote::{
    MAX_FRAME, MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES, MAX_LABEL_CHARS, QuoteErrorKind, QuoteMetadata, QuoteOffer,
    QuoteReply, QuoteRequest, SOCKET_ENV, validate_request,
};
use gpui::RenderImage;
use image::ImageDecoder as _;
use std::fmt;
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOTAL_BUDGET: Duration = Duration::from_secs(5);
const WRITE_DEADLINE: Duration = Duration::from_secs(1);
const UI_REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const CLAIMED_REPLY_GRACE: Duration = Duration::from_millis(500);
const MAX_CONCURRENT: usize = 8;
const MAX_PENDING: usize = 4;

const STATE_PENDING: u8 = 0;
const STATE_CLAIMED: u8 = 1;
const STATE_EXPIRED: u8 = 2;

const MAX_DECODE_EDGE: u32 = 8192;
const MAX_DECODE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_DECODE_ALLOC: u64 = 128 * 1024 * 1024;

type Refusal = (QuoteErrorKind, String);
type ReplySender<T> = SyncSender<Result<T, Refusal>>;

struct ActiveGuard(Arc<AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct IntakeControl<T> {
    reply: Mutex<Option<ReplySender<T>>>,
    state: AtomicU8,
    pending: Arc<AtomicUsize>,
}

impl<T> IntakeControl<T> {
    fn try_claim(&self) -> bool {
        self.state
            .compare_exchange(STATE_PENDING, STATE_CLAIMED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn try_expire(&self) -> bool {
        self.state
            .compare_exchange(STATE_PENDING, STATE_EXPIRED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

impl<T> Drop for IntakeControl<T> {
    fn drop(&mut self) {
        self.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

struct ControlHandle<T>(Arc<IntakeControl<T>>);

impl<T> Clone for ControlHandle<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> ControlHandle<T> {
    fn respond(&self, result: Result<T, Refusal>) {
        if let Ok(mut guard) = self.0.reply.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.try_send(result);
        }
    }
}

impl<T> fmt::Debug for ControlHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IntakeControl")
    }
}

/// Pre-decoded and PNG-normalized image ready for the floating Quote popover.
#[derive(Clone)]
pub(crate) struct PreparedQuoteImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) label: Option<String>,
    pub(crate) png_base64: String,
    pub(crate) thumbnail: Arc<RenderImage>,
}

impl fmt::Debug for PreparedQuoteImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedQuoteImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct OfferedImage {
    pub(crate) kind: QuoteOffer,
    connection: async_channel::Receiver<FramedStream>,
}

impl OfferedImage {
    pub(crate) fn request(self) -> Option<PreparedQuoteImage> {
        let stream = self.connection.recv_blocking().ok()?;
        let raw = crowbar_protocol::quote::attach(stream).ok()?;
        normalize_quote_image_base64(&raw.mime_type, &raw.data_base64, raw.label.as_deref())
    }
}

/// One validated, image-normalized quote submission received on the shell's quote intake socket.
#[derive(Clone, Debug)]
pub(crate) struct PreparedQuote {
    pub(crate) destination: Option<crowbar_protocol::quote::QuoteDestination>,
    pub(crate) text: Option<String>,
    pub(crate) images: Vec<PreparedQuoteImage>,
    pub(crate) metadata: QuoteMetadata,
}

impl PreparedQuote {
    pub(crate) fn local(request: QuoteRequest) -> Result<Self, QuoteReply> {
        Self::prepare(request, Instant::now() + TOTAL_BUDGET)
    }

    fn prepare(request: QuoteRequest, deadline: Instant) -> Result<Self, QuoteReply> {
        validate_request(&request).map_err(|message| QuoteReply::Error {
            kind: QuoteErrorKind::Invalid,
            message,
        })?;
        let QuoteRequest::Submit {
            text,
            images,
            metadata,
            destination,
        } = request;
        let mut prepared = Vec::with_capacity(images.len());
        for (idx, raw) in images.iter().enumerate() {
            if Instant::now() >= deadline {
                return Err(QuoteReply::Error {
                    kind: QuoteErrorKind::Unavailable,
                    message: "Timed out normalizing quote images".into(),
                });
            }
            let image = normalize_quote_image_base64(&raw.mime_type, &raw.data_base64, raw.label.as_deref())
                .ok_or_else(|| QuoteReply::Error {
                    kind: QuoteErrorKind::Invalid,
                    message: format!("Image {} could not be decoded or exceeds limits", idx + 1),
                })?;
            prepared.push(image);
        }
        Ok(Self {
            text,
            images: prepared,
            destination,
            metadata,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct QuoteIntake {
    pub(crate) quote: PreparedQuote,
    pub(crate) offer: Option<OfferedImage>,
    control: ControlHandle<()>,
}

impl QuoteIntake {
    /// Atomically claims this submission for the UI thread; returns `false` if
    /// the peer already timed out and expired it.
    pub(crate) fn try_claim(&self) -> bool {
        self.control.0.try_claim()
    }

    /// Sends the UI thread's accept/refuse result back to the waiting socket peer.
    pub(crate) fn respond(&self, result: Result<(), Refusal>) {
        self.control.respond(result);
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AgentIntake {
    pub(crate) request: AgentRequest,
    pub(crate) from_person: bool,
    control: ControlHandle<AgentReply>,
}

impl AgentIntake {
    pub(crate) fn try_claim(&self) -> bool {
        self.control.0.try_claim()
    }

    pub(crate) fn respond(&self, result: Result<AgentReply, Refusal>) {
        self.control.respond(result);
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Intake {
    Quote(Box<QuoteIntake>),
    Agent(AgentIntake),
}

fn clean_label(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(MAX_LABEL_CHARS).collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn image_format_for_mime(mime_type: &str) -> Option<image::ImageFormat> {
    match mime_type.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some(image::ImageFormat::Png),
        "image/jpeg" => Some(image::ImageFormat::Jpeg),
        "image/webp" => Some(image::ImageFormat::WebP),
        _ => None,
    }
}

/// Decodes an external PNG/JPEG/WebP base64 image with strict bounds, normalizes
/// it to a ≤ 1920 px, ≤ 2 MiB PNG for Lever, and builds a compact thumbnail.
pub(crate) fn normalize_quote_image_base64(
    mime_type: &str,
    data_base64: &str,
    label: Option<&str>,
) -> Option<PreparedQuoteImage> {
    let format = image_format_for_mime(mime_type)?;
    let data = data_base64.trim();
    if data.is_empty() || data.len() > MAX_IMAGE_BASE64_BYTES {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    if bytes.len() > MAX_IMAGE_BYTES || image::guess_format(&bytes).ok()? != format {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_EDGE);
    limits.max_image_height = Some(MAX_DECODE_EDGE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);

    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS {
        return None;
    }
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let preview = crowbar_ui::quote::preview(decoded).ok()?;
    let (tw, th) = preview.thumbnail.dimensions();
    let thumbnail = crowbar_ui::render_image_from_rgba(tw, th, preview.thumbnail.into_raw())?;
    Some(PreparedQuoteImage {
        width: preview.width,
        height: preview.height,
        label: clean_label(label),
        png_base64: preview.png_base64,
        thumbnail,
    })
}

fn allowed(peer: u32, own: u32, person: Option<u32>) -> bool {
    peer == own || person == Some(peer)
}

/// Starts the quote intake listener at `CROWBAR_QUOTE_SOCKET`, if configured.
pub(crate) fn start_from_env(tx: Sender<Intake>) {
    let Some(path) = std::env::var_os(SOCKET_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        return;
    };
    let person = std::env::var("CROWBAR_QUOTE_UID")
        .ok()
        .and_then(|s| s.parse::<u32>().ok());
    match start(&path, person, tx) {
        Ok(()) => log::info!("SHELL quote-intake listening={}", path.display()),
        Err(error) => log::warn!("SHELL quote-intake {}: {error}", path.display()),
    }
}

/// Listens at `path` for framed requests from `person` (or the shell's own UID).
pub(crate) fn start(path: &Path, person: Option<u32>, tx: Sender<Intake>) -> std::io::Result<()> {
    start_with_timeouts(path, person, tx, TOTAL_BUDGET, UI_REPLY_TIMEOUT)
}

pub(crate) fn start_with_timeouts(
    path: &Path,
    person: Option<u32>,
    tx: Sender<Intake>,
    io_deadline: Duration,
    ui_reply_timeout: Duration,
) -> std::io::Result<()> {
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    let own = crowbar_ipc::peer::current_euid();
    std::thread::spawn(move || accept(&listener, own, person, &tx, io_deadline, ui_reply_timeout));
    Ok(())
}

fn accept(
    listener: &UnixListener,
    own: u32,
    person: Option<u32>,
    tx: &Sender<Intake>,
    io_deadline: Duration,
    ui_reply_timeout: Duration,
) {
    let active = Arc::new(AtomicUsize::new(0));
    let pending = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming().flatten() {
        let Ok(peer) = crowbar_ipc::peer_uid(&stream) else {
            continue;
        };
        if !allowed(peer, own, person) {
            log::warn!("SHELL quote-intake refused uid={peer}");
            continue;
        }
        if active.fetch_add(1, Ordering::AcqRel) >= MAX_CONCURRENT {
            active.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let guard = ActiveGuard(active.clone());
        let pending = pending.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            let _guard = guard;
            handle_peer(stream, pending, &tx, io_deadline, ui_reply_timeout);
        });
    }
}

fn handshake_before(framed: &mut FramedStream, deadline: Instant) -> Result<(), FrameError> {
    let hello = framed.read_frame_bytes_before(deadline)?;
    if !states_version(&hello, VERSION_1) {
        return Err(FrameError::VersionMismatch { expected: VERSION_1 });
    }
    framed.write_version_before(VERSION_1, deadline)?;
    Ok(())
}

fn write_reply(framed: &mut FramedStream, reply: &QuoteReply) {
    let _ = framed.write_frame_before(reply, Instant::now() + WRITE_DEADLINE);
}

fn handle_peer(
    stream: UnixStream,
    pending: Arc<AtomicUsize>,
    tx: &Sender<Intake>,
    total_budget: Duration,
    ui_reply_timeout: Duration,
) {
    let deadline = Instant::now() + total_budget;
    let mut framed = FramedStream::from_stream(stream, MAX_FRAME);
    if handshake_before(&mut framed, deadline).is_err() {
        log::warn!("SHELL quote-intake refused a peer that did not state version 1");
        return;
    }
    let request = framed
        .read_frame_bytes_before(deadline)
        .map_err(|error| error.to_string())
        .and_then(|frame| IntakeRequest::read(&frame).map_err(|error| error.to_string()));
    let request = match request {
        Ok(IntakeRequest::Quote(quote)) => *quote,
        Ok(IntakeRequest::Agent(request)) => {
            let wait = ui_reply_timeout.min(deadline.saturating_duration_since(Instant::now()));
            let reply = answer_for_the_agent(request, is_the_persons(&framed), pending, tx, wait);
            let _ = framed.write_frame_before(&reply, Instant::now() + WRITE_DEADLINE);
            return;
        }
        Err(error) => {
            write_reply(
                &mut framed,
                &QuoteReply::Error {
                    kind: QuoteErrorKind::Invalid,
                    message: format!("Invalid quote request: {error}"),
                },
            );
            return;
        }
    };
    let quote = match PreparedQuote::prepare(request, deadline) {
        Ok(quote) => quote,
        Err(reply) => {
            write_reply(&mut framed, &reply);
            return;
        }
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        write_reply(
            &mut framed,
            &QuoteReply::Error {
                kind: QuoteErrorKind::Unavailable,
                message: "Timed out preparing quote submission".to_string(),
            },
        );
        return;
    }

    let (handoff, connection) = async_channel::bounded(1);
    let offer = quote.metadata.offer.map(|kind| OfferedImage { kind, connection });
    let answer = hand_over(pending, tx, ui_reply_timeout.min(remaining), |control| {
        Intake::Quote(Box::new(QuoteIntake { quote, offer, control }))
    });
    let reply = match answer {
        Ok(()) => QuoteReply::Ok,
        Err(NoAnswer::Refused((kind, message))) => QuoteReply::Error { kind, message },
        Err(unanswered) => QuoteReply::Error {
            kind: QuoteErrorKind::Unavailable,
            message: match unanswered {
                NoAnswer::Full => "Too many pending quotes; try again",
                NoAnswer::Closed => "Shell is no longer accepting quotes",
                NoAnswer::TimedOut | NoAnswer::Refused(_) => "Timed out waiting for shell to open quote popover",
            }
            .to_string(),
        },
    };
    write_reply(&mut framed, &reply);
    if reply == QuoteReply::Ok && !handoff.is_closed() {
        let _ = handoff.try_send(framed);
    }
}

enum NoAnswer {
    Full,
    Closed,
    TimedOut,
    Refused(Refusal),
}

fn hand_over<T>(
    pending: Arc<AtomicUsize>,
    tx: &Sender<Intake>,
    wait: Duration,
    intake: impl FnOnce(ControlHandle<T>) -> Intake,
) -> Result<T, NoAnswer> {
    if pending.fetch_add(1, Ordering::AcqRel) >= MAX_PENDING {
        pending.fetch_sub(1, Ordering::AcqRel);
        return Err(NoAnswer::Full);
    }
    let (reply_tx, reply_rx) = sync_channel(1);
    let control = Arc::new(IntakeControl {
        reply: Mutex::new(Some(reply_tx)),
        state: AtomicU8::new(STATE_PENDING),
        pending,
    });
    tx.send(intake(ControlHandle(control.clone())))
        .map_err(|_| NoAnswer::Closed)?;
    let answer = match reply_rx.recv_timeout(wait) {
        Err(_) if !control.try_expire() => reply_rx.recv_timeout(CLAIMED_REPLY_GRACE),
        answer => answer,
    };
    answer.map_err(|_| NoAnswer::TimedOut)?.map_err(NoAnswer::Refused)
}

pub(crate) fn is_the_persons(peer: &impl AsRawFd) -> bool {
    let caller =
        crowbar_ipc::peer_cred(peer).and_then(|cred| caller_for_peer_under(peer, cred.pid, DEFAULT_LEVER_CGROUP_PATH));
    speaks_for_the_person(&caller)
}

fn speaks_for_the_person(caller: &std::io::Result<CgroupCaller>) -> bool {
    matches!(caller, Ok(CgroupCaller::Other))
}

fn answer_for_the_agent(
    request: AgentRequest,
    from_person: bool,
    pending: Arc<AtomicUsize>,
    tx: &Sender<Intake>,
    wait: Duration,
) -> AgentReply {
    if let Err(message) = request.validate() {
        let kind = QuoteErrorKind::Invalid;
        return AgentReply::Error { kind, message };
    }
    let answer = hand_over(pending, tx, wait, |control| {
        Intake::Agent(AgentIntake {
            request,
            from_person,
            control,
        })
    });
    match answer {
        Ok(reply) => reply,
        Err(NoAnswer::Refused((kind, message))) => AgentReply::Error { kind, message },
        Err(NoAnswer::Full | NoAnswer::Closed | NoAnswer::TimedOut) => AgentReply::Error {
            kind: QuoteErrorKind::Unavailable,
            message: "The desktop did not answer. Try again.".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::{Receiver, channel};
    use crowbar_protocol::quote::{QuoteImage, QuoteSubmitError, submit_to};
    use std::io::Write;

    const PATIENCE: Duration = Duration::from_secs(20);

    fn temp_sock(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "crowbaros-shell-quote-{}-{label}-{id}.sock",
            std::process::id()
        ))
    }

    fn next(rx: &mut Receiver<Intake>) -> QuoteIntake {
        let deadline = Instant::now() + PATIENCE;
        loop {
            match rx.try_recv() {
                Ok(Intake::Quote(item)) => return *item,
                Ok(Intake::Agent(item)) => panic!("{item:?} is no quote"),
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => panic!("no quote intake event"),
            }
        }
    }

    #[test]
    fn only_the_person_and_the_shell_may_connect() {
        assert!(allowed(1003, 1001, Some(1003)));
        assert!(allowed(1001, 1001, Some(1003)));
        assert!(!allowed(0, 1001, Some(1003)));
        assert!(!allowed(1002, 1001, Some(1003)));
        assert!(!allowed(1003, 1001, None));
    }

    #[test]
    fn a_thread_a_bus_and_a_caller_nobody_can_tell_never_speak_for_the_person() {
        assert!(speaks_for_the_person(&Ok(CgroupCaller::Other)));
        for caller in [
            Ok(CgroupCaller::Thread("t-0123456789ab".into())),
            Ok(CgroupCaller::Lever),
            Ok(CgroupCaller::UnderLever),
            Ok(CgroupCaller::StartedByBus),
            Err(std::io::ErrorKind::NotFound.into()),
        ] {
            assert!(!speaks_for_the_person(&caller), "{caller:?}");
        }
    }

    #[test]
    fn a_request_to_the_agent_that_says_nothing_is_refused_before_it_reaches_the_ui() {
        let path = temp_sock("agent");
        let (tx, rx) = channel();
        start_with_timeouts(&path, None, tx, PATIENCE, PATIENCE).unwrap();
        for bad in [
            AgentRequest::Ask { text: " ".into() },
            AgentRequest::Ask {
                text: "a\u{1b}[2J".into(),
            },
            AgentRequest::Ask {
                text: "a".repeat(2_001),
            },
            AgentRequest::OpenThread { thread: "../t".into() },
        ] {
            let deadline = Instant::now() + PATIENCE;
            let mut peer = FramedStream::connect_before(&path, MAX_FRAME, deadline).unwrap();
            peer.handshake_before(VERSION_1, deadline).unwrap();
            peer.write_frame_before(&bad, deadline).unwrap();
            let reply: AgentReply = peer.read_frame_before(deadline).unwrap();
            let is_invalid = matches!(
                reply,
                AgentReply::Error {
                    kind: QuoteErrorKind::Invalid,
                    ..
                }
            );
            assert!(is_invalid, "{bad:?}: {reply:?}");
        }
        assert!(rx.try_recv().is_err());
        let _ = fs::remove_file(&path);
    }

    #[gpui::test]
    fn expiring_an_unused_offer_releases_the_connection_and_keeps_the_text(cx: &mut gpui::TestAppContext) {
        use gpui::{Role, VisualTestContext, px, size};
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let model = crate::tests::test_model(Default::default(), cx);
        let (handoff, connection) = async_channel::bounded(1);
        let image = OfferedImage {
            kind: QuoteOffer::VisibleImage,
            connection,
        };
        let quote = PreparedQuote::local(QuoteRequest::Submit {
            destination: None,
            text: Some("/work/photo.png".into()),
            images: vec![],
            metadata: Default::default(),
        })
        .unwrap();
        cx.update(|cx| crate::global_quote::show_prepared(&model, &quote, Some(image), cx).unwrap());
        let mut win = VisualTestContext::from_window(cx.windows()[0], cx);
        win.simulate_resize(size(px(800.), px(600.)));
        win.run_until_parked();
        assert!(!handoff.is_closed());
        assert!(
            crowbar_ui::assert_window_tree(&mut win)
                .find(Role::Button, "Attach visible image")
                .is_some()
        );
        cx.executor().advance_clock(crowbar_protocol::quote::OFFER_TIMEOUT);
        win.run_until_parked();
        assert!(handoff.is_closed());
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Button, "Attach visible image").is_none());
        assert!(!tree.find(Role::Button, "Stage").unwrap().disabled);
        assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
        win.simulate_keystrokes("escape");
    }

    #[gpui::test]
    fn attaching_filters_text_only_threads_and_never_stages_before_confirmation(cx: &mut gpui::TestAppContext) {
        use crate::agent::{AgentIntent, ThreadAction, wire::parse_agent_event};
        use gpui::{Role, VisualTestContext, px, size};
        let path = temp_sock("attach");
        let (tx, mut rx) = channel();
        start_with_timeouts(&path, None, tx, PATIENCE, PATIENCE).unwrap();
        let peer = path.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let client = std::thread::spawn(move || {
            let request = QuoteRequest::Submit {
                destination: None,
                text: Some("/work/photo.png".into()),
                images: Vec::new(),
                metadata: QuoteMetadata {
                    app: Some("com.crowbaros.Viewer".into()),
                    ..Default::default()
                },
            };
            crowbar_protocol::quote::offer_to(&peer, request, QuoteOffer::VisibleImage, || {
                counter.fetch_add(1, Ordering::SeqCst);
                crowbar_ui::quote::png(&image::RgbaImage::new(12, 9), "Visible image")
            })
        });
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        cx.update(crowbar_ui::bind_text_input_keys);
        let model = crate::tests::test_model(Default::default(), cx);
        model.update(cx, |m, _| {
            m.agent = crate::agent::connected_controller();
            m.agent.handle_event(parse_agent_event(&serde_json::json!({
                "event": "threads",
                "threads": [
                    {"thread":"main","title":"Main work","cwd":"/work"},
                    {"thread":"aside","title":"Word choices","cwd":"/work","parent":{"thread":"main","turn":2,"group":"g-1","task":"task-1","access":"files-only","independent":true}}
                ]
            })).unwrap());
        });
        let item = next(&mut rx);
        cx.update(|cx| crate::global_quote::handle_quote_intake(&model, item, cx));
        let mut win = VisualTestContext::from_window(cx.windows()[0], cx);
        win.simulate_resize(size(px(800.), px(600.)));
        win.run_until_parked();
        let destinations = |win: &mut VisualTestContext| {
            win.simulate_keystrokes("ctrl-p");
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(win);
            assert!(tree.controls.iter().any(|c| c.name.starts_with("Main work,")));
            let has_side = tree.controls.iter().any(|c| c.name.starts_with("Word choices,"));
            win.simulate_keystrokes("escape");
            win.run_until_parked();
            has_side
        };
        assert!(destinations(&mut win));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let scale = win.update(|w, _| w.scale_factor());
        let attach = crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Button, "Attach visible image")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        win.simulate_click(attach, Default::default());
        win.run_until_parked();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        client.join().unwrap().unwrap();
        assert!(
            crowbar_ui::assert_window_tree(&mut win)
                .find(Role::Image, "Visible image · 12 × 9")
                .is_some()
        );
        assert!(!destinations(&mut win));
        win.simulate_keystrokes("ctrl-i");
        win.run_until_parked();
        assert!(destinations(&mut win));
        assert!(
            crowbar_ui::assert_window_tree(&mut win)
                .find(Role::Image, "Visible image · 12 × 9")
                .is_none()
        );
        win.simulate_keystrokes("ctrl-i");
        win.run_until_parked();
        assert!(!destinations(&mut win));
        assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.update(cx, |m, _| {
            let id = m.agent.primary_quoted_target().unwrap();
            m.agent.handle_intent(AgentIntent::Action(ThreadAction::OpenDraft(id)));
            let quotes = m.agent.render_snapshot().staged_quotes;
            assert_eq!(quotes.len(), 1);
            assert_eq!(quotes[0].images.len(), 1);
            assert_eq!(quotes[0].images[0].width, 12);
        });
        let _ = fs::remove_file(path);
    }

    #[test]
    fn the_popover_gets_no_pixels_until_it_requests_an_offered_snapshot() {
        let path = temp_sock("offer");
        let (tx, mut rx) = channel();
        start_with_timeouts(&path, None, tx, PATIENCE, PATIENCE).unwrap();
        let ui = std::thread::spawn(move || {
            let item = next(&mut rx);
            assert!(item.try_claim());
            assert!(item.quote.images.is_empty());
            item.respond(Ok(()));
            let offered = item.offer.unwrap();
            assert_eq!(offered.kind, QuoteOffer::VisibleImage);
            let image = offered.request().unwrap();
            assert_eq!((image.width, image.height), (8, 3));
            assert_eq!(image.label.as_deref(), Some("Visible image"));
        });
        let request = QuoteRequest::Submit {
            destination: None,
            text: Some("/work/photo.png".into()),
            images: Vec::new(),
            metadata: QuoteMetadata::default(),
        };
        crowbar_protocol::quote::offer_to(&path, request, QuoteOffer::VisibleImage, || {
            crowbar_ui::quote::png(&image::RgbaImage::new(8, 3), "Visible image")
        })
        .unwrap();
        ui.join().unwrap();
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn accepts_valid_quote_and_returns_ui_reply() {
        let path = temp_sock("ok");
        let (tx, mut rx) = channel();
        start_with_timeouts(&path, None, tx, PATIENCE, PATIENCE).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o660);

        let ui = std::thread::spawn(move || {
            let item = next(&mut rx);
            assert!(item.try_claim());
            assert_eq!(item.quote.text.as_deref(), Some("quoted text"));
            assert_eq!(item.quote.metadata.app.as_deref(), Some("chromium"));
            assert_eq!(item.quote.metadata.url.as_deref(), Some("https://example.org"));
            item.respond(Ok(()));
        });

        submit_to(
            &path,
            &QuoteRequest::Submit {
                destination: None,
                text: Some("quoted text".into()),
                images: vec![],
                metadata: QuoteMetadata {
                    app: Some("chromium".into()),
                    url: Some("https://example.org".into()),
                    ..Default::default()
                },
            },
            PATIENCE,
        )
        .unwrap();
        ui.join().unwrap();
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn propagates_ui_rejection_such_as_locked_desktop() {
        let path = temp_sock("locked");
        let (tx, mut rx) = channel();
        start_with_timeouts(&path, None, tx, PATIENCE, PATIENCE).unwrap();

        let ui = std::thread::spawn(move || {
            let item = next(&mut rx);
            assert!(item.try_claim());
            item.respond(Err((QuoteErrorKind::Unavailable, "Desktop is locked".into())));
        });

        let err = submit_to(
            &path,
            &QuoteRequest::Submit {
                destination: None,
                text: Some("hello".into()),
                images: vec![],
                metadata: QuoteMetadata::default(),
            },
            PATIENCE,
        )
        .unwrap_err();
        assert_eq!(
            err,
            QuoteSubmitError::Rejected {
                kind: QuoteErrorKind::Unavailable,
                message: "Desktop is locked".into(),
            }
        );
        ui.join().unwrap();
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn rejects_invalid_image_on_worker_thread_before_reaching_ui() {
        let path = temp_sock("bad-img");
        let (tx, rx) = channel();
        start_with_timeouts(&path, None, tx, PATIENCE, PATIENCE).unwrap();

        let err = submit_to(
            &path,
            &QuoteRequest::Submit {
                destination: None,
                text: None,
                images: vec![QuoteImage {
                    mime_type: "image/png".into(),
                    data_base64: "bm90LWEtcG5n".into(),
                    label: Some("broken.png".into()),
                }],
                metadata: QuoteMetadata::default(),
            },
            PATIENCE,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            QuoteSubmitError::Rejected {
                kind: QuoteErrorKind::Invalid,
                ref message,
            } if message.contains("Image 1")
        ));
        assert!(rx.try_recv().is_err());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn marks_timed_out_quote_expired_and_holds_pending_slot_until_consumed() {
        let path = temp_sock("timeout");
        let (tx, mut rx) = channel();
        start_with_timeouts(&path, None, tx, PATIENCE, Duration::from_millis(80)).unwrap();

        let mut queued = Vec::new();
        for idx in 0..MAX_PENDING {
            let err = submit_to(
                &path,
                &QuoteRequest::Submit {
                    destination: None,
                    text: Some(format!("slow {idx}")),
                    images: vec![],
                    metadata: QuoteMetadata::default(),
                },
                PATIENCE,
            )
            .unwrap_err();
            assert!(matches!(
                err,
                QuoteSubmitError::Rejected {
                    kind: QuoteErrorKind::Unavailable,
                    ref message,
                } if message.contains("Timed out")
            ));
        }

        let err = submit_to(
            &path,
            &QuoteRequest::Submit {
                destination: None,
                text: Some("overflow".into()),
                images: vec![],
                metadata: QuoteMetadata::default(),
            },
            PATIENCE,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            QuoteSubmitError::Rejected {
                kind: QuoteErrorKind::Unavailable,
                ref message,
            } if message.contains("Too many pending")
        ));

        for _ in 0..MAX_PENDING {
            let item = next(&mut rx);
            assert!(!item.try_claim());
            queued.push(item);
        }
        drop(queued);

        let err = submit_to(
            &path,
            &QuoteRequest::Submit {
                destination: None,
                text: Some("after drain".into()),
                images: vec![],
                metadata: QuoteMetadata::default(),
            },
            PATIENCE,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            QuoteSubmitError::Rejected {
                kind: QuoteErrorKind::Unavailable,
                ref message,
            } if message.contains("Timed out")
        ));
        assert!(!next(&mut rx).try_claim());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn claim_and_expire_are_mutually_exclusive() {
        let pending = Arc::new(AtomicUsize::new(2));
        let (tx1, _rx1) = sync_channel(1);
        let first: IntakeControl<()> = IntakeControl {
            reply: Mutex::new(Some(tx1)),
            state: AtomicU8::new(STATE_PENDING),
            pending: pending.clone(),
        };
        assert!(first.try_claim());
        assert!(!first.try_expire());

        let (tx2, _rx2) = sync_channel(1);
        let second: IntakeControl<()> = IntakeControl {
            reply: Mutex::new(Some(tx2)),
            state: AtomicU8::new(STATE_PENDING),
            pending: pending.clone(),
        };
        assert!(second.try_expire());
        assert!(!second.try_claim());
        drop(first);
        drop(second);
        assert_eq!(pending.load(Ordering::Acquire), 0);
    }

    #[test]
    fn enforces_single_monotonic_deadline_against_slow_trickle_peer() {
        let path = temp_sock("trickle");
        let (tx, _rx) = channel();
        start_with_timeouts(&path, None, tx, Duration::from_millis(150), Duration::from_secs(1)).unwrap();

        let mut stream = UnixStream::connect(&path).unwrap();
        stream.write_all(&4096u32.to_be_bytes()).unwrap();
        let cut_off = (0..1000).any(|_| {
            std::thread::sleep(Duration::from_millis(25));
            stream.write_all(b"x").is_err()
        });
        assert!(cut_off, "a peer that trickles is never cut off");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn rejects_wrong_protocol_version_and_does_not_block_on_silent_peer() {
        let path = temp_sock("version-and-silent");
        let (tx, mut rx) = channel();
        start_with_timeouts(&path, None, tx, PATIENCE * 3, PATIENCE).unwrap();

        let _silent = UnixStream::connect(&path).unwrap();

        let deadline = Instant::now() + PATIENCE;
        let mut wrong = FramedStream::connect_before(&path, MAX_FRAME, deadline).unwrap();
        assert!(wrong.handshake_before(2, deadline).is_err());

        let ui = std::thread::spawn(move || {
            let item = next(&mut rx);
            item.respond(Ok(()));
        });
        submit_to(
            &path,
            &QuoteRequest::Submit {
                destination: None,
                text: Some("still works".into()),
                images: vec![],
                metadata: QuoteMetadata::default(),
            },
            PATIENCE,
        )
        .unwrap();
        ui.join().unwrap();
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn normalizes_png_jpeg_and_webp_quote_images_to_png() {
        let img = image::RgbaImage::from_pixel(4, 3, image::Rgba([20, 120, 220, 255]));
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();

        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img.clone())
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let mut jpeg_bytes = Vec::new();
        image::DynamicImage::ImageRgb8(rgb)
            .write_to(&mut std::io::Cursor::new(&mut jpeg_bytes), image::ImageFormat::Jpeg)
            .unwrap();
        let mut webp_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut webp_bytes), image::ImageFormat::WebP)
            .unwrap();

        for (mime, bytes) in [
            ("image/png", png_bytes),
            ("image/jpeg", jpeg_bytes),
            ("image/webp", webp_bytes),
        ] {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let norm =
                normalize_quote_image_base64(mime, &b64, Some("sample")).unwrap_or_else(|| panic!("failed {mime}"));
            assert_eq!((norm.width, norm.height), (4, 3));
            assert_eq!(norm.label.as_deref(), Some("sample"));
            let decoded_png = base64::engine::general_purpose::STANDARD
                .decode(&norm.png_base64)
                .unwrap();
            assert!(decoded_png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
            let pixels = image::load_from_memory(&bytes).unwrap().into_rgba8();
            assert_eq!(image::load_from_memory(&decoded_png).unwrap().into_rgba8(), pixels);
            assert_eq!(
                norm.png_base64,
                crowbar_ui::quote::png(&pixels, "sample").unwrap().data_base64
            );
            for wrong in ["image/jpeg", "image/png", "image/webp"] {
                if wrong != mime {
                    assert!(normalize_quote_image_base64(wrong, &b64, None).is_none());
                }
            }
        }

        assert!(normalize_quote_image_base64("image/gif", "R0lGODlh", None).is_none());
        assert!(normalize_quote_image_base64("image/png", "not-valid-png", None).is_none());
    }

    #[test]
    fn intake_honors_orientation_and_removes_metadata_even_when_the_png_fits() {
        use image::ImageEncoder as _;
        let pixels = image::RgbaImage::from_fn(7, 3, |x, y| image::Rgba([x as u8, y as u8, 63, (x * 32) as u8]));
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        let exif =
            b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00";
        encoder.set_exif_metadata(exif.to_vec()).unwrap();
        pixels.write_with_encoder(encoder).unwrap();
        bytes.extend_from_slice(b"not part of the image");
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let prepared = normalize_quote_image_base64("image/png", &data, None).unwrap();
        let expected = crowbar_ui::quote::png(&image::imageops::rotate90(&pixels), "Selection").unwrap();
        assert_eq!((prepared.width, prepared.height), (3, 7));
        assert_eq!(prepared.png_base64, expected.data_base64);
    }

    #[test]
    fn external_and_local_quote_share_the_attachment_and_preview_of_a_large_selection() {
        use crowbar_protocol::quote::QuoteRegion;
        let pixels = image::RgbaImage::from_fn(2713, 151, |x, y| {
            if (900..1200).contains(&x) {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([x as u8, y as u8, (x % 3 * 85) as u8, (y * 13) as u8])
            }
        });
        let mut original = Vec::new();
        pixels
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut original))
            .unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(original);
        let external = normalize_quote_image_base64("image/png", &data, Some("  Crop\n")).unwrap();
        let shared = crowbar_ui::quote::png(&pixels, "Crop").unwrap();
        let region = QuoteRegion {
            x: 100_000,
            y: 50_000,
            width: 30_000,
            height: 12_000,
        };
        let local = PreparedQuote::local(QuoteRequest::Submit {
            destination: None,
            text: None,
            images: vec![shared.clone()],
            metadata: QuoteMetadata {
                region: Some(region),
                page: Some(42),
                ..Default::default()
            },
        })
        .unwrap();
        assert_eq!(local.metadata.region, Some(region));
        assert_eq!(local.metadata.page, Some(42));
        assert_eq!(external.label, local.images[0].label);
        assert_eq!(
            (external.width, external.height),
            crowbar_ui::quote::dimensions(2713, 151)
        );
        assert!(external.png_base64 == shared.data_base64 && local.images[0].png_base64 == shared.data_base64);
        assert!(external.thumbnail.as_bytes(0).unwrap() == local.images[0].thumbnail.as_bytes(0).unwrap());
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&shared.data_base64)
            .unwrap();
        let attachment = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(attachment.dimensions(), (external.width, external.height));
        assert_eq!(attachment[(750, 30)], image::Rgba([0, 0, 0, 255]));
    }

    #[test]
    fn compressed_input_keeps_independent_byte_edge_and_area_limits() {
        let b64 = base64::engine::general_purpose::STANDARD;
        for (w, h) in [(8193, 1), (1, 8193), (4097, 4096)] {
            let mut bytes = Vec::new();
            image::GrayImage::new(w, h)
                .write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes))
                .unwrap();
            assert!(bytes.len() < MAX_IMAGE_BYTES);
            assert!(
                normalize_quote_image_base64("image/png", &b64.encode(bytes), None).is_none(),
                "{w} × {h}"
            );
        }
        let mut oversized = Vec::new();
        image::GrayImage::new(1, 1)
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut oversized))
            .unwrap();
        oversized.resize(MAX_IMAGE_BYTES + 1, 0);
        assert!(normalize_quote_image_base64("image/png", &b64.encode(oversized), None).is_none());
    }
}
