// SPDX-License-Identifier: MIT
//! Quick Settings data model, volume/brightness clamping, and OSD timeout
//! state.

use crowbar_protocol::{
    launcher::{self as wire, AudioStatus, BluetoothStatus, BrightnessStatus, WifiStatus},
    settings_bridge::OutputInfo,
};
use std::time::{Duration, Instant};

pub(crate) const OSD_DURATION: Duration = Duration::from_millis(1600);
pub(crate) const DISPLAY_SCALE_MIN_120: u32 = 120;
pub(crate) const DISPLAY_SCALE_MAX_120: u32 = 360;
pub(crate) const DISPLAY_SCALE_STEP_120: u32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Level {
    Volume,
    Brightness,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Level(Level, u32),
    Mute,
    Microphone,
    Wifi(bool),
    Bluetooth(bool),
    Transfer(bool),
    DisplayScale { output: String, scale_120: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DeviceRequest {
    Read,
    ReadTransfer,
    ReadOutputs,
    Set(Change),
    Step(Level, i32),
}

#[derive(Default)]
pub(crate) struct DeviceRequests(std::collections::VecDeque<DeviceRequest>);

impl DeviceRequests {
    pub(crate) fn enqueue(&mut self, request: DeviceRequest) -> bool {
        let idle = self.0.is_empty();
        if !idle && request == DeviceRequest::ReadTransfer {
            return false;
        }
        if self.0.len() > 1 {
            match (self.0.back_mut(), &request) {
                (
                    Some(DeviceRequest::Set(Change::Level(level, percent))),
                    DeviceRequest::Set(Change::Level(target, value)),
                ) if *level == *target => {
                    *percent = *value;
                    return false;
                }
                (
                    Some(DeviceRequest::Set(Change::DisplayScale {
                        output: queued,
                        scale_120,
                    })),
                    DeviceRequest::Set(Change::DisplayScale {
                        output: target,
                        scale_120: next,
                    }),
                ) if *queued == *target => {
                    *scale_120 = *next;
                    return false;
                }
                (Some(DeviceRequest::Read), DeviceRequest::Read) => return false,
                (Some(DeviceRequest::ReadOutputs), DeviceRequest::ReadOutputs) => return false,
                _ => {}
            }
        }
        self.0.push_back(request);
        idle
    }

    pub(crate) fn advance(&mut self) -> Option<DeviceRequest> {
        self.0.pop_front();
        self.0.front().cloned()
    }

    pub(crate) fn level(&self, level: Level, status: &QuickStatus) -> u32 {
        let current = match level {
            Level::Volume => status.audio.volume,
            Level::Brightness => status.brightness.percent,
        };
        self.0.iter().fold(current, |value, request| match request {
            DeviceRequest::Set(Change::Level(target, percent)) if *target == level => *percent,
            DeviceRequest::Step(target, delta) if *target == level => {
                let next = value.saturating_add_signed(*delta);
                match level {
                    Level::Volume => clamp_volume_percent(next),
                    Level::Brightness => clamp_brightness_percent(next),
                }
            }
            _ => value,
        })
    }

    pub(crate) fn display_scale_120(&self, output: &str, status: &QuickStatus) -> Option<u32> {
        let current = status.display_scale.scale_of(output)?;
        Some(self.0.iter().fold(current, |value, request| match request {
            DeviceRequest::Set(Change::DisplayScale {
                output: target,
                scale_120,
            }) if target == output => *scale_120,
            _ => value,
        }))
    }

    pub(crate) fn reading(&self) -> bool {
        self.0.contains(&DeviceRequest::Read)
    }

    pub(crate) fn pending(&self) -> Option<&Change> {
        self.0.iter().rev().find_map(|request| match request {
            DeviceRequest::Set(change) => Some(change),
            _ => None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AudioQuickState {
    pub(crate) available: bool,
    pub(crate) volume: u32,
    pub(crate) muted: bool,
    pub(crate) sink_name: String,
    pub(crate) mic_available: bool,
    pub(crate) mic_muted: bool,
}

impl Default for AudioQuickState {
    fn default() -> Self {
        Self {
            available: false,
            volume: 0,
            muted: false,
            sink_name: "Audio Output".into(),
            mic_available: false,
            mic_muted: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WifiQuickState {
    pub(crate) available: bool,
    pub(crate) powered: bool,
    pub(crate) ssid: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BluetoothQuickState {
    pub(crate) available: bool,
    pub(crate) powered: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TransferQuickState {
    pub(crate) available: bool,
    pub(crate) discoverable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BrightnessState {
    pub(crate) available: bool,
    pub(crate) percent: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutputScale {
    pub(crate) name: String,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) scale_120: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DisplayScaleQuickState {
    pub(crate) outputs: Vec<OutputScale>,
}

impl DisplayScaleQuickState {
    pub(crate) fn from_outputs(outputs: Vec<OutputInfo>) -> Self {
        Self {
            outputs: outputs
                .into_iter()
                .filter(|o| !o.name.trim().is_empty())
                .map(|o| OutputScale {
                    name: o.name,
                    x: o.x,
                    y: o.y,
                    width: o.width,
                    height: o.height,
                    scale_120: clamp_display_scale_120(o.scale.max(0) as u32),
                })
                .collect(),
        }
    }

    pub(crate) fn available(&self) -> bool {
        !self.outputs.is_empty()
    }

    pub(crate) fn scale_of(&self, name: &str) -> Option<u32> {
        self.outputs.iter().find(|o| o.name == name).map(|o| o.scale_120)
    }

    pub(crate) fn update_scale(&mut self, name: &str, scale_120: u32) -> bool {
        let clamped = clamp_display_scale_120(scale_120);
        if let Some(output) = self.outputs.iter_mut().find(|o| o.name == name)
            && output.scale_120 != clamped
        {
            output.scale_120 = clamped;
            return true;
        }
        false
    }

    pub(crate) fn retain_outputs(&mut self, names: &[String]) -> bool {
        let before = self.outputs.len();
        self.outputs.retain(|o| names.iter().any(|n| n == &o.name));
        self.outputs.len() != before
    }

    pub(crate) fn resolve_target(
        &self,
        preferred_name: Option<&str>,
        origin: Option<(i32, i32)>,
        physical: Option<(i32, i32)>,
    ) -> Option<&OutputScale> {
        if let Some(name) = preferred_name
            && let Some(found) = self.outputs.iter().find(|o| o.name == name)
        {
            return Some(found);
        }
        if let (Some((ox, oy)), Some((pw, ph))) = (origin, physical)
            && let Some(found) = self
                .outputs
                .iter()
                .find(|o| (o.x, o.y) == (ox, oy) && (o.width, o.height) == (pw, ph))
        {
            return Some(found);
        }
        if let Some((ox, oy)) = origin
            && let Some(found) = self.outputs.iter().find(|o| (o.x, o.y) == (ox, oy))
        {
            return Some(found);
        }
        if let Some((pw, ph)) = physical {
            let mut matches = self.outputs.iter().filter(|o| (o.width, o.height) == (pw, ph));
            if let Some(first) = matches.next()
                && matches.next().is_none()
            {
                return Some(first);
            }
        }
        self.outputs.first()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct QuickStatus {
    pub(crate) audio: AudioQuickState,
    pub(crate) wifi: WifiQuickState,
    pub(crate) bluetooth: BluetoothQuickState,
    pub(crate) transfer: TransferQuickState,
    pub(crate) brightness: BrightnessState,
    pub(crate) display_scale: DisplayScaleQuickState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OsdKind {
    Volume,
    Microphone,
    Brightness,
    DisplayScale,
}

impl OsdKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Volume => "Volume",
            Self::Microphone => "Microphone",
            Self::Brightness => "Brightness",
            Self::DisplayScale => "Display Scale",
        }
    }

    pub(crate) fn log_name(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::Microphone => "microphone",
            Self::Brightness => "brightness",
            Self::DisplayScale => "display_scale",
        }
    }
}

impl QuickStatus {
    pub(crate) fn with_transfer(mut self, transfer: TransferQuickState) -> Self {
        self.transfer = transfer;
        self
    }

    pub(crate) fn with_display_scale(mut self, display_scale: DisplayScaleQuickState) -> Self {
        self.display_scale = display_scale;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OsdState {
    pub(crate) kind: OsdKind,
    pub(crate) percent: u32,
    pub(crate) muted: bool,
    pub(crate) detail: Option<String>,
    pub(crate) expires_at: Instant,
    pub(crate) sequence: u64,
}

impl OsdState {
    pub(crate) fn new(kind: OsdKind, percent: u32, muted: bool, now: Instant, sequence: u64) -> Self {
        let clamped = match kind {
            OsdKind::Brightness => clamp_brightness_percent(percent),
            OsdKind::Volume | OsdKind::Microphone => clamp_volume_percent(percent),
            OsdKind::DisplayScale => clamp_display_scale_percent(percent),
        };
        Self {
            kind,
            percent: clamped,
            muted,
            detail: None,
            expires_at: now + OSD_DURATION,
            sequence,
        }
    }

    pub(crate) fn with_detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail.filter(|d| !d.trim().is_empty());
        self
    }

    pub(crate) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(crate) fn level(&self) -> Option<u32> {
        match self.kind {
            OsdKind::Microphone => None,
            OsdKind::Volume if self.muted => None,
            _ => Some(self.percent),
        }
    }

    pub(crate) fn bar_fraction(&self) -> Option<f32> {
        let percent = self.level()?;
        Some(match self.kind {
            OsdKind::DisplayScale => ((percent.saturating_sub(100)) as f32 / 200.).clamp(0., 1.),
            _ => (percent as f32 / 100.).clamp(0., 1.),
        })
    }

    pub(crate) fn value_text(&self) -> String {
        match self.level() {
            Some(percent) => format!("{percent}%"),
            None if self.muted => "Muted".into(),
            None => "On".into(),
        }
    }
}

pub(crate) fn clamp_volume_percent(percent: u32) -> u32 {
    percent.min(100)
}

pub(crate) fn clamp_brightness_percent(percent: u32) -> u32 {
    percent.clamp(5, 100)
}

pub(crate) fn clamp_display_scale_percent(percent: u32) -> u32 {
    percent.clamp(100, 300)
}

pub(crate) fn clamp_display_scale_120(scale_120: u32) -> u32 {
    let clamped = scale_120.clamp(DISPLAY_SCALE_MIN_120, DISPLAY_SCALE_MAX_120);
    ((clamped + DISPLAY_SCALE_STEP_120 / 2) / DISPLAY_SCALE_STEP_120) * DISPLAY_SCALE_STEP_120
}

pub(crate) fn scale_120_to_percent(scale_120: u32) -> u32 {
    clamp_display_scale_percent(((u64::from(scale_120) * 100 + 60) / 120) as u32)
}

pub(crate) fn step_display_scale_120(scale_120: u32, steps: i32) -> u32 {
    let current = clamp_display_scale_120(scale_120);
    let next = i64::from(current) + i64::from(steps) * i64::from(DISPLAY_SCALE_STEP_120);
    next.clamp(i64::from(DISPLAY_SCALE_MIN_120), i64::from(DISPLAY_SCALE_MAX_120)) as u32
}

pub(crate) fn parse_audio(v: &AudioStatus) -> AudioQuickState {
    if !v.available {
        return AudioQuickState::default();
    }
    AudioQuickState {
        available: true,
        volume: clamp_volume_percent(v.volume.unwrap_or(0) as u32),
        muted: v.muted.unwrap_or(false),
        sink_name: v
            .sink_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Audio Output")
            .to_string(),
        mic_available: v.mic_available.unwrap_or(false),
        mic_muted: v.mic_muted.unwrap_or(false),
    }
}

pub(crate) fn parse_wifi(v: &WifiStatus) -> WifiQuickState {
    if !v.available {
        return WifiQuickState::default();
    }
    WifiQuickState {
        available: true,
        powered: v.powered.unwrap_or(false),
        ssid: v.ssid.clone().flatten(),
    }
}

pub(crate) fn parse_bluetooth(v: &BluetoothStatus) -> BluetoothQuickState {
    if !v.available {
        return BluetoothQuickState::default();
    }
    BluetoothQuickState {
        available: true,
        powered: v.powered.unwrap_or(false),
    }
}

pub(crate) fn parse_brightness(v: &BrightnessStatus) -> BrightnessState {
    if !v.available {
        return BrightnessState::default();
    }
    BrightnessState {
        available: true,
        percent: clamp_brightness_percent(v.percent.unwrap_or(50) as u32),
    }
}

pub(crate) fn parse_quick_status(reply: &wire::QuickStatus) -> QuickStatus {
    QuickStatus {
        audio: parse_audio(&reply.audio),
        wifi: parse_wifi(&reply.wifi),
        bluetooth: parse_bluetooth(&reply.bluetooth),
        transfer: TransferQuickState::default(),
        brightness: parse_brightness(&reply.brightness),
        display_scale: DisplayScaleQuickState::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn volume_and_brightness_clamping() {
        assert_eq!(clamp_volume_percent(0), 0);
        assert_eq!(clamp_volume_percent(150), 100);

        assert_eq!(clamp_brightness_percent(0), 5);
        assert_eq!(clamp_brightness_percent(120), 100);
    }

    #[test]
    fn osd_timeout_state_tracks_expiry_and_clamps_values() {
        let start = Instant::now();
        let osd = OsdState::new(OsdKind::Volume, 140, false, start, 1);
        assert_eq!(osd.percent, 100);
        assert_eq!(osd.value_text(), "100%");
        assert!(!osd.is_expired(start + Duration::from_millis(800)));
        assert!(osd.is_expired(start + OSD_DURATION));

        let muted = OsdState::new(OsdKind::Volume, 60, true, start, 2);
        assert_eq!(muted.kind.label(), "Volume");
        assert_eq!(muted.value_text(), "Muted");

        let microphone = OsdState::new(OsdKind::Microphone, 85, true, start, 3);
        assert_eq!(microphone.kind.label(), "Microphone");
        assert_eq!(microphone.level(), None);
        assert_eq!(muted.level(), None);
        let live = OsdState::new(OsdKind::Microphone, 85, false, start, 4);
        assert_eq!(live.level(), None);
        assert_eq!(live.value_text(), "On");
        assert_eq!(microphone.value_text(), "Muted");

        let bright = OsdState::new(OsdKind::Brightness, 0, false, start, 3);
        assert_eq!(bright.percent, 5);
        assert_eq!(bright.value_text(), "5%");

        let scale_low = OsdState::new(OsdKind::DisplayScale, 50, false, start, 5);
        assert_eq!(scale_low.kind.label(), "Display Scale");
        assert_eq!(scale_low.percent, 100);
        assert_eq!(scale_low.value_text(), "100%");
        assert_eq!(scale_low.bar_fraction(), Some(0.0));
        assert_eq!(scale_low.detail, None);

        let scale_mid = OsdState::new(OsdKind::DisplayScale, 200, false, start, 6).with_detail(Some("HDMI-A-1".into()));
        assert_eq!(scale_mid.percent, 200);
        assert_eq!(scale_mid.value_text(), "200%");
        assert_eq!(scale_mid.bar_fraction(), Some(0.5));
        assert_eq!(scale_mid.detail.as_deref(), Some("HDMI-A-1"));
        assert!(!scale_mid.is_expired(start + Duration::from_millis(800)));
        assert!(scale_mid.is_expired(start + OSD_DURATION));

        let scale_high = OsdState::new(OsdKind::DisplayScale, 450, false, start, 7);
        assert_eq!(scale_high.percent, 300);
        assert_eq!(scale_high.value_text(), "300%");
        assert_eq!(scale_high.bar_fraction(), Some(1.0));
    }

    #[test]
    fn display_scale_step_clamp_and_multi_monitor_target_resolution() {
        assert_eq!(scale_120_to_percent(120), 100);
        assert_eq!(scale_120_to_percent(126), 105);
        assert_eq!(scale_120_to_percent(156), 130);
        assert_eq!(scale_120_to_percent(360), 300);

        assert_eq!(step_display_scale_120(120, -1), 120);
        assert_eq!(step_display_scale_120(120, 1), 126);
        assert_eq!(step_display_scale_120(354, 2), 360);
        assert_eq!(step_display_scale_120(360, 1), 360);

        let mut state = DisplayScaleQuickState {
            outputs: vec![
                OutputScale {
                    name: "DP-1".into(),
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                    scale_120: 150,
                },
                OutputScale {
                    name: "HDMI-A-1".into(),
                    x: 2048,
                    y: 0,
                    width: 1920,
                    height: 1080,
                    scale_120: 126,
                },
            ],
        };
        assert_eq!(
            state
                .resolve_target(None, Some((2048, 0)), Some((1920, 1080)))
                .unwrap()
                .name,
            "HDMI-A-1"
        );
        assert_eq!(
            state
                .resolve_target(Some("HDMI-A-1"), Some((0, 0)), Some((2560, 1440)))
                .unwrap()
                .name,
            "HDMI-A-1"
        );
        assert_eq!(
            state.resolve_target(None, Some((9999, 9999)), None).unwrap().name,
            "DP-1"
        );
        assert!(state.retain_outputs(&["DP-1".into()]));
        assert_eq!(state.resolve_target(Some("HDMI-A-1"), None, None).unwrap().name, "DP-1");
    }

    #[test]
    fn parses_quick_status_with_absent_optional_hardware() {
        let reply = json!({
            "ok": true,
            "audio": {
                "available": true,
                "volume": 65,
                "muted": false,
                "sink_name": "Dummy Output",
                "mic_available": false,
                "mic_muted": false
            },
            "wifi": {"available": false},
            "bluetooth": {"available": false},
            "brightness": {"available": false}
        });
        let status = parse_quick_status(&serde_json::from_value(reply).unwrap());
        assert!(status.audio.available);
        assert_eq!(status.audio.volume, 65);
        assert_eq!(status.audio.sink_name, "Dummy Output");
        assert!(!status.audio.mic_available);
        assert!(!status.wifi.available);
        assert!(!status.bluetooth.available);
        assert!(!status.brightness.available);
    }
}
