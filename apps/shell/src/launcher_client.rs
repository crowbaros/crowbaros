// SPDX-License-Identifier: MIT
//! Typed client for Base's launcher service (`CROWBAR_LAUNCH_SOCKET`), which
//! runs as the person's account and takes requests from the shell's UID alone. It writes the
//! requests `crowbar_protocol::launcher`
//! defines, which the launcher service reads, and reads the replies that
//! module defines, which the launcher service writes.

pub(crate) mod entries;
mod feed;
pub(crate) mod fonts;
pub(crate) mod git;
mod recordings;
pub(crate) mod spelling;
pub(crate) mod switcher;
pub(crate) mod time_format;
pub(crate) mod updates;
pub(crate) mod usage;
pub(crate) mod watch;

use anyhow::{Context, Result, bail};
use crowbar_actions::power::PowerAct;
use crowbar_actions::software::links::{SOFTWARE_UPDATES_LINK, SoftwareLink};
use crowbar_fs::capture;
use crowbar_ipc::line::{LineError, line_exchange_with_timeouts, read_buffered_bounded_bytes, write_json_line};
pub(crate) use crowbar_protocol::launcher::PersonEntry;
use crowbar_protocol::launcher::{
    self as wire, AGENT_SIGN_IN_DESKTOP, ActivationToken, AppOffer, AppearanceChanged, AttachmentInspected, AudioReply,
    BluetoothReply, BrightnessReply, Done, LEVER_SETTINGS_DESKTOP, LauncherEntries, MAX_APPEARANCE_EVENT_BYTES,
    MAX_APPEARANCE_REPLY_BYTES, MAX_ATTACHMENT_INSPECT_REPLY_BYTES, MAX_ENTRIES_REPLY_BYTES, MAX_REPLY_BYTES,
    PickedFiles, Reply, Request, SOCKET_ENV, SOFTWARE_DESKTOP, SavedDockPins, SavedDrawerPlace, SavedPreferences,
    ScreenshotSaved, ThemeApplied, TransferStatus, WifiReply,
};
use crowbar_theme::typography::FontName;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::BufReader,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::channel::Sender;
use crate::compositor::CompositorClient;
use crate::quick_status::{
    AudioQuickState, BluetoothQuickState, BrightnessState, QuickStatus, WifiQuickState, clamp_brightness_percent,
    clamp_volume_percent, parse_audio, parse_bluetooth, parse_brightness, parse_quick_status, parse_wifi,
};
use crate::theme::Appearance;

/// How long a request is given to answer. A move to the Trash takes as long as it needs, since it
/// copies the file when the Trash is on another disk.
fn patience(request: &Request) -> Option<Duration> {
    match request {
        Request::RecordingStills { .. } => Some(recordings::STILLS_WAIT),
        Request::TrashRecording { .. } => None,
        _ => Some(Duration::from_secs(10)),
    }
}

fn activation_token(compositor: &CompositorClient) -> Option<ActivationToken> {
    compositor
        .launching()
        .inspect_err(|e| log::warn!("Launching: {e}"))
        .ok()
}

/// What became of a launch the shell asked for.
#[derive(Clone, Debug)]
pub(crate) enum Event {
    Launch(Result<Option<usage::Choice>, String>),
    /// Launching the Agent's sign-in desktop entry.
    AgentLaunch(Result<(), String>),
    /// Launching Lever Settings.
    SettingsLaunch(Result<(), String>),
    /// Starting the person's default terminal.
    TerminalLaunch(Result<(), String>),
    BrowserLaunch(Result<(), String>),
    FolderLaunch(u64, Result<(), String>),
}

pub(crate) enum SearchLaunch {
    App(PathBuf),
    Action(PathBuf, String),
    Folder(wire::FolderLaunch),
    ProjectSettings(String),
    Software(SoftwareLink),
}

/// Each icon the launcher service draws is a square this many pixels on a
/// side.
pub(crate) const ICON_EDGE: usize = crowbar_protocol::launcher::ICON_EDGE as usize;

#[derive(Clone, Debug, Default)]
pub(crate) struct Software {
    pub(crate) offers: Vec<AppOffer>,
    pub(crate) removable: HashSet<String>,
}

/// The person's launcher entries, the icons launcher entries name, drawn, and
/// what Software can add or remove.
#[derive(Clone, Debug, Default)]
pub(crate) struct PersonEntries {
    pub(crate) entries: Vec<PersonEntry>,
    /// Each icon's straight RGBA pixels, `ICON_EDGE` on a side, by the
    /// `Icon=` value that names it.
    pub(crate) icons: HashMap<String, Arc<Vec<u8>>>,
    pub(crate) software: Software,
    pub(crate) deferred: usize,
}

fn person_entries(reply: LauncherEntries) -> PersonEntries {
    let icons = reply
        .icons
        .into_iter()
        .filter_map(|(name, icon)| {
            let rgba = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, icon.rgba).ok()?;
            let square = icon.width == ICON_EDGE && icon.height == ICON_EDGE;
            (square && rgba.len() == ICON_EDGE * ICON_EDGE * 4).then(|| (name, Arc::new(rgba)))
        })
        .collect();
    PersonEntries {
        entries: reply.entries,
        icons,
        software: Software {
            offers: reply.offers,
            removable: reply.removable.into_iter().collect(),
        },
        deferred: reply.deferred,
    }
}

/// Typed client for Base's launcher socket. Cheap to clone and injectable in
/// tests without mutating process environment variables.
#[derive(Clone, Debug, Default)]
pub(crate) struct LauncherClient {
    socket: Option<PathBuf>,
}

pub(crate) struct AppearanceStream {
    reader: BufReader<UnixStream>,
    highest: u64,
}

impl AppearanceStream {
    pub(crate) fn socket(&self) -> &UnixStream {
        self.reader.get_ref()
    }

    pub(crate) fn buffered(&self) -> bool {
        !self.reader.buffer().is_empty()
    }

    fn read(&mut self) -> Result<(AppearanceChanged, usize)> {
        let line = read_buffered_bounded_bytes(&mut self.reader, MAX_APPEARANCE_EVENT_BYTES, false)?;
        match serde_json::from_slice::<Reply<AppearanceChanged>>(&line)? {
            Reply::Refused(error) => bail!("Launcher service: {error}"),
            Reply::Accepted(event) => {
                self.highest = self.highest.max(event.revision.unwrap_or(0));
                Ok((event, line.len() + 1))
            }
        }
    }

    pub(crate) fn next(&mut self) -> Result<AppearanceChanged> {
        let (mut latest, _) = self.read()?;
        while self.reader.buffer().contains(&b'\n') {
            let (event, _) = self.read()?;
            if event.sequence > latest.sequence {
                latest = event;
            }
        }
        Ok(latest)
    }

    pub(crate) fn retire_pending(&mut self) -> u64 {
        if let Err(error) = self.consume_pending() {
            log::warn!("Reading pending appearance changes: {error}");
            let _ = self.socket().shutdown(std::net::Shutdown::Both);
        }
        self.highest
    }

    fn consume_pending(&mut self) -> Result<()> {
        let queued = rustix::io::ioctl_fionread(self.socket())?;
        let mut remaining = queued + self.reader.buffer().len() as u64;
        while remaining > 0 {
            let (_, bytes) = self.read()?;
            remaining = remaining.saturating_sub(bytes as u64);
        }
        Ok(())
    }
}

impl LauncherClient {
    pub(crate) fn from_env() -> Self {
        Self {
            socket: std::env::var_os(SOCKET_ENV).map(PathBuf::from),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_socket(socket: PathBuf) -> Self {
        Self { socket: Some(socket) }
    }

    fn request<T: DeserializeOwned>(&self, request: &Request) -> Result<T> {
        self.request_bounded(request, MAX_REPLY_BYTES)
    }

    fn request_bounded<T: DeserializeOwned>(&self, request: &Request, max_bytes: usize) -> Result<T> {
        match self.exchange(request, max_bytes)? {
            Reply::Accepted(body) => Ok(body),
            Reply::Refused(error) => bail!("Launcher service: {error}"),
        }
    }

    fn exchange<T: DeserializeOwned>(&self, request: &Request, max_bytes: usize) -> Result<Reply<T>> {
        let path = self.socket.as_deref().context("No launcher service")?;
        let reply: Value =
            line_exchange_with_timeouts(path, request, max_bytes, patience(request), Duration::from_secs(2)).map_err(
                |err| match err {
                    LineError::Oversized { .. } | LineError::Incomplete => {
                        anyhow::anyhow!("Invalid launcher service response")
                    }
                    other => other.into(),
                },
            )?;
        Ok(serde_json::from_value(reply)?)
    }

    fn done(&self, request: &Request) -> Result<()> {
        self.request::<Done>(request).map(drop)
    }

    fn audio(&self, request: &Request) -> Result<AudioQuickState, String> {
        let reply: AudioReply = self.request(request).map_err(|e| e.to_string())?;
        Ok(parse_audio(&reply.audio))
    }

    fn brightness(&self, request: &Request) -> Result<BrightnessState, String> {
        let reply: BrightnessReply = self.request(request).map_err(|e| e.to_string())?;
        Ok(parse_brightness(&reply.brightness))
    }

    pub(crate) fn save_screenshot(&self, png: &[u8]) -> Result<String> {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::net::UnixStream;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let path = self.socket.as_deref().context("No launcher service")?;
        let mut socket = UnixStream::connect(path)?;
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        let request = Request::SaveScreenshot {
            stamp,
            bytes: png.len() as u64,
        };
        writeln!(socket, "{}", serde_json::to_string(&request)?)?;
        socket.write_all(png)?;
        let mut line = String::new();
        BufReader::new(socket)
            .take(MAX_REPLY_BYTES as u64)
            .read_line(&mut line)?;
        match serde_json::from_str(&line)? {
            Reply::Accepted(ScreenshotSaved { name }) => Some(name)
                .filter(|name| capture::Kind::Screenshot.valid_filename(name))
                .context("Invalid screenshot filename"),
            Reply::Refused(error) => bail!("Could not save screenshot: {error}"),
        }
    }

    pub(crate) fn is_configured(&self) -> bool {
        self.socket.is_some()
    }

    pub(crate) fn open_screenshot(&self, name: &str) -> Result<()> {
        if !capture::Kind::Screenshot.valid_filename(name) {
            bail!("Invalid screenshot filename");
        }
        self.done(&Request::OpenScreenshot { name: name.to_owned() })
    }

    pub(crate) fn open_url(&self, url: String) -> Result<()> {
        if crowbar_protocol::launcher::web_url_host(&url).is_none() {
            bail!("Use an HTTP or HTTPS link with a valid host");
        }
        self.done(&Request::OpenUrl { url })
    }

    pub(crate) fn open_file(&self, path: &Path) -> Result<()> {
        self.open_file_link(path, false)
            .map_err(|reason| anyhow::anyhow!("Could not open file: {reason:?}"))
    }

    pub(crate) fn open_file_link(&self, path: &Path, show_in_files: bool) -> Result<(), wire::FileRefusal> {
        let path = path
            .to_str()
            .filter(|_| path.is_absolute())
            .ok_or(wire::FileRefusal::Unavailable)?;
        let request = Request::OpenFile {
            path: path.to_owned(),
            show_in_files,
        };
        match self.exchange::<Done>(&request, MAX_REPLY_BYTES) {
            Ok(Reply::Accepted(_)) => Ok(()),
            Ok(Reply::Refused(error)) => Err(serde_json::from_value(error).unwrap_or(wire::FileRefusal::Unavailable)),
            Err(_) => Err(wire::FileRefusal::Unavailable),
        }
    }

    /// Where the launcher service listens.
    pub(crate) fn socket(&self) -> PathBuf {
        let own = self.socket.clone();
        own.unwrap_or_else(crowbar_actions::apps::default_launcher_socket_path)
    }

    pub(crate) fn pick_files_for_draft(&self, reference: bool) -> Result<Vec<PathBuf>> {
        let path = self.socket.as_deref().context("No launcher service")?;
        let reply: Value = line_exchange_with_timeouts(
            path,
            &Request::PickFiles {
                multiple: true,
                reference,
            },
            MAX_REPLY_BYTES,
            Duration::from_secs(300),
            Duration::from_secs(2),
        )
        .map_err(|err| match err {
            LineError::Oversized { .. } | LineError::Incomplete => {
                anyhow::anyhow!("Invalid launcher service response")
            }
            other => other.into(),
        })?;
        match serde_json::from_value::<Reply<PickedFiles>>(reply)? {
            Reply::Accepted(body) => Ok(body.paths.into_iter().map(PathBuf::from).collect()),
            Reply::Refused(error) => bail!("Launcher service: {error}"),
        }
    }

    pub(crate) fn inspect_attachment(&self, file_path: &Path) -> Result<AttachmentInspected> {
        if !file_path.is_absolute() {
            bail!("Only an absolute file path can be inspected");
        }
        let path_str = file_path.to_str().context("File path is not valid UTF-8")?;
        self.request_bounded(
            &Request::InspectAttachment {
                path: path_str.to_owned(),
            },
            MAX_ATTACHMENT_INSPECT_REPLY_BYTES,
        )
    }

    pub(crate) fn watch_appearance(&self) -> Result<AppearanceStream> {
        let path = self.socket.as_deref().context("No launcher service")?;
        let mut socket = UnixStream::connect(path)?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        write_json_line(&mut socket, &Request::WatchAppearance {})?;
        Ok(AppearanceStream {
            reader: BufReader::new(socket),
            highest: 0,
        })
    }

    pub(crate) fn appearance(&self) -> Result<Appearance> {
        let snapshot: Appearance = self.request_bounded(&Request::Appearance {}, MAX_APPEARANCE_REPLY_BYTES)?;
        if snapshot.catalog.active.schema_version != crowbar_theme::SCHEMA_VERSION {
            bail!("Unsupported appearance version");
        }
        Ok(snapshot)
    }

    /// The person's launcher entries and the icons launcher entries name,
    /// through the launcher socket.
    pub(crate) fn launcher_entries(&self) -> Result<PersonEntries> {
        self.request_bounded(&Request::LauncherEntries {}, MAX_ENTRIES_REPLY_BYTES)
            .map(person_entries)
    }

    fn launcher_usage(&self) -> Result<Reply<wire::LauncherUsage>> {
        self.exchange(&Request::LauncherUsage {}, MAX_REPLY_BYTES)
    }

    pub(crate) fn record_launcher_use(&self, id: String, query: Option<String>) -> Result<()> {
        self.done(&Request::RecordLauncherUse { id, query })
    }

    fn transfer(&self, request: &Request) -> Result<UnixStream> {
        let mut socket = UnixStream::connect(self.socket.as_deref().context("No launcher service")?)?;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        write_json_line(&mut socket, request)?;
        Ok(socket)
    }

    pub(crate) fn wallpaper_pixels(&self, revision: &str) -> Result<UnixStream> {
        self.transfer(&Request::WallpaperPixels {
            revision: revision.to_owned(),
        })
    }

    fn desktop_font(&self, family: FontName) -> Result<UnixStream> {
        self.transfer(&Request::DesktopFont {
            family: family.to_string(),
        })
    }

    #[cfg(test)]
    /// Applies an installed theme (and optional named background).
    pub(crate) fn apply_theme(&self, id: &str, background: Option<&str>) -> Result<Option<String>> {
        self.theme_applied(
            &Request::ApplyTheme {
                id: id.to_owned(),
                background: background.map(str::to_owned),
            },
            Some(id),
        )
        .map(|saved| saved.notice)
    }

    #[cfg(test)]
    pub(crate) fn set_background(&self, id: &str, background: &str) -> Result<Option<String>> {
        self.theme_applied(
            &Request::SetBackground {
                id: id.to_owned(),
                background: background.to_owned(),
            },
            Some(id),
        )
        .map(|saved| saved.notice)
    }

    pub(crate) fn follow_theme_wallpaper(
        &self,
        id: &str,
        appearance_revision: u64,
        wallpaper_revision: Option<&str>,
    ) -> Result<ThemeApplied> {
        let saved = self.theme_applied(
            &Request::FollowThemeWallpaper {
                id: id.to_owned(),
                appearance_revision,
                wallpaper_revision: wallpaper_revision.map(str::to_owned),
            },
            Some(id),
        )?;
        if saved.revision <= appearance_revision {
            bail!("Unconfirmed wallpaper change");
        }
        Ok(saved)
    }

    /// Cycles to the next background of the active theme.
    pub(crate) fn cycle_background(&self) -> Result<Option<String>> {
        self.theme_applied(&Request::CycleBackground {}, None)
            .map(|saved| saved.notice)
    }

    /// Saves the person's text size for every theme and display, and gives the revision that carries it.
    pub(crate) fn set_text_size(&self, size: crowbar_theme::typography::TextSize) -> Result<u64, String> {
        self.theme_applied(&Request::SetTextSize { px: size.px() }, None)
            .map(|applied| applied.revision)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn reset_appearance(&self) -> Result<ThemeApplied, wire::ResetRefusal> {
        let unknown = |message| wire::ResetRefusal {
            message,
            revision: None,
        };
        match self.exchange::<ThemeApplied>(&Request::ResetAppearance {}, MAX_REPLY_BYTES) {
            Ok(Reply::Accepted(saved)) if saved.revision > 0 && saved.theme_id == "nullkeel-dark" => Ok(saved),
            Ok(Reply::Accepted(_)) => Err(unknown("Invalid recovery receipt.".into())),
            Ok(Reply::Refused(error)) => {
                Err(serde_json::from_value(error).unwrap_or_else(|_| unknown("The launcher refused recovery.".into())))
            }
            Err(error) => Err(unknown(error.to_string())),
        }
    }

    fn theme_applied(&self, request: &Request, expected: Option<&str>) -> Result<ThemeApplied> {
        let applied: ThemeApplied = self.request(request)?;
        if applied.revision == 0
            || crowbar_theme::validate_slug(&applied.theme_id).is_err()
            || expected.is_some_and(|id| id != applied.theme_id)
        {
            bail!("Invalid theme selection in launcher service response");
        }
        Ok(applied)
    }

    /// Launches a `.desktop` entry synchronously through Base's launcher
    /// service via `crowbar-actions`.
    pub(crate) fn launch_desktop_sync(
        &self,
        desktop: &str,
        args: &[String],
        compositor: &CompositorClient,
    ) -> Result<()> {
        let socket = self.socket.as_deref().context("No launcher service")?;
        crowbar_actions::apps::launch_desktop_at(socket, Path::new(desktop), args, activation_token(compositor))
            .map_err(|e| anyhow::anyhow!("Launcher service: {}", e.message))
    }

    /// Where the person left the Agent's surface, as the launcher service
    /// has it saved: null when nothing is.
    pub(crate) fn drawer_place(&self) -> Result<Value> {
        let reply: SavedDrawerPlace = self.request(&Request::DrawerPlace {})?;
        Ok(reply.place.unwrap_or_default())
    }

    /// Saves where the person left the Agent's surface with their other
    /// preferences: the drawer's width as a part of its display's, or none
    /// for a third, and whether the surface is a window.
    pub(crate) fn save_drawer_place(&self, fraction: Option<f64>, popped: bool) -> Result<()> {
        self.done(&Request::SaveDrawerPlace { fraction, popped })
    }

    pub(crate) fn save_drawer_columns(&self, columns: crowbar_protocol::lever::DrawerColumns) -> Result<()> {
        self.done(&Request::SaveDrawerColumns { columns })
    }

    /// The apps the person keeps in the dock, as the launcher service has
    /// them saved: `{"pins": [...]}`, or none when nothing is.
    pub(crate) fn dock_pins(&self) -> Result<Option<Value>> {
        let reply: SavedDockPins = self.request(&Request::DockPins {})?;
        Ok(reply.pins)
    }

    /// Saves the apps the person keeps in the dock, by launcher entry ID.
    pub(crate) fn save_dock_pins(&self, pins: &[String]) -> Result<()> {
        self.done(&Request::SaveDockPins { pins: pins.to_vec() })
    }

    /// Reads a saved preference document (`"input"`, `"power"`, or `"windows"`).
    pub(crate) fn saved_preferences(&self, kind: &str) -> Result<Value> {
        let request = match kind {
            "input" => Request::InputPreferences {},
            "power" => Request::PowerPreferences {},
            "windows" => Request::WindowsPreferences {},
            _ => bail!("No saved {kind} preferences"),
        };
        let reply: SavedPreferences = self.request(&request)?;
        Ok(reply.preferences.unwrap_or_default())
    }

    pub(crate) fn capture_window_placement(&self, window: String, app_id: Option<String>) -> Result<()> {
        self.done(&Request::CaptureWindowPlacement { window, app_id })
    }

    pub(crate) fn quick_status(&self) -> Result<QuickStatus, String> {
        self.request::<wire::QuickStatus>(&Request::QuickStatus {})
            .map(|reply| parse_quick_status(&reply))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn transfer_status(&self) -> Result<crate::quick_status::TransferQuickState, String> {
        let reply: TransferStatus = self
            .request(&Request::TransferStatus {})
            .map_err(|error| error.to_string())?;
        Ok(crate::quick_status::TransferQuickState {
            available: reply.available,
            discoverable: reply.discoverable,
        })
    }

    pub(crate) fn set_transfer_discoverable(
        &self,
        discoverable: bool,
    ) -> Result<crate::quick_status::TransferQuickState, String> {
        let reply: TransferStatus = self
            .request(&Request::SetTransferDiscoverable { discoverable })
            .map_err(|error| error.to_string())?;
        Ok(crate::quick_status::TransferQuickState {
            available: reply.available,
            discoverable: reply.discoverable,
        })
    }

    pub(crate) fn set_volume(&self, percent: u32) -> Result<AudioQuickState, String> {
        let clamped = clamp_volume_percent(percent);
        self.audio(&Request::SetVolume {
            percent: u64::from(clamped),
        })
    }

    pub(crate) fn step_volume(&self, delta: i32) -> Result<AudioQuickState, String> {
        self.audio(&Request::StepVolume {
            delta: i64::from(delta),
        })
    }

    pub(crate) fn toggle_mute(&self) -> Result<AudioQuickState, String> {
        self.audio(&Request::ToggleMute {})
    }

    pub(crate) fn toggle_mic_mute(&self) -> Result<AudioQuickState, String> {
        self.audio(&Request::ToggleMicMute {})
    }

    pub(crate) fn set_brightness(&self, percent: u32) -> Result<BrightnessState, String> {
        let clamped = clamp_brightness_percent(percent);
        self.brightness(&Request::SetBrightness {
            percent: u64::from(clamped),
        })
    }

    pub(crate) fn step_brightness(&self, delta: i32) -> Result<BrightnessState, String> {
        self.brightness(&Request::StepBrightness {
            delta: i64::from(delta),
        })
    }

    pub(crate) fn set_wifi_power(&self, powered: bool) -> Result<WifiQuickState, String> {
        let reply: WifiReply = self
            .request(&Request::SetWifiPower { powered })
            .map_err(|e| e.to_string())?;
        Ok(parse_wifi(&reply.wifi))
    }

    pub(crate) fn set_bluetooth_power(&self, powered: bool) -> Result<BluetoothQuickState, String> {
        let reply: BluetoothReply = self
            .request(&Request::SetBluetoothPower { powered })
            .map_err(|e| e.to_string())?;
        Ok(parse_bluetooth(&reply.bluetooth))
    }

    pub(crate) fn power_action(&self, action: PowerAct) -> Result<(), String> {
        self.done(&Request::Power { action }).map_err(|e| e.to_string())
    }

    fn launch_desktop_async(
        &self,
        path: PathBuf,
        args: Vec<String>,
        compositor: CompositorClient,
        tx: Sender<Event>,
        wrap: impl FnOnce(Result<(), String>) -> Event + Send + 'static,
    ) {
        self.launch_async(
            compositor,
            tx,
            move |socket, token| crowbar_actions::apps::launch_desktop_at(socket, &path, &args, token),
            wrap,
        );
    }

    fn launch_async(
        &self,
        compositor: CompositorClient,
        tx: Sender<Event>,
        launch: impl FnOnce(&Path, Option<ActivationToken>) -> Result<(), crowbar_actions::ActionError> + Send + 'static,
        wrap: impl FnOnce(Result<(), String>) -> Event + Send + 'static,
    ) {
        let client = self.clone();
        std::thread::spawn(move || {
            let token = activation_token(&compositor);
            let result = (|| -> Result<()> {
                let socket = client
                    .socket
                    .as_deref()
                    .context("Could not start the desktop launcher")?;
                launch(socket, token).map_err(|e| anyhow::anyhow!("Launcher service: {}", e.message))
            })();
            let _ = tx.send(wrap(result.map_err(|e| e.to_string())));
        });
    }

    pub(crate) fn open_folder(
        &self,
        request: u64,
        folder: wire::FolderLaunch,
        compositor: CompositorClient,
        tx: Sender<Event>,
    ) {
        let socket = self.socket.clone();
        std::thread::spawn(move || {
            let token = activation_token(&compositor);
            let result = socket
                .as_deref()
                .ok_or_else(|| "No launcher service".to_string())
                .and_then(|socket| crowbar_actions::apps::open_folder_at(socket, folder, token).map_err(|e| e.message));
            let _ = tx.send(Event::FolderLaunch(request, result));
        });
    }

    /// Starts the person's default terminal through the launcher service,
    /// which reads which it is from their `mimeapps.list`.
    pub(crate) fn open_terminal(&self, compositor: CompositorClient, tx: Sender<Event>) {
        let request = |activation_token| Request::OpenTerminal { activation_token };
        self.open_default(request, Event::TerminalLaunch, compositor, tx);
    }

    /// Opens a new window of the person's default browser, as
    /// [`Self::open_terminal`] starts their terminal.
    pub(crate) fn open_browser(&self, compositor: CompositorClient, tx: Sender<Event>) {
        let request = |activation_token| Request::OpenBrowser { activation_token };
        self.open_default(request, Event::BrowserLaunch, compositor, tx);
    }

    fn open_default(
        &self,
        request: fn(Option<ActivationToken>) -> Request,
        wrap: fn(Result<(), String>) -> Event,
        compositor: CompositorClient,
        tx: Sender<Event>,
    ) {
        let client = self.clone();
        std::thread::spawn(move || {
            let result = client.done(&request(activation_token(&compositor)));
            let _ = tx.send(wrap(result.map_err(|e| e.to_string())));
        });
    }

    pub(crate) fn launch(&self, path: PathBuf, compositor: CompositorClient, tx: Sender<Event>) {
        self.launch_desktop_async(path, Vec::new(), compositor, tx, |result| {
            Event::Launch(result.map(|()| None))
        });
    }

    pub(crate) fn launch_from_search(
        &self,
        target: SearchLaunch,
        compositor: CompositorClient,
        tx: Sender<Event>,
        choice: Option<usage::Choice>,
    ) {
        use crowbar_actions::apps;
        self.launch_async(
            compositor,
            tx,
            move |socket, token| match target {
                SearchLaunch::App(path) => apps::launch_desktop_at(socket, &path, &[], token),
                SearchLaunch::Action(path, id) => apps::launch_action_at(socket, &path, id, token),
                SearchLaunch::Folder(folder) => apps::open_folder_at(socket, folder, token),
                SearchLaunch::ProjectSettings(id) => {
                    let uri = crowbar_protocol::settings::lever_project_uri(&id)
                        .ok_or_else(|| crowbar_actions::ActionError::invalid_input("Unknown project"))?;
                    apps::launch_desktop_at(socket, Path::new(LEVER_SETTINGS_DESKTOP), &[uri], token)
                }
                SearchLaunch::Software(link) => {
                    apps::launch_desktop_at(socket, Path::new(SOFTWARE_DESKTOP), &[link.to_string()], token)
                }
            },
            move |result| Event::Launch(result.map(|()| choice)),
        );
    }

    pub(crate) fn launch_settings_from_search(
        &self,
        page: &'static crowbar_protocol::settings::SettingsPageEntry,
        compositor: CompositorClient,
        tx: Sender<Event>,
        choice: usage::Choice,
    ) {
        self.launch_desktop_async(
            PathBuf::from(page.app.desktop_path()),
            vec![page.uri.to_owned()],
            compositor,
            tx,
            move |result| Event::Launch(result.map(|()| Some(choice))),
        );
    }

    pub(crate) fn launch_updates(&self, compositor: CompositorClient, tx: Sender<Event>) {
        self.launch_desktop_async(
            PathBuf::from(SOFTWARE_DESKTOP),
            vec![SOFTWARE_UPDATES_LINK.to_owned()],
            compositor,
            tx,
            |result| Event::Launch(result.map(|()| None)),
        );
    }

    /// Opens Studio Settings through the launcher service, optionally targeting a page.
    pub(crate) fn launch_studio_settings(
        &self,
        page: Option<crowbar_protocol::settings::StudioSettingsPage>,
        compositor: CompositorClient,
        tx: Sender<Event>,
    ) {
        let args = page.map_or_default(|p| vec![p.uri().to_owned()]);
        self.launch_desktop_async(
            PathBuf::from(crowbar_protocol::settings::SettingsApp::StudioSettings.desktop_path()),
            args,
            compositor,
            tx,
            Event::SettingsLaunch,
        );
    }

    /// Opens Base's sign-in desktop entry through the launcher service, as any app.
    pub(crate) fn launch_agent_sign_in(&self, instance: Option<&str>, compositor: CompositorClient, tx: Sender<Event>) {
        self.launch_desktop_async(
            PathBuf::from(AGENT_SIGN_IN_DESKTOP),
            instance.map_or_default(|id| vec![format!("crowbar-agent-signin://{id}")]),
            compositor,
            tx,
            Event::AgentLaunch,
        );
    }

    /// Opens Lever Settings through the launcher service, optionally targeting a page.
    pub(crate) fn launch_lever_settings(&self, page: Option<&str>, compositor: CompositorClient, tx: Sender<Event>) {
        let prefix = crowbar_protocol::settings::SettingsApp::LeverSettings.uri_prefix();
        let args = page.map_or_default(|p| vec![format!("{prefix}{p}")]);
        self.launch_desktop_async(
            PathBuf::from(crowbar_protocol::settings::SettingsApp::LeverSettings.desktop_path()),
            args,
            compositor,
            tx,
            Event::SettingsLaunch,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::test_support::{LAUNCHING, scripted};
    use crate::theme::{Preferences, ThemeCatalog};
    use crowbar_protocol::launcher::OriginalArtwork;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    #[test]
    fn a_launch_with_no_launcher_service_is_refused() {
        let (tx, rx) = crate::channel::channel();

        LauncherClient::default().launch(
            PathBuf::from("/usr/share/applications/x.desktop"),
            CompositorClient::disconnected(),
            tx,
        );

        let event = rx.recv_blocking().ok();
        assert!(
            matches!(&event, Some(Event::Launch(Err(text))) if text == "Could not start the desktop launcher"),
            "{event:?}"
        );
    }

    #[test]
    fn opening_the_terminal_with_no_launcher_service_is_refused() {
        let (tx, rx) = crate::channel::channel();

        LauncherClient::default().open_terminal(CompositorClient::disconnected(), tx);

        let event = rx.recv_blocking().ok();
        assert!(
            matches!(&event, Some(Event::TerminalLaunch(Err(text))) if text == "No launcher service"),
            "{event:?}"
        );
    }

    #[test]
    fn every_announced_launch_carries_fulcrums_token_and_goes_ahead_without_one() {
        const TOLD: &[&str] = &[LAUNCHING];
        const REFUSED: &[&str] = &[r#"{"reply":"error","message":"no"}"#];
        const ASK: &str = r#"{"op":"launching"}"#;
        let desktop = "/usr/share/applications/foot.desktop";
        let folder = wire::FolderLaunch {
            app: wire::FolderApp::Files,
            path: "/docs".into(),
            identity: crowbar_protocol::lever::DirectoryIdentity("1:3".into()),
        };
        let choice = || usage::Choice::new("foot.desktop", "");
        let mut lines = [
            json!({"op":"launch","desktop":desktop}),
            json!({"op":"launch_action","desktop":desktop,"action":"new"}),
            json!({"op":"launch","desktop":SOFTWARE_DESKTOP,"args":["crowbar-packages://app/spotify"]}),
            json!({"op":"open_folder","folder":folder}),
            json!({"op":"open_terminal"}),
            json!({"op":"open_browser"}),
            json!({"op":"launch","desktop":wire::THEME_STUDIO_DESKTOP,"args":["crowbar-theme-studio://nord"]}),
            json!({"op":"launch","desktop":wire::THEME_STUDIO_DESKTOP}),
            json!({"op":"launch","desktop":SOFTWARE_DESKTOP,"args":["crowbar-packages://updates"]}),
        ];
        for (replies, token) in [(TOLD, Some("0123456789abcdef")), (REFUSED, None)] {
            if let Some(token) = token {
                lines
                    .iter_mut()
                    .for_each(|line| line["activation_token"] = json!(token));
            } else {
                for line in &mut lines {
                    line.as_object_mut().unwrap().remove("activation_token");
                }
            }
            let dir = tempfile::Builder::new()
                .prefix("cb-launch-")
                .tempdir_in("/tmp")
                .unwrap();
            let path = dir.path().join("launch.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let expected = lines.clone();
            let service = std::thread::spawn(move || {
                for line in expected {
                    let (stream, _) = listener.accept().unwrap();
                    let mut sent = String::new();
                    BufReader::new(&stream).read_line(&mut sent).unwrap();
                    assert_eq!(serde_json::from_str::<Value>(&sent).unwrap(), line);
                    (&stream).write_all(b"{\"ok\":true}\n").unwrap();
                }
            });
            let (compositor, fulcrum) = scripted(vec![(ASK, replies); 9]);
            let compositor = CompositorClient::from_adapter(Arc::new(compositor));
            let client = LauncherClient::with_socket(path);
            let (tx, rx) = crate::channel::channel();
            client.launch(desktop.into(), compositor.clone(), tx.clone());
            assert!(matches!(rx.recv_blocking(), Ok(Event::Launch(Ok(None)))));
            let action = SearchLaunch::Action(desktop.into(), "new".into());
            client.launch_from_search(action, compositor.clone(), tx.clone(), Some(choice()));
            assert!(matches!(rx.recv_blocking(), Ok(Event::Launch(Ok(Some(_))))));
            let page = SearchLaunch::Software(SoftwareLink::App("spotify".into()));
            client.launch_from_search(page, compositor.clone(), tx.clone(), None);
            assert!(matches!(rx.recv_blocking(), Ok(Event::Launch(Ok(None)))));
            client.open_folder(7, folder.clone(), compositor.clone(), tx.clone());
            assert!(matches!(rx.recv_blocking(), Ok(Event::FolderLaunch(7, Ok(())))));
            client.open_terminal(compositor.clone(), tx.clone());
            assert!(matches!(rx.recv_blocking(), Ok(Event::TerminalLaunch(Ok(())))));
            client.open_browser(compositor.clone(), tx.clone());
            assert!(matches!(rx.recv_blocking(), Ok(Event::BrowserLaunch(Ok(())))));
            client.launch_theme_studio(Some("nord"), &compositor).unwrap();
            client.launch_theme_studio(None, &compositor).unwrap();
            client.launch_updates(compositor, tx);
            assert!(matches!(rx.recv_blocking(), Ok(Event::Launch(Ok(None)))));
            service.join().unwrap();
            fulcrum.join().unwrap();
        }
    }

    #[test]
    fn typed_launcher_client_sends_expected_wire_ops_and_decodes_replies() {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let base = std::env::temp_dir();
        let root = if base.as_os_str().len() > 48 {
            PathBuf::from("/tmp")
        } else {
            base
        };
        let dir = root.join(format!(
            "crowbaros-launcher-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launch.sock");
        let listener = UnixListener::bind(&path).unwrap();

        let peer = std::thread::spawn(move || {
            let expectations = [
                (
                    json!({"op":"apply_theme","id":"dark"}),
                    json!({"ok":true,"theme_id":"dark","revision":1}),
                ),
                (
                    json!({"op":"apply_theme","id":"dark","background":"nightwatch.png"}),
                    json!({"ok":true,"theme_id":"dark","revision":2}),
                ),
                (
                    json!({"op":"set_background","id":"dark","background":"nightwatch.png"}),
                    json!({"ok":true,"theme_id":"dark","revision":3}),
                ),
                (
                    json!({"op":"cycle_background"}),
                    json!({"ok":true,"theme_id":"dark","revision":3,"notice":"Theme applied. Check Foot settings."}),
                ),
                (
                    json!({"op":"set_volume","percent":100}),
                    json!({"ok":true,"audio":{"available":true,"volume":100,"muted":false,"sink_name":"Speakers","mic_available":false,"mic_muted":false}}),
                ),
                (json!({"op":"power","action":"suspend"}), json!({"ok":true})),
                (json!({"op":"open_terminal"}), json!({"ok":true})),
                (
                    json!({"op":"open_url","url":"https://example.org/login?scope=one&state=two"}),
                    json!({"ok":true}),
                ),
                (
                    json!({"op":"pick_files","multiple":true}),
                    json!({"ok":true,"paths":[]}),
                ),
                (
                    json!({"op":"pick_files","multiple":true,"reference":true}),
                    json!({"ok":true,"paths":["/docs/a.txt"]}),
                ),
                (
                    json!({"op":"open_folder","folder":{"app":"files","path":"/docs","identity":"1:3"}}),
                    json!({"ok":false,"error":"Folder moved"}),
                ),
            ];
            for (expected, reply) in expectations {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let got: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(got, expected);
                let mut out = serde_json::to_vec(&reply).unwrap();
                out.push(b'\n');
                (&stream).write_all(&out).unwrap();
            }
            let _ = std::fs::remove_dir_all(dir);
        });

        let client = LauncherClient::with_socket(path);
        assert_eq!(client.apply_theme("dark", None).unwrap(), None);
        assert_eq!(client.apply_theme("dark", Some("nightwatch.png")).unwrap(), None);
        assert_eq!(client.set_background("dark", "nightwatch.png").unwrap(), None);
        assert_eq!(
            client.cycle_background().unwrap().as_deref(),
            Some("Theme applied. Check Foot settings.")
        );
        let audio = client.set_volume(140).unwrap();
        assert_eq!(audio.volume, 100);
        assert_eq!(audio.sink_name, "Speakers");
        client.power_action(PowerAct::Sleep).unwrap();
        let (tx, rx) = crate::channel::channel();
        client.open_terminal(CompositorClient::disconnected(), tx.clone());
        assert!(matches!(rx.recv_blocking(), Ok(Event::TerminalLaunch(Ok(())))));
        assert!(client.open_url("file:///tmp/login".into()).is_err());
        client
            .open_url("https://example.org/login?scope=one&state=two".into())
            .unwrap();
        assert!(client.pick_files_for_draft(false).unwrap().is_empty());
        assert_eq!(
            client.pick_files_for_draft(true).unwrap(),
            [PathBuf::from("/docs/a.txt")]
        );
        client.open_folder(
            7,
            wire::FolderLaunch {
                app: wire::FolderApp::Files,
                path: "/docs".into(),
                identity: crowbar_protocol::lever::DirectoryIdentity("1:3".into()),
            },
            CompositorClient::disconnected(),
            tx,
        );
        assert!(
            matches!(rx.recv_blocking(), Ok(Event::FolderLaunch(7, Err(message))) if message.contains("Folder moved"))
        );

        peer.join().unwrap();
    }

    #[test]
    fn launcher_client_surfaces_errors_and_rejects_oversized_or_malformed_replies() {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let base = std::env::temp_dir();
        let root = if base.as_os_str().len() > 48 {
            PathBuf::from("/tmp")
        } else {
            base
        };
        let dir = root.join(format!(
            "crowbaros-launcher-err-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launcher.sock");
        let listener = UnixListener::bind(&path).unwrap();

        let peer = std::thread::spawn(move || {
            {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                (&stream)
                    .write_all(b"{\"ok\":false,\"error\":\"theme not found\"}\n")
                    .unwrap();
            }
            {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                (&stream).write_all(b"{not-json\n").unwrap();
            }
            {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let huge = vec![b'a'; MAX_REPLY_BYTES + 64];
                let _ = (&stream).write_all(&huge);
            }
            let _ = std::fs::remove_dir_all(dir);
        });

        let client = LauncherClient::with_socket(path);
        let err = client.apply_theme("missing", None).unwrap_err();
        assert!(err.to_string().contains("theme not found"), "{err}");

        assert!(client.cycle_background().is_err());
        let err = client.power_action(PowerAct::Restart).unwrap_err();
        assert!(err.contains("Invalid launcher service response"), "{err}");

        peer.join().unwrap();
    }

    fn snapshot(prefs: Value, wallpaper: Value) -> Value {
        json!({
            "ok": true, "revision": 4, "preferences": prefs,
            "active": crowbar_theme::ActiveTheme::fallback(), "themes": [], "wallpaper": wallpaper
        })
    }

    #[test]
    fn launcher_client_reads_the_picture_header_before_requesting_its_pixels() {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let base = std::env::temp_dir();
        let root = if base.as_os_str().len() > 48 {
            PathBuf::from("/tmp")
        } else {
            base
        };
        let dir = root.join(format!(
            "crowbaros-launcher-wp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launcher.sock");
        let listener = UnixListener::bind(&path).unwrap();

        let bytes = crowbar_theme::wallpaper::Origin::Bundled
            .encode(1, 1, [9; 16], &[1, 2, 3, 255])
            .unwrap();
        let original = OriginalArtwork {
            family: "ember".into(),
            theme_id: "ember-daylight".into(),
            file: "ash-isle.webp".into(),
        };
        let expected_original = original.clone();
        let (info, _) = crowbar_theme::wallpaper::decode(&bytes).unwrap();
        let expected_info = info.clone();
        let peer = std::thread::spawn(move || {
            let mut ops = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                let op = req["op"].as_str().unwrap().to_string();
                let reply = match op.as_str() {
                    "appearance" => snapshot(json!(Preferences::default()), json!(info)),
                    "wallpaper_pixels" => {
                        assert_eq!(req["revision"], info.revision);
                        json!({"ok": true, "bytes": bytes.len(), "original": original})
                    }
                    other => panic!("unexpected op {other}"),
                };
                ops.push(op);
                let mut raw = serde_json::to_vec(&reply).unwrap();
                raw.push(b'\n');
                if reply.get("bytes").is_some() {
                    raw.extend_from_slice(&bytes);
                }
                (&stream).write_all(&raw).unwrap();
            }
            let _ = std::fs::remove_dir_all(dir);
            ops
        });

        let client = LauncherClient::with_socket(path);
        let got_info = client.appearance().unwrap().wallpaper.unwrap();
        assert_eq!(got_info, expected_info);
        let got = crate::wallpaper::load(|r| client.wallpaper_pixels(r), Some(&got_info), None)
            .unwrap()
            .unwrap();
        assert_eq!(got.original, Some(expected_original));
        assert_eq!(got.image.as_bytes(0).unwrap()[..4], [3, 2, 1, 255]);
        assert_eq!(peer.join().unwrap(), ["appearance", "wallpaper_pixels"]);
    }

    #[test]
    fn the_persons_entries_and_only_whole_square_icons_come_back() {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = PathBuf::from("/tmp").join(format!(
            "crowbaros-launcher-entries-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launcher.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let encode = |bytes: &[u8]| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
        let whole = encode(&[7; ICON_EDGE * ICON_EDGE * 4]);
        let short = encode(&[7; 16]);
        let peer = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                json!({"op": "launcher_entries"})
            );
            let reply = json!({"ok": true, "omitted": 0, "deferred": 3, "entries": [{
                "id": "mine.desktop", "path": "/home/alex/.local/share/applications/mine.desktop",
                "text": "[Desktop Entry]\n",
            }, {"id": "gone.desktop", "hidden": true}], "icons": {
                "mine": {"width": 48, "height": 48, "rgba": whole},
                "short": {"width": 48, "height": 48, "rgba": short},
                "wide": {"width": 96, "height": 24, "rgba": whole},
                "junk": {"width": 48, "height": 48, "rgba": "%%%"},
            }, "offers": [{
                "name": "zed", "title": "Zed", "line": "Fast code editor", "words": "ide", "icon": "catalog:zed", "plate": true,
            }], "removable": ["mine.desktop"]});
            let mut out = serde_json::to_vec(&reply).unwrap();
            out.push(b'\n');
            (&stream).write_all(&out).unwrap();
            let _ = std::fs::remove_dir_all(dir);
        });
        let got = LauncherClient::with_socket(path).launcher_entries().unwrap();
        peer.join().unwrap();
        assert_eq!(
            got.entries,
            [
                PersonEntry {
                    id: "mine.desktop".into(),
                    path: "/home/alex/.local/share/applications/mine.desktop".into(),
                    text: "[Desktop Entry]\n".into(),
                    hidden: false,
                },
                PersonEntry {
                    id: "gone.desktop".into(),
                    hidden: true,
                    ..Default::default()
                }
            ]
        );
        assert_eq!(got.deferred, 3);
        assert_eq!(got.software.offers[0].title, "Zed");
        assert!(got.software.removable.contains("mine.desktop"));
        assert_eq!(got.icons.keys().collect::<Vec<_>>(), ["mine"]);
        assert_eq!(got.icons["mine"].len(), ICON_EDGE * ICON_EDGE * 4);
    }

    type Asked = std::thread::JoinHandle<Vec<(Value, Vec<u8>)>>;

    fn answering(replies: Vec<Vec<u8>>) -> (LauncherClient, Asked) {
        use std::io::Read;
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = PathBuf::from("/tmp").join(format!(
            "crowbaros-launcher-replies-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launcher.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let asked = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for reply in replies {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let mut followed = vec![0; request["bytes"].as_u64().unwrap_or(0) as usize];
                reader.read_exact(&mut followed).unwrap();
                (&stream).write_all(&reply).unwrap();
                asked.push((request, followed));
            }
            let _ = std::fs::remove_dir_all(dir);
            asked
        });
        (LauncherClient::with_socket(path), asked)
    }

    fn line(reply: Value) -> Vec<u8> {
        format!("{reply}\n").into_bytes()
    }

    fn told<T>(result: Result<T>) -> std::result::Result<T, String> {
        result.map_err(|error| error.to_string())
    }

    #[test]
    fn launcher_history_retries_a_dropped_connection_before_flushing_startup_choices() {
        let (client, asked) = answering(vec![
            vec![],
            line(json!({"ok":true,"entries":[{"id":"earlier","last_used":1,"millionths":1_000_000}]})),
            line(json!({"ok":true})),
        ]);
        let (loaded, received) = crate::channel::channel();
        let mut history = usage::History::start(client, loaded);
        history.record(usage::Choice::new("foot.desktop", ""));
        history.restore(received.recv_blocking().unwrap());
        let entries = history.usage.entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "foot.desktop");
        assert_eq!(entries[0].weight(entries[0].last_used).to_bits(), 1_f64.to_bits());
        assert_eq!(entries[1].id, "earlier");
        drop(history);
        let asked = asked.join().unwrap();
        assert_eq!(asked[0].0, json!({"op":"launcher_usage"}));
        assert_eq!(asked[1].0, asked[0].0);
        assert_eq!(asked[2].0, json!({"op":"record_launcher_use","id":"foot.desktop"}));
    }

    #[test]
    fn a_refused_read_allows_the_next_choice_to_repair_saved_history() {
        let (client, asked) = answering(vec![
            line(json!({"ok":false,"error":"Invalid launcher history"})),
            line(json!({"ok":true})),
        ]);
        let (loaded, received) = crate::channel::channel();
        let mut history = usage::History::start(client, loaded);
        history.restore(received.recv_blocking().unwrap());
        assert!(history.usage.entries().is_empty());
        history.record(usage::Choice::new("foot.desktop", ""));
        drop(history);
        let asked = asked.join().unwrap();
        assert_eq!(asked[1].0, json!({"op":"record_launcher_use","id":"foot.desktop"}));
    }

    #[test]
    fn launcher_usage_loads_and_records_only_the_selected_key() {
        let (client, asked) = answering(vec![
            line(json!({"ok":true, "entries":[]})),
            line(json!({"ok":true})),
            line(json!({"ok":true})),
        ]);
        let (loaded, received) = crate::channel::channel();
        let mut history = usage::History::start(client, loaded);
        history.record(usage::Choice::new("foot.desktop", " TERM "));
        history.restore(received.recv_blocking().unwrap());
        history.record(usage::Choice::new("foot.desktop", "a private multiword query"));
        assert_eq!(history.usage.entries().len(), 2);
        drop(history);
        let asked = asked.join().unwrap();
        assert_eq!(asked[0].0, json!({"op":"launcher_usage"}));
        assert_eq!(
            asked[1].0,
            json!({"op":"record_launcher_use","id":"foot.desktop","query":"term"})
        );
        assert_eq!(asked[2].0, json!({"op":"record_launcher_use","id":"foot.desktop"}));
        let (client, asked) = answering(vec![line(json!({"ok":true, "entries":[{"id":"invalid"}]}))]);
        assert!(client.launcher_usage().is_err());
        asked.join().unwrap();
    }

    #[test]
    fn a_switcher_rejects_another_design_bad_sizes_and_invalid_catalog_hints() {
        let key = switcher::PictureKey {
            id: "nord".into(),
            background: "coast.png".into(),
            design: [1; 32],
        };
        let tile = json!({
            "ok":true,"background":"coast.png","design":key.design,"digest":([2u8;32].to_vec()),
            "width":1,"height":1,"rgba":"AQID/w=="
        });
        let valid = json!({
            "id":"nord","design":key.design,"favorite":true,"recent_rank":1,
            "background":"coast.png"
        });
        let bad_pictures = [
            ("width", json!(385)),
            ("height", json!(217)),
            ("width", json!(0)),
            ("rgba", json!("AAAA")),
            ("background", json!("other.png")),
            ("design", json!([7u8; 32].to_vec())),
        ];
        let mut replies = Vec::new();
        for (field, value) in &bad_pictures {
            let mut broken = tile.clone();
            broken[*field] = value.clone();
            replies.push(line(broken));
        }
        replies.push(line(tile));
        let invalid = [
            ("id", json!("..")),
            ("background", json!("../coast.png")),
            ("recent_rank", json!(31)),
        ];
        for (field, value) in &invalid {
            let mut bad = valid.clone();
            bad[*field] = value.clone();
            replies.push(line(json!({"ok":true,"revision":2,"choices":[bad]})));
        }
        replies.push(line(json!({"ok":true,"revision":2,"choices":[valid,valid]})));
        replies.push(line(json!({"ok":true,"revision":2,"choices":[valid]})));
        let (client, asked) = answering(replies);
        for (field, _) in bad_pictures {
            assert!(client.theme_thumbnail(&key).is_err(), "{field}");
        }
        assert_eq!(client.theme_thumbnail(&key).unwrap().digest, [2; 32]);
        for (field, _) in invalid {
            assert!(client.browse_themes().is_err(), "{field}");
        }
        assert!(client.browse_themes().is_err());
        assert_eq!(client.browse_themes().unwrap().choices[0].id, "nord");
        assert_eq!(asked.join().unwrap().len(), 12);
    }

    #[test]
    fn quick_status_takes_what_a_reply_says_and_treats_the_rest_as_absent() {
        let audio = |volume: u32, sink_name: &str| AudioQuickState {
            available: true,
            volume,
            sink_name: sink_name.into(),
            ..Default::default()
        };
        let cases = [
            (line(json!({"ok": true})), QuickStatus::default()),
            (
                line(json!({"ok": true, "audio": null, "wifi": [], "bluetooth": "on", "brightness": 80})),
                QuickStatus::default(),
            ),
            (
                line(json!({
                    "ok": true,
                    "audio": {"available": "yes", "volume": 70},
                    "wifi": {"available": 1, "powered": true},
                    "bluetooth": {"powered": true},
                    "brightness": {"available": null, "percent": 80},
                })),
                QuickStatus::default(),
            ),
            (
                line(json!({
                    "ok": true,
                    "audio": [true, 70, false, "Speakers", true, true],
                    "wifi": [true, true, "StudioWifi", "/net/connman/iwd/0/3"],
                    "bluetooth": [true, true, "/org/bluez/hci0"],
                    "brightness": [true, 80, "amdgpu_bl0"],
                })),
                QuickStatus::default(),
            ),
            (
                line(json!({
                    "ok": true,
                    "audio": {"available": true},
                    "wifi": {"available": true},
                    "bluetooth": {"available": true},
                    "brightness": {"available": true},
                })),
                QuickStatus {
                    audio: audio(0, "Audio Output"),
                    wifi: WifiQuickState {
                        available: true,
                        powered: false,
                        ssid: None,
                    },
                    bluetooth: BluetoothQuickState {
                        available: true,
                        powered: false,
                    },
                    transfer: Default::default(),
                    brightness: BrightnessState {
                        available: true,
                        percent: 50,
                    },
                    display_scale: Default::default(),
                    text_size: None,
                },
            ),
            (
                line(json!({
                    "ok": true,
                    "audio": {
                        "available": true, "volume": "loud", "muted": 1, "sink_name": 7,
                        "mic_available": null, "mic_muted": "no",
                    },
                    "wifi": {"available": true, "powered": "on", "ssid": 7, "device_path": 3},
                    "bluetooth": {"available": true, "powered": 1, "adapter_path": null},
                    "brightness": {"available": true, "percent": "bright", "device": 9},
                })),
                QuickStatus {
                    audio: audio(0, "Audio Output"),
                    wifi: WifiQuickState {
                        available: true,
                        powered: false,
                        ssid: None,
                    },
                    bluetooth: BluetoothQuickState {
                        available: true,
                        powered: false,
                    },
                    transfer: Default::default(),
                    brightness: BrightnessState {
                        available: true,
                        percent: 50,
                    },
                    display_scale: Default::default(),
                    text_size: None,
                },
            ),
            (
                line(json!({
                    "ok": true,
                    "audio": {
                        "available": true, "volume": 250, "muted": true, "sink_name": "  ",
                        "mic_available": true, "mic_muted": true, "balance": 0.5,
                    },
                    "wifi": {"available": true, "powered": true, "ssid": null, "device_path": "/net/connman/iwd/0/3"},
                    "bluetooth": {"available": true, "powered": true, "adapter_path": "/org/bluez/hci0"},
                    "brightness": {"available": true, "percent": 2, "device": "amdgpu_bl0"},
                    "battery": {"available": false},
                })),
                QuickStatus {
                    audio: AudioQuickState {
                        available: true,
                        volume: 100,
                        muted: true,
                        sink_name: "Audio Output".into(),
                        mic_available: true,
                        mic_muted: true,
                    },
                    wifi: WifiQuickState {
                        available: true,
                        powered: true,
                        ssid: None,
                    },
                    bluetooth: BluetoothQuickState {
                        available: true,
                        powered: true,
                    },
                    transfer: Default::default(),
                    brightness: BrightnessState {
                        available: true,
                        percent: 5,
                    },
                    display_scale: Default::default(),
                    text_size: None,
                },
            ),
            (
                line(json!({
                    "ok": true,
                    "audio": {"available": true, "volume": 4_294_967_297_u64, "sink_name": "Speakers"},
                    "wifi": {"available": true, "ssid": "StudioWifi"},
                    "brightness": {"available": true, "percent": 4_294_967_376_u64},
                })),
                QuickStatus {
                    audio: audio(1, "Speakers"),
                    wifi: WifiQuickState {
                        available: true,
                        powered: false,
                        ssid: Some("StudioWifi".into()),
                    },
                    bluetooth: BluetoothQuickState::default(),
                    transfer: Default::default(),
                    brightness: BrightnessState {
                        available: true,
                        percent: 80,
                    },
                    display_scale: Default::default(),
                    text_size: None,
                },
            ),
            (
                line(json!({
                    "ok": true,
                    "audio": {"available": true, "volume": 70.5},
                    "brightness": {"available": true, "percent": -3},
                })),
                QuickStatus {
                    audio: audio(0, "Audio Output"),
                    brightness: BrightnessState {
                        available: true,
                        percent: 50,
                    },
                    ..Default::default()
                },
            ),
        ];
        let errors = [
            line(json!({"ok": false, "error": "no", "audio": {"available": true, "volume": 70}})),
            line(json!({"ok": "true", "audio": {"available": true, "volume": 70}})),
            b"{not-json\n".to_vec(),
            b"{\"ok\":true}".to_vec(),
        ];
        let (client, asked) = answering(
            cases
                .iter()
                .map(|(reply, _)| reply.clone())
                .chain(errors.iter().cloned())
                .collect(),
        );
        for (reply, status) in cases {
            assert_eq!(client.quick_status(), Ok(status), "{}", String::from_utf8_lossy(&reply));
        }
        for reply in errors {
            assert!(client.quick_status().is_err(), "{}", String::from_utf8_lossy(&reply));
        }
        for (request, _) in asked.join().unwrap() {
            assert_eq!(request, json!({"op": "quick_status"}));
        }
    }

    #[test]
    fn each_quick_control_reads_its_part_of_a_reply_and_reports_a_refusal_as_before() {
        let replies = vec![
            line(json!({"ok": true})),
            line(
                json!({"ok": true, "audio": {"available": true, "volume": 35, "muted": true, "sink_name": "Speakers"}}),
            ),
            line(json!({"ok": true, "audio": {"available": true, "mic_available": true, "mic_muted": true}})),
            line(json!({"ok": true, "audio": 7})),
            line(json!({"ok": true})),
            line(json!({"ok": true, "brightness": {"available": true, "percent": 65, "device": "amdgpu_bl0"}})),
            line(json!({"ok": true, "wifi": {"available": true, "powered": true, "ssid": "StudioWifi"}})),
            line(json!({"ok": true})),
            line(json!({"ok": true, "bluetooth": {"available": true, "powered": true}})),
            line(json!({"ok": true, "wifi": {"available": true, "powered": true}})),
            line(json!({"ok": false, "error": "Could not set volume"})),
            line(json!({"ok": false, "error": {"code": 5}})),
            line(json!({"ok": false})),
            line(json!(["ok", true])),
            line(json!({"ok": 1, "error": 5})),
            line(json!({"error": "No Wi-Fi adapter detected"})),
            line(json!(null)),
            b"{\"ok\":true}".to_vec(),
        ];
        let (client, asked) = answering(replies);
        assert_eq!(client.set_volume(40), Ok(AudioQuickState::default()));
        assert_eq!(
            client.step_volume(-5),
            Ok(AudioQuickState {
                available: true,
                volume: 35,
                muted: true,
                sink_name: "Speakers".into(),
                mic_available: false,
                mic_muted: false,
            })
        );
        assert_eq!(
            client.toggle_mic_mute(),
            Ok(AudioQuickState {
                available: true,
                mic_available: true,
                mic_muted: true,
                ..Default::default()
            })
        );
        assert_eq!(client.toggle_mute(), Ok(AudioQuickState::default()));
        assert_eq!(client.set_brightness(1), Ok(BrightnessState::default()));
        assert_eq!(
            client.step_brightness(-15),
            Ok(BrightnessState {
                available: true,
                percent: 65
            })
        );
        assert_eq!(
            client.set_wifi_power(true),
            Ok(WifiQuickState {
                available: true,
                powered: true,
                ssid: Some("StudioWifi".into())
            })
        );
        assert_eq!(client.set_wifi_power(false), Ok(WifiQuickState::default()));
        assert_eq!(
            client.set_bluetooth_power(true),
            Ok(BluetoothQuickState {
                available: true,
                powered: true
            })
        );
        assert_eq!(client.set_bluetooth_power(false), Ok(BluetoothQuickState::default()));
        assert_eq!(
            client.set_volume(50),
            Err("Launcher service: \"Could not set volume\"".to_string())
        );
        assert_eq!(client.toggle_mute(), Err("Launcher service: {\"code\":5}".to_string()));
        assert_eq!(
            client.power_action(PowerAct::Restart),
            Err("Launcher service: null".to_string())
        );
        assert_eq!(
            client.power_action(PowerAct::Off),
            Err("Launcher service: null".to_string())
        );
        assert_eq!(client.step_brightness(5), Err("Launcher service: 5".to_string()));
        assert_eq!(
            client.set_wifi_power(true),
            Err("Launcher service: \"No Wi-Fi adapter detected\"".to_string())
        );
        assert_eq!(
            client.set_bluetooth_power(true),
            Err("Launcher service: null".to_string())
        );
        assert_eq!(
            client.power_action(PowerAct::Sleep),
            Err("Invalid launcher service response".to_string())
        );
        let asked: Vec<Value> = asked.join().unwrap().into_iter().map(|(request, _)| request).collect();
        assert_eq!(asked[0], json!({"op": "set_volume", "percent": 40}));
        assert_eq!(asked[4], json!({"op": "set_brightness", "percent": 5}));
        assert_eq!(asked[17], json!({"op": "power", "action": "suspend"}));
    }

    #[test]
    fn saved_preferences_and_places_come_back_as_the_reply_holds_them() {
        let saved = json!({"schema_version": 1, "layout": "gb", "repeat": {"delay": 250.5}});
        let mut other_version = snapshot(json!({}), Value::Null);
        other_version["active"]["schema_version"] = json!(2);
        let replies = vec![
            line(json!({"ok": true, "preferences": saved})),
            line(json!({"ok": true, "preferences": null})),
            line(json!({"ok": true})),
            line(json!({"ok": false, "error": "Preferences exceed 64 KiB"})),
            line(json!({"ok": true, "place": {"fraction": null, "popped": true}})),
            line(json!({"ok": true, "place": null})),
            line(json!({"ok": true})),
            line(json!({"ok": true, "place": 7})),
            line(json!({"ok": true, "pins": {"pins": ["foot.desktop"]}})),
            line(json!({"ok": true, "pins": null})),
            line(json!({"ok": true})),
            line(json!({"ok": true, "pins": "foot.desktop"})),
            line(snapshot(json!({"reduced_motion": false}), Value::Null)),
            line(other_version),
            line(snapshot(Value::Null, Value::Null)),
            line(json!({"ok": true})),
            line(snapshot(json!({"reduced_motion": "no"}), Value::Null)),
            line(json!({"ok": false, "error": "no"})),
        ];
        let (client, asked) = answering(replies);
        assert_eq!(told(client.saved_preferences("input")), Ok(saved));
        assert_eq!(told(client.saved_preferences("power")), Ok(Value::Null));
        assert_eq!(told(client.saved_preferences("input")), Ok(Value::Null));
        assert_eq!(
            told(client.saved_preferences("power")),
            Err("Launcher service: \"Preferences exceed 64 KiB\"".to_string())
        );
        assert_eq!(
            told(client.saved_preferences("display")),
            Err("No saved display preferences".to_string())
        );
        assert_eq!(
            told(client.drawer_place()),
            Ok(json!({"fraction": null, "popped": true}))
        );
        assert_eq!(told(client.drawer_place()), Ok(Value::Null));
        assert_eq!(told(client.drawer_place()), Ok(Value::Null));
        assert_eq!(told(client.drawer_place()), Ok(json!(7)));
        assert_eq!(told(client.dock_pins()), Ok(Some(json!({"pins": ["foot.desktop"]}))));
        assert_eq!(told(client.dock_pins()), Ok(None));
        assert_eq!(told(client.dock_pins()), Ok(None));
        assert_eq!(told(client.dock_pins()), Ok(Some(json!("foot.desktop"))));
        assert_eq!(
            client.appearance().unwrap().preferences,
            Preferences {
                reduced_motion: false,
                ..Preferences::default()
            }
        );
        for _ in 0..5 {
            assert!(client.appearance().is_err());
        }
        let asked: Vec<Value> = asked.join().unwrap().into_iter().map(|(request, _)| request).collect();
        assert_eq!(asked[0], json!({"op": "input_preferences"}));
        assert_eq!(asked[1], json!({"op": "power_preferences"}));
        assert_eq!(asked[4], json!({"op": "drawer_place"}));
        assert_eq!(asked[8], json!({"op": "dock_pins"}));
        assert_eq!(asked[12], json!({"op": "appearance"}));
    }

    #[test]
    fn entries_themes_and_wallpaper_are_refused_where_a_reply_lacks_what_they_need() {
        let nord = crowbar_theme::builtin::nord();
        let active = crowbar_theme::ActiveTheme::from_theme(&nord, None);
        let icon = json!({"width": 48, "height": 48, "rgba": ""});
        let info = json!({"revision": "ab".repeat(16), "width": 2, "height": 1});
        let appearance = |fields: Value| {
            let mut reply = json!({"ok": true, "revision": 1, "preferences": Preferences::default()});
            reply
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            line(reply)
        };
        let header = |info| line(snapshot(json!(Preferences::default()), info));
        let replies = vec![
            line(json!({"ok": true, "entries": [], "icons": {}})),
            line(json!({"ok": true, "entries": [], "icons": {}, "omitted": "none", "deferred": null, "more": 1})),
            line(json!({"ok": true, "icons": {}})),
            line(json!({"ok": true, "entries": []})),
            line(json!({"ok": true, "entries": [{"hidden": true}], "icons": {}})),
            line(json!({"ok": true, "entries": [{"id": "a.desktop", "hidden": "yes"}], "icons": {}})),
            line(json!({"ok": true, "entries": [7], "icons": {}})),
            line(json!({"ok": true, "entries": [], "icons": {"a": {"width": 48, "height": 48}}})),
            line(json!({"ok": true, "entries": [], "icons": {"a": {"width": -1, "height": 48, "rgba": ""}}})),
            line(json!({"ok": true, "entries": [], "icons": {"a": 7}})),
            line(json!({"ok": true, "entries": [["a.desktop", "/a", "text", true]], "icons": {"a": [48, 48, ""]}})),
            line(
                json!({"ok": true, "entries": [], "icons": {"a": icon, "b": {"width": 1_099_511_627_776_u64, "height": 48, "rgba": ""}}}),
            ),
            line(json!({"ok": false, "error": "The person's launcher entries cannot be read"})),
            appearance(json!({"active": active, "themes": [nord], "wallpaper": null, "extra": 1})),
            appearance(json!({"themes": [nord], "wallpaper": null})),
            appearance(json!({"active": active, "wallpaper": null})),
            appearance(json!({"active": active, "themes": [{"id": "x"}], "wallpaper": null})),
            header(info.clone()),
            header(Value::Null),
            appearance(json!({"active": active, "themes": []})),
            header(json!({"revision": "ab", "width": 2})),
            header(json!(5)),
            header(json!({"revision": "ab", "width": 2, "height": 1, "depth": 8})),
            line(json!({"ok": true, "data": "AAAA"})),
            line(json!({"ok": true, "bytes": "4"})),
            line(json!({"ok": true, "bytes": 0})),
            line(json!({"ok": true, "bytes": 40})),
            line(json!({"ok": true, "bytes": 16777249})),
            line(json!({"ok": false, "error": "No custom wallpaper is saved"})),
        ];
        let (client, asked) = answering(replies);
        let entries =
            |client: &LauncherClient| told(client.launcher_entries()).map(|got| (got.entries, got.icons.len()));
        assert_eq!(entries(&client), Ok((Vec::new(), 0)));
        assert_eq!(entries(&client), Ok((Vec::new(), 0)));
        assert_eq!(entries(&client), Err("missing field `entries`".to_string()));
        assert_eq!(entries(&client), Err("missing field `icons`".to_string()));
        assert_eq!(entries(&client), Err("missing field `id`".to_string()));
        assert_eq!(
            entries(&client),
            Err("invalid type: string \"yes\", expected a boolean".to_string())
        );
        assert_eq!(
            entries(&client),
            Err("invalid type: integer `7`, expected struct PersonEntry".to_string())
        );
        assert_eq!(entries(&client), Err("missing field `rgba`".to_string()));
        assert_eq!(
            entries(&client),
            Err("invalid value: integer `-1`, expected usize".to_string())
        );
        assert_eq!(
            entries(&client),
            Err("invalid type: integer `7`, expected struct WireIcon".to_string())
        );
        assert_eq!(
            entries(&client),
            Ok((
                vec![PersonEntry {
                    id: "a.desktop".into(),
                    path: "/a".into(),
                    text: "text".into(),
                    hidden: true,
                }],
                0
            ))
        );
        assert_eq!(entries(&client), Ok((Vec::new(), 0)));
        assert_eq!(
            entries(&client),
            Err("Launcher service: \"The person's launcher entries cannot be read\"".to_string())
        );

        assert_eq!(
            told(client.appearance().map(|s| s.catalog)),
            Ok(ThemeCatalog {
                active_in_catalog: false,
                active,
                themes: vec![crowbar_theme::Theme { builtin: false, ..nord }],
                shipped_backgrounds: Vec::new(),
                original_family: None,
                lock_original_family: None,
            })
        );
        assert_eq!(
            told(client.appearance().map(|s| s.catalog)),
            Err("missing field `active`".to_string())
        );
        assert_eq!(
            told(client.appearance().map(|s| s.catalog)),
            Err("missing field `themes`".to_string())
        );
        assert_eq!(
            told(client.appearance().map(|s| s.catalog)),
            Err("missing field `name`".to_string())
        );

        let whole = crowbar_theme::wallpaper::Info {
            revision: "ab".repeat(16),
            width: 2,
            height: 1,
            origin: crowbar_theme::wallpaper::Origin::Ambiguous,
            reduced_from: None,
        };
        assert_eq!(told(client.appearance().map(|s| s.wallpaper)), Ok(Some(whole)));
        assert_eq!(told(client.appearance().map(|s| s.wallpaper)), Ok(None));
        assert_eq!(
            told(client.appearance().map(|s| s.wallpaper)),
            Err("missing field `wallpaper`".to_string())
        );
        assert_eq!(
            told(client.appearance().map(|s| s.wallpaper)),
            Err("missing field `height`".to_string())
        );
        assert_eq!(
            told(client.appearance().map(|s| s.wallpaper)),
            Err("invalid type: integer `5`, expected struct Info".to_string())
        );
        assert_eq!(
            told(client.appearance().map(|s| s.wallpaper)),
            Ok(Some(crowbar_theme::wallpaper::Info {
                revision: "ab".into(),
                width: 2,
                height: 1,
                origin: crowbar_theme::wallpaper::Origin::Ambiguous,
                reduced_from: None,
            }))
        );

        let expected = serde_json::from_value(info).unwrap();
        let read = || told(crate::wallpaper::load(|r| client.wallpaper_pixels(r), Some(&expected), None).map(|_| ()));
        for _ in 0..5 {
            assert!(read().is_err());
        }
        assert_eq!(read(), Err("Launcher service: \"No custom wallpaper is saved\"".into()));
        assert_eq!(asked.join().unwrap().len(), 29);
    }

    #[test]
    fn a_screenshot_goes_as_one_line_and_its_bytes_and_its_reply_is_read_as_before() {
        let png = b"\x89PNG\r\n\x1a\nnot a real image".to_vec();
        let replies = vec![
            line(json!({"ok": true, "name": "screenshot-20261204-132244.png"})),
            b"{\"ok\":true,\"name\":\"screenshot-20261204-132245.png\"}".to_vec(),
            line(json!({"ok": true, "name": "screenshot-20261204-132244.png", "path": "/elsewhere"})),
            line(json!({"ok": true, "name": "../notes.png"})),
            line(json!({"ok": true, "name": 7})),
            line(json!({"ok": true})),
            line(json!({"ok": false, "error": "No space left on device"})),
            line(json!({"ok": false})),
            line(json!(["ok"])),
            b"{not-json\n".to_vec(),
            Vec::new(),
        ];
        let (client, asked) = answering(replies);
        assert_eq!(
            told(client.save_screenshot(&png)),
            Ok("screenshot-20261204-132244.png".to_string())
        );
        assert_eq!(
            told(client.save_screenshot(&png)),
            Ok("screenshot-20261204-132245.png".to_string())
        );
        assert_eq!(
            told(client.save_screenshot(&png)),
            Ok("screenshot-20261204-132244.png".to_string())
        );
        for _ in 0..3 {
            assert_eq!(
                told(client.save_screenshot(&png)),
                Err("Invalid screenshot filename".to_string())
            );
        }
        assert_eq!(
            told(client.save_screenshot(&png)),
            Err("Could not save screenshot: \"No space left on device\"".to_string())
        );
        for _ in 0..2 {
            assert_eq!(
                told(client.save_screenshot(&png)),
                Err("Could not save screenshot: null".to_string())
            );
        }
        assert_eq!(
            told(client.save_screenshot(&png)),
            Err("key must be a string at line 1 column 2".to_string())
        );
        assert_eq!(
            told(client.save_screenshot(&png)),
            Err("EOF while parsing a value at line 1 column 0".to_string())
        );
        for (request, followed) in asked.join().unwrap() {
            assert_eq!(request["op"], "save_screenshot");
            assert_eq!(request["bytes"], png.len());
            assert_eq!(request.as_object().unwrap().len(), 3);
            let stamp = request["stamp"].as_str().unwrap();
            assert_eq!(stamp.len(), 15, "{stamp}");
            assert_eq!(followed, png);
        }
    }

    #[test]
    fn with_no_launcher_service_a_screenshot_is_neither_saved_nor_opened() {
        let client = LauncherClient::default();
        assert_eq!(
            told(client.save_screenshot(b"\x89PNG\r\n\x1a\n")),
            Err("No launcher service".to_string())
        );
        assert_eq!(
            told(client.open_screenshot("screenshot-20261204-132244.png")),
            Err("No launcher service".to_string())
        );
        assert_eq!(
            told(client.open_screenshot("../notes.png")),
            Err("Invalid screenshot filename".to_string())
        );
    }

    #[test]
    fn recovery_accepts_only_a_committed_embedded_dark_receipt() {
        let (client, asked) = answering(vec![
            line(json!({"ok":true, "theme_id":"nullkeel-dark", "revision":0})),
            line(json!({"ok":true, "theme_id":"nord", "revision":4})),
            line(json!({"ok":false, "error":"cannot save"})),
            line(json!({"ok":false, "error":{"revision":"4","message":"unverified"}})),
            line(json!({"ok":false, "error":{"revision":4,"message":"Locked."}})),
            line(json!({"ok":true, "theme_id":"nullkeel-dark", "revision":5, "notice":"Check Foot."})),
        ]);
        for _ in 0..4 {
            assert_eq!(client.reset_appearance().unwrap_err().revision, None);
        }
        let refusal = client.reset_appearance().unwrap_err();
        assert_eq!(refusal.message, "Locked.");
        assert_eq!(refusal.revision, Some(4));
        let saved = client.reset_appearance().unwrap();
        assert_eq!(saved.revision, 5);
        assert_eq!(saved.notice.as_deref(), Some("Check Foot."));
        assert_eq!(asked.join().unwrap().len(), 6);
    }

    #[test]
    fn theme_replies_require_the_committed_id_and_a_saved_revision() {
        let (client, asked) = answering(vec![
            line(json!({"ok":true})),
            line(json!({"ok":true, "theme_id":"nord", "revision":0})),
            line(json!({"ok":true, "theme_id":"tokyo-night", "revision":2})),
            line(json!({"ok":true, "theme_id":"../private", "revision":3})),
        ]);
        assert!(client.apply_theme("nord", None).is_err());
        assert!(client.cycle_background().is_err());
        assert!(client.apply_theme("nord", None).is_err());
        assert!(client.cycle_background().is_err());
        assert_eq!(asked.join().unwrap().len(), 4);
    }

    #[test]
    fn the_switcher_can_pick_ember_from_the_complete_original_catalog() {
        let system = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../libs/crowbar-theme");
        let store = crowbar_theme::ThemeStore::new(system.join("empty-account"), system);
        let mut active = store.load_active();
        active.background_path = None;
        let listing = Reply::Accepted(Appearance {
            trial_sequence: None,
            requires_receipt: false,
            revision: 0,
            preferences: Preferences::default(),
            catalog: ThemeCatalog {
                active_in_catalog: true,
                active,
                themes: store.list_themes(),
                shipped_backgrounds: Vec::new(),
                original_family: None,
                lock_original_family: None,
            },
            wallpaper: None,
            lock_wallpaper: None,
        })
        .to_value();
        let (client, asked) = answering(vec![
            line(listing),
            line(json!({"ok": true, "theme_id":"ember", "revision":1})),
        ]);
        let catalog = client.appearance().unwrap().catalog;
        let ember = catalog.themes.iter().find(|theme| theme.name == "Ember").unwrap();
        assert_eq!(ember.backgrounds.first().unwrap(), "open-vein.webp");
        assert_eq!(ember.colors.accent, 0xff632b);
        assert!(catalog.themes.iter().all(|theme| theme.root_dir.is_none()));
        client.apply_theme(&ember.id, None).unwrap();
        let requests = asked.join().unwrap();
        assert_eq!(requests[0].0, json!({"op":"appearance"}));
        assert_eq!(requests[1].0, json!({"op":"apply_theme","id":"ember"}));
    }

    #[test]
    fn the_shell_reads_the_catalog_id_and_wallpaper_origin_through_the_launcher() {
        use crowbar_theme::wallpaper;

        for case in crowbar_theme::saved_appearance_fixtures::cases() {
            let header = case
                .pixels
                .as_ref()
                .map(|bytes| wallpaper::read_header(&bytes[..wallpaper::HEADER_LEN], bytes.len() as u64).unwrap());
            let (client, asked) = answering(vec![line(json!({
                "ok": true, "revision": 4, "preferences": case.preferences,
                "active": case.active, "themes": [], "shipped_backgrounds": case.shipped_backgrounds, "wallpaper": header
            }))]);
            let saved = client.appearance().unwrap();
            let catalog = saved.catalog;
            let identity = catalog
                .active
                .identity(saved.wallpaper.as_ref(), &catalog.shipped_backgrounds);
            assert_eq!(identity, case.expected, "{}", case.name);
            assert_eq!(identity.selected_background(), case.selected, "{}", case.name);
            let requests = asked.join().unwrap();
            assert_eq!(requests[0].0, json!({"op": "appearance"}));
        }
    }

    #[test]
    fn malformed_appearance_replies_are_refused() {
        let invalid = [
            json!([]),
            json!("dark"),
            json!({"reduced_motion": "yes"}),
            json!({"text_size": 900}),
            json!({"icons": {"treatment": "unknown"}}),
        ];
        let replies = invalid
            .iter()
            .map(|value| line(snapshot(value.clone(), Value::Null)))
            .collect();
        let (client, asked) = answering(replies);
        for value in invalid {
            assert!(client.appearance().is_err(), "{value}");
        }
        asked.join().unwrap();
    }

    #[test]
    fn with_no_launcher_service_what_is_saved_is_refused() {
        let client = LauncherClient::default();
        for read in [
            told(client.launcher_entries()).map(drop),
            told(client.saved_preferences("input")).map(drop),
            told(client.saved_preferences("power")).map(drop),
            told(client.appearance()).map(drop),
        ] {
            assert_eq!(read, Err("No launcher service".to_string()));
        }
    }

    #[test]
    fn transfer_status_and_discoverability_use_the_launcher_relay() {
        let (client, asked) = answering(vec![
            line(json!({"ok": true, "available": true, "discoverable": false})),
            line(json!({"ok": true, "available": true, "discoverable": true})),
        ]);
        assert_eq!(
            client.transfer_status(),
            Ok(crate::quick_status::TransferQuickState {
                available: true,
                discoverable: false,
            })
        );
        assert_eq!(
            client.set_transfer_discoverable(true),
            Ok(crate::quick_status::TransferQuickState {
                available: true,
                discoverable: true,
            })
        );
        let requests = asked.join().unwrap();
        assert_eq!(requests[0].0, json!({"op": "transfer_status"}));
        assert_eq!(
            requests[1].0,
            json!({"op": "set_transfer_discoverable", "discoverable": true})
        );
    }

    #[test]
    fn quick_settings_and_the_drawer_use_the_settings_desktop_entries_and_page_uris() {
        use crowbar_protocol::settings::{SettingsApp, StudioSettingsPage};
        let (client, asked) = answering(vec![line(json!({"ok":true})); 4]);
        let (tx, rx) = crate::channel::channel();
        for page in [None, Some(StudioSettingsPage::Appearance)] {
            client.launch_studio_settings(page, CompositorClient::disconnected(), tx.clone());
            assert!(matches!(rx.recv_blocking(), Ok(Event::SettingsLaunch(Ok(())))));
        }
        for page in [None, Some("projects/books")] {
            client.launch_lever_settings(page, CompositorClient::disconnected(), tx.clone());
            assert!(matches!(rx.recv_blocking(), Ok(Event::SettingsLaunch(Ok(())))));
        }
        let studio = SettingsApp::StudioSettings.desktop_path();
        let lever = SettingsApp::LeverSettings.desktop_path();
        let requests = asked.join().unwrap();
        assert_eq!(requests[0].0, json!({"op":"launch","desktop":studio}));
        assert_eq!(
            requests[1].0,
            json!({"op":"launch","desktop":studio,"args":["crowbar-studio-settings://appearance"]})
        );
        assert_eq!(requests[2].0, json!({"op":"launch","desktop":lever}));
        assert_eq!(
            requests[3].0,
            json!({"op":"launch","desktop":lever,"args":["crowbar-lever-settings://projects/books"]})
        );
    }

    #[test]
    fn lever_settings_is_launched_from_the_desktop_entry_named_after_the_app_id_fulcrum_knows_it_by() {
        let known: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/app-ids/app-ids.json"
        )))
        .unwrap();
        assert_eq!(
            LEVER_SETTINGS_DESKTOP,
            format!("/usr/share/applications/{}.desktop", known["lever-settings"])
        );
    }
}
