use crate::password::{self, Password};
use crate::sys;
use crowbar_ipc::frames::{FramedStream, VERSION_1};
use crowbar_ipc::identity_check::{ACCOUNT, Action, CheckReply, CheckRequest, SOCKET, installed_program};
use crowbar_ipc::line;
use serde::{Deserialize, Serialize};
use std::fs::Metadata;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HANDSHAKE_WAIT: Duration = Duration::from_secs(5);
const REQUEST_WAIT: Duration = Duration::from_secs(2);
const REFUSED_AFTER_A_CANCEL: Duration = Duration::from_secs(5);
const MAX_COMPOSITOR_MESSAGE: usize = 4096;
const FOREVER: i32 = -1;

type FindProcess = Box<dyn Fn(u32, Action) -> Result<OwnedFd, String> + Send>;

struct Checks {
    compositor: PathBuf,
    process: FindProcess,
    stored_hash: Box<dyn Fn() -> Option<Vec<u8>> + Send>,
    pause: Box<dyn Fn() + Send>,
    cancelled: Option<Instant>,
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

struct Card(FramedStream);

impl Card {
    fn open(compositor: &Path, action: Action, says: Option<&str>) -> Result<Self, String> {
        let deadline = Instant::now() + HANDSHAKE_WAIT;
        let mut card = FramedStream::connect_before(compositor, MAX_COMPOSITOR_MESSAGE, deadline)
            .map(Card)
            .map_err(|error| error.to_string())?;
        card.0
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
        self.0
            .write_frame_before(message, Instant::now() + HANDSHAKE_WAIT)
            .map_err(|error| error.to_string())
    }

    fn hear(&mut self) -> Result<FromCompositor, String> {
        let message = self
            .0
            .read_secret_frame_before(MAX_COMPOSITOR_MESSAGE, Instant::now() + HANDSHAKE_WAIT)
            .map_err(|error| error.to_string())?;
        serde_json::from_slice(message.as_bytes()).map_err(|_| "the compositor's reply cannot be read".into())
    }
}

impl Checks {
    fn check(&mut self, request: &CheckRequest, asker: &UnixStream) -> Result<CheckReply, String> {
        if self.cancelled.is_some_and(|at| at.elapsed() < REFUSED_AFTER_A_CANCEL) {
            return Err("the person cancelled one a moment ago".into());
        }
        let process = (self.process)(request.pid, request.action)?;
        let mut card = Card::open(&self.compositor, request.action, request.says.as_deref())?;
        loop {
            match sys::first_ready(&[process.as_fd(), asker.as_fd(), card.0.as_fd()], FOREVER)
                .map_err(|error| error.to_string())?
            {
                Some(0) => return Err("the program that asked has ended".into()),
                Some(1) => return Err("the identity service hung up".into()),
                _ => {}
            }
            let password = match card.hear()? {
                FromCompositor::Password { password } => Password::from(password),
                FromCompositor::Cancelled => return Ok(self.was_cancelled()),
                FromCompositor::Error { message } => return Err(message),
                FromCompositor::Ok => return Err("the compositor's reply is out of place".into()),
            };
            if !password::matches(&password, (self.stored_hash)().as_deref(), &self.pause) {
                card.tell(&ToCompositor::CheckAgain)?;
                continue;
            }
            card.tell(&ToCompositor::CheckPassed)?;
            return match card.hear()? {
                FromCompositor::Ok => Ok(CheckReply::Passed),
                FromCompositor::Cancelled => Ok(self.was_cancelled()),
                FromCompositor::Error { message } => Err(message),
                FromCompositor::Password { .. } => Err("the compositor's reply is out of place".into()),
            };
        }
    }

    fn was_cancelled(&mut self) -> CheckReply {
        self.cancelled = Some(Instant::now());
        CheckReply::Cancelled
    }

    fn answer(&mut self, asker: &mut UnixStream, identity_uid: u32) -> CheckReply {
        let request = sys::peer_uid(asker)
            .map_err(|error| error.to_string())
            .and_then(|peer| {
                if peer == identity_uid {
                    read_request(asker)
                } else {
                    Err("only the identity service may ask".into())
                }
            });
        let action = request.as_ref().map_or("none", |request| request.action.id());
        match request
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|request| self.check(request, asker))
        {
            Ok(reply) => {
                println!("IDENTITY action={action} answer={reply:?}");
                reply
            }
            Err(error) => {
                println!("IDENTITY action={action} answer=Refused: {error}");
                CheckReply::Refused
            }
        }
    }

    fn serve_one(&mut self, listener: &UnixListener, identity_uid: u32) {
        let Ok((mut asker, _)) = listener.accept() else {
            return;
        };
        let _ = asker.set_read_timeout(Some(REQUEST_WAIT));
        let _ = asker.set_write_timeout(Some(REQUEST_WAIT));
        let reply = self.answer(&mut asker, identity_uid);
        let _ = line::write_json_line(&mut asker, &reply);
    }
}

fn read_request(asker: &mut UnixStream) -> Result<CheckRequest, String> {
    let request = line::read_request_line(asker, line::MAX_REQUEST)?;
    serde_json::from_slice(&request).map_err(|error| error.to_string())
}

fn asking_process(pid: u32, action: Action) -> Result<OwnedFd, String> {
    let installed = installed_program(action.program()).ok_or("its program is not installed for the whole machine")?;
    process_running(pid, &installed)
}

fn process_running(pid: u32, installed: &Metadata) -> Result<OwnedFd, String> {
    let process = sys::process(pid).map_err(|error| error.to_string())?;
    let running = std::fs::metadata(format!("/proc/{pid}/exe")).map_err(|error| error.to_string())?;
    if (running.dev(), running.ino()) != (installed.dev(), installed.ino()) {
        return Err("another program asked".into());
    }
    match sys::first_ready(&[process.as_fd()], 0) {
        Ok(None) => Ok(process),
        _ => Err("the program that asked has ended".into()),
    }
}

pub(crate) fn start(compositor: &Path) -> Result<(), String> {
    let identity = sys::require(sys::account_by_name(ACCOUNT), ACCOUNT)?;
    let listener = sys::listen_as(Path::new(SOCKET), 0, identity.gid).map_err(|error| error.to_string())?;
    let mut checks = Checks {
        compositor: compositor.to_path_buf(),
        process: Box::new(asking_process),
        stored_hash: Box::new(password::stored_hash),
        pause: Box::new(password::pause),
        cancelled: None,
    };
    std::thread::Builder::new()
        .name("identity".into())
        .spawn(move || {
            loop {
                checks.serve_one(&listener, identity.uid);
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
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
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
            let dir = tempfile::TempDir::new().unwrap();
            let child = Command::new("cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            while program(child.id()).ino() == program(std::process::id()).ino() {
                std::thread::yield_now();
            }
            let pauses = Arc::new(AtomicUsize::new(0));
            let paused = pauses.clone();
            let stored = crypt::hash(PASSWORD.as_bytes());
            let checks = Checks {
                compositor: dir.path().join("compositor"),
                process: Box::new(|pid, _| sys::process(pid).map_err(|error| error.to_string())),
                stored_hash: Box::new(move || stored.clone()),
                pause: Box::new(move || {
                    paused.fetch_add(1, Ordering::Relaxed);
                }),
                cancelled: None,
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
            vec![typed(PASSWORD), locked],
            vec![passed()],
            vec![typed(PASSWORD), typed(PASSWORD)],
            vec!["[]".into()],
        ] {
            let mut rig = Rig::new();
            let fulcrum = rig.compositor(replies.clone());
            assert!(rig.ask().is_err(), "{replies:?}");
            fulcrum.join().unwrap();
        }
        let mut away = Rig::new();
        assert!(away.ask().is_err());
    }

    #[test]
    fn a_cancel_refuses_every_check_for_a_while() {
        let cancelled = r#"{"reply":"cancelled"}"#;
        let mut rig = Rig::new();
        for replies in [
            vec![cancelled.into()],
            vec![typed("wrong"), cancelled.into()],
            vec![typed(PASSWORD), cancelled.into()],
        ] {
            rig.checks.cancelled = None;
            let fulcrum = rig.compositor(replies);
            assert_eq!(rig.ask(), Ok(CheckReply::Cancelled));
            fulcrum.join().unwrap();
            assert!(rig.ask().unwrap_err().contains("cancelled"));
        }
        rig.checks.cancelled = Instant::now().checked_sub(REFUSED_AFTER_A_CANCEL);
        let fulcrum = rig.compositor(vec![typed(PASSWORD), passed()]);
        assert_eq!(rig.ask(), Ok(CheckReply::Passed));
        fulcrum.join().unwrap();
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
        }
    }

    fn ask_over_the_socket(rig: &mut Rig, identity_uid: u32) -> Option<Value> {
        let path = rig.dir.path().join("identity");
        let listener = UnixListener::bind(&path).unwrap();
        let request = rig.request();
        let service = std::thread::spawn(move || {
            let mut stream = UnixStream::connect(path).unwrap();
            line::write_json_line(&mut stream, &request).ok()?;
            let mut reply = String::new();
            stream.read_to_string(&mut reply).ok()?;
            Some(serde_json::from_str(&reply).unwrap())
        });
        rig.checks.serve_one(&listener, identity_uid);
        service.join().unwrap()
    }

    #[test]
    fn over_the_socket_the_identity_service_is_answered() {
        let mut rig = Rig::new();
        let fulcrum = rig.compositor(vec![typed(PASSWORD), passed()]);
        assert_eq!(
            ask_over_the_socket(&mut rig, sys::uid()),
            Some(json!({ "answer": "passed" }))
        );
        fulcrum.join().unwrap();
    }

    #[test]
    fn over_the_socket_no_other_account_has_the_person_asked() {
        let mut rig = Rig::new();
        let compositor = UnixListener::bind(rig.dir.path().join("compositor")).unwrap();
        compositor.set_nonblocking(true).unwrap();
        if let Some(reply) = ask_over_the_socket(&mut rig, sys::uid() + 1) {
            assert_eq!(reply, json!({ "answer": "refused" }));
        }
        assert!(compositor.accept().is_err(), "the compositor was asked");
    }

    #[test]
    fn only_a_process_that_runs_the_installed_program_is_heard() {
        let mut rig = Rig::new();
        let pid = rig.child.id();
        let (its_own, another) = (program(pid), program(std::process::id()));
        assert!(process_running(pid, &its_own).is_ok());
        assert_eq!(process_running(pid, &another).unwrap_err(), "another program asked");
        rig.child.kill().unwrap();
        rig.child.wait().unwrap();
        assert!(process_running(pid, &its_own).is_err());
    }
}
