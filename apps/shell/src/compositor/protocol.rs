// SPDX-License-Identifier: MIT
use anyhow::{Result, bail};
use crowbar_protocol::launcher::ActivationToken;
pub(crate) use crowbar_protocol::lever::AGENT_WORKSPACE;
use crowbar_protocol::lever::{
    SHARE_KIND_CLIPBOARD, SHARE_KIND_DESKTOP_SOUND, SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW,
    SHARE_KIND_WINDOW, WorkspaceAction, WorkspaceExpectation,
};
use crowbar_protocol::settings_bridge::{self, FrameCapabilities};
use serde::{Deserialize, Serialize};
use std::{io::Read, os::unix::net::UnixStream, time::Duration};

use crate::channel::Sender;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Workspace {
    pub(crate) id: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PlacementTarget {
    #[default]
    Unavailable,
    Available,
    Focused,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Client {
    pub(crate) placement: PlacementTarget,
    pub(crate) address: String,
    pub(crate) class: String,
    pub(crate) title: String,
    pub(crate) workspace: Workspace,
    /// It opened without the keyboard and has not had it since: the bar
    /// shows it wants attention. Only the CrowbarOS compositor says so.
    pub(crate) attention: bool,
    /// Whether the window is fullscreen (covering the bar).
    pub(crate) fullscreen: bool,
    /// Whether the window is minimized (hidden in-place on its workspace).
    pub(crate) minimized: bool,
    /// The display this window is on, as Fulcrum names it.
    pub(crate) output: String,
    /// The thread whose program opened this window, which makes it that
    /// thread's: it opens in the thread's Agent's workspace (`workspace` 0)
    /// and stays the thread's wherever the person moves it. `None` for the
    /// person's own window.
    pub(crate) thread: Option<String>,
    /// Fulcrum frames the window as the Agent's: a thread opened it, or it is
    /// a dialog of a window one opened. It only names the window to assistive
    /// technology; `thread` says what may be done with it.
    pub(crate) agent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Snapshot {
    pub(crate) workspace: i32,
    pub(crate) clients: Vec<Client>,
    pub(crate) active: Client,
    pub(crate) connected: bool,
    /// The compositor locked the session: the lock screen shows.
    pub(crate) locked: bool,
    /// The thread whose Agent's workspace the person is looking at, in place
    /// of their own workspace, which `workspace` still names.
    pub(crate) visiting: Option<String>,
}

/// The summon gesture, Super+L, as the compositor tells of it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct Summon {
    /// The display the pointer was on.
    pub(crate) output: String,
    /// That display's width on the desktop, in logical pixels.
    pub(crate) width: f32,
    /// The keyboard is in the Agent's surface.
    pub(crate) keyboard: bool,
}

/// The global `Super+Q` quote gesture, as Fulcrum sends it over the control channel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct QuoteGesture {
    #[serde(default)]
    pub(crate) in_agent: bool,
    #[serde(default)]
    pub(crate) output: String,
    #[serde(default)]
    pub(crate) x: i32,
    #[serde(default)]
    pub(crate) y: i32,
    #[serde(default)]
    pub(crate) window_id: Option<String>,
    #[serde(default)]
    pub(crate) app_id: Option<String>,
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(default)]
    pub(crate) workspace: Option<u32>,
    #[serde(default)]
    pub(crate) from_clipboard: bool,
    #[serde(default)]
    pub(crate) text: Option<String>,
    #[serde(default)]
    pub(crate) image_mime: Option<String>,
    #[serde(default)]
    pub(crate) image_base64: Option<String>,
    #[serde(default)]
    pub(crate) empty: bool,
    #[serde(default)]
    pub(crate) too_large: bool,
}

/// A display scale change reported by Fulcrum (e.g. from `Super` + scroll).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct DisplayScale {
    pub(crate) output: String,
    pub(crate) scale_120: u32,
}

/// A hardware volume, mute, or brightness key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MediaKey {
    VolumeUp,
    VolumeDown,
    VolumeMute,
    MicMute,
    BrightnessUp,
    BrightnessDown,
}

/// Which picker the person asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    History,
    Characters,
}

/// The display a screenshot is taken of, and the windows on it.
#[derive(Debug, Deserialize)]
pub(crate) struct Target {
    pub(crate) output: String,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) scale_120: u32,
    pub(crate) pointer: Option<(f64, f64)>,
    pub(crate) windows: Vec<[i32; 4]>,
    /// The ID of each of `windows`, in the same order.
    #[serde(default)]
    pub(crate) window_ids: Vec<String>,
}

impl Target {
    /// The ID of the window at `index` of `windows`, if Fulcrum named each one.
    pub(crate) fn window_id(&self, index: usize) -> Option<&str> {
        (self.window_ids.len() == self.windows.len())
            .then(|| self.window_ids.get(index))?
            .map(String::as_str)
    }
}

/// One JSON frame received from Fulcrum on the control channel.
pub(super) enum IncomingMessage {
    /// A frame carrying an `"event"` key (taking precedence over `"reply"`).
    Event(IncomingEvent),
    /// A frame with no `"event"` key and a string `"reply"` key.
    Reply(IncomingReply),
    /// Any other JSON value (non-object, missing `"reply"`, or non-string `"reply"`).
    Unexpected,
}

/// The JSON object of a non-error reply, decoded into the caller's reply type
/// or handed through verbatim for settings-bridge queries.
pub(super) struct ReplyBody(serde_json::Value);

impl ReplyBody {
    pub(super) fn decode<T: serde::de::DeserializeOwned>(self) -> Result<T, serde_json::Error> {
        serde_json::from_value(self.0)
    }

    pub(super) fn into_value(self) -> serde_json::Value {
        self.0
    }
}

/// One reply frame read from the control channel: either a refusal
/// (`"reply": "error"`) or a reply Fulcrum accepted.
pub(super) enum IncomingReply {
    Error { message: serde_json::Value },
    Taken(ReplyBody),
}

enum ParsedEvent {
    Valid(WireEvent),
    Malformed(String),
    NonStringTag,
}

/// One event frame read from the control channel, holding its raw `"event"`
/// tag value for logging and its typed [`WireEvent`] when valid.
pub(super) struct IncomingEvent {
    tag: serde_json::Value,
    parsed: ParsedEvent,
}

impl IncomingEvent {
    fn is_snapshot(&self) -> bool {
        matches!(&self.tag, serde_json::Value::String(name) if name == "snapshot")
    }

    fn into_event(self) -> Option<Event> {
        match self.parsed {
            ParsedEvent::Valid(event) => event.into_event(),
            ParsedEvent::Malformed(error) => {
                if let serde_json::Value::String(what) = &self.tag {
                    log::warn!("Compositor: a {what} event: {error}");
                }
                None
            }
            ParsedEvent::NonStringTag => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct PreviewEnd {
    pub(crate) preview: u64,
    #[serde(default)]
    pub(crate) unavailable: bool,
}

/// One unsolicited event from Fulcrum on the control channel, in its wire shape
/// (`compositor/tests/fixtures/shell-control/*.event.json`).
#[derive(Debug, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum WireEvent {
    Screenshot,
    EditLastScreenshot,
    RecordScreen,
    RecordingMenu,
    ClipboardChanged,
    Clipboard,
    Characters,
    Terminal,
    Browser,
    ThemeSwitcher,
    BackgroundSwitcher,
    AppearanceSettings,
    ResetAppearance,
    Launcher,
    Locked,
    Unlocked,
    VolumeUp,
    VolumeDown,
    VolumeMute,
    MicMute,
    BrightnessUp,
    BrightnessDown,
    Summon(Summon),
    Quote(QuoteGesture),
    StopAgent,
    PutAgentAway,
    Snapshot(SnapshotPayload),
    WorkspacePreviewEnded(PreviewEnd),
    WorkspacePreviewVisibility {
        preview: u64,
        visible: bool,
    },
    SharesChanged(SharesPayload),
    Root(RootState),
    Asks {
        threads: Vec<String>,
    },
    ShareTake(ShareTake),
    Outputs {
        outputs: Vec<String>,
    },
    DisplayScale(DisplayScale),
    WindowBounds(WindowBounds),
    #[serde(other)]
    Unknown,
}

impl WireEvent {
    fn into_event(self) -> Option<Event> {
        match self {
            Self::Screenshot => Some(Event::Screenshot),
            Self::EditLastScreenshot => Some(Event::EditLastScreenshot),
            Self::RecordScreen => Some(Event::RecordScreen),
            Self::RecordingMenu => Some(Event::RecordingMenu),
            Self::ClipboardChanged => Some(Event::ClipboardChanged),
            Self::Clipboard => Some(Event::Picker(Kind::History)),
            Self::Characters => Some(Event::Picker(Kind::Characters)),
            Self::Terminal => Some(Event::Terminal),
            Self::Browser => Some(Event::Browser),
            Self::ThemeSwitcher => Some(Event::ThemeSwitcher),
            Self::BackgroundSwitcher => Some(Event::BackgroundSwitcher),
            Self::AppearanceSettings => Some(Event::AppearanceSettings),
            Self::ResetAppearance => Some(Event::ResetAppearance),
            Self::Launcher => Some(Event::Toggle),
            Self::Locked => Some(Event::Lock(true)),
            Self::Unlocked => Some(Event::Lock(false)),
            Self::VolumeUp => Some(Event::MediaKey(MediaKey::VolumeUp)),
            Self::VolumeDown => Some(Event::MediaKey(MediaKey::VolumeDown)),
            Self::VolumeMute => Some(Event::MediaKey(MediaKey::VolumeMute)),
            Self::MicMute => Some(Event::MediaKey(MediaKey::MicMute)),
            Self::BrightnessUp => Some(Event::MediaKey(MediaKey::BrightnessUp)),
            Self::BrightnessDown => Some(Event::MediaKey(MediaKey::BrightnessDown)),
            Self::Summon(summon) => Some(Event::Summon(summon)),
            Self::Quote(quote) => Some(Event::Quote(quote)),
            Self::StopAgent => Some(Event::StopAgent),
            Self::PutAgentAway => Some(Event::PutAgentAway),
            Self::Snapshot(payload) => Some(Event::Snapshot(payload.into_snapshot())),
            Self::WorkspacePreviewEnded(end) => Some(Event::WorkspacePreviewEnded(end)),
            Self::WorkspacePreviewVisibility { preview, visible } => {
                Some(Event::WorkspacePreviewVisibility(preview, visible))
            }
            Self::SharesChanged(payload) => Some(Event::SharesChanged(payload.into_snapshot())),
            Self::Root(root) => Some(Event::RootState(root)),
            Self::Asks { threads } => Some(Event::AsksWaiting(threads)),
            Self::ShareTake(take) => Some(Event::ShareTake(take)),
            Self::Outputs { outputs } => Some(Event::Displays(outputs)),
            Self::DisplayScale(scale) => Some(Event::DisplayScale(scale)),
            Self::WindowBounds(bounds) => Some(Event::WindowBounds(bounds)),
            Self::Unknown => None,
        }
    }
}

impl<'de> Deserialize<'de> for IncomingMessage {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MessageVisitor;

        impl<'de> serde::de::Visitor<'de> for MessageVisitor {
            type Value = IncomingMessage;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a compositor control channel frame")
            }

            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(IncomingMessage::Unexpected)
            }

            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(IncomingMessage::Unexpected)
            }

            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(IncomingMessage::Unexpected)
            }

            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(IncomingMessage::Unexpected)
            }

            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(IncomingMessage::Unexpected)
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(IncomingMessage::Unexpected)
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(IncomingMessage::Unexpected)
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(IncomingMessage::Unexpected)
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut fields = serde_json::Map::new();
                let mut event_tag: Option<serde_json::Value> = None;
                let mut reply_tag: Option<serde_json::Value> = None;
                let mut error_message: Option<serde_json::Value> = None;
                while let Some((key, value)) = map.next_entry::<String, serde_json::Value>()? {
                    if key == "event" {
                        event_tag = Some(value.clone());
                    } else if key == "reply" {
                        reply_tag = Some(value.clone());
                    } else if key == "message" {
                        error_message = Some(value.clone());
                    }
                    fields.insert(key, value);
                }
                if let Some(tag) = event_tag {
                    let body = serde_json::Value::Object(fields);
                    let parsed = match &tag {
                        serde_json::Value::String(_) => match serde_json::from_value::<WireEvent>(body) {
                            Ok(event) => ParsedEvent::Valid(event),
                            Err(error) => ParsedEvent::Malformed(error.to_string()),
                        },
                        _ => ParsedEvent::NonStringTag,
                    };
                    return Ok(IncomingMessage::Event(IncomingEvent { tag, parsed }));
                }
                if let Some(serde_json::Value::String(kind)) = reply_tag {
                    if kind == "error" {
                        return Ok(IncomingMessage::Reply(IncomingReply::Error {
                            message: error_message.unwrap_or(serde_json::Value::Null),
                        }));
                    }
                    return Ok(IncomingMessage::Reply(IncomingReply::Taken(ReplyBody(
                        serde_json::Value::Object(fields),
                    ))));
                }
                Ok(IncomingMessage::Unexpected)
            }
        }

        deserializer.deserialize_any(MessageVisitor)
    }
}

/// The connected displays list read from an `outputs` reply.
#[derive(Debug, Deserialize)]
pub(super) struct OutputsReply {
    pub(super) outputs: Vec<OutputEntry>,
}

/// One element of an `outputs` reply's `outputs` array, carrying its string
/// `name` when present and tolerating any other JSON shape.
#[derive(Debug, Default)]
pub(super) struct OutputEntry {
    pub(super) name: Option<String>,
}

struct StringOrNone(Option<String>);

impl<'de> Deserialize<'de> for StringOrNone {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StringOrNoneVisitor;

        impl<'de> serde::de::Visitor<'de> for StringOrNoneVisitor {
            type Value = StringOrNone;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(StringOrNone(Some(value.to_owned())))
            }

            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(StringOrNone(Some(value)))
            }

            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(StringOrNone(None))
            }

            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(StringOrNone(None))
            }

            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(StringOrNone(None))
            }

            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(StringOrNone(None))
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(StringOrNone(None))
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(StringOrNone(None))
            }

            fn visit_some<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
                deserializer.deserialize_any(self)
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(StringOrNone(None))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(StringOrNone(None))
            }
        }

        deserializer.deserialize_any(StringOrNoneVisitor)
    }
}

impl<'de> Deserialize<'de> for OutputEntry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntryVisitor;

        impl<'de> serde::de::Visitor<'de> for EntryVisitor {
            type Value = OutputEntry;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(OutputEntry::default())
            }

            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(OutputEntry::default())
            }

            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(OutputEntry::default())
            }

            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(OutputEntry::default())
            }

            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(OutputEntry::default())
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(OutputEntry::default())
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(OutputEntry::default())
            }

            fn visit_some<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
                deserializer.deserialize_any(self)
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(OutputEntry::default())
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut name = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "name" {
                        name = map.next_value::<StringOrNone>()?.0;
                    } else {
                        let _ = map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                Ok(OutputEntry { name })
            }
        }

        deserializer.deserialize_any(EntryVisitor)
    }
}

/// The clipboard history as its reply carries it, newest first.
#[derive(Deserialize)]
pub(super) struct ClipboardHistory {
    pub(super) items: Vec<String>,
}

/// A request to the compositor for an Agent's workspace or window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Arrange {
        action: WorkspaceAction,
        window: Option<String>,
        expected: WorkspaceExpectation,
    },
    Show {
        thread: String,
    },
    Move {
        window: String,
        workspace: i32,
    },
    Return {
        window: String,
    },
    FocusWorkspace(i32),
    Focus {
        window: String,
    },
    Minimize {
        window: String,
    },
}

impl Request {
    pub(crate) fn arrange(action: WorkspaceAction, thread: &str, window: Option<String>, snapshot: &Snapshot) -> Self {
        Self::Arrange {
            action,
            window,
            expected: WorkspaceExpectation {
                thread: thread.into(),
                workspace: snapshot.workspace.cast_unsigned(),
                visiting: snapshot.visiting.clone(),
            },
        }
    }

    pub(crate) fn send(&self, adapter: &dyn Adapter) -> anyhow::Result<()> {
        match self {
            Request::Arrange {
                action,
                window,
                expected,
            } => adapter.arrange_agent_workspace(*action, window.as_deref(), expected),
            Request::Show { thread } => adapter.show_agent_workspace(thread),
            Request::Move { window, workspace } => adapter.move_window(window, *workspace),
            Request::Return { window } => adapter.return_window(window),
            Request::FocusWorkspace(id) => adapter.focus_workspace(*id),
            Request::Focus { window } => adapter.focus_window(window),
            Request::Minimize { window } => adapter.minimize_window(window),
        }
    }
}

/// Updates the ordered list of minimized window addresses against a new
/// snapshot: prunes windows that are no longer minimized or have closed, and
/// appends newly minimized windows in snapshot order. Returns `true` if the
/// order changed.
pub(crate) fn update_minimized_order(order: &mut Vec<String>, clients: &[Client]) -> bool {
    let before = order.clone();
    order.retain(|id| clients.iter().any(|c| c.minimized && c.address == *id));
    for client in clients {
        if client.minimized && !order.iter().any(|id| id == &client.address) {
            order.push(client.address.clone());
        }
    }
    *order != before
}

/// What the compositor tells the shell without being asked.
#[derive(Clone, Debug)]
pub(crate) enum Event {
    Toggle,
    Terminal,
    Browser,
    ThemeSwitcher,
    BackgroundSwitcher,
    AppearanceSettings,
    ResetAppearance,
    Screenshot,
    EditLastScreenshot,
    RecordScreen,
    RecordingMenu,
    Picker(Kind),
    ClipboardChanged,
    Summon(Summon),
    Quote(QuoteGesture),
    StopAgent,
    PutAgentAway,
    MediaKey(MediaKey),
    Lock(bool),
    Snapshot(Snapshot),
    WorkspacePreviewEnded(PreviewEnd),
    WorkspacePreviewVisibility(u64, bool),
    Displays(Vec<String>),
    DisplayScale(DisplayScale),
    SharesChanged(SharesSnapshot),
    AsksWaiting(Vec<String>),
    RootState(RootState),
    ShareTake(ShareTake),
    WindowBounds(WindowBounds),
}

/// Where the window the shell follows is.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct WindowBounds {
    pub(crate) id: String,
    /// The display it is on, or empty once it is gone.
    pub(crate) output: String,
    /// Its left, top, width and height on that display.
    pub(crate) bounds: Option<[i32; 4]>,
    /// Every display, wherever the window is.
    pub(crate) displays: Vec<DisplayBounds>,
}

/// Where a display is on the desktop.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct DisplayBounds {
    pub(crate) output: String,
    /// Its left, top, width and height.
    pub(crate) bounds: [i32; 4],
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// What a Share gives a thread: the clipboard, the sight of a window or a
/// display, the use of one, or what the desktop plays. Each is written on the control channel as
/// [`ShareKind::as_str`] gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShareKind {
    Clipboard,
    Window,
    Display,
    UseWindow,
    UseDisplay,
    /// What the desktop plays, for a recording.
    DesktopSound,
}

impl ShareKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ShareKind::Clipboard => SHARE_KIND_CLIPBOARD,
            ShareKind::Window => SHARE_KIND_WINDOW,
            ShareKind::Display => SHARE_KIND_DISPLAY,
            ShareKind::UseWindow => SHARE_KIND_USE_WINDOW,
            ShareKind::UseDisplay => SHARE_KIND_USE_DISPLAY,
            ShareKind::DesktopSound => SHARE_KIND_DESKTOP_SOUND,
        }
    }

    /// The kind `word` names, and `None` for a word that names none.
    pub(crate) fn from_word(word: &str) -> Option<Self> {
        match word {
            SHARE_KIND_CLIPBOARD => Some(ShareKind::Clipboard),
            SHARE_KIND_WINDOW => Some(ShareKind::Window),
            SHARE_KIND_DISPLAY => Some(ShareKind::Display),
            SHARE_KIND_USE_WINDOW => Some(ShareKind::UseWindow),
            SHARE_KIND_USE_DISPLAY => Some(ShareKind::UseDisplay),
            SHARE_KIND_DESKTOP_SOUND => Some(ShareKind::DesktopSound),
            _ => None,
        }
    }

    /// Whether the Share is of the use of a window or a display.
    pub(crate) fn is_use(self) -> bool {
        matches!(self, ShareKind::UseWindow | ShareKind::UseDisplay)
    }
}

impl Serialize for ShareKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// How long a Share lasts: `Once`, for one send or one request, or
/// `Allowance`, for the thread until the person ends it. Each is written on
/// the control channel as [`ShareScope::as_str`] gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShareScope {
    Once,
    Allowance,
}

impl ShareScope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ShareScope::Once => "once",
            ShareScope::Allowance => "allowance",
        }
    }

    /// The scope `word` names, and `None` for a word that names none.
    pub(crate) fn from_word(word: &str) -> Option<Self> {
        match word {
            "once" => Some(ShareScope::Once),
            "allowance" => Some(ShareScope::Allowance),
            _ => None,
        }
    }
}

impl Serialize for ShareScope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// One active thread Allowance or live turn-scoped use share held in Fulcrum
/// memory (`shares_changed` / `list_shares`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShareAllowance {
    pub(crate) thread: String,
    /// The Share's kind in the word Fulcrum wrote, which may be one the
    /// shell does not know.
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    /// True when this entry came from Fulcrum's `turn_uses` array (a live
    /// turn-scoped `once` use share that ends when the turn finishes).
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) turn_only: bool,
}

/// One window whose use an Agent thread's pointer currently holds in Fulcrum
/// (`shares_changed` / `list_shares` `active_uses`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActiveWindowUse {
    pub(crate) thread: String,
    pub(crate) window: String,
}

/// One window or display currently watched by an open capture stream in Fulcrum
/// (`shares_changed` / `list_shares` `active_streams`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActiveCaptureStream {
    pub(crate) thread: String,
    pub(crate) kind: String,
    pub(crate) target: String,
}

/// Complete share, active-window-use, and active-capture-stream state reported
/// by Fulcrum (`shares_changed` / `list_shares`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SharesSnapshot {
    pub(crate) allowances: Vec<ShareAllowance>,
    #[serde(default)]
    pub(crate) active_uses: Vec<ActiveWindowUse>,
    #[serde(default)]
    pub(crate) active_streams: Vec<ActiveCaptureStream>,
    #[serde(default)]
    pub(crate) stopped: bool,
}

/// YOLO mode and the threads that hold a root allowance, as Fulcrum holds
/// them (`root`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RootState {
    pub(crate) yolo: bool,
    /// When YOLO mode turned on for a time ends, in Unix seconds. `None`
    /// while it is off, or on until the person turns it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) until: Option<u64>,
    #[serde(default)]
    pub(crate) allowances: Vec<String>,
}

/// How long YOLO mode stays on, as the person picks it when they turn it on. Each is written on the control channel as
/// [`YoloDuration::as_str`] gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) enum YoloDuration {
    #[serde(rename = "15-minutes")]
    FifteenMinutes,
    #[serde(rename = "1-hour")]
    OneHour,
    #[serde(rename = "1-day")]
    OneDay,
    #[serde(rename = "until-off")]
    UntilOff,
}

impl YoloDuration {
    /// Every duration, in the order the switch's menu offers them.
    pub(crate) const ALL: [YoloDuration; 4] = [
        YoloDuration::FifteenMinutes,
        YoloDuration::OneHour,
        YoloDuration::OneDay,
        YoloDuration::UntilOff,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            YoloDuration::FifteenMinutes => "15-minutes",
            YoloDuration::OneHour => "1-hour",
            YoloDuration::OneDay => "1-day",
            YoloDuration::UntilOff => "until-off",
        }
    }
}

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

fn bool_or_false<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    struct BoolOrFalse;

    impl<'de> serde::de::Visitor<'de> for BoolOrFalse {
        type Value = bool;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("any JSON value")
        }

        fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<bool, E> {
            Ok(value)
        }

        fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<bool, E> {
            Ok(false)
        }

        fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<bool, E> {
            Ok(false)
        }

        fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<bool, E> {
            Ok(false)
        }

        fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<bool, E> {
            Ok(false)
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<bool, E> {
            Ok(false)
        }

        fn visit_none<E: serde::de::Error>(self) -> Result<bool, E> {
            Ok(false)
        }

        fn visit_some<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<bool, D::Error> {
            deserializer.deserialize_any(self)
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(false)
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
            while map
                .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                .is_some()
            {}
            Ok(false)
        }
    }

    deserializer.deserialize_any(BoolOrFalse)
}

/// The share, active-window-use, and capture-stream fields carried by a
/// `shares_changed` event or `list_shares` reply.
#[derive(Debug, Deserialize)]
pub(super) struct SharesPayload {
    allowances: Vec<ShareAllowance>,
    #[serde(default, deserialize_with = "null_as_default")]
    turn_uses: Vec<ShareAllowance>,
    #[serde(default, deserialize_with = "null_as_default")]
    active_uses: Vec<ActiveWindowUse>,
    #[serde(default, deserialize_with = "null_as_default")]
    active_streams: Vec<ActiveCaptureStream>,
    #[serde(default, deserialize_with = "bool_or_false")]
    stopped: bool,
}

impl SharesPayload {
    pub(super) fn into_snapshot(self) -> SharesSnapshot {
        let mut allowances = self.allowances;
        for share in &mut allowances {
            share.turn_only = false;
        }
        let mut turn_uses = self.turn_uses;
        for share in &mut turn_uses {
            share.turn_only = true;
        }
        allowances.extend(turn_uses);
        SharesSnapshot {
            allowances,
            active_uses: self.active_uses,
            active_streams: self.active_streams,
            stopped: self.stopped,
        }
    }
}

/// One live share read served by Fulcrum (`share_take` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShareTake {
    pub(crate) thread: String,
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct SharesGrantRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) clipboard_scope: Option<ShareScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) clipboard_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) visual_kind: Option<ShareKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) visual_target: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) visual_scope: Option<ShareScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) visual_token: Option<&'a str>,
    /// The share to see is given to a recording, and one for once pays for no capture.
    #[serde(rename = "recording", skip_serializing_if = "std::ops::Not::not")]
    pub(crate) for_recording: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) desktop_sound_scope: Option<ShareScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) desktop_sound_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) use_kind: Option<ShareKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) use_target: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) use_scope: Option<ShareScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) use_token: Option<&'a str>,
}

#[derive(Deserialize)]
pub(super) struct LaunchingReply {
    pub(super) token: ActivationToken,
}

#[derive(Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub(super) enum FrameReply {
    FrameCapabilities(FrameCapabilities),
    Ok,
}

#[derive(Serialize)]
pub(super) struct FrameColors {
    focused: String,
    unfocused: String,
    background: String,
}

impl From<&crowbar_theme::ThemeColors> for FrameColors {
    fn from(colors: &crowbar_theme::ThemeColors) -> Self {
        Self {
            focused: crowbar_theme::hex(colors.focus),
            unfocused: crowbar_theme::hex(colors.line),
            background: crowbar_theme::hex(colors.canvas),
        }
    }
}

/// One request of the shell's control channel, as Fulcrum reads it: `op`
/// names it, and its fields follow in the order the contract writes them
/// (`compositor/tests/fixtures/shell-control/`). A field that is `None` is
/// left out.
#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(super) enum ControlRequest<'a> {
    Snapshot,
    PrepareScreenshot,
    FocusWorkspace {
        id: i32,
    },
    FocusWindow {
        id: &'a str,
    },
    WindowIcon {
        id: &'a str,
        rgba: &'a str,
    },
    MinimizeWindow {
        id: &'a str,
    },
    FollowWindow {
        id: Option<&'a str>,
    },
    MoveWindow {
        id: &'a str,
        workspace: i32,
    },
    CloseWindow {
        id: &'a str,
    },
    OpenWorkspacePreview {
        preview: u64,
        thread: &'a str,
        window: &'a str,
    },
    WorkspacePreviewArea {
        preview: u64,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    WorkspacePreview {
        preview: u64,
        width: u32,
    },
    CloseWorkspacePreview {
        preview: u64,
    },
    ArrangeAgentWorkspace {
        action: WorkspaceAction,
        thread: &'a str,
        window: Option<&'a str>,
        workspace: u32,
        visiting: Option<&'a str>,
    },
    ShowAgentWorkspace {
        thread: &'a str,
    },
    ReturnWindow {
        id: &'a str,
    },
    Launching,
    SetTheme(FrameColors),
    SetFrameStyle {
        version: u8,
        #[serde(flatten)]
        colors: FrameColors,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        border: u8,
        radius: u8,
        shadow: u8,
        opacity: u8,
        #[serde(skip_serializing_if = "Option::is_none")]
        icons: Option<crowbar_theme::icons::Treatment>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor_family: Option<crowbar_theme::cursor::Family>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor_size: Option<crowbar_theme::cursor::Size>,
    },
    StartScreensaver,
    Lock,
    Unlock,
    FocusAgent,
    UnfocusAgent,
    ClipboardStart,
    ClipboardHistory,
    ClipboardClear,
    GrantShare {
        thread: &'a str,
        kind: ShareKind,
        scope: ShareScope,
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        token: Option<&'a str>,
    },
    GrantShares {
        thread: &'a str,
        #[serde(flatten)]
        shares: &'a SharesGrantRequest<'a>,
    },
    RevokeShare {
        thread: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        kind: Option<ShareKind>,
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        token: Option<&'a str>,
    },
    BindShare {
        from: &'a str,
        thread: &'a str,
    },
    ListShares,
    StopAgent,
    ResumeAgent,
    AskYoloMode {
        duration: YoloDuration,
    },
    YoloModeOff,
    AskRootAllowance {
        thread: &'a str,
    },
    EndRootAllowance {
        thread: &'a str,
    },
    ThreadTitle {
        thread: &'a str,
        title: &'a str,
    },
    /// A request of the settings bridge, which this channel carries under
    /// the names `crowbar_protocol::settings_bridge` gives it.
    #[serde(untagged)]
    Settings(settings_bridge::Request),
    /// A `configure_*` request of the settings bridge that the settings
    /// bridge's server has checked and built, passed on as it is.
    #[serde(untagged)]
    Configure(serde_json::Value),
}

#[derive(Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum PreviewReply {
    WorkspacePreviewPaused {
        preview: u64,
    },
    WorkspacePreview {
        preview: u64,
        width: u32,
        height: u32,
        rgb: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PreviewFrame {
    Paused,
    Pixels(Vec<u8>),
}

impl PreviewReply {
    pub(super) fn frame(self, number: u64, requested: u32) -> Result<PreviewFrame> {
        let (width, height, rgb) = match self {
            Self::WorkspacePreviewPaused { preview } if preview == number => return Ok(PreviewFrame::Paused),
            Self::WorkspacePreview {
                preview,
                width,
                height,
                rgb,
            } if preview == number => (width, height, rgb),
            _ => bail!("Mismatched workspace preview"),
        };
        if requested != width
            || !(8..=192).contains(&width)
            || height != (width * 5 + 4) / 8
            || rgb.len() != (width * height * 6) as usize
            || !rgb.as_bytes().iter().all(u8::is_ascii_hexdigit)
        {
            bail!("Invalid workspace preview");
        }
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for start in (0..rgb.len()).step_by(6) {
            for at in [start, start + 2, start + 4] {
                rgba.push(u8::from_str_radix(&rgb[at..at + 2], 16)?);
            }
            rgba.push(255);
        }
        Ok(PreviewFrame::Pixels(rgba))
    }
}

/// What the shell asks of the compositor it runs under: the windows and
/// workspaces, focus, lock, clipboard history, outputs, and settings.
pub(crate) trait Adapter: Send + Sync {
    fn prepare_screenshot(&self) -> Result<Target>;
    fn clipboard_start(&self) -> Result<()>;
    fn clipboard_history(&self, clear: bool) -> Result<Vec<String>>;
    fn frame_capabilities(&self) -> Result<&FrameCapabilities>;
    fn set_frames(&self, theme: &crowbar_theme::ActiveTheme) -> Result<()>;
    fn snapshot(&self) -> Result<Snapshot>;
    fn focus_workspace(&self, id: i32) -> Result<()>;
    fn focus_window(&self, address: &str) -> Result<()>;
    /// Minimizes a window in-place on its workspace.
    fn minimize_window(&self, address: &str) -> Result<()>;
    /// Asks to be told where a window is from here on, in place of any other, or of none.
    fn follow_window(&self, address: Option<&str>) -> Result<()>;
    fn window_icon(&self, address: &str, rgba: &str) -> Result<()>;
    /// Shows a thread's Agent's workspace in place of the person's, on the
    /// display the pointer is on.
    fn show_agent_workspace(&self, thread: &str) -> Result<()>;
    fn open_workspace_preview(&self, preview: u64, thread: &str, window: &str) -> Result<()>;
    fn workspace_preview_area(&self, preview: u64, area: [u32; 4]) -> Result<()>;
    fn workspace_preview(&self, preview: u64, width: u32, visible: &dyn Fn() -> bool) -> Result<PreviewFrame>;
    fn close_workspace_preview(&self, preview: u64) -> Result<()>;
    fn arrange_agent_workspace(
        &self,
        action: WorkspaceAction,
        window: Option<&str>,
        expected: &WorkspaceExpectation,
    ) -> Result<()>;
    /// Moves a window to one of the person's workspaces, 1 to 9, without
    /// giving it the keyboard or changing the workspace that shows.
    fn move_window(&self, address: &str, workspace: i32) -> Result<()>;
    /// Asks a window to close, as its own close button would.
    fn close_window(&self, address: &str) -> Result<()>;
    /// Sends a thread's window back to its thread's Agent's workspace.
    fn return_window(&self, address: &str) -> Result<()>;
    /// Says the person is launching an app. The token is for that app, whose
    /// window it brings to the person.
    fn launching(&self) -> Result<ActivationToken>;
    /// Reads the events the compositor sent while no request was waiting.
    fn pump(&self);
    /// Waits up to `timeout` for the compositor to send something.
    fn wait(&self, timeout: Duration);
    /// The channel to the compositor is gone for good, and only a new
    /// connection, from a shell started again, would talk to it.
    fn closed(&self) -> bool;
    /// Asks the compositor to lock the session, or to unlock it.
    fn lock(&self, locked: bool) -> Result<()>;
    fn start_screensaver(&self) -> Result<()>;
    /// Asks the compositor to give the Agent's surface the keyboard, or to
    /// give it back to the window that had it.
    fn agent_keyboard(&self, to_surface: bool) -> Result<()>;
    /// Lists connected displays and their modes, positions, and scales.
    fn outputs(&self) -> Result<serde_json::Value>;
    /// Applies a display's mode, position, or scale.
    fn configure_output(&self, request: serde_json::Value) -> Result<serde_json::Value>;
    /// Reads live input settings from the compositor.
    fn input_config(&self) -> Result<serde_json::Value>;
    /// Applies keyboard/pointer input settings live to the compositor.
    fn configure_input(&self, request: serde_json::Value) -> Result<()>;
    /// Reads live idle lock/suspend timeouts from the compositor.
    fn power_config(&self) -> Result<serde_json::Value>;
    /// Applies idle lock/suspend timeouts live to the compositor.
    fn configure_power(&self, request: serde_json::Value) -> Result<()>;
    /// Reads the active window opening placement rules.
    fn window_placement_config(&self) -> Result<serde_json::Value> {
        Err(anyhow::anyhow!("Window placement is unavailable"))
    }
    /// Applies a global opening placement rule.
    fn configure_window_default(&self, _request: serde_json::Value) -> Result<()> {
        Err(anyhow::anyhow!("Window placement is unavailable"))
    }
    /// Applies one app opening placement rule.
    fn configure_window_app(&self, _request: serde_json::Value) -> Result<()> {
        Err(anyhow::anyhow!("Window placement is unavailable"))
    }
    /// Clears one or all opening placement rules.
    fn clear_window_placement(&self, _request: serde_json::Value) -> Result<()> {
        Err(anyhow::anyhow!("Window placement is unavailable"))
    }
    /// Grants a human-verified Share (`once` or `allowance`) for a thread in Fulcrum.
    fn grant_share(
        &self,
        thread: &str,
        kind: ShareKind,
        target: Option<&str>,
        scope: ShareScope,
        token: Option<&str>,
    ) -> Result<()>;
    /// Atomically grants clipboard, visual, and/or use Shares for one thread from a single human press.
    fn grant_shares(&self, thread: &str, request: &SharesGrantRequest<'_>) -> Result<()>;
    /// Revokes one or all Shares/Allowances for a thread in Fulcrum (or only a
    /// single one-shot grant when `token` is provided).
    fn revoke_share(
        &self,
        thread: &str,
        kind: Option<ShareKind>,
        target: Option<&str>,
        token: Option<&str>,
    ) -> Result<()>;
    /// Rebinds a new-thread pending share key to the real thread ID in Fulcrum.
    fn bind_share(&self, from: &str, thread: &str) -> Result<()>;
    /// Lists all active thread Allowances and active window uses held by Fulcrum.
    fn list_shares(&self) -> Result<SharesSnapshot>;
    fn stop_agent(&self) -> Result<()>;
    fn resume_agent(&self) -> Result<()>;
    /// Asks Fulcrum to raise its own ask to turn YOLO mode on for
    /// `duration`, after the person's pick in the bar.
    fn ask_yolo_mode(&self, duration: YoloDuration) -> Result<()>;
    /// Turns YOLO mode off, with no ask.
    fn yolo_mode_off(&self) -> Result<()>;
    /// Asks Fulcrum to raise its own ask to give `thread` a root allowance.
    fn ask_root_allowance(&self, thread: &str) -> Result<()>;
    /// Ends `thread`'s root allowance, with no ask.
    fn end_root_allowance(&self, thread: &str) -> Result<()>;
    /// Tells Fulcrum `thread`'s title, for the asks that name the thread;
    /// an empty `title` says it has none.
    fn thread_title(&self, thread: &str, title: &str) -> Result<()>;
}

/// One event the compositor sent, passed on to the interface.
pub(super) fn deliver_compositor_event(events: Option<&Sender<Event>>, incoming: IncomingEvent) {
    if !incoming.is_snapshot() {
        log::info!("SHELL event=compositor-event name={}", incoming.tag);
    }
    if let (Some(tx), Some(event)) = (events, incoming.into_event()) {
        let _ = tx.send(event);
    }
}

#[derive(Debug, Deserialize)]
struct WireWindow {
    #[serde(default)]
    placement: PlacementTarget,
    id: String,
    app_id: String,
    title: String,
    workspace: i32,
    #[serde(default)]
    attention: bool,
    #[serde(default)]
    fullscreen: bool,
    #[serde(default)]
    minimized: bool,
    #[serde(default)]
    output: String,
    #[serde(default)]
    thread: Option<String>,
    agent: Option<bool>,
}

/// The desktop state carried by a `snapshot` reply or `snapshot` event.
#[derive(Debug, Deserialize)]
pub(super) struct SnapshotPayload {
    workspace: i32,
    active: Option<String>,
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    visiting: Option<String>,
    windows: Vec<WireWindow>,
}

impl SnapshotPayload {
    pub(super) fn into_snapshot(self) -> Snapshot {
        let clients: Vec<Client> = self
            .windows
            .into_iter()
            .map(|w| Client {
                address: w.id,
                placement: w.placement,
                class: w.app_id,
                title: w.title,
                workspace: Workspace { id: w.workspace },
                attention: w.attention,
                fullscreen: w.fullscreen,
                minimized: w.minimized,
                output: w.output,
                agent: w.agent.unwrap_or(w.thread.is_some()),
                thread: w.thread,
            })
            .collect();
        let active = clients
            .iter()
            .find(|c| Some(&c.address) == self.active.as_ref())
            .cloned()
            .unwrap_or_default();
        Snapshot {
            workspace: self.workspace,
            clients,
            active,
            connected: true,
            locked: self.locked,
            visiting: self.visiting,
        }
    }
}

#[cfg(test)]
pub(super) fn snapshot_from(message: serde_json::Value) -> Result<Snapshot> {
    Ok(serde_json::from_value::<SnapshotPayload>(message)?.into_snapshot())
}

/// The protocol version of the compositor's control channel that the shell
/// speaks. Each end states it in its first frame.
pub(super) const CONTROL_VERSION: u32 = crowbar_ipc::frames::VERSION_1;

/// One message as the compositor's control channel frames it: its length in
/// four bytes, the most significant first, and then the JSON
/// (`compositor/README.md`, "The control channel").
pub(super) fn frame<T: Serialize + ?Sized>(message: &T) -> Vec<u8> {
    crowbar_ipc::frames::encode_frame(message)
}

/// The frames the compositor sends, read whole: what has arrived of a frame
/// waits here for the rest, whichever of a request or the pump reads next.
pub(super) struct Frames {
    pub(super) stream: UnixStream,
    decoder: crowbar_ipc::frames::FrameDecoder,
    /// The compositor stated the version: its first frame, which is not
    /// handed on.
    versioned: bool,
}

impl Frames {
    /// The longest message read.
    const MAX: usize = crowbar_ipc::frames::DEFAULT_MAX_FRAME;

    pub(super) fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            decoder: crowbar_ipc::frames::FrameDecoder::new(Self::MAX),
            versioned: false,
        }
    }

    /// The next whole message that waits, if one does. An error for a frame
    /// longer than [`Self::MAX`], as soon as its length has come, and for a
    /// first frame that does not state the shell's version.
    fn take(&mut self) -> Result<Option<String>> {
        loop {
            let Some(payload) = self
                .decoder
                .next_frame()
                .map_err(|_| anyhow::anyhow!("A frame from the compositor is too long"))?
            else {
                return Ok(None);
            };
            if self.versioned {
                return Ok(Some(String::from_utf8_lossy(&payload).into_owned()));
            }
            if !crowbar_ipc::frames::states_version(&payload, CONTROL_VERSION) {
                bail!("The compositor does not speak version {CONTROL_VERSION} of the control channel")
            }
            self.versioned = true;
        }
    }

    /// The next message, as long as the stream's read timeout waits for it.
    pub(super) fn next(&mut self) -> Result<String> {
        loop {
            if let Some(message) = self.take()? {
                return Ok(message);
            }
            let mut chunk = [0u8; 4096];
            let read = self.stream.read(&mut chunk)?;
            if read == 0 {
                bail!("The compositor closed the control channel")
            }
            self.decoder.push(&chunk[..read]);
        }
    }

    /// The whole messages that wait now, without waiting for more, and why
    /// no more can be read after them, if the frames can no longer be told
    /// apart.
    pub(super) fn waiting(&mut self) -> (Vec<String>, Option<anyhow::Error>) {
        if self.stream.set_nonblocking(true).is_ok() {
            let mut chunk = [0u8; 4096];
            while self.decoder.pending_len() <= Self::MAX {
                match self.stream.read(&mut chunk) {
                    Ok(read) if read > 0 => self.decoder.push(&chunk[..read]),
                    _ => break,
                }
            }
            let _ = self.stream.set_nonblocking(false);
        }
        let mut messages = Vec::new();
        loop {
            match self.take() {
                Ok(Some(message)) => messages.push(message),
                Ok(None) => return (messages, None),
                Err(error) => return (messages, Some(error)),
            }
        }
    }
}

#[cfg(test)]
mod share_kind_tests {
    use super::*;
    use crowbar_protocol::lever::SHARE_KIND_SELECTION;

    const EVERY_KIND: [(ShareKind, &str, &str); 5] = [
        (ShareKind::Clipboard, SHARE_KIND_CLIPBOARD, "clipboard"),
        (ShareKind::Window, SHARE_KIND_WINDOW, "window"),
        (ShareKind::Display, SHARE_KIND_DISPLAY, "display"),
        (ShareKind::UseWindow, SHARE_KIND_USE_WINDOW, "use_window"),
        (ShareKind::UseDisplay, SHARE_KIND_USE_DISPLAY, "use_display"),
    ];

    #[test]
    fn every_share_kind_writes_the_word_of_its_constant_and_reads_back() {
        for (kind, constant, word) in EVERY_KIND {
            assert_eq!(constant, word);
            assert_eq!(kind.as_str(), constant);
            assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!(word));
            assert_eq!(ShareKind::from_word(constant), Some(kind));
            assert_eq!(ShareKind::from_word(kind.as_str()), Some(kind));
        }
    }

    #[test]
    fn a_word_that_names_no_share_kind_of_the_control_channel_reads_as_none() {
        for word in [
            "",
            "terminal",
            "Window",
            "WINDOW",
            " window",
            "window ",
            "use",
            "use_clipboard",
            "use-window",
            SHARE_KIND_SELECTION,
        ] {
            assert_eq!(ShareKind::from_word(word), None, "{word:?}");
        }
    }
}
