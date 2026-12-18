// SPDX-License-Identifier: MIT
//! Quick Settings data model, volume/brightness clamping, and OSD timeout
//! state.

use crowbar_protocol::launcher::{self as wire, AudioStatus, BluetoothStatus, BrightnessStatus, WifiStatus};
use std::time::{Duration, Instant};

pub(crate) const OSD_DURATION: Duration = Duration::from_millis(1600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Level {
    Volume,
    Brightness,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Level(Level, u32),
    Mute,
    Microphone,
    Wifi(bool),
    Bluetooth(bool),
    Transfer(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceRequest {
    Read,
    ReadTransfer,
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
            match (self.0.back_mut(), request) {
                (
                    Some(DeviceRequest::Set(Change::Level(level, percent))),
                    DeviceRequest::Set(Change::Level(target, value)),
                ) if *level == target => {
                    *percent = value;
                    return false;
                }
                (Some(DeviceRequest::Read), DeviceRequest::Read) => return false,
                _ => {}
            }
        }
        self.0.push_back(request);
        idle
    }

    pub(crate) fn advance(&mut self) -> Option<DeviceRequest> {
        self.0.pop_front();
        self.0.front().copied()
    }

    pub(crate) fn level(&self, level: Level, status: &QuickStatus) -> u32 {
        let current = match level {
            Level::Volume => status.audio.volume,
            Level::Brightness => status.brightness.percent,
        };
        self.0.iter().fold(current, |value, request| match *request {
            DeviceRequest::Set(Change::Level(target, percent)) if target == level => percent,
            DeviceRequest::Step(target, delta) if target == level => {
                let next = value.saturating_add_signed(delta);
                match level {
                    Level::Volume => clamp_volume_percent(next),
                    Level::Brightness => clamp_brightness_percent(next),
                }
            }
            _ => value,
        })
    }

    pub(crate) fn reading(&self) -> bool {
        self.0.contains(&DeviceRequest::Read)
    }

    pub(crate) fn pending(&self) -> Option<Change> {
        self.0.iter().rev().find_map(|request| match request {
            DeviceRequest::Set(change) => Some(*change),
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct QuickStatus {
    pub(crate) audio: AudioQuickState,
    pub(crate) wifi: WifiQuickState,
    pub(crate) bluetooth: BluetoothQuickState,
    pub(crate) transfer: TransferQuickState,
    pub(crate) brightness: BrightnessState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OsdKind {
    Volume,
    Microphone,
    Brightness,
}

impl OsdKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Volume => "Volume",
            Self::Microphone => "Microphone",
            Self::Brightness => "Brightness",
        }
    }

    pub(crate) fn log_name(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::Microphone => "microphone",
            Self::Brightness => "brightness",
        }
    }
}

impl QuickStatus {
    pub(crate) fn with_transfer(mut self, transfer: TransferQuickState) -> Self {
        self.transfer = transfer;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OsdState {
    pub(crate) kind: OsdKind,
    pub(crate) percent: u32,
    pub(crate) muted: bool,
    pub(crate) expires_at: Instant,
    pub(crate) sequence: u64,
}

impl OsdState {
    pub(crate) fn new(kind: OsdKind, percent: u32, muted: bool, now: Instant, sequence: u64) -> Self {
        let clamped = match kind {
            OsdKind::Brightness => clamp_brightness_percent(percent),
            OsdKind::Volume | OsdKind::Microphone => clamp_volume_percent(percent),
        };
        Self {
            kind,
            percent: clamped,
            muted,
            expires_at: now + OSD_DURATION,
            sequence,
        }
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
