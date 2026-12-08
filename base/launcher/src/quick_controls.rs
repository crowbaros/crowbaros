//! Quick controls served to the shell: PipeWire audio (`wpctl`), Wi-Fi (`iwd`),
//! Bluetooth (`bluez`), display backlight (`/sys/class/backlight`), and the
//! machine's power acts (`power restart`, `power off`, `power sleep`), which
//! go to Base's root helper as the person and wait for the person's yes at
//! Fulcrum's ask (ADR 0054). Every subprocess call and power act goes through
//! `CommandRunner` and every backlight read/write goes through
//! `backlight_root`.

use super::CommandRunner;
use super::app::person_tool;
use crate::sys::Account;
use crowbar_actions::power::PowerAct;
use crowbar_protocol::launcher::{
    AudioReply, AudioStatus, BluetoothReply, BluetoothStatus, BrightnessStatus, PowerAction, QuickStatus, Reply,
    WifiReply, WifiStatus,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) const BACKLIGHT_ROOT: &str = "/sys/class/backlight";

/// The OS action the shell's word names.
pub(super) fn power_act(action: PowerAction) -> PowerAct {
    match action {
        PowerAction::Suspend => PowerAct::Sleep,
        PowerAction::Reboot => PowerAct::Restart,
        PowerAction::Poweroff => PowerAct::Off,
    }
}

pub(super) fn parse_wpctl_volume(raw: &str) -> Option<(u32, bool)> {
    let rest = raw.trim().strip_prefix("Volume:")?.trim();
    let muted = rest.contains("[MUTED]");
    let num: f32 = rest.split_whitespace().next()?.parse().ok()?;
    if !num.is_finite() || num < 0.0 {
        return None;
    }
    Some(((num * 100.0).round().clamp(0.0, 150.0) as u32, muted))
}

pub(super) fn parse_default_sink_name(status: &str) -> Option<String> {
    let mut in_audio = false;
    let mut in_sinks = false;
    for line in status.lines() {
        let plain = line.trim();
        if plain == "Audio" {
            in_audio = true;
            continue;
        }
        if plain == "Video" || plain == "Settings" {
            break;
        }
        if !in_audio {
            continue;
        }
        let stripped = line
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '├' | '└' | '─' | '|' | '-' | '`'));
        if stripped.starts_with("Sinks:") {
            in_sinks = true;
            continue;
        }
        if stripped.starts_with("Sources:")
            || stripped.starts_with("Devices:")
            || stripped.starts_with("Filters:")
            || stripped.starts_with("Streams:")
        {
            in_sinks = false;
            continue;
        }
        if in_sinks
            && let Some(after_star) = stripped.strip_prefix('*')
            && let Some((_, after_id)) = after_star.trim_start().split_once('.')
            && let Some((name_part, _)) = after_id.trim().rsplit_once("[vol:")
        {
            let name = name_part.trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

pub(super) fn query_audio(person: &Account, runner: &mut dyn CommandRunner) -> AudioStatus {
    let mut sink_cmd = person_tool("/usr/bin/wpctl", person);
    sink_cmd.args(["get-volume", "@DEFAULT_AUDIO_SINK@"]);
    let Ok(out) = runner.output(&mut sink_cmd) else {
        return AudioStatus::unavailable();
    };
    if !out.success {
        return AudioStatus::unavailable();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let Some((volume, muted)) = parse_wpctl_volume(&stdout) else {
        return AudioStatus::unavailable();
    };
    let mut status_cmd = person_tool("/usr/bin/wpctl", person);
    status_cmd.arg("status");
    let sink_name = runner
        .output(&mut status_cmd)
        .ok()
        .filter(|o| o.success)
        .and_then(|o| parse_default_sink_name(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_else(|| "Audio Output".into());
    let mut mic_cmd = person_tool("/usr/bin/wpctl", person);
    mic_cmd.args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"]);
    let (mic_available, mic_muted) = runner
        .output(&mut mic_cmd)
        .ok()
        .filter(|o| o.success)
        .and_then(|o| parse_wpctl_volume(&String::from_utf8_lossy(&o.stdout)))
        .map(|(_, m)| (true, m))
        .unwrap_or((false, false));
    AudioStatus::available(volume, muted, sink_name, mic_available, mic_muted)
}

fn audio_reply(person: &Account, runner: &mut dyn CommandRunner) -> Value {
    let audio = query_audio(person, runner);
    Reply::Accepted(AudioReply { audio }).to_value()
}

fn write_sink_volume(
    person: &Account,
    percent: u64,
    error_message: &str,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    let clamped = percent.min(100);
    let formatted = format!("{:.2}", clamped as f32 / 100.0);
    let mut cmd = person_tool("/usr/bin/wpctl", person);
    cmd.args(["set-volume", "@DEFAULT_AUDIO_SINK@", &formatted]);
    let out = runner.output(&mut cmd)?;
    if !out.success {
        return Err(error_message.into());
    }
    Ok(audio_reply(person, runner))
}

pub(super) fn set_volume(person: &Account, percent: u64, runner: &mut dyn CommandRunner) -> Result<Value, String> {
    write_sink_volume(person, percent, "Could not set volume", runner)
}

pub(super) fn step_volume(person: &Account, delta: i64, runner: &mut dyn CommandRunner) -> Result<Value, String> {
    let clamped_delta = delta.clamp(-25, 25);
    let current = query_audio(person, runner).volume.unwrap_or(50) as i64;
    let next = (current + clamped_delta).clamp(0, 100) as u64;
    write_sink_volume(person, next, "Could not adjust volume", runner)
}

pub(super) fn toggle_mute(person: &Account, runner: &mut dyn CommandRunner) -> Result<Value, String> {
    let mut cmd = person_tool("/usr/bin/wpctl", person);
    cmd.args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
    let out = runner.output(&mut cmd)?;
    if !out.success {
        return Err("Could not toggle mute".into());
    }
    Ok(audio_reply(person, runner))
}

pub(super) fn toggle_mic_mute(person: &Account, runner: &mut dyn CommandRunner) -> Result<Value, String> {
    let mut cmd = person_tool("/usr/bin/wpctl", person);
    cmd.args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"]);
    let out = runner.output(&mut cmd)?;
    if !out.success {
        return Err("Could not toggle microphone mute".into());
    }
    Ok(audio_reply(person, runner))
}

fn parse_dbus_objects_for_iface(raw: &str, target_iface: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();
    let mut current_path: Option<String> = None;
    let mut current_block = String::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("object path \"")
            && let Some(path) = rest.strip_suffix('"')
        {
            if let Some(prev) = current_path.take()
                && current_block.contains(target_iface)
            {
                results.push((prev, std::mem::take(&mut current_block)));
            } else {
                current_block.clear();
            }
            current_path = Some(path.to_string());
        } else if current_path.is_some() {
            current_block.push_str(trimmed);
            current_block.push('\n');
        }
    }
    if let Some(prev) = current_path
        && current_block.contains(target_iface)
    {
        results.push((prev, current_block));
    }
    results
}

fn extract_dbus_bool(block: &str, key: &str) -> Option<bool> {
    let needle = format!("string \"{key}\"");
    let mut lines = block.lines();
    while let Some(line) = lines.next() {
        if line.contains(&needle)
            && let Some(val_line) = lines.next()
        {
            if val_line.contains("boolean true") {
                return Some(true);
            }
            if val_line.contains("boolean false") {
                return Some(false);
            }
        }
    }
    None
}

fn extract_dbus_string(block: &str, key: &str) -> Option<String> {
    let needle = format!("string \"{key}\"");
    let mut lines = block.lines();
    while let Some(line) = lines.next() {
        if line.contains(&needle)
            && let Some(val_line) = lines.next()
            && let Some(start) = val_line.find("string \"")
        {
            let rest = &val_line[start + 8..];
            if let Some(end) = rest.rfind('"') {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

pub(super) fn query_wifi(person: &Account, runner: &mut dyn CommandRunner) -> WifiStatus {
    let mut cmd = person_tool("/usr/bin/dbus-send", person);
    cmd.args([
        "--system",
        "--print-reply",
        "--dest=net.connman.iwd",
        "/",
        "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
    ]);
    let Ok(out) = runner.output(&mut cmd) else {
        return WifiStatus::unavailable();
    };
    if !out.success {
        return WifiStatus::unavailable();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let devices = parse_dbus_objects_for_iface(&text, "net.connman.iwd.Device");
    let Some((dev_path, dev_block)) = devices.into_iter().next() else {
        return WifiStatus::unavailable();
    };
    let powered = extract_dbus_bool(&dev_block, "Powered").unwrap_or(true);
    let connected_ssid = parse_dbus_objects_for_iface(&text, "net.connman.iwd.Network")
        .into_iter()
        .find(|(_, block)| extract_dbus_bool(block, "Connected") == Some(true))
        .and_then(|(_, block)| extract_dbus_string(&block, "Name"));
    WifiStatus::available(powered, connected_ssid, dev_path)
}

pub(super) fn query_bluetooth(person: &Account, runner: &mut dyn CommandRunner) -> BluetoothStatus {
    let mut cmd = person_tool("/usr/bin/dbus-send", person);
    cmd.args([
        "--system",
        "--print-reply",
        "--dest=org.bluez",
        "/",
        "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
    ]);
    let Ok(out) = runner.output(&mut cmd) else {
        return BluetoothStatus::unavailable();
    };
    if !out.success {
        return BluetoothStatus::unavailable();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let adapters = parse_dbus_objects_for_iface(&text, "org.bluez.Adapter1");
    let Some((adapter_path, block)) = adapters.into_iter().next() else {
        return BluetoothStatus::unavailable();
    };
    let powered = extract_dbus_bool(&block, "Powered").unwrap_or(false);
    BluetoothStatus::available(powered, adapter_path)
}

fn set_dbus_bool_property(
    person: &Account,
    runner: &mut dyn CommandRunner,
    dest: &str,
    path: &str,
    iface: &str,
    prop: &str,
    value: bool,
) -> Result<(), String> {
    if !path.starts_with('/')
        || path.contains("..")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_'))
    {
        return Err("Invalid D-Bus object path".into());
    }
    let mut cmd = person_tool("/usr/bin/dbus-send", person);
    cmd.args([
        "--system",
        "--print-reply",
        &format!("--dest={dest}"),
        path,
        "org.freedesktop.DBus.Properties.Set",
        &format!("string:{iface}"),
        &format!("string:{prop}"),
        &format!("variant:boolean:{value}"),
    ]);
    let out = runner.output(&mut cmd)?;
    if out.success {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub(super) fn set_wifi_power(person: &Account, powered: bool, runner: &mut dyn CommandRunner) -> Result<Value, String> {
    let wifi = query_wifi(person, runner);
    let path = wifi.device_path.as_deref().ok_or("No Wi-Fi adapter detected")?;
    set_dbus_bool_property(
        person,
        runner,
        "net.connman.iwd",
        path,
        "net.connman.iwd.Device",
        "Powered",
        powered,
    )?;
    let wifi = query_wifi(person, runner);
    Ok(Reply::Accepted(WifiReply { wifi }).to_value())
}

pub(super) fn set_bluetooth_power(
    person: &Account,
    powered: bool,
    runner: &mut dyn CommandRunner,
) -> Result<Value, String> {
    let bt = query_bluetooth(person, runner);
    let path = bt.adapter_path.as_deref().ok_or("No Bluetooth adapter detected")?;
    set_dbus_bool_property(
        person,
        runner,
        "org.bluez",
        path,
        "org.bluez.Adapter1",
        "Powered",
        powered,
    )?;
    let bluetooth = query_bluetooth(person, runner);
    Ok(Reply::Accepted(BluetoothReply { bluetooth }).to_value())
}

fn read_backlight_dir(base: &Path) -> Option<(PathBuf, u32, u32)> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("brightness").is_file() && p.join("max_brightness").is_file())
        .collect();
    entries.sort();
    let dir = entries.into_iter().next()?;
    let cur: u32 = std::fs::read_to_string(dir.join("brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let max: u32 = std::fs::read_to_string(dir.join("max_brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    if max == 0 {
        return None;
    }
    Some((dir, cur.min(max), max))
}

pub(super) fn query_brightness_in(base: &Path) -> BrightnessStatus {
    let Some((dir, cur, max)) = read_backlight_dir(base) else {
        return BrightnessStatus::unavailable();
    };
    let percent = ((cur as f64 / max as f64) * 100.0).round().clamp(0.0, 100.0) as u32;
    let device = dir.file_name().and_then(|n| n.to_str()).unwrap_or("backlight");
    BrightnessStatus::available(percent, device.to_string())
}

pub(super) fn set_brightness_in(base: &Path, percent: u32) -> Result<BrightnessStatus, String> {
    let Some((dir, _, max)) = read_backlight_dir(base) else {
        return Err("No backlight device available".into());
    };
    let clamped = percent.clamp(5, 100);
    let raw = (((clamped as f64 / 100.0) * max as f64).round() as u32).clamp(1, max);
    std::fs::write(dir.join("brightness"), format!("{raw}\n"))
        .map_err(|e| format!("Could not adjust display brightness: {e}"))?;
    Ok(query_brightness_in(base))
}

pub(super) fn step_brightness_in(base: &Path, delta: i64) -> Result<BrightnessStatus, String> {
    let current = query_brightness_in(base)
        .percent
        .ok_or("No backlight device available")? as i64;
    let next = (current + delta.clamp(-25, 25)).clamp(5, 100) as u32;
    set_brightness_in(base, next)
}

pub(super) fn quick_status(person: &Account, backlight_root: &Path, runner: &mut dyn CommandRunner) -> Value {
    Reply::Accepted(QuickStatus {
        audio: query_audio(person, runner),
        wifi: query_wifi(person, runner),
        bluetooth: query_bluetooth(person, runner),
        brightness: query_brightness_in(backlight_root),
    })
    .to_value()
}

/// Hands the power act to the runner, which asks the root helper and waits
/// for the person's answer apart from this request: the shell has closed
/// Quick Settings, and Fulcrum's ask is what the person sees next.
pub(super) fn run_power(action: PowerAction, runner: &mut dyn CommandRunner) -> Result<Value, String> {
    runner.power(action)?;
    Ok(crate::done())
}

/// Asks Base's root helper for the power act, as the person, on a thread of
/// its own, and logs how it ended: a no at the ask, or the act carried out.
pub(super) fn ask_root_helper(action: PowerAction) -> Result<(), String> {
    let act = power_act(action);
    std::thread::Builder::new()
        .name("power-act".into())
        .spawn(move || match crowbar_actions::power::run_act(act) {
            Ok(_) => eprintln!("crowbar-launcher: power {} carried out", act.name()),
            Err(e) => eprintln!("crowbar-launcher: power {} not carried out: {}", act.name(), e.message),
        })
        .map(drop)
        .map_err(|e| format!("Could not ask for power {}: {e}", act.name()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn query_brightness_in(base: &Path) -> Value {
        serde_json::to_value(super::query_brightness_in(base)).unwrap()
    }

    fn set_brightness_in(base: &Path, percent: u32) -> Result<Value, String> {
        super::set_brightness_in(base, percent).map(|brightness| serde_json::to_value(brightness).unwrap())
    }

    #[test]
    fn quick_settings_parsers_and_backlight_helpers() {
        assert_eq!(parse_wpctl_volume("Volume: 0.65\n"), Some((65, false)));
        assert_eq!(parse_wpctl_volume("Volume: 0.40 [MUTED]\n"), Some((40, true)));
        assert_eq!(parse_wpctl_volume("bad"), None);

        let status = "Audio\n ├─ Sinks:\n │  *   32. Dummy Output [vol: 1.00]\n ├─ Sources:\n";
        assert_eq!(parse_default_sink_name(status).as_deref(), Some("Dummy Output"));

        let dir = TempDir::new().unwrap();
        assert_eq!(query_brightness_in(dir.path())["available"], false);
        let bl = dir.path().join("intel_backlight");
        std::fs::create_dir_all(&bl).unwrap();
        std::fs::write(bl.join("max_brightness"), "200\n").unwrap();
        std::fs::write(bl.join("brightness"), "100\n").unwrap();
        let state = query_brightness_in(dir.path());
        assert_eq!(state["available"], true);
        assert_eq!(state["percent"], 50);
        let updated = set_brightness_in(dir.path(), 75).unwrap();
        assert_eq!(updated["percent"], 75);
        assert_eq!(std::fs::read_to_string(bl.join("brightness")).unwrap().trim(), "150");
    }

    macro_rules! wpctl_status_sample {
        ($name:literal) => {
            (
                $name,
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../libs/crowbar-actions/src/wpctl_status/samples/",
                    $name,
                    ".txt"
                )),
            )
        };
    }

    #[test]
    fn the_default_sinks_name_is_read_the_same_from_every_sample_of_wpctl_status() {
        let cases: [((&str, &str), Option<&str>); 20] = [
            (wpctl_status_sample!("dummy-output"), Some("Dummy Output")),
            (wpctl_status_sample!("two-sinks-two-sources"), Some("HD Audio Speaker")),
            (wpctl_status_sample!("sinks-only"), Some("Dummy Output")),
            (wpctl_status_sample!("full-status"), Some("USB Headset Analog Stereo")),
            (wpctl_status_sample!("no-default"), None),
            (wpctl_status_sample!("muted-rows"), Some("Built-in Audio Analog Stereo")),
            (wpctl_status_sample!("row-without-volume"), None),
            (
                wpctl_status_sample!("names-with-brackets-and-dots"),
                Some("USB Audio 2.0 [Rev. B] Analog Stereo"),
            ),
            (wpctl_status_sample!("empty-sections"), None),
            (
                wpctl_status_sample!("sources-before-sinks"),
                Some("Built-in Audio Analog Stereo"),
            ),
            (
                wpctl_status_sample!("trailing-whitespace"),
                Some("Built-in Audio Analog Stereo"),
            ),
            (wpctl_status_sample!("truncated-in-a-name"), None),
            (
                wpctl_status_sample!("truncated-in-a-volume"),
                Some("USB Headset Analog Stereo"),
            ),
            (
                wpctl_status_sample!("id-not-a-number"),
                Some("USB Headset Analog Stereo"),
            ),
            (
                wpctl_status_sample!("volumes-out-of-range"),
                Some("USB Headset Analog Stereo"),
            ),
            (wpctl_status_sample!("video-before-audio"), None),
            (wpctl_status_sample!("sinks-under-video"), None),
            (
                wpctl_status_sample!("audio-heading-twice"),
                Some("Built-in Audio Analog Stereo"),
            ),
            (wpctl_status_sample!("no-audio-heading"), None),
            (("empty", ""), None),
        ];
        for ((sample, text), expected) in cases {
            assert_eq!(parse_default_sink_name(text).as_deref(), expected, "{sample}");
        }
    }
}
