use crate::{crypt, sys};
use crowbar_ipc::secret::wipe;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const WRONG_PAUSE: Duration = Duration::from_secs(2);

pub(crate) const MAX_PASSWORD: usize = 1024;

static ONE_ATTEMPT: Mutex<()> = Mutex::new(());

pub(crate) struct Password(String);

impl From<String> for Password {
    fn from(typed: String) -> Self {
        Self(typed)
    }
}

impl Password {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        wipe(&mut bytes);
    }
}

pub(crate) fn matches(password: &Password, stored: Option<&[u8]>, pause: impl FnOnce()) -> bool {
    let _one_attempt = ONE_ATTEMPT.lock().unwrap_or_else(PoisonError::into_inner);
    let matches = password.as_str().chars().count() <= MAX_PASSWORD
        && crypt::password_matches(password.as_str().as_bytes(), stored);
    if !matches {
        pause();
    }
    matches
}

pub(crate) fn stored_hash() -> Option<Vec<u8>> {
    let person = sys::account_by_uid(crate::PERSON_UID).ok()??;
    crypt::shadow_hash(&std::fs::read("/etc/shadow").ok()?, &person.name)
}

pub(crate) fn pause() {
    std::thread::sleep(WRONG_PAUSE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn one_attempt_waits_out_the_pause_of_another_wherever_each_was_typed() {
        let stored = crypt::hash(b"crowbar");
        let paused = AtomicBool::new(false);
        let (started, wait) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let wrong = Password::from("wrong".to_string());
                assert!(!matches(&wrong, stored.as_deref(), || {
                    started.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                    paused.store(true, Ordering::Release);
                }));
            });
            wait.recv().unwrap();
            let right = Password::from("crowbar".to_string());
            assert!(matches(&right, stored.as_deref(), || panic!(
                "the right password costs a pause"
            )));
            assert!(paused.load(Ordering::Acquire));
        });
    }
}
