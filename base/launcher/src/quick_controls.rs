//! Quick controls served to the shell: PipeWire audio (`wpctl`), Wi-Fi (`iwd`),
//! Bluetooth (`bluez`), display backlight (`/sys/class/backlight`), and the
//! machine's power acts (`power restart`, `power off`, `power sleep`), which
//! go to Base's root helper as the person and wait for the person's yes at
//! Fulcrum's ask. Every subprocess call and power act goes through
//! `CommandRunner` and every backlight read/write goes through
//! `backlight_root`.

use super::CommandRunner;
use super::app::person_tool;
use crate::sys::Account;
use crowbar_actions::power::PowerAct;
use crowbar_actions::wpctl::status::{self as wpctl_status, StatusList, StatusTree};
use crowbar_actions::wpctl::{self, Node};
use crowbar_actions::{bluez, iwd};
use crowbar_protocol::launcher::{
    AudioReply, AudioStatus, BluetoothReply, BluetoothStatus, BrightnessStatus, QuickStatus, Reply, WifiReply,
    WifiStatus,
};
use crowbar_protocol::transfer::{self, Reply as TransferReply, Request as TransferRequest};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) const BACKLIGHT_ROOT: &str = "/sys/class/backlight";

const WPCTL: &str = wpctl::PROGRAM_PATH;

/// The highest level the shell sets the default sink to: 100 percent.
const SINK_VOLUME_CEILING: f32 = 1.0;

/// The highest percent the shell is told a volume is.
const VOLUME_PERCENT_CEILING: f32 = 150.0;

pub(super) fn parse_wpctl_volume(raw: &str) -> Option<(u32, bool)> {
    let volume = wpctl::read_volume(raw)?;
    Some((wpctl::level_percent(volume.level, VOLUME_PERCENT_CEILING), volume.muted))
}

pub(super) fn parse_default_sink_name(status: &str) -> Option<String> {
    let mut in_sinks = false;
    for section in wpctl_status::read(status) {
        if section.tree != StatusTree::Audio {
            break;
        }
        if let Some(list) = section.list {
            in_sinks = list == StatusList::Sinks;
        }
        if in_sinks && let Some(row) = section.rows.iter().find(|row| row.is_default && row.volume.is_some()) {
            return Some(row.name.to_string());
        }
    }
    None
}

pub(super) fn query_audio(person: &Account, runner: &mut dyn CommandRunner) -> AudioStatus {
    let mut sink_cmd = person_tool(WPCTL, person);
    sink_cmd.args(wpctl::get_volume_args(Node::DefaultSink));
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
    let mut status_cmd = person_tool(WPCTL, person);
    status_cmd.args(wpctl::status_args());
    let sink_name = runner
        .output(&mut status_cmd)
        .ok()
        .filter(|o| o.success)
        .and_then(|o| parse_default_sink_name(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_else(|| "Audio Output".into());
    let mut mic_cmd = person_tool(WPCTL, person);
    mic_cmd.args(wpctl::get_volume_args(Node::DefaultSource));
    let (mic_available, mic_muted) = runner
        .output(&mut mic_cmd)
        .ok()
        .filter(|o| o.success)
        .and_then(|o| parse_wpctl_volume(&String::from_utf8_lossy(&o.stdout)))
        .map_or((false, false), |(_, m)| (true, m));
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
    let mut cmd = person_tool(WPCTL, person);
    cmd.args(wpctl::set_volume_args(
        Node::DefaultSink,
        percent as f32 / 100.0,
        SINK_VOLUME_CEILING,
    ));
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
    let mut cmd = person_tool(WPCTL, person);
    cmd.args(wpctl::toggle_mute_args(Node::DefaultSink));
    let out = runner.output(&mut cmd)?;
    if !out.success {
        return Err("Could not toggle mute".into());
    }
    Ok(audio_reply(person, runner))
}

pub(super) fn toggle_mic_mute(person: &Account, runner: &mut dyn CommandRunner) -> Result<Value, String> {
    let mut cmd = person_tool(WPCTL, person);
    cmd.args(wpctl::toggle_mute_args(Node::DefaultSource));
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
        &format!("--dest={}", iwd::BUS_NAME),
        iwd::OBJECT_MANAGER_PATH,
        "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
    ]);
    let Ok(out) = runner.output(&mut cmd) else {
        return WifiStatus::unavailable();
    };
    if !out.success {
        return WifiStatus::unavailable();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let devices = parse_dbus_objects_for_iface(&text, iwd::DEVICE_INTERFACE);
    let Some((dev_path, dev_block)) = devices.into_iter().next() else {
        return WifiStatus::unavailable();
    };
    let powered = extract_dbus_bool(&dev_block, iwd::DEVICE_POWERED).unwrap_or(true);
    let connected_ssid = parse_dbus_objects_for_iface(&text, iwd::NETWORK_INTERFACE)
        .into_iter()
        .find(|(_, block)| extract_dbus_bool(block, iwd::NETWORK_CONNECTED) == Some(true))
        .and_then(|(_, block)| extract_dbus_string(&block, iwd::NETWORK_NAME));
    WifiStatus::available(powered, connected_ssid, dev_path)
}

pub(super) fn query_bluetooth(person: &Account, runner: &mut dyn CommandRunner) -> BluetoothStatus {
    let mut cmd = person_tool("/usr/bin/dbus-send", person);
    cmd.args([
        "--system",
        "--print-reply",
        &format!("--dest={}", bluez::BUS_NAME),
        bluez::OBJECT_MANAGER_PATH,
        "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
    ]);
    let Ok(out) = runner.output(&mut cmd) else {
        return BluetoothStatus::unavailable();
    };
    if !out.success {
        return BluetoothStatus::unavailable();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let adapters = parse_dbus_objects_for_iface(&text, bluez::ADAPTER_INTERFACE);
    let Some((adapter_path, block)) = adapters.into_iter().next() else {
        return BluetoothStatus::unavailable();
    };
    let powered = extract_dbus_bool(&block, bluez::ADAPTER_POWERED).unwrap_or(false);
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
        iwd::BUS_NAME,
        path,
        iwd::DEVICE_INTERFACE,
        iwd::DEVICE_POWERED,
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
        bluez::BUS_NAME,
        path,
        bluez::ADAPTER_INTERFACE,
        bluez::ADAPTER_POWERED,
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
    let percent = ((f64::from(cur) / f64::from(max)) * 100.0).round().clamp(0.0, 100.0) as u32;
    let device = dir.file_name().and_then(|n| n.to_str()).unwrap_or("backlight");
    BrightnessStatus::available(percent, device.to_string())
}

pub(super) fn set_brightness_in(base: &Path, percent: u32) -> Result<BrightnessStatus, String> {
    let Some((dir, _, max)) = read_backlight_dir(base) else {
        return Err("No backlight device available".into());
    };
    let clamped = percent.clamp(5, 100);
    let raw = (((f64::from(clamped) / 100.0) * f64::from(max)).round() as u32).clamp(1, max);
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

pub(super) fn transfer_status() -> crowbar_protocol::launcher::TransferStatus {
    match transfer::exchange(&TransferRequest::Discoverability) {
        Ok(TransferReply::Discoverability { discoverable }) => crowbar_protocol::launcher::TransferStatus {
            available: true,
            discoverable,
        },
        _ => crowbar_protocol::launcher::TransferStatus::default(),
    }
}

pub(super) fn set_transfer_discoverable(discoverable: bool) -> Result<Value, String> {
    let config = crowbar_actions::transfer::set(&crowbar_actions::transfer::TransferSetArgs {
        discoverable: Some(discoverable),
        ..Default::default()
    })
    .map_err(|error| error.message)?
    .value;
    Ok(Reply::Accepted(crowbar_protocol::launcher::TransferStatus {
        available: true,
        discoverable: config.discoverable,
    })
    .to_value())
}

/// Hands the power act to the runner, which asks the root helper and waits
/// for the person's answer apart from this request: the shell has closed
/// Quick Settings, and Fulcrum's ask is what the person sees next.
pub(super) fn run_power(act: PowerAct, runner: &mut dyn CommandRunner) -> Result<Value, String> {
    runner.power(act)?;
    Ok(crate::done())
}

/// Asks Base's root helper for the power act, as the person, on a thread of
/// its own, and logs how it ended: a no at the ask, or the act carried out.
pub(super) fn ask_root_helper(act: PowerAct) -> Result<(), String> {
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

    struct Recorder {
        ran: Vec<(String, Vec<String>)>,
        sink_volume: &'static str,
        iwd_objects: &'static str,
        bluez_objects: &'static str,
    }

    impl Recorder {
        fn new() -> Self {
            Self {
                ran: Vec::new(),
                sink_volume: "Volume: 0.50\n",
                iwd_objects: IWD_OBJECTS,
                bluez_objects: BLUEZ_OBJECTS,
            }
        }

        fn take(&mut self) -> Vec<(String, Vec<String>)> {
            std::mem::take(&mut self.ran)
        }
    }

    impl CommandRunner for Recorder {
        fn launch_with_output(
            &mut self,
            _command: &mut std::process::Command,
            _output: crate::app::LaunchOutput,
        ) -> Result<(), String> {
            Err("a quick control launches nothing".into())
        }

        fn output(&mut self, command: &mut std::process::Command) -> Result<crate::CommandOutput, String> {
            let args: Vec<String> = command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            let stdout = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                ["get-volume", "@DEFAULT_AUDIO_SINK@"] => self.sink_volume,
                ["get-volume", _] => "Volume: 0.30 [MUTED]\n",
                ["status"] => "Audio\n ├─ Sinks:\n │  * 10. Speakers [vol: 0.50]\n",
                [_, _, "--dest=net.connman.iwd", "/", _] => self.iwd_objects,
                [_, _, "--dest=org.bluez", "/", _] => self.bluez_objects,
                _ => "",
            };
            self.ran
                .push((command.get_program().to_string_lossy().into_owned(), args));
            Ok(crate::CommandOutput {
                success: true,
                stdout: stdout.as_bytes().to_vec(),
                stderr: Vec::new(),
            })
        }

        fn power(&mut self, _act: PowerAct) -> Result<(), String> {
            Err("a quick control asks for no power act".into())
        }
    }

    fn alex() -> Account {
        Account {
            name: "alex".into(),
            uid: crate::sys::uid(),
            gid: 0,
            dir: "/home/alex".into(),
            shell: "/bin/bash".into(),
        }
    }

    fn wpctl(args: &[&str]) -> (String, Vec<String>) {
        (
            "/usr/bin/wpctl".to_owned(),
            args.iter().map(|arg| (*arg).to_owned()).collect(),
        )
    }

    fn audio_query() -> [(String, Vec<String>); 3] {
        [
            wpctl(&["get-volume", "@DEFAULT_AUDIO_SINK@"]),
            wpctl(&["status"]),
            wpctl(&["get-volume", "@DEFAULT_AUDIO_SOURCE@"]),
        ]
    }

    #[test]
    fn every_audio_control_runs_wpctl_at_its_path_with_these_arguments() {
        let person = alex();
        let mut runner = Recorder::new();

        let audio = query_audio(&person, &mut runner);
        assert_eq!(runner.take(), audio_query());
        assert_eq!(audio, AudioStatus::available(50, false, "Speakers".into(), true, true));

        set_volume(&person, 85, &mut runner).unwrap();
        let mut expected = vec![wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", "0.85"])];
        expected.extend(audio_query());
        assert_eq!(runner.take(), expected);

        step_volume(&person, 5, &mut runner).unwrap();
        let mut expected = audio_query().to_vec();
        expected.push(wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", "0.55"]));
        expected.extend(audio_query());
        assert_eq!(runner.take(), expected);

        toggle_mute(&person, &mut runner).unwrap();
        let mut expected = vec![wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])];
        expected.extend(audio_query());
        assert_eq!(runner.take(), expected);

        toggle_mic_mute(&person, &mut runner).unwrap();
        let mut expected = vec![wpctl(&["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])];
        expected.extend(audio_query());
        assert_eq!(runner.take(), expected);
    }

    fn volume_written(runner: &mut Recorder) -> String {
        let ran = runner.take();
        assert_eq!(ran[0].1[..2], ["set-volume", "@DEFAULT_AUDIO_SINK@"]);
        assert_eq!(ran[0].1.len(), 3);
        ran[0].1[2].clone()
    }

    #[test]
    fn the_sinks_volume_is_written_with_two_decimals_and_never_above_one() {
        let person = alex();
        let mut runner = Recorder::new();
        for (percent, written) in [
            (0, "0.00"),
            (1, "0.01"),
            (5, "0.05"),
            (33, "0.33"),
            (50, "0.50"),
            (99, "0.99"),
            (100, "1.00"),
            (101, "1.00"),
            (150, "1.00"),
            (u64::MAX, "1.00"),
        ] {
            set_volume(&person, percent, &mut runner).unwrap();
            assert_eq!(volume_written(&mut runner), written, "{percent}");
        }
        for percent in (0..=1000).chain([u64::from(u32::MAX), u64::MAX / 2, u64::MAX - 1]) {
            set_volume(&person, percent, &mut runner).unwrap();
            assert_eq!(
                volume_written(&mut runner),
                format!("{:.2}", percent.min(100) as f32 / 100.0),
                "{percent}"
            );
        }
    }

    #[test]
    fn a_step_starts_from_the_sinks_volume_and_stays_between_nothing_and_one() {
        let person = alex();
        for (current, delta, written) in [
            ("Volume: 0.50\n", 5, "0.55"),
            ("Volume: 0.50\n", -5, "0.45"),
            ("Volume: 0.50\n", 100, "0.75"),
            ("Volume: 0.50\n", i64::MIN, "0.25"),
            ("Volume: 0.98\n", 5, "1.00"),
            ("Volume: 1.40\n", -5, "1.00"),
            ("Volume: 1.40\n", -25, "1.00"),
            ("Volume: 0.03\n", -5, "0.00"),
        ] {
            let mut runner = Recorder::new();
            runner.sink_volume = current;
            step_volume(&person, delta, &mut runner).unwrap();
            let ran = runner.take();
            assert_eq!(
                ran[3],
                wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", written]),
                "{current:?} {delta}"
            );
        }
    }

    #[test]
    fn what_wpctl_prints_of_a_volume_is_read_as_a_percent_and_whether_it_is_muted() {
        for (printed, read) in [
            ("Volume: 0.65\n", Some((65, false))),
            ("Volume: 0.40 [MUTED]\n", Some((40, true))),
            ("  Volume: 1.00  \n", Some((100, false))),
            ("Volume:0.30", Some((30, false))),
            ("Volume: 1.50", Some((150, false))),
            ("Volume: 2.75", Some((150, false))),
            ("Volume: 1e0", Some((100, false))),
            ("Volume: +0.25", Some((25, false))),
            ("Volume: -0.0", Some((0, false))),
            ("Volume: 0.004", Some((0, false))),
            ("Volume: 0.006", Some((1, false))),
            ("Volume: 0.5 MUTED", Some((50, false))),
            ("Volume: 0.5 [MUTED] extra", Some((50, true))),
            ("Volume: 0.5\nVolume: 0.9 [MUTED]", Some((50, true))),
            ("Volume: 0.30[MUTED]", None),
            ("Volume: -0.1", None),
            ("Volume: NaN", None),
            ("Volume: inf", None),
            ("Volume: abc", None),
            ("Volume:", None),
            ("Volume: [MUTED]", None),
            ("volume: 0.5", None),
            ("Level: 0.5", None),
            ("bad", None),
            ("", None),
        ] {
            assert_eq!(parse_wpctl_volume(printed), read, "{printed:?}");
        }
    }

    const IWD_OBJECTS: &str = "object path \"/net/connman/iwd/0/3\"\nstring \"net.connman.iwd.Device\"\nstring \"Powered\"\nvariant boolean true\n\
         object path \"/net/connman/iwd/0/3/net1\"\nstring \"net.connman.iwd.Network\"\nstring \"Connected\"\nvariant boolean true\nstring \"Name\"\nvariant string \"StudioWifi\"\n";

    const BLUEZ_OBJECTS: &str =
        "object path \"/org/bluez/hci0\"\nstring \"org.bluez.Adapter1\"\nstring \"Powered\"\nvariant boolean true\n";

    fn dbus_send(args: &[&str]) -> (String, Vec<String>) {
        (
            "/usr/bin/dbus-send".to_owned(),
            args.iter().map(|arg| (*arg).to_owned()).collect(),
        )
    }

    fn managed_objects_of(dest: &str) -> (String, Vec<String>) {
        dbus_send(&[
            "--system",
            "--print-reply",
            dest,
            "/",
            "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
        ])
    }

    #[test]
    fn wifi_is_read_and_powered_through_iwds_names_on_the_system_bus() {
        let person = alex();
        let mut runner = Recorder::new();

        let wifi = query_wifi(&person, &mut runner);
        assert_eq!(runner.take(), [managed_objects_of("--dest=net.connman.iwd")]);
        assert_eq!(
            wifi,
            WifiStatus::available(true, Some("StudioWifi".into()), "/net/connman/iwd/0/3".into())
        );

        for (powered, word) in [(false, "variant:boolean:false"), (true, "variant:boolean:true")] {
            set_wifi_power(&person, powered, &mut runner).unwrap();
            assert_eq!(
                runner.take(),
                [
                    managed_objects_of("--dest=net.connman.iwd"),
                    dbus_send(&[
                        "--system",
                        "--print-reply",
                        "--dest=net.connman.iwd",
                        "/net/connman/iwd/0/3",
                        "org.freedesktop.DBus.Properties.Set",
                        "string:net.connman.iwd.Device",
                        "string:Powered",
                        word,
                    ]),
                    managed_objects_of("--dest=net.connman.iwd"),
                ]
            );
        }
    }

    #[test]
    fn bluetooth_is_read_and_powered_through_bluezs_names_on_the_system_bus() {
        let person = alex();
        let mut runner = Recorder::new();

        let bluetooth = query_bluetooth(&person, &mut runner);
        assert_eq!(runner.take(), [managed_objects_of("--dest=org.bluez")]);
        assert_eq!(bluetooth, BluetoothStatus::available(true, "/org/bluez/hci0".into()));

        for (powered, word) in [(false, "variant:boolean:false"), (true, "variant:boolean:true")] {
            set_bluetooth_power(&person, powered, &mut runner).unwrap();
            assert_eq!(
                runner.take(),
                [
                    managed_objects_of("--dest=org.bluez"),
                    dbus_send(&[
                        "--system",
                        "--print-reply",
                        "--dest=org.bluez",
                        "/org/bluez/hci0",
                        "org.freedesktop.DBus.Properties.Set",
                        "string:org.bluez.Adapter1",
                        "string:Powered",
                        word,
                    ]),
                    managed_objects_of("--dest=org.bluez"),
                ]
            );
        }
    }

    #[test]
    fn the_text_of_a_reply_is_read_by_the_interface_and_property_names_it_holds() {
        let wifi = |text: &'static str| {
            let mut runner = Recorder::new();
            runner.iwd_objects = text;
            query_wifi(&alex(), &mut runner)
        };
        assert_eq!(wifi(""), WifiStatus::unavailable());
        assert_eq!(
            wifi("object path \"/net/connman/iwd/0/3\"\nstring \"net.connman.iwd.Station\"\n"),
            WifiStatus::unavailable()
        );
        assert_eq!(
            wifi("object path \"/net/connman/iwd/0/3\"\nstring \"net.connman.iwd.Device\"\n"),
            WifiStatus::available(true, None, "/net/connman/iwd/0/3".into())
        );
        assert_eq!(
            wifi(
                "object path \"/net/connman/iwd/0/3\"\nstring \"net.connman.iwd.Device\"\nstring \"Powered\"\nvariant boolean false\n\
                 object path \"/net/connman/iwd/0/3/a\"\nstring \"net.connman.iwd.Network\"\nstring \"Connected\"\nvariant boolean false\nstring \"Name\"\nvariant string \"Cafe\"\n\
                 object path \"/net/connman/iwd/0/3/b\"\nstring \"net.connman.iwd.Network\"\nstring \"Name\"\nvariant string \"Home \\\"5G\\\"\"\nstring \"Connected\"\nvariant boolean true\n"
            ),
            WifiStatus::available(false, Some("Home \\\"5G\\\"".into()), "/net/connman/iwd/0/3".into())
        );

        let bluetooth = |text: &'static str| {
            let mut runner = Recorder::new();
            runner.bluez_objects = text;
            query_bluetooth(&alex(), &mut runner)
        };
        assert_eq!(bluetooth(""), BluetoothStatus::unavailable());
        assert_eq!(
            bluetooth("object path \"/org/bluez/hci0/dev_1\"\nstring \"org.bluez.Device1\"\n"),
            BluetoothStatus::unavailable()
        );
        assert_eq!(
            bluetooth("object path \"/org/bluez/hci0\"\nstring \"org.bluez.Adapter1\"\n"),
            BluetoothStatus::available(false, "/org/bluez/hci0".into())
        );
        assert_eq!(
            bluetooth(
                "object path \"/org/bluez/hci1\"\nstring \"org.bluez.Adapter1\"\nstring \"Powered\"\nvariant boolean true\n\
                 object path \"/org/bluez/hci0\"\nstring \"org.bluez.Adapter1\"\nstring \"Powered\"\nvariant boolean false\n"
            ),
            BluetoothStatus::available(true, "/org/bluez/hci1".into())
        );
    }

    macro_rules! wpctl_status_sample {
        ($name:literal) => {
            (
                $name,
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../libs/crowbar-actions/src/wpctl/status/samples/",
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
