//! The person's password, for their own act as root off the desktop
//! (ADR 0054, README "Off the desktop").
//!
//! When the person's own act comes from a login, a text console or SSH, or
//! when Fulcrum is not there to ask, the root helper takes the person's
//! password at the caller's terminal instead of Fulcrum's yes. The caller
//! (`crowbar`) reads it with echo off and sends it in one password frame. The
//! helper checks it as `crowbar-unlock` does, with libcrypt against
//! `/etc/shadow`. An act takes [`PASSWORD_TRIES`] passwords at most, each
//! wrong one costs [`WRONG_PAUSE`], and only one password is checked at a
//! time on the whole machine, so more connections guess no faster.
//!
//! A thread's act never comes here: its word is Fulcrum's alone.
//!
//! The password is held only in a [`Secret`], zeroed when dropped, and is
//! never written to the log, sent to Fulcrum or Lever, or put in a reply.

use crate::unlock;
use crowbar_ipc::root_helper::PASSWORD_TRIES;
use crowbar_ipc::secret::Secret;
use std::sync::Mutex;
use std::time::Duration;

/// The wait after a wrong password, before the next is checked: as
/// `crowbar-unlock` and `pam_unix` wait.
pub const WRONG_PAUSE: Duration = Duration::from_secs(2);

/// How long the person has to type their password, as `sudo` gives.
pub const PASSWORD_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Held while one password is checked, and through the pause after a wrong
/// one: one check at a time on the whole machine.
static ONE_CHECK: Mutex<()> = Mutex::new(());

/// What a caller sent when asked for the password.
pub enum Taken {
    Password(Secret),
    /// It hung up: a cancel.
    Gone,
    /// No password came within [`PASSWORD_TIMEOUT`].
    TimedOut,
    /// It sent something other than one password frame.
    Malformed,
}

/// How taking the person's password for one act ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordWord {
    /// A password matched: the act may run.
    Right,
    /// [`PASSWORD_TRIES`] passwords were wrong.
    Wrong,
    /// The caller went before one matched: a cancel.
    Gone,
    /// No password came in time.
    TimedOut,
    /// The caller answered with something other than a password frame.
    Malformed,
}

/// How taking the person's password ended, and how many wrong ones came
/// first, so the log shows guessing however the caller left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taking {
    pub word: PasswordWord,
    pub wrong: u32,
}

impl Taking {
    /// The audit log's outcome for it, with the wrong passwords counted:
    /// `refused:wrong_password`, or one such as
    /// `cancelled:caller_disconnected_at_password:wrong=2`.
    pub fn outcome(&self, ran_ok: bool) -> String {
        let base = match self.word {
            PasswordWord::Right if ran_ok => "ok:password",
            PasswordWord::Right => return String::new(),
            PasswordWord::Wrong => return "refused:wrong_password".into(),
            PasswordWord::Gone => "cancelled:caller_disconnected_at_password",
            PasswordWord::TimedOut => "cancelled:password_timed_out",
            PasswordWord::Malformed => "error:not_a_password_frame",
        };
        if self.wrong == 0 {
            base.to_string()
        } else {
            format!("{base}:wrong={}", self.wrong)
        }
    }
}

/// Takes the person's password for one act: asks the caller through `take`
/// (with whether the last one was wrong), checks each with `matches`, and
/// pauses with `pause` after a wrong one, holding [`ONE_CHECK`] through each
/// check and its pause.
pub fn take_word(take: &mut dyn FnMut(bool) -> Taken, matches: &dyn Fn(&[u8]) -> bool, pause: &dyn Fn()) -> Taking {
    let mut wrong = 0;
    for tried in 0..PASSWORD_TRIES {
        let password = match take(tried > 0) {
            Taken::Password(password) => password,
            Taken::Gone => {
                return Taking {
                    word: PasswordWord::Gone,
                    wrong,
                };
            }
            Taken::TimedOut => {
                return Taking {
                    word: PasswordWord::TimedOut,
                    wrong,
                };
            }
            Taken::Malformed => {
                return Taking {
                    word: PasswordWord::Malformed,
                    wrong,
                };
            }
        };
        let _one = ONE_CHECK.lock().unwrap_or_else(|e| e.into_inner());
        if matches(password.as_bytes()) {
            return Taking {
                word: PasswordWord::Right,
                wrong,
            };
        }
        drop(password);
        wrong += 1;
        pause();
    }
    Taking {
        word: PasswordWord::Wrong,
        wrong,
    }
}

/// Whether `password` is the password `/etc/shadow`'s contents hold for
/// `account`, checked with libcrypt as the unlock helper checks it.
pub fn matches_shadow(shadow: &[u8], account: &str, password: &[u8]) -> bool {
    unlock::password_matches(password, unlock::shadow_hash(shadow, account).as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypt;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    fn secret(bytes: &[u8]) -> Secret {
        let mut secret = Secret::with_capacity(bytes.len());
        secret.extend_from_slice(bytes);
        secret
    }

    #[test]
    fn the_right_password_is_the_word_and_three_wrong_ones_refuse() {
        let typed = std::cell::RefCell::new(vec![&b"test-only-pw"[..], b"guess-2", b"guess-1"]);
        let asked = std::cell::RefCell::new(Vec::new());
        let pauses = AtomicUsize::new(0);
        let mut take = |wrong: bool| {
            asked.borrow_mut().push(wrong);
            Taken::Password(secret(typed.borrow_mut().pop().unwrap()))
        };
        let taking = take_word(&mut take, &|p| p == b"test-only-pw", &|| {
            pauses.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(
            taking,
            Taking {
                word: PasswordWord::Right,
                wrong: 2
            }
        );
        assert_eq!(taking.outcome(true), "ok:password:wrong=2");
        assert_eq!(asked.into_inner(), vec![false, true, true]);
        assert_eq!(pauses.load(Ordering::Relaxed), 2);

        let taken = AtomicUsize::new(0);
        let mut take = |_| {
            taken.fetch_add(1, Ordering::Relaxed);
            Taken::Password(secret(b"guess"))
        };
        let taking = take_word(&mut take, &|p| p == b"test-only-pw", &|| {});
        assert_eq!(taking.word, PasswordWord::Wrong);
        assert_eq!(taking.outcome(false), "refused:wrong_password");
        assert_eq!(taken.load(Ordering::Relaxed), PASSWORD_TRIES as usize);
    }

    #[test]
    fn a_caller_that_goes_or_sends_no_password_frame_ends_it_with_no_pause() {
        let pauses = AtomicUsize::new(0);
        let pause = || {
            pauses.fetch_add(1, Ordering::Relaxed);
        };
        assert_eq!(
            take_word(&mut |_| Taken::Gone, &|_| true, &pause).word,
            PasswordWord::Gone
        );
        assert_eq!(
            take_word(&mut |_| Taken::Malformed, &|_| true, &pause).outcome(false),
            "error:not_a_password_frame"
        );
        assert_eq!(
            take_word(&mut |_| Taken::TimedOut, &|_| true, &pause).outcome(false),
            "cancelled:password_timed_out"
        );
        let mut first = true;
        let mut take = |_| {
            if std::mem::take(&mut first) {
                Taken::Password(secret(b"guess"))
            } else {
                Taken::Gone
            }
        };
        // A caller that guesses and then hangs up leaves its guess counted.
        let taking = take_word(&mut take, &|_| false, &pause);
        assert_eq!(
            taking.outcome(false),
            "cancelled:caller_disconnected_at_password:wrong=1"
        );
        assert_eq!(pauses.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn one_password_is_checked_at_a_time_on_the_whole_machine() {
        // Two callers' wrong passwords, at once: their checks and pauses
        // never overlap, so two connections guess no faster than one.
        let spans = Arc::new(Mutex::new(Vec::new()));
        let callers: Vec<_> = (0..2)
            .map(|_| {
                let spans = Arc::clone(&spans);
                std::thread::spawn(move || {
                    let mut take = |_| Taken::Password(secret(b"guess"));
                    let matches = |_: &[u8]| {
                        spans.lock().unwrap().push((Instant::now(), true));
                        false
                    };
                    let pause = || {
                        std::thread::sleep(Duration::from_millis(40));
                        spans.lock().unwrap().push((Instant::now(), false));
                    };
                    take_word(&mut take, &matches, &pause)
                })
            })
            .collect();
        for caller in callers {
            assert_eq!(caller.join().unwrap().word, PasswordWord::Wrong);
        }
        let mut spans = spans.lock().unwrap().clone();
        spans.sort_by_key(|(at, _)| *at);
        // Each check is followed by its own pause before any other check.
        let kinds: Vec<bool> = spans.iter().map(|(_, check)| *check).collect();
        assert_eq!(kinds, [true, false].repeat(2 * PASSWORD_TRIES as usize));
    }

    #[test]
    fn the_password_is_checked_against_the_persons_line_of_shadow() {
        let stored = crypt::hash(b"test-only-pw").unwrap();
        let mut shadow = b"root:!:20000::::::\ncrowbar:".to_vec();
        shadow.extend_from_slice(&stored);
        shadow.extend_from_slice(b":20000:0:99999:7:::\nother:*:20000::::::\n");
        assert!(matches_shadow(&shadow, "crowbar", b"test-only-pw"));
        assert!(!matches_shadow(&shadow, "crowbar", b"wrong"));
        assert!(!matches_shadow(&shadow, "root", b""));
        assert!(!matches_shadow(&shadow, "other", b""));
        assert!(!matches_shadow(&shadow, "nobody", b"test-only-pw"));
    }
}
