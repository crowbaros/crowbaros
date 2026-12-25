// SPDX-License-Identifier: MIT
//! The person's vendor-app update check: every 6 hours it asks the `crowbar`
//! command which installed vendor apps that do not update themselves have a
//! newer release, and offers them in one notification that opens Packages on
//! Vendor apps. It installs nothing.

#![forbid(unsafe_code)]

mod notice;
mod plan;

use crowbar_actions::vendor_apps::VendorAppCheckResult;
use plan::{Act, Plan};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often the service looks at its plan, so a check that came due while
/// the machine slept runs soon after it wakes.
const LOOK: Duration = Duration::from_secs(60);
/// How long a check may take before it is given up.
const CHECK_TIME: Duration = Duration::from_secs(5 * 60);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let state = state_file()?;
    let notices = notice::start();
    let mut plan = read_plan(&state);
    plan.restarted(now());
    keep(&state, &plan);
    loop {
        if let Some(went) = notices.went() {
            told(&mut plan, went);
            keep(&state, &plan);
        }
        while let Some(act) = plan.next(now()) {
            match act {
                Act::Check => match check(Path::new(crowbar_protocol::describe::CROWBAR_PROGRAM)) {
                    Ok(result) => plan.checked(now(), &result),
                    Err(error) => {
                        eprintln!("vendor-app check failed: {error}");
                        plan.check_failed(now());
                    }
                },
                Act::Notify(available) => match notices.show(&available) {
                    Ok(before) => {
                        if let Some(went) = before {
                            told(&mut plan, went);
                        }
                        plan.notified(available);
                    }
                    Err(error) => {
                        eprintln!("could not show the vendor-app update notification: {error}");
                        plan.unseen(now());
                    }
                },
            }
            keep(&state, &plan);
        }
        std::thread::sleep(LOOK);
    }
}

/// What became of a card, at the time it went.
fn told(plan: &mut Plan, (went, at): (notice::Went, u64)) {
    match went {
        notice::Went::Unseen => plan.unseen(at),
        notice::Went::Seen | notice::Went::Clicked => plan.seen(),
    }
}

fn keep(state: &Path, plan: &Plan) {
    if let Err(error) = write_plan(state, plan) {
        eprintln!(
            "could not keep the vendor-app check's state in {}: {error}",
            state.display()
        );
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Runs `crowbar vendor-apps check --json` and reads its answer.
fn check(crowbar: &Path) -> Result<VendorAppCheckResult, String> {
    let mut child = Command::new(crowbar)
        .args(["vendor-apps", "check", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", crowbar.display()))?;
    let read = |pipe: Option<Box<dyn io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn io::Read + Send>));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn io::Read + Send>));
    let deadline = Instant::now() + CHECK_TIME;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("it took longer than {} s", CHECK_TIME.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (stdout, stderr) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    if !status.success() {
        return Err(format!("{status}: {}", String::from_utf8_lossy(&stderr).trim()));
    }
    serde_json::from_slice(&stdout).map_err(|e| format!("its answer could not be read: {e}"))
}

/// Where the service keeps its plan: `$XDG_STATE_HOME/crowbaros/vendor-updates.json`.
fn state_file() -> io::Result<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .map(|state| state.join("crowbaros/vendor-updates.json"))
        .ok_or_else(|| io::Error::other("Missing state directory"))
}

/// The plan kept at `path`, or a fresh one when there is none or it cannot be read.
fn read_plan(path: &Path) -> Plan {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_plan(path: &Path, plan: &Plan) -> io::Result<()> {
    let bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    crowbar_fs::config::write_private_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn crowbar_saying(dir: &Path, script: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("crowbar");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn checked(crowbar: &Path) -> Result<VendorAppCheckResult, String> {
        for _ in 0..50 {
            match check(crowbar) {
                Err(error) if error.contains("Text file busy") => std::thread::sleep(Duration::from_millis(20)),
                other => return other,
            }
        }
        check(crowbar)
    }

    #[test]
    fn a_check_runs_the_command_s_check_and_reads_its_answer() {
        let dir = tempfile::tempdir().unwrap();
        let crowbar = crowbar_saying(
            dir.path(),
            r#"[ "$*" = "vendor-apps check --json" ] || exit 9
echo '{"results":[{"name":"codex","label":"Codex","status":"available","release":"rust-v2","version":"codex-cli 1"}]}'"#,
        );
        let result = checked(&crowbar).unwrap();
        assert_eq!(result.available().collect::<Vec<_>>(), [("codex", "rust-v2")]);
    }

    #[test]
    fn a_check_whose_command_fails_or_answers_nonsense_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let fails = crowbar_saying(dir.path(), "echo 'no home' >&2; exit 4");
        let error = checked(&fails).unwrap_err();
        assert!(error.contains("no home"), "{error}");
        let nonsense = crowbar_saying(&dir.path().join("other"), "echo 'not json'");
        let error = checked(&nonsense).unwrap_err();
        assert!(error.contains("could not be read"), "{error}");
        assert!(check(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn the_plan_is_kept_privately_and_a_missing_or_broken_one_starts_afresh() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/crowbaros/vendor-updates.json");
        assert_eq!(read_plan(&path), Plan::default());
        let mut plan = Plan::default();
        plan.check_failed(42);
        write_plan(&path, &plan).unwrap();
        assert_eq!(read_plan(&path), plan);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::write(&path, "{").unwrap();
        assert_eq!(read_plan(&path), Plan::default());
    }
}
