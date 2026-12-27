//! App launch helpers: desktop entry validation, app environment, `as-app`,
//! and process launching in a new session.

use crate::sys::{self, Account};
use crowbar_actions::apps::{
    APPS_LOG, APPS_OUTPUT, DIAGNOSTIC_WAIT, LaunchEnd, LogMark, gio_launch, open_apps_output, wait_for_launch,
};
#[cfg(test)]
pub(super) use crowbar_person::app_environment::app_environment;
pub(super) use crowbar_person::app_environment::{LOCALE, app_command, app_path, system_locale};
use crowbar_protocol::launcher::{ActivationToken, LAUNCH_TIMEOUT, MAX_LAUNCH_ARG_BYTES, MAX_LAUNCH_ARGS};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
        if crowbar_protocol::settings::is_settings_uri_scheme(arg)
            && crowbar_protocol::settings::parse_settings_uri(arg).is_none()
        {
            return Err("Unsupported Settings deep-link URI".into());
        }
    }
    Ok(())
}

/// `gio launch` for this entry and optional file/link arguments, as the
/// launcher itself, so as the person, with the person's environment and
/// nothing of the launcher's.
pub(super) fn launch_command(entry: &Path, args: &[String], person: &Account) -> Command {
    let command = app_command("/usr/bin/gio", person, &system_locale(Path::new(LOCALE)));
    gio_launch(command, entry, args)
}

/// Gives a launch Fulcrum's token for it, under the names Wayland and X11
/// toolkits read.
pub(super) fn set_activation(command: &mut Command, token: Option<&ActivationToken>) {
    if let Some(token) = token {
        command
            .env("XDG_ACTIVATION_TOKEN", token.as_str())
            .env("DESKTOP_STARTUP_ID", token.as_str());
    }
}

pub(super) fn action_command(entry: &Path, id: &str, person: &Account) -> Result<Command, String> {
    use crowbar_actions::apps::{MAX_DESKTOP_ENTRY_BYTES, action_entry, try_exec_runs};
    let data = crowbar_fs::read_regular_bounded(entry, MAX_DESKTOP_ENTRY_BYTES).map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(&data).map_err(|_| "Desktop entry is not valid UTF-8")?;
    let locale = system_locale(Path::new(LOCALE));
    let action = action_entry(entry, text, id, &locale, |program| {
        try_exec_runs(program, app_path(person).as_ref(), Some(&person.dir))
    })
    .ok_or("Desktop action unavailable")?;
    let fd = rustix::fs::memfd_create("action.desktop", rustix::fs::MemfdFlags::CLOEXEC).map_err(|e| e.to_string())?;
    let mut file = File::from(fd);
    file.write_all(action.as_bytes()).map_err(|e| e.to_string())?;
    let mut command = launch_command(Path::new("/proc/self/fd/0"), &[], person);
    command.stdin(file);
    Ok(command)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaunchOutput {
    AppLog,
    Discard,
}

/// Runs a launch in a session of its own, its output to the apps' pipe, or
/// nowhere where nothing reads it, and waits for it to finish, as
/// `gio launch` does once the app has started.
pub(super) fn run_launch(command: &mut Command, destination: LaunchOutput) -> Result<(), String> {
    run_launch_with_log(command, destination, Path::new(APPS_OUTPUT), Path::new(APPS_LOG))
}

fn run_launch_with_log(
    command: &mut Command,
    destination: LaunchOutput,
    output: &Path,
    log_path: &Path,
) -> Result<(), String> {
    let mark = match destination {
        LaunchOutput::Discard => {
            command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            None
        }
        LaunchOutput::AppLog => match open_apps_output(output) {
            Ok(out) => {
                let mark = LogMark::now(log_path);
                command.stdout(out.try_clone().map_err(|e| e.to_string())?).stderr(out);
                Some(mark)
            }
            Err(error) => {
                eprintln!(
                    "crowbar-launcher: {} cannot be opened ({error}), so the app's output goes nowhere",
                    output.display()
                );
                command.stdout(Stdio::null()).stderr(Stdio::null());
                None
            }
        },
    };
    sys::new_session(command);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    match wait_for_launch(&mut child, LAUNCH_TIMEOUT).map_err(|e| e.to_string())? {
        LaunchEnd::Exited(status) if status.success() => Ok(()),
        LaunchEnd::Exited(_) => match mark.and_then(|mark| mark.launch_diagnostic(DIAGNOSTIC_WAIT)) {
            Some(detail) => Err(format!("The application failed to launch: {detail}")),
            None => Err("The application failed to launch".into()),
        },
        LaunchEnd::TimedOut => Err(format!(
            "The launch took longer than {} seconds",
            LAUNCH_TIMEOUT.as_secs()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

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
    fn blender_keeps_the_session_desktop_and_the_file_to_open() {
        let entry = "/usr/share/applications/blender.desktop";
        let file = "/home/alex/Studio light.blend";
        let alex = person(Path::new("/home/alex"));
        let command = launch_command(Path::new(entry), &[file.into()], &alex);
        let environment: std::collections::HashMap<_, _> = command.get_envs().collect();
        for (name, value) in [
            ("XDG_CURRENT_DESKTOP", crowbar_person::app_environment::DESKTOP_NAMES),
            ("ORIGINAL_XDG_CURRENT_DESKTOP", "CrowbarOS"),
        ] {
            assert_eq!(
                environment[std::ffi::OsStr::new(name)],
                Some(std::ffi::OsStr::new(value))
            );
        }
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["launch", "--", entry, file]);
    }

    #[test]
    fn desktop_actions_keep_the_original_entry_location_and_literal_percent_codes() {
        let home = TempDir::new().unwrap();
        let entry = home.path().join("Éditor 100% \"draft\".desktop");
        let text = "[Desktop Entry]\nType=Application\nName=Edit\nExec=false\nActions=inspect;\n[Desktop Action inspect]\nName=Inspect\nExec=/usr/bin/echo %%k %k %c\n";
        std::fs::write(&entry, text).unwrap();
        let result = action_command(&entry, "inspect", &person(home.path()))
            .unwrap()
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            String::from_utf8(result.stdout).unwrap(),
            format!("%k file://{} Edit\n", crowbar_fs::percent_encode_path(&entry))
        );
    }

    #[test]
    fn gio_runs_only_the_selected_action_with_literal_arguments_and_parent_field_codes() {
        let home = TempDir::new().unwrap();
        let entry = home.path().join("browser.desktop");
        let text = r#"[Desktop Entry]
Type=Application
Name=My Browser
Exec=/usr/bin/false
Actions=private;hidden;
Icon=browser
[Desktop Action private]
Name=New private window
Exec=/usr/bin/echo --private "two words" "$HOME" %c %i %U
[Desktop Action hidden]
Hidden=true
Name=Hidden
Exec=/usr/bin/true
[Desktop Action unlisted]
Name=Unlisted
Exec=/usr/bin/true
"#;
        std::fs::write(&entry, text).unwrap();
        let person = person(home.path());
        for id in ["", "hidden", "unlisted", "private;hidden"] {
            assert!(action_command(&entry, id, &person).is_err());
        }
        let mut command = action_command(&entry, "private", &person).unwrap();
        std::fs::write(
            &entry,
            text.replace("Type=Application", "Type=Application\nHidden=true"),
        )
        .unwrap();
        assert!(action_command(&entry, "private", &person).is_err());
        let result = command.output().unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"--private two words $HOME My Browser --icon browser\n");
        std::fs::write(&entry, "x".repeat(65537)).unwrap();
        assert!(action_command(&entry, "private", &person).is_err());
    }

    #[test]
    fn the_app_and_its_actions_get_the_launchs_token_and_nothing_else_does() {
        let home = TempDir::new().unwrap();
        let entry = home.path().join("app.desktop");
        std::fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nName=App\nExec=/usr/bin/env\nActions=new;\n[Desktop Action new]\nName=New\nExec=/usr/bin/env\n",
        )
        .unwrap();
        let person = person(home.path());
        let token: ActivationToken = "0123456789abcdef".to_owned().try_into().unwrap();
        for given in [Some(&token), None] {
            for mut command in [
                launch_command(&entry, &[], &person),
                action_command(&entry, "new", &person).unwrap(),
            ] {
                set_activation(&mut command, given);
                let result = command.output().unwrap();
                assert!(result.status.success(), "{result:?}");
                let env = String::from_utf8(result.stdout).unwrap();
                for name in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
                    let value = env.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('='));
                    assert_eq!(value, given.map(ActivationToken::as_str), "{name}");
                }
            }
        }
    }

    #[test]
    fn any_desktop_entry_launches_by_its_full_path() {
        let home = TempDir::new().unwrap();
        let entry = home.path().join(".local/share/applications/mine.desktop");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "[Desktop Entry]\n").unwrap();
        assert_eq!(desktop_path(entry.to_str().unwrap()), Ok(entry.clone()));
        let script = home.path().join("script.sh");
        std::fs::write(&script, "").unwrap();
        for path in [
            "mine.desktop",
            script.to_str().unwrap(),
            entry.parent().unwrap().to_str().unwrap(),
        ] {
            assert!(desktop_path(path).is_err(), "{path}");
        }
        let folder = home.path().join("x.desktop");
        std::fs::rename(entry.parent().unwrap(), &folder).unwrap();
        assert!(desktop_path(folder.to_str().unwrap()).is_err());
    }

    #[test]
    fn a_program_run_as_an_app_gets_the_apps_environment_alone_and_starts_in_the_persons_home() {
        let home = TempDir::new().unwrap();
        let alex = person(home.path());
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
        assert_eq!(
            Path::new(run("/bin/pwd").trim_end()),
            home.path().canonicalize().unwrap()
        );
    }

    #[test]
    fn a_program_run_as_an_app_is_given_its_arguments() {
        let home = TempDir::new().unwrap();
        let alex = person(home.path());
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
    fn discarded_launch_output_reaches_neither_the_app_log_nor_the_reply() {
        let dir = TempDir::new().unwrap();
        let log = dir.path().join("apps.log");
        std::fs::write(&log, "earlier line\n").unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "echo output; echo 'gio: https://example.org/login?test' >&2; exit 1",
        ]);
        let error = run_launch_with_log(&mut cmd, LaunchOutput::Discard, &log, &log).unwrap_err();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "earlier line\n");
        assert_eq!(error, "The application failed to launch");
    }

    #[test]
    fn failed_launch_includes_bounded_diagnostic_from_log() {
        let dir = TempDir::new().unwrap();
        let log = dir.path().join("apps.log");
        std::fs::write(&log, "earlier unrelated line\n").unwrap();

        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "echo 'noise line'; echo 'gio: Failed to execute child process (No such file or directory)' >&2; exit 1",
        ]);
        let err = run_launch_with_log(&mut cmd, LaunchOutput::AppLog, &log, &log).unwrap_err();
        assert_eq!(
            err,
            "The application failed to launch: gio: Failed to execute child process (No such file or directory)"
        );

        let mut quiet_cmd = Command::new("/bin/sh");
        quiet_cmd.args(["-c", "echo 'an app said this' >&2; exit 1"]);
        assert_eq!(
            run_launch_with_log(&mut quiet_cmd, LaunchOutput::AppLog, &log, &log).unwrap_err(),
            "The application failed to launch"
        );

        let long_msg = format!("gio: {}", "x".repeat(600));
        let mut long_cmd = Command::new("/bin/sh");
        long_cmd.args(["-c", "printf '%s\\n' \"$1\" >&2; exit 1", "_", &long_msg]);
        let bounded = run_launch_with_log(&mut long_cmd, LaunchOutput::AppLog, &log, &log).unwrap_err();
        assert!(
            bounded.starts_with("The application failed to launch: gio: "),
            "{bounded}"
        );
        assert!(bounded.len() <= "The application failed to launch: ".len() + 256);
    }

    #[test]
    fn an_app_starts_though_the_apps_output_is_not_there() {
        let dir = TempDir::new().unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo 'an app writing'; exit 0"]);
        assert_eq!(
            run_launch_with_log(
                &mut cmd,
                LaunchOutput::AppLog,
                &dir.path().join("output"),
                &dir.path().join("current")
            ),
            Ok(())
        );
    }

    #[test]
    fn settings_deep_link_uris_are_validated_safely_for_studio_and_lever_settings() {
        let dir = TempDir::new().unwrap();
        let studio = dir.path().join("com.crowbaros.StudioSettings.desktop");
        std::fs::write(
            &studio,
            "[Desktop Entry]\nType=Application\nName=Studio Settings\nExec=crowbaros-studio-settings %u\n",
        )
        .unwrap();
        let lever = dir.path().join("com.crowbaros.LeverSettings.desktop");
        std::fs::write(
            &lever,
            "[Desktop Entry]\nType=Application\nName=Lever Settings\nExec=crowbaros-lever-settings %u\n",
        )
        .unwrap();

        for page in crowbar_protocol::settings::STUDIO_SETTINGS_PAGES
            .into_iter()
            .chain(crowbar_protocol::settings::SETTINGS_PAGE_PARTS)
        {
            let args = vec![page.uri.to_owned()];
            assert_eq!(validate_launch_args(&args), Ok(()), "{}", page.uri);
            assert_eq!(
                crowbar_actions::apps::validate_args_for_desktop_file(&studio, &args),
                Ok(()),
                "{}",
                page.uri
            );
        }

        for page in crowbar_protocol::settings::LEVER_SETTINGS_PAGES {
            let args = vec![page.uri.to_owned()];
            assert_eq!(validate_launch_args(&args), Ok(()), "{}", page.uri);
            assert_eq!(
                crowbar_actions::apps::validate_args_for_desktop_file(&lever, &args),
                Ok(()),
                "{}",
                page.uri
            );
        }

        assert_eq!(
            validate_launch_args(&["crowbar-lever-settings://projects/p-123".into()]),
            Ok(())
        );
        for bad in [
            "crowbar-studio-settings://bogus",
            "crowbar-studio-settings://displays/../about",
            "crowbar-studio-settings://",
            "crowbar-lever-settings://projects/../General",
            "crowbar-lever-settings://unknown",
        ] {
            assert!(validate_launch_args(&[bad.into()]).is_err(), "{bad}");
        }
    }
}
