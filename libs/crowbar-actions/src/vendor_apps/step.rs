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

use crate::vendor_apps::output::Output;
use crate::vendor_apps::recipe::{InstallStep, with_version};
use crate::vendor_apps::store::Home;

/// How long a vendor's install step may take.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The XDG variables that move where a program keeps its files. The step
/// runs without them, so that what it makes is under the home, where the
/// recipe lists it, as every path crowbar-install writes is (ADR 0040).
const XDG: &[&str] = &["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"];

/// Refuses a step that would take over what is in the home already. What
/// the step of an install before made, `made_before`, is the app's own.
pub(crate) fn check_free(home: &Home, name: &str, step: &InstallStep, made_before: &[String]) -> Result<(), String> {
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

/// The process group a step runs in, as the journal keeps it: its number,
/// and when its leader started, so a group with the same number later is
/// not taken for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Group {
    pub(crate) id: i32,
    pub(crate) started: u64,
}

impl Group {
    /// The group the process `pid` leads, read from `/proc`.
    pub(crate) fn of(pid: u32) -> Option<Group> {
        Some(Group {
            id: pid as i32,
            started: started(pid)?,
        })
    }
}

/// When a process started, in clock ticks since boot, from `/proc/<pid>/stat`.
fn started(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Split at the last ')' because comm may contain spaces or parentheses.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    // `starttime` is field 22; these start at field 3.
    fields.get(19)?.parse().ok()
}

/// Whether any process in the group still runs, not counting one that has
/// ended and waits to be reaped.
fn group_runs(id: i32) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            return false;
        };
        let Some((_, rest)) = stat.rsplit_once(')') else {
            return false;
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        // State is field 3, the group field 5.
        fields.get(2).is_some_and(|group| group.parse() == Ok(id)) && fields.first() != Some(&"Z")
    })
}

/// What a step, and every process it starts, carries in its environment:
/// the install's journal id, written before the step runs.
pub(crate) const MARKER: &str = "CROWBAR_INSTALL_STEP";

/// The processes that carry this install's marker, but this one.
fn marked(id: &str) -> Vec<i32> {
    let wanted = format!("{MARKER}={id}");
    let me = std::process::id() as i32;
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&pid| pid != me)
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/environ"))
                .is_ok_and(|environ| environ.split(|&b| b == 0).any(|var| var == wanted.as_bytes()))
        })
        .collect()
}

/// Waits until `pid` shows `id`'s marker. A process just started may still
/// be in its exec, with no environment to read yet, for a moment after
/// `spawn` returns, so a test that looks for it at once can miss it.
#[cfg(test)]
pub(crate) fn wait_until_marked(pid: u32, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marked(id).contains(&(pid as i32)) {
        assert!(Instant::now() < deadline, "{pid} never showed the marker {id}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether `group` is still the step's group, and some of it runs.
fn still_the_step_s(group: Group) -> bool {
    // Linux keeps the PGID reserved while any member runs; if the leader exists, verify its start time.
    group.id > 1
        && group_runs(group.id)
        && !started(group.id as u32).is_some_and(|now| group.started == 0 || now != group.started)
}

/// How long stopping what is left of a step may take.
pub(crate) const STOP_WAIT: Duration = Duration::from_secs(10);

/// Stops what is left of a step, before what it made is undone: every
/// process in its group, if the group is still that one, and every process
/// that carries the install's marker, wherever it went. Waits, up to
/// `wait`, until none runs. Whether any was there; an error names what
/// still runs then, and nothing it made may be undone yet.
pub(crate) fn stop_left(group: Option<Group>, id: &str, wait: Duration) -> Result<bool, String> {
    let mut found = false;
    let deadline = Instant::now() + wait;
    loop {
        let in_group = group.filter(|&g| still_the_step_s(g));
        let pids = if id.is_empty() { Vec::new() } else { marked(id) };
        if in_group.is_none() && pids.is_empty() {
            return Ok(found);
        }
        if Instant::now() >= deadline {
            let mut still: Vec<String> = pids.iter().map(i32::to_string).collect();
            if let Some(group) = in_group {
                still.push(format!("the process group {}", group.id));
            }
            return Err(format!(
                "its install step's processes still run ({}), so what it made is not put back yet",
                still.join(", ")
            ));
        }
        found = true;
        if let Some(group) = in_group {
            // SAFETY: kill(2) on a process group that is the step's.
            unsafe { libc::kill(-group.id, libc::SIGKILL) };
        }
        for pid in pids {
            // SAFETY: kill(2) on a process that carries this install's marker.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) struct StepPaths<'a> {
    pub(crate) staged: &'a Path,
    pub(crate) staging: &'a Path,
}

/// Runs the step: the program `run` names in the app's staged folder,
/// from the staging folder, with `{version}` the release's. `started` is
/// told the step's process group as soon as it runs, for the journal.
pub(crate) fn run(
    name: &str,
    step: &InstallStep,
    paths: StepPaths<'_>,
    version: &str,
    id: &str,
    out: &mut Output<'_>,
    started: &mut dyn FnMut(Group) -> Result<(), String>,
) -> Result<(), String> {
    let args: Vec<String> = step.run[1..].iter().map(|arg| with_version(arg, version)).collect();
    let shown = std::iter::once(step.run[0].as_str())
        .chain(args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    out.out_line(&format!("Running {name}'s own install step: {shown}"));
    let program = paths.staged.join(&step.run[0]);
    let mut command = Command::new(&program);
    command.args(&args).current_dir(paths.staging).stdin(Stdio::null());
    let capture = out.is_captured();
    if capture {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    for variable in XDG {
        command.env_remove(variable);
    }
    command.env(MARKER, id);
    // Tie step lifetime to crowbar-install via PDEATHSIG; grandchildren are cleaned up from the journal.
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: prctl(2), getppid(2), and _exit(2) are async-signal-safe between fork and exec.
    unsafe {
        command.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        });
    }
    let failed = match wait_in_own_group(command, TIMEOUT, STOP_WAIT, out, started) {
        Ok(status) if status.success() => None,
        Ok(status) => Some(format!("{name} {version}'s install step failed ({status})")),
        Err(e) => Some(format!("{name} {version}'s install step did not run to its end: {e}")),
    };
    match failed {
        None => Ok(()),
        Some(why) => Err(format!("{why}, so {name} is not installed")),
    }
}

/// The process group the step runs in, while it runs, for the handler of
/// a signal that stops crowbar-install. 0 when no step runs.
static STEP_GROUP: AtomicI32 = AtomicI32::new(0);

/// Stops the step, and all it started, with crowbar-install. The next run
/// undoes what it made, from the install's journal.
extern "C" fn stop_step(signal: libc::c_int) {
    let group = STEP_GROUP.load(Ordering::SeqCst);
    // SAFETY: kill(2), signal(2), and raise(3) are async-signal-safe in a signal handler.
    unsafe {
        if group > 0 {
            libc::kill(-group, libc::SIGKILL);
        }
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

const STOPPING: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// Whether this process ignores `signal`.
fn ignored(signal: libc::c_int) -> bool {
    // SAFETY: zeroed sigaction is valid; null newact only queries the current action.
    unsafe {
        let mut current: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut current) == 0 && current.sa_sigaction == libc::SIG_IGN
    }
}

/// Waits up to `wait` for the child to end, and reaps it. Whether it did.
fn reap_within(child: &mut std::process::Child, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        if Instant::now() >= deadline {
            return false;
        }
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return true,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// Runs the command in a process group of its own, so that at the end of
/// `timeout`, or when crowbar-install is stopped by Ctrl-C, a hang-up, or
/// SIGTERM, the step and every process it started are stopped together.
fn wait_in_own_group(
    mut command: Command,
    timeout: Duration,
    reap_wait: Duration,
    out: &mut Output<'_>,
    started: &mut dyn FnMut(Group) -> Result<(), String>,
) -> Result<ExitStatus, String> {
    // Serialize process-wide signal handler swaps with terminal prompts and concurrent tests.
    let _signal_lock = crate::terminal::SIGNAL_HANDLER_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Preserve ignored signals (e.g. nohup SIGHUP); use sigaction so in-process callers keep flags/masks.
    let mut new_action: libc::sigaction = unsafe { std::mem::zeroed() };
    new_action.sa_sigaction = stop_step as extern "C" fn(libc::c_int) as libc::sighandler_t;
    let mut replaced: Vec<(libc::c_int, libc::sigaction)> = Vec::new();
    for signal in STOPPING {
        if ignored(signal) {
            continue;
        }
        let mut old_action: libc::sigaction = unsafe { std::mem::zeroed() };
        // SAFETY: `stop_step` does only async-signal-safe atomic/kill operations.
        if unsafe { libc::sigaction(signal, &new_action, &mut old_action) } == 0 {
            replaced.push((signal, old_action));
        }
    }
    let put_back_handlers = || {
        for &(signal, ref was) in &replaced {
            // SAFETY: restores the exact sigaction saved before the step ran.
            unsafe { libc::sigaction(signal, was, std::ptr::null_mut()) };
        }
        STEP_GROUP.store(0, Ordering::SeqCst);
    };
    // The program was written a moment ago, from the download.
    let mut child = match crate::vendor_apps::exec::spawn(command.process_group(0)) {
        Ok(child) => child,
        Err(e) => {
            put_back_handlers();
            return Err(format!("cannot run it: {e}"));
        }
    };
    let (out_tx, out_rx) = std::sync::mpsc::channel::<(crowbar_ipc::root_helper::OutputStream, String)>();
    let spawn_reader =
        |pipe: Option<Box<dyn std::io::Read + Send>>,
         stream: crowbar_ipc::root_helper::OutputStream,
         tx: std::sync::mpsc::Sender<(crowbar_ipc::root_helper::OutputStream, String)>| {
            pipe.map(|mut r| {
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = r.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                        if tx.send((stream, text)).is_err() {
                            break;
                        }
                    }
                })
            })
        };
    let out_reader = spawn_reader(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        crowbar_ipc::root_helper::OutputStream::Stdout,
        out_tx.clone(),
    );
    let err_reader = spawn_reader(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        crowbar_ipc::root_helper::OutputStream::Stderr,
        out_tx,
    );
    let mut drain_output = || {
        while let Ok((stream, chunk)) = out_rx.try_recv() {
            out.chunk(stream, &chunk);
        }
    };
    let group = child.id() as i32;
    STEP_GROUP.store(group, Ordering::SeqCst);
    // Fall back to started = 0 if the leader already exited before /proc/<pid>/stat was read.
    let known = Group::of(child.id()).unwrap_or(Group { id: group, started: 0 });
    if let Err(e) = started(known) {
        // SAFETY: kill(2) on the group the child leads.
        unsafe { libc::kill(-group, libc::SIGKILL) };
        // Bound reap wait in case a process is stuck uninterruptibly; the journal handles leftovers.
        reap_within(&mut child, reap_wait);
        drain_output();
        put_back_handlers();
        return Err(e);
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        drain_output();
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Err(e) => break Err(e.to_string()),
            Ok(None) if Instant::now() >= deadline => {
                // SAFETY: kill(2) on the child's process group, whose PGID Linux reserves while any member runs.
                unsafe { libc::kill(-group, libc::SIGKILL) };
                // Bound reap wait in case a process is stuck in kernel state.
                if !reap_within(&mut child, reap_wait) {
                    break Err(format!(
                        "it took more than {} seconds, and is still there after it was stopped",
                        timeout.as_secs()
                    ));
                }
                break Err(format!(
                    "it took more than {} seconds and was stopped",
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    // Bound stdout/stderr flush on normal exit and skip on kill so grandchildren holding pipes cannot hang.
    if status.is_ok() {
        let flush_until = Instant::now() + Duration::from_millis(200);
        while Instant::now() < flush_until {
            drain_output();
            let done_out = out_reader.as_ref().is_none_or(std::thread::JoinHandle::is_finished);
            let done_err = err_reader.as_ref().is_none_or(std::thread::JoinHandle::is_finished);
            if done_out && done_err {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    drain_output();
    put_back_handlers();
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_apps::testdir::TestDir;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn step(creates: &[&str]) -> InstallStep {
        InstallStep {
            run: vec!["tool".into(), "install".into(), "{version}".into()],
            creates: creates.iter().map(ToString::to_string).collect(),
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
        run(
            "tool",
            &step(&[".local/share/tool"]),
            StepPaths {
                staged: &staged,
                staging: &staging,
            },
            "1.2.3",
            "test",
            &mut Output::Stdio,
            &mut |_| Ok(()),
        )
        .unwrap();
        let v = dir.path().join("home/.local/share/tool/v");
        assert_eq!(fs::read_to_string(v).unwrap(), "1.2.3\n");
        let (_, staged, staging) = setup(&dir, "exit 3\n");
        let error = run(
            "tool",
            &step(&[".local/share/tool"]),
            StepPaths {
                staged: &staged,
                staging: &staging,
            },
            "1.2.3",
            "test",
            &mut Output::Stdio,
            &mut |_| Ok(()),
        )
        .unwrap_err();
        assert!(error.starts_with("tool 1.2.3's install step failed"), "{error}");
        assert!(!error.contains("put back"), "{error}");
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
        let error = wait_in_own_group(
            command,
            Duration::from_secs(1),
            STOP_WAIT,
            &mut Output::Stdio,
            &mut |_| Ok(()),
        )
        .unwrap_err();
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

    #[test]
    fn a_group_left_running_is_stopped_only_if_it_is_the_one_written_down() {
        use std::os::unix::process::CommandExt;
        let mut sleeper = Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
        let group = Group::of(sleeper.id()).unwrap();
        let other = Group {
            started: group.started + 1,
            ..group
        };
        assert!(!stop_left(Some(other), "", STOP_WAIT).unwrap());
        assert!(sleeper.try_wait().unwrap().is_none());
        assert!(stop_left(Some(group), "", STOP_WAIT).unwrap());
        assert!(sleeper.wait().unwrap().code().is_none());
        assert!(!stop_left(Some(group), "", STOP_WAIT).unwrap());
    }

    #[test]
    fn a_process_that_carries_the_install_s_marker_is_stopped_whatever_its_group() {
        let id = format!("test-{}", std::process::id());
        let mut marked_sleeper = Command::new("sleep").arg("30").env(MARKER, &id).spawn().unwrap();
        let mut other = Command::new("sleep").arg("30").env(MARKER, "another").spawn().unwrap();
        wait_until_marked(marked_sleeper.id(), &id);
        let error = stop_left(None, &id, Duration::ZERO).unwrap_err();
        assert!(error.contains(&marked_sleeper.id().to_string()), "{error}");
        assert!(marked_sleeper.try_wait().unwrap().is_none());
        assert!(stop_left(None, &id, STOP_WAIT).unwrap());
        assert!(marked_sleeper.wait().unwrap().code().is_none());
        assert!(other.try_wait().unwrap().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(!stop_left(None, &id, STOP_WAIT).unwrap());
    }

    #[test]
    fn a_step_still_there_after_its_time_is_up_is_left_to_the_journal_without_waiting_on_it() {
        let start = Instant::now();
        let error = wait_in_own_group(
            {
                let mut command = Command::new("sleep");
                command.arg("30");
                command
            },
            Duration::from_millis(200),
            Duration::ZERO,
            &mut Output::Stdio,
            &mut |_| Ok(()),
        )
        .unwrap_err();
        assert!(error.contains("is still there after it was stopped"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(5));
        let mut sleeper = Command::new("sleep").arg("30").spawn().unwrap();
        assert!(!reap_within(&mut sleeper, Duration::from_millis(50)));
        sleeper.kill().unwrap();
        assert!(reap_within(&mut sleeper, STOP_WAIT));
    }
}
