// SPDX-License-Identifier: MIT

//! A built `crowbar-lever` with a scripted harness, reached by a paired phone and by a desktop client.

mod attachments;
mod commands;
mod delegation;
mod details;
mod diffs;
mod history;
mod projects;
mod questions;
mod threads;

use super::*;
use crowbar_ipc::frames::{FramedStream, LARGE_MAX_FRAME, VERSION_1};
use crowbar_protocol::{
    lever::{HarnessInstanceConfig, HarnessKind, OPENCODE_INSTANCE_ID, SETTINGS_VERSION},
    remote::{Frame, lever as wire},
};
use host::{
    TIMEOUT,
    client::{Phone, Socket},
};
use rustix::process::{Pid, Signal, getuid, kill_process};
use std::{
    collections::VecDeque,
    env,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn program(name: &str) -> PathBuf {
    let path = env::var_os(name).unwrap_or_else(|| panic!("set {name} to the built program"));
    fs::canonicalize(&path).unwrap_or_else(|error| panic!("{name}: {}: {error}", path.display()))
}

struct Process {
    child: Child,
    log: PathBuf,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = kill_process(Pid::from_child(&self.child), Signal::TERM);
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            eprintln!("{}", fs::read_to_string(&self.log).unwrap_or_default());
        }
    }
}

/// A running Lever and its remote service. Everything it reads or writes is in a temporary folder.
pub(crate) struct RealLever {
    pub(crate) phone: Phone,
    _server: server::Server,
    _process: Process,
    person: PathBuf,
    dir: TempDir,
}

impl RealLever {
    /// Start Lever with the stub harness's script, and pair a phone.
    /// `script` is given the folder that [`Self::dir`] returns, for the files it names.
    /// `CROWBAR_LEVER` and `CROWBAR_STUB_HARNESS` name the two programs.
    /// Lever has no control group here, so a command that the script starts has to end by itself.
    pub(crate) fn start(script: impl FnOnce(&Path) -> Value) -> Self {
        Self::with(HarnessKind::OpenCode, &program("CROWBAR_STUB_HARNESS"), script)
    }

    /// The same with the signed-in Claude Code stub, whose Models have switches.
    /// `crowbar-stub-claude` is built beside `CROWBAR_STUB_HARNESS`.
    pub(crate) fn start_claude(script: impl FnOnce(&Path) -> Value) -> Self {
        let stub = program("CROWBAR_STUB_HARNESS").with_file_name("crowbar-stub-claude");
        Self::with(HarnessKind::ClaudeCode, &stub, |dir| {
            let account = dir.join("account");
            fs::create_dir(&account).unwrap();
            let signed_in = json!({"tokenSource":"oauth","email":"person@example.org","apiProvider":"firstParty"});
            fs::write(account.join("account.json"), signed_in.to_string()).unwrap();
            script(dir)
        })
    }

    fn with(kind: HarnessKind, stub: &Path, script: impl FnOnce(&Path) -> Value) -> Self {
        let lever = program("CROWBAR_LEVER");
        let dir = TempDir::new().unwrap();
        let [home, runtime, sockets] = ["home", "runtime", "sockets"].map(|name| dir.path().join(name));
        for folder in [&home, &runtime, &sockets] {
            fs::create_dir(folder).unwrap();
            fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let [scripted, settings] = ["script.json", "lever.json"].map(|name| dir.path().join(name));
        fs::write(&scripted, script(dir.path()).to_string()).unwrap();
        fs::write(
            &settings,
            json!({"version":SETTINGS_VERSION,"instances":instances(kind, stub, &scripted)}).to_string(),
        )
        .unwrap();
        let (state, person) = (dir.path().join("state"), sockets.join("person"));
        let uid = getuid().as_raw().to_string();
        let mut command = Command::new(lever);
        command
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("CROWBAR_BIN", "")
            .current_dir(&home)
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        for (flag, path) in [
            ("--state", &state),
            ("--settings", &settings),
            ("--surface-socket", &sockets.join("surface")),
            ("--person-socket", &person),
            ("--cgroup-dir", &dir.path().join("no-cgroups")),
        ] {
            command.arg(flag).arg(path);
        }
        command.args(["--shell-uid", &uid, "--person-uid", &uid]);
        let mut process = Process {
            child: command.spawn().unwrap(),
            log: state.join("lever.log"),
        };
        let deadline = Instant::now() + TIMEOUT;
        while connect(&person).is_err() {
            assert!(process.child.try_wait().unwrap().is_none(), "Lever ended as it started");
            assert!(Instant::now() < deadline, "Lever did not open its person socket");
            std::thread::sleep(Duration::from_millis(10));
        }
        let (server, address, [grant]) = host::serve(&dir, person.clone(), [Scopes::PAIRING]);
        let phone = Phone::pair(address, grant);
        phone.subscribe(None).snapshot();
        Self {
            phone,
            _server: server,
            _process: process,
            person,
            dir,
        }
    }

    /// The temporary folder that holds Lever's home and state.
    pub(crate) fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Another client on Lever's person socket.
    pub(crate) fn desktop(&self) -> Desktop {
        Desktop {
            socket: connect(&self.person).unwrap(),
            events: VecDeque::new(),
        }
    }

    /// Start a thread from the phone with the first Model and mode Lever offers it.
    pub(crate) fn send(&self, text: &str) -> String {
        self.send_in(None, text)
    }

    /// Start a thread as [`Self::send`] does, in a project.
    pub(crate) fn send_in(&self, project: Option<&str>, text: &str) -> String {
        let choices = self
            .phone
            .lever(json!({"type":"choices","project":project,"thread":null}));
        let instance = &choices["instances"][0];
        let sent = self.phone.lever(json!({"type":"send","text":text,"target":{
            "type":"new","project":project,"instance":instance["id"],"effort":null,
            "model":instance["models"][0]["id"],"mode":instance["modes"][0]["id"]}}));
        assert_eq!(sent["type"], "sent", "{sent}");
        sent["thread"].as_str().unwrap().to_owned()
    }

    /// Open a stream on the phone and follow it.
    pub(crate) fn watch(&self) -> View {
        let mut socket = self.phone.subscribe(None);
        let (_, snapshot) = socket.snapshot();
        View {
            socket,
            snapshot: serde_json::from_value(snapshot).unwrap(),
        }
    }
}

/// The stub, and Lever's own OpenCode only as something turned off.
fn instances(kind: HarnessKind, stub: &Path, script: &Path) -> Vec<HarnessInstanceConfig> {
    let mut instances = vec![instance(kind, stub, script)];
    if kind != HarnessKind::OpenCode {
        instances.push(HarnessInstanceConfig {
            enabled: false,
            ..instance(HarnessKind::OpenCode, stub, script)
        });
    }
    instances
}

fn instance(kind: HarnessKind, stub: &Path, script: &Path) -> HarnessInstanceConfig {
    let path = |path: &Path| path.to_str().unwrap().to_owned();
    let account = script.with_file_name("account");
    HarnessInstanceConfig {
        id: match kind {
            HarnessKind::OpenCode => OPENCODE_INSTANCE_ID.into(),
            _ => "stub".into(),
        },
        kind,
        name: "Stub".into(),
        accent: String::new(),
        enabled: true,
        program: path(stub),
        config_dir: account.exists().then(|| path(&account)),
        args: vec!["--script".into(), path(script)],
        env: Default::default(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: false,
        models: Default::default(),
        watch_paths: Vec::new(),
    }
}

fn connect(person: &Path) -> std::io::Result<FramedStream> {
    let deadline = Instant::now() + TIMEOUT;
    let mut socket = FramedStream::connect_before(person, LARGE_MAX_FRAME, deadline)?;
    socket.handshake_before(VERSION_1, deadline)?;
    Ok(socket)
}

/// What a phone shows: the snapshot it was given, kept current by its stream.
pub(crate) struct View {
    socket: Socket,
    pub(crate) snapshot: wire::Snapshot,
}

impl View {
    /// Take events until `ready` finds what it looks for.
    pub(crate) fn until<T>(&mut self, ready: impl Fn(&wire::Snapshot) -> Option<T>) -> T {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(found) = ready(&self.snapshot) {
                return found;
            }
            let shown = &self.snapshot;
            assert!(Instant::now() < deadline, "the phone still shows {shown:?}");
            let frame = self.socket.try_read();
            match frame.unwrap_or_else(|error| panic!("{error}, and the phone still shows {shown:?}")) {
                Frame::Event { event, .. } => stream::apply(&mut self.snapshot, &event).unwrap(),
                Frame::Resync { snapshot, .. } => self.snapshot = snapshot,
            }
        }
    }
}

/// A client that speaks Lever's local protocol as the drawer does.
pub(crate) struct Desktop {
    socket: FramedStream,
    events: VecDeque<Value>,
}

impl Desktop {
    /// Send a request and return its reply. Events that come first wait for [`Self::event`].
    pub(crate) fn ask(&mut self, request: &Value) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        self.socket.write_frame_before(request, deadline).unwrap();
        loop {
            let message: Value = self.socket.read_frame_before(deadline).unwrap();
            if message.get("reply").is_some() {
                assert_ne!(message["reply"], "error", "{request}: {message}");
                return message;
            }
            self.events.push_back(message);
        }
    }

    /// The next event that `wanted` accepts. Those before it are dropped.
    pub(crate) fn event(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let event = match self.events.pop_front() {
                Some(event) => event,
                None => self.socket.read_frame_before(deadline).unwrap(),
            };
            if wanted(&event) {
                return event;
            }
        }
    }
}
