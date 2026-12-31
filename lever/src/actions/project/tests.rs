use super::*;
use crowbar_protocol::lever::DirectoryIdentity;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

const LIMIT: usize = 32 * 1024;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn folder(path: &Path) -> CopyFolder {
    CopyFolder {
        path: path.to_str().unwrap().into(),
        identity: DirectoryIdentity::at(path).unwrap().0,
    }
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("lever-action-{}", sys::random_hex(8)));
        let group = root.join("threads/t-parent/project-action");
        fs::create_dir_all(&group).unwrap();
        fs::write(group.join("cgroup.procs"), "").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        for name in ["source", "copy"] {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("page"), "original").unwrap();
        }
        Self(root)
    }

    fn script(&self, command: &str) -> Script {
        let destination = folder(&self.0.join("copy"));
        Script {
            run: ProjectScriptRun {
                run_id: "a-build".into(),
                request_id: None,
                project: "p-book".into(),
                script_id: "test".into(),
                name: "Run tests".into(),
                command: command.into(),
                cwd: destination.path.clone(),
                thread_id: Some("t-parent".into()),
                setup: false,
                status: Status::Starting,
                elapsed_ms: 0,
                stdout: String::new(),
                stderr: String::new(),
                stdout_truncated: false,
                stderr_truncated: false,
                stdout_omitted_bytes: 0,
                stderr_omitted_bytes: 0,
                exit_code: None,
                signal: None,
                diagnostic: None,
            },
            source: folder(&self.0.join("source")),
            destination,
            copy: None,
            group: ActionPlacement::thread(self.0.join("threads/t-parent")).unwrap(),
            wayland_display: None,
        }
    }
}

#[test]
fn failed_setup_reports_both_streams_and_keeps_the_copy_and_the_source_separate() {
    let fixture = Fixture::new();
    let mut script = fixture.script("printf new > page; pwd; printf problem >&2; exit 7");
    script.run.setup = true;
    let (result, _) = script.run(&AtomicBool::new(false), |_, _| {});
    assert_eq!(result.status, Status::Failed, "{result:?}");
    assert_eq!(result.exit_code, Some(7));
    assert_eq!(result.stdout, format!("{}\n", fixture.0.join("copy").display()));
    assert_eq!(result.stderr, "problem");
    assert!(result.diagnostic.as_deref().unwrap().contains("retry setup"));
    assert_eq!(fs::read(fixture.0.join("source/page")).unwrap(), b"original");
    assert_eq!(fs::read(fixture.0.join("copy/page")).unwrap(), b"new");
    for (file, value) in [("cgroup.procs", "0\n"), ("cgroup.kill", "1\n")] {
        assert_eq!(
            fs::read_to_string(fixture.0.join("threads/t-parent/project-action").join(file)).unwrap(),
            value
        );
    }
}

#[test]
fn no_run_shares_its_session_with_another_or_with_lever() {
    let fixture = Fixture::new();
    let session = || {
        let (run, _) = fixture
            .script("exec cut -d ' ' -f 1,6 /proc/self/stat")
            .run(&AtomicBool::new(false), |_, _| {});
        assert_eq!(run.status, Status::Succeeded, "{run:?}");
        let (process, session) = run.stdout.trim().split_once(' ').unwrap();
        assert_eq!(process, session);
        session.to_owned()
    };
    assert_ne!(session(), session());
}

#[test]
fn missing_replaced_or_redirected_destinations_and_group_failures_never_fall_back() {
    let fixture = Fixture::new();
    let script = fixture.script("printf changed > page");
    fs::rename(fixture.0.join("copy"), fixture.0.join("kept")).unwrap();
    symlink(fixture.0.join("source"), fixture.0.join("copy")).unwrap();
    let (result, _) = script.run(&AtomicBool::new(false), |_, _| {});
    assert_eq!(result.status, Status::Failed);
    assert!(result.diagnostic.unwrap().contains("replaced"));
    fs::remove_file(fixture.0.join("copy")).unwrap();
    fs::rename(fixture.0.join("kept"), fixture.0.join("copy")).unwrap();
    let script = fixture.script("printf changed > page");
    fs::remove_file(fixture.0.join("threads/t-parent/project-action/cgroup.procs")).unwrap();
    let (result, _) = script.run(&AtomicBool::new(false), |_, _| {});
    assert_eq!(result.status, Status::Failed);
    assert!(result.diagnostic.unwrap().contains("control group"));
    for name in ["source", "copy"] {
        assert_eq!(fs::read(fixture.0.join(name).join("page")).unwrap(), b"original");
    }
}

#[test]
fn a_long_run_that_fails_keeps_how_it_began_and_the_error_it_ended_with_in_both_streams() {
    let fixture = Fixture::new();
    let (run, _) = fixture
        .script(
            "printf first; printf second >&2; head -c 200000 /dev/zero; head -c 300000 /dev/zero >&2; \
             printf 'last page'; printf 'missing map' >&2; exit 3",
        )
        .run(&AtomicBool::new(false), |progress, _| {
            assert!(progress.stdout.len() <= LIMIT && progress.stderr.len() <= LIMIT);
        });
    assert_eq!(run.status, Status::Failed);
    assert_eq!(run.exit_code, Some(3));
    for (text, start, end, truncated, left_out, printed) in [
        (
            &run.stdout,
            "first",
            "last page",
            run.stdout_truncated,
            run.stdout_omitted_bytes,
            200_014,
        ),
        (
            &run.stderr,
            "second",
            "missing map",
            run.stderr_truncated,
            run.stderr_omitted_bytes,
            300_017,
        ),
    ] {
        assert!(text.len() <= LIMIT);
        assert!(text.starts_with(start) && text.ends_with(end));
        let marker = text.lines().find(|line| line.starts_with('[')).unwrap();
        assert_eq!(marker.replace(',', ""), format!("[{left_out} bytes left out here]"));
        assert_eq!(left_out as usize, printed - (text.len() - marker.len() - 2));
        assert!(truncated);
    }
}

#[test]
fn an_action_that_never_ends_its_line_stays_bounded_and_shows_what_it_printed_last() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let (run, _) = fixture
        .script("yes chapter | tr -d '\\n' | head -c 3000000; printf ready; exec sleep 20")
        .run(&cancelled, |progress, _| {
            assert!(progress.stdout.len() <= LIMIT);
            if progress.stdout.ends_with("ready") {
                cancelled.store(true, Ordering::Release);
            }
        });
    assert_eq!(run.status, Status::Stopped);
    assert!(run.stdout.starts_with("chapterchapter") && run.stdout.ends_with("ready"));
    assert!(run.stdout_omitted_bytes > 2_900_000);
}

#[test]
fn time_limit_stop_and_signal_end_the_whole_process_group_without_waiting_for_pipes() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let command = "printf ready; trap '' TERM; sleep 60 & wait";
    let (run, _) = fixture
        .script(command)
        .run_with_limit(Duration::from_millis(500), &cancelled, |_, _| {});
    assert_eq!(run.status, Status::TimedOut);
    assert!(run.elapsed_ms < 30_000);
    let (run, _) = fixture.script(command).run(&cancelled, |progress, _| {
        if progress.stdout == "ready" {
            cancelled.store(true, Ordering::Release);
        }
    });
    assert_eq!(run.status, Status::Stopped);
    assert_eq!(run.stdout, "ready");
    assert!(run.elapsed_ms < 30_000);
    let (run, _) = fixture.script("printf changed > page").run(&cancelled, |_, _| {});
    assert_eq!(run.status, Status::Stopped);
    assert_eq!(fs::read(fixture.0.join("copy/page")).unwrap(), b"original");
    let (run, _) = fixture.script("kill -TERM $$").run(&AtomicBool::new(false), |_, _| {});
    assert_eq!(run.status, Status::Failed);
    assert_eq!(run.exit_code, None);
    assert_eq!(run.signal, Some(libc::SIGTERM));
}

#[test]
fn a_start_that_misses_its_deadline_never_spawns_the_command_late() {
    let fixture = Fixture::new();
    let (result, _) =
        fixture
            .script("printf late > page")
            .run_with_limit(Duration::ZERO, &AtomicBool::new(false), |_, _| {});
    assert_eq!(result.status, Status::TimedOut);
    assert_eq!(fs::read(fixture.0.join("copy/page")).unwrap(), b"original");
}
