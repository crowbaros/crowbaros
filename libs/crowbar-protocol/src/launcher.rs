// SPDX-License-Identifier: MIT
//! The wire contract of Base's launcher service, `crowbar-launcher`: where
//! its two sockets are, the request each one reads, the reply it writes to
//! each, and the limits both ends hold to.
//!
//! A client starts with one JSON line. [`Request::WatchAppearance`] also
//! accepts [`TrialLock`] lines from the shell. That subscription and
//! [`PersonRequest::WatchThemeTrial`] return streams. Other requests return
//! one line ([`crowbar_ipc::line`]). The shell's socket reads a
//! [`Request`] from the shell's user ID alone. The person's socket reads a
//! [`PersonRequest`] from the person's user ID alone. The launcher service
//! deserializes these types and its clients serialize them, so an op or a
//! field has one definition.
//!
//! A reply is a [`Reply`]: a JSON object with `"ok": true` and what the
//! request asked for, or `"ok": false` and an `error`. The launcher service
//! serializes the reply types here and the shell deserializes them, so a
//! reply's field has one definition too. Each [`Request`] names the type of
//! its reply.
//!
//! A reply type reads as leniently as the shell always has. A field the
//! shell took as absent when it was missing or of another type is read so
//! here, and no reply type refuses a field it does not name. Where a field's
//! presence on the wire carries meaning, its type keeps left out, null, and
//! a value apart.

mod activation;
mod browse;
mod trial;
mod usage;
pub use activation::ActivationToken;
pub use browse::{ThemeGuide, ThemeHint, ThemePicture};
pub use trial::{
    EditPreview, EditReady, TrialApplied, TrialCanceled, TrialCommand, TrialInfo, TrialLock, TrialPalette, TrialReview,
    TrialStatus,
};
pub use usage::{LauncherUsage, UsageEntry, usage_token};

pub const VIEWER_DESKTOP: &str = "/usr/share/applications/com.crowbaros.Viewer.desktop";
pub const FILES_DESKTOP: &str = "/usr/share/applications/com.crowbaros.Files.desktop";
pub const FILES_REVEAL_ENV: &str = "CROWBAR_FILES_REVEAL";
pub const SOFTWARE_DESKTOP: &str = "/usr/share/applications/com.crowbaros.Software.desktop";
pub const STUDIO_SETTINGS_DESKTOP: &str = "/usr/share/applications/com.crowbaros.StudioSettings.desktop";
pub const LEVER_SETTINGS_DESKTOP: &str = "/usr/share/applications/com.crowbaros.LeverSettings.desktop";
pub const THEME_STUDIO_DESKTOP: &str = "/usr/share/applications/com.crowbaros.ThemeStudio.desktop";

pub use crate::time_format::TimeFormat;
use crowbar_ipc::root_helper::PowerAct;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The shell's socket, in a directory root owns.
pub const SHELL_SOCKET: &str = "/run/crowbar-launch/socket";

/// The environment variable that names the launcher socket a client uses.
///
/// The shell is started with it set to [`SHELL_SOCKET`], and without it has
/// no launcher service. For the person's programs it overrides the person's
/// socket ([`socket_for_caller`]).
pub const SOCKET_ENV: &str = "CROWBAR_LAUNCH_SOCKET";

const PERSON_SOCKET_IN_RUNTIME_DIR: &str = "crowbar-launcher/socket";

/// The person's socket, in the private runtime directory of the account
/// with this user ID.
pub fn person_socket(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}")).join(PERSON_SOCKET_IN_RUNTIME_DIR)
}

/// The launcher socket one of the person's programs uses: `explicit`, the
/// value of [`SOCKET_ENV`], when it is set and not empty; otherwise the
/// person's socket in `runtime_dir`, the value of `XDG_RUNTIME_DIR`, when
/// that is set and not empty; otherwise [`person_socket`] for `euid`.
pub fn socket_for_caller(explicit: Option<OsString>, runtime_dir: Option<OsString>, euid: u32) -> PathBuf {
    if let Some(explicit) = explicit.filter(|value| !value.is_empty()) {
        return PathBuf::from(explicit);
    }
    match runtime_dir.filter(|value| !value.is_empty()) {
        Some(runtime_dir) => PathBuf::from(runtime_dir).join(PERSON_SOCKET_IN_RUNTIME_DIR),
        None => person_socket(euid),
    }
}

/// Resolve the socket for appearance commands and native palette subscriptions.
pub fn trial_socket(uses_account_config: impl FnOnce() -> bool) -> Option<PathBuf> {
    trial_socket_in(
        std::env::var_os(SOCKET_ENV),
        std::env::var_os("XDG_RUNTIME_DIR"),
        crowbar_ipc::current_euid(),
        uses_account_config,
    )
}

fn trial_socket_in(
    explicit: Option<OsString>,
    runtime_dir: Option<OsString>,
    euid: u32,
    uses_account_config: impl FnOnce() -> bool,
) -> Option<PathBuf> {
    match explicit {
        Some(value) => (!value.is_empty()).then(|| PathBuf::from(value)),
        None => uses_account_config().then(|| socket_for_caller(None, runtime_dir, euid)),
    }
}

/// The longest request line the shell's socket reads, newline included.
pub const MAX_SHELL_REQUEST_BYTES: usize = crowbar_ipc::line::MAX_REQUEST;

/// The longest request line the person's socket reads, newline included.
pub const MAX_PERSON_REQUEST_BYTES: usize = crowbar_ipc::line::MAX_LAUNCH_REQUEST_BYTES;

/// The longest reply a client reads, newline included, to a request whose
/// reply has no bound of its own.
pub const MAX_REPLY_BYTES: usize = 65_537;

/// The longest reply to [`Request::Appearance`], newline included.
pub const MAX_APPEARANCE_REPLY_BYTES: usize = 512 * 1024;

/// The longest line of [`Request::WatchAppearance`], newline included.
pub const MAX_APPEARANCE_EVENT_BYTES: usize = 192;

/// The largest palette notification a native app accepts, including the newline.
pub const MAX_TRIAL_PALETTE_BYTES: usize = 8192;

/// A terminal or Agent thread can keep a preview for this long.
pub const ONE_SHOT_TRIAL: Duration = Duration::from_secs(30);

/// A connected editor's preview ends by this deadline even if the editor hangs.
pub const CONNECTED_TRIAL: Duration = Duration::from_secs(120);

/// The longest reply to [`Request::LauncherEntries`], newline included. The
/// launcher service writes no more and the shell reads no more.
pub const MAX_ENTRIES_REPLY_BYTES: usize = 4 << 20;

/// The longest line of [`Request::WatchLauncherEntries`], newline included.
pub const MAX_ENTRIES_CHANGED_BYTES: usize = 128;

/// The longest reply to [`Request::InspectAttachment`], newline included,
/// carrying a base64-encoded image up to 32 MiB plus JSON framing.
pub const MAX_ATTACHMENT_INSPECT_REPLY_BYTES: usize = 48 << 20;

/// Each icon in the reply to [`Request::LauncherEntries`] is a square this
/// many pixels on a side, as straight RGBA.
pub const ICON_EDGE: u32 = 48;

/// Base's desktop entry that opens a harness's sign-in in a terminal. The
/// shell and Lever Settings hand it to the launcher service to start, as any
/// app's.
pub const AGENT_SIGN_IN_DESKTOP: &str = "/usr/share/applications/com.crowbaros.AgentSignIn.desktop";

/// The most file or link arguments one launch request passes.
pub const MAX_LAUNCH_ARGS: usize = 64;

/// The longest file or link argument of a launch request, in bytes.
pub const MAX_LAUNCH_ARG_BYTES: usize = 4096;

/// Returns the host a person will open, without credentials or a port.
pub fn web_url_host(url: &str) -> Option<&str> {
    (url.len() <= MAX_LAUNCH_ARG_BYTES).then(|| crate::lever::web_host(url))?
}

const THEME_LINK: &str = "crowbar-theme-studio://";

/// The link that opens Theme Studio with the theme of this ID. A picture opens with its own path.
pub fn theme_link(id: &str) -> String {
    format!("{THEME_LINK}{id}")
}

/// The theme ID in a [`theme_link`], or none if the text is anything else.
pub fn linked_theme(link: &str) -> Option<&str> {
    let id = link.strip_prefix(THEME_LINK)?;
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(plain) && !id.starts_with('-') && !id.ends_with('-'))
        .then_some(id)
}

/// Whether the text claims to be a [`theme_link`].
pub fn is_theme_link(text: &str) -> bool {
    text.starts_with(THEME_LINK)
}

/// How long the launcher service lets an app take to start before it
/// refuses the launch. A client waits longer than this for the reply.
pub const LAUNCH_TIMEOUT: Duration = Duration::from_secs(8);

/// The most apps [`Request::SaveDockPins`] saves.
pub const MAX_DOCK_PINS: usize = 32;

/// The longest launcher entry ID a dock pin may name, in bytes: a file name's.
pub const MAX_DOCK_PIN_ID_BYTES: usize = 255;

/// Whether `id` is a launcher entry's ID as [`Request::SaveDockPins`] takes
/// one: a `.desktop` file name that does not start with a `.`, of at most
/// [`MAX_DOCK_PIN_ID_BYTES`], with no `/` and no control character.
pub fn is_dock_pin_id(id: &str) -> bool {
    id.len() <= MAX_DOCK_PIN_ID_BYTES
        && id.len() > ".desktop".len()
        && id.ends_with(".desktop")
        && !id.starts_with('.')
        && !id.chars().any(|c| c == '/' || c.is_control())
}

fn deserialize_non_null<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// The word that names one of the machine's power acts in
/// [`Request::Power`]: `suspend` for sleep, `reboot` for a restart, and
/// `poweroff` for off.
pub const fn power_word(act: PowerAct) -> &'static str {
    match PowerWord::of(act) {
        PowerWord::Suspend => "suspend",
        PowerWord::Reboot => "reboot",
        PowerWord::Poweroff => "poweroff",
    }
}

/// A power act as [`Request::Power`] writes and reads it.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum PowerWord {
    Suspend,
    Reboot,
    Poweroff,
}

impl PowerWord {
    const fn of(act: PowerAct) -> Self {
        match act {
            PowerAct::Sleep => Self::Suspend,
            PowerAct::Restart => Self::Reboot,
            PowerAct::Off => Self::Poweroff,
        }
    }

    const fn act(self) -> PowerAct {
        match self {
            Self::Suspend => PowerAct::Sleep,
            Self::Reboot => PowerAct::Restart,
            Self::Poweroff => PowerAct::Off,
        }
    }
}

fn serialize_power_act<S: Serializer>(act: &PowerAct, serializer: S) -> Result<S::Ok, S::Error> {
    PowerWord::of(*act).serialize(serializer)
}

fn deserialize_power_act<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PowerAct, D::Error> {
    PowerWord::deserialize(deserializer).map(PowerWord::act)
}

/// One explicitly requested change to the person's private dictionary.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpellingEdit {
    Add(String),
    Remove(String),
}

impl fmt::Debug for SpellingEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Add(_) => "Add",
            Self::Remove(_) => "Remove",
        })
    }
}

/// The complete state needed for local checking. Disabled checkers need no words.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellingSnapshot {
    pub enabled: bool,
    pub words: Vec<String>,
}

/// The person's saved time format, sent whole on connection and after each change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeFormatSnapshot {
    pub format: TimeFormat,
}

pub const MAX_TIME_FORMAT_REPLY_BYTES: usize = 1024;

/// How many updates are ready, sent on connection and after each change. What they are stays in
/// the person's account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatesSnapshot {
    pub ready: u32,
}

/// The longest line of [`Request::WatchUpdates`], newline included.
pub const MAX_UPDATES_REPLY_BYTES: usize = 128;

/// A 64 KiB settings file plus the reply envelope and newline.
pub const MAX_SPELLING_REPLY_BYTES: usize = 64 * 1024 + 64;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitCloneArgs {
    pub remote: String,
    pub destination: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCloneReply {
    pub identity: crate::lever::DirectoryIdentity,
}

/// Where a clone will go. The reply to [`Request::CheckClone`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitClonePlan {
    /// The full path of the new folder, with every link in its parent resolved.
    pub destination: String,
    /// Whether the parent folder is made with the clone.
    pub makes_parent: bool,
}

impl fmt::Debug for GitCloneArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GitCloneArgs")
    }
}

impl GitCloneArgs {
    pub fn shell_request(&self) -> Option<Request> {
        let request = Request::CloneRepository { args: self.clone() };
        (serde_json::to_vec(&request).ok()?.len() < MAX_SHELL_REQUEST_BYTES).then_some(request)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderApp {
    Files,
    Terminal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderLaunch {
    pub app: FolderApp,
    pub path: String,
    pub identity: crate::lever::DirectoryIdentity,
}

/// One request on the shell's socket. `op` names it, and a field it does not
/// name is refused. The reply is a [`Reply`] of the type each request names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    InspectViewer {
        presentation: crate::viewer::Presentation,
    },
    /// Try, keep or drop a selection owned by the shell.
    ThemeTrial {
        command: TrialCommand,
    },
    /// Request favorites, recent choices and remembered backgrounds. Replies with [`ThemeGuide`].
    BrowseThemes {},
    /// Ask for the named artwork from the reviewed catalog entry. Replies with [`ThemePicture`].
    ThemeThumbnail {
        id: String,
        design: [u8; 32],
        background: String,
    },
    /// Set the favorite mark without applying the theme.
    FavoriteTheme {
        id: String,
        favorite: bool,
    },
    /// Use an installed theme. Replies with [`ThemeApplied`].
    ApplyTheme {
        /// The theme's ID.
        id: String,
        /// The file name of one of the theme's backgrounds. Left out, never
        /// null, when the theme's own choice stands.
        #[serde(
            default,
            deserialize_with = "deserialize_non_null",
            skip_serializing_if = "Option::is_none"
        )]
        background: Option<String>,
    },
    /// Choose a named background only while this design is in use. Replies with [`ThemeApplied`].
    SetBackground {
        id: String,
        background: String,
    },
    /// Release only the pinned wallpaper shown for the current design. Its picture revision is
    /// left out if it has no pixels of its own. Replies with [`ThemeApplied`].
    FollowThemeWallpaper {
        id: String,
        appearance_revision: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wallpaper_revision: Option<String>,
    },
    /// Use the next background of the theme in use. Replies with [`ThemeApplied`].
    CycleBackground {},
    /// Set the person's text size for every theme and display. Replies with [`ThemeApplied`].
    SetTextSize {
        /// The body text size in pixels, one of the appearance's stops.
        px: u8,
    },
    /// Restore the embedded appearance. A save returns [`ThemeApplied`], a failed write [`ResetRefusal`].
    ResetAppearance {},
    /// Follow commits, catalog edits and trials. Send [`TrialLock`] on the same
    /// connection. Receive [`AppearanceChanged`] when armed and after changes.
    WatchAppearance {},
    /// Receive a [`SpellingSnapshot`] on connection and after each change.
    WatchSpelling {},
    /// Change only the personal dictionary. Replies with [`Done`].
    ChangeSpelling {
        edit: SpellingEdit,
    },
    /// Receive a [`TimeFormatSnapshot`] on connection and after each change.
    WatchTimeFormat {},
    /// Receive an [`UpdatesSnapshot`] on connection and after each change.
    WatchUpdates {},
    /// The saved revision, current trial if any and catalog. Replies with [`AppearanceSnapshot`].
    Appearance {},
    /// One JSON reply with [`WallpaperPixels`], followed on success by the binary wallpaper record. The
    /// revision is that of the desktop's picture or of the lock screen's own.
    WallpaperPixels {
        revision: String,
    },
    /// The files of a font the desktop uses now. One JSON reply with [`FontFiles`], followed on
    /// success by the files' bytes, one after another.
    DesktopFont {
        family: String,
    },
    /// The person's saved Input preferences. Replies with
    /// [`SavedPreferences`].
    InputPreferences {},
    /// The person's saved Power preferences. Replies with
    /// [`SavedPreferences`].
    PowerPreferences {},
    /// The person's saved window opening placement preferences. Replies with
    /// [`SavedPreferences`].
    WindowsPreferences {},
    CaptureWindowPlacement {
        window: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_non_null"
        )]
        app_id: Option<String>,
    },
    /// Where the person left the Agent's surface. Replies with
    /// [`SavedDrawerPlace`].
    DrawerPlace {},
    /// Save where the person left the Agent's surface. Replies with
    /// [`Done`].
    SaveDrawerPlace {
        /// The drawer's width as a part of its display's, or null for the
        /// width it starts with.
        fraction: Option<f64>,
        /// Whether the surface is a window of its own.
        popped: bool,
    },
    /// Save the widths inside the Agent's surface. Replies with [`Done`].
    SaveDrawerColumns {
        columns: crate::lever::DrawerColumns,
    },
    /// Clone as the person. Closing the write half cancels pending work. Replies with [`GitCloneReply`] after publication.
    CloneRepository {
        #[serde(deserialize_with = "object")]
        args: GitCloneArgs,
    },
    /// Check as the person where a clone would go, and change nothing. Replies with [`GitClonePlan`].
    CheckClone {
        #[serde(deserialize_with = "object")]
        args: GitCloneArgs,
    },
    /// The apps the person keeps in the dock. Replies with
    /// [`SavedDockPins`].
    DockPins {},
    /// Save the apps the person keeps in the dock. Replies with [`Done`].
    SaveDockPins {
        /// Their launcher entry IDs, in order, at most [`MAX_DOCK_PINS`].
        pins: Vec<String>,
    },
    /// Read the person's local launcher history. Replies with [`LauncherUsage`].
    LauncherUsage {},
    /// Count one selected item, optionally for a normalized [`usage_token`]. Replies with [`Done`].
    RecordLauncherUse {
        id: String,
        #[serde(
            default,
            deserialize_with = "deserialize_non_null",
            skip_serializing_if = "Option::is_none"
        )]
        query: Option<String>,
    },
    /// The person's own launcher entries, the icons launcher entries name,
    /// drawn, and what Software can add or remove. Replies with
    /// [`LauncherEntries`].
    LauncherEntries {},
    /// Receive [`Done`] when armed and after each change to a launcher entry
    /// or to a folder of the icons they name. Read [`Request::LauncherEntries`]
    /// after each.
    WatchLauncherEntries {},
    /// Start the app of a desktop entry, as the person. Replies with
    /// [`Done`].
    Launch {
        /// The desktop entry's full path.
        desktop: String,
        /// The files or links to open with it, at most [`MAX_LAUNCH_ARGS`].
        /// Left out when there are none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        /// Fulcrum's token for this launch, when the shell has one.
        #[serde(
            default,
            deserialize_with = "deserialize_non_null",
            skip_serializing_if = "Option::is_none"
        )]
        activation_token: Option<ActivationToken>,
    },
    /// Run a standard `[Desktop Action]` from a desktop entry through Base's
    /// launcher service. Replies with [`Done`].
    LaunchAction {
        desktop: String,
        action: String,
        /// Fulcrum's token for this launch, when the shell has one.
        #[serde(
            default,
            deserialize_with = "deserialize_non_null",
            skip_serializing_if = "Option::is_none"
        )]
        activation_token: Option<ActivationToken>,
    },
    /// Start the person's default terminal: the app their `mimeapps.list`
    /// names for `x-scheme-handler/terminal`, or `foot.desktop` when it names
    /// none that is installed. Replies with [`Done`].
    OpenTerminal {
        /// Fulcrum's token for this launch, when the shell has one.
        #[serde(
            default,
            deserialize_with = "deserialize_non_null",
            skip_serializing_if = "Option::is_none"
        )]
        activation_token: Option<ActivationToken>,
    },
    /// Open a new window of the person's default web browser: the app their
    /// `mimeapps.list` names for `x-scheme-handler/https`, or the system's.
    /// Replies with [`Done`].
    OpenBrowser {
        /// Fulcrum's token for this launch, when the shell has one.
        #[serde(
            default,
            deserialize_with = "deserialize_non_null",
            skip_serializing_if = "Option::is_none"
        )]
        activation_token: Option<ActivationToken>,
    },
    /// Save a screenshot in the person's home. The PNG follows the request
    /// line on the same connection. Replies with [`ScreenshotSaved`].
    SaveScreenshot {
        /// The time it was taken, which names the file.
        stamp: String,
        /// How many bytes of PNG follow the line.
        bytes: u64,
    },
    /// Open a saved screenshot. Replies with [`Done`].
    OpenScreenshot {
        /// Its file name, as the reply to [`Request::SaveScreenshot`] gave it.
        name: String,
    },
    /// Whether a saved recording is still there. Replies with [`RecordingFound`].
    FindRecording {
        /// Its file name in the person's `Videos/Recordings`.
        name: String,
    },
    /// Read a saved recording for its card or for the Agent. Replies with
    /// [`RecordingRead`].
    RecordingStills {
        /// Its file name in the person's `Videos/Recordings`.
        name: String,
        /// How many stills, at most [`crate::viewer::MAX_STILLS`].
        count: u8,
        /// The most pixels along the longer edge of each, at most
        /// [`crate::viewer::MAX_STILL_EDGE`].
        edge: u32,
    },
    /// Move a saved recording to the person's Trash. Replies with [`Done`].
    TrashRecording {
        /// Its file name in the person's `Videos/Recordings`.
        name: String,
    },
    /// Open a saved recording in Viewer with Trim on. Replies with [`Done`].
    TrimRecording {
        /// Its file name in the person's `Videos/Recordings`.
        name: String,
    },
    /// Open a document in its default app, or show a folder or program in Files.
    /// Replies with [`Done`] or [`FileRefusal`].
    OpenFile {
        /// Full path to the file.
        path: String,
        #[serde(default, skip_serializing_if = "is_false")]
        show_in_files: bool,
    },
    /// Open a web link in the person's default browser. Replies with [`Done`].
    OpenUrl {
        url: String,
    },
    /// Open the person's desktop file picker via `org.freedesktop.portal.FileChooser`.
    /// Replies with [`PickedFiles`].
    PickFiles {
        /// Whether multiple files may be selected at once.
        #[serde(default)]
        multiple: bool,
        /// Whether the picker inserts paths only. Omitted for attachments.
        #[serde(default, skip_serializing_if = "is_false")]
        reference: bool,
    },
    /// Inspect an attachment path as the person's account when the shell cannot
    /// stat or read it directly. Returns bounded metadata for documents (never
    /// document contents) and verified raw image bytes for real image files.
    /// Replies with [`AttachmentInspected`].
    InspectAttachment {
        /// Full absolute path to inspect.
        path: String,
    },
    /// The state of audio, Wi-Fi, Bluetooth, and the display's backlight.
    /// Replies with [`QuickStatus`].
    QuickStatus {},
    /// Set the output volume. Replies with [`AudioReply`].
    SetVolume {
        /// The volume, in percent.
        percent: u64,
    },
    /// Raise or lower the output volume. Replies with [`AudioReply`].
    StepVolume {
        /// The change, in percent.
        delta: i64,
    },
    /// Mute the output, or end its mute. Replies with [`AudioReply`].
    ToggleMute {},
    /// Mute the microphone, or end its mute. Replies with [`AudioReply`].
    ToggleMicMute {},
    /// Set the display's brightness. Replies with [`BrightnessReply`].
    SetBrightness {
        /// The brightness, in percent.
        percent: u64,
    },
    /// Raise or lower the display's brightness. Replies with
    /// [`BrightnessReply`].
    StepBrightness {
        /// The change, in percent.
        delta: i64,
    },
    /// Turn Wi-Fi on or off. Replies with [`WifiReply`].
    SetWifiPower {
        /// Whether it is on.
        powered: bool,
    },
    /// Turn Bluetooth on or off. Replies with [`BluetoothReply`].
    SetBluetoothPower {
        /// Whether it is on.
        powered: bool,
    },
    /// Put the machine to sleep, restart it, or turn it off. Replies with
    /// [`Done`] once the act is asked for, before the person answers the
    /// ask.
    Power {
        /// Which of the three, written as its [`power_word`].
        #[serde(serialize_with = "serialize_power_act", deserialize_with = "deserialize_power_act")]
        action: PowerAct,
    },
    OpenFolder {
        #[serde(deserialize_with = "object")]
        folder: FolderLaunch,
        /// Fulcrum's token for this launch, when the shell has one.
        #[serde(
            default,
            deserialize_with = "deserialize_non_null",
            skip_serializing_if = "Option::is_none"
        )]
        activation_token: Option<ActivationToken>,
    },
    /// Read the person's Transfer discoverability state through the launcher.
    /// Replies with [`TransferStatus`].
    TransferStatus {},
    /// Set the person's Transfer discoverability state through the launcher.
    /// Replies with [`TransferStatus`].
    SetTransferDiscoverable {
        discoverable: bool,
    },
}

/// One request on the person's socket. `op` names it, and a field it does
/// not name is refused.
///
/// Shared operations have the same JSON form on both sockets. Only the
/// person's socket accepts [`PersonRequest::WatchThemeTrial`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PersonRequest {
    InspectViewer {
        presentation: crate::viewer::Presentation,
    },
    /// Try, keep, inspect or cancel a desktop appearance.
    ThemeTrial {
        command: TrialCommand,
    },
    /// Receive the current trial palette and its changes on this connection.
    WatchThemeTrial {},
    /// Start the app of a desktop entry, as the person. Replies with
    /// [`Done`].
    Launch {
        /// The desktop entry's full path.
        desktop: String,
        /// The files or links to open with it, at most [`MAX_LAUNCH_ARGS`].
        /// Left out when there are none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
    },
    /// Save where the person left the Agent's surface, as
    /// [`Request::SaveDrawerPlace`] does. Replies with [`Done`].
    SaveDrawerPlace {
        /// The drawer's width as a part of its display's, or null for the
        /// width it starts with.
        fraction: Option<f64>,
        /// Whether the surface is a window of its own.
        popped: bool,
    },
    OpenFolder {
        #[serde(deserialize_with = "object")]
        folder: FolderLaunch,
    },
}

/// One reply line of either socket.
///
/// Written, it is a JSON object: `"ok": true` with the fields of `T` beside
/// it, or `"ok": false` with an `error`. Read, anything whose `ok` is not
/// `true` is a refusal, whatever else it holds, and a reply that is accepted
/// but lacks what `T` needs is an error of its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply<T> {
    /// The request was carried out, and this is what it asked for.
    Accepted(T),
    /// The request was refused or failed. The launcher service writes its
    /// reason as a string or structured error. A client keeps whatever `error` held, and null
    /// when the reply named none.
    Refused(Value),
}

impl<T> Reply<T> {
    /// The reply to a request refused or failed for the reason `error`
    /// gives.
    pub fn refused(error: impl fmt::Display) -> Self {
        Reply::Refused(Value::String(error.to_string()))
    }
}

impl<T: Serialize> Reply<T> {
    /// The JSON of this reply's line. A reply that cannot be written as
    /// JSON, as one that holds a path that is not UTF-8, becomes a refusal
    /// that says so.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|error| {
            let mut refusal = serde_json::Map::new();
            refusal.insert("ok".into(), Value::Bool(false));
            refusal.insert("error".into(), Value::String(error.to_string()));
            Value::Object(refusal)
        })
    }
}

impl<T: Serialize> Serialize for Reply<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Accepted<'a, T> {
            ok: bool,
            #[serde(flatten)]
            body: &'a T,
        }
        #[derive(Serialize)]
        struct Refused<'a> {
            ok: bool,
            error: &'a Value,
        }
        match self {
            Reply::Accepted(body) => Accepted { ok: true, body }.serialize(serializer),
            Reply::Refused(error) => Refused { ok: false, error }.serialize(serializer),
        }
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Reply<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut reply = Value::deserialize(deserializer)?;
        if reply.get("ok") != Some(&Value::Bool(true)) {
            return Ok(Reply::Refused(reply.get_mut("error").map_or_default(Value::take)));
        }
        T::deserialize(reply)
            .map(Reply::Accepted)
            .map_err(serde::de::Error::custom)
    }
}

fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(T::deserialize(Value::deserialize(deserializer)?).unwrap_or_default())
}

fn lenient_part<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let part = Value::deserialize(deserializer)?;
    Ok(if part.is_object() {
        T::deserialize(part).unwrap_or_default()
    } else {
        T::default()
    })
}

fn object<'de, D: Deserializer<'de>, T: DeserializeOwned>(deserializer: D) -> Result<T, D::Error> {
    let value = Value::deserialize(deserializer)?;
    if !value.is_object() {
        return Err(serde::de::Error::custom("Expected a JSON object"));
    }
    T::deserialize(value).map_err(serde::de::Error::custom)
}

fn is_false(flag: &bool) -> bool {
    !flag
}

fn is_no_path(path: &Path) -> bool {
    path.as_os_str().is_empty()
}

/// What a request that only acts is answered with: nothing beside
/// `"ok": true`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {}

/// The selection and saved appearance revision committed by a theme or background request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeApplied {
    pub theme_id: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// A reset that could not publish. A known revision bounds the shell's local fallback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetRefusal {
    pub message: String,
    pub revision: Option<u64>,
}

/// The catalog in an [`AppearanceSnapshot`].
///
/// `Active` and `Theme` are the theme library's active theme and theme,
/// which this crate does not name: the launcher service writes them and the
/// shell reads them. Neither names a path in the person's home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Themes<Active, Theme> {
    /// The theme in use, with no path to its background.
    pub active: Active,
    /// Whether the catalog still lists the active theme with the name, tone and colors shown.
    #[serde(default)]
    pub active_in_catalog: bool,
    /// The installed themes, built-in ones first.
    pub themes: Vec<Theme>,
    /// Background names in the active theme that resolve to the shell's own artwork.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shipped_backgrounds: Vec<String>,
    /// The system collection family supplying the active background, if any.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub original_family: Option<String>,
    /// The same for the lock screen's own background, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub lock_original_family: Option<String>,
}

/// The reply to [`Request::InputPreferences`] and [`Request::PowerPreferences`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPreferences {
    /// The saved file's JSON as it is, which the settings that own the file
    /// define. Written as null when none is saved. A reader finds none where
    /// the field is null or left out.
    #[serde(default)]
    pub preferences: Option<Value>,
}

/// An invitation to reread [`Request::Appearance`]. A catalog edit can leave the revision unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppearanceChanged {
    /// Starts at one on each connection and advances on catalog edits too.
    pub sequence: u64,
    /// Zero for a fresh account, null if the saved reference cannot be read.
    #[serde(deserialize_with = "Option::deserialize")]
    pub revision: Option<u64>,
    /// A number that changes when an icon pack in the person's own folder is
    /// added, replaced or removed. Reread [`Request::LauncherEntries`] then.
    #[serde(default)]
    pub icon_packs: u64,
    /// A number that changes when a font file is added, replaced or removed.
    /// Reread [`Request::DesktopFont`] then.
    #[serde(default)]
    pub fonts: u64,
}

/// One committed choice and its catalog, without personal paths or pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(deserialize = "Preferences: DeserializeOwned, Catalog: Deserialize<'de>, Info: Deserialize<'de>"))]
pub struct AppearanceSnapshot<Preferences, Catalog, Info> {
    /// The saved revision, zero before the first save.
    pub revision: u64,
    /// The temporary overlay on this revision. Its owner and trial ID stay private.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_sequence: Option<u64>,
    /// The shell must match this temporary overlay to a connected switcher receipt.
    #[serde(default, skip_serializing_if = "is_false")]
    pub requires_receipt: bool,
    #[serde(deserialize_with = "object")]
    pub preferences: Preferences,
    /// The installed [`Themes`] and the active palette.
    #[serde(flatten)]
    pub catalog: Catalog,
    /// A picture header or an explicit null for built-in artwork.
    #[serde(deserialize_with = "Option::deserialize")]
    pub wallpaper: Option<Info>,
    /// The header of the lock screen's own picture. None while it follows the desktop, or shows
    /// built-in artwork or a plain color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_wallpaper: Option<Info>,
}

/// A system collection picture verified against the transferred pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OriginalArtwork {
    pub family: String,
    pub theme_id: String,
    pub file: String,
}

/// Byte count includes the wallpaper header. The connection closes after this record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperPixels {
    pub bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub original: Option<OriginalArtwork>,
}

/// The size of each file of a font, in the order their bytes follow. There is none when the font is
/// not installed. The connection closes after the last file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontFiles {
    pub bytes: Vec<u64>,
    /// The font is installed, and its files are too large or are not what they were listed as.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unusable: bool,
}

/// The most files [`Request::DesktopFont`] hands over: three weights, upright and italic.
pub const MAX_FONT_FILES: usize = 6;

/// The most bytes the files of one font take together.
pub const MAX_FONT_BYTES: u64 = 64 << 20;

/// Maximum size of the JSON line before the files of a font.
pub const MAX_FONT_HEADER_BYTES: usize = 1024;

/// Maximum size of the JSON line before the wallpaper record.
pub const MAX_WALLPAPER_HEADER_BYTES: usize = 1024;

/// The reply to [`Request::DrawerPlace`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedDrawerPlace {
    /// The saved file's JSON as it is: a `fraction`, which is null for the
    /// width the drawer starts with, and `popped`. Written as null when no
    /// place is saved. A reader finds none where the field is null or left
    /// out.
    #[serde(default)]
    pub place: Option<Value>,
}

/// The reply to [`Request::DockPins`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedDockPins {
    /// The saved file's JSON as it is: an object whose `pins` lists launcher
    /// entry IDs. Written as null when none are saved. A reader finds none
    /// where the field is null or left out.
    #[serde(default)]
    pub pins: Option<Value>,
}

/// One of the person's launcher entries in a [`LauncherEntries`] reply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonEntry {
    /// Its file name, which is its ID.
    pub id: String,
    /// Its full path, by which the launcher service starts it. Left out for
    /// an entry the launcher does not list, and read as empty.
    #[serde(default, skip_serializing_if = "is_no_path")]
    pub path: PathBuf,
    /// Its text. Left out for an entry the launcher does not list, and read
    /// as empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Whether the launcher does not list it: it is hidden, kept from
    /// display, or its `TryExec` program is not on the person's `PATH`. It
    /// still takes the place of a system entry of its ID. Left out for an
    /// entry the launcher lists.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
}

impl PersonEntry {
    /// An entry the launcher lists.
    pub fn listed(id: String, path: PathBuf, text: String) -> Self {
        Self {
            id,
            path,
            text,
            hidden: false,
        }
    }

    /// An entry the launcher does not list, by its ID alone.
    pub fn unlisted(id: String) -> Self {
        Self {
            id,
            hidden: true,
            ..Self::default()
        }
    }
}

/// One icon in a [`LauncherEntries`] reply, drawn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireIcon {
    /// Its width in pixels: [`ICON_EDGE`].
    pub width: usize,
    /// Its height in pixels: [`ICON_EDGE`].
    pub height: usize,
    /// Its pixels as straight RGBA, row by row, in base64.
    pub rgba: String,
}

/// An app of the catalog that is not installed, in a [`LauncherEntries`]
/// reply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppOffer {
    /// Its name in the catalog, which Software's link to its page takes.
    pub name: String,
    /// Its name as people know it.
    pub title: String,
    /// One line that says what it is, without its name.
    pub line: String,
    /// Lowercase words that find it besides its name, a space between each two.
    pub words: String,
    /// What names its icon, as an entry's `Icon=` does: its key in the
    /// reply's `icons`, or the name of a symbol. Empty where it has neither.
    pub icon: String,
    /// Whether a dark theme would hide its icon without a light plate behind
    /// it.
    pub plate: bool,
}

/// The reply to [`Request::LauncherEntries`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherEntries {
    /// The person's entries, sorted by ID: those the launcher lists, and the
    /// IDs alone of those it does not.
    pub entries: Vec<PersonEntry>,
    /// The icons the listed entries and the system's entries name, by the
    /// `Icon=` value that names each, then those of the offers.
    pub icons: BTreeMap<String, WireIcon>,
    /// Apps of the catalog that are not installed, for the launcher to offer.
    #[serde(default)]
    pub offers: Vec<AppOffer>,
    /// The IDs of the listed entries whose app Software can be asked to
    /// remove: those it installed, and those a package brought after the
    /// image was built. An entry of the person's own counts where it stands in
    /// for one of those.
    #[serde(default)]
    pub removable: Vec<String>,
    /// How many entries were left out for the reply's bounds.
    #[serde(default, deserialize_with = "lenient")]
    pub omitted: usize,
    /// How many icons were left to draw for a later reply.
    #[serde(default, deserialize_with = "lenient")]
    pub deferred: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileRefusal {
    Missing,
    Unavailable,
}

/// The reply to [`Request::PickFiles`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickedFiles {
    /// Local filesystem paths selected by the person, or empty when canceled.
    #[serde(default, deserialize_with = "lenient")]
    pub paths: Vec<String>,
}

/// Classification of a local file inspected by [`Request::InspectAttachment`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    /// Verified image file whose raw bytes are returned in `data_base64`.
    Image,
    /// Regular non-image file within the document size limit (no bytes returned).
    Document,
    /// Path is a directory, symlink to non-regular, FIFO, device, or socket.
    #[default]
    NotRegular,
    /// File exceeds the image or document byte limit.
    TooLarge,
    /// Path does not exist.
    NotFound,
    /// Path has an image extension but does not start with valid image magic bytes.
    UnsupportedImage,
}

/// The reply to [`Request::InspectAttachment`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentInspected {
    /// Classification of the inspected path.
    #[serde(default)]
    pub kind: AttachmentKind,
    /// Canonical filesystem path when resolved, used for deduplication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_path: Option<String>,
    /// File size in bytes when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Base64-encoded raw bytes for [`AttachmentKind::Image`] only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_base64: Option<String>,
}

/// The reply to [`Request::FindRecording`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingFound {
    /// The file is no longer in the recordings folder.
    pub missing: bool,
}

/// The reply to [`Request::RecordingStills`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingRead {
    /// The file is no longer in the recordings folder, so nothing was read.
    pub missing: bool,
    #[serde(flatten)]
    pub stills: crate::viewer::Stills,
}

/// The reply to [`Request::SaveScreenshot`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotSaved {
    /// The file name the screenshot was saved under, in the person's
    /// `Pictures/Screenshots`. A reader finds it empty where the field is
    /// left out or is not a string.
    #[serde(default, deserialize_with = "lenient")]
    pub name: String,
}

/// The output and the microphone, in a [`QuickStatus`] or an
/// [`AudioReply`].
///
/// With no output it is written as `"available": false` alone. A reader
/// takes each field that is left out, or of another type, as none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStatus {
    /// Whether there is an output to control.
    #[serde(default, deserialize_with = "lenient")]
    pub available: bool,
    /// The output's volume, in percent.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub volume: Option<u64>,
    /// Whether the output is muted.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    /// The output's name.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub sink_name: Option<String>,
    /// Whether there is a microphone.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub mic_available: Option<bool>,
    /// Whether the microphone is muted.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub mic_muted: Option<bool>,
}

impl AudioStatus {
    /// No output to control.
    pub fn unavailable() -> Self {
        Self::default()
    }

    /// An output at `volume` percent named `sink_name`, and the microphone.
    pub fn available(volume: u32, muted: bool, sink_name: String, mic_available: bool, mic_muted: bool) -> Self {
        Self {
            available: true,
            volume: Some(u64::from(volume)),
            muted: Some(muted),
            sink_name: Some(sink_name),
            mic_available: Some(mic_available),
            mic_muted: Some(mic_muted),
        }
    }
}

/// The Wi-Fi adapter, in a [`QuickStatus`] or a [`WifiReply`].
///
/// With no adapter it is written as `"available": false` alone. A reader
/// takes each field that is left out, or of another type, as none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiStatus {
    /// Whether there is an adapter.
    #[serde(default, deserialize_with = "lenient")]
    pub available: bool,
    /// Whether the adapter is on.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub powered: Option<bool>,
    /// The name of the network the adapter is on. An adapter on no network
    /// is written with `"ssid": null`, which is `Some(None)`, and no adapter
    /// with the field left out, which is `None`. A reader finds `None` for
    /// both.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub ssid: Option<Option<String>>,
    /// The adapter's D-Bus object path.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub device_path: Option<String>,
}

impl WifiStatus {
    /// No adapter.
    pub fn unavailable() -> Self {
        Self::default()
    }

    /// The adapter at `device_path`, and the network it is on, if any.
    pub fn available(powered: bool, ssid: Option<String>, device_path: String) -> Self {
        Self {
            available: true,
            powered: Some(powered),
            ssid: Some(ssid),
            device_path: Some(device_path),
        }
    }
}

/// The Bluetooth adapter, in a [`QuickStatus`] or a [`BluetoothReply`].
///
/// With no adapter it is written as `"available": false` alone. A reader
/// takes each field that is left out, or of another type, as none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothStatus {
    /// Whether there is an adapter.
    #[serde(default, deserialize_with = "lenient")]
    pub available: bool,
    /// Whether the adapter is on.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub powered: Option<bool>,
    /// The adapter's D-Bus object path.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub adapter_path: Option<String>,
}

impl BluetoothStatus {
    /// No adapter.
    pub fn unavailable() -> Self {
        Self::default()
    }

    /// The adapter at `adapter_path`.
    pub fn available(powered: bool, adapter_path: String) -> Self {
        Self {
            available: true,
            powered: Some(powered),
            adapter_path: Some(adapter_path),
        }
    }
}

/// The display's backlight, in a [`QuickStatus`] or a [`BrightnessReply`].
///
/// With no backlight it is written as `"available": false` alone. A reader
/// takes each field that is left out, or of another type, as none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrightnessStatus {
    /// Whether there is a backlight to set.
    #[serde(default, deserialize_with = "lenient")]
    pub available: bool,
    /// The brightness, in percent of the backlight's most.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub percent: Option<u64>,
    /// The backlight's name under `/sys/class/backlight`.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

impl BrightnessStatus {
    /// No backlight to set.
    pub fn unavailable() -> Self {
        Self::default()
    }

    /// The backlight named `device`, at `percent`.
    pub fn available(percent: u32, device: String) -> Self {
        Self {
            available: true,
            percent: Some(u64::from(percent)),
            device: Some(device),
        }
    }
}

/// The reply to [`Request::QuickStatus`]. A reader takes a part that is
/// left out, or is not a JSON object, as unavailable.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickStatus {
    /// The output and the microphone.
    #[serde(default, deserialize_with = "lenient_part")]
    pub audio: AudioStatus,
    /// The Wi-Fi adapter.
    #[serde(default, deserialize_with = "lenient_part")]
    pub wifi: WifiStatus,
    /// The Bluetooth adapter.
    #[serde(default, deserialize_with = "lenient_part")]
    pub bluetooth: BluetoothStatus,
    /// The display's backlight.
    #[serde(default, deserialize_with = "lenient_part")]
    pub brightness: BrightnessStatus,
}

/// The reply to [`Request::SetVolume`], [`Request::StepVolume`],
/// [`Request::ToggleMute`], and [`Request::ToggleMicMute`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioReply {
    /// The output and the microphone as the request left them. A reader
    /// takes it as unavailable where it is left out or is not a JSON object.
    #[serde(default, deserialize_with = "lenient_part")]
    pub audio: AudioStatus,
}

/// The reply to [`Request::SetBrightness`] and [`Request::StepBrightness`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrightnessReply {
    /// The backlight as the request left it. A reader takes it as
    /// unavailable where it is left out or is not a JSON object.
    #[serde(default, deserialize_with = "lenient_part")]
    pub brightness: BrightnessStatus,
}

/// The reply to [`Request::SetWifiPower`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiReply {
    /// The adapter as the request left it. A reader takes it as unavailable
    /// where it is left out or is not a JSON object.
    #[serde(default, deserialize_with = "lenient_part")]
    pub wifi: WifiStatus,
}

/// The reply to [`Request::SetBluetoothPower`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothReply {
    /// The adapter as the request left it. A reader takes it as unavailable
    /// where it is left out or is not a JSON object.
    #[serde(default, deserialize_with = "lenient_part")]
    pub bluetooth: BluetoothStatus,
}

/// The Transfer state exposed to the shell's Quick Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferStatus {
    /// Whether the person's transfer service answered the request.
    #[serde(default)]
    pub available: bool,
    /// Whether nearby devices may discover this machine.
    #[serde(default)]
    pub discoverable: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;

    const REQUEST_VARIANTS: usize = 61;

    fn variant(request: &Request) -> usize {
        match request {
            Request::ApplyTheme { .. } => 1,
            Request::CycleBackground {} => 2,
            Request::Appearance {} => 3,
            Request::WatchAppearance {} => 4,
            Request::WallpaperPixels { .. } => 5,
            Request::DesktopFont { .. } => 58,
            Request::InputPreferences {} => 6,
            Request::PowerPreferences {} => 7,
            Request::DrawerPlace {} => 8,
            Request::SaveDrawerPlace { .. } => 9,
            Request::DockPins {} => 10,
            Request::SaveDockPins { .. } => 11,
            Request::LauncherEntries {} => 12,
            Request::Launch { .. } => 13,
            Request::SaveScreenshot { .. } => 14,
            Request::OpenScreenshot { .. } => 15,
            Request::OpenFile { .. } => 16,
            Request::PickFiles { .. } => 17,
            Request::InspectAttachment { .. } => 18,
            Request::QuickStatus {} => 19,
            Request::SetVolume { .. } => 20,
            Request::StepVolume { .. } => 21,
            Request::ToggleMute {} => 22,
            Request::ToggleMicMute {} => 23,
            Request::SetBrightness { .. } => 24,
            Request::StepBrightness { .. } => 25,
            Request::SetWifiPower { .. } => 26,
            Request::SetBluetoothPower { .. } => 27,
            Request::Power { .. } => 28,
            Request::ThemeTrial { .. } => 29,
            Request::ResetAppearance {} => 30,
            Request::SetBackground { .. } => 31,
            Request::FollowThemeWallpaper { .. } => 32,
            Request::BrowseThemes {} => 34,
            Request::ThemeThumbnail { .. } => 35,
            Request::FavoriteTheme { .. } => 36,
            Request::SaveDrawerColumns { .. } => 37,
            Request::WatchSpelling {} => 38,
            Request::ChangeSpelling { .. } => 39,
            Request::CloneRepository { .. } => 40,
            Request::OpenTerminal { .. } => 0,
            Request::OpenFolder { .. } => 41,
            Request::TransferStatus {} => 42,
            Request::SetTransferDiscoverable { .. } => 43,
            Request::LauncherUsage {} => 44,
            Request::RecordLauncherUse { .. } => 45,
            Request::InspectViewer { .. } => 46,
            Request::LaunchAction { .. } => 47,
            Request::WindowsPreferences {} => 48,
            Request::CaptureWindowPlacement { .. } => 49,
            Request::SetTextSize { .. } => 50,
            Request::OpenUrl { .. } => 51,
            Request::RecordingStills { .. } => 54,
            Request::TrashRecording { .. } => 55,
            Request::FindRecording { .. } => 56,
            Request::TrimRecording { .. } => 57,
            Request::CheckClone { .. } => 33,
            Request::OpenBrowser { .. } => 52,
            Request::WatchTimeFormat {} => 53,
            Request::WatchLauncherEntries {} => 59,
            Request::WatchUpdates {} => 60,
        }
    }

    const FOOT: &str = "/usr/share/applications/foot.desktop";
    const REVISION: &str = "abababababababababababababababab";

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn token() -> ActivationToken {
        TOKEN.to_owned().try_into().unwrap()
    }

    fn selected_folder() -> FolderLaunch {
        FolderLaunch {
            app: FolderApp::Terminal,
            path: "/work/Notes".into(),
            identity: crate::lever::DirectoryIdentity("1:42".into()),
        }
    }

    fn requests_and_their_lines() -> Vec<(Request, Value)> {
        vec![
            (
                Request::InspectViewer {
                    presentation: crate::viewer::Presentation::Jump(crate::viewer::BoundJump {
                        instance: [7; 32],
                        citation: crate::viewer::JumpArgs {
                            window: "0x1".into(),
                            page: Some(1),
                            highlight: None,
                            at: None,
                        },
                    }),
                },
                json!({"op":"inspect_viewer","presentation":{"jump":{"instance":vec![7;32],"citation":{"window":"0x1","page":1,"at":null,"highlight":null}}}}),
            ),
            (
                Request::OpenFolder {
                    folder: selected_folder(),
                    activation_token: Some(token()),
                },
                json!({"op":"open_folder","folder":{"app":"terminal","path":"/work/Notes","identity":"1:42"},"activation_token":TOKEN}),
            ),
            (
                Request::ThemeTrial {
                    command: TrialCommand::Current {},
                },
                json!({"op":"theme_trial","command":{"action":"current"}}),
            ),
            (
                Request::ApplyTheme {
                    id: "dark".into(),
                    background: None,
                },
                json!({"op": "apply_theme", "id": "dark"}),
            ),
            (
                Request::ApplyTheme {
                    id: "dark".into(),
                    background: Some("nightwatch.png".into()),
                },
                json!({"op": "apply_theme", "id": "dark", "background": "nightwatch.png"}),
            ),
            (
                Request::SetBackground {
                    id: "dark".into(),
                    background: "nightwatch.png".into(),
                },
                json!({"op": "set_background", "id": "dark", "background":"nightwatch.png"}),
            ),
            (
                Request::FollowThemeWallpaper {
                    id: "nord".into(),
                    appearance_revision: 7,
                    wallpaper_revision: Some(REVISION.into()),
                },
                json!({"op":"follow_theme_wallpaper","id":"nord","appearance_revision":7,"wallpaper_revision":REVISION}),
            ),
            (Request::BrowseThemes {}, json!({"op": "browse_themes"})),
            (
                Request::ThemeThumbnail {
                    id: "nord".into(),
                    design: [19; 32],
                    background: "sea.png".into(),
                },
                json!({"op":"theme_thumbnail","id":"nord","design":vec![19;32],"background":"sea.png"}),
            ),
            (
                Request::FavoriteTheme {
                    id: "nord".into(),
                    favorite: true,
                },
                json!({"op":"favorite_theme","id":"nord","favorite":true}),
            ),
            (Request::CycleBackground {}, json!({"op": "cycle_background"})),
            (
                Request::SetTextSize { px: 16 },
                json!({"op": "set_text_size", "px": 16}),
            ),
            (Request::ResetAppearance {}, json!({"op": "reset_appearance"})),
            (Request::Appearance {}, json!({"op": "appearance"})),
            (Request::WatchAppearance {}, json!({"op": "watch_appearance"})),
            (Request::WatchSpelling {}, json!({"op": "watch_spelling"})),
            (Request::WatchTimeFormat {}, json!({"op": "watch_time_format"})),
            (Request::WatchUpdates {}, json!({"op": "watch_updates"})),
            (
                Request::CloneRepository {
                    args: GitCloneArgs {
                        remote: "https://example.org/Book.git".into(),
                        destination: "/home/alex/Book".into(),
                    },
                },
                json!({"op":"clone_repository","args":{"remote":"https://example.org/Book.git","destination":"/home/alex/Book"}}),
            ),
            (
                Request::CheckClone {
                    args: GitCloneArgs {
                        remote: "/source/Book.git".into(),
                        destination: "/home/alex/Book".into(),
                    },
                },
                json!({"op":"check_clone","args":{"remote":"/source/Book.git","destination":"/home/alex/Book"}}),
            ),
            (
                Request::ChangeSpelling {
                    edit: SpellingEdit::Add("Northwind".into()),
                },
                json!({"op": "change_spelling", "edit":{"add":"Northwind"}}),
            ),
            (
                Request::WallpaperPixels {
                    revision: REVISION.into(),
                },
                json!({"op": "wallpaper_pixels", "revision": REVISION}),
            ),
            (
                Request::DesktopFont {
                    family: "Fira Code".into(),
                },
                json!({"op": "desktop_font", "family": "Fira Code"}),
            ),
            (Request::InputPreferences {}, json!({"op": "input_preferences"})),
            (Request::PowerPreferences {}, json!({"op": "power_preferences"})),
            (Request::WindowsPreferences {}, json!({"op": "windows_preferences"})),
            (
                Request::CaptureWindowPlacement {
                    window: "0x2".into(),
                    app_id: Some("org.example.Editor".into()),
                },
                json!({"op": "capture_window_placement","window":"0x2","app_id":"org.example.Editor"}),
            ),
            (Request::DrawerPlace {}, json!({"op": "drawer_place"})),
            (
                Request::SaveDrawerColumns {
                    columns: crate::lever::DrawerColumns {
                        threads: std::num::NonZeroU16::new(280),
                        review: std::num::NonZeroU16::new(432),
                    },
                },
                json!({"op":"save_drawer_columns","columns":{"threads":280,"review":432}}),
            ),
            (
                Request::SaveDrawerColumns {
                    columns: Default::default(),
                },
                json!({"op":"save_drawer_columns","columns":{}}),
            ),
            (
                Request::SaveDrawerPlace {
                    fraction: Some(0.5),
                    popped: true,
                },
                json!({"op": "save_drawer_place", "fraction": 0.5, "popped": true}),
            ),
            (
                Request::SaveDrawerPlace {
                    fraction: None,
                    popped: false,
                },
                json!({"op": "save_drawer_place", "fraction": null, "popped": false}),
            ),
            (Request::LauncherUsage {}, json!({"op":"launcher_usage"})),
            (
                Request::RecordLauncherUse {
                    id: "foot.desktop".into(),
                    query: None,
                },
                json!({"op":"record_launcher_use","id":"foot.desktop"}),
            ),
            (
                Request::RecordLauncherUse {
                    id: "foot.desktop".into(),
                    query: Some("term".into()),
                },
                json!({"op":"record_launcher_use","id":"foot.desktop","query":"term"}),
            ),
            (Request::DockPins {}, json!({"op": "dock_pins"})),
            (
                Request::SaveDockPins {
                    pins: vec!["foot.desktop".into(), "My App.desktop".into()],
                },
                json!({"op": "save_dock_pins", "pins": ["foot.desktop", "My App.desktop"]}),
            ),
            (
                Request::SaveDockPins { pins: Vec::new() },
                json!({"op": "save_dock_pins", "pins": []}),
            ),
            (Request::LauncherEntries {}, json!({"op": "launcher_entries"})),
            (
                Request::WatchLauncherEntries {},
                json!({"op": "watch_launcher_entries"}),
            ),
            (
                Request::LaunchAction {
                    desktop: FOOT.into(),
                    action: "new".into(),
                    activation_token: Some(token()),
                },
                json!({"op": "launch_action", "desktop": FOOT, "action":"new", "activation_token":TOKEN}),
            ),
            (
                Request::Launch {
                    desktop: FOOT.into(),
                    args: Vec::new(),
                    activation_token: None,
                },
                json!({"op": "launch", "desktop": FOOT}),
            ),
            (
                Request::Launch {
                    desktop: FOOT.into(),
                    args: vec!["/home/alex/notes.md".into(), "https://example.org".into()],
                    activation_token: Some(token()),
                },
                json!({"op": "launch", "desktop": FOOT, "args": ["/home/alex/notes.md", "https://example.org"], "activation_token":TOKEN}),
            ),
            (
                Request::OpenTerminal {
                    activation_token: Some(token()),
                },
                json!({"op": "open_terminal", "activation_token":TOKEN}),
            ),
            (
                Request::OpenBrowser {
                    activation_token: Some(token()),
                },
                json!({"op": "open_browser", "activation_token":TOKEN}),
            ),
            (
                Request::SaveScreenshot {
                    stamp: "20261204-132244".into(),
                    bytes: 68,
                },
                json!({"op": "save_screenshot", "stamp": "20261204-132244", "bytes": 68}),
            ),
            (
                Request::OpenScreenshot {
                    name: "screenshot-20261204-132244.png".into(),
                },
                json!({"op": "open_screenshot", "name": "screenshot-20261204-132244.png"}),
            ),
            (
                Request::OpenFile {
                    path: "/home/alex/spec.pdf".into(),
                    show_in_files: false,
                },
                json!({"op": "open_file", "path": "/home/alex/spec.pdf"}),
            ),
            (
                Request::OpenFile {
                    path: "/home/alex/Reading list.md".into(),
                    show_in_files: true,
                },
                json!({"op":"open_file","path":"/home/alex/Reading list.md","show_in_files":true}),
            ),
            (
                Request::FindRecording {
                    name: "recording-20261221-120000.mp4".into(),
                },
                json!({"op": "find_recording", "name": "recording-20261221-120000.mp4"}),
            ),
            (
                Request::RecordingStills {
                    name: "recording-20261221-120000.mp4".into(),
                    count: 4,
                    edge: 1920,
                },
                json!({"op": "recording_stills", "name": "recording-20261221-120000.mp4", "count": 4, "edge": 1920}),
            ),
            (
                Request::TrashRecording {
                    name: "recording-20261221-120000.mp4".into(),
                },
                json!({"op": "trash_recording", "name": "recording-20261221-120000.mp4"}),
            ),
            (
                Request::TrimRecording {
                    name: "recording-20261221-120000.mp4".into(),
                },
                json!({"op": "trim_recording", "name": "recording-20261221-120000.mp4"}),
            ),
            (
                Request::OpenUrl {
                    url: "https://example.org/login".into(),
                },
                json!({"op": "open_url", "url": "https://example.org/login"}),
            ),
            (
                Request::PickFiles {
                    multiple: true,
                    reference: false,
                },
                json!({"op": "pick_files", "multiple": true}),
            ),
            (
                Request::PickFiles {
                    multiple: true,
                    reference: true,
                },
                json!({"op": "pick_files", "multiple": true, "reference": true}),
            ),
            (
                Request::InspectAttachment {
                    path: "/home/alex/photo.png".into(),
                },
                json!({"op": "inspect_attachment", "path": "/home/alex/photo.png"}),
            ),
            (Request::QuickStatus {}, json!({"op": "quick_status"})),
            (
                Request::SetVolume { percent: 100 },
                json!({"op": "set_volume", "percent": 100}),
            ),
            (
                Request::StepVolume { delta: -5 },
                json!({"op": "step_volume", "delta": -5}),
            ),
            (Request::ToggleMute {}, json!({"op": "toggle_mute"})),
            (Request::ToggleMicMute {}, json!({"op": "toggle_mic_mute"})),
            (
                Request::SetBrightness { percent: 80 },
                json!({"op": "set_brightness", "percent": 80}),
            ),
            (
                Request::StepBrightness { delta: -15 },
                json!({"op": "step_brightness", "delta": -15}),
            ),
            (
                Request::SetWifiPower { powered: false },
                json!({"op": "set_wifi_power", "powered": false}),
            ),
            (
                Request::SetBluetoothPower { powered: true },
                json!({"op": "set_bluetooth_power", "powered": true}),
            ),
            (
                Request::Power {
                    action: PowerAct::Sleep,
                },
                json!({"op": "power", "action": "suspend"}),
            ),
            (
                Request::Power {
                    action: PowerAct::Restart,
                },
                json!({"op": "power", "action": "reboot"}),
            ),
            (
                Request::Power { action: PowerAct::Off },
                json!({"op": "power", "action": "poweroff"}),
            ),
            (Request::TransferStatus {}, json!({"op": "transfer_status"})),
            (
                Request::SetTransferDiscoverable { discoverable: true },
                json!({"op": "set_transfer_discoverable", "discoverable": true}),
            ),
        ]
    }

    fn person_requests_and_their_lines() -> Vec<(PersonRequest, Value)> {
        vec![
            (
                PersonRequest::InspectViewer {
                    presentation: crate::viewer::Presentation::Jump(crate::viewer::BoundJump {
                        instance: [7; 32],
                        citation: crate::viewer::JumpArgs {
                            window: "0x1".into(),
                            page: Some(1),
                            highlight: None,
                            at: None,
                        },
                    }),
                },
                json!({"op":"inspect_viewer","presentation":{"jump":{"instance":vec![7;32],"citation":{"window":"0x1","page":1,"at":null,"highlight":null}}}}),
            ),
            (
                PersonRequest::OpenFolder {
                    folder: selected_folder(),
                },
                json!({"op":"open_folder","folder":{"app":"terminal","path":"/work/Notes","identity":"1:42"}}),
            ),
            (
                PersonRequest::ThemeTrial {
                    command: TrialCommand::Current {},
                },
                json!({"op":"theme_trial","command":{"action":"current"}}),
            ),
            (PersonRequest::WatchThemeTrial {}, json!({"op":"watch_theme_trial"})),
            (
                PersonRequest::Launch {
                    desktop: FOOT.into(),
                    args: Vec::new(),
                },
                json!({"op": "launch", "desktop": FOOT}),
            ),
            (
                PersonRequest::Launch {
                    desktop: FOOT.into(),
                    args: vec!["/home/alex/notes.md".into()],
                },
                json!({"op": "launch", "desktop": FOOT, "args": ["/home/alex/notes.md"]}),
            ),
            (
                PersonRequest::SaveDrawerPlace {
                    fraction: Some(0.5),
                    popped: true,
                },
                json!({"op": "save_drawer_place", "fraction": 0.5, "popped": true}),
            ),
            (
                PersonRequest::SaveDrawerPlace {
                    fraction: None,
                    popped: false,
                },
                json!({"op": "save_drawer_place", "fraction": null, "popped": false}),
            ),
        ]
    }

    #[test]
    fn every_request_is_written_as_the_line_its_client_wrote_by_hand_and_read_back() {
        let pairs = requests_and_their_lines();
        let covered: BTreeSet<usize> = pairs.iter().map(|(request, _)| variant(request)).collect();
        assert_eq!(covered, (0..REQUEST_VARIANTS).collect::<BTreeSet<_>>());
        for (request, line) in pairs {
            assert_eq!(serde_json::to_value(&request).unwrap(), line, "{request:?}");
            let written = serde_json::to_string(&request).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&written).unwrap(), line, "{written}");
            assert_eq!(serde_json::from_str::<Request>(&written).unwrap(), request, "{written}");
            assert_eq!(
                serde_json::from_value::<Request>(line.clone()).unwrap(),
                request,
                "{line}"
            );
        }
    }

    #[test]
    fn requests_shared_by_both_sockets_have_identical_lines() {
        for (request, line) in person_requests_and_their_lines() {
            assert_eq!(serde_json::to_value(&request).unwrap(), line, "{request:?}");
            assert_eq!(serde_json::from_value::<PersonRequest>(line.clone()).unwrap(), request);
            let of_the_same_name = match request {
                PersonRequest::ThemeTrial { command } => Request::ThemeTrial { command },
                PersonRequest::WatchThemeTrial {} => continue,
                PersonRequest::InspectViewer { presentation } => Request::InspectViewer { presentation },
                PersonRequest::Launch { desktop, args } => Request::Launch {
                    desktop,
                    args,
                    activation_token: None,
                },
                PersonRequest::OpenFolder { folder } => Request::OpenFolder {
                    folder,
                    activation_token: None,
                },
                PersonRequest::SaveDrawerPlace { fraction, popped } => Request::SaveDrawerPlace { fraction, popped },
            };
            assert_eq!(serde_json::to_value(of_the_same_name).unwrap(), line);
        }
    }

    #[test]
    fn a_theme_link_names_one_theme_and_nothing_else() {
        assert_eq!(theme_link("nord"), "crowbar-theme-studio://nord");
        for id in ["nord", "a", "high-contrast-dark", &"n".repeat(64)] {
            assert_eq!(linked_theme(&theme_link(id)), Some(id));
        }
        for id in [
            "",
            "-nord",
            "nord-",
            "Nord",
            "nord/..",
            "nord?x",
            "no rd",
            &"n".repeat(65),
        ] {
            assert!(is_theme_link(&theme_link(id)));
            assert_eq!(linked_theme(&theme_link(id)), None, "{id}");
        }
        for text in ["nord", "/pictures/sea.png", "crowbar-studio-settings://appearance"] {
            assert!(!is_theme_link(text));
            assert_eq!(linked_theme(text), None);
        }
    }

    #[test]
    fn a_desktop_edit_holds_a_theme_and_no_preferences() {
        let theme = json!({"base_revision":4,"active":"nord","keep_wallpaper":true,"wallpaper_bytes":0});
        let read = |line: &Value| serde_json::from_value::<EditPreview<String>>(line.clone());
        assert_eq!(serde_json::to_value(read(&theme).unwrap()).unwrap(), theme);
        for (field, value) in [("reduced_motion", json!(false)), ("path", json!("picture"))] {
            let mut invalid = theme.clone();
            invalid[field] = value;
            assert!(read(&invalid).is_err(), "{field}");
        }
    }

    #[test]
    fn desktop_trials_share_strict_commands_and_keep_lock_updates_on_the_shell_stream() {
        let preview = json!({"op":"theme_trial","command":{"action":"preview","id":"nord","background":"sea.png","connected":true}});
        let apply = json!({"op":"theme_trial","command":{"action":"apply","id":"nord","trial_id":REVISION}});
        let cancel = json!({"op":"theme_trial","command":{"action":"cancel","trial_id":REVISION}});
        let current = json!({"op":"theme_trial","command":{"action":"current"}});
        for request in [preview.clone(), apply, cancel, current] {
            let person = serde_json::from_value::<PersonRequest>(request.clone()).unwrap();
            let shell = serde_json::from_value::<Request>(request.clone()).unwrap();
            assert_eq!(serde_json::to_value(person).unwrap(), request);
            assert_eq!(serde_json::to_value(shell).unwrap(), request);
        }
        for (field, value) in [
            ("background", Value::Null),
            ("owner", json!(0)),
            ("locked", json!(false)),
            ("priority", json!(1)),
        ] {
            let mut invalid = preview.clone();
            invalid["command"][field] = value;
            assert!(serde_json::from_value::<PersonRequest>(invalid.clone()).is_err());
            assert!(serde_json::from_value::<Request>(invalid).is_err());
        }
        let watch = json!({"op":"watch_theme_trial"});
        assert!(serde_json::from_value::<PersonRequest>(watch.clone()).is_ok());
        assert!(serde_json::from_value::<Request>(watch).is_err());
        let lock = json!({"locked":true});
        assert!(serde_json::from_value::<PersonRequest>(lock.clone()).is_err());
        assert!(serde_json::from_value::<Request>(lock).is_err());
    }

    #[test]
    fn a_theme_applied_with_no_background_names_none_and_a_null_one_is_refused() {
        let written = serde_json::to_string(&Request::ApplyTheme {
            id: "nord".into(),
            background: None,
        })
        .unwrap();
        assert!(!written.contains("background"), "{written}");
        assert_eq!(
            serde_json::from_str::<Value>(&written)
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            2
        );
        assert!(
            serde_json::from_value::<Request>(json!({"op": "apply_theme", "id": "nord", "background": null})).is_err()
        );
        assert!(
            serde_json::from_value::<Request>(json!({"op": "apply_theme", "id": "nord", "background": 7})).is_err()
        );
        assert!(serde_json::from_value::<Request>(json!({"op": "apply_theme"})).is_err());
    }

    #[test]
    fn a_launch_with_no_arguments_names_none_and_one_read_without_them_has_none() {
        let launch = Request::Launch {
            desktop: FOOT.into(),
            args: Vec::new(),
            activation_token: None,
        };
        let written = serde_json::to_string(&launch).unwrap();
        assert!(!written.contains("args"), "{written}");
        assert_eq!(
            serde_json::from_value::<Request>(json!({"op": "launch", "desktop": FOOT, "args": []})).unwrap(),
            launch
        );
        assert_eq!(
            serde_json::from_value::<PersonRequest>(json!({"op": "launch", "desktop": FOOT})).unwrap(),
            PersonRequest::Launch {
                desktop: FOOT.into(),
                args: Vec::new(),
            }
        );
    }

    #[test]
    fn a_saved_drawer_place_always_names_its_fraction_and_reads_a_missing_one_as_none() {
        let written = serde_json::to_string(&Request::SaveDrawerPlace {
            fraction: None,
            popped: true,
        })
        .unwrap();
        assert!(written.contains("\"fraction\":null"), "{written}");
        assert_eq!(
            serde_json::from_value::<Request>(json!({"op": "save_drawer_place", "popped": true})).unwrap(),
            Request::SaveDrawerPlace {
                fraction: None,
                popped: true,
            }
        );
        assert!(serde_json::from_value::<Request>(json!({"op": "save_drawer_place", "fraction": 0.4})).is_err());

        let written = serde_json::to_string(&PersonRequest::SaveDrawerPlace {
            fraction: None,
            popped: true,
        })
        .unwrap();
        assert_eq!(written, r#"{"op":"save_drawer_place","fraction":null,"popped":true}"#);
        assert_eq!(
            serde_json::from_value::<PersonRequest>(json!({"op": "save_drawer_place", "popped": true})).unwrap(),
            PersonRequest::SaveDrawerPlace {
                fraction: None,
                popped: true,
            }
        );
        assert!(serde_json::from_value::<PersonRequest>(json!({"op": "save_drawer_place", "fraction": 0.4})).is_err());
    }

    #[test]
    fn a_saved_drawer_place_reads_the_same_with_its_fraction_null_or_left_out() {
        use crate::lever::DrawerPlace;
        for popped in [false, true] {
            let null = format!(r#"{{"fraction":null,"popped":{popped}}}"#);
            let left_out = format!(r#"{{"popped":{popped}}}"#);
            let place = DrawerPlace { fraction: None, popped };
            for file in [&null, &left_out] {
                assert_eq!(DrawerPlace::from_slice_lenient(file.as_bytes()), Some(place), "{file}");
                assert_eq!(
                    DrawerPlace::from_value(&serde_json::from_str(file).unwrap()),
                    place,
                    "{file}"
                );
                assert_eq!(serde_json::from_str::<DrawerPlace>(file).unwrap(), place, "{file}");
                let reply: Reply<SavedDrawerPlace> =
                    serde_json::from_str(&format!(r#"{{"ok":true,"place":{file}}}"#)).unwrap();
                let Reply::Accepted(SavedDrawerPlace { place: Some(saved) }) = reply else {
                    panic!("{file}");
                };
                assert_eq!(DrawerPlace::from_value(&saved), place, "{file}");
            }
        }
        let wide = DrawerPlace {
            fraction: Some(0.38),
            popped: true,
        };
        let file = r#"{"fraction":0.38,"popped":true}"#;
        assert_eq!(DrawerPlace::from_slice_lenient(file.as_bytes()), Some(wide));
        assert_eq!(serde_json::from_str::<DrawerPlace>(file).unwrap(), wide);
    }

    #[test]
    fn web_links_have_an_unambiguous_host_and_no_embedded_credentials() {
        for (url, host) in [
            ("https://example.org/login?next=account#token", "example.org"),
            ("HTTP://[::1]:8080/a%20b", "[::1]"),
            ("http://localhost?next=/login", "localhost"),
        ] {
            assert_eq!(web_url_host(url), Some(host));
        }
        for url in [
            "file:///tmp/x",
            "javascript:alert(1)",
            "https:///invalid",
            "http://",
            "https://name@example.org/",
            "https://example.org:65536/",
            "https://example.org\\@other.org",
            "http://0x7f000001",
            "http://127.1",
            "https://example.org/%xy",
            "https://example.org/a\nb",
        ] {
            assert_eq!(web_url_host(url), None, "{url}");
        }
    }

    #[test]
    fn a_request_with_an_unknown_field_an_unknown_op_or_a_wrong_type_is_refused() {
        let with_extra = |line: &Value| {
            let mut line = line.clone();
            line["extra"] = json!(true);
            line
        };
        for (_, line) in requests_and_their_lines() {
            let line = with_extra(&line);
            assert!(serde_json::from_value::<Request>(line.clone()).is_err(), "{line}");
        }
        for (_, line) in person_requests_and_their_lines() {
            let line = with_extra(&line);
            assert!(serde_json::from_value::<PersonRequest>(line.clone()).is_err(), "{line}");
        }
        for line in [
            json!({"op": "run", "command": "sh"}),
            json!({"op":"open_folder","folder":{"app":"terminal","path":"/work/Notes"}}),
            json!({"op":"open_folder","folder":{"app":"files","path":"/work/Notes","identity":"1:42","command":"pwd"}}),
            json!({"op":"open_folder","folder":{"app":"editor","path":"/work/Notes","identity":"1:42"}}),
            json!({"desktop": FOOT}),
            json!({"op": "launch", "desktop": FOOT, "uid": 0}),
            json!({"op": "launch", "desktop": 1}),
            json!({"op": "appearance", "path": "/etc/shadow"}),
            json!({"op": "set_volume", "percent": -5}),
            json!({"op": "set_brightness", "percent": "50"}),
            json!({"op": "set_text_size"}),
            json!({"op": "set_text_size", "px": "16"}),
            json!({"op": "set_text_size", "px": 256}),
            json!({"op": "set_text_size", "px": 16, "display": "DP-1"}),
            json!({"op": "set_wifi_power", "powered": "yes"}),
            json!({"op": "power", "action": "rm -rf /"}),
            json!({"op": "power", "action": "Suspend"}),
            json!("appearance"),
        ] {
            assert!(serde_json::from_value::<Request>(line.clone()).is_err(), "{line}");
        }
    }

    #[test]
    fn both_sockets_require_a_folder_object_with_a_saved_identity() {
        for folder in [
            json!(["terminal", "/work/Notes", "1:42"]),
            json!({"app":"files","path":"/work/Notes","identity":""}),
            json!({"app":"terminal","path":"/work/Notes","identity":null}),
        ] {
            let line = json!({"op":"open_folder","folder":folder});
            assert!(serde_json::from_value::<Request>(line.clone()).is_err());
            assert!(serde_json::from_value::<PersonRequest>(line).is_err());
        }
    }

    #[test]
    fn the_persons_socket_shares_only_launches_drawer_place_and_theme_trials_with_the_shell() {
        for (request, mut line) in requests_and_their_lines() {
            line.as_object_mut().unwrap().remove("activation_token");
            let read = serde_json::from_value::<PersonRequest>(line.clone());
            assert_eq!(
                read.is_ok(),
                matches!(
                    request,
                    Request::Launch { .. }
                        | Request::InspectViewer { .. }
                        | Request::OpenFolder { .. }
                        | Request::SaveDrawerPlace { .. }
                        | Request::ThemeTrial { .. }
                ),
                "{line}"
            );
        }
    }

    #[test]
    fn only_the_shells_launches_carry_an_activation_token_and_a_bad_one_refuses_the_launch() {
        for mut line in [
            json!({"op": "launch", "desktop": FOOT}),
            json!({"op": "launch_action", "desktop": FOOT, "action": "new"}),
            json!({"op": "open_terminal"}),
            json!({"op": "open_browser"}),
            json!({"op": "open_folder", "folder": selected_folder()}),
        ] {
            assert!(serde_json::from_value::<Request>(line.clone()).is_ok(), "{line}");
            line["activation_token"] = json!(TOKEN);
            assert!(serde_json::from_value::<Request>(line.clone()).is_ok(), "{line}");
            assert!(serde_json::from_value::<PersonRequest>(line.clone()).is_err(), "{line}");
            for bad in [Value::Null, json!(""), json!("a b"), json!(7)] {
                line["activation_token"] = bad;
                assert!(serde_json::from_value::<Request>(line.clone()).is_err(), "{line}");
            }
        }
    }

    #[test]
    fn a_power_act_is_written_as_its_word() {
        for (action, word, line) in [
            (PowerAct::Sleep, "suspend", r#"{"op":"power","action":"suspend"}"#),
            (PowerAct::Restart, "reboot", r#"{"op":"power","action":"reboot"}"#),
            (PowerAct::Off, "poweroff", r#"{"op":"power","action":"poweroff"}"#),
        ] {
            assert_eq!(power_word(action), word);
            let request = Request::Power { action };
            assert_eq!(serde_json::to_string(&request).unwrap(), line);
            assert_eq!(
                serde_json::to_value(&request).unwrap(),
                json!({"op": "power", "action": word})
            );
            assert_eq!(serde_json::from_str::<Request>(line).unwrap(), request);
            assert_eq!(
                serde_json::from_value::<Request>(json!({"op": "power", "action": word})).unwrap(),
                request
            );
            assert_eq!(
                serde_json::from_value::<Request>(json!({"op": "power", "action": {word: null}})).unwrap(),
                request
            );
            let name = action.name();
            assert_ne!(name, word);
            assert_eq!(
                serde_json::from_value::<Request>(json!({"op": "power", "action": name}))
                    .unwrap_err()
                    .to_string(),
                format!("unknown variant `{name}`, expected one of `suspend`, `reboot`, `poweroff`")
            );
        }
        for (action, refusal) in [
            (json!(0), "invalid type: integer `0`, expected string or map"),
            (json!(null), "invalid type: null, expected string or map"),
            (json!({"suspend": 1}), "invalid type: integer `1`, expected unit"),
            (json!({}), "invalid value: map, expected map with a single key"),
            (
                json!("Suspend"),
                "unknown variant `Suspend`, expected one of `suspend`, `reboot`, `poweroff`",
            ),
        ] {
            assert_eq!(
                serde_json::from_value::<Request>(json!({"op": "power", "action": action}))
                    .unwrap_err()
                    .to_string(),
                refusal
            );
        }
    }

    #[test]
    fn trial_sockets_respect_an_empty_override_and_an_isolated_config_directory() {
        let resolve = |path: Option<&str>, account| {
            trial_socket_in(path.map(OsString::from), Some("/run/example".into()), 42, || account)
        };
        assert_eq!(resolve(None, false), None);
        assert_eq!(
            resolve(None, true),
            Some(PathBuf::from("/run/example/crowbar-launcher/socket"))
        );
        for account in [false, true] {
            assert_eq!(resolve(Some(""), account), None);
            assert_eq!(
                resolve(Some("/tmp/example.sock"), account),
                Some(PathBuf::from("/tmp/example.sock"))
            );
        }
    }

    #[test]
    fn each_socket_is_where_the_launcher_service_binds_it() {
        assert_eq!(SHELL_SOCKET, "/run/crowbar-launch/socket");
        assert_eq!(SOCKET_ENV, "CROWBAR_LAUNCH_SOCKET");
        assert_eq!(
            person_socket(1003),
            PathBuf::from("/run/user/1003/crowbar-launcher/socket")
        );
    }

    #[test]
    fn a_callers_socket_is_the_one_named_then_the_runtime_directorys_then_the_accounts() {
        let named = Some(OsString::from("/tmp/elsewhere/socket"));
        let runtime = Some(OsString::from("/run/user/1003"));
        assert_eq!(
            socket_for_caller(named.clone(), runtime.clone(), 1000),
            PathBuf::from("/tmp/elsewhere/socket")
        );
        assert_eq!(
            socket_for_caller(named, None, 1000),
            PathBuf::from("/tmp/elsewhere/socket")
        );
        for unset in [None, Some(OsString::new())] {
            assert_eq!(
                socket_for_caller(unset.clone(), runtime.clone(), 1000),
                person_socket(1003)
            );
            assert_eq!(
                socket_for_caller(unset.clone(), Some(OsString::from("/tmp/runtime")), 1000),
                PathBuf::from("/tmp/runtime/crowbar-launcher/socket")
            );
            assert_eq!(socket_for_caller(unset.clone(), None, 1000), person_socket(1000));
            assert_eq!(
                socket_for_caller(unset, Some(OsString::new()), 1000),
                person_socket(1000)
            );
        }
    }

    #[test]
    fn the_limits_are_the_ones_both_ends_held_before_they_shared_them() {
        assert_eq!(MAX_SHELL_REQUEST_BYTES, 4096);
        assert_eq!(MAX_PERSON_REQUEST_BYTES, 64 * 1024);
        assert_eq!(MAX_REPLY_BYTES, 65_537);
        assert_eq!(MAX_APPEARANCE_REPLY_BYTES, 524_288);
        assert_eq!(MAX_APPEARANCE_EVENT_BYTES, 192);
        assert_eq!(MAX_ENTRIES_REPLY_BYTES, 4_194_304);
        assert_eq!(ICON_EDGE, 48);
        assert_eq!(MAX_LAUNCH_ARGS, 64);
        assert_eq!(MAX_LAUNCH_ARG_BYTES, 4096);
        assert_eq!(LAUNCH_TIMEOUT, Duration::from_secs(8));
        assert_eq!(MAX_DOCK_PINS, 32);
    }

    #[test]
    fn the_sign_in_desktop_entry_is_the_one_base_installs() {
        assert_eq!(
            AGENT_SIGN_IN_DESKTOP,
            "/usr/share/applications/com.crowbaros.AgentSignIn.desktop"
        );
    }

    #[test]
    fn only_the_shell_can_request_a_clone_with_the_two_reviewed_fields() {
        let mut args = GitCloneArgs {
            remote: "/work/Books.git".into(),
            destination: "/home/alex/Reading".into(),
        };
        let request = args.shell_request().unwrap();
        let debug = format!("{request:?}");
        assert!(!debug.contains("Books") && !debug.contains("Reading"));
        let wire = serde_json::to_value(&request).unwrap();
        assert!(serde_json::from_value::<PersonRequest>(wire.clone()).is_err());
        for invalid in [
            json!({"remote":args.remote}),
            json!({"destination":args.destination}),
            json!({"remote":args.remote,"destination":args.destination,"options":[]}),
            json!([args.remote, args.destination]),
        ] {
            let mut line = wire.clone();
            line["args"] = invalid;
            assert!(serde_json::from_value::<Request>(line).is_err());
        }
        let remaining = MAX_SHELL_REQUEST_BYTES - 1 - serde_json::to_vec(&wire).unwrap().len();
        args.remote.push_str(&"a".repeat(remaining));
        assert!(args.shell_request().is_some());
        args.destination.push('"');
        assert!(args.shell_request().is_none());
    }

    #[test]
    fn spelling_changes_carry_one_private_edit_and_never_a_draft() {
        let edit = Request::ChangeSpelling {
            edit: SpellingEdit::Remove("Northwind".into()),
        };
        let mut wire = serde_json::to_value(&edit).unwrap();
        assert_eq!(wire, json!({"op":"change_spelling","edit":{"remove":"Northwind"}}));
        assert!(!format!("{edit:?}").contains("Northwind"));
        assert!(serde_json::from_value::<PersonRequest>(wire.clone()).is_err());
        wire["draft"] = json!("Text");
        assert!(serde_json::from_value::<Request>(wire).is_err());
        let both = json!({"op":"change_spelling","edit":{"add":"First","remove":"Second"}});
        assert!(serde_json::from_value::<Request>(both).is_err());
        let saved = SpellingSnapshot {
            enabled: true,
            words: vec!["a".repeat(64 * 1024)],
        };
        assert!(serde_json::to_vec(&Reply::Accepted(saved)).unwrap().len() < MAX_SPELLING_REPLY_BYTES);
    }

    #[test]
    fn a_time_format_has_one_name_everywhere_and_travels_whole_to_the_shell_alone() {
        let watch = json!({"op":"watch_time_format"});
        assert!(serde_json::from_value::<PersonRequest>(watch).is_err());
        for format in TimeFormat::ALL {
            assert_eq!(serde_json::to_value(format).unwrap(), json!(format.name()));
            let reply = Reply::Accepted(TimeFormatSnapshot { format });
            let line = serde_json::to_vec(&reply).unwrap();
            assert!(line.len() < MAX_TIME_FORMAT_REPLY_BYTES);
            assert_eq!(
                serde_json::from_slice::<Value>(&line).unwrap(),
                json!({"ok":true,"format":format.name()})
            );
        }
        assert_eq!(TimeFormat::default(), TimeFormat::TwelveHour);
    }

    #[test]
    fn how_many_updates_are_ready_travels_to_the_shell_alone_and_says_nothing_else() {
        let watch = json!({"op":"watch_updates"});
        assert!(serde_json::from_value::<PersonRequest>(watch).is_err());
        let line = serde_json::to_vec(&Reply::Accepted(UpdatesSnapshot { ready: u32::MAX })).unwrap();
        assert!(line.len() < MAX_UPDATES_REPLY_BYTES);
        assert_eq!(
            serde_json::from_slice::<Value>(&line).unwrap(),
            json!({"ok":true,"ready":u32::MAX})
        );
    }

    #[test]
    fn zero_arg_requests_use_struct_variants_and_reject_extra_fields() {
        for op in [
            "cycle_background",
            "browse_themes",
            "reset_appearance",
            "appearance",
            "watch_appearance",
            "watch_spelling",
            "watch_time_format",
            "watch_updates",
            "input_preferences",
            "power_preferences",
            "drawer_place",
            "dock_pins",
            "launcher_usage",
            "launcher_entries",
            "watch_launcher_entries",
            "quick_status",
            "toggle_mute",
            "toggle_mic_mute",
        ] {
            let err = serde_json::from_value::<Request>(json!({ "op": op, "extra": true }));
            assert!(err.is_err(), "{op} must reject unknown fields");
        }

        let src = include_str!("launcher.rs");
        for enum_head in ["enum Request {", "enum PersonRequest {"] {
            let body = src.split_once(enum_head).unwrap().1;
            let mut depth = 1usize;
            let mut prev_non_ws = '{';
            let mut chars = body.chars().peekable();
            while let Some(c) = chars.next() {
                if c == '/' && chars.peek() == Some(&'/') {
                    for nc in chars.by_ref() {
                        if nc == '\n' {
                            break;
                        }
                    }
                    continue;
                }
                if c == '"' {
                    while let Some(sc) = chars.next() {
                        if sc == '\\' {
                            let _ = chars.next();
                        } else if sc == '"' {
                            break;
                        }
                    }
                    prev_non_ws = '"';
                    continue;
                }
                if c == '#' && chars.peek() == Some(&'[') {
                    chars.next();
                    let mut bracket = 1usize;
                    while let Some(ac) = chars.next() {
                        if ac == '"' {
                            while let Some(sc) = chars.next() {
                                if sc == '\\' {
                                    let _ = chars.next();
                                } else if sc == '"' {
                                    break;
                                }
                            }
                        } else if ac == '[' {
                            bracket += 1;
                        } else if ac == ']' {
                            bracket -= 1;
                            if bracket == 0 {
                                break;
                            }
                        }
                    }
                    continue;
                }
                match c {
                    '{' => {
                        depth += 1;
                        prev_non_ws = '{';
                    }
                    '}' => {
                        assert!(
                            !(depth == 1 && prev_non_ws != '{' && prev_non_ws != ',' && prev_non_ws != '}'),
                            "{enum_head} contains a non-struct variant"
                        );
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        prev_non_ws = '}';
                    }
                    ',' if depth == 1 => {
                        assert_eq!(
                            prev_non_ws, '}',
                            "{enum_head} variants must use struct syntax `{{}}` so serde deny_unknown_fields applies"
                        );
                        prev_non_ws = ',';
                    }
                    c if !c.is_whitespace() => prev_non_ws = c,
                    _ => {}
                }
            }
            assert_eq!(depth, 0);
        }
    }

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    struct Header {
        revision: String,
        width: u32,
        height: u32,
    }

    fn header() -> Header {
        Header {
            revision: REVISION.into(),
            width: 2,
            height: 1,
        }
    }

    fn accepted<T: Serialize>(body: T) -> Value {
        Reply::Accepted(body).to_value()
    }

    fn read<T: DeserializeOwned>(reply: Value) -> Result<Reply<T>, String> {
        serde_json::from_value(reply).map_err(|error| error.to_string())
    }

    fn audio() -> AudioStatus {
        AudioStatus::available(70, false, "Studio Monitors".into(), true, true)
    }

    fn wifi() -> WifiStatus {
        WifiStatus::available(true, Some("StudioWifi".into()), "/net/connman/iwd/0/3".into())
    }

    fn bluetooth() -> BluetoothStatus {
        BluetoothStatus::available(false, "/org/bluez/hci0".into())
    }

    fn brightness() -> BrightnessStatus {
        BrightnessStatus::available(50, "amdgpu_bl0".into())
    }

    fn entries() -> LauncherEntries {
        LauncherEntries {
            entries: vec![
                PersonEntry::unlisted("gone.desktop".into()),
                PersonEntry::listed(
                    "mine.desktop".into(),
                    "/home/alex/.local/share/applications/mine.desktop".into(),
                    "[Desktop Entry]\n".into(),
                ),
            ],
            icons: BTreeMap::from([(
                "mine".to_string(),
                WireIcon {
                    width: 48,
                    height: 48,
                    rgba: "AAAA".into(),
                },
            )]),
            offers: vec![AppOffer {
                name: "zed".into(),
                title: "Zed".into(),
                line: "Fast code editor".into(),
                words: "ide programming".into(),
                icon: "catalog:zed".into(),
                plate: true,
            }],
            removable: vec!["mine.desktop".into()],
            omitted: 2,
            deferred: 1,
        }
    }

    #[test]
    fn every_reply_is_written_as_the_launcher_service_wrote_it_by_hand() {
        let saved = json!({"schema_version": 1, "layout": "gb"});
        for (written, line) in [
            (accepted(Done {}), json!({"ok": true})),
            (
                accepted(GitCloneReply {
                    identity: crate::lever::DirectoryIdentity("2:8:42".into()),
                }),
                json!({"ok":true,"identity":"2:8:42"}),
            ),
            (
                accepted(AppearanceChanged {
                    sequence: 5,
                    revision: Some(42),
                    icon_packs: 7,
                    fonts: 9,
                }),
                json!({"ok": true, "sequence": 5, "revision": 42, "icon_packs": 7, "fonts": 9}),
            ),
            (
                accepted(AppearanceChanged {
                    sequence: 6,
                    revision: None,
                    icon_packs: 0,
                    fonts: 0,
                }),
                json!({"ok": true, "sequence": 6, "revision": null, "icon_packs": 0, "fonts": 0}),
            ),
            (
                accepted(ThemeApplied {
                    theme_id: "nord".into(),
                    revision: 42,
                    notice: None,
                }),
                json!({"ok": true, "theme_id": "nord", "revision": 42}),
            ),
            (
                Reply::<Done>::refused("Theme not found.").to_value(),
                json!({"ok": false, "error": "Theme not found."}),
            ),
            (
                accepted(AppearanceSnapshot {
                    trial_sequence: None,
                    requires_receipt: false,
                    revision: 7,
                    preferences: json!({"theme":"dark"}),
                    catalog: Themes {
                        active: json!({"theme_id": "nord", "background_path": null}),
                        active_in_catalog: true,
                        themes: vec![json!({"id": "nord"}), json!({"id": "fixture"})],
                        shipped_backgrounds: vec![],
                        original_family: None,
                        lock_original_family: None,
                    },
                    wallpaper: Some(header()),
                    lock_wallpaper: None,
                }),
                json!({
                    "ok": true,
                    "revision": 7,
                    "preferences": {"theme":"dark"},
                    "wallpaper": {"revision": REVISION, "width": 2, "height": 1},
                    "active": {"theme_id": "nord", "background_path": null},
                    "active_in_catalog": true,
                    "themes": [{"id": "nord"}, {"id": "fixture"}],
                }),
            ),
            (
                accepted(SavedPreferences {
                    preferences: Some(saved.clone()),
                }),
                json!({"ok": true, "preferences": saved}),
            ),
            (
                accepted(SavedPreferences { preferences: None }),
                json!({"ok": true, "preferences": null}),
            ),
            (
                accepted(WallpaperPixels {
                    bytes: 40,
                    original: None,
                }),
                json!({"ok": true, "bytes": 40}),
            ),
            (
                accepted(FontFiles {
                    bytes: vec![40, 2],
                    unusable: false,
                }),
                json!({"ok": true, "bytes": [40, 2]}),
            ),
            (
                accepted(FontFiles {
                    bytes: Vec::new(),
                    unusable: true,
                }),
                json!({"ok": true, "bytes": [], "unusable": true}),
            ),
            (
                accepted(SavedDrawerPlace {
                    place: Some(json!({"fraction": null, "popped": true})),
                }),
                json!({"ok": true, "place": {"fraction": null, "popped": true}}),
            ),
            (
                accepted(SavedDrawerPlace { place: None }),
                json!({"ok": true, "place": null}),
            ),
            (
                accepted(SavedDockPins {
                    pins: Some(json!({"pins": ["foot.desktop"]})),
                }),
                json!({"ok": true, "pins": {"pins": ["foot.desktop"]}}),
            ),
            (
                accepted(SavedDockPins { pins: None }),
                json!({"ok": true, "pins": null}),
            ),
            (
                accepted(entries()),
                json!({
                    "ok": true,
                    "entries": [
                        {"id": "gone.desktop", "hidden": true},
                        {
                            "id": "mine.desktop",
                            "path": "/home/alex/.local/share/applications/mine.desktop",
                            "text": "[Desktop Entry]\n",
                        },
                    ],
                    "icons": {"mine": {"width": 48, "height": 48, "rgba": "AAAA"}},
                    "offers": [{
                        "name": "zed",
                        "title": "Zed",
                        "line": "Fast code editor",
                        "words": "ide programming",
                        "icon": "catalog:zed",
                        "plate": true,
                    }],
                    "removable": ["mine.desktop"],
                    "omitted": 2,
                    "deferred": 1,
                }),
            ),
            (
                accepted(LauncherEntries::default()),
                json!({
                    "ok": true, "entries": [], "icons": {}, "offers": [], "removable": [],
                    "omitted": 0, "deferred": 0,
                }),
            ),
            (
                accepted(RecordingFound { missing: true }),
                json!({"ok": true, "missing": true}),
            ),
            (
                accepted(RecordingRead {
                    missing: false,
                    stills: crate::viewer::Stills {
                        duration_ms: Some(4200),
                        stills: vec![],
                    },
                }),
                json!({"ok": true, "missing": false, "duration_ms": 4200, "stills": []}),
            ),
            (
                accepted(ScreenshotSaved {
                    name: "screenshot-20261204-132244.png".into(),
                }),
                json!({"ok": true, "name": "screenshot-20261204-132244.png"}),
            ),
            (
                accepted(QuickStatus {
                    audio: audio(),
                    wifi: wifi(),
                    bluetooth: bluetooth(),
                    brightness: brightness(),
                }),
                json!({
                    "ok": true,
                    "audio": {
                        "available": true,
                        "volume": 70,
                        "muted": false,
                        "sink_name": "Studio Monitors",
                        "mic_available": true,
                        "mic_muted": true,
                    },
                    "wifi": {
                        "available": true,
                        "powered": true,
                        "ssid": "StudioWifi",
                        "device_path": "/net/connman/iwd/0/3",
                    },
                    "bluetooth": {"available": true, "powered": false, "adapter_path": "/org/bluez/hci0"},
                    "brightness": {"available": true, "percent": 50, "device": "amdgpu_bl0"},
                }),
            ),
            (
                accepted(QuickStatus {
                    audio: AudioStatus::unavailable(),
                    wifi: WifiStatus::unavailable(),
                    bluetooth: BluetoothStatus::unavailable(),
                    brightness: BrightnessStatus::unavailable(),
                }),
                json!({
                    "ok": true,
                    "audio": {"available": false},
                    "wifi": {"available": false},
                    "bluetooth": {"available": false},
                    "brightness": {"available": false},
                }),
            ),
            (
                accepted(AudioReply { audio: audio() }),
                json!({"ok": true, "audio": {
                    "available": true,
                    "volume": 70,
                    "muted": false,
                    "sink_name": "Studio Monitors",
                    "mic_available": true,
                    "mic_muted": true,
                }}),
            ),
            (
                accepted(BrightnessReply {
                    brightness: brightness(),
                }),
                json!({"ok": true, "brightness": {"available": true, "percent": 50, "device": "amdgpu_bl0"}}),
            ),
            (
                accepted(WifiReply {
                    wifi: WifiStatus::available(false, None, "/net/connman/iwd/0/3".into()),
                }),
                json!({"ok": true, "wifi": {
                    "available": true,
                    "powered": false,
                    "ssid": null,
                    "device_path": "/net/connman/iwd/0/3",
                }}),
            ),
            (
                accepted(BluetoothReply { bluetooth: bluetooth() }),
                json!({"ok": true, "bluetooth": {"available": true, "powered": false, "adapter_path": "/org/bluez/hci0"}}),
            ),
        ] {
            assert_eq!(written, line);
        }
    }

    #[test]
    fn a_reply_the_launcher_service_writes_is_read_back_as_it_was() {
        fn back<T: Serialize + DeserializeOwned + PartialEq + fmt::Debug>(body: T) {
            let line = serde_json::to_string(&Reply::Accepted(&body)).unwrap();
            assert_eq!(serde_json::from_str::<Reply<T>>(&line).unwrap(), Reply::Accepted(body));
        }
        back(Done {});
        back(GitCloneReply {
            identity: crate::lever::DirectoryIdentity("2:8".into()),
        });
        assert!(read::<GitCloneReply>(json!({"ok":true})).is_err());
        for revision in [None, Some(0), Some(u64::MAX)] {
            let event = AppearanceChanged {
                sequence: u64::MAX,
                revision,
                icon_packs: u64::MAX,
                fonts: u64::MAX,
            };
            assert!(accepted(event).to_string().len() < MAX_APPEARANCE_EVENT_BYTES);
            back(event);
        }
        assert!(read::<AppearanceChanged>(json!({"ok": true, "sequence": 2})).is_err());
        assert!(read::<AppearanceChanged>(json!({"ok": true, "revision": 12})).is_err());
        for wallpaper in [None, Some(header())] {
            back(AppearanceSnapshot {
                trial_sequence: Some(4),
                requires_receipt: true,
                revision: 2,
                preferences: json!({"theme": "dark"}),
                catalog: Themes {
                    active: json!({"theme_id": "nord"}),
                    active_in_catalog: true,
                    themes: vec![json!({"id": "nord"})],
                    shipped_backgrounds: vec!["signal-feather.png".into()],
                    original_family: Some("ember".into()),
                    lock_original_family: Some("glacier".into()),
                },
                wallpaper,
                lock_wallpaper: Some(header()),
            });
        }
        back(ThemeApplied {
            theme_id: "nord".into(),
            revision: 42,
            notice: Some("Theme applied. Check the personal configuration.".into()),
        });
        back(SavedPreferences {
            preferences: Some(json!({"layout": "gb"})),
        });
        back(SavedPreferences { preferences: None });
        back(FontFiles::default());
        assert!(
            serde_json::to_string(&accepted(FontFiles {
                bytes: vec![u64::MAX; MAX_FONT_FILES],
                unusable: true,
            }))
            .is_ok_and(|line| line.len() < MAX_FONT_HEADER_BYTES)
        );
        back(WallpaperPixels {
            bytes: 40,
            original: None,
        });
        back(WallpaperPixels {
            original: Some(OriginalArtwork {
                family: "ember".into(),
                theme_id: "ember-daylight".into(),
                file: "ash-isle.webp".into(),
            }),
            bytes: 40,
        });
        back(SavedDrawerPlace {
            place: Some(json!({"fraction": 0.5, "popped": false})),
        });
        back(SavedDockPins { pins: None });
        back(LauncherUsage::default());
        back(entries());
        back(ScreenshotSaved {
            name: "screenshot-20261204-132244.png".into(),
        });
        back(QuickStatus {
            audio: audio(),
            wifi: wifi(),
            bluetooth: bluetooth(),
            brightness: brightness(),
        });
        back(QuickStatus::default());
        back(AudioReply { audio: audio() });
        back(BrightnessReply {
            brightness: brightness(),
        });
        back(WifiReply { wifi: wifi() });
        back(BluetoothReply { bluetooth: bluetooth() });
        assert_eq!(
            read::<Done>(Reply::<Done>::refused("Theme not found.").to_value()),
            Ok(Reply::refused("Theme not found."))
        );
    }

    #[test]
    fn a_reply_is_accepted_only_when_its_ok_is_true_and_a_refusal_keeps_whatever_error_it_held() {
        for (reply, error) in [
            (json!({"ok": false, "error": "no"}), json!("no")),
            (json!({"ok": false, "error": {"code": 5}}), json!({"code": 5})),
            (json!({"ok": false}), Value::Null),
            (json!({"error": "no"}), json!("no")),
            (json!({"ok": "true", "audio": {"available": true}}), Value::Null),
            (json!({"ok": 1, "error": 5}), json!(5)),
            (json!({"ok": null}), Value::Null),
            (json!([true]), Value::Null),
            (json!(["ok", true]), Value::Null),
            (json!("ok"), Value::Null),
            (json!(true), Value::Null),
            (Value::Null, Value::Null),
        ] {
            assert_eq!(read::<AudioReply>(reply.clone()), Ok(Reply::Refused(error)), "{reply}");
        }
        assert_eq!(
            read::<Done>(json!({"ok": true, "error": "kept out"})),
            Ok(Reply::Accepted(Done {}))
        );
        assert_eq!(
            read::<Done>(json!({"ok": true, "name": 7, "more": []})),
            Ok(Reply::Accepted(Done {}))
        );
    }

    #[test]
    fn a_status_part_reads_what_is_of_its_type_and_takes_the_rest_as_none() {
        let status_of = |reply: Value| match read::<QuickStatus>(reply) {
            Ok(Reply::Accepted(status)) => status,
            other => panic!("{other:?}"),
        };
        assert_eq!(status_of(json!({"ok": true})), QuickStatus::default());
        assert_eq!(
            status_of(json!({"ok": true, "audio": null, "wifi": [], "bluetooth": "on", "brightness": 80})),
            QuickStatus::default()
        );
        assert_eq!(
            status_of(json!({
                "ok": true,
                "audio": [true, 70, false, "Speakers", true, true],
                "wifi": [true, true, "StudioWifi", "/net/connman/iwd/0/3"],
                "bluetooth": [true, true, "/org/bluez/hci0"],
                "brightness": [true, 80, "amdgpu_bl0"],
            })),
            QuickStatus::default()
        );
        assert_eq!(
            status_of(json!({
                "ok": true,
                "audio": {
                    "available": true, "volume": "loud", "muted": 1, "sink_name": 7,
                    "mic_available": null, "mic_muted": "no", "balance": 0.5,
                },
                "wifi": {"available": "yes", "powered": true, "ssid": 7, "device_path": 3},
                "bluetooth": {"available": true, "powered": 1, "adapter_path": null},
                "brightness": {"available": true, "percent": 70.5, "device": 9},
                "battery": {"available": false},
            })),
            QuickStatus {
                audio: AudioStatus {
                    available: true,
                    ..Default::default()
                },
                wifi: WifiStatus {
                    powered: Some(true),
                    ..Default::default()
                },
                bluetooth: BluetoothStatus {
                    available: true,
                    ..Default::default()
                },
                brightness: BrightnessStatus {
                    available: true,
                    ..Default::default()
                },
            }
        );
        let status = status_of(json!({
            "ok": true,
            "audio": {"available": true, "volume": 4_294_967_297_u64, "mic_muted": true},
            "wifi": {"available": true, "ssid": null},
            "brightness": {"available": true, "percent": -3},
        }));
        assert_eq!(status.audio.volume, Some(4_294_967_297));
        assert_eq!(status.audio.mic_muted, Some(true));
        assert_eq!(status.audio.muted, None);
        assert_eq!(status.wifi.ssid, None);
        assert_eq!(status.brightness.percent, None);
        assert_eq!(
            read::<AudioReply>(json!({"ok": true})),
            Ok(Reply::Accepted(AudioReply::default()))
        );
        assert_eq!(
            read::<WifiReply>(json!({"ok": true, "wifi": 7})),
            Ok(Reply::Accepted(WifiReply::default()))
        );
    }

    #[test]
    fn a_field_left_out_a_null_and_a_value_are_told_apart_where_the_shell_tells_them_apart() {
        let on_no_network = serde_json::to_value(WifiStatus::available(true, None, "/net/connman/iwd/0/3".into()))
            .unwrap()
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(on_no_network.get("ssid"), Some(&Value::Null));
        let no_adapter = serde_json::to_value(WifiStatus::unavailable()).unwrap();
        assert_eq!(no_adapter, json!({"available": false}));

        type Snapshot = AppearanceSnapshot<Value, Themes<Value, Value>, Header>;
        let mut reply = json!({"ok":true, "revision":2, "preferences":{}, "active":{}, "themes":[]});
        assert_eq!(
            read::<Snapshot>(reply.clone()),
            Err("missing field `wallpaper`".to_string())
        );
        reply["wallpaper"] = Value::Null;
        assert!(matches!(
            read::<Snapshot>(reply.clone()),
            Ok(Reply::Accepted(AppearanceSnapshot { wallpaper: None, .. }))
        ));
        reply["wallpaper"] = json!({"revision": REVISION, "width": 2});
        assert_eq!(
            read::<Snapshot>(reply.clone()),
            Err("missing field `height`".to_string())
        );
        reply["wallpaper"] = json!(5);
        assert_eq!(
            read::<Snapshot>(reply),
            Err("invalid type: integer `5`, expected struct Header".to_string())
        );

        assert!(read::<WallpaperPixels>(json!({"ok": true})).is_err());
        assert_eq!(
            read::<WallpaperPixels>(json!({"ok": true, "bytes": 40, "original": {}})),
            Ok(Reply::Accepted(WallpaperPixels {
                bytes: 40,
                original: None
            }))
        );

        for (reply, place) in [
            (json!({"ok": true}), None),
            (json!({"ok": true, "place": null}), None),
            (
                json!({"ok": true, "place": {"fraction": null, "popped": true}}),
                Some(json!({"fraction": null, "popped": true})),
            ),
            (json!({"ok": true, "place": 7}), Some(json!(7))),
        ] {
            assert_eq!(
                read::<SavedDrawerPlace>(reply.clone()),
                Ok(Reply::Accepted(SavedDrawerPlace { place })),
                "{reply}"
            );
        }
        assert_eq!(
            read::<SavedPreferences>(json!({"ok": true})),
            Ok(Reply::Accepted(SavedPreferences { preferences: None }))
        );
        assert_eq!(
            read::<SavedDockPins>(json!({"ok": true, "pins": "foot.desktop"})),
            Ok(Reply::Accepted(SavedDockPins {
                pins: Some(json!("foot.desktop")),
            }))
        );
        assert_eq!(
            read::<ScreenshotSaved>(json!({"ok": true, "name": 7})),
            Ok(Reply::Accepted(ScreenshotSaved::default()))
        );
    }

    #[test]
    fn launcher_entries_and_themes_are_refused_where_a_reply_lacks_what_they_need() {
        type Catalog = Themes<Value, Value>;
        for (reply, error) in [
            (json!({"ok": true, "icons": {}}), "missing field `entries`"),
            (json!({"ok": true, "entries": []}), "missing field `icons`"),
            (
                json!({"ok": true, "entries": [{"hidden": true}], "icons": {}}),
                "missing field `id`",
            ),
            (
                json!({"ok": true, "entries": [7], "icons": {}}),
                "invalid type: integer `7`, expected struct PersonEntry",
            ),
            (
                json!({"ok": true, "entries": [], "icons": {"a": {"width": 48, "height": 48}}}),
                "missing field `rgba`",
            ),
            (
                json!({"ok": true, "entries": [], "icons": {"a": {"width": -1, "height": 48, "rgba": ""}}}),
                "invalid value: integer `-1`, expected usize",
            ),
            (
                json!({"ok": true, "entries": [], "icons": {"a": 7}}),
                "invalid type: integer `7`, expected struct WireIcon",
            ),
        ] {
            assert_eq!(
                read::<LauncherEntries>(reply.clone()),
                Err(error.to_string()),
                "{reply}"
            );
        }
        assert_eq!(
            read::<LauncherEntries>(json!({
                "ok": true,
                "entries": [["a.desktop", "/a", "text", true], {"id": "b.desktop", "more": 1}],
                "icons": {"a": [48, 48, ""]},
                "omitted": "none",
            })),
            Ok(Reply::Accepted(LauncherEntries {
                entries: vec![
                    PersonEntry {
                        id: "a.desktop".into(),
                        path: "/a".into(),
                        text: "text".into(),
                        hidden: true,
                    },
                    PersonEntry {
                        id: "b.desktop".into(),
                        ..Default::default()
                    },
                ],
                icons: BTreeMap::from([(
                    "a".to_string(),
                    WireIcon {
                        width: 48,
                        height: 48,
                        rgba: String::new(),
                    }
                )]),
                ..Default::default()
            }))
        );
        assert_eq!(
            read::<Catalog>(json!({"ok": true, "themes": []})),
            Err("missing field `active`".to_string())
        );
        assert_eq!(
            read::<Catalog>(json!({"ok": true, "active": {}})),
            Err("missing field `themes`".to_string())
        );
    }

    #[test]
    fn a_reply_that_cannot_be_written_as_json_becomes_a_refusal() {
        use std::os::unix::ffi::OsStringExt;
        let entry = PersonEntry::listed(
            "mine.desktop".into(),
            PathBuf::from(OsString::from_vec(vec![b'/', 0xff])),
            "text".into(),
        );
        let reply = accepted(LauncherEntries {
            entries: vec![entry],
            ..Default::default()
        });
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"], "path contains invalid UTF-8 characters");
        assert_eq!(reply.as_object().unwrap().len(), 2);
    }
}
