// SPDX-License-Identifier: MIT
use anyhow::{Result, bail};
pub(crate) use crowbar_protocol::lever::AGENT_WORKSPACE;
use crowbar_protocol::lever::{
    SHARE_KIND_CLIPBOARD, SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW,
};
use crowbar_protocol::settings_bridge;
use serde::{Deserialize, Serialize};
use std::{io::Read, os::unix::net::UnixStream, time::Duration};

use crate::channel::Sender;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Workspace {
    pub(crate) id: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Client {
    pub(crate) address: String,
    pub(crate) class: String,
    pub(crate) title: String,
    pub(crate) workspace: Workspace,
    /// It opened without the keyboard and has not had it since: the bar
    /// shows it wants attention. Only the CrowbarOS compositor says so.
    pub(crate) attention: bool,
    /// Whether the window is fullscreen (covering the bar).
    pub(crate) fullscreen: bool,
    /// The display this window is on, as Fulcrum names it.
    pub(crate) output: String,
    /// The thread whose program opened this window, which makes it that
    /// thread's: it opens in the thread's Agent's workspace (`workspace` 0)
    /// and stays the thread's wherever the person moves it. `None` for the
    /// person's own window.
    pub(crate) thread: Option<String>,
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

/// The summon gesture, Super+Space, as the compositor tells of it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct Summon {
    /// The display the pointer was on.
    pub(crate) output: String,
    /// That display's width on the desktop, in logical pixels.
    pub(crate) width: f32,
    /// The keyboard is in the Agent's surface.
    pub(crate) keyboard: bool,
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
    pub(crate) windows: Vec<[i32; 4]>,
}

/// A reply of Fulcrum's, read for whether it refuses the request. `message`
/// is why, as Fulcrum wrote it.
#[derive(Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub(super) enum Verdict {
    Error {
        #[serde(default)]
        message: serde_json::Value,
    },
    #[serde(other)]
    Taken,
}

/// The clipboard history as its reply carries it, newest first.
#[derive(Deserialize)]
pub(super) struct ClipboardHistory {
    pub(super) items: Vec<String>,
}

/// A request to the compositor for an Agent's workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Show { thread: String },
    Move { window: String, workspace: i32 },
    Return { window: String },
    FocusWorkspace(i32),
}

impl Request {
    pub(crate) fn send(&self, adapter: &dyn Adapter) -> anyhow::Result<()> {
        match self {
            Request::Show { thread } => adapter.show_agent_workspace(thread),
            Request::Move { window, workspace } => adapter.move_window(window, *workspace),
            Request::Return { window } => adapter.return_window(window),
            Request::FocusWorkspace(id) => adapter.focus_workspace(*id),
        }
    }
}

/// What the compositor tells the shell without being asked.
#[derive(Clone, Debug)]
pub(crate) enum Event {
    Toggle,
    Screenshot,
    Picker(Kind),
    ClipboardChanged,
    Summon(Summon),
    StopAgent,
    PutAgentAway,
    MediaKey(MediaKey),
    Lock(bool),
    Snapshot(Snapshot),
    Displays(Vec<String>),
    SharesChanged(SharesSnapshot),
    AsksWaiting(Vec<String>),
    RootState(RootState),
    ShareTake(ShareTake),
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// What a Share gives a thread: the clipboard, the sight of a window or a
/// display, or the use of one. Each is written on the control channel as
/// [`ShareKind::as_str`] gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShareKind {
    Clipboard,
    Window,
    Display,
    UseWindow,
    UseDisplay,
}

impl ShareKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ShareKind::Clipboard => SHARE_KIND_CLIPBOARD,
            ShareKind::Window => SHARE_KIND_WINDOW,
            ShareKind::Display => SHARE_KIND_DISPLAY,
            ShareKind::UseWindow => SHARE_KIND_USE_WINDOW,
            ShareKind::UseDisplay => SHARE_KIND_USE_DISPLAY,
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
/// (`shares_changed` / `list_shares` `active_streams`, ADR 0047).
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
/// them in its memory (`root`, ADR 0054).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RootState {
    pub(crate) yolo: bool,
    #[serde(default)]
    pub(crate) allowances: Vec<String>,
}

pub(super) fn parse_shares_message(message: &serde_json::Value) -> Result<SharesSnapshot, serde_json::Error> {
    let mut shares: Vec<ShareAllowance> = serde_json::from_value(message["allowances"].clone())?;
    for s in &mut shares {
        s.turn_only = false;
    }
    if let Some(turn_uses_val) = message.get("turn_uses")
        && !turn_uses_val.is_null()
    {
        let mut turn_uses: Vec<ShareAllowance> = serde_json::from_value(turn_uses_val.clone())?;
        for u in &mut turn_uses {
            u.turn_only = true;
        }
        shares.extend(turn_uses);
    }
    let active_uses: Vec<ActiveWindowUse> = match message.get("active_uses") {
        Some(val) if !val.is_null() => serde_json::from_value(val.clone())?,
        _ => Vec::new(),
    };
    let active_streams: Vec<ActiveCaptureStream> = match message.get("active_streams") {
        Some(val) if !val.is_null() => serde_json::from_value(val.clone())?,
        _ => Vec::new(),
    };
    let stopped = message
        .get("stopped")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    Ok(SharesSnapshot {
        allowances: shares,
        active_uses,
        active_streams,
        stopped,
    })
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) use_kind: Option<ShareKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) use_target: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) use_scope: Option<ShareScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) use_token: Option<&'a str>,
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
    MoveWindow {
        id: &'a str,
        workspace: i32,
    },
    CloseWindow {
        id: &'a str,
    },
    ShowAgentWorkspace {
        thread: &'a str,
    },
    ReturnWindow {
        id: &'a str,
    },
    Launching,
    SetTheme {
        focused: String,
        unfocused: String,
        background: String,
    },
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
    AskYoloMode,
    YoloModeOff,
    AskRootAllowance {
        thread: &'a str,
    },
    EndRootAllowance {
        thread: &'a str,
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

/// What the shell asks of the compositor it runs under: the windows and
/// workspaces, focus, lock, clipboard history, outputs, and settings.
pub(crate) trait Adapter: Send + Sync {
    fn prepare_screenshot(&self) -> Result<Target>;
    fn clipboard_start(&self) -> Result<()>;
    fn clipboard_history(&self, clear: bool) -> Result<Vec<String>>;
    fn set_theme(&self, colors: &crowbar_theme::ThemeColors) -> Result<()>;
    fn snapshot(&self) -> Result<Snapshot>;
    fn focus_workspace(&self, id: i32) -> Result<()>;
    fn focus_window(&self, address: &str) -> Result<()>;
    /// Shows a thread's Agent's workspace in place of the person's, on the
    /// display the pointer is on.
    fn show_agent_workspace(&self, thread: &str) -> Result<()>;
    /// Moves a window to one of the person's workspaces, 1 to 9, without
    /// giving it the keyboard or changing the workspace that shows.
    fn move_window(&self, address: &str, workspace: i32) -> Result<()>;
    /// Asks a window to close, as its own close button would.
    fn close_window(&self, address: &str) -> Result<()>;
    /// Sends a thread's window back to its thread's Agent's workspace.
    fn return_window(&self, address: &str) -> Result<()>;
    /// Says the person is launching an app, whose first window then takes
    /// the keyboard.
    fn launching(&self) -> Result<()>;
    /// Reads the events the compositor sent while no request was waiting.
    fn pump(&self);
    /// Waits up to `timeout` for the compositor to send something.
    fn wait(&self, timeout: Duration);
    /// The channel to the compositor is gone for good, and only a new
    /// connection, from a shell started again, would talk to it.
    fn closed(&self) -> bool;
    /// Asks the compositor to lock the session, or to unlock it.
    fn lock(&self, locked: bool) -> Result<()>;
    /// Asks the compositor to give the Agent's surface the keyboard, or to
    /// give it back to the window that had it.
    fn agent_keyboard(&self, to_surface: bool) -> Result<()>;
    /// Lists connected displays and their modes, positions, and scales.
    fn outputs(&self) -> Result<serde_json::Value>;
    /// Applies a display's mode, position, or scale.
    fn configure_output(&self, request: serde_json::Value) -> Result<()>;
    /// Reads live input settings from the compositor.
    fn input_config(&self) -> Result<serde_json::Value>;
    /// Applies keyboard/pointer input settings live to the compositor.
    fn configure_input(&self, request: serde_json::Value) -> Result<()>;
    /// Reads live idle lock/suspend timeouts from the compositor.
    fn power_config(&self) -> Result<serde_json::Value>;
    /// Applies idle lock/suspend timeouts live to the compositor.
    fn configure_power(&self, request: serde_json::Value) -> Result<()>;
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
    /// Asks Fulcrum to raise its own ask to turn YOLO mode on, after the
    /// person's press on the Agent's surface.
    fn ask_yolo_mode(&self) -> Result<()>;
    /// Turns YOLO mode off, with no ask.
    fn yolo_mode_off(&self) -> Result<()>;
    /// Asks Fulcrum to raise its own ask to give `thread` a root allowance.
    fn ask_root_allowance(&self, thread: &str) -> Result<()>;
    /// Ends `thread`'s root allowance, with no ask.
    fn end_root_allowance(&self, thread: &str) -> Result<()>;
}

/// One event the compositor sent, passed on to the interface.
pub(super) fn deliver_compositor_event(events: Option<&Sender<Event>>, message: &serde_json::Value) {
    let event = &message["event"];
    if event.as_str() != Some("snapshot") {
        log::info!("SHELL event=compositor-event name={event}");
    }
    if let (Some(tx), Some(event)) = (events, shell_event(message)) {
        let _ = tx.send(event);
    }
}

/// What an event of the compositor's is to the shell: `launcher` opens or
/// closes the launcher, as Super tapped alone asks (ADR 0032); `summon` is
/// the summon gesture, for the Agent's surface (ADR 0035); and `snapshot`
/// says what the windows and workspaces are now, so the bar shows a change
/// at once. None for an event the shell does not know, or cannot read.
pub(crate) fn shell_event(message: &serde_json::Value) -> Option<Event> {
    let unread = |what: &str, error: &dyn std::fmt::Display| {
        log::warn!("Compositor: a {what} event: {error}");
        None
    };
    match message["event"].as_str()? {
        "screenshot" => Some(Event::Screenshot),
        "clipboard_changed" => Some(Event::ClipboardChanged),
        "clipboard" => Some(Event::Picker(Kind::History)),
        "characters" => Some(Event::Picker(Kind::Characters)),
        "launcher" => Some(Event::Toggle),
        "locked" => Some(Event::Lock(true)),
        "unlocked" => Some(Event::Lock(false)),
        "volume_up" => Some(Event::MediaKey(MediaKey::VolumeUp)),
        "volume_down" => Some(Event::MediaKey(MediaKey::VolumeDown)),
        "volume_mute" => Some(Event::MediaKey(MediaKey::VolumeMute)),
        "mic_mute" => Some(Event::MediaKey(MediaKey::MicMute)),
        "brightness_up" => Some(Event::MediaKey(MediaKey::BrightnessUp)),
        "brightness_down" => Some(Event::MediaKey(MediaKey::BrightnessDown)),
        "summon" => match serde_json::from_value(message.clone()) {
            Ok(summon) => Some(Event::Summon(summon)),
            Err(e) => unread("summon", &e),
        },
        "stop_agent" => Some(Event::StopAgent),
        "put_agent_away" => Some(Event::PutAgentAway),
        "snapshot" => match snapshot_from(message.clone()) {
            Ok(snapshot) => Some(Event::Snapshot(snapshot)),
            Err(e) => unread("snapshot", &e),
        },
        "shares_changed" => match parse_shares_message(message) {
            Ok(allowances) => Some(Event::SharesChanged(allowances)),
            Err(e) => unread("shares_changed", &e),
        },
        "root" => match serde_json::from_value::<RootState>(message.clone()) {
            Ok(root) => Some(Event::RootState(root)),
            Err(e) => unread("root", &e),
        },
        "asks" => match serde_json::from_value::<Vec<String>>(message["threads"].clone()) {
            Ok(threads) => Some(Event::AsksWaiting(threads)),
            Err(e) => unread("asks", &e),
        },
        "share_take" => match serde_json::from_value::<ShareTake>(message.clone()) {
            Ok(take) => Some(Event::ShareTake(take)),
            Err(e) => unread("share_take", &e),
        },
        "outputs" => match serde_json::from_value::<Vec<String>>(message["outputs"].clone()) {
            Ok(outputs) => Some(Event::Displays(outputs)),
            Err(e) => unread("outputs", &e),
        },
        _ => None,
    }
}

/// A snapshot, from the compositor's snapshot reply or event.
pub(super) fn snapshot_from(message: serde_json::Value) -> Result<Snapshot> {
    #[derive(Deserialize)]
    struct Window {
        id: String,
        app_id: String,
        title: String,
        workspace: i32,
        #[serde(default)]
        attention: bool,
        #[serde(default)]
        fullscreen: bool,
        #[serde(default)]
        output: String,
        #[serde(default)]
        thread: Option<String>,
    }
    #[derive(Deserialize)]
    struct Reply {
        workspace: i32,
        active: Option<String>,
        #[serde(default)]
        locked: bool,
        #[serde(default)]
        visiting: Option<String>,
        windows: Vec<Window>,
    }
    let reply: Reply = serde_json::from_value(message)?;
    let clients: Vec<Client> = reply
        .windows
        .into_iter()
        .map(|w| Client {
            address: w.id,
            class: w.app_id,
            title: w.title,
            workspace: Workspace { id: w.workspace },
            attention: w.attention,
            fullscreen: w.fullscreen,
            output: w.output,
            thread: w.thread,
        })
        .collect();
    let active = clients
        .iter()
        .find(|c| Some(&c.address) == reply.active.as_ref())
        .cloned()
        .unwrap_or_default();
    Ok(Snapshot {
        workspace: reply.workspace,
        clients,
        active,
        connected: true,
        locked: reply.locked,
        visiting: reply.visiting,
    })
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
