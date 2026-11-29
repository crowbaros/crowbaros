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
//! person's keyring, their secret store (ADR 0041), and is cleared. A keyring
//! that stays locked is logged, and leaves the desktop unlocked. Locking the
//! desktop leaves the keyring as it is.
//!
//! `crowbar-unlock lock` asks the compositor to lock, as the suspend hook
//! does. `crowbar-unlock hash PASSWORD` prints a hash for /etc/shadow, as the
//! image build sets the lab's password.

use crate::{crypt, keyring, launcher::app, request, sys};
use crowbar_ipc::{frames, line::zeroize_bytes};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

const SOCKET: &str = "/run/crowbar-unlock/socket";
const COMPOSITOR: &str = "/run/crowbar-trusted/unlock/compositor";
const SHELL: &str = "crowbar-shell";
const WRONG_PAUSE: Duration = Duration::from_secs(2);

pub const MAX_PASSWORD: usize = 1024;

/// What the helper asks of the system, so a test can stand in for it.
pub trait Authority {
    /// The person's password hash from /etc/shadow, or None when there is no
    /// person's account.
    fn stored_hash(&self) -> Option<Vec<u8>>;
    /// Sends `lock` or `unlock` to the compositor.
    fn tell_compositor(&mut self, op: &str) -> Result<(), String>;
    /// The wait after a wrong password, before the next is heard.
    fn pause(&mut self);
    /// Unlocks the person's keyring with the password that unlocked the
    /// desktop, or makes it with that password the first time.
    fn unlock_keyring(&mut self, password: &Password) -> Result<(), String>;
}

/// A password the shell sent, cleared from memory when dropped.
pub struct Password(String);

impl Password {
    /// The password, to check or to hand on.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        zeroize_bytes(&mut bytes);
    }
}

/// Whether the password matches the stored hash. A locked or empty field
/// matches nothing: `!`, `*`, or nothing at all.
pub fn password_matches(password: &str, stored: Option<&[u8]>) -> bool {
    match stored {
        Some(stored) if !stored.is_empty() && !stored.starts_with(b"!") && !stored.starts_with(b"*") => {
            crypt::matches(password, stored)
        }
        _ => false,
    }
}

/// The hash /etc/shadow's contents hold for this account.
pub fn shadow_hash(shadow: &[u8], account: &str) -> Option<Vec<u8>> {
    shadow.split(|&b| b == b'\n').find_map(|line| {
        let mut fields = line.split(|&b| b == b':');
        (fields.next()? == account.as_bytes())
            .then(|| fields.next())
            .flatten()
            .map(<[u8]>::to_vec)
    })
}

/// The password in one request line, which is cleared once read.
fn read_password(stream: &mut impl Read) -> Result<Password, String> {
    let mut line = request::read_line(stream, request::MAX_REQUEST)?;
    let parsed = request::parse_object(&line);
    zeroize_bytes(&mut line);
    let mut request = parsed?;
    let password = match request.remove("password") {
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
pub fn answer(
    peer: u32,
    shell_uid: u32,
    stream: &mut impl Read,
    authority: &mut impl Authority,
) -> (Value, Option<Password>) {
    if peer != shell_uid {
        return (request::refusal("Only the shell may ask to unlock"), None);
    }
    let password = match read_password(stream) {
        Ok(password) => password,
        Err(error) => return (request::refusal(error), None),
    };
    if password.as_str().chars().count() > MAX_PASSWORD
        || !password_matches(password.as_str(), authority.stored_hash().as_deref())
    {
        authority.pause();
        return (request::refusal("Wrong password"), None);
    }
    // The keyring opens only with the desktop: before an unlock, nothing
    // reads a secret, so a compositor that refuses leaves it locked too.
    match authority.tell_compositor("unlock") {
        Ok(()) => (json!({"ok": true}), Some(password)),
        Err(error) => (request::refusal(error), None),
    }
}

/// Unlocks the person's keyring with the password that matched, and logs
/// whether it did, never the password. A keyring that stays locked, as one
/// whose password is no longer the login's does, leaves the desktop as it is.
pub fn unlock_keyring_and_log(authority: &mut impl Authority, password: Password) {
    match authority.unlock_keyring(&password) {
        Ok(()) => println!("KEYRING unlocked"),
        Err(error) => println!("KEYRING stayed locked: {error}"),
    }
}

/// Answers one connection on the helper's socket, and logs whether it
/// unlocked.
pub fn serve_one(listener: &UnixListener, shell_uid: u32, authority: &mut impl Authority) {
    let Ok((mut connection, _)) = listener.accept() else {
        return;
    };
    let _ = connection.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = connection.set_write_timeout(Some(Duration::from_secs(2)));
    let (reply, password) = match sys::peer_uid(&connection) {
        Ok(peer) => answer(peer, shell_uid, &mut connection, authority),
        Err(error) => (request::refusal(error), None),
    };
    println!("UNLOCK ok={}", reply["ok"]);
    let _ = connection.write_all(format!("{reply}\n").as_bytes());
    // The shell has its answer before the keyring is unlocked.
    drop(connection);
    if let Some(password) = password {
        unlock_keyring_and_log(authority, password);
    }
}

/// The system itself: /etc/shadow, the compositor's unlock socket, a real
/// pause, and the person's keyring.
struct System;

impl Authority for System {
    fn stored_hash(&self) -> Option<Vec<u8>> {
        let person = sys::account_by_uid(crate::PERSON_UID).ok()??;
        shadow_hash(&std::fs::read("/etc/shadow").ok()?, &person.name)
    }
    fn tell_compositor(&mut self, op: &str) -> Result<(), String> {
        tell_compositor(Path::new(COMPOSITOR), op)
    }
    fn pause(&mut self) {
        std::thread::sleep(WRONG_PAUSE);
    }
    fn unlock_keyring(&mut self, password: &Password) -> Result<(), String> {
        let person = sys::require(sys::account_by_uid(crate::PERSON_UID), "for the person")?;
        let locale = app::system_locale(std::path::Path::new(app::LOCALE));
        // As the person, in the environment the launcher gives apps and the
        // session bus, so the daemon is as one the bus starts.
        let as_person = |program: &str| {
            let mut command = app::app_command(program, &person, &locale);
            sys::run_as(&mut command, &person).map_err(|e| e.to_string())?;
            Ok(command)
        };
        keyring::unlock(&as_person, password.as_str().as_bytes())
    }
}

/// The protocol version of the compositor's unlock socket that the helper
/// speaks (`compositor/README.md`, "The control channel").
const COMPOSITOR_VERSION: u32 = frames::VERSION_1;
/// The longest message the unlock helper reads from the compositor, in bytes.
const MAX_COMPOSITOR_MESSAGE: usize = 4096;

/// Sends `lock` or `unlock` to the compositor at `path`, and returns its
/// refusal, if any.
pub fn tell_compositor(path: &Path, op: &str) -> Result<(), String> {
    let reply = (|| -> std::io::Result<Value> {
        let mut connection = UnixStream::connect(path)?;
        connection.set_read_timeout(Some(Duration::from_secs(5)))?;
        connection.set_write_timeout(Some(Duration::from_secs(5)))?;
        frames::state_version(&mut connection, COMPOSITOR_VERSION, MAX_COMPOSITOR_MESSAGE)?;
        frames::write_frame(&mut connection, &json!({ "op": op }))?;
        frames::read_frame(&mut connection, MAX_COMPOSITOR_MESSAGE).map_err(std::io::Error::from)
    })()
    .map_err(|e| e.to_string())?;
    if reply["reply"] == "ok" {
        return Ok(());
    }
    Err(reply["message"]
        .as_str()
        .filter(|m| !m.is_empty())
        .unwrap_or("The compositor refused")
        .into())
}

/// `crowbar-unlock [lock | hash PASSWORD]`.
pub fn main(args: &[String]) -> Result<(), String> {
    match args {
        [] => {
            let shell = sys::require(sys::account_by_name(SHELL), SHELL)?;
            let listener = sys::listen_as(Path::new(SOCKET), 0, shell.gid).map_err(|e| e.to_string())?;
            loop {
                serve_one(&listener, shell.uid, &mut System);
            }
        }
        [op] if op == "lock" => tell_compositor(Path::new(COMPOSITOR), "lock"),
        [op, password] if op == "hash" => {
            let hashed = crypt::hash(password).ok_or("libcrypt made no hash")?;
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

    const SHELL_UID: u32 = 1001;

    /// Stands in for /etc/shadow, the compositor, the pause, and the keyring.
    struct Fake {
        stored: Option<Vec<u8>>,
        told: Vec<String>,
        pauses: usize,
        sleep: std::time::Duration,
        /// Each password the keyring was given.
        keyring: Vec<String>,
        /// What the keyring answers, and the compositor's refusal, if any.
        keyring_answer: Result<(), String>,
        compositor_refusal: Option<String>,
    }

    impl Fake {
        fn new(password: &str) -> Fake {
            Fake {
                stored: crypt::hash(password),
                told: vec![],
                pauses: 0,
                sleep: Default::default(),
                keyring: vec![],
                keyring_answer: Ok(()),
                compositor_refusal: None,
            }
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
        fn unlock_keyring(&mut self, password: &Password) -> Result<(), String> {
            self.keyring.push(password.as_str().into());
            self.keyring_answer.clone()
        }
    }

    /// Asks with one password, as the shell does, and unlocks the keyring
    /// after, as serve_one does.
    fn ask(fake: &mut Fake, password: &str) -> serde_json::Value {
        let line = format!("{}\n", json!({ "password": password }));
        let (reply, matched) = answer(SHELL_UID, SHELL_UID, &mut line.as_bytes(), fake);
        if let Some(matched) = matched {
            unlock_keyring_and_log(fake, matched);
        }
        reply
    }

    #[test]
    fn the_password_reaches_the_keyring_only_when_it_matched() {
        let mut fake = Fake::new("crowbar");
        ask(&mut fake, "wrong");
        ask(&mut fake, "");
        ask(&mut fake, &"x".repeat(MAX_PASSWORD + 1));
        assert!(fake.keyring.is_empty());
        assert_eq!(ask(&mut fake, "crowbar"), json!({"ok": true}));
        assert_eq!(fake.keyring, ["crowbar"]);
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
        assert_eq!(fake.keyring, ["crowbar"]);
    }

    /// Before an unlock, nothing reads a secret: a desktop the compositor
    /// kept locked keeps the keyring locked, though the password matched.
    #[test]
    fn the_keyring_stays_locked_when_the_compositor_refuses_the_unlock() {
        let mut fake = Fake::new("crowbar");
        fake.compositor_refusal = Some("not now".into());
        assert_eq!(ask(&mut fake, "crowbar"), json!({"ok": false, "error": "not now"}));
        assert!(fake.keyring.is_empty());
    }

    /// Over the socket, the shell has its answer before the keyring is
    /// unlocked, so a slow keyring never holds the desktop locked.
    #[test]
    fn over_its_socket_the_shell_is_answered_before_the_keyring_is_unlocked() {
        struct Slow(Fake, std::sync::mpsc::Receiver<()>);
        impl Authority for Slow {
            fn stored_hash(&self) -> Option<Vec<u8>> {
                self.0.stored_hash()
            }
            fn tell_compositor(&mut self, op: &str) -> Result<(), String> {
                self.0.tell_compositor(op)
            }
            fn pause(&mut self) {
                self.0.pause()
            }
            fn unlock_keyring(&mut self, password: &Password) -> Result<(), String> {
                // Waits until the shell has read its answer.
                self.1.recv().unwrap();
                self.0.unlock_keyring(password)
            }
        }
        let dir = crate::sys::tests::TempDir::new();
        let path = dir.0.join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let (answered, heard) = std::sync::mpsc::channel();
        let mut slow = Slow(Fake::new("crowbar"), heard);
        let asker = std::thread::spawn(move || {
            let reply = ask_socket(&path, "crowbar");
            answered.send(()).unwrap();
            reply
        });
        serve_one(&listener, crate::sys::uid(), &mut slow);
        assert_eq!(asker.join().unwrap(), Some(json!({"ok": true})));
        assert_eq!(slow.0.keyring, ["crowbar"]);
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
    fn a_locked_or_empty_account_matches_nothing() {
        let stored = crypt::hash("crowbar").unwrap();
        let locked = [b"!".as_slice(), &stored].concat();
        for stored in [Some(locked), Some(b"*".to_vec()), Some(vec![]), None] {
            assert!(!password_matches("crowbar", stored.as_deref()), "{stored:?}");
            assert!(!password_matches("", stored.as_deref()), "{stored:?}");
        }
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
            assert_eq!(reply["ok"], false, "{line}");
            assert_ne!(reply["error"], "Wrong password", "{line}");
        }
        let long = "x".repeat(MAX_PASSWORD + 1);
        assert_eq!(ask(&mut fake, &long), json!({"ok": false, "error": "Wrong password"}));
        let huge = format!("{}\n", json!({ "password": "x".repeat(request::MAX_REQUEST) }));
        assert_eq!(
            answer(SHELL_UID, SHELL_UID, &mut huge.as_bytes(), &mut fake).0["ok"],
            false
        );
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
            assert_eq!(reply, json!({"ok": false, "error": "Only the shell may ask to unlock"}));
        }
        assert!(fake.told.is_empty());
    }

    #[test]
    fn the_persons_hash_is_found_by_name_in_shadow() {
        let shadow = b"root:!:19000::::::\njim:$6$salt$hash:19000:0:99999:7:::\njimmy:*:1::::::\n";
        assert_eq!(shadow_hash(shadow, "jim").as_deref(), Some(b"$6$salt$hash".as_slice()));
        assert_eq!(shadow_hash(shadow, "jimmy").as_deref(), Some(b"*".as_slice()));
        assert_eq!(shadow_hash(shadow, "ji"), None);
        assert_eq!(shadow_hash(shadow, "alex"), None);
    }

    /// Asks a helper serving at `path` with one password, as the shell does.
    /// None when the helper hung up without a reply: a refused peer's request
    /// goes unread, and closing with it unread may reset the connection.
    fn ask_socket(path: &std::path::Path, password: &str) -> Option<serde_json::Value> {
        let mut stream = UnixStream::connect(path).unwrap();
        writeln!(stream, "{}", json!({ "password": password })).ok()?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply).ok()?;
        Some(serde_json::from_str(&reply).unwrap())
    }

    #[test]
    fn over_its_socket_the_helper_hears_one_attempt_at_a_time() {
        let dir = crate::sys::tests::TempDir::new();
        let path = dir.0.join("socket");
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
            serve_one(&listener, crate::sys::uid(), &mut fake);
        }
        let mut waits: Vec<_> = askers.into_iter().map(|a| a.join().unwrap()).collect();
        waits.sort_by_key(|(_, wait)| *wait);
        assert!(
            waits
                .iter()
                .all(|(reply, _)| reply.as_ref().unwrap()["error"] == "Wrong password")
        );
        // Each wrong password is paused for before the next is heard.
        assert!(waits[2].1 >= std::time::Duration::from_millis(900), "{waits:?}");
        assert_eq!(fake.pauses, 3);
    }

    /// Plays the compositor at its unlock socket for one connection: reads
    /// as many bytes as `hears`, checks them, and sends `says`, a step at a
    /// time. The bytes are those of the compositor's README.
    fn compositor(
        steps: Vec<(&'static [u8], &'static [u8])>,
    ) -> (crate::sys::tests::TempDir, std::thread::JoinHandle<()>) {
        let dir = crate::sys::tests::TempDir::new();
        let listener = UnixListener::bind(dir.0.join("compositor")).unwrap();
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
            assert_eq!(tell_compositor(&dir.0.join("compositor"), op), Ok(()));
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
            tell_compositor(&dir.0.join("compositor"), "unlock"),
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
            let told = tell_compositor(&dir.0.join("compositor"), "unlock");
            assert!(told.is_err(), "{:?}", String::from_utf8_lossy(says));
            assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
            served.join().unwrap();
        }
    }

    #[test]
    fn over_its_socket_the_helper_refuses_anyone_but_the_shell() {
        let dir = crate::sys::tests::TempDir::new();
        let path = dir.0.join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let mut fake = Fake::new("crowbar");
        let asker = std::thread::spawn(move || ask_socket(&path, "crowbar"));
        serve_one(&listener, crate::sys::uid() + 1, &mut fake);
        if let Some(reply) = asker.join().unwrap() {
            assert_eq!(reply, json!({"ok": false, "error": "Only the shell may ask to unlock"}));
        }
        assert!(fake.told.is_empty());
    }
}
