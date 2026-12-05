//! Thread-socket Wayland client for `crowbar_agent_ops_v1` (input ops and
//! raw-descriptor clipboard / primary selection reads) and clipboard PNG
//! validation/bounding inside Lever (CrowbarOS #540, ADR 0047).

use crate::{
    fulcrum::{CLIPBOARD_TEXT_CAP, ClipboardPayload, ClipboardRead, FulcrumError, InputDonePayload, SelectionPayload},
    wayland::{DISPLAY_ID, RawWayland, WireError},
};
use fulcrum_wire::{
    ArgReader, NewId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_op_v1, crowbar_agent_ops_v1},
        wayland::wl_display,
    },
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    io::read,
};
use std::{
    io::Cursor,
    os::fd::{OwnedFd, RawFd},
    path::Path,
    time::{Duration, Instant},
};

/// Maximum raw PNG bytes accepted from a clipboard pipe before decoding and
/// downscaling (16 MiB).
const CLIPBOARD_IMAGE_RAW_CAP: usize = 16 * 1024 * 1024;
/// Maximum encoded PNG bytes returned for a clipboard image read (4 MiB).
pub const CLIPBOARD_IMAGE_CAP: usize = 4 * 1024 * 1024;
/// Maximum longest-edge dimension (in pixels) for delivered clipboard PNGs.
pub const MAX_CLIPBOARD_IMAGE_EDGE: u32 = 1920;
/// Defensive upper bounds on decoded PNG dimensions and memory.
const MAX_IMAGE_DECODE_DIM: u32 = 16_384;
const MAX_IMAGE_DECODE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum total time spent draining clipboard/selection pipe descriptors.
const CLIPBOARD_PIPE_TIMEOUT: Duration = Duration::from_secs(2);
const PNG_MIME: &str = "image/png";
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// One Agent input operation to send on a thread's `crowbar_agent_ops_v1`.
#[derive(Debug, Clone)]
pub enum ThreadInputOp<'a> {
    Click {
        window_id: &'a str,
        x: i32,
        y: i32,
        button: &'a str,
        count: u32,
        wait_ms: u32,
    },
    Drag {
        window_id: &'a str,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        button: &'a str,
        wait_ms: u32,
    },
    Scroll {
        window_id: &'a str,
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
        wait_ms: u32,
    },
    Key {
        window_id: &'a str,
        key: &'a str,
        wait_ms: u32,
    },
    Text {
        window_id: &'a str,
        text: &'a str,
        wait_ms: u32,
    },
    Wait {
        window_id: &'a str,
        wait_ms: u32,
    },
}

pub(crate) fn connect_thread_ops(socket_path: &Path, deadline: Instant) -> Result<(RawWayland, u32), FulcrumError> {
    let mut raw = RawWayland::connect(socket_path, deadline).map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
    let sync_id = raw.alloc_id();
    raw.send(
        DISPLAY_ID,
        wl_display::Request::Sync {
            callback: NewId(sync_id),
        },
        deadline,
    )
    .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
    loop {
        let Some(msg) = raw
            .next_event(deadline)
            .map_err(|e| FulcrumError::Unavailable(e.to_string()))?
        else {
            return Err(FulcrumError::Unavailable(
                "Timed out waiting for thread Wayland socket registry.".to_string(),
            ));
        };
        if msg.header.object == sync_id {
            break;
        }
    }
    let ops_id = raw
        .bind_global(crowbar_agent_ops_v1::NAME, 1, deadline)
        .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
    Ok((raw, ops_id))
}

fn map_button(button: &str) -> Result<u32, FulcrumError> {
    match button {
        "left" => Ok(crowbar_agent_ops_v1::button::LEFT),
        "right" => Ok(crowbar_agent_ops_v1::button::RIGHT),
        "middle" => Ok(crowbar_agent_ops_v1::button::MIDDLE),
        other => Err(FulcrumError::InvalidRequest(format!(
            "Unsupported pointer button {other:?}; expected left, right, or middle."
        ))),
    }
}

fn map_clipboard_source(source: Option<&str>) -> Result<u32, FulcrumError> {
    match source {
        None | Some("") | Some("person") => Ok(crowbar_agent_ops_v1::clipboard_source::PERSON),
        Some("agent") => Ok(crowbar_agent_ops_v1::clipboard_source::AGENT),
        Some(other) => Err(FulcrumError::InvalidRequest(format!(
            "Unsupported clipboard source {other:?}; expected person or agent."
        ))),
    }
}

pub(crate) fn map_wire_send_error(err: WireError) -> FulcrumError {
    match err {
        WireError::MessageTooLong => FulcrumError::InvalidRequest(err.to_string()),
        other => FulcrumError::Unavailable(other.to_string()),
    }
}

fn map_op_refusal(reason: u32, message: String) -> FulcrumError {
    use crowbar_agent_op_v1::reason as r;
    match reason {
        r::LOCKED => FulcrumError::Locked,
        r::NOT_SHARED => FulcrumError::NotShared,
        r::NOT_FOUND => FulcrumError::NotFound(message),
        r::NOT_VISIBLE => FulcrumError::NotVisible(message),
        r::IN_USE => FulcrumError::InUse(message),
        r::STEPPED_IN => FulcrumError::SteppedIn(message),
        r::STOPPED => FulcrumError::Stopped(message),
        r::INVALID_REQUEST => FulcrumError::InvalidRequest(message),
        _ => FulcrumError::Unavailable(message),
    }
}

fn map_clipboard_refusal(reason: u32, message: String) -> FulcrumError {
    use crowbar_agent_clipboard_read_v1::reason as r;
    match reason {
        r::LOCKED => FulcrumError::Locked,
        r::NOT_SHARED => FulcrumError::NotShared,
        r::INVALID_REQUEST => FulcrumError::InvalidRequest(message),
        _ => FulcrumError::Unavailable(message),
    }
}

/// Sends one Agent input op over `crowbar_agent_ops_v1` on a thread's Wayland socket.
pub fn send_input_op_on_socket(
    socket_path: &Path,
    op: &ThreadInputOp<'_>,
    timeout: Duration,
) -> Result<InputDonePayload, FulcrumError> {
    let deadline = Instant::now() + timeout;
    let (mut raw, ops_id) = connect_thread_ops(socket_path, deadline)?;
    let op_id = raw.alloc_id();
    let send_res = match op {
        ThreadInputOp::Click {
            window_id,
            x,
            y,
            button,
            count,
            wait_ms,
        } => {
            let button = map_button(button)?;
            raw.send(
                ops_id,
                crowbar_agent_ops_v1::Request::Click {
                    id: NewId(op_id),
                    window_id: (*window_id).to_string(),
                    x: *x,
                    y: *y,
                    button,
                    count: *count,
                    wait_ms: *wait_ms,
                },
                deadline,
            )
        }
        ThreadInputOp::Drag {
            window_id,
            from_x,
            from_y,
            to_x,
            to_y,
            button,
            wait_ms,
        } => {
            let button = map_button(button)?;
            raw.send(
                ops_id,
                crowbar_agent_ops_v1::Request::Drag {
                    id: NewId(op_id),
                    window_id: (*window_id).to_string(),
                    from_x: *from_x,
                    from_y: *from_y,
                    to_x: *to_x,
                    to_y: *to_y,
                    button,
                    wait_ms: *wait_ms,
                },
                deadline,
            )
        }
        ThreadInputOp::Scroll {
            window_id,
            x,
            y,
            dx,
            dy,
            wait_ms,
        } => raw.send(
            ops_id,
            crowbar_agent_ops_v1::Request::Scroll {
                id: NewId(op_id),
                window_id: (*window_id).to_string(),
                x: *x,
                y: *y,
                dx: *dx,
                dy: *dy,
                wait_ms: *wait_ms,
            },
            deadline,
        ),
        ThreadInputOp::Key {
            window_id,
            key,
            wait_ms,
        } => raw.send(
            ops_id,
            crowbar_agent_ops_v1::Request::Key {
                id: NewId(op_id),
                window_id: (*window_id).to_string(),
                key: (*key).to_string(),
                wait_ms: *wait_ms,
            },
            deadline,
        ),
        ThreadInputOp::Text {
            window_id,
            text,
            wait_ms,
        } => raw.send(
            ops_id,
            crowbar_agent_ops_v1::Request::Text {
                id: NewId(op_id),
                window_id: (*window_id).to_string(),
                text: (*text).to_string(),
                wait_ms: *wait_ms,
            },
            deadline,
        ),
        ThreadInputOp::Wait { window_id, wait_ms } => raw.send(
            ops_id,
            crowbar_agent_ops_v1::Request::Wait {
                id: NewId(op_id),
                window_id: (*window_id).to_string(),
                wait_ms: *wait_ms,
            },
            deadline,
        ),
    };
    send_res.map_err(map_wire_send_error)?;

    loop {
        let Some(msg) = raw
            .next_event(deadline)
            .map_err(|e| FulcrumError::Unavailable(e.to_string()))?
        else {
            let _ = raw.send(
                op_id,
                crowbar_agent_op_v1::Request::Destroy,
                Instant::now() + Duration::from_millis(50),
            );
            return Err(FulcrumError::Unavailable(
                "Timed out waiting for Fulcrum input op reply.".to_string(),
            ));
        };
        if msg.header.object != op_id {
            continue;
        }
        let mut reader = ArgReader::new(&msg.body, raw.fds());
        let event = crowbar_agent_op_v1::Event::decode(msg.header.opcode, &mut reader)
            .map_err(|e| FulcrumError::Unavailable(format!("Malformed input op reply from Fulcrum: {e}")))?;
        let _ = raw.send(
            op_id,
            crowbar_agent_op_v1::Request::Destroy,
            Instant::now() + Duration::from_millis(50),
        );
        return match event {
            crowbar_agent_op_v1::Event::Done { drawn } => Ok(InputDonePayload { drawn: drawn != 0 }),
            crowbar_agent_op_v1::Event::Refused { reason, message } => Err(map_op_refusal(reason, message)),
        };
    }
}

const DRAW_CONNECT_RETRY_INTERVAL: Duration = Duration::from_millis(25);

enum DrawWaitState {
    Connecting {
        socket_path: std::path::PathBuf,
        window_id: String,
        wait_ms: u32,
        next_retry: Instant,
    },
    DiscoveringOps {
        raw: RawWayland,
        sync_id: u32,
        window_id: String,
        wait_ms: u32,
    },
    WaitingOp {
        raw: RawWayland,
        op_id: u32,
    },
}

/// Non-blocking in-flight `crowbar_agent_ops_v1.wait` operation on a thread's
/// Wayland socket so Lever's poll loop stays responsive to Stop across socket
/// connection (including a full accept queue), the Wayland registry handshake,
/// and Fulcrum's draw timer.
pub struct PendingDrawWait {
    state: DrawWaitState,
    deadline: Instant,
}

impl PendingDrawWait {
    fn try_connect_state(
        socket_path: &Path,
        window_id: &str,
        wait_ms: u32,
        deadline: Instant,
    ) -> Result<DrawWaitState, FulcrumError> {
        let now = Instant::now();
        let flush_deadline = now + Duration::from_millis(50).min(deadline.saturating_duration_since(now));
        match RawWayland::connect_nonblocking(socket_path, flush_deadline) {
            Ok(mut raw) => {
                let sync_id = raw.alloc_id();
                raw.send(
                    DISPLAY_ID,
                    wl_display::Request::Sync {
                        callback: NewId(sync_id),
                    },
                    flush_deadline,
                )
                .map_err(map_wire_send_error)?;
                Ok(DrawWaitState::DiscoveringOps {
                    raw,
                    sync_id,
                    window_id: window_id.to_string(),
                    wait_ms,
                })
            }
            Err(WireError::Connection(fulcrum_wire::ConnectionError::Io(ref err)))
                if err.kind() == std::io::ErrorKind::WouldBlock =>
            {
                Ok(DrawWaitState::Connecting {
                    socket_path: socket_path.to_path_buf(),
                    window_id: window_id.to_string(),
                    wait_ms,
                    next_retry: now + DRAW_CONNECT_RETRY_INTERVAL,
                })
            }
            Err(err) => Err(FulcrumError::Unavailable(err.to_string())),
        }
    }

    /// Initiates a nonblocking connection and `crowbar_agent_ops_v1` handshake
    /// on `socket_path` without blocking for accept queue space, the Wayland
    /// roundtrip, or draw completion.
    pub fn start(socket_path: &Path, window_id: &str, wait_ms: u32, timeout: Duration) -> Result<Self, FulcrumError> {
        let deadline = Instant::now() + timeout;
        let state = Self::try_connect_state(socket_path, window_id, wait_ms, deadline)?;
        Ok(Self { state, deadline })
    }

    pub fn raw_fd(&self) -> Option<RawFd> {
        match &self.state {
            DrawWaitState::Connecting { .. } => None,
            DrawWaitState::DiscoveringOps { raw, .. } | DrawWaitState::WaitingOp { raw, .. } => Some(raw.raw_fd()),
        }
    }

    pub fn remaining(&self) -> Duration {
        let now = Instant::now();
        let to_deadline = self.deadline.saturating_duration_since(now);
        match &self.state {
            DrawWaitState::Connecting { next_retry, .. } => to_deadline.min(next_retry.saturating_duration_since(now)),
            DrawWaitState::DiscoveringOps { .. } | DrawWaitState::WaitingOp { .. } => to_deadline,
        }
    }

    /// Briefly waits up to `wait` total for an immediate reply (e.g. instant
    /// refusal or a fast mock) across the registry handshake and wait op before
    /// parking on Lever's main poll loop. Returns immediately if the socket is
    /// waiting on a full accept queue.
    pub fn poll_briefly(&mut self, wait: Duration) -> Option<Result<InputDonePayload, FulcrumError>> {
        let brief_deadline = Instant::now() + wait;
        loop {
            if let Some(res) = self.try_finish() {
                return Some(res);
            }
            let fd = self.raw_fd()?;
            let rem = brief_deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return None;
            }
            let mut pfd = [libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            }];
            let ms = rem.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
            match crate::sys::poll(&mut pfd, ms) {
                Ok(n) if n > 0 => continue,
                _ => return self.try_finish(),
            }
        }
    }

    /// Non-blockingly retries connection (if accept queue was full), drains
    /// available events, advances the registry handshake into
    /// `crowbar_agent_ops_v1.wait`, and returns the op result once Fulcrum
    /// replies, closes the connection, or `deadline` elapses.
    pub fn try_finish(&mut self) -> Option<Result<InputDonePayload, FulcrumError>> {
        if let DrawWaitState::Connecting {
            socket_path,
            window_id,
            wait_ms,
            next_retry,
        } = &self.state
        {
            let now = Instant::now();
            if now >= self.deadline {
                return Some(Err(FulcrumError::Unavailable(
                    "Timed out connecting to thread Wayland socket for wait.".to_string(),
                )));
            }
            if now < *next_retry {
                return None;
            }
            let path = socket_path.clone();
            let win = window_id.clone();
            let ms = *wait_ms;
            match Self::try_connect_state(&path, &win, ms, self.deadline) {
                Ok(next) => {
                    self.state = next;
                    if matches!(self.state, DrawWaitState::Connecting { .. }) {
                        return None;
                    }
                }
                Err(err) => return Some(Err(err)),
            }
        }

        let (messages, peer_closed) = match &mut self.state {
            DrawWaitState::DiscoveringOps { raw, .. } | DrawWaitState::WaitingOp { raw, .. } => {
                match raw.drain_available() {
                    Ok(msgs) => (msgs, raw.is_peer_closed()),
                    Err(err) => return Some(Err(FulcrumError::Unavailable(err.to_string()))),
                }
            }
            DrawWaitState::Connecting { .. } => return None,
        };

        for msg in messages {
            match &mut self.state {
                DrawWaitState::DiscoveringOps {
                    raw,
                    sync_id,
                    window_id,
                    wait_ms,
                } => {
                    if msg.header.object != *sync_id {
                        continue;
                    }
                    let window_id = window_id.clone();
                    let wait_ms = *wait_ms;
                    let flush_deadline = Instant::now() + Duration::from_millis(50);
                    let ops_id = match raw.bind_global(crowbar_agent_ops_v1::NAME, 1, flush_deadline) {
                        Ok(id) => id,
                        Err(WireError::MissingGlobal(_)) => {
                            return Some(Err(FulcrumError::Unavailable(
                                "Thread Wayland socket did not offer crowbar_agent_ops_v1.".to_string(),
                            )));
                        }
                        Err(err) => return Some(Err(FulcrumError::Unavailable(err.to_string()))),
                    };
                    let op_id = raw.alloc_id();
                    if let Err(err) = raw.send(
                        ops_id,
                        crowbar_agent_ops_v1::Request::Wait {
                            id: NewId(op_id),
                            window_id,
                            wait_ms,
                        },
                        flush_deadline,
                    ) {
                        return Some(Err(map_wire_send_error(err)));
                    }
                    let prev = std::mem::replace(
                        &mut self.state,
                        DrawWaitState::Connecting {
                            socket_path: std::path::PathBuf::new(),
                            window_id: String::new(),
                            wait_ms: 0,
                            next_retry: self.deadline,
                        },
                    );
                    if let DrawWaitState::DiscoveringOps { raw, .. } = prev {
                        self.state = DrawWaitState::WaitingOp { raw, op_id };
                    }
                }
                DrawWaitState::WaitingOp { raw, op_id } => {
                    let op_id = *op_id;
                    if msg.header.object != op_id {
                        continue;
                    }
                    let mut reader = ArgReader::new(&msg.body, raw.fds());
                    let decoded = crowbar_agent_op_v1::Event::decode(msg.header.opcode, &mut reader)
                        .map_err(|e| FulcrumError::Unavailable(format!("Malformed input op reply from Fulcrum: {e}")));
                    let _ = raw.send(
                        op_id,
                        crowbar_agent_op_v1::Request::Destroy,
                        Instant::now() + Duration::from_millis(50),
                    );
                    return Some(match decoded {
                        Ok(crowbar_agent_op_v1::Event::Done { drawn }) => Ok(InputDonePayload { drawn: drawn != 0 }),
                        Ok(crowbar_agent_op_v1::Event::Refused { reason, message }) => {
                            Err(map_op_refusal(reason, message))
                        }
                        Err(err) => Err(err),
                    });
                }
                DrawWaitState::Connecting { .. } => {}
            }
        }
        if peer_closed {
            return Some(Err(FulcrumError::Unavailable(
                "Fulcrum closed the thread Wayland socket before answering wait.".to_string(),
            )));
        }
        if Instant::now() >= self.deadline {
            self.cancel();
            return Some(Err(FulcrumError::Unavailable(
                "Timed out waiting for Fulcrum input op reply.".to_string(),
            )));
        }
        None
    }

    /// Cancels the pending wait op in Fulcrum (`crowbar_agent_op_v1.destroy`).
    pub fn cancel(&mut self) {
        if let DrawWaitState::WaitingOp { raw, op_id } = &mut self.state {
            let _ = raw.send(
                *op_id,
                crowbar_agent_op_v1::Request::Destroy,
                Instant::now() + Duration::from_millis(20),
            );
        }
    }
}

struct ClipboardDescriptors {
    clipboard: Option<(String, OwnedFd)>,
    selection: Option<(String, OwnedFd)>,
}

fn request_clipboard_descriptors(
    socket_path: &Path,
    kind: u32,
    source: u32,
    token: Option<&str>,
    deadline: Instant,
) -> Result<ClipboardDescriptors, FulcrumError> {
    let (mut raw, ops_id) = connect_thread_ops(socket_path, deadline)?;
    let read_id = raw.alloc_id();
    raw.send(
        ops_id,
        crowbar_agent_ops_v1::Request::ReadClipboard {
            id: NewId(read_id),
            kind,
            source,
            token: token.filter(|s| !s.is_empty()).map(str::to_string),
        },
        deadline,
    )
    .map_err(map_wire_send_error)?;

    let mut clipboard = None;
    let mut selection = None;
    loop {
        let Some(msg) = raw
            .next_event(deadline)
            .map_err(|e| FulcrumError::Unavailable(e.to_string()))?
        else {
            let _ = raw.send(
                read_id,
                crowbar_agent_clipboard_read_v1::Request::Destroy,
                Instant::now() + Duration::from_millis(50),
            );
            return Err(FulcrumError::Unavailable(
                "Timed out waiting for Fulcrum clipboard read.".to_string(),
            ));
        };
        if msg.header.object != read_id {
            continue;
        }
        let mut reader = ArgReader::new(&msg.body, raw.fds());
        let event = crowbar_agent_clipboard_read_v1::Event::decode(msg.header.opcode, &mut reader)
            .map_err(|e| FulcrumError::Unavailable(format!("Malformed clipboard reply from Fulcrum: {e}")))?;
        match event {
            crowbar_agent_clipboard_read_v1::Event::Clipboard { mime_type, fd } => {
                clipboard = Some((mime_type, fd));
            }
            crowbar_agent_clipboard_read_v1::Event::ClipboardEmpty => {
                clipboard = None;
            }
            crowbar_agent_clipboard_read_v1::Event::Selection { mime_type, fd } => {
                selection = Some((mime_type, fd));
            }
            crowbar_agent_clipboard_read_v1::Event::SelectionEmpty => {
                selection = None;
            }
            crowbar_agent_clipboard_read_v1::Event::Done => {
                let _ = raw.send(
                    read_id,
                    crowbar_agent_clipboard_read_v1::Request::Destroy,
                    Instant::now() + Duration::from_millis(50),
                );
                return Ok(ClipboardDescriptors { clipboard, selection });
            }
            crowbar_agent_clipboard_read_v1::Event::Refused { reason, message } => {
                let _ = raw.send(
                    read_id,
                    crowbar_agent_clipboard_read_v1::Request::Destroy,
                    Instant::now() + Duration::from_millis(50),
                );
                return Err(map_clipboard_refusal(reason, message));
            }
        }
    }
}

struct PipeSlot {
    fd: Option<OwnedFd>,
    cap: usize,
    bytes: Vec<u8>,
    exceeded: bool,
    failed: Option<String>,
}

impl PipeSlot {
    fn new(fd: OwnedFd, cap: usize) -> Self {
        if let Ok(flags) = fcntl_getfl(&fd) {
            let _ = fcntl_setfl(&fd, flags | OFlags::NONBLOCK);
        }
        Self {
            fd: Some(fd),
            cap,
            bytes: Vec::new(),
            exceeded: false,
            failed: None,
        }
    }

    fn drain_once(&mut self) {
        let Some(fd) = self.fd.as_ref() else {
            return;
        };
        let mut buf = [0u8; 8192];
        loop {
            match read(fd, &mut buf) {
                Ok(0) => {
                    self.fd = None;
                    return;
                }
                Ok(n) => {
                    let remaining = self.cap.saturating_sub(self.bytes.len());
                    if n <= remaining {
                        self.bytes.extend_from_slice(&buf[..n]);
                    } else {
                        self.bytes.extend_from_slice(&buf[..remaining]);
                        self.exceeded = true;
                        self.fd = None;
                        return;
                    }
                }
                Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => return,
                Err(err) => {
                    self.failed = Some(format!("clipboard read failed: {err}"));
                    self.fd = None;
                    return;
                }
            }
        }
    }
}

/// Drains up to two clipboard/selection pipes concurrently so an app owning
/// both selections cannot deadlock on a full kernel pipe buffer.
fn drain_pipe_slots(slots: &mut [Option<PipeSlot>], deadline: Instant) {
    loop {
        let mut active_indices = Vec::new();
        for (idx, slot) in slots.iter_mut().enumerate() {
            if let Some(s) = slot.as_mut()
                && s.fd.is_some()
            {
                s.drain_once();
                if s.fd.is_some() {
                    active_indices.push(idx);
                }
            }
        }
        if active_indices.is_empty() {
            return;
        }
        let now = Instant::now();
        if now >= deadline {
            for idx in active_indices {
                if let Some(s) = slots[idx].as_mut() {
                    s.fd = None;
                    s.failed = Some("clipboard source did not respond in time".to_string());
                }
            }
            return;
        }
        let wait = (deadline - now).min(Duration::from_millis(50));
        let ts = Timespec {
            tv_sec: wait.as_secs() as i64,
            tv_nsec: wait.subsec_nanos() as i64,
        };
        let mut poll_fds: Vec<PollFd<'_>> = active_indices
            .iter()
            .filter_map(|&idx| {
                slots[idx]
                    .as_ref()
                    .and_then(|s| s.fd.as_ref())
                    .map(|fd| PollFd::new(fd, PollFlags::IN))
            })
            .collect();
        let _ = poll(&mut poll_fds, Some(&ts));
    }
}

/// Reads clipboard (and optionally primary selection) over a thread's
/// `crowbar_agent_ops_v1`, draining the raw descriptors and bounding text/PNG
/// payloads inside Lever.
pub fn read_clipboard_on_socket(
    socket_path: &Path,
    include_selection: bool,
    token: Option<&str>,
    source: Option<&str>,
    timeout: Duration,
) -> Result<ClipboardRead, FulcrumError> {
    let source_enum = map_clipboard_source(source)?;
    let kind = if include_selection {
        crowbar_agent_ops_v1::clipboard_kind::CLIPBOARD_AND_SELECTION
    } else {
        crowbar_agent_ops_v1::clipboard_kind::CLIPBOARD
    };
    let deadline = Instant::now() + timeout;
    let descs = request_clipboard_descriptors(socket_path, kind, source_enum, token, deadline)?;

    let clip_mime = descs.clipboard.as_ref().map(|(m, _)| m.clone());
    let sel_mime = descs.selection.as_ref().map(|(m, _)| m.clone());

    let clip_slot = descs.clipboard.map(|(mime, fd)| {
        let cap = if mime == PNG_MIME {
            CLIPBOARD_IMAGE_RAW_CAP
        } else {
            CLIPBOARD_TEXT_CAP + 4
        };
        PipeSlot::new(fd, cap)
    });
    let sel_slot = descs.selection.map(|(_, fd)| PipeSlot::new(fd, CLIPBOARD_TEXT_CAP + 4));

    let pipe_deadline = deadline.min(Instant::now() + CLIPBOARD_PIPE_TIMEOUT);
    let mut slots = [clip_slot, sel_slot];
    drain_pipe_slots(&mut slots, pipe_deadline);

    let clipboard = match (clip_mime, slots[0].take()) {
        (Some(mime), Some(slot)) => {
            if let Some(err) = slot.failed {
                return Err(FulcrumError::Unavailable(err));
            }
            if mime == PNG_MIME {
                if slot.exceeded {
                    return Err(FulcrumError::Unavailable(
                        "clipboard image exceeds the 16 MiB raw limit".to_string(),
                    ));
                }
                if slot.bytes.is_empty() {
                    ClipboardPayload::Empty
                } else {
                    let bounded = decode_and_bound_png(&slot.bytes).map_err(FulcrumError::Unavailable)?;
                    let bytes = bounded.len();
                    ClipboardPayload::Image {
                        mime,
                        data_base64: encode_base64(&bounded),
                        bytes,
                    }
                }
            } else if slot.bytes.is_empty() {
                ClipboardPayload::Empty
            } else {
                let (text, truncated) = truncate_utf8(slot.bytes, CLIPBOARD_TEXT_CAP, slot.exceeded)
                    .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
                let bytes = text.len();
                ClipboardPayload::Text {
                    mime,
                    text,
                    bytes,
                    truncated,
                }
            }
        }
        _ => ClipboardPayload::Empty,
    };

    let selection = if include_selection {
        let sel = match (sel_mime, slots[1].take()) {
            (Some(mime), Some(slot)) if slot.failed.is_none() && !slot.bytes.is_empty() => {
                match truncate_utf8(slot.bytes, CLIPBOARD_TEXT_CAP, slot.exceeded) {
                    Ok((text, truncated)) => {
                        let bytes = text.len();
                        SelectionPayload::Text {
                            mime,
                            text,
                            bytes,
                            truncated,
                        }
                    }
                    Err(_) => SelectionPayload::Empty,
                }
            }
            _ => SelectionPayload::Empty,
        };
        Some(sel)
    } else {
        None
    };

    Ok(ClipboardRead { clipboard, selection })
}

/// Reads primary selection over a thread's `crowbar_agent_ops_v1`.
pub fn read_selection_on_socket(
    socket_path: &Path,
    token: Option<&str>,
    source: Option<&str>,
    timeout: Duration,
) -> Result<SelectionPayload, FulcrumError> {
    let source_enum = map_clipboard_source(source)?;
    let deadline = Instant::now() + timeout;
    let descs = request_clipboard_descriptors(
        socket_path,
        crowbar_agent_ops_v1::clipboard_kind::PRIMARY_SELECTION,
        source_enum,
        token,
        deadline,
    )?;

    let Some((mime, fd)) = descs.selection else {
        return Ok(SelectionPayload::Empty);
    };
    let pipe_deadline = deadline.min(Instant::now() + CLIPBOARD_PIPE_TIMEOUT);
    let mut slots = [Some(PipeSlot::new(fd, CLIPBOARD_TEXT_CAP + 4))];
    drain_pipe_slots(&mut slots, pipe_deadline);
    let slot = slots[0].take().expect("slot initialized");
    if let Some(err) = slot.failed {
        return Err(FulcrumError::Unavailable(err));
    }
    if slot.bytes.is_empty() {
        return Ok(SelectionPayload::Empty);
    }
    let (text, truncated) = truncate_utf8(slot.bytes, CLIPBOARD_TEXT_CAP, slot.exceeded)
        .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
    let bytes = text.len();
    Ok(SelectionPayload::Text {
        mime,
        text,
        bytes,
        truncated,
    })
}

fn truncate_utf8(bytes: Vec<u8>, cap: usize, exceeded: bool) -> Result<(String, bool), &'static str> {
    if !exceeded && bytes.len() <= cap {
        return String::from_utf8(bytes)
            .map(|text| (text, false))
            .map_err(|_| "text is not valid UTF-8");
    }
    let slice = &bytes[..bytes.len().min(cap)];
    match std::str::from_utf8(slice) {
        Ok(text) => Ok((text.to_string(), true)),
        Err(err) if err.error_len().is_none() => {
            let valid = std::str::from_utf8(&slice[..err.valid_up_to()]).map_err(|_| "text is not valid UTF-8")?;
            Ok((valid.to_string(), true))
        }
        Err(_) => Err("text is not valid UTF-8"),
    }
}

/// Decodes and validates PNG clipboard bytes with bounded memory/dimensions,
/// verifies the trailing `IEND` chunk, downscales any image whose longest edge
/// exceeds [`MAX_CLIPBOARD_IMAGE_EDGE`] (1920px), and verifies the final PNG
/// fits within [`CLIPBOARD_IMAGE_CAP`] (4 MiB). Supports RGB/RGBA, indexed
/// palette, and Grayscale/GrayscaleAlpha PNGs.
pub fn decode_and_bound_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if !bytes.starts_with(&PNG_MAGIC) {
        return Err("clipboard image is not valid PNG data".to_string());
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: MAX_IMAGE_DECODE_BYTES,
        },
    );
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("clipboard image is not valid PNG data: {err}"))?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    if width == 0 || height == 0 {
        return Err("clipboard PNG has zero dimensions".to_string());
    }
    if width > MAX_IMAGE_DECODE_DIM || height > MAX_IMAGE_DECODE_DIM {
        return Err(format!(
            "clipboard PNG dimensions {width}x{height} exceed decode limits"
        ));
    }
    let rgba_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "clipboard PNG size overflow".to_string())?;
    if rgba_bytes > MAX_IMAGE_DECODE_BYTES as u64 {
        return Err("clipboard PNG RGBA buffer exceeds limit".to_string());
    }
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "clipboard PNG buffer size overflow".to_string())?;
    if buf_size > MAX_IMAGE_DECODE_BYTES {
        return Err("clipboard PNG decoded buffer exceeds limit".to_string());
    }
    let mut decoded = vec![0u8; buf_size];
    let frame = reader
        .next_frame(&mut decoded)
        .map_err(|err| format!("clipboard PNG frame decode failed: {err}"))?;
    if frame.width != width || frame.height != height {
        return Err(format!(
            "clipboard PNG frame dimensions {}x{} do not match header {width}x{height}",
            frame.width, frame.height
        ));
    }
    if frame.bit_depth != png::BitDepth::Eight {
        return Err("clipboard PNG could not be normalized to 8-bit channels".to_string());
    }
    reader
        .finish()
        .map_err(|err| format!("clipboard PNG is truncated or malformed: {err}"))?;

    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "clipboard PNG size overflow".to_string())?;
    let expected = match frame.color_type {
        png::ColorType::Rgba => pixel_count
            .checked_mul(4)
            .ok_or_else(|| "clipboard PNG size overflow".to_string())?,
        png::ColorType::GrayscaleAlpha => pixel_count
            .checked_mul(2)
            .ok_or_else(|| "clipboard PNG size overflow".to_string())?,
        _ => return Err("clipboard PNG could not be normalized to RGBA8".to_string()),
    };
    if frame.buffer_size() < expected {
        return Err("clipboard PNG frame is truncated".to_string());
    }

    let longest = width.max(height);
    if longest <= MAX_CLIPBOARD_IMAGE_EDGE && bytes.len() <= CLIPBOARD_IMAGE_CAP {
        return Ok(bytes.to_vec());
    }

    let rgba = match frame.color_type {
        png::ColorType::Rgba => {
            decoded.truncate(expected);
            decoded
        }
        png::ColorType::GrayscaleAlpha => {
            let mut expanded = Vec::with_capacity(pixel_count * 4);
            for &[g, a] in decoded[..expected].as_chunks::<2>().0 {
                expanded.extend_from_slice(&[g, g, g, a]);
            }
            expanded
        }
        _ => unreachable!(),
    };

    let (dst_w, dst_h, out_rgba) = if longest > MAX_CLIPBOARD_IMAGE_EDGE {
        let (nw, nh) = scaled_dimensions(width, height, MAX_CLIPBOARD_IMAGE_EDGE);
        let scaled = downscale_rgba_bilinear(&rgba, width, height, nw, nh);
        (nw, nh, scaled)
    } else {
        (width, height, rgba)
    };

    let mut encoded = encode_rgba_png_with(&out_rgba, dst_w, dst_h, png::Compression::Fast)?;
    if encoded.len() > CLIPBOARD_IMAGE_CAP {
        encoded = encode_rgba_png_with(&out_rgba, dst_w, dst_h, png::Compression::High)?;
    }
    if encoded.len() > CLIPBOARD_IMAGE_CAP {
        return Err("clipboard image exceeds the 4 MiB cap after downscaling".to_string());
    }
    Ok(encoded)
}

fn scaled_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    if width >= height {
        let new_h = ((u64::from(height) * u64::from(max_edge) + u64::from(width) / 2) / u64::from(width)).max(1) as u32;
        (max_edge, new_h.min(max_edge))
    } else {
        let new_w =
            ((u64::from(width) * u64::from(max_edge) + u64::from(height) / 2) / u64::from(height)).max(1) as u32;
        (new_w.min(max_edge), max_edge)
    }
}

fn downscale_rgba_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut dst = vec![0u8; dw * dh * 4];
    let scale_x = src_w as f64 / dst_w as f64;
    let scale_y = src_h as f64 / dst_h as f64;
    for y in 0..dh {
        let sy = ((y as f64 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f64;
        for x in 0..dw {
            let sx = ((x as f64 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f64;
            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let out_i = (y * dw + x) * 4;
            for c in 0..4 {
                let top = f64::from(src[i00 + c]) * (1.0 - fx) + f64::from(src[i10 + c]) * fx;
                let bot = f64::from(src[i01 + c]) * (1.0 - fx) + f64::from(src[i11 + c]) * fx;
                dst[out_i + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

fn encode_rgba_png_with(
    rgba: &[u8],
    width: u32,
    height: u32,
    compression: png::Compression,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(compression);
        let mut writer = encoder
            .write_header()
            .map_err(|err| format!("PNG header encode failed: {err}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|err| format!("PNG encode failed: {err}"))?;
    }
    Ok(out)
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(&PNG_MAGIC), "iVBORw0KGgo=");
    }

    #[test]
    fn utf8_truncation_respects_multibyte_boundaries() {
        let s = "🦀🦀".as_bytes().to_vec();
        let (text, truncated) = truncate_utf8(s, 6, true).unwrap();
        assert!(truncated);
        assert_eq!(text, "🦀");

        let exact = "hello".as_bytes().to_vec();
        let (text, truncated) = truncate_utf8(exact, 5, false).unwrap();
        assert!(!truncated);
        assert_eq!(text, "hello");

        assert!(truncate_utf8(vec![0xff, 0xfe, b'a'], 10, false).is_err());
    }

    #[test]
    fn decode_and_bound_png_rejects_corrupt_and_downscales_oversized() {
        let fake = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        assert!(decode_and_bound_png(fake).is_err());

        let small_rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
        let small = encode_rgba_png_with(&small_rgba, 2, 2, png::Compression::Fast).unwrap();
        assert_eq!(decode_and_bound_png(&small).unwrap(), small);

        let truncated_tail = &small[..small.len() - 4];
        assert!(
            decode_and_bound_png(truncated_tail).is_err(),
            "PNG with truncated IEND tail must be rejected"
        );

        let mut gray_small = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut gray_small, 2, 2);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&[10, 80, 160, 240])
                .unwrap();
        }
        assert_eq!(decode_and_bound_png(&gray_small).unwrap(), gray_small);

        let mut gray_big = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut gray_big, 2400, 1200);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Fast);
            enc.write_header()
                .unwrap()
                .write_image_data(&vec![128u8; 2400 * 1200])
                .unwrap();
        }
        let gray_bounded = decode_and_bound_png(&gray_big).unwrap();
        let gray_reader = png::Decoder::new(Cursor::new(&gray_bounded)).read_info().unwrap();
        assert_eq!(gray_reader.info().width, 1920);
        assert_eq!(gray_reader.info().height, 960);

        let big_w = 2400u32;
        let big_h = 1200u32;
        let big_rgba = vec![0x40u8; (big_w * big_h * 4) as usize];
        let big_png = encode_rgba_png_with(&big_rgba, big_w, big_h, png::Compression::Fast).unwrap();
        let bounded = decode_and_bound_png(&big_png).unwrap();
        let reader = png::Decoder::new(Cursor::new(&bounded)).read_info().unwrap();
        assert_eq!(reader.info().width, 1920);
        assert_eq!(reader.info().height, 960);
    }

    fn wl_send(conn: &mut fulcrum_wire::Connection, object: u32, msg: impl fulcrum_wire::Encode) {
        let mut w = fulcrum_wire::ArgWriter::default();
        let op = msg.opcode();
        msg.encode(&mut w);
        let (bytes, fds) = w.finish(object, op).unwrap();
        conn.queue(bytes, fds).unwrap();
        while !conn.flush().unwrap() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn wl_next(conn: &mut fulcrum_wire::Connection, timeout: Duration) -> Option<fulcrum_wire::Incoming> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(msg) = conn.next_message().unwrap() {
                return Some(msg);
            }
            if conn.fill().ok()? > 0 {
                continue;
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn unconfirmed_revoke_drops_wayland_connection_fail_closed_and_reconnects() {
        use crate::wayland::FulcrumWaylandManager;
        use fulcrum_wire::protocol::{
            crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_manager_v1},
            wayland::{wl_callback, wl_display, wl_registry},
        };
        use std::os::unix::net::UnixListener;

        let sock = std::path::PathBuf::from(format!("/tmp/lever-wl-revoke-fail-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let handshake = |stream: std::os::unix::net::UnixStream| {
                let mut conn = fulcrum_wire::Connection::new(stream).unwrap();
                let mut mgr_id = 0u32;
                let mut ctx_id = 0u32;
                let mut reg_id = 0u32;
                while mgr_id == 0 || ctx_id == 0 {
                    let msg = wl_next(&mut conn, Duration::from_secs(2)).unwrap();
                    let mut r = ArgReader::new(&msg.body, conn.fds());
                    if msg.header.object == 1 {
                        match wl_display::Request::decode(msg.header.opcode, &mut r).unwrap() {
                            wl_display::Request::GetRegistry { registry } => {
                                reg_id = registry.0;
                                wl_send(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 1,
                                        interface: crowbar_agent_manager_v1::NAME.into(),
                                        version: 1,
                                    },
                                );
                                wl_send(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 2,
                                        interface: crowbar_agent_context_v1::NAME.into(),
                                        version: 1,
                                    },
                                );
                            }
                            wl_display::Request::Sync { callback } => {
                                wl_send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                            }
                        }
                    } else if msg.header.object == reg_id {
                        let wl_registry::Request::Bind { name, id } =
                            wl_registry::Request::decode(msg.header.opcode, &mut r).unwrap();
                        if name == 1 {
                            mgr_id = id.id;
                        } else if name == 2 {
                            ctx_id = id.id;
                        }
                    }
                }
                (conn, mgr_id)
            };

            let (stream1, _) = listener.accept().unwrap();
            let (mut conn1, mgr1) = handshake(stream1);
            // Receive RevokeThreadShares and stall without answering Sync until client drops.
            let mut saw_revoke = false;
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if let Some(msg) = wl_next(&mut conn1, Duration::from_millis(50)) {
                    if msg.header.object == mgr1 {
                        let mut r = ArgReader::new(&msg.body, conn1.fds());
                        if matches!(
                            crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut r),
                            Ok(crowbar_agent_manager_v1::Request::RevokeThreadShares { .. })
                        ) {
                            saw_revoke = true;
                        }
                    }
                } else if saw_revoke {
                    break;
                }
            }
            assert!(saw_revoke);
            // Client must drop the stalled connection fail-closed, then reconnect on a fresh one.
            let (stream2, _) = listener.accept().unwrap();
            let (_conn2, _) = handshake(stream2);
        });

        let mut mgr = FulcrumWaylandManager::new(sock.clone());
        mgr.try_connect(Duration::from_secs(1));
        assert!(!mgr.revoke_thread_shares("t-1", Duration::from_millis(40)));
        assert!(
            mgr.is_connected(),
            "after fail-closed drop, manager should immediately establish a fresh connection"
        );
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock);
    }

    #[test]
    fn thread_ops_roundtrip_input_and_descriptor_clipboard_png() {
        use fulcrum_wire::protocol::wayland::{wl_callback, wl_display, wl_registry};
        use rustix::pipe::pipe;
        use std::{io::Write, os::unix::net::UnixListener};

        let sock = std::path::PathBuf::from(format!("/tmp/lever-wl-thread-ops-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let valid_png = encode_rgba_png_with(&[255, 0, 0, 255], 1, 1, png::Compression::Fast).unwrap();
        let png_for_server = valid_png.clone();

        let server = std::thread::spawn(move || {
            for turn in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut conn = fulcrum_wire::Connection::new(stream).unwrap();
                let mut reg_id = 0u32;
                let mut ops_id = 0u32;
                while let Some(msg) = wl_next(&mut conn, Duration::from_secs(2)) {
                    let mut r = ArgReader::new(&msg.body, conn.fds());
                    if msg.header.object == 1 {
                        match wl_display::Request::decode(msg.header.opcode, &mut r).unwrap() {
                            wl_display::Request::GetRegistry { registry } => {
                                reg_id = registry.0;
                                wl_send(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 1,
                                        interface: crowbar_agent_ops_v1::NAME.into(),
                                        version: 1,
                                    },
                                );
                            }
                            wl_display::Request::Sync { callback } => {
                                wl_send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                            }
                        }
                    } else if msg.header.object == reg_id {
                        let wl_registry::Request::Bind { id, .. } =
                            wl_registry::Request::decode(msg.header.opcode, &mut r).unwrap();
                        ops_id = id.id;
                    } else if msg.header.object == ops_id {
                        match crowbar_agent_ops_v1::Request::decode(msg.header.opcode, &mut r).unwrap() {
                            crowbar_agent_ops_v1::Request::Click { id, .. } => {
                                assert_eq!(turn, 0);
                                wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Done { drawn: 1 });
                                break;
                            }
                            crowbar_agent_ops_v1::Request::ReadClipboard { id, .. } => {
                                assert_eq!(turn, 1);
                                let (read_fd, write_fd) = pipe().unwrap();
                                wl_send(
                                    &mut conn,
                                    id.0,
                                    crowbar_agent_clipboard_read_v1::Event::Clipboard {
                                        mime_type: PNG_MIME.into(),
                                        fd: read_fd,
                                    },
                                );
                                wl_send(&mut conn, id.0, crowbar_agent_clipboard_read_v1::Event::Done);
                                let mut f = std::fs::File::from(write_fd);
                                f.write_all(&png_for_server).unwrap();
                                break;
                            }
                            other => panic!("unexpected op {other:?}"),
                        }
                    }
                }
            }
        });

        let done = send_input_op_on_socket(
            &sock,
            &ThreadInputOp::Click {
                window_id: "0x1",
                x: 10,
                y: 20,
                button: "left",
                count: 1,
                wait_ms: 0,
            },
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(done.drawn);

        let clip = read_clipboard_on_socket(&sock, false, None, None, Duration::from_secs(2)).unwrap();
        match clip.clipboard {
            ClipboardPayload::Image {
                mime,
                data_base64,
                bytes,
            } => {
                assert_eq!(mime, "image/png");
                assert_eq!(bytes, valid_png.len());
                assert_eq!(crate::fulcrum::decode_base64(&data_base64).unwrap(), valid_png);
            }
            other => panic!("expected image payload, got {other:?}"),
        }

        server.join().unwrap();
        let _ = std::fs::remove_file(&sock);
    }
}
