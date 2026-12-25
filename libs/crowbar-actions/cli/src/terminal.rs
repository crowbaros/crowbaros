// SPDX-License-Identifier: MIT
//! Taking the person's password at the controlling terminal, as `sudo` does,
//! for the person's own act as root off the desktop.
//!
//! The root helper decides when an act takes a password, and checks it. This
//! module shows the person the exact act, reads what they type on
//! `/dev/tty` with nothing echoed, and hands it on in a [`Secret`]: a buffer
//! that never moves and is zeroed when dropped.
//!
//! A [`PasswordTerminal`] holds the terminal quiet (echo, line editing, and
//! keyboard signals off) for the whole exchange with the root helper, the
//! pause after a wrong password included, and puts it back as it was when
//! dropped, with what was typed and not read dropped too, so no part of a
//! password reaches the shell. While it does, a `SIGTERM`, `SIGHUP`,
//! `SIGQUIT`, or `SIGINT` sent from elsewhere ends the prompt, or the wait
//! for the root helper's answer, rather than the program, so the terminal is
//! put back first; [`reraise_caught_signal`] then lets the signal end the
//! program as it would have. The signal's handler writes to a pipe that
//! every wait watches, so a signal that comes just before a wait still ends
//! it. It reads one byte at a time, watching the root helper's socket as it
//! does, so the helper giving up ends the prompt too.
//!
//! The passphrase of a Wi-Fi network is asked for the same way, with no root
//! helper to watch.

use crowbar_actions::network::{PassphraseAnswer, PassphrasePort};
use crowbar_actions::root_helper::{PasswordAnswer, PasswordPrompt, PasswordSource, Waited, thread_id_from_env};
use crowbar_actions::text::printable;
use crowbar_ipc::root_helper::MAX_PASSWORD_BYTES;
use crowbar_ipc::secret::{Secret, wipe};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use rustix::termios::{self, LocalModes, OptionalActions, QueueSelector, SpecialCodeIndex, Termios};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicI32, Ordering};

/// Registers the controlling terminal as the root helper's password source.
pub(crate) struct TerminalPasswordSource;

impl PasswordSource for TerminalPasswordSource {
    fn prompt(&self) -> Box<dyn PasswordPrompt> {
        Box::new(TerminalPrompt::default())
    }
}

/// The controlling terminal, held quiet from the first prompt until the root
/// helper says something else, so echo stays off while it checks a password.
#[derive(Default)]
struct TerminalPrompt {
    terminal: Option<PasswordTerminal>,
}

impl PasswordPrompt for TerminalPrompt {
    fn ask(&mut self, act: &str, account: &str, wrong: bool, helper: BorrowedFd<'_>) -> PasswordAnswer {
        if self.terminal.is_none() {
            self.terminal = PasswordTerminal::open();
        }
        match &mut self.terminal {
            Some(terminal) => terminal.ask(act, account, wrong, helper),
            None => PasswordAnswer::NoTerminal,
        }
    }

    fn wait_for_helper(&mut self, helper: BorrowedFd<'_>) -> Waited {
        match &mut self.terminal {
            Some(terminal) => terminal.wait_for(helper),
            None => Waited::Helper,
        }
    }

    fn done(&mut self) {
        self.terminal = None;
    }
}

/// Asks for a Wi-Fi network's passphrase at the controlling terminal. A
/// thread's own act is never asked there, since no person may be watching it.
pub(crate) struct TerminalPassphrase;

impl PassphrasePort for TerminalPassphrase {
    fn ask(&self, ssid: &str) -> PassphraseAnswer {
        if thread_id_from_env().is_some() {
            return PassphraseAnswer::NoTerminal;
        }
        PasswordTerminal::open().map_or(PassphraseAnswer::NoTerminal, |mut terminal| {
            terminal.ask_passphrase(ssid)
        })
    }
}

const CTRL_C: u8 = 0x03;
const CTRL_D: u8 = 0x04;
const BACKSPACE: u8 = 0x08;
const CTRL_U: u8 = 0x15;
const DELETE: u8 = 0x7f;

/// The password as it is typed, held only in a [`Secret`].
struct LineEditor {
    password: Secret,
}

/// What one byte typed did.
enum Fed {
    More,
    Enter,
    Cancel,
}

impl LineEditor {
    fn new() -> Self {
        Self {
            password: Secret::with_capacity(MAX_PASSWORD_BYTES),
        }
    }

    /// Enter ends the password, `Backspace` takes off the last character, `Ctrl+U`
    /// all of them, and `Ctrl+C`, or `Ctrl+D` on an empty line, cancels.
    /// Bytes past [`MAX_PASSWORD_BYTES`] are dropped.
    fn feed(&mut self, byte: u8) -> Fed {
        match byte {
            b'\r' | b'\n' => Fed::Enter,
            CTRL_C => Fed::Cancel,
            CTRL_D if self.password.is_empty() => Fed::Cancel,
            CTRL_D => Fed::More,
            BACKSPACE | DELETE => {
                // Pop UTF-8 continuation bytes so backspace removes one whole character.
                while let Some(&last) = self.password.as_bytes().last() {
                    self.password.pop();
                    if !(0x80..=0xbf).contains(&last) {
                        break;
                    }
                }
                Fed::More
            }
            CTRL_U => {
                self.password.clear();
                Fed::More
            }
            other => {
                // Too long a password is kept to its first bytes, and is wrong.
                let _ = self.password.push(other);
                Fed::More
            }
        }
    }
}

/// Reads one password from `input`, one byte at a time, as the person types
/// it with echo off ([`LineEditor::feed`]); the end of input cancels. Every
/// byte read is held only in the [`Secret`] returned, or in one that is
/// zeroed.
#[cfg(test)]
fn read_password(input: &mut impl Read) -> io::Result<PasswordAnswer> {
    let mut editor = LineEditor::new();
    let mut byte = [0u8; 1];
    let answer = loop {
        let read = match input.read(&mut byte) {
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                wipe(&mut byte);
                return Err(e);
            }
        };
        if read == 0 {
            break PasswordAnswer::Cancelled;
        }
        match editor.feed(byte[0]) {
            Fed::More => {}
            Fed::Enter => break PasswordAnswer::Password(editor.password),
            Fed::Cancel => break PasswordAnswer::Cancelled,
        }
    };
    wipe(&mut byte);
    Ok(answer)
}

/// What the terminal shows before the person types: the exact act, as an ask
/// would show it, and whose password it takes.
fn prompt_text(act: &str, account: &str, wrong: bool) -> String {
    let mut text = String::new();
    if wrong {
        text.push_str("Wrong password.\n");
    } else {
        text.push_str("This act as root takes your password:\n");
        for line in act.lines() {
            text.push_str("  ");
            text.push_str(line);
            text.push('\n');
        }
    }
    let _ = write!(text, "Password for {account}: ");
    text
}

/// The signals that end the prompt, and then the program, while the
/// terminal is quiet. With keyboard signals off, these come from elsewhere.
const CAUGHT_SIGNALS: [libc::c_int; 4] = [libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT, libc::SIGINT];

/// The last signal caught while a [`PasswordTerminal`] held the terminal,
/// or 0.
static CAUGHT: AtomicI32 = AtomicI32::new(0);

/// The pipe end a caught signal writes to, so a wait sees it however close
/// to the wait it came, or -1.
static WAKE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn note_signal(signal: libc::c_int) {
    // An atomic store and a write(2): both safe in a signal handler.
    CAUGHT.store(signal, Ordering::SeqCst);
    let wake = WAKE.load(Ordering::SeqCst);
    if wake >= 0 {
        let byte = 1u8;
        // SAFETY: `wake` is a live non-blocking pipe kept open while >= 0; `byte` is live; saved `errno` is restored.
        unsafe {
            let errno = *libc::__errno_location();
            libc::write(wake, (&raw const byte).cast(), 1);
            *libc::__errno_location() = errno;
        }
    }
}

/// The signal caught while the terminal was held quiet, if any.
pub(crate) fn caught_signal() -> Option<i32> {
    match CAUGHT.load(Ordering::SeqCst) {
        0 => None,
        signal => Some(signal),
    }
}

/// Ends the program by the signal caught while the terminal was held quiet,
/// as that signal would have, once the terminal is back as it was. Does
/// nothing when none was caught.
pub(crate) fn reraise_caught_signal() {
    if let Some(signal) = caught_signal() {
        // SAFETY: `signal` and `raise` are plain syscalls on this process with no pointers passed.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }
}

/// The handlers [`CAUGHT_SIGNALS`] had, put back when dropped, and the pipe
/// the new ones wake waits through.
pub(crate) struct CaughtSignals {
    old: Vec<(libc::c_int, libc::sigaction)>,
    wake_read: OwnedFd,
    _wake_write: OwnedFd,
}

impl CaughtSignals {
    pub(crate) fn catch() -> Option<Self> {
        use rustix::pipe::{PipeFlags, pipe_with};
        let (wake_read, wake_write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK).ok()?;
        WAKE.store(wake_write.as_raw_fd(), Ordering::SeqCst);
        let mut old = Vec::with_capacity(CAUGHT_SIGNALS.len());
        for signal in CAUGHT_SIGNALS {
            // SAFETY: zeroed sigaction with empty mask; `note_signal` is async-signal-safe and no SA_RESTART lets poll return EINTR.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = note_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
                libc::sigemptyset(&mut action.sa_mask);
                let mut previous: libc::sigaction = std::mem::zeroed();
                if libc::sigaction(signal, &action, &mut previous) == 0 {
                    old.push((signal, previous));
                }
            }
        }
        Some(Self {
            old,
            wake_read,
            _wake_write: wake_write,
        })
    }
}

impl Drop for CaughtSignals {
    fn drop(&mut self) {
        for (signal, previous) in &self.old {
            // SAFETY: `previous` is the action `sigaction` gave back for it.
            unsafe {
                libc::sigaction(*signal, previous, std::ptr::null_mut());
            }
        }
        // The handlers are gone before the pipe they wrote to closes.
        WAKE.store(-1, Ordering::SeqCst);
    }
}

/// The controlling terminal, held quiet for one exchange with the root
/// helper, and put back as it was when dropped.
struct PasswordTerminal {
    tty: File,
    saved: Termios,
    signals: CaughtSignals,
}

impl PasswordTerminal {
    /// The controlling terminal, held quiet, or None when the program has
    /// none. `/dev/tty` is the controlling terminal whatever stdin and stdout
    /// are, so `crowbar … --json | jq` still asks there.
    fn open() -> Option<Self> {
        let tty = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_CLOEXEC)
            .open("/dev/tty")
            .ok()?;
        Self::on(tty)
    }

    /// `tty`, held quiet: echo, line editing, and keyboard signals off, and
    /// what was typed before dropped. The signals that would end the program
    /// end the prompt instead while it is held.
    fn on(tty: File) -> Option<Self> {
        let saved = termios::tcgetattr(&tty).ok()?;
        let signals = CaughtSignals::catch()?;
        let mut quiet = saved.clone();
        quiet.local_modes &= !(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG | LocalModes::IEXTEN);
        // Disable IXON flow control so Ctrl+S cannot freeze prompt output or cancel/restore.
        quiet.input_modes &= !termios::InputModes::IXON;
        quiet.special_codes[SpecialCodeIndex::VMIN] = 1;
        quiet.special_codes[SpecialCodeIndex::VTIME] = 0;
        termios::tcsetattr(&tty, OptionalActions::Flush, &quiet).ok()?;
        Some(Self { tty, saved, signals })
    }

    /// Asks for the password: drops what was typed before the prompt, shows
    /// the act and the prompt, and reads the password, until Enter, a
    /// cancel, a word from `helper`, or a caught signal.
    fn ask(&mut self, act: &str, account: &str, wrong: bool, helper: BorrowedFd<'_>) -> PasswordAnswer {
        self.prompt(&prompt_text(act, account, wrong), Some(helper))
    }

    /// Asks for the passphrase of the network named `ssid`, until Enter, a
    /// cancel, or a caught signal.
    fn ask_passphrase(&mut self, ssid: &str) -> PassphraseAnswer {
        match self.prompt(&format!("Passphrase for {}: ", printable(ssid)), None) {
            PasswordAnswer::Password(passphrase) => PassphraseAnswer::Passphrase(passphrase),
            PasswordAnswer::Interrupted => PassphraseAnswer::Interrupted,
            PasswordAnswer::NoTerminal => PassphraseAnswer::NoTerminal,
            PasswordAnswer::Cancelled | PasswordAnswer::HelperSpoke => PassphraseAnswer::Cancelled,
        }
    }

    fn prompt(&mut self, text: &str, helper: Option<BorrowedFd<'_>>) -> PasswordAnswer {
        // Discard typeahead typed before the prompt or while checking the previous attempt.
        let _ = termios::tcflush(&self.tty, QueueSelector::IFlush);
        if (&self.tty).write_all(text.as_bytes()).is_err() {
            return PasswordAnswer::NoTerminal;
        }
        let answer = self.read(helper);
        let _ = (&self.tty).write_all(b"\n");
        answer
    }

    fn read(&mut self, helper: Option<BorrowedFd<'_>>) -> PasswordAnswer {
        let mut editor = LineEditor::new();
        let mut byte = [0u8; 1];
        let answer = loop {
            if caught_signal().is_some() {
                break PasswordAnswer::Interrupted;
            }
            let mut fds = vec![
                PollFd::new(&self.tty, PollFlags::IN),
                PollFd::new(&self.signals.wake_read, PollFlags::IN),
            ];
            fds.extend(helper.map(|helper| PollFd::from_borrowed_fd(helper, PollFlags::IN)));
            match poll(&mut fds, None) {
                Ok(_) => {}
                Err(Errno::INTR) => continue,
                Err(_) => break PasswordAnswer::Cancelled,
            }
            if !fds[1].revents().is_empty() {
                break PasswordAnswer::Interrupted;
            }
            if fds.get(2).is_some_and(|helper| !helper.revents().is_empty()) {
                break PasswordAnswer::HelperSpoke;
            }
            let tty = fds[0].revents();
            if tty.intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL) && !tty.contains(PollFlags::IN) {
                break PasswordAnswer::Cancelled;
            }
            if !tty.contains(PollFlags::IN) {
                continue;
            }
            match (&self.tty).read(&mut byte) {
                Ok(0) => break PasswordAnswer::Cancelled,
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break PasswordAnswer::Cancelled,
            }
            match editor.feed(byte[0]) {
                Fed::More => {}
                Fed::Enter => break PasswordAnswer::Password(editor.password),
                Fed::Cancel => break PasswordAnswer::Cancelled,
            }
        };
        wipe(&mut byte);
        answer
    }

    /// Waits, with the terminal still quiet, for the root helper's answer to
    /// a password on `helper`. `Ctrl+C` typed meanwhile cancels; anything
    /// else typed is dropped.
    fn wait_for(&mut self, helper: BorrowedFd<'_>) -> Waited {
        let mut byte = [0u8; 1];
        let waited = loop {
            if caught_signal().is_some() {
                break Waited::Signal;
            }
            let mut fds = [
                PollFd::from_borrowed_fd(helper, PollFlags::IN),
                PollFd::new(&self.signals.wake_read, PollFlags::IN),
                PollFd::new(&self.tty, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Ok(_) => {}
                Err(Errno::INTR) => continue,
                Err(_) => break Waited::Helper,
            }
            if !fds[1].revents().is_empty() {
                break Waited::Signal;
            }
            // Check tty input before helper reply so an already-typed Ctrl+C still cancels.
            if fds[2].revents().contains(PollFlags::IN) {
                match (&self.tty).read(&mut byte) {
                    Ok(1) if byte[0] == CTRL_C => break Waited::Cancelled,
                    Ok(0) => break Waited::Cancelled,
                    Ok(_) => continue,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {}
                }
            } else if !fds[2].revents().is_empty() {
                break Waited::Cancelled;
            }
            if !fds[0].revents().is_empty() {
                break Waited::Helper;
            }
        };
        wipe(&mut byte);
        waited
    }

    /// The terminal itself, for tests that read its modes.
    #[cfg(test)]
    fn tty(&self) -> &File {
        &self.tty
    }
}

impl AsFd for PasswordTerminal {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.tty.as_fd()
    }
}

impl Drop for PasswordTerminal {
    fn drop(&mut self) {
        // Flush unread input on restore (before `signals` drops) so partial passwords never reach the shell.
        while let Err(Errno::INTR) = termios::tcsetattr(&self.tty, OptionalActions::Flush, &self.saved) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    /// Tests that hold a terminal quiet catch process-wide signals: one at a
    /// time, serialized with the vendor-app install step's signal-handler swaps.
    fn lock_signal_handlers() -> std::sync::MutexGuard<'static, ()> {
        crowbar_ipc::process::SIGNAL_HANDLER_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn typed(keys: &[u8]) -> PasswordAnswer {
        read_password(&mut &keys[..]).unwrap()
    }

    fn password(answer: PasswordAnswer) -> Secret {
        match answer {
            PasswordAnswer::Password(secret) => secret,
            other => panic!("expected a password, got {other:?}"),
        }
    }

    #[test]
    fn enter_ends_the_password_and_the_terminals_editing_keys_work() {
        assert_eq!(password(typed(b"test-only-pw\r")).as_bytes(), b"test-only-pw");
        assert_eq!(password(typed(b"test-only-pw\n")).as_bytes(), b"test-only-pw");
        assert_eq!(password(typed(b"\r")).as_bytes(), b"");
        assert_eq!(password(typed(b"tesx\x7ft\x08t-only\r")).as_bytes(), b"test-only");
        assert_eq!(password(typed(b"nope\x15test-only\r")).as_bytes(), b"test-only");
        assert_eq!(password(typed(b"ab\x04c\r")).as_bytes(), b"abc");
        assert_eq!(
            password(typed("pässwörd\r".as_bytes())).as_bytes(),
            "pässwörd".as_bytes()
        );
        let secret = password(typed("pä\x7fx\r".as_bytes()));
        assert_eq!(secret.as_bytes(), b"px");
        assert!(secret.backing_for_tests()[2..].iter().all(|b| *b == 0));
        assert_eq!(password(typed("p😀\x7fa\r".as_bytes())).as_bytes(), b"pa");
    }

    #[test]
    fn ctrl_c_ctrl_d_on_an_empty_line_and_the_end_of_input_cancel() {
        for keys in [&b"test-on\x03ly\r"[..], b"\x04", b"test-only", b""] {
            assert!(matches!(typed(keys), PasswordAnswer::Cancelled), "{keys:?}");
        }
    }

    #[test]
    fn a_byte_taken_off_or_a_line_cleared_leaves_nothing_behind() {
        let secret = password(typed(b"secretX\x7f\x7f\x7f\x7f\x7f\x7f\x7fok\r"));
        assert_eq!(secret.as_bytes(), b"ok");
        let backing = secret.backing_for_tests();
        assert!(backing[2..].iter().all(|b| *b == 0), "the bytes taken off are zeroed");
        let cleared = password(typed(b"secret\x15ok\r"));
        assert!(cleared.backing_for_tests()[2..].iter().all(|b| *b == 0));
    }

    #[test]
    fn a_password_too_long_is_kept_to_its_room_and_never_grows() {
        let mut keys = vec![b'a'; MAX_PASSWORD_BYTES + 10];
        keys.push(b'\r');
        let secret = password(typed(&keys));
        assert_eq!(secret.len(), MAX_PASSWORD_BYTES);
        assert_eq!(secret.capacity(), MAX_PASSWORD_BYTES);
    }

    #[test]
    fn the_prompt_shows_the_exact_act_and_whose_password_it_takes() {
        let act = "Install software\nPackages: tree\nCommand: /usr/bin/xbps-install -y -- tree";
        assert_eq!(
            prompt_text(act, "crowbar", false),
            "This act as root takes your password:\n  Install software\n  Packages: tree\n  Command: /usr/bin/xbps-install -y -- tree\nPassword for crowbar: "
        );
        assert_eq!(
            prompt_text(act, "crowbar", true),
            "Wrong password.\nPassword for crowbar: "
        );
    }

    /// A pseudo-terminal: the end the person types at, and the terminal
    /// `crowbar` holds.
    fn pty() -> (File, File) {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let tty = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_CLOEXEC)
            .open(std::ffi::OsStr::new(std::str::from_utf8(name.as_bytes()).unwrap()))
            .unwrap();
        (File::from(master), tty)
    }

    /// The modes that matter to a person typing at it.
    fn modes(tty: &File) -> (termios::InputModes, LocalModes, u8, u8) {
        let t = termios::tcgetattr(tty).unwrap();
        (
            t.input_modes,
            t.local_modes,
            t.special_codes[SpecialCodeIndex::VMIN],
            t.special_codes[SpecialCodeIndex::VTIME],
        )
    }

    fn wait_for_input(tty: &File) {
        let mut fds = [PollFd::new(tty, PollFlags::IN)];
        let timeout = rustix::event::Timespec { tv_sec: 20, tv_nsec: 0 };
        assert_eq!(
            poll(&mut fds, Some(&timeout)).unwrap(),
            1,
            "what was typed never arrived"
        );
    }

    /// Everything the terminal has shown so far.
    fn shown(master: &File) -> String {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let mut fds = [PollFd::new(master, PollFlags::IN)];
            let timeout = rustix::event::Timespec {
                tv_sec: 0,
                tv_nsec: 200_000_000,
            };
            if poll(&mut fds, Some(&timeout)).unwrap_or(0) == 0 {
                break;
            }
            match (&*master).read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn echo_is_off_through_the_exchange_and_the_terminal_comes_back_as_it_was() {
        let _one = lock_signal_handlers();
        let (master, tty) = pty();
        let before = modes(&tty);
        assert!(before.1.contains(LocalModes::ECHO), "a pty starts with echo on");
        let (_helper, helper_end) = UnixStream::pair().unwrap();
        (&master).write_all(b"typed-before").unwrap();
        let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        let quiet = modes(terminal.tty());
        assert!(
            !quiet
                .1
                .intersects(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG)
        );
        assert!(
            before.0.contains(termios::InputModes::IXON) && !quiet.0.contains(termios::InputModes::IXON),
            "no flow control while the prompt holds the terminal"
        );
        let typist = {
            let master = master.try_clone().unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                (&master).write_all(b"test-only-pw\r").unwrap();
            })
        };
        let answer = terminal.ask("Create a snapshot\nLabel: x", "crowbar", false, helper_end.as_fd());
        typist.join().unwrap();
        assert_eq!(password(answer).as_bytes(), b"test-only-pw");
        assert_eq!(modes(terminal.tty()), quiet);
        let screen = shown(&master);
        assert!(screen.contains("This act as root takes your password:"), "{screen:?}");
        assert!(screen.contains("Password for crowbar: "), "{screen:?}");
        assert!(!screen.contains("test-only-pw"), "nothing typed is echoed: {screen:?}");
        drop(terminal);
        assert_eq!(modes(&tty), before, "the terminal is back as it was");
    }

    #[test]
    fn a_cancel_or_a_word_from_the_root_helper_ends_the_prompt_and_the_terminal_comes_back() {
        let _one = lock_signal_handlers();
        let (master, tty) = pty();
        let before = modes(&tty);

        let (_helper, helper_end) = UnixStream::pair().unwrap();
        let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        let typist = {
            let master = master.try_clone().unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                (&master).write_all(b"half\x03").unwrap();
            })
        };
        let answer = terminal.ask("act", "crowbar", false, helper_end.as_fd());
        typist.join().unwrap();
        assert!(matches!(answer, PasswordAnswer::Cancelled), "{answer:?}");
        drop(terminal);
        assert_eq!(modes(&tty), before);

        let (helper, helper_end) = UnixStream::pair().unwrap();
        let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        let speaker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            (&helper).write_all(b"x").unwrap();
            helper
        });
        let answer = terminal.ask("act", "crowbar", false, helper_end.as_fd());
        drop(speaker.join().unwrap());
        assert!(matches!(answer, PasswordAnswer::HelperSpoke), "{answer:?}");
        drop(terminal);
        assert_eq!(modes(&tty), before);
    }

    #[test]
    fn a_networks_passphrase_is_typed_unseen_and_ctrl_c_or_a_signal_ends_the_prompt() {
        let _one = lock_signal_handlers();
        let ask = |keys: &'static [u8]| {
            let (master, tty) = pty();
            let before = modes(&tty);
            let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
            let typist = {
                let master = master.try_clone().unwrap();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(200));
                    if keys.is_empty() {
                        note_signal(libc::SIGTERM);
                    } else {
                        (&master).write_all(keys).unwrap();
                    }
                })
            };
            let answer = terminal.ask_passphrase("Home\u{1b}[2J");
            typist.join().unwrap();
            drop(terminal);
            assert_eq!(modes(&tty), before, "the terminal is back as it was");
            (answer, shown(&master))
        };
        let (answer, screen) = ask(b"test-only-pw\r");
        let PassphraseAnswer::Passphrase(typed) = answer else {
            panic!("expected a passphrase, got {answer:?}");
        };
        assert_eq!(typed.as_bytes(), b"test-only-pw");
        assert!(screen.contains("Passphrase for Home\\u{1b}[2J: "), "{screen:?}");
        assert!(!screen.contains("test-only-pw"), "nothing typed is echoed: {screen:?}");
        assert!(matches!(ask(b"half\x03").0, PassphraseAnswer::Cancelled));
        assert!(matches!(ask(b"").0, PassphraseAnswer::Interrupted));
        assert_eq!(caught_signal(), Some(libc::SIGTERM));
        CAUGHT.store(0, Ordering::SeqCst);
    }

    #[test]
    fn what_was_typed_and_not_read_never_reaches_the_shell() {
        let _one = lock_signal_handlers();
        let (master, tty) = pty();
        let terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        (&master).write_all(b"half-a-pass").unwrap();
        wait_for_input(&tty);
        drop(terminal);
        let mut fds = [PollFd::new(&tty, PollFlags::IN)];
        let timeout = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 200_000_000,
        };
        assert_eq!(poll(&mut fds, Some(&timeout)).unwrap(), 0, "nothing is left to read");
    }

    #[test]
    fn a_signal_just_before_a_wait_still_ends_it() {
        let _one = lock_signal_handlers();
        let (_master, tty) = pty();
        let before = modes(&tty);
        let (_helper, helper_end) = UnixStream::pair().unwrap();
        let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        // Clear CAUGHT after note_signal so only the wake pipe byte remains to interrupt the wait.
        note_signal(libc::SIGTERM);
        CAUGHT.store(0, Ordering::SeqCst);
        let answer = terminal.ask("act", "crowbar", false, helper_end.as_fd());
        assert!(matches!(answer, PasswordAnswer::Interrupted), "{answer:?}");
        assert_eq!(
            terminal.wait_for(helper_end.as_fd()),
            Waited::Signal,
            "the wait for the answer ends too"
        );
        drop(terminal);
        CAUGHT.store(0, Ordering::SeqCst);
        assert_eq!(modes(&tty), before);
    }

    #[test]
    fn the_wait_for_the_root_helpers_answer_ends_on_its_word_ctrl_c_or_a_signal() {
        let _one = lock_signal_handlers();
        let (master, tty) = pty();
        let (helper, helper_end) = UnixStream::pair().unwrap();
        let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        (&helper).write_all(b"x").unwrap();
        assert_eq!(
            terminal.wait_for(helper_end.as_fd()),
            Waited::Helper,
            "the helper's word ends the wait"
        );
        drop(terminal);

        let (_helper, helper_end) = UnixStream::pair().unwrap();
        let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        let typist = {
            let master = master.try_clone().unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                (&master).write_all(b"ab\x03").unwrap();
            })
        };
        assert_eq!(terminal.wait_for(helper_end.as_fd()), Waited::Cancelled);
        typist.join().unwrap();
        drop(terminal);

        let (helper, helper_end) = UnixStream::pair().unwrap();
        let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        (&master).write_all(b"\x03").unwrap();
        (&helper).write_all(b"x").unwrap();
        wait_for_input(terminal.tty());
        assert_eq!(terminal.wait_for(helper_end.as_fd()), Waited::Cancelled);
        drop(terminal);

        let (_helper, helper_end) = UnixStream::pair().unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
            // SAFETY: pthread_self has no preconditions.
            ready_tx.send(unsafe { libc::pthread_self() }).unwrap();
            terminal.wait_for(helper_end.as_fd())
        });
        let waiting = ready_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        // SAFETY: the waiting thread is alive and catches SIGHUP while holding the terminal.
        unsafe {
            libc::pthread_kill(waiting, libc::SIGHUP);
        }
        assert_eq!(waiter.join().unwrap(), Waited::Signal, "a signal ends the wait");
        assert_eq!(caught_signal(), Some(libc::SIGHUP));
        CAUGHT.store(0, Ordering::SeqCst);
    }

    #[test]
    fn a_terminal_that_hangs_up_while_the_helper_checks_cancels_the_wait() {
        let _one = lock_signal_handlers();
        let (master, tty) = pty();
        let (_helper, helper_end) = UnixStream::pair().unwrap();
        let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
        drop(master);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let waited = terminal.wait_for(helper_end.as_fd());
            done_tx.send(()).unwrap();
            drop(terminal);
            waited
        });
        assert!(
            done_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "the wait ends rather than spinning on a hung-up terminal"
        );
        assert_eq!(waiter.join().unwrap(), Waited::Cancelled);
    }

    #[test]
    fn a_signal_from_elsewhere_ends_the_prompt_and_the_terminal_comes_back_first() {
        let _one = lock_signal_handlers();
        let (_master, tty) = pty();
        let before = modes(&tty);
        let (_helper, helper_end) = UnixStream::pair().unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let asker = std::thread::spawn(move || {
            let mut terminal = PasswordTerminal::on(tty.try_clone().unwrap()).unwrap();
            // SAFETY: pthread_self has no preconditions.
            ready_tx.send(unsafe { libc::pthread_self() }).unwrap();
            let answer = terminal.ask("act", "crowbar", false, helper_end.as_fd());
            drop(terminal);
            (answer, modes(&tty))
        });
        let asking = ready_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        // SAFETY: the asking thread is alive, waiting at the prompt, and catches SIGTERM while it does.
        unsafe {
            libc::pthread_kill(asking, libc::SIGTERM);
        }
        let (answer, after) = asker.join().unwrap();
        assert!(matches!(answer, PasswordAnswer::Interrupted), "{answer:?}");
        assert_eq!(caught_signal(), Some(libc::SIGTERM));
        CAUGHT.store(0, Ordering::SeqCst);
        assert_eq!(after, before, "the terminal is back before the signal ends the program");
    }
}
