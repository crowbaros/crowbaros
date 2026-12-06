//! Starting a program the command has just written. Linux refuses to run a
//! file that any process holds open for writing (`ETXTBSY`), and a fork in
//! another thread copies every open file into its child until that child
//! runs its own program. `O_CLOEXEC`, which std sets, closes the copy only
//! then. So a program written and closed a moment ago can still be busy,
//! for as long as that other start takes: it is tried again, for a while.

use std::process::{Child, Command};
use std::time::Duration;

/// How many times a busy program is tried, and the longest wait between.
const TRIES: u32 = 20;
const LONGEST_WAIT: Duration = Duration::from_millis(100);

/// `command.spawn()`, tried again while the program is busy being written.
pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    let mut wait = Duration::from_millis(5);
    for _ in 1..TRIES {
        match command.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(LONGEST_WAIT);
            }
            other => return other,
        }
    }
    command.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_apps::testdir::TestDir;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_program_still_open_for_writing_is_started_once_it_is_closed() {
        let dir = TestDir::new();
        let program = dir.path().join("tool");
        let file = std::fs::File::create(&program).unwrap();
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // As a fork in another thread holds it, until that child starts.
        let error = Command::new(&program).spawn().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY), "{error}");
        let closer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(file);
        });
        let status = spawn(&mut Command::new(&program)).unwrap().wait().unwrap();
        assert!(status.success());
        closer.join().unwrap();
    }

    #[test]
    fn a_program_that_cannot_start_for_another_reason_fails_at_once() {
        let start = std::time::Instant::now();
        let error = spawn(&mut Command::new("/nonexistent/tool")).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(start.elapsed() < Duration::from_millis(50));
    }
}
