use super::*;
use crate::project::directory_identity;
use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn folder(path: &Path) -> CopyFolder {
    let meta = path.metadata().unwrap();
    CopyFolder {
        path: path.to_str().unwrap().into(),
        identity: directory_identity(meta.dev(), meta.ino(), meta.created().ok()),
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
                exit_code: None,
                signal: None,
                diagnostic: None,
            },
            source: folder(&self.0.join("source")),
            destination,
            group: self.0.join("threads/t-parent"),
            wayland_display: None,
        }
    }
}

#[test]
fn failed_setup_reports_both_streams_and_keeps_the_copy_and_the_source_separate() {
    let fixture = Fixture::new();
    let mut script = fixture.script("printf new > page; pwd; printf problem >&2; exit 7");
    script.run.setup = true;
    let result = script.run(&AtomicBool::new(false), |_| {});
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
fn missing_replaced_or_redirected_destinations_and_group_failures_never_fall_back() {
    let fixture = Fixture::new();
    let script = fixture.script("printf changed > page");
    fs::rename(fixture.0.join("copy"), fixture.0.join("kept")).unwrap();
    symlink(fixture.0.join("source"), fixture.0.join("copy")).unwrap();
    let result = script.run(&AtomicBool::new(false), |_| {});
    assert_eq!(result.status, Status::Failed);
    assert!(result.diagnostic.unwrap().contains("replaced"));
    fs::remove_file(fixture.0.join("copy")).unwrap();
    fs::rename(fixture.0.join("kept"), fixture.0.join("copy")).unwrap();
    let script = fixture.script("printf changed > page");
    fs::remove_file(script.group.join("project-action/cgroup.procs")).unwrap();
    let result = script.run(&AtomicBool::new(false), |_| {});
    assert_eq!(result.status, Status::Failed);
    assert!(result.diagnostic.unwrap().contains("control group"));
    for name in ["source", "copy"] {
        assert_eq!(fs::read(fixture.0.join(name).join("page")).unwrap(), b"original");
    }
}

#[test]
fn draining_long_output_preserves_the_beginning_of_both_streams_and_reports_the_exit_code() {
    let fixture = Fixture::new();
    let run = fixture
        .script("printf first; printf second >&2; head -c 200000 /dev/zero; head -c 300000 /dev/zero >&2")
        .run(&AtomicBool::new(false), |_| {});
    assert_eq!(run.status, Status::Succeeded);
    assert_eq!(run.exit_code, Some(0));
    assert_eq!(run.stdout.len(), OUTPUT_LIMIT);
    assert_eq!(run.stderr.len(), OUTPUT_LIMIT);
    assert!(run.stdout.starts_with("first") && run.stderr.starts_with("second"));
    assert!(run.stdout_truncated && run.stderr_truncated);
}

#[test]
fn time_limit_stop_and_signal_end_the_whole_process_group_without_waiting_for_pipes() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let command = "printf ready; trap '' TERM; sleep 20 & wait";
    let run = fixture
        .script(command)
        .run_with_limit(Duration::from_millis(500), &cancelled, |_| {});
    assert_eq!(run.status, Status::TimedOut);
    assert_eq!(run.stdout, "ready");
    assert!(run.elapsed_ms < 5000);
    let run = fixture.script(command).run(&cancelled, |progress| {
        if progress.stdout == "ready" {
            cancelled.store(true, Ordering::Release);
        }
    });
    assert_eq!(run.status, Status::Stopped);
    assert_eq!(run.stdout, "ready");
    assert!(run.elapsed_ms < 5000);
    let run = fixture.script("printf changed > page").run(&cancelled, |_| {});
    assert_eq!(run.status, Status::Stopped);
    assert_eq!(fs::read(fixture.0.join("copy/page")).unwrap(), b"original");
    let run = fixture.script("kill -TERM $$").run(&AtomicBool::new(false), |_| {});
    assert_eq!(run.status, Status::Failed);
    assert_eq!(run.exit_code, None);
    assert_eq!(run.signal, Some(libc::SIGTERM));
}

#[test]
fn a_partial_utf8_character_or_invalid_bytes_never_expand_the_report_over_budget() {
    let mut output = Output {
        bytes: vec![b'a'; OUTPUT_LIMIT],
        ..Default::default()
    };
    output.bytes[OUTPUT_LIMIT - 1] = 0xe2;
    let (text, cut) = output.snapshot();
    assert!(cut);
    assert_eq!(text.len(), OUTPUT_LIMIT - 1);
    output.bytes.fill(0xff);
    let (text, cut) = output.snapshot();
    assert!(cut);
    assert!(text.len() <= OUTPUT_LIMIT);
    assert!(text.chars().all(|c| c == char::REPLACEMENT_CHARACTER));
}

#[test]
fn a_start_that_misses_its_deadline_never_spawns_the_command_late() {
    let fixture = Fixture::new();
    let result = fixture
        .script("printf late > page")
        .run_with_limit(Duration::ZERO, &AtomicBool::new(false), |_| {});
    assert_eq!(result.status, Status::TimedOut);
    assert_eq!(fs::read(fixture.0.join("copy/page")).unwrap(), b"original");
}
