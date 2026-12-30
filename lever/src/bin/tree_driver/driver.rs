//! `crowbar-tree-driver`: Lever's tree bridge alone, for the lab's
//! compositor check (#530), as `crowbar-probe agent-driver` stands in for the
//! rest of Lever there.
//!
//! It holds Lever's connection to Fulcrum, with the bridge reading the
//! person's accessibility bus, and reads a window's tree on a thread's socket
//! when asked, as the tree tool does. It answers one JSON line for each line
//! a client sends to its socket:
//!
//! - `context`: gives Fulcrum's desktop context, each window with its place.
//! - `socket THREAD`: makes the thread's Wayland socket, and gives its path.
//! - `read THREAD WINDOW`: reads the window's tree on that socket.
//!
//! Fulcrum takes one connection of Lever's at a time, so it runs only where
//! Lever's service does not.

use std::{
    collections::HashSet,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crowbar_lever::{
    agent_ops::{ThreadInputOp, send_input_op_on_socket, send_input_op_with_pump},
    fulcrum::FulcrumError,
    tree::{
        bridge::Bus,
        dbus,
        read::{TreeRead, TreeSnapshot},
        vocab,
        worker::{BridgeHandle, Command},
    },
    wayland::{FulcrumWaylandManager, TreeBridgeEvent},
};

const STEP: Duration = Duration::from_millis(20);
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

struct Driver {
    manager: FulcrumWaylandManager,
    bridge: BridgeHandle,
    watched: HashSet<String>,
}

impl Driver {
    fn pump(&mut self) {
        self.manager.drain_events();
        for event in self.manager.take_tree_events() {
            if let TreeBridgeEvent::Watch(watch) = &event {
                self.watched.insert(watch.window_id.clone());
            }
            self.bridge.send(event.into());
        }
        for output in self.bridge.drain() {
            if let Err(error) = self.manager.send_tree_output(&output, Duration::from_millis(500)) {
                eprintln!("crowbar-tree-driver: {error}");
                if let Some(window_id) = output.window_id() {
                    self.bridge.send(Command::Resync {
                        window_id: window_id.to_string(),
                        now: output.is_change(),
                    });
                }
            }
        }
    }

    fn read(&mut self, socket: &Path, window: &str) -> Result<TreeSnapshot, FulcrumError> {
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut read = TreeRead::start(socket, window, deadline)?;
        loop {
            if let Some(tree) = read.poll((Instant::now() + STEP).min(deadline))? {
                return Ok(tree);
            }
            self.pump();
            if Instant::now() >= deadline {
                return Err(FulcrumError::Unavailable("timed out".into()));
            }
        }
    }

    fn read_window(&mut self, thread: &str, window: &str, key: Option<&str>) -> Result<Value, FulcrumError> {
        let path = self
            .manager
            .ensure_thread_socket(thread, CONNECT_TIMEOUT)
            .map_err(FulcrumError::Unavailable)?;
        let drawn = if let Some(key) = key {
            let op = ThreadInputOp::Key {
                window_id: window,
                key,
                wait_ms: 2000,
            };
            Some(send_input_op_on_socket(&path, &op, CONNECT_TIMEOUT)?.drawn)
        } else {
            None
        };
        let snapshot = self.read(&path, window)?;
        self.pump();
        let mut result = tree_json(&snapshot);
        result["watched"] = json!(self.watched.contains(window));
        result["drawn"] = json!(drawn);
        Ok(result)
    }

    fn act(&mut self, thread: &str, window_id: &str, revision: &str, choice: &[&str]) -> Result<Value, FulcrumError> {
        let invalid = || FulcrumError::InvalidRequest("Give one command or a node and action.".into());
        let (command, node, action) = match choice {
            [command] => (*command, 0, 0),
            [node, name] => (
                "",
                node.parse().map_err(|_| invalid())?,
                vocab::action_bit(name).ok_or_else(invalid)?,
            ),
            _ => return Err(invalid()),
        };
        let path = self
            .manager
            .ensure_thread_socket(thread, CONNECT_TIMEOUT)
            .map_err(FulcrumError::Unavailable)?;
        let op = ThreadInputOp::Tree {
            window_id,
            revision,
            command,
            node,
            action,
            wait_ms: 2000,
        };
        let done = send_input_op_with_pump(&path, &op, Duration::from_secs(12), || self.pump())?;
        Ok(json!({"ok": true, "drawn": done.drawn}))
    }

    fn answer(&mut self, line: &str) -> Value {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["context"] => match self.manager.fetch_snapshot(CONNECT_TIMEOUT) {
                Some(context) => json!({ "ok": true, "context": context }),
                None => json!({ "ok": false, "error": "no desktop context" }),
            },
            ["socket", thread] => match self.manager.ensure_thread_socket(thread, CONNECT_TIMEOUT) {
                Ok(path) => json!({ "ok": true, "path": path }),
                Err(error) => json!({ "ok": false, "error": error }),
            },
            ["act", thread, window, revision, choice @ ..] => {
                self.act(thread, window, revision, choice).unwrap_or_else(refused)
            }
            ["read", thread, window] => self.read_window(thread, window, None).unwrap_or_else(refused),
            ["key-read", thread, window, key] => self.read_window(thread, window, Some(key)).unwrap_or_else(refused),
            _ => json!({ "ok": false, "error": format!("unknown command: {line}") }),
        }
    }
}

fn refused(error: FulcrumError) -> Value {
    json!({ "ok": false, "reason": reason(&error), "error": format!("{error:?}") })
}

fn reason(error: &FulcrumError) -> &'static str {
    match error {
        FulcrumError::Locked => "locked",
        FulcrumError::NotShared => "not_shared",
        FulcrumError::NotFound(_) => "not_found",
        FulcrumError::InvalidRequest(_) => "invalid_request",
        _ => "unavailable",
    }
}

fn tree_json(tree: &TreeSnapshot) -> Value {
    let nodes: Vec<Value> = tree
        .in_order()
        .into_iter()
        .map(|(depth, n)| {
            json!({
                "id": n.id,
                "parent": n.parent,
                "depth": depth,
                "role": n.role,
                "name": n.name,
                "value": n.value,
                "states": vocab::state_names(n.states),
                "actions": vocab::action_names(n.actions),
                "rect": [n.rect.0, n.rect.1, n.rect.2, n.rect.3],
            })
        })
        .collect();
    json!({ "ok": true, "revision": tree.revision, "focus": tree.focus, "nodes": nodes, "commands": tree.commands })
}

/// Runs the driver until its socket's client sends `quit`, or it is killed.
pub(crate) fn run(manager_socket: PathBuf, listen: &Path) -> Result<(), String> {
    let mut manager = FulcrumWaylandManager::new(manager_socket);
    manager.try_connect(CONNECT_TIMEOUT);
    if manager.raw_fd().is_none() {
        return Err("could not connect to Fulcrum's agent socket".into());
    }
    let bridge = BridgeHandle::start(Some(Box::new(|events| {
        dbus::connect(events).map(|bus| Box::new(bus) as Box<dyn Bus + Send>)
    })))?;
    let mut driver = Driver {
        manager,
        bridge,
        watched: HashSet::new(),
    };
    let _ = std::fs::remove_file(listen);
    let listener = UnixListener::bind(listen).map_err(|e| format!("{}: {e}", listen.display()))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    println!("tree driver ready");
    let _ = std::io::stdout().flush();
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if !serve(&mut driver, stream) {
                    return Ok(());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                driver.pump();
                std::thread::sleep(STEP);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Answers one client's line. Gives false when it asked the driver to quit.
fn serve(driver: &mut Driver, stream: UnixStream) -> bool {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut line = String::new();
    let mut reader = BufReader::new(&stream);
    if reader.read_line(&mut line).is_err() {
        return true;
    }
    let line = line.trim();
    if line == "quit" {
        return false;
    }
    let answer = driver.answer(line);
    let mut out = &stream;
    let _ = writeln!(out, "{answer}");
    true
}
