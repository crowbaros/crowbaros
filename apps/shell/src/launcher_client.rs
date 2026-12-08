// SPDX-License-Identifier: MIT
//! Typed client for Base's launcher service (`CROWBAR_LAUNCH_SOCKET`), which
//! runs as the person's account and takes requests from the shell's UID alone
//! (ADR 0032, ADR 0038). It writes the requests `crowbar_protocol::launcher`
//! defines, which the launcher service reads.

use anyhow::{Context, Result, bail};
use crowbar_ipc::line::{LineError, line_exchange_with_timeouts};
use crowbar_protocol::launcher::{
    MAX_ENTRIES_REPLY_BYTES, MAX_REPLY_BYTES, MAX_THEMES_REPLY_BYTES, PowerAction, Request, SOCKET_ENV,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use crate::appearance::{Preferences, ThemeCatalog};
use crate::compositor::CompositorClient;
use crate::events::{Event, Sender};
use crate::quick_settings::{
    AudioQuickState, BluetoothQuickState, BrightnessState, QuickStatus, WifiQuickState, clamp_brightness_percent,
    clamp_volume_percent, parse_audio, parse_bluetooth, parse_brightness, parse_quick_status, parse_wifi,
};

/// Base's desktop entry that opens OpenCode's sign-in in foot.
pub(crate) const AGENT_SIGN_IN_DESKTOP: &str = "/usr/share/applications/com.crowbaros.AgentSignIn.desktop";
pub(crate) const LEVER_SETTINGS_DESKTOP: &str = "/usr/share/applications/com.crowbaros.LeverSettings.desktop";
/// Base's desktop entry for Theme Studio.
pub(crate) const THEME_STUDIO_DESKTOP: &str = "/usr/share/applications/com.crowbaros.ThemeStudio.desktop";

/// Each icon the launcher service draws is a square this many pixels on a
/// side.
pub(crate) const ICON_EDGE: usize = crowbar_protocol::launcher::ICON_EDGE as usize;

/// One of the person's launcher entries, as the launcher service read it.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub(crate) struct PersonEntry {
    /// Its file name, which is its ID.
    pub(crate) id: String,
    /// Its full path, by which the launcher service starts it. None for a hidden one.
    #[serde(default)]
    pub(crate) path: PathBuf,
    /// Its text. None for a hidden one.
    #[serde(default)]
    pub(crate) text: String,
    /// Whether the launcher does not list it: it is hidden, kept from display,
    /// or its `TryExec` program is not on the person's `PATH`. It still takes
    /// the place of a system entry of its ID.
    #[serde(default)]
    pub(crate) hidden: bool,
}

/// The person's launcher entries, and the icons launcher entries name, drawn.
#[derive(Clone, Debug, Default)]
pub(crate) struct PersonEntries {
    pub(crate) entries: Vec<PersonEntry>,
    /// Each icon's straight RGBA pixels, `ICON_EDGE` on a side, by the
    /// `Icon=` value that names it.
    pub(crate) icons: HashMap<String, Arc<Vec<u8>>>,
}

#[derive(serde::Deserialize)]
struct WireIcon {
    width: usize,
    height: usize,
    rgba: String,
}

#[derive(serde::Deserialize)]
struct WireEntries {
    entries: Vec<PersonEntry>,
    icons: HashMap<String, WireIcon>,
}

fn person_entries(reply: Value) -> Result<PersonEntries> {
    let wire: WireEntries = serde_json::from_value(reply)?;
    let icons = wire
        .icons
        .into_iter()
        .filter_map(|(name, icon)| {
            let rgba = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, icon.rgba).ok()?;
            let square = icon.width == ICON_EDGE && icon.height == ICON_EDGE;
            (square && rgba.len() == ICON_EDGE * ICON_EDGE * 4).then(|| (name, Arc::new(rgba)))
        })
        .collect();
    Ok(PersonEntries {
        entries: wire.entries,
        icons,
    })
}

/// Typed client for Base's launcher socket. Cheap to clone and injectable in
/// tests without mutating process environment variables.
#[derive(Clone, Debug, Default)]
pub(crate) struct LauncherClient {
    socket: Option<PathBuf>,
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

    pub(crate) fn is_configured(&self) -> bool {
        self.socket.is_some()
    }

    fn request(&self, request: &Request) -> Result<Value> {
        self.request_bounded(request, MAX_REPLY_BYTES)
    }

    fn request_bounded(&self, request: &Request, max_bytes: usize) -> Result<Value> {
        let path = self.socket.as_deref().context("No launcher service")?;
        let reply: Value = line_exchange_with_timeouts(
            path,
            request,
            max_bytes,
            Duration::from_secs(10),
            Duration::from_secs(2),
        )
        .map_err(|err| match err {
            LineError::Oversized { .. } | LineError::Incomplete => {
                anyhow::anyhow!("Invalid launcher service response")
            }
            other => other.into(),
        })?;
        if reply["ok"] != true {
            bail!("Launcher service: {}", reply["error"]);
        }
        Ok(reply)
    }

    pub(crate) fn save_screenshot(&self, png: &[u8]) -> Result<String> {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::net::UnixStream;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let Some(path) = &self.socket else {
            let home = std::env::var_os("HOME").context("No home directory")?;
            return Ok(crowbar_fs::screenshot::save(
                Path::new(&home),
                &stamp,
                png.len() as u64,
                &mut &png[..],
            )?);
        };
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
        let reply: Value = serde_json::from_str(&line)?;
        if reply["ok"] != true {
            bail!("Could not save screenshot: {}", reply["error"]);
        }
        Ok(reply["name"]
            .as_str()
            .filter(|s| crowbar_fs::screenshot::valid_filename(s))
            .context("Invalid screenshot filename")?
            .to_owned())
    }

    pub(crate) fn open_screenshot(&self, name: &str) -> Result<()> {
        if !crowbar_fs::screenshot::valid_filename(name) {
            bail!("Invalid screenshot filename");
        }
        if self.is_configured() {
            self.request(&Request::OpenScreenshot { name: name.to_owned() })?;
        } else {
            let home = std::env::var_os("HOME").context("No home directory")?;
            Command::new("gio")
                .arg("open")
                .arg(Path::new(&home).join("Pictures/Screenshots").join(name))
                .spawn()?;
        }
        Ok(())
    }

    /// Reads the person's saved appearance preferences through the launcher
    /// socket on Base, or from `$XDG_CONFIG_HOME/crowbaros/appearance.json`
    /// in same-user development sessions.
    pub(crate) fn appearance(&self) -> Option<Preferences> {
        if self.is_configured() {
            let reply = self.request(&Request::Appearance {}).ok()?;
            let prefs: Preferences = serde_json::from_value(reply["preferences"].clone()).ok()?;
            return (prefs.schema_version == 1).then_some(prefs);
        }
        let path = crowbar_fs::crowbar_config_path("appearance.json").ok()?;
        let bytes = crowbar_fs::read_regular_bounded(&path, 65_536).ok()?;
        let p: Preferences = serde_json::from_slice(&bytes).ok()?;
        (p.schema_version == 1).then_some(p)
    }

    /// The person's launcher entries and the icons launcher entries name,
    /// through the launcher socket on Base. A same-user development session
    /// has none here: the catalog reads that account's own entries itself.
    pub(crate) fn launcher_entries(&self) -> Result<PersonEntries> {
        if !self.is_configured() {
            return Ok(PersonEntries::default());
        }
        person_entries(self.request_bounded(&Request::LauncherEntries {}, MAX_ENTRIES_REPLY_BYTES)?)
    }

    /// Reads the installed theme catalog and active theme through the launcher.
    pub(crate) fn themes(&self) -> Result<ThemeCatalog> {
        let reply = self.request_bounded(&Request::Themes {}, MAX_THEMES_REPLY_BYTES)?;
        Ok(serde_json::from_value(reply)?)
    }

    /// Reads the person's custom wallpaper header metadata through the launcher.
    pub(crate) fn wallpaper_info(&self) -> Result<Option<crowbar_theme::wallpaper::Info>> {
        let reply = self.request(&Request::WallpaperInfo {})?;
        Ok(serde_json::from_value(
            reply.get("wallpaper").context("Missing wallpaper preference")?.clone(),
        )?)
    }

    /// Reads the person's base64-encoded custom wallpaper payload for `revision`.
    pub(crate) fn wallpaper_data(&self, revision: &str) -> Result<String> {
        let reply = self.request_bounded(
            &Request::WallpaperData {
                revision: revision.to_owned(),
            },
            crowbar_theme::wallpaper::MAX_DATA_REPLY_BYTES,
        )?;
        Ok(reply["data"].as_str().context("Missing wallpaper pixels")?.to_string())
    }

    /// Applies an installed theme (and optional named background).
    pub(crate) fn apply_theme(&self, id: &str, background: Option<&str>) -> Result<()> {
        self.request(&Request::ApplyTheme {
            id: id.to_owned(),
            background: background.map(str::to_owned),
        })
        .map(drop)
    }

    /// Cycles to the next background of the active theme.
    pub(crate) fn cycle_background(&self) -> Result<()> {
        self.request(&Request::CycleBackground {}).map(drop)
    }

    /// Launches a `.desktop` entry synchronously through Base's launcher
    /// service via `crowbar-actions` (ADR 0049).
    pub(crate) fn launch_desktop_sync(&self, desktop: &str) -> Result<()> {
        let socket = self.socket.as_deref().context("No launcher service")?;
        crowbar_actions::apps::launch_desktop_at(socket, Path::new(desktop), &[])
            .map_err(|e| anyhow::anyhow!("Launcher service: {}", e.message))
    }

    /// Where the person left the Agent's surface, as the launcher service
    /// has it saved: null when nothing is.
    pub(crate) fn drawer_place(&self) -> Result<Value> {
        let reply = self.request(&Request::DrawerPlace {})?;
        Ok(reply["place"].clone())
    }

    /// Saves where the person left the Agent's surface with their other
    /// preferences: the drawer's width as a part of its display's, or none
    /// for a third, and whether the surface is a window.
    pub(crate) fn save_drawer_place(&self, fraction: Option<f64>, popped: bool) -> Result<()> {
        self.request(&Request::SaveDrawerPlace { fraction, popped }).map(drop)
    }

    /// The apps the person keeps in the dock, as the launcher service has
    /// them saved: `{"pins": [...]}`, or none when nothing is.
    pub(crate) fn dock_pins(&self) -> Result<Option<Value>> {
        let reply = self.request(&Request::DockPins {})?;
        Ok(Some(reply["pins"].clone()).filter(|pins| !pins.is_null()))
    }

    /// Saves the apps the person keeps in the dock, by launcher entry ID.
    pub(crate) fn save_dock_pins(&self, pins: &[String]) -> Result<()> {
        self.request(&Request::SaveDockPins { pins: pins.to_vec() }).map(drop)
    }

    /// Reads a saved preference document (`"input"` or `"power"`).
    pub(crate) fn saved_preferences(&self, kind: &str) -> Result<Value> {
        let request = match kind {
            "input" => Request::InputPreferences {},
            "power" => Request::PowerPreferences {},
            _ => bail!("No saved {kind} preferences"),
        };
        let reply = self.request(&request)?;
        Ok(reply["preferences"].clone())
    }

    /// Fetches Quick Settings hardware status (defaults to unavailable on error).
    pub(crate) fn quick_status(&self) -> QuickStatus {
        match self.request(&Request::QuickStatus {}) {
            Ok(reply) => parse_quick_status(&reply),
            Err(_) => QuickStatus::default(),
        }
    }

    pub(crate) fn set_volume(&self, percent: u32) -> Result<AudioQuickState, String> {
        let clamped = clamp_volume_percent(percent);
        let reply = self
            .request(&Request::SetVolume {
                percent: u64::from(clamped),
            })
            .map_err(|e| e.to_string())?;
        Ok(parse_audio(&reply["audio"]))
    }

    pub(crate) fn step_volume(&self, delta: i32) -> Result<AudioQuickState, String> {
        let reply = self
            .request(&Request::StepVolume {
                delta: i64::from(delta),
            })
            .map_err(|e| e.to_string())?;
        Ok(parse_audio(&reply["audio"]))
    }

    pub(crate) fn toggle_mute(&self) -> Result<AudioQuickState, String> {
        let reply = self.request(&Request::ToggleMute {}).map_err(|e| e.to_string())?;
        Ok(parse_audio(&reply["audio"]))
    }

    pub(crate) fn toggle_mic_mute(&self) -> Result<AudioQuickState, String> {
        let reply = self.request(&Request::ToggleMicMute {}).map_err(|e| e.to_string())?;
        Ok(parse_audio(&reply["audio"]))
    }

    pub(crate) fn set_brightness(&self, percent: u32) -> Result<BrightnessState, String> {
        let clamped = clamp_brightness_percent(percent);
        let reply = self
            .request(&Request::SetBrightness {
                percent: u64::from(clamped),
            })
            .map_err(|e| e.to_string())?;
        Ok(parse_brightness(&reply["brightness"]))
    }

    pub(crate) fn step_brightness(&self, delta: i32) -> Result<BrightnessState, String> {
        let reply = self
            .request(&Request::StepBrightness {
                delta: i64::from(delta),
            })
            .map_err(|e| e.to_string())?;
        Ok(parse_brightness(&reply["brightness"]))
    }

    pub(crate) fn set_wifi_power(&self, powered: bool) -> Result<WifiQuickState, String> {
        let reply = self
            .request(&Request::SetWifiPower { powered })
            .map_err(|e| e.to_string())?;
        Ok(parse_wifi(&reply["wifi"]))
    }

    pub(crate) fn set_bluetooth_power(&self, powered: bool) -> Result<BluetoothQuickState, String> {
        let reply = self
            .request(&Request::SetBluetoothPower { powered })
            .map_err(|e| e.to_string())?;
        Ok(parse_bluetooth(&reply["bluetooth"]))
    }

    pub(crate) fn power_action(&self, action: PowerAction) -> Result<(), String> {
        self.request(&Request::Power { action })
            .map(drop)
            .map_err(|e| e.to_string())
    }

    fn launch_desktop_async(
        &self,
        path: PathBuf,
        args: Vec<String>,
        compositor: CompositorClient,
        tx: Sender,
        wrap: fn(Result<(), String>) -> Event,
    ) {
        let client = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = compositor.launching() {
                log::warn!("Launching: {e}");
            }
            let result = (|| -> Result<()> {
                if let Some(socket) = client.socket.as_deref() {
                    crowbar_actions::apps::launch_desktop_at(socket, &path, &args)
                        .map_err(|e| anyhow::anyhow!("Launcher service: {}", e.message))?;
                    return Ok(());
                }
                let mut child = launcher_command(&path, &args)
                    .current_dir(std::env::var_os("HOME").context("HOME is required to launch applications")?)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .context("Could not start the desktop launcher")?;
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    if let Some(s) = child.try_wait()? {
                        if s.success() {
                            return Ok(());
                        }
                        bail!("The application could not start. Try again or check its installation.")
                    }
                    if Instant::now() > deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        bail!("The application did not respond. Try again.")
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            })();
            let _ = tx.send(wrap(result.map_err(|e| e.to_string())));
        });
    }

    pub(crate) fn launch(&self, path: PathBuf, compositor: CompositorClient, tx: Sender) {
        self.launch_desktop_async(path, Vec::new(), compositor, tx, Event::Launch);
    }

    /// Opens Base's sign-in desktop entry through the launcher service, as any app.
    pub(crate) fn launch_agent_sign_in(&self, compositor: CompositorClient, tx: Sender) {
        self.launch_desktop_async(
            PathBuf::from(AGENT_SIGN_IN_DESKTOP),
            Vec::new(),
            compositor,
            tx,
            Event::AgentLaunch,
        );
    }

    /// Opens Lever Settings through the launcher service, optionally targeting a page.
    pub(crate) fn launch_lever_settings(&self, page: Option<&str>, compositor: CompositorClient, tx: Sender) {
        let args = page
            .map(|p| vec![format!("crowbar-lever-settings://{p}")])
            .unwrap_or_default();
        self.launch_desktop_async(
            PathBuf::from(LEVER_SETTINGS_DESKTOP),
            args,
            compositor,
            tx,
            Event::SettingsLaunch,
        );
    }
}

/// The command that starts the application behind a `.desktop` file when no
/// Base launcher socket is configured.
///
/// The descriptors of the shell's channels to the compositor are
/// close-on-exec, so the program cannot use them. The variables that name
/// them are removed as well, so it does not mistake some other descriptor
/// for one.
fn launcher_command(path: &Path, args: &[String]) -> Command {
    let mut command = Command::new("/usr/bin/systemd-run");
    command
        .args([
            "--user",
            "--scope",
            "--collect",
            "--quiet",
            "--expand-environment=no",
            "/usr/bin/gio",
            "launch",
        ])
        .arg(path)
        .args(args)
        .env_remove("CROWBAR_SHELL_CONTROL_FD")
        .env_remove("WAYLAND_SOCKET");
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    /// A program the shell starts must not learn where the shell's own
    /// channels to the compositor are.
    #[test]
    fn a_launched_program_is_not_given_the_shells_channels() {
        let command = launcher_command(Path::new("/usr/share/applications/x.desktop"), &[]);

        let removed: Vec<_> = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        assert!(removed.contains(&"CROWBAR_SHELL_CONTROL_FD".to_string()), "{removed:?}");
        assert!(removed.contains(&"WAYLAND_SOCKET".to_string()), "{removed:?}");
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
                (json!({"op":"apply_theme","id":"dark"}), json!({"ok":true})),
                (
                    json!({"op":"apply_theme","id":"dark","background":"nightwatch.png"}),
                    json!({"ok":true}),
                ),
                (json!({"op":"cycle_background"}), json!({"ok":true})),
                (
                    json!({"op":"set_volume","percent":100}),
                    json!({"ok":true,"audio":{"available":true,"volume":100,"muted":false,"sink_name":"Speakers","mic_available":false,"mic_muted":false}}),
                ),
                (json!({"op":"power","action":"suspend"}), json!({"ok":true})),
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
        client.apply_theme("dark", None).unwrap();
        client.apply_theme("dark", Some("nightwatch.png")).unwrap();
        client.cycle_background().unwrap();
        let audio = client.set_volume(140).unwrap();
        assert_eq!(audio.volume, 100);
        assert_eq!(audio.sink_name, "Speakers");
        client.power_action(PowerAction::Suspend).unwrap();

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
        let err = client.power_action(PowerAction::Reboot).unwrap_err();
        assert!(err.contains("Invalid launcher service response"), "{err}");

        peer.join().unwrap();
    }

    #[test]
    fn launcher_client_wallpaper_info_and_data_use_typed_wire_ops() {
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

        let bytes = crowbar_theme::wallpaper::encode(1, 1, [9; 16], &[1, 2, 3, 255]).unwrap();
        let (info, _) = crowbar_theme::wallpaper::decode(&bytes).unwrap();
        let expected_info = info.clone();
        let expected_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes);
        let server_b64 = expected_b64.clone();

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
                    "wallpaper_info" => json!({"ok": true, "wallpaper": info}),
                    "wallpaper_data" => {
                        assert_eq!(req["revision"], info.revision);
                        json!({"ok": true, "data": server_b64})
                    }
                    other => panic!("unexpected op {other}"),
                };
                ops.push(op);
                let mut raw = serde_json::to_vec(&reply).unwrap();
                raw.push(b'\n');
                (&stream).write_all(&raw).unwrap();
            }
            let _ = std::fs::remove_dir_all(dir);
            ops
        });

        let client = LauncherClient::with_socket(path);
        let got_info = client.wallpaper_info().unwrap().unwrap();
        assert_eq!(got_info, expected_info);
        let got_data = client.wallpaper_data(&got_info.revision).unwrap();
        assert_eq!(got_data, expected_b64);
        assert_eq!(peer.join().unwrap(), ["wallpaper_info", "wallpaper_data"]);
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
            let reply = json!({"ok": true, "omitted": 0, "entries": [{
                "id": "mine.desktop", "path": "/home/alex/.local/share/applications/mine.desktop",
                "text": "[Desktop Entry]\n",
            }, {"id": "gone.desktop", "hidden": true}], "icons": {
                "mine": {"width": 48, "height": 48, "rgba": whole},
                "short": {"width": 48, "height": 48, "rgba": short},
                "wide": {"width": 96, "height": 24, "rgba": whole},
                "junk": {"width": 48, "height": 48, "rgba": "%%%"},
            }});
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
        assert_eq!(got.icons.keys().collect::<Vec<_>>(), ["mine"]);
        assert_eq!(got.icons["mine"].len(), ICON_EDGE * ICON_EDGE * 4);
        assert!(LauncherClient::default().launcher_entries().unwrap().entries.is_empty());
    }
}
