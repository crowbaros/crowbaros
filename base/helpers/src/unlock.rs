//! The unlock helper, `crowbar-unlock`.
//!
//! It is the compositor's unlock authority (ADR 0032): the compositor listens
//! for it at a socket of its own, checked against root's user ID, and once it
//! does, the shell's word no longer unlocks.
//!
//! The shell's lock screen sends the password the person typed, with nothing
//! before it. The helper checks it against the person's account, the one
//! with user ID 1003, in /etc/shadow, through libcrypt, and only then tells
//! the compositor to unlock. A wrong password costs a pause before the next
//! one is heard, one at a time.
//!
//! Once it has answered the shell, the password that matched unlocks the
//! person's keyring, their secret store (ADR 0041), and is cleared. That runs
//! on a thread of its own, one at a time, so a slow keyring never keeps the
//! helper from answering the next unlock. A keyring that stays locked is
//! logged, and leaves the desktop unlocked. Locking the desktop leaves the
//! keyring as it is.
//!
//! `crowbar-unlock lock` asks the compositor to lock, as the suspend hook
//! does. `crowbar-unlock hash PASSWORD` prints a hash for /etc/shadow, as the
//! image build sets the lab's password.

use crate::{crypt, keyring, sys};
use crowbar_ipc::unlock::{PASSWORD_FIELD, UnlockReply};
use crowbar_ipc::{frames, line, secret::wipe};
use crowbar_person::app_environment;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::io::Read;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

const SOCKET: &str = "/run/crowbar-unlock/socket";
const COMPOSITOR: &str = "/run/crowbar-trusted/unlock/compositor";
const SHELL: &str = "crowbar-shell";
const WRONG_PAUSE: Duration = Duration::from_secs(2);

const MAX_PASSWORD: usize = 1024;

/// What the helper asks of the system, so a test can stand in for it.
trait Authority {
    /// The person's password hash from /etc/shadow, or None when there is no
    /// person's account.
    fn stored_hash(&self) -> Option<Vec<u8>>;
    /// Sends `lock` or `unlock` to the compositor.
    fn tell_compositor(&mut self, op: &str) -> Result<(), String>;
    /// The wait after a wrong password, before the next is heard.
    fn pause(&mut self);
    /// What unlocks the person's keyring with the password that unlocked the
    /// desktop, or makes it with that password the first time. It runs off
    /// the serving loop.
    fn keyring(&self) -> Keyring;
}

/// Unlocks the person's keyring with a password, on a thread of its own.
type Keyring = Arc<dyn Fn(&Password) -> Result<(), String> + Send + Sync>;

/// A password the shell sent, cleared from memory when dropped.
struct Password(String);

impl Password {
    /// The password, to check or to hand on.
    fn as_str(&self) -> &str {
        &self.0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        wipe(&mut bytes);
    }
}

/// The password in one request line, which is cleared once read.
fn read_password(stream: &mut impl Read) -> Result<Password, String> {
    let mut request = line::read_request_line(stream, line::MAX_REQUEST)?;
    let parsed = line::parse_request_object(&request);
    wipe(&mut request);
    let mut request = parsed?;
    let password = match request.remove(PASSWORD_FIELD) {
        Some(Value::String(password)) => Password(password),
        _ => return Err("A request is the password, and nothing else".into()),
    };
    if !request.is_empty() {
        return Err("A request is the password, and nothing else".into());
    }
    Ok(password)
}

/// The reply to one connection from a peer with this user ID, and the
/// password, when it matched and the desktop unlocked. Only the shell's is
/// read.
fn answer(
    peer: u32,
    shell_uid: u32,
    stream: &mut impl Read,
    authority: &mut impl Authority,
) -> (UnlockReply, Option<Password>) {
    if peer != shell_uid {
        return (UnlockReply::refused("Only the shell may ask to unlock"), None);
    }
    let password = match read_password(stream) {
        Ok(password) => password,
        Err(error) => return (UnlockReply::refused(error), None),
    };
    if password.as_str().chars().count() > MAX_PASSWORD
        || !crypt::password_matches(password.as_str().as_bytes(), authority.stored_hash().as_deref())
    {
        authority.pause();
        return (UnlockReply::refused("Wrong password"), None);
    }
    // Unlock the keyring only after the compositor unlocks; nothing reads secrets while locked.
    match authority.tell_compositor("unlock") {
        Ok(()) => (UnlockReply::unlocked(), Some(password)),
        Err(error) => (UnlockReply::refused(error), None),
    }
}

/// Unlocks the person's keyring with the password that matched, and logs
/// whether it did, never the password. A keyring that stays locked, as one
/// whose password is no longer the login's does, leaves the desktop as it is.
fn unlock_keyring_and_log(keyring: &Keyring, password: Password) {
    match keyring(&password) {
        Ok(()) => println!("KEYRING unlocked"),
        Err(error) => println!("KEYRING stayed locked: {error}"),
    }
}

/// Unlocks the person's keyring off the serving loop, one unlock at a time.
/// An unlock can take as long as its programs' timeouts, about 30 seconds
/// when the bus or the daemon hangs, and the shell waits for its answer
/// less than that, so the next unlock of the desktop must not wait for it.
#[derive(Default)]
struct KeyringOpener {
    busy: Arc<AtomicBool>,
}

/// Marks the opener free again when its thread ends, even by a panic.
struct Free(Arc<AtomicBool>);

impl Drop for Free {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl KeyringOpener {
    /// Starts unlocking the keyring with `password` on a thread of its own,
    /// and returns that thread. While an unlock started before still runs,
    /// this one is skipped and its password cleared at once: the one running
    /// has the same person's password, and a second daemon started beside it
    /// would only race it. The skip is logged.
    fn open(&self, keyring: Keyring, password: Password) -> Option<JoinHandle<()>> {
        if self.busy.swap(true, Ordering::AcqRel) {
            println!("KEYRING skipped: an unlock before this one is still unlocking it");
            return None;
        }
        let free = Free(Arc::clone(&self.busy));
        let started = std::thread::Builder::new().name("keyring".into()).spawn(move || {
            let _free = free;
            unlock_keyring_and_log(&keyring, password);
        });
        match started {
            Ok(thread) => Some(thread),
            Err(error) => {
                println!("KEYRING stayed locked: no thread to unlock it: {error}");
                None
            }
        }
    }
}

/// Answers one connection on the helper's socket, logs whether it unlocked,
/// and returns the thread that unlocks the keyring, if one started.
fn serve_one(
    listener: &UnixListener,
    shell_uid: u32,
    authority: &mut impl Authority,
    opener: &KeyringOpener,
) -> Option<JoinHandle<()>> {
    let Ok((mut connection, _)) = listener.accept() else {
        return None;
    };
    let _ = connection.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = connection.set_write_timeout(Some(Duration::from_secs(2)));
    let (reply, password) = match sys::peer_uid(&connection) {
        Ok(peer) => answer(peer, shell_uid, &mut connection, authority),
        Err(error) => (UnlockReply::refused(error), None),
    };
    println!("UNLOCK ok={}", reply.ok);
    let _ = line::write_json_line(&mut connection, &reply);
    // The shell has its answer before the keyring is unlocked.
    drop(connection);
    password.and_then(|password| opener.open(authority.keyring(), password))
}

/// The system itself: /etc/shadow, the compositor's unlock socket, a real
/// pause, and the person's keyring.
struct System;

impl Authority for System {
    fn stored_hash(&self) -> Option<Vec<u8>> {
        let person = sys::account_by_uid(crate::PERSON_UID).ok()??;
        crypt::shadow_hash(&std::fs::read("/etc/shadow").ok()?, &person.name)
    }
    fn tell_compositor(&mut self, op: &str) -> Result<(), String> {
        tell_compositor(Path::new(COMPOSITOR), op)
    }
    fn pause(&mut self) {
        std::thread::sleep(WRONG_PAUSE);
    }
    fn keyring(&self) -> Keyring {
        Arc::new(|password: &Password| {
            let person = sys::require(sys::account_by_uid(crate::PERSON_UID), "for the person")?;
            let locale = app_environment::system_locale(std::path::Path::new(app_environment::LOCALE));
            // Run in the launcher/session-bus environment so the daemon matches a bus-started one.
            let as_person = |program: &str| {
                let mut command = app_environment::app_command(program, &person, &locale);
                sys::run_as(&mut command, &person).map_err(|e| e.to_string())?;
                Ok(command)
            };
            keyring::unlock(&as_person, password.as_str().as_bytes())
        })
    }
}

/// The protocol version of the compositor's unlock socket that the helper
/// speaks (`compositor/README.md`, "The control channel").
const COMPOSITOR_VERSION: u32 = frames::VERSION_1;
/// The longest message the unlock helper reads from the compositor, in bytes.
const MAX_COMPOSITOR_MESSAGE: usize = 4096;

/// Sends `lock` or `unlock` to the compositor at `path`, and returns its
/// refusal, if any.
fn tell_compositor(path: &Path, op: &str) -> Result<(), String> {
    let reply = (|| -> std::io::Result<AuthorityReply> {
        let mut connection = UnixStream::connect(path)?;
        connection.set_read_timeout(Some(Duration::from_secs(5)))?;
        connection.set_write_timeout(Some(Duration::from_secs(5)))?;
        frames::state_version(&mut connection, COMPOSITOR_VERSION, MAX_COMPOSITOR_MESSAGE)?;
        frames::write_frame(&mut connection, &AuthorityRequest { op })?;
        frames::read_frame(&mut connection, MAX_COMPOSITOR_MESSAGE).map_err(std::io::Error::from)
    })()
    .map_err(|e| e.to_string())?;
    match reply {
        AuthorityReply::Done => Ok(()),
        AuthorityReply::Refused(Some(why)) => Err(why),
        AuthorityReply::Refused(None) => Err("The compositor refused".into()),
    }
}

#[derive(Serialize)]
struct AuthorityRequest<'a> {
    op: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
enum AuthorityReply {
    Done,
    Refused(Option<String>),
}

impl<'de> Deserialize<'de> for AuthorityReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let reply = Value::deserialize(deserializer)?;
        if reply.get("reply").and_then(Value::as_str) == Some("ok") {
            return Ok(Self::Done);
        }
        let why = reply
            .get("message")
            .and_then(Value::as_str)
            .filter(|why| !why.is_empty());
        Ok(Self::Refused(why.map(str::to_string)))
    }
}

/// `crowbar-unlock [lock | hash PASSWORD]`.
pub(crate) fn main(args: &[String]) -> Result<(), String> {
    match args {
        [] => {
            let shell = sys::require(sys::account_by_name(SHELL), SHELL)?;
            let listener = sys::listen_as(Path::new(SOCKET), 0, shell.gid).map_err(|e| e.to_string())?;
            let opener = KeyringOpener::default();
            loop {
                serve_one(&listener, shell.uid, &mut System, &opener);
            }
        }
        [op] if op == "lock" => tell_compositor(Path::new(COMPOSITOR), "lock"),
        [op, password] if op == "hash" => {
            let hashed = crypt::hash(password.as_bytes()).ok_or("libcrypt made no hash")?;
            println!("{}", String::from_utf8_lossy(&hashed));
            Ok(())
        }
        _ => Err("usage: crowbar-unlock [lock | hash PASSWORD]".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypt;
    use serde_json::json;
    use std::io::Write;

    const SHELL_UID: u32 = 1001;

    /// Stands in for /etc/shadow, the compositor, the pause, and the keyring.
    struct Fake {
        stored: Option<Vec<u8>>,
        told: Vec<String>,
        pauses: usize,
        sleep: std::time::Duration,
        /// Each password the keyring was given, from whichever thread.
        opened: Arc<std::sync::Mutex<Vec<String>>>,
        /// What the keyring answers, and the compositor's refusal, if any.
        keyring_answer: Result<(), String>,
        compositor_refusal: Option<String>,
        /// When set, each keyring unlock waits for a word on it first, as a
        /// slow keyring would.
        hold: Option<Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>>,
    }

    impl Fake {
        fn new(password: &str) -> Fake {
            Fake {
                stored: crypt::hash(password.as_bytes()),
                told: vec![],
                pauses: 0,
                sleep: Default::default(),
                opened: Default::default(),
                keyring_answer: Ok(()),
                compositor_refusal: None,
                hold: None,
            }
        }

        /// Each password the keyring was given, in order.
        fn opened(&self) -> Vec<String> {
            self.opened.lock().unwrap().clone()
        }
    }

    impl Authority for Fake {
        fn stored_hash(&self) -> Option<Vec<u8>> {
            self.stored.clone()
        }
        fn tell_compositor(&mut self, op: &str) -> Result<(), String> {
            self.told.push(op.into());
            self.compositor_refusal.clone().map_or(Ok(()), Err)
        }
        fn pause(&mut self) {
            self.pauses += 1;
            std::thread::sleep(self.sleep);
        }
        fn keyring(&self) -> Keyring {
            let (opened, answer, hold) = (self.opened.clone(), self.keyring_answer.clone(), self.hold.clone());
            Arc::new(move |password: &Password| {
                if let Some(hold) = &hold {
                    hold.lock().unwrap().recv().unwrap();
                }
                opened.lock().unwrap().push(password.as_str().into());
                answer.clone()
            })
        }
    }

    /// Asks with one password, as the shell does, and unlocks the keyring
    /// after, as serve_one does.
    fn ask(fake: &mut Fake, password: &str) -> serde_json::Value {
        let line = format!("{}\n", json!({ "password": password }));
        let (reply, matched) = answer(SHELL_UID, SHELL_UID, &mut line.as_bytes(), fake);
        if let Some(matched) = matched {
            unlock_keyring_and_log(&fake.keyring(), matched);
        }
        serde_json::to_value(&reply).unwrap()
    }

    #[test]
    fn the_password_reaches_the_keyring_only_when_it_matched() {
        let mut fake = Fake::new("crowbar");
        ask(&mut fake, "wrong");
        ask(&mut fake, "");
        ask(&mut fake, &"x".repeat(MAX_PASSWORD + 1));
        assert!(fake.opened().is_empty());
        assert_eq!(ask(&mut fake, "crowbar"), json!({"ok": true}));
        assert_eq!(fake.opened(), ["crowbar"]);
        let line = b"{\"password\":\"crowbar\",\"account\":\"root\"}\n";
        assert!(
            answer(SHELL_UID, SHELL_UID, &mut line.as_slice(), &mut fake)
                .1
                .is_none()
        );
        let shells = b"{\"password\":\"crowbar\"}\n";
        assert!(
            answer(SHELL_UID + 1, SHELL_UID, &mut shells.as_slice(), &mut fake)
                .1
                .is_none()
        );
    }

    #[test]
    fn a_keyring_that_stays_locked_leaves_the_desktop_unlocked() {
        let mut fake = Fake::new("crowbar");
        fake.keyring_answer = Err("its password is not the login's".into());
        assert_eq!(ask(&mut fake, "crowbar"), json!({"ok": true}));
        assert_eq!(fake.told, ["unlock"]);
        assert_eq!(fake.opened(), ["crowbar"]);
    }

    /// Before an unlock, nothing reads a secret: a desktop the compositor
    /// kept locked keeps the keyring locked, though the password matched.
    #[test]
    fn the_keyring_stays_locked_when_the_compositor_refuses_the_unlock() {
        let mut fake = Fake::new("crowbar");
        fake.compositor_refusal = Some("not now".into());
        assert_eq!(ask(&mut fake, "crowbar"), json!({"ok": false, "error": "not now"}));
        assert!(fake.opened().is_empty());
    }

    /// Over the socket, the shell has its answer before the keyring is
    /// unlocked, so a slow keyring never holds the desktop locked.
    #[test]
    fn over_its_socket_the_shell_is_answered_before_the_keyring_is_unlocked() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let (answered, heard) = std::sync::mpsc::channel();
        let mut fake = Fake::new("crowbar");
        fake.hold = Some(Arc::new(std::sync::Mutex::new(heard)));
        let asker = std::thread::spawn(move || {
            let reply = ask_socket(&path, "crowbar");
            answered.send(()).unwrap();
            reply
        });
        let opener = KeyringOpener::default();
        let opening = serve_one(&listener, crate::sys::uid(), &mut fake, &opener);
        assert_eq!(asker.join().unwrap(), Some(json!({"ok": true})));
        opening.unwrap().join().unwrap();
        assert_eq!(fake.opened(), ["crowbar"]);
    }

    /// A keyring that takes its whole timeout, as a hung bus makes it, does
    /// not keep the next unlock of the desktop from being answered at once,
    /// and that unlock's keyring unlock is skipped while the first runs. Once
    /// the first ends, the next is heard again.
    #[test]
    fn while_the_keyring_is_still_unlocking_the_next_unlock_is_answered() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let (release, held) = std::sync::mpsc::channel();
        let mut fake = Fake::new("crowbar");
        fake.hold = Some(Arc::new(std::sync::Mutex::new(held)));
        let opened = fake.opened.clone();
        let asker = {
            let path = path.clone();
            let release = release.clone();
            std::thread::spawn(move || {
                let first = ask_socket(&path, "crowbar");
                let second = ask_socket(&path, "crowbar");
                if second.is_none() {
                    // Unblock held keyring threads on failure so the test fails instead of hanging.
                    let _ = release.send(());
                    let _ = release.send(());
                }
                (first, second)
            })
        };
        let opener = KeyringOpener::default();
        let first = serve_one(&listener, crate::sys::uid(), &mut fake, &opener);
        let second = serve_one(&listener, crate::sys::uid(), &mut fake, &opener);
        let opened_by_then = opened.lock().unwrap().len();
        // Send permits for first and third unlocks (or a buggy second unlock so the test fails without hanging).
        let _ = release.send(());
        let _ = release.send(());
        let (first_reply, second_reply) = asker.join().unwrap();
        assert_eq!(first_reply, Some(json!({"ok": true})));
        assert_eq!(second_reply, Some(json!({"ok": true})));
        assert_eq!(opened_by_then, 0);
        assert!(second.is_none(), "a second keyring unlock started beside the first");
        first.unwrap().join().unwrap();
        assert_eq!(fake.opened(), ["crowbar"]);
        let asker = std::thread::spawn(move || ask_socket(&path, "crowbar"));
        let third = serve_one(&listener, crate::sys::uid(), &mut fake, &opener);
        assert_eq!(asker.join().unwrap(), Some(json!({"ok": true})));
        third.unwrap().join().unwrap();
        assert_eq!(fake.opened(), ["crowbar", "crowbar"]);
        assert_eq!(fake.told, ["unlock", "unlock", "unlock"]);
    }

    #[test]
    fn a_keyring_unlock_that_panics_does_not_keep_the_next_from_running() {
        let opener = KeyringOpener::default();
        let panics: Keyring = Arc::new(|_: &Password| panic!("the keyring broke"));
        assert!(opener.open(panics, Password("crowbar".into())).unwrap().join().is_err());
        let fake = Fake::new("crowbar");
        opener
            .open(fake.keyring(), Password("crowbar".into()))
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(fake.opened(), ["crowbar"]);
    }

    #[test]
    fn the_password_unlocks_and_nothing_else_does() {
        let mut fake = Fake::new("crowbar");
        assert_eq!(ask(&mut fake, "wrong"), json!({"ok": false, "error": "Wrong password"}));
        assert_eq!(ask(&mut fake, ""), json!({"ok": false, "error": "Wrong password"}));
        assert!(fake.told.is_empty());
        assert_eq!(ask(&mut fake, "crowbar"), json!({"ok": true}));
        assert_eq!(fake.told, ["unlock"]);
    }

    #[test]
    fn a_wrong_password_costs_a_pause_and_the_right_one_none() {
        let mut fake = Fake::new("crowbar");
        ask(&mut fake, "wrong");
        ask(&mut fake, "also wrong");
        assert_eq!(fake.pauses, 2);
        ask(&mut fake, "crowbar");
        assert_eq!(fake.pauses, 2);
    }

    #[test]
    fn an_account_from_the_account_file_does_not_take_the_lab_password() {
        let mut fake = Fake::new("their own");
        assert_eq!(
            ask(&mut fake, "crowbar"),
            json!({"ok": false, "error": "Wrong password"})
        );
        assert_eq!(ask(&mut fake, "their own"), json!({"ok": true}));
    }

    #[test]
    fn with_no_person_account_nothing_matches() {
        let mut fake = Fake::new("crowbar");
        fake.stored = None;
        assert_eq!(ask(&mut fake, "crowbar")["ok"], false);
        assert!(fake.told.is_empty());
    }

    #[test]
    fn a_request_is_the_password_and_nothing_else() {
        let mut fake = Fake::new("crowbar");
        for line in [
            "{}\n",
            "{\"password\":1}\n",
            "{\"password\":\"crowbar\",\"account\":\"root\"}\n",
            "[\"crowbar\"]\n",
            "{\"password\":\"crowbar\"}",
        ] {
            let (reply, _) = answer(SHELL_UID, SHELL_UID, &mut line.as_bytes(), &mut fake);
            assert!(!reply.ok, "{line}");
            assert_ne!(reply.error.as_deref(), Some("Wrong password"), "{line}");
        }
        let long = "x".repeat(MAX_PASSWORD + 1);
        assert_eq!(ask(&mut fake, &long), json!({"ok": false, "error": "Wrong password"}));
        let huge = format!("{}\n", json!({ "password": "x".repeat(line::MAX_REQUEST) }));
        assert!(!answer(SHELL_UID, SHELL_UID, &mut huge.as_bytes(), &mut fake).0.ok);
        assert!(fake.told.is_empty());
    }

    #[test]
    fn only_the_shell_may_ask_to_unlock() {
        let mut fake = Fake::new("crowbar");
        for peer in [0, 1000, 1002, 1003] {
            let (reply, _) = answer(
                peer,
                SHELL_UID,
                &mut b"{\"password\":\"crowbar\"}\n".as_slice(),
                &mut fake,
            );
            assert_eq!(reply, UnlockReply::refused("Only the shell may ask to unlock"));
        }
        assert!(fake.told.is_empty());
    }

    /// Asks a helper serving at `path` with one password, as the shell does.
    /// None when the helper hung up without a reply: a refused peer's request
    /// goes unread, and closing with it unread may reset the connection.
    fn ask_socket(path: &std::path::Path, password: &str) -> Option<serde_json::Value> {
        let mut stream = UnixStream::connect(path).unwrap();
        // Bound read wait so a stalled helper fails the test instead of hanging.
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        writeln!(stream, "{}", json!({ "password": password })).ok()?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply).ok()?;
        Some(serde_json::from_str(&reply).unwrap())
    }

    #[test]
    fn over_its_socket_the_helper_hears_one_attempt_at_a_time() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let mut fake = Fake::new("crowbar");
        fake.sleep = std::time::Duration::from_millis(300);
        let start = std::time::Instant::now();
        let askers: Vec<_> = (0..3)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || (ask_socket(&path, "wrong"), start.elapsed()))
            })
            .collect();
        for _ in 0..3 {
            serve_one(&listener, crate::sys::uid(), &mut fake, &KeyringOpener::default());
        }
        let mut waits: Vec<_> = askers.into_iter().map(|a| a.join().unwrap()).collect();
        waits.sort_by_key(|(_, wait)| *wait);
        assert!(
            waits
                .iter()
                .all(|(reply, _)| reply.as_ref().unwrap()["error"] == "Wrong password")
        );
        assert!(waits[2].1 >= std::time::Duration::from_millis(900), "{waits:?}");
        assert_eq!(fake.pauses, 3);
    }

    /// Plays the compositor at its unlock socket for one connection: reads
    /// as many bytes as `hears`, checks them, and sends `says`, a step at a
    /// time. The bytes are those of the compositor's README.
    fn compositor(steps: Vec<(&'static [u8], &'static [u8])>) -> (tempfile::TempDir, std::thread::JoinHandle<()>) {
        let dir = tempfile::TempDir::new().unwrap();
        let listener = UnixListener::bind(dir.path().join("compositor")).unwrap();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            for (hears, says) in steps {
                let mut heard = vec![0u8; hears.len()];
                stream.read_exact(&mut heard).unwrap();
                assert_eq!(heard, hears, "{}", String::from_utf8_lossy(&heard));
                stream.write_all(says).unwrap();
            }
        });
        (dir, served)
    }

    const VERSION: &[u8] = b"\0\0\0\x0d{\"version\":1}";

    /// The helper speaks the compositor's framing: a length in four bytes
    /// and then JSON, the version first, and nothing asked until the
    /// compositor has stated the same version.
    #[test]
    fn the_compositor_is_told_in_frames_once_both_have_stated_the_version() {
        for (op, frame) in [
            ("lock", b"\0\0\0\x0d{\"op\":\"lock\"}".as_slice()),
            ("unlock", b"\0\0\0\x0f{\"op\":\"unlock\"}".as_slice()),
        ] {
            let (dir, served) = compositor(vec![(VERSION, VERSION), (frame, b"\0\0\0\x0e{\"reply\":\"ok\"}")]);
            assert_eq!(tell_compositor(&dir.path().join("compositor"), op), Ok(()));
            served.join().unwrap();
        }
    }

    #[test]
    fn the_compositors_refusal_is_the_helpers_error() {
        let (dir, served) = compositor(vec![
            (VERSION, VERSION),
            (
                b"\0\0\0\x0f{\"op\":\"unlock\"}",
                b"\0\0\0\x25{\"reply\":\"error\",\"message\":\"not now\"}",
            ),
        ]);
        assert_eq!(
            tell_compositor(&dir.path().join("compositor"), "unlock"),
            Err("not now".to_string())
        );
        served.join().unwrap();
    }

    /// A compositor that states another version, states none, or sends a
    /// frame longer than a reply may be, is asked nothing: the helper
    /// gives up, and a wait for more would be a hang.
    #[test]
    fn a_compositor_that_does_not_state_the_helpers_version_is_asked_nothing() {
        let line: &[u8] = b"{\"reply\":\"ok\"}\n";
        for says in [
            b"\0\0\0\x0d{\"version\":2}".as_slice(),
            b"\0\0\0\x0e{\"reply\":\"ok\"}",
            b"\0\0\x10\x01",
            line,
            b"",
        ] {
            let (dir, served) = compositor(vec![(VERSION, says)]);
            let start = std::time::Instant::now();
            let told = tell_compositor(&dir.path().join("compositor"), "unlock");
            assert!(told.is_err(), "{:?}", String::from_utf8_lossy(says));
            assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
            served.join().unwrap();
        }
    }

    #[test]
    fn over_its_socket_the_helper_refuses_anyone_but_the_shell() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let mut fake = Fake::new("crowbar");
        let asker = std::thread::spawn(move || ask_socket(&path, "crowbar"));
        serve_one(&listener, crate::sys::uid() + 1, &mut fake, &KeyringOpener::default());
        if let Some(reply) = asker.join().unwrap() {
            assert_eq!(reply, json!({"ok": false, "error": "Only the shell may ask to unlock"}));
        }
        assert!(fake.told.is_empty());
    }

    macro_rules! authority_contract {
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

    fn frame(message: &str) -> Vec<u8> {
        let mut frame = u32::try_from(message.len()).unwrap().to_be_bytes().to_vec();
        frame.extend_from_slice(message.as_bytes());
        frame
    }

    fn read_frame(stream: &mut UnixStream) -> Value {
        let mut length = [0u8; 4];
        stream.read_exact(&mut length).unwrap();
        let mut message = vec![0u8; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut message).unwrap();
        serde_json::from_slice(&message).unwrap()
    }

    fn compositor_answering(reply: &'static str) -> (tempfile::TempDir, std::thread::JoinHandle<Value>) {
        let dir = tempfile::TempDir::new().unwrap();
        let listener = UnixListener::bind(dir.path().join("compositor")).unwrap();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            assert_eq!(read_frame(&mut stream), json!({"version": 1}));
            stream.write_all(VERSION).unwrap();
            let request = read_frame(&mut stream);
            stream.write_all(&frame(reply)).unwrap();
            request
        });
        (dir, served)
    }

    #[test]
    fn the_helper_sends_and_reads_the_messages_of_fulcrums_unlock_authority_contract() {
        let (refusal, refused) = authority_contract!("error.reply");
        let refused_because = serde_json::from_str::<Value>(refused).unwrap()["message"]
            .as_str()
            .unwrap()
            .to_string();
        let mut read = std::collections::BTreeSet::new();

        for (op, (request_file, request), (reply_file, reply), told) in [
            (
                "lock",
                authority_contract!("lock.request"),
                authority_contract!("lock.reply"),
                Ok(()),
            ),
            (
                "unlock",
                authority_contract!("unlock.request"),
                authority_contract!("unlock.reply"),
                Ok(()),
            ),
            (
                "unlock",
                authority_contract!("unlock.request"),
                (refusal, refused),
                Err(refused_because),
            ),
        ] {
            let (dir, served) = compositor_answering(reply);
            assert_eq!(
                tell_compositor(&dir.path().join("compositor"), op),
                told,
                "{reply_file}"
            );
            assert_eq!(
                served.join().unwrap(),
                serde_json::from_str::<Value>(request).unwrap(),
                "{request_file}"
            );
            read.extend([request_file, reply_file]);
        }

        let held: std::collections::BTreeSet<String> = std::fs::read_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/unlock-authority/"
        ))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| file != "README.md")
        .collect();
        assert_eq!(held, read.into_iter().map(str::to_string).collect());
    }

    macro_rules! unlock_contract {
        ($message:literal) => {
            (
                concat!($message, ".json"),
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../libs/crowbar-ipc/fixtures/unlock/",
                    $message,
                    ".json"
                )),
            )
        };
    }

    fn refusal_of_a_compositor_that_gives_no_message() -> String {
        let (dir, served) = compositor_answering("{\"reply\":\"error\"}");
        let refusal = tell_compositor(&dir.path().join("compositor"), "unlock").unwrap_err();
        served.join().unwrap();
        refusal
    }

    const UNLOCK_FRAME: &[u8] = b"\0\0\0\x0f{\"op\":\"unlock\"}";
    const NO_REASON: &str = "The compositor refused";

    fn told_by_a_compositor_that_answers(reply: &'static str) -> Result<(), String> {
        let (dir, served) = compositor_answering(reply);
        let told = tell_compositor(&dir.path().join("compositor"), "unlock");
        assert_eq!(served.join().unwrap(), json!({"op": "unlock"}), "{reply}");
        told
    }

    fn told_by_a_compositor_that_says(says: &'static [u8]) -> Result<(), String> {
        let (dir, served) = compositor(vec![(VERSION, VERSION), (UNLOCK_FRAME, says)]);
        let told = tell_compositor(&dir.path().join("compositor"), "unlock");
        served.join().unwrap();
        told
    }

    #[test]
    fn a_request_to_the_compositor_is_its_op_and_nothing_else_whatever_the_op() {
        for (op, frame) in [
            ("lock", b"\0\0\0\x0d{\"op\":\"lock\"}".as_slice()),
            ("unlock", UNLOCK_FRAME),
            ("", b"\0\0\0\x09{\"op\":\"\"}"),
            ("a \"b\"\n", b"\0\0\0\x12{\"op\":\"a \\\"b\\\"\\n\"}"),
            ("caf\u{e9}", b"\0\0\0\x0e{\"op\":\"caf\xc3\xa9\"}"),
        ] {
            let (dir, served) = compositor(vec![(VERSION, VERSION), (frame, b"\0\0\0\x0e{\"reply\":\"ok\"}")]);
            assert_eq!(tell_compositor(&dir.path().join("compositor"), op), Ok(()), "{op:?}");
            served.join().unwrap();
        }
    }

    #[test]
    fn only_a_reply_of_ok_is_done_whatever_else_the_reply_holds() {
        for reply in [
            r#"{"reply":"ok"}"#,
            r#"  { "reply" : "ok" }  "#,
            r#"{"reply":"ok","message":"not read","more":[1,{"reply":"error"}],"code":7}"#,
            r#"{"message":"not read","reply":"ok"}"#,
            r#"{"reply":"error","message":"not read","reply":"ok"}"#,
        ] {
            assert_eq!(told_by_a_compositor_that_answers(reply), Ok(()), "{reply}");
        }
    }

    #[test]
    fn a_reply_that_is_not_ok_is_a_refusal_with_its_message_where_that_is_a_string_that_is_not_empty() {
        for (reply, refusal) in [
            (r#"{"reply":"error","message":"not now"}"#, "not now"),
            (r#"{"message":"not now","reply":"error"}"#, "not now"),
            (
                r#"{"reply":"error","message":"not now","code":7,"more":{"message":"other"}}"#,
                "not now",
            ),
            (r#"{"reply":"error","message":"first","message":"last"}"#, "last"),
            (r#"{"reply":"ok","reply":"error","message":"not now"}"#, "not now"),
            (r#"{"reply":"error","message":" "}"#, " "),
            (
                r#"{"reply":"error","message":"caf\u00e9 \"no\"\n"}"#,
                "caf\u{e9} \"no\"\n",
            ),
            (r#"{"reply":"later","message":"busy"}"#, "busy"),
            (r#"{"message":"no reply named"}"#, "no reply named"),
            (r#"{"reply":"OK","message":"not ok"}"#, "not ok"),
            (r#"{"reply":true,"message":"not ok"}"#, "not ok"),
            (r#"{"reply":"error"}"#, NO_REASON),
            (r#"{"reply":"error","message":""}"#, NO_REASON),
            (r#"{"reply":"error","message":7}"#, NO_REASON),
            (r#"{"reply":"error","message":null}"#, NO_REASON),
            (r#"{"reply":"error","message":["not now"]}"#, NO_REASON),
            (r#"{"reply":"error","message":{"message":"not now"}}"#, NO_REASON),
            (r#"{"reply":"error","Message":"not now"}"#, NO_REASON),
            (r#"{"reply":"later"}"#, NO_REASON),
            (r#"{"reply":"OK"}"#, NO_REASON),
            (r#"{"reply":" ok"}"#, NO_REASON),
            (r#"{"reply":"ok "}"#, NO_REASON),
            (r#"{"reply":""}"#, NO_REASON),
            (r#"{"reply":true}"#, NO_REASON),
            (r#"{"reply":1}"#, NO_REASON),
            (r#"{"reply":null}"#, NO_REASON),
            (r#"{"reply":["ok"]}"#, NO_REASON),
            (r#"{"reply":{"reply":"ok"}}"#, NO_REASON),
            (r#"{"Reply":"ok"}"#, NO_REASON),
            (r#"{"ok":true}"#, NO_REASON),
            (r#"{}"#, NO_REASON),
        ] {
            assert_eq!(
                told_by_a_compositor_that_answers(reply),
                Err(refusal.to_string()),
                "{reply}"
            );
        }
    }

    #[test]
    fn a_reply_that_is_not_an_object_is_a_refusal_with_no_reason() {
        for reply in [
            "[]",
            r#"["ok"]"#,
            r#"["ok","not now"]"#,
            r#"[{"reply":"ok"}]"#,
            r#""ok""#,
            r#""reply""#,
            "true",
            "false",
            "null",
            "0",
            "1.5",
        ] {
            assert_eq!(
                told_by_a_compositor_that_answers(reply),
                Err(NO_REASON.to_string()),
                "{reply}"
            );
        }
    }

    #[test]
    fn a_reply_that_is_not_json_is_the_readers_error() {
        for (says, error) in [
            (b"\0\0\0\x00".as_slice(), "EOF while parsing a value at line 1 column 0"),
            (b"\0\0\0\x02ok", "expected value at line 1 column 1"),
            (
                b"\0\0\0\x0d{\"reply\":\"ok\"",
                "EOF while parsing an object at line 1 column 13",
            ),
            (
                b"\0\0\0\x10{\"reply\":\"ok\"} x",
                "trailing characters at line 1 column 16",
            ),
            (
                b"\0\0\0\x1c{\"reply\":\"ok\"}{\"reply\":\"ok\"}",
                "trailing characters at line 1 column 15",
            ),
            (
                b"\0\0\0\x0e{\"reply\":\"o\xff\"}",
                "invalid unicode code point at line 1 column 12",
            ),
            (b"\0\0\0\x0c{reply:\"ok\"}", "key must be a string at line 1 column 2"),
        ] {
            assert_eq!(
                told_by_a_compositor_that_says(says),
                Err(error.to_string()),
                "{}",
                String::from_utf8_lossy(says)
            );
        }
    }

    #[test]
    fn a_compositor_that_closes_before_its_whole_reply_or_sends_one_too_long_is_the_readers_error() {
        for (says, error) in [
            (b"".as_slice(), "peer closed the connection"),
            (b"\0\0", "peer closed the connection"),
            (b"\0\0\0\x0e{\"reply\":", "peer closed the connection"),
            (b"\0\0\x10\x01", "frame too long (4097 bytes, limit 4096)"),
        ] {
            assert_eq!(
                told_by_a_compositor_that_says(says),
                Err(error.to_string()),
                "{}",
                String::from_utf8_lossy(says)
            );
        }
    }

    #[test]
    fn the_request_and_the_reply_are_the_messages_of_fulcrums_unlock_authority_contract() {
        for (op, (file, request)) in [
            ("lock", authority_contract!("lock.request")),
            ("unlock", authority_contract!("unlock.request")),
        ] {
            assert_eq!(
                serde_json::to_value(AuthorityRequest { op }).unwrap(),
                serde_json::from_str::<Value>(request).unwrap(),
                "{file}"
            );
            assert_eq!(
                serde_json::to_string(&AuthorityRequest { op }).unwrap(),
                format!("{{\"op\":\"{op}\"}}")
            );
        }
        for (file, reply) in [authority_contract!("lock.reply"), authority_contract!("unlock.reply")] {
            assert_eq!(
                serde_json::from_str::<AuthorityReply>(reply).unwrap(),
                AuthorityReply::Done,
                "{file}"
            );
        }
        let (file, refused) = authority_contract!("error.reply");
        let why = serde_json::from_str::<Value>(refused).unwrap()["message"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!why.is_empty());
        assert_eq!(
            serde_json::from_str::<AuthorityReply>(refused).unwrap(),
            AuthorityReply::Refused(Some(why)),
            "{file}"
        );
        assert_eq!(
            serde_json::from_str::<AuthorityReply>(r#"{"reply":"error","message":""}"#).unwrap(),
            AuthorityReply::Refused(None)
        );
        assert_eq!(
            serde_json::from_str::<AuthorityReply>("[]").unwrap(),
            AuthorityReply::Refused(None)
        );
        assert!(serde_json::from_str::<AuthorityReply>(r#"{"reply":"ok""#).is_err());
    }

    #[test]
    fn the_longest_reply_the_helper_reads_is_read() {
        let message = format!(r#"{{"reply":"error","message":"{}"}}"#, "n".repeat(4096 - 30));
        assert_eq!(message.len(), 4096);
        let reply: &'static str = Box::leak(message.into_boxed_str());
        assert_eq!(told_by_a_compositor_that_answers(reply), Err("n".repeat(4096 - 30)));
    }

    #[test]
    fn the_helper_reads_the_request_and_sends_every_reply_of_the_unlock_sockets_contract() {
        let (request_file, request) = unlock_contract!("unlock.request");
        let request: Value = serde_json::from_str(request).unwrap();
        let password = request[PASSWORD_FIELD].as_str().unwrap();
        let as_sent = format!("{request}\n");
        let cut_short = request.to_string();
        let too_long = format!("{}\n", json!({ PASSWORD_FIELD: "x".repeat(line::MAX_REQUEST) }));
        let mut read = std::collections::BTreeSet::from([request_file]);

        for ((reply_file, reply), peer, line, stored, compositor_refusal) in [
            (
                unlock_contract!("unlocked.reply"),
                SHELL_UID,
                as_sent.as_str(),
                password,
                None,
            ),
            (
                unlock_contract!("wrong-password.reply"),
                SHELL_UID,
                as_sent.as_str(),
                "another password",
                None,
            ),
            (
                unlock_contract!("not-the-shell.reply"),
                SHELL_UID + 1,
                as_sent.as_str(),
                password,
                None,
            ),
            (
                unlock_contract!("not-only-a-password.reply"),
                SHELL_UID,
                "{}\n",
                password,
                None,
            ),
            (
                unlock_contract!("not-an-object.reply"),
                SHELL_UID,
                "[]\n",
                password,
                None,
            ),
            (
                unlock_contract!("request-cut-short.reply"),
                SHELL_UID,
                cut_short.as_str(),
                password,
                None,
            ),
            (
                unlock_contract!("request-too-long.reply"),
                SHELL_UID,
                too_long.as_str(),
                password,
                None,
            ),
            (
                unlock_contract!("compositor-refused.reply"),
                SHELL_UID,
                as_sent.as_str(),
                password,
                Some(refusal_of_a_compositor_that_gives_no_message()),
            ),
        ] {
            let mut fake = Fake::new(stored);
            fake.compositor_refusal = compositor_refusal;
            let (sent, matched) = answer(peer, SHELL_UID, &mut line.as_bytes(), &mut fake);
            assert_eq!(
                serde_json::to_value(&sent).unwrap(),
                serde_json::from_str::<Value>(reply).unwrap(),
                "{reply_file}"
            );
            let unlocks = reply_file == "unlocked.reply.json";
            assert_eq!(sent.ok, unlocks, "{reply_file}");
            assert_eq!(
                matched.as_ref().map(Password::as_str),
                unlocks.then_some(password),
                "{reply_file}"
            );
            read.insert(reply_file);
        }

        let held: std::collections::BTreeSet<String> = std::fs::read_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../libs/crowbar-ipc/fixtures/unlock/"
        ))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| file != "README.md")
        .collect();
        assert_eq!(held, read.into_iter().map(str::to_string).collect());
    }
}
