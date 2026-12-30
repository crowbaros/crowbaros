// SPDX-License-Identifier: MIT
//! The shell-wide event bus: wakes GPUI only when an event arrives.

#[derive(Clone, Debug)]
pub(crate) enum Event {
    Toggle,
    /// The person pressed Super+Enter for their default terminal.
    Terminal,
    /// The person pressed Super+Shift+Enter for a new browser window.
    Browser,
    ThemeSwitcher,
    YoloSwitch(bool),
    DevicesChanged,
    BackgroundSwitcher,
    AppearanceSettings,
    ResetAppearance,
    Screenshot,
    EditLastScreenshot,
    /// The person asked to record the screen, to cancel the countdown or to stop.
    RecordScreen,
    RecordingMenu,
    /// Where the window that is recorded is.
    WindowBounds(crate::compositor::WindowBounds),
    /// The recorder service says what it is doing or answers a request.
    Recorder(crate::recorder::Event),
    Picker(crate::compositor::Kind),
    ClipboardChanged,
    /// The person made the summon gesture.
    Summon(crate::compositor::Summon),
    /// The person pressed `Super+Q` to quote from the focused window or clipboard.
    Quote(crate::compositor::QuoteGesture),
    /// An external app, extension, or `crowbar quote` submitted a quote over the quote intake socket.
    QuoteIntake(crate::quote_intake::QuoteIntake),
    AgentIntake(crate::quote_intake::AgentIntake),
    /// The person pressed the global stop key binding (`Super+Escape`) in Fulcrum.
    StopAgent,
    /// A window is opening where the drawer would cover it, and Fulcrum
    /// asks for the drawer to be put away.
    PutAgentAway,
    /// A hardware volume, mute, or brightness key was pressed.
    MediaKey(crate::compositor::MediaKey),
    /// A transient OSD update triggered by a hardware key or Quick Settings.
    Osd {
        kind: crate::quick_status::OsdKind,
        percent: u32,
        muted: bool,
    },
    /// The compositor locked the session, or unlocked it.
    Lock(bool),
    Quit,
    Snapshot(crate::compositor::Snapshot),
    WorkspacePreviewEnded(crate::compositor::PreviewEnd),
    WorkspacePreviewVisibility(u64, bool),
    /// Connected display names reported by the compositor.
    Displays(Vec<String>),
    /// Interactive display scale change reported by the compositor.
    DisplayScale(crate::compositor::DisplayScale),
    Launch(Result<Option<crate::launcher_client::usage::Choice>, String>),
    LauncherUsage(crowbar_protocol::launcher::LauncherUsage),
    ProjectActionFinished(
        u64,
        Result<crowbar_protocol::lever::ProjectScriptRun, crate::agent::types::RunFailure>,
    ),
    ProjectActionStopFailed(u64, String),
    CheckProjectActions,
    FontsChanged,
    AppearanceSaved,
    UpdatesReady(u32),
    /// The launcher's entries and icons, read again.
    Apps(crate::catalog::Catalog),
    /// Launching the Agent's sign-in desktop entry through Base's launcher service.
    AgentLaunch(Result<(), String>),
    /// Launching Lever Settings through Base's launcher service.
    SettingsLaunch(Result<(), String>),
    /// Starting the person's default terminal through Base's launcher service.
    TerminalLaunch(Result<(), String>),
    BrowserLaunch(Result<(), String>),
    FolderLaunch(u64, Result<(), String>),
    /// The unlock helper's answer to the person's password: `Ok` once the
    /// compositor unlocked, or why not.
    Unlock(crate::unlock::Answer),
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
    SendNotSent {
        thread: Option<String>,
        draft_key: Option<String>,
        message: String,
    },
    /// A Fulcrum share grant failed while answering a Share card or sending a message.
    ShareGrantFailed {
        thread: Option<String>,
        request: Option<String>,
        kind: Option<crate::compositor::ShareKind>,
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
pub(crate) type Sender = crate::channel::Sender<Event>;

/// Where the interface takes the shell's events.
pub(crate) type Receiver = crate::channel::Receiver<Event>;

/// A new channel for the shell's events.
pub(crate) fn channel() -> (Sender, Receiver) {
    crate::channel::channel()
}

impl From<crate::compositor::Event> for Event {
    fn from(event: crate::compositor::Event) -> Self {
        use crate::compositor::Event as Told;
        match event {
            Told::Toggle => Event::Toggle,
            Told::Terminal => Event::Terminal,
            Told::Browser => Event::Browser,
            Told::ThemeSwitcher => Event::ThemeSwitcher,
            Told::BackgroundSwitcher => Event::BackgroundSwitcher,
            Told::AppearanceSettings => Event::AppearanceSettings,
            Told::ResetAppearance => Event::ResetAppearance,
            Told::Screenshot => Event::Screenshot,
            Told::EditLastScreenshot => Event::EditLastScreenshot,
            Told::RecordScreen => Event::RecordScreen,
            Told::RecordingMenu => Event::RecordingMenu,
            Told::Picker(kind) => Event::Picker(kind),
            Told::ClipboardChanged => Event::ClipboardChanged,
            Told::Summon(summon) => Event::Summon(summon),
            Told::Quote(quote) => Event::Quote(quote),
            Told::StopAgent => Event::StopAgent,
            Told::PutAgentAway => Event::PutAgentAway,
            Told::MediaKey(key) => Event::MediaKey(key),
            Told::Lock(locked) => Event::Lock(locked),
            Told::Snapshot(snapshot) => Event::Snapshot(snapshot),
            Told::WorkspacePreviewEnded(end) => Event::WorkspacePreviewEnded(end),
            Told::WorkspacePreviewVisibility(preview, visible) => Event::WorkspacePreviewVisibility(preview, visible),
            Told::Displays(displays) => Event::Displays(displays),
            Told::DisplayScale(scale) => Event::DisplayScale(scale),
            Told::SharesChanged(shares) => Event::SharesChanged(shares),
            Told::AsksWaiting(threads) => Event::AsksWaiting(threads),
            Told::RootState(root) => Event::RootState(root),
            Told::ShareTake(take) => Event::ShareTake(take),
            Told::WindowBounds(bounds) => Event::WindowBounds(bounds),
        }
    }
}

impl From<crowbar_protocol::launcher::LauncherUsage> for Event {
    fn from(usage: crowbar_protocol::launcher::LauncherUsage) -> Self {
        Self::LauncherUsage(usage)
    }
}

impl From<crate::launcher_client::Event> for Event {
    fn from(event: crate::launcher_client::Event) -> Self {
        use crate::launcher_client::Event as Launched;
        match event {
            Launched::Launch(result) => Event::Launch(result),
            Launched::AgentLaunch(result) => Event::AgentLaunch(result),
            Launched::SettingsLaunch(result) => Event::SettingsLaunch(result),
            Launched::TerminalLaunch(result) => Event::TerminalLaunch(result),
            Launched::BrowserLaunch(result) => Event::BrowserLaunch(result),
            Launched::FolderLaunch(request, result) => Event::FolderLaunch(request, result),
        }
    }
}

impl From<crate::notifications::Event> for Event {
    fn from(event: crate::notifications::Event) -> Self {
        use crate::notifications::Event as Told;
        match event {
            Told::Notification(number, message) => Event::Notification(number, message),
            Told::NotificationsEnded => Event::NotificationsEnded,
        }
    }
}

impl From<crate::recorder::Event> for Event {
    fn from(event: crate::recorder::Event) -> Self {
        Event::Recorder(event)
    }
}

impl From<crate::unlock::Answer> for Event {
    fn from(answer: crate::unlock::Answer) -> Self {
        Event::Unlock(answer)
    }
}

impl From<crate::catalog::Catalog> for Event {
    fn from(catalog: crate::catalog::Catalog) -> Self {
        Event::Apps(catalog)
    }
}

impl From<crate::launcher_client::updates::Ready> for Event {
    fn from(updates: crate::launcher_client::updates::Ready) -> Self {
        Event::UpdatesReady(updates.0)
    }
}

impl From<crate::quote_intake::Intake> for Event {
    fn from(intake: crate::quote_intake::Intake) -> Self {
        match intake {
            crate::quote_intake::Intake::Quote(quote) => Event::QuoteIntake(*quote),
            crate::quote_intake::Intake::Agent(request) => Event::AgentIntake(request),
        }
    }
}

impl From<crate::agent::AgentEvent> for Event {
    fn from(event: crate::agent::AgentEvent) -> Self {
        Event::Agent(Box::new(event))
    }
}
