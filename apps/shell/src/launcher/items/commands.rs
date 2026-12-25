// SPDX-License-Identifier: MIT

use super::{ItemKind, LauncherItem, Model};
use crate::quick_status::{Change, QuickStatus};
use crowbar_actions::power::PowerAct;
use crowbar_ui::Icon;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::launcher) enum Command {
    Lock,
    Screensaver,
    Power(PowerAct),
    Screenshot,
    EditLastScreenshot,
    /// Whether one is being made, which this ends.
    Record(bool),
    Clipboard,
    Characters,
    AgentActivity(u64),
    QuickThemes,
    Updates,
    Yolo(bool),
    Wifi(bool),
    Bluetooth(bool),
    Volume(bool),
    Microphone(bool),
    Transfer(bool),
    Wallpaper,
    Placement,
    AppPlacement,
    Scale,
    TextSize,
}

impl Command {
    pub(in crate::launcher) fn is_control(self) -> bool {
        matches!(
            self,
            Self::Volume(_)
                | Self::Microphone(_)
                | Self::Wifi(_)
                | Self::Bluetooth(_)
                | Self::Transfer(_)
                | Self::Scale
                | Self::TextSize
        )
    }

    fn details(self) -> (&'static str, &'static str, &'static str, Icon) {
        match self {
            Self::Lock => ("lock", "Lock Screen", "lock security session power", Icon::Lock),
            Self::Screensaver => (
                "screensaver",
                "Start Screensaver",
                "screen saver murmuration flock idle art",
                Icon::Image,
            ),
            Self::Power(PowerAct::Sleep) => ("sleep", "Sleep", "suspend standby power", Icon::Suspend),
            Self::Power(PowerAct::Restart) => ("restart", "Restart", "reboot power", Icon::Reboot),
            Self::Power(PowerAct::Off) => ("shutdown", "Shut Down", "shutdown power off halt", Icon::Power),
            Self::Screenshot => (
                "screenshot",
                "Screenshot",
                "print screen capture annotate redact snip",
                Icon::Display,
            ),
            Self::EditLastScreenshot => (
                "edit-last-screenshot",
                "Edit Last Screenshot",
                "recent reopen recall markup",
                Icon::Pencil,
            ),
            Self::Record(on) => (
                "record-screen",
                if on { "Stop Recording" } else { "Record Screen" },
                "record screen recording video screencast stop",
                Icon::Video,
            ),
            Self::Clipboard => (
                "clipboard",
                "Clipboard History",
                "clipboard paste history copy",
                Icon::Copy,
            ),
            Self::Characters => (
                "characters",
                "Character Picker",
                "characters emoji symbols unicode",
                Icon::Text,
            ),
            Self::AgentActivity(_) => (
                "agent-activity",
                "Agent Activity",
                "review waiting requests working threads",
                Icon::PanelRight,
            ),
            Self::QuickThemes => ("quick-themes", "Quick Themes", "theme switcher", Icon::Palette),
            Self::Updates => ("updates", "Updates", "update upgrade software packages", Icon::Refresh),
            Self::Yolo(on) => (
                "yolo",
                if on { "Turn Off YOLO Mode" } else { "YOLO Mode" },
                "yolo root passwordless shield",
                Icon::Lock,
            ),
            Self::Wifi(on) => (
                "wifi",
                if on { "Turn Off Wi-Fi" } else { "Turn On Wi-Fi" },
                "wifi wireless wi-fi wi‑fi network on off",
                if on { Icon::Wifi } else { Icon::WifiOff },
            ),
            Self::Bluetooth(on) => (
                "bluetooth",
                if on { "Turn Off Bluetooth" } else { "Turn On Bluetooth" },
                "bt bluetooth on off",
                if on { Icon::Bluetooth } else { Icon::BluetoothOff },
            ),
            Self::Volume(muted) => (
                "volume",
                if muted { "Unmute Volume" } else { "Mute Volume" },
                "mute unmute silence speaker volume audio sound turn on off",
                if muted { Icon::Muted } else { Icon::Volume },
            ),
            Self::Microphone(muted) => (
                "microphone",
                if muted { "Unmute Microphone" } else { "Mute Microphone" },
                "mute unmute mic microphone input audio sound turn on off",
                if muted { Icon::MicrophoneOff } else { Icon::Microphone },
            ),
            Self::Transfer(on) => (
                "transfer",
                if on {
                    "Hide Nearby Transfer"
                } else {
                    "Show Nearby Transfer"
                },
                "nearby transfer discoverable discoverability localsend drop network turn on off",
                Icon::Transfer,
            ),
            Self::Wallpaper => (
                "wallpaper",
                "Cycle Wallpaper",
                "next wallpaper background picture",
                Icon::Image,
            ),
            Self::Placement => (
                "window-placement",
                "Set as default opening place & size",
                "focused window placement position size",
                Icon::Display,
            ),
            Self::AppPlacement => (
                "app-window-placement",
                "Set as default for focused app",
                "focused window placement position size app override",
                Icon::Display,
            ),
            Self::Scale => ("scale", "Display Scale →", "display scale dpi zoom", Icon::Display),
            Self::TextSize => (
                "text-size",
                "Text Size →",
                "text size font larger smaller bigger reading",
                Icon::Text,
            ),
        }
    }

    pub(in crate::launcher) fn icon(self) -> Icon {
        self.details().3
    }

    pub(in crate::launcher) fn title(self) -> &'static str {
        self.details().1
    }

    fn item(self, subtitle: impl Into<String>) -> LauncherItem {
        let (id, title, aliases, _) = self.details();
        let id = match self {
            Self::AgentActivity(revision) => format!("crowbaros:{id}/{revision}"),
            _ => format!("crowbaros:{id}"),
        };
        LauncherItem::new(id, title.into(), subtitle.into(), aliases, ItemKind::Command(self))
    }

    pub(in crate::launcher) fn matches_intent(self, phrase: &str) -> bool {
        if self.explicit_target(phrase).is_some() {
            return true;
        }
        match self {
            Self::Volume(_) => matches!(
                phrase,
                "mute"
                    | "unmute"
                    | "silence"
                    | "volume"
                    | "audio"
                    | "mute volume"
                    | "unmute volume"
                    | "volume mute"
                    | "volume unmute"
            ),
            Self::Microphone(_) => matches!(
                phrase,
                "mic"
                    | "microphone"
                    | "mute mic"
                    | "mute microphone"
                    | "unmute mic"
                    | "unmute microphone"
                    | "mic mute"
                    | "mic unmute"
                    | "microphone mute"
                    | "microphone unmute"
            ),
            Self::Wifi(_) => matches!(phrase, "wifi" | "wireless" | "wi-fi" | "wi‑fi"),
            Self::Bluetooth(_) => phrase == "bt",
            Self::Screenshot => phrase == "shot",
            Self::Record(_) => matches!(phrase, "record" | "recording" | "record screen" | "stop recording"),
            Self::Lock => matches!(phrase, "lock" | "lock screen"),
            Self::Updates => matches!(phrase, "update" | "updates" | "upgrade"),
            Self::Screensaver => matches!(
                phrase,
                "screensaver"
                    | "screen saver"
                    | "start screensaver"
                    | "start screen saver"
                    | crowbar_actions::idle_art::PLAYER
                    | "murmuration"
            ),
            Self::Power(PowerAct::Off) => matches!(phrase, "shutdown" | "shut down" | "power off" | "halt"),
            Self::Power(PowerAct::Sleep) => matches!(phrase, "sleep" | "suspend"),
            Self::Power(PowerAct::Restart) => matches!(phrase, "restart" | "reboot"),
            Self::Scale => matches!(phrase, "scale" | "display scale" | "dpi" | "zoom"),
            Self::TextSize => matches!(phrase, "text size" | "font size"),
            _ => false,
        }
    }

    fn explicit_target(self, text: &str) -> Option<bool> {
        let text = text.strip_prefix("turn ").unwrap_or(text);
        let (device, on) = if let Some(device) = text.strip_prefix("on ").or_else(|| text.strip_suffix(" on")) {
            (device, true)
        } else {
            let device = text.strip_prefix("off ").or_else(|| text.strip_suffix(" off"))?;
            (device, false)
        };
        match self {
            Self::Wifi(_) if matches!(device, "wifi" | "wi-fi" | "wi‑fi" | "wireless") => Some(on),
            Self::Bluetooth(_) if matches!(device, "bluetooth" | "bt") => Some(on),
            Self::Volume(_) if matches!(device, "volume" | "sound" | "audio" | "speaker") => Some(on),
            Self::Microphone(_) if matches!(device, "mic" | "microphone" | "input") => Some(on),
            Self::Transfer(_) if matches!(device, "transfer" | "nearby transfer" | "localsend" | "drop") => Some(on),
            _ => None,
        }
    }

    pub(in crate::launcher) fn satisfied(self, text: &str) -> Option<&'static str> {
        let mute_matches = |muted: bool| {
            self.explicit_target(text) == Some(!muted)
                || text
                    .split_whitespace()
                    .any(|word| matches!((muted, word), (true, "mute" | "silence") | (false, "unmute")))
        };
        match self {
            Self::Wifi(on) if self.explicit_target(text) == Some(on) => {
                Some(if on { "Wi-Fi already on" } else { "Wi-Fi already off" })
            }
            Self::Bluetooth(on) if self.explicit_target(text) == Some(on) => Some(if on {
                "Bluetooth already on"
            } else {
                "Bluetooth already off"
            }),
            Self::Transfer(on) if self.explicit_target(text) == Some(on) => Some(if on {
                "Transfer already visible"
            } else {
                "Transfer already hidden"
            }),
            Self::Volume(muted) if mute_matches(muted) => Some(if muted {
                "Volume already muted"
            } else {
                "Volume already unmuted"
            }),
            Self::Microphone(muted) if mute_matches(muted) => Some(if muted {
                "Mic already muted"
            } else {
                "Mic already unmuted"
            }),
            _ => None,
        }
    }

    pub(in crate::launcher) fn change(self, status: &QuickStatus) -> Result<Change, &'static str> {
        match self {
            Self::Wifi(on) if status.wifi.available && status.wifi.powered == on => Ok(Change::Wifi(!on)),
            Self::Bluetooth(on) if status.bluetooth.available && status.bluetooth.powered == on => {
                Ok(Change::Bluetooth(!on))
            }
            Self::Transfer(on) if status.transfer.available && status.transfer.discoverable == on => {
                Ok(Change::Transfer(!on))
            }
            Self::Volume(muted) if status.audio.available && status.audio.muted == muted => Ok(Change::Mute),
            Self::Microphone(muted) if status.audio.mic_available && status.audio.mic_muted == muted => {
                Ok(Change::Microphone)
            }
            _ => Err("The device changed. Choose it again."),
        }
    }
}

pub(super) fn provide(model: &Model, items: &mut Vec<LauncherItem>) {
    if let Some(summary) = crate::drawer::activity_summary(model) {
        items.push(Command::AgentActivity(model.agent.mark_revision()).item(summary));
    }
    if let Some(window) = model
        .snapshot
        .clients
        .iter()
        .find(|client| client.placement == crate::compositor::PlacementTarget::Focused)
    {
        let (_, name, title) = super::windows::identity(model, window);
        items.push(Command::Placement.item(format!("Use {title} for new windows")));
        if crowbar_actions::windows::placement::supports_override(&window.class) {
            items.push(Command::AppPlacement.item(format!("Use {title} for {name}")));
        }
    }
    let yolo = model.agent.state().yolo_mode();
    let mark = model.recording.flow.mark();
    let recording = model.recording.flow.stops();
    let thread = model.recorded_thread();
    items.extend([
        Command::Lock.item("Require your password to return"),
        Command::Screensaver.item("Play The Fjord once · Press any key to return"),
        Command::Power(PowerAct::Sleep).item("Suspend this session"),
        Command::Power(PowerAct::Restart).item("Restart this machine after confirmation"),
        Command::Power(PowerAct::Off).item("Power off this machine after confirmation"),
        Command::Screenshot.item("Capture and edit a region, window, or display"),
        Command::EditLastScreenshot.item("Reopen the latest capture from this session"),
        Command::Record(recording).item(match (recording, thread, mark) {
            (true, Some(thread), _) => format!("The Agent's for {thread}. It stays with that thread"),
            (true, None, _) => "Save it to Videos/Recordings".to_owned(),
            (false, None, Some(_)) => "The last recording is still being saved".to_owned(),
            (false, ..) => "Record a region, window, or display".to_owned(),
        }),
        Command::Clipboard.item("Choose a recent copy to paste"),
        Command::Characters.item("Insert emoji, symbols and other characters"),
        Command::QuickThemes.item("Open the theme switcher"),
        Command::Updates.item(match model.updates_ready {
            0 => "Open Updates in Software".to_owned(),
            ready => format!("{ready} ready"),
        }),
        Command::Yolo(yolo).item(if yolo {
            "Active · Turn off immediately"
        } else {
            "Off · Choose how long to turn it on"
        }),
        Command::Wallpaper.item("Use the next background in this theme"),
    ]);
    controls(&model.quick_status, items);
}

fn controls(status: &QuickStatus, items: &mut Vec<LauncherItem>) {
    let state = |on| if on { "Currently on" } else { "Currently off" };
    if status.wifi.available {
        items.push(Command::Wifi(status.wifi.powered).item(state(status.wifi.powered)));
    }
    if status.bluetooth.available {
        items.push(Command::Bluetooth(status.bluetooth.powered).item(state(status.bluetooth.powered)));
    }
    let audio = &status.audio;
    if audio.available {
        let muted = if audio.muted { " · Muted" } else { "" };
        items.push(Command::Volume(audio.muted).item(format!("Volume {}%{muted}", audio.volume)));
    }
    if audio.mic_available {
        items.push(Command::Microphone(audio.mic_muted).item(if audio.mic_muted {
            "Currently muted"
        } else {
            "Currently on"
        }));
    }
    if status.transfer.available {
        items.push(
            Command::Transfer(status.transfer.discoverable).item(if status.transfer.discoverable {
                "Discoverable by nearby devices"
            } else {
                "Hidden from nearby devices"
            }),
        );
    }
    if status.display_scale.available() {
        items.push(Command::Scale.item("Choose a scale for this display"));
    }
    items.push(Command::TextSize.item("Choose a size for text on every display"));
}
