//! The local videos a reply embeds, through the real service, with a script in
//! Viewer's place.

use super::*;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crowbar_lever::service::Broadcast;
use crowbar_protocol::launcher;
use crowbar_protocol::lever::{MAX_TURN_VIDEOS, MAX_VIDEO_STILL_PNG_BYTES, VIDEO_STILL_MAX_EDGE};
use crowbar_protocol::video_embed::video_embeds;
use crowbar_protocol::viewer::{MAX_STILLS_REPLY, VIEWER_PROGRAM};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::Instant;

const HELPER: &str = "helper-session";
const PATIENT: Duration = Duration::from_secs(60);
const NO_STILLS: &str = r#"echo '{"Ok":{"kind":"stills","stills":[]}}'"#;
const HANG: &str = "sleep 60 & echo $! $$ > \"$here/pids.new\"; mv \"$here/pids.new\" \"$here/pids\"; wait";

fn still(color: [u8; 3], width: u32, height: u32) -> Value {
    let mut png = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb(color)))
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
    json!({"at_ms":0, "png_base64":STANDARD.encode(png.into_inner())})
}

fn stills(stills: &[Value]) -> String {
    let answer = json!({"Ok":{"kind":"stills","duration_ms":4000,"stills":stills}});
    format!("cat << 'END'\n{answer}\nEND")
}

struct Showing {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    db: rusqlite::Connection,
    thread: String,
    turn: u64,
    told: VecDeque<Value>,
    dir: TempDir,
}

impl Showing {
    fn new() -> Self {
        Self::over(TempDir::new(), "main")
    }

    fn over(dir: TempDir, session: &str) -> Self {
        let mut showing = Self::service_in(dir);
        let project = showing.dir.0.join("project");
        fs::create_dir_all(&project).unwrap();
        let sent = showing.ask(&json!({"op":"send","text":"Record it","cwd":project}));
        sent["thread"].as_str().unwrap().clone_into(&mut showing.thread);
        let thread = showing.thread.clone();
        drive_init_and_session(
            &mut showing.svc,
            &showing.handle,
            &mut showing.log,
            &thread,
            session,
            "ask-first",
        );
        showing
    }

    fn service_in(dir: TempDir) -> Self {
        let (mut svc, handle, log, db_path) = build_service(&dir, full_capabilities(), None);
        let (runtime, viewer) = (dir.0.join("runtime"), dir.0.join("viewer"));
        fs::create_dir_all(&runtime).unwrap();
        fs::create_dir_all(&viewer).unwrap();
        let stand_in =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/in_process/service_in_process/viewer_stand_in.sh");
        let program = viewer.join(VIEWER_PROGRAM);
        if !program.exists() {
            symlink(stand_in, program).unwrap();
        }
        svc.set_capture_runtime_dir_for_test(runtime);
        svc.set_image_launcher_for_test(dir.0.join("launcher.sock"));
        svc.set_viewer_for_test(viewer, PATIENT);
        let showing = Self {
            svc,
            handle,
            log,
            db: rusqlite::Connection::open(db_path).unwrap(),
            thread: String::new(),
            turn: 1,
            told: VecDeque::new(),
            dir,
        };
        showing.viewer_does(NO_STILLS);
        showing
    }

    fn reopen(self) -> Self {
        let Self {
            svc,
            log,
            thread,
            turn,
            dir,
            ..
        } = self;
        drop((svc, log));
        Self {
            thread,
            turn,
            ..Self::service_in(dir)
        }
    }

    fn viewer_does(&self, script: &str) {
        fs::write(self.dir.0.join("viewer/does"), script).unwrap();
    }

    fn viewer_may_take(&mut self, wait: Duration) {
        self.svc.set_viewer_for_test(self.dir.0.join("viewer"), wait);
    }

    fn asked_viewer(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.0.join("viewer/asked"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn video(&self, name: &str) -> PathBuf {
        let path = self.dir.0.join("project").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("the film in {name}")).unwrap();
        path
    }

    fn text(&self, text: &str) -> HarnessEvent {
        HarnessEvent::TextChunk {
            thread_id: self.thread.clone(),
            text: text.into(),
        }
    }

    fn thought(&self) -> HarnessEvent {
        HarnessEvent::ThoughtChunk {
            thread_id: self.thread.clone(),
            harness_thought_id: None,
            text: "Now the other".into(),
        }
    }

    fn act(&self, call: &str) -> HarnessEvent {
        HarnessEvent::Act {
            thread_id: self.thread.clone(),
            harness_call_id: call.into(),
            is_new: true,
            kind: Some("command".into()),
            title: Some("Run ls".into()),
            state: Some("done".into()),
            detail: None,
        }
    }

    fn finished(&self, outcome: TurnOutcome) -> HarnessEvent {
        HarnessEvent::PromptFinished {
            thread_id: self.thread.clone(),
            turn: self.turn,
            outcome,
        }
    }

    fn helper(&self, state: &str) -> HarnessEvent {
        HarnessEvent::SubagentUpdated {
            thread_id: self.thread.clone(),
            harness_subagent_id: HELPER.into(),
            title: Some("Helper".into()),
            state: Some(state.into()),
            error: None,
            from_launcher: false,
        }
    }

    fn helper_says(&self, role: &str, text: &str) -> HarnessEvent {
        HarnessEvent::SubagentMessage {
            thread_id: self.thread.clone(),
            harness_subagent_id: HELPER.into(),
            title: None,
            role: role.into(),
            text: text.into(),
            begins: role == "prompt",
        }
    }

    fn helper_act(&self, call: &str) -> HarnessEvent {
        HarnessEvent::SubagentAct {
            thread_id: self.thread.clone(),
            harness_subagent_id: HELPER.into(),
            subagent_title: None,
            harness_call_id: call.into(),
            kind: Some("command".into()),
            title: Some("Run ls".into()),
            state: Some("done".into()),
            detail: None,
        }
    }

    fn tell(&mut self, events: impl IntoIterator<Item = HarnessEvent>) -> Vec<Value> {
        self.handle.push_events(events);
        let broadcasts = self.svc.on_harness_readable(&mut self.log).broadcasts;
        self.hear(&broadcasts);
        broadcasts.into_iter().map(|event| event.message.clone()).collect()
    }

    fn reply(&mut self, text: &str) -> Vec<Value> {
        let events = [self.text(text), self.finished(TurnOutcome::Done)];
        self.tell(events)
    }

    fn begin_turn(&mut self) {
        let thread = self.thread.clone();
        self.turn += 1;
        let sent = self.ask(&json!({"op":"send","thread":thread,"text":"Go on"}));
        assert_eq!((&sent["reply"], &sent["turn"]), (&json!("sent"), &json!(self.turn)));
    }

    fn hear(&mut self, broadcasts: &[Broadcast]) {
        for event in broadcasts.iter().filter(|event| event.message["event"] == "video") {
            assert_eq!(event.message["thread"], json!(event.thread_id));
            assert!(!event.message.to_string().contains(self.dir.0.to_str().unwrap()));
            self.told.push_back(event.message.clone());
        }
    }

    fn wake(&mut self) -> Vec<Broadcast> {
        let broadcasts = self.svc.on_wake(&mut self.log).broadcasts;
        self.hear(&broadcasts);
        broadcasts
    }

    fn wait_until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < deadline, "{what}");
            self.wake();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn told_next(&mut self) -> Value {
        self.wait_until("no video came", |showing| !showing.told.is_empty());
        self.told.pop_front().unwrap()
    }

    /// Embeds another video and waits for its still, so that what came before
    /// it is over.
    fn all_is_quiet(&mut self) {
        self.viewer_does(&stills(&[still([1, 2, 3], 8, 8)]));
        let path = self.video("canary.mp4");
        if self.recorded()["working"] == false {
            self.begin_turn();
        }
        self.reply(&format!("\n\n![Canary]({})", path.display()));
        let name = json!("canary.mp4");
        assert_eq!(self.told_next()["video"]["name"], name);
        let with_still = self.told_next();
        assert_eq!(with_still["video"]["name"], name);
        assert!(with_still["video"]["still"].is_object());
        assert!(self.told.is_empty(), "{:?}", self.told);
    }

    fn ask(&mut self, request: &Value) -> Value {
        let outcome = self.svc.handle_request(9, false, false, request, &mut self.log);
        self.hear(&outcome.broadcasts);
        if let Some(reply) = outcome.reply {
            return reply;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let effects = self.svc.on_wake(&mut self.log);
            self.hear(&effects.broadcasts);
            if let Some(reply) = effects.replies.into_iter().find(|reply| reply.peer_id == 9) {
                return reply.message;
            }
            assert!(Instant::now() < deadline, "no reply came");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn open(&mut self, id: &Value) -> Value {
        let thread = self.thread.clone();
        let reply = self.ask(&json!({"op":"open-video","thread":thread,"id":id}));
        assert_eq!(
            (&reply["reply"], &reply["thread"], &reply["id"]),
            (&json!("video-launch"), &json!(thread), id)
        );
        reply["status"].clone()
    }

    fn opens(&mut self, id: &Value, expected: &Path) {
        let socket = self.dir.0.join("launcher.sock");
        let _ = fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let launched = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            writeln!(stream, "{}", json!({"ok":true})).unwrap();
            serde_json::from_str::<launcher::PersonRequest>(&line).unwrap()
        });
        assert_eq!(self.open(id), "opened");
        let launcher::PersonRequest::Launch { desktop, args } = launched.join().unwrap() else {
            panic!("expected a launch")
        };
        assert_eq!(desktop, launcher::VIEWER_DESKTOP);
        assert_eq!(args, [expected.canonicalize().unwrap().to_str().unwrap()]);
        fs::remove_file(&socket).unwrap();
    }

    fn recorded(&mut self) -> Value {
        let thread = self.thread.clone();
        let reply = self.ask(&json!({"op":"resume","thread":thread}));
        assert_eq!(reply["reply"], "resumed", "{reply}");
        assert!(!reply["turns"].to_string().contains("\"path\""));
        reply
    }

    fn videos_of_turn(&mut self, turn: u64) -> Vec<Value> {
        self.recorded()["turns"][turn as usize - 1]["videos"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn files(&self) -> Vec<PathBuf> {
        fs::read_dir(self.dir.0.join("attachments").join(&self.thread).join("videos"))
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .collect()
    }

    fn hanging(&mut self) -> Vec<String> {
        let pids = self.dir.0.join("viewer/pids");
        self.wait_until("Viewer never began", |_| pids.exists());
        let started = fs::read_to_string(&pids).unwrap();
        fs::remove_file(pids).unwrap();
        let started: Vec<_> = started.split_whitespace().map(str::to_owned).collect();
        assert_eq!(started.len(), 2);
        started
    }

    fn gone(&mut self, processes: &[String]) {
        self.wait_until("Viewer still runs", |_| processes.iter().all(|pid| ended(pid)));
    }
}

fn ended(pid: &str) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat.rsplit_once(") ").map(|(_, rest)| rest.starts_with(['Z', 'X'])))
        .unwrap_or(true)
}

fn color_of(video: &Value) -> ([u8; 3], u32, u32) {
    let still = &video["still"];
    let png = STANDARD.decode(still["png_base64"].as_str().unwrap()).unwrap();
    assert!(png.len() <= MAX_VIDEO_STILL_PNG_BYTES);
    let image = image::load_from_memory_with_format(&png, ImageFormat::Png)
        .unwrap()
        .into_rgb8();
    let size = (image.width(), image.height());
    assert_eq!(
        (still["width"].as_u64(), still["height"].as_u64()),
        (Some(size.0.into()), Some(size.1.into()))
    );
    (image.get_pixel(0, 0).0, size.0, size.1)
}

#[test]
fn an_embedded_video_is_named_at_once_and_its_middle_still_follows_and_stays_with_the_thread() {
    let mut showing = Showing::new();
    let path = showing.video("a demo.mp4");
    showing.viewer_does(&stills(&[
        still([0, 0, 0], 1600, 900),
        still([10, 200, 30], 1600, 900),
        still([255, 255, 255], 1600, 900),
    ]));
    let before = "Voilà, it works.\n\n";
    let events = [
        showing.text(&format!("{before}![The demo](<{}>)", path.display())),
        showing.act("after"),
    ];
    let said = showing.tell(events);
    let order: Vec<_> = said
        .iter()
        .filter_map(|event| event["event"].as_str())
        .filter(|event| ["text", "video"].contains(event))
        .collect();
    assert_eq!(order, ["text", "video"]);
    let named = showing.told_next();
    let video = &named["video"];
    assert_eq!(
        (&named["turn"], &video["at"], &video["name"]),
        (&json!(1), &json!(before.len()), &json!("a demo.mp4"))
    );
    assert!(video.get("still").is_none() && named.get("subagent").is_none());

    let shown = showing.told_next();
    assert_eq!(shown["video"]["id"], video["id"]);
    let edge = VIDEO_STILL_MAX_EDGE;
    assert_eq!(color_of(&shown["video"]), ([10, 200, 30], edge, edge * 9 / 16));
    let real = path.canonicalize().unwrap();
    assert_eq!(
        showing.asked_viewer(),
        [json!({"stills":{"path":real,"count":3,"edge":edge}})]
    );

    showing.reply("And that is all.");
    assert!(showing.told.is_empty(), "the same embed is one video");
    assert_eq!(showing.videos_of_turn(1), [shown["video"].clone()]);
    let [kept] = showing.files().try_into().unwrap();
    let folder = kept.parent().unwrap();
    assert_eq!(fs::metadata(folder).unwrap().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&kept).unwrap().mode() & 0o777, 0o600);
    for file in ["lever.db", "lever.db-wal", "lever.log"] {
        let bytes = fs::read(showing.dir.0.join(file)).unwrap_or_default();
        for forbidden in [b"\x89PNG\r\n\x1a\n".as_slice(), b"iVBORw0KGgo", b"the film in"] {
            assert!(!bytes.windows(forbidden.len()).any(|w| w == forbidden), "{file}");
        }
    }

    fs::remove_file(&path).unwrap();
    let mut showing = showing.reopen();
    assert_eq!(showing.videos_of_turn(1), [shown["video"].clone()]);
    let thread = showing.thread.clone();
    let older = showing.ask(&json!({"op":"read-turns","thread":thread,"before":2}));
    assert_eq!(older["turns"][0]["videos"], json!([shown["video"]]));
    fs::set_permissions(&kept, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&kept, b"another picture").unwrap();
    assert_eq!(showing.videos_of_turn(1), std::slice::from_ref(video));
}

#[test]
fn a_viewer_that_makes_no_still_leaves_the_name_and_holds_up_nothing() {
    let mut showing = Showing::new();
    let path = showing.video("demo.webm");
    let picture = stills(&[still([1, 1, 1], 8, 8)]);
    let too_long = format!("{picture}\nhead -c {MAX_STILLS_REPLY} /dev/zero | tr '\\0' ' '");
    for (script, wait) in [
        (
            r#"echo '{"Err":{"kind":"io","message":"Not a video."}}'"#.to_owned(),
            PATIENT,
        ),
        (NO_STILLS.to_owned(), PATIENT),
        (
            stills(&[json!({"at_ms":0,"png_base64":"bm90IGEgcGljdHVyZQ=="})]),
            PATIENT,
        ),
        ("echo nonsense".to_owned(), PATIENT),
        (format!("{picture}\nexit 1"), PATIENT),
        (too_long, PATIENT),
        (HANG.to_owned(), Duration::from_secs(2)),
    ] {
        showing.viewer_does(&script);
        let asked = showing.asked_viewer().len();
        if wait != PATIENT {
            showing.viewer_may_take(wait);
        }
        let said = showing.reply(&format!("![Demo]({})", path.display()));
        let when = |name: &str| said.iter().position(|event| event["event"] == name).unwrap();
        assert!(when("text") < when("video") && when("video") < when("done"), "{script}");
        let named = showing.told_next();
        assert!(named["video"].get("still").is_none());
        showing.wait_until("Viewer was not asked", |showing| showing.asked_viewer().len() > asked);
        if script == HANG {
            let started = showing.hanging();
            showing.gone(&started);
            showing.viewer_may_take(PATIENT);
        }
        let turn = showing.turn;
        showing.all_is_quiet();
        assert_eq!(showing.videos_of_turn(turn), [named["video"].clone()], "{script}");
        showing.opens(&named["video"]["id"], &path);
        showing.begin_turn();
    }
}

#[test]
fn a_still_is_taken_from_the_others_when_the_middle_one_is_no_picture() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    let broken = json!({"at_ms":0,"png_base64":"AAAA"});
    let good = still([9, 8, 7], 30, 20);
    for given in [
        vec![good.clone()],
        vec![good.clone(), broken.clone()],
        vec![broken.clone(), broken.clone(), good.clone()],
    ] {
        showing.viewer_does(&stills(&given));
        showing.reply(&format!("![Demo]({})", path.display()));
        showing.told_next();
        assert_eq!(color_of(&showing.told_next()["video"]), ([9, 8, 7], 30, 20));
        showing.begin_turn();
    }
}

#[test]
fn a_file_that_is_not_there_is_named_and_said_to_be_missing_until_it_is() {
    let mut showing = Showing::new();
    let path = showing.dir.0.join("project/later.mov");
    showing.reply("![Later](later.mov)");
    let named = showing.told_next();
    assert_eq!(named["video"]["name"], "later.mov");
    showing.all_is_quiet();
    let id = &named["video"]["id"];
    assert_eq!(showing.open(id), "missing");
    assert_eq!(showing.asked_viewer().len(), 1, "only the canary");
    showing.video("later.mov");
    showing.opens(id, &path);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(showing.open(id), "unavailable");
}

#[test]
fn a_remote_address_an_ordinary_link_and_code_never_become_a_video() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4").display().to_string();
    let reply = [
        "![Remote](https://example.org/demo.mp4)".to_owned(),
        "![Remote](//example.org/demo.mp4)".to_owned(),
        format!("![Remote](file://example.org{path})"),
        format!("[A link]({path})"),
        format!("In a sentence ![Demo]({path})."),
        format!("```\n![Demo]({path})\n```"),
    ]
    .join("\n\n");
    let said = showing.reply(&reply);
    assert!(said.iter().all(|event| event["event"] != "video"));
    assert!(showing.videos_of_turn(1).is_empty());
    showing.all_is_quiet();
    assert_eq!(showing.asked_viewer().len(), 1, "only the canary");
}

#[test]
fn stopping_a_turn_ends_its_still_and_starts_no_other_but_names_what_it_embedded() {
    let mut showing = Showing::new();
    let paths = [
        showing.video("one.mp4"),
        showing.video("two.mp4"),
        showing.video("three.mp4"),
    ];
    let embed = |path: &Path| format!("![A video]({})\n\n", path.display());
    showing.viewer_does(HANG);
    let events = [
        showing.text(&(embed(&paths[0]) + &embed(&paths[1]))),
        showing.act("record"),
    ];
    showing.tell(events);
    let started = showing.hanging();
    let mut named = vec![showing.told_next(), showing.told_next()];

    let thread = showing.thread.clone();
    let stop = showing.ask(&json!({"op":"stop","thread":thread}));
    assert_eq!(stop["reply"], "ok");
    showing.gone(&started);
    let events = [showing.text(&embed(&paths[2])), showing.act("too late")];
    showing.tell(events);
    named.push(showing.told_next());
    let last = [
        showing.text("![Four](four.mp4)"),
        showing.finished(TurnOutcome::Stopped),
    ];
    showing.tell(last);
    named.push(showing.told_next());
    let asked = showing.asked_viewer().len();
    showing.all_is_quiet();
    assert_eq!(asked, 1, "only the first video reached Viewer");
    assert_eq!(showing.asked_viewer().len(), asked + 1);
    let expected: Vec<_> = named.iter().map(|event| event["video"].clone()).collect();
    assert_eq!(showing.videos_of_turn(1), expected);
    for (named, path) in named.iter().zip(&paths) {
        showing.opens(&named["video"]["id"], path);
    }
    assert_eq!(showing.open(&named[3]["video"]["id"]), "missing");
}

#[test]
fn stop_all_ends_the_still_of_a_turn_that_is_over() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    showing.viewer_does(HANG);
    showing.reply(&format!("![Demo]({})", path.display()));
    let started = showing.hanging();
    let stopped = showing.ask(&json!({"op":"stop-all"}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    showing.gone(&started);
    assert!(showing.files().is_empty());
}

#[test]
fn archiving_a_thread_ends_the_still_of_a_turn_that_is_over() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    showing.viewer_does(HANG);
    showing.reply(&format!("![Demo]({})", path.display()));
    let started = showing.hanging();
    let thread = showing.thread.clone();
    let archived = showing.ask(&json!({"op":"archive","thread":thread,"archived":true}));
    assert_ne!(archived["reply"], "error", "{archived}");
    showing.gone(&started);
    assert!(showing.files().is_empty());
}

#[test]
fn archiving_a_thread_at_work_starts_no_still() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    let words = [showing.text(&format!("![Demo]({})", path.display()))];
    showing.tell(words);
    let thread = showing.thread.clone();
    showing.ask(&json!({"op":"archive","thread":thread,"archived":true}));
    assert_eq!(showing.told_next()["video"]["name"], "demo.mp4");
    for _ in 0..50 {
        showing.wake();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(showing.asked_viewer().is_empty());
}

#[test]
fn viewer_is_gone_with_all_it_started_when_lever_ends() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    showing.viewer_does(HANG);
    showing.reply(&format!("![Demo]({})", path.display()));
    let started = showing.hanging();
    let Showing { svc, mut log, dir, .. } = showing;
    svc.shutdown(&mut log).unwrap();
    assert!(started.iter().all(|pid| ended(pid)), "{started:?}");
    drop(dir);
}

#[test]
fn a_still_that_comes_as_its_turn_is_stopped_is_not_kept() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    showing.viewer_does(&stills(&[still([1, 1, 1], 8, 8)]));
    let events = [showing.text(&format!("![Demo]({})", path.display())), showing.act("a")];
    showing.tell(events);
    showing.told_next();
    let deadline = Instant::now() + Duration::from_secs(10);
    while showing.asked_viewer().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(100));
    let thread = showing.thread.clone();
    showing.ask(&json!({"op":"stop","thread":thread}));
    let stopped = showing.finished(TurnOutcome::Stopped);
    showing.tell([stopped]);
    showing.all_is_quiet();
    assert!(showing.videos_of_turn(1)[0].get("still").is_none());
}

#[test]
fn deleting_a_thread_ends_its_still_and_leaves_no_file_or_row() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    showing.viewer_does(&stills(&[still([1, 1, 1], 8, 8)]));
    showing.reply(&format!("![Demo]({})", path.display()));
    showing.told_next();
    showing.told_next();
    assert_eq!(showing.files().len(), 1);
    showing.begin_turn();
    showing.viewer_does(HANG);
    showing.reply(&format!("![Again]({})", path.display()));
    let started = showing.hanging();
    showing.told_next();
    let (thread, folder) = (
        showing.thread.clone(),
        showing.dir.0.join("attachments").join(&showing.thread),
    );
    let delete = json!({"op":"delete","thread":thread});
    let asked = showing.svc.handle_request(9, false, false, &delete, &mut showing.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    showing.gone(&started);
    let deleted = HarnessEvent::SessionDeleted {
        thread_id: thread.clone(),
        result: Ok(()),
    };
    showing.tell([deleted]);
    for _ in 0..50 {
        showing.wake();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(showing.told.is_empty());
    assert!(!folder.exists());
    assert_eq!(fs::read(&path).unwrap(), b"the film in demo.mp4");
    let rows: i64 = showing
        .db
        .query_row("SELECT count(*) FROM videos", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn a_still_that_comes_while_its_thread_is_deleted_is_not_kept() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    showing.viewer_does(&stills(&[still([1, 1, 1], 8, 8)]));
    showing.reply(&format!("![Demo]({})", path.display()));
    showing.told_next();
    showing.told_next();
    assert_eq!(showing.files().len(), 1);
    showing.begin_turn();
    showing.viewer_does(&format!(
        "echo $$ $$ > \"$here/pids\"; while [ ! -e \"$here/go\" ]; do sleep 0.01; done\n{}",
        stills(&[still([2, 2, 2], 8, 8)])
    ));
    showing.reply(&format!("![Again]({})", path.display()));
    let started = showing.hanging();
    showing.told_next();
    let (thread, folder) = (
        showing.thread.clone(),
        showing.dir.0.join("attachments").join(&showing.thread),
    );
    let delete = json!({"op":"delete","thread":thread});
    let asked = showing.svc.handle_request(9, false, false, &delete, &mut showing.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    fs::write(showing.dir.0.join("viewer/go"), "").unwrap();
    showing.gone(&started);
    for _ in 0..50 {
        showing.wake();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(showing.told.is_empty(), "a thread that is going gets no still");
    assert_eq!(showing.files().len(), 1);
    let deleted = HarnessEvent::SessionDeleted {
        thread_id: thread.clone(),
        result: Ok(()),
    };
    showing.tell([deleted]);
    for _ in 0..50 {
        showing.wake();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(showing.told.is_empty());
    assert!(!folder.exists());
    assert_eq!(fs::read(&path).unwrap(), b"the film in demo.mp4");
    let rows: i64 = showing
        .db
        .query_row("SELECT count(*) FROM videos", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn a_subagents_message_shows_its_videos_where_it_embeds_them() {
    let mut showing = Showing::new();
    let (first, second) = (showing.video("first.mp4"), showing.video("second.mp4"));
    showing.viewer_does(&stills(&[still([5, 5, 5], 8, 8)]));
    let embed = |path: &Path| format!("![A video]({})", path.display());
    let events = [
        showing.helper("working"),
        showing.helper_says("prompt", &embed(&first)),
        showing.helper_says("answer", &format!("Recorded.\n\n{}", embed(&first))),
        showing.helper_act("helper-act"),
        showing.helper_says("prompt", "Once more"),
        showing.helper_says("answer", &embed(&second)),
    ];
    showing.tell(events);
    let place = |event: &Value| (event["index"].clone(), event["video"]["at"].clone());
    let named = showing.told_next();
    assert_eq!(place(&named), (json!(1), json!("Recorded.\n\n".len())));
    assert!(showing.told.iter().all(|event| event["index"] == json!(1)));
    showing.told_next();
    let done = showing.helper("done");
    showing.tell([done]);
    let last = showing.told_next();
    assert_eq!(place(&last), (json!(3), json!(0)));
    let last = showing.told_next();
    assert_eq!(color_of(&last["video"]).0, [5, 5, 5]);
    let helper = showing.recorded()["turns"][0]["subagents"][0].clone();
    assert_eq!(helper["subagent"], last["subagent"]);
    let messages = helper["messages"].as_array().unwrap();
    assert_eq!(messages[3]["videos"], json!([last["video"]]));
    assert_eq!(messages[1]["videos"][0]["name"], "first.mp4");
    assert!([0, 2].iter().all(|index| messages[*index].get("videos").is_none()));
    assert!(showing.videos_of_turn(1).is_empty());
}

#[test]
fn a_video_in_levers_own_folders_is_neither_shown_nor_opened() {
    let mut showing = Showing::new();
    let captures = showing.dir.0.join("runtime/crowbar-lever/captures");
    let attachments = showing.dir.0.join("attachments").join(&showing.thread);
    let outside = showing.dir.0.join("elsewhere");
    fs::create_dir_all(&outside).unwrap();
    let theirs = outside.join("theirs.mp4");
    fs::write(&theirs, "their film").unwrap();
    let mut paths = Vec::new();
    for (index, folder) in [captures, attachments].into_iter().enumerate() {
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("kept.mp4"), "private").unwrap();
        let (file, dir) = (
            outside.join(format!("{index}.mp4")),
            outside.join(format!("folder-{index}")),
        );
        symlink(folder.join("kept.mp4"), &file).unwrap();
        symlink(&folder, &dir).unwrap();
        paths.extend([
            folder.join("kept.mp4"),
            file,
            dir.join("kept.mp4"),
            outside
                .join("..")
                .join(folder.join("kept.mp4").strip_prefix(&showing.dir.0).unwrap()),
            folder.join("away.mp4"),
        ]);
        symlink(&theirs, folder.join("away.mp4")).unwrap();
    }
    let disguised = outside.join("notes.mp4");
    fs::write(outside.join("notes.txt"), "words").unwrap();
    symlink(outside.join("notes.txt"), &disguised).unwrap();
    paths.push(disguised);
    let mut ids = Vec::new();
    for path in &paths {
        showing.reply(&format!("![Mine]({})", path.display()));
        ids.push(showing.told_next()["video"]["id"].clone());
        showing.begin_turn();
    }
    showing.all_is_quiet();
    assert_eq!(showing.asked_viewer().len(), 1, "only the canary");
    for (id, path) in ids.iter().zip(&paths) {
        assert_eq!(showing.open(id), "unavailable", "{}", path.display());
    }
}

#[test]
fn a_video_linked_into_levers_folders_after_it_was_found_gets_no_still_and_does_not_open() {
    let mut showing = Showing::new();
    let (first, second) = (showing.video("first.mp4"), showing.video("second.mp4"));
    let go = showing.dir.0.join("viewer/go");
    let picture = stills(&[still([9, 9, 9], 8, 8)]);
    showing.viewer_does(&format!(
        "while [ ! -e {} ]; do sleep 0.01; done\n{picture}",
        go.display()
    ));
    showing.reply(&format!("![One]({})\n\n![Two]({})", first.display(), second.display()));
    let named = [showing.told_next(), showing.told_next()];
    showing.wait_until("Viewer was not asked", |showing| showing.asked_viewer().len() == 1);
    let folder = showing.dir.0.join("attachments").join(&showing.thread);
    fs::create_dir_all(&folder).unwrap();
    for (index, path) in [&first, &second].into_iter().enumerate() {
        fs::hard_link(path, folder.join(format!("{index}.mp4"))).unwrap();
    }
    fs::write(&go, "").unwrap();
    assert_eq!(showing.told_next()["video"]["id"], named[0]["video"]["id"]);
    showing.all_is_quiet();
    let asked = showing.asked_viewer();
    assert_eq!(asked.len(), 2, "the first and the canary: {asked:?}");
    for named in named {
        assert_eq!(showing.open(&named["video"]["id"]), "unavailable");
    }
}

#[test]
fn a_missing_video_that_turns_into_one_of_levers_files_is_not_opened() {
    let mut showing = Showing::new();
    showing.reply("![Later](later.mp4)");
    let id = showing.told_next()["video"]["id"].clone();
    showing.all_is_quiet();
    let kept = showing.files().remove(0).with_file_name("kept.mp4");
    fs::write(&kept, "private").unwrap();
    symlink(&kept, showing.dir.0.join("project/later.mp4")).unwrap();
    assert_eq!(showing.open(&id), "unavailable");
}

#[test]
fn viewer_opens_the_file_that_was_embedded_and_no_other() {
    let mut showing = Showing::new();
    let path = showing.video("real/demo.mp4");
    symlink(path.parent().unwrap(), showing.dir.0.join("project/linked")).unwrap();
    showing.reply("![Demo](linked/demo.mp4)");
    let id = showing.told_next()["video"]["id"].clone();
    showing.wait_until("Viewer was not asked", |showing| !showing.asked_viewer().is_empty());
    showing.all_is_quiet();
    showing.opens(&id, &path);
    let mut showing = showing.reopen();
    showing.opens(&id, &path);

    let away = path.with_file_name("away.mp4");
    fs::rename(&path, &away).unwrap();
    assert_eq!(showing.open(&id), "missing");
    fs::write(&path, fs::read(&away).unwrap()).unwrap();
    assert_eq!(showing.open(&id), "changed");
    fs::remove_file(&path).unwrap();
    symlink(&away, &path).unwrap();
    assert_eq!(showing.open(&id), "changed");
    fs::rename(&away, &path).unwrap();
    showing.opens(&id, &path);
    fs::write(&path, "the film in real/DEMO.mp4").unwrap();
    assert_eq!(showing.open(&id), "changed");
    assert_eq!(showing.open(&json!("video-unknown")), "missing");
}

#[test]
fn a_turn_has_at_most_its_number_of_videos_and_its_subagents_count() {
    let mut showing = Showing::new();
    let embeds = |from: usize, to: usize| -> String { (from..to).map(|n| format!("![V](v{n}.mp4)\n\n")).collect() };
    let events = [
        showing.helper("working"),
        showing.helper_says("answer", &embeds(0, 3)),
        showing.helper("done"),
    ];
    showing.tell(events);
    showing.reply(&embeds(0, MAX_TURN_VIDEOS));
    let record = showing.recorded()["turns"][0].clone();
    let count = |videos: &Value| videos.as_array().unwrap().len();
    assert_eq!(count(&record["subagents"][0]["messages"][0]["videos"]), 3);
    assert_eq!(count(&record["videos"]), MAX_TURN_VIDEOS - 3);
    showing.begin_turn();
    showing.reply(&embeds(0, MAX_TURN_VIDEOS + 4));
    assert_eq!(showing.videos_of_turn(2).len(), MAX_TURN_VIDEOS);
}

#[test]
fn however_a_reply_arrives_its_videos_are_those_the_drawer_finds_in_it() {
    const PIECES: [&str; 12] = [
        "Some words.\n\n",
        "é",
        "\n",
        "`",
        "```\n",
        "- item\n",
        "  ![Mine](a.mp4)\n",
        "![Mine](a.mp4)",
        "![Mine](a.mp4)\n\n",
        "![Mi",
        "ne](<b c.webm>)\n\n",
        "![Theirs](https://example.org/a.mp4)\n\n",
    ];
    let mut showing = Showing::new();
    let mut state = 17u64;
    let mut random = |below: usize| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (state >> 33) as usize % below
    };
    let (mut some, mut most) = (0, 0);
    for round in 0..60 {
        for step in 0..random(60) {
            let piece = PIECES[random(PIECES.len())];
            let mut events = vec![showing.text(piece)];
            let broken = random(3) == 0;
            if broken {
                events.push(showing.act(&format!("act-{round}-{step}")));
            } else if random(4) == 0 {
                events.push(showing.thought());
            }
            if random(4) == 0 {
                events.push(showing.text(PIECES[random(PIECES.len())]));
            }
            showing.tell(events);
        }
        showing.reply("The end.");
        let turn = showing.recorded()["turns"].as_array().unwrap().last().unwrap().clone();
        let answer = turn["answer"].as_str().unwrap();
        let found: Vec<_> = video_embeds(answer)
            .into_iter()
            .map(|embed| (embed.range.start as u64, embed.file_name().to_owned()))
            .collect();
        let kept: Vec<_> = turn["videos"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|video| {
                (
                    video["at"].as_u64().unwrap(),
                    video["name"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(kept, found[..found.len().min(MAX_TURN_VIDEOS)], "{answer:?}");
        some += usize::from(!found.is_empty());
        most += usize::from(found.len() > MAX_TURN_VIDEOS);
        showing.begin_turn();
    }
    assert!(some > 30 && most > 3, "{some} {most}");
}

#[test]
fn a_video_shows_as_soon_as_something_follows_it_and_not_before() {
    let mut showing = Showing::new();
    let named = |events: &[Value]| events.iter().filter(|event| event["event"] == "video").count();
    let words = showing.text("![One](one.mp4)");
    assert_eq!(named(&showing.tell([words])), 0);
    let thought = showing.thought();
    assert_eq!(named(&showing.tell([thought])), 1);
    let words = showing.text("\n\n![Two](two.mp4)");
    assert_eq!(named(&showing.tell([words])), 0);
    let act = showing.act("act");
    assert_eq!(named(&showing.tell([act])), 1);
}

#[test]
fn a_video_stays_one_when_words_follow_a_thought_without_a_line_of_their_own() {
    let mut showing = Showing::new();
    for piece in ["Here it is:", "![Demo](demo.mp4)", "It runs for 12 seconds."] {
        let events = [showing.text(piece), showing.thought()];
        showing.tell(events);
    }
    showing.reply("");
    let turn = showing.recorded()["turns"][0].clone();
    let answer = turn["answer"].as_str().unwrap();
    assert_eq!(answer, "Here it is:\n\n![Demo](demo.mp4)\n\nIt runs for 12 seconds.");
    let at = video_embeds(answer)[0].range.start as u64;
    assert_eq!(turn["videos"].as_array().unwrap().len(), 1);
    assert_eq!(turn["videos"][0]["at"], at);
}

#[test]
fn a_turn_its_harness_stopped_gets_the_name_and_no_still() {
    let mut showing = Showing::new();
    let path = showing.video("demo.mp4");
    let events = [
        showing.text(&format!("![Demo]({})", path.display())),
        showing.finished(TurnOutcome::Stopped),
    ];
    showing.tell(events);
    let named = showing.told_next();
    showing.all_is_quiet();
    assert_eq!(showing.asked_viewer().len(), 1, "only the canary");
    showing.opens(&named["video"]["id"], &path);
}

#[test]
fn a_turn_whose_end_was_not_saved_shows_its_video_once_it_is() {
    let mut showing = Showing::new();
    showing
        .db
        .execute_batch(
            "CREATE TRIGGER deny_end BEFORE UPDATE OF state ON turns
             WHEN NEW.state='done' BEGIN SELECT RAISE(ABORT, 'busy'); END;",
        )
        .unwrap();
    showing.reply("![Demo](demo.mp4)");
    showing.wake();
    assert!(showing.told.is_empty());
    showing.db.execute_batch("DROP TRIGGER deny_end").unwrap();
    assert_eq!(showing.told_next()["video"]["name"], "demo.mp4");
}

#[test]
fn a_picture_stays_with_the_answer_after_the_file_is_replaced_and_removed() {
    let mut showing = Showing::new();
    let path = showing.dir.0.join("project/plot 1.png");
    RgbImage::from_pixel(480, 300, Rgb([5u8, 15, 25])).save(&path).unwrap();
    let before = "Résumé.\n";
    let answer = format!("{before}![First plot](<plot 1.png>)\n![Remote](https://example.org/web.png)");
    showing.reply(&answer);
    let pending = showing.told_next();
    assert_eq!(pending["video"]["at"], before.len());
    assert_eq!(pending["video"]["picture"]["state"], "pending");
    let shown = showing.told_next();
    let video = &shown["video"];
    let picture = &video["picture"];
    assert_eq!(video["id"], pending["video"]["id"]);
    assert_eq!(picture["state"], "kept");
    assert_eq!(picture["name"], "plot 1.png");
    assert!(!picture["thumbnail_base64"].as_str().unwrap().is_empty());
    assert_eq!(showing.videos_of_turn(1), std::slice::from_ref(video));
    assert_eq!(showing.open(&video["id"]), "missing");
    assert!(showing.asked_viewer().is_empty());
    let read = json!({"op":"read-viewed-image","thread":showing.thread,"id":picture["id"]});
    fs::write(&path, "different").unwrap();
    let kept = showing.ask(&read);
    assert_eq!(kept["original"], false);
    let bytes = STANDARD.decode(kept["copy"]["data_base64"].as_str().unwrap()).unwrap();
    let image = image::load_from_memory_with_format(&bytes, ImageFormat::Png)
        .unwrap()
        .into_rgb8();
    assert_eq!(image.dimensions(), (480, 300));
    assert_eq!(image.get_pixel(0, 0).0, [5, 15, 25]);
    fs::remove_file(path).unwrap();
    let mut showing = showing.reopen();
    assert_eq!(showing.recorded()["turns"][0]["answer"], answer);
    assert_eq!(showing.videos_of_turn(1), std::slice::from_ref(video));
    assert_eq!(showing.ask(&read), kept);
}

#[test]
fn damaged_oversized_and_private_pictures_offer_no_pixels_or_video_launch() {
    let mut showing = Showing::new();
    let private = showing.dir.0.join("attachments").join(&showing.thread);
    fs::create_dir_all(&private).unwrap();
    let kept = private.join("private.png");
    RgbImage::from_pixel(48, 30, Rgb([1u8, 2, 3])).save(&kept).unwrap();
    symlink(kept, showing.dir.0.join("project/link.png")).unwrap();
    showing.video("broken.png");
    let large = showing.video("large.jpg");
    fs::OpenOptions::new()
        .write(true)
        .open(&large)
        .unwrap()
        .set_len(crowbar_protocol::lever::MAX_OUTPUT_IMAGE_BYTES as u64 + 1)
        .unwrap();
    showing.reply("![Bad](broken.png)\n![Large](large.jpg)\n![Private](link.png)");
    let mut failed = Vec::new();
    for _ in 0..6 {
        let event = showing.told_next();
        let video = &event["video"];
        if video["picture"]["state"] == "unavailable" {
            assert_eq!(showing.open(&video["id"]), "missing");
            failed.push(video.clone());
        }
    }
    failed.sort_by_key(|video| video["at"].as_u64());
    assert_eq!(failed.len(), 3);
    assert!(showing.asked_viewer().is_empty());
    assert_eq!(showing.reopen().videos_of_turn(1), failed);
}

#[test]
fn an_embedded_copy_of_a_shared_picture_is_refused_even_in_another_thread() {
    use sha2::{Digest, Sha256};

    let showing = Showing::new();
    let bytes = STANDARD
        .decode(still([1, 2, 3], 32, 32)["png_base64"].as_str().unwrap())
        .unwrap();
    showing
        .db
        .execute(
            "INSERT INTO shared_pictures (sha256) VALUES (?1)",
            [Sha256::digest(&bytes).to_vec()],
        )
        .unwrap();
    fs::write(showing.dir.0.join("project/copy.png"), bytes).unwrap();
    let Showing { svc, log, dir, .. } = showing;
    drop((svc, log));
    let mut showing = Showing::over(dir, "another");
    showing.reply("![Chart](copy.png)");
    assert_eq!(showing.told_next()["video"]["picture"]["state"], "pending");
    assert_eq!(showing.told_next()["video"]["picture"]["state"], "unavailable");
    assert_eq!(
        showing
            .db
            .query_row("SELECT count(*) FROM viewed_images", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn a_reply_picture_linked_into_attachments_keeps_only_its_saved_copy_available() {
    let mut showing = Showing::new();
    let path = showing.dir.0.join("project/plot.png");
    RgbImage::from_pixel(48, 30, Rgb([1u8, 2, 3])).save(&path).unwrap();
    showing.reply("![Plot](plot.png)");
    showing.told_next();
    let shown = showing.told_next();
    let id = &shown["video"]["picture"]["id"];
    let read = json!({"op":"read-viewed-image","thread":showing.thread,"id":id});
    let open = json!({"op":"open-viewed-image","thread":showing.thread,"id":id});
    let before = showing.ask(&read);
    assert_eq!(before["original"], true);
    assert_eq!(before["copy"]["state"], "kept");
    let private = showing
        .dir
        .0
        .join("attachments")
        .join(&showing.thread)
        .join("private.png");
    fs::hard_link(path, private).unwrap();
    let after = showing.ask(&read);
    assert_eq!(after["copy"], before["copy"]);
    assert_eq!(after["original"], false);
    let listener = UnixListener::bind(showing.dir.0.join("launcher.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(showing.ask(&open)["status"], "changed");
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}
