//! Shared subprocess and harness helpers for Lever integration tests.

pub(crate) mod fake_fulcrum;
#[expect(
    dead_code,
    reason = "the root helper these tests stand in says yes to every ask; the answers it can also give are for tests/in_process"
)]
#[path = "../../shared/fake_root_helper.rs"]
pub(crate) mod fake_root_helper;
#[path = "../../shared/four_kind_crowbar.rs"]
pub(crate) mod four_kind_crowbar;
#[path = "../../shared/full_socket.rs"]
pub(crate) mod full_socket;
pub(crate) mod mounted;
#[path = "../../shared/sources.rs"]
mod sources;
#[path = "../../shared/temp_dir.rs"]
mod temp_dir;

pub(crate) use temp_dir::TempDir;

use crowbar_lever::settings::{LeverSettings, ReadSettings, builtin_opencode, read_settings_file, write_settings_file};
use crowbar_protocol::lever::HarnessInstanceConfig;
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

pub(crate) const BIN: &str = env!("CARGO_BIN_EXE_crowbar-lever");

pub(crate) fn search_target(lever: &RunningLever) {
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,name) VALUES('p-atlas','Atlas');
         INSERT INTO threads(id,harness_name,mode,project_id,project_state,title,cwd,created_at,updated_at,needs_history,harness_instance)
         VALUES('t-atlas','Fixture','ask-first','p-atlas','chosen','River notes','/atlas',1,1,0,'fixture');
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         VALUES ('t-atlas',1,'Where was the ochre bridge?','We chose the north bank.','done',1,1);",
    ).unwrap();
}

pub(crate) fn allow_search(peer: &mut UnixStream, person: &mut UnixStream, parent: &str) {
    let event = read_until(peer, |v| {
        (v["event"] == "request" && v["state"] == "waiting") || matches!(v["event"].as_str(), Some("failed" | "done"))
    });
    assert_eq!(event["kind"], "list_threads", "{event}");
    let detail = event["detail"].as_str().unwrap();
    for part in ["all projects", "this turn", "harness", "Model", "ochre"] {
        assert!(detail.contains(part), "{detail}");
    }
    assert!(!event.to_string().contains("Atlas"));
    write_frame(
        person,
        &json!({"op":"answer","thread":parent,"request":event["request"],"answer":"once"}),
    )
    .unwrap();
    let answer = read_until(person, |v| v.get("reply").is_some());
    assert_eq!(answer["reply"], "ok", "{answer}");
}

pub(crate) fn link_fixture(dir: &Path, name: &str, script: &str) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite").join(script);
    let program = dir.join(name);
    std::os::unix::fs::symlink(source, &program).unwrap();
    program
}

pub(crate) fn stub_bin() -> &'static str {
    static BUILT: OnceLock<String> = OnceLock::new();
    BUILT.get_or_init(|| built_example("crowbar-stub-harness"))
}

pub(crate) fn stub_claude_bin() -> &'static str {
    static BUILT: OnceLock<String> = OnceLock::new();
    BUILT.get_or_init(|| built_example("crowbar-stub-claude"))
}

const RUN_SUITE: &str = "Run `python3 lever/suite.py <filter>` from the repository root";

pub(crate) fn built_example(name: &str) -> String {
    let built = Path::new(BIN)
        .parent()
        .expect("crowbar-lever lives in target/<profile>")
        .join("examples")
        .join(name);
    let built_at = std::fs::metadata(&built)
        .and_then(|file| file.modified())
        .unwrap_or_else(|err| panic!("{} is missing ({err}). {RUN_SUITE}", built.display()));
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let changed_at = [examples.join(name), examples.join(format!("{name}.rs"))]
        .iter()
        .filter_map(|source| newest_change(source))
        .max()
        .unwrap_or_else(|| panic!("{} holds no source for the example {name}", examples.display()));
    assert!(
        changed_at <= built_at,
        "{} is older than its source under {}. {RUN_SUITE}",
        built.display(),
        examples.display()
    );
    built.to_str().expect("the target directory's path is UTF-8").to_owned()
}

fn newest_change(source: &Path) -> Option<SystemTime> {
    let file = std::fs::metadata(source).ok()?;
    if !file.is_dir() {
        return file.modified().ok();
    }
    std::fs::read_dir(source)
        .ok()?
        .flatten()
        .filter_map(|entry| newest_change(&entry.path()))
        .max()
}

pub(crate) const MAX_FRAME: usize = 24 * 1024 * 1024;
/// The longest frame Lever sends.
pub(crate) const SENT_MAX_FRAME: usize = 4 * 1024 * 1024;

pub(crate) struct Stub {
    instance: HarnessInstanceConfig,
    lever_args: Vec<String>,
}

impl Stub {
    pub(crate) fn new(script: &Path) -> Self {
        let mut stub = Self::opencode(script);
        stub.instance.name = "Stub".into();
        stub
    }

    pub(crate) fn opencode(script: &Path) -> Self {
        Self {
            instance: HarnessInstanceConfig {
                program: stub_bin().into(),
                args: vec!["--script".into(), script.to_str().unwrap().into()],
                ..builtin_opencode()
            },
            lever_args: Vec::new(),
        }
    }

    pub(crate) fn log(mut self, path: &Path) -> Self {
        self.instance
            .args
            .extend(["--log".into(), path.to_str().unwrap().into()]);
        self
    }

    pub(crate) fn capture_env(mut self, path: &Path) -> Self {
        self.instance
            .args
            .extend(["--env-out".into(), path.to_str().unwrap().into()]);
        self
    }

    pub(crate) fn watch(mut self, path: &Path) -> Self {
        self.instance.watch_paths.push(path.to_str().unwrap().into());
        self
    }

    pub(crate) fn env(mut self, name: &str, value: &str) -> Self {
        self.instance.env.insert(name.into(), value.into());
        self
    }

    pub(crate) fn lever_args(mut self, args: &[&str]) -> Self {
        self.lever_args.extend(args.iter().map(|s| (*s).to_string()));
        self
    }

    /// Starts Lever with one of its options at `value`, or as shipped.
    pub(crate) fn lever_wait(mut self, flag: &str, value: Option<&str>) -> Self {
        if let Some(at) = self.lever_args.iter().position(|arg| arg == flag) {
            self.lever_args.drain(at..at + 2);
        }
        match value {
            Some(value) => self.lever_args(&[flag, value]),
            None => self,
        }
    }

    pub(crate) fn start(&self, dir: &Path, uid: u32) -> RunningLever {
        self.start_with_env(dir, uid, &[])
    }

    pub(crate) fn start_with_env(&self, dir: &Path, uid: u32, env: &[(&str, &str)]) -> RunningLever {
        let path = dir.join("lever-settings.json");
        if !path.exists() {
            let mut settings = LeverSettings::default();
            settings.new_thread.mode = Some("ask-first".into());
            write_settings_file(&path, &settings).unwrap();
        }
        RunningLever::configured(dir, uid, uid, Some(self.instance.clone()), &self.lever_args, env)
    }
}

pub(crate) struct RunningLever {
    pub child: Option<Child>,
    pub state: PathBuf,
    pub surface: PathBuf,
    pub person: PathBuf,
}

impl RunningLever {
    pub(crate) fn start(dir: &Path, shell_uid: u32, person_uid: u32) -> Self {
        Self::start_with_extra(dir, shell_uid, person_uid, &[])
    }

    pub(crate) fn start_with_stub(
        dir: &Path,
        uid: u32,
        script: &Path,
        log: Option<&Path>,
        idle_ms: Option<u64>,
    ) -> Self {
        let mut stub = Stub::new(script);
        if let Some(log) = log {
            stub = stub.log(log);
        }
        if let Some(ms) = idle_ms {
            stub = stub.lever_args(&["--idle-timeout-ms", &ms.to_string()]);
        }
        stub.start(dir, uid)
    }

    pub(crate) fn start_with_extra(dir: &Path, shell_uid: u32, person_uid: u32, extra: &[String]) -> Self {
        Self::configured(dir, shell_uid, person_uid, None, extra, &[])
    }

    fn configured(
        dir: &Path,
        shell_uid: u32,
        person_uid: u32,
        instance: Option<HarnessInstanceConfig>,
        args: &[String],
        env: &[(&str, &str)],
    ) -> Self {
        let path = dir.join("lever-settings.json");
        let mut settings = match read_settings_file(&path) {
            ReadSettings::Missing => LeverSettings::default(),
            ReadSettings::Loaded(settings, _) => *settings,
            ReadSettings::Error(error) => panic!("{}: {error}", path.display()),
        };
        settings.instances = instance
            .into_iter()
            .map(|mut instance| {
                if let Some(saved) = settings.instance(&instance.id) {
                    instance.free_hosted_models = saved.free_hosted_models;
                }
                instance
            })
            .collect();
        write_settings_file(&path, &settings).unwrap();
        let mut options = vec!["--settings".into(), path.to_str().unwrap().into()];
        options.extend_from_slice(args);
        Self::start_raw(dir, shell_uid, person_uid, &options, env)
    }

    pub(crate) fn start_raw(
        dir: &Path,
        shell_uid: u32,
        person_uid: u32,
        extra: &[String],
        env: &[(&str, &str)],
    ) -> Self {
        let (mut cmd, state, surface, person) = Self::command(dir, shell_uid, person_uid, extra, env);
        let child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn crowbar-lever");

        let mut running = Self {
            child: Some(child),
            state,
            surface,
            person,
        };
        running.wait_for_sockets();
        running
    }

    /// The command [`Self::start_raw`] runs, with the state directory and the
    /// surface and person socket paths it passes.
    pub(crate) fn command(
        dir: &Path,
        shell_uid: u32,
        person_uid: u32,
        extra: &[String],
        env: &[(&str, &str)],
    ) -> (Command, PathBuf, PathBuf, PathBuf) {
        let state = dir.join("state");
        let surface_dir = dir.join("surface-dir");
        let person_dir = dir.join("person-dir");
        std::fs::create_dir_all(&surface_dir).unwrap();
        let surface = surface_dir.join("surface");
        let person = person_dir.join("person");

        let mut cmd = Command::new(BIN);
        cmd.args([
            "--state",
            state.to_str().unwrap(),
            "--surface-socket",
            surface.to_str().unwrap(),
            "--shell-uid",
            &shell_uid.to_string(),
            "--person-socket",
            person.to_str().unwrap(),
            "--person-uid",
            &person_uid.to_string(),
        ]);
        cmd.args(extra);
        if !extra.iter().any(|arg| arg == "--cgroup-dir") {
            cmd.arg("--cgroup-dir").arg(dir.join("no-cgroups"));
        }
        if !extra.iter().any(|arg| arg == "--start-again-ms") {
            cmd.args(["--start-again-ms", "20"]);
        }
        let home = dir.join("lever-home");
        let runtime = dir.join("lever-runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        cmd.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("CROWBAR_BIN", "");
        for key in [
            "DBUS_SESSION_BUS_ADDRESS",
            "OPENCODE_CONFIG",
            "OPENCODE_CONFIG_DIR",
            "OPENCODE_CONFIG_CONTENT",
            "OPENCODE_DB",
        ] {
            cmd.env_remove(key);
        }
        cmd.envs(env.iter().copied());
        (cmd, state, surface, person)
    }

    pub(crate) fn wait_for_sockets(&mut self) {
        let start_marker = format!("start: process {},", self.pid());
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            let log = self.log_text();
            if let Some(pos) = log.rfind(&start_marker) {
                let tail = &log[pos..];
                if tail.contains(&format!("listening: {},", self.person.display()))
                    && tail.contains(&format!("listening: {},", self.surface.display()))
                {
                    return;
                }
            }
            if let Some(child) = self.child.as_mut()
                && let Some(status) = child.try_wait().unwrap()
            {
                let mut stderr = String::new();
                if let Some(mut s) = child.stderr.take() {
                    let _ = s.read_to_string(&mut stderr);
                }
                panic!("crowbar-lever exited early with {status}: {stderr}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for Lever sockets");
    }

    pub(crate) fn pid(&self) -> u32 {
        self.child.as_ref().unwrap().id()
    }

    pub(crate) fn signal(&self, sig: libc::c_int) {
        let pid = self.pid() as libc::pid_t;
        // SAFETY: sending a signal to our own child process.
        assert_eq!(unsafe { libc::kill(pid, sig) }, 0);
    }

    pub(crate) fn wait(&mut self) -> std::process::ExitStatus {
        self.child.take().unwrap().wait().unwrap()
    }

    pub(crate) fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub(crate) fn database(&self) -> PathBuf {
        crowbar_lever::store::database_in(&self.state)
    }

    pub(crate) fn log_text(&self) -> String {
        std::fs::read_to_string(self.state.join("lever.log")).unwrap_or_default()
    }
}

impl Drop for RunningLever {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

pub(crate) fn my_uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

pub(crate) fn encode_frame(msg: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(msg).unwrap();
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

pub(crate) fn write_frame(stream: &mut UnixStream, msg: &Value) -> io::Result<()> {
    stream.write_all(&encode_frame(msg))
}

pub(crate) fn read_frame(stream: &mut UnixStream) -> io::Result<Value> {
    read_frame_up_to(stream, MAX_FRAME)
}

fn assert_lenient_lists_preserved(raw: &Value, parsed: &crowbar_protocol::lever::ServerMessage) {
    use crowbar_protocol::lever::{Event, Offer, Reply, ServerMessage};

    fn array_len(val: &Value, key: &str) -> usize {
        val.get(key).and_then(Value::as_array).map_or(0, Vec::len)
    }

    fn assert_offer(raw: &Value, offer: &Offer) {
        assert_eq!(offer.models.len(), array_len(raw, "models"), "dropped model in {raw}");
        assert_eq!(offer.modes.len(), array_len(raw, "modes"), "dropped mode in {raw}");
    }

    match parsed {
        ServerMessage::Reply(Reply::List { threads })
        | ServerMessage::Event(Event::Threads { threads, .. } | Event::ThreadChanges { threads, .. }) => {
            assert_eq!(threads.len(), array_len(raw, "threads"), "dropped thread in {raw}");
        }
        ServerMessage::Reply(Reply::Models { offer, .. }) | ServerMessage::Event(Event::Models(offer)) => {
            assert_offer(raw, offer);
        }
        ServerMessage::Reply(Reply::Resumed(resumed)) => {
            let raw_turns = raw
                .get("turns")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            assert_eq!(resumed.turns.len(), raw_turns.len(), "dropped turn in {raw}");
            for (raw_turn, turn) in raw_turns.iter().zip(&resumed.turns) {
                assert_eq!(
                    turn.acts.len(),
                    array_len(raw_turn, "acts"),
                    "dropped act in {raw_turn}"
                );
                assert_eq!(
                    turn.notes.len(),
                    array_len(raw_turn, "notes"),
                    "dropped note in {raw_turn}"
                );
                assert_eq!(
                    turn.steered.len(),
                    array_len(raw_turn, "steered"),
                    "dropped steered in {raw_turn}"
                );
                assert_eq!(
                    turn.queued.len(),
                    array_len(raw_turn, "queued"),
                    "dropped queued in {raw_turn}"
                );
                let raw_reqs = raw_turn
                    .get("requests")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                assert_eq!(turn.requests.len(), raw_reqs.len(), "dropped request in {raw_turn}");
                for (raw_req, req) in raw_reqs.iter().zip(&turn.requests) {
                    assert_eq!(
                        req.answers.len(),
                        array_len(raw_req, "answers"),
                        "dropped answer in {raw_req}"
                    );
                }
                let raw_subs = raw_turn
                    .get("subagents")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                assert_eq!(turn.subagents.len(), raw_subs.len(), "dropped subagent in {raw_turn}");
                for (raw_sub, sub) in raw_subs.iter().zip(&turn.subagents) {
                    assert_eq!(
                        sub.messages.len(),
                        array_len(raw_sub, "messages"),
                        "dropped subagent message in {raw_sub}"
                    );
                    assert_eq!(
                        sub.acts.len(),
                        array_len(raw_sub, "acts"),
                        "dropped subagent act in {raw_sub}"
                    );
                }
            }
        }
        ServerMessage::Event(Event::Request { request, .. }) => {
            assert_eq!(
                request.answers.len(),
                array_len(raw, "answers"),
                "dropped request answer in {raw}"
            );
        }
        ServerMessage::Event(Event::Subagent { subagent, .. }) => {
            assert_eq!(
                subagent.messages.len(),
                array_len(raw, "messages"),
                "dropped subagent event message in {raw}"
            );
            assert_eq!(
                subagent.acts.len(),
                array_len(raw, "acts"),
                "dropped subagent event act in {raw}"
            );
        }
        _ => {}
    }
}

/// Reads one message from Lever, with an event's `seq` taken out, so a
/// test compares what the event says.
pub(crate) fn read_frame_up_to(stream: &mut UnixStream, limit: usize) -> io::Result<Value> {
    let mut value = read_sequenced_up_to(stream, limit)?;
    if let Some(map) = value.as_object_mut()
        && map.contains_key("event")
    {
        let seq = map.remove("seq");
        assert!(
            seq.as_ref().and_then(Value::as_u64).is_some_and(|seq| seq > 0),
            "an event without its seq: {value}"
        );
    }
    Ok(value)
}

/// Reads one message from Lever as it sent it, with the frames of a message
/// sent in parts joined. No message is longer than `limit`, and no frame
/// longer than the 4 MiB Lever sends at most.
pub(crate) fn read_sequenced_up_to(stream: &mut UnixStream, limit: usize) -> io::Result<Value> {
    let mut body = Vec::new();
    loop {
        let mut header = [0u8; 4];
        stream.read_exact(&mut header)?;
        let len = u32::from_be_bytes(header) as usize;
        assert!(
            body.len() + len <= limit,
            "unexpectedly large message: {}",
            body.len() + len
        );
        assert!(len <= SENT_MAX_FRAME, "a frame longer than Lever sends: {len}");
        let start = body.len();
        body.resize(start + len, 0);
        stream.read_exact(&mut body[start..])?;
        if len < 2 || body.get(start) != Some(&crowbar_ipc::frames::PART_MARK) {
            break;
        }
        body.remove(start);
    }
    let value: Value = serde_json::from_slice(&body).unwrap();
    if !crowbar_ipc::frames::states_version(&body, crowbar_ipc::frames::VERSION_1) {
        let parsed = crowbar_protocol::lever::ServerMessage::try_from_value(&value)
            .unwrap_or_else(|err| panic!("Lever emitted frame outside crowbar_protocol::lever: {err}: {value}"));
        assert!(
            !parsed.is_unknown(),
            "Lever emitted unrecognized protocol variant: {value}"
        );
        assert_lenient_lists_preserved(&value, &parsed);
    }
    Ok(value)
}

pub(crate) fn connect(path: &Path) -> UnixStream {
    let stream = UnixStream::connect(path).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    stream.set_write_timeout(Some(Duration::from_secs(30))).unwrap();
    stream
}

pub(crate) fn handshake(path: &Path) -> UnixStream {
    let mut stream = connect(path);
    write_frame(&mut stream, &json!({ "version": 1 })).unwrap();
    let reply = read_frame(&mut stream).unwrap();
    assert_eq!(reply, json!({ "version": 1 }));
    stream
}

/// Sends `request` over and over, reading nothing, until the peer's writes
/// stall, and returns how many bytes went out. A write that takes part of a
/// request is carried on from where it stopped, so what the peer sent is
/// always whole requests and the start of one more.
pub(crate) fn send_until_stalled(peer: &mut UnixStream, request: &[u8]) -> usize {
    peer.set_write_timeout(Some(Duration::from_millis(500))).unwrap();
    let chunk: Vec<u8> = request.iter().copied().cycle().take(request.len() * 2048).collect();
    let mut sent = 0;
    loop {
        match peer.write(&chunk[sent % chunk.len()..]) {
            Ok(n) => sent += n,
            Err(err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return sent,
            Err(err) => panic!("Lever closed a peer that read nothing, after {sent} bytes: {err}"),
        }
        assert!(
            sent < 64 * 1024 * 1024,
            "Lever went on reading a peer that read nothing"
        );
    }
}

pub(crate) fn assert_closed_without_reply(mut stream: UnixStream) {
    let mut buf = [0u8; 64];
    match stream.read(&mut buf) {
        Ok(0) => {}
        Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe) => {}
        other => panic!("expected immediate close with no reply, got {other:?}"),
    }
}

pub(crate) fn write_script(dir: &Path, script: &Value) -> PathBuf {
    let path = dir.join("script.json");
    std::fs::write(&path, serde_json::to_string(script).unwrap()).unwrap();
    path
}

/// Reads frames until one is what is looked for, and returns it.
pub(crate) fn read_until(peer: &mut UnixStream, mut found: impl FnMut(&Value) -> bool) -> Value {
    loop {
        let frame = read_frame(peer).unwrap();
        if found(&frame) {
            return frame;
        }
    }
}

pub(crate) fn steer_ends(peer: &mut UnixStream, thread: &str, text: &str, state: &str) -> Value {
    write_frame(peer, &json!({"op":"send","thread":thread,"text":text})).unwrap();
    let saved = read_until(peer, |frame| frame.get("reply").is_some());
    assert_eq!(saved["reply"], "queued", "{saved}");
    assert!(
        matches!(saved["state"].as_str(), Some("steering" | "confirming")),
        "{saved}"
    );
    let ended = read_until(peer, |frame| {
        frame["queued"] == saved["queued"]
            && (frame["event"] == "steered" || !matches!(frame["state"].as_str(), Some("steering" | "confirming")))
    });
    let came_to = ended["state"].as_str().unwrap_or("steered");
    assert_eq!(came_to, state, "{ended}");
    ended
}

pub(crate) fn steer(peer: &mut UnixStream, thread: &str, text: &str) -> Value {
    steer_ends(peer, thread, text, "steered")
}

/// Sends a message, to a thread or to begin one, and returns the thread and the turn.
pub(crate) fn send(peer: &mut UnixStream, thread: Option<&str>, text: &str) -> (String, u64) {
    write_frame(
        peer,
        &json!({ "op": "send", "thread": thread, "text": text, "cwd": "/tmp" }),
    )
    .unwrap();
    let sent = read_until(peer, |frame| frame.get("reply").is_some());
    assert_eq!(sent["reply"], "sent", "{sent}");
    (
        sent["thread"].as_str().unwrap().to_string(),
        sent["turn"].as_u64().unwrap(),
    )
}

/// Reads a turn's events to its end, and returns them with the end last.
pub(crate) fn turn_events(peer: &mut UnixStream, thread: &str, turn: u64) -> Vec<Value> {
    let mut events = Vec::new();
    loop {
        let frame = read_frame(peer).unwrap();
        if frame["thread"] != thread || frame["turn"] != turn {
            continue;
        }
        let ended = ["done", "stopped", "failed", "interrupted"]
            .iter()
            .any(|end| frame["event"] == *end);
        events.push(frame);
        if ended {
            return events;
        }
    }
}

pub(crate) fn text_of(events: &[Value]) -> String {
    events
        .iter()
        .filter(|event| event["event"] == "text")
        .filter_map(|event| event["text"].as_str())
        .collect()
}

/// A turn whose answer is longer than Lever keeps for a peer that does not
/// read: eight pieces of a mebibyte each.
pub(crate) fn long_answer_turn(message: &str) -> Value {
    let piece = json!({ "kind": "text", "text": "x".repeat(1024 * 1024) });
    json!({ "match": message, "steps": vec![piece; 8] })
}

/// Has a second peer on `socket` watch `thread` and read nothing while
/// `peer` sends `message` to it and reads the turn to its end, then gives
/// every frame the second peer reads, to the end of its connection.
pub(crate) fn watch_without_reading(socket: &Path, peer: &mut UnixStream, thread: &str, message: &str) -> Vec<Value> {
    let mut watcher = handshake(socket);
    assert_eq!(resume(&mut watcher, thread)["reply"], "resumed");
    let (_, turn) = send(peer, Some(thread), message);
    let ended = turn_events(peer, thread, turn);
    assert_eq!(ended.last().unwrap()["event"], "done");
    let mut frames = Vec::new();
    loop {
        match read_frame(&mut watcher) {
            Ok(frame) => frames.push(frame),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return frames,
            Err(error) => panic!("the watcher's connection ended with {error}"),
        }
    }
}

pub(crate) fn resume(peer: &mut UnixStream, thread: &str) -> Value {
    write_frame(peer, &json!({ "op": "resume", "thread": thread })).unwrap();
    read_until(peer, |frame| frame.get("reply").is_some())
}

pub(crate) const SIDE_INSTRUCTIONS: &str = "Name the day first.";

pub(crate) fn check_side_access(lever: &RunningLever, peer: &mut UnixStream, instance: &str, model: &str, mode: &str) {
    std::fs::create_dir_all(lever.state.with_file_name("lever-home")).unwrap();
    let path = "global/instructions/side.md";
    let saved = ask_lever(
        peer,
        json!({"op":"agent-home","action":"edit","path":path,"text":SIDE_INSTRUCTIONS}),
    );
    assert_eq!(saved["result"], "saved", "{saved}");
    let sent = ask_lever(
        peer,
        json!({"op":"send","instance":instance,"mode":mode,"cwd":"/tmp","model":model,"effort":"high","text":"Check dates"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    let events = turn_events(peer, parent, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let before = resume(peer, parent);
    assert_eq!(before["mode"], mode);
    let mut drawer = handshake(&lever.surface);
    let side = ask_lever(
        &mut drawer,
        json!({"op":"ask-side","source":{
        "thread":parent,"instance":instance,"cwd":"/tmp","model":model,"effort":"high","project":null},
        "draft_key":format!("{:032x}", 1),"text":"Which day?"}),
    );
    assert_eq!(side["reply"], "sent", "{side}");
    let child = side["thread"].as_str().unwrap();
    let events = turn_events(&mut drawer, child, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let saved = resume(&mut drawer, child);
    assert_eq!(saved["side"]["thread"], parent);
    let seen = ask_lever(peer, json!({"op":"guidance","thread":child}));
    let source = json!([{"path":path,"state":"applies"}]);
    assert_eq!(seen["started"]["sources"], source, "{seen}");
    assert!(seen["started"].get("withheld").is_none(), "{seen}");
    for field in ["mode", "instance", "cwd", "model", "effort"] {
        assert_eq!(saved[field], before[field]);
    }
    assert_eq!(resume(peer, parent)["mode"], mode);
}

/// The whole of one text of a turn, read with `read-text` a slice at a time
/// by a client that takes messages up to 4 MiB. `name` names the text as a
/// `cut` entry does.
pub(crate) fn read_whole_text(peer: &mut UnixStream, thread: &str, turn: u64, name: &Value) -> String {
    let mut text = String::new();
    loop {
        let mut request = name.clone();
        request["op"] = json!("read-text");
        request["thread"] = json!(thread);
        request["turn"] = json!(turn);
        request["offset"] = json!(text.len());
        write_frame(peer, &request).unwrap();
        let reply = loop {
            let frame = read_sequenced_up_to(peer, SENT_MAX_FRAME).unwrap();
            if frame.get("reply").is_some() {
                break frame;
            }
        };
        assert_eq!(reply["reply"], "text", "{reply}");
        assert_eq!(reply["offset"], text.len(), "{reply}");
        let slice = reply["slice"].as_str().unwrap();
        assert!(!slice.is_empty() || text.len() as u64 == reply["bytes"].as_u64().unwrap());
        text.push_str(slice);
        if text.len() as u64 == reply["bytes"].as_u64().unwrap() {
            return text;
        }
    }
}

pub(crate) fn read_pid_file(path: &Path) -> u32 {
    wait_until(&format!("pid file {}", path.display()), || {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .is_some()
    });
    std::fs::read_to_string(path).unwrap().trim().parse().unwrap()
}

pub(crate) fn child_gate(dir: &Path) -> std::path::PathBuf {
    let go = dir.join("go.fifo");
    rustix::fs::mkfifoat(rustix::fs::CWD, &go, rustix::fs::Mode::from_raw_mode(0o600)).unwrap();
    go
}

pub(crate) fn release_child(go: &Path) {
    let mut fifo = None;
    wait_until("the process to read its FIFO", || {
        use std::os::unix::fs::OpenOptionsExt;
        fifo = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(go)
            .ok();
        fifo.is_some()
    });
    std::io::Write::write_all(&mut fifo.unwrap(), b"go\n").unwrap();
}

pub(crate) fn wait_until(what: &str, met: impl FnMut() -> bool) {
    wait_within(Duration::from_secs(30), what, met);
}

pub(crate) fn wait_within(limit: Duration, what: &str, mut met: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !met() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn change_harness_settings(dir: &Path, lever: &RunningLever) {
    let mut watcher = handshake(&lever.person);
    assert_eq!(ask_lever(&mut watcher, json!({"op":"watch"}))["reply"], "activity");
    let path = dir.join("lever-settings.json");
    let mut settings: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    settings["instances"][0]["env"]["TAG"] = json!("changed");
    let next = dir.join("next-settings.json");
    std::fs::write(&next, settings.to_string()).unwrap();
    std::fs::rename(&next, &path).unwrap();
    read_until(&mut watcher, |frame| frame["event"] == "instances");
}

/// Has `thread`'s harness end at once so the next turn on `thread` starts a
/// new harness process.
pub(crate) fn end_thread_harness(peer: &mut UnixStream, thread: &str) {
    let (_, turn) = send(peer, Some(thread), "restart the harness");
    let events = turn_events(peer, thread, turn);
    assert_eq!(events.last().unwrap()["event"], "interrupted", "{events:?}");
}

/// Has the database refuse a kind of write until the trigger is dropped.
pub(crate) fn refuse_writes(db: &rusqlite::Connection, what: &str) {
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(&format!(
        "CREATE TRIGGER refused BEFORE {what} BEGIN SELECT RAISE(ABORT, 'refused by the test'); END"
    ))
    .unwrap();
}

/// Sends `op` and reads frames until its reply, which it returns.
pub(crate) fn ask_lever(peer: &mut UnixStream, op: Value) -> Value {
    write_frame(peer, &op).unwrap();
    read_until(peer, |f| f.get("reply").is_some())
}

/// The answers the stub harness gave Lever's requests, in its log: the
/// option each chose, or `cancelled`.
pub(crate) fn stub_heard(log: &Path) -> Vec<String> {
    live_log_entries(log)
        .into_iter()
        .filter(|v| v.get("method").is_none())
        .filter_map(|v| v.pointer("/result/outcome").cloned())
        .map(|o| {
            o.get("optionId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| o["outcome"].as_str().unwrap_or("?"))
                .to_string()
        })
        .collect()
}

/// The modes Lever set on the stub's sessions, in its log, as the harness's values.
pub(crate) fn stub_modes_set(log: &Path) -> Vec<String> {
    stub_config_set(log, "mode")
}

pub(crate) fn ask_script(dir: &Path) -> PathBuf {
    write_script(
        dir,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "please run",
                    "steps": [
                        { "kind": "ask", "id": "c1", "title": "echo hi", "raw_input": { "command": "echo hi && id -un" }, "output": "hi" },
                        { "kind": "text", "text": "Ran." }
                    ]
                },
                {
                    "match": "please edit",
                    "steps": [
                        { "kind": "ask", "id": "c2", "tool_kind": "edit", "title": "/w/seed.txt",
                          "diff": { "path": "/w/seed.txt", "old": "alpha\n", "new": "beta\n" } },
                        { "kind": "text", "text": "Edited." }
                    ]
                },
                { "match": "please stall", "steps": [{ "kind": "text", "text": "Stalling" }], "stall": true },
                {
                    "match": "please switch",
                    "steps": [{ "kind": "mode_change", "mode": "build" }, { "kind": "text", "text": "Switched." }]
                }
            ]
        }),
    )
}

/// Whether a process runs, and is not a zombie.
pub(crate) fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rfind(')')
                .map(|at| stat[at + 1..].trim_start().starts_with(['Z', 'X']))
        })
        .is_some_and(|ended| !ended)
}

/// What the stub harness was asked to set of `config` on its sessions, in its
/// log, in order.
pub(crate) fn stub_config_set(log: &Path, config: &str) -> Vec<String> {
    live_log_entries(log)
        .into_iter()
        .filter(|v| v["method"] == "session/set_config_option" && v["params"]["configId"] == config)
        .map(|v| v["params"]["value"].as_str().expect("configuration value").to_string())
        .collect()
}

/// The prompts the stub harness was sent, in its log, each as one text.
pub(crate) fn stub_prompts(log: &Path) -> Vec<String> {
    live_log_entries(log)
        .into_iter()
        .filter(|v| v["method"] == "session/prompt")
        .map(|v| {
            v["params"]["prompt"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .collect()
}

pub(crate) fn harness_session(lever: &RunningLever, thread: &str) -> Option<String> {
    rusqlite::Connection::open(lever.database())
        .unwrap()
        .query_row(
            "SELECT harness_session_id FROM threads WHERE id = ?1",
            [thread],
            |row| row.get(0),
        )
        .unwrap()
}

pub(crate) fn session_ids(entries: &[Value], method: &str) -> Vec<String> {
    entries
        .iter()
        .filter(|v| v["method"] == method)
        .map(|v| v["params"]["sessionId"].as_str().expect("session ID").to_string())
        .collect()
}

fn log_entries(path: &Path) -> io::Result<Vec<Value>> {
    let bytes = std::fs::read(path)?;
    Ok(bytes
        .split_inclusive(|&byte| byte == b'\n')
        .take_while(|line| line.ends_with(b"\n"))
        .enumerate()
        .map(|(index, line)| {
            serde_json::from_slice(line).unwrap_or_else(|error| panic!("{}:{}: {error}", path.display(), index + 1))
        })
        .collect())
}

pub(crate) fn live_log_entries(path: &Path) -> Vec<Value> {
    match log_entries(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("{}: {error}", path.display()),
    }
}

pub(crate) fn required_log_entries(path: &Path) -> Vec<Value> {
    log_entries(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

#[test]
fn separate_test_commands_share_one_executable() {
    let first = TempDir::new();
    let second = TempDir::new();
    let command = |dir: &TempDir| link_fixture(&dir.0, "crowbar", "os_actions/large_catalog.py");
    let left = command(&first);
    let right = command(&second);
    assert_ne!(left, right);
    assert_eq!(left.canonicalize().unwrap(), right.canonicalize().unwrap());
}

#[test]
#[should_panic(expected = "stub.log:")]
fn log_records_require_an_expected_file() {
    let dir = TempDir::new();
    required_log_entries(&dir.0.join("stub.log"));
}

#[test]
fn log_records_wait_for_the_newline_even_when_the_next_character_is_torn() {
    let dir = TempDir::new();
    let log = dir.0.join("stub.log");
    assert!(live_log_entries(&log).is_empty());
    let records = "{\"event\":\"spawn\"}\n{\"event\":\"steer_queued\",\"text\":\"é\"}\n";
    for end in [records.find('é').unwrap() + 1, records.len() - 1] {
        std::fs::write(&log, &records.as_bytes()[..end]).unwrap();
        assert_eq!(live_log_entries(&log), [json!({"event": "spawn"})]);
    }
    std::fs::write(&log, records).unwrap();
    assert_eq!(
        live_log_entries(&log),
        [json!({"event":"spawn"}), json!({"event":"steer_queued","text":"é"})]
    );
}

#[test]
#[should_panic(expected = "stub.log:2:")]
fn log_records_report_the_path_and_line_of_a_malformed_complete_record() {
    let dir = TempDir::new();
    let log = dir.0.join("stub.log");
    std::fs::write(&log, b"{}\n{broken}\n{}\n").unwrap();
    live_log_entries(&log);
}

#[test]
#[should_panic(expected = "stub.log:")]
fn log_records_surface_read_errors() {
    let dir = TempDir::new();
    let log = dir.0.join("stub.log");
    std::fs::create_dir(&log).unwrap();
    live_log_entries(&log);
}

#[test]
#[should_panic(expected = "lever-settings.json")]
fn a_stub_restart_refuses_to_replace_invalid_settings() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({}));
    std::fs::write(dir.0.join("lever-settings.json"), b"{broken}").unwrap();
    RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
}

#[test]
fn lever_subprocesses_isolate_host_opencode_and_keyring_env() {
    let suite_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite");
    let needle = concat!("Command::", "new(BIN)");
    let next_needle = concat!("Command::", "new(");
    let mut stack = vec![suite_dir];
    let mut checked = 0usize;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            let mut offset = 0usize;
            while let Some(rel) = src[offset..].find(needle) {
                let start = offset + rel;
                let rest = &src[start + needle.len()..];
                let next_cmd = rest.find(next_needle).unwrap_or(rest.len());
                let slice = &rest[..next_cmd];
                if let Some(spawn_pos) = slice.find(".spawn()")
                    && slice.find(".output()").is_none_or(|p| spawn_pos < p)
                {
                    checked += 1;
                    let snippet = &slice[..spawn_pos];
                    for required in [
                        "\"HOME\"",
                        "\"XDG_CONFIG_HOME\"",
                        "\"XDG_DATA_HOME\"",
                        "\"XDG_RUNTIME_DIR\"",
                        "\"DBUS_SESSION_BUS_ADDRESS\"",
                        "\"OPENCODE_CONFIG\"",
                        "\"OPENCODE_CONFIG_DIR\"",
                        "\"OPENCODE_CONFIG_CONTENT\"",
                        "\"OPENCODE_DB\"",
                    ] {
                        assert!(
                            snippet.contains(required),
                            "{} spawns crowbar-lever without isolating {required} (host config/keyring must never be touched)",
                            path.display()
                        );
                    }
                }
                offset = start + needle.len();
            }
        }
    }
    assert!(checked >= 4, "expected at least 4 Lever spawn sites, found {checked}");
}

#[test]
fn no_test_here_runs_code_of_levers_that_waits_for_this_programs_children() {
    let library = concat!("crowbar_", "lever");
    let waits_for_none = [
        "::keyring::",
        "::probe::",
        "::settings::",
        "::store::database_in(",
        "::sys::ProcEvent",
    ];
    let sources = sources::rust_sources(&["tests/suite", "tests/shared"]);
    assert!(sources.len() >= 4, "found {} source files", sources.len());
    for (path, source) in sources {
        for (at, _) in source.match_indices(library) {
            let named = &source[at + library.len()..];
            assert!(
                waits_for_none.iter().any(|part| named.starts_with(part)),
                "{} names {library}{}: Lever's service, run in a test program, waits for every ended child of that \
                 program and so takes the Lever another test here started and is about to wait for. A test that runs \
                 Lever's own code is one of tests/in_process; if what is named waits for no child but its own, add \
                 it to this test's list.",
                path.display(),
                named.lines().next().unwrap_or_default(),
            );
        }
    }
}

/// A PNG of one color, and the base64 a harness would send of it.
pub(crate) fn plain_png(width: u32, height: u32, color: [u8; 3]) -> (Vec<u8>, String) {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(width, height, image::Rgb(color))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png);
    (png, encoded)
}

/// Waits until the drawer's socket gives a thread's first turn exactly the
/// pictures named, by file and size, and reads the larger copy of each.
pub(crate) fn assert_pictures(lever: &RunningLever, thread: &str, wanted: &[(Option<&str>, u32, u32)]) {
    let wanted: Vec<_> = wanted
        .iter()
        .map(|(name, width, height)| (name.map(str::to_owned), u64::from(*width), u64::from(*height)))
        .collect();
    let mut drawer = handshake(&lever.surface);
    let mut images = Vec::new();
    wait_until("the pictures the Agent looked at", || {
        let record = ask_lever(&mut drawer, json!({"op":"resume","thread":thread}));
        images = record["turns"][0]["acts"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|act| act["viewed_images"].as_array().cloned().unwrap_or_default())
            .collect();
        let seen: Vec<_> = images
            .iter()
            .map(|image| {
                let size = |key: &str| image[key].as_u64().unwrap();
                (image["name"].as_str().map(str::to_owned), size("width"), size("height"))
            })
            .collect();
        seen == wanted
    });
    for image in images {
        assert!(!image["thumbnail_base64"].as_str().unwrap().is_empty());
        let reply = ask_lever(
            &mut drawer,
            json!({"op":"read-viewed-image","thread":thread,"id":image["id"]}),
        );
        assert_eq!(reply["reply"], "viewed-image", "{reply}");
        assert_eq!(reply["copy"]["state"], "kept", "{reply}");
        assert_eq!(reply["copy"]["width"], image["width"], "{reply}");
        assert_eq!(reply["original"], json!(!image["name"].is_null()), "{reply}");
    }
}
