// SPDX-License-Identifier: MIT
//! PipeWire / WirePlumber audio inspection, mutation, and event watching.
//!
//! Uses WirePlumber's `wpctl` for perceptual volume/mute/default queries and
//! mutations, and `pw-mon` to detect external audio graph changes (such as
//! keyboard media keys or the shell) without waking the UI while idle.

use crowbar_actions::pw_mon;
use crowbar_actions::wpctl::status::{self as wpctl_status, StatusList, StatusRow, StatusTree};
use crowbar_actions::wpctl::{self, Node};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AudioEndpoint {
    pub(crate) id: u32,
    pub(crate) name: String,
    /// Perceptual linear volume where `0.0` is 0% and `1.0` is 100%.
    pub(crate) volume: f32,
    pub(crate) muted: bool,
    pub(crate) is_default: bool,
}

/// The highest level a sink or a source is set to and shown at: 150 percent.
const VOLUME_CEILING: f32 = 1.5;

impl AudioEndpoint {
    pub(crate) fn volume_percent(&self) -> u32 {
        wpctl::level_percent(self.volume, VOLUME_CEILING * 100.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SoundSnapshot {
    pub(crate) sinks: Vec<AudioEndpoint>,
    pub(crate) sources: Vec<AudioEndpoint>,
}

impl SoundSnapshot {
    pub(crate) fn default_sink(&self) -> Option<&AudioEndpoint> {
        self.sinks.iter().find(|s| s.is_default).or_else(|| self.sinks.first())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SoundError {
    Unavailable(String),
    Failed(String),
}

impl SoundError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Unavailable(msg) | Self::Failed(msg) => msg,
        }
    }
}

/// Port abstracting PipeWire / WirePlumber audio state, mutations, and event watching.
pub(crate) trait AudioBackend: Send + Sync {
    fn fetch(&self) -> Result<SoundSnapshot, SoundError>;
    fn set_default(&self, id: u32) -> Result<(), SoundError>;
    fn set_volume(&self, id: u32, volume: f32) -> Result<(), SoundError>;
    fn set_mute(&self, id: u32, muted: bool) -> Result<(), SoundError>;
    fn spawn_watcher(&self, tx: Sender<SoundSnapshot>);
}

/// Live OS implementation backed by `wpctl` and `pw-mon`.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SystemAudioBackend;

impl AudioBackend for SystemAudioBackend {
    fn fetch(&self) -> Result<SoundSnapshot, SoundError> {
        fetch_sound()
    }

    fn set_default(&self, id: u32) -> Result<(), SoundError> {
        set_default(id)
    }

    fn set_volume(&self, id: u32, volume: f32) -> Result<(), SoundError> {
        set_volume(id, volume)
    }

    fn set_mute(&self, id: u32, muted: bool) -> Result<(), SoundError> {
        set_mute(id, muted)
    }

    fn spawn_watcher(&self, tx: Sender<SoundSnapshot>) {
        spawn_sound_watcher(tx);
    }
}

fn endpoint_of(row: &StatusRow<'_>) -> Option<AudioEndpoint> {
    let id = row.id?;
    let volume = row.volume?;
    let level = volume.level?;
    if !level.is_finite() || level < 0.0 {
        return None;
    }
    Some(AudioEndpoint {
        id,
        name: row.name.to_string(),
        volume: clamp_volume(level),
        muted: volume.muted,
        is_default: row.is_default,
    })
}

pub(crate) fn clamp_volume(volume: f32) -> f32 {
    wpctl::clamp_level(volume, VOLUME_CEILING)
}

#[cfg(test)]
fn format_wpctl_volume(volume: f32) -> String {
    wpctl::format_volume(volume, VOLUME_CEILING)
}

pub(crate) fn parse_wpctl_status(raw: &str) -> Result<SoundSnapshot, SoundError> {
    if !raw.contains("PipeWire") && !raw.contains("Audio") {
        return Err(SoundError::Unavailable("PipeWire audio service is not running.".into()));
    }

    let mut sinks = Vec::new();
    let mut sources = Vec::new();

    for section in wpctl_status::read(raw) {
        if section.tree != StatusTree::Audio {
            continue;
        }
        let endpoints = match section.list {
            Some(StatusList::Sinks) => &mut sinks,
            Some(StatusList::Sources) => &mut sources,
            _ => continue,
        };
        endpoints.extend(section.rows.iter().filter_map(endpoint_of));
    }

    Ok(SoundSnapshot { sinks, sources })
}

fn status_not_run(err: &std::io::Error) -> SoundError {
    if err.kind() == std::io::ErrorKind::NotFound {
        SoundError::Unavailable(format!("WirePlumber (`{}`) is not installed.", wpctl::PROGRAM))
    } else {
        SoundError::Unavailable(format!("Could not run `{}`: {err}", wpctl::PROGRAM))
    }
}

fn change_not_run(e: &std::io::Error) -> SoundError {
    SoundError::Failed(format!("Could not invoke `{}`: {e}", wpctl::PROGRAM))
}

pub(crate) fn fetch_sound() -> Result<SoundSnapshot, SoundError> {
    let output = status_command().output().map_err(|err| status_not_run(&err))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("Could not connect") || stderr.contains("No such file") || stderr.trim().is_empty() {
            return Err(SoundError::Unavailable("PipeWire audio service is not running.".into()));
        }
        return Err(SoundError::Failed(format!(
            "Could not query PipeWire audio state: {}",
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_wpctl_status(&stdout)
}

fn wpctl_command(args: Vec<String>) -> Command {
    let mut command = Command::new(wpctl::PROGRAM);
    command.args(args);
    command
}

fn status_command() -> Command {
    wpctl_command(wpctl::status_args())
}

fn default_command(id: u32) -> Command {
    wpctl_command(wpctl::set_default_args(id))
}

fn volume_command(id: u32, volume: f32) -> Command {
    wpctl_command(wpctl::set_volume_args(Node::Id(id), volume, VOLUME_CEILING))
}

fn mute_command(id: u32, muted: bool) -> Command {
    wpctl_command(wpctl::set_mute_args(Node::Id(id), muted))
}

pub(crate) fn set_default(id: u32) -> Result<(), SoundError> {
    run_wpctl(default_command(id))
}

pub(crate) fn set_volume(id: u32, volume: f32) -> Result<(), SoundError> {
    run_wpctl(volume_command(id, volume))
}

pub(crate) fn set_mute(id: u32, muted: bool) -> Result<(), SoundError> {
    run_wpctl(mute_command(id, muted))
}

fn run_wpctl(mut command: Command) -> Result<(), SoundError> {
    let output = command.output().map_err(|e| change_not_run(&e))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        Err(SoundError::Failed(if detail.is_empty() {
            "PipeWire rejected the audio change.".into()
        } else {
            format!("PipeWire rejected the audio change: {detail}")
        }))
    }
}

fn monitor_command() -> Command {
    let mut command = Command::new(pw_mon::PROGRAM);
    command
        .args(pw_mon::watch_args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Trailing-edge coalescer so a `changed:` volume/mute event arriving after `added:` is never dropped.
fn coalesce_watcher_events<F>(
    ping_rx: Receiver<()>,
    tx: Sender<SoundSnapshot>,
    settle: Duration,
    max_wait: Duration,
    mut fetch: F,
) where
    F: FnMut() -> Result<SoundSnapshot, SoundError>,
{
    let mut last_sent: Option<SoundSnapshot> = None;

    while ping_rx.recv().is_ok() {
        let burst_start = Instant::now();
        loop {
            let remaining_max = max_wait.saturating_sub(burst_start.elapsed());
            if remaining_max.is_zero() {
                break;
            }
            let wait = settle.min(remaining_max);
            match ping_rx.recv_timeout(wait) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
            }
        }
        if let Ok(current) = fetch()
            && last_sent.as_ref() != Some(&current)
        {
            last_sent = Some(current.clone());
            if tx.send(current).is_err() {
                break;
            }
        }
    }
}

/// Spawns an event-driven watcher (`pw-mon --no-colors`) that sends updated
/// [`SoundSnapshot`] values only when the parsed audio state actually changes.
/// While audio is idle, `pw-mon` produces no output and the UI receives zero
/// wakeups.
pub(crate) fn spawn_sound_watcher(tx: Sender<SoundSnapshot>) {
    let (ping_tx, ping_rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("crowbar-sound-coalesce".into())
        .spawn(move || {
            coalesce_watcher_events(
                ping_rx,
                tx,
                Duration::from_millis(80),
                Duration::from_millis(250),
                fetch_sound,
            );
        });

    let _ = thread::Builder::new()
        .name("crowbar-sound-watch".into())
        .spawn(move || {
            let Ok(mut child) = monitor_command().spawn() else {
                return;
            };
            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill();
                return;
            };
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();

            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if pw_mon::names_a_change(&line) && ping_tx.send(()).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qemu_dummy_output_with_no_sources() {
        let sample = r#"PipeWire 'pipewire-0' [1.6.10, crowbar@crowbaros, cookie:3338809089]
 └─ Clients:
        31. pipewire                            [1.6.10, crowbar@crowbaros, pid:723]
        33. WirePlumber                         [1.6.10, crowbar@crowbaros, pid:720]

Audio
 ├─ Devices:
 │  
 ├─ Sinks:
 │  *   32. Dummy Output                        [vol: 1.00]
 │  
 ├─ Sources:
 │  
 ├─ Filters:
 │  
 └─ Streams:

Video
 ├─ Devices:
"#;
        let snap = parse_wpctl_status(sample).unwrap();
        assert_eq!(snap.sinks.len(), 1);
        assert!(snap.sources.is_empty());
        let sink = &snap.sinks[0];
        assert_eq!(sink.id, 32);
        assert_eq!(sink.name, "Dummy Output");
        assert!((sink.volume - 1.0).abs() < 0.001);
        assert!(!sink.muted);
        assert!(sink.is_default);
        assert_eq!(sink.volume_percent(), 100);
    }

    #[test]
    fn parses_multiple_sinks_and_sources_with_brackets_and_muted() {
        let sample = r#"PipeWire 'pipewire-0' [1.6.9, user@host, cookie:1]
Audio
 ├─ Devices:
 │      80. HD Audio [alsa]
 │
 ├─ Sinks:
 │      74. HD Audio HDMI / DisplayPort 1 Output [DELL U4025QW] (Stereo) [vol: 0.40]
 │  *   82. HD Audio Speaker [vol: 0.55 MUTED]
 │
 ├─ Sources:
 │      59. HD Audio Microphones [vol: 1.00]
 │  *  113. C922 Pro Stream Webcam Analog Stereo [vol: 0.42]
 │
 └─ Streams:
"#;
        let snap = parse_wpctl_status(sample).unwrap();
        assert_eq!(snap.sinks.len(), 2);
        assert_eq!(
            snap.sinks[0].name,
            "HD Audio HDMI / DisplayPort 1 Output [DELL U4025QW] (Stereo)"
        );
        assert_eq!(snap.sinks[0].volume_percent(), 40);
        assert!(!snap.sinks[0].muted);
        assert!(!snap.sinks[0].is_default);

        assert_eq!(snap.sinks[1].id, 82);
        assert_eq!(snap.sinks[1].name, "HD Audio Speaker");
        assert_eq!(snap.sinks[1].volume_percent(), 55);
        assert!(snap.sinks[1].muted);
        assert!(snap.sinks[1].is_default);

        assert_eq!(snap.sources.len(), 2);
        assert_eq!(snap.sources[1].id, 113);
        assert!(snap.sources[1].is_default);
        assert_eq!(snap.sources[1].volume_percent(), 42);
    }

    #[test]
    fn returns_unavailable_when_pipewire_output_is_missing() {
        let err = parse_wpctl_status("").unwrap_err();
        assert!(matches!(err, SoundError::Unavailable(_)));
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

    fn endpoint(id: u32, name: &str, volume: f32, muted: bool, is_default: bool) -> AudioEndpoint {
        AudioEndpoint {
            id,
            name: name.into(),
            volume,
            muted,
            is_default,
        }
    }

    fn snapshot(sinks: Vec<AudioEndpoint>, sources: Vec<AudioEndpoint>) -> Result<SoundSnapshot, SoundError> {
        Ok(SoundSnapshot { sinks, sources })
    }

    #[test]
    fn the_sinks_and_sources_are_read_the_same_from_every_sample_of_wpctl_status() {
        let built_in = "Built-in Audio Analog Stereo";
        let headset = "USB Headset Analog Stereo";
        let cases = [
            (
                wpctl_status_sample!("dummy-output"),
                snapshot(vec![endpoint(32, "Dummy Output", 1.0, false, true)], vec![]),
                Some(32),
            ),
            (
                wpctl_status_sample!("two-sinks-two-sources"),
                snapshot(
                    vec![
                        endpoint(
                            74,
                            "HD Audio HDMI / DisplayPort 1 Output [DELL U4025QW] (Stereo)",
                            0.40,
                            false,
                            false,
                        ),
                        endpoint(82, "HD Audio Speaker", 0.55, true, true),
                    ],
                    vec![
                        endpoint(59, "HD Audio Microphones", 1.0, false, false),
                        endpoint(113, "C922 Pro Stream Webcam Analog Stereo", 0.42, false, true),
                    ],
                ),
                Some(82),
            ),
            (
                wpctl_status_sample!("sinks-only"),
                snapshot(vec![endpoint(32, "Dummy Output", 1.0, false, true)], vec![]),
                Some(32),
            ),
            (
                wpctl_status_sample!("full-status"),
                snapshot(
                    vec![
                        endpoint(57, built_in, 0.40, false, false),
                        endpoint(61, headset, 0.75, false, true),
                    ],
                    vec![
                        endpoint(58, built_in, 1.0, false, true),
                        endpoint(62, "USB Headset Mono", 0.50, true, false),
                    ],
                ),
                Some(61),
            ),
            (
                wpctl_status_sample!("no-default"),
                snapshot(
                    vec![
                        endpoint(57, built_in, 0.40, false, false),
                        endpoint(61, headset, 0.75, false, false),
                    ],
                    vec![endpoint(58, built_in, 1.0, false, false)],
                ),
                Some(57),
            ),
            (
                wpctl_status_sample!("muted-rows"),
                snapshot(
                    vec![endpoint(57, built_in, 0.0, true, true)],
                    vec![endpoint(58, built_in, 0.85, true, true)],
                ),
                Some(57),
            ),
            (
                wpctl_status_sample!("row-without-volume"),
                snapshot(vec![endpoint(61, headset, 0.75, false, false)], vec![]),
                Some(61),
            ),
            (
                wpctl_status_sample!("names-with-brackets-and-dots"),
                snapshot(
                    vec![
                        endpoint(57, "Monitor 2.1 [HDMI] (ver. 3)", 0.40, false, false),
                        endpoint(61, "USB Audio 2.0 [Rev. B] Analog Stereo", 0.70, false, true),
                    ],
                    vec![endpoint(58, "Mic [vol: boosted] Front", 1.0, false, true)],
                ),
                Some(61),
            ),
            (wpctl_status_sample!("empty-sections"), snapshot(vec![], vec![]), None),
            (
                wpctl_status_sample!("sources-before-sinks"),
                snapshot(
                    vec![endpoint(57, built_in, 0.40, false, true)],
                    vec![endpoint(58, built_in, 1.0, false, true)],
                ),
                Some(57),
            ),
            (
                wpctl_status_sample!("trailing-whitespace"),
                snapshot(
                    vec![
                        endpoint(57, built_in, 0.40, false, true),
                        endpoint(61, headset, 0.75, true, false),
                    ],
                    vec![endpoint(58, built_in, 1.0, false, true)],
                ),
                Some(57),
            ),
            (
                wpctl_status_sample!("truncated-in-a-name"),
                snapshot(vec![endpoint(57, built_in, 0.40, false, false)], vec![]),
                Some(57),
            ),
            (
                wpctl_status_sample!("truncated-in-a-volume"),
                snapshot(vec![endpoint(57, built_in, 0.40, false, false)], vec![]),
                Some(57),
            ),
            (
                wpctl_status_sample!("id-not-a-number"),
                snapshot(vec![endpoint(57, built_in, 0.40, false, false)], vec![]),
                Some(57),
            ),
            (
                wpctl_status_sample!("volumes-out-of-range"),
                snapshot(vec![endpoint(57, built_in, 1.5, false, false)], vec![]),
                Some(57),
            ),
            (
                wpctl_status_sample!("video-before-audio"),
                snapshot(
                    vec![endpoint(57, built_in, 0.40, false, true)],
                    vec![endpoint(58, built_in, 1.0, false, true)],
                ),
                Some(57),
            ),
            (
                wpctl_status_sample!("sinks-under-video"),
                snapshot(vec![], vec![]),
                None,
            ),
            (
                wpctl_status_sample!("audio-heading-twice"),
                snapshot(vec![], vec![endpoint(58, built_in, 1.0, false, true)]),
                None,
            ),
            (wpctl_status_sample!("no-audio-heading"), snapshot(vec![], vec![]), None),
            (
                ("empty", ""),
                Err(SoundError::Unavailable("PipeWire audio service is not running.".into())),
                None,
            ),
        ];
        for ((sample, text), expected, default_sink) in cases {
            let parsed = parse_wpctl_status(text);
            assert_eq!(parsed, expected, "{sample}");
            assert_eq!(
                parsed
                    .ok()
                    .and_then(|snapshot| snapshot.default_sink().map(|sink| sink.id)),
                default_sink,
                "{sample}"
            );
        }
    }

    #[test]
    fn clamps_and_formats_volumes_safely() {
        assert_eq!(format_wpctl_volume(-0.2), "0.00");
        assert_eq!(format_wpctl_volume(0.65), "0.65");
        assert_eq!(format_wpctl_volume(2.5), "1.50");
        assert_eq!(format_wpctl_volume(f32::NAN), "0.00");
    }

    fn command_line(command: &Command) -> (String, Vec<String>) {
        (
            command.get_program().to_string_lossy().into_owned(),
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
        )
    }

    fn wpctl(args: &[&str]) -> (String, Vec<String>) {
        ("wpctl".to_owned(), args.iter().map(|arg| (*arg).to_owned()).collect())
    }

    #[test]
    fn a_wpctl_that_cannot_be_run_is_told_to_the_person_in_these_words() {
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(
            status_not_run(&missing),
            SoundError::Unavailable("WirePlumber (`wpctl`) is not installed.".to_owned())
        );
        assert_eq!(
            status_not_run(&denied),
            SoundError::Unavailable("Could not run `wpctl`: permission denied".to_owned())
        );
        assert_eq!(
            change_not_run(&missing),
            SoundError::Failed("Could not invoke `wpctl`: entity not found".to_owned())
        );
        assert_eq!(
            change_not_run(&std::io::Error::other("no room")),
            SoundError::Failed("Could not invoke `wpctl`: no room".to_owned())
        );
    }

    #[test]
    fn every_sound_change_runs_wpctl_from_the_path_with_these_arguments() {
        assert_eq!(command_line(&status_command()), wpctl(&["status"]));
        assert_eq!(command_line(&default_command(82)), wpctl(&["set-default", "82"]));
        assert_eq!(command_line(&default_command(0)), wpctl(&["set-default", "0"]));
        assert_eq!(
            command_line(&default_command(u32::MAX)),
            wpctl(&["set-default", "4294967295"])
        );
        assert_eq!(command_line(&mute_command(82, true)), wpctl(&["set-mute", "82", "1"]));
        assert_eq!(
            command_line(&mute_command(113, false)),
            wpctl(&["set-mute", "113", "0"])
        );
        for command in [
            status_command(),
            default_command(1),
            volume_command(1, 0.5),
            mute_command(1, true),
        ] {
            assert_eq!(command.get_envs().count(), 0);
            assert_eq!(command.get_current_dir(), None);
        }
    }

    #[test]
    fn the_monitor_is_run_from_the_path_with_these_arguments() {
        let command = monitor_command();
        assert_eq!(
            command_line(&command),
            ("pw-mon".to_owned(), vec!["--no-colors".to_owned()])
        );
        assert_eq!(command.get_envs().count(), 0);
        assert_eq!(command.get_current_dir(), None);
    }

    #[test]
    fn a_volume_is_written_with_two_decimals_and_never_above_one_and_a_half() {
        for (volume, written) in [
            (0.0, "0.00"),
            (-0.0, "-0.00"),
            (0.004, "0.00"),
            (0.006, "0.01"),
            (0.65, "0.65"),
            (1.0, "1.00"),
            (1.004, "1.00"),
            (1.25, "1.25"),
            (1.5, "1.50"),
            (1.51, "1.50"),
            (2.5, "1.50"),
            (f32::MAX, "1.50"),
            (f32::INFINITY, "0.00"),
            (f32::NEG_INFINITY, "0.00"),
            (f32::NAN, "0.00"),
            (-0.2, "0.00"),
            (f32::MIN, "0.00"),
        ] {
            assert_eq!(
                command_line(&volume_command(61, volume)),
                wpctl(&["set-volume", "61", written]),
                "{volume}"
            );
            assert_eq!(format_wpctl_volume(volume), written, "{volume}");
        }
        for step in 0..=2000_u16 {
            let volume = f32::from(step) / 1000.0;
            assert_eq!(
                format_wpctl_volume(volume),
                format!("{:.2}", volume.clamp(0.0, 1.5)),
                "{volume}"
            );
        }
    }

    #[test]
    fn watcher_coalesces_burst_and_never_drops_trailing_volume_change() {
        use std::sync::{
            Arc,
            atomic::{AtomicU32, Ordering},
        };

        let volume_pct = Arc::new(AtomicU32::new(100));
        let fetch_vol = Arc::clone(&volume_pct);
        let (ping_tx, ping_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            coalesce_watcher_events(
                ping_rx,
                out_tx,
                Duration::from_millis(25),
                Duration::from_millis(100),
                move || {
                    let v = fetch_vol.load(Ordering::SeqCst) as f32 / 100.0;
                    Ok(SoundSnapshot {
                        sinks: vec![AudioEndpoint {
                            id: 32,
                            name: "Dummy Output".into(),
                            volume: v,
                            muted: false,
                            is_default: true,
                        }],
                        sources: Vec::new(),
                    })
                },
            );
        });

        ping_tx.send(()).unwrap();
        thread::sleep(Duration::from_millis(5));
        volume_pct.store(65, Ordering::SeqCst);
        ping_tx.send(()).unwrap();

        let first = out_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("coalesced snapshot must arrive");
        assert_eq!(first.sinks[0].volume_percent(), 65);

        ping_tx.send(()).unwrap();
        assert!(out_rx.recv_timeout(Duration::from_millis(80)).is_err());

        drop(ping_tx);
        handle.join().unwrap();
    }
}
