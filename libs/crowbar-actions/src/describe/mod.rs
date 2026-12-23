// SPDX-License-Identifier: MIT
//! Machine-readable action catalog served by `crowbar describe`.

mod apps_windows;
#[cfg(test)]
mod argument_tests;
mod bluetooth;
mod cursor;
mod default_apps;
mod displays;
mod drafts;
mod export;
mod history;
mod icons;
mod narrow;
mod network;
mod profiles;
mod record;
mod settings;
mod sound;
mod spelling;
mod system;
mod system_copy;
#[cfg(test)]
mod tests;
mod theme;
mod time_format;
mod time_zone;
mod transfer;
mod typography;
mod vendor_apps;
mod viewer;
mod zone_suggestions;

pub use crowbar_protocol::describe::{ActionDescriptor, CatalogDescription, DESCRIPTION_SCHEMA_VERSION};
pub use narrow::describe_only;
use serde_json::{Value, json};
pub use viewer::viewer_usage;

fn theme_id_schema() -> Value {
    json!({
        "type": "string", "minLength": 1, "maxLength": 64, "pattern": "^[a-z0-9]([a-z0-9-]*[a-z0-9])?$",
        "description": "Catalog ID from theme list."
    })
}

/// Exhaustive registry of every OS action offered by `crowbar-actions`.
///
/// Every variant here must have an index in [`Self::index`], an entry in
/// [`Self::ALL`], a descriptor in [`descriptor_for`], and a handler in
/// [`crate::dispatch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionId {
    AppearanceGet,
    AppearanceSet,
    AppsList,
    AppsStart,
    InputGet,
    InputSet,
    PowerGet,
    PowerSet,
    PowerRestart,
    PowerOff,
    PowerSleep,
    SnapshotsList,
    SnapshotsCreate,
    SnapshotsRestore,
    SoftwareSearch,
    SoftwareShow,
    SoftwareInstall,
    SoftwareRemove,
    SoftwareUpdate,
    WindowsList,
    WorkspacesShow,
    WindowsMove,
    WindowsFocus,
    WindowsClose,
    WindowsMinimize,
    WindowsUnminimize,
    ServicesList,
    ServicesShow,
    ServicesStart,
    ServicesStop,
    ServicesRestart,
    VendorAppsList,
    VendorAppsShow,
    VendorAppsSave,
    VendorAppsInstall,
    VendorAppsRemove,
    VendorAppsUpdate,
    VendorAppsCheck,
    DiagnosticsCore,
    ThemeValidate,
    AppearanceSync,
    ThemeList,
    ThemeApply,
    WallpaperSet,
    WallpaperNext,
    AppearanceHistory,
    AppearancePin,
    AppearanceRestore,
    ThemeUndo,
    ThemePreview,
    ThemeCancel,
    AppearanceReset,
    WallpaperPin,
    WallpaperFollow,
    ThemeFavorite,
    AppearanceRemove,
    SpellingGet,
    SpellingSet,
    SpellingAdd,
    SpellingRemove,
    ThemeDrafts,
    ThemeCreate,
    ThemeEdit,
    ThemeSave,
    ThemeExport,
    ThemeSuggest,
    GitClone,
    ThemeArtwork,
    ThemeInstall,
    ThemeDownload,
    ThemeUpdate,
    AppsOpenFolder,
    TransferStatus,
    TransferSet,
    TransferDevices,
    TransferSend,
    ViewerInfo,
    ViewerFrame,
    ViewerPage,
    ViewerText,
    ViewerOpen,
    ViewerCompare,
    ViewerJump,
    IdleArtGet,
    IdleArtSet,
    IdleArtDisable,
    WindowsPlacementGet,
    WindowsPlacementSet,
    WindowsPlacementCapture,
    WindowsPlacementReset,
    DisplaysList,
    DisplaysConfigure,
    DisplaysKeep,
    DisplaysRevert,
    RecordStart,
    RecordStop,
    RecordStatus,
    RecordPause,
    RecordResume,
    RecordDiscard,
    TimeZoneGet,
    TimeZoneList,
    TimeZoneSet,
    ClockStatus,
    TimeFormatGet,
    TimeFormatSet,
    ZoneSuggestionsGet,
    ZoneSuggestionsSet,
    ProfileList,
    ProfileSave,
    ProfileCompare,
    ProfileApply,
    DefaultAppsGet,
    DefaultAppsSet,
    SoundGet,
    SoundSet,
    BluetoothGet,
    BluetoothSet,
    BluetoothScan,
    BluetoothPair,
    BluetoothConnect,
    BluetoothDisconnect,
    BluetoothRemove,
    NetworkGet,
    NetworkSet,
    NetworkScan,
    NetworkConnect,
    NetworkDisconnect,
    NetworkForget,
    SystemCopyCreate,
    SystemCopyList,
    SystemCopyRun,
    SystemCopyChanges,
    SystemCopyDiscard,
    SystemCopyApply,
    SystemCopyUndo,
    SystemCopyApplied,
}

impl ActionId {
    /// Number of actions in [`ActionId`]; kept equal to the highest [`Self::index`] + 1.
    pub const COUNT: usize = 137;

    /// Every action offered by this crate, in canonical display order.
    pub const ALL: &'static [Self] = &[
        Self::AppearanceGet,
        Self::AppearanceSet,
        Self::AppsList,
        Self::AppsStart,
        Self::InputGet,
        Self::InputSet,
        Self::PowerGet,
        Self::PowerSet,
        Self::PowerRestart,
        Self::PowerOff,
        Self::PowerSleep,
        Self::SnapshotsList,
        Self::SnapshotsCreate,
        Self::SnapshotsRestore,
        Self::SoftwareSearch,
        Self::SoftwareShow,
        Self::SoftwareInstall,
        Self::SoftwareRemove,
        Self::SoftwareUpdate,
        Self::WindowsList,
        Self::WorkspacesShow,
        Self::WindowsMove,
        Self::WindowsFocus,
        Self::WindowsClose,
        Self::WindowsMinimize,
        Self::WindowsUnminimize,
        Self::ServicesList,
        Self::ServicesShow,
        Self::ServicesStart,
        Self::ServicesStop,
        Self::ServicesRestart,
        Self::VendorAppsList,
        Self::VendorAppsShow,
        Self::VendorAppsSave,
        Self::VendorAppsInstall,
        Self::VendorAppsRemove,
        Self::VendorAppsUpdate,
        Self::DiagnosticsCore,
        Self::ThemeValidate,
        Self::AppearanceSync,
        Self::ThemeList,
        Self::ThemeApply,
        Self::WallpaperSet,
        Self::WallpaperNext,
        Self::AppearanceHistory,
        Self::AppearancePin,
        Self::AppearanceRestore,
        Self::ThemeUndo,
        Self::ThemePreview,
        Self::ThemeCancel,
        Self::AppearanceReset,
        Self::WallpaperPin,
        Self::WallpaperFollow,
        Self::ThemeFavorite,
        Self::AppearanceRemove,
        Self::SpellingGet,
        Self::SpellingSet,
        Self::SpellingAdd,
        Self::SpellingRemove,
        Self::ThemeDrafts,
        Self::ThemeCreate,
        Self::ThemeEdit,
        Self::ThemeSave,
        Self::ThemeExport,
        Self::ThemeSuggest,
        Self::GitClone,
        Self::ThemeArtwork,
        Self::ThemeInstall,
        Self::ThemeDownload,
        Self::ThemeUpdate,
        Self::AppsOpenFolder,
        Self::TransferStatus,
        Self::TransferSet,
        Self::TransferDevices,
        Self::TransferSend,
        Self::VendorAppsCheck,
        Self::ViewerInfo,
        Self::ViewerFrame,
        Self::ViewerPage,
        Self::ViewerText,
        Self::ViewerOpen,
        Self::ViewerCompare,
        Self::ViewerJump,
        Self::IdleArtGet,
        Self::IdleArtSet,
        Self::IdleArtDisable,
        Self::WindowsPlacementGet,
        Self::WindowsPlacementSet,
        Self::WindowsPlacementCapture,
        Self::WindowsPlacementReset,
        Self::DisplaysList,
        Self::DisplaysConfigure,
        Self::DisplaysKeep,
        Self::DisplaysRevert,
        Self::RecordStart,
        Self::RecordStop,
        Self::RecordStatus,
        Self::RecordPause,
        Self::RecordResume,
        Self::RecordDiscard,
        Self::TimeZoneGet,
        Self::TimeZoneList,
        Self::TimeZoneSet,
        Self::ClockStatus,
        Self::TimeFormatGet,
        Self::TimeFormatSet,
        Self::ZoneSuggestionsGet,
        Self::ZoneSuggestionsSet,
        Self::ProfileList,
        Self::ProfileSave,
        Self::ProfileCompare,
        Self::ProfileApply,
        Self::DefaultAppsGet,
        Self::DefaultAppsSet,
        Self::SoundGet,
        Self::SoundSet,
        Self::BluetoothGet,
        Self::BluetoothSet,
        Self::BluetoothScan,
        Self::BluetoothPair,
        Self::BluetoothConnect,
        Self::BluetoothDisconnect,
        Self::BluetoothRemove,
        Self::NetworkGet,
        Self::NetworkSet,
        Self::NetworkScan,
        Self::NetworkConnect,
        Self::NetworkDisconnect,
        Self::NetworkForget,
        Self::SystemCopyCreate,
        Self::SystemCopyList,
        Self::SystemCopyRun,
        Self::SystemCopyChanges,
        Self::SystemCopyDiscard,
        Self::SystemCopyApply,
        Self::SystemCopyUndo,
        Self::SystemCopyApplied,
    ];

    /// Exhaustive 0-based index for compile-time coverage checks against [`Self::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Self::AppearanceGet => 0,
            Self::AppearanceSet => 1,
            Self::AppsList => 2,
            Self::AppsStart => 3,
            Self::InputGet => 4,
            Self::InputSet => 5,
            Self::PowerGet => 6,
            Self::PowerSet => 7,
            Self::PowerRestart => 8,
            Self::PowerOff => 9,
            Self::PowerSleep => 10,
            Self::SnapshotsList => 11,
            Self::SnapshotsCreate => 12,
            Self::SnapshotsRestore => 13,
            Self::SoftwareSearch => 14,
            Self::SoftwareShow => 15,
            Self::SoftwareInstall => 16,
            Self::SoftwareRemove => 17,
            Self::SoftwareUpdate => 18,
            Self::WindowsList => 19,
            Self::WorkspacesShow => 20,
            Self::WindowsMove => 21,
            Self::WindowsFocus => 22,
            Self::WindowsClose => 23,
            Self::WindowsMinimize => 24,
            Self::WindowsUnminimize => 25,
            Self::ServicesList => 26,
            Self::ServicesShow => 27,
            Self::ServicesStart => 28,
            Self::ServicesStop => 29,
            Self::ServicesRestart => 30,
            Self::VendorAppsList => 31,
            Self::VendorAppsShow => 32,
            Self::VendorAppsSave => 33,
            Self::VendorAppsInstall => 34,
            Self::VendorAppsRemove => 35,
            Self::VendorAppsUpdate => 36,
            Self::DiagnosticsCore => 37,
            Self::ThemeValidate => 38,
            Self::AppearanceSync => 39,
            Self::ThemeList => 40,
            Self::ThemeApply => 41,
            Self::WallpaperSet => 42,
            Self::WallpaperNext => 43,
            Self::AppearanceHistory => 44,
            Self::AppearancePin => 45,
            Self::AppearanceRestore => 46,
            Self::ThemeUndo => 47,
            Self::ThemePreview => 48,
            Self::ThemeCancel => 49,
            Self::AppearanceReset => 50,
            Self::WallpaperPin => 51,
            Self::WallpaperFollow => 52,
            Self::ThemeFavorite => 53,
            Self::AppearanceRemove => 54,
            Self::SpellingGet => 55,
            Self::SpellingSet => 56,
            Self::SpellingAdd => 57,
            Self::SpellingRemove => 58,
            Self::ThemeDrafts => 59,
            Self::ThemeCreate => 60,
            Self::ThemeEdit => 61,
            Self::ThemeSave => 62,
            Self::ThemeExport => 63,
            Self::ThemeSuggest => 64,
            Self::GitClone => 65,
            Self::ThemeArtwork => 66,
            Self::ThemeInstall => 67,
            Self::ThemeDownload => 68,
            Self::ThemeUpdate => 69,
            Self::AppsOpenFolder => 70,
            Self::TransferStatus => 71,
            Self::TransferSet => 72,
            Self::TransferDevices => 73,
            Self::TransferSend => 74,
            Self::VendorAppsCheck => 75,
            Self::ViewerInfo => 76,
            Self::ViewerFrame => 77,
            Self::ViewerPage => 78,
            Self::ViewerText => 79,
            Self::ViewerOpen => 80,
            Self::ViewerCompare => 81,
            Self::ViewerJump => 82,
            Self::IdleArtGet => 83,
            Self::IdleArtSet => 84,
            Self::IdleArtDisable => 85,
            Self::WindowsPlacementGet => 86,
            Self::WindowsPlacementSet => 87,
            Self::WindowsPlacementCapture => 88,
            Self::WindowsPlacementReset => 89,
            Self::DisplaysList => 90,
            Self::DisplaysConfigure => 91,
            Self::DisplaysKeep => 92,
            Self::DisplaysRevert => 93,
            Self::RecordStart => 94,
            Self::RecordStop => 95,
            Self::RecordStatus => 96,
            Self::RecordPause => 97,
            Self::RecordResume => 98,
            Self::RecordDiscard => 99,
            Self::TimeZoneGet => 100,
            Self::TimeZoneList => 101,
            Self::TimeZoneSet => 102,
            Self::ClockStatus => 103,
            Self::TimeFormatGet => 104,
            Self::TimeFormatSet => 105,
            Self::ZoneSuggestionsGet => 106,
            Self::ZoneSuggestionsSet => 107,
            Self::ProfileList => 108,
            Self::ProfileSave => 109,
            Self::ProfileCompare => 110,
            Self::ProfileApply => 111,
            Self::DefaultAppsGet => 112,
            Self::DefaultAppsSet => 113,
            Self::SoundGet => 114,
            Self::SoundSet => 115,
            Self::BluetoothGet => 116,
            Self::BluetoothSet => 117,
            Self::BluetoothScan => 118,
            Self::BluetoothPair => 119,
            Self::BluetoothConnect => 120,
            Self::BluetoothDisconnect => 121,
            Self::BluetoothRemove => 122,
            Self::NetworkGet => 123,
            Self::NetworkSet => 124,
            Self::NetworkScan => 125,
            Self::NetworkConnect => 126,
            Self::NetworkDisconnect => 127,
            Self::NetworkForget => 128,
            Self::SystemCopyCreate => 129,
            Self::SystemCopyList => 130,
            Self::SystemCopyRun => 131,
            Self::SystemCopyChanges => 132,
            Self::SystemCopyDiscard => 133,
            Self::SystemCopyApply => 134,
            Self::SystemCopyUndo => 135,
            Self::SystemCopyApplied => 136,
        }
    }

    /// Whether the act as root this action asks for is not its arguments, so
    /// that [`crate::dispatch::prepare_json`] has to work it out first.
    pub fn is_prepared(self) -> bool {
        matches!(self, Self::SystemCopyApply)
    }

    /// Whether a thread is always refused this action.
    pub fn is_the_persons_alone(self) -> bool {
        matches!(
            self,
            Self::RecordStart
                | Self::RecordStop
                | Self::RecordStatus
                | Self::RecordPause
                | Self::RecordResume
                | Self::RecordDiscard
        )
    }

    pub const fn thing(self) -> &'static str {
        match self {
            Self::AppearanceGet
            | Self::AppearanceSet
            | Self::AppearanceSync
            | Self::AppearanceReset
            | Self::AppearanceHistory
            | Self::AppearancePin
            | Self::AppearanceRestore
            | Self::AppearanceRemove => "appearance",
            Self::AppsList | Self::AppsStart | Self::AppsOpenFolder => "apps",
            Self::DefaultAppsGet | Self::DefaultAppsSet => "default-apps",
            Self::ViewerInfo
            | Self::ViewerFrame
            | Self::ViewerPage
            | Self::ViewerText
            | Self::ViewerOpen
            | Self::ViewerCompare
            | Self::ViewerJump => "viewer",
            Self::GitClone => "git",
            Self::SystemCopyCreate
            | Self::SystemCopyList
            | Self::SystemCopyRun
            | Self::SystemCopyChanges
            | Self::SystemCopyDiscard
            | Self::SystemCopyApply
            | Self::SystemCopyUndo
            | Self::SystemCopyApplied => "system-copy",
            Self::InputGet | Self::InputSet => "input",
            Self::SoundGet | Self::SoundSet => "sound",
            Self::BluetoothGet
            | Self::BluetoothSet
            | Self::BluetoothScan
            | Self::BluetoothPair
            | Self::BluetoothConnect
            | Self::BluetoothDisconnect
            | Self::BluetoothRemove => "bluetooth",
            Self::NetworkGet
            | Self::NetworkSet
            | Self::NetworkScan
            | Self::NetworkConnect
            | Self::NetworkDisconnect
            | Self::NetworkForget => "network",
            Self::DisplaysList | Self::DisplaysConfigure | Self::DisplaysKeep | Self::DisplaysRevert => "displays",
            Self::RecordStart
            | Self::RecordStop
            | Self::RecordStatus
            | Self::RecordPause
            | Self::RecordResume
            | Self::RecordDiscard => "record",
            Self::TimeZoneGet | Self::TimeZoneList | Self::TimeZoneSet => "time-zone",
            Self::ClockStatus => "clock",
            Self::ProfileList | Self::ProfileSave | Self::ProfileCompare | Self::ProfileApply => "profile",
            Self::ZoneSuggestionsGet | Self::ZoneSuggestionsSet => "zone-suggestions",
            Self::SpellingGet | Self::SpellingSet | Self::SpellingAdd | Self::SpellingRemove => "spelling",
            Self::TimeFormatGet | Self::TimeFormatSet => "time-format",
            Self::PowerGet | Self::PowerSet | Self::PowerRestart | Self::PowerOff | Self::PowerSleep => "power",
            Self::SnapshotsList | Self::SnapshotsCreate | Self::SnapshotsRestore => "snapshots",
            Self::SoftwareSearch
            | Self::SoftwareShow
            | Self::SoftwareInstall
            | Self::SoftwareRemove
            | Self::SoftwareUpdate => "software",
            Self::WindowsList
            | Self::WindowsMove
            | Self::WindowsFocus
            | Self::WindowsClose
            | Self::WindowsMinimize
            | Self::WindowsUnminimize
            | Self::WindowsPlacementGet
            | Self::WindowsPlacementSet
            | Self::WindowsPlacementCapture
            | Self::WindowsPlacementReset => "windows",
            Self::WorkspacesShow => "workspaces",
            Self::ServicesList
            | Self::ServicesShow
            | Self::ServicesStart
            | Self::ServicesStop
            | Self::ServicesRestart => "services",
            Self::VendorAppsList
            | Self::VendorAppsShow
            | Self::VendorAppsSave
            | Self::VendorAppsInstall
            | Self::VendorAppsRemove
            | Self::VendorAppsUpdate
            | Self::VendorAppsCheck => "vendor-apps",
            Self::DiagnosticsCore => "diagnostics",
            Self::ThemeValidate
            | Self::ThemeList
            | Self::ThemeApply
            | Self::ThemeUndo
            | Self::ThemePreview
            | Self::ThemeFavorite
            | Self::ThemeDrafts
            | Self::ThemeCreate
            | Self::ThemeEdit
            | Self::ThemeSave
            | Self::ThemeExport
            | Self::ThemeSuggest
            | Self::ThemeArtwork
            | Self::ThemeInstall
            | Self::ThemeDownload
            | Self::ThemeUpdate
            | Self::ThemeCancel => "theme",
            Self::WallpaperSet | Self::WallpaperNext | Self::WallpaperPin | Self::WallpaperFollow => "wallpaper",
            Self::TransferStatus | Self::TransferSet | Self::TransferDevices | Self::TransferSend => "transfer",
            Self::IdleArtGet | Self::IdleArtSet | Self::IdleArtDisable => "idle-art",
        }
    }

    pub const fn act(self) -> &'static str {
        match self {
            Self::AppearanceGet | Self::SpellingGet | Self::InputGet | Self::PowerGet => "get",
            Self::AppearanceSet | Self::SpellingSet | Self::InputSet | Self::PowerSet | Self::WallpaperSet => "set",
            Self::AppsList
            | Self::SnapshotsList
            | Self::WindowsList
            | Self::ServicesList
            | Self::VendorAppsList
            | Self::DisplaysList
            | Self::ThemeList
            | Self::ProfileList
            | Self::SystemCopyList => "list",
            Self::AppsStart | Self::ServicesStart | Self::RecordStart => "start",
            Self::AppsOpenFolder => "open-folder",
            Self::ServicesStop | Self::RecordStop => "stop",
            Self::PowerRestart | Self::ServicesRestart => "restart",
            Self::PowerOff => "off",
            Self::PowerSleep => "sleep",
            Self::SnapshotsCreate | Self::ThemeCreate | Self::SystemCopyCreate => "create",
            Self::ThemeDrafts => "drafts",
            Self::ThemeExport => "export",
            Self::ThemeSuggest => "suggest",
            Self::ThemeArtwork => "artwork",
            Self::ThemeInstall => "install",
            Self::ThemeDownload => "download",
            Self::ThemeUpdate => "update",
            Self::ThemeEdit => "edit",
            Self::SnapshotsRestore | Self::AppearanceRestore => "restore",
            Self::SoftwareSearch => "search",
            Self::SoftwareShow | Self::WorkspacesShow | Self::ServicesShow | Self::VendorAppsShow => "show",
            Self::VendorAppsSave | Self::ThemeSave | Self::ProfileSave => "save",
            Self::SoftwareInstall | Self::VendorAppsInstall => "install",
            Self::SpellingAdd => "add",
            Self::ViewerInfo => "info",
            Self::ViewerFrame => "frame",
            Self::ViewerPage => "page",
            Self::ViewerText => "text",
            Self::ViewerOpen => "open",
            Self::ViewerCompare | Self::ProfileCompare => "compare",
            Self::ViewerJump => "jump",
            Self::GitClone => "clone",
            Self::SpellingRemove
            | Self::SoftwareRemove
            | Self::VendorAppsRemove
            | Self::AppearanceRemove
            | Self::BluetoothRemove => "remove",
            Self::SoftwareUpdate | Self::VendorAppsUpdate => "update",
            Self::VendorAppsCheck => "check",
            Self::WindowsMove => "move",
            Self::WindowsFocus => "focus",
            Self::WindowsClose => "close",
            Self::WindowsMinimize => "minimize",
            Self::WindowsUnminimize => "unminimize",
            Self::DiagnosticsCore => "core",
            Self::ThemeValidate => "validate",
            Self::AppearanceSync => "sync",
            Self::AppearanceReset => "reset",
            Self::ThemeApply | Self::ProfileApply | Self::SystemCopyApply => "apply",
            Self::WallpaperNext => "next",
            Self::AppearanceHistory => "history",
            Self::AppearancePin | Self::WallpaperPin => "pin",
            Self::WallpaperFollow => "follow",
            Self::ThemeFavorite => "favorite",
            Self::ThemeUndo | Self::SystemCopyUndo => "undo",
            Self::ThemePreview => "preview",
            Self::ThemeCancel => "cancel",
            Self::TransferStatus | Self::RecordStatus | Self::ClockStatus => "status",
            Self::RecordPause => "pause",
            Self::RecordResume => "resume",
            Self::RecordDiscard | Self::SystemCopyDiscard => "discard",
            Self::SystemCopyRun => "run",
            Self::SystemCopyChanges => "changes",
            Self::SystemCopyApplied => "applied",
            Self::TransferSet | Self::TimeZoneSet | Self::ZoneSuggestionsSet => "set",
            Self::TimeZoneGet | Self::ZoneSuggestionsGet | Self::SoundGet | Self::BluetoothGet | Self::NetworkGet => {
                "get"
            }
            Self::TimeZoneList => "list",
            Self::TransferDevices => "devices",
            Self::TransferSend => "send",
            Self::IdleArtGet | Self::TimeFormatGet | Self::DefaultAppsGet => "get",
            Self::IdleArtSet
            | Self::TimeFormatSet
            | Self::DefaultAppsSet
            | Self::SoundSet
            | Self::BluetoothSet
            | Self::NetworkSet => "set",
            Self::IdleArtDisable => "disable",
            Self::BluetoothScan | Self::NetworkScan => "scan",
            Self::BluetoothPair => "pair",
            Self::BluetoothConnect | Self::NetworkConnect => "connect",
            Self::BluetoothDisconnect | Self::NetworkDisconnect => "disconnect",
            Self::NetworkForget => "forget",
            Self::DisplaysConfigure => "configure",
            Self::DisplaysKeep => "keep",
            Self::DisplaysRevert => "revert",
            Self::WindowsPlacementGet => "placement-get",
            Self::WindowsPlacementSet => "placement-set",
            Self::WindowsPlacementCapture => "placement-capture",
            Self::WindowsPlacementReset => "placement-reset",
        }
    }

    pub fn from_parts(thing: &str, act: &str) -> Option<Self> {
        if thing == "windows placement" {
            return match act {
                "get" => Some(Self::WindowsPlacementGet),
                "set" => Some(Self::WindowsPlacementSet),
                "capture" => Some(Self::WindowsPlacementCapture),
                "reset" => Some(Self::WindowsPlacementReset),
                _ => None,
            };
        }
        Self::ALL
            .iter()
            .copied()
            .find(|id| id.thing() == thing && id.act() == act)
    }
}

const _: () = {
    assert!(ActionId::ALL.len() == ActionId::COUNT);
    let mut i = 0;
    while i < ActionId::COUNT {
        assert!(ActionId::ALL[i].index() == i);
        i += 1;
    }
};

pub(super) fn empty_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    })
}

/// Returns the descriptor for a single [`ActionId`].
pub fn descriptor_for(id: ActionId) -> ActionDescriptor {
    match id {
        ActionId::ViewerInfo
        | ActionId::ViewerFrame
        | ActionId::ViewerPage
        | ActionId::ViewerText
        | ActionId::ViewerOpen
        | ActionId::ViewerCompare
        | ActionId::ViewerJump => viewer::describe(id),
        ActionId::GitClone => ActionDescriptor {
            thing: id.thing().into(),
            act: id.act().into(),
            summary: "Clone a Git repository into a new folder.".into(),
            description: "Clone the default branch into an unused path in an existing folder. Use an HTTPS address without credentials, Git over SSH or an absolute local path. Prompts, hooks and submodules are disabled. Returns the new folder without opening a project.".into(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type":"object", "additionalProperties":false, "required":["remote","destination"],
                "properties":{
                    "remote":{"type":"string", "minLength":1, "writeOnly":true, "description":"Repository address or absolute local path. Never include credentials."},
                    "destination":{"type":"string", "minLength":1, "description":"Absolute path of a new folder."}
                }
            }),
            output_schema: json!({
                "type":"object", "additionalProperties":false, "required":["destination"],
                "properties":{"destination":{"type":"string"}}
            }),
        },
        ActionId::AppearanceGet => settings::describe(id, settings::Action::AppearanceGet),
        ActionId::AppearanceSet => settings::describe(id, settings::Action::AppearanceSet),
        ActionId::SpellingGet => spelling::get(id),
        ActionId::SpellingSet => spelling::set(id),
        ActionId::SpellingAdd => spelling::add(id),
        ActionId::SpellingRemove => spelling::remove(id),
        ActionId::TimeFormatGet => time_format::get(id),
        ActionId::TimeFormatSet => time_format::set(id),
        ActionId::InputGet => settings::describe(id, settings::Action::InputGet),
        ActionId::InputSet => settings::describe(id, settings::Action::InputSet),
        ActionId::SoundGet | ActionId::SoundSet => sound::describe(id),
        ActionId::BluetoothGet
        | ActionId::BluetoothSet
        | ActionId::BluetoothScan
        | ActionId::BluetoothPair
        | ActionId::BluetoothConnect
        | ActionId::BluetoothDisconnect
        | ActionId::BluetoothRemove => bluetooth::describe(id),
        ActionId::NetworkGet
        | ActionId::NetworkSet
        | ActionId::NetworkScan
        | ActionId::NetworkConnect
        | ActionId::NetworkDisconnect
        | ActionId::NetworkForget => network::describe(id),
        ActionId::DisplaysList => displays::describe(id, displays::Action::List),
        ActionId::DisplaysConfigure => displays::describe(id, displays::Action::Configure),
        ActionId::DisplaysKeep => displays::describe(id, displays::Action::Keep),
        ActionId::DisplaysRevert => displays::describe(id, displays::Action::Revert),
        ActionId::RecordStart => record::describe(id, record::Action::Start),
        ActionId::RecordStop => record::describe(id, record::Action::Stop),
        ActionId::RecordStatus => record::describe(id, record::Action::Status),
        ActionId::RecordPause => record::describe(id, record::Action::Pause),
        ActionId::RecordResume => record::describe(id, record::Action::Resume),
        ActionId::RecordDiscard => record::describe(id, record::Action::Discard),
        ActionId::SystemCopyCreate => system_copy::describe(id, system_copy::Action::Create),
        ActionId::SystemCopyList => system_copy::describe(id, system_copy::Action::List),
        ActionId::SystemCopyRun => system_copy::describe(id, system_copy::Action::Run),
        ActionId::SystemCopyChanges => system_copy::describe(id, system_copy::Action::Changes),
        ActionId::SystemCopyDiscard => system_copy::describe(id, system_copy::Action::Discard),
        ActionId::SystemCopyApply => system_copy::describe(id, system_copy::Action::Apply),
        ActionId::SystemCopyUndo => system_copy::describe(id, system_copy::Action::Undo),
        ActionId::SystemCopyApplied => system_copy::describe(id, system_copy::Action::Applied),
        ActionId::TimeZoneGet => time_zone::describe(id, time_zone::Action::Get),
        ActionId::TimeZoneList => time_zone::describe(id, time_zone::Action::List),
        ActionId::TimeZoneSet => time_zone::describe(id, time_zone::Action::Set),
        ActionId::ClockStatus => time_zone::describe(id, time_zone::Action::ClockStatus),
        ActionId::ZoneSuggestionsGet => zone_suggestions::get(id),
        ActionId::ZoneSuggestionsSet => zone_suggestions::set(id),
        ActionId::ProfileList => profiles::list(id),
        ActionId::ProfileSave => profiles::save(id),
        ActionId::ProfileCompare => profiles::compare(id),
        ActionId::ProfileApply => profiles::apply(id),
        ActionId::PowerGet => settings::describe(id, settings::Action::PowerGet),
        ActionId::PowerSet => settings::describe(id, settings::Action::PowerSet),
        ActionId::IdleArtGet => settings::describe(id, settings::Action::IdleArtGet),
        ActionId::IdleArtSet => settings::describe(id, settings::Action::IdleArtSet),
        ActionId::IdleArtDisable => settings::describe(id, settings::Action::IdleArtDisable),
        ActionId::AppsList => apps_windows::describe(id, apps_windows::Action::AppsList),
        ActionId::DefaultAppsGet | ActionId::DefaultAppsSet => default_apps::describe(id),
        ActionId::AppsStart => apps_windows::describe(id, apps_windows::Action::AppsStart),
        ActionId::AppsOpenFolder => apps_windows::describe(id, apps_windows::Action::AppsOpenFolder),
        ActionId::TransferStatus => transfer::describe(id, transfer::Action::Status),
        ActionId::TransferSet => transfer::describe(id, transfer::Action::Set),
        ActionId::TransferDevices => transfer::describe(id, transfer::Action::Devices),
        ActionId::TransferSend => transfer::describe(id, transfer::Action::Send),
        ActionId::WindowsList => apps_windows::describe(id, apps_windows::Action::WindowsList),
        ActionId::WorkspacesShow => apps_windows::describe(id, apps_windows::Action::WorkspacesShow),
        ActionId::WindowsMove => apps_windows::describe(id, apps_windows::Action::WindowsMove),
        ActionId::WindowsFocus => apps_windows::describe(id, apps_windows::Action::WindowsFocus),
        ActionId::WindowsClose => apps_windows::describe(id, apps_windows::Action::WindowsClose),
        ActionId::WindowsMinimize => apps_windows::describe(id, apps_windows::Action::WindowsMinimize),
        ActionId::WindowsUnminimize => apps_windows::describe(id, apps_windows::Action::WindowsUnminimize),
        ActionId::WindowsPlacementGet => apps_windows::describe(id, apps_windows::Action::WindowsPlacementGet),
        ActionId::WindowsPlacementSet => apps_windows::describe(id, apps_windows::Action::WindowsPlacementSet),
        ActionId::WindowsPlacementCapture => apps_windows::describe(id, apps_windows::Action::WindowsPlacementCapture),
        ActionId::WindowsPlacementReset => apps_windows::describe(id, apps_windows::Action::WindowsPlacementReset),
        ActionId::PowerRestart => system::describe(id, system::Action::PowerRestart),
        ActionId::PowerOff => system::describe(id, system::Action::PowerOff),
        ActionId::PowerSleep => system::describe(id, system::Action::PowerSleep),
        ActionId::SnapshotsList => system::describe(id, system::Action::SnapshotsList),
        ActionId::SnapshotsCreate => system::describe(id, system::Action::SnapshotsCreate),
        ActionId::SnapshotsRestore => system::describe(id, system::Action::SnapshotsRestore),
        ActionId::SoftwareSearch => system::describe(id, system::Action::SoftwareSearch),
        ActionId::SoftwareShow => system::describe(id, system::Action::SoftwareShow),
        ActionId::SoftwareInstall => system::describe(id, system::Action::SoftwareInstall),
        ActionId::SoftwareRemove => system::describe(id, system::Action::SoftwareRemove),
        ActionId::SoftwareUpdate => system::describe(id, system::Action::SoftwareUpdate),
        ActionId::ServicesList => system::describe(id, system::Action::ServicesList),
        ActionId::ServicesShow => system::describe(id, system::Action::ServicesShow),
        ActionId::ServicesStart => system::describe(id, system::Action::ServicesStart),
        ActionId::ServicesStop => system::describe(id, system::Action::ServicesStop),
        ActionId::ServicesRestart => system::describe(id, system::Action::ServicesRestart),
        ActionId::VendorAppsList => vendor_apps::describe(id, vendor_apps::Action::List),
        ActionId::VendorAppsShow => vendor_apps::describe(id, vendor_apps::Action::Show),
        ActionId::VendorAppsSave => vendor_apps::describe(id, vendor_apps::Action::Save),
        ActionId::VendorAppsInstall => vendor_apps::describe(id, vendor_apps::Action::Install),
        ActionId::VendorAppsRemove => vendor_apps::describe(id, vendor_apps::Action::Remove),
        ActionId::VendorAppsUpdate => vendor_apps::describe(id, vendor_apps::Action::Update),
        ActionId::VendorAppsCheck => vendor_apps::describe(id, vendor_apps::Action::Check),
        ActionId::DiagnosticsCore => system::describe(id, system::Action::DiagnosticsCore),
        ActionId::ThemeValidate => theme::validate(id),
        ActionId::AppearanceSync => settings::describe(id, settings::Action::AppearanceSync),
        ActionId::AppearanceReset => settings::describe(id, settings::Action::AppearanceReset),
        ActionId::ThemeList => theme::list(id),
        ActionId::ThemeDrafts => drafts::drafts(id),
        ActionId::ThemeCreate => drafts::create(id),
        ActionId::ThemeEdit => drafts::edit(id),
        ActionId::ThemeSave => drafts::save(id),
        ActionId::ThemeExport => export::describe(id),
        ActionId::ThemeSuggest => drafts::suggest(id),
        ActionId::ThemeArtwork => drafts::artwork(id),
        ActionId::ThemeInstall => theme::install(id),
        ActionId::ThemeDownload => theme::download(id),
        ActionId::ThemeUpdate => theme::update(id),
        ActionId::ThemeFavorite => theme::favorite(id),
        ActionId::ThemeApply => theme::apply(id),
        ActionId::WallpaperSet => theme::wallpaper_set(id),
        ActionId::WallpaperNext => theme::wallpaper_next(id),
        ActionId::WallpaperPin => theme::wallpaper_pin(id),
        ActionId::WallpaperFollow => theme::wallpaper_follow(id),
        ActionId::AppearanceHistory => history::history(id),
        ActionId::AppearancePin => history::pin(id),
        ActionId::AppearanceRestore => history::restore(id),
        ActionId::AppearanceRemove => history::remove(id),
        ActionId::ThemeUndo => history::undo(id),
        ActionId::ThemePreview => theme::preview(id),
        ActionId::ThemeCancel => theme::cancel(id),
    }
}

/// Returns the full machine-readable catalog for `crowbar describe`.
pub fn describe() -> CatalogDescription {
    catalog_of(ActionId::ALL)
}

fn catalog_of(ids: &[ActionId]) -> CatalogDescription {
    let named = |wanted: fn(&ActionId) -> bool| {
        ids.iter()
            .filter(|id| wanted(id))
            .map(|id| format!("{} {}", id.thing(), id.act()))
            .collect()
    };
    CatalogDescription {
        schema_version: DESCRIPTION_SCHEMA_VERSION,
        actions: ids.iter().copied().map(descriptor_for).collect(),
        person_only: named(|id| id.is_the_persons_alone()),
        prepared: named(|id| id.is_prepared()),
    }
}
