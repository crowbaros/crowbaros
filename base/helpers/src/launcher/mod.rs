//! The launcher service, `crowbar-launcher`: it starts the apps the shell or
//! the person asks for, as the person.
//!
//! runit starts it as root. It binds the shell's socket in a directory root
//! owns, so no app can take the socket's place, and then becomes the person's
//! account, with its groups, before it reads a request. Every app it starts
//! runs as the person, with their home, at the compositor's socket for apps
//! (ADR 0032), outside any Lever thread's control group (ADR 0050), as an app
//! would on any desktop. On the shell's socket it takes requests only from the
//! shell's user ID: launching apps, read-only preferences and bounded
//! wallpaper pixels from fixed filenames, the person's launcher entries with
//! drawn icons (ADR 0040), and quick controls (audio, Wi-Fi, Bluetooth,
//! backlight, themes, power). On a second socket inside the person's private
//! runtime directory (`/run/user/<uid>/crowbar-launcher/socket`), it takes
//! `launch` requests (with optional file or link arguments) from the person's
//! user ID alone, so `crowbar apps start` (ADR 0049) starts apps as the
//! person's apps from a terminal, console, SSH, or Lever thread tool call.
//!
//! Before it serves, it starts the person's session bus (ADR 0041), and it
//! keeps it running. Beside it, it keeps the person's accessibility bus
//! running (ADR 0046, ADR 0047).

mod accessibility_bus;
pub(crate) mod app;
pub(crate) mod launcher_entries;
mod person_state;
mod quick_controls;
mod session_bus;

use crate::request;
use crate::sys::{self, Account};
pub use quick_controls::PowerAction;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const SOCKET: &str = "/run/crowbar-launch/socket";
const SHELL: &str = "crowbar-shell";
/// Longest request line accepted on the person's launch socket, newline included.
const MAX_PERSON_REQUEST: usize = crowbar_ipc::line::MAX_LAUNCH_REQUEST_BYTES;

/// Where the person's own programs (such as `crowbar apps start`) reach the
/// launcher service, inside the person's private runtime directory.
pub fn person_socket(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}/crowbar-launcher/socket"))
}

/// Captured result of running a short-lived tool command (`wpctl`, `dbus-send`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Port for external commands executed by the launcher service so every
/// operation in `answer()` is testable in-process.
pub trait CommandRunner {
    /// Launches a detached command in its own session (`gio launch`).
    fn launch(&mut self, command: &mut Command) -> Result<(), String>;
    /// Runs a short-lived tool command and returns its captured output.
    fn output(&mut self, command: &mut Command) -> Result<CommandOutput, String>;
    /// Asks Base's root helper for a power act without waiting for the
    /// person's answer at Fulcrum's ask.
    fn power(&mut self, action: PowerAction) -> Result<(), String>;
}

struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn launch(&mut self, command: &mut Command) -> Result<(), String> {
        app::run_launch(command)
    }

    fn output(&mut self, command: &mut Command) -> Result<CommandOutput, String> {
        let out = command.output().map_err(|e| e.to_string())?;
        Ok(CommandOutput {
            success: out.status.success(),
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    fn power(&mut self, action: PowerAction) -> Result<(), String> {
        quick_controls::ask_root_helper(action)
    }
}

fn deserialize_non_null_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Themes {},
    ApplyTheme {
        id: String,
        #[serde(default, deserialize_with = "deserialize_non_null_string")]
        background: Option<String>,
    },
    CycleBackground {},
    Appearance {},
    WallpaperInfo {},
    WallpaperData {
        revision: String,
    },
    InputPreferences {},
    PowerPreferences {},
    DrawerPlace {},
    SaveDrawerPlace {
        fraction: Option<f64>,
        popped: bool,
    },
    DockPins {},
    SaveDockPins {
        pins: Vec<String>,
    },
    LauncherEntries {},
    Launch {
        desktop: String,
        #[serde(default)]
        args: Vec<String>,
    },
    SaveScreenshot {
        stamp: String,
        bytes: u64,
    },
    OpenScreenshot {
        name: String,
    },
    QuickStatus {},
    SetVolume {
        percent: u64,
    },
    StepVolume {
        delta: i64,
    },
    ToggleMute {},
    ToggleMicMute {},
    SetBrightness {
        percent: u64,
    },
    StepBrightness {
        delta: i64,
    },
    SetWifiPower {
        powered: bool,
    },
    SetBluetoothPower {
        powered: bool,
    },
    Power {
        action: PowerAction,
    },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum PersonRequest {
    Launch {
        desktop: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

fn run_launch_request(
    desktop: &str,
    args: &[String],
    person: &Account,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    let entry = app::desktop_path(desktop)?;
    app::validate_launch_args(args)?;
    crowbar_actions::apps::validate_args_for_desktop_file(&entry, args)?;
    runner.launch(&mut app::launch_command(&entry, args, person))?;
    Ok(json!({"ok": true}))
}

fn dispatch(
    request: Request,
    payload: &mut impl Read,
    person: &Account,
    backlight_root: &Path,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    match request {
        Request::Themes {} => Ok(person_state::list_themes(person)),
        Request::ApplyTheme { id, background } => person_state::apply_theme(person, &id, background.as_deref()),
        Request::CycleBackground {} => person_state::cycle_background(person),
        Request::Appearance {} => {
            Ok(json!({"ok": true, "preferences": person_state::appearance(&person.dir, person.uid)?}))
        }
        Request::WallpaperInfo {} => {
            Ok(json!({"ok": true, "wallpaper": person_state::wallpaper_info(&person.dir, person.uid)?}))
        }
        Request::WallpaperData { revision } => person_state::wallpaper_data(&person.dir, person.uid, &revision),
        Request::InputPreferences {} => {
            Ok(json!({"ok": true, "preferences": person_state::preferences(&person.dir, person.uid, "input.json")?}))
        }
        Request::PowerPreferences {} => {
            Ok(json!({"ok": true, "preferences": person_state::preferences(&person.dir, person.uid, "power.json")?}))
        }
        Request::DrawerPlace {} => {
            Ok(json!({"ok": true, "place": person_state::drawer_place(&person.dir, person.uid)?}))
        }
        Request::SaveDrawerPlace { fraction, popped } => person_state::save_drawer_place(person, fraction, popped),
        Request::DockPins {} => Ok(json!({"ok": true, "pins": person_state::dock_pins(&person.dir, person.uid)?})),
        Request::SaveDockPins { pins } => person_state::save_dock_pins(person, &pins),
        Request::LauncherEntries {} => {
            launcher_entries::reply(&launcher_entries::Places::for_person(person), &app::app_path(person))
        }
        Request::Launch { desktop, args } => run_launch_request(&desktop, &args, person, runner),
        Request::SaveScreenshot { stamp, bytes } => {
            let name = crowbar_fs::screenshot::save(&person.dir, &stamp, bytes, payload).map_err(|e| e.to_string())?;
            Ok(json!({"ok":true,"name":name}))
        }
        Request::OpenScreenshot { name } => {
            if !crowbar_fs::screenshot::valid_filename(&name) {
                return Err("Invalid screenshot name".into());
            }
            let path = person.dir.join("Pictures/Screenshots").join(name);
            runner.launch(
                app::app_command("/usr/bin/gio", person, &app::system_locale(Path::new(app::LOCALE)))
                    .arg("open")
                    .arg(path),
            )?;
            Ok(json!({"ok":true}))
        }
        Request::QuickStatus {} => Ok(quick_controls::quick_status(person, backlight_root, runner)),
        Request::SetVolume { percent } => quick_controls::set_volume(person, percent, runner),
        Request::StepVolume { delta } => quick_controls::step_volume(person, delta, runner),
        Request::ToggleMute {} => quick_controls::toggle_mute(person, runner),
        Request::ToggleMicMute {} => quick_controls::toggle_mic_mute(person, runner),
        Request::SetBrightness { percent } => {
            let brightness = quick_controls::set_brightness_in(backlight_root, percent.min(100) as u32)?;
            Ok(json!({"ok": true, "brightness": brightness}))
        }
        Request::StepBrightness { delta } => {
            let brightness = quick_controls::step_brightness_in(backlight_root, delta)?;
            Ok(json!({"ok": true, "brightness": brightness}))
        }
        Request::SetWifiPower { powered } => quick_controls::set_wifi_power(person, powered, runner),
        Request::SetBluetoothPower { powered } => quick_controls::set_bluetooth_power(person, powered, runner),
        Request::Power { action } => quick_controls::run_power(action, runner),
    }
}

/// The reply to one connection from a peer with this user ID. Only the
/// shell's is read.
pub fn answer(
    peer: u32,
    shell_uid: u32,
    stream: &mut impl Read,
    person: &Account,
    backlight_root: &Path,
    runner: &mut dyn CommandRunner,
) -> Value {
    let reply = (|| {
        if peer != shell_uid {
            return Err("Only the shell may make a request".to_string());
        }
        let mut reader = std::io::BufReader::new(stream);
        let line = request::read_buffered_line(&mut reader, request::MAX_REQUEST)?;
        let raw: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
        if !raw.is_object() {
            return Err("A request must be a JSON object".to_string());
        }
        let parsed: Request = serde_json::from_value(raw).map_err(|e| e.to_string())?;
        dispatch(parsed, &mut reader, person, backlight_root, runner)
    })();
    reply.unwrap_or_else(request::refusal)
}

/// The reply to one connection on the person's launch socket. Only the
/// person's account is served, and only `launch` requests are accepted.
pub fn answer_person(peer: u32, stream: &mut impl Read, person: &Account, runner: &mut dyn CommandRunner) -> Value {
    let reply = (|| {
        if peer != person.uid {
            return Err("Only the person's account may make a request".to_string());
        }
        let line = request::read_line(stream, MAX_PERSON_REQUEST)?;
        let raw: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
        if !raw.is_object() {
            return Err("A request must be a JSON object".to_string());
        }
        let parsed: PersonRequest = serde_json::from_value(raw).map_err(|e| e.to_string())?;
        match parsed {
            PersonRequest::Launch { desktop, args } => run_launch_request(&desktop, &args, person, runner),
        }
    })();
    reply.unwrap_or_else(request::refusal)
}

/// Answers one connection on the launcher's shell socket.
pub fn serve_one(
    listener: &UnixListener,
    shell_uid: u32,
    person: &Account,
    backlight_root: &Path,
    runner: &mut dyn CommandRunner,
) {
    let Ok((mut connection, _)) = listener.accept() else {
        return;
    };
    let _ = connection.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = connection.set_write_timeout(Some(Duration::from_secs(2)));
    let reply = match sys::peer_uid(&connection) {
        Ok(peer) => answer(peer, shell_uid, &mut connection, person, backlight_root, runner),
        Err(error) => request::refusal(error),
    };
    let _ = connection.write_all(format!("{reply}\n").as_bytes());
}

/// Answers one connection on the launcher's person socket.
pub fn serve_one_person(listener: &UnixListener, person: &Account, runner: &mut dyn CommandRunner) {
    let Ok((mut connection, _)) = listener.accept() else {
        return;
    };
    let _ = connection.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = connection.set_write_timeout(Some(Duration::from_secs(2)));
    let reply = match sys::peer_uid(&connection) {
        Ok(peer) => answer_person(peer, &mut connection, person, runner),
        Err(error) => request::refusal(error),
    };
    let _ = connection.write_all(format!("{reply}\n").as_bytes());
}

/// Binds the person's private launch socket (`0700` directory, `0600` socket).
fn listen_person(path: &Path) -> io::Result<UnixListener> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// `crowbar-launcher`, as runit starts it, or `crowbar-launcher as-app`, as
/// the Harness's service does.
pub fn main(args: &[String]) -> Result<(), String> {
    let uid = crate::PERSON_UID;
    if let Some(("as-app", command)) = args.split_first().map(|(first, rest)| (first.as_str(), rest)) {
        let person = sys::require(sys::account_by_uid(uid), &format!("with user ID {uid}"))?;
        let mut command = app::as_app(
            command,
            sys::uid(),
            &person,
            &app::system_locale(Path::new(app::LOCALE)),
        )?;
        let error = command.exec();
        return Err(format!("{:?}: {error}", command.get_program()));
    }
    if !args.is_empty() {
        return Err("usage: crowbar-launcher [as-app PROGRAM [ARGS]]".into());
    }
    let shell = sys::require(sys::account_by_name(SHELL), SHELL)?;
    let person = sys::require(sys::account_by_uid(uid), &format!("with user ID {uid}"))?;
    // Bind before dropping root so the person's apps cannot replace or unlink the shell's socket.
    let listener = sys::listen_as(Path::new(SOCKET), 0, shell.gid).map_err(|e| e.to_string())?;
    sys::become_account(&person).map_err(|e| format!("The launcher could not become the person: {e}"))?;
    start_session_bus(&person);
    start_accessibility_bus(&person);
    let person_listener = listen_person(&person_socket(person.uid))
        .map_err(|e| format!("The launcher could not bind the person socket: {e}"))?;
    let person_for_thread = person.clone();
    std::thread::spawn(move || {
        let mut runner = SystemRunner;
        loop {
            serve_one_person(&person_listener, &person_for_thread, &mut runner);
        }
    });
    let mut runner = SystemRunner;
    let backlight = Path::new(quick_controls::BACKLIGHT_ROOT);
    loop {
        serve_one(&listener, shell.uid, &person, backlight, &mut runner);
    }
}

/// Starts the person's session bus and waits until it answers, so the first
/// app finds it, and keeps it running from a thread of its own. Without one,
/// the launcher serves all the same, and the thread goes on trying.
fn start_session_bus(person: &Account) {
    let socket = session_bus::socket(person.uid);
    let locale = app::system_locale(Path::new(app::LOCALE));
    let person = person.clone();
    let mut spawn = {
        let socket = socket.clone();
        move || session_bus::daemon_command(&socket, &person, &locale).spawn()
    };
    let mut log = |line: &str| eprintln!("crowbar-launcher: {line}");
    let first = session_bus::start(&mut spawn, &socket, session_bus::TIMING)
        .inspect(|bus| {
            log(&format!(
                "The session bus answers at {}, as process {}",
                socket.display(),
                bus.id()
            ))
        })
        .inspect_err(|error| log(error))
        .ok();
    std::thread::spawn(move || {
        session_bus::keep_running(first, &mut spawn, &socket, session_bus::TIMING, &mut log, None)
    });
}

/// Keeps the person's accessibility bus running, from a thread of its own,
/// once the session bus it sits on has been started.
fn start_accessibility_bus(person: &Account) {
    let socket = accessibility_bus::socket(person.uid);
    let locale = app::system_locale(Path::new(app::LOCALE));
    let person = person.clone();
    std::thread::spawn(move || {
        let mut spawn = || accessibility_bus::launcher_command(&person, &locale).spawn();
        let mut enable = || accessibility_bus::enable_status(&person, &locale);
        let mut log = |line: &str| eprintln!("crowbar-launcher: {line}");
        accessibility_bus::keep_running(
            &mut spawn,
            &mut enable,
            &socket,
            accessibility_bus::TIMING,
            &mut log,
            None,
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::app::{app_environment, as_app, desktop_path, system_locale};
    use crate::launcher::person_state::appearance;
    use crate::sys::tests::TempDir;
    use base64::Engine;
    use crowbar_actions::power::PowerAct;
    use crowbar_theme::wallpaper;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::fs::File;
    use std::path::PathBuf;

    type OutputHandler = Box<dyn FnMut(&RecordedCommand) -> Result<CommandOutput, String>>;

    const SHELL_UID: u32 = 1001;

    fn person(home: &Path) -> Account {
        Account {
            name: "alex".into(),
            uid: crate::sys::uid(),
            gid: 0,
            dir: home.into(),
            shell: "/bin/bash".into(),
        }
    }

    #[derive(Clone, Debug)]
    struct RecordedCommand {
        program: String,
        args: Vec<String>,
        env: Vec<(String, Option<String>)>,
        cwd: Option<PathBuf>,
    }

    impl RecordedCommand {
        fn from_command(command: &Command) -> Self {
            Self {
                program: command.get_program().to_string_lossy().into_owned(),
                args: command.get_args().map(|a| a.to_string_lossy().into_owned()).collect(),
                env: command
                    .get_envs()
                    .map(|(k, v)| {
                        (
                            k.to_string_lossy().into_owned(),
                            v.map(|v| v.to_string_lossy().into_owned()),
                        )
                    })
                    .collect(),
                cwd: command.get_current_dir().map(ToOwned::to_owned),
            }
        }
    }

    struct FakeRunner {
        launched: Vec<RecordedCommand>,
        powered: Vec<PowerAction>,
        outputs_ran: Vec<RecordedCommand>,
        launch_result: Result<(), String>,
        output_handler: OutputHandler,
    }

    impl FakeRunner {
        fn new() -> Self {
            Self {
                launched: Vec::new(),
                powered: Vec::new(),
                outputs_ran: Vec::new(),
                launch_result: Ok(()),
                output_handler: Box::new(|_| {
                    Ok(CommandOutput {
                        success: false,
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                }),
            }
        }

        fn with_outputs(mut responses: VecDeque<Result<CommandOutput, String>>) -> Self {
            Self {
                output_handler: Box::new(move |_| {
                    responses.pop_front().unwrap_or_else(|| {
                        Ok(CommandOutput {
                            success: false,
                            stdout: Vec::new(),
                            stderr: Vec::new(),
                        })
                    })
                }),
                ..Self::new()
            }
        }

        fn with_handler(handler: impl FnMut(&RecordedCommand) -> Result<CommandOutput, String> + 'static) -> Self {
            Self {
                output_handler: Box::new(handler),
                ..Self::new()
            }
        }
    }

    impl CommandRunner for FakeRunner {
        fn launch(&mut self, command: &mut Command) -> Result<(), String> {
            self.launched.push(RecordedCommand::from_command(command));
            self.launch_result.clone()
        }

        fn output(&mut self, command: &mut Command) -> Result<CommandOutput, String> {
            let recorded = RecordedCommand::from_command(command);
            let res = (self.output_handler)(&recorded);
            self.outputs_ran.push(recorded);
            res
        }

        fn power(&mut self, action: PowerAction) -> Result<(), String> {
            self.powered.push(action);
            Ok(())
        }
    }

    fn ok_out(stdout: &str) -> Result<CommandOutput, String> {
        Ok(CommandOutput {
            success: true,
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        })
    }

    fn fail_out(stderr: &str) -> Result<CommandOutput, String> {
        Ok(CommandOutput {
            success: false,
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        })
    }

    /// The reply to `line` from `peer`, and every command recorded (both launched and output).
    fn ask(line: &[u8], peer: u32, person: &Account) -> (serde_json::Value, Vec<RecordedCommand>) {
        let backlight = TempDir::new();
        let mut runner = FakeRunner::new();
        let reply = answer(peer, SHELL_UID, &mut &line[..], person, &backlight.0, &mut runner);
        let mut ran = runner.launched;
        ran.extend(runner.outputs_ran);
        (reply, ran)
    }

    struct Home {
        dir: TempDir,
    }

    impl Home {
        fn new() -> Home {
            let dir = TempDir::new();
            std::fs::create_dir_all(dir.0.join(".config/crowbaros")).unwrap();
            Home { dir }
        }
        fn path(&self) -> &Path {
            &self.dir.0
        }
        fn folder(&self) -> PathBuf {
            self.dir.0.join(".config/crowbaros")
        }
        fn read(&self, uid: u32) -> Result<Option<serde_json::Value>, String> {
            appearance(self.path(), uid)
        }
    }

    #[test]
    fn screenshot_header_and_png_can_arrive_in_the_same_socket_read() {
        let home = Home::new();
        let person = person(home.path());
        let png = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=",
        )
        .unwrap();
        let mut request = format!(
            "{}\n",
            json!({"op":"save_screenshot","stamp":"20261204-132244", "bytes":png.len()})
        )
        .into_bytes();
        request.extend_from_slice(&png);
        assert_eq!(ask(&request, 1003, &person).0["ok"], false);
        assert!(!home.path().join("Pictures").exists());
        let (reply, commands) = ask(&request, SHELL_UID, &person);
        assert_eq!(reply, json!({"ok":true,"name":"screenshot-20261204-132244.png"}));
        assert!(commands.is_empty());
        assert_eq!(
            std::fs::read(home.path().join("Pictures/Screenshots/screenshot-20261204-132244.png")).unwrap(),
            png
        );
    }

    #[test]
    fn only_the_shell_may_make_a_request() {
        let home = Home::new();
        for peer in [0, 1003, 1000, 1002] {
            let (reply, ran) = ask(
                b"{\"op\":\"launch\",\"desktop\":\"/usr/share/applications/foot.desktop\"}\n",
                peer,
                &person(home.path()),
            );
            assert_eq!(
                reply,
                json!({"ok": false, "error": "Only the shell may make a request"}),
                "{peer}"
            );
            assert!(ran.is_empty());
        }
    }

    #[test]
    fn the_shell_reads_the_persons_appearance() {
        let home = Home::new();
        std::fs::write(home.folder().join("appearance.json"), r#"{"theme":"light"}"#).unwrap();
        let (reply, _) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person(home.path()));
        assert_eq!(reply, json!({"ok": true, "preferences": {"theme": "light"}}));
    }

    #[test]
    fn saved_input_and_power_are_available_only_to_the_shell_from_fixed_files() {
        let home = Home::new();
        let person = person(home.path());
        for (op, filename, saved) in [
            (
                "input_preferences",
                "input.json",
                json!({"schema_version": 1, "layout": "gb"}),
            ),
            (
                "power_preferences",
                "power.json",
                json!({"schema_version": 1, "lock_after_secs": 600}),
            ),
        ] {
            let request = format!("{}\n", json!({"op": op}));
            let (reply, _) = ask(request.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply, json!({"ok": true, "preferences": null}));
            std::fs::write(home.folder().join(filename), saved.to_string()).unwrap();
            let (reply, ran) = ask(request.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply, json!({"ok": true, "preferences": saved}));
            assert!(ran.is_empty());
            // Use SHELL_UID + 1 rather than sys::uid(), which may equal SHELL_UID on CI runners.
            let (reply, _) = ask(request.as_bytes(), SHELL_UID + 1, &person);
            assert_eq!(reply["ok"], false);
            let request_with_path = format!("{}\n", json!({"op": op, "path": "/etc/shadow"}));
            let (reply, _) = ask(request_with_path.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply["ok"], false);
            std::fs::remove_file(home.folder().join(filename)).unwrap();
            std::os::unix::fs::symlink("appearance.json", home.folder().join(filename)).unwrap();
            std::fs::write(home.folder().join("appearance.json"), "{}").unwrap();
            let (reply, _) = ask(request.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply["ok"], false);
        }
    }

    #[test]
    fn the_shell_alone_reads_the_persons_launcher_entries_and_names_no_path() {
        let home = Home::new();
        let person = person(home.path());
        let entry = home.path().join(".local/share/applications/mine.desktop");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "[Desktop Entry]\nType=Application\nName=Mine\nExec=true\n").unwrap();
        let (reply, ran) = ask(b"{\"op\":\"launcher_entries\"}\n", SHELL_UID, &person);
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["entries"][0]["id"], "mine.desktop");
        assert_eq!(reply["entries"][0]["path"], entry.to_str().unwrap());
        assert!(reply.to_string().len() < launcher_entries::MAX_REPLY_BYTES);
        assert!(ran.is_empty());
        for (line, peer) in [
            (json!({"op": "launcher_entries"}), SHELL_UID + 1),
            (json!({"op": "launcher_entries", "path": "/etc"}), SHELL_UID),
            (json!({"op": "launcher_entries", "home": "/root"}), SHELL_UID),
        ] {
            let (reply, ran) = ask(format!("{line}\n").as_bytes(), peer, &person);
            assert_eq!(reply["ok"], false, "{line}");
            assert!(reply.get("entries").is_none());
            assert!(ran.is_empty());
        }
    }

    #[test]
    fn a_launch_runs_gio_as_the_launcher_itself_at_the_persons_socket() {
        let home = Home::new();
        let backlight = TempDir::new();
        let entry = home.path().join("foot.desktop");
        std::fs::write(&entry, "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot %F\n").unwrap();
        let line = format!("{}\n", json!({"op": "launch", "desktop": entry}));
        let mut runner = FakeRunner::new();
        let reply = answer(
            SHELL_UID,
            SHELL_UID,
            &mut line.as_bytes(),
            &person(home.path()),
            &backlight.0,
            &mut runner,
        );
        assert_eq!(reply, json!({"ok": true}));
        let launched = &runner.launched[0];
        assert_eq!(launched.program, "/usr/bin/gio");
        assert_eq!(launched.args, ["launch", entry.to_str().unwrap()]);
        assert!(
            launched
                .env
                .contains(&("WAYLAND_DISPLAY".into(), Some("wayland-0".into())))
        );
        let bus = format!("unix:path=/run/user/{}/bus", crate::sys::uid());
        assert!(launched.env.contains(&("DBUS_SESSION_BUS_ADDRESS".into(), Some(bus))));
        assert_eq!(launched.cwd.as_deref(), Some(home.path()));
    }

    #[test]
    fn a_failed_launch_is_reported() {
        let home = Home::new();
        let backlight = TempDir::new();
        let entry = home.path().join("broken.desktop");
        std::fs::write(&entry, "").unwrap();
        let line = format!("{}\n", json!({"op": "launch", "desktop": entry}));
        let mut runner = FakeRunner::new();
        runner.launch_result = Err("The application failed to launch".into());
        let reply = answer(
            SHELL_UID,
            SHELL_UID,
            &mut line.as_bytes(),
            &person(home.path()),
            &backlight.0,
            &mut runner,
        );
        assert_eq!(reply, json!({"ok": false, "error": "The application failed to launch"}));
    }

    #[test]
    fn a_malformed_or_unknown_request_is_refused() {
        let home = Home::new();
        let long = [b"x".repeat(5000), b"\n".to_vec()].concat();
        for line in [
            b"{\"op\":\"appearance\"}".as_slice(),
            b"[]\n",
            b"[\"appearance\"]\n",
            b"42\n",
            b"{\"op\":\"run\",\"command\":\"sh\"}\n",
            b"{\"op\":\"launch\",\"desktop\":\"/usr/share/applications/foot.desktop\",\"uid\":0}\n",
            b"{\"op\":\"launch\",\"desktop\":1}\n",
            b"{\"op\":\"appearance\",\"path\":\"/etc/shadow\"}\n",
            b"{\"op\":\"apply_theme\",\"id\":\"nord\",\"background\":null}\n",
            b"{\"op\":\"quick_status\",\"extra\":true}\n",
            b"{\"op\":\"set_volume\",\"percent\":-5}\n",
            b"{\"op\":\"set_brightness\",\"percent\":\"50\"}\n",
            b"{\"op\":\"set_wifi_power\",\"powered\":\"yes\"}\n",
            &long,
        ] {
            let (reply, ran) = ask(line, SHELL_UID, &person(home.path()));
            assert_eq!(
                reply["ok"],
                false,
                "{}",
                String::from_utf8_lossy(&line[..line.len().min(40)])
            );
            assert!(ran.is_empty());
        }
    }

    #[test]
    fn zero_arg_requests_use_struct_variants_and_reject_extra_fields() {
        for op in [
            "themes",
            "cycle_background",
            "appearance",
            "wallpaper_info",
            "input_preferences",
            "power_preferences",
            "drawer_place",
            "dock_pins",
            "launcher_entries",
            "quick_status",
            "toggle_mute",
            "toggle_mic_mute",
        ] {
            let err = serde_json::from_value::<Request>(json!({ "op": op, "extra": true }));
            assert!(err.is_err(), "{op} must reject unknown fields");
        }

        let src = include_str!("mod.rs");
        for enum_head in ["enum Request {", "enum PersonRequest {"] {
            let body = src.split_once(enum_head).unwrap().1;
            let mut depth = 1usize;
            let mut prev_non_ws = '{';
            let mut chars = body.chars().peekable();
            while let Some(c) = chars.next() {
                if c == '/' && chars.peek() == Some(&'/') {
                    for nc in chars.by_ref() {
                        if nc == '\n' {
                            break;
                        }
                    }
                    continue;
                }
                if c == '"' {
                    while let Some(sc) = chars.next() {
                        if sc == '\\' {
                            let _ = chars.next();
                        } else if sc == '"' {
                            break;
                        }
                    }
                    prev_non_ws = '"';
                    continue;
                }
                if c == '#' && chars.peek() == Some(&'[') {
                    chars.next();
                    let mut bracket = 1usize;
                    while let Some(ac) = chars.next() {
                        if ac == '"' {
                            while let Some(sc) = chars.next() {
                                if sc == '\\' {
                                    let _ = chars.next();
                                } else if sc == '"' {
                                    break;
                                }
                            }
                        } else if ac == '[' {
                            bracket += 1;
                        } else if ac == ']' {
                            bracket -= 1;
                            if bracket == 0 {
                                break;
                            }
                        }
                    }
                    continue;
                }
                match c {
                    '{' => {
                        depth += 1;
                        prev_non_ws = '{';
                    }
                    '}' => {
                        if depth == 1 && prev_non_ws != '{' && prev_non_ws != ',' && prev_non_ws != '}' {
                            panic!("{enum_head} contains a non-struct variant");
                        }
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        prev_non_ws = '}';
                    }
                    ',' if depth == 1 => {
                        assert_eq!(
                            prev_non_ws, '}',
                            "{enum_head} variants must use struct syntax `{{}}` so serde deny_unknown_fields applies"
                        );
                        prev_non_ws = ',';
                    }
                    c if !c.is_whitespace() => prev_non_ws = c,
                    _ => {}
                }
            }
            assert_eq!(depth, 0);
        }
    }

    #[test]
    fn absent_and_regular_preferences() {
        let home = Home::new();
        assert_eq!(home.read(crate::sys::uid()), Ok(None));
        std::fs::write(home.folder().join("appearance.json"), r#"{"theme":"light"}"#).unwrap();
        assert_eq!(home.read(crate::sys::uid()), Ok(Some(json!({"theme": "light"}))));
    }

    fn save_wallpaper(home: &Home, revision: [u8; 16]) -> Vec<u8> {
        let bytes = wallpaper::encode(2, 1, revision, &[255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        std::fs::write(home.folder().join(wallpaper::FILE_NAME), &bytes).unwrap();
        bytes
    }

    #[test]
    fn the_shell_reads_wallpaper_metadata_then_the_same_revision_pixels() {
        let home = Home::new();
        let person = person(home.path());
        let (reply, ran) = ask(b"{\"op\":\"wallpaper_info\"}\n", SHELL_UID, &person);
        assert_eq!(reply, json!({"ok": true, "wallpaper": null}));
        assert!(ran.is_empty());
        let bytes = save_wallpaper(&home, [0xab; 16]);
        let (reply, ran) = ask(b"{\"op\":\"wallpaper_info\"}\n", SHELL_UID, &person);
        assert_eq!(
            reply,
            json!({"ok": true, "wallpaper": {
                "revision": "abababababababababababababababab", "width": 2, "height": 1,
            }})
        );
        assert!(ran.is_empty());
        let line = format!(
            "{}\n",
            json!({"op": "wallpaper_data", "revision": reply["wallpaper"]["revision"]})
        );
        let (data, ran) = ask(line.as_bytes(), SHELL_UID, &person);
        assert_eq!(data["ok"], true);
        assert_eq!(data["wallpaper"], reply["wallpaper"]);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(data["data"].as_str().unwrap())
                .unwrap(),
            bytes
        );
        assert!(ran.is_empty());
    }

    #[test]
    fn the_shell_saves_where_the_agents_surface_was_left_and_reads_it_back() {
        let home = Home::new();
        let person = person(home.path());
        let (none, _) = ask(b"{\"op\":\"drawer_place\"}\n", SHELL_UID, &person);
        assert_eq!(none, json!({"ok": true, "place": null}));

        let save = json!({"op":"save_drawer_place","fraction":0.5,"popped":true});
        let (saved, ran) = ask(format!("{save}\n").as_bytes(), SHELL_UID, &person);
        assert_eq!(saved, json!({"ok": true}));
        assert!(ran.is_empty());
        let (read, _) = ask(b"{\"op\":\"drawer_place\"}\n", SHELL_UID, &person);
        assert_eq!(read, json!({"ok": true, "place": {"fraction": 0.5, "popped": true}}));
        let file = home.folder().join("drawer.json");
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);

        let save = json!({"op":"save_drawer_place","fraction":null,"popped":false});
        assert_eq!(
            ask(format!("{save}\n").as_bytes(), SHELL_UID, &person).0,
            json!({"ok": true})
        );
        let (read, _) = ask(b"{\"op\":\"drawer_place\"}\n", SHELL_UID, &person);
        assert_eq!(read["place"], json!({"fraction": null, "popped": false}));

        for (peer, request) in [
            (
                SHELL_UID + 1,
                json!({"op":"save_drawer_place","fraction":0.4,"popped":true}),
            ),
            (SHELL_UID + 1, json!({"op":"drawer_place"})),
            (SHELL_UID, json!({"op":"save_drawer_place","fraction":40,"popped":true})),
            (
                SHELL_UID,
                json!({"op":"save_drawer_place","fraction":0.0,"popped":true}),
            ),
            (SHELL_UID, json!({"op":"save_drawer_place","fraction":0.4})),
            (
                SHELL_UID,
                json!({"op":"save_drawer_place","fraction":0.4,"popped":true,"path":"/etc/shadow"}),
            ),
            (
                SHELL_UID,
                json!({"op":"save_drawer_place","fraction":"wide","popped":true}),
            ),
            (SHELL_UID, json!({"op":"drawer_place","path":"/etc/shadow"})),
        ] {
            let (reply, ran) = ask(format!("{request}\n").as_bytes(), peer, &person);
            assert_eq!(reply["ok"], false, "{request}");
            assert!(ran.is_empty());
        }
        let (read, _) = ask(b"{\"op\":\"drawer_place\"}\n", SHELL_UID, &person);
        assert_eq!(read["place"], json!({"fraction": null, "popped": false}));

        let elsewhere = home.path().join("elsewhere.json");
        std::fs::write(&elsewhere, "untouched").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        let save = json!({"op":"save_drawer_place","fraction":0.7,"popped":true});
        let _ = ask(format!("{save}\n").as_bytes(), SHELL_UID, &person);
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "untouched");
    }

    #[test]
    fn the_shell_saves_the_persons_dock_pins_and_reads_them_back() {
        let home = Home::new();
        let person = person(home.path());
        let (none, _) = ask(b"{\"op\":\"dock_pins\"}\n", SHELL_UID, &person);
        assert_eq!(none, json!({"ok": true, "pins": null}));

        let pins = json!([
            "foot.desktop",
            "My App.desktop",
            "Café.desktop",
            "org.example.App.desktop"
        ]);
        let save = json!({"op":"save_dock_pins","pins":pins});
        let (saved, ran) = ask(format!("{save}\n").as_bytes(), SHELL_UID, &person);
        assert_eq!(saved, json!({"ok": true}));
        assert!(ran.is_empty());
        let (read, _) = ask(b"{\"op\":\"dock_pins\"}\n", SHELL_UID, &person);
        assert_eq!(read, json!({"ok": true, "pins": {"pins": pins}}));
        let file = home.folder().join("dock.json");
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);

        let save = json!({"op":"save_dock_pins","pins":[]});
        assert_eq!(
            ask(format!("{save}\n").as_bytes(), SHELL_UID, &person).0,
            json!({"ok": true})
        );
        let (read, _) = ask(b"{\"op\":\"dock_pins\"}\n", SHELL_UID, &person);
        assert_eq!(read["pins"], json!({"pins": []}));

        let too_many: Vec<String> = (0..=person_state::MAX_PINS).map(|n| format!("a{n}.desktop")).collect();
        for (peer, request) in [
            (SHELL_UID + 1, json!({"op":"save_dock_pins","pins":["foot.desktop"]})),
            (SHELL_UID + 1, json!({"op":"dock_pins"})),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":["../../.bashrc"]})),
            (
                SHELL_UID,
                json!({"op":"save_dock_pins","pins":["/usr/share/applications/foot.desktop"]}),
            ),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":["foot"]})),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":[".desktop"]})),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":[".hidden.desktop"]})),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":["a\nb.desktop"]})),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":["a\u{0}b.desktop"]})),
            (
                SHELL_UID,
                json!({"op":"save_dock_pins","pins":[format!("{}.desktop", "a".repeat(248))]}),
            ),
            (
                SHELL_UID,
                json!({"op":"save_dock_pins","pins":["foot.desktop","foot.desktop"]}),
            ),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":too_many})),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":"foot.desktop"})),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":[1]})),
            (SHELL_UID, json!({"op":"save_dock_pins"})),
            (SHELL_UID, json!({"op":"save_dock_pins","pins":[],"path":"/etc/shadow"})),
            (SHELL_UID, json!({"op":"dock_pins","path":"/etc/shadow"})),
        ] {
            let (reply, ran) = ask(format!("{request}\n").as_bytes(), peer, &person);
            assert_eq!(reply["ok"], false, "{request}");
            assert!(ran.is_empty());
        }
        let (read, _) = ask(b"{\"op\":\"dock_pins\"}\n", SHELL_UID, &person);
        assert_eq!(read["pins"], json!({"pins": []}));

        let elsewhere = home.path().join("elsewhere.json");
        std::fs::write(&elsewhere, "untouched").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        let save = json!({"op":"save_dock_pins","pins":["foot.desktop"]});
        let _ = ask(format!("{save}\n").as_bytes(), SHELL_UID, &person);
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "untouched");
    }

    #[test]
    fn theme_requests_are_shell_only_and_never_accept_paths() {
        let home = Home::new();
        let person = person(home.path());
        for request in [
            json!({"op":"themes"}),
            json!({"op":"apply_theme","id":"nord"}),
            json!({"op":"cycle_background"}),
        ] {
            let line = format!("{request}\n");
            assert_eq!(ask(line.as_bytes(), SHELL_UID + 1, &person).0["ok"], false);
        }
        for request in [
            json!({"op":"themes","path":"/etc/shadow"}),
            json!({"op":"apply_theme","id":"../escape"}),
            json!({"op":"apply_theme","id":"nord","background":"../escape.png"}),
            json!({"op":"apply_theme","id":"nord","path":"/etc/shadow"}),
            json!({"op":"cycle_background","id":"nord"}),
        ] {
            let line = format!("{request}\n");
            let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply["ok"], false);
            assert!(ran.is_empty());
        }
        let (catalog, _) = ask(b"{\"op\":\"themes\"}\n", SHELL_UID, &person);
        assert_eq!(catalog["ok"], true);
        assert_eq!(catalog["themes"].as_array().unwrap().len(), 7);
        assert!(catalog["active"]["background_path"].is_null());
        let (applied, _) = ask(b"{\"op\":\"apply_theme\",\"id\":\"nord\"}\n", SHELL_UID, &person);
        assert_eq!(applied, json!({"ok": true}));
        let (after, _) = ask(b"{\"op\":\"themes\"}\n", SHELL_UID, &person);
        assert_eq!(after["active"]["theme_id"], "nord");
        assert!(after["active"]["background_path"].is_null());
    }

    #[test]
    fn wallpaper_requests_cannot_choose_paths_or_skip_the_shell_account() {
        let home = Home::new();
        save_wallpaper(&home, [0xab; 16]);
        let person = person(home.path());
        for request in [
            json!({"op": "wallpaper_info"}),
            json!({"op": "wallpaper_data", "revision": "abababababababababababababababab"}),
        ] {
            let line = format!("{request}\n");
            let (reply, ran) = ask(line.as_bytes(), SHELL_UID + 1, &person);
            assert_eq!(
                reply,
                json!({"ok": false, "error": "Only the shell may make a request"})
            );
            assert!(ran.is_empty());
        }
        for request in [
            json!({"op": "wallpaper_info", "path": "/etc/shadow"}),
            json!({"op": "wallpaper_data", "revision": "abababababababababababababababab", "path": "/etc/shadow"}),
            json!({"op": "wallpaper_data"}),
            json!({"op": "wallpaper_data", "revision": 2}),
            json!({"op": "wallpaper_data", "revision": "ABABABABABABABABABABABABABABABAB"}),
        ] {
            let line = format!("{request}\n");
            let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply["ok"], false);
            assert!(ran.is_empty());
        }
        let oversized = format!(
            "{}\n",
            json!({"op": "wallpaper_data", "revision": "a".repeat(request::MAX_REQUEST)})
        );
        assert_eq!(ask(oversized.as_bytes(), SHELL_UID, &person).0["ok"], false);
    }

    #[test]
    fn a_replaced_or_removed_wallpaper_is_not_returned_under_an_old_revision() {
        let home = Home::new();
        let original = save_wallpaper(&home, [0xab; 16]);
        let (old, _) = wallpaper::decode(&original).unwrap();
        save_wallpaper(&home, [0xcd; 16]);
        assert!(person_state::wallpaper_data(home.path(), sys::uid(), &old.revision).is_err());
        std::fs::remove_file(home.folder().join(wallpaper::FILE_NAME)).unwrap();
        assert!(person_state::wallpaper_data(home.path(), sys::uid(), &old.revision).is_err());
    }

    #[test]
    fn wallpaper_rejects_symlinks_in_the_file_and_both_config_directories() {
        let home = Home::new();
        let file = home.folder().join(wallpaper::FILE_NAME);
        let outside = home.path().join("unrelated.rgba");
        std::fs::write(&outside, wallpaper::encode(1, 1, [0; 16], &[0; 4]).unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &file).unwrap();
        assert!(person_state::wallpaper_info(home.path(), sys::uid()).is_err());
        assert!(person_state::wallpaper_data(home.path(), sys::uid(), &"00".repeat(16)).is_err());
        std::fs::remove_file(&file).unwrap();
        for directory in [home.folder(), home.path().join(".config")] {
            let moved = home.path().join("moved");
            std::fs::rename(&directory, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, &directory).unwrap();
            assert!(person_state::wallpaper_info(home.path(), sys::uid()).is_err());
            std::fs::remove_file(&directory).unwrap();
            std::fs::rename(&moved, &directory).unwrap();
        }
    }

    #[test]
    fn wallpaper_rejects_special_files_wrong_owners_and_hard_links() {
        let home = Home::new();
        let file = home.folder().join(wallpaper::FILE_NAME);
        crate::sys::tests::mkfifo(&file);
        assert!(person_state::wallpaper_info(home.path(), sys::uid()).is_err());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(person_state::wallpaper_info(home.path(), sys::uid()).is_err());
        std::fs::remove_dir(&file).unwrap();
        save_wallpaper(&home, [0; 16]);
        assert!(person_state::wallpaper_info(home.path(), sys::uid() + 1).is_err());
        std::fs::hard_link(&file, home.path().join("second.rgba")).unwrap();
        assert!(person_state::wallpaper_info(home.path(), sys::uid()).is_err());
    }

    #[test]
    fn wallpaper_rejects_malformed_and_oversized_files_before_returning_pixels() {
        let home = Home::new();
        let file = home.folder().join(wallpaper::FILE_NAME);
        let bytes = save_wallpaper(&home, [0; 16]);
        for bad in [
            bytes[..31].to_vec(),
            bytes[..bytes.len() - 1].to_vec(),
            [bytes.clone(), vec![0]].concat(),
            vec![0; bytes.len()],
        ] {
            std::fs::write(&file, bad).unwrap();
            assert!(person_state::wallpaper_info(home.path(), sys::uid()).is_err());
            assert!(person_state::wallpaper_data(home.path(), sys::uid(), &"00".repeat(16)).is_err());
        }
        File::create(&file)
            .unwrap()
            .set_len(wallpaper::MAX_FILE_BYTES as u64 + 1)
            .unwrap();
        assert!(person_state::wallpaper_info(home.path(), sys::uid()).is_err());
        assert!(person_state::wallpaper_data(home.path(), sys::uid(), &"00".repeat(16)).is_err());
    }

    #[test]
    fn the_largest_wallpaper_fits_the_separate_data_reply_bound() {
        let home = Home::new();
        let bytes = wallpaper::encode(2048, 2048, [0; 16], &vec![0; wallpaper::MAX_PIXELS as usize * 4]).unwrap();
        std::fs::write(home.folder().join(wallpaper::FILE_NAME), bytes).unwrap();
        let reply = person_state::wallpaper_data(home.path(), sys::uid(), &"00".repeat(16)).unwrap();
        assert_eq!(reply["data"].as_str().unwrap().len(), wallpaper::MAX_BASE64_BYTES);
        assert!(reply.to_string().len() + 1 < wallpaper::MAX_DATA_REPLY_BYTES);
    }

    #[test]
    fn a_file_symlink_cannot_make_the_launcher_read_another_file() {
        let home = Home::new();
        let secret = home.path().join("unrelated.json");
        std::fs::write(&secret, r#"{"secret":"must not escape"}"#).unwrap();
        std::os::unix::fs::symlink(&secret, home.folder().join("appearance.json")).unwrap();
        assert!(home.read(crate::sys::uid()).is_err());
    }

    #[test]
    fn a_directory_symlink_cannot_escape_the_preferences_directory() {
        let home = Home::new();
        std::fs::remove_dir(home.folder()).unwrap();
        let outside = home.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("appearance.json"), "{}").unwrap();
        std::os::unix::fs::symlink(&outside, home.folder()).unwrap();
        assert!(home.read(crate::sys::uid()).is_err());
    }

    #[test]
    fn a_fifo_or_an_oversized_file_is_refused_without_blocking() {
        let home = Home::new();
        let file = home.folder().join("appearance.json");
        crate::sys::tests::mkfifo(&file);
        assert!(home.read(crate::sys::uid()).is_err());
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, " ".repeat(65537)).unwrap();
        assert!(home.read(crate::sys::uid()).is_err());
    }

    #[test]
    fn preferences_cannot_be_a_different_owners_file_or_a_hard_link() {
        let home = Home::new();
        let file = home.folder().join("appearance.json");
        std::fs::write(&file, "{}").unwrap();
        assert!(home.read(crate::sys::uid() + 1).is_err());
        std::fs::hard_link(&file, home.path().join("second-link.json")).unwrap();
        assert!(home.read(crate::sys::uid()).is_err());
    }

    #[test]
    fn any_desktop_entry_launches_by_its_full_path() {
        let home = Home::new();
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

    fn environment(person: &Account) -> std::collections::HashMap<String, String> {
        app_environment(person, "en_GB.UTF-8").into_iter().collect()
    }

    #[test]
    fn an_app_gets_the_cursor_theme_and_size() {
        let env = environment(&person(Path::new("/home/alex")));
        assert_eq!(env["XCURSOR_THEME"], "Vanilla-DMZ");
        assert_eq!(env["XCURSOR_SIZE"], "24");
    }

    #[test]
    fn an_app_opens_links_in_the_persons_default_browser_not_one_named_for_it() {
        let env = environment(&person(Path::new("/home/alex")));
        assert!(!env.contains_key("BROWSER"), "{:?}", env.get("BROWSER"));
    }

    #[test]
    fn an_app_learns_it_is_on_crowbaros_desktop() {
        let env = environment(&person(Path::new("/home/alex")));
        assert_eq!(env["XDG_CURRENT_DESKTOP"], "CrowbarOS");
        assert_eq!(env["CROWBAR_SESSION"], "crowbaros");
    }

    #[test]
    fn an_app_is_the_person_at_the_ordinary_wayland_socket() {
        let mut alex = person(Path::new("/home/alex"));
        alex.uid = 1003;
        let env = environment(&alex);
        assert_eq!(
            [&env["HOME"], &env["USER"], &env["LOGNAME"], &env["SHELL"]],
            ["/home/alex", "alex", "alex", "/bin/bash"]
        );
        assert_eq!(
            [&env["XDG_RUNTIME_DIR"], &env["WAYLAND_DISPLAY"]],
            ["/run/user/1003", "wayland-0"]
        );
        assert_eq!(env["DBUS_SESSION_BUS_ADDRESS"], "unix:path=/run/user/1003/bus");
        assert!(env["PATH"].starts_with("/home/alex/.local/bin:"));
        assert_eq!(env["LANG"], "en_GB.UTF-8");
        alex.shell = String::new();
        assert_eq!(environment(&alex)["SHELL"], "/bin/sh");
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
    fn an_app_gets_the_systems_locale() {
        let dir = TempDir::new();
        let conf = dir.0.join("locale.conf");
        std::fs::write(&conf, "# comment\nLANG=\"en_GB.UTF-8\"\n").unwrap();
        assert_eq!(system_locale(&conf), "en_GB.UTF-8");
        assert_eq!(system_locale(&dir.0.join("missing")), "C.UTF-8");
    }

    #[test]
    fn over_its_socket_the_launcher_refuses_anyone_but_the_shell() {
        let home = Home::new();
        let backlight = TempDir::new();
        let dir = TempDir::new();
        let path = dir.0.join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let asker = std::thread::spawn(move || {
            let mut stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
            let _ = stream.write_all(b"{\"op\":\"appearance\"}\n");
            let mut reply = String::new();
            stream.read_to_string(&mut reply).ok().map(|_| reply)
        });
        let mut runner = FakeRunner::new();
        serve_one(
            &listener,
            crate::sys::uid() + 1,
            &person(home.path()),
            &backlight.0,
            &mut runner,
        );
        if let Some(reply) = asker.join().unwrap() {
            assert_eq!(serde_json::from_str::<serde_json::Value>(&reply).unwrap()["ok"], false);
        }
        assert!(runner.launched.is_empty());
        assert!(runner.outputs_ran.is_empty());
    }

    #[test]
    fn quick_settings_parsers_and_backlight_helpers() {
        assert_eq!(quick_controls::parse_wpctl_volume("Volume: 0.65\n"), Some((65, false)));
        assert_eq!(
            quick_controls::parse_wpctl_volume("Volume: 0.40 [MUTED]\n"),
            Some((40, true))
        );
        assert_eq!(quick_controls::parse_wpctl_volume("bad"), None);

        let status = "Audio\n ├─ Sinks:\n │  *   32. Dummy Output [vol: 1.00]\n ├─ Sources:\n";
        assert_eq!(
            quick_controls::parse_default_sink_name(status).as_deref(),
            Some("Dummy Output")
        );

        let dir = TempDir::new();
        assert_eq!(quick_controls::query_brightness_in(&dir.0)["available"], false);
        let bl = dir.0.join("intel_backlight");
        std::fs::create_dir_all(&bl).unwrap();
        std::fs::write(bl.join("max_brightness"), "200\n").unwrap();
        std::fs::write(bl.join("brightness"), "100\n").unwrap();
        let state = quick_controls::query_brightness_in(&dir.0);
        assert_eq!(state["available"], true);
        assert_eq!(state["percent"], 50);
        let updated = quick_controls::set_brightness_in(&dir.0, 75).unwrap();
        assert_eq!(updated["percent"], 75);
        assert_eq!(std::fs::read_to_string(bl.join("brightness")).unwrap().trim(), "150");
    }

    #[test]
    fn quick_status_and_brightness_ops_run_in_process_through_answer() {
        let home = Home::new();
        let backlight = TempDir::new();
        let bl = backlight.0.join("amdgpu_bl0");
        std::fs::create_dir_all(&bl).unwrap();
        std::fs::write(bl.join("max_brightness"), "200\n").unwrap();
        std::fs::write(bl.join("brightness"), "100\n").unwrap();

        let iwd_reply = r#"
   array [
      dict entry(
         object path "/net/connman/iwd/0/3"
         array [
            dict entry(
               string "net.connman.iwd.Device"
               array [
                  dict entry(
                     string "Powered"
                     variant boolean true
                  )
               ]
            )
         ]
      )
      dict entry(
         object path "/net/connman/iwd/0/3/net1"
         array [
            dict entry(
               string "net.connman.iwd.Network"
               array [
                  dict entry(
                     string "Connected"
                     variant boolean true
                  )
                  dict entry(
                     string "Name"
                     variant string "StudioWifi"
                  )
               ]
            )
         ]
      )
   ]
"#;
        let bluez_reply = r#"
   array [
      dict entry(
         object path "/org/bluez/hci0"
         array [
            dict entry(
               string "org.bluez.Adapter1"
               array [
                  dict entry(
                     string "Powered"
                     variant boolean true
                  )
               ]
            )
         ]
      )
   ]
"#;
        let wpctl_status = "Audio\n ├─ Sinks:\n │  * 42. Studio Monitors [vol: 0.70]\n ├─ Sources:\n";

        let mut runner = FakeRunner::with_handler(move |cmd| {
            if cmd.program == "/usr/bin/wpctl" {
                match cmd.args.first().map(String::as_str) {
                    Some("get-volume") if cmd.args.get(1).map(String::as_str) == Some("@DEFAULT_AUDIO_SINK@") => {
                        ok_out("Volume: 0.70\n")
                    }
                    Some("get-volume") if cmd.args.get(1).map(String::as_str) == Some("@DEFAULT_AUDIO_SOURCE@") => {
                        ok_out("Volume: 1.00 [MUTED]\n")
                    }
                    Some("status") => ok_out(wpctl_status),
                    _ => fail_out("unexpected wpctl"),
                }
            } else if cmd.program == "/usr/bin/dbus-send" {
                if cmd.args.iter().any(|a| a == "--dest=net.connman.iwd") {
                    ok_out(iwd_reply)
                } else if cmd.args.iter().any(|a| a == "--dest=org.bluez") {
                    ok_out(bluez_reply)
                } else {
                    fail_out("unexpected dbus")
                }
            } else {
                fail_out("unexpected program")
            }
        });

        let alex = person(home.path());
        let reply = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"quick_status\"}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(
            reply,
            json!({
                "ok": true,
                "audio": {
                    "available": true,
                    "volume": 70,
                    "muted": false,
                    "sink_name": "Studio Monitors",
                    "mic_available": true,
                    "mic_muted": true,
                },
                "wifi": {
                    "available": true,
                    "powered": true,
                    "ssid": "StudioWifi",
                    "device_path": "/net/connman/iwd/0/3",
                },
                "bluetooth": {
                    "available": true,
                    "powered": true,
                    "adapter_path": "/org/bluez/hci0",
                },
                "brightness": {
                    "available": true,
                    "percent": 50,
                    "device": "amdgpu_bl0",
                },
            })
        );

        let set_b = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_brightness\",\"percent\":80}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(set_b["ok"], true);
        assert_eq!(set_b["brightness"]["percent"], 80);

        let step_b = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"step_brightness\",\"delta\":-15}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(step_b["ok"], true);
        assert_eq!(step_b["brightness"]["percent"], 65);

        // 4294967297 (2^32 + 1) verifies clamping happens before u64-to-u32 narrowing.
        let high_b = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_brightness\",\"percent\":4294967297}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(high_b["ok"], true);
        assert_eq!(high_b["brightness"]["percent"], 100);

        let low_b = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_brightness\",\"percent\":0}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(low_b["ok"], true);
        assert_eq!(low_b["brightness"]["percent"], 5);
    }

    #[test]
    fn audio_ops_drive_wpctl_through_command_runner() {
        let home = Home::new();
        let backlight = TempDir::new();
        let alex = person(home.path());
        let mut runner = FakeRunner::with_outputs(VecDeque::from([
            ok_out(""),
            ok_out("Volume: 0.85\n"),
            ok_out("Audio\n ├─ Sinks:\n │  * 10. Speakers [vol: 0.85]\n"),
            ok_out("Volume: 0.50\n"),
            ok_out("Volume: 0.85\n"),
            ok_out("Audio\n ├─ Sinks:\n │  * 10. Speakers [vol: 0.85]\n"),
            ok_out("Volume: 0.50\n"),
            ok_out(""),
            ok_out("Volume: 0.90\n"),
            ok_out("Audio\n ├─ Sinks:\n │  * 10. Speakers [vol: 0.90]\n"),
            ok_out("Volume: 0.50\n"),
            ok_out(""),
            ok_out("Volume: 0.90 [MUTED]\n"),
            ok_out("Audio\n ├─ Sinks:\n │  * 10. Speakers [vol: 0.90]\n"),
            ok_out("Volume: 0.50\n"),
            ok_out(""),
            ok_out("Volume: 0.90 [MUTED]\n"),
            ok_out("Audio\n ├─ Sinks:\n │  * 10. Speakers [vol: 0.90]\n"),
            ok_out("Volume: 0.50 [MUTED]\n"),
            fail_out("wpctl failed"),
        ]));

        let set = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_volume\",\"percent\":85}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(set["ok"], true);
        assert_eq!(set["audio"]["volume"], 85);
        assert_eq!(
            runner.outputs_ran[0].args,
            ["set-volume", "@DEFAULT_AUDIO_SINK@", "0.85"]
        );

        let step = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"step_volume\",\"delta\":5}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(step["ok"], true);
        assert_eq!(step["audio"]["volume"], 90);
        assert!(
            runner
                .outputs_ran
                .iter()
                .any(|c| c.args == ["set-volume", "@DEFAULT_AUDIO_SINK@", "0.90"])
        );

        let mute = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"toggle_mute\"}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(mute["ok"], true);
        assert_eq!(mute["audio"]["muted"], true);

        let mic = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"toggle_mic_mute\"}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(mic["ok"], true);
        assert_eq!(mic["audio"]["mic_muted"], true);

        let failed = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_volume\",\"percent\":50}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(failed, json!({"ok": false, "error": "Could not set volume"}));
    }

    #[test]
    fn wifi_and_bluetooth_power_ops_drive_dbus_through_command_runner() {
        let home = Home::new();
        let backlight = TempDir::new();
        let alex = person(home.path());
        let iwd_on = "object path \"/net/connman/iwd/0/1\"\nstring \"net.connman.iwd.Device\"\nstring \"Powered\"\nboolean true\n";
        let iwd_off = "object path \"/net/connman/iwd/0/1\"\nstring \"net.connman.iwd.Device\"\nstring \"Powered\"\nboolean false\n";
        let bt_off =
            "object path \"/org/bluez/hci0\"\nstring \"org.bluez.Adapter1\"\nstring \"Powered\"\nboolean false\n";
        let bt_on =
            "object path \"/org/bluez/hci0\"\nstring \"org.bluez.Adapter1\"\nstring \"Powered\"\nboolean true\n";

        let mut runner = FakeRunner::with_outputs(VecDeque::from([
            ok_out(iwd_on),
            ok_out(""),
            ok_out(iwd_off),
            ok_out(bt_off),
            ok_out(""),
            ok_out(bt_on),
            fail_out("no iwd"),
            ok_out(
                "object path \"/net/connman/iwd/../evil\"\nstring \"net.connman.iwd.Device\"\nstring \"Powered\"\nboolean true\n",
            ),
        ]));

        let wifi = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_wifi_power\",\"powered\":false}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(wifi["ok"], true);
        assert_eq!(wifi["wifi"]["powered"], false);
        assert!(
            runner.outputs_ran[1]
                .args
                .contains(&"variant:boolean:false".to_string())
        );
        assert!(runner.outputs_ran[1].args.contains(&"/net/connman/iwd/0/1".to_string()));

        let bt = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_bluetooth_power\",\"powered\":true}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(bt["ok"], true);
        assert_eq!(bt["bluetooth"]["powered"], true);
        assert!(runner.outputs_ran[4].args.contains(&"variant:boolean:true".to_string()));
        assert!(runner.outputs_ran[4].args.contains(&"/org/bluez/hci0".to_string()));

        let missing = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_wifi_power\",\"powered\":true}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(missing["ok"], false);

        let before_bad_path = runner.outputs_ran.len();
        let bad_path = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_wifi_power\",\"powered\":false}\n".as_slice(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(bad_path, json!({"ok": false, "error": "Invalid D-Bus object path"}));
        assert_eq!(runner.outputs_ran.len(), before_bad_path + 1);
    }

    /// The shell's power words become the root helper's power acts, behind
    /// the ask, and nothing runs `sudo` or Void's power commands itself (#567).
    #[test]
    fn power_op_only_accepts_bounded_actions_from_the_shell() {
        let home = Home::new();
        let backlight = TempDir::new();
        for (action, expected, act) in [
            ("suspend", PowerAction::Suspend, PowerAct::Sleep),
            ("reboot", PowerAction::Reboot, PowerAct::Restart),
            ("poweroff", PowerAction::Poweroff, PowerAct::Off),
        ] {
            let line = format!("{{\"op\":\"power\",\"action\":\"{action}\"}}\n");
            let mut runner = FakeRunner::new();
            let reply = answer(
                SHELL_UID,
                SHELL_UID,
                &mut line.as_bytes(),
                &person(home.path()),
                &backlight.0,
                &mut runner,
            );
            assert_eq!(reply, json!({"ok": true}), "{action}");
            assert_eq!(runner.powered, [expected], "{action}");
            assert_eq!(expected.act(), act, "{action}");
            assert!(runner.launched.is_empty() && runner.outputs_ran.is_empty(), "{action}");
        }

        for (line, peer) in [
            (&b"{\"op\":\"power\",\"action\":\"rm -rf /\"}\n"[..], SHELL_UID),
            (&b"{\"op\":\"power\",\"action\":\"reboot\"}\n"[..], 1003),
        ] {
            let mut runner = FakeRunner::new();
            let reply = answer(
                peer,
                SHELL_UID,
                &mut &line[..],
                &person(home.path()),
                &backlight.0,
                &mut runner,
            );
            assert_eq!(reply["ok"], false);
            assert!(runner.powered.is_empty() && runner.launched.is_empty());
        }
    }

    #[test]
    fn launch_with_file_and_link_args_passes_separator_and_validates_bounds() {
        let home = Home::new();
        let backlight = TempDir::new();
        let alex = person(home.path());
        let entry = home.path().join("editor.desktop");
        std::fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nName=Editor\nExec=editor %U\n",
        )
        .unwrap();

        let line = format!(
            "{}\n",
            json!({
                "op": "launch",
                "desktop": entry,
                "args": ["-dash.txt", "https://example.org"]
            })
        );
        let mut runner = FakeRunner::new();
        let reply = answer(
            SHELL_UID,
            SHELL_UID,
            &mut line.as_bytes(),
            &alex,
            &backlight.0,
            &mut runner,
        );
        assert_eq!(reply, json!({"ok": true}));
        assert_eq!(runner.launched.len(), 1);
        assert_eq!(runner.launched[0].program, "/usr/bin/gio");
        assert_eq!(
            runner.launched[0].args,
            [
                "launch",
                "--",
                entry.to_str().unwrap(),
                "-dash.txt",
                "https://example.org"
            ]
        );

        let file_only = home.path().join("file-only.desktop");
        std::fs::write(
            &file_only,
            "[Desktop Entry]\nType=Application\nName=File Only\nExec=editor %f\n",
        )
        .unwrap();
        let mut runner = FakeRunner::new();
        let req = format!(
            "{}\n",
            json!({"op": "launch", "desktop": file_only, "args": ["https://example.org"]})
        );
        let reply = answer_person(alex.uid, &mut req.as_bytes(), &alex, &mut runner);
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(
            reply["error"].as_str().unwrap_or("").contains("does not accept links"),
            "{reply}"
        );
        assert!(runner.launched.is_empty());

        let no_args = home.path().join("no-args.desktop");
        std::fs::write(&no_args, "[Desktop Entry]\nType=Application\nName=No Args\nExec=foot\n").unwrap();
        for (arg, launches) in [("/home/alex/file.txt", 1), ("https://example.org", 0)] {
            let mut runner = FakeRunner::new();
            let req = format!("{}\n", json!({"op": "launch", "desktop": no_args, "args": [arg]}));
            let reply = answer_person(alex.uid, &mut req.as_bytes(), &alex, &mut runner);
            assert_eq!(reply["ok"], launches == 1, "{arg}: {reply}");
            assert_eq!(runner.launched.len(), launches, "{arg}");
        }

        let too_many: Vec<String> = (0..=app::MAX_LAUNCH_ARGS).map(|i| format!("/tmp/f{i}")).collect();
        let oversized = "a".repeat(app::MAX_LAUNCH_ARG_BYTES + 1);
        for bad_args in [json!([""]), json!(["bad\0arg"]), json!(too_many), json!([oversized])] {
            let mut runner = FakeRunner::new();
            let req = format!("{}\n", json!({"op": "launch", "desktop": entry, "args": bad_args}));
            let reply = answer_person(alex.uid, &mut req.as_bytes(), &alex, &mut runner);
            assert_eq!(reply["ok"], false, "{bad_args:?}");
            assert!(runner.launched.is_empty());
        }
    }

    #[test]
    fn person_socket_serves_only_person_launch_and_refuses_shell_ops_and_other_uids() {
        let home = Home::new();
        let alex = person(home.path());
        let entry = home.path().join("foot.desktop");
        std::fs::write(&entry, "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot %F\n").unwrap();

        let mut runner = FakeRunner::new();
        let req = format!(
            "{}\n",
            json!({"op": "launch", "desktop": entry, "args": ["/home/alex/file.txt"]})
        );
        let reply = answer_person(alex.uid, &mut req.as_bytes(), &alex, &mut runner);
        assert_eq!(reply, json!({"ok": true}));
        assert_eq!(runner.launched.len(), 1);
        assert_eq!(
            runner.launched[0].args,
            ["launch", "--", entry.to_str().unwrap(), "/home/alex/file.txt"]
        );

        for peer in [0, SHELL_UID, alex.uid + 1] {
            if peer == alex.uid {
                continue;
            }
            let mut runner = FakeRunner::new();
            let reply = answer_person(peer, &mut req.as_bytes(), &alex, &mut runner);
            assert_eq!(
                reply,
                json!({"ok": false, "error": "Only the person's account may make a request"})
            );
            assert!(runner.launched.is_empty());
        }

        for bad in [
            json!({"op": "appearance"}),
            json!({"op": "launcher_entries"}),
            json!({"op": "power", "action": "reboot"}),
            json!({"op": "apply_theme", "id": "nord"}),
            json!({"op": "launch", "desktop": entry, "extra": true}),
        ] {
            let mut runner = FakeRunner::new();
            let line = format!("{bad}\n");
            let reply = answer_person(alex.uid, &mut line.as_bytes(), &alex, &mut runner);
            assert_eq!(reply["ok"], false, "{bad}");
            assert!(runner.launched.is_empty());
        }

        let sock_dir = PathBuf::from("/tmp").join(format!("cb-hlp-person-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sock_dir);
        let sock = sock_dir.join("socket");
        let listener = listen_person(&sock).unwrap();
        assert_eq!(
            std::fs::metadata(&sock_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);
        let entry_path = entry.clone();
        let sock_for_client = sock.clone();
        let client = std::thread::spawn(move || {
            let mut stream = std::os::unix::net::UnixStream::connect(&sock_for_client).unwrap();
            let req = format!("{}\n", json!({"op": "launch", "desktop": entry_path}));
            stream.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            stream.read_to_string(&mut out).unwrap();
            serde_json::from_str::<Value>(&out).unwrap()
        });
        let mut runner = FakeRunner::new();
        serve_one_person(&listener, &alex, &mut runner);
        assert_eq!(client.join().unwrap(), json!({"ok": true}));
        assert_eq!(runner.launched.len(), 1);
        let _ = std::fs::remove_dir_all(&sock_dir);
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
        let err = app::run_launch_with_log(&mut cmd, &log).unwrap_err();
        assert_eq!(
            err,
            "The application failed to launch: gio: Failed to execute child process (No such file or directory)"
        );

        let mut quiet_cmd = Command::new("/bin/sh");
        quiet_cmd.args(["-c", "echo 'an app said this' >&2; exit 1"]);
        assert_eq!(
            app::run_launch_with_log(&mut quiet_cmd, &log).unwrap_err(),
            "The application failed to launch"
        );

        let long_msg = format!("gio: {}", "x".repeat(600));
        let mut long_cmd = Command::new("/bin/sh");
        long_cmd.args(["-c", "printf '%s\\n' \"$1\" >&2; exit 1", "_", &long_msg]);
        let bounded = app::run_launch_with_log(&mut long_cmd, &log).unwrap_err();
        assert!(
            bounded.starts_with("The application failed to launch: gio: "),
            "{bounded}"
        );
        assert!(bounded.len() <= "The application failed to launch: ".len() + 256);
    }
}
