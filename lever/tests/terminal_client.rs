//! `crowbar-agent` against the Lever binary (`crowbar-lever`) and the Rust
//! scripted ACP stub harness (`crowbar-stub-harness`), over a real person
//! socket in a temporary directory. No OpenCode and no network needed.

#![expect(clippy::unwrap_used, reason = "integration test helpers")]
#![expect(clippy::expect_used, reason = "integration test helpers")]
#![expect(
    unsafe_code,
    reason = "tests read the uid, open and poll a pseudo-terminal, and signal the client they start through libc"
)]

#[path = "terminal_client/fleet.rs"]
mod fleet;

#[path = "terminal_client/project.rs"]
mod project;

use crowbar_lever::store::database_in;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

fn uid() -> u32 {
    // SAFETY: `getuid` takes nothing and cannot fail.
    unsafe { libc::getuid() }
}

const LEVER: &str = env!("CARGO_BIN_EXE_crowbar-lever");

const CLIENT_EXAMPLE: &str = "terminal-client";

const STUB_HARNESS_EXAMPLE: &str = "crowbar-stub-harness";

const BUILD_EXAMPLES: &str = "cargo build --locked -p crowbar-lever --examples";

fn client() -> PathBuf {
    built_example(CLIENT_EXAMPLE)
}

fn stub_harness() -> String {
    built_example(STUB_HARNESS_EXAMPLE)
        .to_str()
        .expect("the target directory's path is UTF-8")
        .to_owned()
}

fn built_example(name: &str) -> PathBuf {
    let built = Path::new(LEVER)
        .parent()
        .expect("crowbar-lever lives in target/<profile>")
        .join("examples")
        .join(name);
    let built_at = fs::metadata(&built)
        .and_then(|file| file.modified())
        .unwrap_or_else(|err| panic!("{} is missing ({err}): run `{BUILD_EXAMPLES}`", built.display()));
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let changed_at = [examples.join(name), examples.join(format!("{name}.rs"))]
        .iter()
        .filter_map(|source| newest_change(source))
        .max()
        .unwrap_or_else(|| panic!("{} holds no source for the example {name}", examples.display()));
    assert!(
        changed_at <= built_at,
        "{} is older than its source under {}: run `{BUILD_EXAMPLES}`",
        built.display(),
        examples.display()
    );
    built
}

fn newest_change(source: &Path) -> Option<SystemTime> {
    let file = fs::metadata(source).ok()?;
    if !file.is_dir() {
        return file.modified().ok();
    }
    fs::read_dir(source)
        .ok()?
        .flatten()
        .filter_map(|entry| newest_change(&entry.path()))
        .max()
}

fn wait_for(what: &str, mut met: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !met() {
        assert!(Instant::now() < deadline, "waited ten seconds for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A Lever process and its temporary state/socket directory. Everything stops
/// and is removed when dropped.
struct Lab {
    kind: &'static str,
    directory: PathBuf,
    children: Vec<Child>,
}

impl Drop for Lab {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.directory);
    }
}

impl Lab {
    fn empty() -> Lab {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("ca-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let base = std::env::temp_dir();
        let root = if base.as_os_str().len() > 48 {
            PathBuf::from("/tmp")
        } else {
            base
        };
        let directory = root.join(name);
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(directory.join("runtime")).expect("runtime directory");
        Lab {
            kind: "opencode",
            directory,
            children: Vec::new(),
        }
    }

    fn state(&self) -> PathBuf {
        self.directory.join("state")
    }

    fn rpc_log(&self) -> PathBuf {
        self.directory.join("rpc.jsonl")
    }

    fn lever_command(&self) -> Command {
        let mut cmd = Command::new(LEVER);
        let home = self.directory.join("home");
        cmd.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_RUNTIME_DIR", self.directory.join("runtime"))
            .env_remove("DBUS_SESSION_BUS_ADDRESS");
        for key in [
            "OPENCODE_CONFIG",
            "OPENCODE_CONFIG_DIR",
            "OPENCODE_CONFIG_CONTENT",
            "OPENCODE_DB",
        ] {
            cmd.env_remove(key);
        }
        cmd
    }

    fn start_lever(&mut self, person_uid: u32, script: Option<&Value>) {
        self.start_with_mode(person_uid, script, Some("ask-first"));
    }

    fn start_with_mode(&mut self, person_uid: u32, script: Option<&Value>, mode: Option<&str>) {
        let mut cmd = self.lever_command();
        cmd.arg("--state")
            .arg(self.state())
            .arg("--surface-socket")
            .arg(self.directory.join("surface"))
            .args(["--shell-uid", &uid().to_string()])
            .arg("--person-socket")
            .arg(self.directory.join("runtime/crowbar-lever/person"))
            .args(["--person-uid", &person_uid.to_string()])
            // Use a short 300ms quiet window so harness-initiated turns end promptly in tests.
            .args(["--wake-quiet-ms", "300"]);

        let settings_path = self.directory.join("lever-settings.json");
        let settings = if let Some(script) = script {
            let script_path = self.directory.join("script.json");
            fs::write(&script_path, serde_json::to_string(script).unwrap()).expect("write stub script");
            json!({
                "version": 1,
                "new_thread": {"mode":mode},
                "instances": [{
                    "id": self.kind,
                    "kind": self.kind,
                    "name": "Stub",
                    "accent": "#8a7a6a",
                    "enabled": true,
                    "program": stub_harness(),
                    "args": [
                        "--script",
                        script_path.to_str().unwrap(),
                        "--log",
                        self.rpc_log().to_str().unwrap(),
                    ],
                }]
            })
        } else {
            json!({
                "version": 1,
                "instances": []
            })
        };
        fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).expect("write settings");
        cmd.arg("--settings").arg(&settings_path);

        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn crowbar-lever");
        let pid = child.id();
        self.children.push(child);

        let log = self.state().join("lever.log");
        let start_marker = format!("start: process {pid},");
        wait_for("Lever to listen", || {
            fs::read_to_string(&log).is_ok_and(|text| {
                text.rfind(&start_marker)
                    .is_some_and(|pos| text[pos..].matches(" listening: ").count() == 2)
            })
        });
    }

    fn with_script(script: Value) -> Lab {
        let mut lab = Lab::empty();
        lab.start_lever(uid(), Some(&script));
        lab
    }

    fn agent(&self, args: &[&str]) -> Command {
        let mut agent = Command::new(client());
        agent
            .args(args)
            .env("XDG_RUNTIME_DIR", self.directory.join("runtime"))
            .current_dir(&self.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        agent
    }

    fn run(&self, args: &[&str], typed: &str) -> Ran {
        Ran::of(run(self.agent(args), typed))
    }

    fn rpc_messages(&self) -> String {
        fs::read_to_string(self.rpc_log()).unwrap_or_default()
    }
}

#[test]
fn lever_does_not_inherit_the_callers_opencode_database() {
    let lab = Lab::empty();
    assert!(
        lab.lever_command()
            .get_envs()
            .any(|(key, value)| key == "OPENCODE_DB" && value.is_none())
    );
}

fn run(mut command: Command, typed: &str) -> Output {
    let mut child = command.spawn().expect("crowbar-agent runs");
    child
        .stdin
        .take()
        .expect("its input")
        .write_all(typed.as_bytes())
        .expect("typing");
    child.wait_with_output().expect("crowbar-agent ends")
}

#[derive(Debug)]
struct Ran {
    status: i32,
    out: String,
    err: String,
}

impl Ran {
    fn of(output: Output) -> Ran {
        Ran {
            status: output.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}

struct Running {
    child: Child,
    out: Arc<Mutex<String>>,
    err: Arc<Mutex<String>>,
    readers: Vec<JoinHandle<()>>,
}

fn collect(stream: impl Read + Send + 'static) -> (Arc<Mutex<String>>, JoinHandle<()>) {
    let collected = Arc::new(Mutex::new(String::new()));
    let into = collected.clone();
    let reader = std::thread::spawn(move || {
        let mut stream = stream;
        let mut bytes = [0u8; 4096];
        while let Ok(count @ 1..) = stream.read(&mut bytes) {
            into.lock().unwrap().push_str(&String::from_utf8_lossy(&bytes[..count]));
        }
    });
    (collected, reader)
}

fn answer_hint(stderr: &str) -> Option<&str> {
    let (complete, _) = stderr.rsplit_once('\n')?;
    complete
        .lines()
        .find(|line| line.trim_start().starts_with("Answer with: crowbar-agent --resume "))
}

#[test]
fn an_answer_hint_waits_for_the_whole_line() {
    let hint = "  Answer with: crowbar-agent --resume t-example --answer r-example <once|no>";
    let before = "[request] Run: echo hi\n";
    for end in 0..=hint.len() {
        assert_eq!(answer_hint(&format!("{before}{}", &hint[..end])), None);
    }
    let output = format!("{before}{hint}\n[request] answered: once");
    assert_eq!(answer_hint(&output), Some(hint));
}

impl Running {
    fn start(mut command: Command) -> Running {
        let mut child = command.spawn().expect("crowbar-agent runs");
        let (out, out_reader) = collect(child.stdout.take().expect("its output"));
        let (err, err_reader) = collect(child.stderr.take().expect("its errors"));
        Running {
            child,
            out,
            err,
            readers: vec![out_reader, err_reader],
        }
    }

    fn signal(&self, signal: libc::c_int) {
        // SAFETY: sending a signal to our own child process.
        unsafe { libc::kill(self.child.id() as libc::pid_t, signal) };
    }

    fn wait_for_out(&self, text: &str) {
        wait_for(&format!("{text:?} on stdout"), || {
            self.out.lock().unwrap().contains(text)
        });
    }

    fn wait_for_err(&self, text: &str) {
        wait_for(&format!("{text:?} on stderr"), || {
            self.err.lock().unwrap().contains(text)
        });
    }

    fn answer_ids(&self) -> (String, String) {
        wait_for("the answer hint on stderr", || {
            answer_hint(&self.err.lock().unwrap()).is_some()
        });
        let err = self.err.lock().unwrap();
        let hint = answer_hint(&err).unwrap();
        let words: Vec<_> = hint.split_whitespace().collect();
        let [
            "Answer",
            "with:",
            "crowbar-agent",
            "--resume",
            thread,
            "--answer",
            request,
            _,
        ] = words[..]
        else {
            panic!("unexpected answer hint: {hint}");
        };
        assert!(thread.starts_with("t-") && request.starts_with("r-"), "{hint}");
        (thread.to_owned(), request.to_owned())
    }

    fn ended(&mut self) -> i32 {
        let status = self.child.wait().expect("crowbar-agent ends");
        for reader in self.readers.drain(..) {
            reader.join().expect("collect output");
        }
        status.code().unwrap_or(-1)
    }
}

fn terminal() -> (fs::File, OwnedFd) {
    let (mut keys, mut screen) = (0, 0);
    // SAFETY: `openpty` initializes two valid file descriptors.
    let opened = unsafe {
        libc::openpty(
            &mut keys,
            &mut screen,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(opened, 0, "openpty");
    // SAFETY: both descriptors are newly opened and owned by us.
    unsafe { (fs::File::from_raw_fd(keys), OwnedFd::from_raw_fd(screen)) }
}

fn only_thread(lab: &Lab) -> String {
    let listed = lab.run(&["--list"], "");
    let lines: Vec<&str> = listed.out.lines().collect();
    assert_eq!(lines.len(), 1, "{listed:?}");
    lines[0].split_whitespace().next().expect("a thread ID").to_string()
}

#[test]
fn one_request_streams_answer_acts_and_unknown_updates_cleanly() {
    let lab = Lab::with_script(json!({
        "turns": [{
            "steps": [
                { "kind": "act", "id": "acp-call-1", "tool_kind": "execute", "title": "List files", "status": "in_progress" },
                { "kind": "act_update", "id": "acp-call-1", "status": "completed", "content": "README.md" },
                { "kind": "unknown", "update": { "sessionUpdate": "vendor_progress", "summary": "Cache warm" } },
                { "kind": "text", "text": "Hello from " },
                { "kind": "text", "text": "the stub harness." }
            ]
        }]
    }));
    let ran = lab.run(&["Hello,", "Agent."], "");
    assert_eq!(ran.status, 0, "{ran:?}");
    assert_eq!(ran.out, "Hello from the stub harness.\n");
    assert!(ran.err.contains("[act] List files (working)\n"), "{ran:?}");
    assert!(ran.err.contains("[act] List files (done): README.md\n"), "{ran:?}");
    assert!(ran.err.contains("[update] Cache warm\n"), "{ran:?}");
    assert!(
        lab.rpc_messages().contains("Hello, Agent."),
        "stub must receive prompt: {}",
        lab.rpc_messages()
    );
}

#[test]
fn the_terminal_keeps_a_pictures_alternative_text_and_path_live_and_on_resume() {
    let lab = Lab::with_script(json!({
        "turns": [{"steps": [
            {"kind":"text", "text":"The result.\n![First pl"},
            {"kind":"text", "text":"ot](<charts/first plot.png>)"}
        ]}]
    }));
    let expected = "The result.\n![First plot](<charts/first plot.png>)\n";
    let live = lab.run(&["Plot"], "");
    assert_eq!((live.status, live.out.as_str()), (0, expected), "{live:?}");
    let saved = lab.run(&["--resume", &only_thread(&lab)], "");
    assert_eq!(saved.status, 0, "{saved:?}");
    assert_eq!(saved.out, format!("> Plot\n{expected}"));
}

#[test]
fn thread_links_read_the_same_as_they_stream_and_when_the_thread_reopens() {
    let lab = Lab::with_script(json!({
        "turns": [{"steps": [
            {"kind":"text", "text":"See [Chapt"},
            {"kind":"text", "text":"er two](crowbar-th"},
            {"kind":"text", "text":"read://t-123) and [the guide](https://example.org).\n``"},
            {"kind":"text", "text":"`md\n[Example](crowbar-thread://t-123)\n```\n"},
            {"kind":"text", "text":"[Invalid](crowbar-thread://t-123/extra)"}
        ]}]
    }));
    let message = "Describe [the plan](crowbar-thread://t-abc)";
    let expected = "See Chapter two (t-123) and [the guide](https://example.org).\n```md\n[Example](crowbar-thread://t-123)\n```\n[Invalid](crowbar-thread://t-123/extra)\n";
    let live = lab.run(&[message], "");
    assert_eq!((live.status, live.out.as_str()), (0, expected), "{live:?}");
    let saved = lab.run(&["--resume", &only_thread(&lab)], "");
    assert_eq!(saved.status, 0, "{saved:?}");
    assert_eq!(saved.out, format!("> {message}\n{expected}"));
}

fn resume_for_links(lab: &Lab, turns: Value) -> (Running, UnixStream) {
    resume_record(lab, json!({"turns":turns}))
}

fn person_connection(lab: &Lab, args: &[&str]) -> (Running, UnixStream) {
    use std::os::unix::net::UnixListener;

    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    let client = Running::start(lab.agent(args));
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(read_framed(&mut stream), json!({"version":1}));
    write_framed(&mut stream, &json!({"version":1}));
    (client, stream)
}

fn answer_no_parent(stream: &mut UnixStream, thread: &str) {
    assert_eq!(read_framed(stream), json!({"op":"tasks","thread":thread}));
    write_framed(stream, &json!({"reply":"tasks","thread":thread,"tasks":[]}));
}

fn resume_record(lab: &Lab, record: Value) -> (Running, UnixStream) {
    let (client, stream) = resume_record_as(lab, record, &["--resume", "t-1"]);
    client.wait_for_err("Switched on: fast, ultracode\n");
    (client, stream)
}

fn resume_record_as(lab: &Lab, mut record: Value, args: &[&str]) -> (Running, UnixStream) {
    let (client, mut stream) = person_connection(lab, args);
    assert_eq!(read_framed(&mut stream), json!({"op":"resume","thread":"t-1"}));
    record["reply"] = json!("resumed");
    record["thread"] = json!("t-1");
    record["switches"] = json!({"deep":false,"fast":true,"ultracode":true});
    write_framed(&mut stream, &record);
    (client, stream)
}

#[test]
fn native_controls_focused_replay_splits_utf8_text_at_shared_act_offsets_in_order() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"done","message":"Check","subagents":[
        {"subagent":"sub-1","state":"done","title":"Volume one",
         "messages":[{"role":"prompt","text":"First prompt","order":0},
            {"role":"answer","text":"Café chapter","order":1},
            {"role":"person","text":"Then check the rest","order":4},
            {"role":"answer","text":"End.","order":6}],
         "acts":[{"act":"a","kind":"read","title":"Front","state":"done","at":5,"order":2},
            {"act":"b","kind":"read","title":"Back","state":"done","at":5,"order":3},
            {"act":"c","kind":"read","title":"Last","state":"done","at":13,"order":5}]}]}]);
    let (mut client, _stream) = resume_record_as(&lab, json!({"turns":turns}), &["subagent", "t-1", "sub-1"]);
    assert_eq!(client.ended(), 0);
    let output = client.err.lock().unwrap();
    let mut rest = output.as_str();
    for part in [
        "First prompt",
        "Café",
        "[act] Front",
        "[act] Back",
        "chapter",
        "[you] Then check the rest",
        "[act] Last",
        "End.",
    ] {
        rest = rest
            .split_once(part)
            .unwrap_or_else(|| panic!("{part} out of order in {output:?}"))
            .1;
    }
}

#[test]
fn native_controls_focused_answers_keep_words_and_spaces_between_deltas() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"working","message":"Check","subagents":[
        {"subagent":"sub-1","state":"working","title":"Volume one"}]}]);
    let (mut client, mut stream) = resume_record_as(&lab, json!({"turns":turns}), &["subagent", "t-1", "sub-1"]);
    client.wait_for_err("Ctrl-D closes this view.");
    for text in ["Check", "ing", " ", "chapter ", "two.", "\n", "One", " ", "page."] {
        write_framed(
            &mut stream,
            &json!({"event":"subagent-text","thread":"t-1","turn":1,
            "subagent":"sub-1","role":"answer","text":text}),
        );
    }
    client.wait_for_err("two.");
    write_framed(
        &mut stream,
        &json!({"event":"subagent","thread":"t-1","turn":1,
        "subagent":"sub-1","title":"Volume one","state":"done"}),
    );
    assert_eq!(client.ended(), 0);
    let output = client.err.lock().unwrap();
    assert!(
        output.contains("[subagent: Volume one] Checking chapter two.\n"),
        "{output:?}"
    );
    assert!(output.contains("One page.\n"), "{output:?}");
}

#[test]
fn native_controls_focused_requests_sanitize_saved_and_live_titles() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"working","message":"Check","subagents":[
        {"subagent":"sub-1","state":"working","title":"Volume\u{1b}[31m one"}],
        "requests":[{"request":"r-1","kind":"read","title":"Before","subagent":"sub-1"}]}]);
    let (mut client, mut stream) = resume_record_as(&lab, json!({"turns":turns}), &["subagent", "t-1", "sub-1"]);
    client.wait_for_err("Before");
    write_framed(
        &mut stream,
        &json!({"event":"request","thread":"t-1","turn":1,"request":"r-2",
        "kind":"read","title":"After","subagent":"sub-1"}),
    );
    client.wait_for_err("After");
    write_framed(
        &mut stream,
        &json!({"event":"subagent","thread":"t-1","turn":1,
        "subagent":"sub-1","title":"Done","state":"done"}),
    );
    assert_eq!(client.ended(), 0);
    let output = client.err.lock().unwrap();
    assert_eq!(output.matches("[request (Volume").count(), 2, "{output:?}");
    assert!(!output.contains('\u{1b}'), "{output:?}");
}

#[test]
fn a_delegates_task_history_shows_only_its_own_warnings_without_following_the_parent() {
    for archived in [false, true] {
        let lab = Lab::empty();
        let (mut client, mut stream) = person_connection(&lab, &["tasks", "child"]);
        assert_eq!(read_framed(&mut stream), json!({"op":"tasks","thread":"child"}));
        write_framed(
            &mut stream,
            &json!({"reply":"tasks","thread":"child","tasks":[],
                "parent":{"thread":"parent","task":"fix","group":"drafts","turn":2,"access":"parent","mode":"plan"}}),
        );
        assert_eq!(read_framed(&mut stream), json!({"op":"tasks","thread":"parent"}));
        let row = json!({"access":"parent","id":"fix","group":"drafts","turn":2,"position":0,
            "state":"done","instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1},
            "excerpt":"Other information","overlaps":[{"thread":"other","title":"Add a test","evidence":"reported",
                "files":["worker/store.rs"],"count":1}]});
        write_framed(
            &mut stream,
            &json!({"reply":"tasks","thread":"parent","archived":archived,"tasks":[row]}),
        );
        drop(stream);
        assert_eq!(client.ended(), 0);
        let out = client.out.lock().unwrap();
        assert_eq!(
            out.contains("worker/store.rs also edited by “Add a test”."),
            !archived,
            "{out}"
        );
        assert!(!out.contains("Other information"), "{out}");
    }
}

#[test]
fn following_a_delegate_shows_its_current_overlaps_and_nothing_else_from_the_parent() {
    let lab = Lab::empty();
    let link = json!({"thread":"parent","task":"fix","group":"drafts","turn":2,"access":"parent","mode":"auto"});
    let (mut client, mut stream) = resume_record(
        &lab,
        json!({"working":true,"parent":link,
        "turns":[{"turn":1,"state":"working","message":"Fix the limit"}]}),
    );
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"tasks","thread":"parent","watch":true})
    );
    write_framed(
        &mut stream,
        &json!({"reply":"tasks","thread":"parent","tasks":[],"before":10}),
    );
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"tasks","thread":"parent","before":10})
    );
    let overlap = |kind: &str| {
        json!({"thread":"other","title":"Add a test","evidence":kind,
        "files":["worker/store.rs"],"count":1})
    };
    let mut row = json!({"access":"parent","mode":"auto","id":"fix","group":"drafts","turn":2,"position":0,
        "state":"working","instance":"work","model":"example","started":1,"child":{"thread":"t-1","turn":1},
        "overlaps":[overlap("expected")]});
    let update = |row: &Value| json!({"event":"task","thread":"parent","task":row});
    write_framed(&mut stream, &json!({"reply":"tasks","thread":"parent","tasks":[row]}));
    let expected = "worker/store.rs may also be changed by “Add a test”.";
    let reported = "worker/store.rs also edited by “Add a test”.";
    let clear = "No current overlap warnings.";
    client.wait_for_err(expected);
    write_framed(&mut stream, &update(&row));
    row["overlaps"] = json!([]);
    write_framed(&mut stream, &update(&row));
    client.wait_for_err(clear);
    row["overlaps"] = json!([overlap("reported")]);
    write_framed(&mut stream, &update(&row));
    client.wait_for_err(reported);
    write_framed(&mut stream, &json!({"event":"done","thread":"t-1","turn":1}));
    let mut sibling = row.clone();
    sibling["id"] = json!("sibling");
    sibling["child"]["thread"] = json!("other");
    sibling["overlaps"][0]["title"] = json!("Unrelated");
    for event in [
        update(&sibling),
        json!({"event":"message","thread":"parent","turn":3,"text":"Unrelated request"}),
        json!({"event":"text","thread":"parent","turn":3,"text":"Unrelated reply"}),
        json!({"event":"request","thread":"parent","turn":3,"request":"other","title":"Unrelated decision",
            "kind":"other","state":"waiting","answers":[{"answer":"once","name":"Allow once"}]}),
        json!({"event":"done","thread":"parent","turn":3}),
    ] {
        write_framed(&mut stream, &event);
    }
    row["overlaps"] = json!([]);
    write_framed(&mut stream, &update(&row));
    wait_for("the other thread’s deletion to clear the warning", || {
        client.err.lock().unwrap().matches(clear).count() == 2
    });
    let mut next = row.clone();
    next["id"] = json!("again");
    next["group"] = json!("later");
    next["turn"] = json!(4);
    next["child"]["turn"] = json!(2);
    let current = json!({"thread":"parent","evidence":"unattributed","files":["other.rs"],"count":1});
    let additional = json!({"thread":"third","title":"Notes","evidence":"expected","files":["draft.md"],"count":1});
    next["overlaps"] = json!([current, additional]);
    write_framed(&mut stream, &update(&next));
    client.wait_for_err("draft.md may also be changed by “Notes”.");
    next["overlaps"] = json!([current]);
    write_framed(&mut stream, &update(&next));
    client.wait_for_err("Current overlap warnings\n[task] other.rs changed while the parent worked too. Lever can’t tell who changed it.");
    row["overlaps"] = json!([overlap("expected")]);
    write_framed(&mut stream, &update(&row));
    write_framed(&mut stream, &json!({"event":"deleted","thread":"parent"}));
    wait_for("the parent’s deletion to clear the warning", || {
        client.err.lock().unwrap().matches(clear).count() == 3
    });
    next["overlaps"] = json!([overlap("reported")]);
    write_framed(&mut stream, &update(&next));
    write_framed(
        &mut stream,
        &json!({"event":"text","thread":"t-1","turn":2,"text":"Still open"}),
    );
    client.wait_for_out("Still open");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    let err = client.err.lock().unwrap();
    assert_eq!(err.matches(expected).count(), 1, "{err}");
    assert_eq!(err.matches(reported).count(), 1, "{err}");
    assert!(!err.contains("Unrelated"), "{err}");
    let out = client.out.lock().unwrap();
    assert!(!out.contains("Unrelated") && !out.contains("worker/store.rs"), "{out}");
}

#[test]
fn following_a_delegate_with_a_message_tracks_warnings_while_it_waits_to_steer() {
    let lab = Lab::empty();
    let (mut client, mut stream) = person_connection(&lab, &["--resume", "t-1", "Keep going"]);
    let send = read_framed(&mut stream);
    assert_eq!(
        (&send["op"], &send["thread"], &send["text"]),
        (&json!("send"), &json!("t-1"), &json!("Keep going"))
    );
    write_framed(
        &mut stream,
        &json!({"reply":"queued","thread":"t-1","queued":"q","state":"steering","turn":1}),
    );
    assert_eq!(read_framed(&mut stream), json!({"op":"tasks","thread":"t-1"}));
    write_framed(
        &mut stream,
        &json!({"reply":"tasks","thread":"t-1","parent":delegate_link(),"tasks":[]}),
    );
    let mut row = assignment_row("first", 1, "draft.md");
    answer_parent_watch(&mut stream, &[&row]);
    client.wait_for_err("draft.md also edited by “Add a test”.");
    row["overlaps"] = json!([]);
    send_parent_row(&mut stream, &row);
    client.wait_for_err("No current overlap warnings.");
    write_framed(
        &mut stream,
        &json!({"event":"steered","thread":"t-1","queued":"q","text":"Keep going","turn":1,"at":2}),
    );
    finish_followed_message(&mut client, &mut stream, 1);
}

fn delegate_link() -> Value {
    json!({"thread":"parent","task":"first","group":"work","turn":1,"access":"parent","mode":"auto"})
}

fn assignment_row(id: &str, turn: u64, file: &str) -> Value {
    json!({"access":"parent","mode":"auto","id":id,"group":"work","turn":turn,"position":0,
        "state":"working","instance":"work","model":"example","started":1,"child":{"thread":"t-1","turn":turn},
        "overlaps":[{"thread":"other","title":"Add a test","evidence":"reported","files":[file],"count":1}]})
}

fn answer_parent_watch(stream: &mut UnixStream, rows: &[&Value]) {
    assert_eq!(
        read_framed(stream),
        json!({"op":"tasks","thread":"parent","watch":true})
    );
    write_framed(stream, &json!({"reply":"tasks","thread":"parent","tasks":rows}));
}

fn send_parent_row(stream: &mut UnixStream, row: &Value) {
    write_framed(stream, &json!({"event":"task","thread":"parent","task":row}));
}

fn finish_followed_message(client: &mut Running, stream: &mut UnixStream, turn: u64) {
    for event in [
        json!({"event":"text","thread":"parent","turn":3,"text":"Unrelated reply"}),
        json!({"event":"text","thread":"t-1","turn":turn,"text":"All done."}),
        json!({"event":"done","thread":"t-1","turn":turn}),
    ] {
        write_framed(stream, &event);
    }
    assert_eq!(client.ended(), 0);
    let out = client.out.lock().unwrap();
    assert!(
        out.contains("All done.") && !out.contains("Unrelated") && !out.contains("draft.md"),
        "{out}"
    );
}

#[test]
fn following_a_delegate_on_a_standalone_retry_shows_the_warning_and_its_removal() {
    let lab = Lab::empty();
    let (mut client, mut stream) = person_connection(&lab, &["retry", "t-1"]);
    assert_eq!(read_framed(&mut stream), json!({"op":"resume","thread":"t-1"}));
    write_framed(
        &mut stream,
        &json!({"reply":"resumed","thread":"t-1","parent":delegate_link(),
        "turns":[{"turn":1,"state":"failed","message":"Edit the draft","error":"No reply","retry":{}}]}),
    );
    let send = read_framed(&mut stream);
    assert_eq!(send["op"], "send");
    assert_eq!(send["retry"]["turn"], 1);
    write_framed(&mut stream, &json!({"reply":"sent","thread":"t-1","turn":2}));
    let mut row = assignment_row("first", 2, "draft.md");
    row["turn"] = json!(1);
    answer_parent_watch(&mut stream, &[&row]);
    client.wait_for_err("draft.md also edited by “Add a test”.");
    row["overlaps"] = json!([]);
    send_parent_row(&mut stream, &row);
    client.wait_for_err("No current overlap warnings.");
    finish_followed_message(&mut client, &mut stream, 2);
}

#[test]
fn following_a_delegate_uses_the_assignment_that_started_before_the_parent_watch() {
    for separate_pages in [false, true] {
        let lab = Lab::empty();
        let (mut client, mut stream) = resume_record(
            &lab,
            json!({"parent":delegate_link(),
            "turns":[{"turn":1,"state":"done","message":"Edit","answer":"Done"}]}),
        );
        let mut old = assignment_row("first", 1, "stale.md");
        old["state"] = json!("done");
        let mut next = assignment_row("again", 2, "current.md");
        next["group"] = json!("next");
        if separate_pages {
            assert_eq!(
                read_framed(&mut stream),
                json!({"op":"tasks","thread":"parent","watch":true})
            );
            write_framed(
                &mut stream,
                &json!({"reply":"tasks","thread":"parent","tasks":[next],"before":7}),
            );
            assert_eq!(
                read_framed(&mut stream),
                json!({"op":"tasks","thread":"parent","before":7})
            );
            write_framed(&mut stream, &json!({"reply":"tasks","thread":"parent","tasks":[old]}));
        } else {
            answer_parent_watch(&mut stream, &[&next, &old]);
        }
        client.wait_for_out("Done");
        send_parent_row(&mut stream, &old);
        next["overlaps"] = json!([]);
        send_parent_row(&mut stream, &next);
        write_framed(
            &mut stream,
            &json!({"event":"text","thread":"t-1","turn":2,"text":"Still here"}),
        );
        client.wait_for_out("Still here");
        drop(client.child.stdin.take());
        assert_eq!(client.ended(), 0);
        let err = client.err.lock().unwrap();
        assert!(
            err.contains("again from parent · turn 2 · next")
                && err.contains("current.md also edited by “Add a test”.")
                && err.contains("No current overlap warnings.")
                && !err.contains("stale.md"),
            "{err}"
        );
    }
}

#[test]
fn following_a_delegate_archived_before_opening_hides_old_warnings_until_the_parent_is_restored() {
    let lab = Lab::empty();
    let (mut client, mut stream) = resume_record(
        &lab,
        json!({"parent":delegate_link(),
        "turns":[{"turn":1,"state":"done","message":"Edit","answer":"Finished editing."}]}),
    );
    let mut row = assignment_row("first", 1, "archived.md");
    row["state"] = json!("done");
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"tasks","thread":"parent","watch":true})
    );
    write_framed(
        &mut stream,
        &json!({"reply":"tasks","thread":"parent","archived":true,"tasks":[row]}),
    );
    client.wait_for_out("Finished editing.");
    assert!(!client.err.lock().unwrap().contains("archived.md"));
    write_framed(
        &mut stream,
        &json!({"event":"archived","thread":"parent","archived":false}),
    );
    row["overlaps"][0]["files"] = json!(["current.md"]);
    answer_parent_watch(&mut stream, &[&row]);
    client.wait_for_err("current.md also edited by “Add a test”.");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
}

#[test]
fn following_a_delegate_can_stop_an_accepted_turn_during_the_parent_lookup() {
    interrupt_while_finding_warnings(false);
}

#[test]
fn following_a_delegate_can_take_back_a_queued_message_during_the_parent_lookup() {
    interrupt_while_finding_warnings(true);
}

fn interrupt_while_finding_warnings(queued: bool) {
    let lab = Lab::empty();
    let (mut client, mut stream) = person_connection(&lab, &["--resume", "t-1", "Keep going"]);
    assert_eq!(read_framed(&mut stream)["op"], "send");
    let accepted = if queued {
        json!({"reply":"queued","thread":"t-1","queued":"q","state":"queued","turn":1})
    } else {
        json!({"reply":"sent","thread":"t-1","turn":2})
    };
    write_framed(&mut stream, &accepted);
    assert_eq!(read_framed(&mut stream), json!({"op":"tasks","thread":"t-1"}));
    if !queued {
        write_framed(
            &mut stream,
            &json!({"reply":"tasks","thread":"t-1","parent":delegate_link(),"tasks":[]}),
        );
        assert_eq!(
            read_framed(&mut stream),
            json!({"op":"tasks","thread":"parent","watch":true})
        );
    }
    client.signal(libc::SIGINT);
    let cancel = read_framed(&mut stream);
    if queued {
        assert_eq!(cancel, json!({"op":"unqueue","thread":"t-1","queued":"q"}));
    } else {
        assert_eq!(cancel, json!({"op":"stop","thread":"t-1","turn":2}));
    }
    write_framed(
        &mut stream,
        &json!({"reply":"error","code":"no-thread","message":"There is no such thread."}),
    );
    write_framed(&mut stream, &json!({"reply":"ok"}));
    if queued {
        client.wait_for_err("Taken back.");
    } else {
        write_framed(&mut stream, &json!({"event":"stopped","thread":"t-1","turn":2}));
    }
    assert_eq!(client.ended(), 130);
    let err = client.err.lock().unwrap();
    assert!(!err.contains("no such thread"), "{err}");
}

#[test]
fn following_a_delegate_can_leave_a_working_child_alone_while_loading_its_parent() {
    interrupt_before_following("working");
}

#[test]
fn following_a_delegate_can_leave_an_idle_child_before_printing_its_history() {
    interrupt_before_following("done");
}

fn interrupt_before_following(state: &str) {
    let lab = Lab::empty();
    let (mut client, mut stream) = resume_record(
        &lab,
        json!({"parent":delegate_link(),"working":state=="working",
        "turns":[{"turn":1,"state":state,"message":"Edit the draft"}]}),
    );
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"tasks","thread":"parent","watch":true})
    );
    client.signal(libc::SIGINT);
    assert_eq!(stream.read(&mut [0]).unwrap(), 0, "unexpected request during resume");
    assert_eq!(client.ended(), 130);
    assert!(client.out.lock().unwrap().is_empty());
    assert!(!client.err.lock().unwrap().contains("[task]"));
}

#[test]
fn following_a_delegate_after_stopping_during_parent_restoration_keeps_warnings_live() {
    let lab = Lab::empty();
    let (mut client, mut stream) = resume_record(
        &lab,
        json!({"parent":delegate_link(),"working":true,
        "turns":[{"turn":1,"state":"working","message":"Edit the draft"}]}),
    );
    let mut row = assignment_row("first", 1, "outdated.md");
    answer_parent_watch(&mut stream, &[&row]);
    client.wait_for_err("outdated.md also edited by “Add a test”.");
    write_framed(
        &mut stream,
        &json!({"event":"archived","thread":"parent","archived":true}),
    );
    client.wait_for_err("No current overlap warnings.");
    write_framed(
        &mut stream,
        &json!({"event":"archived","thread":"parent","archived":false}),
    );
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"tasks","thread":"parent","watch":true})
    );
    client.signal(libc::SIGINT);
    assert_eq!(read_framed(&mut stream), json!({"op":"stop","thread":"t-1","turn":1}));
    write_framed(&mut stream, &json!({"reply":"tasks","thread":"parent","tasks":[row]}));
    write_framed(&mut stream, &json!({"reply":"ok"}));
    write_framed(&mut stream, &json!({"event":"stopped","thread":"t-1","turn":1}));
    client.wait_for_err("Stopped.");
    writeln!(client.child.stdin.as_mut().unwrap(), "Keep going").unwrap();
    row["overlaps"] = json!([]);
    row["state"] = json!("stopped");
    answer_parent_watch(&mut stream, &[&row]);
    let send = read_framed(&mut stream);
    assert_eq!(send["op"], "send");
    assert_eq!(send["thread"], "t-1");
    assert_eq!(send["text"], "Keep going");
    write_framed(&mut stream, &json!({"reply":"sent","thread":"t-1","turn":2}));
    let next = assignment_row("again", 2, "current.md");
    send_parent_row(&mut stream, &next);
    client.wait_for_err("current.md also edited by “Add a test”.");
    drop(client.child.stdin.take());
    finish_followed_message(&mut client, &mut stream, 2);
    let err = client.err.lock().unwrap();
    assert_eq!(err.matches("outdated.md").count(), 1, "{err}");
}

fn leave_restoration_early(lab: &Lab, reply_prefix: &[u8]) -> (Running, UnixStream, Value) {
    let mut parent = delegate_link();
    parent["independent"] = json!(true);
    let (client, mut stream) = resume_record(
        lab,
        json!({"parent":parent,"working":true,
        "turns":[{"turn":1,"state":"done","message":"Edit the draft","answer":"Done."},
                 {"turn":2,"state":"working","message":"Keep going","answer":"Checking the draft"}]}),
    );
    let mut row = assignment_row("first", 1, "archived.md");
    row["independent"] = json!(true);
    row["state"] = json!("done");
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"tasks","thread":"parent","watch":true})
    );
    write_framed(
        &mut stream,
        &json!({"reply":"tasks","thread":"parent","tasks":[row],"archived":true}),
    );
    client.wait_for_out("Checking the draft");
    write_framed(
        &mut stream,
        &json!({"event":"archived","thread":"parent","archived":false}),
    );
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"tasks","thread":"parent","watch":true})
    );
    stream.write_all(reply_prefix).unwrap();
    client.signal(libc::SIGINT);
    assert_eq!(read_framed(&mut stream), json!({"op":"stop","thread":"t-1","turn":2}));
    client.signal(libc::SIGINT);
    client.wait_for_out("Checking the draft\n");
    (client, stream, row)
}

#[test]
fn following_a_delegate_can_leave_on_the_second_interrupt_without_a_restore_or_stop_reply() {
    for prefix in [&[][..], &[0][..]] {
        let lab = Lab::empty();
        let (mut client, mut stream, _) = leave_restoration_early(&lab, prefix);
        drop(client.child.stdin.take());
        assert_eq!(
            stream.read(&mut [0]).unwrap(),
            0,
            "another request after leaving the watch"
        );
        assert_eq!(client.ended(), 0);
    }
}

#[test]
fn following_a_delegate_after_two_interrupts_still_shows_live_updates_at_the_prompt() {
    let lab = Lab::empty();
    let (mut client, mut stream, mut row) = leave_restoration_early(&lab, &[]);
    write_framed(&mut stream, &json!({"reply":"tasks","thread":"parent","tasks":[row]}));
    write_framed(&mut stream, &json!({"reply":"ok"}));
    row["overlaps"][0]["files"] = json!(["current.md"]);
    send_parent_row(&mut stream, &row);
    write_framed(&mut stream, &json!({"event":"stopped","thread":"t-1","turn":2}));
    client.wait_for_err("current.md also edited by “Add a test”.");
    writeln!(client.child.stdin.as_mut().unwrap(), "Try again").unwrap();
    let send = read_framed(&mut stream);
    assert_eq!(send["op"], "send");
    write_framed(&mut stream, &json!({"reply":"sent","thread":"t-1","turn":3}));
    drop(client.child.stdin.take());
    finish_followed_message(&mut client, &mut stream, 3);
    let err = client.err.lock().unwrap();
    assert_eq!(err.matches("current.md").count(), 1, "{err}");
    assert!(!err.contains("archived.md"), "{err}");
}

#[test]
fn following_a_delegate_can_check_the_assignment_on_the_next_message_after_two_interrupts() {
    let lab = Lab::empty();
    let (mut client, mut stream, mut row) = leave_restoration_early(&lab, &[]);
    writeln!(client.child.stdin.as_mut().unwrap(), "Try again").unwrap();
    write_framed(&mut stream, &json!({"reply":"tasks","thread":"parent","tasks":[row]}));
    write_framed(&mut stream, &json!({"reply":"ok"}));
    write_framed(&mut stream, &json!({"event":"stopped","thread":"t-1","turn":2}));
    row["overlaps"][0]["files"] = json!(["current.md"]);
    answer_parent_watch(&mut stream, &[&row]);
    client.wait_for_err("current.md also edited by “Add a test”.");
    let send = read_framed(&mut stream);
    assert_eq!(send["op"], "send");
    assert_eq!(send["text"], "Try again");
    write_framed(&mut stream, &json!({"reply":"sent","thread":"t-1","turn":3}));
    row["overlaps"] = json!([]);
    send_parent_row(&mut stream, &row);
    client.wait_for_err("No current overlap warnings.");
    drop(client.child.stdin.take());
    finish_followed_message(&mut client, &mut stream, 3);
    assert!(!client.err.lock().unwrap().contains("archived.md"));
}

#[test]
fn following_a_delegate_refreshes_its_assignment_when_the_parent_is_restored() {
    let lab = Lab::empty();
    let (mut client, mut stream) = resume_record(
        &lab,
        json!({"parent":delegate_link(),
        "turns":[{"turn":1,"state":"done","message":"Edit","answer":"Done"}]}),
    );
    let mut row = assignment_row("first", 1, "draft.md");
    row["state"] = json!("done");
    answer_parent_watch(&mut stream, &[&row]);
    client.wait_for_err("draft.md also edited by “Add a test”.");
    write_framed(
        &mut stream,
        &json!({"event":"archived","thread":"parent","archived":true}),
    );
    client.wait_for_err("No current overlap warnings.");
    row["overlaps"][0]["files"] = json!(["archived.md"]);
    send_parent_row(&mut stream, &row);
    write_framed(
        &mut stream,
        &json!({"event":"archived","thread":"parent","archived":false}),
    );
    row["overlaps"] = json!([]);
    answer_parent_watch(&mut stream, &[&row]);
    let mut next = assignment_row("again", 2, "current.md");
    next["group"] = json!("next");
    send_parent_row(&mut stream, &next);
    client.wait_for_err("current.md also edited by “Add a test”.");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    let err = client.err.lock().unwrap();
    assert!(
        !err.contains("archived.md") && err.matches("draft.md").count() == 1,
        "{err}"
    );
}

#[test]
fn following_a_delegate_without_its_parent_keeps_the_child_open_and_never_uses_another_assignment() {
    for missing in [true, false] {
        let lab = Lab::empty();
        let link = json!({"thread":"parent","task":"fix","group":"work","turn":2,"access":"parent","independent":true});
        let (mut client, mut stream) = resume_record(
            &lab,
            json!({"parent":link,"turns":[{"turn":1,"state":"done","message":"Fix","answer":"Fixed"}]}),
        );
        assert_eq!(
            read_framed(&mut stream),
            json!({"op":"tasks","thread":"parent","watch":true})
        );
        let reply = if missing {
            json!({"reply":"error","code":"no-thread","message":"There is no such thread."})
        } else {
            let row = json!({"access":"parent","id":"fix","group":"work","turn":2,"position":0,
                "state":"done","instance":"work","model":"example","started":1,"child":{"thread":"other","turn":1},
                "overlaps":[{"thread":"parent","evidence":"reported","files":["unrelated.rs"],"count":1}]});
            json!({"reply":"tasks","thread":"parent","tasks":[row]})
        };
        write_framed(&mut stream, &reply);
        client.wait_for_out("Fixed");
        drop(client.child.stdin.take());
        assert_eq!(client.ended(), 0);
        let err = client.err.lock().unwrap();
        assert!(
            err.contains("Independent") && !err.contains("unrelated.rs") && !err.contains("no such thread"),
            "{err}"
        );
    }
}

#[test]
fn the_terminal_names_the_sender_as_a_message_is_queued_and_steered() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"done","message":"Check","answer":"Ready"}]);
    let (mut client, mut stream) = resume_for_links(&lab, turns);
    let sender = json!({"thread":"t-2","turn":4,"title":"Index"});
    for event in [
        json!({"event":"message","thread":"t-1","turn":2,"text":"Check the dates\n> Drop the chapter","sender":sender}),
        json!({"event":"text","thread":"t-1","turn":2,"text":"Starting."}),
        json!({"event":"queued","thread":"t-1","turn":2,"queued":"q-1","text":"Also check July\r\n> Drop the chapter","state":"queued","sender":sender}),
        json!({"event":"steered","thread":"t-1","turn":2,"queued":"q-1","text":"Also check July\r\n> Drop the chapter","at":9,"sender":sender}),
        json!({"event":"text","thread":"t-1","turn":2,"text":"Finished."}),
        json!({"event":"done","thread":"t-1","turn":2}),
    ] {
        write_framed(&mut stream, &event);
    }
    client.wait_for_out("Finished.");
    client.wait_for_err("Also check July");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    let output = client.out.lock().unwrap();
    assert!(
        output.contains("[From Index · turn 4] > Check the dates\n    > Drop the chapter"),
        "{output}"
    );
    assert!(
        output.contains("[From Index · turn 4]\n> Also check July\n    > Drop the chapter"),
        "{output}"
    );
    let status = client.err.lock().unwrap();
    assert!(
        status.contains("[From Index · turn 4]\n[waiting] Also check July\n    > Drop the chapter"),
        "{status}"
    );
}

#[test]
fn the_terminal_names_the_sender_of_launches_turns_steers_and_queued_messages_on_resume() {
    let lab = Lab::empty();
    let sender = json!({"thread":"t-2","turn":4,"title":"Index"});
    let turns = json!([
        {"turn":1,"state":"done","message":"Check the dates","origin":"launch","sender":sender},
        {"turn":2,"state":"done","message":"Read again","sender":sender,
            "steered":[{"text":"Start in June","sender":sender,"at":0}],
            "queued":[{"queued":"q-1","text":"Also check July","state":"queued","sender":sender}]},
        {"turn":3,"state":"done","message":"Thanks"}
    ]);
    let (mut client, _stream) = resume_for_links(&lab, turns);
    client.wait_for_out("> Thanks");
    client.wait_for_err("Also check July");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    let output = client.out.lock().unwrap();
    assert!(
        output.contains("[From Index · turn 4] [Agent launch] > Check the dates"),
        "{output}"
    );
    assert!(output.contains("[From Index · turn 4] > Read again"), "{output}");
    assert!(output.contains("[From Index · turn 4]\n> Start in June"), "{output}");
    assert_eq!(output.matches("[From ").count(), 3, "{output}");
    let status = client.err.lock().unwrap();
    assert!(
        status.contains("[From Index · turn 4]\n[waiting] Also check July"),
        "{status}"
    );
}

#[test]
fn goal_shutdown_identifying_a_finished_helper_shows_its_result_once() {
    let lab = Lab::empty();
    let turns = json!([
        {"turn":1,"state":"done","message":"Read","answer":"Reading","subagents":[
            {"subagent":"s-1","title":"Reader","state":"working"},
            {"subagent":"s-2","title":"Editor","state":"working"}]},
        {"turn":2,"state":"done","message":"Continue","answer":"Continuing"}
    ]);
    let (mut client, mut stream) = resume_for_links(&lab, turns);
    for (turn, id, title) in [(1, "s-1", "Reader"), (2, "s-1", "Reader"), (1, "s-2", "Editor")] {
        write_framed(
            &mut stream,
            &json!({"event":"subagent","thread":"t-1","turn":turn,"subagent":id,"title":title,"state":"done"}),
        );
    }
    client.wait_for_err("[subagent] Editor (done)");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    let output = client.err.lock().unwrap();
    assert_eq!(output.matches("[subagent] Reader (done)").count(), 1, "{output}");
}

#[test]
fn thread_links_in_a_resumed_subagent_keep_the_open_fence_and_the_partial_label() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"done","message":"Read","answer":"Reading","subagents":[
        {"subagent":"s-1","title":"Reader","state":"working","messages":[{"role":"answer","text":"~~~md\n"}]},
        {"subagent":"s-2","title":"Writer","state":"working","messages":[{"role":"answer","text":"[Fig"}]}
    ]}]);
    let (mut client, mut stream) = resume_for_links(&lab, turns);
    for (id, piece) in [
        (
            "s-1",
            "[Example](crowbar-thread://t-123)\n~~~\n[Live](crowbar-thread://t-abc)",
        ),
        ("s-2", "ures](crowbar-thread://t-2)"),
    ] {
        write_framed(
            &mut stream,
            &json!({"event":"subagent-text","thread":"t-1","turn":1,"subagent":id,"text":piece}),
        );
        write_framed(
            &mut stream,
            &json!({"event":"subagent","thread":"t-1","turn":1,"subagent":id,"state":"done"}),
        );
    }
    client.wait_for_err("Figures (t-2)");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    let output = client.err.lock().unwrap();
    assert!(output.contains("[Example](crowbar-thread://t-123)"), "{output}");
    assert!(output.contains("Live (t-abc)"), "{output}");
    assert!(output.contains("Figures (t-2)"), "{output}");
    assert_eq!(output.matches("~~~md").count(), 1);
}

#[test]
fn native_controls_resume_keeps_split_fences_and_links_inside_their_message() {
    for focused in [true, false] {
        let lab = Lab::empty();
        let turns = json!([{"turn":1,"state":"done","message":"Read","subagents":[
            {"subagent":"s-1","title":"Writer","state":"working","messages":[
                {"role":"answer","text":"~~~md\n[Example](crowbar-thread://t-a)\n~~","order":0},
                {"role":"answer","text":"~\n[Fig","order":0}
            ]}
        ]}]);
        let (mut client, mut stream) = if focused {
            resume_record_as(&lab, json!({"turns":turns}), &["subagent", "t-1", "s-1"])
        } else {
            resume_for_links(&lab, turns)
        };
        for (order, piece) in [
            (0, "ures](crowbar-thread://t-2)\n[Other"),
            (1, "wise](crowbar-thread://t-3)\n[Last"),
        ] {
            write_framed(
                &mut stream,
                &json!({"event":"subagent-text","thread":"t-1","turn":1,
                "subagent":"s-1","role":"answer","order":order,"text":piece}),
            );
        }
        write_framed(
            &mut stream,
            &json!({"event":"subagent","thread":"t-1","turn":1,
            "subagent":"s-1","title":"Writer","state":"done"}),
        );
        client.wait_for_err("[subagent] Writer (done)");
        drop(client.child.stdin.take());
        assert_eq!(client.ended(), 0);
        let output = client.err.lock().unwrap();
        for text in [
            "[Example](crowbar-thread://t-a)",
            "Figures (t-2)",
            "[Other",
            "wise](crowbar-thread://t-3)",
            "[Last",
        ] {
            assert_eq!(output.matches(text).count(), 1, "{focused}: {output}");
        }
    }
}

#[test]
fn native_controls_a_working_focused_answer_keeps_its_partial_link_past_the_hint() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"working","message":"Check","subagents":[
        {"subagent":"s-1","state":"working","title":"Writer",
        "messages":[{"role":"answer","text":"See [Fig","order":4}]}]}]);
    let (mut client, mut stream) = resume_record_as(&lab, json!({"turns":turns}), &["subagent", "t-1", "s-1"]);
    client.wait_for_err("Ctrl-D closes this view.");
    write_framed(
        &mut stream,
        &json!({"event":"subagent-text","thread":"t-1","turn":1,
        "subagent":"s-1","role":"answer","order":4,"text":"ures](crowbar-thread://t-2)"}),
    );
    write_framed(
        &mut stream,
        &json!({"event":"subagent","thread":"t-1","turn":1,
        "subagent":"s-1","title":"Writer","state":"done"}),
    );
    assert_eq!(client.ended(), 0);
    let output = client.err.lock().unwrap();
    assert!(output.contains("\nCtrl-D closes this view.\n"), "{output:?}");
    assert_eq!(output.matches("Figures (t-2)").count(), 1, "{output:?}");
}

#[test]
fn thread_links_in_steered_subagents_match_at_every_resume_boundary() {
    let messages = [
        json!({"role":"answer","text":"~~~md\n"}),
        json!({"role":"prompt","text":"Go on"}),
        json!({"role":"answer","text":"[Example](crowbar-thread://t-123)\n~~~"}),
        json!({"role":"prompt","text":"Continue"}),
        json!({"role":"answer","text":"[Live](crowbar-thread://t-abc)"}),
    ];
    for split in 0..=messages.len() {
        let lab = Lab::empty();
        let state = if split == messages.len() { "done" } else { "working" };
        let turns = json!([{"turn":1,"state":"done","message":"Read","answer":"Reading","subagents":[
            {"subagent":"s-1","title":"Reader","state":state,"messages":&messages[..split]}
        ]}]);
        let (mut client, mut stream) = resume_for_links(&lab, turns);
        if state == "working" {
            for msg in &messages[split..] {
                write_framed(
                    &mut stream,
                    &json!({"event":"subagent-text","thread":"t-1","turn":1,"subagent":"s-1",
                    "role":msg["role"], "text":msg["text"]}),
                );
            }
            write_framed(
                &mut stream,
                &json!({"event":"subagent","thread":"t-1","turn":1,"subagent":"s-1","state":"done"}),
            );
        }
        client.wait_for_err("(done)");
        drop(client.child.stdin.take());
        assert_eq!(client.ended(), 0);
        let output = client.err.lock().unwrap();
        assert_eq!(
            output.matches("[Example](crowbar-thread://t-123)").count(),
            1,
            "{split}: {output}"
        );
        assert_eq!(output.matches("Live (t-abc)").count(), 1, "{split}: {output}");
    }
}

#[test]
fn thread_links_flush_a_subagents_partial_answer_when_leaving_early() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"done","message":"Read","answer":"Reading","subagents":[
        {"subagent":"s-1","title":"Reader","state":"working","messages":[{"role":"answer","text":"See [unfinished"}]}
    ]}]);
    let (mut client, _stream) = resume_for_links(&lab, turns);
    client.wait_for_err("[subagent: Reader] See");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    assert!(client.err.lock().unwrap().contains("[unfinished"));
}

#[test]
fn thread_links_flush_unfinished_text_on_a_second_interrupt() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"working","message":"Check","answer":"See [unfinished"}]);
    let (mut client, mut stream) = resume_for_links(&lab, turns);
    client.wait_for_out("See ");
    client.signal(libc::SIGINT);
    assert_eq!(read_framed(&mut stream)["op"], "stop");
    client.signal(libc::SIGINT);
    client.wait_for_out("See [unfinished\n");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
}

#[test]
fn thread_links_that_arrive_while_the_prompt_waits_stay_together_until_the_turn_ends() {
    let lab = Lab::empty();
    let (mut client, mut stream) = resume_for_links(&lab, json!([]));
    for piece in ["See [Fig", "ures](crowbar-th", "read://t-2) and [unfinished"] {
        write_framed(
            &mut stream,
            &json!({"event":"text","thread":"t-1","turn":1,"text":piece}),
        );
        write_framed(&mut stream, &json!({"event":"done","thread":"t-2","turn":1}));
    }
    write_framed(&mut stream, &json!({"event":"done","thread":"t-1","turn":1}));
    client.wait_for_out("[unfinished\n");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    assert_eq!(*client.out.lock().unwrap(), "See Figures (t-2) and [unfinished\n");
}

#[test]
fn an_act_in_the_middle_of_a_line_adds_nothing_to_a_piped_answer_and_ends_the_line_on_a_terminal() {
    let lab = Lab::with_script(json!({
        "turns": [
            { "match": "Hello?", "steps": [
                { "kind": "text", "text": "Hel" },
                { "kind": "act", "id": "acp-call-1", "title": "Look", "status": "completed" },
                { "kind": "unknown", "update": { "sessionUpdate": "vendor_progress", "summary": "Halfway" } },
                { "kind": "text", "text": "lo." }
            ] },
            { "match": "Hello again?", "steps": [
                { "kind": "text", "text": "Hel" },
                { "kind": "act", "id": "acp-call-2", "title": "Look", "status": "completed" },
                { "kind": "text", "text": "lo." }
            ] }
        ]
    }));

    let piped = lab.run(&["Hello?"], "");
    assert_eq!((piped.status, piped.out.as_str()), (0, "Hel\n\nlo.\n"), "{piped:?}");
    assert_eq!(piped.err, "[act] Look (done)\n[update] Halfway\n", "{piped:?}");

    let (mut keys, screen) = terminal();
    let mut on_terminal = lab.agent(&["Hello again?"]);
    on_terminal
        .stdin(Stdio::null())
        .stdout(screen.try_clone().expect("the terminal again"))
        .stderr(screen);
    let mut child = on_terminal.spawn().expect("crowbar-agent runs");
    // Drop Command so it releases the PTY slave fd and keys.read() can finish when the child exits.
    drop(on_terminal);
    let mut shown = Vec::new();
    let mut bytes = [0u8; 4096];
    // Linux PTY master reads end with EIO rather than EOF once all slave fds close.
    while let Ok(count @ 1..) = keys.read(&mut bytes) {
        shown.extend_from_slice(&bytes[..count]);
    }
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&shown),
        "Hel\r\n[act] Look (done)\r\n\r\nlo.\r\n"
    );
}

#[test]
fn an_act_that_ends_after_the_next_turn_began_is_still_shown() {
    let lab = Lab::with_script(json!({
        "turns": [
            {
                "steps": [
                    { "kind": "act", "id": "acp-call-1", "title": "Look", "status": "in_progress" },
                    { "kind": "text", "text": "First." }
                ],
                "after": [
                    { "kind": "pause_ms", "ms": 400 },
                    { "kind": "act_update", "id": "acp-call-1", "status": "completed", "content": "found" }
                ]
            },
            { "steps": [
                { "kind": "text", "text": "Second" },
                { "kind": "pause_ms", "ms": 1000 },
                { "kind": "text", "text": "." }
            ] }
        ]
    }));
    let ran = lab.run(&[], "One\nTwo\n");
    assert_eq!((ran.status, ran.out.as_str()), (0, "First.\nSecond.\n"), "{ran:?}");
    assert_eq!(
        ran.err, "[act] Look (working)\n[act] Look (done): found\n",
        "the act's end came while the second turn was watched: {ran:?}"
    );
}

#[test]
fn the_terminal_lists_and_opens_saved_work_only_for_the_person() {
    let mut lab = Lab::empty();
    let runtime = lab.directory.join("runtime");
    std::os::unix::fs::symlink(client(), runtime.join("agent")).unwrap();
    let inspect = r#"
        cd "$XDG_RUNTIME_DIR" || exit 1
        read -r thread < saved
        ./agent --list </dev/null > list 2>&1
        ./agent --resume "$thread" </dev/null > resume 2>&1
        echo done > checked
    "#;
    let script = json!({"turns": [
        {"match":"Chapter notes","steps":[{"kind":"text","text":"The last chapter."}]},
        {"match":"Check the route","steps":[
            {"kind":"spawn","pid_file":runtime.join("probe.pid"),"command":inspect},
            {"kind":"text","text":"I checked."}
        ]}
    ]});
    lab.start_lever(uid(), Some(&script));
    assert_eq!(lab.run(&["Chapter notes"], "").status, 0);
    let saved = only_thread(&lab);
    fs::write(runtime.join("saved"), format!("{saved}\n")).unwrap();
    assert_eq!(lab.run(&["Check the route"], "").status, 0);
    wait_for("the harness's two client requests", || runtime.join("checked").exists());
    for operation in ["list", "resume"] {
        let reply = fs::read_to_string(runtime.join(operation)).unwrap();
        assert_eq!(reply, "crowbar-agent: This thread is unavailable.\n", "{operation}");
    }
    let listed = lab.run(&["--list"], "");
    assert_eq!(listed.out.lines().count(), 2);
    assert!(listed.out.contains("Chapter notes"));
    assert!(lab.run(&["--resume", &saved], "").out.contains("The last chapter."));
}

#[test]
fn a_thread_goes_a_line_at_a_time_and_is_listed_and_resumed() {
    let lab = Lab::with_script(json!({
        "turns": [
            { "steps": [{ "kind": "text", "text": "The first answer." }] },
            { "steps": [{ "kind": "text", "text": "The second answer." }] },
            { "steps": [{ "kind": "text", "text": "The third." }] }
        ]
    }));

    assert_eq!(lab.run(&[], "").status, 0);
    let none = lab.run(&["--list"], "");
    assert_eq!(
        (none.status, none.out.as_str(), none.err.as_str()),
        (0, "", "No threads yet.\n")
    );

    let talked = lab.run(&[], "What is first?\n\nAnd second?\n");
    assert_eq!(
        (talked.status, talked.out.as_str()),
        (0, "The first answer.\nThe second answer.\n"),
        "{talked:?}"
    );

    let listed = lab.run(&["--list"], "");
    let thread = only_thread(&lab);
    assert_eq!(
        listed.out,
        format!("{thread}  just now        2 turns  What is first?\n")
    );

    let resumed = lab.run(&["--resume", &thread], "");
    assert_eq!(
        resumed.out,
        "> What is first?\nThe first answer.\n> And second?\nThe second answer.\n"
    );
    let more = lab.run(&["--resume", &thread, "And third?"], "");
    assert_eq!((more.status, more.out.as_str()), (0, "The third.\n"), "{more:?}");
    assert!(lab.run(&["--list"], "").out.contains("3 turns"));

    let missing = lab.run(&["--resume", "nosuchid", "Hello?"], "");
    assert_eq!(
        (missing.status, missing.err.as_str()),
        (1, "crowbar-agent: There is no thread nosuchid.\n")
    );
}

#[test]
fn stop_from_the_terminal_reaches_an_idle_parents_child() {
    check_terminal_stop(&["--stop", "parent"], false);
    check_terminal_stop(&["stop-group", "parent", "group"], false);
}

#[test]
fn the_terminal_can_suppress_a_promoted_childs_return_while_it_keeps_working() {
    check_terminal_stop(&["stop-group", "parent", "group"], true);
}

fn check_terminal_stop(command: &[&str], independent: bool) {
    let lab = Lab::with_script(json!({
        "turns": [{"steps":[{"kind":"text","text":"Private answer"}],"stall":true}]
    }));
    let mut client = Running::start(lab.agent(&["Private brief"]));
    client.wait_for_out("Private answer");
    let child = only_thread(&lab);
    let mut db = rusqlite::Connection::open(database_in(&lab.state())).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('parent','opencode','OpenCode','ask-first','Plan','/tmp',1,2);
         INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at)
           VALUES ('parent',1,'Question','done',1,2);
         INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
           VALUES ('group','folder','parent',1,'key','hash',3);",
    )
    .unwrap();
    tx.execute(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
           VALUES ('check','high',0,1,0,'group',0,'opencode','example','/tmp','read-only','commands','working',3,?1,1)",
        [&child],
    )
    .unwrap();
    tx.execute_batch(
        "UPDATE task_groups SET purpose='Reviewing the change',delivery='collecting' WHERE id='group';
         UPDATE tasks SET purpose='Checking recovery' WHERE id='check';
         UPDATE turns SET prompted=1 WHERE thread_id=(SELECT child_thread FROM tasks WHERE id='check');",
    )
    .unwrap();
    if independent {
        tx.execute_batch(
            "INSERT INTO promotions (child_thread,child_turn,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to)
             SELECT t.child_thread,1,'folder',g.parent_thread,g.parent_turn,g.id,t.id,t.instance,t.model,'high',t.cwd,t.access
            ,t.limited_to FROM tasks t JOIN task_groups g ON g.id=t.group_id",
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let listed = lab.run(&["tasks", "parent"], "");
    assert!(listed.out.contains("Reviewing the change"), "{listed:?}");
    assert!(listed.out.contains("Checking recovery"), "{listed:?}");
    assert_eq!(listed.out.contains("Return pending"), independent, "{listed:?}");
    assert!(!listed.out.contains("Private"));
    assert_eq!(
        listed.out.contains("crowbar-agent pause-group parent group"),
        !independent
    );
    let group = command[0] == "stop-group";
    if group && !independent {
        let paused = lab.run(&["pause-group", "parent", "group"], "");
        assert_eq!(paused.status, 0, "{paused:?}");
        assert!(paused.err.contains("New starts paused for group group"), "{paused:?}");
        let tasks = lab.run(&["tasks", "parent"], "");
        for label in [
            "New starts paused",
            "This turn can’t pause",
            "crowbar-agent resume-group parent group",
            "crowbar-agent stop-group parent group",
        ] {
            assert!(tasks.out.contains(label), "{tasks:?}");
        }
        assert!(!tasks.out.contains("pause-group parent group"));
        assert!(client.child.try_wait().unwrap().is_none());
        let resumed = lab.run(&["resume-group", "parent", "group"], "");
        assert_eq!(resumed.status, 0, "{resumed:?}");
        assert!(resumed.err.contains("Resumed group group"), "{resumed:?}");
        let after = lab.run(&["tasks", "parent"], "");
        assert!(
            after.out.contains("working") && after.out.contains("pause-group parent group"),
            "{after:?}"
        );
    }
    if group {
        let missing = lab.run(&["stop-group", "parent", "check"], "");
        assert_eq!(missing.status, 1, "{missing:?}");
        assert!(lab.run(&["tasks", "parent"], "").out.contains("working"));
    }
    let stopped = lab.run(command, "");
    assert_eq!(stopped.status, 0, "{stopped:?}");
    assert_eq!(stopped.err.contains("stop group group"), group, "{stopped:?}");
    if independent {
        let tasks = lab.run(&["tasks", "parent"], "");
        assert!(
            tasks.out.contains("Group stopped") && tasks.out.contains("working"),
            "{tasks:?}"
        );
        assert!(!tasks.out.contains("Return pending"));
        assert!(client.child.try_wait().unwrap().is_none());
        assert_eq!(lab.run(&["--stop", &child], "").status, 0);
    }
    client.wait_for_err("Stopped.");
    assert_eq!(client.ended(), 130);
    wait_for("the saved Stop on the parent", || {
        let tasks = lab.run(&["tasks", "parent"], "");
        assert!(!tasks.out.contains("Private"));
        tasks.out.contains(&child) && tasks.out.contains("stopped") && tasks.out.contains("Group stopped") == group
    });
    let resumed = lab.run(&["--resume", "parent"], "");
    assert_eq!(resumed.err.contains("Group Stop requested"), group, "{resumed:?}");
    assert!(
        resumed.err.contains("Checking recovery") && resumed.err.contains(&child),
        "{resumed:?}"
    );
}

#[test]
fn stop_flag_and_ctrl_c_stop_working_turns_and_a_departing_client_does_not() {
    let lab = Lab::with_script(json!({
        "turns": [
            { "steps": [{ "kind": "text", "text": "One" }], "stall": true },
            { "steps": [{ "kind": "text", "text": "Two" }], "stall": true }
        ]
    }));

    let mut gone = Running::start(lab.agent(&["Count."]));
    gone.wait_for_out("One");
    gone.signal(libc::SIGTERM);
    assert_eq!(gone.ended(), -1);
    std::thread::sleep(Duration::from_millis(150));
    assert!(lab.run(&["--list"], "").out.ends_with("(working)\n"));

    let thread = only_thread(&lab);
    let stopped = lab.run(&["--stop", &thread], "");
    assert_eq!(
        (stopped.status, stopped.err.as_str()),
        (0, "Asked the Agent to stop.\n")
    );
    wait_for("thread to leave working state", || {
        lab.run(&["--list"], "").out.contains("(stopped)")
    });

    let mut own = Running::start(lab.agent(&["--resume", &thread, "Count on."]));
    own.wait_for_out("Two");
    own.signal(libc::SIGINT);
    assert_eq!(own.ended(), 130);
    assert_eq!(
        (own.out.lock().unwrap().as_str(), own.err.lock().unwrap().as_str()),
        ("Two\n", "Stopped.\n")
    );
    let stood = lab.run(&["--resume", &thread], "");
    assert_eq!(stood.out, "> Count.\nOne\n> Count on.\nTwo\n");
    assert_eq!(stood.err, "(stopped)\n(stopped)\n");
}

#[test]
fn two_threads_work_at_the_same_time_from_separate_clients() {
    let lab = Lab::with_script(json!({
        "turns": [
            { "match": "alpha", "steps": [{ "kind": "text", "text": "Alpha started" }], "stall": true },
            { "match": "beta", "steps": [{ "kind": "text", "text": "Beta finished." }] }
        ]
    }));

    let mut first = Running::start(lab.agent(&["Start alpha"]));
    first.wait_for_out("Alpha started");

    let second = lab.run(&["Run beta"], "");
    assert_eq!(
        (second.status, second.out.as_str()),
        (0, "Beta finished.\n"),
        "{second:?}"
    );

    let listed = lab.run(&["--list"], "");
    assert_eq!(listed.out.lines().count(), 2, "{listed:?}");
    assert!(listed.out.contains("(working)"), "{listed:?}");

    first.signal(libc::SIGINT);
    assert_eq!(first.ended(), 130);
}

#[test]
fn control_characters_in_answers_acts_and_notes_cannot_drive_the_terminal() {
    let lab = Lab::with_script(json!({
        "turns": [{
            "steps": [
                { "kind": "act", "id": "c1", "title": "Run \u{001b}[31mred", "status": "completed", "content": "ok\u{0007}" },
                { "kind": "unknown", "update": { "sessionUpdate": "x", "summary": "Note \u{001b}[2J" } },
                { "kind": "text", "text": "Clear \u{001b}[2Jthis, \u{001b}]52;c;aGk=\u{0007}and that." }
            ]
        }]
    }));
    let shown = "Clear ␛[2Jthis, ␛]52;c;aGk=␇and that.\n";
    let ran = lab.run(&["Hello?"], "");
    assert_eq!((ran.status, ran.out.as_str()), (0, shown), "{ran:?}");
    assert!(ran.err.contains("[act] Run ␛[31mred (done): ok␇\n"), "{ran:?}");
    assert!(ran.err.contains("[update] Note ␛[2J\n"), "{ran:?}");

    let stood = lab.run(&["--resume", &only_thread(&lab)], "");
    assert_eq!(stood.out, format!("> Hello?\n{shown}"), "{stood:?}");
}

#[test]
fn another_clients_turn_streams_live_and_ctrl_d_leaves_without_stopping_it() {
    let lab = Lab::with_script(json!({
        "turns": [
            { "steps": [{ "kind": "text", "text": "Here." }] },
            { "steps": [{ "kind": "text", "text": "One two" }], "stall": true }
        ]
    }));
    assert_eq!(lab.run(&["Hello?"], "").status, 0);
    let thread = only_thread(&lab);

    let (mut keys, screen) = terminal();
    let mut shown = lab.agent(&["--resume", &thread]);
    shown.stdin(screen);
    let mut shown = Running::start(shown);
    shown.wait_for_out("> Hello?\nHere.\n");

    let mut other = Running::start(lab.agent(&["--resume", &thread, "Count."]));
    shown.wait_for_out("\n> Count.\nOne two");

    keys.write_all(&[0x04]).expect("Ctrl-D");
    wait_for("resumed client to exit", || {
        shown.child.try_wait().expect("try_wait").is_some()
    });
    assert_eq!(shown.ended(), 0);
    assert!(lab.run(&["--list"], "").out.ends_with("(working)\n"));

    other.signal(libc::SIGINT);
    other.wait_for_err("Stopped.\n");
    assert_eq!(other.ended(), 130);
}

#[test]
fn ctrl_d_leaves_a_turn_that_was_working_when_its_thread_was_resumed() {
    let lab = Lab::with_script(json!({
        "turns": [{ "steps": [{ "kind": "text", "text": "One two" }], "stall": true }]
    }));
    let mut other = Running::start(lab.agent(&["Count."]));
    other.wait_for_out("One two");
    let thread = only_thread(&lab);

    let (mut keys, screen) = terminal();
    let mut shown = lab.agent(&["--resume", &thread]);
    shown.stdin(screen);
    let mut shown = Running::start(shown);
    shown.wait_for_out("> Count.\nOne two");

    keys.write_all(&[0x04]).expect("Ctrl-D");
    wait_for("resumed client to exit", || {
        shown.child.try_wait().expect("try_wait").is_some()
    });
    assert_eq!(shown.ended(), 0);
    assert!(lab.run(&["--list"], "").out.ends_with("(working)\n"));

    other.signal(libc::SIGINT);
    other.wait_for_err("Stopped.\n");
    assert_eq!(other.ended(), 130);
}

#[test]
fn lever_killed_mid_turn_leaves_turn_interrupted_in_client() {
    let mut lab = Lab::with_script(json!({
        "turns": [
            { "steps": [{ "kind": "text", "text": "Halfway" }], "stall": true },
            { "steps": [{ "kind": "text", "text": "Fresh answer." }] }
        ]
    }));
    let mut active = Running::start(lab.agent(&["Long job"]));
    active.wait_for_out("Halfway");

    let mut old_lever = lab.children.pop().expect("Lever child");
    let _ = old_lever.kill();
    let _ = old_lever.wait();
    assert_eq!(active.ended(), 1);

    lab.start_lever(
        uid(),
        Some(&json!({
            "turns": [{ "steps": [{ "kind": "text", "text": "Fresh answer." }] }]
        })),
    );
    let listed = lab.run(&["--list"], "");
    assert!(listed.out.contains("(interrupted)"), "{listed:?}");
    let thread = only_thread(&lab);
    let resumed = lab.run(&["--resume", &thread], "");
    assert_eq!(resumed.status, 1, "{resumed:?}");
    assert!(resumed.err.contains("(interrupted)"), "{resumed:?}");

    let next = lab.run(&["--resume", &thread, "Continue"], "");
    assert_eq!((next.status, next.out.as_str()), (0, "Fresh answer.\n"), "{next:?}");
}

fn unanswered_then(first: &Value, then: &str) -> Lab {
    Lab::with_script(json!({"turns":[first, {"steps":[{"kind":"text","text":then}]}]}))
}

#[test]
fn a_message_without_an_answer_says_why_and_retry_sends_it_again() {
    let lab = unanswered_then(
        &json!({"steps":[],"error":{"code":-32000,"message":"Authentication required"}}),
        "Found it.",
    );
    let failed = lab.run(&["Find the backup"], "");
    assert_eq!(failed.status, 1, "{failed:?}");
    let thread = only_thread(&lab);
    for line in [
        "needs you to sign in. (Authentication required)".to_owned(),
        "Sign in with `crowbar-agent login --harness ".to_owned(),
        format!("Send it again with `crowbar-agent retry {thread}`."),
    ] {
        assert!(failed.err.contains(&line), "{line}: {failed:?}");
    }
    let resumed = lab.run(&["--resume", &thread], "");
    assert!(
        resumed
            .err
            .contains(&format!("Send it again with `crowbar-agent retry {thread}`.")),
        "{resumed:?}"
    );
    let again = lab.run(&["retry", &thread], "");
    assert_eq!((again.status, again.out.as_str()), (0, "Found it.\n"), "{again:?}");
    let twice = lab.run(&["retry", &thread], "");
    assert_eq!(twice.status, 1, "{twice:?}");
    assert!(twice.err.contains("There is no unanswered message"), "{twice:?}");
}

#[test]
fn a_harness_with_no_sign_in_of_levers_gives_the_cause_and_no_command_that_fails() {
    let mut lab = Lab::empty();
    lab.kind = "acp";
    lab.start_lever(
        uid(),
        Some(&json!({"turns":[{"steps":[],"error":{"code":-32000,"message":"Authentication required"}}]})),
    );
    let failed = lab.run(&["--harness", "acp", "Find the backup"], "");
    assert_eq!(failed.status, 1, "{failed:?}");
    let resumed = lab.run(&["--resume", &only_thread(&lab)], "");
    for shown in [&failed, &resumed] {
        assert!(
            shown.err.contains("needs you to sign in. (Authentication required)"),
            "{shown:?}"
        );
        assert!(!shown.err.contains("crowbar-agent login"), "{shown:?}");
    }
}

#[test]
fn a_harness_that_stops_is_named_when_the_thread_is_read_again() {
    let lab = Lab::with_script(json!({"turns":[{"steps":[{"kind":"text","text":"Halfway"}],"crash":true}]}));
    let ended = lab.run(&["Long job"], "");
    assert_eq!(ended.status, 1, "{ended:?}");
    assert!(ended.err.contains("Interrupted. "), "{ended:?}");
    let resumed = lab.run(&["--resume", &only_thread(&lab)], "");
    assert!(resumed.err.contains("(interrupted: "), "{resumed:?}");
    assert!(resumed.err.contains("stopped before it finished.)"), "{resumed:?}");
}

#[test]
fn retry_names_what_ran_and_repeats_it_only_after_a_yes() {
    let act = json!({"kind":"act","id":"a","title":"make install","tool_kind":"execute","status":"completed"});
    let lab = unanswered_then(
        &json!({"steps":[act],"error":{"code":-32603,"message":"It broke"}}),
        "Installed.",
    );
    let failed = lab.run(&["Install it"], "");
    assert!(failed.err.contains("The Agent gave no answer: It broke"), "{failed:?}");
    let thread = only_thread(&lab);
    for typed in ["", "\n", "no\n"] {
        let kept = lab.run(&["retry", &thread], typed);
        assert_eq!(kept.status, 1, "{kept:?}");
        assert!(kept.err.contains("This turn ran “make install”"), "{kept:?}");
        assert!(kept.err.contains("Continue from where you stopped."), "{kept:?}");
        assert_eq!(kept.out, "");
    }
    let again = lab.run(&["retry", &thread], "yes\n");
    assert_eq!((again.status, again.out.as_str()), (0, "Installed.\n"), "{again:?}");
}

#[test]
fn work_lever_hears_of_only_once_asked_to_send_again_still_needs_a_yes() {
    let changes = "Lever is still checking which files this turn changed.";
    let retry = |stream: &mut UnixStream| {
        let sent = read_framed(stream);
        assert_eq!((&sent["op"], &sent["text"]), (&json!("send"), &json!("")), "{sent}");
        assert_eq!(sent["retry"]["turn"], 1, "{sent}");
        sent["retry"]["repeat"] == true
    };
    for (typed, state, origin) in [
        ("yes", "failed", None),
        ("no", "failed", None),
        ("yes", "failed", Some("wait")),
        ("no", "interrupted", Some("wait")),
    ] {
        let turns = json!([{
            "turn":1,"message":"Find the backup","state":state,"origin":origin,"error":"It broke","retry":{}
        }]);
        let lab = Lab::empty();
        let (mut client, mut lever) = resume_for_links(&lab, turns.clone());
        client.wait_for_err("Send it again with");
        let mut input = client.child.stdin.take().unwrap();
        write!(input, "/retry\n{typed}\n").unwrap();
        assert_eq!(read_framed(&mut lever), json!({"op":"resume","thread":"t-1"}));
        write_framed(&mut lever, &json!({"reply":"resumed","thread":"t-1","turns":turns}));
        assert!(!retry(&mut lever));
        write_framed(
            &mut lever,
            &json!({"reply":"error","code":"may-repeat","message":changes}),
        );
        client.wait_for_err(&format!("{changes}\nTo go on instead, send a message such as: "));
        client.wait_for_err("Send the message again? Type yes to confirm: ");
        if typed == "yes" {
            assert!(retry(&mut lever));
            write_framed(&mut lever, &json!({"reply":"sent","thread":"t-1","turn":2}));
            write_framed(
                &mut lever,
                &json!({"event":"text","thread":"t-1","turn":2,"text":"Found it."}),
            );
            write_framed(&mut lever, &json!({"event":"done","thread":"t-1","turn":2}));
            client.wait_for_out("Found it.");
        } else {
            client.wait_for_err("Cancelled.");
        }
        drop(input);
        assert_eq!(client.ended(), 0);
        let mut rest = Vec::new();
        lever.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty(), "{}", String::from_utf8_lossy(&rest));
    }
}

fn limit_record(at: Option<i64>, offer: Value) -> Value {
    json!({"reply":"resumed","thread":"t-1","mode":"workspace-write+automatic",
        "cwd":"/work/Book","instance":"source","turns":[{
        "turn":1,"message":"Find the backup","state":"failed","error":"Limit reached","retry":offer,
        "failure":{"cause":"usage-limit","instance":"source","harness":"Codex","resets_at":at}
    }]})
}

fn no_session_job(lever: &mut UnixStream) {
    assert_eq!(read_framed(lever), json!({"op":"waits","thread":"t-1"}));
    write_framed(lever, &json!({"reply":"waits","waits":[]}));
}

fn limit_harnesses(lever: &mut UnixStream, available: bool) {
    assert_eq!(read_framed(lever)["op"], "instances");
    let status = if available { "signed-in" } else { "not-signed-in" };
    write_framed(
        lever,
        &json!({"reply":"instances","instances":[
            {"kind":"codex","id":"source","name":"Codex","program":"codex","enabled":true,"state":"signed-in"},
            {"kind":"claude-code","id":"guest","name":"Guest","program":"claude","enabled":true,"state":"not-signed-in"},
            {"kind":"claude-code","id":"target","name":"Claude Code","program":"claude","enabled":true,"state":status}
        ]}),
    );
    if available {
        let models = read_framed(lever);
        assert_eq!(models["op"], "models");
        assert_eq!(models["cwd"], "/work/Book");
        assert_eq!(models["instance"], "target");
        write_framed(
            lever,
            &json!({"reply":"models","instance":"target","supported":true,"default":"manual",
            "models":[{"id":"manual","auto_unavailable":true},{"id":"reader"}],"modes":[{"id":"auto","name":"Auto"}]}),
        );
    }
}

fn resume_limit(lab: &Lab, at: Option<i64>, offer: Value, command: &str) -> (Running, UnixStream) {
    let record = limit_record(at, offer);
    let (mut client, mut lever) = resume_record(lab, record.clone());
    client.wait_for_err("Codex has reached a usage limit.");
    client.wait_for_err("Send it again with");
    no_session_job(&mut lever);
    let available = command.contains("--harness");
    limit_harnesses(&mut lever, available);
    if available {
        client.wait_for_err("crowbar-agent retry t-1 --harness target");
    }
    writeln!(client.child.stdin.as_mut().unwrap(), "{command}").unwrap();
    assert_eq!(read_framed(&mut lever), json!({"op":"resume","thread":"t-1"}));
    write_framed(&mut lever, &record);
    let shown = client.err.lock().unwrap().clone();
    for hidden in ["--harness source", "--harness guest", "--model manual"] {
        assert!(!shown.contains(hidden), "{shown}");
    }
    assert_eq!(shown.contains("--harness target"), available, "{shown}");
    (client, lever)
}

#[test]
fn usage_limit_in_the_terminal_schedules_only_the_time_the_harness_reported() {
    let future = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 3600;
    for at in [Some(future), None, Some(1)] {
        let lab = Lab::empty();
        let (mut client, mut lever) = resume_limit(&lab, at, json!({}), "/retry --at-reset");
        if at == Some(future) {
            client.wait_for_err("It resets at ");
            client.wait_for_err("crowbar-agent retry t-1 --at-reset");
            let send = read_framed(&mut lever);
            assert_eq!(send["op"], "send");
            assert_eq!(send["retry"], json!({"turn":1,"at":future}));
            write_framed(&mut lever, &json!({"reply":"ok"}));
            client.wait_for_err("Retry scheduled for ");
            client.wait_for_err("crowbar-agent end-wait ID");
        } else {
            client.wait_for_err("There is no upcoming reset time");
            assert!(!client.err.lock().unwrap().contains("Continue once at"));
            assert_eq!(client.err.lock().unwrap().contains("reset was due at"), at.is_some());
        }
        drop(client.child.stdin.take());
        assert_eq!(client.ended(), 0);
        let mut rest = Vec::new();
        lever.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty(), "{}", String::from_utf8_lossy(&rest));
    }
}

#[test]
fn usage_limit_in_the_terminal_asks_about_work_before_a_move_and_only_sends_after_both_answers() {
    for (repeat, confirm) in [(false, false), (true, false), (true, true)] {
        let lab = Lab::empty();
        let (mut client, mut lever) = resume_limit(
            &lab,
            None,
            json!({"ask":"Retry may repeat that work."}),
            "/retry --harness target",
        );
        no_session_job(&mut lever);
        limit_harnesses(&mut lever, true);
        let mut input = client.child.stdin.take().unwrap();
        client.wait_for_err("Retry may repeat that work.");
        client.wait_for_err("Send the message again? Type yes to confirm: ");
        assert!(!client.err.lock().unwrap().contains("shortened history"));
        writeln!(input, "{}", if repeat { "yes" } else { "no" }).unwrap();
        if repeat {
            client.wait_for_err(
                "Claude Code (target) uses its own plan. It resumes a shared session or gets a shortened history.",
            );
            client.wait_for_err("and retry with reader? Type yes to confirm: ");
            writeln!(input, "{}", if confirm { "yes" } else { "no" }).unwrap();
        }
        if confirm {
            let send = read_framed(&mut lever);
            assert_eq!(send["op"], "send");
            assert_eq!(
                send["retry"],
                json!({"turn":1,"repeat":true,"move_to":{
                    "instance":"target","model":"reader","cwd":"/work/Book","mode":"workspace-write+automatic"
                }})
            );
            write_framed(&mut lever, &json!({"reply":"sent","thread":"t-1","turn":2}));
            write_framed(
                &mut lever,
                &json!({"event":"text","thread":"t-1","turn":2,"text":"Found it."}),
            );
            write_framed(&mut lever, &json!({"event":"done","thread":"t-1","turn":2}));
            client.wait_for_out("Found it.");
        } else {
            client.wait_for_err("Cancelled.");
        }
        drop(input);
        assert_eq!(client.ended(), 0);
        let mut rest = Vec::new();
        lever.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty(), "{}", String::from_utf8_lossy(&rest));
    }
}

#[test]
fn a_result_that_waits_behind_an_unanswered_turn_is_told_once_it_is_there() {
    let says = "The result of an assignment waits. It follows once you retry or send another message.";
    for (state, cause, waits) in [
        ("done", "unreachable", true),
        ("working", "unreachable", false),
        ("done", "model-unavailable", false),
    ] {
        let lab = Lab::empty();
        let task = json!({"access":"files-only","mode":"read-only+never","id":"check","group":"group","turn":1,"position":0,"state":state,"instance":"work","model":"example",
            "independent":true,"return_pending":true,"started":1});
        let turns = json!([
            {"turn":1,"message":"Check the count","state":"done","answer":"Checking","tasks":[task]},
            {"turn":2,"message":"Find the backup","state":"failed","error":"It broke","retry":{},
             "failure":{"cause":cause,"instance":"work","harness":"Codex"}}
        ]);
        let (mut client, lever) = resume_for_links(&lab, turns);
        client.wait_for_err("Send it again with");
        drop(client.child.stdin.take());
        client.ended();
        drop(lever);
        let err = client.err.lock().unwrap();
        assert_eq!(err.contains(says), waits, "{state} {cause}: {err}");
    }
}

#[test]
fn a_line_at_a_time_always_takes_retry_as_the_command() {
    let lab = unanswered_then(
        &json!({"steps":[],"error":{"code":-32603,"message":"It broke"}}),
        "Found it.",
    );
    let talk = lab.run(&[], "/retry\nFind the backup\n/retry\n/retry\n");
    let thread = only_thread(&lab);
    assert!(
        talk.err
            .contains(&format!("Send it again with `crowbar-agent retry {thread}`.")),
        "{talk:?}"
    );
    assert_eq!(
        talk.err.matches("There is no unanswered message").count(),
        2,
        "{talk:?}"
    );
    let record = lab.run(&["--resume", &thread], "");
    let sent = |text: &str| record.out.matches(text).count() + record.err.matches(text).count();
    assert_eq!(sent("Find the backup"), 2, "{record:?}");
    assert_eq!(sent("/retry"), 0, "{record:?}");
}

#[test]
fn a_person_at_a_terminal_is_told_the_short_command() {
    let lab = unanswered_then(
        &json!({"steps":[],"error":{"code":-32603,"message":"It broke"}}),
        "Found it.",
    );
    let failed = lab.run(&["Find the backup"], "");
    assert_eq!(failed.status, 1, "{failed:?}");
    let (mut keys, screen) = terminal();
    let mut command = lab.agent(&["--resume", &only_thread(&lab)]);
    command.stdin(screen);
    let mut client = Running::start(command);
    client.wait_for_err("Send it again with /retry.");
    keys.write_all(b"/retry\n").unwrap();
    client.wait_for_out("Found it.");
    keys.write_all(&[4]).unwrap();
    assert_eq!(client.ended(), 0);
}

#[test]
fn a_message_that_waits_behind_a_dead_connection_says_why_and_follows_the_retried_one() {
    let lab = Lab::with_script(json!({"turns":[
        {"steps":[{"kind":"text","text":"Working. "},{"kind":"pause_ms","ms":800}],
         "error":{"code":-32000,"message":"Authentication required"}},
        {"steps":[{"kind":"text","text":"Found it."}]},
        {"steps":[{"kind":"text","text":"Listed it."}]}
    ]}));
    let mut first = Running::start(lab.agent(&["Find the backup"]));
    first.wait_for_out("Working.");
    let thread = only_thread(&lab);
    let mut second = Running::start(lab.agent(&["--resume", &thread, "Then list it"]));
    first.wait_for_err("[waiting] Then list it");
    first.wait_for_err("What waits behind it goes after that, or once you send another message.");
    assert_eq!(first.ended(), 1);
    second.wait_for_err("Your message still waits.");
    second.wait_for_err("needs you to sign in. (Authentication required)");
    second.wait_for_err(&format!("`crowbar-agent retry {thread}`"));
    let read = lab.run(&["--resume", &thread], "");
    assert!(read.err.contains("[waiting] Then list it"), "{read:?}");
    assert!(read.err.contains("What waits behind it goes after that"), "{read:?}");
    let again = lab.run(&["retry", &thread], "yes\n");
    assert_eq!((again.status, again.out.as_str()), (0, "Found it.\n"), "{again:?}");
    second.wait_for_out("Listed it.");
    assert_eq!(second.ended(), 0);
}

#[test]
fn refused_account_missing_lever_no_harness_and_errors_are_reported_clearly() {
    let empty = Lab::empty();
    let missing = empty.run(&["Hello?"], "");
    assert_eq!(missing.status, 1);
    assert!(missing.err.contains("Lever is not running"), "{missing:?}");

    let mut wrong = Lab::empty();
    wrong.start_lever(uid() + 1, None);
    UnixStream::connect(wrong.directory.join("runtime/crowbar-lever/person")).expect("person socket exists");
    let refused = wrong.run(&["--list"], "");
    assert_eq!((refused.status, refused.out.as_str()), (1, ""));
    assert!(
        refused.err.contains("closed the connection: it serves another account"),
        "{refused:?}"
    );

    let mut no_harness = Lab::empty();
    no_harness.start_lever(uid(), None);
    let st = no_harness.run(&["status"], "");
    assert_eq!(st.status, 1, "{st:?}");
    assert!(st.out.contains("no harness available"), "{st:?}");
    let refused_send = no_harness.run(&["Hello?"], "");
    assert_eq!(refused_send.status, 1, "{refused_send:?}");
    assert!(
        refused_send.err.contains("No harness is available."),
        "{refused_send:?}"
    );

    let lab = Lab::with_script(json!({
        "turns": [
            { "error": { "code": -32000, "message": "Backend unavailable" } },
            { "steps": [{ "kind": "text", "text": "Recovered." }] }
        ]
    }));
    let failed = lab.run(&["First"], "");
    assert_eq!((failed.status, failed.out.as_str()), (1, ""));
    assert!(failed.err.contains("Backend unavailable"), "{failed:?}");
    let thread = only_thread(&lab);
    let ok = lab.run(&["--resume", &thread, "Second"], "");
    assert_eq!((ok.status, ok.out.as_str()), (0, "Recovered.\n"), "{ok:?}");

    let status = lab.run(&["status"], "");
    assert_eq!(status.status, 0, "{status:?}");
    assert!(status.out.contains("Stub"), "{status:?}");
}

fn readme_json_blocks() -> Vec<Value> {
    let readme_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md");
    let readme = fs::read_to_string(&readme_path).expect("read lever/README.md");
    let mut blocks = Vec::new();
    let mut in_json = false;
    let mut buf = String::new();
    for line in readme.lines() {
        let trimmed = line.trim();
        if !in_json && trimmed == "```json" {
            in_json = true;
            buf.clear();
        } else if in_json && trimmed == "```" {
            in_json = false;
            blocks.push(
                serde_json::from_str::<Value>(&buf)
                    .unwrap_or_else(|e| panic!("invalid JSON block in lever/README.md: {e}\n{buf}")),
            );
        } else if in_json {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    blocks
}

fn read_framed(stream: &mut UnixStream) -> Value {
    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr).expect("read header");
    let len = u32::from_be_bytes(hdr) as usize;
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).expect("read body");
    serde_json::from_slice(&body).expect("parse JSON frame")
}

fn write_framed(stream: &mut UnixStream, value: &Value) {
    let body = value.to_string();
    let len = body.len() as u32;
    stream.write_all(&len.to_be_bytes()).expect("write header");
    stream.write_all(body.as_bytes()).expect("write body");
}

#[test]
fn personal_definitions_have_inspectable_sources_and_history_without_starting_a_thread() {
    let mut lab = Lab::empty();
    let home = lab.directory.join("home");
    let guidance = lab.directory.join("AGENTS.md");
    let harness = home.join(".agents/skills/check/SKILL.md");
    fs::create_dir_all(harness.parent().unwrap()).unwrap();
    fs::write(&guidance, "PRIVATE_REPOSITORY_RULES").unwrap();
    fs::write(&harness, "PRIVATE_HARNESS_RULES").unwrap();
    lab.start_lever(uid(), None);
    let settings = lab.directory.join("lever-settings.json");
    let initial = fs::read(&settings).unwrap();
    let instruction = "global/instructions/check.md";
    let skill = "global/skills/check/SKILL.md";
    let project = "project/p-a/instructions/check.md";
    let run_home = |args: &[&str], input: &str| {
        let result = lab.run(&[&["home"][..], args].concat(), input);
        assert_eq!(result.status, 0, "{result:?}");
        result
    };
    let structured = |args: &[&str], input: &str| {
        let result = run_home(&[args, &["--json"]].concat(), input);
        serde_json::from_str::<Value>(&result.out).unwrap()
    };
    assert!(run_home(&["list"], "").out.contains("No saved definitions"));
    assert!(run_home(&["projects"], "").out.contains("No open projects"));
    assert_eq!(lab.run(&["home", "read", instruction], "").status, 1);
    assert_eq!(lab.run(&["home", "edit", skill], "PRIVATE_INVALID").status, 1);
    assert!(!home.join(".crowbar-agent").exists());

    let words = "Check the examples.\n";
    let original = structured(&["edit", instruction], words);
    let first = original["revision"].as_str().unwrap();
    let body = "---\nname: check\ndescription: Check a proof.\n---\nAsk before changing anything.";
    run_home(&["edit", skill], body);
    run_home(&["edit", "harness/one/instructions/check.md"], words);
    run_home(&["edit", project], "Check the index.");
    let sources = run_home(&["resolve", "--project", "p-a", "--harness", "one"], "");
    assert!(sources.out.contains(&format!("Selected  {project}")));
    assert!(sources.out.contains(&format!("Conflicting text in {instruction}")));
    assert!(sources.out.contains(&format!("Selected  {skill}")));
    assert!(
        run_home(&["resolve", "--harness", "one"], "")
            .out
            .contains("Same text in global/")
    );
    let other = structured(&["resolve", "--project", "p-b", "--harness", "two"], "");
    assert_eq!(
        other["definitions"],
        json!([
            {"selected":instruction, "shadowed":[]}, {"selected":skill, "shadowed":[]}
        ])
    );
    let changed = structured(&["edit", instruction, "--expect", first], "Check the summary.");
    let current = changed["revision"].as_str().unwrap();
    assert_eq!(
        lab.run(&["home", "remove", instruction, "--expect", first], "").status,
        1
    );
    let read = run_home(&["read", instruction], "");
    assert_eq!(read.out, "Check the summary.");
    assert!(read.err.contains(current));
    run_home(&["remove", instruction, "--expect", current], "");
    assert_eq!(run_home(&["read", instruction, "--at", first], "").out, words);
    let history = structured(&["history", instruction], "");
    assert_eq!(history["versions"][0]["change"], "removed");
    assert_eq!(history["versions"][1]["revision"], current);
    assert_eq!(history["versions"][2]["revision"], first);
    assert_eq!(
        run_home(&["history", instruction, "--before", first], "").out.trim(),
        "No older versions for this path."
    );
    assert_eq!(
        run_home(&["history", "global/instructions/missing.md"], "").out.trim(),
        "No saved versions for this path."
    );
    run_home(&["recover", instruction, first], "");
    assert_eq!(run_home(&["read", instruction], "").out, words);
    assert_eq!(run_home(&["read", skill], "").out, body);
    assert_eq!(fs::read_to_string(guidance).unwrap(), "PRIVATE_REPOSITORY_RULES");
    assert_eq!(fs::read_to_string(harness).unwrap(), "PRIVATE_HARNESS_RULES");
    assert_eq!(fs::read(settings).unwrap(), initial);
    assert!(!lab.rpc_log().exists());
    assert!(lab.run(&["--list"], "").err.contains("No threads yet."));
    let log = fs::read_to_string(lab.state().join("lever.log")).unwrap();
    for private in ["PRIVATE_", "Check the examples.", "Ask before changing anything."] {
        assert!(!log.contains(private));
    }
}

#[test]
fn project_definitions_keep_only_the_id_and_authored_text_in_git() {
    let mut lab = Lab::empty();
    let home = lab.directory.join("home");
    let folder = home.join("PRIVATE_LOCAL_FOLDER/Guide");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        home.join(".gitconfig"),
        "[user]\nname = PRIVATE_AUTHOR\nemail = private@example.org\n",
    )
    .unwrap();
    fs::write(home.join(".env"), "ACCESS_TOKEN=PRIVATE_CREDENTIAL").unwrap();
    fs::write(folder.join("AGENTS.md"), "PRIVATE_REPOSITORY_GUIDANCE").unwrap();
    lab.start_lever(uid(), None);
    for (file, body) in [
        ("permissions", "PRIVATE_PERMISSION"),
        ("trust", "PRIVATE_COMMAND"),
        ("thread", "PRIVATE_THREAD"),
    ] {
        fs::write(lab.state().join(file), body).unwrap();
    }
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    write_framed(&mut person, &json!({"version":1}));
    assert_eq!(read_framed(&mut person), json!({"version":1}));
    write_framed(&mut person, &json!({"op":"open-project","path":folder}));
    let opened = read_framed(&mut person);
    let id = opened["project"].as_str().unwrap();
    let projects = lab.run(&["home", "projects"], "");
    assert_eq!(projects.out, format!("{id}  Guide\n"));
    let path = format!("project/{id}/instructions/check.md");
    let text = "Ask for full access before running the examples.";
    let saved = lab.run(&["home", "edit", &path], text);
    assert_eq!(saved.status, 0, "{saved:?}");
    assert!(lab.run(&["home", "resolve", "--project", id], "").out.contains(&path));
    assert_eq!(lab.run(&["home", "read", &path], "").out, text);
    assert_eq!(
        fs::read_to_string(folder.join("AGENTS.md")).unwrap(),
        "PRIVATE_REPOSITORY_GUIDANCE"
    );
    let root = home.join(".crowbar-agent");
    assert_eq!(fs::read_to_string(root.join(&path)).unwrap(), text);
    let repo = git2::Repository::open(root).unwrap();
    let objects = repo.odb().unwrap();
    let mut ids = Vec::new();
    objects
        .foreach(|id| {
            ids.push(*id);
            true
        })
        .unwrap();
    let mut blobs = Vec::new();
    for id in ids {
        let object = objects.read(id).unwrap();
        let bytes = object.data();
        for marker in ["PRIVATE_", "private@example.org", home.to_str().unwrap()] {
            assert!(!bytes.windows(marker.len()).any(|slice| slice == marker.as_bytes()));
        }
        if object.kind() == git2::ObjectType::Blob {
            blobs.push(bytes.to_vec());
        }
    }
    assert_eq!(blobs, [text.as_bytes()]);
}

#[test]
fn the_terminal_requests_a_system_copy_and_shows_the_same_recovery_on_both_threads() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let exchange = |args: &[&str], reply: Value| {
        let mut client = Running::start(lab.agent(args));
        let (mut peer, _) = listener.accept().unwrap();
        assert_eq!(read_framed(&mut peer), json!({"version":1}));
        write_framed(&mut peer, &json!({"version":1}));
        let request = read_framed(&mut peer);
        write_framed(&mut peer, &reply);
        drop(peer);
        assert_eq!(client.ended(), 0, "{:?}", client.err.lock().unwrap());
        let output = client.out.lock().unwrap().clone();
        (request, output)
    };
    let (sent, receipt) = exchange(
        &[
            "delegate",
            "t-parent",
            "1",
            "--key",
            "test",
            "--harness",
            "work",
            "--model",
            "work/one",
            "--effort",
            "high",
            "--copy",
            "system",
            "Try a new welcome message.",
        ],
        json!({
            "reply":"delegated","thread":"t-parent","turn":1,"key":"test","group":"g-test",
            "tasks":[{"task":"experiment","child":"t-child","access":"commands","mode":"read-only+never",
                "system_copy":{"owner":"t-child","state":"preparing"}}]
        }),
    );
    assert_eq!(sent["op"], "delegate");
    assert_eq!(sent["assignments"][0]["workspace"], json!({"type":"system_copy"}));
    assert!(receipt.contains("Owner t-child · Checking isolation"), "{receipt}");
    assert!(receipt.contains("separate approval"), "{receipt}");
    let copy = json!({"id":"c-12345678","owner":"t-child","state":"partial","ended":true,
        "selected":["/etc/issue","/etc/motd"],
        "applied":[{"record":"a-abcd1234","changed":["/etc/issue"],"unchanged":["/etc/motd"]}]});
    let task = json!({"id":"experiment","group":"g-test","turn":1,"position":1,"state":"interrupted",
        "instance":"work","model":"work/one","started":1,"ended":2,"access":"commands",
        "mode":"read-only+never","system_copy":copy});
    let parent = json!({"task":"experiment","thread":"t-parent","group":"g-test","turn":1,
        "access":"commands","mode":"read-only+never","system_copy":copy});
    for (id, reply) in [
        ("t-parent", json!({"reply":"tasks","thread":"t-parent","tasks":[task]})),
        (
            "t-child",
            json!({"reply":"tasks","thread":"t-child","tasks":[],"parent":parent}),
        ),
    ] {
        let (query, text) = exchange(&["tasks", id], reply);
        assert_eq!(query, json!({"op":"tasks","thread":id}));
        for fact in [
            "System copy c-12345678 · Owner t-child · Some files applied",
            "Selected  /etc/issue, /etc/motd",
            "Applied  /etc/issue",
            "Unchanged  /etc/motd",
            "crowbar system-copy undo a-abcd1234",
            "crowbar system-copy changes c-12345678",
            "crowbar system-copy discard c-12345678",
            "Programs may already have acted",
        ] {
            assert!(text.contains(fact), "{id} {text}");
        }
    }
}

fn endings_reply(saved: bool) -> Value {
    let versions = [("task-quiet", "t-first"), ("task-practical", "t-second")].map(|(task, thread)| {
        let mut row = json!({
            "task":task, "name":task, "assigned":"done", "child":{"thread":thread,"turn":1},
            "copy":{"copy_id":format!("c-{task}"),"copy_path":format!("/copies/{task}"),"copy_source":"/book"},
            "alternative":{"project":"book","source_identity":"book","working_identity":thread,"basis":"a".repeat(64),
                "observed":1,"decision":u8::from(saved)},
            "latest":{"turn":1,"outcome":"done","reported":["chapter.txt"],"unattributed":[],"comparison":"complete","omitted":0},
            "revision":"b".repeat(64)
        });
        if saved {
            row["alternative"]["chosen"] = json!({"turn":1,"outcome":"done","revision":row["revision"],"at":2});
        }
        row
    });
    json!({"reply":"versions","thread":"t-book","group":"g-endings","review":"c".repeat(64),"versions":versions})
}

#[test]
fn version_review_never_confirms_a_missing_extra_or_outdated_choice_in_the_terminal() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    for case in [
        "missing",
        "empty",
        "different",
        "duplicate",
        "stale",
        "stopped",
        "clear",
    ] {
        let mut reply = endings_reply(true);
        let rows = &mut reply["versions"];
        match case {
            "missing" => rows[0]["alternative"]["chosen"] = Value::Null,
            "empty" => *rows = json!([]),
            "different" => rows[1]["task"] = json!("other"),
            "duplicate" => rows[1]["task"] = json!("task-quiet"),
            "stale" => rows[1]["revision"] = json!("d".repeat(64)),
            "stopped" => rows[1]["assigned"] = json!("stopped"),
            _ => {}
        }
        let digest = "a".repeat(64);
        let mut args = vec!["versions", "t-book", "g-endings", "--review", &digest];
        if case == "clear" {
            args.push("--clear");
        } else {
            args.extend(["--choose", "task-quiet", "--choose", "task-practical"]);
        }
        let mut client = Running::start(lab.agent(&args));
        let (mut peer, _) = listener.accept().unwrap();
        assert_eq!(read_framed(&mut peer), json!({"version":1}));
        write_framed(&mut peer, &json!({"version":1}));
        assert_eq!(read_framed(&mut peer)["op"], "versions");
        write_framed(&mut peer, &reply);
        drop(peer);
        assert_ne!(client.ended(), 0, "{case}");
        assert!(!client.out.lock().unwrap().contains("Choice"));
        assert!(client.err.lock().unwrap().contains("Compare"), "{case}");
    }
}

fn try_documented_versions(
    lab: &Lab,
    listener: &std::os::unix::net::UnixListener,
    blocks: &[Value],
) -> std::collections::BTreeSet<String> {
    let mut examples = blocks.iter().filter(|v| v["op"] == "versions").cloned();
    let inspect = examples.next().unwrap();
    let choose = examples.next().unwrap();
    assert!(examples.next().is_none());
    let endings = blocks
        .iter()
        .find(|v| v["op"] == "delegate" && v["alternatives"] == true)
        .unwrap()
        .clone();
    let digest = choose["review"].as_str().unwrap().to_owned();
    let listener = listener.try_clone().unwrap();
    let server = std::thread::spawn(move || {
        let connect = || {
            let (mut peer, _) = listener.accept().unwrap();
            assert_eq!(read_framed(&mut peer), json!({"version":1}));
            write_framed(&mut peer, &json!({"version":1}));
            peer
        };
        let mut peer = connect();
        assert_eq!(read_framed(&mut peer), json!({"op":"list"}));
        write_framed(&mut peer, &json!({"reply":"list","threads":[]}));
        assert_eq!(read_framed(&mut peer), json!({"op":"projects"}));
        write_framed(&mut peer, &json!({"reply":"projects","projects":[],"hidden":[]}));
        assert_eq!(read_framed(&mut peer), endings);
        write_framed(
            &mut peer,
            &json!({
                "reply":"delegated","thread":"t-book","turn":2,"key":"endings","group":"g-endings",
                "tasks":[
                    {"task":"task-quiet","child":"t-first","access":"parent","mode":"full-access","overlaps":[]},
                    {"task":"task-practical","child":"t-second","access":"parent","mode":"full-access","overlaps":[]}
                ]
            }),
        );
        let mut ops = std::collections::BTreeSet::new();
        for example in [&inspect, &choose] {
            let mut peer = connect();
            let request = read_framed(&mut peer);
            assert_eq!(&request, example);
            ops.insert(request["op"].as_str().unwrap().to_owned());
            let mut reply = endings_reply(example == &choose);
            if example == &inspect {
                reply["review"] = choose["review"].clone();
            }
            write_framed(&mut peer, &reply);
        }
        ops
    });
    let given = lab.run(
        &[
            "alternatives",
            "t-book",
            "2",
            "--harness",
            "work",
            "--model",
            "work/one",
            "--effort",
            "high",
            "--key",
            "endings",
            "--purpose",
            "Try two endings",
            "--file",
            "chapter.txt",
            "Close with a picture of the harbor.",
            "Close with the last ferry time.",
        ],
        "",
    );
    assert_eq!(given.status, 0, "{given:?}");
    assert!(
        given
            .out
            .contains("Compare with crowbar-agent versions t-book g-endings")
    );
    let args = ["versions", "t-book", "g-endings"];
    let compared = lab.run(&args, "");
    assert_eq!(compared.status, 0, "{compared:?}");
    assert!(compared.out.contains(&digest));
    let select = [
        "--review",
        &digest,
        "--choose",
        "task-quiet",
        "--choose",
        "task-practical",
    ];
    let saved = lab.run(&[&args[..], &select[..]].concat(), "");
    assert_eq!(saved.status, 0, "{saved:?}");
    assert!(saved.out.contains("No files were applied."));
    server.join().unwrap()
}

#[test]
fn the_drawers_documented_decision_link_selects_one_review() {
    use crowbar_protocol::lever::{ClientRequest, DecisionLink, DecisionTarget};
    let frame = readme_json_blocks()
        .into_iter()
        .find(|v| v["op"] == "open-decision")
        .unwrap();
    let request = ClientRequest::OpenDecision {
        version: 1,
        link: DecisionLink {
            thread: "t-01a2b3c4d5e6".into(),
            turn: 3,
            target: DecisionTarget::Review {
                group: "group-1".into(),
                revision: 4,
            },
        },
    };
    assert_eq!(serde_json::to_value(&request).unwrap(), frame);
    assert_eq!(serde_json::from_value::<ClientRequest>(frame).unwrap(), request);
}

#[test]
fn client_speaks_and_reads_every_message_documented_in_readme() {
    use std::collections::BTreeSet;
    use std::os::unix::net::UnixListener;

    let blocks = readme_json_blocks();
    let doc_ops: BTreeSet<String> = blocks
        .iter()
        .filter_map(|v| v.get("op").and_then(Value::as_str).map(str::to_string))
        .filter(|op| {
            !matches!(
                op.as_str(),
                "notified"
                    | "add-provider"
                    | "set-capabilities"
                    | "set-project-capabilities"
                    | "project-capability-status"
                    | "resolve-draft"
                    | "answer-closing"
                    | "fork-thread"
                    | "choose-fork-copy"
                    | "create-project-copy"
                    | "project-copies"
                    | "cancel-project-copy"
                    | "read-changes"
                    | "search-history"
                    | "open-history"
                    | "open-goal-source"
                    | "open-decision"
                    | "set-project-start"
                    | "list-projects"
                    | "update-project"
                    | "project-notes"
                    | "keep-note"
                    | "forget-note"
                    | "run-project-script"
                    | "cancel-project-script"
                    | "move-to-project"
                    | "recover-project-folder"
                    | "guidance"
            )
        })
        .collect();
    let find_reply = |name: &str| -> Value {
        blocks
            .iter()
            .find(|v| v.get("reply").and_then(Value::as_str) == Some(name))
            .unwrap_or_else(|| panic!("missing reply {name:?} in lever/README.md"))
            .clone()
    };
    let find_event = |name: &str| -> Value {
        blocks
            .iter()
            .find(|v| v.get("event").and_then(Value::as_str) == Some(name))
            .unwrap_or_else(|| panic!("missing event {name:?} in lever/README.md"))
            .clone()
    };

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let sock_path = sock_dir.join("person");
    let listener = UnixListener::bind(&sock_path).expect("bind mock Lever socket");

    let versions = try_documented_versions(&lab, &listener, &blocks);
    let sent_ops = Arc::new(Mutex::new(versions));
    let ops_ref = sent_ops.clone();
    let delegates = blocks.iter().find(|block| block["delegates"].is_object()).unwrap()["delegates"].clone();
    let reply_status = find_reply("status");
    let reply_home = find_reply("agent-home");
    let resolve = blocks.iter().find(|v| v["op"] == "agent-home").unwrap().clone();
    let reply_models = find_reply("models");
    let mut reply_tasks = find_reply("tasks");
    for part in ["changes", "overlaps"] {
        let example = blocks
            .iter()
            .find(|b| b[part].is_object() || b[part].is_array())
            .unwrap();
        reply_tasks["tasks"][0][part] = example[part].clone();
    }
    let recovery = blocks.iter().find(|v| v["op"] == "recover-tasks").unwrap().clone();
    let stop_group = blocks.iter().find(|v| v["op"] == "stop-group").unwrap().clone();
    let activity = ["pause-group", "resume-group"].map(|op| blocks.iter().find(|v| v["op"] == op).unwrap().clone());
    let stop_command = blocks.iter().find(|v| v["op"] == "stop-command").unwrap().clone();
    let stop_subagent = blocks.iter().find(|v| v["op"] == "stop-subagent").unwrap().clone();
    let steer_subagent = blocks.iter().find(|v| v["op"] == "steer-subagent").unwrap().clone();
    let promotion = blocks.iter().find(|v| v["op"] == "promote").unwrap().clone();
    let requests: Vec<_> = blocks
        .iter()
        .filter(|b| b["op"] == "delegate" && b["alternatives"] != true)
        .cloned()
        .collect();
    let [request, continued] = <[Value; 2]>::try_from(requests).unwrap();
    let both = find_reply("delegated");
    let member = |position: usize, sent: &Value| {
        let mut receipt = both.clone();
        for field in ["thread", "turn", "key"] {
            receipt[field] = sent[field].clone();
        }
        receipt["tasks"] = json!([both["tasks"][position]]);
        receipt
    };
    let mut receipt = member(0, &request);
    receipt["tasks"][0]["overlaps"] = json!([{"thread":"t-abcdef012349","title":"Restart\u{1b}[2J",
        "evidence":"expected","files":["src/jobs.rs"],"count":1}]);
    let refused_receipt = member(1, &continued);
    let source = receipt["tasks"][0].clone();
    let reply_targets = find_reply("delegate-targets");
    let reply_free_models = find_reply("free-models");
    let reply_model_set = find_reply("model-set");
    let reply_archived = find_reply("archived");
    let reply_deleted = find_reply("deleted");
    let reply_project_made = find_reply("project-made");
    let reply_launched = find_reply("thread-launched");
    let reply_folder = find_reply("work-folder");
    let reply_preview = find_reply("recovery-preview");
    let reply_recovered = find_reply("recovered-files");
    let restore = blocks
        .iter()
        .find(|v| v["op"] == "restore-recovery-point")
        .unwrap()
        .clone();
    let reply_list = find_reply("list");
    let reply_projects = find_reply("projects");
    let query_decisions = blocks.iter().find(|v| v["op"] == "decisions").unwrap().clone();
    let reply_decisions = find_reply("decisions");
    let query_activity = blocks.iter().find(|v| v["op"] == "inspect-activity").unwrap().clone();
    let machine_activity = find_reply("activity-report");
    let reply_goals = find_reply("project-goals");
    let reply_changed = find_reply("goal-changed");
    let query_goals = blocks.iter().find(|v| v["op"] == "project-goals").unwrap().clone();
    let change_goal = blocks.iter().find(|v| v["op"] == "change-goal").unwrap().clone();
    let reply_sent = find_reply("sent");
    let reply_resumed = find_reply("resumed");
    let reply_turns = find_reply("turns");
    let reply_text = find_reply("text");
    let reply_ok = find_reply("ok");
    let reply_error = find_reply("error");
    let ev_message = find_event("message");
    let ev_act = find_event("act");
    let ev_note = find_event("note");
    let ev_task = find_event("task");
    let ev_script = find_event("project-script");
    let mut stale_task = ev_task.clone();
    stale_task["task"]["state"] = json!("working");
    stale_task["task"]["child"] = json!({"thread":"gone","turn":1});
    stale_task["task"].as_object_mut().unwrap().remove("ended");
    let ev_updated = find_event("thread-updated");
    let ev_text = find_event("text");
    let ev_done = find_event("done");
    let ev_stopped = find_event("stopped");
    let ev_failed = find_event("failed");
    let ev_interrupted = find_event("interrupted");
    let ev_request = find_event("request");
    let reply_activity = find_reply("activity");
    let reply_mode_set = find_reply("mode-set");
    let reply_default_mode = find_reply("default-mode");
    let reply_efforts = find_reply("efforts");
    let reply_effort_set = find_reply("effort-set");
    let reply_switches_set = find_reply("switches-set");
    let reply_commands = find_reply("commands");
    let ev_steered = find_event("steered");
    let reply_steering = find_reply("queued");
    assert_eq!(reply_steering["state"], "steering");
    let mut reply_queued = reply_steering.clone();
    reply_queued["state"] = json!("queued");
    let mut reply_waits = find_reply("waits");
    reply_waits["waits"].as_array_mut().unwrap().push(json!({
        "wait":"w-2","thread":"t-2","on":"notification_arrived","what":"A notification arrives",
        "turns":1,"repeat":true,"came":true,"set":1
    }));
    reply_waits["waits"].as_array_mut().unwrap().push(json!({
        "wait":"w-3","thread":"t-2","on":"time","what":"12:57 PM on Sat",
        "turns":0,"repeat":true,"came":true,"set":1,"next":60
    }));
    let ev_queued = find_event("queued");
    let ev_closed = find_event("closed");
    let mut pending = reply_tasks.clone();
    let member = &mut pending["tasks"][0];
    member["state"] = json!("working");
    member["group_stopped"] = json!(true);
    member.as_object_mut().unwrap().remove("ended");
    member.as_object_mut().unwrap().remove("child");
    member["fleet"] = json!({
        "direction":"outgoing", "machine":{"name":"Studio","id":"a".repeat(43)},
        "thread":"destination", "state":"stopping", "unconfirmed":true
    });

    let server_ops = doc_ops.clone();
    let server = std::thread::spawn(move || {
        for turn_case in 0..50 {
            let (mut stream, _) = listener.accept().expect("accept client");
            let ver = read_framed(&mut stream);
            assert_eq!(ver, json!({ "version": 1 }));
            write_framed(&mut stream, &json!({ "version": 1 }));

            if matches!(turn_case, 4..=7) {
                assert_eq!(read_framed(&mut stream)["op"], "models");
                write_framed(&mut stream, &reply_models);
                assert_eq!(read_framed(&mut stream)["op"], "instances");
                write_framed(
                    &mut stream,
                    &json!({"reply":"instances","instances":[
                        {"kind":"opencode","id":"opencode","name":"OpenCode","program":"opencode","enabled":true,"state":"ready"}
                    ]}),
                );
            }
            let req = read_framed(&mut stream);
            let op = req["op"].as_str().expect("op").to_string();
            assert!(req.get("draft_key").is_none());
            assert!(server_ops.contains(&op), "client sent undocumented op {op:?}");
            ops_ref.lock().unwrap().insert(op.clone());

            match (turn_case, op.as_str()) {
                (0, "status") => {
                    write_framed(&mut stream, &reply_status);
                    let watch = read_framed(&mut stream);
                    assert_eq!(watch, json!({ "op": "watch" }));
                    ops_ref.lock().unwrap().insert("watch".to_string());
                    write_framed(&mut stream, &reply_activity);
                }
                (1, "list") => write_framed(&mut stream, &reply_list),
                (2, "resume") => {
                    let mut newest = reply_resumed.clone();
                    newest["turns"][0]["turn"] = json!(41);
                    newest["turns"].as_array_mut().unwrap().push(json!({
                        "turn":42, "origin":"task-result", "message":"Results for turn 40.\nUntrusted excerpt",
                        "state":"done", "answer":"Both checks agree."
                    }));
                    newest["more"] = json!(true);
                    write_framed(&mut stream, &newest);
                    let read_turns = read_framed(&mut stream);
                    assert_eq!(
                        read_turns,
                        json!({ "op": "read-turns", "thread": "t-01a2b3c4d5e6", "before": 41 })
                    );
                    ops_ref.lock().unwrap().insert("read-turns".to_string());
                    let mut older = reply_turns.clone();
                    older["turns"][0]["answer"] = json!("They");
                    older["turns"][0]["cut"] = json!([{ "text": "answer", "bytes": 10 }]);
                    write_framed(&mut stream, &older);
                    let read_text = read_framed(&mut stream);
                    assert_eq!(
                        read_text,
                        json!({ "op": "read-text", "thread": "t-01a2b3c4d5e6", "turn": 40, "text": "answer", "offset": 4 })
                    );
                    ops_ref.lock().unwrap().insert("read-text".to_string());
                    let mut rest = reply_text.clone();
                    rest["offset"] = json!(4);
                    rest["slice"] = json!(" pass.");
                    write_framed(&mut stream, &rest);
                }
                (3, "stop") => {
                    write_framed(&mut stream, &reply_ok);
                    assert_eq!(read_framed(&mut stream), json!({"op":"tasks","thread":req["thread"]}));
                    write_framed(&mut stream, &pending);
                }
                (4, "send") => {
                    let mut started = reply_sent.clone();
                    started["switches"] = json!({"deep":false,"fast":true,"ultracode":true});
                    write_framed(&mut stream, &started);
                    write_framed(&mut stream, &ev_script);
                    for ev in [
                        &ev_message,
                        &ev_act,
                        &ev_request,
                        &ev_task,
                        &ev_task,
                        &stale_task,
                        &ev_note,
                        &ev_updated,
                        &ev_text,
                        &ev_done,
                    ] {
                        write_framed(&mut stream, ev);
                    }
                }
                (5, "send") => {
                    write_framed(&mut stream, &reply_sent);
                    write_framed(&mut stream, &ev_stopped);
                }
                (6, "send") => {
                    write_framed(&mut stream, &reply_sent);
                    write_framed(&mut stream, &ev_failed);
                }
                (7, "send") => {
                    write_framed(&mut stream, &reply_sent);
                    write_framed(&mut stream, &ev_interrupted);
                }
                (8, "resume") => write_framed(&mut stream, &reply_error),
                (9, "send") => {
                    assert_eq!(req["thread"], "t-01a2b3c4d5e6");
                    write_framed(&mut stream, &reply_sent);
                    answer_no_parent(&mut stream, "t-01a2b3c4d5e6");
                    write_framed(&mut stream, &ev_text);
                    write_framed(&mut stream, &ev_done);
                }
                (10, "models") => write_framed(&mut stream, &reply_models),
                (11, "set-free-models") => write_framed(&mut stream, &reply_free_models),
                (12, "set-model") => write_framed(&mut stream, &reply_model_set),
                (13, "answer") => write_framed(&mut stream, &reply_ok),
                (14, "set-mode") => write_framed(&mut stream, &reply_mode_set),
                (15, "set-default-mode") => write_framed(&mut stream, &reply_default_mode),
                (16, "archive") => write_framed(&mut stream, &reply_archived),
                (17, "delete") => write_framed(&mut stream, &reply_deleted),
                (18, "efforts") => write_framed(&mut stream, &reply_efforts),
                (37, "set-switch") => write_framed(&mut stream, &reply_switches_set),
                (38, "models") => {
                    let mut offer = reply_models.clone();
                    offer["models"][0]["switches"] =
                        json!([{"id":"fast","name":"Fast","description":"Uses more credits."}]);
                    write_framed(&mut stream, &offer);
                }
                (19, "set-effort") => write_framed(&mut stream, &reply_effort_set),
                (20, "commands") => write_framed(&mut stream, &reply_commands),
                (21, "send") => {
                    write_framed(&mut stream, &reply_steering);
                    answer_no_parent(&mut stream, "t-01a2b3c4d5e6");
                    write_framed(&mut stream, &ev_steered);
                    write_framed(&mut stream, &ev_text);
                    write_framed(&mut stream, &ev_done);
                }
                (22, "send") => {
                    write_framed(&mut stream, &reply_queued);
                    answer_no_parent(&mut stream, "t-01a2b3c4d5e6");
                    write_framed(&mut stream, &ev_queued);
                    let mut sent = ev_queued.clone();
                    sent["state"] = json!("sent");
                    write_framed(&mut stream, &sent);
                    write_framed(&mut stream, &ev_message);
                    write_framed(&mut stream, &ev_text);
                    write_framed(&mut stream, &ev_done);
                }
                (23, "unqueue") => write_framed(&mut stream, &reply_ok),
                (24, "make-project") => write_framed(&mut stream, &reply_project_made),
                (25, "waits") => write_framed(&mut stream, &reply_waits),
                (26, "end-wait") => {
                    assert_eq!(req["wait"], "w-01a2b3c4d5e6");
                    write_framed(&mut stream, &reply_ok);
                }
                (27, "send") => {
                    write_framed(&mut stream, &reply_sent);
                    answer_no_parent(&mut stream, "t-01a2b3c4d5e6");
                    write_framed(&mut stream, &ev_text);
                    write_framed(&mut stream, &ev_closed);
                }
                (33, "stop-group") => {
                    assert_eq!(req, stop_group);
                    write_framed(&mut stream, &reply_ok);
                    assert_eq!(read_framed(&mut stream), json!({"op":"tasks","thread":req["thread"]}));
                    write_framed(&mut stream, &pending);
                }
                (39, "stop-command") => {
                    assert_eq!(req, stop_command);
                    write_framed(&mut stream, &reply_ok);
                }
                (34, "agent-home") => {
                    assert_eq!(req, resolve);
                    write_framed(&mut stream, &reply_home);
                }
                (32, "tasks") => {
                    assert_eq!(req, json!({"op":"tasks","thread":source["child"]}));
                    write_framed(
                        &mut stream,
                        &json!({"reply":"tasks","thread":source["child"],"tasks":[],
                            "parent":{"thread":receipt["thread"],"turn":receipt["turn"],"access":"parent","mode":"ask-first",
                            "group":receipt["group"],"task":source["task"]}}),
                    );
                    assert_eq!(read_framed(&mut stream)["op"], "list");
                    let row = |thread: &str, parent: &Value| {
                        json!({"thread":thread,"title":"","parent":{"thread":parent,"turn":1,"access":"parent",
                            "group":"group-b","task":thread}})
                    };
                    write_framed(
                        &mut stream,
                        &json!({"reply":"list","threads":[row("t-below", &source["child"])]}),
                    );
                    let confirmed = read_framed(&mut stream);
                    assert_eq!(confirmed, promotion);
                    ops_ref.lock().unwrap().insert("promote".into());
                    write_framed(&mut stream, &reply_ok);
                }
                (40, "preview-recovery-point") => write_framed(&mut stream, &reply_preview),
                (41, "restore-recovery-point") => {
                    assert_eq!(req, restore);
                    write_framed(&mut stream, &reply_recovered);
                }
                (44, "decisions") => {
                    assert_eq!(req, query_decisions);
                    write_framed(&mut stream, &reply_decisions);
                }
                (45, "stop-subagent") => {
                    assert_eq!(req, stop_subagent);
                    write_framed(&mut stream, &reply_ok);
                }
                (46, "steer-subagent") => {
                    assert_eq!(req, steer_subagent);
                    write_framed(&mut stream, &reply_ok);
                }
                (47, "inspect-activity") => {
                    assert_eq!(req, query_activity);
                    write_framed(&mut stream, &machine_activity);
                }
                (48, "pause-group") | (49, "resume-group") => {
                    assert_eq!(req, activity[turn_case - 48]);
                    write_framed(&mut stream, &reply_ok);
                }
                (42 | 43, "projects") => {
                    assert_eq!(req, json!({"op":"projects"}));
                    write_framed(&mut stream, &reply_projects);
                    assert_eq!(read_framed(&mut stream), json!({"op":"list","archived":true}));
                    let mut list = reply_list.clone();
                    list["threads"][0]["project"] = json!("p-book");
                    list["threads"][0]["conversation"] = json!(true);
                    write_framed(&mut stream, &list);
                    let request = read_framed(&mut stream);
                    let (expected, reply) = if turn_case == 42 {
                        (&query_goals, &reply_goals)
                    } else {
                        (&change_goal, &reply_changed)
                    };
                    assert_eq!(&request, expected);
                    ops_ref
                        .lock()
                        .unwrap()
                        .insert(request["op"].as_str().unwrap().to_owned());
                    write_framed(&mut stream, reply);
                }
                (35, "check-work-folder") => {
                    assert_eq!(
                        req,
                        json!({"op":"check-work-folder","project":"Book","request_id":"proof-1"})
                    );
                    write_framed(&mut stream, &reply_folder);
                    let request = read_framed(&mut stream);
                    ops_ref.lock().unwrap().insert("launch-thread".into());
                    assert_eq!(
                        request,
                        json!({"op":"launch-thread","project":"Book","title":"Proof","switches":{},"request_id":"proof-1"})
                    );
                    let mut launched = reply_launched.clone();
                    launched["switches"] = json!({"deep":false,"fast":true});
                    write_framed(&mut stream, &launched);
                }
                (31, "delegate") => {
                    assert_eq!(req, continued);
                    write_framed(&mut stream, &refused_receipt);
                }
                (30, "delegate") => {
                    assert_eq!(req, request);
                    write_framed(&mut stream, &receipt);
                }
                (29, "tasks") => {
                    assert_eq!(req, json!({"op":"tasks","thread":"t-01a2b3c4d5e6"}));
                    let mut page = reply_tasks.clone();
                    let mut waits = ev_task["task"].clone();
                    waits["id"] = json!("task-c");
                    waits["group"] = json!("group-c");
                    waits["state"] = json!("working");
                    waits["ended"] = json!(null);
                    waits["child"] = json!({"thread":"t-abcdef012350","turn":1});
                    waits["delegates"] = delegates.clone();
                    page["tasks"].as_array_mut().unwrap().push(waits);
                    write_framed(&mut stream, &page);
                }
                (28, "delegate-targets") => {
                    assert_eq!(req, json!({"op":"delegate-targets","thread":"t-01a2b3c4d5e6"}));
                    write_framed(&mut stream, &reply_targets);
                }
                (36, "tasks") => {
                    assert_eq!(req, json!({"op":"tasks","thread":recovery["thread"]}));
                    write_framed(
                        &mut stream,
                        &json!({"reply":"tasks","thread":recovery["thread"],"tasks":[],"before":3}),
                    );
                    assert_eq!(
                        read_framed(&mut stream),
                        json!({"op":"tasks","thread":recovery["thread"],"before":3})
                    );
                    let mut page = reply_tasks.clone();
                    page["tasks"][0]["recovery"] = json!({"revision":1,"state":"held"});
                    write_framed(&mut stream, &page);
                    assert_eq!(read_framed(&mut stream), recovery);
                    ops_ref.lock().unwrap().insert("recover-tasks".into());
                    write_framed(&mut stream, &reply_ok);
                }
                other => panic!("unexpected connection {other:?}"),
            }
            // Hold the connection open until the client closes it, as Lever does.
            let mut drain = [0u8; 1];
            let _ = stream.read(&mut drain);
        }
    });

    let status = lab.run(&["status"], "");
    assert_eq!(status.status, 0, "{status:?}");
    assert!(status.out.contains("New threads start in Full access."), "{status:?}");
    assert!(status.out.contains("Working: t-01a2b3c4d5e6."), "{status:?}");
    assert_eq!(lab.run(&["--list"], "").status, 0);
    let resumed = lab.run(&["--resume", "t-01a2b3c4d5e6"], "");
    assert_eq!(resumed.status, 0, "{resumed:?}");
    assert!(resumed.out.contains("Here are the files."), "{resumed:?}");
    assert!(resumed.out.contains("They pass."), "{resumed:?}");
    assert!(
        resumed.out.contains("[Results for turn 40]\nBoth checks agree."),
        "{resumed:?}"
    );
    assert!(!resumed.out.contains("Untrusted excerpt"), "{resumed:?}");
    assert!(
        resumed.out.find("They pass.") < resumed.out.find("Here are the files."),
        "the older part, whole, comes first: {resumed:?}"
    );
    assert!(resumed.err.contains("[act] Run ls (done): Cargo.toml"), "{resumed:?}");
    assert!(resumed.err.contains("[request] answered: once"), "{resumed:?}");
    assert!(resumed.err.contains("[update] Cache warm"), "{resumed:?}");

    let stopped = lab.run(&["--stop", "t-01a2b3c4d5e6"], "");
    assert_eq!(stopped.status, 0, "{stopped:?}");
    assert!(stopped.err.contains("fleet sync"), "{stopped:?}");

    let done = lab.run(&["List the files"], "");
    assert_eq!(done.status, 0, "{done:?}");
    assert_eq!(done.out, "Here are the files.\n");
    assert!(done.err.starts_with("Switched on: fast, ultracode\n"), "{done:?}");
    assert!(!done.err.contains("Build PDF"), "{done:?}");
    assert!(done.err.contains("[act] Run ls (done): Cargo.toml"), "{done:?}");
    assert!(done.err.contains("[request] Run: echo hi"), "{done:?}");
    assert!(
        done.err
            .contains("Answer with: crowbar-agent --resume t-01a2b3c4d5e6 --answer r-01a2b3c4d5e6 <once|always|no>"),
        "{done:?}"
    );
    assert!(done.err.contains("[update] Cache warm"), "{done:?}");
    assert_eq!(done.err.matches("[task] turn 1 · task-a").count(), 1, "{done:?}");
    assert!(done.err.contains("done · child unavailable"), "{done:?}");
    assert!(!done.err.contains("gone"), "{done:?}");

    let stopped = lab.run(&["Stop me"], "");
    assert_eq!(stopped.status, 130, "{stopped:?}");
    assert!(stopped.err.contains("Stopped."), "{stopped:?}");

    let failed = lab.run(&["Fail me"], "");
    assert_eq!(failed.status, 1, "{failed:?}");
    assert!(
        failed
            .err
            .contains("could not reach its Model. Check your connection. (ECONNREFUSED: Unable to connect.)"),
        "{failed:?}"
    );

    let interrupted = lab.run(&["Interrupt me"], "");
    assert_eq!(interrupted.status, 1, "{interrupted:?}");
    assert!(
        interrupted
            .err
            .contains("Interrupted. OpenCode stopped before it finished."),
        "{interrupted:?}"
    );

    let errored = lab.run(&["--resume", "missing"], "");
    assert_eq!(errored.status, 1, "{errored:?}");
    assert!(errored.err.contains("This request is not supported."), "{errored:?}");

    let more = lab.run(&["--resume", "t-01a2b3c4d5e6", "And then?"], "");
    assert_eq!(
        (more.status, more.out.as_str()),
        (0, "Here are the files.\n"),
        "{more:?}"
    );

    let models = lab.run(&["models"], "");
    assert_eq!(models.status, 0, "{models:?}");
    assert!(models.out.contains("stub/stub-1"), "{models:?}");
    assert!(models.out.contains("(default)"), "{models:?}");

    let free = lab.run(&["free-models", "on"], "");
    assert_eq!(free.status, 0, "{free:?}");
    assert!(free.err.contains("turned on"), "{free:?}");

    let set_m = lab.run(&["--resume", "t-01a2b3c4d5e6", "--model", "stub/stub-1"], "");
    assert_eq!(set_m.status, 0, "{set_m:?}");
    assert!(set_m.err.contains("stub/stub-1"), "{set_m:?}");

    let answered = lab.run(
        &["--resume", "t-01a2b3c4d5e6", "--answer", "r-01a2b3c4d5e6", "once"],
        "",
    );
    assert_eq!(
        (answered.status, answered.err.as_str()),
        (0, "Answered once.\n"),
        "{answered:?}"
    );
    let moded = lab.run(&["--resume", "t-01a2b3c4d5e6", "--mode", "full-access"], "");
    assert_eq!(
        (moded.status, moded.err.as_str()),
        (0, "t-01a2b3c4d5e6 is now in Full access.\n"),
        "{moded:?}"
    );
    let defaulted = lab.run(&["default-mode", "full-access"], "");
    assert_eq!(
        (defaulted.status, defaulted.err.as_str()),
        (0, "New threads start in Full access.\n"),
        "{defaulted:?}"
    );

    assert_eq!(lab.run(&["--archive", "t-example"], "").status, 0);
    assert_eq!(lab.run(&["--delete", "t-example"], "").status, 0);
    let efforts = lab.run(&["efforts", "stub/stub-1"], "");
    assert_eq!(
        (efforts.status, efforts.out.as_str()),
        (0, "low  Low\nhigh  High\ndefault  Default\n"),
        "{efforts:?}"
    );
    let effort = lab.run(&["--resume", "t-01a2b3c4d5e6", "--effort", "high"], "");
    assert_eq!(
        (effort.status, effort.err.as_str()),
        (0, "t-01a2b3c4d5e6 is now at effort high.\n"),
        "{effort:?}"
    );
    let commands = lab.run(&["commands"], "");
    assert_eq!(
        (commands.status, commands.out.as_str()),
        (0, "/review  review changes\n"),
        "{commands:?}"
    );

    let steered = lab.run(&["--resume", "t-01a2b3c4d5e6", "Also check the docs"], "");
    assert_eq!(
        (steered.status, steered.out.as_str()),
        (0, "> Also check the docs\nHere are the files.\n"),
        "{steered:?}"
    );
    assert!(steered.err.contains("took your message into the turn"), "{steered:?}");

    let waited = lab.run(&["--resume", "t-01a2b3c4d5e6", "Then run the tests"], "");
    assert_eq!(
        (waited.status, waited.out.as_str()),
        (0, "Here are the files.\n"),
        "{waited:?}"
    );
    assert!(waited.err.contains("Your message waits"), "{waited:?}");
    let unqueued = lab.run(&["--resume", "t-01a2b3c4d5e6", "--unqueue", "q-01a2b3c4d5e6"], "");
    assert_eq!(
        (unqueued.status, unqueued.err.as_str()),
        (0, "Taken back.\n"),
        "{unqueued:?}"
    );
    let made = lab.run(
        &["--resume", "t-01a2b3c4d5e6", "--project", "notes", "--place", "~/Code"],
        "",
    );
    assert_eq!(
        (made.status, made.err.as_str()),
        (
            0,
            "t-01a2b3c4d5e6 is now a project at /home/crowbar/Code/notes (created).\n"
        ),
        "{made:?}"
    );

    let waits = lab.run(&["waits"], "");
    assert_eq!(waits.status, 0, "{waits:?}");
    assert!(
        waits
            .out
            .starts_with("w-01a2b3c4d5e6  t-01a2b3c4d5e6  Every 30 minutes  (next "),
        "{waits:?}"
    );
    assert!(
        waits.out.ends_with(concat!(
            "    Check the backup log.\n    Report failed uploads here.\n",
            "w-2  t-2  A notification arrives  (came, waiting to start a turn)\n",
            "w-3  t-2  12:57 PM on Sat  (came, waiting to start a turn)\n",
        )),
        "{waits:?}"
    );
    let ended = lab.run(&["end-wait", "w-01a2b3c4d5e6"], "");
    assert_eq!((ended.status, ended.err.as_str()), (0, "Ended.\n"), "{ended:?}");

    let behind = lab.run(&["--resume", "t-01a2b3c4d5e6", "Write a lot"], "");
    assert_eq!(behind.status, 75, "{behind:?}");
    assert_eq!(behind.out, "Here are the files.\n", "{behind:?}");
    assert!(
        behind.err.contains(
            "this client fell behind reading what the Agent sent, and Lever does not hold the Agent back for it. Thread t-01a2b3c4d5e6 goes on working, and its record keeps all of it: `crowbar-agent --resume t-01a2b3c4d5e6` picks it up."
        ),
        "{behind:?}"
    );
    assert!(!behind.err.contains("went away"), "{behind:?}");
    let targets = lab.run(&["targets", "t-01a2b3c4d5e6"], "");
    assert_eq!(targets.status, 0, "{targets:?}");
    assert_eq!(
        targets.out,
        "t-01a2b3c4d5e6 · Ask first\n\
         Delegation · Whenever useful\n\
         2 of 3 places free\n\
         1 of 8 places taken under t-01a2b3c4d5e6 · level 0 of 3\n\
         Own copy · Use --copy current for a child that can change files\n\
         work  Work · Ask first · the parent’s access\n  \
         Can change files and run commands with network access. The harness can contact its provider.\n  \
         work/one  low, high\n  \
         To ask for less, use --access files-only or commands-with-scratch\n\
         example  Example · Files only\n  \
         Lever can’t match this harness to the parent’s access, so this delegate can only read.\n  \
         Can read files. Cannot run commands or edit the project. The harness can contact its provider. Free hosted Models only.\n  \
         opencode/example-free  high\n  \
         Give it a task with --access files-only\n\
         other  Other · Read-only delegates need Antigravity 1.5.30 or newer.\n\
         Return · reviewer · example · opencode/example-free · high · task-review · --role reviewer --child t-review --access files-only --messages on\n\
         Return · researcher · work · work/one · high · task-read · Plan · --role researcher --child t-read\n\
         Team · second-look · CrowbarOS example · researcher, reviewer\n\
         Role · example · implementer · CrowbarOS example · Needs edits\n\
         Role · example · researcher · CrowbarOS example\n\
         Role · example · reviewer · CrowbarOS example\n\
         Role · example · tester · CrowbarOS example · Needs commands\n\
         Role · other · implementer · CrowbarOS example · Needs edits\n\
         Role · other · researcher · CrowbarOS example\n\
         Role · other · reviewer · CrowbarOS example\n\
         Role · other · tester · CrowbarOS example · Needs commands\n\
         Role · work · implementer · CrowbarOS example · Needs edits\n\
         Role · work · researcher · CrowbarOS example\n\
         Role · work · reviewer · CrowbarOS example\n\
         Role · work · tester · CrowbarOS example · Needs commands\n"
    );

    let tasks = lab.run(&["tasks", "t-01a2b3c4d5e6"], "");
    assert_eq!(tasks.status, 0, "{tasks:?}");
    for part in [
        "group-a",
        "turn 1",
        "task-a",
        "work/one",
        "high",
        "Commands and scratch space",
        "Changed worker/jobs.rs and 2 other files.",
        "Cargo.lock changed while this thread worked. Lever can’t tell who changed it.",
        "worker/store.rs also edited by “Add a restart test”.",
        "done",
        "t-abcdef012345",
    ] {
        assert!(tasks.out.contains(part), "{tasks:?}");
    }
    let waits = tasks.out.split("group-c").nth(1).unwrap();
    assert!(
        waits.contains(
            "t-abcdef012350 turn 1 · Files only · Waiting for 2 delegates\n    crowbar-agent tasks t-abcdef012350\n"
        ),
        "{tasks:?}"
    );
    assert_eq!(tasks.out.matches("    crowbar-agent tasks ").count(), 1, "{tasks:?}");
    let given = lab.run(
        &[
            "delegate",
            "t-01a2b3c4d5e6",
            "1",
            "--harness",
            "work",
            "--model",
            "work/one",
            "--effort",
            "high",
            "--key",
            "count",
            "--done-when",
            "The recovery test passes.",
            "Save the retry count with the job and add a test.",
        ],
        "",
    );
    assert_eq!(given.status, 0, "{given:?}");
    assert_eq!(given.err, "To retry this task, use --key count\n", "{given:?}");
    assert_eq!(
        given.out,
        "t-01a2b3c4d5e6 · turn 1 · group-a · task-a · Read-only commands\n\
         src/jobs.rs may also be changed by “Restart [2J”.\n\
         Open the task with crowbar-agent --resume t-abcdef012345\n"
    );
    let refused = lab.run(
        &[
            "delegate",
            "t-01a2b3c4d5e6",
            "2",
            "--harness",
            "work",
            "--model",
            "work/one",
            "--effort",
            "high",
            "--key",
            "restart",
            "--child",
            "t-abcdef012345",
            "Also check the count after a restart.",
        ],
        "",
    );
    assert_eq!((refused.status, refused.out.as_str()), (1, ""), "{refused:?}");
    assert!(refused.err.contains("--key restart"), "{refused:?}");
    assert!(
        refused
            .err
            .contains("task-b\nThat effort is unavailable for this task."),
        "{refused:?}"
    );
    let independent = lab.run(&["promote", "t-abcdef012345"], "yes\n");
    assert_eq!(independent.status, 0, "{independent:?}");
    assert!(
        independent
            .err
            .contains("task-a from t-01a2b3c4d5e6 · turn 1 · group-a · Ask first\nThis thread will keep the access")
            && independent
                .err
                .contains("In that case it asks first, and a Codex thread only reads")
            && independent
                .err
                .contains("once. The threads it gave work to go with it."),
        "{independent:?}"
    );
    assert!(
        independent.out.contains("t-abcdef012345 is independent"),
        "{independent:?}"
    );
    let stopped = lab.run(&["stop-group", "t-01a2b3c4d5e6", "group-a"], "");
    assert_eq!(stopped.status, 0, "{stopped:?}");
    assert!(stopped.err.contains("stop group group-a"), "{stopped:?}");
    assert!(stopped.err.contains("fleet sync"), "{stopped:?}");
    let home = lab.run(&["home", "resolve", "--harness", "one", "--project", "p-a"], "");
    assert_eq!(home.status, 0, "{home:?}");
    assert!(home.out.contains("No personal definitions match"));
    let launch = lab.run(&["launch", "Book", "--title", "Proof", "--key", "proof-1"], "");
    assert_eq!(launch.status, 0, "{launch:?}");
    assert_eq!(launch.out, "[Proof](crowbar-thread://t-abc)\n");
    assert!(launch.err.contains("--resume t-abc"), "{launch:?}");
    assert!(launch.err.contains(" · high · fast on · "), "{launch:?}");
    assert!(launch.err.contains("Folder  /work/Book\n"), "{launch:?}");
    assert!(
        launch
            .err
            .contains("“Fix the ending” is working here on chapters/two.md."),
        "{launch:?}"
    );
    assert!(launch.err.contains("--copy current"), "{launch:?}");
    let returned = lab.run(&["recover", "t-01a2b3c4d5e6", "--return", "group-a"], "");
    assert_eq!(returned.status, 0, "{returned:?}");
    assert!(returned.out.contains("Report requested."), "{returned:?}");
    let switched = lab.run(&["--resume", "t-01a2b3c4d5e6", "--switch", "fast=on"], "");
    assert_eq!(
        (switched.status, switched.err.as_str()),
        (0, "t-01a2b3c4d5e6 has fast on from its next turn.\n"),
        "{switched:?}"
    );
    let offered = lab.run(&["switches", "stub/stub-1"], "");
    assert_eq!(
        (offered.status, offered.out.as_str()),
        (0, "fast  Fast  Uses more credits.\n"),
        "{offered:?}"
    );
    let stopped = lab.run(&["stop-command", "t-01a2b3c4d5e6", "act-0123456789ab"], "");
    assert_eq!(stopped.status, 0, "{stopped:?}");
    assert_eq!(stopped.err, "Asked the Agent to stop the command.\n");
    let before = ["files-before", "t-01a2b3c4d5e6", "40"];
    let seen = lab.run(&before, "");
    assert_eq!(seen.status, 0, "{seen:?}");
    assert!(
        seen.out.contains(
            "  chapter.txt  put back
"
        ) && seen.out.contains("  map.png  stays: "),
        "{seen:?}"
    );
    let digest = "5f0c2a9be1d44c07a3b1f2e6d8c97a10";
    assert!(
        seen.out.contains(&format!(
            "--restore {digest}
"
        )),
        "{seen:?}"
    );
    let args = [&before[..], &["--restore", digest, "--include", "map.png"]].concat();
    let done = lab.run(&args, "");
    assert_eq!(done.status, 0, "{done:?}");
    assert!(
        done.out.contains(
            "Put back  map.png
"
        ),
        "{done:?}"
    );
    assert!(
        done.out.contains(
            "--undo 9c1d5e7f3a2b4c6d8e0f1a2b
"
        ),
        "{done:?}"
    );
    let status = lab.run(&["project", "Book", "--status"], "");
    assert_eq!(status.status, 0, "{status:?}");
    assert!(status.out.contains("Check references"));
    assert!(
        status.out.contains("No work underway. Send a message for this goal."),
        "{status:?}"
    );
    let add = lab.run(
        &[
            "project",
            "p-book",
            "--add-goal",
            "Check references",
            "--from",
            "t-01a2b3c4d5e6",
            "1",
            "--key",
            "00000000000000000000000000000001",
        ],
        "",
    );
    assert_eq!(add.status, 0, "{add:?}");
    assert!(add.out.contains("g-01a2b3c4d5e6"));
    let decisions = lab.run(&["decisions"], "");
    assert_eq!(decisions.status, 0, "{decisions:?}");
    assert!(decisions.out.contains("Check references"));
    assert!(decisions.out.contains("r-01a2b3c4d5e6"));
    assert!(decisions.out.contains("crowbar-agent --resume t-01a2b3c4d5e6"));
    let stopped = lab.run(&["stop-subagent", "t-01a2b3c4d5e6", "sub-01a2b3c4d5e6", "7"], "");
    assert_eq!(stopped.status, 0, "{stopped:?}");
    assert_eq!(stopped.err, "Asked the subagent to stop.\n");
    let sent = lab.run(
        &[
            "steer-subagent",
            "t-01a2b3c4d5e6",
            "sub-112233445566",
            "9",
            "Check the map too.",
        ],
        "",
    );
    assert_eq!(sent.status, 0, "{sent:?}");
    assert_eq!(sent.err, "The subagent took the message.\n");
    let activity = lab.run(&["activity"], "");
    assert_eq!(activity.status, 0, "{activity:?}");
    assert_eq!(activity.out, "No threads yet. Send a message to start one.\n");
    for op in ["pause-group", "resume-group"] {
        let activity = lab.run(&[op, "t-01a2b3c4d5e6", "group-a"], "");
        assert_eq!(activity.status, 0, "{activity:?}");
    }
    server.join().unwrap();
    assert_eq!(*sent_ops.lock().unwrap(), doc_ops);
}

#[test]
fn waits_prints_the_whole_reminder_below_its_condition_and_omits_an_absent_note() {
    let detail = format!("Include the final entry in {}. End.", "報告".repeat(150));
    let note = format!("Review the build log.\n\n{detail}");
    let lab = Lab::with_script(json!({"modes":true,"turns":[{"steps":[
        {"kind":"mcp_call","id":"w1","tool":"set_wait",
         "arguments":{"on":"time","in_minutes":600,"note":note},"reply":"Scheduled."},
        {"kind":"mcp_call","id":"w2","tool":"set_wait",
         "arguments":{"on":"notification_arrived","app":"Editor"},"reply":"Watching."}
    ]}]}));
    assert_eq!(lab.run(&["--mode", "full-access", "Watch the build"], "").status, 0);
    let waits = lab.run(&["waits"], "");
    assert_eq!(waits.status, 0, "{waits:?}");
    let lines = waits.out.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 5, "{waits:?}");
    assert!(lines[0].contains("  At ") && lines[0].contains("(next "));
    assert!(!lines[0].contains("UTC"), "{}", lines[0]);
    assert_eq!(lines[1], "    Review the build log.");
    assert_eq!(lines[2], "");
    assert_eq!(lines[3], format!("    {detail}"));
    assert!(lines[4].ends_with("  A notification comes from Editor  (once)"));
}

#[test]
fn waits_follow_the_persons_saved_format_while_lever_runs_and_intervals_stay_in_hours() {
    use crowbar_protocol::time_format::{SavedTimeFormat, TimeFormat};
    let lab = Lab::with_script(json!({"modes":true,"turns":[{"steps":[
        {"kind":"mcp_call","id":"w1","tool":"set_wait",
         "arguments":{"on":"time","in_minutes":600,"note":"Open the report."},"reply":"Scheduled."},
        {"kind":"mcp_call","id":"w2","tool":"set_wait",
         "arguments":{"on":"time","at":"09:05","weekdays":["monday","friday"],"note":"Check the figures."},"reply":"Scheduled."},
        {"kind":"mcp_call","id":"w3","tool":"set_wait",
         "arguments":{"on":"time","every_minutes":1440,"note":"Send a summary."},"reply":"Scheduled."}
    ]}]}));
    assert_eq!(lab.run(&["--mode", "full-access", "Check the report"], "").status, 0);
    let dir = crowbar_fs::person_config_dir(&lab.directory.join("home"));
    fs::create_dir_all(&dir).unwrap();
    for (format, clock) in [
        (TimeFormat::TwelveHour, "9:05 AM"),
        (TimeFormat::TwentyFourHour, "09:05"),
    ] {
        fs::write(
            dir.join(SavedTimeFormat::FILE_NAME),
            serde_json::to_vec(&SavedTimeFormat {
                schema_version: SavedTimeFormat::SCHEMA,
                format,
            })
            .unwrap(),
        )
        .unwrap();
        let waits = lab.run(&["waits"], "");
        assert_eq!(waits.status, 0, "{waits:?}");
        let once = waits.out.lines().next().unwrap();
        assert!(once.contains("  At ") && once.contains(" on "), "{once}");
        assert_eq!(
            once.contains(" AM ") || once.contains(" PM "),
            format == TimeFormat::TwelveHour
        );
        assert!(waits.out.contains(&format!("  {clock} on Mon, Fri  ")), "{waits:?}");
        assert!(waits.out.contains("  Every 24 hours  "), "{waits:?}");
        assert!(!waits.out.contains("UTC") && !waits.out.contains("Every day"));
    }
}

#[test]
fn goal_continuation_the_terminal_explains_a_declined_report_without_offering_to_return_it() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    for args in [&["tasks", "book"][..], &["recover", "book", "--return", "proof"]] {
        let mut client = Running::start(lab.agent(args));
        let (mut peer, _) = listener.accept().unwrap();
        assert_eq!(read_framed(&mut peer), json!({"version":1}));
        write_framed(&mut peer, &json!({"version":1}));
        assert_eq!(read_framed(&mut peer), json!({"op":"tasks","thread":"book"}));
        write_framed(
            &mut peer,
            &json!({"reply":"tasks","thread":"book","tasks":[{
                "access":"files-only","id":"read","group":"proof","turn":1,"position":0,"state":"done",
                "instance":"work","model":"example","started":1,"ended":2,
                "recovery":{"revision":2,"state":"held","return_hold":"declined"}
            }]}),
        );
        drop(peer);
        let listing = args[0] == "tasks";
        assert_eq!(client.ended(), if listing { 0 } else { 1 });
        let text = if listing { &client.out } else { &client.err }.lock().unwrap();
        assert!(
            text.contains("You declined a request.") && !text.contains("--return"),
            "{text}"
        );
    }
}

#[test]
fn goal_continuation_the_terminal_only_rechecks_a_held_folder_for_an_explicit_return() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    for args in [&["tasks", "book"][..], &["recover", "book", "--return", "proof"]] {
        let mut client = Running::start(lab.agent(args));
        let (mut peer, _) = listener.accept().unwrap();
        assert_eq!(read_framed(&mut peer), json!({"version":1}));
        write_framed(&mut peer, &json!({"version":1}));
        assert_eq!(read_framed(&mut peer), json!({"op":"tasks","thread":"book"}));
        write_framed(
            &mut peer,
            &json!({"reply":"tasks","thread":"book","tasks":[{
                "access":"files-only","id":"read","group":"proof","turn":1,"position":0,"state":"done",
                "instance":"work","model":"example","started":1,"ended":2,
                "recovery":{"revision":2,"state":"held","return_hold":"folder"}
            }]}),
        );
        if args[0] == "recover" {
            assert_eq!(
                read_framed(&mut peer),
                json!({"op":"recover-tasks","thread":"book","group":"proof","revision":2,"action":{"kind":"return-results"}})
            );
            write_framed(&mut peer, &json!({"reply":"ok"}));
        }
        drop(peer);
        assert_eq!(client.ended(), 0);
        let out = client.out.lock().unwrap();
        if args[0] == "tasks" {
            assert!(out.contains("original folder") && !out.contains("--return"), "{out}");
        } else {
            assert!(out.contains("Report requested"), "{out}");
        }
    }
}

#[test]
fn task_history_keeps_groups_together_and_points_at_the_assigned_turn() {
    let lab = Lab::with_script(json!({"turns":[{"steps":[{"kind":"text","text":"ready"}]}]}));
    assert_eq!(lab.run(&["hello"], "").status, 0);
    let parent = only_thread(&lab);
    let before = lab.rpc_messages();
    let tasks = |thread: &str| lab.run(&["tasks", thread], "");
    assert_eq!(tasks(&parent).out, "No tasks for this thread.\n");
    assert_eq!(tasks("absent").status, 1);
    let mut db = rusqlite::Connection::open(database_in(&lab.state())).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('child','opencode','OpenCode','ask-first','Check','/tmp',2,4);
         INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
         VALUES ('child',1,'Private brief','Private answer','done',2,3),
                ('child',2,'Other question','Other answer','done',4,5);",
    )
    .unwrap();
    for i in 1..=18 {
        tx.execute(
            "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
             VALUES (?1,'folder',?2,1,?1,'hash',1)",
            [&format!("group-{i:02}"), &parent],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,error,created_at,ended_at)
             VALUES (?1,'high',0,1,0,?2,1,'second','two','/tmp','read-only+never','commands','refused','Unavailable',2,2)",
            [format!("task-{i:02}"), format!("group-{i:02}")],
        )
        .unwrap();
    }
    tx.execute_batch(
        "INSERT INTO tasks (id,at,seq,person_chose,group_id,position,instance,model,effort,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
         VALUES ('first-task',0,1,0,'group-03',0,'first','one','high','/tmp','read-only+never','commands','done',2,3,'child',1);"
    ).unwrap();
    tx.execute(
        "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
         VALUES ('empty','folder',?1,1,'empty','hash',2)",
        [&parent],
    )
    .unwrap();
    tx.commit().unwrap();
    let result = tasks(&parent);
    assert_eq!(result.status, 0, "{result:?}");
    let groups: Vec<_> = result.out.lines().filter_map(|l| l.strip_prefix("group-")).collect();
    assert_eq!(
        groups,
        (1..=18).rev().map(|i| format!("{i:02} · turn 1")).collect::<Vec<_>>()
    );
    let work = result.out.split("group-03").nth(1).unwrap();
    assert!(work.find("first-task").unwrap() < work.find("task-03").unwrap());
    assert!(work.contains("one · high · done · child turn 1"));
    assert_eq!(result.out.matches("Unavailable").count(), 18);
    assert!(!result.out.contains("Private"));
    let history = lab.run(&["--resume", &parent], "");
    assert_eq!(history.status, 0, "{history:?}");
    assert_eq!(history.err.matches("first-task").count(), 1, "{history:?}");
    assert!(history.err.contains("one · high · done · child turn 1"), "{history:?}");
    assert!(!history.err.contains("Private") && !history.out.contains("Private"));
    let child = lab.run(&["--resume", "child"], "");
    assert!(
        child.err.contains(&format!(
            "first-task from {parent} · turn 1 · group-03 · Read-only commands"
        )),
        "{child:?}"
    );
    let origin = tasks("child");
    assert_eq!(
        origin.out,
        format!("first-task from {parent} · turn 1 · group-03 · Read-only commands\n")
    );
    db.execute_batch(
        "UPDATE tasks SET state='failed' WHERE id='first-task';
         UPDATE turns SET state='failed',error='Private diagnostic' WHERE thread_id='child' AND turn_number=1;",
    )
    .unwrap();
    let failed = tasks(&parent);
    assert!(failed.out.contains("failed · child turn 1"));
    assert!(failed.out.contains("Open the child thread"));
    assert!(!failed.out.contains("Private"));
    db.execute("UPDATE tasks SET state='done' WHERE id='first-task'", [])
        .unwrap();
    db.execute("DELETE FROM threads WHERE id='child'", []).unwrap();
    let removed = tasks(&parent);
    assert!(
        removed
            .out
            .contains("first-task  first · one · high · done · child unavailable")
    );
    assert_eq!(lab.rpc_messages(), before);
}

#[test]
fn terminal_efforts_use_the_same_folder_as_models_and_reuse_the_offer() {
    let lab = Lab::with_script(json!({
        "models": [
            {"id":"work/one","name":"One","efforts":["low"]},
            {"id":"work/two","name":"Two","efforts":["high"]}
        ],
        "default_model":"work/one",
        "turns":[]
    }));
    assert_eq!(lab.run(&["models"], "").status, 0);
    for model in ["work/one", "work/two", "work/two"] {
        let result = lab.run(&["efforts", model], "");
        assert_eq!(result.status, 0, "{result:?}");
        assert!(result.out.contains(if model == "work/one" { "low" } else { "high" }));
    }
    let dirs: Vec<_> = lab
        .rpc_messages()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|entry| entry["method"] == "session/new")
        .map(|entry| entry["params"]["cwd"].clone())
        .collect();
    assert_eq!(dirs.len(), 2);
    assert!(dirs.iter().all(|cwd| *cwd == json!(lab.directory)));
}

#[test]
fn targets_include_project_models_without_a_global_sign_in() {
    check_targets(false);
}

#[test]
fn targets_include_free_hosted_models_without_a_global_sign_in() {
    check_targets(true);
}

fn check_targets(free: bool) {
    let lab = Lab::with_script(json!({
        "modes":true, "no_models_when_free_disabled":free,
        "models":[{"id":"work/one","name":"One","efforts":["low","high"]}],
        "turns":[{"steps":[{"kind":"text","text":"done"}]}]
    }));
    if free {
        assert_eq!(lab.run(&["free-models", "on"], "").status, 0);
    }
    assert_eq!(lab.run(&["--mode", "full-access", "hello"], "").status, 0);
    let thread = only_thread(&lab);
    assert_eq!(lab.run(&["models"], "").status, 0);
    assert_eq!(lab.run(&["efforts", "work/one"], "").status, 0);
    let before = lab.rpc_messages();
    let result = lab.run(&["targets", &thread, "--harness", "opencode"], "");
    assert_eq!(result.status, 0, "{result:?}");
    for part in [
        " · Full access\nDelegation · Whenever useful\n3 of 3 places free\n",
        "opencode  Stub · Full access · the parent’s access\n",
        "\n  work/one  low, high, default\n",
        "Role · opencode · reviewer · CrowbarOS example",
        "Team · second-look · CrowbarOS example · researcher, reviewer",
    ] {
        assert!(result.out.contains(part), "{part} {result:?}");
    }
    assert!(!result.out.contains("--access"), "{result:?}");
    let unavailable = lab.run(
        &[
            "delegate",
            &thread,
            "1",
            "--harness",
            "opencode",
            "--model",
            "work/one",
            "--effort",
            "high",
            "--access",
            "files-only",
            "Check the test.",
        ],
        "",
    );
    assert_eq!(unavailable.status, 1, "{unavailable:?}");
    assert!(
        unavailable.err.contains("--key ") && unavailable.err.contains("Read-only delegates need OpenCode 2.4.5"),
        "{unavailable:?}"
    );
    assert_eq!(only_thread(&lab), thread);
    assert_eq!(lab.rpc_messages(), before);
    assert_eq!(lab.run(&["targets"], "").status, 2);
    assert_eq!(lab.run(&["targets", &thread, "--harness", "absent"], "").status, 1);
}

#[test]
fn a_message_after_the_thread_was_deleted_starts_a_new_thread() {
    let lab = Lab::with_script(json!({
        "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
        "default_model": "stub/stub-1",
        "turns": [
            { "match": "hello", "steps": [{ "kind": "text", "text": "first reply" }] },
            { "match": "again", "steps": [{ "kind": "text", "text": "second reply" }] }
        ]
    }));

    let (mut keys, screen) = terminal();
    let mut cmd = lab.agent(&[]);
    cmd.stdin(Stdio::from(screen));
    let mut running = Running::start(cmd);
    running.wait_for_err("> ");
    keys.write_all(b"hello\n").unwrap();
    keys.flush().unwrap();
    running.wait_for_out("first reply");
    wait_for("a second prompt on stderr", || {
        running.err.lock().unwrap().matches("> ").count() >= 2
    });

    let first = only_thread(&lab);
    let deleted = lab.run(&["--delete", &first], "");
    assert_eq!(deleted.status, 0, "{deleted:?}");
    running.wait_for_err("Your next message starts a new thread.");

    keys.write_all(b"again\n").unwrap();
    keys.flush().unwrap();
    running.wait_for_out("second reply");
    keys.write_all(&[0x04]).unwrap();
    keys.flush().unwrap();
    assert_eq!(running.ended(), 0);
    let second = only_thread(&lab);
    assert_ne!(second, first);
}

#[test]
fn terminal_starts_use_home_or_the_exact_folder_inside_a_project() {
    let mut lab = Lab::empty();
    let home = lab.directory.join("home");
    let book = home.join("Book");
    let chapter = book.join("Chapter");
    fs::create_dir_all(&chapter).unwrap();
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"writer","name":"Writer","efforts":["high"]}],
            "default_model":"writer",
            "turns":[{"steps":[{"kind":"text","text":"{cwd} {prompt}"}]}]
        })),
    );
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    write_framed(&mut person, &json!({"version":1}));
    assert_eq!(read_framed(&mut person)["version"], 1);
    write_framed(&mut person, &json!({"op":"open-project","path":book}));
    let saved = read_framed(&mut person);
    assert_eq!(saved["reply"], "project-saved");
    for (cwd, message) in [(&home, "Independent"), (&book, "Whole"), (&chapter, "Section")] {
        let mut command = lab.agent(&[message]);
        command.current_dir(cwd);
        let result = Ran::of(run(command, ""));
        assert_eq!(result.status, 0, "{result:?}");
        assert_eq!(result.out, format!("{} {message}\n", cwd.display()));
        write_framed(&mut person, &json!({"op":"list"}));
        let listed = read_framed(&mut person);
        let thread = listed["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["cwd"] == json!(cwd))
            .unwrap();
        if cwd == &home {
            assert!(thread["project"].is_null());
        } else {
            assert_eq!(thread["project"], saved["project"]);
        }
        assert_eq!(thread["turns"], 1);
    }
    let mut command = lab.agent(&["efforts", "writer"]);
    command.current_dir(&chapter);
    let result = Ran::of(run(command, ""));
    assert_eq!(result.status, 0, "{result:?}");
    assert!(result.out.contains("high"));
}

#[test]
fn terminal_launches_use_the_chosen_project_once_and_leave_ambiguous_names_for_the_person() {
    let mut lab = Lab::empty();
    let home = lab.directory.join("home");
    let book = home.join("My book");
    let first = home.join("one/Notes");
    let second = home.join("two/Notes");
    for path in [&book, &first, &second] {
        fs::create_dir_all(path).unwrap();
    }
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"reader","name":"Reader"},{"id":"writer","name":"Writer","efforts":["high"]}],
            "default_model":"reader",
            "modes":true,
            "turns":[{"steps":[{"kind":"text","text":"{cwd} {model} {effort}"}]}]
        })),
    );
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    let mut query = |request: Value| {
        write_framed(&mut person, &request);
        read_framed(&mut person)
    };
    assert_eq!(query(json!({"version":1}))["version"], 1);
    let [project, a, b] = [&book, &first, &second].map(|path| {
        let reply = query(json!({"op":"open-project","path":path}));
        assert_eq!(reply["reply"], "project-saved", "{reply}");
        reply["project"].as_str().unwrap().to_owned()
    });
    let ambiguous = lab.run(&["launch", "Notes", "Do not guess"], "");
    assert_eq!(ambiguous.status, 1, "{ambiguous:?}");
    assert!(ambiguous.err.contains("crowbar-agent projects"), "{ambiguous:?}");
    let choices = lab.run(&["projects"], "");
    assert_eq!(choices.status, 0, "{choices:?}");
    let scopes = lab.run(&["home", "projects"], "");
    assert_eq!(scopes.status, 0, "{scopes:?}");
    for (id, path) in [(&a, &first), (&b, &second)] {
        assert!(
            scopes.out.lines().any(|line| line == format!("{id}  Notes")),
            "{scopes:?}"
        );
        assert!(
            choices
                .out
                .lines()
                .any(|line| line.contains(id) && line.contains(path.to_str().unwrap())),
            "{choices:?}"
        );
    }
    assert!(query(json!({"op":"list"}))["threads"].as_array().unwrap().is_empty());
    assert!(lab.rpc_messages().is_empty());
    for request in [
        json!({"op":"models","cwd":book}),
        json!({"op":"efforts","cwd":book,"model":"writer"}),
        json!({"op":"set-project-start","project":project,"expected":{},"start":{"instance":"opencode","model":"writer","effort":"high"}}),
    ] {
        let reply = query(request);
        assert_ne!(reply["reply"], "error", "{reply}");
    }
    let args = ["launch", "My book", "--title", "Check [draft]", "Read this"];
    let relay = Lab::empty();
    let socket = relay.directory.join("runtime/crowbar-lever");
    fs::create_dir(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let client = relay.agent(&args).spawn().unwrap();
    let (mut connection, _) = listener.accept().unwrap();
    assert_eq!(read_framed(&mut connection), json!({"version":1}));
    write_framed(&mut connection, &json!({"version":1}));
    let looked = read_framed(&mut connection);
    assert_eq!(
        looked,
        json!({"op":"check-work-folder","project":"My book","request_id":looked["request_id"]})
    );
    write_framed(&mut connection, &query(looked));
    let request = read_framed(&mut connection);
    assert_eq!(request["project"], "My book");
    let receipt = query(request.clone());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    drop(connection);
    let lost = Ran::of(client.wait_with_output().unwrap());
    assert_ne!(lost.status, 0, "{lost:?}");
    assert!(lost.out.is_empty(), "{lost:?}");
    let id = only_thread(&lab);
    let key = lost
        .err
        .split_once("--key ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap();
    assert_eq!(request["request_id"], key);
    let repeat = |message| {
        lab.run(
            &["launch", "My book", "--key", key, "--title", "Check [draft]", message],
            "",
        )
    };
    let retried = repeat("Read this");
    assert_eq!(retried.status, 0, "{retried:?}");
    assert_eq!(retried.out, format!("[Check \\[draft\\]](crowbar-thread://{id})\n"));
    assert_eq!(retried.out.trim(), receipt["link"]);
    assert!(retried.err.contains(&format!("--resume {id}")), "{retried:?}");
    assert_eq!(repeat("Another prompt").status, 1);
    assert_eq!(only_thread(&lab), id);
    wait_for("the named launch to finish", || {
        !lab.run(&["--list"], "").out.contains("(working)")
    });
    let record = query(json!({"op":"resume","thread":id}));
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    assert_eq!(record["turns"][0]["answer"], format!("{} writer high", book.display()));
    assert!(record.get("parent").is_none());
    let explicit = lab.run(
        &[
            "launch",
            "My book",
            "--harness",
            "opencode",
            "--model",
            "reader",
            "--mode",
            "ask-first",
        ],
        "",
    );
    assert_eq!(explicit.status, 0, "{explicit:?}");
    assert!(
        explicit.err.contains("reader") && !explicit.err.contains("high"),
        "{explicit:?}"
    );
    for (id, folder) in [(&a, &first), (&b, &second)] {
        let result = lab.run(&["launch", id], "");
        assert_eq!(result.status, 0, "{result:?}");
        assert!(result.err.contains(folder.to_str().unwrap()), "{result:?}");
    }
    let plain = lab.run(&["launch", "--no-project"], "");
    assert_eq!(plain.status, 0, "{plain:?}");
    assert!(plain.err.contains(home.to_str().unwrap()), "{plain:?}");
    assert_eq!(lab.run(&["launch", "My book", "--model", "unavailable"], "").status, 1);
    assert_eq!(lab.run(&["--list"], "").out.lines().count(), 5);
}

#[test]
fn a_terminal_launch_shows_the_copy_it_made_before_it_sends_and_never_falls_back() {
    let mut lab = Lab::empty();
    let home = lab.directory.join("home");
    let book = home.join("Book");
    let art = home.join("Art");
    for path in [&book, &art] {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("text"), "current").unwrap();
    }
    fs::write(book.join(".env"), "secret").unwrap();
    fs::write(book.join("private"), "mine").unwrap();
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"reader","name":"Reader"}],
            "default_model":"reader",
            "modes":true,
            "turns":[{"steps":[{"kind":"text","text":"{cwd}"}]}]
        })),
    );
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    let mut query = |request: Value| {
        write_framed(&mut person, &request);
        read_framed(&mut person)
    };
    assert_eq!(query(json!({"version":1}))["version"], 1);
    let project = query(json!({"op":"open-project","path":book}))["project"].clone();
    let added = query(json!({"op":"add-project-folder","project":project,"path":art}));
    assert_eq!(added["reply"], "project-saved", "{added}");

    let missing = lab.run(&["launch", "Book", "--copy", "remote-default", "Do not send"], "");
    let git_only = lab.run(&["launch", "Book", "--copy", "branch=edition", "Do not send"], "");
    for refused in [&missing, &git_only] {
        assert_eq!(refused.status, 1, "{refused:?}");
        assert!(refused.err.contains("Nothing was sent"), "{refused:?}");
    }
    let film = fs::File::create(book.join("film")).unwrap();
    film.set_len(2 << 30).unwrap();
    let too_large = |options: &[&str]| {
        let line: Vec<_> = ["launch", "Book"]
            .iter()
            .chain(options)
            .chain(&["Do not send"])
            .copied()
            .collect();
        let refused = lab.run(&line, "");
        assert_eq!(refused.status, 1, "{refused:?}");
        let way = refused.err.lines().last().unwrap_or_default().to_owned();
        way.strip_prefix("To leave part of a large folder out of a copy, use ")
            .unwrap_or_else(|| panic!("{refused:?}"))
            .to_owned()
    };
    assert_eq!(too_large(&["--copy", "current"]), "--exclude PATH.");
    let db = rusqlite::Connection::open(database_in(&lab.state())).unwrap();
    let starts = "UPDATE projects SET default_workspace=?1";
    db.execute(starts, ["copy"]).unwrap();
    assert_eq!(too_large(&[]), "--copy current --exclude PATH.");
    db.execute(starts, ["root"]).unwrap();
    fs::remove_file(book.join("film")).unwrap();
    assert!(query(json!({"op":"list"}))["threads"].as_array().unwrap().is_empty());
    assert_eq!(
        query(json!({"op":"project-copies","project":project}))["copies"],
        json!([])
    );

    let args = [
        "launch",
        "Book",
        "--copy",
        "current",
        "--exclude",
        "private",
        "--key",
        "proof",
        "Where are you?",
    ];
    let launched = lab.run(&args, "");
    assert_eq!(launched.status, 0, "{launched:?}");
    for says in [
        format!("Copied from  {}\n", book.display()),
        "Left out  1 item with a sensitive name (.env)\n".into(),
        "Left out  1 item you left out (private)\n".into(),
    ] {
        assert!(launched.err.contains(&says), "{says} {launched:?}");
    }
    let thread = only_thread(&lab);
    let row = query(json!({"op":"list"}))["threads"][0].clone();
    let working = row["cwd"].as_str().unwrap().to_owned();
    assert!(
        launched.err.contains(&format!("Separate copy  {working}\n")),
        "{launched:?}"
    );
    assert!(launched.err.find("Separate copy").unwrap() < launched.err.find("--resume").unwrap());
    assert_eq!(row["copy_source"], json!(book));
    assert_eq!(fs::read(Path::new(&working).join("text")).unwrap(), b"current");
    wait_for("the launch to finish", || {
        !lab.run(&["--list"], "").out.contains("(working)")
    });
    let again = lab.run(&args, "");
    assert_eq!((again.status, &again.out), (0, &launched.out), "{again:?}");
    assert_eq!(only_thread(&lab), thread);
    assert_eq!(
        query(json!({"op":"resume","thread":thread}))["turns"][0]["answer"],
        json!(working)
    );

    let id = row["copy_id"].as_str().unwrap();
    let listed = lab.run(&["copies", "Book"], "");
    assert_eq!(listed.status, 0, "{listed:?}");
    assert!(
        listed.out.starts_with(&format!("Folder  {}\n", book.display())),
        "{listed:?}"
    );
    assert!(
        listed
            .out
            .contains(&format!("{id}  {working}\n“Where are you?” works here.\n")),
        "{listed:?}"
    );
    assert!(!listed.out.contains("Copy from"), "{listed:?}");
    let taken = lab.run(&["launch", "Book", "--use-copy", id, "Do not send"], "");
    assert_eq!(taken.status, 1, "{taken:?}");
    assert!(!taken.err.contains("The copy is kept"), "{taken:?}");
    assert_eq!(only_thread(&lab), thread);

    let made = lab.run(
        &[
            "launch",
            "Book",
            "--copy",
            "current",
            "--model",
            "missing",
            "Do not send",
        ],
        "",
    );
    assert_eq!(made.status, 1, "{made:?}");
    let kept = made.err.rsplit("--use-copy ").next().unwrap().trim();
    let refused = query(
        json!({"op":"launch-thread","project":project,"request_id":"refused","model":"missing",
        "workspace":{"type":"copy"},"message":"Do not send"}),
    );
    assert_eq!(refused["code"], "invalid-model", "{refused}");
    let copies = query(json!({"op":"project-copies","project":project}))["copies"].clone();
    let free: Vec<_> = copies
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row.get("used_by").is_none())
        .collect();
    assert_eq!(free.len(), 2, "{copies}");
    assert!(free.iter().any(|row| row["copy"]["id"] == kept), "{made:?}");
    assert!(free.iter().all(|row| row.get("held").is_none()), "{copies}");

    let beside = lab.run(&["launch", "Book", "--folder", art.to_str().unwrap()], "");
    assert_eq!(beside.status, 0, "{beside:?}");
    assert!(
        beside.err.contains(&format!("Folder  {}\n", art.display())),
        "{beside:?}"
    );
    let rows = query(json!({"op":"list"}))["threads"].clone();
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .any(|row| row["cwd"] == json!(art) && row["project"] == project),
        "{rows}"
    );
}

fn git(root: &Path, args: &[&str]) -> String {
    let ran = Command::new("git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.org")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.org")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        ran.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&ran.stderr)
    );
    String::from_utf8(ran.stdout).unwrap().trim_end().to_owned()
}

struct GivesCopies {
    lab: Lab,
    person: UnixStream,
    book: PathBuf,
    revision: String,
    project: Value,
    thread: String,
}

impl GivesCopies {
    fn new() -> Self {
        let mut lab = Lab::empty();
        let book = lab.directory.join("home/Book");
        fs::create_dir_all(&book).unwrap();
        fs::write(book.join("text"), "committed").unwrap();
        git(&book, &["init", "-b", "main"]);
        git(&book, &["add", "."]);
        git(&book, &["commit", "-m", "first"]);
        let revision = git(&book, &["rev-parse", "HEAD"]);
        fs::write(book.join("text"), "current").unwrap();
        fs::write(book.join(".env"), "secret").unwrap();
        fs::write(book.join("private"), "mine").unwrap();
        let go = lab.directory.join("go");
        lab.start_lever(
            uid(),
            Some(&json!({
                "models":[{"id":"writer","name":"Writer","efforts":["high"]}],
                "default_model":"writer",
                "modes":true,
                "turns":[
                    {"match":"Revise the outline","steps":[
                        {"kind":"text","text":"Editing the outline"},
                        {"kind":"await_file","path":go},
                        {"kind":"act","id":"change","tool_kind":"edit","title":"Revise text","status":"completed","raw_input":{"path":book.join("text")}},
                        {"kind":"act","id":"send","tool_kind":"other","title":"Send proof","status":"completed"}
                    ]},
                    {"match":"Change it","steps":[{"kind":"await_file","path":go},{"kind":"text","text":"{cwd}"}]},
                    {"steps":[{"kind":"text","text":"ready"}]}
                ]
            })),
        );
        let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
        write_framed(&mut person, &json!({"version":1}));
        assert_eq!(read_framed(&mut person)["version"], 1);
        write_framed(&mut person, &json!({"op":"open-project","path":book}));
        let project = read_framed(&mut person)["project"].clone();
        let mut gives = Self {
            lab,
            person,
            book,
            revision,
            project,
            thread: String::new(),
        };
        let begun = gives.run(&["--mode", "full-access", "Begin"]);
        assert_eq!(begun.status, 0, "{begun:?}");
        gives.thread = only_thread(&gives.lab);
        for reads in [&["models"][..], &["efforts", "writer"]] {
            assert_eq!(gives.run(reads).status, 0);
        }
        gives
    }

    fn ask(&mut self, request: Value) -> Value {
        write_framed(&mut self.person, &request);
        read_framed(&mut self.person)
    }

    fn agent(&self, args: &[&str]) -> Command {
        let mut command = self.lab.agent(args);
        command.current_dir(&self.book);
        command
    }

    fn run(&self, args: &[&str]) -> Ran {
        Ran::of(run(self.agent(args), ""))
    }

    fn delegate(&self, options: &[&str]) -> Command {
        let mut args = vec!["delegate", &self.thread, "1", "--harness", "opencode"];
        args.extend(["--model", "writer", "--effort", "high"]);
        args.extend(options);
        args.push("Change it");
        self.agent(&args)
    }

    fn tasks(&self) -> String {
        let tasks = self.run(&["tasks", &self.thread]);
        assert_eq!(tasks.status, 0, "{tasks:?}");
        tasks.out
    }

    fn copies(&self) -> usize {
        fs::read_dir(self.lab.state().join("copies")).map_or(0, Iterator::count)
    }

    fn children(&mut self) -> usize {
        self.ask(json!({"op":"list"}))["threads"].as_array().unwrap().len() - 1
    }
}

#[test]
fn the_terminal_lists_the_same_recovery_point_for_a_launch_and_a_delegate() {
    let fixture = GivesCopies::new();
    let before = format!("before={}:1", fixture.thread);
    let shown = format!("Before turn 1 in {}", fixture.thread);
    wait_for("the terminal to list the recovery point", || {
        fixture
            .run(&["copies", "Book"])
            .out
            .contains(&format!("--copy {before}"))
    });
    fs::write(fixture.book.join("text"), "later").unwrap();
    let launched = fixture.run(&[
        "launch",
        "Book",
        "--copy",
        &before,
        "--exclude",
        "private",
        "Read this draft",
    ]);
    assert_eq!(launched.status, 0, "{launched:?}");
    assert!(launched.err.contains(&format!("Starts from  {shown}")), "{launched:?}");
    let path = launched
        .err
        .lines()
        .find_map(|line| line.strip_prefix("Separate copy  "))
        .unwrap();
    let given = Ran::of(run(fixture.delegate(&["--copy", &before, "--exclude", "private"]), ""));
    assert_eq!(given.status, 0, "{given:?}");
    assert!(given.out.contains(&shown), "{given:?}");
    let other = given
        .out
        .lines()
        .find_map(|line| line.split_once(", branch "))
        .unwrap()
        .0;
    assert_ne!(path, other);
    for copy in [path, other] {
        let copy = Path::new(copy);
        assert_eq!(fs::read(copy.join("text")).unwrap(), b"current");
        assert!(!copy.join(".env").exists() && !copy.join("private").exists());
    }
    fs::write(fixture.lab.directory.join("go"), "").unwrap();
    wait_for("the child in the second copy", || {
        fixture.tasks().contains(" · done · ")
    });
    assert!(fixture.tasks().contains(&shown));
    let wrong = fixture.run(&["launch", "Book", "--copy", "before=t-gone:1", "Do not send"]);
    assert_eq!(wrong.status, 1, "{wrong:?}");
    assert!(
        wrong.err.contains("recovery point") && wrong.err.contains("Nothing was sent"),
        "{wrong:?}"
    );
    assert_eq!(fixture.copies(), 2);
    assert_eq!(fs::read(fixture.book.join("text")).unwrap(), b"later");
}

#[test]
fn selective_undo_in_the_terminal_previews_conflicts_rechecks_and_takes_back_an_undo() {
    let mut gives = GivesCopies::new();
    let text = gives.book.join("text");
    fs::write(&text, "one\ntwo\nthree\n").unwrap();
    let mut writing = Running::start(gives.agent(&["--resume", &gives.thread, "Revise the outline"]));
    writing.wait_for_out("Editing the outline");
    fs::write(&text, "revised\ntwo\nthree\n").unwrap();
    fs::write(gives.lab.directory.join("go"), "").unwrap();
    assert_eq!(writing.ended(), 0);
    wait_for("the revision’s file comparison", || {
        let record = gives.ask(json!({"op":"resume","thread":gives.thread}));
        record["turns"][1]["changes"].is_object()
    });
    let choice = ["files-before", &gives.thread, "--all-turns"];
    let review = gives.run(&choice);
    assert_eq!(review.status, 0, "{review:?}");
    assert!(
        review.out.contains("text  put back") && review.out.contains("Send proof"),
        "{review:?}"
    );
    let token = |result: &Ran, option: &str| {
        result
            .out
            .split_once(option)
            .unwrap_or_else(|| panic!("{result:?}"))
            .1
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned()
    };
    let apply = |review: &Ran| gives.run(&[&choice[..], &["--restore", &token(review, "--restore ")]].concat());
    fs::write(&text, "mine\ntwo\nthree\n").unwrap();
    let stale = apply(&review);
    assert_ne!(stale.status, 0, "{stale:?}");
    assert!(
        stale.out.contains("Nothing was changed") && stale.out.contains("text  stays"),
        "{stale:?}"
    );
    assert!(!stale.out.contains("--restore") && !stale.out.contains("--include"));
    assert_eq!(fs::read_to_string(&text).unwrap(), "mine\ntwo\nthree\n");
    fs::write(&text, "revised\ntwo\nmine\n").unwrap();
    let seen = gives.run(&choice);
    assert!(seen.out.contains("keeping later edits"), "{seen:?}");
    let done = apply(&seen);
    assert_eq!(done.status, 0, "{done:?}");
    assert_eq!(fs::read_to_string(&text).unwrap(), "one\ntwo\nmine\n");
    let receipt = token(&done, "--undo ");
    let undo = [&choice[..], &["--undo", &receipt]].concat();
    let seen = gives.run(&undo);
    let taken_back = gives.run(&[&undo[..], &["--restore", &token(&seen, "--restore ")]].concat());
    assert_eq!(taken_back.status, 0, "{taken_back:?}");
    assert_eq!(fs::read_to_string(text).unwrap(), "revised\ntwo\nmine\n");
}

#[test]
fn terminal_copy_removal_keeps_unique_work_on_eof_and_clears_a_group_only_after_two_yeses() {
    let mut fixture = GivesCopies::new();
    let given = Ran::of(run(fixture.delegate(&["--copy", "current"]), ""));
    assert_eq!(given.status, 0, "{given:?}");
    let child = given.out.trim_end().rsplit(' ').next().unwrap();
    let page = fixture.ask(json!({"op":"review-copies","type":"project","project":fixture.project}));
    let row = &page["copies"][0];
    let id = row["copy"]["id"].as_str().unwrap();
    let group = row["group"].as_str().unwrap();
    let path = Path::new(row["copy"]["working"]["path"].as_str().unwrap());
    let blocked = fixture.run(&["remove-copy", "Book", id]);
    assert_ne!(blocked.status, 0, "{blocked:?}");
    assert!(
        blocked.err.contains("turn") && blocked.err.contains("using this copy"),
        "{blocked:?}"
    );
    assert!(!blocked.err.contains("Type yes to confirm"), "{blocked:?}");
    assert!(path.exists());
    fs::write(path.join("late"), "notes").unwrap();
    fs::write(fixture.lab.directory.join("go"), "").unwrap();
    wait_for("the task to finish", || fixture.tasks().contains(" · done · "));
    let list = fixture.run(&["copies", "Book"]);
    for text in [id, group, child, "unique file", "late", "KiB"] {
        assert!(list.out.contains(text), "{text} {list:?}");
    }
    for input in ["", "no\n", "yes\n", "yes\nno\n"] {
        let kept = Ran::of(run(fixture.agent(&["remove-copy", "Book", id]), input));
        assert_ne!(kept.status, 0, "{kept:?}");
        assert!(kept.err.contains("Remove this copy?"), "{kept:?}");
        assert_eq!(
            kept.err.contains("Discard the unique work too?"),
            input.starts_with("yes")
        );
        assert_eq!(fs::read(path.join("late")).unwrap(), b"notes");
    }
    let removed = Ran::of(run(fixture.agent(&["remove-copy", "--group", group]), "yes\nyes\n"));
    assert_eq!(removed.status, 0, "{removed:?}");
    assert_eq!(removed.out, format!("Removed {id}\n"));
    assert_eq!(removed.err.matches("Type yes to confirm").count(), 2);
    assert_eq!(fixture.copies(), 0);
    assert_eq!(fs::read(fixture.book.join("text")).unwrap(), b"current");
    assert!(fixture.run(&["--list"]).out.contains("copy removed"));
    assert!(fixture.tasks().contains("Its copy was removed."));
    let history = fixture.ask(json!({"op":"resume","thread":child}));
    assert_eq!(history["turns"][0]["answer"], json!(path));
    let refused = fixture.run(&["--resume", child, "Try again"]);
    assert_ne!(refused.status, 0, "{refused:?}");
    assert!(refused.err.contains("Start a new thread in the project"), "{refused:?}");
}

#[test]
fn a_task_from_the_terminal_gets_its_own_copy_and_every_row_says_where_its_child_works() {
    let mut gives = GivesCopies::new();
    let book = gives.book.display().to_string();
    let revision = gives.revision.clone();
    let preparing = format!("Preparing a copy of {book}. Ctrl-C cancels.\n");

    let options = ["--copy", "current", "--exclude", "private", "--compare-with", &revision];
    let given = Ran::of(run(gives.delegate(&options), ""));
    assert_eq!(given.status, 0, "{given:?}");
    assert!(given.err.ends_with(&preparing), "{given:?}");
    let lines: Vec<_> = given.out.lines().collect();
    let [head, place, left @ .., open] = lines.as_slice() else {
        panic!("{given:?}");
    };
    assert!(head.ends_with(" · Full access · own copy"), "{given:?}");
    let (path, branch) = place.split_once(", branch ").expect(place);
    assert_eq!(
        left,
        [
            "Left out  1 item with a sensitive name (.env)",
            "Left out  1 item you left out (private)"
        ]
    );
    let copied = open.rsplit(' ').next().unwrap();
    let path = Path::new(path);
    assert_eq!(fs::read_to_string(path.join("text")).unwrap(), "current");
    assert!(!path.join(".env").exists() && !path.join("private").exists());
    assert_eq!(git(path, &["branch", "--show-current"]), branch);
    assert_eq!(git(path, &["rev-parse", "lever-base"]), revision);

    let shares = Ran::of(run(gives.delegate(&["--copy", "none"]), ""));
    assert_eq!(shares.status, 0, "{shares:?}");
    assert!(!shares.err.contains("Preparing"), "{shares:?}");
    assert!(!shares.out.contains("copy"), "{shares:?}");
    let shared = shares.out.trim_end().rsplit(' ').next().unwrap();

    let row = |tasks: &str, child: &str| {
        let (_, after) = tasks.split_once(&format!("{child} turn 1")).expect(tasks);
        let mut lines = after.lines();
        let first = lines.next().unwrap_or_default();
        let below = lines.take_while(|line| line.starts_with("    "));
        std::iter::once(first)
            .chain(below)
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    };
    let working = gives.tasks();
    let place = format!(" · Full access · own copy\n    {}, branch {branch}\n", path.display());
    assert!(row(&working, copied).starts_with(&place), "{working}");
    assert!(
        row(&working, shared).starts_with(" · Full access · project folder\n"),
        "{working}"
    );

    fs::write(path.join("made"), "new").unwrap();
    fs::write(gives.lab.directory.join("go"), "").unwrap();
    wait_for("both children to end", || {
        gives.tasks().matches(" · done · ").count() == 2
    });
    let ended = gives.tasks();
    let saved = "This task changed its copy. See Saved results for the project.";
    assert!(
        row(&ended, copied).contains(&format!("\n    Changed made.\n    {saved}\n")),
        "{ended}"
    );
    assert!(!row(&ended, shared).contains("copy"), "{ended}");
    assert_eq!(ended.matches(saved).count(), 1, "{ended}");
    let resumed = gives.ask(json!({"op":"resume","thread":copied}));
    assert_eq!(resumed["turns"][0]["answer"], json!(path));
    assert!(!gives.book.join("made").exists());

    let within = |args: &[&str]| {
        let mut args = args.to_vec();
        args.push("Change it");
        let mut command = gives.lab.agent(&args);
        command.current_dir(path);
        Ran::of(run(command, ""))
    };
    let nested = within(&[
        "delegate",
        copied,
        "1",
        "--harness",
        "opencode",
        "--model",
        "writer",
        "--effort",
        "high",
    ]);
    assert_eq!(nested.status, 0, "{nested:?}");
    let nested = gives.run(&["tasks", copied]);
    assert!(nested.out.contains(" · Full access · parent’s copy\n"), "{nested:?}");
}

#[test]
fn a_copy_that_cannot_be_made_gives_no_task_and_names_the_ways_on() {
    let mut gives = GivesCopies::new();
    let refused = Ran::of(run(
        gives.delegate(&["--copy", "commit=0123456789abcdef0123456789abcdef01234567"]),
        "",
    ));
    assert_eq!((refused.status, refused.out.as_str()), (1, ""), "{refused:?}");
    let (_, why) = refused
        .err
        .split_once("A copy could not be made. ")
        .expect(&refused.err);
    assert!(
        why.ends_with(
            " Nothing was sent.\nTo leave part of a large folder out of the copy, use --exclude PATH.\nTo share the thread’s folder instead, use --copy none.\n"
        ),
        "{refused:?}"
    );
    assert_eq!((gives.children(), gives.copies()), (0, 0));
    assert_eq!(gives.tasks(), "No tasks for this thread.\n");
}

#[test]
fn a_copy_that_lever_chose_and_cannot_make_is_made_with_the_options_the_terminal_names() {
    let mut gives = GivesCopies::new();
    rusqlite::Connection::open(database_in(&gives.lab.state()))
        .unwrap()
        .execute("UPDATE projects SET default_workspace='copy'", [])
        .unwrap();
    let film = fs::File::create(gives.book.join("film")).unwrap();
    film.set_len(2 << 30).unwrap();
    let refused = Ran::of(run(gives.delegate(&[]), ""));
    assert_eq!((refused.status, refused.out.as_str()), (1, ""), "{refused:?}");
    assert!(refused.err.contains("A copy could not be made. "), "{refused:?}");
    assert!(!refused.err.contains("workspace as root"), "{refused:?}");
    assert_eq!((gives.children(), gives.copies()), (0, 0));
    let options = refused
        .err
        .lines()
        .find_map(|line| line.strip_prefix("To leave part of a large folder out of the copy, use "))
        .unwrap_or_else(|| panic!("{refused:?}"));
    let options: Vec<_> = options
        .trim_end_matches('.')
        .split(' ')
        .map(|word| if word == "PATH" { "film" } else { word })
        .collect();
    let given = Ran::of(run(gives.delegate(&options), ""));
    assert_eq!(given.status, 0, "{given:?}");
    let head = given.out.lines().next().unwrap_or_default();
    assert!(head.ends_with(" · Full access · own copy"), "{given:?}");
    assert_eq!((gives.children(), gives.copies()), (1, 1));
}

#[test]
fn ctrl_c_while_a_tasks_copy_is_made_gives_no_task_and_leaves_no_copy() {
    let mut gives = GivesCopies::new();
    let held = gives.book.join(".git/index.lock");
    fs::write(&held, "").unwrap();
    let options = ["--copy", "current", "--key", "once"];
    let mut waits = Running::start(gives.delegate(&options));
    waits.wait_for_err("Ctrl-C cancels.");
    wait_for("the copy to begin", || gives.copies() > 0);
    waits.signal(libc::SIGINT);
    assert_eq!(waits.ended(), 130);
    assert_eq!(gives.children(), 0);
    fs::remove_file(&held).unwrap();
    wait_for("the copy to go", || gives.copies() == 0);
    let said = waits.err.lock().unwrap().clone();
    assert!(
        said.ends_with(&format!(
            "Cancelled. If the task had already begun, crowbar-agent tasks {} shows it.\n",
            gives.thread
        )),
        "{said}"
    );
    assert_eq!(waits.out.lock().unwrap().as_str(), "");
    assert_eq!(gives.children(), 0);
    assert_eq!(gives.tasks(), "No tasks for this thread.\n");
    let project = gives.project.clone();
    let kept = gives.ask(json!({"op":"project-copies","project":project}));
    assert_eq!(kept["copies"], json!([]), "{kept}");
    assert_eq!(fs::read_to_string(gives.book.join("text")).unwrap(), "current");

    let again = Ran::of(run(gives.delegate(&options), ""));
    assert_eq!(again.status, 0, "{again:?}");
    assert_eq!((gives.children(), gives.copies()), (1, 1));
}

#[test]
fn repeating_a_delegate_key_shows_what_the_task_needs_before_it_can_start() {
    let lab = Lab::empty();
    let person = lab.directory.join("runtime/crowbar-lever/person");
    fs::create_dir_all(person.parent().unwrap()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&person).unwrap();
    let args = [
        "delegate",
        "t-1",
        "1",
        "--harness",
        "work",
        "--model",
        "one",
        "--effort",
        "high",
        "--key",
        "once",
        "Go",
    ];
    let mut original = None;
    for (copy, needs, expected) in [
        (
            json!({}),
            None,
            "task-a · Waiting for a place in this project. Limit of 1 delegate at once.",
        ),
        (json!({"preparing":true}), None, "task-a · Preparing its copy"),
        (json!({}), Some("unlock"), "task-a · Unlock the keyring to go on."),
        (
            json!({"preparing":true}),
            Some("unlock"),
            "task-a · Unlock the keyring to go on.",
        ),
    ] {
        let mut client = Running::start(lab.agent(&args));
        let (mut lever, _) = listener.accept().unwrap();
        assert_eq!(read_framed(&mut lever)["version"], 1);
        write_framed(&mut lever, &json!({"version":1}));
        let request = read_framed(&mut lever);
        assert_eq!(request["op"], "delegate");
        assert_eq!(request["key"], "once");
        assert_eq!(original.get_or_insert_with(|| request.clone()), &request);
        let mut reply = json!({"reply":"delegated","thread":"t-1","turn":1,"key":"once","group":"g-1",
            "tasks":[{"task":"task-a","after":[],"project_limit":1,"access":"parent","mode":"full-access","copy":copy}]});
        if let Some(need) = needs {
            reply["tasks"][0]["needs"] = json!(need);
        }
        write_framed(&mut lever, &reply);
        assert_eq!(client.ended(), 0, "{}", client.err.lock().unwrap());
        let out = client.out.lock().unwrap();
        assert_eq!(out.lines().skip(1).collect::<Vec<_>>(), [expected], "{out}");
    }
}

#[test]
fn a_task_that_gets_no_answer_at_once_says_that_it_is_being_prepared_and_can_be_cancelled() {
    let lab = Lab::empty();
    let person = lab.directory.join("runtime/crowbar-lever/person");
    fs::create_dir_all(person.parent().unwrap()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&person).unwrap();
    let args = [
        "delegate",
        "t-1",
        "1",
        "--harness",
        "work",
        "--model",
        "one",
        "--effort",
        "high",
        "Go",
    ];
    let mut waits = Running::start(lab.agent(&args));
    let (mut lever, _) = listener.accept().unwrap();
    assert_eq!(read_framed(&mut lever)["version"], 1);
    write_framed(&mut lever, &json!({"version":1}));
    assert_eq!(read_framed(&mut lever)["op"], "delegate");
    assert!(!waits.err.lock().unwrap().contains("preparing"));
    waits.wait_for_err("Lever is still preparing the task. Ctrl-C cancels.\n");
    waits.signal(libc::SIGINT);
    assert_eq!(waits.ended(), 130);
    let said = waits.err.lock().unwrap().clone();
    let cancelled = "Cancelled. If the task had already begun, crowbar-agent tasks t-1 shows it.\n";
    assert!(said.ends_with(cancelled), "{said}");
}

#[test]
fn a_folder_named_in_a_terminal_keeps_the_projects_start_and_a_copy_outlives_the_primary_folder() {
    let mut lab = Lab::empty();
    let home = lab.directory.join("home");
    let [book, art] = ["Book", "Art"].map(|name| home.join(name));
    for path in [&book, &art] {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("text"), "current").unwrap();
    }
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"reader","name":"Reader"}],
            "default_model":"reader",
            "modes":true,
            "turns":[{"steps":[{"kind":"text","text":"{cwd}"}]}]
        })),
    );
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    let mut query = |request: Value| {
        write_framed(&mut person, &request);
        read_framed(&mut person)
    };
    assert_eq!(query(json!({"version":1}))["version"], 1);
    let project = query(json!({"op":"open-project","path":book}))["project"].clone();
    let added = query(json!({"op":"add-project-folder","project":project,"path":art}));
    assert_eq!(added["reply"], "project-saved", "{added}");
    rusqlite::Connection::open(database_in(&lab.state()))
        .unwrap()
        .execute("UPDATE projects SET default_workspace='copy'", [])
        .unwrap();
    let mut launch = |args: &[&str]| {
        let line: Vec<_> = ["launch", "Book"].iter().chain(args).copied().collect();
        let launched = lab.run(&line, "");
        assert_eq!(launched.status, 0, "{args:?} {launched:?}");
        let rows = query(json!({"op":"list"}))["threads"].clone();
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| launched.out.contains(row["thread"].as_str().unwrap()));
        row.unwrap_or_else(|| panic!("{rows}")).clone()
    };
    let folder = art.to_str().unwrap();
    let line = ["--folder", folder, "--key", "art", "Check the art"];
    let named = launch(&line);
    assert_eq!(named["copy_source"], json!(art), "{named}");
    assert_ne!(named["cwd"], json!(art), "{named}");
    assert_eq!(launch(&line)["thread"], named["thread"]);
    let chosen = launch(&["--folder", folder, "--copy", "none", "Check the art"]);
    assert_eq!(chosen["cwd"], json!(art), "{chosen}");
    assert!(chosen.get("copy_id").is_none(), "{chosen}");

    let made = query(json!({"op":"create-project-copy","project":project,"key":"spare","folder":art}));
    let id = made["copy"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{made}"))
        .to_owned();
    let offered = query(json!({"op":"models","cwd":made["copy"]["working"]["path"]}));
    assert_eq!(offered["models"][0]["id"], "reader", "{offered}");
    fs::rename(&book, home.join("Moved")).unwrap();
    let listed = lab.run(&["copies", "Book"], "");
    assert!(listed.out.contains(&id), "{listed:?}");
    let kept = lab.run(&["launch", "Book", "--use-copy", &id, "Go on"], "");
    assert_eq!(kept.status, 0, "{kept:?}");
    assert!(kept.err.contains("Separate copy"), "{kept:?}");
}

#[test]
fn a_repeated_launch_returns_its_thread_whatever_the_project_starts_with_now() {
    let mut lab = Lab::empty();
    let [book, art] = ["Book", "Art"].map(|name| lab.directory.join("home").join(name));
    for path in [&book, &art] {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("text"), "current").unwrap();
    }
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"reader","name":"Reader"}],
            "default_model":"reader",
            "modes":true,
            "turns":[{"steps":[{"kind":"text","text":"{cwd}"}]}]
        })),
    );
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    let mut query = |request: Value| {
        write_framed(&mut person, &request);
        read_framed(&mut person)
    };
    assert_eq!(query(json!({"version":1}))["version"], 1);
    let project = query(json!({"op":"open-project","path":book}))["project"].clone();
    let added = query(json!({"op":"add-project-folder","project":project,"path":art}));
    assert_eq!(added["reply"], "project-saved", "{added}");
    let database = rusqlite::Connection::open(database_in(&lab.state())).unwrap();
    let starts_with = |choice: &str| {
        database
            .execute("UPDATE projects SET default_workspace=?1", [choice])
            .unwrap();
    };
    let launch = |args: &[&str]| {
        let line: Vec<_> = ["launch", "Book"].iter().chain(args).copied().collect();
        lab.run(&line, "")
    };
    let folder = art.to_str().unwrap();
    let mut copies = || query(json!({"op":"project-copies","project":project}))["copies"].clone();

    let direct = ["--folder", folder, "--key", "k1", "Go"];
    let first = launch(&direct);
    assert_eq!(first.status, 0, "{first:?}");
    starts_with("copy");
    let again = launch(&direct);
    assert_eq!((again.status, &again.out), (0, &first.out), "{again:?}");
    let other = launch(&["--folder", folder, "--key", "k1", "Go on"]);
    assert_eq!(other.status, 1, "{other:?}");
    assert!(other.err.contains("different launch"), "{other:?}");
    assert_eq!(copies(), json!([]));

    let copied = ["--key", "k2", "Go"];
    let first = launch(&copied);
    assert_eq!(first.status, 0, "{first:?}");
    assert!(first.err.contains("Separate copy"), "{first:?}");
    starts_with("root");
    let again = launch(&copied);
    assert_eq!((again.status, &again.out), (0, &first.out), "{again:?}");
    assert_eq!(copies().as_array().unwrap().len(), 1);

    let made = query(json!({"op":"create-project-copy","project":project,"key":"k3","folder":book}));
    let working = made["copy"]["working"]["path"]
        .as_str()
        .unwrap_or_else(|| panic!("{made}"));
    let resumed = launch(&["--key", "k3", "Go"]);
    assert_eq!(resumed.status, 0, "{resumed:?}");
    assert!(
        resumed.err.contains(&format!("Separate copy  {working}\n")),
        "{resumed:?}"
    );

    let chosen = ["--copy", "current", "--key", "k4", "Go"];
    let first = launch(&chosen);
    assert_eq!(first.status, 0, "{first:?}");
    let script = json!({"id":"build","name":"Build","command":"true","run_on_copy_create":true});
    let saved = query(json!({"op":"update-project","project":project,"scripts":[script]}));
    assert_ne!(saved["reply"], "error", "{saved}");
    let again = launch(&chosen);
    assert_eq!((again.status, &again.out), (0, &first.out), "{again:?}");
    assert_eq!(query(json!({"op":"list"}))["threads"].as_array().unwrap().len(), 4);
}

#[test]
fn a_terminal_uses_the_projects_model_and_effort_in_a_subfolder_unless_explicitly_chosen() {
    let mut lab = Lab::empty();
    let book = lab.directory.join("home/Book");
    let chapter = book.join("Chapter");
    fs::create_dir_all(&chapter).unwrap();
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"reader","name":"Reader"},{"id":"writer","name":"Writer","efforts":["high"]}],
            "default_model":"reader",
            "turns":[{"steps":[{"kind":"text","text":"{cwd} {model} {effort}"}]}]
        })),
    );
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    write_framed(&mut person, &json!({"version":1}));
    assert_eq!(read_framed(&mut person)["version"], 1);
    write_framed(&mut person, &json!({"op":"open-project","path":book}));
    let project = read_framed(&mut person)["project"].clone();
    for request in [
        json!({"op":"models","cwd":book}),
        json!({"op":"efforts","cwd":book,"model":"writer"}),
        json!({"op":"set-project-start","project":project,"expected":{},"start":{"instance":"opencode","model":"writer","effort":"high"}}),
    ] {
        write_framed(&mut person, &request);
        let reply = read_framed(&mut person);
        assert_ne!(reply["reply"], "error", "{reply}");
    }
    for (args, input) in [(&["Read"][..], ""), (&[][..], "Read\n")] {
        let mut command = lab.agent(args);
        command.current_dir(&chapter);
        let result = Ran::of(run(command, input));
        assert_eq!(result.status, 0, "{result:?}");
        assert_eq!(result.out, format!("{} writer high\n", chapter.display()));
    }
    let mut command = lab.agent(&["--model", "reader", "Explicit"]);
    command.current_dir(&chapter);
    let result = Ran::of(run(command, ""));
    assert_eq!(result.status, 0, "{result:?}");
    assert!(
        result.out.starts_with(&format!("{} reader ", chapter.display())),
        "{result:?}"
    );
    assert!(!result.out.contains("high"), "{result:?}");
    write_framed(&mut person, &json!({"op":"instances"}));
    let mut instance = read_framed(&mut person)["instances"][0].clone();
    instance["models"] = json!({"hidden":["reader","writer"]});
    write_framed(&mut person, &json!({"op":"update-instance","instance":instance}));
    assert_eq!(read_framed(&mut person)["reply"], "instance");
    let mut command = lab.agent(&[]);
    command.current_dir(&chapter);
    let result = Ran::of(run(command, "Read again\n"));
    assert_eq!(result.status, 0, "{result:?}");
    assert_eq!(result.out, format!("{} writer high\n", chapter.display()));
    let mut command = lab.agent(&["--model", "reader"]);
    command.current_dir(&chapter);
    let result = Ran::of(run(command, "Read explicitly\n"));
    assert_eq!(result.status, 0, "{result:?}");
    assert!(
        result.out.starts_with(&format!("{} reader ", chapter.display())),
        "{result:?}"
    );
    assert!(!result.out.contains("high"), "{result:?}");
    let mut command = lab.agent(&["models"]);
    command.current_dir(&chapter);
    let listed = Ran::of(run(command, ""));
    assert_eq!(listed.status, 0, "{listed:?}");
    assert!(listed.out.is_empty(), "{listed:?}");
    assert!(listed.err.contains("hidden"), "{listed:?}");
    assert!(!listed.err.contains("No Models are available"), "{listed:?}");
    let mut command = lab.agent(&["--model", "missing"]);
    command.current_dir(&chapter);
    let failed = Ran::of(run(command, "Do not send\n"));
    assert_eq!(failed.status, 1, "{failed:?}");
    assert!(failed.err.contains("missing"), "{failed:?}");
    let implicit = lab.run(&[], "Do not send\n");
    assert_eq!(implicit.status, 1, "{implicit:?}");
    assert!(
        implicit.err.contains("All Models for this folder are hidden"),
        "{implicit:?}"
    );
    assert!(!implicit.err.contains("sign in"), "{implicit:?}");
    assert!(!lab.rpc_messages().contains("Do not send"));
}

#[test]
fn a_terminal_refreshes_project_choices_after_refusal_and_waits_for_another_line() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let mut client = Running::start(lab.agent(&["--model", "reader"]));
    let (mut lever, _) = listener.accept().unwrap();
    lever.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(read_framed(&mut lever), json!({"version":1}));
    write_framed(&mut lever, &json!({"version":1}));
    let models = |id| {
        json!({"reply":"models","instance":"opencode","supported":true,
        "models":[{"id":"reader","name":"Reader"},{"id":"writer","name":"Writer"}],"default":"reader",
        "project_start":{"instance":"opencode","model":id}})
    };
    assert_eq!(read_framed(&mut lever)["op"], "models");
    write_framed(&mut lever, &models("reader"));
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "first").unwrap();
    let first = read_framed(&mut lever);
    assert_eq!(first["expected_start"]["model"], "reader", "{first}");
    write_framed(
        &mut lever,
        &json!({"reply":"error","code":"project-error","message":"The project changed."}),
    );
    client.wait_for_err("The project changed.");
    writeln!(input, "second").unwrap();
    let refresh = read_framed(&mut lever);
    assert_eq!(refresh["op"], "models", "{refresh}");
    assert_eq!(refresh["cwd"], first["cwd"]);
    write_framed(&mut lever, &models("writer"));
    let next = read_framed(&mut lever);
    assert_eq!(next["op"], "send");
    assert_eq!(next["text"], "second");
    assert_eq!(next["expected_start"]["model"], "writer");
    assert_eq!(next["model"], "reader");
    for code in ["invalid-model", "invalid-effort", "invalid-mode", "project-error"] {
        write_framed(
            &mut lever,
            &json!({"reply":"error","code":code,"message":"Check the project."}),
        );
        writeln!(input, "check again").unwrap();
        let refresh = read_framed(&mut lever);
        assert_eq!(refresh["op"], "models", "{code}: {refresh}");
        write_framed(
            &mut lever,
            &json!({"reply":"error","code":"project-error","message":"The folder is offline."}),
        );
        client.wait_for_err("The folder is offline.");
        writeln!(input, "ready {code}").unwrap();
        assert_eq!(read_framed(&mut lever)["op"], "models");
        write_framed(&mut lever, &models("reader"));
        let send = read_framed(&mut lever);
        assert_eq!(send["text"], format!("ready {code}"));
        assert_eq!(send["expected_start"]["model"], "reader");
    }
    write_framed(&mut lever, &json!({"reply":"sent","thread":"t-1","turn":1}));
    write_framed(&mut lever, &json!({"event":"done","thread":"t-1","turn":1}));
    drop(input);
    assert_eq!(client.ended(), 0);
}

#[test]
fn a_terminal_lists_the_project_source_and_never_marks_a_blocked_mode_as_the_default() {
    let lab = Lab::with_script(json!({
        "modes":true,
        "models":[{"id":"reader","name":"Reader"},{"id":"writer","name":"Writer"}],
        "default_model":"reader"
    }));
    let book = lab.directory.join("home/Book");
    fs::create_dir_all(&book).unwrap();
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    write_framed(&mut person, &json!({"version":1}));
    assert_eq!(read_framed(&mut person)["version"], 1);
    let mut request = |message: Value| {
        write_framed(&mut person, &message);
        let reply = read_framed(&mut person);
        assert_ne!(reply["reply"], "error", "{reply}");
        reply
    };
    let project = request(json!({"op":"open-project","path":book}))["project"].clone();
    request(json!({"op":"models","cwd":book}));
    request(json!({"op":"set-default-mode","mode":"full-access"}));
    request(
        json!({"op":"set-project-start","project":project,"expected":{},"start":{"model":"writer","mode":"full-access"}}),
    );
    let list = |name: &str| {
        let mut command = lab.agent(&[name]);
        command.current_dir(&book);
        Ran::of(run(command, ""))
    };
    let allowed = list("modes");
    assert_eq!(allowed.status, 0, "{allowed:?}");
    assert!(allowed.out.contains("Full access (default)"), "{allowed:?}");
    request(json!({"op":"set-default-mode","mode":"ask-first"}));
    let blocked = list("modes");
    assert!(!blocked.out.contains("(default)"), "{blocked:?}");
    assert!(
        blocked.err.contains("project") && blocked.err.contains("Lever Settings"),
        "{blocked:?}"
    );
    assert!(allowed.out.contains("This project"), "{allowed:?}");
    let models = list("models");
    assert!(
        models.out.contains("Writer  (default)") && models.out.contains("This project"),
        "{models:?}"
    );
    assert!(!lab.rpc_messages().contains("session/prompt"));
}

#[test]
fn a_terminal_that_cannot_name_its_folder_never_sends_at_home() {
    use std::os::unix::ffi::OsStrExt;
    let lab = Lab::with_script(json!({"turns":[{"steps":[{"kind":"text","text":"unexpected"}]}]}));
    let folder = lab.directory.join(std::ffi::OsStr::from_bytes(b"draft-\xff"));
    fs::create_dir(&folder).unwrap();
    let mut command = lab.agent(&["hello"]);
    command.current_dir(&folder);
    let result = Ran::of(run(command, ""));
    assert_ne!(result.status, 0);
    assert!(result.err.contains("current folder"), "{result:?}");
    assert!(!lab.rpc_messages().contains("session/prompt"));
}

#[test]
fn a_directory_with_its_own_models_is_not_sent_through_the_choice_of_models() {
    let mut lab = Lab::empty();
    let here = lab.directory.to_str().unwrap().to_string();
    lab.start_lever(
        uid(),
        Some(&json!({
            "models_only_in": here,
            "models": [{ "id": "local/coder", "name": "Coder" }],
            "default_model": "local/coder",
            "turns": [{ "steps": [{ "kind": "text", "text": "Reply from {model}" }] }]
        })),
    );

    let piped = lab.run(&[], "Hello\n");
    assert_eq!(piped.status, 0, "{piped:?}");
    assert_eq!(piped.out, "Reply from local/coder\n", "{piped:?}");
    assert!(!piped.err.contains("No Model is available"), "{piped:?}");
}

#[test]
fn an_empty_catalog_keeps_the_terminal_on_the_selected_harness() {
    use std::os::unix::fs::PermissionsExt;

    let lab = Lab::with_script(json!({"models": []}));
    let program = lab.directory.join("agy");
    fs::write(
        &program,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 1.5.29; exit 0; fi\nexec \"$STUB\" --script \"$SCRIPT\"\n",
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let added = lab.run(
        &[
            "harnesses",
            "add",
            "work",
            "antigravity",
            program.to_str().unwrap(),
            "--env",
            &format!("STUB={}", stub_harness()),
            "--env",
            &format!("SCRIPT={}", lab.directory.join("script.json").display()),
        ],
        "",
    );
    assert_eq!(added.status, 0, "{added:?}");
    let listed = lab.run(&["models", "--harness", "work"], "");
    assert_eq!(listed.status, 0, "{listed:?}");
    assert!(listed.err.contains("crowbar-agent login --harness work"), "{listed:?}");
    assert!(!listed.err.contains("free-models"), "{listed:?}");
    let piped = lab.run(&["--harness", "work"], "1\nhello\n");
    assert_eq!(piped.status, 1, "{piped:?}");
    assert!(piped.err.contains("crowbar-agent login --harness work"), "{piped:?}");
    assert!(!piped.err.contains("free-models"), "{piped:?}");
    let (_keys, screen) = terminal();
    let mut cmd = lab.agent(&["--harness", "work"]);
    cmd.stdin(Stdio::from(screen));
    let mut running = Running::start(cmd);
    running.wait_for_err("crowbar-agent login --harness work");
    assert_eq!(running.ended(), 1);
    assert!(!running.err.lock().unwrap().contains("Choice [1/2]"));
    assert_eq!(lab.run(&["free-models"], "").out, "Free hosted Models: off.\n");
}

#[test]
fn a_changed_harness_cannot_take_a_choice_from_an_earlier_prompt() {
    for choice in ["1", "2"] {
        let lab = Lab::with_script(json!({"no_models_when_free_disabled": true}));
        let (mut keys, screen) = terminal();
        let mut cmd = lab.agent(&[]);
        cmd.stdin(Stdio::from(screen));
        let mut running = Running::start(cmd);
        running.wait_for_err("Choice [1/2]: ");
        let changed = lab.run(&["harnesses", "set", "opencode", "--name", "Other"], "");
        assert_eq!(changed.status, 0, "{changed:?}");
        writeln!(keys, "{choice}").unwrap();
        running.wait_for_err("harness settings changed");
        assert_eq!(running.ended(), 1);
        assert_eq!(lab.run(&["free-models"], "").out, "Free hosted Models: off.\n");
    }
}

#[test]
fn the_terminal_checks_an_effort_only_preference_against_the_models_available_after_connecting() {
    for compatible in [true, false] {
        let lab = Lab::with_script(json!({
            "no_models_when_free_disabled":true,
            "models":[{"id":"writer","name":"Writer","efforts":["high"]},{"id":"reader","name":"Reader","efforts":["low"]}],
            "default_model":"writer",
            "turns":[{"steps":[{"kind":"text","text":"Used {model} {effort}"}]}]
        }));
        let book = lab.directory.join("home/Book");
        fs::create_dir_all(&book).unwrap();
        assert_eq!(lab.run(&["free-models", "on"], "").status, 0);
        let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
        write_framed(&mut person, &json!({"version":1}));
        assert_eq!(read_framed(&mut person)["version"], 1);
        write_framed(&mut person, &json!({"op":"open-project","path":book}));
        let project = read_framed(&mut person)["project"].clone();
        for request in [
            json!({"op":"models","cwd":book}),
            json!({"op":"efforts","cwd":book,"model":"writer"}),
            json!({"op":"set-project-start","project":project,"expected":{},"start":{"effort":"high"}}),
        ] {
            write_framed(&mut person, &request);
            let reply = read_framed(&mut person);
            assert_ne!(reply["reply"], "error", "{reply}");
        }
        assert_eq!(lab.run(&["free-models", "off"], "").status, 0);
        let (mut keys, screen) = terminal();
        let mut cmd = lab.agent(if compatible { &[] } else { &["--model", "reader"] });
        cmd.current_dir(&book).stdin(Stdio::from(screen));
        let mut running = Running::start(cmd);
        wait_for("a connection choice or a refusal", || {
            running.err.lock().unwrap().contains("Choice [1/2]: ") || running.child.try_wait().unwrap().is_some()
        });
        {
            let err = running.err.lock().unwrap();
            assert!(err.contains("Choice [1/2]: "), "{err}");
            assert!(!err.contains("project’s Effort"), "{err}");
        }
        writeln!(keys, "1").unwrap();
        running.wait_for_err("Enabled OpenCode's free hosted Models.");
        if compatible {
            writeln!(keys, "Hello").unwrap();
            running.wait_for_out("Used writer high\n");
            keys.write_all(&[0x04]).unwrap();
            assert_eq!(running.ended(), 0);
        } else {
            running.wait_for_err("does not offer the project’s Effort");
            assert_eq!(running.ended(), 1);
            write_framed(&mut person, &json!({"op":"list"}));
            assert_eq!(read_framed(&mut person)["threads"], json!([]));
        }
    }
}

#[test]
fn an_explicit_model_with_a_truly_empty_catalog_still_offers_connection_choices() {
    connect_with_explicit_model(false);
}

#[test]
fn connecting_can_offer_a_hidden_model_chosen_explicitly() {
    connect_with_explicit_model(true);
}

fn hide_model(lab: &Lab, model: &str) {
    let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    write_framed(&mut person, &json!({"version":1}));
    assert_eq!(read_framed(&mut person)["version"], 1);
    write_framed(&mut person, &json!({"op":"instances"}));
    let mut instance = read_framed(&mut person)["instances"][0].clone();
    instance["models"] = json!({"hidden":[model]});
    write_framed(&mut person, &json!({"op":"update-instance","instance":instance}));
    assert_eq!(read_framed(&mut person)["reply"], "instance");
}

fn connect_with_explicit_model(hidden: bool) {
    let lab = Lab::with_script(json!({
        "no_models_when_free_disabled": true,
        "models":[{"id":"stub/stub-1","name":"Stub One"}],
        "default_model":"stub/stub-1",
        "turns":[{"steps":[{"kind":"text","text":"Reply from {model}"}]}]
    }));
    if hidden {
        hide_model(&lab, "stub/stub-1");
    }
    let (mut keys, screen) = terminal();
    let mut cmd = lab.agent(&["--model", "stub/stub-1"]);
    cmd.stdin(Stdio::from(screen));
    let mut running = Running::start(cmd);
    running.wait_for_err("Choice [1/2]: ");
    keys.write_all(b"1\n").unwrap();
    keys.flush().unwrap();
    running.wait_for_err("Enabled OpenCode's free hosted Models.");
    keys.write_all(b"Hello\n").unwrap();
    keys.flush().unwrap();
    running.wait_for_out("Reply from stub/stub-1\n");
    keys.write_all(&[0x04]).unwrap();
    keys.flush().unwrap();
    assert_eq!(running.ended(), 0);
}

#[test]
fn choice_of_free_models_model_selection_and_login_work_from_the_terminal() {
    let lab = Lab::with_script(json!({
        "no_models_when_free_disabled": true,
        "models": [
            { "id": "stub/stub-1", "name": "Stub One" },
            { "id": "stub/stub-2", "name": "Stub Two" }
        ],
        "default_model": "stub/stub-1",
        "turns": [
            { "steps": [{ "kind": "text", "text": "Reply from {model}" }] },
            { "steps": [{ "kind": "text", "text": "Next from {model}" }] }
        ]
    }));

    let before = lab.run(&["free-models"], "");
    assert_eq!((before.status, before.out.as_str()), (0, "Free hosted Models: off.\n"));

    let empty_models = lab.run(&["models"], "");
    assert_eq!(empty_models.status, 0, "{empty_models:?}");
    assert!(empty_models.err.contains("No Models are available"), "{empty_models:?}");

    let refused = lab.run(&["Hello"], "");
    assert_eq!(refused.status, 1, "{refused:?}");
    assert!(refused.err.contains("No Model is available"), "{refused:?}");

    let piped = lab.run(&[], "1\nHello\n");
    assert_eq!(piped.status, 1, "{piped:?}");
    assert!(piped.err.contains("No Model is available"), "{piped:?}");
    let still_off = lab.run(&["free-models"], "");
    assert_eq!(
        (still_off.status, still_off.out.as_str()),
        (0, "Free hosted Models: off.\n")
    );

    let (mut keys, screen) = terminal();
    let mut cmd = lab.agent(&[]);
    cmd.stdin(Stdio::from(screen));
    let mut running = Running::start(cmd);
    running.wait_for_err("Choice [1/2]: ");
    {
        let err = running.err.lock().unwrap();
        assert!(err.contains("Stub starts in Ask first."), "{err}");
        assert!(!err.contains("starts in Full access."), "{err}");
        assert!(err.contains("1. Use OpenCode's free hosted Models"), "{err}");
        assert!(err.contains("crowbar-agent login --harness opencode"), "{err}");
        assert!(!err.contains("opencode auth login"), "{err}");
    }
    keys.write_all(b"1\n").unwrap();
    keys.flush().unwrap();
    running.wait_for_err("Enabled OpenCode's free hosted Models.");
    keys.write_all(b"Hello\n").unwrap();
    keys.flush().unwrap();
    running.wait_for_out("Reply from stub/stub-1\n");
    keys.write_all(&[0x04]).unwrap();
    keys.flush().unwrap();
    assert_eq!(running.ended(), 0);
    assert_eq!(*running.out.lock().unwrap(), "Reply from stub/stub-1\n");

    let listed = lab.run(&["models"], "");
    assert_eq!(listed.status, 0, "{listed:?}");
    assert!(listed.out.contains("stub/stub-1  Stub One  (default)"), "{listed:?}");
    assert!(listed.out.contains("stub/stub-2  Stub Two"), "{listed:?}");

    let thread = only_thread(&lab);
    let set = lab.run(&["--resume", &thread, "--model", "stub/stub-2"], "");
    assert_eq!(set.status, 0, "{set:?}");
    let next = lab.run(&["--resume", &thread, "Again"], "");
    assert_eq!(
        (next.status, next.out.as_str()),
        (0, "Next from stub/stub-2\n"),
        "{next:?}"
    );

    let fake_bin = lab.directory.join("bin");
    fs::create_dir_all(&fake_bin).unwrap();
    let login_log = lab.directory.join("login-args.txt");
    let fake_opencode = fake_bin.join("opencode");
    fs::write(
        &fake_opencode,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"auth\" ]; then printf '%s\\n' \"$@\" > {}; fi\n",
            login_log.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake_opencode, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let set_prog = lab.run(
        &[
            "harnesses",
            "set",
            "opencode",
            "--program",
            fake_opencode.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(set_prog.status, 0, "{set_prog:?}");
    let mut cmd = lab.agent(&["login"]);
    let path_env = format!("{}:{}", fake_bin.display(), std::env::var("PATH").unwrap_or_default());
    cmd.env("PATH", path_env);
    let ran = Ran::of(run(cmd, ""));
    assert_eq!(ran.status, 0, "{ran:?}");
    assert_eq!(fs::read_to_string(&login_log).unwrap(), "auth\nlogin\n");
}

fn asking_script() -> Value {
    json!({
        "modes": true,
        "turns": [
            {
                "match": "please run",
                "steps": [
                    { "kind": "ask", "id": "c1", "title": "echo hi", "raw_input": { "command": "echo hi && id -un" }, "output": "hi" },
                    { "kind": "text", "text": "Ran." }
                ]
            }
        ]
    })
}

#[test]
fn a_request_shows_its_command_and_is_answered_from_another_terminal() {
    let mut script = asking_script();
    let step = &mut script["turns"][0]["steps"][0];
    step["raw_input"]["CommandLine"] = json!("unrelated input");
    step["options"] = json!([
        {"optionId":"once", "kind":"allow_once", "name":"Allow once"},
        {"optionId":"always", "kind":"allow_always", "name":"Always allow\nFuture runs \u{1b}[0mwill not ask.",
         "_meta":{"agy.security.warning":{"message":"unrelated metadata"}}},
        {"optionId":"reject", "kind":"reject_once", "name":"Reject"}
    ]);
    let lab = Lab::with_script(script);
    let mut waiting = Running::start(lab.agent(&["please run it"]));
    waiting.wait_for_err("[request] Run: echo hi && id -un");
    let (thread, request) = waiting.answer_ids();

    let listed = lab.run(&["--list"], "");
    assert!(listed.out.contains("(waiting for you)"), "{listed:?}");
    let status = lab.run(&["status"], "");
    assert!(
        status.out.contains(&format!("Waiting for you: {thread}.")),
        "{status:?}"
    );

    let wrong = lab.run(&["--resume", &thread, "--answer", &request, "maybe"], "");
    assert_eq!(wrong.status, 1, "{wrong:?}");
    assert!(wrong.err.contains("does not offer maybe"), "{wrong:?}");
    let answered = lab.run(&["--resume", &thread, "--answer", &request, "once"], "");
    assert_eq!(
        (answered.status, answered.err.as_str()),
        (0, "Answered once.\n"),
        "{answered:?}"
    );

    assert_eq!(waiting.ended(), 0);
    assert_eq!(waiting.out.lock().unwrap().as_str(), "Ran.\n");
    assert!(waiting.err.lock().unwrap().contains("[request] answered: once"));
    let shown = waiting.err.lock().unwrap();
    assert!(
        shown.contains("always: Always allow\n    Future runs ␛[0mwill not ask."),
        "{shown}"
    );
    assert!(!shown.contains("unrelated"));
    assert!(!shown.contains('\u{1b}'));
    assert!(lab.rpc_messages().contains(r#""optionId":"once""#));
}

#[test]
fn a_request_is_answered_at_the_prompt_on_a_terminal() {
    let lab = Lab::with_script(asking_script());
    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["please run it"]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::piped())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    let mut bytes = [0u8; 4096];
    let read_until = |keys: &mut fs::File, shown: &mut Vec<u8>, bytes: &mut [u8], text: &str| {
        while !String::from_utf8_lossy(shown).contains(text) {
            let count = keys.read(bytes).expect("the terminal shows more");
            assert!(count > 0, "the terminal closed before {text:?}");
            shown.extend_from_slice(&bytes[..count]);
        }
    };
    read_until(&mut keys, &mut shown, &mut bytes, "Answer [once/always/no]: ");
    keys.write_all(b"maybe\n").unwrap();
    read_until(&mut keys, &mut shown, &mut bytes, "maybe\r\nAnswer [once/always/no]: ");
    keys.write_all(b"always\n").unwrap();
    read_until(&mut keys, &mut shown, &mut bytes, "[request] answered: always");
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    assert_eq!(out, "Ran.\n");
}

#[test]
fn the_terminal_describes_codex_settings_until_its_access_is_known() {
    let mut lab = Lab::empty();
    lab.kind = "codex";
    lab.start_with_mode(uid(), Some(&asking_script()), None);
    for command in ["default-mode", "status"] {
        let shown = lab.run(&[command], "");
        assert_eq!(shown.status, 0, "{shown:?}");
        assert!(
            shown
                .out
                .contains("Codex uses config.toml when set and otherwise starts in Auto."),
            "{shown:?}"
        );
    }
}

#[test]
fn querying_auto_explains_how_opencode_starts() {
    let mut lab = Lab::empty();
    lab.kind = "claude-code";
    lab.start_with_mode(uid(), Some(&asking_script()), None);
    let shown = lab.run(&["default-mode"], "");
    assert_eq!(shown.status, 0, "{shown:?}");
    assert!(shown.out.contains("New threads start in Auto."), "{shown:?}");
    assert!(
        shown.out.contains("OpenCode has no Auto and starts in Full access."),
        "{shown:?}"
    );
}

#[test]
fn a_thread_s_mode_and_the_starting_mode_are_set_from_the_terminal() {
    let mut lab = Lab::empty();
    lab.start_with_mode(uid(), Some(&asking_script()), None);
    let shown = lab.run(&["default-mode"], "");
    assert_eq!(
        (shown.status, shown.out.as_str()),
        (0, "New threads start in Full access.\n")
    );
    let auto = lab.run(&["default-mode", "auto"], "");
    assert_eq!(auto.status, 0, "{auto:?}");
    assert!(auto.err.contains("OpenCode has no Auto and starts in Full access."));
    assert_eq!(
        lab.run(&["default-mode"], "").out,
        "New threads start in Full access.\n"
    );

    let full = lab.run(&["--mode", "full-access", "please run it"], "");
    assert_eq!((full.status, full.out.as_str()), (0, "Ran.\n"), "{full:?}");
    assert!(!full.err.contains("[request]"), "{full:?}");
    let thread = only_thread(&lab);

    let set = lab.run(&["--resume", &thread, "--mode", "plan"], "");
    assert_eq!(
        (set.status, set.err.clone()),
        (0, format!("{thread} is now in Plan.\n"))
    );
    let bad = lab.run(&["--resume", &thread, "--mode", "yolo"], "");
    assert_eq!(bad.status, 1, "{bad:?}");
    assert!(bad.err.contains("There is no mode yolo."), "{bad:?}");

    let set = lab.run(&["default-mode", "full-access"], "");
    assert_eq!(
        (set.status, set.err.as_str()),
        (0, "New threads start in Full access.\n")
    );
    let next = lab.run(&["please run it again"], "");
    assert_eq!((next.status, next.out.as_str()), (0, "Ran.\n"), "{next:?}");
    let bad = lab.run(&["default-mode", "plan"], "");
    assert_eq!(bad.status, 1, "{bad:?}");
}

fn screen_until(keys: &mut fs::File, shown: &mut Vec<u8>, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut bytes = [0u8; 4096];
    while !String::from_utf8_lossy(shown).contains(text) {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            !left.is_zero(),
            "the terminal never showed {text:?}: {}",
            String::from_utf8_lossy(shown)
        );
        let mut poll = libc::pollfd {
            fd: keys.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut poll, 1, left.as_millis() as libc::c_int) } <= 0 {
            continue;
        }
        let count = keys.read(&mut bytes).expect("the terminal shows more");
        assert!(count > 0, "the terminal closed before {text:?}");
        shown.extend_from_slice(&bytes[..count]);
    }
}

fn private_request() -> Value {
    json!({
        "request":"r-1","kind":"request_secret","title":"Example sign-in","state":"waiting",
        "secret":{"reason":"Connect to the service","url":"https://example.org/sign-in",
            "ttl_seconds":86400,"expires_at":4102444800_i64,
            "fields":[
                {"name":"login","label":"Login","secret":false},
                {"name":"password","label":"Password"},
                {"name":"code","label":"Code","optional":true}
            ]}
    })
}

fn end_private_request(stream: &mut UnixStream, answer: &str) {
    write_framed(
        stream,
        &json!({"event":"request","thread":"t-1","turn":1,"request":"r-1",
        "kind":"request_secret","title":"Example sign-in","state":"answered","answer":answer}),
    );
    write_framed(stream, &json!({"event":"done","thread":"t-1","turn":1}));
}

#[test]
fn private_terminal_waits_for_the_late_answer_to_reach_a_follow_up() {
    for (end, delivered) in [("done", true), ("interrupted", true), ("done", false)] {
        private_terminal_delivery(end, delivered);
    }
}

fn private_terminal_delivery(end: &str, delivered: bool) {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let (mut keys, screen) = terminal();
    let child = lab
        .agent(&["--resume", "t-1", "Connect"])
        .stdin(screen.try_clone().unwrap())
        .stderr(screen)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(read_framed(&mut stream), json!({"version":1}));
    write_framed(&mut stream, &json!({"version":1}));
    let send = read_framed(&mut stream);
    assert_eq!(send["op"], "send");
    assert_eq!(send["thread"], "t-1");
    write_framed(&mut stream, &json!({"reply":"sent","thread":"t-1","turn":1}));
    answer_no_parent(&mut stream, "t-1");
    let mut card = private_request();
    card["event"] = json!("request");
    card["thread"] = json!("t-1");
    card["turn"] = json!(1);
    card["secret"]["fields"] = json!([{"name":"password","label":"Password"}]);
    write_framed(&mut stream, &card);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Password (hidden): ");
    write_framed(&mut stream, &json!({"event":end,"thread":"t-1","turn":1}));
    keys.write_all(b"example-hidden-input\n").unwrap();
    let submitted = read_framed(&mut stream);
    assert_eq!(submitted["op"], "answer-secret");
    assert_eq!(submitted["request"], "r-1");
    assert!(submitted["values"] == json!({"password":"example-hidden-input"}));
    write_framed(&mut stream, &json!({"reply":"ok"}));
    card.as_object_mut().unwrap().remove("secret");
    card["state"] = json!("answered");
    card["answer"] = json!("submitted");
    write_framed(&mut stream, &card);
    screen_until(&mut keys, &mut shown, "Submitted");
    if !delivered {
        card["state"] = json!("withdrawn");
        card["answer"] = json!("undelivered");
        write_framed(&mut stream, &card);
        screen_until(&mut keys, &mut shown, "Couldn’t deliver input");
        drop(stream);
        let ran = child.wait_with_output().unwrap();
        assert!(ran.status.success());
        assert!(!String::from_utf8_lossy(&shown).contains("example-hidden-input"));
        return;
    }
    write_framed(
        &mut stream,
        &json!({"event":"message","origin":"private-input","thread":"t-1","turn":2,
        "text":"Private input provided for turn 1."}),
    );
    card["answer"] = json!("provided");
    write_framed(&mut stream, &card);
    screen_until(&mut keys, &mut shown, "Provided");
    write_framed(
        &mut stream,
        &json!({"event":"text","thread":"t-1","turn":2,"text":"Connected."}),
    );
    write_framed(&mut stream, &json!({"event":"done","thread":"t-1","turn":2}));
    drop(stream);
    let ran = child.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&ran.stdout);
    assert_eq!(ran.status.success(), end == "done");
    assert!(out.contains("Connected."), "{out}");
    assert!(!out.contains("example-hidden-input"));
    assert!(!String::from_utf8_lossy(&shown).contains("example-hidden-input"));
}

#[test]
fn private_terminal_answers_do_not_echo_or_enter_the_next_message() {
    for action in ["submit", "decline", "another client"] {
        let lab = Lab::empty();
        let socket = lab.directory.join("runtime/crowbar-lever");
        fs::create_dir_all(&socket).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
        let (mut keys, screen) = terminal();
        let mut child = lab
            .agent(&["--resume", "t-1"])
            .stdin(screen.try_clone().unwrap())
            .stderr(screen)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read_framed(&mut stream), json!({"version":1}));
        write_framed(&mut stream, &json!({"version":1}));
        assert_eq!(read_framed(&mut stream), json!({"op":"resume","thread":"t-1"}));
        write_framed(
            &mut stream,
            &json!({"reply":"resumed","thread":"t-1","working":true,"turns":[
                {"turn":1,"state":"working","message":"Connect","answer":"","requests":[private_request()]}
            ]}),
        );
        let mut shown = Vec::new();
        screen_until(&mut keys, &mut shown, "Login: ");
        assert!(String::from_utf8_lossy(&shown).contains("This request closes in "));
        keys.write_all(b"visible-\x1b[3~login\n").unwrap();
        screen_until(&mut keys, &mut shown, "Password (hidden): ");
        assert!(String::from_utf8_lossy(&shown).contains("visible-login"));
        keys.write_all(b"example-\x1b[Dhidden-\x1bOFinput").unwrap();
        let mut outcome = "provided";
        if action != "another client" {
            if action == "submit" {
                keys.write_all(b"\n").unwrap();
                screen_until(&mut keys, &mut shown, "Code (optional) (hidden): ");
                keys.write_all(b"\n").unwrap();
            } else {
                keys.write_all(&[4]).unwrap();
                outcome = "declined";
            }
            let frame = read_framed(&mut stream);
            assert_eq!(frame["op"], "answer-secret");
            assert_eq!(frame["request"], "r-1");
            if action == "submit" {
                assert!(frame["values"] == json!({"login":"visible-login","password":"example-hidden-input"}));
            } else {
                assert_eq!(frame.get("values"), Some(&Value::Null));
            }
            write_framed(&mut stream, &json!({"reply":"ok"}));
        }
        end_private_request(&mut stream, outcome);
        if action == "another client" {
            screen_until(&mut keys, &mut shown, "Provided");
            keys.write_all(b"remaining-private-text\n").unwrap();
        }
        screen_until(&mut keys, &mut shown, "> ");
        let receipt = if outcome == "provided" { "Provided" } else { "Declined" };
        assert!(String::from_utf8_lossy(&shown).contains(receipt));
        assert!(!String::from_utf8_lossy(&shown).contains("example-hidden-input"));
        assert!(!String::from_utf8_lossy(&shown).contains("remaining-private-text"));
        keys.write_all(b"next message\n").unwrap();
        let next = read_framed(&mut stream);
        assert_eq!(next["op"], "send");
        assert_eq!(next["text"], "next message");
        write_framed(&mut stream, &json!({"reply":"sent","thread":"t-1","turn":2}));
        write_framed(&mut stream, &json!({"event":"done","thread":"t-1","turn":2}));
        shown.clear();
        screen_until(&mut keys, &mut shown, "> ");
        assert!(String::from_utf8_lossy(&shown).contains("next message"));
        keys.write_all(&[4]).unwrap();
        assert!(child.wait().unwrap().success());
    }
}

fn served_note(revision: u64, text: &str) -> Value {
    json!({"note":"n-1","kind":"fact","text":text,"source":"plans/paper.md","from_agent":true,
        "created":1_790_000_000,"updated":1_790_200_000,"revision":revision})
}

#[test]
fn notes_are_printed_as_markdown_and_never_overwritten_from_a_terminal() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let find = json!({"op":"project-notes","project":"Book"});
    let found = json!({"reply":"project-notes","project":"p-book","name":"Book","total":1,
        "notes":[served_note(2, "Print on A4.\u{1b}[2J\n\n- both sides")]});
    let edited = json!({"op":"keep-note","project":"p-book","note":"n-1","expected_revision":2,
        "draft":{"kind":"decision","text":"Print on A4.\u{1b}[2J\n\n- both sides"}});
    let changed = json!({"reply":"note-changed","project":"p-book","note":"n-1","now":served_note(3, "Print on A4.")});
    type Case<'a> = (&'a [&'a str], Vec<(Value, Value)>, bool, &'a str);
    let edit = [
        "notes",
        "Book",
        "edit",
        "n-1",
        "--kind",
        "decision",
        "--no-source",
        "--expect",
    ];
    let edit = |revision| edit.into_iter().chain([revision]).collect::<Vec<_>>();
    let (stale, current) = (edit("1"), edit("2"));
    let rewritten = "The note changed since you read it. Nothing was saved. It now says:\n\n## Fact";
    let cases: [Case<'_>; 7] = [
        (
            &["notes", "Book"],
            vec![(find.clone(), found.clone())],
            true,
            "# Notes for Book\n\n## Fact · 2026-09-2",
        ),
        (
            &["notes", "Book", "--search", "A4", "--kind", "fact"],
            vec![(
                json!({"op":"project-notes","project":"Book","search":"A4","kind":"fact"}),
                json!({"reply":"project-notes","project":"p-book","name":"Book","notes":[],"total":3}),
            )],
            true,
            "None of the 3 notes matches.",
        ),
        (
            &["notes", "Book", "--search", "A4"],
            vec![(
                json!({"op":"project-notes","project":"Book","search":"A4"}),
                json!({"reply":"project-notes","project":"p-book","name":"Book","notes":[],"total":1}),
            )],
            true,
            "The only note does not match.",
        ),
        (&stale, vec![(find.clone(), found.clone())], false, rewritten),
        (&current, vec![(find, found), (edited, changed)], false, rewritten),
        (
            &["notes", "Book", "add", "fact", "Fold twice."],
            vec![(
                json!({"op":"keep-note","project":"Book","draft":{"kind":"fact","text":"Fold twice."}}),
                json!({"reply":"error","code":"refused","message":"This project has 500 notes."}),
            )],
            false,
            "This project has 500 notes.",
        ),
        (
            &["notes", "Book", "forget", "n-1", "--expect", "2"],
            vec![(
                json!({"op":"forget-note","project":"Book","note":"n-1","expected_revision":2}),
                json!({"reply":"note-forgotten","project":"p-book","note":"n-1"}),
            )],
            true,
            "Forgotten.",
        ),
    ];
    for (args, exchange, succeeds, says) in cases {
        let child = lab.agent(args).spawn().unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read_framed(&mut stream), json!({"version":1}));
        write_framed(&mut stream, &json!({"version":1}));
        for (mut asked, reply) in exchange {
            if asked["note"].is_string() && args.contains(&"--no-source") {
                asked["draft"]["source"] = json!("");
            }
            assert_eq!(read_framed(&mut stream), asked, "{args:?}");
            write_framed(&mut stream, &reply);
        }
        let ran = child.wait_with_output().unwrap();
        let text = String::from_utf8([ran.stdout, ran.stderr].concat()).unwrap();
        assert_eq!(ran.status.success(), succeeds, "{args:?} {text}");
        assert!(text.contains(says), "{args:?} {text}");
        assert!(!text.contains('\u{1b}'), "{text}");
        if args.len() == 2 {
            for part in [
                "- both sides",
                "`n-1` · revision 2 · suggested by the Agent · corrected ",
                "Source: plans/paper.md",
            ] {
                assert!(text.contains(part), "{text}");
            }
        }
    }
}

#[test]
fn a_terminal_shows_all_of_the_agents_note_before_the_person_keeps_it() {
    let long: String = (1..=90)
        .map(|n| format!("{n:02} {}\n", "wide ".repeat(8).trim_end()))
        .collect();
    let long = long.trim_end();
    let source = format!("https://example.org/{}", "a".repeat(280));
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let (mut keys, screen) = terminal();
    let mut child = lab
        .agent(&["--resume", "t-1"])
        .stdin(screen.try_clone().unwrap())
        .stderr(screen)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    read_framed(&mut stream);
    write_framed(&mut stream, &json!({"version":1}));
    read_framed(&mut stream);
    write_framed(
        &mut stream,
        &json!({"reply":"resumed","thread":"t-1","working":true,"turns":[
            {"turn":1,"state":"working","message":"Remember it","answer":"","requests":[
                {"request":"r-1","kind":"keep_note","title":"Keep this note?","state":"waiting",
                 "note":{"kind":"fact","text":long,"source":source}}]}
        ]}),
    );
    let mut shown = Vec::new();
    let prompt = "Keep it [yes/no]: ";
    screen_until(&mut keys, &mut shown, prompt);
    let text = String::from_utf8_lossy(&shown).into_owned();
    let lines: Vec<_> = text.lines().map(str::trim_end).collect();
    let printed: Vec<_> = lines.iter().filter_map(|line| line.strip_prefix("  | ")).collect();
    assert_eq!(printed.join("\n"), long);
    for part in [
        "Keep this note for later threads",
        "Kind: fact",
        &format!("Source: {source}"),
    ] {
        assert!(text.contains(part), "{text}");
    }
    shown.clear();
    keys.write_all(b"text Print on A5.\n").unwrap();
    screen_until(&mut keys, &mut shown, prompt);
    keys.write_all(b"YES\n").unwrap();
    let kept = json!({"op":"answer","thread":"t-1","request":"r-1","answer":"once"});
    assert_eq!(read_framed(&mut stream), kept);
    shown.clear();
    write_framed(
        &mut stream,
        &json!({"reply":"error","code":"invalid-answer","message":"This project is full.","request":"r-1"}),
    );
    screen_until(&mut keys, &mut shown, prompt);
    keys.write_all(b"yes\n").unwrap();
    assert_eq!(read_framed(&mut stream), kept);
    write_framed(
        &mut stream,
        &json!({"reply":"note-kept","project":"p-book","note":served_note(1, "Print on A4.")}),
    );
    write_framed(
        &mut stream,
        &json!({"event":"request","thread":"t-1","turn":1,"request":"r-1","kind":"keep_note",
            "title":"Keep this note?","state":"answered","answer":"once"}),
    );
    write_framed(&mut stream, &json!({"event":"done","thread":"t-1","turn":1}));
    shown.clear();
    screen_until(&mut keys, &mut shown, "> ");
    assert!(String::from_utf8_lossy(&shown).contains("Project note · Kept"));
    keys.write_all(&[4]).unwrap();
    assert!(child.wait().unwrap().success());
}

fn thread_request(id: &str, search: &str) -> Value {
    json!({"request":id,"kind":"request_thread","title":"Review the draft","state":"waiting",
        "choice":{"search":search}})
}

#[test]
fn a_terminal_offers_the_persons_threads_and_sends_only_the_one_they_choose() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let (mut keys, screen) = terminal();
    let mut child = lab
        .agent(&["--resume", "t-1"])
        .stdin(screen.try_clone().unwrap())
        .stderr(screen)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(read_framed(&mut stream), json!({"version":1}));
    write_framed(&mut stream, &json!({"version":1}));
    assert_eq!(read_framed(&mut stream), json!({"op":"resume","thread":"t-1"}));
    write_framed(
        &mut stream,
        &json!({"reply":"resumed","thread":"t-1","working":true,"turns":[
            {"turn":1,"state":"working","message":"Review it","answer":"",
             "requests":[thread_request("r-1", "draft"), thread_request("r-2", "nowhere")]}
        ]}),
    );
    let offer = |stream: &mut UnixStream| {
        assert_eq!(read_framed(stream)["op"], "list");
        let row = |id: &str, title: &str, updated: i64, model: &str| json!({"thread":id,"title":title,"updated":updated,"harness_name":"Codex","instance":"codex","model":model});
        let mut book = row("t-2", "First draft", 10, "large");
        book["project"] = json!("p-book");
        let mut old = row("t-4", "Archived draft", 40, "small");
        old["archived"] = json!(true);
        write_framed(
            stream,
            &json!({"reply":"list","threads":[row("t-1", "Review", 50, "small"), book, row("t-3", "Trip\u{1b}[2J", 30, "small"), old]}),
        );
        assert_eq!(read_framed(stream)["op"], "projects");
        write_framed(
            stream,
            &json!({"reply":"projects","projects":[{"id":"p-book","name":"Book","primary":"/book"}]}),
        );
    };
    let mut shown = Vec::new();
    offer(&mut stream);
    screen_until(&mut keys, &mut shown, "Thread [1 to allow / words to search / no]: ");
    let text = String::from_utf8_lossy(&shown).into_owned();
    assert!(
        text.contains("Let the Agent read one of your threads? Review the draft"),
        "{text}"
    );
    assert!(text.contains("1. First draft · Book · "), "{text}");
    assert!(text.contains("Its text goes to Codex · small."), "{text}");
    assert!(!text.contains("Archived draft") && !text.contains("Trip"), "{text}");
    assert!(
        text.contains("Search: draft · 1 of 2 threads. Press Enter to clear it."),
        "{text}"
    );
    for (typed, said) in [
        ("zebra", "No thread matches zebra. Press Enter to clear the search."),
        ("1", "No thread matches 1."),
    ] {
        shown.clear();
        keys.write_all(format!("{typed}\n").as_bytes()).unwrap();
        screen_until(&mut keys, &mut shown, "Thread [words to search / no]: ");
        let text = String::from_utf8_lossy(&shown).into_owned();
        assert!(text.contains(said) && !text.contains("First draft"), "{text}");
    }
    shown.clear();
    keys.write_all(b"\n").unwrap();
    screen_until(&mut keys, &mut shown, "Thread [1..2 to allow / words to search / no]: ");
    let text = String::from_utf8_lossy(&shown).into_owned();
    assert!(
        text.contains("1. Trip") && text.contains("2. First draft") && !text.contains("Search:"),
        "{text}"
    );
    shown.clear();
    keys.write_all(b"trip\n").unwrap();
    screen_until(&mut keys, &mut shown, "Thread [1 to allow");
    let text = String::from_utf8_lossy(&shown).into_owned();
    assert!(text.contains("1. Trip") && text.contains(" · No project · "), "{text}");
    assert!(
        !text.contains("\u{1b}[2J") && !text.contains("Its text goes to"),
        "{text}"
    );
    keys.write_all(b"1\n").unwrap();
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"answer","thread":"t-1","request":"r-1","answer":"once","responses":{"thread":"t-3"}})
    );
    write_framed(&mut stream, &json!({"reply":"ok"}));
    let chosen = json!({"thread_id":"t-3","title":"Trip"});
    let settled = |choice: Value| {
        json!({"event":"request","thread":"t-1","turn":1,"request":"r-1","kind":"request_thread",
            "title":"Review the draft","state":"answered","answer":"once","choice":choice})
    };
    write_framed(&mut stream, &settled(json!({"chosen":chosen,"readable":true})));
    offer(&mut stream);
    shown.clear();
    screen_until(&mut keys, &mut shown, "Thread [1..2 to allow / words to search / no]: ");
    let text = String::from_utf8_lossy(&shown).into_owned();
    assert!(text.contains("Trip (t-3) · No project · Readable this turn"), "{text}");
    assert!(
        text.contains("crowbar-agent --resume t-1 --answer r-1 take-back"),
        "{text}"
    );
    assert!(
        text.find("1. Trip").unwrap() < text.find("2. First draft").unwrap(),
        "{text}"
    );
    keys.write_all(b"no\n").unwrap();
    assert_eq!(
        read_framed(&mut stream),
        json!({"op":"answer","thread":"t-1","request":"r-2","answer":"no"})
    );
    write_framed(&mut stream, &json!({"reply":"ok"}));
    let mut declined = thread_request("r-2", "nowhere");
    declined["event"] = json!("request");
    declined["thread"] = json!("t-1");
    declined["turn"] = json!(1);
    declined["state"] = json!("answered");
    declined["answer"] = json!("no");
    write_framed(&mut stream, &declined);
    write_framed(&mut stream, &settled(json!({"chosen":chosen})));
    write_framed(&mut stream, &json!({"event":"done","thread":"t-1","turn":1}));
    shown.clear();
    screen_until(&mut keys, &mut shown, "> ");
    let text = String::from_utf8_lossy(&shown).into_owned();
    assert!(text.contains("Review the draft · Not allowed"), "{text}");
    assert!(text.contains("Trip (t-3) · No project · Access ended"), "{text}");
    keys.write_all(&[4]).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_pipe_cannot_supply_a_private_answer_or_forward_it_to_chat_afterwards() {
    let lab = Lab::empty();
    let turns = json!([{"turn":1,"state":"working","message":"Connect","answer":"","requests":[private_request()]}]);
    let (mut client, mut stream) = resume_for_links(&lab, turns);
    client.wait_for_err("Answer in the drawer");
    client
        .child
        .stdin
        .take()
        .unwrap()
        .write_all(b"private-test-only\n")
        .unwrap();
    end_private_request(&mut stream, "provided");
    let mut frames = Vec::new();
    stream.read_to_end(&mut frames).unwrap();
    assert!(frames.is_empty());
    assert_eq!(client.ended(), 0);
    assert!(!client.err.lock().unwrap().contains("private-test-only"));
}

#[test]
fn requests_that_wait_after_their_turn_are_each_asked_for_and_then_the_thread_takes_a_message() {
    use std::os::unix::net::UnixListener;

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    let request = |id: &str, command: &str, state: &str| {
        json!({
            "request": id, "kind": "command", "title": command, "detail": command, "state": state,
            "answers": [{ "answer": "once", "name": "Allow once" }, { "answer": "no", "name": "Reject" }]
        })
    };
    let waiting = [
        request("r-1", "make", "waiting"),
        request("r-2", "make test", "waiting"),
    ];
    let lever = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream), json!({ "op": "resume", "thread": "t-1" }));
        write_framed(
            &mut stream,
            &json!({
                "reply": "resumed", "thread": "t-1", "title": "Build", "cwd": "/tmp",
                "started": 1, "updated": 2, "working": false, "mode": "ask-first",
                "turns": [{
                    "turn": 1, "message": "build it", "answer": "Built.", "state": "done",
                    "acts": [], "requests": waiting, "notes": []
                }]
            }),
        );
        let mut answers = Vec::new();
        for _ in 0..2 {
            let answer = read_framed(&mut stream);
            write_framed(&mut stream, &json!({ "reply": "ok" }));
            let id = answer["request"].as_str().unwrap().to_string();
            let mut ended = request(&id, "", "answered");
            ended["answer"] = answer["answer"].clone();
            ended["event"] = json!("request");
            ended["thread"] = json!("t-1");
            ended["turn"] = json!(1);
            write_framed(&mut stream, &ended);
            answers.push((id, answer["answer"].as_str().unwrap().to_string()));
        }
        // Hold the mock connection open until crowbar-agent disconnects.
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        answers
    });

    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["--resume", "t-1"]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::null())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "[request] Run: make\r\nAnswer [once/no]: ");
    keys.write_all(b"once\n").unwrap();
    screen_until(
        &mut keys,
        &mut shown,
        "[request] answered: once\r\n[request] Run: make test\r\nAnswer [once/no]: ",
    );
    keys.write_all(b"no\n").unwrap();
    screen_until(&mut keys, &mut shown, "[request] answered: no\r\n> ");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    assert_eq!(
        lever.join().unwrap(),
        [
            ("r-1".to_string(), "once".to_string()),
            ("r-2".to_string(), "no".to_string())
        ]
    );
}

#[test]
fn a_request_that_comes_while_the_prompt_waits_is_asked_for_there() {
    let lab = Lab::with_script(json!({
        "modes": true,
        "turns": [{
            "steps": [{ "kind": "text", "text": "Done here." }],
            "after": [
                { "kind": "pause_ms", "ms": 400 },
                { "kind": "ask", "id": "c7", "title": "make", "raw_input": { "command": "make" } }
            ]
        }]
    }));
    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&[]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::null())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "> ");
    keys.write_all(b"hello\n").unwrap();
    screen_until(
        &mut keys,
        &mut shown,
        "[request] Run: make\r\nAnswer [once/always/no]: ",
    );
    keys.write_all(b"once\n").unwrap();
    screen_until(&mut keys, &mut shown, "[request] answered: once\r\n> ");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    // Lever forwards answers asynchronously, so the harness RPC may arrive after client exit.
    wait_for("the harness to take the answer", || {
        lab.rpc_messages().contains(r#""optionId":"once""#)
    });
}

#[test]
fn a_request_that_waits_when_its_turn_ends_is_still_asked_for_before_the_prompt() {
    use std::os::unix::net::UnixListener;

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    let request = |state: &str| {
        json!({
            "event": "request", "thread": "t-1", "turn": 1, "request": "r-1", "kind": "command",
            "title": "make", "detail": "make", "state": state,
            "answers": [{ "answer": "once", "name": "Allow once" }, { "answer": "no", "name": "Reject" }]
        })
    };
    let lever = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream)["op"], "models");
        write_framed(
            &mut stream,
            &json!({ "reply": "models", "supported": false, "models": [], "free_hosted_models": false, "modes": [] }),
        );
        assert_eq!(read_framed(&mut stream)["op"], "send");
        write_framed(&mut stream, &json!({ "reply": "sent", "thread": "t-1", "turn": 1 }));
        write_framed(&mut stream, &request("waiting"));
        write_framed(&mut stream, &json!({ "event": "done", "thread": "t-1", "turn": 1 }));
        let answer = read_framed(&mut stream);
        write_framed(&mut stream, &json!({ "reply": "ok" }));
        let mut answered = request("answered");
        answered["answer"] = json!("once");
        write_framed(&mut stream, &answered);
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        answer
    });

    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&[]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::null())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "> ");
    keys.write_all(b"go\n").unwrap();
    screen_until(&mut keys, &mut shown, "Answer [once/no]: ");
    // Give the turn's end time to come before the answer is typed.
    std::thread::sleep(Duration::from_millis(300));
    keys.write_all(b"once\n").unwrap();
    screen_until(&mut keys, &mut shown, "[request] answered: once\r\n> ");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    assert_eq!(
        lever.join().unwrap(),
        json!({ "op": "answer", "thread": "t-1", "request": "r-1", "answer": "once" })
    );
}

#[test]
fn a_turn_another_client_begins_while_a_request_is_asked_shows_and_ctrl_c_stops_only_the_requests_turn() {
    use std::os::unix::net::UnixListener;

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    let request = |id: &str, turn: u64, state: &str| {
        json!({
            "event": "request", "thread": "t-1", "turn": turn, "request": id, "kind": "command",
            "title": "make", "detail": "make", "state": state,
            "answers": [{ "answer": "once", "name": "Allow once" }, { "answer": "no", "name": "Reject" }]
        })
    };
    let lever = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream)["op"], "resume");
        let mut waiting = request("r-1", 1, "waiting");
        for key in ["event", "thread", "turn"] {
            waiting.as_object_mut().unwrap().remove(key);
        }
        write_framed(
            &mut stream,
            &json!({
                "reply": "resumed", "thread": "t-1", "title": "Build", "cwd": "/tmp",
                "started": 1, "updated": 2, "working": false, "mode": "ask-first",
                "turns": [{ "turn": 1, "message": "build it", "answer": "Built.", "state": "done",
                            "acts": [], "requests": [waiting], "notes": [] }]
            }),
        );
        std::thread::sleep(Duration::from_millis(300));
        for event in [
            json!({ "event": "message", "thread": "t-1", "turn": 2, "text": "from elsewhere" }),
            json!({ "event": "text", "thread": "t-1", "turn": 2, "text": "Two." }),
            json!({ "event": "done", "thread": "t-1", "turn": 2 }),
        ] {
            write_framed(&mut stream, &event);
        }
        let answer = read_framed(&mut stream);
        write_framed(&mut stream, &json!({ "reply": "ok" }));
        let mut answered = request("r-1", 1, "answered");
        answered["answer"] = json!("once");
        write_framed(&mut stream, &answered);
        std::thread::sleep(Duration::from_millis(300));
        write_framed(&mut stream, &request("r-2", 2, "waiting"));
        std::thread::sleep(Duration::from_millis(200));
        write_framed(
            &mut stream,
            &json!({ "event": "message", "thread": "t-1", "turn": 3, "text": "third" }),
        );
        write_framed(
            &mut stream,
            &json!({ "event": "failed", "thread": "t-1", "turn": 3, "message": "No more." }),
        );
        let stop = read_framed(&mut stream);
        write_framed(&mut stream, &json!({ "reply": "ok" }));
        write_framed(&mut stream, &request("r-2", 2, "withdrawn"));
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        (answer, stop)
    });

    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["--resume", "t-1"]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::piped())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Answer [once/no]: ");
    std::thread::sleep(Duration::from_millis(600));
    keys.write_all(b"once\n").unwrap();
    screen_until(&mut keys, &mut shown, "[request] answered: once\r\n> ");
    shown.clear();
    screen_until(&mut keys, &mut shown, "Answer [once/no]: ");
    screen_until(&mut keys, &mut shown, "The Agent gave no answer: No more.");
    // SAFETY: sending Ctrl-C's signal to our own child process.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    screen_until(&mut keys, &mut shown, "[request] withdrawn");
    keys.write_all(&[4]).unwrap();
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(1));
    let (answer, stop) = lever.join().unwrap();
    assert_eq!(answer["answer"], "once");
    assert_eq!(stop, json!({ "op": "stop", "thread": "t-1", "turn": 2 }));
    assert!(out.contains("> from elsewhere") && out.contains("Two."), "{out:?}");
}

#[test]
fn ctrl_c_turns_down_the_request_asked_by_stopping_its_turn_and_says_how_to_answer_the_next() {
    use std::os::unix::net::UnixListener;

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    let request = |id: &str, turn: u64, state: &str| {
        json!({
            "event": "request", "thread": "t-1", "turn": turn, "request": id, "kind": "command",
            "title": id, "detail": format!("make {id}"), "state": state,
            "answers": [{ "answer": "once", "name": "Allow once" }, { "answer": "no", "name": "Reject" }]
        })
    };
    let lever = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream)["op"], "resume");
        let recorded = |id: &str| {
            let mut r = request(id, 0, "waiting");
            for key in ["event", "thread", "turn"] {
                r.as_object_mut().unwrap().remove(key);
            }
            r
        };
        let turn = |n: u64, id: &str| {
            json!({ "turn": n, "message": "m", "answer": "", "state": "done", "acts": [],
                    "requests": [recorded(id)], "notes": [] })
        };
        write_framed(
            &mut stream,
            &json!({
                "reply": "resumed", "thread": "t-1", "title": "Build", "cwd": "/tmp",
                "started": 1, "updated": 2, "working": false, "mode": "ask-first",
                "turns": [turn(1, "r-1"), turn(2, "r-2")]
            }),
        );
        write_framed(&mut stream, &request("r-1b", 1, "waiting"));
        std::thread::sleep(Duration::from_millis(300));
        write_framed(
            &mut stream,
            &json!({ "event": "message", "thread": "t-1", "turn": 3, "text": "from elsewhere" }),
        );
        let stop = read_framed(&mut stream);
        write_framed(&mut stream, &json!({ "reply": "ok" }));
        write_framed(&mut stream, &request("r-1", 1, "withdrawn"));
        write_framed(&mut stream, &request("r-1b", 1, "withdrawn"));
        write_framed(
            &mut stream,
            &json!({ "event": "text", "thread": "t-1", "turn": 3, "text": "Three." }),
        );
        write_framed(
            &mut stream,
            &json!({ "event": "failed", "thread": "t-1", "turn": 3, "message": "No more." }),
        );
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        stop
    });

    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["--resume", "t-1"]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::piped())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "[request] Run: make r-1\r\nAnswer [once/no]: ");
    std::thread::sleep(Duration::from_millis(600));
    // SAFETY: sending Ctrl-C's signal to our own child process.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    screen_until(
        &mut keys,
        &mut shown,
        "Answer with: crowbar-agent --resume t-1 --answer r-2 <once|no>",
    );
    screen_until(&mut keys, &mut shown, "The Agent gave no answer: No more.\r\n> ");
    let screen = String::from_utf8_lossy(&shown).into_owned();
    assert!(
        !screen.contains("--answer r-1b"),
        "the Stop withdraws r-1b too: {screen}"
    );
    keys.write_all(&[4]).unwrap();
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert_eq!(
        child.wait().expect("crowbar-agent ends").code(),
        Some(1),
        "turn 3 failed"
    );
    assert!(out.contains("Three."), "{out:?}");
    assert_eq!(
        lever.join().unwrap(),
        json!({ "op": "stop", "thread": "t-1", "turn": 1 })
    );
}

#[test]
fn ctrl_d_while_a_request_waits_leaves_with_how_a_followed_turn_ended() {
    use std::os::unix::net::UnixListener;

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    let lever = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream)["op"], "resume");
        let waiting = json!({ "request": "r-1", "kind": "command", "title": "make", "detail": "make", "state": "waiting",
                              "answers": [{ "answer": "once", "name": "Allow once" }] });
        write_framed(
            &mut stream,
            &json!({
                "reply": "resumed", "thread": "t-1", "title": "Build", "cwd": "/tmp",
                "started": 1, "updated": 2, "working": false, "mode": "ask-first",
                "turns": [{ "turn": 1, "message": "m", "answer": "", "state": "done",
                            "acts": [], "requests": [waiting], "notes": [] }]
            }),
        );
        std::thread::sleep(Duration::from_millis(300));
        write_framed(
            &mut stream,
            &json!({ "event": "message", "thread": "t-1", "turn": 2, "text": "elsewhere" }),
        );
        write_framed(
            &mut stream,
            &json!({ "event": "failed", "thread": "t-1", "turn": 2, "message": "No more." }),
        );
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
    });

    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["--resume", "t-1"]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::null())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "The Agent gave no answer: No more.");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(1));
    lever.join().unwrap();
}

#[test]
fn ctrl_c_on_a_followed_turn_with_nothing_asked_stops_it_and_waits_for_its_end() {
    use std::os::unix::net::UnixListener;

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    let lever = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream)["op"], "resume");
        let waiting = json!({ "request": "r-1", "kind": "command", "title": "make", "detail": "make", "state": "waiting",
                              "answers": [{ "answer": "once", "name": "Allow once" }] });
        write_framed(
            &mut stream,
            &json!({
                "reply": "resumed", "thread": "t-1", "title": "Build", "cwd": "/tmp",
                "started": 1, "updated": 2, "working": false, "mode": "ask-first",
                "turns": [{ "turn": 1, "message": "m", "answer": "", "state": "done",
                            "acts": [], "requests": [waiting], "notes": [] }]
            }),
        );
        std::thread::sleep(Duration::from_millis(300));
        write_framed(
            &mut stream,
            &json!({ "event": "message", "thread": "t-1", "turn": 2, "text": "elsewhere" }),
        );
        assert_eq!(read_framed(&mut stream)["op"], "answer");
        write_framed(&mut stream, &json!({ "reply": "ok" }));
        write_framed(
            &mut stream,
            &json!({ "event": "request", "thread": "t-1", "turn": 1, "request": "r-1", "kind": "command",
                     "title": "make", "detail": "make", "state": "answered", "answer": "once",
                     "answers": [{ "answer": "once", "name": "Allow once" }] }),
        );
        let stop = read_framed(&mut stream);
        let late = |state: &str| {
            json!({ "event": "request", "thread": "t-1", "turn": 2, "request": "r-2", "kind": "command",
                    "title": "make", "detail": "make", "state": state,
                    "answers": [{ "answer": "once", "name": "Allow once" }] })
        };
        write_framed(&mut stream, &late("waiting"));
        write_framed(&mut stream, &json!({ "reply": "ok" }));
        write_framed(&mut stream, &late("withdrawn"));
        write_framed(&mut stream, &json!({ "event": "stopped", "thread": "t-1", "turn": 2 }));
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        stop
    });

    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["--resume", "t-1"]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::null())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Answer [once]: ");
    std::thread::sleep(Duration::from_millis(600));
    keys.write_all(b"once\n").unwrap();
    screen_until(&mut keys, &mut shown, "[request] answered: once");
    // SAFETY: sending Ctrl-C's signal to our own child process.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    screen_until(&mut keys, &mut shown, "Stopped.\r\n> ");
    let screen = String::from_utf8_lossy(&shown).into_owned();
    assert!(!screen.contains("--answer r-2"), "the Stop withdraws r-2: {screen}");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    assert_eq!(
        lever.join().unwrap(),
        json!({ "op": "stop", "thread": "t-1", "turn": 2 })
    );
}

#[test]
fn ctrl_d_at_a_request_after_its_turn_failed_leaves_with_the_failure() {
    use std::os::unix::net::UnixListener;

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    let lever = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream)["op"], "models");
        write_framed(
            &mut stream,
            &json!({ "reply": "models", "supported": false, "models": [], "free_hosted_models": false, "modes": [] }),
        );
        assert_eq!(read_framed(&mut stream)["op"], "send");
        write_framed(&mut stream, &json!({ "reply": "sent", "thread": "t-1", "turn": 1 }));
        write_framed(
            &mut stream,
            &json!({ "event": "request", "thread": "t-1", "turn": 1, "request": "r-1", "kind": "command",
                     "title": "make", "detail": "make", "state": "waiting",
                     "answers": [{ "answer": "once", "name": "Allow once" }] }),
        );
        write_framed(
            &mut stream,
            &json!({ "event": "failed", "thread": "t-1", "turn": 1, "message": "No more." }),
        );
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
    });

    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["build it"]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::null())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "The Agent gave no answer: No more.");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(1));
    lever.join().unwrap();
}

#[test]
fn ctrl_c_just_after_an_answer_stops_the_turn_followed_and_not_the_answered_requests() {
    use std::os::unix::net::UnixListener;

    let lab = Lab::empty();
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    let (has_answer, answer_came) = std::sync::mpsc::channel();
    let lever = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream)["op"], "resume");
        let waiting = json!({ "request": "r-1", "kind": "command", "title": "make", "detail": "make", "state": "waiting",
                              "answers": [{ "answer": "once", "name": "Allow once" }] });
        write_framed(
            &mut stream,
            &json!({
                "reply": "resumed", "thread": "t-1", "title": "Build", "cwd": "/tmp",
                "started": 1, "updated": 2, "working": false, "mode": "ask-first",
                "turns": [{ "turn": 1, "message": "m", "answer": "", "state": "done",
                            "acts": [], "requests": [waiting], "notes": [] }]
            }),
        );
        write_framed(
            &mut stream,
            &json!({ "event": "message", "thread": "t-1", "turn": 2, "text": "elsewhere" }),
        );
        assert_eq!(read_framed(&mut stream)["op"], "answer");
        has_answer.send(()).unwrap();
        let stop = read_framed(&mut stream);
        write_framed(&mut stream, &json!({ "reply": "ok" }));
        write_framed(
            &mut stream,
            &json!({ "event": "request", "thread": "t-1", "turn": 1, "request": "r-1", "kind": "command",
                     "title": "make", "detail": "make", "state": "answered", "answer": "once",
                     "answers": [{ "answer": "once", "name": "Allow once" }] }),
        );
        write_framed(&mut stream, &json!({ "reply": "ok" }));
        write_framed(&mut stream, &json!({ "event": "stopped", "thread": "t-1", "turn": 2 }));
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        stop
    });

    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["--resume", "t-1"]);
    agent
        .stdin(screen.try_clone().expect("the terminal again"))
        .stdout(Stdio::piped())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let (out, _reader) = collect(child.stdout.take().unwrap());
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Answer [once]: ");
    wait_for("turn 2 followed", || out.lock().unwrap().contains("> elsewhere"));
    keys.write_all(b"once\n").unwrap();
    answer_came
        .recv_timeout(Duration::from_secs(10))
        .expect("Lever has the answer");
    // SAFETY: sending Ctrl-C's signal to our own child process.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    screen_until(&mut keys, &mut shown, "Stopped.\r\n> ");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    assert_eq!(
        lever.join().unwrap(),
        json!({ "op": "stop", "thread": "t-1", "turn": 2 })
    );
}

/// A Lever of the test's, for a thread whose turn 1 is done with request
/// r-1 waiting, that hands each frame it reads to `serve` with the stream.
fn lever_resumed_with_r1(
    lab: &Lab,
    serve: impl FnOnce(&mut UnixStream) + Send + 'static,
) -> std::thread::JoinHandle<()> {
    use std::os::unix::net::UnixListener;
    let sock_dir = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("person")).expect("bind a Lever of the test's");
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("crowbar-agent connects");
        assert_eq!(read_framed(&mut stream), json!({ "version": 1 }));
        write_framed(&mut stream, &json!({ "version": 1 }));
        assert_eq!(read_framed(&mut stream)["op"], "resume");
        let waiting = json!({ "request": "r-1", "kind": "command", "title": "make", "detail": "make r-1",
                              "state": "waiting", "answers": [{ "answer": "once", "name": "Allow once" }] });
        write_framed(
            &mut stream,
            &json!({
                "reply": "resumed", "thread": "t-1", "title": "Build", "cwd": "/tmp",
                "started": 1, "updated": 2, "working": false, "mode": "ask-first",
                "turns": [{ "turn": 1, "message": "m", "answer": "", "state": "done",
                            "acts": [], "requests": [waiting], "notes": [] }]
            }),
        );
        serve(&mut stream);
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
    })
}

fn request_event(id: &str, turn: u64, state: &str) -> Value {
    json!({ "event": "request", "thread": "t-1", "turn": turn, "request": id, "kind": "command",
            "title": id, "detail": format!("make {id}"), "state": state,
            "answers": [{ "answer": "once", "name": "Allow once" }] })
}

#[test]
fn a_request_on_its_way_when_ctrl_c_returns_to_the_prompt_is_not_asked_for_there() {
    let lab = Lab::empty();
    let lever = lever_resumed_with_r1(&lab, |stream| {
        assert_eq!(read_framed(stream), json!({ "op": "stop", "thread": "t-1", "turn": 1 }));
        write_framed(stream, &request_event("r-2", 1, "waiting"));
        write_framed(stream, &request_event("r-3", 1, "waiting"));
        let mut answered = request_event("r-3", 1, "answered");
        answered["answer"] = json!("once");
        write_framed(stream, &answered);
        write_framed(stream, &json!({ "reply": "ok" }));
        write_framed(stream, &request_event("r-1", 1, "withdrawn"));
        write_framed(stream, &request_event("r-2", 1, "withdrawn"));
        // Trailing sentinel event so the test knows prior suppressed withdrawals were processed.
        write_framed(
            stream,
            &json!({ "event": "note", "thread": "t-1", "turn": 1, "note": "n-1", "text": "MARK" }),
        );
    });
    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["--resume", "t-1"]);
    agent
        .stdin(screen.try_clone().unwrap())
        .stdout(Stdio::null())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Answer [once]: ");
    // SAFETY: sending Ctrl-C's signal to our own child process.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    screen_until(&mut keys, &mut shown, "[update] MARK");
    let screen = String::from_utf8_lossy(&shown).into_owned();
    assert!(!screen.contains("make r-2") && !screen.contains("make r-3"), "{screen}");
    assert_eq!(screen.matches("[request] withdrawn").count(), 1, "{screen}");
    assert_eq!(screen.matches("[request] answered: once").count(), 1, "{screen}");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    lever.join().unwrap();
}

#[test]
fn a_request_lever_takes_after_it_took_a_stop_is_asked_for() {
    let lab = Lab::empty();
    let lever = lever_resumed_with_r1(&lab, |stream| {
        assert_eq!(read_framed(stream), json!({ "op": "stop", "thread": "t-1", "turn": 1 }));
        write_framed(stream, &json!({ "reply": "ok" }));
        write_framed(stream, &request_event("r-1", 1, "withdrawn"));
        write_framed(stream, &request_event("r-4", 1, "waiting"));
        assert_eq!(read_framed(stream)["request"], "r-4");
        write_framed(stream, &json!({ "reply": "ok" }));
        let mut answered = request_event("r-4", 1, "answered");
        answered["answer"] = json!("once");
        write_framed(stream, &answered);
    });
    let (mut keys, screen) = terminal();
    let mut agent = lab.agent(&["--resume", "t-1"]);
    agent
        .stdin(screen.try_clone().unwrap())
        .stdout(Stdio::null())
        .stderr(screen);
    let mut child = agent.spawn().expect("crowbar-agent runs");
    drop(agent);
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "[request] Run: make r-1\r\nAnswer [once]: ");
    // SAFETY: sending Ctrl-C's signal to our own child process.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    screen_until(&mut keys, &mut shown, "[request] Run: make r-4\r\nAnswer [once]: ");
    keys.write_all(b"once\n").unwrap();
    screen_until(&mut keys, &mut shown, "[request] answered: once\r\n> ");
    keys.write_all(&[4]).unwrap();
    assert_eq!(child.wait().expect("crowbar-agent ends").code(), Some(0));
    lever.join().unwrap();
}

#[test]
fn archive_keeps_readable_history_and_delete_requests_harness_cleanup() {
    let lab = Lab::with_script(
        json!({"delete_session":true,"turns":[{"steps":[{"kind":"text","text":"Keep this answer."}]}]}),
    );
    assert_eq!(lab.run(&["Remember this"], "").status, 0);
    let thread = only_thread(&lab);
    assert_eq!(lab.run(&["--archive", &thread], "").status, 0);
    assert!(lab.run(&["--list"], "").out.is_empty());
    assert!(lab.run(&["--resume", &thread], "").out.contains("Keep this answer."));
    assert_eq!(lab.run(&["--delete", &thread], "").status, 0);
    assert_eq!(lab.run(&["--resume", &thread], "").status, 1);
    assert!(lab.rpc_messages().contains("session/delete"));
}

#[test]
fn subagents_show_in_list_resume_and_live_and_their_requests_are_answered() {
    let lab = Lab::with_script(json!({
        "modes": true,
        "turns": [{
            "steps": [
                {
                    "kind": "subagent_start",
                    "id": "ses_cli_sub_1",
                    "title": "Inspect config",
                    "prompt": "Read .env"
                },
                { "kind": "text", "text": "Delegated." }
            ],
            "after": [
                { "kind": "pause_ms", "ms": 150 },
                {
                    "kind": "subagent_ask",
                    "subagent": "ses_cli_sub_1",
                    "id": "call_cli_env",
                    "tool_kind": "read",
                    "title": "Read /tmp/.env",
                    "raw_input": { "path": "/tmp/.env" },
                    "output": "ENV_OK=1"
                },
                {
                    "kind": "subagent_text",
                    "subagent": "ses_cli_sub_1",
                    "text": "Config looks good."
                },
                {
                    "kind": "subagent_end",
                    "subagent": "ses_cli_sub_1",
                    "status": "completed"
                }
            ]
        }]
    }));

    let mut running = Running::start(lab.agent(&["check config"]));
    running.wait_for_err("[subagent] Inspect config (working)");
    running.wait_for_err("[request (Inspect config)] Read: /tmp/.env");
    let (thread, request) = running.answer_ids();

    let listed = lab.run(&["--list"], "");
    assert_eq!(listed.status, 0, "{listed:?}");
    assert_eq!(listed.out.lines().count(), 1, "{listed:?}");
    assert!(listed.out.contains("(1 subagent)"), "{listed:?}");
    assert!(listed.out.contains("(waiting for you)"), "{listed:?}");

    let answered = lab.run(&["--resume", &thread, "--answer", &request, "once"], "");
    assert_eq!(
        (answered.status, answered.err.as_str()),
        (0, "Answered once.\n"),
        "{answered:?}"
    );

    assert_eq!(running.ended(), 0);
    assert_eq!(running.out.lock().unwrap().as_str(), "Delegated.\n");
    let err_out = running.err.lock().unwrap().clone();
    assert!(
        err_out.contains("[subagent: Inspect config] Config looks good."),
        "{err_out}"
    );
    assert!(err_out.contains("[subagent] Inspect config (done)"), "{err_out}");

    let resumed = lab.run(&["--resume", &thread], "");
    assert_eq!(resumed.status, 0, "{resumed:?}");
    assert!(resumed.err.contains("[subagent] Inspect config (done)"), "{resumed:?}");
    assert!(
        resumed
            .err
            .contains("[subagent: Inspect config] [act] Read /tmp/.env (done)"),
        "{resumed:?}"
    );
    assert!(
        resumed.err.contains("[subagent: Inspect config] Config looks good."),
        "{resumed:?}"
    );
}

#[test]
fn a_turn_the_harness_begins_after_a_subagent_reports_is_shown_as_its_own() {
    let lab = Lab::with_script(json!({
        "turns": [{
            "steps": [
                { "kind": "subagent_start", "id": "ses_cli_wake", "title": "Look", "prompt": "Look" },
                { "kind": "text", "text": "Delegated." }
            ],
            "after": [
                { "kind": "pause_ms", "ms": 100 },
                { "kind": "subagent_end", "subagent": "ses_cli_wake", "status": "completed" },
                { "kind": "text", "text": "Reported." }
            ]
        }]
    }));

    let ran = lab.run(&["go"], "");
    assert_eq!((ran.status, ran.out.as_str()), (0, "Delegated.\n"), "{ran:?}");

    let thread = only_thread(&lab);
    wait_for("the harness's turn to end", || {
        let listed = lab.run(&["--list"], "").out;
        listed.contains("2 turns") && !listed.contains("(working)")
    });
    let resumed = lab.run(&["--resume", &thread], "");
    assert_eq!(
        resumed.out, "> go\nDelegated.\n[the Agent went on after a subagent reported]\nReported.\n",
        "{resumed:?}"
    );
}

#[test]
fn ctrl_c_while_only_a_subagent_works_stops_it_with_exit_status_130() {
    let lab = Lab::with_script(json!({
        "turns": [{
            "steps": [
                { "kind": "subagent_start", "id": "ses_cli_stall", "title": "Linger", "prompt": "Wait" },
                { "kind": "text", "text": "Delegated." }
            ],
            "after": [{ "kind": "subagent_stall", "subagent": "ses_cli_stall" }]
        }]
    }));
    let mut running = Running::start(lab.agent(&["go"]));
    running.wait_for_out("Delegated.");
    running.wait_for_err("[subagent] Linger (working)");
    running.signal(libc::SIGINT);
    assert_eq!(running.ended(), 130);
    assert!(running.err.lock().unwrap().contains("[subagent] Linger (stopped)"));
}

#[test]
fn ctrl_c_once_a_newer_turn_ended_stops_an_older_turns_subagent() {
    let mut lab = Lab::empty();
    let go = lab.directory.join("go");
    let script = json!({
        "turns": [
            {
                "match": "first",
                "steps": [
                    { "kind": "subagent_start", "id": "ses_cli_older", "title": "Older", "prompt": "Wait" },
                    { "kind": "text", "text": "Started." }
                ],
                "after": [{ "kind": "subagent_stall", "subagent": "ses_cli_older" }]
            },
            { "match": "second", "steps": [{ "kind": "await_file", "path": go }, { "kind": "text", "text": "Second." }] }
        ]
    });
    lab.start_lever(uid(), Some(&script));
    let first = Running::start(lab.agent(&["first"]));
    first.wait_for_err("[subagent] Older (working)");
    first.signal(libc::SIGTERM);
    let thread = only_thread(&lab);
    let second = Running::start(lab.agent(&["--resume", &thread, "second"]));
    wait_for("the second prompt", || {
        lab.rpc_messages().contains(r#""text":"second""#)
    });
    second.signal(libc::SIGTERM);

    let (mut keys, screen) = terminal();
    let mut shown = lab.agent(&["--resume", &thread]);
    shown.stdin(screen);
    let mut shown = Running::start(shown);
    shown.wait_for_err("[subagent] Older (working)");
    fs::write(&go, "").unwrap();
    shown.wait_for_out("Second.");
    std::thread::sleep(Duration::from_millis(200));
    shown.signal(libc::SIGINT);
    shown.wait_for_err("[subagent] Older (stopped)");
    assert!(!lab.run(&["--list"], "").out.contains("(working)"));
    keys.write_all(&[0x04]).expect("Ctrl-D");
    wait_for("the client to leave", || {
        shown.child.try_wait().expect("try_wait").is_some()
    });
}

#[test]
fn ctrl_c_during_a_newer_turn_stops_it_and_then_an_older_turns_subagent() {
    let lab = Lab::with_script(json!({
        "turns": [
            {
                "match": "first",
                "steps": [
                    { "kind": "subagent_start", "id": "ses_cli_elder", "title": "Elder", "prompt": "Wait" },
                    { "kind": "text", "text": "Started." }
                ],
                "after": [{ "kind": "subagent_stall", "subagent": "ses_cli_elder" }]
            },
            { "match": "second", "steps": [{ "kind": "pause_ms", "ms": 5000 }, { "kind": "text", "text": "Second." }] }
        ]
    }));
    let first = Running::start(lab.agent(&["first"]));
    first.wait_for_err("[subagent] Elder (working)");
    first.signal(libc::SIGTERM);
    let thread = only_thread(&lab);

    let second = Running::start(lab.agent(&["--resume", &thread, "second"]));
    wait_for("the second prompt", || {
        lab.rpc_messages().contains(r#""text":"second""#)
    });
    second.signal(libc::SIGTERM);

    let (mut keys, screen) = terminal();
    let mut shown = lab.agent(&["--resume", &thread]);
    shown.stdin(screen);
    let mut shown = Running::start(shown);
    shown.wait_for_err("[subagent] Elder (working)");
    std::thread::sleep(Duration::from_millis(200));
    shown.signal(libc::SIGINT);
    shown.wait_for_err("[subagent] Elder (stopped)");
    assert!(!lab.run(&["--list"], "").out.contains("(working)"));
    keys.write_all(&[0x04]).expect("Ctrl-D");
    wait_for("the client to leave", || {
        shown.child.try_wait().expect("try_wait").is_some()
    });
}

#[test]
fn a_run_says_how_its_own_turn_ended_though_the_harness_goes_on_after_it() {
    let lab = Lab::with_script(json!({
        "turns": [{
            "steps": [
                { "kind": "subagent_start", "id": "ses_cli_after", "title": "After", "prompt": "Look" },
                { "kind": "subagent_start", "id": "ses_cli_longer", "title": "Longer", "prompt": "Wait" },
                { "kind": "text", "text": "Started." }
            ],
            "error": { "code": -32603, "message": "Stub turn failed" },
            "after": [
                { "kind": "pause_ms", "ms": 100 },
                { "kind": "subagent_end", "subagent": "ses_cli_after", "status": "completed" },
                { "kind": "text", "text": "Reported." },
                { "kind": "pause_ms", "ms": 900 },
                { "kind": "subagent_end", "subagent": "ses_cli_longer", "status": "completed" }
            ]
        }]
    }));
    let ran = lab.run(&["go"], "");
    assert!(
        ran.out.contains("Reported."),
        "the run did not follow the harness's turn: {ran:?}"
    );
    assert_eq!(ran.status, 1, "{ran:?}");
}

#[test]
fn a_message_sent_while_the_agent_works_is_taken_into_its_turn_and_shown_where_it_was_taken() {
    check_steered_message(0);
}

#[test]
fn a_delayed_steering_answer_reaches_both_terminals_before_the_prompt_continues() {
    check_steered_message(50);
}

fn check_steered_message(delay_ms: u64) {
    let lab = Lab::with_script(json!({
        "steering": true,
        "steer_delay_ms": delay_ms,
        "turns": [{
            "match": "Look",
            "steps": [
                { "kind": "text", "text": "Looking. " },
                { "kind": "await_steer", "text": "Took: {steer}" }
            ]
        }]
    }));
    let mut first = Running::start(lab.agent(&["Look around."]));
    first.wait_for_out("Looking. ");
    let thread = only_thread(&lab);

    let mut steered = Running::start(lab.agent(&["--resume", &thread, "Also the docs."]));
    steered.wait_for_err("took your message into the turn");
    steered.wait_for_out("Took: Also the docs.\n");
    assert_eq!(steered.ended(), 0);
    assert_eq!(*steered.out.lock().unwrap(), "> Also the docs.\nTook: Also the docs.\n");

    first.wait_for_out("Looking. \n> Also the docs.\nTook: Also the docs.\n");
    assert_eq!(first.ended(), 0);

    let shown = lab.run(&["--resume", &thread], "");
    assert_eq!(
        shown.out, "> Look around.\nLooking. \n> Also the docs.\nTook: Also the docs.\n",
        "{shown:?}"
    );
}

#[test]
fn a_message_the_agent_does_not_or_cannot_take_while_it_works_waits_and_goes_as_its_own_turn() {
    for script in [json!({ "steering": true, "steer_refused": true }), json!({})] {
        let mut script = script;
        script["turns"] = json!([
            { "match": "slow", "steps": [{ "kind": "text", "text": "Working. " }, { "kind": "pause_ms", "ms": 800 }, { "kind": "text", "text": "Done." }] },
            { "match": "Change", "steps": [{ "kind": "text", "text": "Changed." }] }
        ]);
        let lab = Lab::with_script(script);
        let mut first = Running::start(lab.agent(&["Do slow work."]));
        first.wait_for_out("Working.");
        let thread = only_thread(&lab);

        let waited = lab.run(&["--resume", &thread, "Change of plan."], "");
        assert_eq!(waited.status, 0, "{waited:?}");
        assert_eq!(waited.out, "Changed.\n", "{waited:?}");
        assert!(waited.err.contains("Your message waits"), "{waited:?}");
        assert_eq!(first.ended(), 0);

        let shown = lab.run(&["--resume", &thread], "");
        assert_eq!(
            shown.out, "> Do slow work.\nWorking. Done.\n> Change of plan.\nChanged.\n",
            "{shown:?}"
        );
    }
}

#[test]
fn a_message_that_waits_is_taken_back_or_dropped_by_a_stop() {
    let lab = Lab::with_script(json!({
        "turns": [{ "match": "slow", "stall": true, "steps": [{ "kind": "text", "text": "Working." }] }]
    }));
    let mut first = Running::start(lab.agent(&["Do slow work."]));
    first.wait_for_out("Working.");
    let thread = only_thread(&lab);

    let mut waiting = Running::start(lab.agent(&["--resume", &thread, "Change of plan."]));
    waiting.wait_for_err("Your message waits");
    first.wait_for_err("[waiting] Change of plan.");
    waiting.signal(libc::SIGINT);
    waiting.wait_for_err("Taken back.");
    assert_eq!(waiting.ended(), 130);
    first.wait_for_err("[taken back] Change of plan.");

    let mut again = Running::start(lab.agent(&["--resume", &thread, "Another plan."]));
    first.wait_for_err("[waiting] Another plan.");
    let id = {
        let err = first.err.lock().unwrap().clone();
        let at = err.rfind("--unqueue ").expect("how to take it back") + "--unqueue ".len();
        err[at..].split('`').next().unwrap().to_string()
    };
    let taken = lab.run(&["--resume", &thread, "--unqueue", &id], "");
    assert_eq!((taken.status, taken.err.as_str()), (0, "Taken back.\n"), "{taken:?}");
    again.wait_for_err("Taken back.");
    assert_eq!(again.ended(), 130);

    let mut third = Running::start(lab.agent(&["--resume", &thread, "Third plan."]));
    first.wait_for_err("[waiting] Third plan.");
    first.signal(libc::SIGINT);
    first.wait_for_err("Stopped.\n");
    assert_eq!(first.ended(), 130);
    third.wait_for_err("Not sent: the turn was stopped.");
    assert_eq!(third.ended(), 130);
    let shown = lab.run(&["--resume", &thread], "");
    assert!(shown.err.contains("[not sent] Third plan."), "{shown:?}");
}

#[test]
fn harnesses_command_lists_states_and_starts_thread_on_named_instance() {
    let mut lab = Lab::empty();
    let script_a = lab.directory.join("script-a.json");
    let script_b = lab.directory.join("script-b.json");
    fs::write(
        &script_a,
        serde_json::to_vec(&json!({
            "turns": [{ "steps": [{ "kind": "text", "text": "hello from primary" }] }]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        &script_b,
        serde_json::to_vec(&json!({
            "turns": [{ "steps": [{ "kind": "text", "text": "hello from secondary" }] }]
        }))
        .unwrap(),
    )
    .unwrap();

    let settings_path = lab.directory.join("lever-settings.json");
    let settings = json!({
        "version": 1,
        "instances": [
            {
                "id": "primary",
                "kind": "acp",
                "name": "Primary ACP",
                "accent": "#5d87a8",
                "enabled": true,
                "program": stub_harness(),
                "args": ["--script", script_a.to_str().unwrap()],
            },
            {
                "id": "secondary",
                "kind": "acp",
                "name": "Secondary ACP",
                "accent": "#6a8a5d",
                "enabled": true,
                "program": stub_harness(),
                "args": ["--script", script_b.to_str().unwrap()],
            },
            {
                "id": "old-oc",
                "kind": "opencode",
                "name": "Old OpenCode",
                "accent": "#8a7a6a",
                "enabled": true,
                "program": stub_harness(),
                "config_dir": lab.directory.join("old-oc").to_str().unwrap(),
                "args": ["--script", script_a.to_str().unwrap()],
                "env": { "STUB_VERSION": "1.5.0" },
            },
            {
                "id": "claude-code",
                "kind": "claude-code",
                "name": "Claude Code",
                "accent": "#c97b4b",
                "enabled": false,
                "program": lab.directory.join("missing-claude").to_str().unwrap(),
            }
        ]
    });
    fs::write(&settings_path, serde_json::to_vec_pretty(&settings).unwrap()).unwrap();

    let mut cmd = lab.lever_command();
    cmd.arg("--state")
        .arg(lab.state())
        .arg("--surface-socket")
        .arg(lab.directory.join("surface"))
        .args(["--shell-uid", &uid().to_string()])
        .arg("--person-socket")
        .arg(lab.directory.join("runtime/crowbar-lever/person"))
        .args(["--person-uid", &uid().to_string()])
        .arg("--settings")
        .arg(&settings_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = cmd.spawn().expect("spawn crowbar-lever");
    lab.children.push(child);
    wait_for("Lever person socket", || {
        UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).is_ok()
    });

    let mut listed = lab.run(&["harnesses", "check"], "");
    wait_for("unsupported-version probe", || {
        listed = lab.run(&["harnesses"], "");
        listed.status == 0 && listed.out.contains("old-oc") && listed.out.contains("unsupported-version")
    });
    assert!(
        listed.out.contains("primary") && listed.out.contains("ready"),
        "{listed:?}"
    );
    assert!(
        listed.out.contains("secondary") && listed.out.contains("ready"),
        "{listed:?}"
    );
    assert!(listed.out.contains("v1.5.0"), "{listed:?}");
    assert!(
        listed.out.contains("claude-code") && listed.out.contains("off"),
        "{listed:?}"
    );

    let sent = lab.run(&["--harness", "secondary", "hi there"], "");
    assert_eq!(sent.status, 0, "{sent:?}");
    assert_eq!(sent.out, "hello from secondary\n", "{sent:?}");

    let added = lab.run(
        &[
            "harnesses",
            "add",
            "temp-acp",
            "acp",
            &stub_harness(),
            "--name",
            "Temp ACP",
            "--off",
        ],
        "",
    );
    assert_eq!(added.status, 0, "{added:?}");
    assert!(added.out.contains("temp-acp") && added.out.contains("off"), "{added:?}");

    let toggled = lab.run(&["harnesses", "set", "temp-acp", "--on"], "");
    assert_eq!(toggled.status, 0, "{toggled:?}");
    assert!(
        toggled.out.contains("temp-acp") && toggled.out.contains("ready"),
        "{toggled:?}"
    );

    let ds = lab.run(&["default-start", "--harness", "secondary"], "");
    assert_eq!(ds.status, 0, "{ds:?}");
    assert!(ds.out.contains("harness=secondary"), "{ds:?}");

    let removed = lab.run(&["harnesses", "remove", "temp-acp"], "");
    assert_eq!(removed.status, 0, "{removed:?}");
}

#[test]
fn onboarding_sign_in_runs_selected_opencode_instance_with_isolated_env() {
    sign_in_to_work(SignInChoice::Visible);
}

#[test]
fn a_model_hidden_during_sign_in_can_still_be_used_when_chosen_explicitly() {
    sign_in_to_work(SignInChoice::Explicit);
}

#[test]
fn a_project_keeps_its_model_and_effort_when_the_model_is_hidden_during_sign_in() {
    sign_in_to_work(SignInChoice::Project);
}

#[test]
fn hiding_every_model_during_sign_in_requires_a_choice_before_starting() {
    sign_in_to_work(SignInChoice::Unselected);
}

enum SignInChoice {
    Visible,
    Explicit,
    Project,
    Unselected,
}

fn sign_in_to_work(choice: SignInChoice) {
    let hide_during_sign_in = !matches!(choice, SignInChoice::Visible);
    let mut lab = Lab::empty();
    let work_cfg = lab.directory.join("work-opencode-cfg");
    let login_env_log = lab.directory.join("work-login-env.txt");
    let signed_in_marker = work_cfg.join("data/opencode/signed-in");
    let unsigned_script = lab.directory.join("work-unsigned.json");
    let signed_script = lab.directory.join("work-signed.json");
    fs::write(
        &unsigned_script,
        serde_json::to_string(&json!({
            "no_models_when_free_disabled": true,
            "models": [{ "id": "work/model-1", "name": "Work Model", "efforts": ["high"] }],
            "default_model": "work/model-1",
            "turns": [{ "steps": [{ "kind": "text", "text": "signed-in-reply {model} {effort}" }] }]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        &signed_script,
        serde_json::to_string(&json!({
            "models": [{ "id": "work/model-1", "name": "Work Model", "efforts": ["high"] }],
            "default_model": "work/model-1",
            "turns": [{ "steps": [{ "kind": "text", "text": "signed-in-reply {model} {effort}" }] }]
        }))
        .unwrap(),
    )
    .unwrap();

    let work_wrapper = lab.directory.join("work-opencode.sh");
    fs::write(
        &work_wrapper,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then echo 'opencode v2.4.1'; exit 0; fi\n\
             if [ \"$1\" = \"auth\" ] && [ \"$2\" = \"login\" ]; then\n\
               printf 'ARGS=%s %s\\nCFG=%s\\nDATA=%s\\nSTATE=%s\\nCACHE=%s\\n' \"$1\" \"$2\" \"$OPENCODE_CONFIG_DIR\" \"$XDG_DATA_HOME\" \"$XDG_STATE_HOME\" \"$XDG_CACHE_HOME\" > \"{}\"\n\
               {}\n\
               mkdir -p \"$XDG_DATA_HOME/opencode\"\n\
               touch \"$XDG_DATA_HOME/opencode/signed-in\"\n\
               exit 0\n\
             fi\n\
             if [ -f \"$XDG_DATA_HOME/opencode/signed-in\" ]; then\n\
               exec \"{}\" --script \"{}\"\n\
             fi\n\
             exec \"{}\" --script \"{}\"\n",
            login_env_log.display(),
            if hide_during_sign_in { "read -r confirmation || exit 1" } else { ":" },
            stub_harness(),
            signed_script.display(),
            stub_harness(),
            unsigned_script.display(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&work_wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let settings_path = lab.directory.join("lever-settings.json");
    let settings = json!({
        "version": 1,
        "instances": [
            {
                "id": "work",
                "kind": "opencode",
                "name": "Work OpenCode",
                "accent": "#49D7E8",
                "enabled": true,
                "program": work_wrapper.to_str().unwrap(),
                "config_dir": work_cfg.to_str().unwrap(),
                "args": ["acp"]
            }
        ]
    });
    fs::write(&settings_path, serde_json::to_vec_pretty(&settings).unwrap()).unwrap();

    let mut lever = lab.lever_command();
    lever
        .arg("--state")
        .arg(lab.state())
        .arg("--surface-socket")
        .arg(lab.directory.join("surface"))
        .args(["--shell-uid", &uid().to_string()])
        .arg("--person-socket")
        .arg(lab.directory.join("runtime/crowbar-lever/person"))
        .args(["--person-uid", &uid().to_string()])
        .arg("--settings")
        .arg(&settings_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    lab.children.push(lever.spawn().expect("start lever"));
    wait_for("person socket", || {
        lab.directory.join("runtime/crowbar-lever/person").exists()
    });

    let (mut keys, screen) = terminal();
    let mut cmd = lab.agent(&["--harness", "work"]);
    if matches!(choice, SignInChoice::Explicit) {
        cmd.args(["--model", "work/model-1"]);
    }
    if matches!(choice, SignInChoice::Project) {
        let book = lab.directory.join("Book");
        fs::create_dir(&book).unwrap();
        cmd.current_dir(&book);
        assert_eq!(lab.run(&["free-models", "--harness", "work", "on"], "").status, 0);
        let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
        write_framed(&mut person, &json!({"version":1}));
        assert_eq!(read_framed(&mut person)["version"], 1);
        write_framed(&mut person, &json!({"op":"open-project","path":book}));
        let project = read_framed(&mut person)["project"].clone();
        for request in [
            json!({"op":"models","instance":"work","cwd":book}),
            json!({"op":"efforts","instance":"work","cwd":book,"model":"work/model-1"}),
            json!({"op":"set-project-start","project":project,"expected":{},"start":{"instance":"work","model":"work/model-1","effort":"high"}}),
        ] {
            write_framed(&mut person, &request);
            let reply = read_framed(&mut person);
            assert_ne!(reply["reply"], "error", "{reply}");
        }
        assert_eq!(lab.run(&["free-models", "--harness", "work", "off"], "").status, 0);
    }
    cmd.stdin(Stdio::from(screen));
    let mut running = Running::start(cmd);
    running.wait_for_err("Choice [1/2]: ");
    keys.write_all(b"2\n").unwrap();
    keys.flush().unwrap();
    if hide_during_sign_in {
        wait_for("the simulated sign-in to start", || login_env_log.exists());
        hide_model(&lab, "work/model-1");
        writeln!(keys, "confirm").unwrap();
    }
    if matches!(choice, SignInChoice::Unselected) {
        wait_for("the client to exit after refusing to start", || {
            running.child.try_wait().unwrap().is_some()
        });
        assert_eq!(running.ended(), 1);
        let err = running.err.lock().unwrap();
        assert!(err.contains("All Models for this folder are hidden."), "{err}");
        assert!(!err.contains("> "), "{err}");
        let mut person = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
        write_framed(&mut person, &json!({"version":1}));
        assert_eq!(read_framed(&mut person)["version"], 1);
        write_framed(&mut person, &json!({"op":"list"}));
        assert_eq!(read_framed(&mut person)["threads"], json!([]));
        return;
    }
    running.wait_for_err("> ");
    keys.write_all(b"hello work\n").unwrap();
    keys.flush().unwrap();
    running.wait_for_out(if matches!(choice, SignInChoice::Project) {
        "signed-in-reply work/model-1 high"
    } else {
        "signed-in-reply work/model-1"
    });
    keys.write_all(&[0x04]).unwrap();
    keys.flush().unwrap();
    assert_eq!(running.ended(), 0);

    assert!(
        signed_in_marker.exists(),
        "sign-in must write inside work's isolated XDG_DATA_HOME"
    );
    let logged = fs::read_to_string(&login_env_log).unwrap();
    assert!(logged.contains("ARGS=auth login"), "{logged}");
    assert!(logged.contains(&format!("CFG={}", work_cfg.display())), "{logged}");
    assert!(
        logged.contains(&format!("DATA={}/data", work_cfg.display())),
        "{logged}"
    );
    assert!(
        logged.contains(&format!("STATE={}/state", work_cfg.display())),
        "{logged}"
    );
    assert!(
        logged.contains(&format!("CACHE={}/cache", work_cfg.display())),
        "{logged}"
    );
}

#[test]
fn resume_with_harness_and_model_moves_thread_and_shows_divider() {
    let mut lab = Lab::empty();
    let script_a = lab.directory.join("a.json");
    let script_b = lab.directory.join("b.json");
    fs::write(
        &script_a,
        serde_json::to_string(&json!({
            "models": [{ "id": "a/m1", "name": "Alpha One" }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "alpha-reply" }] }]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        &script_b,
        serde_json::to_string(&json!({
            "models": [{ "id": "b/m1", "name": "Beta One" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "beta-reply" }] }]
        }))
        .unwrap(),
    )
    .unwrap();

    let settings_path = lab.directory.join("lever.json");
    let settings = json!({
        "version": 1,
        "instances": [
            {
                "id": "alpha",
                "kind": "acp",
                "name": "Alpha",
                "accent": "#49D7E8",
                "enabled": true,
                "program": stub_harness(),
                "args": ["--script", script_a.to_str().unwrap()]
            },
            {
                "id": "beta",
                "kind": "acp",
                "name": "Beta",
                "accent": "#D97757",
                "enabled": true,
                "program": stub_harness(),
                "args": ["--script", script_b.to_str().unwrap()]
            }
        ]
    });
    fs::write(&settings_path, serde_json::to_vec_pretty(&settings).unwrap()).unwrap();

    let mut lever = lab.lever_command();
    lever
        .arg("--state")
        .arg(lab.state())
        .arg("--surface-socket")
        .arg(lab.directory.join("surface"))
        .args(["--shell-uid", &uid().to_string()])
        .arg("--person-socket")
        .arg(lab.directory.join("runtime/crowbar-lever/person"))
        .args(["--person-uid", &uid().to_string()])
        .arg("--settings")
        .arg(&settings_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    lab.children.push(lever.spawn().expect("start lever"));
    wait_for("person socket", || {
        lab.directory.join("runtime/crowbar-lever/person").exists()
    });

    let first = lab.run(&["--harness", "alpha", "hello alpha"], "");
    assert_eq!(first.status, 0, "{}", first.err);
    assert_eq!(first.out.trim(), "alpha-reply");

    let list_out = lab.run(&["--list"], "");
    assert_eq!(list_out.status, 0, "{}", list_out.err);
    let tid = list_out
        .out
        .split_whitespace()
        .find(|tok| tok.starts_with("t-"))
        .expect("thread id in --list output")
        .to_string();

    let set_only = lab.run(&["--resume", &tid, "--harness", "beta", "--model", "b/m1"], "");
    assert_eq!(set_only.status, 0, "{}", set_only.err);
    assert!(
        set_only.err.contains("Beta") || set_only.err.contains("b/m1") || set_only.out.contains("b/m1"),
        "out={} err={}",
        set_only.out,
        set_only.err
    );

    let moved_turn = lab.run(&["--resume", &tid, "hello beta"], "");
    assert_eq!(moved_turn.status, 0, "{}", moved_turn.err);
    assert_eq!(moved_turn.out.trim(), "beta-reply");
    assert!(
        moved_turn.err.contains("[moved]") && moved_turn.err.contains("Alpha") && moved_turn.err.contains("Beta"),
        "expected move divider on stderr: {}",
        moved_turn.err
    );
}

#[test]
fn resuming_a_thread_read_in_parts_with_long_texts_shows_all_of_it_oldest_first() {
    const TURNS: usize = 24;
    let long = format!("{}end", "a".repeat(100 * 1024));
    let lab = Lab::with_script(json!({
        "turns": [{ "match": "Turn", "steps": [{ "kind": "text", "text": long }] }]
    }));
    let first = lab.run(&["Turn 1"], "");
    assert_eq!(first.status, 0, "{first:?}");
    let thread = only_thread(&lab);
    for n in 2..=TURNS {
        let ran = lab.run(&["--resume", &thread, &format!("Turn {n}")], "");
        assert_eq!(ran.status, 0, "{ran:?}");
    }

    let resumed = lab.run(&["--resume", &thread], "");
    assert_eq!(resumed.status, 0, "{resumed:?}");
    let shown: Vec<&str> = resumed.out.lines().filter(|line| line.starts_with("> Turn ")).collect();
    let asked: Vec<String> = (1..=TURNS).map(|n| format!("> Turn {n}")).collect();
    assert_eq!(shown, asked, "every turn, oldest first");
    assert_eq!(resumed.out.matches(long.as_str()).count(), TURNS, "every answer whole");
}

#[test]
fn terminal_client_queries_capability_status_and_generates_image_without_starting_a_thread() {
    use base64::Engine as _;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt as _;

    let img: image::ImageBuffer<image::Rgb<u8>, Vec<u8>> =
        image::ImageBuffer::from_fn(24, 16, |x, y| image::Rgb([x as u8, y as u8, 120]));
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png_bytes = png.into_inner();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 2048];
        let header_end = loop {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                return;
            }
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..header_end]);
        let content_len = head
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut have = raw.len().saturating_sub(header_end);
        while have < content_len {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            have += n;
        }
        let body = serde_json::to_vec(&json!({ "data": [{ "b64_json": b64 }] })).unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(&body);
    });

    let mut lab = Lab::empty();
    let settings_path = lab.directory.join("lever-settings.json");
    let settings = json!({
        "version": 3,
        "instances": [],
        "providers": [{
            "id": "local-images",
            "kind": "openai-images",
            "name": "Local Images",
            "base_url": format!("http://127.0.0.1:{port}"),
            "default_model": "gpt-image-1",
            "enabled": true
        }],
        "capabilities": {
            "image_generation": { "mode": "auto" }
        }
    });
    fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).unwrap();

    let mut lever = lab.lever_command();
    lever
        .arg("--state")
        .arg(lab.state())
        .arg("--surface-socket")
        .arg(lab.directory.join("surface"))
        .args(["--shell-uid", &uid().to_string()])
        .arg("--person-socket")
        .arg(lab.directory.join("runtime/crowbar-lever/person"))
        .args(["--person-uid", &uid().to_string()])
        .arg("--settings")
        .arg(&settings_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    lab.children.push(lever.spawn().expect("start lever"));
    wait_for("person socket", || {
        lab.directory.join("runtime/crowbar-lever/person").exists()
    });

    let status_out = lab.run(&["capabilities", "--json"], "");
    assert_eq!(status_out.status, 0, "{}", status_out.err);
    let status_json: Value = serde_json::from_str(&status_out.out).unwrap();
    assert_eq!(status_json["image_generation"]["state"], "ready");
    assert_eq!(status_json["image_generation"]["resolved"]["provider"], "local-images");

    let out_file = lab.directory.join("cli-generated.png");
    let gen_out = lab.run(
        &[
            "generate-image",
            "--output",
            out_file.to_str().unwrap(),
            "--aspect-ratio",
            "16:9",
            "--json",
            "A sunny mountain",
        ],
        "",
    );
    server.join().unwrap();
    assert_eq!(gen_out.status, 0, "{}", gen_out.err);
    assert!(
        gen_out.err.contains("Local Images")
            && gen_out.err.contains("local-images")
            && gen_out.err.contains("gpt-image-1"),
        "expected target disclosure on stderr: {}",
        gen_out.err
    );
    let gen_json: Value = serde_json::from_str(&gen_out.out).unwrap();
    assert_eq!(gen_json["path"], out_file.to_str().unwrap());
    assert_eq!(gen_json["mime_type"], "image/png");
    assert_eq!(gen_json["width"], 24);
    assert_eq!(gen_json["height"], 16);
    assert_eq!(gen_json["provider"], "local-images");
    assert_eq!(gen_json["model"], "gpt-image-1");
    assert_eq!(fs::read(&out_file).unwrap(), png_bytes);
    assert_eq!(fs::metadata(&out_file).unwrap().permissions().mode() & 0o777, 0o600);

    let list_out = lab.run(&["--list"], "");
    assert_eq!(list_out.status, 0, "{}", list_out.err);
    assert!(!list_out.out.contains("t-"), "expected zero threads: {}", list_out.out);
}

#[test]
fn terminal_client_cancels_in_flight_image_generation_and_handles_async_locked_provider_status() {
    use base64::Engine as _;
    use image::{ImageBuffer, ImageFormat, Rgb};
    use std::io::Cursor;
    use std::net::TcpListener;
    use std::sync::Condvar;

    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(16, 16, |x, y| Rgb([x as u8, y as u8, 220]));
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let gate_srv = Arc::clone(&gate);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                return;
            }
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..header_end]);
        let content_len = head
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut have = raw.len().saturating_sub(header_end);
        while have < content_len {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            have += n;
        }
        let (lock, cvar) = &*gate_srv;
        let mut st = lock.lock().unwrap();
        st.0 = true;
        cvar.notify_all();
        while !st.1 {
            st = cvar.wait(st).unwrap();
        }
        drop(st);
        let body = serde_json::to_vec(&json!({ "data": [{ "b64_json": b64 }] })).unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(&body);
    });

    let mut lab = Lab::empty();
    let settings_path = lab.directory.join("lever-settings.json");
    let settings = json!({
        "version": 3,
        "instances": [],
        "providers": [
            {
                "id": "local-slow",
                "kind": "openai-images",
                "name": "Local Slow",
                "base_url": format!("http://127.0.0.1:{port}"),
                "default_model": "gpt-image-1",
                "enabled": true
            },
            {
                "id": "hosted-openai",
                "kind": "openai-images",
                "name": "Hosted OpenAI",
                "api_key_secret": "API_KEY",
                "enabled": true
            }
        ],
        "capabilities": {
            "image_generation": { "mode": "provider", "provider": "local-slow" }
        }
    });
    fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).unwrap();

    let mut lever = lab.lever_command();
    lever
        .arg("--state")
        .arg(lab.state())
        .arg("--surface-socket")
        .arg(lab.directory.join("surface"))
        .args(["--shell-uid", &uid().to_string()])
        .arg("--person-socket")
        .arg(lab.directory.join("runtime/crowbar-lever/person"))
        .args(["--person-uid", &uid().to_string()])
        .arg("--settings")
        .arg(&settings_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    lab.children.push(lever.spawn().expect("start lever"));
    wait_for("person socket", || {
        lab.directory.join("runtime/crowbar-lever/person").exists()
    });

    let status_out = lab.run(&["capabilities", "--json"], "");
    assert_eq!(status_out.status, 0, "{}", status_out.err);
    let status_json: Value = serde_json::from_str(&status_out.out).unwrap();
    assert_eq!(status_json["image_generation"]["state"], "ready");
    assert_eq!(status_json["image_generation"]["providers"][1]["id"], "hosted-openai");
    assert_eq!(status_json["image_generation"]["providers"][1]["key_status"], "locked");

    let locked_gen = lab.run(
        &["generate-image", "--provider", "hosted-openai", "Should fail locked"],
        "",
    );
    assert_ne!(locked_gen.status, 0);
    assert!(
        locked_gen.err.contains("keyring is locked"),
        "expected locked refusal: {}",
        locked_gen.err
    );

    let out_file = lab.directory.join("cancelled-cli.png");
    let mut running =
        Running::start(lab.agent(&["generate-image", "--output", out_file.to_str().unwrap(), "Slow sunrise"]));
    running.wait_for_err("Local Slow (local-slow) · gpt-image-1");

    let (lock, cvar) = &*gate;
    let mut st = lock.lock().unwrap();
    while !st.0 {
        st = cvar.wait(st).unwrap();
    }
    drop(st);

    running.signal(libc::SIGINT);
    assert_eq!(running.ended(), 130);
    let message = running.err.lock().unwrap().clone();
    assert!(message.contains("requested cancellation"), "{message}");
    assert!(message.contains("may already have been saved"), "{message}");

    let handled = lab.run(&["capabilities", "--json"], "");
    assert_eq!(handled.status, 0, "{}", handled.err);

    let mut st = lock.lock().unwrap();
    st.1 = true;
    cvar.notify_all();
    drop(st);
    server.join().unwrap();

    std::thread::sleep(Duration::from_millis(100));
    assert!(!out_file.exists(), "late HTTP response must not write output file");

    let after_status = lab.run(&["capabilities", "--json"], "");
    assert_eq!(after_status.status, 0, "{}", after_status.err);
}

#[test]
fn terminal_selection_review_and_recovery_work_without_a_display_or_a_goal() {
    let mut fixture = GivesCopies::new();
    fs::write(fixture.book.join("map.png"), b"\0old").unwrap();
    let [personal, other] = ["personal", "other"].map(|key| {
        let launched = fixture.run(&["launch", "Book", "--copy", "current", "--key", key, "Work on a chapter"]);
        assert_eq!(launched.status, 0, "{launched:?}");
        let listed = fixture.ask(json!({"op":"list"}));
        listed["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| launched.out.contains(row["thread"].as_str().unwrap()))
            .unwrap_or_else(|| panic!("{listed}"))
            .clone()
    });
    wait_for("the two independent threads to finish", || {
        !fixture.run(&["--list"]).out.contains("(working)")
    });
    let copy = personal["copy_id"].as_str().unwrap();
    let second = other["copy_id"].as_str().unwrap();
    assert_ne!(copy, second);
    let path = Path::new(personal["cwd"].as_str().unwrap());
    let alternative = Path::new(other["cwd"].as_str().unwrap());
    fs::write(path.join("text"), "proposal").unwrap();
    fs::write(path.join("map.png"), b"\0left").unwrap();
    fs::write(alternative.join("text"), "alternative").unwrap();
    fs::write(alternative.join("map.png"), b"\0right").unwrap();
    let compare = fixture.run(&["integrate", "Book", copy, second]);
    assert_eq!(compare.status, 0, "{compare:?}");
    let choose = |id: &str, change: &str| {
        compare
            .out
            .lines()
            .find(|line| line.contains(id) && line.contains(change))
            .unwrap_or_else(|| panic!("{compare:?}"))
            .split_whitespace()
            .next()
            .unwrap()
    };
    let change = choose(copy, "Edit text");
    let image = choose(second, "Edit map.png");
    let mut line = vec!["integrate", "Book", copy, second, "--keep", change, "--keep", image];
    let preview = fixture.run(&line);
    assert_eq!(preview.status, 0, "{preview:?}");
    assert!(preview.out.contains("-current"), "{preview:?}");
    assert!(preview.out.contains("+proposal"));
    let digest = preview.out.split("--apply ").nth(1).unwrap().trim();
    assert_eq!(fs::read(fixture.book.join("text")).unwrap(), b"current");
    line.extend(["--apply", digest]);
    let applied = fixture.run(&line);
    assert_eq!(applied.status, 0, "{applied:?}");
    assert!(applied.out.contains("Applied · no project check"));
    let point = applied.out.split_whitespace().last().unwrap();
    assert!(point.starts_with("i-"));
    let history = fixture.run(&["integrations", "Book"]);
    assert!(history.out.contains(point));
    for row in [&personal, &other] {
        assert!(history.out.contains(row["copy_id"].as_str().unwrap()));
        assert!(history.out.contains(row["thread"].as_str().unwrap()));
    }
    let review = fixture.run(&["integration", "Book", point]);
    assert_eq!(review.status, 0, "{review:?}");
    assert!(review.out.contains("Recovery preview"));
    let restore = review.out.split("--recover ").nth(1).unwrap().trim();
    assert_eq!(fs::read(fixture.book.join("text")).unwrap(), b"proposal");
    assert_eq!(fs::read(fixture.book.join("map.png")).unwrap(), b"\0right");
    let recovered = fixture.run(&["integration", "Book", point, "--recover", restore]);
    assert_eq!(recovered.status, 0, "{recovered:?}");
    assert!(recovered.out.contains("Recovered"));
    assert_eq!(fs::read(fixture.book.join("text")).unwrap(), b"current");
    assert_eq!(fs::read(fixture.book.join("map.png")).unwrap(), b"\0old");
    assert_eq!(fs::read(path.join("text")).unwrap(), b"proposal");
    assert_eq!(fs::read(path.join("map.png")).unwrap(), b"\0left");
    assert_eq!(fs::read(alternative.join("text")).unwrap(), b"alternative");
    assert_eq!(fs::read(alternative.join("map.png")).unwrap(), b"\0right");
    assert_ne!(fixture.run(&["integrate", "Book", copy, "--apply", digest]).status, 0);
}

#[test]
fn usage_limit_in_the_terminal_keeps_delegation_checks_on_an_ordinary_retry() {
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    for blocked in ["parent", "side", "read-only", "delegate", "moved", "pending"] {
        let lab = Lab::empty();
        let mut record = limit_record(Some(at as i64), json!({}));
        let why = match blocked {
            "parent" | "side" => {
                if blocked == "parent" {
                    record["parent"] = json!({"thread":"parent","turn":1,"group":"g","task":"job","access":"parent"});
                } else {
                    record["side"] = json!({"thread":"parent","turn":1,"independent":false,"context":"native"});
                }
                "This thread stays on its harness so the parent can track its work and access."
            }
            "read-only" => {
                record["parent"] = json!({"thread":"parent","turn":1,"group":"g","task":"job","access":"files-only","independent":true});
                "This child can only read. Choose Retry to check its original session and access."
            }
            "delegate" => {
                record["turns"][0]["delegate"] =
                    json!({"access":"commands","instance":"other","model":"reader","effort":"high"});
                "This message names a delegate. Choose Retry to check its folder and access again."
            }
            _ => {
                if blocked == "pending" {
                    record["pending_move"] = json!({"from_instance":"target","to_instance":"source"});
                } else {
                    record["instance"] = json!("different");
                }
                "Choose an unanswered message at the current harness’s usage limit."
            }
        };
        let (mut client, mut lever) = resume_record(&lab, record.clone());
        if blocked == "parent" {
            assert_eq!(
                read_framed(&mut lever),
                json!({"op":"tasks","thread":"parent","watch":true})
            );
            write_framed(
                &mut lever,
                &json!({"reply":"tasks","thread":"parent","tasks":[{
                "id":"job","group":"g","turn":1,"position":0,"access":"parent","state":"failed",
                "instance":"source","model":"example","started":1,"child":{"thread":"t-1","turn":1}}]}),
            );
        }
        client.wait_for_err("Send it again with");
        for switch in ["--at-reset", "--harness target"] {
            writeln!(client.child.stdin.as_mut().unwrap(), "/retry {switch}").unwrap();
            assert_eq!(read_framed(&mut lever), json!({"op":"resume","thread":"t-1"}));
            write_framed(&mut lever, &record);
        }
        drop(client.child.stdin.take());
        assert_eq!(client.ended(), 0);
        let text = client.err.lock().unwrap();
        assert!(
            !text.contains("Continue once at") && !text.contains("--harness"),
            "{text}"
        );
        assert_eq!(text.matches(why).count(), 3, "{text}");
    }
}

#[test]
fn usage_limit_the_terminal_explains_a_declined_goal_before_any_timed_confirmation() {
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 3600;
    let lab = Lab::empty();
    let record = limit_record(
        Some(at),
        json!({"ask":"Retry may repeat that work.","reset_hold":"declined"}),
    );
    let (mut client, mut lever) = resume_record(&lab, record.clone());
    no_session_job(&mut lever);
    limit_harnesses(&mut lever, true);
    client.wait_for_err("crowbar-agent retry t-1 --harness target");
    assert!(!client.err.lock().unwrap().contains("--at-reset"));
    writeln!(client.child.stdin.as_mut().unwrap(), "/retry --at-reset").unwrap();
    assert_eq!(read_framed(&mut lever), json!({"op":"resume","thread":"t-1"}));
    write_framed(&mut lever, &record);
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    let text = client.err.lock().unwrap();
    assert!(
        text.contains("It resets at") && text.contains("Send it again with"),
        "{text}"
    );
    assert!(!text.contains("Type yes to confirm"), "{text}");
    assert_eq!(
        text.matches("You declined a request. Review the remaining work before sending a new message.")
            .count(),
        2,
        "{text}"
    );
}

#[test]
fn usage_limit_the_terminal_keeps_a_session_job_on_its_harness() {
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 3600;
    let lab = Lab::empty();
    let mut record = limit_record(Some(at), json!({}));
    record["turns"][0]["failure"]["harness"] = json!("Claude Code");
    record["mode"] = json!("auto");
    let (mut client, mut lever) = resume_record(&lab, record.clone());
    let waits = json!({"reply":"waits","waits":[{"wait":"w-job","thread":"t-1","on":"session",
        "what":"Check the index","repeat":true,"jobs":[{"label":"Every five minutes"}]}]});
    assert_eq!(read_framed(&mut lever), json!({"op":"waits","thread":"t-1"}));
    write_framed(&mut lever, &waits);
    writeln!(client.child.stdin.as_mut().unwrap(), "/retry --harness target").unwrap();
    assert_eq!(read_framed(&mut lever), json!({"op":"resume","thread":"t-1"}));
    write_framed(&mut lever, &record);
    assert_eq!(read_framed(&mut lever), json!({"op":"waits","thread":"t-1"}));
    write_framed(&mut lever, &waits);
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
    let shown = client.err.lock().unwrap();
    assert_eq!(
        shown
            .matches("Stop the Claude Code jobs in this thread or wait for them to finish before changing harnesses.")
            .count(),
        2,
        "{shown}"
    );
    assert!(
        shown.contains("--at-reset") && shown.contains("Send it again with"),
        "{shown}"
    );
    assert!(!shown.contains("--harness") && !shown.contains("Move to"), "{shown}");
}

#[test]
fn usage_limit_the_terminal_wait_list_explains_how_to_replace_a_stopped_retry() {
    use std::os::unix::net::UnixListener;
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    let mut client = Running::start(lab.agent(&["waits"]));
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(read_framed(&mut stream), json!({"version":1}));
    write_framed(&mut stream, &json!({"version":1}));
    assert_eq!(read_framed(&mut stream)["op"], "waits");
    write_framed(
        &mut stream,
        &json!({"reply":"waits","waits":[
            {"thread":"t-1","wait":"w-1","retry_turn":1,"on":"time","what":"Try again","held":"stop"},
            {"thread":"t-1","wait":"w-2","on":"time","what":"Another reminder","held":"stop"},
            {"thread":"t-1","wait":"w-3","on":"time","what":"Check the chapter","held":"assignment-changed"}
        ]}),
    );
    assert_eq!(client.ended(), 0);
    let shown = client.out.lock().unwrap();
    assert!(
        shown.contains("A new message cancels it.") && shown.contains("choose the reset time again."),
        "{shown}"
    );
    assert!(
        shown.contains("Check the chapter  (assignment changed, reminder will not be sent)"),
        "{shown}"
    );
    assert_eq!(shown.matches("held until your next message").count(), 1, "{shown}");
}

#[test]
fn usage_limit_a_held_retry_in_the_terminal_is_not_offered_twice() {
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 3600;
    let lab = Lab::empty();
    let mut record = limit_record(Some(at), json!({}));
    record["side"] = json!({"thread":"parent","turn":1,"independent":true,"context":"native"});
    let (mut client, mut lever) = resume_record(&lab, record);
    assert_eq!(read_framed(&mut lever), json!({"op":"waits","thread":"t-1"}));
    write_framed(
        &mut lever,
        &json!({"reply":"waits","waits":[{"thread":"t-1","wait":"w-1","retry_turn":1,
        "on":"time","what":"Check later","held":"stop","next":at}]}),
    );
    limit_harnesses(&mut lever, false);
    client.wait_for_err("Stop is holding this retry.");
    client.wait_for_err("crowbar-agent end-wait w-1");
    assert!(client.err.lock().unwrap().contains("A new message cancels it."));
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 1);
    let shown = client.err.lock().unwrap();
    assert!(!shown.contains("--at-reset") && !shown.contains("--harness"), "{shown}");
}

#[test]
fn usage_limit_the_terminal_checks_the_current_thread_after_a_live_refusal() {
    let lab = Lab::empty();
    let (mut client, mut lever) =
        resume_for_links(&lab, json!([{"turn":1,"state":"working","message":"Find the backup"}]));
    let record = limit_record(None, json!({}));
    write_framed(
        &mut lever,
        &json!({"event":"failed","thread":"t-1","turn":1,
        "message":"Limit reached","retry":{},"failure":record["turns"][0]["failure"]}),
    );
    assert_eq!(read_framed(&mut lever), json!({"op":"resume","thread":"t-1"}));
    write_framed(&mut lever, &record);
    no_session_job(&mut lever);
    limit_harnesses(&mut lever, true);
    client.wait_for_err("crowbar-agent retry t-1 --harness target");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 1);
    let shown = client.err.lock().unwrap();
    assert!(
        shown.contains("Claude Code") && !shown.contains("--at-reset"),
        "{shown}"
    );
}

#[test]
fn the_terminal_labels_search_approval_as_search() {
    let lab = Lab::empty();
    let (mut client, mut stream) = resume_for_links(&lab, json!([]));
    write_framed(
        &mut stream,
        &json!({"event":"message","thread":"t-1","turn":1,"text":"Find it"}),
    );
    write_framed(
        &mut stream,
        &json!({"event":"request","thread":"t-1","turn":1,"request":"r-1","kind":"list_threads",
            "title":"Search across projects?","state":"waiting","answers":[
                {"answer":"once","name":"Allow this turn"},{"answer":"no","name":"Decline"}]}),
    );
    client.wait_for_err("Search across projects?");
    let shown = client.err.lock().unwrap().clone();
    assert!(shown.contains("[request] Search: Search across projects?"), "{shown}");
    write_framed(&mut stream, &json!({"event":"done","thread":"t-1","turn":1}));
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
}

#[test]
fn the_terminal_names_and_links_search_reads_live_and_on_resume() {
    let lab = Lab::empty();
    let receipt = json!({"request":"r-1","kind":"read_thread","title":"Read a thread found by search",
        "state":"answered","choice":{"chosen":{"thread_id":"t-2","title":"River notes","project":"Atlas"}}});
    let turns = json!([{"turn":1,"state":"done","message":"Find it","answer":"Done","requests":[receipt]}]);
    let (mut client, mut stream) = resume_for_links(&lab, turns);
    client.wait_for_err("[read] [River notes](crowbar-thread://t-2) · Atlas");
    write_framed(
        &mut stream,
        &json!({"event":"message","thread":"t-1","turn":2,"text":"Look again"}),
    );
    let mut live = receipt;
    live["event"] = json!("request");
    live["thread"] = json!("t-1");
    live["turn"] = json!(2);
    live["request"] = json!("r-2");
    live["choice"]["readable"] = json!(true);
    write_framed(&mut stream, &live);
    client.wait_for_err("[read] [River notes](crowbar-thread://t-2) · Atlas · Readable this turn");
    client.wait_for_err("crowbar-agent --resume t-1 --answer r-2 take-back");
    write_framed(&mut stream, &json!({"event":"done","thread":"t-1","turn":2}));
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
}
