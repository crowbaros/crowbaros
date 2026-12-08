//! Wayland Agent driver for `lab/void/compositor_check.py`.
//!
//! Connects to Fulcrum's `--agent-wayland-socket` as a persistent manager
//! client, binds `crowbar_agent_manager_v1` and `crowbar_agent_context_v1`,
//! opens per-thread sockets on demand, and serves simple line commands on a
//! local control socket so the guest check can drive `crowbar_agent_v1` ops
//! while QEMU injects real human input.

use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    fs::Permissions,
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    time::{Duration, Instant},
};

use fulcrum_wire::{
    ArgReader, ArgWriter, Connection, DynamicNewId, Encode, Incoming, NewId,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_op_v1, crowbar_agent_ops_v1,
            crowbar_thread_socket_v1,
        },
        wayland::{wl_callback, wl_display, wl_registry},
    },
};
use rustix::event::{PollFd, PollFlags, poll};

use crate::Error;

const OP_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug)]
struct DisplayRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, Debug)]
struct WindowRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

struct WireClient {
    conn: Connection,
    next_id: u32,
}

type GlobalMap = HashMap<String, (u32, u32)>;

impl WireClient {
    fn connect(path: &Path) -> Result<Self, Error> {
        let stream = UnixStream::connect(path)?;
        let conn = Connection::new(stream)?;
        Ok(Self { conn, next_id: 2 })
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn send<E: Encode>(&mut self, object: u32, request: E) -> Result<(), Error> {
        let mut writer = ArgWriter::default();
        let opcode = request.opcode();
        request.encode(&mut writer);
        let (bytes, fds) = writer.finish(object, opcode)?;
        self.conn.queue(bytes, fds)?;
        self.flush()?;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Error> {
        let deadline = Instant::now() + OP_TIMEOUT;
        while !self.conn.flush()? {
            if Instant::now() >= deadline {
                return Err("timed out flushing Wayland socket".into());
            }
            let mut pfd = [PollFd::new(self.conn.stream(), PollFlags::OUT)];
            let _ = poll(
                &mut pfd,
                Some(&rustix::event::Timespec {
                    tv_sec: 0,
                    tv_nsec: 10_000_000,
                }),
            );
        }
        Ok(())
    }

    fn next_message(&mut self, deadline: Instant) -> Result<Incoming, Error> {
        loop {
            if let Some(msg) = self.conn.next_message()? {
                return Ok(msg);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err("timed out waiting for Wayland event".into());
            }
            if self.conn.fill()? > 0 {
                continue;
            }
            let remaining = deadline.saturating_duration_since(now).min(Duration::from_millis(50));
            let ts = rustix::event::Timespec {
                tv_sec: remaining.as_secs() as i64,
                tv_nsec: remaining.subsec_nanos() as i64,
            };
            let mut pfd = [PollFd::new(self.conn.stream(), PollFlags::IN)];
            let _ = poll(&mut pfd, Some(&ts));
        }
    }

    fn discover_globals(&mut self) -> Result<(u32, GlobalMap), Error> {
        let registry = self.alloc_id();
        self.send(
            1,
            wl_display::Request::GetRegistry {
                registry: NewId(registry),
            },
        )?;
        let sync = self.alloc_id();
        self.send(1, wl_display::Request::Sync { callback: NewId(sync) })?;
        let mut globals = HashMap::new();
        let deadline = Instant::now() + OP_TIMEOUT;
        loop {
            let msg = self.next_message(deadline)?;
            let mut reader = ArgReader::new(&msg.body, self.conn.fds());
            if msg.header.object == 1 {
                if let wl_display::Event::Error {
                    object_id,
                    code,
                    message,
                } = wl_display::Event::decode(msg.header.opcode, &mut reader)?
                {
                    return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
                }
            } else if msg.header.object == registry {
                if let wl_registry::Event::Global {
                    name,
                    interface,
                    version,
                } = wl_registry::Event::decode(msg.header.opcode, &mut reader)?
                {
                    globals.insert(interface, (name, version));
                }
            } else if msg.header.object == sync {
                let _ = wl_callback::Event::decode(msg.header.opcode, &mut reader)?;
                break;
            }
        }
        Ok((registry, globals))
    }

    fn bind(&mut self, registry: u32, name: u32, interface: &str, version: u32) -> Result<u32, Error> {
        let id = self.alloc_id();
        self.send(
            registry,
            wl_registry::Request::Bind {
                name,
                id: DynamicNewId {
                    interface: interface.to_string(),
                    version,
                    id,
                },
            },
        )?;
        Ok(id)
    }
}

struct ManagerClient {
    wire: WireClient,
    manager_id: u32,
    context_id: u32,
    displays: BTreeMap<String, DisplayRect>,
    windows: BTreeMap<String, WindowRect>,
}

impl ManagerClient {
    fn connect(socket_path: &Path) -> Result<Self, Error> {
        let mut wire = WireClient::connect(socket_path)?;
        let (registry, globals) = wire.discover_globals()?;

        let (mgr_name, mgr_ver) = globals
            .get(crowbar_agent_manager_v1::NAME)
            .copied()
            .ok_or("crowbar_agent_manager_v1 not offered")?;
        let (ctx_name, ctx_ver) = globals
            .get(crowbar_agent_context_v1::NAME)
            .copied()
            .ok_or("crowbar_agent_context_v1 not offered")?;

        let manager_id = wire.bind(
            registry,
            mgr_name,
            crowbar_agent_manager_v1::NAME,
            mgr_ver.min(crowbar_agent_manager_v1::VERSION),
        )?;
        let context_id = wire.bind(
            registry,
            ctx_name,
            crowbar_agent_context_v1::NAME,
            ctx_ver.min(crowbar_agent_context_v1::VERSION),
        )?;

        let mut this = Self {
            wire,
            manager_id,
            context_id,
            displays: BTreeMap::new(),
            windows: BTreeMap::new(),
        };
        this.wait_context_done()?;
        Ok(this)
    }

    fn apply_context_event(&mut self, ev: crowbar_agent_context_v1::Event) -> bool {
        match ev {
            crowbar_agent_context_v1::Event::State { .. } => false,
            crowbar_agent_context_v1::Event::Display {
                name,
                width,
                height,
                x,
                y,
                ..
            } => {
                self.displays.insert(name, DisplayRect { x, y, width, height });
                false
            }
            crowbar_agent_context_v1::Event::DisplayRemoved { name } => {
                self.displays.remove(&name);
                false
            }
            crowbar_agent_context_v1::Event::Window {
                id,
                x,
                y,
                width,
                height,
                ..
            } => {
                self.windows.insert(id, WindowRect { x, y, width, height });
                false
            }
            crowbar_agent_context_v1::Event::WindowClosed { id } => {
                self.windows.remove(&id);
                false
            }
            crowbar_agent_context_v1::Event::Done => true,
        }
    }

    fn wait_context_done(&mut self) -> Result<(), Error> {
        let deadline = Instant::now() + OP_TIMEOUT;
        loop {
            let msg = self.wire.next_message(deadline)?;
            let mut reader = ArgReader::new(&msg.body, self.wire.conn.fds());
            if msg.header.object == 1 {
                if let wl_display::Event::Error {
                    object_id,
                    code,
                    message,
                } = wl_display::Event::decode(msg.header.opcode, &mut reader)?
                {
                    return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
                }
            } else if msg.header.object == self.context_id {
                let ev = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader)?;
                if self.apply_context_event(ev) {
                    return Ok(());
                }
            }
        }
    }

    fn drain_pending(&mut self) -> Result<(), Error> {
        let _ = self.wire.conn.fill()?;
        while let Some(msg) = self.wire.conn.next_message()? {
            let mut reader = ArgReader::new(&msg.body, self.wire.conn.fds());
            if msg.header.object == self.context_id {
                let ev = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader)?;
                let _ = self.apply_context_event(ev);
            }
        }
        Ok(())
    }

    fn refresh_snapshot_json(&mut self) -> Result<String, Error> {
        self.drain_pending()?;
        self.wire
            .send(self.context_id, crowbar_agent_context_v1::Request::Refresh)?;
        let sync = self.wire.alloc_id();
        self.wire.send(1, wl_display::Request::Sync { callback: NewId(sync) })?;
        let deadline = Instant::now() + OP_TIMEOUT;
        loop {
            let msg = self.wire.next_message(deadline)?;
            let mut reader = ArgReader::new(&msg.body, self.wire.conn.fds());
            if msg.header.object == 1 {
                if let wl_display::Event::Error {
                    object_id,
                    code,
                    message,
                } = wl_display::Event::decode(msg.header.opcode, &mut reader)?
                {
                    return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
                }
            } else if msg.header.object == self.context_id {
                let ev = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader)?;
                let _ = self.apply_context_event(ev);
            } else if msg.header.object == sync {
                let _ = wl_callback::Event::decode(msg.header.opcode, &mut reader)?;
                break;
            }
        }
        let mut out = String::from("{\"displays\":[");
        for (i, d) in self.displays.values().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                "{{\"x\":{},\"y\":{},\"width\":{},\"height\":{}}}",
                d.x, d.y, d.width, d.height
            ));
        }
        out.push_str("],\"windows\":[");
        for (i, (id, w)) in self.windows.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                "{{\"id\":\"{}\",\"rect\":{{\"x\":{},\"y\":{},\"width\":{},\"height\":{}}}}}",
                escape_json(id),
                w.x,
                w.y,
                w.width,
                w.height
            ));
        }
        out.push_str("]}");
        Ok(out)
    }

    fn create_thread_socket(&mut self, thread: &str) -> Result<String, Error> {
        self.drain_pending()?;
        let sock_obj = self.wire.alloc_id();
        self.wire.send(
            self.manager_id,
            crowbar_agent_manager_v1::Request::CreateThreadSocket {
                id: NewId(sock_obj),
                thread_id: thread.to_string(),
            },
        )?;
        let deadline = Instant::now() + OP_TIMEOUT;
        loop {
            let msg = self.wire.next_message(deadline)?;
            let mut reader = ArgReader::new(&msg.body, self.wire.conn.fds());
            if msg.header.object == 1 {
                if let wl_display::Event::Error {
                    object_id,
                    code,
                    message,
                } = wl_display::Event::decode(msg.header.opcode, &mut reader)?
                {
                    return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
                }
            } else if msg.header.object == self.context_id {
                let ev = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader)?;
                let _ = self.apply_context_event(ev);
            } else if msg.header.object == sock_obj {
                match crowbar_thread_socket_v1::Event::decode(msg.header.opcode, &mut reader)? {
                    crowbar_thread_socket_v1::Event::Ready { path } => return Ok(path),
                    crowbar_thread_socket_v1::Event::Failed { reason } => {
                        return Err(format!("create_thread_socket failed: {reason}").into());
                    }
                    crowbar_thread_socket_v1::Event::Closed => {
                        return Err("thread socket closed before ready".into());
                    }
                }
            }
        }
    }
}

struct ThreadOpsClient {
    wire: WireClient,
    ops_id: u32,
}

impl ThreadOpsClient {
    fn connect(socket_path: &Path) -> Result<Self, Error> {
        let mut wire = WireClient::connect(socket_path)?;
        let (registry, globals) = wire.discover_globals()?;
        let (ops_name, ops_ver) = globals
            .get(crowbar_agent_ops_v1::NAME)
            .copied()
            .ok_or("crowbar_agent_ops_v1 not offered on thread socket")?;
        let ops_id = wire.bind(
            registry,
            ops_name,
            crowbar_agent_ops_v1::NAME,
            ops_ver.min(crowbar_agent_ops_v1::VERSION),
        )?;
        Ok(Self { wire, ops_id })
    }

    fn run_op(&mut self, op_id: u32, request: crowbar_agent_ops_v1::Request) -> Result<String, Error> {
        self.wire.send(self.ops_id, request)?;
        let deadline = Instant::now() + OP_TIMEOUT;
        let reply = loop {
            let msg = self.wire.next_message(deadline)?;
            let mut reader = ArgReader::new(&msg.body, self.wire.conn.fds());
            if msg.header.object == 1 {
                if let wl_display::Event::Error {
                    object_id,
                    code,
                    message,
                } = wl_display::Event::decode(msg.header.opcode, &mut reader)?
                {
                    return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
                }
            } else if msg.header.object == op_id {
                match crowbar_agent_op_v1::Event::decode(msg.header.opcode, &mut reader)? {
                    crowbar_agent_op_v1::Event::Done { drawn } => {
                        break format!(
                            "{{\"reply\":\"input_done\",\"drawn\":{}}}",
                            if drawn != 0 { "true" } else { "false" }
                        );
                    }
                    crowbar_agent_op_v1::Event::Refused { reason, message } => {
                        break format!(
                            "{{\"reply\":\"error\",\"code\":\"{}\",\"message\":\"{}\"}}",
                            reason_code(reason),
                            escape_json(&message)
                        );
                    }
                }
            }
        };
        let _ = self.wire.send(op_id, crowbar_agent_op_v1::Request::Destroy);
        Ok(reply)
    }
}

fn reason_code(reason: u32) -> &'static str {
    match reason {
        crowbar_agent_op_v1::reason::NOT_SHARED => "not_shared",
        crowbar_agent_op_v1::reason::STEPPED_IN => "stepped_in",
        crowbar_agent_op_v1::reason::IN_USE => "in_use",
        crowbar_agent_op_v1::reason::LOCKED => "locked",
        crowbar_agent_op_v1::reason::STOPPED => "stopped",
        crowbar_agent_op_v1::reason::NOT_FOUND => "not_found",
        crowbar_agent_op_v1::reason::NOT_VISIBLE => "not_visible",
        crowbar_agent_op_v1::reason::INVALID_REQUEST => "invalid_request",
        crowbar_agent_op_v1::reason::UNAVAILABLE => "unavailable",
        crowbar_agent_op_v1::reason::BUSY => "busy",
        _ => "unknown",
    }
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn run(agent_wayland_socket: &Path, ctl_socket: &Path) -> Result<(), Error> {
    let mut manager = ManagerClient::connect(agent_wayland_socket)?;
    let mut threads: HashMap<String, ThreadOpsClient> = HashMap::new();
    let mut thread_paths: HashMap<String, String> = HashMap::new();

    if ctl_socket.exists() {
        let _ = std::fs::remove_file(ctl_socket);
    }
    let listener = UnixListener::bind(ctl_socket)?;
    std::fs::set_permissions(ctl_socket, Permissions::from_mode(0o600))?;

    println!("driver ready");
    std::io::stdout().flush()?;

    for accepted in listener.incoming() {
        let mut stream = accepted?;
        let mut line = String::new();
        {
            let mut reader = BufReader::new(&stream);
            reader.read_line(&mut line)?;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            continue;
        }
        if line == "QUIT" {
            let _ = writeln!(stream, "{{\"reply\":\"bye\"}}");
            break;
        }

        let response = handle_command(line, &mut manager, &mut threads, &mut thread_paths).unwrap_or_else(|err| {
            format!(
                "{{\"reply\":\"error\",\"code\":\"driver_error\",\"message\":\"{}\"}}",
                escape_json(&err.to_string())
            )
        });
        let _ = writeln!(stream, "{response}");
        let _ = stream.flush();
    }

    let _ = std::fs::remove_file(ctl_socket);
    Ok(())
}

fn ensure_thread<'a>(
    manager: &mut ManagerClient,
    threads: &'a mut HashMap<String, ThreadOpsClient>,
    thread_paths: &mut HashMap<String, String>,
    thread: &str,
) -> Result<&'a mut ThreadOpsClient, Error> {
    match threads.entry(thread.to_string()) {
        Entry::Occupied(entry) => Ok(entry.into_mut()),
        Entry::Vacant(entry) => {
            let path = manager.create_thread_socket(thread)?;
            let client = ThreadOpsClient::connect(Path::new(&path))?;
            thread_paths.insert(thread.to_string(), path);
            Ok(entry.insert(client))
        }
    }
}

fn handle_command(
    line: &str,
    manager: &mut ManagerClient,
    threads: &mut HashMap<String, ThreadOpsClient>,
    thread_paths: &mut HashMap<String, String>,
) -> Result<String, Error> {
    if line == "snapshot" {
        return manager.refresh_snapshot_json();
    }
    let mut parts = line.splitn(2, ' ');
    let op = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("");
    match op {
        "thread_socket" => {
            let thread = rest.trim();
            if thread.is_empty() {
                return Err("usage: thread_socket <thread>".into());
            }
            let _ = ensure_thread(manager, threads, thread_paths, thread)?;
            let path = thread_paths.get(thread).ok_or("thread socket path missing")?;
            Ok(format!(
                "{{\"reply\":\"thread_socket\",\"thread\":\"{}\",\"path\":\"{}\"}}",
                escape_json(thread),
                escape_json(path)
            ))
        }
        "input_click" => {
            let args: Vec<&str> = rest.split_whitespace().collect();
            if args.len() != 5 {
                return Err("usage: input_click <thread> <window_id> <x> <y> <wait_ms>".into());
            }
            let client = ensure_thread(manager, threads, thread_paths, args[0])?;
            let op_id = client.wire.alloc_id();
            client.run_op(
                op_id,
                crowbar_agent_ops_v1::Request::Click {
                    id: NewId(op_id),
                    window_id: args[1].to_string(),
                    x: args[2].parse()?,
                    y: args[3].parse()?,
                    button: crowbar_agent_ops_v1::button::LEFT,
                    count: 1,
                    wait_ms: args[4].parse()?,
                },
            )
        }
        "input_key" => {
            let args: Vec<&str> = rest.split_whitespace().collect();
            if args.len() != 4 {
                return Err("usage: input_key <thread> <window_id> <key> <wait_ms>".into());
            }
            let client = ensure_thread(manager, threads, thread_paths, args[0])?;
            let op_id = client.wire.alloc_id();
            client.run_op(
                op_id,
                crowbar_agent_ops_v1::Request::Key {
                    id: NewId(op_id),
                    window_id: args[1].to_string(),
                    key: args[2].to_string(),
                    wait_ms: args[3].parse()?,
                },
            )
        }
        "input_text" => {
            let args: Vec<&str> = rest.splitn(4, ' ').collect();
            if args.len() != 4 {
                return Err("usage: input_text <thread> <window_id> <wait_ms> <text>".into());
            }
            let client = ensure_thread(manager, threads, thread_paths, args[0])?;
            let op_id = client.wire.alloc_id();
            client.run_op(
                op_id,
                crowbar_agent_ops_v1::Request::Text {
                    id: NewId(op_id),
                    window_id: args[1].to_string(),
                    text: args[3].to_string(),
                    wait_ms: args[2].parse()?,
                },
            )
        }
        _ => Err(format!("unknown command: {op}").into()),
    }
}
