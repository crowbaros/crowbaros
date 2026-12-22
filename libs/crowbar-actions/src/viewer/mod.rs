// SPDX-License-Identifier: MIT
mod jump;
mod surface;
use crate::ActionError;
pub use crowbar_protocol::viewer::*;
pub use jump::{Highlight, JumpLocation, JumpRequest, JumpServer};
use std::{
    io::{Read as _, Write},
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::sync_channel,
    time::{Duration, Instant},
};
pub(crate) use surface::present_jump;
pub use surface::{bind_jump, inspect, jump_socket, launch_person, present, trim, validate_presentation};

/// How long Viewer is left to answer for stills: longer than it gives itself.
const STILLS_WAIT: Duration = STILLS_LIMIT.saturating_add(Duration::from_secs(2));
const EXIT_INTERVAL: Duration = Duration::from_millis(5);

fn invalid(message: &str) -> ActionError {
    ActionError::invalid_input(message)
}

pub fn seconds(value: &str) -> Result<f64, ActionError> {
    let error = || invalid("Use nonnegative seconds or [HH:]MM:SS with up to six fractional digits.");
    let (whole, fraction) = value.split_once('.').map_or((value, None), |(w, f)| (w, Some(f)));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if value.len() > 24 || fraction.is_some_and(|f| !digits(f) || f.len() > 6) {
        return Err(error());
    }
    let mut total = 0u64;
    for (i, part) in whole.split(':').enumerate() {
        if i > 2 || !digits(part) {
            return Err(error());
        }
        let n = part.parse::<u64>().map_err(|_| error())?;
        if i > 0 && (n >= 60 || part.len() != 2) {
            return Err(error());
        }
        total = total.checked_mul(60).and_then(|t| t.checked_add(n)).ok_or_else(error)?;
    }
    let seconds = total as f64
        + fraction
            .map_or(Ok(0.), |s| format!("0.{s}").parse::<f64>())
            .map_err(|_| error())?;
    if seconds > 9_000_000_000. {
        return Err(error());
    }
    Ok(seconds)
}

fn path(value: &str) -> Result<(), ActionError> {
    if !Path::new(value).is_absolute() || value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(invalid(
            "Provide an absolute local path up to 4096 bytes without control characters.",
        ));
    }
    Ok(())
}

fn query(value: &str) -> Result<(), ActionError> {
    if value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(invalid(
            "Provide a nonempty query up to 512 bytes without control characters.",
        ));
    }
    Ok(())
}

fn page_number(n: u32) -> Result<(), ActionError> {
    if !(1..=2000).contains(&n) {
        return Err(invalid("Choose a page from 1 to 2000."));
    }
    Ok(())
}

pub fn validate_read(request: &Read) -> Result<(), ActionError> {
    let (input, output) = match request {
        Read::Info(a) => (&a.path, None),
        Read::Frame(a) => {
            seconds(&a.at)?;
            (&a.path, Some(&a.output))
        }
        Read::Page(a) => {
            page_number(a.page)?;
            if a.dpi.is_some_and(|dpi| !(36..=432).contains(&dpi)) {
                return Err(invalid("Choose a DPI from 36 to 432."));
            }
            if let Some([x, y, w, h]) = a.region
                && (w == 0
                    || h == 0
                    || w > 4096
                    || h > 4096
                    || x.saturating_add(w) > 16384
                    || y.saturating_add(h) > 16384)
            {
                return Err(invalid(
                    "Choose a nonempty region within the page, up to 4096 pixels per side.",
                ));
            }
            (&a.path, Some(&a.output))
        }
        Read::Text(a) => {
            if let Some(n) = a.page {
                page_number(n)?;
            }
            if let Some(q) = &a.search {
                if a.page.is_some() {
                    return Err(invalid("Choose either a page or a search."));
                }
                query(q)?;
            }
            (&a.path, None)
        }
        Read::Stills(a) => {
            if !(1..=MAX_STILLS).contains(&a.count) || !(1..=MAX_STILL_EDGE).contains(&a.edge) {
                return Err(ActionError::invalid_input(format!(
                    "Ask for 1 to {MAX_STILLS} stills of up to {MAX_STILL_EDGE} pixels.",
                )));
            }
            (&a.path, None)
        }
    };
    path(input)?;
    if let Some(output) = output {
        path(output)?;
        if Path::new(output)
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("png"))
        {
            return Err(invalid("Choose a new .png file."));
        }
    }
    Ok(())
}

/// The longest reply Viewer may give to a request.
pub fn reply_limit(request: &Read) -> usize {
    match request {
        Read::Stills(_) => MAX_STILLS_REPLY,
        Read::Info(_) | Read::Frame(_) | Read::Page(_) | Read::Text(_) => MAX_REPLY,
    }
}

pub fn read(request: Read) -> Result<Report, ActionError> {
    read_with(Command::new(VIEWER_PROGRAM), &request, None)
}

/// Pictures from a video, made by Viewer as `command` starts it. A Viewer that
/// does not answer is stopped a little after [`STILLS_LIMIT`].
pub fn stills(command: Command, args: StillsArgs) -> Result<Stills, ActionError> {
    stills_within(command, args, STILLS_WAIT)
}

fn stills_within(command: Command, args: StillsArgs, wait: Duration) -> Result<Stills, ActionError> {
    match read_with(command, &Read::Stills(args), Some(wait))? {
        Report::Stills(stills) => Ok(stills),
        _ => Err(ActionError::io("Viewer returned an invalid result.")),
    }
}

/// Kills a Viewer given a time, and what it started. They share a process group.
fn stop(child: &Child) {
    if let Some(group) = i32::try_from(child.id()).ok().and_then(rustix::process::Pid::from_raw) {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
}

/// Waits for Viewer to end, and stops it at `by`.
fn finish(child: &mut Child, by: Option<Instant>) -> std::io::Result<std::process::ExitStatus> {
    let Some(by) = by else { return child.wait() };
    while Instant::now() < by {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(EXIT_INTERVAL);
    }
    stop(child);
    child.wait()
}

fn read_with(mut command: Command, request: &Read, wait: Option<Duration>) -> Result<Report, ActionError> {
    validate_read(request)?;
    let limit = reply_limit(request);
    let bytes = serde_json::to_vec(request).map_err(|e| ActionError::internal(e.to_string()))?;
    let by = wait.map(|wait| Instant::now() + wait);
    if by.is_some() {
        command.process_group(0);
    }
    let mut child = command
        .arg(HEADLESS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ActionError::unavailable(format!("Cannot start Viewer: {e}")))?;
    let written = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(&bytes).is_ok());
    let (answer, answered) = sync_channel(1);
    if let Some(pipe) = child.stdout.take().filter(|_| written) {
        std::thread::spawn(move || {
            let mut reply = Vec::new();
            let read = pipe.take(limit as u64 + 1).read_to_end(&mut reply).is_ok() && reply.len() <= limit;
            let _ = answer.send(read.then_some(reply));
        });
    } else {
        drop(answer);
    }
    let reply = match by {
        Some(by) => answered.recv_timeout(by.saturating_duration_since(Instant::now())).ok(),
        None => answered.recv().ok(),
    }
    .flatten();
    if reply.is_none() {
        if by.is_some() {
            stop(&child);
        } else {
            let _ = child.kill();
        }
    }
    let status = finish(&mut child, by).map_err(|e| ActionError::io(e.to_string()))?;
    let Some(reply) = reply.filter(|_| status.success()) else {
        return Err(ActionError::io("Viewer could not finish reading the file."));
    };
    serde_json::from_slice::<Result<Report, ActionError>>(&reply)
        .map_err(|_| ActionError::io("Viewer returned an invalid result."))?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell script in Viewer's place, given `--headless` as `$0`. It reads its
    /// request first, as Viewer does.
    fn stand_in(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(format!("cat > /dev/null; {script}"));
        command
    }

    fn args() -> StillsArgs {
        StillsArgs {
            path: "/v.mp4".into(),
            count: 1,
            edge: 240,
        }
    }

    #[test]
    fn a_viewer_that_does_not_finish_is_stopped_with_all_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let pids = folder.path().join("pids");
        let answer = r#"echo '{"Ok":{"kind":"stills","stills":[]}}'"#;
        for script in [
            "sleep 60 & echo $! $$ > \"$PIDS\"; wait".to_owned(),
            format!("{answer}; exec >&-; sleep 60 & echo $! $$ > \"$PIDS\"; wait"),
        ] {
            let _ = std::fs::remove_file(&pids);
            let mut command = stand_in(&script);
            command.env("PIDS", &pids);
            let began = Instant::now();
            assert!(stills_within(command, args(), Duration::from_millis(500)).is_err());
            assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
            let started = std::fs::read_to_string(&pids).unwrap();
            assert_eq!(started.split_whitespace().count(), 2);
            for pid in started.split_whitespace() {
                let state = || std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
                while state()
                    .rsplit_once(") ")
                    .is_some_and(|(_, rest)| !rest.starts_with(['Z', 'X']))
                {
                    assert!(began.elapsed() < Duration::from_secs(5), "{pid} still runs");
                    std::thread::sleep(EXIT_INTERVAL);
                }
            }
        }
    }

    #[test]
    fn a_viewer_that_answers_in_time_is_heard_and_one_that_says_too_much_is_not() {
        let answer = r#"echo '{"Ok":{"kind":"stills","duration_ms":7,"stills":[]}}'"#;
        let found = stills_within(stand_in(answer), args(), Duration::from_secs(20)).unwrap();
        assert_eq!(found.duration_ms, Some(7));
        assert!(stills(stand_in("exec cat /dev/zero"), args()).is_err());
        assert!(stills(stand_in(&format!("{answer}; exit 1")), args()).is_err());
    }
}
