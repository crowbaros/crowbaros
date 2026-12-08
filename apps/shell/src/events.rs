// SPDX-License-Identifier: MIT
//! The shell-wide event bus: wakes GPUI only when an event arrives.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MediaKey {
    VolumeUp,
    VolumeDown,
    VolumeMute,
    MicMute,
    BrightnessUp,
    BrightnessDown,
}

#[derive(Clone, Debug)]
pub(crate) enum Event {
    Wallpaper(Option<crate::appearance::CustomWallpaper>),
    Themes(crate::appearance::ThemeCatalog),
    Toggle,
    Screenshot,
    Picker(crate::clipboard_picker::Kind),
    ClipboardChanged,
    /// The person made the summon gesture.
    Summon(crate::compositor::Summon),
    /// The person pressed the global stop key binding (`Super+Escape`) in Fulcrum.
    StopAgent,
    /// A window is opening where the drawer would cover it, and Fulcrum
    /// asks for the drawer to be put away.
    PutAgentAway,
    /// A hardware volume, mute, or brightness key was pressed.
    MediaKey(MediaKey),
    /// Updated Quick Settings hardware status from the launcher service.
    QuickStatus(crate::quick_settings::QuickStatus),
    /// A transient OSD update triggered by a hardware key or Quick Settings.
    Osd {
        kind: crate::quick_settings::OsdKind,
        percent: u32,
        muted: bool,
    },
    /// The compositor locked the session, or unlocked it.
    Lock(bool),
    Quit,
    Snapshot(crate::compositor::Snapshot),
    /// Connected display names reported by the compositor.
    Displays(Vec<String>),
    Launch(Result<(), String>),
    /// The launcher's entries and icons, read again.
    Apps(crate::catalog::Catalog),
    /// Launching the Agent's sign-in desktop entry through Base's launcher service.
    AgentLaunch(Result<(), String>),
    /// Launching Lever Settings through Base's launcher service.
    SettingsLaunch(Result<(), String>),
    /// The unlock helper's answer to the person's password: `Ok` once the
    /// compositor unlocked, or why not.
    Unlock(Result<(), String>),
    /// An event from Lever on the surface socket.
    Agent(Box<crate::agent::AgentEvent>),
    /// Fulcrum's active thread allowances or active window uses changed.
    SharesChanged(crate::compositor::SharesSnapshot),
    /// The threads whose asks to act as root wait over the Agent's surface,
    /// from Fulcrum's `asks` event.
    AsksWaiting(Vec<String>),
    /// YOLO mode and the threads' root allowances, from Fulcrum's `root`
    /// event.
    RootState(crate::compositor::RootState),
    /// Fulcrum raised no ask for YOLO mode or a root allowance.
    RootAskFailed(String),
    /// Fulcrum served a clipboard or primary selection read for a thread.
    ShareTake(crate::compositor::ShareTake),
    /// The brief take highlight on the bar mark finished.
    ShareTakeHighlightEnded(u64),
    /// A send never reached Lever: a Stop came first, or Fulcrum would not
    /// give the Agent's hands back.
    SendNotSent(String),
    /// A Fulcrum share grant failed while answering a Share card or sending a message.
    ShareGrantFailed {
        thread: Option<String>,
        request: Option<String>,
        kind: Option<String>,
        target: Option<String>,
        message: String,
    },
    /// A message from the person's notification service, and which
    /// connection of it sent it.
    Notification(u64, crowbar_protocol::notifications::ToShell),
    /// The notification service went, or another took its place.
    NotificationsEnded,
}

/// The shell's events, from any thread to the interface. Sending one wakes
/// the interface at once: it does not look for them on a timer.
#[derive(Clone)]
pub(crate) struct Sender(futures::channel::mpsc::UnboundedSender<Event>);

/// Where the interface takes the shell's events.
pub(crate) type Receiver = futures::channel::mpsc::UnboundedReceiver<Event>;

impl Sender {
    /// Sends an event. An error once the interface has gone.
    pub(crate) fn send(&self, event: Event) -> Result<(), Box<Event>> {
        self.0
            .unbounded_send(event)
            .map_err(|error| Box::new(error.into_inner()))
    }
}

/// A new channel for the shell's events.
pub(crate) fn channel() -> (Sender, Receiver) {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    (Sender(tx), rx)
}
