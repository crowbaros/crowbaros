use crate::password::{self, Password};
use crate::root_helper::program_in_place;
use crate::sys;
use crowbar_ipc::frames::{FramedStream, VERSION_1};
use crowbar_ipc::identity_check::{ACCOUNT, Action, CheckReply, CheckRequest, MOST_WAITING, Offered, Request, SOCKET};
use crowbar_ipc::line;
use serde::{Deserialize, Serialize};
use std::fs::Metadata;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

const HANDSHAKE_WAIT: Duration = Duration::from_secs(5);
const REQUEST_WAIT: Duration = Duration::from_secs(2);
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
const MAX_COMPOSITOR_MESSAGE: usize = 4096;
const FOREVER: i32 = -1;
const OUT_OF_PLACE: &str = "the compositor's reply is out of place";

type FindProgram = Box<dyn Fn(Action) -> Result<Metadata, String> + Send>;

struct Asker {
    pid: u32,
    process: OwnedFd,
    program: (u64, u64),
}

impl Asker {
    fn running(pid: u32, installed: &Metadata) -> Result<Self, String> {
        let asker = Self {
            pid,
            process: sys::process(pid).map_err(|error| error.to_string())?,
            program: (installed.dev(), installed.ino()),
        };
        asker.still_runs(installed)?;
        Ok(asker)
    }

    fn still_runs(&self, installed: &Metadata) -> Result<(), String> {
        if (installed.dev(), installed.ino()) != self.program {
            return Err("root has put another program in its place".into());
        }
        let ended = || "the program that asked has ended".to_string();
        let running = std::fs::metadata(format!("/proc/{}/exe", self.pid)).map_err(|_| ended())?;
        if (running.dev(), running.ino()) != self.program {
            return Err("another program asked".into());
        }
        match sys::first_ready(&[self.process.as_fd()], 0) {
            Ok(None) => Ok(()),
            _ => Err(ended()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pause {
    until: Instant,
    length: Duration,
}

impl Pause {
    fn after(before: Option<Self>, now: Instant) -> Self {
        let length = match before {
            Some(last) if now < last.until + LONGEST_PAUSE => (last.length * 2).min(LONGEST_PAUSE),
            _ => FIRST_PAUSE,
        };
        Self {
            until: now + length,
            length,
        }
    }
}

struct Checks {
    compositor: PathBuf,
    in_place: FindProgram,
    stored_hash: Box<dyn Fn() -> Option<Vec<u8>> + Send>,
    wrong: Box<dyn Fn() + Send>,
    pause: Option<Pause>,
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ToCompositor<'a> {
    Check {
        app: &'a str,
        sentence: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        says: Option<&'a str>,
    },
    CheckAgain,
    CheckPassed,
}

#[derive(Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
enum FromCompositor {
    Password { password: String },
    Cancelled,
    Ok,
    Error { message: String },
}

struct Card {
    stream: FramedStream,
    was_refused: bool,
}

impl Card {
    fn open(compositor: &Path, action: Action, says: Option<&str>) -> Result<Self, String> {
        let deadline = Instant::now() + HANDSHAKE_WAIT;
        let mut card = FramedStream::connect_before(compositor, MAX_COMPOSITOR_MESSAGE, deadline)
            .map(|stream| Self {
                stream,
                was_refused: false,
            })
            .map_err(|error| error.to_string())?;
        card.stream
            .handshake_before(VERSION_1, deadline)
            .map_err(|error| error.to_string())?;
        card.tell(&ToCompositor::Check {
            app: action.app(),
            sentence: action.sentence(),
            says,
        })?;
        Ok(card)
    }

    fn tell(&mut self, message: &ToCompositor<'_>) -> Result<(), String> {
        self.stream
            .write_frame_before(message, Instant::now() + HANDSHAKE_WAIT)
            .map_err(|error| error.to_string())
    }

    fn hear(&mut self) -> Result<FromCompositor, String> {
        let message = self
            .stream
            .read_secret_frame_before(MAX_COMPOSITOR_MESSAGE, Instant::now() + HANDSHAKE_WAIT)
            .map_err(|error| error.to_string())?;
        match serde_json::from_slice(message.as_bytes()) {
            Ok(FromCompositor::Error { message }) => {
                self.was_refused = true;
                Err(message)
            }
            reply => reply.map_err(|_| "the compositor's reply cannot be read".into()),
        }
    }
}

impl Checks {
    fn check(&mut self, request: &CheckRequest, service: &UnixStream) -> Result<CheckReply, String> {
        if self.pause.is_some_and(|pause| Instant::now() < pause.until) {
            return Err("one ended without the password a moment ago".into());
        }
        let asker = Asker::running(request.pid, &(self.in_place)(request.action)?)?;
        let mut card = Card::open(&self.compositor, request.action, request.says.as_deref())?;
        let answer = self.ask_the_person(request.action, &asker, service, &mut card);
        if answer == Ok(CheckReply::Passed) {
            self.pause = None;
        } else if !card.was_refused {
            self.pause = Some(Pause::after(self.pause, Instant::now()));
        }
        answer
    }

    fn ask_the_person(
        &self,
        action: Action,
        asker: &Asker,
        service: &UnixStream,
        card: &mut Card,
    ) -> Result<CheckReply, String> {
        loop {
            match sys::first_ready(&[asker.process.as_fd(), service.as_fd(), card.stream.as_fd()], FOREVER)
                .map_err(|error| error.to_string())?
            {
                Some(0) => return Err("the program that asked has ended".into()),
                Some(1) => return Err("the identity service hung up".into()),
                _ => {}
            }
            let password = match card.hear()? {
                FromCompositor::Password { password } => Password::from(password),
                FromCompositor::Cancelled => return Ok(CheckReply::Cancelled),
                _ => return Err(OUT_OF_PLACE.into()),
            };
            let matches = password::matches(&password, (self.stored_hash)().as_deref(), &self.wrong);
            asker.still_runs(&(self.in_place)(action)?)?;
            if !matches {
                card.tell(&ToCompositor::CheckAgain)?;
                continue;
            }
            card.tell(&ToCompositor::CheckPassed)?;
            return match card.hear()? {
                FromCompositor::Ok => Ok(CheckReply::Passed),
                FromCompositor::Cancelled => Ok(CheckReply::Cancelled),
                _ => Err(OUT_OF_PLACE.into()),
            };
        }
    }

    fn answer(&mut self, waiting: Waiting) {
        let Waiting {
            mut service,
            request,
            place,
        } = waiting;
        let action = request.action.id();
        let reply = match self.check(&request, &service) {
            Ok(reply) => {
                println!("IDENTITY action={action} answer={reply:?}");
                reply
            }
            Err(error) => refused(action, &error),
        };
        drop(place);
        let _ = line::write_json_line(&mut service, &reply);
    }
}

struct Waiting {
    service: UnixStream,
    request: CheckRequest,
    place: Arc<()>,
}

struct Door {
    listener: UnixListener,
    identity_uid: u32,
    in_place: FindProgram,
    checks: Sender<Waiting>,
    places: Arc<()>,
}

impl Door {
    fn serve_one(&self) {
        let Ok((mut service, _)) = self.listener.accept() else {
            return;
        };
        let _ = service.set_read_timeout(Some(REQUEST_WAIT));
        let _ = service.set_write_timeout(Some(REQUEST_WAIT));
        let refusal = match self.request(&mut service) {
            Ok(Request::Offered) => {
                let is_there = |action: &Action| (self.in_place)(*action).is_ok();
                let actions = Action::ALL.into_iter().filter(is_there).collect();
                let _ = line::write_json_line(&mut service, &Offered { actions });
                return;
            }
            Ok(Request::Check(request)) if Arc::strong_count(&self.places) > MOST_WAITING => {
                refused(request.action.id(), "too many wait")
            }
            Ok(Request::Check(request)) => {
                let place = Arc::clone(&self.places);
                let _ = self.checks.send(Waiting {
                    service,
                    request,
                    place,
                });
                return;
            }
            Err(error) => refused("none", &error),
        };
        let _ = line::write_json_line(&mut service, &refusal);
    }

    fn request(&self, service: &mut UnixStream) -> Result<Request, String> {
        if sys::peer_uid(service).map_err(|error| error.to_string())? != self.identity_uid {
            return Err("only the identity service may ask".into());
        }
        let request = line::read_request_line(service, line::MAX_REQUEST)?;
        serde_json::from_slice(&request).map_err(|error| error.to_string())
    }
}

fn refused(action: &str, why: &str) -> CheckReply {
    println!("IDENTITY action={action} answer=Refused: {why}");
    CheckReply::Refused
}

fn in_place(action: Action) -> Result<Metadata, String> {
    program_in_place(action.system_files(), action.program())
}

pub(crate) fn start(compositor: &Path) -> Result<(), String> {
    let identity = sys::require(sys::account_by_name(ACCOUNT), ACCOUNT)?;
    let listener = sys::listen_as(Path::new(SOCKET), 0, identity.gid).map_err(|error| error.to_string())?;
    let mut checks = Checks {
        compositor: compositor.to_path_buf(),
        in_place: Box::new(in_place),
        stored_hash: Box::new(password::stored_hash),
        wrong: Box::new(password::pause),
        pause: None,
    };
    let (sender, waiting) = channel();
    let door = Door {
        listener,
        identity_uid: identity.uid,
        in_place: Box::new(in_place),
        checks: sender,
        places: Arc::default(),
    };
    std::thread::Builder::new()
        .name("identity-check".into())
        .spawn(move || waiting.into_iter().for_each(|check| checks.answer(check)))
        .map_err(|error| error.to_string())?;
    std::thread::Builder::new()
        .name("identity".into())
        .spawn(move || {
            loop {
                door.serve_one();
            }
        })
        .map(drop)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypt;
    use proptest::prelude::*;
    use serde_json::{Value, json};
    use std::collections::BTreeSet;
    use std::io::{Read, Write};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::Receiver;
    use std::thread::JoinHandle;

    const PASSWORD: &str = "correct \"horse\"";

    macro_rules! contract {
        ($message:literal) => {
            (
                concat!($message, ".json"),
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../compositor/tests/fixtures/unlock-authority/",
                    $message,
                    ".json"
                )),
            )
        };
    }

    fn read_frame(stream: &mut UnixStream) -> Option<Value> {
        let mut length = [0u8; 4];
        stream.read_exact(&mut length).ok()?;
        let mut message = vec![0u8; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut message).ok()?;
        serde_json::from_slice(&message).ok()
    }

    fn write_frame(stream: &mut UnixStream, message: &str) {
        stream
            .write_all(&u32::try_from(message.len()).unwrap().to_be_bytes())
            .unwrap();
        stream.write_all(message.as_bytes()).unwrap();
    }

    struct Rig {
        dir: tempfile::TempDir,
        checks: Checks,
        pauses: Arc<AtomicUsize>,
        child: Child,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn program(pid: u32) -> Metadata {
        std::fs::metadata(format!("/proc/{pid}/exe")).unwrap()
    }

    impl Rig {
        fn new() -> Self {
            Self::asked_by(&["cat"])
        }

        fn asked_by(command: &[&str]) -> Self {
            let dir = tempfile::TempDir::new().unwrap();
            let child = Command::new(command[0])
                .args(&command[1..])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            while program(child.id()).ino() == program(std::process::id()).ino() {
                std::thread::yield_now();
            }
            let installed = program(child.id());
            let pauses = Arc::new(AtomicUsize::new(0));
            let paused = pauses.clone();
            let stored = crypt::hash(PASSWORD.as_bytes());
            let checks = Checks {
                compositor: dir.path().join("compositor"),
                in_place: Box::new(move |_| Ok(installed.clone())),
                stored_hash: Box::new(move || stored.clone()),
                wrong: Box::new(move || {
                    paused.fetch_add(1, Ordering::Relaxed);
                }),
                pause: None,
            };
            Self {
                dir,
                checks,
                pauses,
                child,
            }
        }

        fn request(&self) -> CheckRequest {
            let (_, request) = contract!("check.request");
            let request: Value = serde_json::from_str(request).unwrap();
            assert_eq!(request["app"], Action::OnePasswordUnlock.app());
            assert_eq!(request["sentence"], Action::OnePasswordUnlock.sentence());
            CheckRequest {
                action: Action::OnePasswordUnlock,
                pid: self.child.id(),
                says: Some(request["says"].as_str().unwrap().into()),
            }
        }

        fn compositor(&self, replies: Vec<String>) -> JoinHandle<Vec<Value>> {
            let path = self.dir.path().join("compositor");
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(path).unwrap();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                assert_eq!(read_frame(&mut stream), Some(json!({"version": 1})));
                write_frame(&mut stream, r#"{"version":1}"#);
                let mut heard = Vec::new();
                let mut replies = replies.into_iter();
                while let Some(request) = read_frame(&mut stream) {
                    heard.push(request);
                    if let Some(reply) = replies.next() {
                        write_frame(&mut stream, &reply);
                    }
                }
                heard
            })
        }

        fn while_the_password_is_compared(&mut self, act: impl Fn(u32, &ChildStdin) + Send + 'static) {
            let (pid, input) = (self.child.id(), self.child.stdin.take().unwrap());
            self.checks.stored_hash = Box::new(move || {
                act(pid, &input);
                crypt::hash(PASSWORD.as_bytes())
            });
        }

        fn no_card_comes(&mut self) {
            let path = self.dir.path().join("compositor");
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(path).unwrap();
            listener.set_nonblocking(true).unwrap();
            let refused = self.ask().unwrap_err();
            assert!(refused.contains("ended without the password"), "{refused}");
            assert!(listener.accept().is_err(), "the compositor was asked");
        }

        fn ask(&mut self) -> Result<CheckReply, String> {
            let (_service, asker) = UnixStream::pair().unwrap();
            self.checks.check(&self.request(), &asker)
        }
    }

    fn typed(password: &str) -> String {
        json!({"reply": "password", "password": password}).to_string()
    }

    fn passed() -> String {
        json!({"reply": "ok"}).to_string()
    }

    #[test]
    fn the_helper_sends_and_reads_the_checks_messages_of_fulcrums_contract() {
        let mut rig = Rig::new();
        let files = [
            contract!("check.request"),
            contract!("check.password.reply"),
            contract!("check-passed.request"),
            contract!("check-passed.reply"),
            contract!("check-again.request"),
            contract!("check.cancelled.reply"),
        ];
        let of = |name: &str| files.iter().find(|(file, _)| *file == name).unwrap().1.to_string();
        let value = |name: &str| serde_json::from_str::<Value>(&of(name)).unwrap();

        let fulcrum = rig.compositor(vec![of("check.password.reply.json"), of("check-passed.reply.json")]);
        assert_eq!(rig.ask(), Ok(CheckReply::Passed));
        assert_eq!(
            fulcrum.join().unwrap(),
            [value("check.request.json"), value("check-passed.request.json")]
        );

        let fulcrum = rig.compositor(vec![typed("wrong"), of("check.cancelled.reply.json")]);
        assert_eq!(rig.ask(), Ok(CheckReply::Cancelled));
        assert_eq!(
            fulcrum.join().unwrap(),
            [value("check.request.json"), value("check-again.request.json")]
        );

        let held: BTreeSet<String> = std::fs::read_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/unlock-authority/"
        ))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| file.starts_with("check"))
        .collect();
        assert_eq!(held, files.iter().map(|(file, _)| (*file).to_string()).collect());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]
        #[test]
        fn a_check_passes_on_the_persons_password_alone_and_each_wrong_one_costs_a_pause(
            tried in proptest::collection::vec("[a-z\"\\\\ ]{0,12}", 0..4),
            gives_it in any::<bool>(),
        ) {
            let mut rig = Rig::new();
            let mut replies: Vec<String> = tried.iter().map(|password| typed(password)).collect();
            replies.extend(if gives_it {
                vec![typed(PASSWORD), passed()]
            } else {
                vec![r#"{"reply":"cancelled"}"#.into()]
            });
            let fulcrum = rig.compositor(replies);
            let answer = rig.ask();
            prop_assert_eq!(answer, Ok(if gives_it { CheckReply::Passed } else { CheckReply::Cancelled }));
            prop_assert_eq!(rig.pauses.load(Ordering::Relaxed), tried.len());
            let heard = fulcrum.join().unwrap();
            let again = heard.iter().filter(|message| message["op"] == "check_again").count();
            prop_assert_eq!(again, tried.len());
            prop_assert!(heard.iter().all(|message| message["op"] != "unlock"));
        }
    }

    #[test]
    fn a_check_the_compositor_refuses_or_leaves_does_not_pass() {
        let locked = r#"{"reply":"error","message":"the desktop is locked"}"#.to_string();
        for replies in [
            vec![locked.clone()],
            vec![typed(PASSWORD), locked.clone()],
            vec![passed()],
            vec![typed(PASSWORD), typed(PASSWORD)],
            vec!["[]".into()],
        ] {
            let mut rig = Rig::new();
            let fulcrum = rig.compositor(replies.clone());
            assert!(rig.ask().is_err(), "{replies:?}");
            fulcrum.join().unwrap();
        }
        let mut refused = Rig::new();
        for _ in 0..2 {
            let fulcrum = refused.compositor(vec![locked.clone()]);
            assert_eq!(refused.ask().unwrap_err(), "the desktop is locked");
            fulcrum.join().unwrap();
        }
        let mut away = Rig::new();
        assert!(away.ask().is_err());
    }

    #[test]
    fn a_check_that_is_cancelled_refuses_every_other_for_a_while_and_one_that_passes_none() {
        let cancelled = r#"{"reply":"cancelled"}"#;
        let mut rig = Rig::new();
        for replies in [
            vec![cancelled.into()],
            vec![typed("wrong"), cancelled.into()],
            vec![typed(PASSWORD), cancelled.into()],
        ] {
            rig.checks.pause = None;
            let fulcrum = rig.compositor(replies);
            assert_eq!(rig.ask(), Ok(CheckReply::Cancelled));
            fulcrum.join().unwrap();
            rig.no_card_comes();
        }
        rig.checks.pause = Some(Pause {
            until: Instant::now(),
            length: LONGEST_PAUSE,
        });
        for _ in 0..2 {
            let fulcrum = rig.compositor(vec![typed(PASSWORD), passed()]);
            assert_eq!(rig.ask(), Ok(CheckReply::Passed));
            fulcrum.join().unwrap();
        }
        assert_eq!(rig.checks.pause, None);
    }

    proptest! {
        #[test]
        fn checks_that_keep_ending_without_the_password_come_a_minute_apart_and_no_more(
            seconds_after_each_pause in proptest::collection::vec(0_u64..100, 1..20),
        ) {
            let mut now = Instant::now();
            let mut pause = Pause::after(None, now);
            prop_assert_eq!(pause.length, FIRST_PAUSE);
            for seconds in seconds_after_each_pause {
                let quiet = Duration::from_secs(seconds);
                let last = pause;
                now = last.until + quiet;
                pause = Pause::after(Some(last), now);
                prop_assert_eq!(pause.until, now + pause.length);
                let expected = if quiet < LONGEST_PAUSE {
                    LONGEST_PAUSE.min(last.length * 2)
                } else {
                    FIRST_PAUSE
                };
                prop_assert_eq!(pause.length, expected);
            }
        }
    }

    #[test]
    fn a_program_that_ends_or_becomes_another_while_the_password_is_compared_gets_no_yes() {
        for typed_password in [PASSWORD, "wrong"] {
            let mut ends = Rig::new();
            ends.while_the_password_is_compared(|pid, _| {
                assert!(Command::new("kill").arg(pid.to_string()).status().unwrap().success());
                while std::fs::metadata(format!("/proc/{pid}/exe")).is_ok() {
                    std::thread::yield_now();
                }
            });
            let mut becomes_another = Rig::asked_by(&["sh", "-c", "read -r line; exec cat"]);
            becomes_another.while_the_password_is_compared(|pid, mut input| {
                let before = program(pid).ino();
                input.write_all(b"\n").unwrap();
                while program(pid).ino() == before {
                    std::thread::yield_now();
                }
            });
            for (mut rig, expected) in [
                (ends, "the program that asked has ended"),
                (becomes_another, "another program asked"),
            ] {
                let fulcrum = rig.compositor(vec![typed(typed_password), passed()]);
                assert_eq!(rig.ask().unwrap_err(), expected);
                assert_eq!(fulcrum.join().unwrap().len(), 1, "the card was told how it went");
            }
        }
    }

    #[test]
    fn an_app_that_root_takes_away_or_changes_while_the_password_is_compared_gets_no_yes() {
        for (after, expected) in [
            (
                Err("root has put none of its files in place"),
                "root has put none of its files in place",
            ),
            (Err("root is changing its files"), "root is changing its files"),
            (Ok(std::process::id()), "root has put another program in its place"),
        ] {
            let mut rig = Rig::new();
            let pid = rig.child.id();
            let is_compared = Arc::new(AtomicBool::new(false));
            let compared = is_compared.clone();
            rig.while_the_password_is_compared(move |_, _| compared.store(true, Ordering::Relaxed));
            rig.checks.in_place = Box::new(move |_| match after {
                Err(why) if is_compared.load(Ordering::Relaxed) => Err(why.into()),
                Ok(new) if is_compared.load(Ordering::Relaxed) => Ok(program(new)),
                _ => Ok(program(pid)),
            });
            let fulcrum = rig.compositor(vec![typed(PASSWORD), passed()]);
            assert_eq!(rig.ask().unwrap_err(), expected);
            assert_eq!(fulcrum.join().unwrap().len(), 1, "the card was told how it went");
            rig.no_card_comes();
        }
    }

    #[test]
    fn the_card_goes_when_the_program_ends_or_the_identity_service_hangs_up() {
        for ends in [true, false] {
            let mut rig = Rig::new();
            let fulcrum = rig.compositor(Vec::new());
            let request = rig.request();
            let (service, asker) = UnixStream::pair().unwrap();
            let pid = rig.child.id();
            let leaves = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                if ends {
                    let killed = Command::new("kill").arg(pid.to_string()).status().unwrap();
                    assert!(killed.success());
                    return Some(service);
                }
                None
            });
            let error = rig.checks.check(&request, &asker).unwrap_err();
            assert!(error.contains(if ends { "has ended" } else { "hung up" }), "{error}");
            assert_eq!(fulcrum.join().unwrap().len(), 1);
            leaves.join().unwrap();
            rig.no_card_comes();
        }
    }

    struct AtTheDoor {
        door: Door,
        path: PathBuf,
        waiting: Receiver<Waiting>,
    }

    impl AtTheDoor {
        fn of(rig: &Rig, identity_uid: u32) -> Self {
            let path = rig.dir.path().join("identity");
            let (checks, waiting) = channel();
            let door = Door {
                listener: UnixListener::bind(&path).unwrap(),
                identity_uid,
                in_place: Box::new(|action| match action {
                    Action::OnePasswordCommandLine => Err("it is not there".into()),
                    _ => Ok(program(std::process::id())),
                }),
                checks,
                places: Arc::default(),
            };
            Self { door, path, waiting }
        }

        fn send(&self, request: &Request) -> JoinHandle<Option<Value>> {
            let mut stream = UnixStream::connect(&self.path).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let sent = line::write_json_line(&mut stream, request);
            let service = std::thread::spawn(move || {
                sent.ok()?;
                let mut reply = String::new();
                stream.read_to_string(&mut reply).ok()?;
                serde_json::from_str(&reply).ok()
            });
            self.door.serve_one();
            service
        }
    }

    #[test]
    fn over_the_socket_the_identity_service_is_answered() {
        let mut rig = Rig::new();
        let fulcrum = rig.compositor(vec![typed(PASSWORD), passed()]);
        let there = AtTheDoor::of(&rig, sys::uid());
        let answered = there.send(&Request::Check(rig.request()));
        rig.checks.answer(there.waiting.try_recv().unwrap());
        assert_eq!(answered.join().unwrap(), Some(json!({ "answer": "passed" })));
        fulcrum.join().unwrap();
    }

    #[test]
    fn over_the_socket_no_other_account_has_the_person_asked() {
        let rig = Rig::new();
        let there = AtTheDoor::of(&rig, sys::uid() + 1);
        for request in [Request::Check(rig.request()), Request::Offered] {
            let answered = there.send(&request);
            assert!(there.waiting.try_recv().is_err(), "a check of another account waits");
            if let Some(reply) = answered.join().unwrap() {
                assert_eq!(reply, json!({ "answer": "refused" }));
            }
        }
    }

    #[test]
    fn what_is_offered_is_told_while_as_many_checks_wait_as_may_and_one_more_is_refused() {
        let rig = Rig::new();
        let there = AtTheDoor::of(&rig, sys::uid());
        let check = Request::Check(rig.request());
        let waiting: Vec<_> = (0..MOST_WAITING).map(|_| there.send(&check)).collect();
        let refused = there.send(&check).join().unwrap();
        assert_eq!(refused, Some(json!({ "answer": "refused" })));
        let offered = there.send(&Request::Offered).join().unwrap();
        let there_now = [Action::OnePasswordUnlock.id(), Action::OnePasswordSshAgent.id()];
        assert_eq!(offered, Some(json!({ "actions": there_now })));
        assert!(waiting.iter().all(|check| !check.is_finished()));
    }

    #[test]
    fn the_check_the_person_is_asked_about_is_one_of_those_that_wait() {
        let rig = Rig::new();
        let there = AtTheDoor::of(&rig, sys::uid());
        let check = Request::Check(rig.request());
        let first = there.send(&check);
        let asked_about = there.waiting.try_recv().unwrap();
        let others: Vec<_> = (1..MOST_WAITING).map(|_| there.send(&check)).collect();
        let refused = Some(json!({ "answer": "refused" }));
        assert_eq!(there.send(&check).join().unwrap(), refused);
        drop(asked_about);
        assert_eq!(first.join().unwrap(), None);
        let next = there.send(&check);
        assert!(others.iter().chain([&next]).all(|check| !check.is_finished()));
    }

    #[test]
    fn a_program_that_root_has_not_in_place_brings_no_card() {
        let mut rig = Rig::new();
        rig.checks.in_place = Box::new(|_| Err("root has put none of its files in place".into()));
        let compositor = UnixListener::bind(rig.dir.path().join("compositor")).unwrap();
        compositor.set_nonblocking(true).unwrap();
        assert_eq!(rig.ask().unwrap_err(), "root has put none of its files in place");
        assert!(compositor.accept().is_err(), "the compositor was asked");
        assert_eq!(rig.checks.pause, None);
    }

    #[test]
    fn only_a_process_that_runs_the_installed_program_is_heard() {
        let mut rig = Rig::new();
        let pid = rig.child.id();
        let (its_own, another) = (program(pid), program(std::process::id()));
        let asker = |installed| Asker::running(pid, installed).map(drop);
        assert_eq!(asker(&its_own), Ok(()));
        assert_eq!(asker(&another), Err("another program asked".into()));
        rig.child.kill().unwrap();
        rig.child.wait().unwrap();
        assert!(asker(&its_own).is_err());
    }
}
