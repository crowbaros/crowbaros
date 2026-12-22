use super::{
    BRIDGE_SOCKET_TIMEOUT, PROTOCOL_VERSION, TOOL_GENERATE_IMAGE, TOOL_WAIT_THREAD, ToolCallOutcome, ToolEvent,
    call_timeout, list_response, serve_input, tool_response, write_json_line,
};
use crowbar_ipc::frames::{self, DEFAULT_MAX_FRAME, FrameDecoder, FrameError, LARGE_MAX_FRAME};
use crowbar_protocol::lever::{ClientRequest, Reply};
use fulcrum_wire::client::{self, Connect};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

const MAX_PENDING: usize = 16;

fn handshake_error(e: frames::FrameError) -> String {
    match e {
        frames::FrameError::VersionMismatch { .. } => "Lever rejected the tool bridge protocol version.".to_string(),
        frames::FrameError::TooLong { .. } => "Lever sent an oversized handshake frame.".to_string(),
        frames::FrameError::Closed => "Lever closed the tool socket during handshake.".to_string(),
        frames::FrameError::TimedOut => "Timed out during Lever tool bridge handshake.".to_string(),
        other => format!("Lever tool bridge handshake failed: {other}"),
    }
}

fn reply_error(e: FrameError) -> String {
    match e {
        FrameError::TooLong { .. } => "Lever sent an oversized tool frame.".to_string(),
        FrameError::Closed => "Lever closed the tool socket before answering.".to_string(),
        FrameError::Json(err) => format!("Lever sent invalid JSON on tool socket: {err}"),
        other => format!("Failed reading from Lever tool socket: {other}"),
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Call { timeout: Duration, wait: bool, image: bool },
    List,
}

impl Operation {
    fn timeout(self) -> Duration {
        match self {
            Self::Call { timeout, .. } => timeout,
            Self::List => Duration::from_secs(5),
        }
    }

    fn response(self, id: &Value, result: Result<Reply, String>) -> Value {
        if let Self::List = self {
            let tools = match result {
                Ok(Reply::McpTools {
                    tools,
                    restricted: false,
                }) => return list_response(id, &tools),
                Ok(Reply::McpTools {
                    tools,
                    restricted: true,
                }) => tools,
                Ok(_) => {
                    eprintln!("crowbar-mcp: unexpected reply while listing OS actions");
                    Vec::new()
                }
                Err(err) => {
                    eprintln!("crowbar-mcp: could not list OS actions: {err}");
                    Vec::new()
                }
            };
            return serde_json::json!({"jsonrpc":"2.0","id":id,"result":{"tools":tools}});
        }
        let outcome = match result {
            Ok(Reply::McpResult { ok, text, image }) => ToolCallOutcome { ok, text, image },
            Ok(Reply::Error { message, .. }) | Err(message) => error(message),
            Ok(_) => error("Lever returned an unexpected tool response.".into()),
        };
        tool_response(id, outcome, matches!(self, Self::Call { image: true, .. }))
    }
}

enum Step {
    Handshake(Vec<u8>),
    Send { frame: Vec<u8>, sent: usize },
    Reply,
}

struct Pending {
    id: Value,
    socket: UnixStream,
    step: Step,
    decoder: FrameDecoder,
    deadline: Instant,
    operation: Operation,
}

impl Pending {
    fn interest(&self) -> PollFlags {
        match self.step {
            Step::Send { .. } => PollFlags::OUT,
            _ => PollFlags::IN,
        }
    }

    fn advance(&mut self) -> Result<Option<Reply>, String> {
        if Instant::now() >= self.deadline {
            return Err("Timed out waiting for Lever.".into());
        }
        if let Step::Send { frame, sent } = &mut self.step {
            match self.socket.write(&frame[*sent..]) {
                Ok(0) => return Err("Lever closed the tool socket during the call.".into()),
                Ok(n) => *sent += n,
                Err(e) if retry(&e) => return Ok(None),
                Err(e) => return Err(format!("Failed to send tool call to Lever: {e}")),
            }
            if *sent == frame.len() {
                self.step = Step::Reply;
                self.deadline = Instant::now() + self.operation.timeout();
            }
            return Ok(None);
        }
        let mut bytes = [0; 8192];
        let body = match self.socket.read(&mut bytes) {
            Ok(0) => Err(FrameError::Closed),
            Ok(n) => {
                self.decoder.push(&bytes[..n]);
                self.decoder.next_frame().map_err(FrameError::from)
            }
            Err(e) if retry(&e) => return Ok(None),
            Err(e) => Err(FrameError::Io(e)),
        };
        if let Step::Handshake(frame) = &mut self.step {
            let Some(version) = body.map_err(handshake_error)? else {
                return Ok(None);
            };
            if !frames::states_version(&version, PROTOCOL_VERSION as u32) || !self.decoder.is_empty() {
                return Err(handshake_error(FrameError::VersionMismatch {
                    expected: PROTOCOL_VERSION as u32,
                }));
            }
            self.step = Step::Send {
                frame: std::mem::take(frame),
                sent: 0,
            };
            self.decoder = FrameDecoder::new(LARGE_MAX_FRAME);
            return Ok(None);
        }
        let result = match body {
            Ok(Some(data)) => serde_json::from_slice(&data).map_err(FrameError::from),
            Ok(None) => return Ok(None),
            Err(e) => Err(e),
        };
        result.map(Some).map_err(reply_error)
    }
}

fn retry(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}

fn error(text: String) -> ToolCallOutcome {
    ToolCallOutcome {
        ok: false,
        text,
        image: None,
    }
}

fn dispatch(pending: &mut Vec<Pending>, path: &Path, auth: &str, session: &str, event: ToolEvent<'_>) -> Option<Value> {
    let (id, operation, request) = match event {
        ToolEvent::Cancel(id) => {
            pending.retain(|call| &call.id != id);
            return None;
        }
        ToolEvent::List(id) => (id, Operation::List, ClientRequest::McpListTools { auth: auth.into() }),
        ToolEvent::Call {
            id,
            tool,
            arguments,
            meta_session,
        } => (
            id,
            Operation::Call {
                timeout: call_timeout(tool),
                wait: matches!(tool, TOOL_WAIT_THREAD | super::TOOL_TASK_MESSAGES),
                image: tool == TOOL_GENERATE_IMAGE,
            },
            ClientRequest::McpCall {
                auth: auth.into(),
                session: session.into(),
                meta_session: meta_session.map(str::to_owned),
                tool: tool.into(),
                arguments: arguments.clone(),
            },
        ),
    };
    start(pending, path, id, operation, &request)
        .err()
        .map(|err| operation.response(id, Err(err)))
}

fn start(
    pending: &mut Vec<Pending>,
    path: &Path,
    id: &Value,
    operation: Operation,
    request: &ClientRequest,
) -> Result<(), String> {
    if pending.iter().any(|call| &call.id == id) {
        return Err("This request ID is already in use.".into());
    }
    if pending.len() >= MAX_PENDING {
        return Err("Too many tool calls are waiting for Lever.".into());
    }
    let deadline = Instant::now() + BRIDGE_SOCKET_TIMEOUT.min(operation.timeout());
    let mut socket =
        client::connect(path, Connect::NonBlocking).map_err(|e| format!("Could not reach Lever's tool socket: {e}"))?;
    socket
        .write_all(&frames::version_frame(PROTOCOL_VERSION as u32))
        .map_err(|e| handshake_error(e.into()))?;
    let frame = frames::try_encode_frame(request).map_err(|e| format!("Could not encode the tool call: {e}"))?;
    pending.push(Pending {
        id: id.clone(),
        socket,
        decoder: FrameDecoder::new(DEFAULT_MAX_FRAME),
        step: Step::Handshake(frame),
        deadline,
        operation,
    });
    Ok(())
}

pub(super) fn serve(path: &Path, auth: &str, session: &str, meta_key: Option<&str>) -> Result<(), String> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut pending: Vec<Pending> = Vec::new();
    let mut buffer = Vec::new();
    let mut eof = false;
    while !eof || !pending.is_empty() {
        let mut fds = Vec::with_capacity(pending.len() + 1);
        if !eof {
            fds.push(PollFd::new(&input, PollFlags::IN));
        }
        fds.extend(pending.iter().map(|call| PollFd::new(&call.socket, call.interest())));
        let timeout = pending
            .iter()
            .map(|call| call.deadline)
            .min()
            .and_then(|deadline| Timespec::try_from(deadline.saturating_duration_since(Instant::now())).ok());
        match poll(&mut fds, timeout.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(format!("Failed waiting for MCP input: {e}")),
            Ok(_) => {}
        }
        if !eof && !fds[0].revents().is_empty() {
            let chunk = input.fill_buf().map_err(|e| format!("failed to read MCP stdin: {e}"))?;
            let n = chunk.len();
            if buffer.len() + n > LARGE_MAX_FRAME {
                return Err("MCP input exceeds the bridge frame limit.".into());
            }
            let complete = if n == 0 {
                buffer.len()
            } else {
                chunk
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .map_or(0, |pos| buffer.len() + pos + 1)
            };
            buffer.extend_from_slice(chunk);
            input.consume(n);
            if complete > 0 {
                serve_input(&buffer[..complete], &mut output, meta_key, |event| {
                    dispatch(&mut pending, path, auth, session, event)
                })?;
                buffer.drain(..complete);
            }
            if n == 0 {
                eof = true;
                pending.retain(|call| {
                    !matches!(
                        call.operation,
                        Operation::Call { wait: true, .. } | Operation::Call { image: true, .. }
                    )
                });
            }
        }
        let mut i = 0;
        while i < pending.len() {
            if let Some(result) = pending[i].advance().transpose() {
                let call = pending.swap_remove(i);
                write_json_line(&mut output, &call.operation.response(&call.id, result))?;
            } else {
                i += 1;
            }
        }
    }
    Ok(())
}
