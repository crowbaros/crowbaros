//! `crowbar_agent_ops_v1` input operations and pending draw-wait state machine.

use super::{connect_thread_ops, map_wire_send_error};
use crate::{
    fulcrum::{FulcrumError, InputDonePayload},
    wayland::{DISPLAY_ID, RawWayland, WireError},
};
use fulcrum_wire::{
    ArgReader, NewId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_op_v1, crowbar_agent_ops_v1},
        wayland::wl_display,
    },
};
use std::{
    os::fd::RawFd,
    path::Path,
    time::{Duration, Instant},
};

/// One Agent input operation to send on a thread's `crowbar_agent_ops_v1`.
#[derive(Debug, Clone)]
pub enum ThreadInputOp<'a> {
    Tree {
        window_id: &'a str,
        revision: &'a str,
        command: &'a str,
        node: u32,
        action: u32,
        wait_ms: u32,
    },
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

const PERSON_ONLY: &str = "Only the person can use this app's windows, because the app keeps their secrets. No share or YOLO mode changes that. Tell the person what the window asks and leave it to them.";

fn map_op_refusal(reason: u32, message: String) -> FulcrumError {
    use crowbar_agent_op_v1::reason as r;
    match reason {
        r::LOCKED => FulcrumError::Locked,
        r::NOT_SHARED => FulcrumError::NotShared,
        r::PERSON_ONLY => FulcrumError::PersonOnly(PERSON_ONLY.to_string()),
        r::NOT_FOUND => FulcrumError::NotFound(message),
        r::NOT_VISIBLE => FulcrumError::NotVisible(message),
        r::IN_USE => FulcrumError::InUse(message),
        r::STEPPED_IN => FulcrumError::SteppedIn(message),
        r::STOPPED => FulcrumError::Stopped(message),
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
    send_input_op_with_pump(socket_path, op, timeout, || {})
}

/// Sends an input operation while serving the tree bridge between polls.
pub fn send_input_op_with_pump(
    socket_path: &Path,
    op: &ThreadInputOp<'_>,
    timeout: Duration,
    mut pump: impl FnMut(),
) -> Result<InputDonePayload, FulcrumError> {
    let deadline = Instant::now() + timeout;
    let (mut raw, ops_id) = connect_thread_ops(socket_path, deadline)?;
    let op_id = raw.alloc_id();
    let tree = matches!(op, ThreadInputOp::Tree { .. });
    if tree
        && !raw
            .globals()
            .iter()
            .any(|g| g.interface == crowbar_agent_ops_v1::NAME && g.version >= 5)
    {
        return Err(FulcrumError::Unavailable(
            "Fulcrum does not support acting on a window's tree.".into(),
        ));
    }
    let send_res = match op {
        ThreadInputOp::Tree {
            window_id,
            revision,
            command,
            node,
            action,
            wait_ms,
        } => raw.send(
            ops_id,
            crowbar_agent_ops_v1::Request::ActOnTree {
                id: NewId(op_id),
                window_id: (*window_id).to_owned(),
                revision: (*revision).to_owned(),
                command: (*command).to_owned(),
                node: *node,
                action: *action,
                wait_ms: *wait_ms,
            },
            deadline,
        ),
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
        let until = if tree {
            (Instant::now() + Duration::from_millis(20)).min(deadline)
        } else {
            deadline
        };
        let Some(msg) = raw
            .next_event(until)
            .map_err(|e| FulcrumError::Unavailable(e.to_string()))?
        else {
            if tree && Instant::now() < deadline {
                pump();
                continue;
            }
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
pub(crate) struct PendingDrawWait {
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
    pub(crate) fn start(
        socket_path: &Path,
        window_id: &str,
        wait_ms: u32,
        timeout: Duration,
    ) -> Result<Self, FulcrumError> {
        let deadline = Instant::now() + timeout;
        let state = Self::try_connect_state(socket_path, window_id, wait_ms, deadline)?;
        Ok(Self { state, deadline })
    }

    pub(crate) fn raw_fd(&self) -> Option<RawFd> {
        match &self.state {
            DrawWaitState::Connecting { .. } => None,
            DrawWaitState::DiscoveringOps { raw, .. } | DrawWaitState::WaitingOp { raw, .. } => Some(raw.raw_fd()),
        }
    }

    pub(crate) fn remaining(&self) -> Duration {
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
    pub(crate) fn poll_briefly(&mut self, wait: Duration) -> Option<Result<InputDonePayload, FulcrumError>> {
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
            if !matches!(crate::sys::poll(&mut pfd, ms), Ok(n) if n > 0) {
                return self.try_finish();
            }
        }
    }

    /// Non-blockingly retries connection (if accept queue was full), drains
    /// available events, advances the registry handshake into
    /// `crowbar_agent_ops_v1.wait`, and returns the op result once Fulcrum
    /// replies, closes the connection, or `deadline` elapses.
    pub(crate) fn try_finish(&mut self) -> Option<Result<InputDonePayload, FulcrumError>> {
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
    pub(crate) fn cancel(&mut self) {
        if let DrawWaitState::WaitingOp { raw, op_id } = &mut self.state {
            let _ = raw.send(
                *op_id,
                crowbar_agent_op_v1::Request::Destroy,
                Instant::now() + Duration::from_millis(20),
            );
        }
    }
}
