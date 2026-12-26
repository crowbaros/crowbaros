// SPDX-License-Identifier: MIT
//! A picture file drawn by the `crowbar` command in a process of its own. A
//! small SVG can take minutes or all of the memory, so that process limits
//! itself, and it ends once nobody waits for it.

use crate::error::ActionError;
use crowbar_protocol::describe::CROWBAR_PROGRAM;
use rustix::process::{Resource, Rlimit, Signal, set_parent_process_death_signal, setrlimit};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The words of the `crowbar` command that draws the file on its input for
/// [`draw`]. It is no action: nothing but [`draw`] runs it.
pub const COMMAND: [&str; 2] = ["vendor-apps", "draw-icon"];

const SECONDS: u64 = 20;
const MEMORY: u64 = 1 << 30;
const NO_CORE: u64 = 1;
const LONGEST_PATH: u64 = 4096;
const LONGEST_ANSWER: u64 = 4 << 20;
const LOOKS_AGAIN: Duration = Duration::from_millis(20);

/// What came of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Drawing {
    /// Its picture as a PNG.
    Drawn(Vec<u8>),
    /// Why it cannot be drawn, in words for the person.
    Refused(String),
    /// It took more than 20 seconds of processor time, or 1 GiB of memory.
    TooMuch,
}

/// Draws `file` in a process of its own, for as long as `goes_on` is true.
pub fn draw(file: &Path, goes_on: &dyn Fn() -> bool) -> Result<Drawing, ActionError> {
    let mut command = Command::new(CROWBAR_PROGRAM);
    command.args(COMMAND);
    draw_with(command, file, goes_on)
}

fn draw_with(mut command: Command, file: &Path, goes_on: &dyn Fn() -> bool) -> Result<Drawing, ActionError> {
    let could_not = |why: &str| ActionError::unavailable(format!("It could not be drawn: {why}"));
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| could_not(&e.to_string()))?;
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(file.as_os_str().as_bytes());
    }
    let output = child.stdout.take();
    let answer = std::thread::spawn(move || {
        let mut answer = Vec::new();
        let _ = output?.take(LONGEST_ANSWER).read_to_end(&mut answer);
        Some(answer)
    });
    let ended = loop {
        match child.try_wait() {
            Ok(None) if goes_on() => std::thread::sleep(LOOKS_AGAIN),
            Ok(Some(status)) => break status,
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(could_not("it was called off."));
            }
        }
    };
    if ended.signal().is_some() {
        return Ok(Drawing::TooMuch);
    }
    let answer = answer.join().ok().flatten().unwrap_or_default();
    serde_json::from_slice(&answer).map_err(|_| could_not("there was no answer."))
}

/// Carries out what [`draw`] asks of this process, with `draws` for the file.
/// It limits this process for good.
pub fn carry_out(draws: impl FnOnce(&Path) -> Result<Vec<u8>, String>) -> Result<(), ActionError> {
    let cannot = |what: &str, why: &dyn std::fmt::Display| ActionError::io(format!("Cannot {what}: {why}"));
    set_parent_process_death_signal(Some(Signal::KILL)).map_err(|e| cannot("end with its starter", &e))?;
    for (what, most) in [
        (Resource::Core, NO_CORE),
        (Resource::Cpu, SECONDS),
        (Resource::As, MEMORY),
    ] {
        let limit = Rlimit {
            current: Some(most),
            maximum: Some(most),
        };
        setrlimit(what, limit).map_err(|e| cannot("limit the drawing", &e))?;
    }
    let mut file = Vec::new();
    let read = io::stdin().lock().take(LONGEST_PATH).read_to_end(&mut file);
    read.map_err(|e| cannot("read what to draw", &e))?;
    let drawing = match draws(&PathBuf::from(OsString::from_vec(file))) {
        Ok(png) => Drawing::Drawn(png),
        Err(why) => Drawing::Refused(why),
    };
    serde_json::to_writer(io::stdout().lock(), &drawing).map_err(|e| cannot("answer", &e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use std::cell::Cell;

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    fn drawn_by(script: &str) -> Result<Drawing, ActionError> {
        draw_with(sh(script), Path::new("/home/alex/mine.svg"), &|| true)
    }

    #[test]
    fn the_file_is_named_to_another_process_and_its_picture_or_its_refusal_is_the_answer() {
        let drawn = drawn_by(r#"[ "$(cat)" = /home/alex/mine.svg ] && printf '{"drawn":[1,2]}'"#);
        assert_eq!(drawn.unwrap(), Drawing::Drawn(vec![1, 2]));
        let refused = drawn_by(r#"printf '{"refused":"It is a list."}'"#);
        assert_eq!(refused.unwrap(), Drawing::Refused("It is a list.".into()));
        assert_eq!(drawn_by("exit 2").unwrap_err().kind, ErrorKind::Unavailable);
    }

    #[test]
    fn a_process_that_goes_past_a_limit_is_told_from_one_that_fails() {
        assert_eq!(drawn_by("kill -KILL $$").unwrap(), Drawing::TooMuch);
    }

    #[test]
    fn the_drawing_ends_once_nobody_waits_for_it() {
        let asked = Cell::new(0);
        let goes_on = || asked.replace(asked.get() + 1) < 2;
        let ended = draw_with(sh("exec sleep 3600"), Path::new("/slow.svg"), &goes_on);
        assert_eq!(ended.unwrap_err().kind, ErrorKind::Unavailable);
        assert_eq!(asked.get(), 3);
    }
}
