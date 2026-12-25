//! The launcher service, `crowbar-launcher`: it starts the apps the shell or
//! the person asks for, as the person.
//!
//! runit starts it as root. It binds the shell's socket in a directory root
//! owns, so no app can take the socket's place, and then becomes the person's
//! account, with its groups, before it reads a request. Every app it starts
//! runs as the person, with their home, at the compositor's socket for apps, outside any Lever
//! thread's control group, as an app
//! would on any desktop. On the shell's socket it takes requests only from the
//! shell's user ID: launching apps, read-only preferences and bounded
//! wallpaper pixels from the saved appearance, the person's launcher entries with
//! drawn icons, how many updates are ready, and quick controls (audio, Wi-Fi, Bluetooth,
//! backlight, themes, power). On a second socket inside the person's private
//! runtime directory (`/run/user/<uid>/crowbar-launcher/socket`), it takes
//! requests only from the person's account. It launches apps with optional
//! files or links, saves the placement of the Agent's surface, coordinates
//! desktop previews and streams the trial palette to native apps.
//!
//! Before it serves, it starts the person's session bus, and it
//! keeps it running. Beside it, it keeps the person's accessibility bus
//! running. Both are in a control group of their own ([`bus_group`]).

mod accessibility_bus;
mod app;
mod appearance_watch;
mod bus_group;
mod entries;
mod feed;
mod file_picker;
mod gtk_text;
mod idle;
mod person_state;
mod quick_controls;
mod recordings;
mod session_bus;
mod spelling;
#[expect(
    unsafe_code,
    reason = "POSIX credential, session, control group, and parent-death syscalls"
)]
mod sys;
mod terminal;
mod time_format;
mod trials;
mod updates;

use bus_group::BusGroup;
use crowbar_actions::git::{CloneField, GitCloneArgs, GitEnvironment};
use crowbar_actions::input::INPUT_FILE_NAME;
use crowbar_actions::packs::FontRefusal;
use crowbar_actions::power::{POWER_FILE_NAME, PowerAct};
use crowbar_actions::windows::placement::{self, PlacementCaptureArgs, WINDOWS_FILE_NAME, WindowsPaths};
use crowbar_fs::capture;
use crowbar_ipc::line;
use crowbar_person::account::PERSON_UID;
use crowbar_protocol::launcher::{
    ActivationToken, BrightnessReply, Done, FontFiles, GitCloneReply, MAX_LAUNCH_ARG_BYTES, MAX_PERSON_REQUEST_BYTES,
    MAX_SHELL_REQUEST_BYTES, PersonRequest, PickedFiles, Reply, Request, ResetRefusal, SHELL_SOCKET, SavedDockPins,
    SavedDrawerPlace, SavedPreferences, ScreenshotSaved, person_socket,
};
use crowbar_theme::icons::AppIcons;
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use sys::Account;

const SHELL: &str = "crowbar-shell";
/// Where Base installs this program.
const LAUNCHER: &str = "/usr/local/bin/crowbar-launcher";
const MAX_IN_FLIGHT: usize = 16;

/// How long the launcher waits for a bus to answer, how often it asks a
/// running one whether it still does, and how long it pauses after one ends
/// before it starts the next.
#[derive(Clone, Copy, Debug)]
struct BusTiming {
    answer: Duration,
    check: Duration,
    pause: Duration,
}

const BUS_TIMING: BusTiming = BusTiming {
    answer: Duration::from_secs(10),
    check: Duration::from_secs(2),
    pause: Duration::from_secs(1),
};

/// Captured result of running a short-lived tool command (`wpctl`, `dbus-send`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct CommandOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// Port for external commands executed by the launcher service so every
/// operation in `dispatch()` is testable in-process.
trait CommandRunner {
    /// Launches a detached command in its own session (`gio launch`).
    fn launch(&mut self, command: &mut Command) -> Result<(), String> {
        self.launch_with_output(command, app::LaunchOutput::AppLog)
    }
    fn launch_with_output(&mut self, command: &mut Command, output: app::LaunchOutput) -> Result<(), String>;
    /// Runs a short-lived tool command and returns its captured output.
    fn output(&mut self, command: &mut Command) -> Result<CommandOutput, String>;
    /// Asks Base's root helper for a power act without waiting for the
    /// person's answer at Fulcrum's ask.
    fn power(&mut self, act: PowerAct) -> Result<(), String>;
}

struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn launch_with_output(&mut self, command: &mut Command, output: app::LaunchOutput) -> Result<(), String> {
        app::run_launch(command, output)
    }

    fn output(&mut self, command: &mut Command) -> Result<CommandOutput, String> {
        let out = command.output().map_err(|e| e.to_string())?;
        Ok(CommandOutput {
            success: out.status.success(),
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    fn power(&mut self, act: PowerAct) -> Result<(), String> {
        quick_controls::ask_root_helper(act)
    }
}

struct PickerBusyGuard<'a>(&'a AtomicBool);

impl Drop for PickerBusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct InFlight {
    active: AtomicUsize,
    limit: usize,
}

struct InFlightGuard {
    tracker: Arc<InFlight>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.tracker.active.fetch_sub(1, Ordering::AcqRel);
    }
}

impl InFlight {
    fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            active: AtomicUsize::new(0),
            limit,
        })
    }

    fn try_acquire(self: &Arc<Self>) -> Option<InFlightGuard> {
        let mut current = self.active.load(Ordering::Acquire);
        loop {
            if current >= self.limit {
                return None;
            }
            match self
                .active
                .compare_exchange_weak(current, current + 1, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    return Some(InFlightGuard {
                        tracker: Arc::clone(self),
                    });
                }
                Err(actual) => current = actual,
            }
        }
    }
}

#[derive(Default)]
struct WriteLocks {
    trials: trials::Trials,
    gtk_text: gtk_text::GtkText,
    theme: Mutex<()>,
    thumbnail: Mutex<()>,
    dock_pins: Mutex<()>,
    launcher_usage: Mutex<()>,
    drawer_place: Mutex<()>,
    checkout: Mutex<()>,
    audio: Mutex<()>,
    brightness: Mutex<()>,
    wifi: Mutex<()>,
    bluetooth: Mutex<()>,
    transfer: Mutex<()>,
}

impl WriteLocks {
    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn done() -> Value {
    Reply::Accepted(Done {}).to_value()
}

fn refusal(error: impl std::fmt::Display) -> Value {
    Reply::<Done>::refused(error).to_value()
}

fn saved_preferences(preferences: Option<Value>) -> Value {
    Reply::Accepted(SavedPreferences { preferences }).to_value()
}

fn run_launch_request(
    desktop: &str,
    args: &[String],
    token: Option<&ActivationToken>,
    person: &Account,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    let entry = app::desktop_path(desktop)?;
    app::validate_launch_args(args)?;
    crowbar_actions::apps::validate_args_for_desktop_file(&entry, args)?;
    launch_activated(app::launch_command(&entry, args, person), token, runner)
}

fn launch_activated(
    mut command: Command,
    token: Option<&ActivationToken>,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    app::set_activation(&mut command, token);
    runner.launch(&mut command)?;
    Ok(done())
}

fn run_viewer_request(
    presentation: &crowbar_protocol::viewer::Presentation,
    person: &Account,
) -> Result<Value, String> {
    let command = app::app_command(
        crowbar_protocol::viewer::VIEWER_PROGRAM,
        person,
        &app::system_locale(Path::new(app::LOCALE)),
    );
    crowbar_actions::viewer::launch_person(
        presentation,
        command,
        &Path::new("/run/user").join(person.uid.to_string()),
    )
    .map_err(|e| e.to_string())?;
    Ok(done())
}

fn run_folder_request(
    folder: &crowbar_protocol::launcher::FolderLaunch,
    token: Option<&ActivationToken>,
    person: &Account,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    let programs = terminal::for_person(person);
    let locale = app::system_locale(Path::new(app::LOCALE));
    let launch = programs.prepare(folder, app::app_path(person).as_ref(), &locale)?;
    let mut command = app::launch_command(&launch.desktop, &launch.args, person);
    if let Some(dir) = launch.directory {
        command.current_dir(&dir).env("PWD", dir);
    }
    launch_activated(command, token, runner)
}

fn dispatch(
    request: Request,
    payload: &mut impl Read,
    person: &Account,
    backlight_root: &Path,
    writes: &WriteLocks,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    match request {
        Request::ApplyTheme { id, background } => {
            let _guard = WriteLocks::lock(&writes.theme);
            writes
                .trials
                .shell_edit(person, || person_state::apply_theme(person, &id, background.as_deref()))
        }
        Request::SetBackground { id, background } => {
            let _guard = WriteLocks::lock(&writes.theme);
            writes
                .trials
                .shell_edit(person, || person_state::set_background(person, &id, &background))
        }
        Request::FollowThemeWallpaper {
            id,
            appearance_revision,
            wallpaper_revision,
        } => {
            let _guard = WriteLocks::lock(&writes.theme);
            writes.trials.shell_edit(person, || {
                person_state::follow_theme_wallpaper(person, &id, appearance_revision, wallpaper_revision.as_deref())
            })
        }
        Request::CycleBackground {} => {
            let _guard = WriteLocks::lock(&writes.theme);
            writes
                .trials
                .shell_edit(person, || person_state::cycle_background(person))
        }
        Request::SetTextSize { px } => {
            let _guard = WriteLocks::lock(&writes.theme);
            person_state::set_text_size(person, px)
        }
        Request::ResetAppearance {} => {
            let _guard = WriteLocks::lock(&writes.theme);
            writes.trials.discard();
            let paths = person_state::appearance_paths(person);
            match crowbar_actions::appearance::reset(&paths) {
                Ok(saved) => {
                    writes.trials.observe_reset(saved.appearance.revision);
                    person_state::theme_applied(Ok(saved))
                }
                Err(error) => {
                    let revision = person_state::read_appearance(&paths.theme_store(), person.uid)
                        .ok()
                        .map(|saved| saved.revision());
                    let refusal = ResetRefusal {
                        message: person_state::theme_error(error),
                        revision,
                    };
                    Ok(Reply::<Done>::Refused(serde_json::json!(refusal)).to_value())
                }
            }
        }
        Request::BrowseThemes {} => person_state::browse_themes(person),
        Request::ThemeThumbnail { id, design, background } => {
            let _decode = WriteLocks::lock(&writes.thumbnail);
            person_state::theme_thumbnail(person, &id, design, &background)
        }
        Request::FavoriteTheme { id, favorite } => person_state::favorite_theme(person, id, favorite),
        Request::CloneRepository { .. } | Request::CheckClone { .. } => Err("A clone needs a connection".into()),
        Request::ThemeTrial { .. } => Err("A theme trial needs a connection".into()),
        Request::WatchSpelling {} => Err("A spelling watch needs a connection".into()),
        Request::ChangeSpelling { edit } => spelling::change(person, edit).map(|()| done()),
        Request::WatchLauncherEntries {} => Err("A launcher entries watch needs a connection".into()),
        Request::WatchTimeFormat {} => Err("A time format watch needs a connection".into()),
        Request::WatchUpdates {} => Err("An updates watch needs a connection".into()),
        Request::WatchAppearance {} => Err("An appearance watch needs a connection".into()),
        Request::Appearance {} => Ok(Reply::Accepted(person_state::snapshot(
            &person.dir,
            person.uid,
            writes.trials.current(),
        )?)
        .to_value()),
        Request::WallpaperPixels { .. } => Err("Wallpaper pixels need a connection".into()),
        Request::DesktopFont { .. } => Err("The files of a font need a connection".into()),
        Request::InputPreferences {} => Ok(saved_preferences(person_state::preferences(
            &person.dir,
            person.uid,
            INPUT_FILE_NAME,
        )?)),
        Request::PowerPreferences {} => Ok(saved_preferences(person_state::preferences(
            &person.dir,
            person.uid,
            POWER_FILE_NAME,
        )?)),
        Request::CaptureWindowPlacement { window, app_id } => {
            if person.uid != sys::uid() {
                return Err("Window placement must be saved by the person.".into());
            }
            let paths = WindowsPaths::in_dir(crowbar_fs::person_config_dir(&person.dir));
            placement::capture(&paths, &PlacementCaptureArgs { window, app_id })
                .map(|_| done())
                .map_err(|error| error.message)
        }
        Request::WindowsPreferences {} => Ok(saved_preferences(person_state::preferences(
            &person.dir,
            person.uid,
            WINDOWS_FILE_NAME,
        )?)),
        Request::DrawerPlace {} => {
            let place = person_state::drawer_place(&person.dir, person.uid)?;
            Ok(Reply::Accepted(SavedDrawerPlace { place }).to_value())
        }
        Request::SaveDrawerPlace { fraction, popped } => {
            let _guard = WriteLocks::lock(&writes.drawer_place);
            person_state::save_drawer_place(person, fraction, popped)
        }
        Request::SaveDrawerColumns { columns } => {
            let _guard = WriteLocks::lock(&writes.drawer_place);
            person_state::save_drawer_columns(person, columns)
        }
        Request::LauncherUsage {} => Ok(Reply::Accepted(person_state::usage::read(person)?).to_value()),
        Request::RecordLauncherUse { id, query } => {
            let _guard = WriteLocks::lock(&writes.launcher_usage);
            person_state::usage::record(person, &id, query.as_deref())?;
            Ok(done())
        }
        Request::DockPins {} => {
            let pins = person_state::dock_pins(&person.dir, person.uid)?;
            Ok(Reply::Accepted(SavedDockPins { pins }).to_value())
        }
        Request::SaveDockPins { pins } => {
            let _guard = WriteLocks::lock(&writes.dock_pins);
            person_state::save_dock_pins(person, &pins)
        }
        Request::LauncherEntries {} => Ok(entries::reply(
            &entries::Places::for_person(
                person,
                writes.trials.current().and_then(|trial| trial.choice.app_icons()),
            ),
            &app::app_path(person),
        )),
        Request::InspectViewer { presentation } => run_viewer_request(&presentation, person),
        Request::Launch {
            desktop,
            args,
            activation_token,
        } => run_launch_request(&desktop, &args, activation_token.as_ref(), person, runner),
        Request::LaunchAction {
            desktop,
            action,
            activation_token,
        } => {
            let entry = app::desktop_path(&desktop)?;
            let command = app::action_command(&entry, &action, person)?;
            launch_activated(command, activation_token.as_ref(), runner)
        }
        Request::OpenFolder {
            folder,
            activation_token,
        } => run_folder_request(&folder, activation_token.as_ref(), person, runner),
        Request::OpenTerminal { activation_token } => {
            let entry = terminal::entry(&terminal::for_person(person), &app::app_path(person))?;
            let command = app::launch_command(&entry, &[], person);
            launch_activated(command, activation_token.as_ref(), runner)
        }
        Request::OpenBrowser { activation_token } => {
            let browser = terminal::browser(&terminal::for_person(person), &app::app_path(person))?;
            let new_window = browser.actions.iter().find(|action| action.id == "new-window");
            let command = match new_window {
                Some(action) => app::action_command(&browser.path, &action.id, person)?,
                None => app::launch_command(&browser.path, &[], person),
            };
            launch_activated(command, activation_token.as_ref(), runner)
        }
        Request::SaveScreenshot { stamp, bytes } => {
            let name = capture::save_screenshot(&person.dir, &stamp, bytes, payload).map_err(|e| e.to_string())?;
            Ok(Reply::Accepted(ScreenshotSaved { name }).to_value())
        }
        Request::OpenScreenshot { name } => {
            if !capture::Kind::Screenshot.valid_filename(&name) {
                return Err("Invalid screenshot name".into());
            }
            let path = capture::Kind::Screenshot.dir(&person.dir).join(name);
            runner.launch(
                app::app_command("/usr/bin/gio", person, &app::system_locale(Path::new(app::LOCALE)))
                    .arg("open")
                    .arg(path),
            )?;
            Ok(done())
        }
        Request::FindRecording { name } => Ok(Reply::Accepted(recordings::find(person, &name)?).to_value()),
        Request::RecordingStills { name, count, edge } => {
            Ok(Reply::Accepted(recordings::stills(person, &name, count, edge)?).to_value())
        }
        Request::TrimRecording { name } => recordings::trim(person, &name).map(|()| done()),
        Request::TrashRecording { name } => recordings::move_to_trash(person, &name).map(|()| done()),
        Request::OpenUrl { url } => {
            crowbar_protocol::launcher::web_url_host(&url).ok_or("Use an HTTP or HTTPS link with a valid host.")?;
            runner.launch_with_output(
                app::app_command("/usr/bin/gio", person, &app::system_locale(Path::new(app::LOCALE)))
                    .arg("open")
                    .arg("--")
                    .arg(url),
                app::LaunchOutput::Discard,
            )?;
            Ok(done())
        }
        Request::OpenFile { path } => {
            let validated = validate_open_file_path(&path)?;
            runner.launch(
                app::app_command("/usr/bin/gio", person, &app::system_locale(Path::new(app::LOCALE)))
                    .arg("open")
                    .arg("--")
                    .arg(validated),
            )?;
            Ok(done())
        }
        Request::PickFiles { .. } => Err("PickFiles must be served on its own thread".into()),
        Request::InspectAttachment { path } => {
            let inspected = file_picker::inspect_attachment(&path)?;
            Ok(Reply::Accepted(inspected).to_value())
        }
        Request::QuickStatus {} => Ok(quick_controls::quick_status(person, backlight_root, runner)),
        Request::SetVolume { percent } => {
            let _guard = WriteLocks::lock(&writes.audio);
            quick_controls::set_volume(person, percent, runner)
        }
        Request::StepVolume { delta } => {
            let _guard = WriteLocks::lock(&writes.audio);
            quick_controls::step_volume(person, delta, runner)
        }
        Request::ToggleMute {} => {
            let _guard = WriteLocks::lock(&writes.audio);
            quick_controls::toggle_mute(person, runner)
        }
        Request::ToggleMicMute {} => {
            let _guard = WriteLocks::lock(&writes.audio);
            quick_controls::toggle_mic_mute(person, runner)
        }
        Request::SetBrightness { percent } => {
            let _guard = WriteLocks::lock(&writes.brightness);
            let brightness = quick_controls::set_brightness_in(backlight_root, percent.min(100) as u32)?;
            Ok(Reply::Accepted(BrightnessReply { brightness }).to_value())
        }
        Request::StepBrightness { delta } => {
            let _guard = WriteLocks::lock(&writes.brightness);
            let brightness = quick_controls::step_brightness_in(backlight_root, delta)?;
            Ok(Reply::Accepted(BrightnessReply { brightness }).to_value())
        }
        Request::SetWifiPower { powered } => {
            let _guard = WriteLocks::lock(&writes.wifi);
            quick_controls::set_wifi_power(person, powered, runner)
        }
        Request::SetBluetoothPower { powered } => {
            let _guard = WriteLocks::lock(&writes.bluetooth);
            quick_controls::set_bluetooth_power(person, powered, runner)
        }
        Request::TransferStatus {} => Ok(Reply::Accepted(quick_controls::transfer_status()).to_value()),
        Request::SetTransferDiscoverable { discoverable } => {
            let _guard = WriteLocks::lock(&writes.transfer);
            quick_controls::set_transfer_discoverable(discoverable)
        }
        Request::Power { action } => quick_controls::run_power(action, runner),
    }
}

fn validate_open_file_path(raw: &str) -> Result<&Path, String> {
    if raw.is_empty() {
        return Err("File path must not be empty".into());
    }
    if raw.len() > MAX_LAUNCH_ARG_BYTES {
        return Err("File path is too long".into());
    }
    if raw.contains('\0') {
        return Err("File path must not contain a NUL byte".into());
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("Only an absolute file path can be opened".into());
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("Could not open file: {e}"))?;
    if !meta.is_file() {
        return Err("Only a regular file can be opened".into());
    }
    Ok(path)
}

/// The reply to one connection from a peer with this user ID. Only the
/// shell's is read.
#[cfg(test)]
fn answer(
    peer: u32,
    shell_uid: u32,
    stream: &mut impl Read,
    person: &Account,
    backlight_root: &Path,
    runner: &mut dyn CommandRunner,
) -> Value {
    let writes = WriteLocks::default();
    let reply = (|| {
        if peer != shell_uid {
            return Err("Only the shell may make a request".to_string());
        }
        let mut reader = std::io::BufReader::new(stream);
        let parsed = read_shell_request(&mut reader)?;
        dispatch(parsed, &mut reader, person, backlight_root, &writes, runner)
    })();
    reply.unwrap_or_else(refusal)
}

fn read_shell_request(reader: &mut std::io::BufReader<&mut impl Read>) -> Result<Request, String> {
    let line = line::read_buffered_request_line(reader, MAX_SHELL_REQUEST_BYTES)?;
    let raw: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
    if !raw.is_object() {
        return Err("A request must be a JSON object".to_string());
    }
    serde_json::from_value(raw).map_err(|e| e.to_string())
}

fn read_person_request(peer: u32, stream: &mut impl Read, person: &Account) -> Result<PersonRequest, String> {
    if peer != person.uid {
        return Err("Only the person's account may make a request".to_string());
    }
    let line = line::read_request_line(stream, MAX_PERSON_REQUEST_BYTES)?;
    let raw: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
    if !raw.is_object() {
        return Err("A request must be a JSON object".to_string());
    }
    serde_json::from_value(raw).map_err(|e| e.to_string())
}

fn dispatch_person(
    parsed: PersonRequest,
    person: &Account,
    writes: &WriteLocks,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    match parsed {
        PersonRequest::ThemeTrial { .. } | PersonRequest::WatchThemeTrial {} => {
            Err("A theme trial needs a connection".into())
        }
        PersonRequest::InspectViewer { presentation } => run_viewer_request(&presentation, person),
        PersonRequest::Launch { desktop, args } => run_launch_request(&desktop, &args, None, person, runner),
        PersonRequest::OpenFolder { folder } => run_folder_request(&folder, None, person, runner),
        PersonRequest::SaveDrawerPlace { fraction, popped } => {
            let _guard = WriteLocks::lock(&writes.drawer_place);
            person_state::save_drawer_place(person, fraction, popped)
        }
    }
}

#[cfg(test)]
fn answer_person(peer: u32, stream: &mut impl Read, person: &Account, runner: &mut dyn CommandRunner) -> Value {
    read_person_request(peer, stream, person)
        .and_then(|req| dispatch_person(req, person, &WriteLocks::default(), runner))
        .unwrap_or_else(refusal)
}

fn refuse_busy(mut connection: UnixStream) {
    if connection.set_nonblocking(true).is_err() {
        return;
    }
    let _ = connection.write_all(format!("{}\n", refusal("The launcher service is busy")).as_bytes());
    let mut drain = [0u8; 4096];
    for _ in 0..16 {
        match connection.read(&mut drain) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

fn spawn_bounded(
    in_flight: &Arc<InFlight>,
    connection: UnixStream,
    thread_name: &'static str,
    serve: impl FnOnce(UnixStream) + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let Some(slot) = in_flight.try_acquire() else {
        refuse_busy(connection);
        return None;
    };
    match std::thread::Builder::new().name(thread_name.into()).spawn(move || {
        let _slot = slot;
        serve(connection);
    }) {
        Ok(handle) => Some(handle),
        Err(error) => {
            eprintln!("crowbar-launcher: could not start {thread_name} thread: {error}");
            None
        }
    }
}

fn serve_bounded(
    listener: &UnixListener,
    in_flight: &Arc<InFlight>,
    thread_name: &'static str,
    serve: impl Fn(UnixStream) + Send + Sync + 'static,
) -> ! {
    let serve = Arc::new(serve);
    loop {
        match listener.accept() {
            Ok((connection, _)) => {
                let serve = Arc::clone(&serve);
                drop(spawn_bounded(in_flight, connection, thread_name, move |conn| {
                    serve(conn);
                }));
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn disconnected(stream: &impl std::os::fd::AsFd) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::io::Errno;

    let mut fds = [PollFd::new(stream, PollFlags::IN)];
    loop {
        match poll(&mut fds, Some(&Timespec::default())) {
            Err(Errno::INTR) => continue,
            Ok(0) => return false,
            _ => return true,
        }
    }
}

struct ShellServer {
    shell_uid: u32,
    person: Account,
    backlight_root: PathBuf,
    picker_busy: AtomicBool,
    appearance_watch: Arc<InFlight>,
    spelling_watch: Arc<InFlight>,
    time_format_watch: Arc<InFlight>,
    entries_watch: Arc<InFlight>,
    updates_watch: Arc<InFlight>,
    writes: Arc<WriteLocks>,
    in_flight: Arc<InFlight>,
}

impl ShellServer {
    fn clone_project(&self, connection: &UnixStream, args: &GitCloneArgs) -> Reply<GitCloneReply> {
        let Ok(_guard) = self.writes.checkout.try_lock() else {
            let busy = CloneField::Remote.refuses(crowbar_actions::ActionError::unavailable(
                "Another clone is in progress. Try again when it finishes.",
            ));
            return Reply::Refused(serde_json::json!(busy));
        };
        let environment = GitEnvironment::Desktop {
            home: &self.person.dir,
            runtime_dir: &format!("/run/user/{}", self.person.uid),
            session_bus: &session_bus::address(self.person.uid),
        };
        match crowbar_actions::git::clone_repository(args, environment, &|| disconnected(connection)) {
            Ok(checkout) => Reply::Accepted(GitCloneReply {
                identity: checkout.identity,
            }),
            Err(error) => Reply::Refused(serde_json::json!(error)),
        }
    }

    fn serve_shell_connection(&self, mut connection: UnixStream, picker: &Path, runner: &mut dyn CommandRunner) {
        let _ = connection.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = connection.set_write_timeout(Some(Duration::from_secs(2)));
        let peer = match sys::peer_uid(&connection) {
            Ok(peer) => peer,
            Err(error) => {
                let _ = connection.write_all(format!("{}\n", refusal(error)).as_bytes());
                return;
            }
        };
        if peer != self.shell_uid {
            let _ = connection.write_all(format!("{}\n", refusal("Only the shell may make a request")).as_bytes());
            return;
        }
        let mut conn_ref = &mut connection;
        let mut reader = std::io::BufReader::new(&mut conn_ref);
        let parsed = match read_shell_request(&mut reader) {
            Ok(req) => req,
            Err(error) => {
                drop(reader);
                let _ = connection.write_all(format!("{}\n", refusal(error)).as_bytes());
                return;
            }
        };
        if let Request::WallpaperPixels { revision } = parsed {
            drop(reader);
            let result = person_state::desktop_picture(
                &self.person.dir,
                self.person.uid,
                &revision,
                self.writes.trials.current(),
                |header, bytes| {
                    if line::write_json_line(&mut connection, &Reply::Accepted(header)).is_ok() {
                        let _ = connection.write_all(bytes);
                    }
                },
            );
            if let Err(error) = result {
                let _ = line::write_json_line(&mut connection, &refusal(error));
            }
            return;
        }
        if let Request::DesktopFont { family } = parsed {
            drop(reader);
            let trial = self.writes.trials.current();
            match person_state::desktop_font(&self.person, &family, trial) {
                Ok(found) => {
                    let header = FontFiles {
                        bytes: found.iter().flatten().map(|file| file.len() as u64).collect(),
                        unusable: found.as_ref().is_err_and(|refusal| *refusal != FontRefusal::Missing),
                    };
                    let files = found.unwrap_or_default();
                    if line::write_json_line(&mut connection, &Reply::Accepted(header)).is_ok() {
                        let _ = files.iter().try_for_each(|file| connection.write_all(file));
                    }
                }
                Err(error) => {
                    let _ = line::write_json_line(&mut connection, &refusal(error));
                }
            }
            return;
        }
        if let Request::CloneRepository { args } = parsed {
            if !reader.buffer().is_empty() {
                return;
            }
            drop(reader);
            let reply = self.clone_project(&connection, &args);
            let _ = line::write_json_line(&mut connection, &reply);
            return;
        }
        if let Request::CheckClone { args } = parsed {
            drop(reader);
            let reply = match crowbar_actions::git::check_clone_destination(&args, &self.person.dir) {
                Ok(plan) => Reply::Accepted(plan),
                Err(error) => Reply::Refused(serde_json::json!(error)),
            };
            let _ = line::write_json_line(&mut connection, &reply);
            return;
        }
        if let Request::ThemeTrial { command } = parsed {
            drop(reader);
            self.writes.trials.serve(connection, &self.person, command, true);
            return;
        }
        if let Request::WatchSpelling {} = parsed {
            if !reader.buffer().is_empty() {
                return;
            }
            drop(reader);
            let person = self.person.clone();
            drop(spawn_bounded(
                &self.spelling_watch,
                connection,
                "spelling-watch",
                move |stream| {
                    spelling::serve(&person, stream);
                },
            ));
            return;
        }
        if let Request::WatchTimeFormat {} = parsed {
            if !reader.buffer().is_empty() {
                return;
            }
            drop(reader);
            let person = self.person.clone();
            drop(spawn_bounded(
                &self.time_format_watch,
                connection,
                "time-format-watch",
                move |stream| {
                    time_format::serve(&person, stream);
                },
            ));
            return;
        }
        if let Request::WatchUpdates {} = parsed {
            if !reader.buffer().is_empty() {
                return;
            }
            drop(reader);
            let person = self.person.clone();
            drop(spawn_bounded(
                &self.updates_watch,
                connection,
                "updates-watch",
                move |stream| {
                    updates::serve(&person, stream);
                },
            ));
            return;
        }
        if let Request::WatchLauncherEntries {} = parsed {
            if !reader.buffer().is_empty() {
                return;
            }
            drop(reader);
            let places = entries::Places::for_person(&self.person, Some(AppIcons::Own));
            drop(spawn_bounded(
                &self.entries_watch,
                connection,
                "entries-watch",
                move |stream| {
                    entries::watch(&places, stream);
                },
            ));
            return;
        }
        if let Request::WatchAppearance {} = parsed {
            let buffered = reader.buffer().to_vec();
            drop(reader);
            let person = self.person.clone();
            let writes = self.writes.clone();
            drop(spawn_bounded(
                &self.appearance_watch,
                connection,
                "appearance-watch",
                move |stream| {
                    let follow = |saved: &crowbar_theme::store::SavedAppearance| {
                        let preferences = saved.preferences();
                        writes.gtk_text.want(preferences.text_size, preferences.typography);
                    };
                    appearance_watch::serve(&person, stream, &writes.trials, &buffered, &follow);
                    writes.trials.set_locked(true);
                },
            ));
            return;
        }
        if let Request::PickFiles { multiple, reference } = parsed {
            drop(reader);
            if self
                .picker_busy
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                let _ = connection.write_all(format!("{}\n", refusal("A file picker is already open")).as_bytes());
                return;
            }
            let _busy = PickerBusyGuard(&self.picker_busy);
            let bus_address = session_bus::address(self.person.uid);
            let picked = file_picker::pick_files_in_new_process(picker, &bus_address, multiple, reference);
            let reply = match picked {
                Ok(paths) => Reply::Accepted(PickedFiles { paths }).to_value(),
                Err(error) => refusal(error),
            };
            let _ = connection.write_all(format!("{reply}\n").as_bytes());
            return;
        }
        let reply = dispatch(
            parsed,
            &mut reader,
            &self.person,
            &self.backlight_root,
            &self.writes,
            runner,
        )
        .unwrap_or_else(refusal);
        drop(reader);
        let _ = connection.write_all(format!("{reply}\n").as_bytes());
    }
}

struct PersonServer {
    person: Account,
    writes: Arc<WriteLocks>,
    in_flight: Arc<InFlight>,
}

fn authorize_viewer(caller: io::Result<crowbar_ipc::cgroup::CgroupCaller>) -> Result<(), String> {
    match caller {
        Ok(crowbar_ipc::cgroup::CgroupCaller::Other) => Ok(()),
        Ok(crowbar_ipc::cgroup::CgroupCaller::StartedByBus) => Err(
            "The session bus started this program, so it can't inspect a Viewer offer. Use the card in the thread."
                .into(),
        ),
        _ => Err("Only the person can inspect a Viewer offer. Use the card in the thread.".into()),
    }
}

impl PersonServer {
    fn serve_person_connection(&self, mut connection: UnixStream, runner: &mut dyn CommandRunner) {
        let _ = connection.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = connection.set_write_timeout(Some(Duration::from_secs(2)));
        let parsed = sys::peer_uid(&connection)
            .map_err(|error| error.to_string())
            .and_then(|peer| read_person_request(peer, &mut connection, &self.person))
            .and_then(|request| {
                if matches!(request, PersonRequest::InspectViewer { .. }) {
                    use crowbar_ipc::{cgroup, peer};
                    authorize_viewer(peer::peer_cred(&connection).and_then(|cred| {
                        cgroup::caller_for_peer_under(&connection, cred.pid, cgroup::DEFAULT_LEVER_CGROUP_PATH)
                    }))?;
                }
                Ok(request)
            });
        let reply = match parsed {
            Ok(PersonRequest::ThemeTrial { command }) => {
                self.writes.trials.serve(connection, &self.person, command, false);
                return;
            }
            Ok(PersonRequest::WatchThemeTrial {}) => {
                let writes = self.writes.clone();
                drop(spawn_bounded(
                    &self.writes.trials.observers,
                    connection,
                    "theme-trial-watch",
                    move |stream| {
                        writes.trials.watch_native(stream);
                    },
                ));
                return;
            }
            Ok(parsed) => dispatch_person(parsed, &self.person, &self.writes, runner).unwrap_or_else(refusal),
            Err(error) => refusal(error),
        };
        let _ = connection.write_all(format!("{reply}\n").as_bytes());
    }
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

/// `crowbar-launcher`, as runit starts it, `crowbar-launcher as-app`, as
/// the Harness's service does, or `crowbar-launcher pick-files`, as the
/// launcher itself does to open the file chooser.
fn run(args: &[String]) -> Result<(), String> {
    let uid = PERSON_UID;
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
    if let Some((first, rest)) = args.split_first()
        && first == file_picker::PICK_FILES
    {
        return file_picker::run_pick_files(rest);
    }
    if !args.is_empty() {
        return Err(format!(
            "usage: crowbar-launcher [as-app PROGRAM [ARGS] | {} BUS-ADDRESS single|multiple]",
            file_picker::PICK_FILES
        ));
    }
    let shell = sys::require(sys::account_by_name(SHELL), SHELL)?;
    let person = sys::require(sys::account_by_uid(uid), &format!("with user ID {uid}"))?;
    // Bind before dropping root so the person's apps cannot replace or unlink the shell's socket.
    let listener = sys::listen_as(Path::new(SHELL_SOCKET), 0, shell.gid).map_err(|e| e.to_string())?;
    let idle = idle::Host::bind();
    let group = BusGroup::prepare(Path::new(crowbar_ipc::cgroup::BUS_CGROUP_DIR), &mut |line| {
        eprintln!("crowbar-launcher: {line}");
    });
    sys::become_account(&person).map_err(|e| format!("The launcher could not become the person: {e}"))?;
    if let Some(host) = idle {
        host.serve(person.clone());
    }
    start_session_bus(&person, group.clone());
    start_accessibility_bus(&person, group);
    person_state::recover_applications(&person);
    let person_listener = listen_person(&person_socket(person.uid))
        .map_err(|e| format!("The launcher could not bind the person socket: {e}"))?;
    let writes = Arc::new(WriteLocks::default());
    std::thread::spawn({
        let writes = Arc::clone(&writes);
        let person = person.clone();
        move || writes.gtk_text.run(&person, &mut SystemRunner)
    });
    let person_server = Arc::new(PersonServer {
        person: person.clone(),
        writes: Arc::clone(&writes),
        in_flight: InFlight::new(MAX_IN_FLIGHT),
    });
    std::thread::spawn(move || {
        let in_flight = Arc::clone(&person_server.in_flight);
        serve_bounded(&person_listener, &in_flight, "person-request", move |connection| {
            person_server.serve_person_connection(connection, &mut SystemRunner);
        });
    });
    let shell_server = Arc::new(ShellServer {
        shell_uid: shell.uid,
        person,
        backlight_root: PathBuf::from(quick_controls::BACKLIGHT_ROOT),
        picker_busy: AtomicBool::new(false),
        appearance_watch: InFlight::new(1),
        spelling_watch: InFlight::new(1),
        time_format_watch: InFlight::new(1),
        entries_watch: InFlight::new(1),
        updates_watch: InFlight::new(1),
        writes,
        in_flight: InFlight::new(MAX_IN_FLIGHT),
    });
    let in_flight = Arc::clone(&shell_server.in_flight);
    serve_bounded(&listener, &in_flight, "shell-request", move |connection| {
        shell_server.serve_shell_connection(connection, Path::new(LAUNCHER), &mut SystemRunner);
    })
}

/// Starts the person's session bus and waits until it answers, so the first
/// app finds it, and keeps it running from a thread of its own. Without one,
/// the launcher serves all the same, and the thread goes on trying.
fn start_session_bus(person: &Account, group: BusGroup) {
    let socket = session_bus::socket(person.uid);
    let locale = app::system_locale(Path::new(app::LOCALE));
    let person = person.clone();
    let mut spawn = {
        let socket = socket.clone();
        move || {
            group
                .hold(session_bus::daemon_command(&socket, &person, &locale))
                .spawn()
        }
    };
    let mut log = |line: &str| eprintln!("crowbar-launcher: {line}");
    let first = session_bus::start(&mut spawn, &socket, BUS_TIMING)
        .inspect(|bus| {
            log(&format!(
                "The session bus answers at {}, as process {}",
                socket.display(),
                bus.id()
            ));
        })
        .inspect_err(|error| log(error))
        .ok();
    std::thread::spawn(move || session_bus::keep_running(first, &mut spawn, &socket, BUS_TIMING, &mut log, None));
}

/// Keeps the person's accessibility bus running, from a thread of its own,
/// once the session bus it sits on has been started.
fn start_accessibility_bus(person: &Account, group: BusGroup) {
    let socket = accessibility_bus::socket(person.uid);
    let locale = app::system_locale(Path::new(app::LOCALE));
    let person = person.clone();
    std::thread::spawn(move || {
        let mut spawn = || {
            group
                .hold(accessibility_bus::launcher_command(&person, &locale))
                .spawn()
        };
        let mut enable = || accessibility_bus::enable_status(&person, &locale);
        let mut log = |line: &str| eprintln!("crowbar-launcher: {line}");
        accessibility_bus::keep_running(&mut spawn, &mut enable, &socket, BUS_TIMING, &mut log, None);
    });
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("crowbar-launcher: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    mod clone;
    mod fonts;
    mod gtk_text;
    mod transfer;
    mod usage;

    use super::*;
    use crowbar_theme::{
        Theme, ThemeStore, builtin,
        store::{DesktopChange, WallpaperEdit},
        wallpaper,
    };
    use serde_json::json;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use tempfile::TempDir;

    type OutputHandler = Box<dyn FnMut(&RecordedCommand) -> CommandOutput>;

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

    pub(super) struct FakeRunner {
        launched: Vec<RecordedCommand>,
        launch_output: Vec<app::LaunchOutput>,
        powered: Vec<PowerAct>,
        outputs_ran: Vec<RecordedCommand>,
        launch_result: Result<(), String>,
        output_handler: OutputHandler,
    }

    impl FakeRunner {
        pub(super) fn new() -> Self {
            Self {
                launched: Vec::new(),
                launch_output: Vec::new(),
                powered: Vec::new(),
                outputs_ran: Vec::new(),
                launch_result: Ok(()),
                output_handler: Box::new(|_| CommandOutput {
                    success: false,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                }),
            }
        }

        fn with_outputs(mut responses: VecDeque<CommandOutput>) -> Self {
            Self {
                output_handler: Box::new(move |_| {
                    responses.pop_front().unwrap_or_else(|| CommandOutput {
                        success: false,
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                }),
                ..Self::new()
            }
        }

        fn with_handler(handler: impl FnMut(&RecordedCommand) -> CommandOutput + 'static) -> Self {
            Self {
                output_handler: Box::new(handler),
                ..Self::new()
            }
        }
    }

    impl CommandRunner for FakeRunner {
        fn launch_with_output(&mut self, command: &mut Command, output: app::LaunchOutput) -> Result<(), String> {
            self.launch_output.push(output);
            self.launched.push(RecordedCommand::from_command(command));
            self.launch_result.clone()
        }

        fn output(&mut self, command: &mut Command) -> Result<CommandOutput, String> {
            let recorded = RecordedCommand::from_command(command);
            let res = (self.output_handler)(&recorded);
            self.outputs_ran.push(recorded);
            Ok(res)
        }

        fn power(&mut self, act: PowerAct) -> Result<(), String> {
            self.powered.push(act);
            Ok(())
        }
    }

    #[test]
    fn viewer_person_socket_refuses_every_lever_peer_and_whatever_a_bus_started() {
        use crowbar_ipc::cgroup::CgroupCaller;
        assert!(authorize_viewer(Ok(CgroupCaller::Other)).is_ok());
        for caller in [
            Ok(CgroupCaller::Thread("t-example".into())),
            Ok(CgroupCaller::Lever),
            Ok(CgroupCaller::UnderLever),
            Ok(CgroupCaller::StartedByBus),
            Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        ] {
            assert!(authorize_viewer(caller).is_err());
        }
    }

    fn ok_out(stdout: &str) -> CommandOutput {
        CommandOutput {
            success: true,
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    fn fail_out(stderr: &str) -> CommandOutput {
        CommandOutput {
            success: false,
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    /// The reply to `line` from `peer`, and every command recorded (both launched and output).
    fn ask(line: &[u8], peer: u32, person: &Account) -> (serde_json::Value, Vec<RecordedCommand>) {
        let backlight = TempDir::new().unwrap();
        let mut runner = FakeRunner::new();
        let reply = answer(peer, SHELL_UID, &mut &line[..], person, backlight.path(), &mut runner);
        let mut ran = runner.launched;
        ran.extend(runner.outputs_ran);
        (reply, ran)
    }

    pub(super) struct Home {
        dir: TempDir,
    }

    impl Home {
        pub(super) fn new() -> Self {
            let dir = TempDir::new().unwrap();
            std::fs::create_dir_all(dir.path().join(".config/crowbaros")).unwrap();
            Self { dir }
        }

        pub(super) fn path(&self) -> &Path {
            self.dir.path()
        }

        pub(super) fn folder(&self) -> PathBuf {
            self.dir.path().join(".config/crowbaros")
        }

        pub(super) fn store(&self) -> ThemeStore {
            ThemeStore::new(self.folder(), self.path().join("themes"))
        }

        fn save_theme(&self, theme: Theme) -> String {
            let change = DesktopChange {
                theme: Some(&theme),
                wallpaper: WallpaperEdit::Builtin,
                ..DesktopChange::default()
            };
            self.store().lock_appearance().unwrap().publish(change).unwrap();
            theme.id
        }

        pub(super) fn commit_wallpaper(&self, wallpaper: WallpaperEdit<'_>) {
            let change = DesktopChange {
                wallpaper,
                ..Default::default()
            };
            self.store().lock_appearance().unwrap().publish(change).unwrap();
        }

        pub(super) fn save_wallpaper(&self, revision: [u8; 16]) -> Vec<u8> {
            let bytes = wallpaper::encode(2, 1, revision, &[revision[0], 0, 0, 255, 0, 255, 0, 128]).unwrap();
            self.commit_wallpaper(WallpaperEdit::Personal(&bytes));
            bytes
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
    fn one_appearance_read_includes_the_committed_preferences_catalog_and_picture_header() {
        let home = Home::new();
        let person = person(home.path());
        let saved = home.save_theme(builtin::nullkeel_light());
        home.save_wallpaper([0x23; 16]);
        let (reply, ran) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person);
        assert_eq!(reply["revision"], 2);
        assert_eq!(reply["active"]["theme_id"], json!(saved));
        assert_eq!(reply["active"]["theme_id"], "nullkeel-light");
        assert_eq!(
            reply["wallpaper"],
            json!({"revision": "23".repeat(16), "width": 2, "height": 1})
        );
        assert!(reply["themes"].as_array().is_some_and(|themes| !themes.is_empty()));
        assert!(reply.get("data").is_none());
        assert!(!reply.to_string().contains(&*home.path().to_string_lossy()));
        assert!(ran.is_empty());
    }

    #[test]
    fn a_large_catalog_leaves_room_in_the_reply_for_the_active_appearance() {
        let home = Home::new();
        let saved = home.save_theme(builtin::nullkeel_light());
        let mut theme = crowbar_theme::builtin::nord();
        theme.backgrounds = (0..16).map(|n| format!("{}-{n}.png", "a".repeat(248))).collect();
        for index in 0..128 {
            theme.id = format!("example-{index}");
            let path = home.store().user_themes_dir().join(&theme.id);
            std::fs::create_dir_all(path.join("backgrounds")).unwrap();
            for name in &theme.backgrounds {
                std::fs::write(path.join("backgrounds").join(name), b"").unwrap();
            }
            std::fs::write(path.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
        }
        let (reply, _) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person(home.path()));
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["active"]["theme_id"], json!(saved));
        let count = reply["themes"].as_array().unwrap().len();
        assert!((crowbar_theme::BUILTIN_THEME_IDS.len() + 1..128).contains(&count));
        assert!(reply.to_string().len() < crowbar_protocol::launcher::MAX_APPEARANCE_REPLY_BYTES);
    }

    #[test]
    fn the_shell_reads_defaults_without_creating_files_until_the_first_save() {
        let home = Home::new();
        std::fs::remove_dir(home.folder()).unwrap();
        let person = person(home.path());
        let request = b"{\"op\":\"appearance\"}\n";
        let (defaults, _) = ask(request, SHELL_UID, &person);
        assert_eq!(defaults["ok"], true);
        assert_eq!(defaults["revision"], 0);
        assert_eq!(
            defaults["preferences"],
            json!(crowbar_theme::preferences::AppearancePreferences::default())
        );
        assert_eq!(defaults["active"]["theme_id"], "nullkeel-dark");
        assert!(!home.folder().exists());
        let saved = home.save_theme(builtin::nullkeel_light());
        let (reply, _) = ask(request, SHELL_UID, &person);
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["active"]["theme_id"], json!(saved));
    }

    #[test]
    fn an_invalid_active_reference_refuses_the_read_without_replacing_the_saved_choice() {
        let home = Home::new();
        let person = person(home.path());
        home.save_theme(builtin::nullkeel_light());
        let active = home.store().active_path();
        std::fs::write(&active, b"damaged").unwrap();
        let (reply, _) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person);
        assert_eq!(
            reply,
            json!({"ok": false, "error": "Cannot read the saved appearance revision."})
        );
        assert_eq!(std::fs::read(active).unwrap(), b"damaged");
    }

    #[test]
    fn saved_settings_are_available_only_to_the_shell_from_fixed_files() {
        let home = Home::new();
        let person = person(home.path());
        for (op, filename, saved) in [
            (
                "windows_preferences",
                "windows.json",
                json!({"schema_version":1, "global":null,"apps":{"foot":{"mode":"app_default"}}}),
            ),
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
            std::os::unix::fs::symlink("other.json", home.folder().join(filename)).unwrap();
            std::fs::write(home.folder().join("other.json"), "{}").unwrap();
            let (reply, _) = ask(request.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply["ok"], false);
        }
    }

    #[test]
    fn placement_capture_requires_the_shell_the_persons_uid_and_a_window_id() {
        let home = Home::new();
        let mut person = person(home.path());
        let request = br#"{"op":"capture_window_placement","window":"invalid"}
"#;
        let (other, _) = ask(request, SHELL_UID + 1, &person);
        assert_eq!(other["ok"], false);
        let (invalid, launched) = ask(request, SHELL_UID, &person);
        assert_eq!(invalid["ok"], false);
        assert!(invalid.to_string().contains("0x"), "{invalid}");
        assert!(launched.is_empty());
        person.uid = person.uid.wrapping_add(1);
        let (wrong_owner, _) = ask(request, SHELL_UID, &person);
        assert!(wrong_owner.to_string().contains("saved by the person"), "{wrong_owner}");
        assert!(!home.folder().join("windows.json").exists());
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
        assert!(reply.to_string().len() < crowbar_protocol::launcher::MAX_ENTRIES_REPLY_BYTES);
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
    fn the_shell_can_select_a_listed_desktop_action_but_cannot_supply_a_command() {
        let home = Home::new();
        let person = person(home.path());
        let entry = home.path().join("app.desktop");
        std::fs::write(&entry, "[Desktop Entry]\nType=Application\nName=App\nExec=true\nActions=new;\n[Desktop Action new]\nName=New\nExec=true --new\n").unwrap();
        let mut request = json!({"op":"launch_action","desktop":entry,"action":"new"});
        let query = |request: &Value| ask(format!("{request}\n").as_bytes(), SHELL_UID, &person);
        let (reply, commands) = query(&request);
        assert_eq!(reply, json!({"ok":true}));
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].program, "/usr/bin/gio");
        assert_eq!(commands[0].args, ["launch", "/proc/self/fd/0"]);
        request["exec"] = json!("false");
        assert!(query(&request).1.is_empty());
        request.as_object_mut().unwrap().remove("exec");
        request["action"] = json!("missing");
        assert!(query(&request).1.is_empty());
    }

    #[test]
    fn the_browser_shortcut_opens_a_new_window_of_the_chosen_browser() {
        let home = Home::new();
        let person = person(home.path());
        let apps = home.path().join(".local/share/applications");
        std::fs::create_dir_all(&apps).unwrap();
        let entry = |name: &str, actions: &str| {
            let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec={name}\n{actions}");
            std::fs::write(apps.join(format!("{name}.desktop")), text).unwrap();
        };
        entry(
            "tabs",
            "Actions=private;new-window;\n[Desktop Action private]\nName=Private\nExec=tabs --private\n[Desktop Action new-window]\nName=New Window\nExec=tabs --new-window\n",
        );
        entry("plain", "");
        let open = |browser: &str| {
            std::fs::write(
                home.path().join(".config/mimeapps.list"),
                format!("[Default Applications]\nx-scheme-handler/https={browser}.desktop\n"),
            )
            .unwrap();
            let (reply, ran) = ask(b"{\"op\":\"open_browser\"}\n", SHELL_UID, &person);
            assert_eq!(reply, json!({"ok":true}), "{browser}");
            assert_eq!(ran.len(), 1);
            ran[0].args.clone()
        };
        assert_eq!(open("tabs"), ["launch", "/proc/self/fd/0"]);
        assert_eq!(open("plain"), ["launch", apps.join("plain.desktop").to_str().unwrap()]);
    }

    #[test]
    fn every_kind_of_shell_launch_hands_its_activation_token_to_the_app() {
        let home = Home::new();
        let person = person(home.path());
        let entry = home.path().join(".local/share/applications/my-terminal.desktop");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "[Desktop Entry]\nType=Application\nName=My terminal\nExec=my-terminal\nActions=new;\n[Desktop Action new]\nName=New\nExec=true\n").unwrap();
        std::fs::write(
            home.path().join(".config/mimeapps.list"),
            "[Default Applications]\nx-scheme-handler/terminal=my-terminal.desktop\nx-scheme-handler/https=my-terminal.desktop\n",
        )
        .unwrap();
        let folder = home.path().canonicalize().unwrap();
        let identity = crowbar_protocol::lever::DirectoryIdentity::at(&folder).unwrap();
        for mut request in [
            json!({"op":"launch","desktop":entry}),
            json!({"op":"launch_action","desktop":entry,"action":"new"}),
            json!({"op":"open_terminal"}),
            json!({"op":"open_browser"}),
            json!({"op":"open_folder","folder":{"path":folder,"identity":identity,"app":"terminal"}}),
        ] {
            for token in [None, Some("0123456789abcdef")] {
                if let Some(token) = token {
                    request["activation_token"] = json!(token);
                }
                let (reply, ran) = ask(format!("{request}\n").as_bytes(), SHELL_UID, &person);
                assert_eq!(reply, json!({"ok":true}), "{request}");
                for name in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
                    let given = ran[0].env.iter().find(|(key, _)| key == name);
                    let wanted = token.map(|token| (name.into(), Some(token.into())));
                    assert_eq!(given, wanted.as_ref(), "{request}");
                }
            }
            request["activation_token"] = json!("not a token");
            let (reply, ran) = ask(format!("{request}\n").as_bytes(), SHELL_UID, &person);
            assert_eq!(reply["ok"], false);
            assert!(!reply.to_string().contains("not a token"), "{reply}");
            assert!(ran.is_empty());
        }
    }

    #[test]
    fn a_launch_runs_gio_as_the_launcher_itself_at_the_persons_socket() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let entry = home.path().join("foot.desktop");
        std::fs::write(&entry, "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot %F\n").unwrap();
        let line = format!("{}\n", json!({"op": "launch", "desktop": entry}));
        let mut runner = FakeRunner::new();
        let reply = answer(
            SHELL_UID,
            SHELL_UID,
            &mut line.as_bytes(),
            &person(home.path()),
            backlight.path(),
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
    fn a_folder_launch_checks_its_saved_identity_and_uses_the_chosen_terminal_without_a_command() {
        use std::os::unix::fs::symlink;

        let home = Home::new();
        let alex = person(home.path());
        let folder = home.path().join("A book & its notes");
        std::fs::create_dir(&folder).unwrap();
        let entry = home.path().join(".local/share/applications/my-terminal.desktop");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        let installed = "[Desktop Entry]\nType=Application\nName=My terminal\nExec=my-terminal\n";
        std::fs::write(&entry, installed).unwrap();
        std::fs::write(
            home.path().join(".config/mimeapps.list"),
            "[Default Applications]\nx-scheme-handler/terminal=my-terminal.desktop\n",
        )
        .unwrap();
        let identity = crowbar_protocol::lever::DirectoryIdentity::at(&folder).unwrap();
        let line = format!(
            "{}\n",
            json!({"op":"open_folder","folder":{"path":folder,"identity":identity,"app":"terminal"}})
        );
        let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &alex);
        assert_eq!(reply, json!({"ok":true}));
        assert_eq!(ran.len(), 1);
        assert_eq!(ran[0].args, ["launch", entry.to_str().unwrap()]);
        assert_eq!(ran[0].cwd.as_deref(), Some(folder.as_path()));
        assert!(
            ran[0]
                .env
                .contains(&("WAYLAND_DISPLAY".into(), Some("wayland-0".into())))
        );
        let mut runner = FakeRunner::new();
        assert_eq!(
            answer_person(alex.uid, &mut line.as_bytes(), &alex, &mut runner),
            json!({"ok":true})
        );
        assert_eq!(runner.launched[0].cwd, Some(folder.clone()));
        let refused = || {
            let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &alex);
            assert_eq!(reply["ok"], false);
            assert!(ran.is_empty());
        };
        for fixed in ["Path=/tmp", "DBusActivatable=true"] {
            std::fs::write(&entry, format!("{installed}{fixed}\n")).unwrap();
            refused();
        }
        std::fs::write(&entry, installed).unwrap();
        let moved = home.path().join("Moved");
        std::fs::rename(&folder, &moved).unwrap();
        refused();
        assert!(!folder.exists());
        symlink(&moved, &folder).unwrap();
        refused();
        std::fs::remove_file(&folder).unwrap();
        std::fs::create_dir(&folder).unwrap();
        refused();
    }

    #[test]
    fn a_folder_opens_after_its_drive_returns_with_another_device_number_unless_it_was_replaced() {
        use std::os::unix::fs::MetadataExt;

        let home = Home::new();
        let alex = person(home.path());
        let entry = home.path().join(".local/share/applications/my-terminal.desktop");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nName=My terminal\nExec=my-terminal\n",
        )
        .unwrap();
        std::fs::write(
            home.path().join(".config/mimeapps.list"),
            "[Default Applications]\nx-scheme-handler/terminal=my-terminal.desktop\n",
        )
        .unwrap();
        let drive = tempfile::tempdir_in("/dev/shm").unwrap();
        let folder = drive.path().canonicalize().unwrap();
        let info = folder.metadata().unwrap();
        let created = info.created().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        let (device, inode, created) = (info.dev() ^ 1, info.ino(), created.as_nanos());
        for (identity, opens) in [
            (format!("{device}:{inode}:{created}"), true),
            (format!("{device}:{inode}:{}", created - 1), false),
            (format!("{device}:{inode}"), false),
        ] {
            let line = format!(
                "{}\n",
                json!({"op":"open_folder","folder":{"path":folder,"identity":identity,"app":"terminal"}})
            );
            let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &alex);
            assert_eq!(reply["ok"], opens, "{identity}: {reply}");
            assert_eq!(ran.len(), usize::from(opens));
        }
    }

    #[test]
    fn a_failed_launch_is_reported() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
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
            backlight.path(),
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
    fn the_shell_gets_the_catalog_identity_and_wallpaper_origin_without_paths_or_pixels() {
        use crowbar_theme::preferences::WallpaperSource;

        for case in crowbar_theme::saved_appearance_fixtures::cases() {
            let home = Home::new();
            let person = person(home.path());
            case.install(&home.store()).unwrap();
            let (reply, _) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person);
            assert_eq!(reply["ok"], true, "{}", case.name);
            assert_eq!(reply["preferences"], json!(case.preferences), "{}", case.name);
            let mut active = json!(case.active);
            active["generation"] = reply["revision"].clone();
            assert_eq!(reply["active"], active, "{}", case.name);
            let expected = match case.expected.wallpaper {
                WallpaperSource::BuiltIn { choice, in_theme } => {
                    assert_eq!(
                        reply["shipped_backgrounds"]
                            .as_array()
                            .is_some_and(|names| names.iter().any(|name| name == choice.background_filename())),
                        in_theme,
                        "{}",
                        case.name
                    );
                    Value::Null
                }
                WallpaperSource::Plain(_) => Value::Null,
                WallpaperSource::Pixels(info) => json!(info),
            };
            assert_eq!(reply.get("wallpaper"), Some(&expected), "{}", case.name);
            if let Some(bytes) = case.pixels {
                let record = saved_picture(&person, expected["revision"].as_str().unwrap()).unwrap();
                assert_eq!(record, bytes, "{}", case.name);
            }
        }
    }

    fn saved_picture(person: &Account, revision: &str) -> Result<Vec<u8>, String> {
        person_state::desktop_picture(&person.dir, person.uid, revision, None, |header, bytes| {
            assert_eq!(header.bytes, bytes.len());
            bytes.to_vec()
        })
    }

    #[test]
    fn the_shell_reads_wallpaper_metadata_then_the_same_revision_pixels() {
        let home = Home::new();
        let person = person(home.path());
        let (reply, ran) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person);
        assert_eq!(reply.get("wallpaper"), Some(&Value::Null));
        assert!(ran.is_empty());
        let bytes = home.save_wallpaper([0xab; 16]);
        let (reply, ran) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person);
        assert_eq!(
            reply["wallpaper"],
            json!({
                "revision": "abababababababababababababababab", "width": 2, "height": 1,
            })
        );
        assert!(ran.is_empty());
        let record = saved_picture(&person, reply["wallpaper"]["revision"].as_str().unwrap()).unwrap();
        assert_eq!(json!(wallpaper::decode(&record).unwrap().0), reply["wallpaper"]);
        assert_eq!(record, bytes);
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

        let too_many: Vec<String> = (0..=crowbar_protocol::launcher::MAX_DOCK_PINS)
            .map(|n| format!("a{n}.desktop"))
            .collect();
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
            json!({"op":"appearance"}),
            json!({"op":"watch_appearance"}),
            json!({"op":"apply_theme","id":"nord"}),
            json!({"op":"cycle_background"}),
            json!({"op":"set_background","id":"nullkeel-dark","background":"nightwatch.png"}),
            json!({"op":"follow_theme_wallpaper","id":"nord","appearance_revision":3,"wallpaper_revision":"ad".repeat(16)}),
        ] {
            let line = format!("{request}\n");
            assert_eq!(ask(line.as_bytes(), SHELL_UID + 1, &person).0["ok"], false);
        }
        for request in [
            json!({"op":"appearance","path":"/etc/shadow"}),
            json!({"op":"watch_appearance","path":"/etc/shadow"}),
            json!({"op":"apply_theme","id":"../escape"}),
            json!({"op":"apply_theme","id":"nord","background":"../escape.png"}),
            json!({"op":"apply_theme","id":"nord","path":"/etc/shadow"}),
            json!({"op":"cycle_background","id":"nord"}),
            json!({"op":"follow_theme_wallpaper","id":"nord","wallpaper_revision":"ad".repeat(16)}),
            json!({"op":"follow_theme_wallpaper","id":"nord","appearance_revision":"3","wallpaper_revision":"ad".repeat(16)}),
            json!({"op":"follow_theme_wallpaper","id":"nord","appearance_revision":3,"wallpaper_revision":"../escape"}),
            json!({"op":"follow_theme_wallpaper","id":"../escape","appearance_revision":3,"wallpaper_revision":"fe".repeat(16)}),
            json!({"op":"follow_theme_wallpaper","id":"nord","appearance_revision":3,"wallpaper_revision":"ad".repeat(16),"path":"other"}),
            json!({"op":"set_background","id":"nullkeel-dark","background":"../escape.png"}),
            json!({"op":"set_background","id":"../escape","background":"nightwatch.png"}),
            json!({"op":"set_background","id":"nullkeel-dark","background":"nightwatch.png","path":"/etc/shadow"}),
        ] {
            let line = format!("{request}\n");
            let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply["ok"], false);
            assert!(ran.is_empty());
        }
        let (catalog, _) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person);
        assert_eq!(catalog["ok"], true);
        let ids: Vec<_> = catalog["themes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|theme| theme["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, crowbar_theme::BUILTIN_THEME_IDS);
        assert!(catalog["active"]["background_path"].is_null());
        let (applied, _) = ask(b"{\"op\":\"apply_theme\",\"id\":\"nord\"}\n", SHELL_UID, &person);
        assert_eq!(applied, json!({"ok": true, "theme_id":"nord", "revision":1}));
        let (after, _) = ask(b"{\"op\":\"appearance\"}\n", SHELL_UID, &person);
        assert_eq!(after["active"]["theme_id"], "nord");
        assert!(after["active"]["background_path"].is_null());
    }

    #[test]
    fn wallpaper_requests_cannot_choose_paths_or_skip_the_shell_account() {
        let home = Home::new();
        home.save_wallpaper([0xab; 16]);
        let person = person(home.path());
        for request in [
            json!({"op": "appearance"}),
            json!({"op": "wallpaper_pixels", "revision": "abababababababababababababababab"}),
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
            json!({"op": "appearance", "path": "/etc/shadow"}),
            json!({"op": "wallpaper_pixels", "revision": "abababababababababababababababab", "path": "/etc/shadow"}),
            json!({"op": "wallpaper_pixels"}),
            json!({"op": "wallpaper_pixels", "revision": 2}),
            json!({"op": "wallpaper_pixels", "revision": "ABABABABABABABABABABABABABABABAB"}),
        ] {
            let line = format!("{request}\n");
            let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &person);
            assert_eq!(reply["ok"], false);
            assert!(ran.is_empty());
        }
        let oversized = format!(
            "{}\n",
            json!({"op": "wallpaper_pixels", "revision": "a".repeat(line::MAX_REQUEST)})
        );
        assert_eq!(ask(oversized.as_bytes(), SHELL_UID, &person).0["ok"], false);
    }

    #[test]
    fn over_its_socket_the_launcher_refuses_anyone_but_the_shell() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let asker = std::thread::spawn(move || {
            let mut stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
            let _ = stream.write_all(b"{\"op\":\"appearance\"}\n");
            let mut reply = String::new();
            stream.read_to_string(&mut reply).ok().map(|_| reply)
        });
        let mut runner = FakeRunner::new();
        let server = ShellServer {
            shell_uid: crate::sys::uid() + 1,
            person: person(home.path()),
            backlight_root: backlight.path().to_path_buf(),
            picker_busy: AtomicBool::new(false),
            appearance_watch: InFlight::new(1),
            spelling_watch: InFlight::new(1),
            time_format_watch: InFlight::new(1),
            entries_watch: InFlight::new(1),
            updates_watch: InFlight::new(1),
            writes: Arc::new(WriteLocks::default()),
            in_flight: InFlight::new(MAX_IN_FLIGHT),
        };
        let (connection, _) = listener.accept().unwrap();
        server.serve_shell_connection(connection, Path::new("/nonexistent/crowbar-launcher"), &mut runner);
        if let Some(reply) = asker.join().unwrap() {
            assert_eq!(serde_json::from_str::<serde_json::Value>(&reply).unwrap()["ok"], false);
        }
        assert!(runner.launched.is_empty());
        assert!(runner.outputs_ran.is_empty());
    }

    #[test]
    fn quick_status_and_brightness_ops_run_in_process_through_answer() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let bl = backlight.path().join("amdgpu_bl0");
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
            backlight.path(),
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
            backlight.path(),
            &mut runner,
        );
        assert_eq!(set_b["ok"], true);
        assert_eq!(set_b["brightness"]["percent"], 80);

        let step_b = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"step_brightness\",\"delta\":-15}\n".as_slice(),
            &alex,
            backlight.path(),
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
            backlight.path(),
            &mut runner,
        );
        assert_eq!(high_b["ok"], true);
        assert_eq!(high_b["brightness"]["percent"], 100);

        let low_b = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_brightness\",\"percent\":0}\n".as_slice(),
            &alex,
            backlight.path(),
            &mut runner,
        );
        assert_eq!(low_b["ok"], true);
        assert_eq!(low_b["brightness"]["percent"], 5);
    }

    #[test]
    fn audio_ops_drive_wpctl_through_command_runner() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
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
            backlight.path(),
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
            backlight.path(),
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
            backlight.path(),
            &mut runner,
        );
        assert_eq!(mute["ok"], true);
        assert_eq!(mute["audio"]["muted"], true);

        let mic = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"toggle_mic_mute\"}\n".as_slice(),
            &alex,
            backlight.path(),
            &mut runner,
        );
        assert_eq!(mic["ok"], true);
        assert_eq!(mic["audio"]["mic_muted"], true);

        let failed = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_volume\",\"percent\":50}\n".as_slice(),
            &alex,
            backlight.path(),
            &mut runner,
        );
        assert_eq!(failed, json!({"ok": false, "error": "Could not set volume"}));
    }

    #[test]
    fn wifi_and_bluetooth_power_ops_drive_dbus_through_command_runner() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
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
            backlight.path(),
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
            backlight.path(),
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
            backlight.path(),
            &mut runner,
        );
        assert_eq!(missing["ok"], false);

        let before_bad_path = runner.outputs_ran.len();
        let bad_path = answer(
            SHELL_UID,
            SHELL_UID,
            &mut b"{\"op\":\"set_wifi_power\",\"powered\":false}\n".as_slice(),
            &alex,
            backlight.path(),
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
        let backlight = TempDir::new().unwrap();
        for (action, act) in [
            ("suspend", PowerAct::Sleep),
            ("reboot", PowerAct::Restart),
            ("poweroff", PowerAct::Off),
        ] {
            let line = format!("{{\"op\":\"power\",\"action\":\"{action}\"}}\n");
            let mut runner = FakeRunner::new();
            let reply = answer(
                SHELL_UID,
                SHELL_UID,
                &mut line.as_bytes(),
                &person(home.path()),
                backlight.path(),
                &mut runner,
            );
            assert_eq!(reply, json!({"ok": true}), "{action}");
            assert_eq!(runner.powered, [act], "{action}");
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
                backlight.path(),
                &mut runner,
            );
            assert_eq!(reply["ok"], false);
            assert!(runner.powered.is_empty() && runner.launched.is_empty());
        }
    }

    #[test]
    fn only_web_links_open_as_the_person_outside_a_thread() {
        let home = tempfile::tempdir().unwrap();
        let alex = person(home.path());
        for (url, valid) in [
            ("https://example.org/login?client=one&scope=two#prompt", true),
            ("http://[::1]:3000/", true),
            ("https://", false),
            ("https:///missing", false),
            ("https://?example.org", false),
            ("https://example.org:bad", false),
            ("https://example.org\\@elsewhere.org", false),
            ("https://example.org/\n", false),
            ("https://example.org/\u{7f}", false),
            ("https://user:pass@example.org/", false),
            ("file:///tmp/example", false),
            ("javascript:alert(1)", false),
            ("custom://example.org", false),
        ] {
            let mut runner = FakeRunner::new();
            let line = format!("{}\n", json!({"op": "open_url", "url": url}));
            let reply = answer(
                SHELL_UID,
                SHELL_UID,
                &mut line.as_bytes(),
                &alex,
                home.path(),
                &mut runner,
            );
            assert_eq!(reply["ok"], valid, "{url:?}");
            assert_eq!(runner.launched.len(), usize::from(valid));
            if let Some(command) = runner.launched.first() {
                assert_eq!(runner.launch_output, [app::LaunchOutput::Discard]);
                assert_eq!(command.program, "/usr/bin/gio");
                assert_eq!(command.args, ["open", "--", url]);
                assert!(
                    command
                        .env
                        .iter()
                        .any(|(k, v)| k == "WAYLAND_DISPLAY" && v.as_deref().is_some_and(|s| !s.is_empty()))
                );
                assert!(
                    command
                        .env
                        .iter()
                        .any(|(k, v)| k == "HOME" && v.as_deref() == home.path().to_str())
                );
                assert!(
                    !command
                        .env
                        .iter()
                        .any(|(k, v)| k == crowbar_ipc::root_helper::ENV_THREAD_ID && v.is_some())
                );
            }
        }
    }

    #[test]
    fn launch_with_file_and_link_args_passes_separator_and_validates_bounds() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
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
            backlight.path(),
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

        let too_many: Vec<String> = (0..=crowbar_protocol::launcher::MAX_LAUNCH_ARGS)
            .map(|i| format!("/tmp/f{i}"))
            .collect();
        let oversized = "a".repeat(crowbar_protocol::launcher::MAX_LAUNCH_ARG_BYTES + 1);
        for bad_args in [json!([""]), json!(["bad\0arg"]), json!(too_many), json!([oversized])] {
            let mut runner = FakeRunner::new();
            let req = format!("{}\n", json!({"op": "launch", "desktop": entry, "args": bad_args}));
            let reply = answer_person(alex.uid, &mut req.as_bytes(), &alex, &mut runner);
            assert_eq!(reply["ok"], false, "{bad_args:?}");
            assert!(runner.launched.is_empty());
        }
    }

    #[test]
    fn person_socket_serves_a_person_launch_and_refuses_shell_ops_and_other_uids() {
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
            json!({"op": "watch_appearance"}),
            json!({"op":"clone_repository","args":{"remote":"/source/Book.git","destination":"/home/alex/Book"}}),
            json!({"op":"check_clone","args":{"remote":"/source/Book.git","destination":"/home/alex/Book"}}),
            json!({"op": "drawer_place"}),
            json!({"op": "dock_pins"}),
            json!({"op": "launcher_usage"}),
            json!({"op": "record_launcher_use", "id":"foot.desktop"}),
            json!({"op": "save_dock_pins", "pins": []}),
            json!({"op": "launcher_entries"}),
            json!({"op": "launch_action", "desktop": entry, "action": "new-window"}),
            json!({"op": "open_terminal"}),
            json!({"op": "open_browser"}),
            json!({"op": "power", "action": "reboot"}),
            json!({"op": "apply_theme", "id": "nord"}),
            json!({"op": "launch", "desktop": entry, "extra": true}),
            json!({"op": "launch", "desktop": entry, "activation_token": "0123456789abcdef"}),
        ] {
            let mut runner = FakeRunner::new();
            let line = format!("{bad}\n");
            let reply = answer_person(alex.uid, &mut line.as_bytes(), &alex, &mut runner);
            assert_eq!(reply["ok"], false, "{bad}");
            assert!(runner.launched.is_empty());
        }

        let mut runner = FakeRunner::new();
        let reply = answer_person(alex.uid, &mut &b"{\"op\":\"open_terminal\"}\n"[..], &alex, &mut runner);
        assert!(
            reply["error"]
                .as_str()
                .is_some_and(|e| e.contains("unknown variant `open_terminal`")),
            "{reply}"
        );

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
        let server = PersonServer {
            person: alex.clone(),
            writes: Arc::new(WriteLocks::default()),
            in_flight: InFlight::new(MAX_IN_FLIGHT),
        };
        let (connection, _) = listener.accept().unwrap();
        server.serve_person_connection(connection, &mut runner);
        assert_eq!(client.join().unwrap(), json!({"ok": true}));
        assert_eq!(runner.launched.len(), 1);
        let _ = std::fs::remove_dir_all(&sock_dir);
    }

    fn ask_as_person(request: &Value, peer: u32, person: &Account) -> Value {
        let mut runner = FakeRunner::new();
        let line = format!("{request}\n");
        let reply = answer_person(peer, &mut line.as_bytes(), person, &mut runner);
        assert!(runner.launched.is_empty(), "{request}");
        assert!(runner.outputs_ran.is_empty(), "{request}");
        reply
    }

    #[test]
    fn a_drawer_save_replaces_unreadable_preferences_without_changing_another_link() {
        let home = Home::new();
        let alex = person(home.path());
        let file = home.folder().join("drawer.json");
        let read = || ask(b"{\"op\":\"drawer_place\"}\n", SHELL_UID, &alex).0;
        std::fs::write(&file, vec![b' '; 65537]).unwrap();
        assert_eq!(read()["ok"], false);
        let place = json!({"op":"save_drawer_place","fraction":0.5,"popped":true});
        assert_eq!(ask_as_person(&place, alex.uid, &alex)["ok"], true);
        let saved = json!({"fraction":0.5,"popped":true});
        assert_eq!(read()["place"], saved);
        let link = home.folder().join("other.json");
        std::fs::hard_link(&file, &link).unwrap();
        assert_eq!(read()["ok"], false);
        let resize = json!({"op":"save_drawer_columns","columns":{"threads":240}});
        assert_eq!(ask(format!("{resize}\n").as_bytes(), SHELL_UID, &alex).0["ok"], true);
        assert_eq!(
            read()["place"],
            json!({"fraction":null,"popped":false,"columns":{"threads":240}})
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(link).unwrap()).unwrap(),
            saved
        );
    }

    #[test]
    fn column_choices_and_the_drawers_place_survive_each_other_on_both_sockets() {
        let home = Home::new();
        let alex = person(home.path());
        let shell = |request: Value| ask(format!("{request}\n").as_bytes(), SHELL_UID, &alex).0;
        let read = || shell(json!({"op":"drawer_place"}))["place"].clone();
        let columns = json!({"threads":252,"review":518});
        let resize = json!({"op":"save_drawer_columns","columns":columns});
        assert_eq!(ask_as_person(&resize, alex.uid, &alex)["ok"], false);
        assert_eq!(shell(resize), json!({"ok":true}));
        assert_eq!(read(), json!({"fraction":null,"popped":false,"columns":columns}));
        let change = json!({"op":"save_drawer_place","fraction":0.5,"popped":true});
        assert_eq!(ask_as_person(&change, alex.uid, &alex)["ok"], true);
        assert_eq!(read(), json!({"fraction":0.5,"popped":true,"columns":columns}));
        assert_eq!(
            shell(json!({"op":"save_drawer_place","fraction":0.6,"popped":false}))["ok"],
            true
        );
        let expected = json!({"fraction":0.6,"popped":false,"columns":columns});
        assert_eq!(read(), expected);
        for bad in [
            json!({"review":-4}),
            json!({"threads":65536}),
            json!({"threads":0}),
            json!({"review":true}),
            json!({"path":"example"}),
            json!(null),
        ] {
            let reply = shell(json!({"op":"save_drawer_columns","columns":bad}));
            assert_eq!(reply["ok"], false, "{bad}");
            assert_eq!(read(), expected);
        }
        assert_eq!(
            shell(json!({"op":"save_drawer_columns","columns":{"review":428}}))["ok"],
            true
        );
        assert_eq!(read(), json!({"fraction":0.6,"popped":false,"columns":{"review":428}}));
        assert_eq!(shell(json!({"op":"save_drawer_columns","columns":{}}))["ok"], true);
        assert_eq!(read(), json!({"fraction":0.6,"popped":false}));
    }

    #[test]
    fn the_persons_socket_saves_the_drawers_place_as_the_shells_socket_does() {
        let home = Home::new();
        let alex = person(home.path());
        let file = home.folder().join("drawer.json");
        for (fraction, popped, bytes) in [
            (json!(null), false, r#"{"fraction":null,"popped":false}"#),
            (json!(null), true, r#"{"fraction":null,"popped":true}"#),
            (json!(0.28), false, r#"{"fraction":0.28,"popped":false}"#),
            (json!(0.38), true, r#"{"fraction":0.38,"popped":true}"#),
            (json!(0.48), true, r#"{"fraction":0.48,"popped":true}"#),
            (json!(1.0), false, r#"{"fraction":1.0,"popped":false}"#),
        ] {
            let save = json!({"op": "save_drawer_place", "fraction": fraction, "popped": popped});
            assert_eq!(ask_as_person(&save, alex.uid, &alex), json!({"ok": true}), "{save}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), bytes);
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
            let by_person = std::fs::read(&file).unwrap();

            std::fs::remove_file(&file).unwrap();
            let (reply, _) = ask(format!("{save}\n").as_bytes(), SHELL_UID, &alex);
            assert_eq!(reply, json!({"ok": true}), "{save}");
            assert_eq!(std::fs::read(&file).unwrap(), by_person, "{save}");

            let (read, _) = ask(b"{\"op\":\"drawer_place\"}\n", SHELL_UID, &alex);
            assert_eq!(
                read,
                json!({"ok": true, "place": {"fraction": fraction, "popped": popped}})
            );
        }

        let left_out = json!({"op": "save_drawer_place", "popped": true});
        assert_eq!(ask_as_person(&left_out, alex.uid, &alex), json!({"ok": true}));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            r#"{"fraction":null,"popped":true}"#
        );
    }

    #[test]
    fn the_persons_socket_refuses_a_drawer_place_from_anyone_else_or_out_of_range_and_saves_nothing() {
        let home = Home::new();
        let alex = person(home.path());
        let file = home.folder().join("drawer.json");
        let save = json!({"op": "save_drawer_place", "fraction": 0.4, "popped": true});

        for peer in [0, SHELL_UID, alex.uid + 1] {
            if peer == alex.uid {
                continue;
            }
            assert_eq!(
                ask_as_person(&save, peer, &alex),
                json!({"ok": false, "error": "Only the person's account may make a request"})
            );
            assert!(!file.exists());
        }

        for width in [json!(40), json!(0.0), json!(0.049), json!(1.0001), json!(-0.5)] {
            let save = json!({"op": "save_drawer_place", "fraction": width, "popped": true});
            assert_eq!(
                ask_as_person(&save, alex.uid, &alex),
                json!({"ok": false, "error": "The width must be a part of the display's from 0.05 to 1"}),
                "{save}"
            );
            assert!(!file.exists());
        }

        for bad in [
            json!({"op": "save_drawer_place", "fraction": 0.4}),
            json!({"op": "save_drawer_place", "fraction": "wide", "popped": true}),
            json!({"op": "save_drawer_place", "fraction": 0.4, "popped": "yes"}),
            json!({"op": "save_drawer_place", "fraction": 0.4, "popped": true, "path": "/etc/shadow"}),
            json!({"op": "save_drawer_place", "fraction": 0.4, "popped": true, "uid": 0}),
        ] {
            assert_eq!(ask_as_person(&bad, alex.uid, &alex)["ok"], false, "{bad}");
            assert!(!file.exists());
        }

        assert_eq!(ask_as_person(&save, alex.uid, &alex), json!({"ok": true}));
        let elsewhere = home.path().join("elsewhere.json");
        std::fs::write(&elsewhere, "untouched").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        let _ = ask_as_person(&save, alex.uid, &alex);
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "untouched");

        std::fs::remove_file(&file).unwrap();
        let folder = home.folder();
        let outside = home.path().join("outside");
        std::fs::rename(&folder, &outside).unwrap();
        std::os::unix::fs::symlink(&outside, &folder).unwrap();
        assert_eq!(ask_as_person(&save, alex.uid, &alex)["ok"], false);
        assert!(!outside.join("drawer.json").exists());
    }

    #[test]
    fn a_drawer_place_sent_to_the_persons_socket_is_saved_and_answered_over_the_socket() {
        let home = Home::new();
        let alex = person(home.path());
        let sock_dir = PathBuf::from("/tmp").join(format!("cb-hlp-person-drawer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sock_dir);
        let sock = sock_dir.join("socket");
        let listener = listen_person(&sock).unwrap();
        let sock_for_client = sock.clone();
        let client = std::thread::spawn(move || {
            let mut stream = std::os::unix::net::UnixStream::connect(&sock_for_client).unwrap();
            let req = format!(
                "{}\n",
                json!({"op": "save_drawer_place", "fraction": 0.38, "popped": false})
            );
            stream.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            stream.read_to_string(&mut out).unwrap();
            out
        });
        let mut runner = FakeRunner::new();
        let server = PersonServer {
            person: alex.clone(),
            writes: Arc::new(WriteLocks::default()),
            in_flight: InFlight::new(MAX_IN_FLIGHT),
        };
        let (connection, _) = listener.accept().unwrap();
        server.serve_person_connection(connection, &mut runner);
        assert_eq!(client.join().unwrap(), "{\"ok\":true}\n");
        assert!(runner.launched.is_empty());
        assert_eq!(
            std::fs::read_to_string(home.folder().join("drawer.json")).unwrap(),
            r#"{"fraction":0.38,"popped":false}"#
        );
        let _ = std::fs::remove_dir_all(&sock_dir);
    }

    fn ask_with(request: serde_json::Value, person: &Account, backlight: &Path, runner: &mut FakeRunner) -> Value {
        let line = format!("{request}\n");
        answer(SHELL_UID, SHELL_UID, &mut line.as_bytes(), person, backlight, runner)
    }

    #[test]
    fn with_no_hardware_each_quick_control_replies_with_this_json() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let alex = person(home.path());
        let mut runner = FakeRunner::new();
        assert_eq!(
            ask_with(json!({"op": "quick_status"}), &alex, backlight.path(), &mut runner),
            json!({
                "ok": true,
                "audio": {"available": false},
                "wifi": {"available": false},
                "bluetooth": {"available": false},
                "brightness": {"available": false},
            })
        );
        for (request, error) in [
            (json!({"op": "set_volume", "percent": 40}), "Could not set volume"),
            (json!({"op": "step_volume", "delta": 5}), "Could not adjust volume"),
            (json!({"op": "toggle_mute"}), "Could not toggle mute"),
            (json!({"op": "toggle_mic_mute"}), "Could not toggle microphone mute"),
            (
                json!({"op": "set_brightness", "percent": 40}),
                "No backlight device available",
            ),
            (
                json!({"op": "step_brightness", "delta": 5}),
                "No backlight device available",
            ),
            (
                json!({"op": "set_wifi_power", "powered": true}),
                "No Wi-Fi adapter detected",
            ),
            (
                json!({"op": "set_bluetooth_power", "powered": true}),
                "No Bluetooth adapter detected",
            ),
        ] {
            assert_eq!(
                ask_with(request.clone(), &alex, backlight.path(), &mut runner),
                json!({"ok": false, "error": error}),
                "{request}"
            );
        }
        assert!(runner.powered.is_empty() && runner.launched.is_empty());
    }

    #[test]
    fn with_part_of_the_hardware_each_quick_control_replies_with_this_json() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let panel = backlight.path().join("amdgpu_bl0");
        std::fs::create_dir_all(&panel).unwrap();
        std::fs::write(panel.join("max_brightness"), "200\n").unwrap();
        std::fs::write(panel.join("brightness"), "100\n").unwrap();
        let alex = person(home.path());
        let iwd = "object path \"/net/connman/iwd/0/3\"\nstring \"net.connman.iwd.Device\"\nstring \"Powered\"\nboolean true\n\
                   object path \"/net/connman/iwd/0/3/net1\"\nstring \"net.connman.iwd.Network\"\nstring \"Connected\"\nboolean false\nstring \"Name\"\nvariant string \"StudioWifi\"\n";
        let bluez =
            "object path \"/org/bluez/hci0\"\nstring \"org.bluez.Adapter1\"\nstring \"Powered\"\nboolean false\n";
        let mut runner = FakeRunner::with_handler(move |command| {
            let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
            match (command.program.as_str(), args.as_slice()) {
                ("/usr/bin/wpctl", ["get-volume", "@DEFAULT_AUDIO_SINK@"]) => ok_out("Volume: 0.40 [MUTED]\n"),
                ("/usr/bin/wpctl", ["set-volume" | "set-mute", ..]) => ok_out(""),
                ("/usr/bin/wpctl", _) => fail_out("no such node"),
                ("/usr/bin/dbus-send", args) if args.contains(&"org.freedesktop.DBus.Properties.Set") => ok_out(""),
                ("/usr/bin/dbus-send", args) if args.contains(&"--dest=net.connman.iwd") => ok_out(iwd),
                ("/usr/bin/dbus-send", args) if args.contains(&"--dest=org.bluez") => ok_out(bluez),
                _ => fail_out("unexpected program"),
            }
        });
        let audio = json!({
            "available": true,
            "volume": 40,
            "muted": true,
            "sink_name": "Audio Output",
            "mic_available": false,
            "mic_muted": false,
        });
        let wifi = json!({
            "available": true,
            "powered": true,
            "ssid": null,
            "device_path": "/net/connman/iwd/0/3",
        });
        let bluetooth = json!({
            "available": true,
            "powered": false,
            "adapter_path": "/org/bluez/hci0",
        });
        let status = ask_with(json!({"op": "quick_status"}), &alex, backlight.path(), &mut runner);
        assert_eq!(
            status,
            json!({
                "ok": true,
                "audio": audio,
                "wifi": wifi,
                "bluetooth": bluetooth,
                "brightness": {"available": true, "percent": 50, "device": "amdgpu_bl0"},
            })
        );
        assert!(status["wifi"].as_object().unwrap().contains_key("ssid"));
        for (request, reply) in [
            (
                json!({"op": "set_volume", "percent": 40}),
                json!({"ok": true, "audio": audio}),
            ),
            (
                json!({"op": "step_volume", "delta": -5}),
                json!({"ok": true, "audio": audio}),
            ),
            (json!({"op": "toggle_mute"}), json!({"ok": true, "audio": audio})),
            (json!({"op": "toggle_mic_mute"}), json!({"ok": true, "audio": audio})),
            (
                json!({"op": "set_brightness", "percent": 80}),
                json!({"ok": true, "brightness": {"available": true, "percent": 80, "device": "amdgpu_bl0"}}),
            ),
            (
                json!({"op": "step_brightness", "delta": -15}),
                json!({"ok": true, "brightness": {"available": true, "percent": 65, "device": "amdgpu_bl0"}}),
            ),
            (
                json!({"op": "set_wifi_power", "powered": false}),
                json!({"ok": true, "wifi": wifi}),
            ),
            (
                json!({"op": "set_bluetooth_power", "powered": true}),
                json!({"ok": true, "bluetooth": bluetooth}),
            ),
        ] {
            assert_eq!(
                ask_with(request.clone(), &alex, backlight.path(), &mut runner),
                reply,
                "{request}"
            );
        }
        assert!(
            runner
                .outputs_ran
                .iter()
                .any(|command| command.args == ["set-volume", "@DEFAULT_AUDIO_SINK@", "0.35"])
        );
    }

    #[test]
    fn the_theme_catalog_and_each_theme_request_reply_with_this_json() {
        let home = Home::new();
        let images = TempDir::new().unwrap();
        let alex = person(home.path());
        let backlight = TempDir::new().unwrap();
        let mut runner = FakeRunner::new();
        let store = crowbar_theme::ThemeStore::new(home.folder(), PathBuf::from("/usr/share/crowbaros/themes"));
        let backgrounds: Vec<PathBuf> = ["first.png", "second.png"]
            .into_iter()
            .map(|name| {
                let path = images.path().join(name);
                image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 100, 200, 255]))
                    .save(&path)
                    .unwrap();
                path
            })
            .collect();
        let colors = crowbar_theme::builtin::nord().colors;
        let dark = crowbar_theme::Appearance::Dark;
        store
            .save_custom_theme("Fixture", colors.clone(), dark, &backgrounds)
            .unwrap();
        store.save_custom_theme("Plain", colors, dark, &[]).unwrap();

        for (request, reply) in [
            (
                json!({"op": "apply_theme", "id": "fixture"}),
                json!({"ok": true, "theme_id": "fixture", "revision":1}),
            ),
            (
                json!({"op": "cycle_background"}),
                json!({"ok": true, "theme_id":"fixture", "revision":2}),
            ),
            (
                json!({"op": "apply_theme", "id": "fixture", "background": "first.png"}),
                json!({"ok": true, "theme_id":"fixture", "revision":3}),
            ),
            (
                json!({"op": "apply_theme", "id": "fixture", "background": "third.png"}),
                json!({"ok": false, "error": "This background does not belong to the theme."}),
            ),
            (
                json!({"op": "apply_theme", "id": "missing"}),
                json!({"ok": false, "error": "Theme not found."}),
            ),
            (
                json!({"op": "apply_theme", "id": "../escape"}),
                json!({
                    "ok": false,
                    "error": "Invalid theme ID.",
                }),
            ),
            (
                json!({"op": "apply_theme", "id": "fixture", "background": "../escape.png"}),
                json!({
                    "ok": false,
                    "error": "Invalid background filename.",
                }),
            ),
        ] {
            assert_eq!(
                ask_with(request.clone(), &alex, backlight.path(), &mut runner),
                reply,
                "{request}"
            );
        }

        let catalog = ask_with(json!({"op": "appearance"}), &alex, backlight.path(), &mut runner);
        let mut active = store.load_active();
        assert!(active.background_path.is_some());
        active.background_path = None;
        let themes = store.list_themes();
        assert_eq!(themes.len(), crowbar_theme::BUILTIN_THEME_IDS.len() + 2);
        let saved = store.display_appearance().unwrap();
        assert_eq!(
            catalog,
            json!({
                "ok": true, "revision": saved.revision(), "preferences": saved.preferences(),
                "active": active, "active_in_catalog": true, "themes": themes, "wallpaper": saved.wallpaper_info()
            })
        );
        assert_eq!(
            catalog["active"],
            json!({
                "schema_version": 1,
                "theme_id": "fixture",
                "theme_name": "Fixture",
                "appearance": "dark",
                "contrast": "standard",
                "builtin_wallpaper": "signal-feather",
                "background": "first.png",
                "background_revision": saved.wallpaper_info().unwrap().revision,
                "background_path": null,
                "colors": catalog["active"]["colors"],
                "generation": catalog["active"]["generation"],
            })
        );
        let fixture = catalog["themes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|theme| theme["id"] == "fixture")
            .unwrap();
        assert_eq!(
            *fixture,
            json!({
                "schema_version": 1,
                "id": "fixture",
                "name": "Fixture",
                "author": "Custom",
                "appearance": "dark",
                "colors": catalog["active"]["colors"],
                "backgrounds": ["first.png", "second.png"],
            })
        );
        assert_eq!(catalog["active"]["colors"].as_object().unwrap().len(), 13);

        assert_eq!(
            ask_with(
                json!({"op": "apply_theme", "id": "plain"}),
                &alex,
                backlight.path(),
                &mut runner
            ),
            json!({"ok": true, "theme_id":"plain", "revision":4})
        );
        assert_eq!(
            ask_with(json!({"op": "cycle_background"}), &alex, backlight.path(), &mut runner),
            json!({"ok": false, "error": "This theme has no backgrounds."})
        );
        let plain = ask_with(json!({"op": "appearance"}), &alex, backlight.path(), &mut runner);
        assert_eq!(plain["active"]["background"], Value::Null);
        assert_eq!(plain["active"]["background_path"], Value::Null);
        assert_eq!(plain["active"].as_object().unwrap().len(), 10);

        assert_eq!(
            ask_with(
                json!({"op": "set_text_size", "px": 18}),
                &alex,
                backlight.path(),
                &mut runner
            ),
            json!({"ok": true, "theme_id":"plain", "revision":5})
        );
        let larger = ask_with(json!({"op": "appearance"}), &alex, backlight.path(), &mut runner);
        assert_eq!(larger["preferences"]["text_size"], 18);
        assert_eq!(larger["active"]["text_size"], 18);
        assert_eq!(larger["active"]["theme_id"], "plain");
        assert_eq!(
            ask_with(
                json!({"op": "set_text_size", "px": 17}),
                &alex,
                backlight.path(),
                &mut runner
            ),
            json!({"ok": false, "error": "Text size must be 11, 12, 13, 14, 15, 16, 18 or 20."})
        );
        assert_eq!(
            ask_with(
                json!({"op": "set_text_size", "px": 13}),
                &alex,
                backlight.path(),
                &mut runner
            ),
            json!({"ok": true, "theme_id":"plain", "revision":6})
        );
        assert_eq!(store.display_appearance().unwrap().revision(), 6);

        home.save_theme(builtin::high_contrast_dark());
        let high = ask_with(json!({"op": "appearance"}), &alex, backlight.path(), &mut runner);
        assert_eq!(high["active"]["contrast"], "high");
        assert_eq!(high["active"]["colors"]["canvas"], "#000000");
        assert_eq!(high["themes"], catalog["themes"]);
        assert!(runner.launched.is_empty() && runner.outputs_ran.is_empty());
    }

    #[test]
    fn saved_wallpapers_require_the_exact_revision_and_screenshots_return_json() {
        let home = Home::new();
        let alex = person(home.path());
        let backlight = TempDir::new().unwrap();
        let mut runner = FakeRunner::new();
        let revision = "ab".repeat(16);
        assert_eq!(
            saved_picture(&alex, &revision).unwrap_err(),
            "No custom wallpaper is saved"
        );
        let bytes = home.save_wallpaper([0xab; 16]);
        assert_eq!(saved_picture(&alex, &revision).unwrap(), bytes);
        for (revision, error) in [
            ("cd".repeat(16), "Wallpaper changed; read its revision again"),
            (
                "AB".repeat(16),
                "Wallpaper revision must be 32 lowercase hexadecimal characters",
            ),
        ] {
            assert_eq!(saved_picture(&alex, &revision).unwrap_err(), error);
        }

        assert_eq!(
            ask_with(
                json!({"op": "open_screenshot", "name": "screenshot-20261204-132244.png"}),
                &alex,
                backlight.path(),
                &mut runner
            ),
            json!({"ok": true})
        );
        assert_eq!(runner.launched.len(), 1);
        assert_eq!(runner.launched[0].program, "/usr/bin/gio");
        assert_eq!(
            runner.launched[0].args,
            [
                "open",
                home.path()
                    .join("Pictures/Screenshots/screenshot-20261204-132244.png")
                    .to_str()
                    .unwrap()
            ]
        );
        assert_eq!(
            ask_with(
                json!({"op": "open_screenshot", "name": "../notes.png"}),
                &alex,
                backlight.path(),
                &mut runner
            ),
            json!({"ok": false, "error": "Invalid screenshot name"})
        );
        assert_eq!(runner.launched.len(), 1);
    }

    #[test]
    fn a_dock_or_a_drawer_place_the_launcher_refuses_gets_these_replies() {
        let home = Home::new();
        let alex = person(home.path());
        let backlight = TempDir::new().unwrap();
        let mut runner = FakeRunner::new();
        let too_many: Vec<String> = (0..=crowbar_protocol::launcher::MAX_DOCK_PINS)
            .map(|n| format!("a{n}.desktop"))
            .collect();
        for (request, error) in [
            (
                json!({"op": "save_dock_pins", "pins": too_many}),
                "The dock keeps at most 32 apps",
            ),
            (
                json!({"op": "save_dock_pins", "pins": ["../../.bashrc"]}),
                "Each pin is a launcher entry's ID",
            ),
            (
                json!({"op": "save_dock_pins", "pins": ["foot.desktop", "foot.desktop"]}),
                "An app is pinned once",
            ),
            (
                json!({"op": "save_drawer_place", "fraction": 40.0, "popped": true}),
                "The width must be a part of the display's from 0.05 to 1",
            ),
        ] {
            assert_eq!(
                ask_with(request.clone(), &alex, backlight.path(), &mut runner),
                json!({"ok": false, "error": error}),
                "{request}"
            );
        }
        assert!(!home.folder().join("dock.json").exists());
        assert!(!home.folder().join("drawer.json").exists());
    }

    #[test]
    fn shell_server_refuses_concurrent_pick_files_and_inspects_attachments() {
        use std::os::unix::net::UnixStream;

        let dir = TempDir::new().unwrap();
        let socket_path = dir.path().join("launch.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let backlight = TempDir::new().unwrap();
        let person = person(dir.path());
        let shell_uid = sys::uid();
        let mut runner = FakeRunner::new();
        let server = ShellServer {
            shell_uid,
            person: person.clone(),
            backlight_root: backlight.path().to_path_buf(),
            picker_busy: AtomicBool::new(true),
            appearance_watch: InFlight::new(1),
            spelling_watch: InFlight::new(1),
            time_format_watch: InFlight::new(1),
            entries_watch: InFlight::new(1),
            updates_watch: InFlight::new(1),
            writes: Arc::new(WriteLocks::default()),
            in_flight: InFlight::new(MAX_IN_FLIGHT),
        };

        let client_path = socket_path.clone();
        let client = std::thread::spawn(move || {
            let mut stream = UnixStream::connect(&client_path).unwrap();
            stream
                .write_all(b"{\"op\":\"pick_files\",\"multiple\":true}\n")
                .unwrap();
            let mut out = String::new();
            stream.read_to_string(&mut out).unwrap();
            serde_json::from_str::<Value>(&out).unwrap()
        });
        let (connection, _) = listener.accept().unwrap();
        server.serve_shell_connection(connection, Path::new("/nonexistent/crowbar-launcher"), &mut runner);
        let reply = client.join().unwrap();
        assert_eq!(reply, json!({"ok": false, "error": "A file picker is already open"}));

        let guard = PickerBusyGuard(&server.picker_busy);
        drop(guard);
        assert!(!server.picker_busy.load(Ordering::Acquire));

        let doc = dir.path().join("notes.txt");
        std::fs::write(&doc, b"hello").unwrap();
        let inspected = ask_with(
            json!({"op": "inspect_attachment", "path": doc.to_str().unwrap()}),
            &person,
            backlight.path(),
            &mut runner,
        );
        assert_eq!(inspected["ok"], true);
        assert_eq!(inspected["kind"], "document");
        assert_eq!(inspected["size"], 5);
        assert!(inspected.get("data_base64").is_none());
    }

    #[test]
    fn shell_server_asks_for_files_from_a_new_process_of_the_picker() {
        let dir = TempDir::new().unwrap();
        let socket_path = dir.path().join("launch.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let backlight = TempDir::new().unwrap();
        let person = person(dir.path());
        let picker = dir.path().join("picker");
        std::fs::write(
            &picker,
            r#"#!/bin/sh
case "$1 $3 $4" in
    "pick-files multiple ") echo '["/home/alex/a.png"]' ;;
    "pick-files multiple --reference") echo '["/home/alex/b.txt"]' ;;
    *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&picker, std::fs::Permissions::from_mode(0o755)).unwrap();
        let server = ShellServer {
            shell_uid: sys::uid(),
            person: person.clone(),
            backlight_root: backlight.path().to_path_buf(),
            picker_busy: AtomicBool::new(false),
            appearance_watch: InFlight::new(1),
            spelling_watch: InFlight::new(1),
            time_format_watch: InFlight::new(1),
            entries_watch: InFlight::new(1),
            updates_watch: InFlight::new(1),
            writes: Arc::new(WriteLocks::default()),
            in_flight: InFlight::new(MAX_IN_FLIGHT),
        };

        for (request, path) in [
            (json!({"op":"pick_files","multiple":true}), "/home/alex/a.png"),
            (
                json!({"op":"pick_files","multiple":true,"reference":true}),
                "/home/alex/b.txt",
            ),
        ] {
            let client_path = socket_path.clone();
            let client = std::thread::spawn(move || exchange_json(&client_path, &request));
            let (connection, _) = listener.accept().unwrap();
            server.serve_shell_connection(connection, &picker, &mut FakeRunner::new());
            let reply = client.join().unwrap();
            assert_eq!(reply["ok"], true, "{reply}");
            assert_eq!(reply["paths"], json!([path]));
        }
    }

    fn wait_until(mut ready: impl FnMut() -> bool, timeout: Duration) {
        let deadline = std::time::Instant::now() + timeout.max(Duration::from_secs(20));
        while !ready() {
            assert!(std::time::Instant::now() < deadline, "timed out waiting for condition");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn exchange_json(socket: &Path, request: &Value) -> Value {
        let mut stream = UnixStream::connect(socket).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(20))).unwrap();
        let line = format!("{request}\n");
        let _ = stream.write_all(line.as_bytes());
        let out = line::read_bounded_line(&stream, crowbar_protocol::launcher::MAX_REPLY_BYTES).unwrap();
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid reply {out:?}: {e}"))
    }

    fn accept_shell_connections<R, F>(
        server: Arc<ShellServer>,
        listener: UnixListener,
        count: usize,
        make_runner: F,
    ) -> std::thread::JoinHandle<()>
    where
        R: CommandRunner + 'static,
        F: Fn() -> R + Send + Sync + 'static,
    {
        let make_runner = Arc::new(make_runner);
        std::thread::spawn(move || {
            let mut workers = Vec::with_capacity(count);
            for _ in 0..count {
                let (connection, _) = listener.accept().unwrap();
                let worker_server = Arc::clone(&server);
                let make_runner = Arc::clone(&make_runner);
                if let Some(handle) = spawn_bounded(&server.in_flight, connection, "shell-request", move |conn| {
                    let mut runner = make_runner();
                    worker_server.serve_shell_connection(conn, Path::new("/nonexistent/crowbar-launcher"), &mut runner);
                }) {
                    workers.push(handle);
                }
            }
            for worker in workers {
                worker.join().unwrap();
            }
        })
    }

    pub(super) fn accept_person_connections<R, F>(
        server: Arc<PersonServer>,
        listener: UnixListener,
        count: usize,
        make_runner: F,
    ) -> std::thread::JoinHandle<()>
    where
        R: CommandRunner + 'static,
        F: Fn() -> R + Send + Sync + 'static,
    {
        let make_runner = Arc::new(make_runner);
        std::thread::spawn(move || {
            let mut workers = Vec::with_capacity(count);
            for _ in 0..count {
                let (connection, _) = listener.accept().unwrap();
                let worker_server = Arc::clone(&server);
                let make_runner = Arc::clone(&make_runner);
                if let Some(handle) = spawn_bounded(&server.in_flight, connection, "person-request", move |conn| {
                    let mut runner = make_runner();
                    worker_server.serve_person_connection(conn, &mut runner);
                }) {
                    workers.push(handle);
                }
            }
            for worker in workers {
                worker.join().unwrap();
            }
        })
    }

    fn test_shell_server(home: &Home, backlight: &TempDir, limit: usize) -> Arc<ShellServer> {
        Arc::new(ShellServer {
            shell_uid: sys::uid(),
            person: person(home.path()),
            backlight_root: backlight.path().to_path_buf(),
            picker_busy: AtomicBool::new(false),
            appearance_watch: InFlight::new(1),
            spelling_watch: InFlight::new(1),
            time_format_watch: InFlight::new(1),
            entries_watch: InFlight::new(1),
            updates_watch: InFlight::new(1),
            writes: Arc::new(WriteLocks::default()),
            in_flight: InFlight::new(limit),
        })
    }

    #[test]
    fn the_shell_hears_the_time_format_at_once_after_each_change_and_after_a_damaged_file() {
        use crowbar_actions::time_format::{self, TimeFormat, TimeFormatChoice, TimeFormatPaths};
        use crowbar_protocol::launcher::MAX_TIME_FORMAT_REPLY_BYTES;
        let home = Home::new();
        std::fs::remove_dir(home.folder()).unwrap();
        let paths = TimeFormatPaths::in_dir(home.folder());
        let backlight = TempDir::new().unwrap();
        let socket = backlight.path().join("shell.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = test_shell_server(&home, &backlight, 1);
        let accept = accept_shell_connections(Arc::clone(&server), listener, 3, FakeRunner::new);
        let connect = || {
            wait_until(
                || server.in_flight.active.load(Ordering::Acquire) == 0,
                Duration::from_secs(2),
            );
            let mut stream = UnixStream::connect(&socket).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            line::write_json_line(&mut stream, &Request::WatchTimeFormat {}).unwrap();
            io::BufReader::new(stream)
        };
        let next = |reader: &mut io::BufReader<UnixStream>| {
            let line = line::read_buffered_bounded_bytes(reader, MAX_TIME_FORMAT_REPLY_BYTES, false).unwrap();
            serde_json::from_slice::<Value>(&line).unwrap()
        };
        let said = |format: TimeFormat| json!({"ok":true,"format":format.name()});
        let set = |format| time_format::set(&paths, &TimeFormatChoice { format }).unwrap();
        let mut events = connect();
        assert_eq!(next(&mut events), said(TimeFormat::TwelveHour));
        assert!(!home.folder().exists());
        for format in [
            TimeFormat::TwentyFourHour,
            TimeFormat::TwelveHour,
            TimeFormat::TwentyFourHour,
        ] {
            set(format);
            assert_eq!(next(&mut events), said(format));
        }
        let file = home.folder().join("time-format.json");
        let saved = std::fs::read(&file).unwrap();
        crowbar_fs::write_private_atomic(&file, b"broken").unwrap();
        assert_eq!(next(&mut events)["ok"], false);
        crowbar_fs::write_private_atomic(&file, &saved).unwrap();
        assert_eq!(next(&mut events), said(TimeFormat::TwentyFourHour));
        assert_eq!(next(&mut connect())["ok"], false);
        drop(events);
        wait_until(
            || server.time_format_watch.active.load(Ordering::Acquire) == 0,
            Duration::from_secs(2),
        );
        assert_eq!(next(&mut connect()), said(TimeFormat::TwentyFourHour));
        accept.join().unwrap();
    }

    #[test]
    fn the_shell_hears_how_many_updates_are_ready_and_nothing_of_what_they_are() {
        use crowbar_protocol::launcher::MAX_UPDATES_REPLY_BYTES;
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let socket = backlight.path().join("shell.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = test_shell_server(&home, &backlight, 1);
        let accept = accept_shell_connections(Arc::clone(&server), listener, 3, FakeRunner::new);
        let connect = || {
            wait_until(
                || {
                    server.in_flight.active.load(Ordering::Acquire) == 0
                        && server.updates_watch.active.load(Ordering::Acquire) == 0
                },
                Duration::from_secs(20),
            );
            let mut stream = UnixStream::connect(&socket).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            line::write_json_line(&mut stream, &Request::WatchUpdates {}).unwrap();
            io::BufReader::new(stream)
        };
        let next = |reader: &mut io::BufReader<UnixStream>| {
            let line = line::read_buffered_bounded_bytes(reader, MAX_UPDATES_REPLY_BYTES, false).unwrap();
            serde_json::from_slice::<Value>(&line).unwrap()
        };
        let said = |ready: u32| json!({"ok":true,"ready":ready});
        let folder = home.path().join(".local/state/crowbaros/software");
        let file = folder.join("ready.json");
        let keep = |ready: &Value| crowbar_fs::write_private_atomic(&file, ready.to_string().as_bytes()).unwrap();
        let package = json!({"name":"mesa","action":"update","from":"1_1","to":"2_1","download":1,"size":1});
        let app = json!({"name":"zoom","label":"Zoom","status":"available","release":"v2"});
        let kept = |packages: Value, apps: Value| json!({"checked_at":1,"complete_at":1,"settled_at":0,"packages":packages,"apps":apps});

        let mut events = connect();
        assert_eq!(next(&mut events), said(0));
        assert!(!folder.exists());
        std::fs::create_dir_all(&folder).unwrap();
        keep(&kept(json!([package]), json!([])));
        assert_eq!(next(&mut events), said(1));
        keep(&kept(json!([]), json!([app])));
        keep(&kept(json!([package, package]), json!([app])));
        assert_eq!(next(&mut events), said(3));
        keep(&json!("broken"));
        assert_eq!(next(&mut events), said(0));
        keep(&kept(json!([]), json!([app])));
        assert_eq!(next(&mut events), said(1));
        drop(events);
        assert_eq!(next(&mut connect()), said(1));

        let aside = home.path().join("aside");
        crate::sys::tests::mkfifo(&aside);
        std::fs::rename(&aside, &file).unwrap();
        let mut events = connect();
        assert_eq!(next(&mut events), said(0));
        let one_app = kept(json!([]), json!([app]));
        keep(&one_app);
        assert_eq!(next(&mut events), said(1));
        std::fs::write(&aside, format!("{one_app}{}", " ".repeat(9 << 20))).unwrap();
        std::fs::rename(&aside, &file).unwrap();
        assert_eq!(next(&mut events), said(0));
        keep(&one_app);
        assert_eq!(next(&mut events), said(1));
        drop(events);
        accept.join().unwrap();
    }

    #[test]
    fn the_shell_hears_of_each_entry_installed_or_removed_and_reads_it_then() {
        use crowbar_protocol::launcher::{MAX_ENTRIES_CHANGED_BYTES, MAX_ENTRIES_REPLY_BYTES};
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let socket = backlight.path().join("shell.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = test_shell_server(&home, &backlight, 1);
        let accept = accept_shell_connections(Arc::clone(&server), listener, 5, FakeRunner::new);
        let idle = || {
            wait_until(
                || server.in_flight.active.load(Ordering::Acquire) == 0,
                Duration::from_secs(2),
            );
        };
        let ask = |request: &Request| {
            idle();
            let mut stream = UnixStream::connect(&socket).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            line::write_json_line(&mut stream, request).unwrap();
            io::BufReader::new(stream)
        };
        let read = |reader: &mut io::BufReader<UnixStream>, limit| {
            let line = line::read_buffered_bounded_bytes(reader, limit, false).unwrap();
            serde_json::from_slice::<Value>(&line).unwrap()
        };
        let watch = || ask(&Request::WatchLauncherEntries {});
        let next = |events: &mut _| read(events, MAX_ENTRIES_CHANGED_BYTES);
        let listed = || {
            let reply = read(&mut ask(&Request::LauncherEntries {}), MAX_ENTRIES_REPLY_BYTES);
            let entries = reply["entries"].as_array().unwrap();
            entries.iter().any(|entry| entry["id"] == "mine.desktop")
        };
        let folder = home.path().join(".local/share/applications");
        std::fs::create_dir_all(&folder).unwrap();
        let (written, entry) = (home.path().join("written"), folder.join("mine.desktop"));
        std::fs::write(&written, "[Desktop Entry]\nType=Application\nName=Mine\nExec=mine\n").unwrap();
        let mut events = watch();
        assert_eq!(next(&mut events), json!({"ok":true}));
        std::fs::rename(&written, &entry).unwrap();
        assert_eq!(next(&mut events), json!({"ok":true}));
        assert!(listed());
        assert_eq!(next(&mut watch())["ok"], false);
        std::fs::remove_file(&entry).unwrap();
        assert_eq!(next(&mut events), json!({"ok":true}));
        assert!(!listed());
        drop(events);
        wait_until(
            || server.entries_watch.active.load(Ordering::Acquire) == 0,
            Duration::from_secs(2),
        );
        assert_eq!(next(&mut watch()), json!({"ok":true}));
        accept.join().unwrap();
    }

    #[test]
    fn spelling_watch_sees_edits_from_both_accounts_and_the_current_state_on_reconnect() {
        use crowbar_actions::spelling::{self, SpellingPaths, SpellingSetArgs, SpellingWordArgs};
        use crowbar_protocol::launcher::MAX_SPELLING_REPLY_BYTES;
        let home = Home::new();
        std::fs::remove_dir(home.folder()).unwrap();
        let paths = SpellingPaths::in_dir(home.folder());
        let backlight = TempDir::new().unwrap();
        let socket = backlight.path().join("shell.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = test_shell_server(&home, &backlight, 1);
        let accept = accept_shell_connections(Arc::clone(&server), listener, 6, FakeRunner::new);
        let idle = || {
            wait_until(
                || server.in_flight.active.load(Ordering::Acquire) == 0,
                Duration::from_secs(2),
            );
        };
        let connect = || {
            idle();
            let mut stream = UnixStream::connect(&socket).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            line::write_json_line(&mut stream, &Request::WatchSpelling {}).unwrap();
            io::BufReader::new(stream)
        };
        let next = |reader: &mut io::BufReader<UnixStream>| {
            let line = line::read_buffered_bounded_bytes(reader, MAX_SPELLING_REPLY_BYTES, false).unwrap();
            serde_json::from_slice::<Value>(&line).unwrap()
        };
        let mut events = connect();
        let empty = json!({"ok":true, "enabled":true,"words":[]});
        let learned = json!({"ok":true, "enabled":true,"words":["Northwind"]});
        assert_eq!(next(&mut events), empty);
        assert!(!home.folder().exists());
        let change = |edit: Value| {
            idle();
            exchange_json(&socket, &json!({"op":"change_spelling","edit":edit}))
        };
        assert_eq!(change(json!({"add":"Northwind"})), json!({"ok":true}));
        assert_eq!(next(&mut events), learned);
        assert_eq!(spelling::snapshot(&paths).unwrap().words, ["Northwind"]);
        let bad = change(json!({"add":"Privateword invalid"}));
        assert_eq!(bad["ok"], false);
        assert!(!bad.to_string().contains("Privateword"));
        spelling::set(&paths, &SpellingSetArgs { enabled: false }).unwrap();
        assert_eq!(next(&mut events), json!({"ok":true,"enabled":false,"words":[]}));
        spelling::set(&paths, &SpellingSetArgs { enabled: true }).unwrap();
        assert_eq!(next(&mut events), learned);
        assert_eq!(change(json!({"remove":"NORTHWIND"})), json!({"ok":true}));
        assert_eq!(next(&mut events), empty);
        drop(events);
        wait_until(
            || server.spelling_watch.active.load(Ordering::Acquire) == 0,
            Duration::from_secs(2),
        );
        spelling::add(
            &paths,
            &SpellingWordArgs {
                word: "Northwind".into(),
            },
        )
        .unwrap();
        let mut events = connect();
        assert_eq!(next(&mut events), learned);
        idle();
        assert_eq!(exchange_json(&socket, &json!({"op":"watch_spelling"}))["ok"], false);
        drop(events);
        accept.join().unwrap();
        wait_until(
            || server.spelling_watch.active.load(Ordering::Acquire) == 0,
            Duration::from_secs(2),
        );
    }

    #[test]
    fn appearance_watch_is_armed_before_the_first_save_and_leaves_the_only_request_slot_free() {
        use crowbar_protocol::launcher::{MAX_APPEARANCE_EVENT_BYTES, TrialLock};

        let home = Home::new();
        std::fs::remove_dir(home.folder()).unwrap();
        let backlight = TempDir::new().unwrap();
        let socket = backlight.path().join("shell.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = test_shell_server(&home, &backlight, 1);
        let accept = accept_shell_connections(Arc::clone(&server), listener, 3, FakeRunner::new);
        let mut stream = UnixStream::connect(&socket).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        line::write_json_line(&mut stream, &json!({"op": "watch_appearance"})).unwrap();
        let mut events = io::BufReader::new(stream);
        let mut sequence = 0;
        let mut expect_revision = |events: &mut io::BufReader<UnixStream>, expected: u64| {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                let line = line::read_buffered_bounded_bytes(events, MAX_APPEARANCE_EVENT_BYTES, false).unwrap();
                let mut notice = serde_json::from_slice::<Value>(&line).unwrap();
                assert!(notice.as_object_mut().unwrap().remove("fonts").unwrap().is_u64());
                sequence += 1;
                let at =
                    |revision: u64| json!({"ok": true, "sequence": sequence, "revision": revision, "icon_packs": 0});
                if expected > 0 && notice == at(expected - 1) {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "still waiting for revision {expected}"
                    );
                    continue;
                }
                assert_eq!(notice, at(expected));
                break;
            }
        };
        expect_revision(&mut events, 0);
        line::write_json_line(events.get_mut(), &TrialLock { locked: false }).unwrap();
        assert!(!io::BufRead::fill_buf(&mut events).unwrap().is_empty());
        assert!(!home.folder().exists());
        home.save_theme(builtin::nullkeel_light());
        expect_revision(&mut events, 1);
        let idle = || server.in_flight.active.load(Ordering::Acquire) == 0;
        wait_until(idle, Duration::from_secs(2));
        let snapshot = exchange_json(&socket, &json!({"op": "appearance"}));
        assert_eq!(snapshot["revision"], 1);
        assert_eq!(snapshot["active"]["theme_id"], "nullkeel-light");
        wait_until(idle, Duration::from_secs(2));
        assert_eq!(exchange_json(&socket, &json!({"op": "watch_appearance"}))["ok"], false);
        accept.join().unwrap();
        home.save_wallpaper([0x73; 16]);
        expect_revision(&mut events, 2);
        let mut gsettings = FakeRunner::with_handler(|_| ok_out(""));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !server.writes.gtk_text.give(&server.person, &mut gsettings) {
            assert!(std::time::Instant::now() < deadline, "the watch noted no text size");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(gsettings.outputs_ran.is_empty(), "what nobody chose is not given");
        drop(events);
        wait_until(
            || server.appearance_watch.active.load(Ordering::Acquire) == 0,
            Duration::from_secs(2),
        );
    }

    #[test]
    fn a_stalled_shell_connection_does_not_block_a_concurrent_request() {
        let home = Home::new();
        let saved = home.save_theme(builtin::nullkeel_dark());
        let backlight = TempDir::new().unwrap();
        let sock_dir = TempDir::new().unwrap();
        let socket_path = sock_dir.path().join("shell.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = test_shell_server(&home, &backlight, MAX_IN_FLIGHT);
        let accept = accept_shell_connections(Arc::clone(&server), listener, 2, FakeRunner::new);

        let stalled = UnixStream::connect(&socket_path).unwrap();
        wait_until(
            || server.in_flight.active.load(Ordering::Acquire) == 1,
            Duration::from_secs(2),
        );

        let reply = exchange_json(&socket_path, &json!({"op": "appearance"}));
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["active"]["theme_id"], json!(saved));
        stalled.set_nonblocking(true).unwrap();
        assert_eq!(
            io::Read::read(&mut &stalled, &mut [0]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        wait_until(
            || server.in_flight.active.load(Ordering::Acquire) == 1,
            Duration::from_secs(2),
        );

        drop(stalled);
        accept.join().unwrap();
        assert_eq!(server.in_flight.active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn appearance_is_answered_while_quick_status_is_running() {
        use std::sync::mpsc;

        struct BlockingStatusRunner {
            entered: Arc<Mutex<Option<mpsc::Sender<()>>>>,
            release: Arc<Mutex<Option<mpsc::Receiver<()>>>>,
        }

        impl CommandRunner for BlockingStatusRunner {
            fn launch_with_output(&mut self, _command: &mut Command, _output: app::LaunchOutput) -> Result<(), String> {
                Ok(())
            }

            fn output(&mut self, _command: &mut Command) -> Result<CommandOutput, String> {
                if let Some(tx) = self.entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = self.release.lock().unwrap().take() {
                    let _ = rx.recv_timeout(Duration::from_secs(30));
                }
                Ok(CommandOutput {
                    success: false,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            }

            fn power(&mut self, _act: PowerAct) -> Result<(), String> {
                Ok(())
            }
        }

        let home = Home::new();
        let saved = home.save_theme(builtin::nullkeel_light());
        let backlight = TempDir::new().unwrap();
        let sock_dir = TempDir::new().unwrap();
        let socket_path = sock_dir.path().join("shell.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = test_shell_server(&home, &backlight, MAX_IN_FLIGHT);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let entered = Arc::new(Mutex::new(Some(entered_tx)));
        let release = Arc::new(Mutex::new(Some(release_rx)));
        let accept = accept_shell_connections(Arc::clone(&server), listener, 2, move || BlockingStatusRunner {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
        });

        let quick_sock = socket_path.clone();
        let quick = std::thread::spawn(move || exchange_json(&quick_sock, &json!({"op": "quick_status"})));
        entered_rx.recv_timeout(Duration::from_secs(20)).unwrap();

        let appearance = exchange_json(&socket_path, &json!({"op": "appearance"}));
        assert_eq!(appearance["ok"], true);
        assert_eq!(appearance["active"]["theme_id"], json!(saved));

        release_tx.send(()).unwrap();
        let quick_reply = quick.join().unwrap();
        assert_eq!(quick_reply["ok"], true);
        accept.join().unwrap();
    }

    #[test]
    fn a_stalled_person_connection_does_not_block_a_concurrent_person_request() {
        let home = Home::new();
        let sock_dir = TempDir::new().unwrap();
        let socket_path = sock_dir.path().join("person.sock");
        let listener = listen_person(&socket_path).unwrap();
        let server = Arc::new(PersonServer {
            person: person(home.path()),
            writes: Arc::new(WriteLocks::default()),
            in_flight: InFlight::new(MAX_IN_FLIGHT),
        });
        let accept = accept_person_connections(Arc::clone(&server), listener, 2, FakeRunner::new);

        let stalled = UnixStream::connect(&socket_path).unwrap();
        wait_until(
            || server.in_flight.active.load(Ordering::Acquire) == 1,
            Duration::from_secs(2),
        );

        let reply = exchange_json(
            &socket_path,
            &json!({"op": "save_drawer_place", "fraction": 0.42, "popped": true}),
        );
        assert_eq!(reply, json!({"ok": true}));
        stalled.set_nonblocking(true).unwrap();
        assert_eq!(
            io::Read::read(&mut &stalled, &mut [0]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            std::fs::read_to_string(home.folder().join("drawer.json")).unwrap(),
            r#"{"fraction":0.42,"popped":true}"#
        );

        drop(stalled);
        accept.join().unwrap();
        assert_eq!(server.in_flight.active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn concurrent_save_dock_pins_leave_one_whole_file() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let sock_dir = TempDir::new().unwrap();
        let socket_path = sock_dir.path().join("shell.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = test_shell_server(&home, &backlight, MAX_IN_FLIGHT);
        let writers = 8;
        let accept = accept_shell_connections(Arc::clone(&server), listener, writers, FakeRunner::new);

        let expected: Vec<Vec<String>> = (0..writers)
            .map(|i| vec![format!("first-{i}.desktop"), format!("second-{i}.desktop")])
            .collect();
        let barrier = Arc::new(std::sync::Barrier::new(writers));
        let clients: Vec<_> = expected
            .iter()
            .cloned()
            .map(|pins| {
                let path = socket_path.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    exchange_json(&path, &json!({"op": "save_dock_pins", "pins": pins}))
                })
            })
            .collect();
        for client in clients {
            assert_eq!(client.join().unwrap(), json!({"ok": true}));
        }
        accept.join().unwrap();

        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(home.folder().join("dock.json")).unwrap()).unwrap();
        let saved_pins: Vec<String> = saved["pins"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        assert!(expected.contains(&saved_pins), "unexpected pins: {saved_pins:?}");
    }

    #[test]
    fn concurrent_save_drawer_place_across_both_sockets_leaves_one_whole_file() {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let sock_dir = TempDir::new().unwrap();
        let shell_path = sock_dir.path().join("shell.sock");
        let person_path = sock_dir.path().join("person.sock");
        let shell_listener = UnixListener::bind(&shell_path).unwrap();
        let person_listener = listen_person(&person_path).unwrap();
        let writes = Arc::new(WriteLocks::default());
        let shell_server = Arc::new(ShellServer {
            shell_uid: sys::uid(),
            person: person(home.path()),
            backlight_root: backlight.path().to_path_buf(),
            picker_busy: AtomicBool::new(false),
            appearance_watch: InFlight::new(1),
            spelling_watch: InFlight::new(1),
            time_format_watch: InFlight::new(1),
            entries_watch: InFlight::new(1),
            updates_watch: InFlight::new(1),
            writes: Arc::clone(&writes),
            in_flight: InFlight::new(MAX_IN_FLIGHT),
        });
        let person_server = Arc::new(PersonServer {
            person: person(home.path()),
            writes,
            in_flight: InFlight::new(MAX_IN_FLIGHT),
        });
        let per_socket = 4;
        let accept_shell = accept_shell_connections(shell_server, shell_listener, per_socket, FakeRunner::new);
        let accept_person = accept_person_connections(person_server, person_listener, per_socket, FakeRunner::new);

        let expected: Vec<Value> = (0..(per_socket * 2))
            .map(|i| json!({"fraction": (i as f64 + 1.0) / 10.0, "popped": i % 2 == 0}))
            .collect();
        let barrier = Arc::new(std::sync::Barrier::new(per_socket * 2));
        let clients: Vec<_> = expected
            .iter()
            .enumerate()
            .map(|(i, place)| {
                let path = if i < per_socket {
                    shell_path.clone()
                } else {
                    person_path.clone()
                };
                let barrier = Arc::clone(&barrier);
                let request = json!({
                    "op": "save_drawer_place",
                    "fraction": place["fraction"],
                    "popped": place["popped"],
                });
                std::thread::spawn(move || {
                    barrier.wait();
                    exchange_json(&path, &request)
                })
            })
            .collect();
        for client in clients {
            assert_eq!(client.join().unwrap(), json!({"ok": true}));
        }
        accept_shell.join().unwrap();
        accept_person.join().unwrap();

        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(home.folder().join("drawer.json")).unwrap()).unwrap();
        assert!(expected.contains(&saved), "unexpected drawer place: {saved}");
    }

    #[test]
    fn concurrent_audio_writers_serialize_while_reads_stay_lock_free() {
        use std::sync::mpsc;

        struct SerialCheckRunner {
            active: Arc<AtomicUsize>,
            peak: Arc<AtomicUsize>,
            entered: Arc<Mutex<Option<mpsc::Sender<()>>>>,
            release: Arc<Mutex<Option<mpsc::Receiver<()>>>>,
        }

        impl CommandRunner for SerialCheckRunner {
            fn launch_with_output(&mut self, _command: &mut Command, _output: app::LaunchOutput) -> Result<(), String> {
                Ok(())
            }

            fn output(&mut self, command: &mut Command) -> Result<CommandOutput, String> {
                let args: Vec<String> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
                if args.first().map(String::as_str) == Some("set-volume") {
                    let now = self.active.fetch_add(1, Ordering::AcqRel) + 1;
                    self.peak.fetch_max(now, Ordering::AcqRel);
                    if let Some(tx) = self.entered.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = self.release.lock().unwrap().take() {
                        let _ = rx.recv_timeout(Duration::from_secs(30));
                    }
                    self.active.fetch_sub(1, Ordering::AcqRel);
                    return Ok(ok_out(""));
                }
                Ok(ok_out("Volume: 0.50\n"))
            }

            fn power(&mut self, _act: PowerAct) -> Result<(), String> {
                Ok(())
            }
        }

        let home = Home::new();
        let saved = home.save_theme(builtin::warm_paper());
        let backlight = TempDir::new().unwrap();
        let sock_dir = TempDir::new().unwrap();
        let socket_path = sock_dir.path().join("shell.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = test_shell_server(&home, &backlight, MAX_IN_FLIGHT);

        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let entered = Arc::new(Mutex::new(Some(entered_tx)));
        let release = Arc::new(Mutex::new(Some(release_rx)));
        let active_runner = Arc::clone(&active);
        let peak_runner = Arc::clone(&peak);
        let accept = accept_shell_connections(Arc::clone(&server), listener, 3, move || SerialCheckRunner {
            active: Arc::clone(&active_runner),
            peak: Arc::clone(&peak_runner),
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
        });

        let sock1 = socket_path.clone();
        let first = std::thread::spawn(move || exchange_json(&sock1, &json!({"op": "set_volume", "percent": 40})));
        entered_rx.recv_timeout(Duration::from_secs(20)).unwrap();

        let sock2 = socket_path.clone();
        let second = std::thread::spawn(move || exchange_json(&sock2, &json!({"op": "set_volume", "percent": 80})));
        wait_until(
            || server.in_flight.active.load(Ordering::Acquire) == 2,
            Duration::from_secs(2),
        );

        let read_reply = exchange_json(&socket_path, &json!({"op": "appearance"}));
        assert_eq!(read_reply["ok"], true);
        assert_eq!(read_reply["active"]["theme_id"], json!(saved));
        assert_eq!(active.load(Ordering::Acquire), 1);

        release_tx.send(()).unwrap();
        assert_eq!(first.join().unwrap()["ok"], true);
        assert_eq!(second.join().unwrap()["ok"], true);
        accept.join().unwrap();
        assert_eq!(peak.load(Ordering::Acquire), 1);
    }

    #[test]
    fn concurrent_cycle_background_requests_do_not_lose_updates() {
        let home = Home::new();
        let images = TempDir::new().unwrap();
        let store = crowbar_theme::ThemeStore::new(home.folder(), PathBuf::from("/usr/share/crowbaros/themes"));
        let backgrounds: Vec<PathBuf> = ["one.png", "two.png", "three.png"]
            .into_iter()
            .map(|name| {
                let path = images.path().join(name);
                image::RgbaImage::from_pixel(2, 1, image::Rgba([20, 40, 60, 255]))
                    .save(&path)
                    .unwrap();
                path
            })
            .collect();
        store
            .save_custom_theme(
                "Cycle",
                crowbar_theme::builtin::nord().colors,
                crowbar_theme::Appearance::Dark,
                &backgrounds,
            )
            .unwrap();

        let backlight = TempDir::new().unwrap();
        let sock_dir = TempDir::new().unwrap();
        let socket_path = sock_dir.path().join("shell.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = test_shell_server(&home, &backlight, MAX_IN_FLIGHT);
        let accept = accept_shell_connections(Arc::clone(&server), listener, 3, FakeRunner::new);

        assert_eq!(
            exchange_json(&socket_path, &json!({"op": "apply_theme", "id": "cycle"})),
            json!({"ok": true, "theme_id":"cycle", "revision":1})
        );
        let initial_gen = store.load_active().generation;

        let barrier = Arc::new(std::sync::Barrier::new(2));
        let clients: Vec<_> = (0..2)
            .map(|_| {
                let path = socket_path.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    exchange_json(&path, &json!({"op": "cycle_background"}))
                })
            })
            .collect();
        let mut replies: Vec<Value> = clients.into_iter().map(|client| client.join().unwrap()).collect();
        replies.sort_by_key(|reply| reply["revision"].as_u64());
        assert_eq!(
            replies,
            [
                json!({"ok":true, "theme_id":"cycle", "revision":2}),
                json!({"ok":true, "theme_id":"cycle", "revision":3})
            ]
        );
        accept.join().unwrap();

        let active = store.load_active();
        assert_eq!(active.generation, initial_gen + 2);
        assert_eq!(active.background.as_deref(), Some("three.png"));
    }

    #[test]
    fn in_flight_limit_refuses_excess_shell_and_person_connections_and_recovers() {
        let home = Home::new();
        let saved = home.save_theme(builtin::nullkeel_dark());
        let backlight = TempDir::new().unwrap();
        let sock_dir = TempDir::new().unwrap();

        let shell_path = sock_dir.path().join("shell.sock");
        let shell_listener = UnixListener::bind(&shell_path).unwrap();
        let shell_server = test_shell_server(&home, &backlight, 2);
        let shell_accept = accept_shell_connections(Arc::clone(&shell_server), shell_listener, 4, FakeRunner::new);

        let stalled1 = UnixStream::connect(&shell_path).unwrap();
        let stalled2 = UnixStream::connect(&shell_path).unwrap();
        wait_until(
            || shell_server.in_flight.active.load(Ordering::Acquire) == 2,
            Duration::from_secs(2),
        );

        let refused = exchange_json(&shell_path, &json!({"op": "appearance"}));
        assert_eq!(refused, json!({"ok": false, "error": "The launcher service is busy"}));

        drop(stalled1);
        wait_until(
            || shell_server.in_flight.active.load(Ordering::Acquire) == 1,
            Duration::from_secs(2),
        );

        let recovered = exchange_json(&shell_path, &json!({"op": "appearance"}));
        assert_eq!(recovered["ok"], true);
        assert_eq!(recovered["active"]["theme_id"], json!(saved));

        drop(stalled2);
        shell_accept.join().unwrap();
        assert_eq!(shell_server.in_flight.active.load(Ordering::Acquire), 0);

        let person_path = sock_dir.path().join("person.sock");
        let person_listener = listen_person(&person_path).unwrap();
        let person_server = Arc::new(PersonServer {
            person: person(home.path()),
            writes: Arc::new(WriteLocks::default()),
            in_flight: InFlight::new(2),
        });
        let person_accept = accept_person_connections(Arc::clone(&person_server), person_listener, 4, FakeRunner::new);

        let p_stalled1 = UnixStream::connect(&person_path).unwrap();
        let p_stalled2 = UnixStream::connect(&person_path).unwrap();
        wait_until(
            || person_server.in_flight.active.load(Ordering::Acquire) == 2,
            Duration::from_secs(2),
        );

        let p_refused = exchange_json(
            &person_path,
            &json!({"op": "save_drawer_place", "fraction": 0.5, "popped": false}),
        );
        assert_eq!(p_refused, json!({"ok": false, "error": "The launcher service is busy"}));

        drop(p_stalled1);
        wait_until(
            || person_server.in_flight.active.load(Ordering::Acquire) == 1,
            Duration::from_secs(2),
        );

        let p_recovered = exchange_json(
            &person_path,
            &json!({"op": "save_drawer_place", "fraction": 0.5, "popped": false}),
        );
        assert_eq!(p_recovered, json!({"ok": true}));

        drop(p_stalled2);
        person_accept.join().unwrap();
        assert_eq!(person_server.in_flight.active.load(Ordering::Acquire), 0);
    }
}
