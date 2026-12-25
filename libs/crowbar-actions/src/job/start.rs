// SPDX-License-Identifier: MIT
//! The start of a job in a process of its own, and the line between the two.
//!
//! The job says on its output, one JSON line each, that it has begun or why it
//! did not, and then that it runs: at the person's yes, or when it needs none.
//! Its starter writes `go` on its input to let it go on alone. An input that
//! closes before that, while the job changed nothing, calls it off, and its
//! ask goes with it.

use super::{JobRequest, Writer};
use crate::error::ActionError;
use crowbar_protocol::describe::CROWBAR_PROGRAM;
use rustix::process::{Signal, getpid, kill_process};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Set for a process that carries out a job for [`start`].
pub const JOB_ENV: &str = "CROWBAR_SOFTWARE_JOB";

const FIRST_LINE: Duration = Duration::from_secs(10);
const LAST_LINES: Duration = Duration::from_secs(5);
const GO: &str = "go\n";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Line {
    Begun(String),
    Error(ActionError),
    Running(bool),
}

/// What holds a job to its starter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tie {
    /// Nothing: its ask stays when the starter goes.
    Free,
    /// Until the person's yes: before it, the job ends with its starter, or
    /// when it does not run after this long.
    UntilYes(Duration),
}

/// How a start went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    /// The job, by its ID, goes on by itself.
    Alone(String),
    /// It was over before it ran, so its file says how.
    Over,
    /// The job, by its ID, had not run in time, so it was called off, and its
    /// ask with it.
    TakenBack(String),
}

/// Starts the `crowbar` command with `args` as a job, in a process group of
/// its own, so that neither a closed window or terminal nor the end of the
/// caller's group reaches it. It stays in the caller's control group, by which
/// the root helper tells a thread.
///
/// A `request` is handed to it as the first line of its input, where it reads
/// it with [`Tether::request`].
pub fn start(args: &[&str], request: Option<&JobRequest>, tie: Tie) -> Result<Started, ActionError> {
    let mut command = Command::new(CROWBAR_PROGRAM);
    command.args(args);
    start_as(command, request, tie)
}

pub(super) fn start_as(mut command: Command, request: Option<&JobRequest>, tie: Tie) -> Result<Started, ActionError> {
    let could_not = |why: String| ActionError::unavailable(format!("It could not start: {why}"));
    let mut child = command
        .env(JOB_ENV, "1")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| could_not(e.to_string()))?;
    let began = Instant::now();
    let mut input = child.stdin.take();
    let lines = child.stdout.take().map(lines_of);
    std::thread::spawn(move || child.wait());
    let (Some(lines), Some(mut hold)) = (lines, input.take()) else {
        return Err(could_not("it cannot be heard.".into()));
    };
    if let Some(request) = request {
        let line = serde_json::to_string(request).map_err(|e| ActionError::internal(e.to_string()))?;
        writeln!(hold, "{line}").map_err(|e| could_not(e.to_string()))?;
    }
    let id = match lines.recv_timeout(FIRST_LINE) {
        Ok(Line::Begun(id)) => id,
        Ok(Line::Error(error)) => return Err(error),
        Ok(Line::Running(_)) | Err(_) => return Err(could_not("it did not answer.".into())),
    };
    let Tie::UntilYes(patience) = tie else {
        let _ = hold.write_all(GO.as_bytes());
        return Ok(Started::Alone(id));
    };
    match lines.recv_timeout(patience.saturating_sub(began.elapsed())) {
        Ok(_) => {
            let _ = hold.write_all(GO.as_bytes());
            Ok(Started::Alone(id))
        }
        Err(RecvTimeoutError::Disconnected) => Ok(Started::Over),
        Err(RecvTimeoutError::Timeout) => {
            drop(hold);
            Ok(match lines.recv_timeout(LAST_LINES) {
                Ok(_) => Started::Alone(id),
                Err(_) => Started::TakenBack(id),
            })
        }
    }
}

fn lines_of(output: impl std::io::Read + Send + 'static) -> Receiver<Line> {
    let (heard, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Ok(line) = serde_json::from_str(&line)
                && heard.send(line).is_err()
            {
                return;
            }
        }
    });
    lines
}

/// The job's end of the line to its starter.
pub struct Tether(());

impl Tether {
    /// The line of this process, when [`start`] started it.
    pub fn of_this_process() -> Option<Self> {
        std::env::var_os(JOB_ENV)
            .is_some_and(|set| !set.is_empty())
            .then_some(Self(()))
    }

    /// What the starter asks for, where it hands that on the input.
    pub fn request(&self) -> Result<JobRequest, ActionError> {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| ActionError::io(format!("Cannot read what to do: {e}")))?;
        serde_json::from_str(&line).map_err(|e| ActionError::invalid_input(format!("Cannot read what to do: {e}")))
    }

    /// Tells the starter that the job has begun, and calls it off when the
    /// starter goes before it let go.
    pub fn begun<R: Serialize + Clone + Send + 'static>(&self, writer: &Arc<Writer<R>>) {
        say(&Line::Begun(writer.id()));
        let writer = Arc::clone(writer);
        std::thread::spawn(move || {
            let mut line = String::new();
            let let_go = std::io::stdin().lock().read_line(&mut line).is_ok() && line == GO;
            if !let_go {
                writer.while_it_can_stop(|| {
                    let _ = kill_process(getpid(), Signal::TERM);
                });
            }
        });
    }

    /// Tells the starter why there is no job.
    pub fn refused(&self, error: &ActionError) {
        say(&Line::Error(error.clone()));
    }

    /// Tells the starter that the job runs.
    pub fn running(&self) {
        say(&Line::Running(true));
    }
}

fn say(line: &Line) {
    if let Ok(line) = serde_json::to_string(line) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    }
}
