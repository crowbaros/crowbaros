//! The vendor's own install step: after the download is checked, the
//! program it became runs, as the person, and places itself where its own
//! updater expects (ADR 0040). The recipe lists what the step makes, so
//! removing the app undoes it, and so does a step that fails.
//!
//! Each path the step makes is taken into the install's journal before it
//! runs, and what an install before had there is set aside (`journal`). A
//! step that fails, or a run stopped while it ran, has what it made removed
//! and what was there put back.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crate::recipe::{InstallStep, with_version};
use crate::store::Home;

/// How long a vendor's install step may take.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The XDG variables that move where a program keeps its files. The step
/// runs without them, so that what it makes is under the home, where the
/// recipe lists it, as every path crowbar-install writes is (ADR 0040).
const XDG: &[&str] = &["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"];

/// Refuses a step that would take over what is in the home already. What
/// the step of an install before made, `made_before`, is the app's own.
pub fn check_free(home: &Home, name: &str, step: &InstallStep, made_before: &[String]) -> Result<(), String> {
    for path in &step.creates {
        if !made_before.contains(path) && home.exists(path)? {
            return Err(format!(
                "~/{path} is there already, and crowbar-install did not make it, so it is left as it is and \
                 {name} is not installed. If an install of {name} by other means made it, remove that first"
            ));
        }
    }
    Ok(())
}

/// Runs the step: the program `run` names in the app's staged folder,
/// from the staging folder, with `{version}` the release's.
pub fn run(name: &str, step: &InstallStep, staged: &Path, staging: &Path, version: &str) -> Result<(), String> {
    let args: Vec<String> = step.run[1..].iter().map(|arg| with_version(arg, version)).collect();
    let shown = std::iter::once(step.run[0].as_str())
        .chain(args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    println!("Running {name}'s own install step: {shown}");
    let program = staged.join(&step.run[0]);
    let mut command = Command::new(&program);
    command.args(&args).current_dir(staging).stdin(Stdio::null());
    for variable in XDG {
        command.env_remove(variable);
    }
    let failed = match wait_in_own_group(command, TIMEOUT) {
        Ok(status) if status.success() => None,
        Ok(status) => Some(format!("{name}'s install step failed ({status})")),
        Err(e) => Some(format!("{name}'s install step did not run to its end: {e}")),
    };
    match failed {
        None => Ok(()),
        Some(why) => Err(format!(
            "{why}, so {name} is not installed, and what was there before it ran is put back"
        )),
    }
}

/// The process group the step runs in, while it runs, for the handler of
/// a signal that stops crowbar-install. 0 when no step runs.
static STEP_GROUP: AtomicI32 = AtomicI32::new(0);

/// Stops the step, and all it started, with crowbar-install. The next run
/// undoes what it made, from the install's journal.
extern "C" fn stop_step(signal: libc::c_int) {
    let group = STEP_GROUP.load(Ordering::SeqCst);
    // SAFETY: kill(2), signal(2), and raise(3) may be called in a signal
    // handler; this one ends as the signal would have ended the process.
    unsafe {
        if group > 0 {
            libc::kill(-group, libc::SIGKILL);
        }
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

const STOPPING: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// Runs the command in a process group of its own, so that at the end of
/// `timeout`, or when crowbar-install is stopped by Ctrl-C, a hang-up, or
/// SIGTERM, the step and every process it started are stopped together.
fn wait_in_own_group(mut command: Command, timeout: Duration) -> Result<ExitStatus, String> {
    // The program was written a moment ago, from the download.
    let mut child = crate::exec::spawn(command.process_group(0)).map_err(|e| format!("cannot run it: {e}"))?;
    let group = child.id() as i32;
    STEP_GROUP.store(group, Ordering::SeqCst);
    let handler = stop_step as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: the handler does only what a signal handler may.
    let before: Vec<_> = STOPPING
        .iter()
        .map(|&signal| unsafe { libc::signal(signal, handler) })
        .collect();
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Err(e) => break Err(e.to_string()),
            Ok(None) if Instant::now() >= deadline => {
                // SAFETY: kill(2) on the group the child leads, which Linux
                // gives no new process while any is still in it.
                unsafe { libc::kill(-group, libc::SIGKILL) };
                let _ = child.wait();
                break Err(format!(
                    "it took more than {} seconds and was stopped",
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    for (&signal, &was) in STOPPING.iter().zip(&before) {
        // SAFETY: puts back the handling there was before the step ran.
        unsafe { libc::signal(signal, was) };
    }
    STEP_GROUP.store(0, Ordering::SeqCst);
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn step(creates: &[&str]) -> InstallStep {
        InstallStep {
            run: vec!["tool".into(), "install".into(), "{version}".into()],
            creates: creates.iter().map(|c| c.to_string()).collect(),
        }
    }

    /// A home, and a staging folder whose staged app holds `tool`, a script
    /// that runs `script` in the home.
    fn setup(dir: &TestDir, script: &str) -> (Home, PathBuf, PathBuf) {
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let staging = dir.path().join("staging");
        let staged = staging.join("app");
        fs::create_dir_all(&staged).unwrap();
        let text = format!("#!/bin/sh\nset -e\ncd '{}'\n{script}", home.display());
        fs::write(staged.join("tool"), text).unwrap();
        fs::set_permissions(staged.join("tool"), fs::Permissions::from_mode(0o755)).unwrap();
        (Home::at(&dir.path().join("home")), staged, staging)
    }

    #[test]
    fn a_step_runs_from_the_staging_folder_with_the_version_and_its_failure_is_said() {
        let dir = TestDir::new();
        let (_, staged, staging) = setup(
            &dir,
            "mkdir -p .local/share/tool && echo \"$2\" > .local/share/tool/v\n",
        );
        run("tool", &step(&[".local/share/tool"]), &staged, &staging, "1.2.3").unwrap();
        let v = dir.path().join("home/.local/share/tool/v");
        assert_eq!(fs::read_to_string(v).unwrap(), "1.2.3\n");
        let (_, staged, staging) = setup(&dir, "exit 3\n");
        let error = run("tool", &step(&[".local/share/tool"]), &staged, &staging, "1.2.3").unwrap_err();
        assert!(error.starts_with("tool's install step failed"), "{error}");
    }

    #[test]
    fn what_is_there_already_is_not_taken_over_by_a_first_install() {
        let dir = TestDir::new();
        let (home, _, _) = setup(&dir, "");
        let step = step(&[".local/bin/tool", ".local/share/tool"]);
        check_free(&home, "tool", &step, &[]).unwrap();
        fs::create_dir_all(dir.path().join("home/.local/bin")).unwrap();
        fs::write(dir.path().join("home/.local/bin/tool"), "mine").unwrap();
        let error = check_free(&home, "tool", &step, &[]).unwrap_err();
        assert!(error.starts_with("~/.local/bin/tool is there already"), "{error}");
        check_free(&home, "tool", &step, &[".local/bin/tool".into()]).unwrap();
        // A path the recipe adds after an install is not the app's for that.
        fs::create_dir_all(dir.path().join("home/.local/share/tool")).unwrap();
        let error = check_free(&home, "tool", &step, &[".local/bin/tool".into()]).unwrap_err();
        assert!(error.starts_with("~/.local/share/tool is there already"), "{error}");
    }

    #[test]
    fn a_step_that_takes_too_long_is_stopped_with_what_it_started() {
        let dir = TestDir::new();
        let pid_file = dir.path().join("pid");
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!("sleep 60 & echo $! > '{}'; wait", pid_file.display()));
        let start = Instant::now();
        let error = wait_in_own_group(command, Duration::from_secs(1)).unwrap_err();
        assert!(error.contains("was stopped"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(10));
        let pid = fs::read_to_string(&pid_file).unwrap();
        let stat = Path::new("/proc").join(pid.trim()).join("stat");
        // Gone, or a zombie waiting to be reaped: no longer running.
        for _ in 0..100 {
            match fs::read_to_string(&stat) {
                Err(_) => return,
                Ok(text) if text.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z') => return,
                Ok(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        panic!("the step's own process {} is still running", pid.trim());
    }
}
