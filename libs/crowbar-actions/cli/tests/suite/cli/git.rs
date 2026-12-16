use super::TempHome;
use crowbar_actions::{ActionId, ErrorKind, describe::descriptor_for};
use serde_json::{Value, json};
use std::process::Command;

fn bare_repository(source: &std::path::Path) {
    assert!(
        Command::new("git")
            .args(["init", "--bare", "-q", "--template="])
            .arg(source)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn git_clone_by_name_and_json_returns_only_the_destination() {
    let home = TempHome::new("git-clone");
    let action = descriptor_for(ActionId::GitClone);
    assert!(action.mutates && !action.needs_root);
    assert_eq!(action.secret_inputs(), ["remote"]);
    let help = home.run(&["git", "clone", "--help"], None);
    assert!(String::from_utf8(help.stdout).unwrap().contains(&action.description));
    let source = home.root.join("Book");
    bare_repository(&source);
    let target = home.root.join("Reading copy");
    let output = home.run(
        &[
            "git",
            "clone",
            source.to_str().unwrap(),
            target.to_str().unwrap(),
            "--json",
        ],
        None,
    );
    assert!(output.status.success() && output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"destination": target})
    );
    assert!(target.join(".git/HEAD").is_file());
    let request = |value: Value| home.run(&["git", "clone", "--json", "--input", "-"], Some(&value.to_string()));
    let occupied = request(json!({"remote":source,"destination":target}));
    assert_eq!(occupied.status.code(), Some(i32::from(ErrorKind::Conflict.exit_code())));
    let other = home.root.join("Other");
    let retry = request(json!({"remote":source,"destination":other}));
    assert!(retry.status.success() && retry.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&retry.stdout).unwrap(),
        json!({"destination":other})
    );
}

#[test]
fn git_clone_reports_invalid_input_and_git_failures_without_echoing_the_remote() {
    let home = TempHome::new("git-refusal");
    let destination = home.root.join("Book");
    let invalid = "https://name:private@example.org/books";
    let missing = home.root.join("private");
    for (remote, kind) in [
        (invalid, ErrorKind::InvalidInput),
        (missing.to_str().unwrap(), ErrorKind::IoError),
    ] {
        let output = home.run(&["git", "clone", remote, destination.to_str().unwrap(), "--json"], None);
        assert_eq!(output.status.code(), Some(i32::from(kind.exit_code())));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8(output.stderr).unwrap().contains("private"));
        assert!(!destination.exists());
    }
}

#[test]
fn interrupting_a_clone_stops_git_and_cleans_its_private_working_folder() {
    use rustix::fs::{CWD, Mode, mkfifoat};
    use rustix::process::{Pid, Signal, kill_process};
    use std::fs;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let home = TempHome::new("interrupt");
    let source = home.root.join("Waiting.git");
    bare_repository(&source);
    fs::remove_file(source.join("config")).unwrap();
    mkfifoat(CWD, source.join("config"), Mode::RUSR | Mode::WUSR).unwrap();
    let mut clone = Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .args(["git", "clone"])
        .arg(&source)
        .arg(home.root.join("Reading"))
        .env_clear()
        .env("HOME", &home.root)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while fs::read_dir(&home.root).unwrap().count() == 1 {
        assert!(
            clone.try_wait().unwrap().is_none() && Instant::now() < deadline,
            "Git did not start"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    kill_process(Pid::from_child(&clone), Signal::INT).unwrap();
    while clone.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = clone.kill();
            let _ = clone.wait();
            panic!("The command did not stop");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(clone.wait().unwrap().signal(), Some(libc::SIGINT));
    assert_eq!(fs::read_dir(&home.root).unwrap().count(), 1);
    assert!(source.join("config").exists());
}
