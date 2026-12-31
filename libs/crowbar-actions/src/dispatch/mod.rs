// SPDX-License-Identifier: MIT
//! Generic JSON dispatch and human formatting for OS actions.

mod human;
#[cfg(test)]
pub(crate) mod tests;

pub use human::format_human;
#[cfg(test)]
use human::format_window_list;

use crate::appearance::export::{self, ThemeExportArgs};
use crate::appearance::install::{self, ThemeDownloadArgs, ThemeInstallArgs, ThemeUpdateArgs};
use crate::appearance::library::{
    self, ThemeArtworkArgs, ThemeCreateArgs, ThemeEditArgs, ThemeIdArgs, ThemeVersionArgs, marketplace::MarketplaceArgs,
};
use crate::appearance::{
    self, AppearanceChange, AppearanceGetArgs, AppearancePaths, AppearanceResetArgs, AppearanceSetArgs,
    AppearanceSyncArgs, AppearanceUndoArgs, LockWallpaperChange, PersonalPicture, ThemeApplyArgs, ThemeCancelArgs,
    ThemeFavoriteArgs, ThemeListArgs, ThemePreviewArgs, WallpaperAddArgs, WallpaperAdjustArgs, WallpaperChange,
    WallpaperFollowArgs, WallpaperListArgs, WallpaperNextArgs, WallpaperPinArgs, WallpaperRemoveArgs, WallpaperSetArgs,
    WallpaperTarget,
};
use crate::apps::{self, AppsListArgs, AppsStartArgs, FolderApps, OpenFolderArgs};
use crate::bluetooth::{self, BluetoothDeviceArgs, BluetoothGetArgs, BluetoothScanArgs, BluetoothSetArgs};
use crate::default_apps::{self, DefaultAppsGetArgs, DefaultAppsSetArgs};
use crate::describe::ActionId;
use crate::diagnostics::{self, CoreNameArgs};
use crate::displays::{self, DisplayTrialArgs, DisplaysConfigureArgs, DisplaysListArgs};
use crate::error::ActionError;
use crate::fulcrum::FulcrumBridge;
#[cfg(test)]
use crate::fulcrum::SocketFulcrumBridge;
use crate::git::{self, GitCloneArgs};
use crate::idle_art::{self, IdleArtDisableArgs, IdleArtGetArgs, IdleArtPaths, IdleArtSetArgs};
use crate::input::{self, InputGetArgs, InputPaths, InputSetArgs};
use crate::job::{Jobs, OnProgress, Progress, text_alone};
use crate::network::{
    self, NetworkConnectArgs, NetworkDisconnectArgs, NetworkForgetArgs, NetworkGetArgs, NetworkScanArgs,
    NetworkSetArgs, PassphrasePort,
};
use crate::packs::{
    self, FontsAddArgs, FontsRemoveArgs, FontsReport, IconPacksReport, PackArgs, PackChange, Packs, PacksListArgs,
};
use crate::power::{self, PowerAct, PowerActArgs, PowerGetArgs, PowerLockArgs, PowerPaths, PowerSetArgs};
use crate::record::{
    self, RecordDiscardArgs, RecordPauseArgs, RecordResumeArgs, RecordStartArgs, RecordStatusArgs, RecordStopArgs,
};
use crate::remote::{self, RemoteArgs, RemoteEnableArgs, RemoteNameArgs, RemotePairArgs, RemoteRevokeArgs};
#[cfg(test)]
use crate::root_helper;
use crate::services::{self, ServiceAct, ServiceNameArgs, ServicesListArgs};
use crate::snapshots::{self, SnapshotLabelArgs, SnapshotsListArgs};
use crate::software::updates::{self, SoftwareCheckArgs, SoftwareProgressArgs, SoftwareUpdateEverythingArgs};
use crate::software::{
    self, SoftwareInstallArgs, SoftwareRemoveArgs, SoftwareSearchArgs, SoftwareShowArgs, SoftwareUpdateArgs,
};
use crate::sound::{self, SoundGetArgs, SoundSetArgs};
use crate::spelling::{self, SpellingGetArgs, SpellingPaths, SpellingSetArgs, SpellingWordArgs};
use crate::system_copy::{
    self, SystemCopies, SystemCopyAppliedArgs, SystemCopyApplyArgs, SystemCopyChangesArgs, SystemCopyCreateArgs,
    SystemCopyDiscardArgs, SystemCopyListArgs, SystemCopyRunArgs, SystemCopyUndoArgs,
};
use crate::theme::{self, ThemeValidateArgs};
use crate::time_format::{self, TimeFormatChoice, TimeFormatGetArgs, TimeFormatPaths};
use crate::time_zone::{self, ClockStatusArgs, TimeZoneGetArgs, TimeZoneListArgs, TimeZonePaths, TimeZoneSetArgs};
use crate::transfer::{self, TransferDevicesArgs, TransferSendArgs, TransferSetArgs, TransferStatusArgs};
use crate::vendor_apps::{
    VendorAppSaveArgs, VendorAppsAddWebsiteArgs, VendorAppsCheckArgs, VendorAppsDiscardArgs, VendorAppsInstallArgs,
    VendorAppsListArgs, VendorAppsNextArgs, VendorAppsPort, VendorAppsRemoveArgs, VendorAppsShowArgs,
    VendorAppsUpdateArgs,
};
use crate::viewer::{
    self, CompareArgs, FrameArgs, InfoArgs, JumpArgs, OpenArgs, PageArgs, Presentation, Read, TextArgs,
};
#[cfg(test)]
use crate::windows::SocketWindows;
use crate::windows::placement::{
    self, PlacementCaptureArgs, PlacementGetArgs, PlacementResetArgs, PlacementSetArgs, WindowsPaths,
};
use crate::windows::{
    self, WindowsCloseArgs, WindowsFocusRequest, WindowsListArgs, WindowsMinimizeArgs, WindowsMoveRequest, WindowsPort,
    WindowsUnminimizeArgs, WorkspacesShowRequest,
};
use crate::zone_suggestions::{self, ZoneSuggestionsGetArgs, ZoneSuggestionsPaths, ZoneSuggestionsSetArgs};
use crowbar_ipc::root_helper::OutputStream;
use crowbar_theme::wallpaper::SetupEdits;
use serde_json::Value;
use std::path::Path;

/// Runtime environment injected into [`run_json_streaming_in`].
pub struct DispatchContext<'a> {
    pub cancelled: &'a dyn Fn() -> bool,
    pub appearance_paths: Option<&'a AppearancePaths>,
    pub default_apps_paths: Option<&'a FolderApps>,
    pub input_paths: Option<&'a InputPaths>,
    pub spelling_paths: Option<&'a SpellingPaths>,
    pub time_format_paths: Option<&'a TimeFormatPaths>,
    pub zone_suggestions_paths: Option<&'a ZoneSuggestionsPaths>,
    pub power_paths: Option<&'a PowerPaths>,
    pub windows_paths: Option<&'a WindowsPaths>,
    pub idle_art_paths: Option<&'a IdleArtPaths>,
    pub system_copies: Option<&'a SystemCopies>,
    pub packs: Option<&'a Packs>,
    pub fulcrum: &'a dyn FulcrumBridge,
    pub windows: &'a dyn WindowsPort,
    pub theme_packages: Option<&'a dyn install::ThemePackagesPort>,
    pub vendor_apps: &'a dyn VendorAppsPort,
    pub passphrase: &'a dyn PassphrasePort,
    pub root_helper_socket: &'a Path,
}

/// The act as root an [`ActionId::is_prepared`] action asks for with `args`,
/// as the root helper reads it. Nothing is asked for or changed.
pub fn prepare_json(id: ActionId, args: Value, ctx: &DispatchContext<'_>) -> Result<Value, ActionError> {
    match (id, ctx.system_copies) {
        (ActionId::SystemCopyApply, Some(copies)) => {
            let parsed: SystemCopyApplyArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for system-copy apply: {e}")))?;
            let act = copies.to_apply(&parsed, ctx.cancelled)?;
            serde_json::to_value(act).map_err(|e| ActionError::internal(e.to_string()))
        }
        _ => Err(ActionError::invalid_input(format!(
            "{} {} has nothing to prepare.",
            id.thing(),
            id.act()
        ))),
    }
}

fn invalid_arguments(id: ActionId, error: &serde_json::Error) -> ActionError {
    ActionError::invalid_input(format!("Invalid arguments for {} {}: {error}", id.thing(), id.act()))
}

fn saved_appearance(result: appearance::SaveResult) -> Result<Value, ActionError> {
    let mut value = serde_json::to_value(result.appearance).map_err(|e| ActionError::internal(e.to_string()))?;
    value["applications"] = serde_json::json!(result.applications);
    if let Some(warning) = result.theme_sync_warning {
        value["warnings"] = serde_json::json!([warning]);
    }
    if let Some(change) = result.lock_screen_change {
        value["lock_screen_change"] = serde_json::json!(change);
    }
    Ok(value)
}

fn set_wallpaper(paths: &AppearancePaths, wallpaper: WallpaperChange) -> Result<Value, ActionError> {
    let change = AppearanceChange {
        wallpaper: Some(wallpaper),
        ..Default::default()
    };
    saved_appearance(appearance::apply(paths, &change)?)
}

fn set_lock_wallpaper(paths: &AppearancePaths, wallpaper: LockWallpaperChange) -> Result<Value, ActionError> {
    let change = AppearanceChange {
        lock_wallpaper: Some(wallpaper),
        ..Default::default()
    };
    saved_appearance(appearance::apply(paths, &change)?)
}

fn adjustment(args: WallpaperAdjustArgs) -> Result<AppearanceChange, ActionError> {
    let setup = SetupEdits::from(args);
    if setup.is_empty() {
        return Err(ActionError::invalid_input("Choose fit, dim, tint or keep."));
    }
    if args.target == WallpaperTarget::Desktop {
        return Ok(AppearanceChange {
            setup,
            ..Default::default()
        });
    }
    if setup.keep == Some(false) {
        return Err(ActionError::invalid_input(
            "The lock screen keeps a wallpaper of its own. Use wallpaper follow for the lock screen to show the desktop's.",
        ));
    }
    Ok(AppearanceChange {
        lock_wallpaper: setup.keep.map(|_| LockWallpaperChange::Own),
        lock_setup: setup,
        ..Default::default()
    })
}

/// Execute a named OS action from a JSON arguments object and return its typed
/// JSON answer using the default root helper socket and an offline Fulcrum
/// bridge rooted in `paths.config_dir()`.
#[cfg(test)]
pub(crate) fn run_json(
    thing: &str,
    act: &str,
    args: Value,
    paths: &AppearancePaths,
) -> Result<(ActionId, Value), ActionError> {
    let input_paths = InputPaths::in_dir(paths.config_dir().to_path_buf());
    let default_apps_paths = FolderApps {
        system_mimeapps: paths.system_themes_dir().join("mimeapps.list"),
        system_applications: vec![paths.system_themes_dir().join("applications")],
        uid: crowbar_ipc::peer::current_euid(),
        home: paths.config_dir().to_owned(),
    };
    let power_paths = PowerPaths::in_dir(paths.config_dir().to_path_buf());
    let idle_art_paths = IdleArtPaths::in_dir(paths.xdg_config_dir().join("murmuration"));
    let windows_paths = WindowsPaths::in_dir(paths.config_dir().to_path_buf());
    let fulcrum = SocketFulcrumBridge::disabled();
    let windows = SocketWindows::disabled();
    let socket = root_helper::default_socket_path();
    tests::run_json_in(
        thing,
        act,
        args,
        &DispatchContext {
            cancelled: &|| false,
            appearance_paths: Some(paths),
            default_apps_paths: Some(&default_apps_paths),
            input_paths: Some(&input_paths),
            spelling_paths: Some(&SpellingPaths::in_dir(paths.config_dir().to_path_buf())),
            time_format_paths: Some(&TimeFormatPaths::in_dir(paths.config_dir().to_path_buf())),
            zone_suggestions_paths: Some(&ZoneSuggestionsPaths::in_dir(paths.config_dir().to_path_buf())),
            power_paths: Some(&power_paths),
            windows_paths: Some(&windows_paths),
            idle_art_paths: Some(&idle_art_paths),
            system_copies: None,
            packs: None,
            fulcrum: &fulcrum,
            windows: &windows,
            theme_packages: None,
            vendor_apps: &tests::NoVendorApps,
            passphrase: &network::NoPassphrasePrompt,
            root_helper_socket: &socket,
        },
    )
}

/// Execute a named OS action from a JSON arguments object inside an explicit
/// [`DispatchContext`], forwarding any live root-helper output chunks to
/// `on_output`.
pub fn run_json_streaming_in(
    thing: &str,
    act: &str,
    args: Value,
    ctx: &DispatchContext<'_>,
    mut on_output: impl FnMut(OutputStream, &str) + Send,
) -> Result<(ActionId, Value), ActionError> {
    let Some(id) = ActionId::from_parts(thing, act) else {
        return Err(ActionError::invalid_input(format!(
            "Unknown action '{thing} {act}'. Run 'crowbar --help' to list the actions."
        )));
    };
    let requires_object = matches!(
        id,
        ActionId::ViewerInfo
            | ActionId::ViewerFrame
            | ActionId::ViewerPage
            | ActionId::ViewerText
            | ActionId::ViewerOpen
            | ActionId::ViewerCompare
            | ActionId::ViewerJump
            | ActionId::GitClone
            | ActionId::DefaultAppsGet
            | ActionId::DefaultAppsSet
            | ActionId::SpellingGet
            | ActionId::SpellingSet
            | ActionId::SpellingAdd
            | ActionId::SpellingRemove
            | ActionId::TimeFormatGet
            | ActionId::TimeFormatSet
            | ActionId::SoundGet
            | ActionId::SoundSet
            | ActionId::BluetoothGet
            | ActionId::BluetoothSet
            | ActionId::BluetoothScan
            | ActionId::BluetoothPair
            | ActionId::BluetoothConnect
            | ActionId::BluetoothDisconnect
            | ActionId::BluetoothRemove
            | ActionId::NetworkGet
            | ActionId::NetworkSet
            | ActionId::NetworkScan
            | ActionId::NetworkConnect
            | ActionId::NetworkDisconnect
            | ActionId::NetworkForget
            | ActionId::ThemeCreate
            | ActionId::ThemeEdit
            | ActionId::ThemeShow
            | ActionId::ThemeReset
            | ActionId::ThemeDelete
            | ActionId::ThemeRestore
            | ActionId::ThemeExport
            | ActionId::ThemeInstall
            | ActionId::ThemeDownload
            | ActionId::ThemeUpdate
            | ActionId::ThemeArtwork
            | ActionId::ThemeList
            | ActionId::ThemeFavorite
            | ActionId::ThemeMarketplace
            | ActionId::ThemePreview
            | ActionId::ThemeCancel
            | ActionId::ThemeApply
            | ActionId::WallpaperSet
            | ActionId::WallpaperNext
            | ActionId::WallpaperPin
            | ActionId::WallpaperFollow
            | ActionId::WallpaperAdd
            | ActionId::WallpaperRemove
            | ActionId::WallpaperAdjust
            | ActionId::AppearanceReset
            | ActionId::AppearanceUndo
            | ActionId::TransferStatus
            | ActionId::TransferSet
            | ActionId::TransferDevices
            | ActionId::TransferSend
            | ActionId::IdleArtSet
            | ActionId::WindowsPlacementSet
            | ActionId::WindowsPlacementCapture
            | ActionId::WindowsPlacementReset
            | ActionId::DisplaysConfigure
            | ActionId::DisplaysKeep
            | ActionId::DisplaysRevert
            | ActionId::RemoteEnable
            | ActionId::RemoteDisable
            | ActionId::RemoteStatus
            | ActionId::RemotePair
            | ActionId::RemoteDevices
            | ActionId::RemoteRevoke
            | ActionId::RemoteName
            | ActionId::RecordStart
            | ActionId::RecordStop
            | ActionId::RecordStatus
            | ActionId::RecordPause
            | ActionId::RecordResume
            | ActionId::RecordDiscard
            | ActionId::ZoneSuggestionsSet
            | ActionId::SystemCopyCreate
            | ActionId::SystemCopyList
            | ActionId::SystemCopyRun
            | ActionId::SystemCopyChanges
            | ActionId::SystemCopyDiscard
            | ActionId::SystemCopyApply
            | ActionId::SystemCopyUndo
            | ActionId::SystemCopyApplied
            | ActionId::FontsList
            | ActionId::FontsInstall
            | ActionId::FontsAdd
            | ActionId::FontsRemove
            | ActionId::IconPacksList
            | ActionId::IconPacksInstall
            | ActionId::IconPacksRemove
    );
    let args = match args {
        Value::Null if !requires_object => Value::Object(serde_json::Map::new()),
        Value::Object(_) => args,
        _ => {
            return Err(ActionError::invalid_input("Action arguments must be a JSON object."));
        }
    };
    let appearance_paths = || {
        ctx.appearance_paths
            .ok_or_else(|| ActionError::unavailable("Appearance paths are unavailable."))
    };
    let packs = || {
        ctx.packs
            .ok_or_else(|| ActionError::unavailable("Your fonts and icon packs are unavailable."))
    };
    let default_apps_paths = || {
        ctx.default_apps_paths
            .ok_or_else(|| ActionError::unavailable("Default app settings are unavailable."))
    };
    let zone_suggestions_paths = || {
        ctx.zone_suggestions_paths
            .ok_or_else(|| ActionError::unavailable("Zone suggestion settings are unavailable."))
    };
    let spelling_paths = || {
        ctx.spelling_paths
            .ok_or_else(|| ActionError::unavailable("Spelling settings are unavailable."))
    };
    let time_format_paths = || {
        ctx.time_format_paths
            .ok_or_else(|| ActionError::unavailable("Time format settings are unavailable."))
    };
    let windows_paths = || {
        ctx.windows_paths
            .ok_or_else(|| ActionError::unavailable("Window placement paths are unavailable."))
    };
    let idle_art_paths = || {
        ctx.idle_art_paths
            .ok_or_else(|| ActionError::unavailable("Idle-art settings paths are unavailable."))
    };
    let system_copies = || {
        ctx.system_copies
            .ok_or_else(|| ActionError::unavailable("System copies are unavailable."))
    };
    let value = match id {
        ActionId::ViewerInfo => {
            let input: InfoArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for viewer info: {e}")))?;
            serde_json::json!(viewer::read(Read::Info(input))?)
        }
        ActionId::ViewerFrame => {
            let input: FrameArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for viewer frame: {e}")))?;
            serde_json::json!(viewer::read(Read::Frame(input))?)
        }
        ActionId::ViewerPage => {
            let input: PageArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for viewer page: {e}")))?;
            serde_json::json!(viewer::read(Read::Page(input))?)
        }
        ActionId::ViewerText => {
            let input: TextArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for viewer text: {e}")))?;
            serde_json::json!(viewer::read(Read::Text(input))?)
        }
        ActionId::ViewerOpen => {
            let input: OpenArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for viewer open: {e}")))?;
            serde_json::json!(viewer::present(Presentation::Open(input), ctx.windows)?)
        }
        ActionId::ViewerCompare => {
            let input: CompareArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for viewer compare: {e}")))?;
            serde_json::json!(viewer::present(Presentation::Compare(input), ctx.windows)?)
        }
        ActionId::ViewerJump => {
            let input: JumpArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for viewer jump: {e}")))?;
            serde_json::json!(viewer::present_jump(input, ctx.windows)?)
        }
        ActionId::GitClone => {
            let parsed: GitCloneArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Provide a remote and a destination folder."))?;
            let cloned = git::clone_repository(&parsed, git::GitEnvironment::Caller, ctx.cancelled);
            serde_json::json!(cloned.map_err(|refusal| refusal.error)?)
        }
        ActionId::SpellingGet => {
            let _: SpellingGetArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Spelling get takes no arguments."))?;
            serde_json::json!(spelling::get(spelling_paths()?)?)
        }
        ActionId::SpellingSet => {
            let parsed: SpellingSetArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Provide enabled as true or false."))?;
            serde_json::json!(spelling::set(spelling_paths()?, &parsed)?)
        }
        ActionId::SpellingAdd | ActionId::SpellingRemove => {
            let parsed: SpellingWordArgs = serde_json::from_value(args).map_err(|_| {
                ActionError::invalid_input("Provide one word as the only argument to spelling add or remove.")
            })?;
            let paths = spelling_paths()?;
            let result = if id == ActionId::SpellingAdd {
                spelling::add(paths, &parsed)?
            } else {
                spelling::remove(paths, &parsed)?
            };
            serde_json::json!(result)
        }
        ActionId::TimeFormatGet => {
            let _: TimeFormatGetArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Time format get takes no arguments."))?;
            serde_json::json!(time_format::get(time_format_paths()?)?)
        }
        ActionId::TimeFormatSet => {
            let choice: TimeFormatChoice = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Provide format as 12-hour or 24-hour."))?;
            serde_json::json!(time_format::set(time_format_paths()?, &choice)?)
        }
        ActionId::AppearanceGet => {
            let paths = appearance_paths()?;
            let _: AppearanceGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for appearance get: {e}")))?;
            let result = appearance::get(paths)?;
            let mut value = serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?;
            match appearance::current_trial(paths) {
                Ok(Some(trial)) => value["trial"] = serde_json::json!(trial),
                Ok(None) => {}
                Err(error) if matches!(error.kind, crate::ErrorKind::Unavailable | crate::ErrorKind::IoError) => {}
                Err(error) => return Err(error),
            }
            value
        }
        ActionId::AppearanceSet => {
            let paths = appearance_paths()?;
            let mut parsed: AppearanceSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for appearance set: {e}")))?;
            if let Some(packs) = ctx.packs {
                packs.check_choices(&mut parsed.typography, parsed.icons.apps)?;
            }
            saved_appearance(appearance::apply(paths, &parsed.into())?)?
        }
        ActionId::AppearanceUndo => {
            let paths = appearance_paths()?;
            let parsed: AppearanceUndoArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for appearance undo: {e}")))?;
            saved_appearance(appearance::undo(paths, parsed.expected_revision)?)?
        }
        ActionId::ThemeShow => {
            let parsed: ThemeIdArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme show: {e}")))?;
            serde_json::json!(library::show(appearance_paths()?, &parsed)?)
        }
        ActionId::ThemeCreate => {
            let parsed: ThemeCreateArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme create: {e}")))?;
            serde_json::json!(library::create(appearance_paths()?, &parsed, ctx.cancelled)?)
        }
        ActionId::ThemeEdit => {
            let parsed: ThemeEditArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme edit: {e}")))?;
            serde_json::json!(library::edit(appearance_paths()?, &parsed)?)
        }
        ActionId::ThemeArtwork => {
            let parsed: ThemeArtworkArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Invalid arguments for theme artwork."))?;
            serde_json::json!(parsed.run(appearance_paths()?, ctx.cancelled)?)
        }
        ActionId::ThemeReset => {
            let parsed: ThemeVersionArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme reset: {e}")))?;
            serde_json::json!(library::reset(appearance_paths()?, &parsed)?)
        }
        ActionId::ThemeDelete => {
            let parsed: ThemeVersionArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme delete: {e}")))?;
            serde_json::json!(library::delete(appearance_paths()?, &parsed)?)
        }
        ActionId::ThemeRestore => {
            let parsed: ThemeIdArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme restore: {e}")))?;
            serde_json::json!(library::restore(appearance_paths()?, &parsed)?)
        }
        ActionId::FontsList => {
            let _: PacksListArgs = serde_json::from_value(args).map_err(|e| invalid_arguments(id, &e))?;
            let packs = packs()?;
            let [interface, monospace] = packs.fonts()?;
            serde_json::json!(FontsReport {
                interface,
                monospace,
                available: packs.offers(true),
            })
        }
        ActionId::IconPacksList => {
            let _: PacksListArgs = serde_json::from_value(args).map_err(|e| invalid_arguments(id, &e))?;
            let packs = packs()?;
            serde_json::json!(IconPacksReport {
                installed: packs.icon_packs(),
                available: packs.offers(false),
            })
        }
        ActionId::FontsInstall | ActionId::IconPacksInstall => {
            let parsed: PackArgs = serde_json::from_value(args).map_err(|e| invalid_arguments(id, &e))?;
            let pack = packs::pack(&parsed.id, id == ActionId::FontsInstall)?;
            let progress = packs::Progress {
                downloaded: &|_| (),
                cancelled: ctx.cancelled,
            };
            let done = packs()?.install(pack, &progress)?;
            serde_json::json!(PackChange {
                names: vec![
                    packs::Packs::icons_of(pack)
                        .filter(|_| !pack.is_font())
                        .map_or_else(|| pack.family.into(), |name| name.to_string())
                ],
                changed: done == packs::Installed::Now,
                ..PackChange::default()
            })
        }
        ActionId::IconPacksRemove => {
            let parsed: PackArgs = serde_json::from_value(args).map_err(|e| invalid_arguments(id, &e))?;
            let pack = packs::pack(&parsed.id, false)?;
            serde_json::json!(PackChange {
                names: vec![pack.name.into()],
                changed: packs()?.remove(pack)?,
                ..PackChange::default()
            })
        }
        ActionId::FontsAdd => {
            let parsed: FontsAddArgs = serde_json::from_value(args).map_err(|e| invalid_arguments(id, &e))?;
            let added = packs()?.add_fonts(&parsed.files)?;
            serde_json::json!(PackChange {
                names: added.names.iter().map(ToString::to_string).collect(),
                changed: added.changed,
                refused: added.refused,
                unread: added.unread,
                ..PackChange::default()
            })
        }
        ActionId::FontsRemove => {
            let parsed: FontsRemoveArgs = serde_json::from_value(args).map_err(|e| invalid_arguments(id, &e))?;
            let (names, kept) = packs()?
                .remove_font(&parsed.name)?
                .map_or_else(Default::default, |font| (font.names, font.kept));
            serde_json::json!(PackChange {
                changed: !names.is_empty(),
                names: if names.is_empty() {
                    vec![parsed.name]
                } else {
                    names.iter().map(ToString::to_string).collect()
                },
                kept,
                ..PackChange::default()
            })
        }
        ActionId::ThemeDownload => {
            let parsed: ThemeDownloadArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Invalid arguments for theme download."))?;
            serde_json::json!(install::download(
                appearance_paths()?,
                &parsed,
                ctx.theme_packages,
                ctx.cancelled
            )?)
        }
        ActionId::ThemeUpdate => {
            let parsed: ThemeUpdateArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Invalid arguments for theme update."))?;
            serde_json::json!(install::update(
                appearance_paths()?,
                &parsed,
                ctx.theme_packages,
                ctx.cancelled
            )?)
        }
        ActionId::ThemeInstall => {
            let parsed: ThemeInstallArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme install: {e}")))?;
            serde_json::json!(install::install(
                appearance_paths()?,
                &parsed,
                ctx.theme_packages,
                ctx.cancelled
            )?)
        }
        ActionId::ThemeExport => {
            let parsed: ThemeExportArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme export: {e}")))?;
            serde_json::json!(export::export(appearance_paths()?, &parsed)?)
        }
        ActionId::ThemeFavorite => {
            let parsed: ThemeFavoriteArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme favorite: {e}")))?;
            let result = appearance::favorite_theme(appearance_paths()?, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::ThemeMarketplace => {
            let parsed: MarketplaceArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme marketplace: {e}")))?;
            serde_json::json!(library::marketplace::marketplace(
                appearance_paths()?,
                &parsed,
                ctx.cancelled
            )?)
        }
        ActionId::ThemeList => {
            let parsed: ThemeListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme list: {e}")))?;
            let result = appearance::list_themes(appearance_paths()?, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::ThemePreview => {
            let args: ThemePreviewArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme preview: {e}")))?;
            serde_json::json!(appearance::preview_theme(appearance_paths()?, &args)?)
        }
        ActionId::ThemeCancel => {
            let args: ThemeCancelArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme cancel: {e}")))?;
            serde_json::json!(appearance::cancel_trial(appearance_paths()?, &args)?)
        }
        ActionId::ThemeApply => {
            let parsed: ThemeApplyArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme apply: {e}")))?;
            let saved = appearance::apply_named_theme(appearance_paths()?, &parsed)?;
            let mut value = serde_json::json!(saved.appearance);
            value["applications"] = serde_json::json!(saved.applications);
            if let Some(warning) = saved.applications.warning() {
                value["warnings"] = serde_json::json!([format!("Appearance saved. {warning}")]);
            }
            value
        }
        ActionId::WallpaperSet => {
            let parsed: WallpaperSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for wallpaper set: {e}")))?;
            match parsed.target {
                WallpaperTarget::Desktop => set_wallpaper(appearance_paths()?, parsed.background.into())?,
                WallpaperTarget::Lock => {
                    let wallpaper = parsed.background.into();
                    if wallpaper == LockWallpaperChange::FollowDesktop {
                        return Err(ActionError::invalid_input(
                            "Use wallpaper follow --lock for the lock screen to show the desktop's wallpaper.",
                        ));
                    }
                    set_lock_wallpaper(appearance_paths()?, wallpaper)?
                }
            }
        }
        ActionId::WallpaperPin => {
            let parsed: WallpaperPinArgs = serde_json::from_value(args).map_err(|_| {
                ActionError::invalid_input("Provide a local picture path, and desktop or lock as target.")
            })?;
            let picture = PersonalPicture::read(&parsed.path)?;
            match parsed.target {
                WallpaperTarget::Desktop => set_wallpaper(appearance_paths()?, WallpaperChange::Personal(picture))?,
                WallpaperTarget::Lock => {
                    set_lock_wallpaper(appearance_paths()?, LockWallpaperChange::Personal(picture))?
                }
            }
        }
        ActionId::WallpaperFollow => {
            let parsed: WallpaperFollowArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Wallpaper follow takes desktop or lock as target."))?;
            match parsed.target {
                WallpaperTarget::Desktop => set_wallpaper(appearance_paths()?, WallpaperChange::Follow)?,
                WallpaperTarget::Lock => set_lock_wallpaper(appearance_paths()?, LockWallpaperChange::FollowDesktop)?,
            }
        }
        ActionId::WallpaperNext => {
            let _: WallpaperNextArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for wallpaper next: {e}")))?;
            set_wallpaper(appearance_paths()?, WallpaperChange::Next)?
        }
        ActionId::WallpaperList => {
            let _: WallpaperListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for wallpaper list: {e}")))?;
            serde_json::to_value(appearance::list_wallpapers(appearance_paths()?)?)
                .map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WallpaperAdd => {
            let parsed: WallpaperAddArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Provide a local picture path."))?;
            let kept = appearance::add_wallpaper(appearance_paths()?, &parsed)?;
            serde_json::json!({ "wallpaper": kept })
        }
        ActionId::WallpaperRemove => {
            let parsed: WallpaperRemoveArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for wallpaper remove: {e}")))?;
            let source = parsed.wallpaper.parse().map_err(ActionError::invalid_input)?;
            appearance::remove_wallpaper(appearance_paths()?, &source)?;
            serde_json::json!({ "wallpaper": source })
        }
        ActionId::WallpaperAdjust => {
            let parsed: WallpaperAdjustArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for wallpaper adjust: {e}")))?;
            saved_appearance(appearance::apply(appearance_paths()?, &adjustment(parsed)?)?)?
        }
        ActionId::AppearanceReset => {
            let _: AppearanceResetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for appearance reset: {e}")))?;
            saved_appearance(appearance::reset(appearance_paths()?)?)?
        }
        ActionId::AppearanceSync => {
            let paths = appearance_paths()?;
            let _: AppearanceSyncArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for appearance sync: {e}")))?;
            serde_json::to_value(appearance::sync_apps(paths)?).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::ThemeValidate => {
            let parsed: ThemeValidateArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for theme validate: {e}")))?;
            let result = theme::validate(&parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::DefaultAppsGet => {
            let _: DefaultAppsGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for default-apps get: {e}")))?;
            serde_json::json!(default_apps::get(default_apps_paths()?)?)
        }
        ActionId::DefaultAppsSet => {
            let parsed: DefaultAppsSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for default-apps set: {e}")))?;
            serde_json::json!(default_apps::set(default_apps_paths()?, &parsed)?)
        }
        ActionId::AppsList => {
            let _: AppsListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for apps list: {e}")))?;
            let result = apps::list();
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::AppsOpenFolder => {
            let parsed: OpenFolderArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for apps open-folder: {e}")))?;
            serde_json::to_value(apps::open_folder(&parsed)?).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::AppsStart => {
            let parsed: AppsStartArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for apps start: {e}")))?;
            let result = apps::start(&parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::TransferStatus => {
            let parsed: TransferStatusArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for transfer status: {e}")))?;
            serde_json::json!(transfer::status(&parsed)?)
        }
        ActionId::TransferSet => {
            let parsed: TransferSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for transfer set: {e}")))?;
            serde_json::json!(transfer::set(&parsed)?)
        }
        ActionId::TransferDevices => {
            let parsed: TransferDevicesArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for transfer devices: {e}")))?;
            serde_json::json!(transfer::devices(&parsed)?)
        }
        ActionId::TransferSend => {
            let parsed: TransferSendArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for transfer send: {e}")))?;
            serde_json::json!(transfer::send(&parsed)?)
        }
        ActionId::RemoteEnable => {
            let parsed: RemoteEnableArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for remote enable: {e}")))?;
            remote::enable(&parsed)?;
            serde_json::json!({})
        }
        ActionId::RemoteDisable => {
            let parsed: RemoteArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for remote disable: {e}")))?;
            remote::disable(&parsed)?;
            serde_json::json!({})
        }
        ActionId::RemoteStatus => {
            let parsed: RemoteArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for remote status: {e}")))?;
            serde_json::json!(remote::status(&parsed)?)
        }
        ActionId::RemotePair => {
            let parsed: RemotePairArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for remote pair: {e}")))?;
            serde_json::json!(remote::pair(&parsed)?)
        }
        ActionId::RemoteDevices => {
            let parsed: RemoteArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for remote devices: {e}")))?;
            serde_json::json!(remote::devices(&parsed)?)
        }
        ActionId::RemoteRevoke => {
            let parsed: RemoteRevokeArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for remote revoke: {e}")))?;
            remote::revoke(&parsed)?;
            serde_json::json!({})
        }
        ActionId::RemoteName => {
            let parsed: RemoteNameArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for remote name: {e}")))?;
            remote::name(&parsed)?;
            serde_json::json!({})
        }
        ActionId::RecordStart => {
            let parsed: RecordStartArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for record start: {e}")))?;
            serde_json::json!(record::start_with(&parsed, ctx.fulcrum)?)
        }
        ActionId::RecordStop => {
            let parsed: RecordStopArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for record stop: {e}")))?;
            serde_json::json!(record::stop(&parsed)?)
        }
        ActionId::RecordStatus => {
            let parsed: RecordStatusArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for record status: {e}")))?;
            serde_json::json!(record::status(&parsed)?)
        }
        ActionId::RecordPause => {
            let parsed: RecordPauseArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for record pause: {e}")))?;
            serde_json::json!(record::pause(&parsed)?)
        }
        ActionId::RecordResume => {
            let parsed: RecordResumeArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for record resume: {e}")))?;
            serde_json::json!(record::resume(&parsed)?)
        }
        ActionId::RecordDiscard => {
            let parsed: RecordDiscardArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for record discard: {e}")))?;
            record::discard(&parsed)?;
            serde_json::json!({})
        }
        ActionId::InputGet => {
            let paths = ctx
                .input_paths
                .ok_or_else(|| ActionError::unavailable("Input configuration paths are unavailable."))?;
            let _: InputGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for input get: {e}")))?;
            let result = input::get_with(paths, ctx.fulcrum)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::InputSet => {
            let paths = ctx
                .input_paths
                .ok_or_else(|| ActionError::unavailable("Input configuration paths are unavailable."))?;
            let parsed: InputSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for input set: {e}")))?;
            let result = input::set_with(paths, &parsed, ctx.fulcrum)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoundGet => {
            let _: SoundGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for sound get: {e}")))?;
            serde_json::json!(sound::get()?)
        }
        ActionId::SoundSet => {
            let parsed: SoundSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for sound set: {e}")))?;
            serde_json::json!(sound::set(&parsed)?)
        }
        ActionId::BluetoothGet => {
            let _: BluetoothGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for bluetooth get: {e}")))?;
            serde_json::json!(bluetooth::get()?)
        }
        ActionId::BluetoothSet => {
            let parsed: BluetoothSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for bluetooth set: {e}")))?;
            serde_json::json!(bluetooth::set(&parsed)?)
        }
        ActionId::BluetoothScan => {
            let parsed: BluetoothScanArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for bluetooth scan: {e}")))?;
            serde_json::json!(bluetooth::scan(&parsed)?)
        }
        ActionId::BluetoothPair
        | ActionId::BluetoothConnect
        | ActionId::BluetoothDisconnect
        | ActionId::BluetoothRemove => {
            let parsed: BluetoothDeviceArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for bluetooth {act}: {e}")))?;
            let run = match id {
                ActionId::BluetoothPair => bluetooth::pair,
                ActionId::BluetoothConnect => bluetooth::connect,
                ActionId::BluetoothDisconnect => bluetooth::disconnect,
                _ => bluetooth::remove,
            };
            serde_json::json!(run(&parsed)?)
        }
        ActionId::NetworkGet => {
            let _: NetworkGetArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Network get takes no arguments."))?;
            serde_json::json!(network::get())
        }
        ActionId::NetworkSet => {
            let parsed: NetworkSetArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Provide powered as true or false."))?;
            serde_json::json!(network::set(&parsed)?)
        }
        ActionId::NetworkScan => {
            let parsed: NetworkScanArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("Network scan takes only an optional adapter."))?;
            serde_json::json!(network::scan(&parsed)?)
        }
        ActionId::NetworkConnect => {
            let parsed: NetworkConnectArgs = serde_json::from_value(args).map_err(|_| {
                ActionError::invalid_input(
                    "Provide the network's ssid, and only if needed its security, adapter and passphrase_file. Never put a passphrase in an argument.",
                )
            })?;
            serde_json::json!(network::connect(&parsed, None, ctx.passphrase)?)
        }
        ActionId::NetworkDisconnect => {
            let parsed: NetworkDisconnectArgs = serde_json::from_value(args).map_err(|_| {
                ActionError::invalid_input("Network disconnect takes only an optional ssid, security and adapter.")
            })?;
            serde_json::json!(network::disconnect(&parsed)?)
        }
        ActionId::NetworkForget => {
            let parsed: NetworkForgetArgs = serde_json::from_value(args).map_err(|_| {
                ActionError::invalid_input(
                    "Provide the saved network's ssid, and only if needed its security and adapter.",
                )
            })?;
            serde_json::json!(network::forget(&parsed, None)?)
        }
        ActionId::DisplaysList => {
            let _: DisplaysListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for displays list: {e}")))?;
            serde_json::to_value(displays::list_with(ctx.fulcrum)?).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::DisplaysConfigure => {
            let parsed: DisplaysConfigureArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for displays configure: {e}")))?;
            serde_json::to_value(displays::configure_with(&parsed, ctx.fulcrum)?)
                .map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::DisplaysKeep | ActionId::DisplaysRevert => {
            let parsed: DisplayTrialArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for displays {}: {e}", id.act())))?;
            let decided = match id {
                ActionId::DisplaysKeep => displays::keep_with(&parsed, ctx.fulcrum)?,
                _ => displays::revert_with(&parsed, ctx.fulcrum)?,
            };
            serde_json::to_value(decided).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::PowerGet => {
            let paths = ctx
                .power_paths
                .ok_or_else(|| ActionError::unavailable("Power configuration paths are unavailable."))?;
            let _: PowerGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for power get: {e}")))?;
            let result = power::get_with(paths, ctx.fulcrum)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::PowerSet => {
            let paths = ctx
                .power_paths
                .ok_or_else(|| ActionError::unavailable("Power configuration paths are unavailable."))?;
            let parsed: PowerSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for power set: {e}")))?;
            let result = power::set_with(paths, &parsed, ctx.fulcrum)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::PowerLock => {
            let _: PowerLockArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for power lock: {e}")))?;
            serde_json::to_value(power::lock_with(ctx.fulcrum)?).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::IdleArtGet => {
            let _: IdleArtGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for idle-art get: {e}")))?;
            serde_json::to_value(idle_art::get(idle_art_paths()?)?).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::IdleArtSet => {
            let parsed: IdleArtSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for idle-art set: {e}")))?;
            serde_json::to_value(idle_art::set_with(idle_art_paths()?, &parsed)?)
                .map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::IdleArtDisable => {
            let _: IdleArtDisableArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for idle-art disable: {e}")))?;
            idle_art::disable(idle_art_paths()?)?;
            serde_json::to_value(idle_art::get(idle_art_paths()?)?).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsPlacementGet => {
            let _: PlacementGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows placement get: {e}")))?;
            serde_json::to_value(placement::get_with(windows_paths()?, ctx.fulcrum)?)
                .map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsPlacementSet => {
            let parsed: PlacementSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows placement set: {e}")))?;
            serde_json::to_value(placement::set_with(windows_paths()?, &parsed, ctx.fulcrum)?)
                .map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsPlacementCapture => {
            let parsed: PlacementCaptureArgs = serde_json::from_value(args).map_err(|e| {
                ActionError::invalid_input(format!("Invalid arguments for windows placement capture: {e}"))
            })?;
            serde_json::to_value(placement::capture_with(
                windows_paths()?,
                &parsed,
                ctx.windows,
                ctx.fulcrum,
            )?)
            .map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsPlacementReset => {
            let parsed: PlacementResetArgs = serde_json::from_value(args).map_err(|e| {
                ActionError::invalid_input(format!("Invalid arguments for windows placement reset: {e}"))
            })?;
            serde_json::to_value(placement::reset_with(windows_paths()?, &parsed, ctx.fulcrum)?)
                .map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::PowerRestart | ActionId::PowerOff | ActionId::PowerSleep => {
            let act = match id {
                ActionId::PowerRestart => PowerAct::Restart,
                ActionId::PowerOff => PowerAct::Off,
                _ => PowerAct::Sleep,
            };
            let _: PowerActArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for power {}: {e}", act.name())))?;
            let result = power::run_act_at(ctx.root_helper_socket, act)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SystemCopyCreate => {
            let parsed: SystemCopyCreateArgs = serde_json::from_value(args).map_err(|_| {
                ActionError::invalid_input("Give only the optional delegated setting for system-copy create.")
            })?;
            serde_json::json!(system_copies()?.create_for(parsed, ctx.cancelled)?)
        }
        ActionId::SystemCopyList => {
            let _: SystemCopyListArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("System-copy list takes no arguments."))?;
            serde_json::json!(system_copies()?.list()?)
        }
        ActionId::SystemCopyRun => {
            let parsed: SystemCopyRunArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for system-copy run: {e}")))?;
            serde_json::json!(system_copies()?.run(&parsed, ctx.cancelled, &mut on_output)?)
        }
        ActionId::SystemCopyChanges => {
            let parsed: SystemCopyChangesArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for system-copy changes: {e}")))?;
            serde_json::json!(system_copies()?.changes(&parsed, ctx.cancelled)?)
        }
        ActionId::SystemCopyDiscard => {
            let parsed: SystemCopyDiscardArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for system-copy discard: {e}")))?;
            serde_json::json!(system_copies()?.discard(&parsed, ctx.cancelled)?)
        }
        ActionId::SystemCopyApply => {
            let parsed: SystemCopyApplyArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for system-copy apply: {e}")))?;
            serde_json::json!(system_copies()?.apply(ctx.root_helper_socket, &parsed, ctx.cancelled, on_output)?)
        }
        ActionId::SystemCopyUndo => {
            let parsed: SystemCopyUndoArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for system-copy undo: {e}")))?;
            serde_json::json!(system_copy::undo_at(ctx.root_helper_socket, &parsed, on_output)?)
        }
        ActionId::SystemCopyApplied => {
            let _: SystemCopyAppliedArgs = serde_json::from_value(args)
                .map_err(|_| ActionError::invalid_input("System-copy applied takes no arguments."))?;
            serde_json::json!(system_copy::applied_at(ctx.root_helper_socket)?)
        }
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => {
            let parsed: SnapshotLabelArgs = serde_json::from_value(args).map_err(|e| {
                ActionError::invalid_input(format!("Invalid arguments for snapshots {}: {e}", id.act()))
            })?;
            let result = if id == ActionId::SnapshotsCreate {
                snapshots::create_at(ctx.root_helper_socket, &parsed.label)?
            } else {
                snapshots::restore_at(ctx.root_helper_socket, &parsed.label)?
            };
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SnapshotsList => {
            let _: SnapshotsListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for snapshots list: {e}")))?;
            let result = snapshots::list_at(ctx.root_helper_socket)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareSearch => {
            let parsed: SoftwareSearchArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software search: {e}")))?;
            let limit = parsed.limit.map(software::validate_search_limit).transpose()?;
            let most = limit.unwrap_or(software::DEFAULT_SEARCH_LIMIT);
            let mut result = software::search(&parsed.query, Some(most))?;
            if limit.is_none() {
                result.keep_within(software::DEFAULT_SEARCH_BYTES)?;
            }
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareShow => {
            let parsed: SoftwareShowArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software show: {e}")))?;
            let result = software::show(&parsed.package)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareInstall => {
            let parsed: SoftwareInstallArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software install: {e}")))?;
            let result = software::install_at(ctx.root_helper_socket, ctx.vendor_apps, &parsed.packages, on_output)
                .map_err(updates::note_install_refusal)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareRemove => {
            let parsed: SoftwareRemoveArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software remove: {e}")))?;
            let result = software::remove_at(ctx.root_helper_socket, ctx.vendor_apps, &parsed.packages, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareUpdate => {
            let _: SoftwareUpdateArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software update: {e}")))?;
            let result = software::update_at(ctx.root_helper_socket, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareCheck => {
            let _: SoftwareCheckArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software check: {e}")))?;
            let result = updates::check(&Jobs::for_user()?, ctx.vendor_apps)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareUpdateEverything => {
            let parsed: SoftwareUpdateEverythingArgs = serde_json::from_value(args).map_err(|e| {
                ActionError::invalid_input(format!("Invalid arguments for software update-everything: {e}"))
            })?;
            let mut on_output = on_output;
            let result = updates::update_everything(parsed, ctx.root_helper_socket, ctx.vendor_apps, &mut on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareProgress => {
            let parsed: SoftwareProgressArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software progress: {e}")))?;
            let result = updates::progress(&Jobs::for_user()?, parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::ServicesList => {
            let _: ServicesListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for services list: {e}")))?;
            let result = services::list()?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::ServicesShow => {
            let parsed: ServiceNameArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for services show: {e}")))?;
            let result = services::show(&parsed.name)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::TimeZoneGet => {
            let _: TimeZoneGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for time-zone get: {e}")))?;
            let result = TimeZonePaths::system().current();
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::TimeZoneList => {
            let parsed: TimeZoneListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for time-zone list: {e}")))?;
            let result = time_zone::list(&TimeZonePaths::system(), &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::TimeZoneSet => {
            let parsed: TimeZoneSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for time-zone set: {e}")))?;
            let result = time_zone::set_at(ctx.root_helper_socket, &parsed.zone)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::ClockStatus => {
            let _: ClockStatusArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for clock status: {e}")))?;
            let result = time_zone::clock_status()?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::ZoneSuggestionsGet => {
            let _: ZoneSuggestionsGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for zone-suggestions get: {e}")))?;
            serde_json::json!(zone_suggestions::get(zone_suggestions_paths()?)?)
        }
        ActionId::ZoneSuggestionsSet => {
            let parsed: ZoneSuggestionsSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for zone-suggestions set: {e}")))?;
            serde_json::json!(zone_suggestions::set(zone_suggestions_paths()?, &parsed)?)
        }
        ActionId::DiagnosticsCore => {
            let parsed: CoreNameArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for diagnostics core: {e}")))?;
            let result = diagnostics::core_at(ctx.root_helper_socket, &parsed.name, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::ServicesStart
        | ActionId::ServicesStop
        | ActionId::ServicesRestart
        | ActionId::ServicesEnable
        | ActionId::ServicesDisable => {
            let act = match id {
                ActionId::ServicesStart => ServiceAct::Start,
                ActionId::ServicesStop => ServiceAct::Stop,
                ActionId::ServicesEnable => ServiceAct::Enable,
                ActionId::ServicesDisable => ServiceAct::Disable,
                _ => ServiceAct::Restart,
            };
            let parsed: ServiceNameArgs = serde_json::from_value(args).map_err(|e| {
                ActionError::invalid_input(format!("Invalid arguments for services {}: {e}", act.name()))
            })?;
            let result = services::run_act_at(ctx.root_helper_socket, act, &parsed.name, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsList => {
            let _: WindowsListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows list: {e}")))?;
            let result = windows::list(ctx.windows)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WorkspacesShow => {
            let parsed: WorkspacesShowRequest = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for workspaces show: {e}")))?;
            let result = parsed.run(ctx.windows)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsMove => {
            let parsed: WindowsMoveRequest = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows move: {e}")))?;
            let result = parsed.run(ctx.windows)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsFocus => {
            let parsed: WindowsFocusRequest = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows focus: {e}")))?;
            let result = parsed.run(ctx.windows)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsClose => {
            let parsed: WindowsCloseArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows close: {e}")))?;
            let result = windows::close_window(ctx.windows, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsMinimize => {
            let parsed: WindowsMinimizeArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows minimize: {e}")))?;
            let result = windows::minimize_window(ctx.windows, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsUnminimize => {
            let parsed: WindowsUnminimizeArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows unminimize: {e}")))?;
            let result = windows::unminimize_window(ctx.windows, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsList => {
            let _: VendorAppsListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps list: {e}")))?;
            let result = ctx.vendor_apps.list()?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsShow => {
            let parsed: VendorAppsShowArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps show: {e}")))?;
            let result = ctx.vendor_apps.show(&parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsSave => {
            let parsed: VendorAppSaveArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps save: {e}")))?;
            let result = ctx.vendor_apps.save(&parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsDiscard => {
            let parsed: VendorAppsDiscardArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps discard: {e}")))?;
            let result = ctx.vendor_apps.discard(&parsed.name)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsInstall => {
            let parsed: VendorAppsInstallArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps install: {e}")))?;
            let result = ctx
                .vendor_apps
                .install(ctx.root_helper_socket, &parsed, &text_alone(on_output))
                .map_err(updates::note_install_refusal)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsAddWebsite => {
            let parsed: VendorAppsAddWebsiteArgs = serde_json::from_value(args).map_err(|e| {
                ActionError::invalid_input(format!("Invalid arguments for vendor-apps add-website: {e}"))
            })?;
            let result = ctx.vendor_apps.add_website(&parsed, &text_alone(on_output))?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsNext => {
            let parsed: VendorAppsNextArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps next: {e}")))?;
            let result = ctx.vendor_apps.next(&parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsRemove => {
            let parsed: VendorAppsRemoveArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps remove: {e}")))?;
            let tell = text_alone(on_output);
            let removed = ctx.vendor_apps.remove(ctx.root_helper_socket, &parsed, &tell);
            if !ctx.vendor_apps.is_installed(&parsed.name) {
                waits_no_more(&parsed.name, None, &tell);
            }
            let result = removed?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsUpdate => {
            let parsed: VendorAppsUpdateArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps update: {e}")))?;
            let tell = text_alone(on_output);
            let result = ctx
                .vendor_apps
                .update(ctx.root_helper_socket, &parsed.names, &|progress| {
                    if let Progress::UpToDate { app, updated_to } = progress {
                        waits_no_more(app, updated_to, &tell);
                    }
                    tell(progress);
                })?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsCheck => {
            let parsed: VendorAppsCheckArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps check: {e}")))?;
            let result = ctx.vendor_apps.check(&parsed.names)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
    };
    Ok((id, value))
}

fn waits_no_more(app: &str, updated_to: Option<&str>, tell: OnProgress<'_>) {
    if let Err(e) = Jobs::for_user().and_then(|jobs| updates::waits_no_more(&jobs, app, updated_to)) {
        let missed = format!(
            "The result of the last update may still name {app} as not updated. {}\n",
            e.message
        );
        tell(Progress::Text(OutputStream::Stderr, &missed));
    }
}
