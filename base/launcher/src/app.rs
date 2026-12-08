//! App launch helpers: desktop entry validation, app environment, `as-app`,
//! and process launching in a new session.

use crate::sys::{self, Account};
#[cfg(test)]
pub(super) use crowbar_person::app_environment::app_environment;
pub(super) use crowbar_person::app_environment::{LOCALE, app_command, app_path, system_locale};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long `gio launch` may take to start an app.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(8);
/// Most file or link arguments one launch request may pass to `gio launch`.
pub(super) const MAX_LAUNCH_ARGS: usize = 64;
/// Longest single file or link argument passed to `gio launch`, in bytes.
pub(super) const MAX_LAUNCH_ARG_BYTES: usize = 4096;

/// The desktop entry at this full path, if it is a file.
pub(super) fn desktop_path(value: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if !path.is_absolute() || path.extension().is_none_or(|e| e != "desktop") {
        return Err("Only a desktop entry, by its full path, can be launched".into());
    }
    if !std::fs::metadata(&path).map_err(|e| e.to_string())?.is_file() {
        return Err("A desktop entry must be a file".into());
    }
    Ok(path)
}

/// Validates optional file or URI arguments forwarded to `gio launch`.
pub(super) fn validate_launch_args(args: &[String]) -> Result<(), String> {
    if args.len() > MAX_LAUNCH_ARGS {
        return Err(format!(
            "At most {MAX_LAUNCH_ARGS} file or link arguments may be passed"
        ));
    }
    for arg in args {
        if arg.is_empty() {
            return Err("A file or link argument must not be empty".into());
        }
        if arg.len() > MAX_LAUNCH_ARG_BYTES {
            return Err("A file or link argument is too long".into());
        }
        if arg.contains('\0') {
            return Err("A file or link argument must not contain a NUL byte".into());
        }
    }
    Ok(())
}

/// `gio launch` for this entry and optional file/link arguments, as the
/// launcher itself, so as the person, with the person's environment and
/// nothing of the launcher's.
pub(super) fn launch_command(entry: &Path, args: &[String], person: &Account) -> Command {
    let mut command = app_command("/usr/bin/gio", person, &system_locale(Path::new(LOCALE)));
    command.arg("launch");
    if !args.is_empty() {
        command.arg("--");
    }
    command.arg(entry).args(args).stdin(Stdio::null());
    command
}

/// `crowbar-launcher as-app PROGRAM [ARGS]`: the program, as the launcher
/// starts an app. It changes no account, so only a process that is already
/// the person's, with user ID `runner`, gets one.
pub(super) fn as_app(command: &[String], runner: u32, person: &Account, locale: &str) -> Result<Command, String> {
    let Some((program, args)) = command.split_first() else {
        return Err("usage: crowbar-launcher as-app PROGRAM [ARGS]".into());
    };
    if runner != person.uid {
        return Err("Only the person's account runs a program as an app".into());
    }
    let mut command = app_command(program, person, locale);
    command.args(args);
    Ok(command)
}

/// A short-lived tool command run as the person with a minimal, clean environment.
pub(super) fn person_tool(program: &str, person: &Account) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("HOME", &person.dir)
        .env("USER", &person.name)
        .env("LOGNAME", &person.name)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("XDG_RUNTIME_DIR", format!("/run/user/{}", person.uid))
        .stdin(Stdio::null());
    command
}

/// Runs a launch in a session of its own, its output to the apps' log, and
/// waits for it to finish, as `gio launch` does once the app has started.
pub(super) fn run_launch(command: &mut Command) -> Result<(), String> {
    run_launch_with_log(command, Path::new(crowbar_actions::apps::APPS_LOG))
}

fn run_launch_with_log(command: &mut Command, log_path: &Path) -> Result<(), String> {
    let log = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(log_path)
        .map_err(|e| e.to_string())?;
    let start_offset = log.metadata().map(|m| m.len()).unwrap_or(0);
    command.stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
    sys::new_session(command);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + LAUNCH_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return if status.success() {
                Ok(())
            } else if let Some(detail) = crowbar_actions::apps::read_launch_diagnostic(log_path, start_offset) {
                Err(format!("The application failed to launch: {detail}"))
            } else {
                Err("The application failed to launch".into())
            };
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "The launch took longer than {} seconds",
                LAUNCH_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::tests::TempDir;

    fn person(home: &Path) -> Account {
        Account {
            name: "alex".into(),
            uid: sys::uid(),
            gid: 0,
            dir: home.into(),
            shell: "/bin/bash".into(),
        }
    }

    #[test]
    fn any_desktop_entry_launches_by_its_full_path() {
        let home = TempDir::new();
        let entry = home.0.join(".local/share/applications/mine.desktop");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "[Desktop Entry]\n").unwrap();
        assert_eq!(desktop_path(entry.to_str().unwrap()), Ok(entry.clone()));
        let script = home.0.join("script.sh");
        std::fs::write(&script, "").unwrap();
        for path in [
            "mine.desktop",
            script.to_str().unwrap(),
            entry.parent().unwrap().to_str().unwrap(),
        ] {
            assert!(desktop_path(path).is_err(), "{path}");
        }
        let folder = home.0.join("x.desktop");
        std::fs::rename(entry.parent().unwrap(), &folder).unwrap();
        assert!(desktop_path(folder.to_str().unwrap()).is_err());
    }

    #[test]
    fn a_program_run_as_an_app_gets_the_apps_environment_alone_and_starts_in_the_persons_home() {
        let home = TempDir::new();
        let alex = person(&home.0);
        let run = |program: &str| {
            let command = [program.to_string()];
            let out = as_app(&command, alex.uid, &alex, "en_GB.UTF-8")
                .unwrap()
                .output()
                .unwrap();
            assert!(out.status.success(), "{program}: {out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let mut got: Vec<String> = run("/usr/bin/env").lines().map(str::to_string).collect();
        let mut app: Vec<String> = app_environment(&alex, "en_GB.UTF-8")
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        got.sort();
        app.sort();
        assert_eq!(got, app);
        assert!(got.contains(&"CROWBAR_SESSION=crowbaros".to_string()));
        assert!(got.contains(&format!(
            "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{}/bus",
            alex.uid
        )));
        assert_eq!(Path::new(run("/bin/pwd").trim_end()), home.0.canonicalize().unwrap());
    }

    #[test]
    fn a_program_run_as_an_app_is_given_its_arguments() {
        let home = TempDir::new();
        let alex = person(&home.0);
        let command = ["/bin/echo", "--state", "a b"].map(str::to_string);
        let out = as_app(&command, alex.uid, &alex, "C.UTF-8").unwrap().output().unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "--state a b\n");
    }

    #[test]
    fn only_the_person_runs_a_program_as_an_app_and_only_a_program() {
        // Override person() UID so the uid=0 rejection check works even when tests run as root.
        let mut alex = person(Path::new("/home/alex"));
        alex.uid = 1003;
        let env = ["/usr/bin/env".to_string()];
        assert!(as_app(&env, 1003, &alex, "C.UTF-8").is_ok());
        assert!(as_app(&env, 1001, &alex, "C.UTF-8").is_err());
        assert!(as_app(&env, 0, &alex, "C.UTF-8").is_err());
        assert!(as_app(&[], 1003, &alex, "C.UTF-8").is_err());
    }

    #[test]
    fn failed_launch_includes_bounded_diagnostic_from_log() {
        let dir = TempDir::new();
        let log = dir.0.join("apps.log");
        std::fs::write(&log, "earlier unrelated line\n").unwrap();

        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "echo 'noise line'; echo 'gio: Failed to execute child process (No such file or directory)' >&2; exit 1",
        ]);
        let err = run_launch_with_log(&mut cmd, &log).unwrap_err();
        assert_eq!(
            err,
            "The application failed to launch: gio: Failed to execute child process (No such file or directory)"
        );

        let mut quiet_cmd = Command::new("/bin/sh");
        quiet_cmd.args(["-c", "echo 'an app said this' >&2; exit 1"]);
        assert_eq!(
            run_launch_with_log(&mut quiet_cmd, &log).unwrap_err(),
            "The application failed to launch"
        );

        let long_msg = format!("gio: {}", "x".repeat(600));
        let mut long_cmd = Command::new("/bin/sh");
        long_cmd.args(["-c", "printf '%s\\n' \"$1\" >&2; exit 1", "_", &long_msg]);
        let bounded = run_launch_with_log(&mut long_cmd, &log).unwrap_err();
        assert!(
            bounded.starts_with("The application failed to launch: gio: "),
            "{bounded}"
        );
        assert!(bounded.len() <= "The application failed to launch: ".len() + 256);
    }
}
