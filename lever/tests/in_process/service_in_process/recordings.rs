//! A thread's recording from its tools to the thread's record, against a
//! Fulcrum that decides as it is told and a recorder that speaks the real
//! messages.

use super::*;
use crowbar_ipc::line::{read_bounded_line, write_json_line};
use crowbar_protocol::recorder::{
    self as recorder, Ending, Heard, MAX_LINE, Made, Microphone, Refusal, Reply, Request,
};
use fulcrum_wire::protocol::crowbar_agent_v1::{
    crowbar_agent_ops_v1,
    crowbar_agent_recording_v1::{self, missing, reason},
};
use std::io::Write as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const TICKET: &str = "0123456789abcdef0123456789abcdef";
const TOOL: u64 = 50;
const SHELL: u64 = 1;
const WINDOW: &str = "0x2";

/// What Fulcrum says to a request for a recording.
#[derive(Clone, Copy, Debug)]
pub(super) enum Say {
    Ticket,
    /// An ask for the microphone waits, until `later` says how it is answered.
    Ask,
    Refuse(u32, u32),
}

#[derive(Default)]
pub(super) struct FakeRecordings {
    say: Vec<Say>,
    later: Option<Say>,
    asked: Vec<(String, serde_json::Value)>,
    /// The object of a request that waits for its ask.
    waiting: Option<u32>,
    held: usize,
}

fn send(conn: &mut fulcrum_wire::Connection, id: u32, say: Say) {
    let event = match say {
        Say::Ticket => crowbar_agent_recording_v1::Event::Ticket { ticket: TICKET.into() },
        Say::Ask => crowbar_agent_recording_v1::Event::Asking,
        Say::Refuse(reason, missing) => crowbar_agent_recording_v1::Event::Refused { reason, missing },
    };
    fake_wl_send(conn, id, event);
}

/// Answers the request that waits for its ask, once the test says how.
pub(super) fn answer_later(conn: &mut fulcrum_wire::Connection, state: &Arc<Mutex<ShareFulcrumState>>) {
    let mut state = state.lock().unwrap();
    if let Some(id) = state.recording.waiting
        && let Some(say) = state.recording.later.take()
    {
        state.recording.waiting = None;
        drop(state);
        send(conn, id, say);
    }
}

/// The recording objects of one connection, let go of when it closes.
pub(super) struct Held {
    state: Arc<Mutex<ShareFulcrumState>>,
    objects: Vec<u32>,
}

impl Held {
    pub(super) fn new(state: Arc<Mutex<ShareFulcrumState>>) -> Self {
        Self {
            state,
            objects: Vec::new(),
        }
    }

    pub(super) fn is_let_go(&mut self, object: u32) -> bool {
        let before = self.objects.len();
        self.objects.retain(|held| *held != object);
        let gone = before - self.objects.len();
        self.state.lock().unwrap().recording.held -= gone;
        gone > 0
    }

    pub(super) fn ask(
        &mut self,
        conn: &mut fulcrum_wire::Connection,
        thread: &str,
        request: crowbar_agent_ops_v1::Request,
    ) {
        let crowbar_agent_ops_v1::Request::Record {
            id,
            window_id,
            display,
            desktop_sound,
            seconds,
            microphone,
            microphone_name,
            microphone_description,
        } = request
        else {
            return;
        };
        let asked = json!({
            "window": window_id, "display": display, "desktop_sound": desktop_sound, "seconds": seconds,
            "microphone": microphone, "name": microphone_name, "description": microphone_description,
        });
        let say = {
            let mut state = self.state.lock().unwrap();
            let recording = &mut state.recording;
            recording.asked.push((thread.to_owned(), asked));
            recording.held += 1;
            let say = if recording.say.is_empty() {
                Say::Ticket
            } else {
                recording.say.remove(0)
            };
            if matches!(say, Say::Ask) {
                recording.waiting = Some(id.0);
            }
            say
        };
        self.objects.push(id.0);
        send(conn, id.0, say);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap();
        state.recording.held -= self.objects.len();
        if state.recording.waiting.is_some_and(|id| self.objects.contains(&id)) {
            state.recording.waiting = None;
        }
    }
}

/// How a recording ends in the stand-in recorder.
#[derive(Clone, Debug)]
enum End {
    Made(Ending),
    Discarded,
    /// It is killed, and leaves a file of this name.
    Killed(Option<&'static str>),
    /// It says that it could not save what ended so, and leaves a file of this
    /// name.
    Fails(Ending, Option<&'static str>),
}

#[derive(Default)]
struct RecorderState {
    busy: bool,
    refuse_start: Option<Refusal>,
    no_microphone: bool,
    requests: Vec<Request>,
    end: Option<End>,
    heard: (Option<Heard>, Option<Heard>),
    /// It says that it began and how it ended in one write.
    at_once: bool,
}

struct FakeRecorder {
    socket: PathBuf,
    state: Arc<Mutex<RecorderState>>,
}

const FILE: &str = "recording-20261222-120000.mp4";
const DRAFT: &str = ".recording-20261222-120000.1.2.tmp";
const DESK: [&str; 3] = ["58", "alsa_input.desk", "Desk Microphone"];

fn refuse(refusal: Refusal, message: &str) -> Reply {
    Reply::Refused {
        refusal,
        message: message.into(),
    }
}

impl FakeRecorder {
    /// Records into `threads`, and stops when `fulcrum` is let go of, as the
    /// real one does.
    fn start(dir: &Path, fulcrum: Arc<Mutex<ShareFulcrumState>>) -> Self {
        let socket = dir.join("recorder");
        let listener = UnixListener::bind(&socket).unwrap();
        let state = Arc::new(Mutex::new(RecorderState::default()));
        let (shared, threads) = (Arc::clone(&state), dir.join("threads-files"));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (state, threads, fulcrum) = (Arc::clone(&shared), threads.clone(), Arc::clone(&fulcrum));
                std::thread::spawn(move || Self::serve(&stream, &state, &threads, &fulcrum));
            }
        });
        Self { socket, state }
    }

    fn serve(
        stream: &UnixStream,
        state: &Mutex<RecorderState>,
        threads: &Path,
        fulcrum: &Mutex<ShareFulcrumState>,
    ) -> Option<()> {
        let line = read_bounded_line(stream, MAX_LINE).ok()?;
        let request: Request = serde_json::from_str(&line).unwrap();
        state.lock().unwrap().requests.push(request.clone());
        let tell = |reply: &Reply| write_json_line(&mut &*stream, reply).ok();
        match request {
            Request::Prepare { microphone } => {
                let state = state.lock().unwrap();
                let named = microphone.then(|| Microphone {
                    serial: DESK[0].into(),
                    name: DESK[1].into(),
                    description: DESK[2].into(),
                });
                tell(&if state.busy {
                    refuse(Refusal::AlreadyRecording, "A recording is already running.")
                } else if microphone && state.no_microphone {
                    refuse(Refusal::NoMicrophone, "There is no microphone.")
                } else {
                    Reply::Ready { microphone: named }
                })
            }
            Request::StartForThread { ticket } => {
                assert_eq!(ticket, TICKET);
                if let Some(refusal) = state.lock().unwrap().refuse_start {
                    return tell(&refuse(refusal, "Why."));
                }
                let thread = fulcrum.lock().unwrap().recording.asked.last().unwrap().0.clone();
                let folder = threads.join(thread).join("recordings");
                let taken = std::fs::read_dir(&folder).unwrap().count();
                let path = folder.join(format!("recording-20261222-12000{taken}.mp4"));
                let began = Reply::Began {
                    path: path.to_str().unwrap().into(),
                };
                let at_once = state.lock().unwrap().at_once;
                if !at_once {
                    tell(&began)?;
                }
                let end = loop {
                    if let Some(end) = state.lock().unwrap().end.take() {
                        break end;
                    }
                    if fulcrum.lock().unwrap().recording.held == 0 {
                        break End::Made(Ending::Stopped);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                };
                match end {
                    End::Discarded => tell(&Reply::Discarded),
                    End::Fails(ending, leaves) => {
                        if let Some(name) = leaves {
                            std::fs::write(folder.join(name), "video").unwrap();
                        }
                        tell(&Reply::Unsaved {
                            ending,
                            message: "It could not be done.".into(),
                        })
                    }
                    End::Killed(leaves) => {
                        if let Some(name) = leaves {
                            std::fs::write(folder.join(name), "video").unwrap();
                        }
                        None
                    }
                    End::Made(ending) => {
                        std::fs::write(&path, "video").unwrap();
                        let (desktop_sound, microphone) = state.lock().unwrap().heard;
                        let made = Reply::Made(Made {
                            path: path.to_str().unwrap().into(),
                            ending,
                            length_ms: 42_900,
                            bytes: 5,
                            desktop_sound,
                            microphone,
                        });
                        if !at_once {
                            return tell(&made);
                        }
                        let lines = [began, made].map(|reply| serde_json::to_string(&reply).unwrap() + "\n");
                        (&*stream).write_all(lines.concat().as_bytes()).ok()
                    }
                }
            }
            Request::StopForThread { ticket } => {
                assert_eq!(ticket, TICKET);
                state.lock().unwrap().end = Some(End::Made(Ending::Stopped));
                Some(())
            }
            other => panic!("Lever asked the recorder for {other:?}"),
        }
    }

    fn ends(&self, end: End) {
        self.state.lock().unwrap().end = Some(end);
    }

    fn requests(&self) -> Vec<Request> {
        self.state.lock().unwrap().requests.clone()
    }
}

/// Lever with both stand-ins, and a thread at work.
struct Desk {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    fulcrum: FakeShareFulcrum,
    recorder: FakeRecorder,
    thread: String,
    auth: (String, String),
    replies: Vec<crowbar_lever::service::PeerReply>,
    events: Vec<serde_json::Value>,
    dir: TempDir,
}

impl Desk {
    fn new() -> Self {
        let dir = TempDir::new();
        let fulcrum = FakeShareFulcrum::start(&dir.0);
        let recorder = FakeRecorder::start(&dir.0, Arc::clone(&fulcrum.state));
        let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
        svc.set_thread_files(dir.0.join("threads-files"));
        svc.set_recorder_socket_for_test(recorder.socket.clone(), Duration::from_secs(20));
        let sent = svc.handle_request(
            SHELL,
            false,
            false,
            &json!({ "op": "send", "text": "record it" }),
            &mut log,
        );
        let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_string();
        drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s-1", "ask-first");
        let auth = mcp_credentials(&handle, &thread);
        Self {
            svc,
            handle,
            log,
            fulcrum,
            recorder,
            thread,
            auth,
            replies: Vec::new(),
            events: Vec::new(),
            dir,
        }
    }

    fn says(&self, say: &[Say]) {
        self.fulcrum.state.lock().unwrap().recording.say = say.to_vec();
    }

    fn asked(&self) -> Vec<(String, serde_json::Value)> {
        self.fulcrum.state.lock().unwrap().recording.asked.clone()
    }

    fn held(&self) -> usize {
        self.fulcrum.state.lock().unwrap().recording.held
    }

    /// Waits until Fulcrum holds nothing for a recording.
    fn is_let_go(&mut self, what: &str) {
        self.until(what, |desk| (desk.held() == 0).then_some(()));
    }

    fn request(&mut self, peer: u64, tool: bool, request: &serde_json::Value) -> Option<serde_json::Value> {
        let out = self.svc.handle_request(peer, false, tool, request, &mut self.log);
        self.events.extend(out.broadcasts.into_iter().map(|sent| sent.message));
        self.replies.extend(self.svc.take_peer_replies());
        out.reply
    }

    fn call(&mut self, tool: &str, arguments: serde_json::Value) -> Option<serde_json::Value> {
        let (auth, session) = self.auth.clone();
        self.request(
            TOOL,
            true,
            &json!({ "op": "mcp-call", "auth": auth, "session": session, "tool": tool, "arguments": arguments }),
        )
    }

    fn wake(&mut self) {
        let woke = self.svc.on_wake(&mut self.log);
        self.events.extend(woke.broadcasts.into_iter().map(|sent| sent.message));
        self.replies.extend(woke.replies);
        self.replies.extend(self.svc.take_peer_replies());
    }

    fn until<T>(&mut self, what: &str, mut there: impl FnMut(&mut Self) -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            self.wake();
            if let Some(found) = there(self) {
                return found;
            }
            assert!(Instant::now() < until, "{what}: {:?}", self.events);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The answer the tool that waits is given, and that it is given one.
    fn answer(&mut self) -> (bool, String) {
        let reply = self.until("the tool is answered", |desk| {
            (!desk.replies.is_empty()).then(|| desk.replies.remove(0))
        });
        assert_eq!(reply.peer_id, TOOL);
        assert!(self.replies.is_empty(), "the tool is answered twice");
        let message: serde_json::Value = reply.message;
        (message["ok"] == true, message["text"].as_str().unwrap().to_owned())
    }

    fn start(&mut self, arguments: serde_json::Value) -> (bool, String) {
        match self.call("start_recording", arguments) {
            Some(reply) => (reply["ok"] == true, reply["text"].as_str().unwrap().to_owned()),
            None => self.answer(),
        }
    }

    fn started(&mut self, arguments: serde_json::Value) {
        let (ok, text) = self.start(arguments);
        assert!(ok, "{text}");
    }

    fn stop(&mut self) -> (bool, String) {
        match self.call("stop_recording", json!({})) {
            Some(reply) => (reply["ok"] == true, reply["text"].as_str().unwrap().to_owned()),
            None => self.answer(),
        }
    }

    fn card(&mut self) -> serde_json::Value {
        self.until("a share card shows", |desk| {
            let mut cards = desk
                .events
                .iter()
                .rev()
                .filter(|event| event["event"] == "share-request");
            cards.next().filter(|card| card["state"] == "waiting").cloned()
        })
    }

    fn answer_card(&mut self, card: &serde_json::Value, answer: &str) -> serde_json::Value {
        let request = json!({
            "op": "answer-share", "thread": self.thread, "request": card["request"], "answer": answer,
        });
        self.request(SHELL, false, &request).unwrap()
    }

    /// The thread's act for its recording: its state, its title and its detail.
    fn act(&mut self) -> (String, String, serde_json::Value) {
        let acts = self.acts();
        assert_eq!(acts.len(), 1, "{acts:?}");
        acts[0].clone()
    }

    fn acts(&mut self) -> Vec<(String, String, serde_json::Value)> {
        let resume = json!({ "op": "resume", "thread": self.thread });
        let thread = self.request(SHELL, false, &resume).unwrap();
        let acts = thread["turns"].as_array().unwrap().iter();
        acts.flat_map(|turn| turn["acts"].as_array().cloned().unwrap_or_default())
            .filter(|act| act["kind"] == crowbar_protocol::lever::RECORDING_ACT)
            .map(|act| {
                (
                    act["state"].as_str().unwrap().to_owned(),
                    act["title"].as_str().unwrap().to_owned(),
                    serde_json::from_str(act["detail"].as_str().unwrap()).unwrap(),
                )
            })
            .collect()
    }
}

fn window() -> serde_json::Value {
    json!({ "window": WINDOW })
}

#[test]
fn a_recording_is_started_stopped_and_shown_with_its_length_and_what_was_heard() {
    let mut desk = Desk::new();
    desk.recorder.state.lock().unwrap().heard = (
        Some(Heard {
            heard_ms: 42_900,
            silent: false,
            lost: false,
        }),
        None,
    );
    let (ok, text) = desk.start(json!({ "window": WINDOW, "desktop_sound": true, "seconds": 90 }));
    assert!(ok, "{text}");
    assert!(
        text.contains("Recording Files — Home with what the desktop plays."),
        "{text}"
    );
    assert!(text.contains("after 1:30 at the latest"), "{text}");
    let (state, title, detail) = desk.act();
    assert_eq!((state.as_str(), title.as_str()), ("working", "Recording Files — Home"));
    assert_eq!(detail.get("path"), None);
    let nothing = serde_json::Value::Null;
    assert_eq!(
        desk.asked(),
        [(
            desk.thread.clone(),
            json!({
                "window": WINDOW, "display": nothing, "desktop_sound": 1, "seconds": 90,
                "microphone": nothing, "name": nothing, "description": nothing,
            })
        )]
    );

    let (ok, text) = desk.stop();
    assert!(ok, "{text}");
    let path = desk
        .dir
        .0
        .join("threads-files")
        .join(&desk.thread)
        .join("recordings/recording-20261222-120000.mp4");
    assert!(
        text.starts_with("Recorded Files — Home for 0:42. It ended when you stopped it."),
        "{text}"
    );
    assert!(
        text.contains(path.to_str().unwrap()) && text.contains("Desktop sound: heard for 0:42."),
        "{text}"
    );
    assert!(!text.contains("Microphone"), "{text}");
    let (state, title, detail) = desk.act();
    assert_eq!((state.as_str(), title.as_str()), ("done", "Recorded Files — Home"));
    assert_eq!(detail["path"], path.to_str().unwrap());
    assert_eq!(
        (detail["length_ms"].as_u64(), detail["ending"].as_str()),
        (Some(42_900), Some("stopped"))
    );
    desk.is_let_go("Lever still holds a recording in Fulcrum");
    assert_eq!(
        desk.recorder.requests(),
        [
            Request::Prepare { microphone: false },
            Request::StartForThread { ticket: TICKET.into() },
            Request::StopForThread { ticket: TICKET.into() },
        ],
        "Lever tells the recorder more than the ticket"
    );
    assert_eq!(
        desk.stop(),
        (false, "Nothing is being recorded for this thread.".into())
    );
}

#[test]
fn a_missing_share_is_asked_for_with_what_the_desktop_plays_and_fulcrum_decides_again() {
    let both = missing::PICTURE | missing::DESKTOP_SOUND;
    for (lacking, arguments, kind, sound) in [
        (
            both,
            json!({ "window": WINDOW, "desktop_sound": true }),
            "record_window",
            true,
        ),
        (missing::PICTURE, json!({ "display": "DP-1" }), "record_display", false),
        (
            missing::DESKTOP_SOUND,
            json!({ "window": WINDOW, "desktop_sound": true }),
            "record_sound",
            true,
        ),
    ] {
        let mut desk = Desk::new();
        desk.says(&[Say::Refuse(reason::NOT_SHARED, lacking), Say::Ticket]);
        assert_eq!(desk.call("start_recording", arguments), None);
        let card = desk.card();
        assert_eq!(card["kind"], kind);
        assert_eq!(card["desktop_sound"].as_bool().unwrap_or(false), sound);
        desk.is_let_go("a request waits in Fulcrum behind the card");
        assert_eq!(desk.answer_card(&card, "once")["reply"], "ok");
        assert_eq!(
            desk.answer_card(&card, "once")["code"],
            "working",
            "it is answered twice"
        );
        let settled = |desk: &Desk| {
            desk.events
                .iter()
                .any(|event| event["event"] == "share-request" && event["state"] == "answered")
        };
        assert!(!settled(&desk), "the shell takes the share back before it is used");
        let (ok, text) = desk.answer();
        assert!(ok, "{text}");
        assert!(settled(&desk), "the card is never settled");
        assert_eq!(desk.asked().len(), 2, "it recorded without Fulcrum's word");
        assert!(desk.stop().0);
    }
}

#[test]
fn a_no_a_share_that_never_came_and_a_closed_surface_record_nothing() {
    let lacks = Say::Refuse(reason::NOT_SHARED, missing::PICTURE);
    let mut desk = Desk::new();
    desk.says(&[lacks]);
    desk.call("start_recording", window());
    let card = desk.card();
    desk.answer_card(&card, "no");
    desk.says(&[lacks, lacks]);
    assert_eq!(
        desk.call("start_recording", window()),
        None,
        "the one refused is in the way of the next"
    );
    let (ok, text) = desk.answer();
    assert!(!ok && text.contains("did not allow this recording"), "{text}");
    let card = desk.card();
    desk.answer_card(&card, "allowance");
    let (ok, text) = desk.answer();
    assert!(!ok && text.contains("did not reach Fulcrum"), "{text}");

    desk.says(&[lacks]);
    desk.svc.on_peer_gone(SHELL);
    let (ok, text) = desk.start(window());
    assert!(!ok && text.contains("no Agent's surface is open"), "{text}");
    assert!(
        desk.recorder
            .requests()
            .iter()
            .all(|asked| matches!(asked, Request::Prepare { .. }))
    );
    assert!(desk.acts().is_empty());
    desk.is_let_go("a request waits in Fulcrum");
}

#[test]
fn archiving_a_project_counts_an_ask_that_waits_in_fulcrum() {
    let mut desk = Desk::new();
    let db = rusqlite::Connection::open(desk.dir.0.join("lever.db")).unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,name) VALUES ('p-one','One');
         INSERT INTO project_folders(project,path,identity,main) VALUES ('p-one','/one','one',1);
         UPDATE threads SET project_id='p-one',project_state='chosen';",
    )
    .unwrap();
    let preview = |desk: &mut Desk| {
        let request = json!({ "op": "preview-project-archive", "project": "p-one" });
        desk.request(SHELL, false, &request).unwrap()
    };
    let before = preview(&mut desk);
    assert_eq!(before["requests"], 0, "{before}");
    desk.fulcrum.state.lock().unwrap().thread_asks = Some(desk.thread.clone());
    let during = desk.until("the ask is counted", |desk| {
        Some(preview(desk)).filter(|preview| preview["requests"] == 1)
    });
    assert_ne!(during["revision"], before["revision"]);
    let request = json!({ "op": "archive-project", "project": "p-one", "revision": before["revision"] });
    assert_eq!(desk.request(SHELL, false, &request).unwrap()["code"], "project-error");
}

#[test]
fn the_microphone_is_the_one_the_recorder_named_and_lever_cannot_answer_for_it() {
    let mut desk = Desk::new();
    desk.says(&[Say::Ask]);
    assert_eq!(
        desk.call("start_recording", json!({ "window": WINDOW, "microphone": true })),
        None
    );
    let asked = desk.until("Fulcrum is asked", |desk| desk.asked().pop()).1;
    assert_eq!([&asked["microphone"], &asked["name"], &asked["description"]], DESK);
    let card = json!({ "request": "sh-000000000000" });
    for answer in ["once", "allowance"] {
        assert_eq!(desk.answer_card(&card, answer)["code"], "no-request", "{answer}");
    }
    let thread = desk.thread.clone();
    for request in [
        json!({ "op": "answer", "thread": thread, "request": "microphone-1", "answer": "once" }),
        json!({ "op": "answer-share", "thread": thread, "request": "microphone-1", "answer": "once" }),
    ] {
        assert_eq!(
            desk.request(SHELL, false, &request).unwrap()["reply"],
            "error",
            "{request}"
        );
    }
    let again = desk.call("start_recording", window()).unwrap();
    assert_eq!(again["ok"], false, "a second request beside the ask: {again}");
    for _ in 0..20 {
        desk.wake();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(desk.replies.is_empty(), "it is answered before the person did");
    assert_eq!(desk.recorder.requests(), [Request::Prepare { microphone: true }]);
    desk.fulcrum.state.lock().unwrap().recording.later = Some(Say::Refuse(reason::DECLINED, 0));
    let (ok, text) = desk.answer();
    assert!(!ok && text.contains("did not allow the microphone"), "{text}");
    assert!(desk.acts().is_empty());

    desk.says(&[Say::Ask]);
    desk.call("start_recording", json!({ "window": WINDOW, "microphone": true }));
    desk.fulcrum.state.lock().unwrap().recording.later = Some(Say::Ticket);
    let (ok, text) = desk.answer();
    assert!(ok && text.contains("with the microphone."), "{text}");
}

#[test]
fn an_ask_nobody_answers_is_withdrawn_in_time() {
    let mut desk = Desk::new();
    let socket = desk.recorder.socket.clone();
    desk.svc
        .set_recorder_socket_for_test(socket, Duration::from_millis(300));
    desk.says(&[Say::Ask]);
    let (ok, text) = desk.start(json!({ "window": WINDOW, "microphone": true }));
    assert!(!ok && text.contains("did not answer in time"), "{text}");
    desk.is_let_go("the ask is withdrawn");
    desk.until("the thread may ask again", |desk| {
        let (ok, _) = desk.start(window());
        ok.then_some(())
    });
}

#[test]
fn what_cannot_be_recorded_is_refused_with_what_to_do_and_asks_nobody() {
    let mut desk = Desk::new();
    desk.recorder.state.lock().unwrap().busy = true;
    let (ok, text) = desk.start(json!({ "window": WINDOW, "microphone": true }));
    assert!(
        !ok && text.contains("Another recording is running. Try again once it has ended."),
        "{text}"
    );
    desk.recorder.state.lock().unwrap().busy = false;
    desk.recorder.state.lock().unwrap().no_microphone = true;
    let (ok, text) = desk.start(json!({ "window": WINDOW, "microphone": true }));
    assert!(!ok && text.contains("Record without the microphone"), "{text}");
    assert!(desk.asked().is_empty(), "the person could be asked for nothing");

    for (why, words) in [
        (reason::LOCKED, "locked"),
        (reason::STOPPED, "Wait for their next message"),
        (reason::NOT_FOUND, "desktop_context"),
        (reason::RECORDING, "Try again once it has ended"),
        (reason::UNAVAILABLE, "not available"),
    ] {
        desk.says(&[Say::Refuse(why, 0)]);
        let (ok, text) = desk.start(window());
        assert!(!ok && text.contains(words), "{text}");
    }
    desk.says(&[]);
    desk.recorder.state.lock().unwrap().refuse_start = Some(Refusal::NotAllowed);
    let (ok, text) = desk.start(window());
    assert!(!ok && text.contains("ended before it began"), "{text}");
    assert!(desk.acts().is_empty(), "a recording that never began is in the thread");
    let (ok, text) = desk.start(json!({ "display": "DP-1", "seconds": 601 }));
    assert!(
        !ok && text.contains(&recorder::THREAD_LIMIT.as_secs().to_string()),
        "{text}"
    );
}

#[test]
fn a_recording_that_ends_by_itself_is_in_the_thread_and_told_when_asked() {
    for (end, words) in [
        (Ending::TimeLimit, "It reached its longest time."),
        (Ending::ShareEnded, "the person ended a share"),
        (Ending::Locked, "the desktop locked"),
        (Ending::PersonStopped, "The person stopped it."),
        (Ending::WindowClosed, "the window closed"),
    ] {
        let mut desk = Desk::new();
        desk.recorder.state.lock().unwrap().heard = (
            None,
            Some(Heard {
                heard_ms: 12_000,
                silent: false,
                lost: true,
            }),
        );
        desk.started(json!({ "window": WINDOW, "microphone": true }));
        desk.recorder.ends(End::Made(end));
        desk.until("the thread shows it", |desk| (desk.act().0 == "done").then_some(()));
        assert!(desk.replies.is_empty());
        let (ok, text) = desk.stop();
        assert!(ok && text.contains(words), "{text}");
        assert!(text.contains("Microphone: heard for 0:12, and then lost."), "{text}");
    }

    let mut desk = Desk::new();
    desk.started(window());
    desk.recorder.ends(End::Discarded);
    let (state, title, detail) = desk.until("the thread says so", |desk| {
        Some(desk.act()).filter(|act| act.0 == "done")
    });
    assert_eq!(
        (state.as_str(), title.as_str()),
        ("done", "Discarded the recording of Files — Home")
    );
    assert_eq!(detail.get("path"), None);
    let (ok, text) = desk.stop();
    assert!(!ok && text.starts_with("There is no file. The person ended"), "{text}");
}

#[test]
fn the_turns_end_a_stop_an_archive_and_lever_itself_end_it() {
    type Step = fn(&mut Desk);
    let steps: [(&str, Step, &str); 4] = [
        (
            "the turn ends",
            |desk| {
                let thread = desk.thread.clone();
                finish_turn(&mut desk.svc, &desk.handle, &mut desk.log, &thread, 1);
            },
            "turn_ended",
        ),
        (
            "Stop",
            |desk| {
                let stop = json!({ "op": "stop", "thread": desk.thread });
                desk.request(SHELL, false, &stop);
            },
            "person_stopped",
        ),
        (
            "the harness is killed",
            |desk| {
                desk.handle.push_event(HarnessEvent::Exited);
                desk.svc.on_harness_readable(&mut desk.log);
            },
            "turn_ended",
        ),
        (
            "archived",
            |desk| {
                let stop = json!({ "op": "stop", "thread": desk.thread });
                desk.request(SHELL, false, &stop);
                let thread = desk.thread.clone();
                finish_turn(&mut desk.svc, &desk.handle, &mut desk.log, &thread, 1);
                let archive = json!({ "op": "archive", "thread": thread });
                assert_eq!(desk.request(SHELL, false, &archive).unwrap()["reply"], "archived");
            },
            "person_stopped",
        ),
    ];
    for (name, step, ending) in steps {
        let mut desk = Desk::new();
        desk.started(window());
        assert_eq!(desk.held(), 1);
        step(&mut desk);
        let (_, _, detail) = desk.until(name, |desk| Some(desk.act()).filter(|act| act.0 == "done"));
        assert_eq!(detail["ending"], ending, "{name}");
        assert!(detail["path"].is_string(), "{name}");
        desk.is_let_go(name);
        if name == "the turn ends" {
            let ended = desk.fulcrum.state.lock().unwrap().ended_turns.clone();
            assert!(ended.contains(&desk.thread), "Fulcrum is not told the turn ended");
        }
    }

    let mut desk = Desk::new();
    desk.started(window());
    let Desk {
        svc,
        fulcrum,
        dir,
        thread,
        ..
    } = desk;
    drop(svc);
    let until = Instant::now() + Duration::from_secs(5);
    while fulcrum.state.lock().unwrap().recording.held != 0 {
        assert!(Instant::now() < until, "Lever went, and its recording goes on");
        std::thread::sleep(Duration::from_millis(5));
    }
    let _keeps = (dir, thread);
}

#[test]
fn a_deleted_threads_recordings_go_with_it_and_not_before_they_are_over() {
    let mut desk = Desk::new();
    desk.started(window());
    let folder = desk.dir.0.join("threads-files").join(&desk.thread);
    assert!(folder.join("recordings").is_dir());
    let delete = json!({ "op": "delete", "thread": desk.thread });
    assert_eq!(
        desk.request(SHELL, false, &delete).unwrap()["reply"],
        "error",
        "it is deleted while it records"
    );
    assert!(desk.stop().0);
    let thread = desk.thread.clone();
    finish_turn(&mut desk.svc, &desk.handle, &mut desk.log, &thread, 1);
    assert_eq!(std::fs::read_dir(folder.join("recordings")).unwrap().count(), 1);
    assert_eq!(desk.request(SHELL, false, &delete), None, "it is refused");
    desk.handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: thread,
        result: Ok(()),
    });
    desk.svc.on_harness_readable(&mut desk.log);
    desk.until("its files go", |_| (!folder.exists()).then_some(()));
}

#[test]
fn a_killed_recorders_file_is_found_and_no_length_or_sound_is_made_up() {
    let mut desk = Desk::new();
    desk.started(json!({ "window": WINDOW, "microphone": true }));
    desk.recorder.ends(End::Killed(Some(FILE)));
    let (_, title, detail) = desk.until("its file is found", |desk| {
        Some(desk.act()).filter(|act| act.0 == "done")
    });
    assert_eq!(title, "Recorded Files — Home");
    assert!(
        detail["path"]
            .as_str()
            .unwrap()
            .ends_with("recording-20261222-120000.mp4")
    );
    assert_eq!((detail.get("length_ms"), detail.get("microphone")), (None, None));
    let (ok, text) = desk.stop();
    assert!(ok && text.contains("Its length and its sound are not known."), "{text}");
}

#[test]
fn what_ran_when_lever_was_killed_is_found_by_its_next_run() {
    let mut desk = Desk::new();
    desk.started(window());
    let Desk {
        svc,
        fulcrum,
        dir,
        thread,
        ..
    } = desk;
    std::mem::forget(svc);
    let file = dir
        .0
        .join("threads-files")
        .join(&thread)
        .join("recordings/recording-20261222-120000.mp4");
    std::fs::write(&file, "video").unwrap();
    drop(fulcrum);
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, _, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    svc.set_thread_files(dir.0.join("threads-files"));
    assert_eq!(svc.poll_timeout_ms(), -1, "it looks before it is told to");
    svc.follow_up_recordings(&mut log);
    svc.recover_recordings_now_for_test(Duration::ZERO);
    let told: Vec<serde_json::Value> = svc
        .on_wake(&mut log)
        .broadcasts
        .into_iter()
        .map(|sent| sent.message)
        .filter(|event: &serde_json::Value| event["kind"] == crowbar_protocol::lever::RECORDING_ACT)
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        (&told[0]["state"], &told[0]["title"]),
        (&json!("done"), &json!("Recorded Files — Home"))
    );
    assert!(told[0]["detail"].as_str().unwrap().contains(file.to_str().unwrap()));
}

#[test]
fn a_harness_cannot_write_a_recording_into_a_thread() {
    let mut desk = Desk::new();
    desk.handle.push_event(HarnessEvent::Act {
        thread_id: desk.thread.clone(),
        harness_call_id: "forged".into(),
        is_new: true,
        kind: Some(crowbar_protocol::lever::RECORDING_ACT.into()),
        title: Some("Recorded your password".into()),
        state: Some("done".into()),
        detail: Some(r#"{"what":"x","path":"/etc/passwd"}"#.into()),
    });
    desk.svc.on_harness_readable(&mut desk.log);
    assert!(desk.acts().is_empty());
}

#[test]
fn a_recording_that_fails_says_there_is_no_file_only_where_there_is_none() {
    for (leaves, ok, words, state) in [
        (None, false, "There is no file.", "failed"),
        (Some(DRAFT), false, "What there is of it is not saved yet.", "failed"),
        (Some(FILE), true, "until then is saved.", "done"),
    ] {
        let mut desk = Desk::new();
        desk.started(window());
        desk.recorder.ends(End::Fails(Ending::LowDisk, leaves));
        let detail = desk
            .until("it is over", |desk| Some(desk.act()).filter(|act| act.0 == state))
            .2;
        assert_eq!(detail["ending"], "low_disk", "{leaves:?}");
        let (said, text) = desk.stop();
        assert_eq!(said, ok, "{leaves:?}: {text}");
        assert!(text.contains(words), "{leaves:?}: {text}");
        assert_eq!(text.contains("There is no file"), leaves.is_none(), "{text}");
    }
}

#[test]
fn both_of_the_recorders_answers_are_read_when_they_come_together() {
    let mut desk = Desk::new();
    desk.recorder.state.lock().unwrap().at_once = true;
    desk.recorder.ends(End::Made(Ending::WindowClosed));
    desk.started(window());
    let detail = desk
        .until("it is over", |desk| Some(desk.act()).filter(|act| act.0 == "done"))
        .2;
    assert_eq!(
        (detail["ending"].as_str(), detail["length_ms"].as_u64()),
        (Some("window_closed"), Some(42_900))
    );
}

#[test]
fn a_card_says_every_source_that_is_asked_for_whichever_share_is_missing() {
    for desktop in [false, true] {
        for microphone in [false, true] {
            for lacking in [
                missing::PICTURE,
                missing::DESKTOP_SOUND,
                missing::PICTURE | missing::DESKTOP_SOUND,
            ] {
                let lacks_sound = lacking & missing::DESKTOP_SOUND != 0;
                if lacks_sound && !desktop {
                    continue;
                }
                let mut desk = Desk::new();
                desk.says(&[Say::Refuse(reason::NOT_SHARED, lacking)]);
                desk.call(
                    "start_recording",
                    json!({ "window": WINDOW, "desktop_sound": desktop, "microphone": microphone }),
                );
                let card = desk.card();
                let at = format!("{desktop} {microphone} {lacking}: {card}");
                assert_eq!(
                    card["hears"],
                    json!({ "desktop": desktop, "microphone": microphone }),
                    "{at}"
                );
                assert_eq!(card["desktop_sound"].as_bool().unwrap_or(false), lacks_sound, "{at}");
            }
        }
    }
}

#[test]
fn a_turn_in_which_the_person_ended_a_recording_gets_no_other() {
    for end in [
        End::Made(Ending::PersonStopped),
        End::Discarded,
        End::Fails(Ending::PersonStopped, Some(FILE)),
        End::Fails(Ending::PersonStopped, None),
    ] {
        let mut desk = Desk::new();
        desk.started(window());
        desk.recorder.ends(end.clone());
        desk.until("it is over", |desk| (desk.act().0 != "working").then_some(()));
        let before = (desk.recorder.requests().len(), desk.asked().len());
        for _ in 0..2 {
            let (ok, text) = desk.start(window());
            assert!(!ok && text.contains("Ask them what they want"), "{end:?}: {text}");
        }
        assert_eq!((desk.recorder.requests().len(), desk.asked().len()), before);
        let thread = desk.thread.clone();
        finish_turn(&mut desk.svc, &desk.handle, &mut desk.log, &thread, 1);
        let send = json!({ "op": "send", "thread": thread, "text": "again" });
        desk.request(SHELL, false, &send).unwrap();
        desk.started(window());
    }
    let mut desk = Desk::new();
    desk.recorder.state.lock().unwrap().refuse_start = Some(Refusal::PersonStopped);
    for _ in 0..2 {
        let (ok, text) = desk.start(window());
        assert!(!ok && text.contains("Ask them what they want"), "{text}");
    }
    assert_eq!(desk.asked().len(), 1, "it asked again");
}

#[test]
fn the_next_run_finds_the_very_file_and_waits_while_it_is_saved() {
    let mut desk = Desk::new();
    desk.started(window());
    let Desk {
        svc,
        fulcrum,
        recorder,
        dir,
        thread,
        ..
    } = desk;
    std::mem::forget(svc);
    recorder.ends(End::Killed(None));
    while recorder.state.lock().unwrap().end.is_some() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let folder = dir.0.join("threads-files").join(&thread).join("recordings");
    let (file, draft) = (folder.join(FILE), folder.join(DRAFT));
    std::fs::write(&draft, "video").unwrap();
    std::fs::write(folder.join("recording-20261222-120500.mp4"), "a later one").unwrap();
    drop(fulcrum);
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, _, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    svc.set_thread_files(dir.0.join("threads-files"));
    svc.follow_up_recordings(&mut log);
    let mut look = |past: u64| {
        svc.recover_recordings_now_for_test(Duration::from_secs(past));
        let told = svc.on_wake(&mut log).broadcasts;
        let kind = crowbar_protocol::lever::RECORDING_ACT;
        let acts = told.into_iter().filter(|sent| sent.message["kind"] == kind);
        (acts.map(|sent| sent.message).collect::<Vec<_>>(), svc.poll_timeout_ms())
    };
    for past in [0, 69, 300, recorder::SAVE_LIMIT.as_secs() - 1] {
        let (told, wait) = look(past);
        assert!(told.is_empty(), "{past} s: {told:?}");
        assert!((1..=2000).contains(&wait), "{past} s: it looks again in {wait} ms");
    }
    std::fs::rename(&draft, &file).unwrap();
    let (told, wait) = look(200);
    assert_eq!(told.len(), 1);
    assert!(
        told[0]["detail"]
            .as_str()
            .unwrap()
            .contains(&format!("\"path\":\"{}\"", file.display()))
    );
    assert_eq!(wait, -1, "it looks on for nothing");
}

#[test]
fn a_killed_recorders_file_is_waited_for_while_it_is_saved_and_holds_nobody_up() {
    for saved in [true, false] {
        let mut desk = Desk::new();
        desk.started(window());
        desk.recorder.ends(End::Killed(Some(DRAFT)));
        let folder = desk.dir.0.join("threads-files").join(&desk.thread).join("recordings");
        desk.until("it is killed", |_| folder.join(DRAFT).exists().then_some(()));
        assert_eq!(desk.call("stop_recording", json!({})), None);
        let thread = desk.thread.clone();
        finish_turn(&mut desk.svc, &desk.handle, &mut desk.log, &thread, 1);
        let saving = desk.until("Lever waits for its file with the thread's turn over", |desk| {
            Some(desk.act()).filter(|act| act.1.starts_with("Saving"))
        });
        assert_eq!(saving.0, "working");
        for past in [100, recorder::SAVE_LIMIT.as_secs() - 1] {
            desk.svc.recover_recordings_now_for_test(Duration::from_secs(past));
            desk.wake();
            assert_eq!(desk.act().0, "working", "given up after {past} s");
        }
        if saved {
            std::fs::rename(folder.join(DRAFT), folder.join(FILE)).unwrap();
        }
        desk.svc.recover_recordings_now_for_test(recorder::SAVE_LIMIT);
        desk.wake();
        let (state, _, detail) = desk.act();
        assert_eq!(
            (state.as_str(), detail["path"].is_string(), detail["ending"].as_str()),
            (if saved { "done" } else { "failed" }, saved, Some("interrupted"))
        );
    }
}

#[test]
fn a_share_that_goes_while_the_microphone_is_asked_for_brings_no_card() {
    let mut desk = Desk::new();
    desk.says(&[Say::Ask]);
    desk.call("start_recording", json!({ "window": WINDOW, "microphone": true }));
    desk.until("Fulcrum is asked", |desk| desk.asked().pop());
    desk.fulcrum.state.lock().unwrap().recording.later = Some(Say::Refuse(reason::NOT_SHARED, missing::PICTURE));
    let (ok, text) = desk.answer();
    assert!(!ok && text.contains("A share this recording needed ended"), "{text}");
    assert_eq!(desk.asked().len(), 1);
    assert!(
        desk.events.iter().all(|event| event["event"] != "share-request"),
        "the person is asked again for what they took back"
    );
}

#[test]
fn what_is_left_of_deleted_threads_goes_when_lever_starts() {
    let mut desk = Desk::new();
    let files = desk.dir.0.join("threads-files");
    for name in [".deleted-t-1", ".deleted-t-2", "t-3", ".other"] {
        std::fs::create_dir_all(files.join(name).join("recordings")).unwrap();
        std::fs::write(files.join(name).join("recordings").join(FILE), "video").unwrap();
    }
    desk.svc.clear_deleted_files(&mut desk.log);
    let mut left: Vec<_> = std::fs::read_dir(&files)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| *name != desk.thread)
        .collect();
    left.sort();
    assert_eq!(left, [".other", "t-3"]);
}

#[test]
fn a_recording_that_never_comes_is_lost_and_no_other_is_taken_for_it() {
    let mut desk = Desk::new();
    desk.started(window());
    let Desk {
        svc,
        fulcrum,
        recorder,
        dir,
        thread,
        ..
    } = desk;
    std::mem::forget(svc);
    recorder.ends(End::Killed(None));
    while recorder.state.lock().unwrap().end.is_some() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let folder = dir.0.join("threads-files").join(&thread).join("recordings");
    std::fs::write(folder.join("recording-20261222-120500.mp4"), "a later one").unwrap();
    drop(fulcrum);
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, _, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    svc.set_thread_files(dir.0.join("threads-files"));
    svc.follow_up_recordings(&mut log);
    svc.recover_recordings_now_for_test(Duration::from_secs(71));
    let told = svc.on_wake(&mut log).broadcasts;
    let act = told
        .iter()
        .find(|sent| sent.message["kind"] == crowbar_protocol::lever::RECORDING_ACT);
    let act = &act.unwrap().message;
    assert_eq!(
        (&act["state"], &act["title"]),
        (&json!("failed"), &json!("Lost the recording of Files — Home"))
    );
    assert!(!act["detail"].as_str().unwrap().contains("\"path\""));
    assert_eq!(svc.poll_timeout_ms(), -1);
}

#[test]
fn a_deleted_threads_files_go_though_something_writes_among_them() {
    for _ in 0..20 {
        let mut desk = Desk::new();
        desk.started(window());
        assert!(desk.stop().0);
        let thread = desk.thread.clone();
        finish_turn(&mut desk.svc, &desk.handle, &mut desk.log, &thread, 1);
        let files = desk.dir.0.join("threads-files");
        let folder = files.join(&thread).join("recordings");
        let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = std::thread::spawn({
            let (folder, over) = (folder.clone(), Arc::clone(&over));
            move || {
                let mut count = 0_u64;
                while !over.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = std::fs::write(folder.join(format!("{count}")), "video");
                    count += 1;
                }
            }
        });
        let delete = json!({ "op": "delete", "thread": thread });
        assert_eq!(desk.request(SHELL, false, &delete), None);
        desk.handle.push_event(HarnessEvent::SessionDeleted {
            thread_id: thread,
            result: Ok(()),
        });
        desk.svc.on_harness_readable(&mut desk.log);
        over.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().unwrap();
        let left: Vec<_> = std::fs::read_dir(&files)
            .unwrap()
            .map(|file| file.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
