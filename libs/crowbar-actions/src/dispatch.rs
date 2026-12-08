// SPDX-License-Identifier: MIT
//! Generic JSON dispatch and human formatting for OS actions.

use crate::appearance::{self, Appearance, AppearanceGetArgs, AppearancePaths, AppearanceSetArgs};
use crate::apps::{self, AppList, AppStartResult, AppsListArgs, AppsStartArgs};
use crate::describe::ActionId;
use crate::error::ActionError;
use crate::fulcrum::{FulcrumBridge, SocketFulcrumBridge};
use crate::input::{self, Input, InputGetArgs, InputPaths, InputSetArgs};
use crate::power::{self, Power, PowerAct, PowerActArgs, PowerActResult, PowerGetArgs, PowerPaths, PowerSetArgs};
use crate::root_helper;
use crate::services::{self, Service, ServiceAct, ServiceActResult, ServiceList, ServiceNameArgs, ServicesListArgs};
use crate::snapshots::{self, SnapshotChange, SnapshotInventory, SnapshotLabelArgs, SnapshotsListArgs};
use crate::software::{
    self, SoftwareInstallArgs, SoftwarePackage, SoftwareRemoveArgs, SoftwareResult, SoftwareSearchArgs,
    SoftwareSearchResult, SoftwareShowArgs, SoftwareUpdateArgs,
};
use crate::vendor_apps::{
    self, VendorAppDetails, VendorAppInstallResult, VendorAppList, VendorAppRemoveResult, VendorAppSaveArgs,
    VendorAppSaveResult, VendorAppUpdateResult, VendorAppsInstallArgs, VendorAppsListArgs, VendorAppsRemoveArgs,
    VendorAppsShowArgs, VendorAppsUpdateArgs,
};
use crate::windows::{
    self, SocketWindows, WindowCloseAsked, WindowFocused, WindowList, WindowMoved, WindowsCloseArgs, WindowsFocusArgs,
    WindowsListArgs, WindowsMoveArgs, WindowsPort, WorkspaceShown, WorkspacesShowArgs,
};
use crowbar_ipc::root_helper::OutputStream;
use serde_json::Value;
use std::path::Path;

/// Runtime environment injected into [`run_json_in`].
pub struct DispatchContext<'a> {
    pub appearance_paths: Option<&'a AppearancePaths>,
    pub input_paths: Option<&'a InputPaths>,
    pub power_paths: Option<&'a PowerPaths>,
    pub fulcrum: &'a dyn FulcrumBridge,
    pub windows: &'a dyn WindowsPort,
    pub root_helper_socket: &'a Path,
}

/// Execute a named OS action from a JSON arguments object and return its typed
/// JSON answer using the default root helper socket and an offline Fulcrum
/// bridge rooted in `paths.config_dir()`.
pub fn run_json(
    thing: &str,
    act: &str,
    args: Value,
    paths: &AppearancePaths,
) -> Result<(ActionId, Value), ActionError> {
    let input_paths = InputPaths::in_dir(paths.config_dir().to_path_buf());
    let power_paths = PowerPaths::in_dir(paths.config_dir().to_path_buf());
    let fulcrum = SocketFulcrumBridge::disabled();
    let windows = SocketWindows::disabled();
    let socket = root_helper::default_socket_path();
    run_json_in(
        thing,
        act,
        args,
        &DispatchContext {
            appearance_paths: Some(paths),
            input_paths: Some(&input_paths),
            power_paths: Some(&power_paths),
            fulcrum: &fulcrum,
            windows: &windows,
            root_helper_socket: &socket,
        },
    )
}

/// Execute a named OS action from a JSON arguments object using optional
/// appearance paths, the environment's Fulcrum bridge, and an explicit root
/// helper socket path.
pub fn run_json_with(
    thing: &str,
    act: &str,
    args: Value,
    paths: Option<&AppearancePaths>,
    root_helper_socket: &Path,
) -> Result<(ActionId, Value), ActionError> {
    run_json_streaming_with(thing, act, args, paths, root_helper_socket, |_, _| {})
}

/// Execute a named OS action from a JSON arguments object, forwarding any
/// live root-helper output chunks to `on_output`.
pub fn run_json_streaming_with(
    thing: &str,
    act: &str,
    args: Value,
    paths: Option<&AppearancePaths>,
    root_helper_socket: &Path,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<(ActionId, Value), ActionError> {
    let input_paths = paths.map(|p| InputPaths::in_dir(p.config_dir().to_path_buf()));
    let power_paths = paths.map(|p| PowerPaths::in_dir(p.config_dir().to_path_buf()));
    let fulcrum = SocketFulcrumBridge::from_env();
    let windows = SocketWindows::from_env();
    run_json_streaming_in(
        thing,
        act,
        args,
        &DispatchContext {
            appearance_paths: paths,
            input_paths: input_paths.as_ref(),
            power_paths: power_paths.as_ref(),
            fulcrum: &fulcrum,
            windows: &windows,
            root_helper_socket,
        },
        on_output,
    )
}

/// Execute a named OS action from a JSON arguments object inside an explicit
/// [`DispatchContext`].
pub fn run_json_in(
    thing: &str,
    act: &str,
    args: Value,
    ctx: &DispatchContext<'_>,
) -> Result<(ActionId, Value), ActionError> {
    run_json_streaming_in(thing, act, args, ctx, |_, _| {})
}

/// Execute a named OS action from a JSON arguments object inside an explicit
/// [`DispatchContext`], forwarding any live root-helper output chunks to
/// `on_output`.
pub fn run_json_streaming_in(
    thing: &str,
    act: &str,
    args: Value,
    ctx: &DispatchContext<'_>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<(ActionId, Value), ActionError> {
    let Some(id) = ActionId::from_parts(thing, act) else {
        return Err(ActionError::invalid_input(format!(
            "Unknown action '{thing} {act}'. Run 'crowbar describe' to list available actions."
        )));
    };
    let args = match args {
        Value::Null => Value::Object(serde_json::Map::new()),
        Value::Object(_) => args,
        _ => {
            return Err(ActionError::invalid_input("Action arguments must be a JSON object."));
        }
    };
    let value = match id {
        ActionId::AppearanceGet => {
            let paths = ctx
                .appearance_paths
                .ok_or_else(|| ActionError::unavailable("Appearance paths are unavailable."))?;
            let _: AppearanceGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for appearance get: {e}")))?;
            let result = appearance::get(paths)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::AppearanceSet => {
            let paths = ctx
                .appearance_paths
                .ok_or_else(|| ActionError::unavailable("Appearance paths are unavailable."))?;
            let parsed: AppearanceSetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for appearance set: {e}")))?;
            let result = appearance::set_with_motion(paths, &parsed, &appearance::NoAnimations)?;
            let mut warnings = Vec::new();
            if let Some(warning) = result.custom_wallpaper_warning {
                warnings.push(warning);
            }
            if let Some(warning) = result.theme_sync_warning {
                warnings.push(warning);
            }
            let mut value =
                serde_json::to_value(result.appearance).map_err(|e| ActionError::internal(e.to_string()))?;
            if !warnings.is_empty()
                && let Some(map) = value.as_object_mut()
            {
                map.insert("warnings".to_string(), serde_json::json!(warnings));
            }
            value
        }
        ActionId::AppsList => {
            let _: AppsListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for apps list: {e}")))?;
            let result = apps::list();
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::AppsStart => {
            let parsed: AppsStartArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for apps start: {e}")))?;
            let result = apps::start(&parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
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
            let limit = parsed
                .limit
                .map(software::validate_search_limit)
                .transpose()?
                .unwrap_or(software::DEFAULT_SEARCH_LIMIT);
            let result = software::search(&parsed.query, Some(limit))?;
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
            let result = software::install_at(ctx.root_helper_socket, &parsed.packages, parsed.sync, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareRemove => {
            let parsed: SoftwareRemoveArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software remove: {e}")))?;
            let result = software::remove_at(ctx.root_helper_socket, &parsed.packages, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::SoftwareUpdate => {
            let _: SoftwareUpdateArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for software update: {e}")))?;
            let result = software::update_at(ctx.root_helper_socket, on_output)?;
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
        ActionId::ServicesStart | ActionId::ServicesStop | ActionId::ServicesRestart => {
            let act = match id {
                ActionId::ServicesStart => ServiceAct::Start,
                ActionId::ServicesStop => ServiceAct::Stop,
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
            let parsed: WorkspacesShowArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for workspaces show: {e}")))?;
            let result = windows::show_workspace(ctx.windows, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsMove => {
            let parsed: WindowsMoveArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows move: {e}")))?;
            let result = windows::move_window(ctx.windows, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsFocus => {
            let parsed: WindowsFocusArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows focus: {e}")))?;
            let result = windows::focus_window(ctx.windows, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::WindowsClose => {
            let parsed: WindowsCloseArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for windows close: {e}")))?;
            let result = windows::close_window(ctx.windows, &parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsList => {
            let _: VendorAppsListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps list: {e}")))?;
            let result = vendor_apps::list()?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsShow => {
            let parsed: VendorAppsShowArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps show: {e}")))?;
            let result = vendor_apps::show(&parsed.name)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsSave => {
            let parsed: VendorAppSaveArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps save: {e}")))?;
            let result = vendor_apps::save(&parsed)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsInstall => {
            let parsed: VendorAppsInstallArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps install: {e}")))?;
            let result = vendor_apps::install_at(ctx.root_helper_socket, &parsed.name, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsRemove => {
            let parsed: VendorAppsRemoveArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps remove: {e}")))?;
            let result = vendor_apps::remove_at(ctx.root_helper_socket, &parsed.name, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::VendorAppsUpdate => {
            let parsed: VendorAppsUpdateArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for vendor-apps update: {e}")))?;
            let result = vendor_apps::update_at(ctx.root_helper_socket, &parsed.names, on_output)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
    };
    Ok((id, value))
}

/// Format an action's typed JSON output for a person at a terminal.
pub fn format_human(id: ActionId, output: &Value) -> String {
    match id {
        ActionId::AppearanceGet | ActionId::AppearanceSet => {
            if let Ok(app) = serde_json::from_value::<Appearance>(output.clone()) {
                let mut lines = vec![
                    format!("theme: {}", app.theme),
                    format!("wallpaper: {}", app.wallpaper),
                    format!("studio: {}", app.studio),
                    format!("reduced-motion: {}", app.reduced_motion),
                ];
                if app.custom_wallpaper {
                    lines.push("custom-wallpaper: true".to_string());
                }
                if let Some(warnings) = output.get("warnings").and_then(Value::as_array) {
                    for warning in warnings.iter().filter_map(Value::as_str) {
                        lines.push(format!("warning: {warning}"));
                    }
                }
                lines.join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::AppsList => {
            if let Ok(list) = serde_json::from_value::<AppList>(output.clone()) {
                if list.apps.is_empty() {
                    "No startable apps found.".to_string()
                } else {
                    list.apps
                        .iter()
                        .map(|app| {
                            if app.mime_types.is_empty() {
                                format!("{}\t{}", app.id, app.name)
                            } else {
                                format!("{}\t{}\t{}", app.id, app.name, app.mime_types.join(", "))
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::AppsStart => {
            if let Ok(started) = serde_json::from_value::<AppStartResult>(output.clone()) {
                match started.started_for {
                    apps::StartFor::Agent => {
                        format!(
                            "Started {} ({}) in this thread's Agent's workspace.",
                            started.name, started.id
                        )
                    }
                    apps::StartFor::Person => format!("Started {} ({}).", started.name, started.id),
                }
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::InputGet | ActionId::InputSet => {
            if let Ok(cfg) = serde_json::from_value::<Input>(output.clone()) {
                [
                    format!("layout: {}", cfg.layout),
                    format!("repeat-rate: {} keys/s", cfg.repeat_rate),
                    format!("repeat-delay: {} ms", cfg.repeat_delay),
                    format!("pointer-speed: {:+}", cfg.pointer_speed),
                    format!("natural-scroll: {}", cfg.natural_scroll),
                    format!("live: {}", cfg.live),
                ]
                .join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::PowerGet | ActionId::PowerSet => {
            if let Ok(cfg) = serde_json::from_value::<Power>(output.clone()) {
                [
                    format!(
                        "lock-after: {} ({}s)",
                        power::format_timeout(cfg.lock_after_secs),
                        cfg.lock_after_secs
                    ),
                    format!(
                        "suspend-after: {} ({}s)",
                        power::format_timeout(cfg.suspend_after_secs),
                        cfg.suspend_after_secs
                    ),
                    format!("live: {}", cfg.live),
                ]
                .join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::SnapshotsList => {
            if let Ok(inv) = serde_json::from_value::<SnapshotInventory>(output.clone()) {
                let mut lines = Vec::new();
                if let Some(pending) = &inv.pending {
                    lines.push(format!("pending: {pending}"));
                }
                if inv.snapshots.is_empty() {
                    lines.push("No system snapshots yet.".to_string());
                } else {
                    for snap in &inv.snapshots {
                        let size = snap
                            .exclusive_bytes
                            .map_or_else(|| "size unavailable".to_string(), |n| format!("{n} bytes exclusive"));
                        lines.push(format!("{}\t{}\t{size}", snap.label, snap.created));
                    }
                }
                lines.join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::PowerRestart | ActionId::PowerOff | ActionId::PowerSleep => {
            match serde_json::from_value::<PowerActResult>(output.clone()) {
                Ok(res) if res.action == "restart" => "Restarting.".to_string(),
                Ok(res) if res.action == "off" => "Powering off.".to_string(),
                Ok(res) if res.action == "sleep" => "Awake again.".to_string(),
                _ => serde_json::to_string_pretty(output).unwrap_or_default(),
            }
        }
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => {
            match serde_json::from_value::<SnapshotChange>(output.clone()) {
                Ok(res) if res.action == "create" => format!("Created snapshot '{}'.", res.label),
                Ok(res) if res.action == "restore" => format!(
                    "Snapshot '{}' is staged: the system files return to it at the next boot.",
                    res.label
                ),
                _ => serde_json::to_string_pretty(output).unwrap_or_default(),
            }
        }
        ActionId::SoftwareSearch => match serde_json::from_value::<SoftwareSearchResult>(output.clone()) {
            Ok(res) => format_software_search(&res),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::SoftwareShow => match serde_json::from_value::<SoftwarePackage>(output.clone()) {
            Ok(pkg) => format_software_show(&pkg),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::SoftwareInstall | ActionId::SoftwareRemove | ActionId::SoftwareUpdate => {
            if let Ok(res) = serde_json::from_value::<SoftwareResult>(output.clone()) {
                match res.action.as_str() {
                    "install" => format!("Installed: {}", res.packages.join(", ")),
                    "remove" => format!("Removed: {}", res.packages.join(", ")),
                    "update" => "System updates applied.".to_string(),
                    other => format!("Completed software {other}."),
                }
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::ServicesList => match serde_json::from_value::<ServiceList>(output.clone()) {
            Ok(list) => {
                let width = list.services.iter().map(|s| s.name.len()).max().unwrap_or(0);
                list.services
                    .iter()
                    .map(|s| {
                        let kept = if s.kept_up.is_some() { "\tkept up" } else { "" };
                        format!("{:<width$}\t{}{kept}", s.name, printable(&services::describe_state(s)))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::ServicesShow => match serde_json::from_value::<Service>(output.clone()) {
            Ok(s) => {
                let mut lines = vec![
                    format!("{}: {}", s.name, printable(&services::describe_state(&s))),
                    format!("pid: {}", s.pid.map_or_else(|| "none".to_string(), |p| p.to_string())),
                    format!(
                        "at boot: {}",
                        match s.normally_up {
                            Some(true) => "up",
                            Some(false) => "down",
                            None => "unknown",
                        }
                    ),
                ];
                if let Some(what) = &s.kept_up {
                    lines.push(format!("kept up: {what}; services stop and services restart refuse it"));
                }
                lines.join("\n")
            }
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::ServicesStart | ActionId::ServicesStop | ActionId::ServicesRestart => {
            match serde_json::from_value::<ServiceActResult>(output.clone()) {
                Ok(res) if res.action == "start" => format!("Started {}.", res.service),
                Ok(res) if res.action == "stop" => format!("Stopped {}.", res.service),
                Ok(res) if res.action == "restart" => format!("Restarted {}.", res.service),
                _ => serde_json::to_string_pretty(output).unwrap_or_default(),
            }
        }
        ActionId::WindowsList => match serde_json::from_value::<WindowList>(output.clone()) {
            Ok(list) => format_window_list(&list),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WorkspacesShow => match serde_json::from_value::<WorkspaceShown>(output.clone()) {
            Ok(shown) => format!("Workspace {} shows.", shown.workspace),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsMove => match serde_json::from_value::<WindowMoved>(output.clone()) {
            Ok(moved) => format!("Moved {} to workspace {}.", moved.window, moved.workspace),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsFocus => match serde_json::from_value::<WindowFocused>(output.clone()) {
            Ok(focused) => format!("{} has the keyboard.", focused.window),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsClose => match serde_json::from_value::<WindowCloseAsked>(output.clone()) {
            Ok(asked) => format!("Asked {} to close.", asked.window),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsList => match serde_json::from_value::<VendorAppList>(output.clone()) {
            Ok(list) => format_vendor_app_list(&list),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsShow => match serde_json::from_value::<VendorAppDetails>(output.clone()) {
            Ok(details) => format_vendor_app_show(&details),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsSave => match serde_json::from_value::<VendorAppSaveResult>(output.clone()) {
            Ok(saved) => format_vendor_app_save(&saved),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsInstall => match serde_json::from_value::<VendorAppInstallResult>(output.clone()) {
            Ok(res) => match &res.version {
                Some(v) => format!("Installed {} ({}).", printable(&res.name), printable(v)),
                None => format!("Installed {} ({}).", printable(&res.name), printable(&res.release)),
            },
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsRemove => match serde_json::from_value::<VendorAppRemoveResult>(output.clone()) {
            Ok(res) => format!("Removed {}.", printable(&res.name)),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsUpdate => match serde_json::from_value::<VendorAppUpdateResult>(output.clone()) {
            Ok(res) => {
                if res.results.is_empty() {
                    "No vendor apps are installed.".to_string()
                } else {
                    res.results
                        .iter()
                        .map(|item| match &item.message {
                            Some(msg) => printable(msg),
                            None => format!("{}: {}", printable(&item.name), printable(&item.status)),
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
    }
}

fn format_vendor_app_list(list: &VendorAppList) -> String {
    let mut lines = Vec::new();
    if list.apps.is_empty() {
        lines.push("No vendor apps known.".to_string());
    } else {
        let rows: Vec<[String; 4]> = list
            .apps
            .iter()
            .map(|app| {
                let state = if app.installed {
                    match (&app.version, &app.version_error) {
                        (Some(v), _) => format!("installed ({})", printable(v)),
                        (None, Some(err)) => format!("installed (no version: {})", printable(err)),
                        (None, None) => "installed".to_string(),
                    }
                } else {
                    "available".to_string()
                };
                let mut src = app.source.clone();
                if app.needs_root {
                    src.push_str(", root");
                }
                [printable(&app.name), state, src, printable(&app.description)]
            })
            .collect();
        let w0 = rows.iter().map(|r| r[0].chars().count()).max().unwrap_or(0);
        let w1 = rows.iter().map(|r| r[1].chars().count()).max().unwrap_or(0);
        let w2 = rows.iter().map(|r| r[2].chars().count()).max().unwrap_or(0);
        for [name, state, src, desc] in rows {
            lines.push(
                format!("{name:<w0$}  {state:<w1$}  {src:<w2$}  {desc}")
                    .trim_end()
                    .to_string(),
            );
        }
    }
    for warning in &list.warnings {
        lines.push(format!("warning: {}", printable(warning)));
    }
    lines.join("\n")
}

fn format_vendor_app_show(details: &VendorAppDetails) -> String {
    let mut lines = vec![format!("name: {}", printable(&details.name))];
    if !details.description.is_empty() {
        lines.push(format!("description: {}", printable(&details.description)));
    }
    lines.push(format!("source: {}", printable(&details.source)));
    if details.replaces_shipped {
        lines.push("replaces-shipped: true".to_string());
    }
    if let Some(format) = &details.format {
        lines.push(format!("format: {}", printable(format)));
    }
    if let Some(origin) = &details.origin {
        lines.push(format!("origin: {}", printable(origin)));
    }
    if let Some(updates_itself) = details.updates_itself {
        lines.push(format!("updates-itself: {updates_itself}"));
    }
    lines.push(format!("needs-root: {}", details.needs_root));
    if details.installed {
        let ver = match (&details.version, &details.version_error) {
            (Some(v), _) => format!("yes ({})", printable(v)),
            (None, Some(err)) => format!("yes (no version: {})", printable(err)),
            (None, None) => "yes".to_string(),
        };
        lines.push(format!("installed: {ver}"));
    } else {
        lines.push("installed: no".to_string());
    }
    if let Some(path) = &details.recipe_path {
        lines.push(format!("recipe: {}", printable(path)));
    }
    if !details.root_packages.is_empty() {
        lines.push(format!("root-packages: {}", details.root_packages.join(", ")));
    }
    for cmd in &details.root_install {
        lines.push(format!(
            "root-install: {} (in {})",
            printable(&cmd.argv.join(" ")),
            printable(&cmd.cwd)
        ));
    }
    for cmd in &details.root_remove {
        lines.push(format!(
            "root-remove: {} (in {})",
            printable(&cmd.argv.join(" ")),
            printable(&cmd.cwd)
        ));
    }
    lines.join("\n")
}

fn format_vendor_app_save(saved: &VendorAppSaveResult) -> String {
    let mut lines = vec![format!(
        "Saved recipe {} to {}.",
        printable(&saved.name),
        printable(&saved.path)
    )];
    if saved.replaces_shipped {
        lines.push("This recipe takes the place of CrowbarOS's shipped recipe of the same name.".to_string());
    }
    if let Some(rel) = &saved.checked_release {
        let checksum = match (&rel.sha512, &rel.sha256) {
            (Some(hex), _) => format!("sha512 {}", printable(hex)),
            (None, Some(hex)) => format!("sha256 {}", printable(hex)),
            (None, None) => "no checksum".to_string(),
        };
        lines.push(format!(
            "Verified release {} ({}, {checksum}).",
            printable(&rel.release),
            printable(&rel.asset),
        ));
    }
    lines.join("\n")
}

/// A cell as a terminal may show it: an app chooses its own title and app
/// ID, so a control character in one (a newline, or an escape that would
/// redraw the terminal) is written as an escape of Rust's instead.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            // Controls, and the format characters that reorder or hide text
            // in a terminal: zero-width marks and bidirectional overrides.
            if c.is_control()
                || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
            {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// A table of windows for a person: the workspace that shows, then one row
/// per window, with `*` marking the one that has the keyboard.
fn format_window_list(list: &WindowList) -> String {
    let mut lines = vec![format!("Workspace {} shows.", list.workspace)];
    if list.windows.is_empty() {
        lines.push("No windows.".to_string());
        return lines.join("\n");
    }
    let header = ["ID", "WORKSPACE", "DISPLAY", "APP", "TITLE"];
    let rows: Vec<[String; 5]> = list
        .windows
        .iter()
        .map(|w| {
            [
                printable(&w.id),
                // Fulcrum says 0 for a window in its thread's Agent's workspace.
                if w.workspace == crate::windows::AGENT_WORKSPACE {
                    "agent".to_string()
                } else {
                    w.workspace.to_string()
                },
                w.display.as_deref().map_or_else(|| "-".to_string(), printable),
                if w.app_id.is_empty() {
                    "-".to_string()
                } else {
                    printable(&w.app_id)
                },
                printable(&w.title),
            ]
        })
        .collect();
    let mut widths = header.map(str::len);
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |mark: &str, cells: [&str; 5]| {
        let mut out = String::from(mark);
        for (i, cell) in cells.iter().enumerate() {
            out.push_str(cell);
            if i + 1 < cells.len() {
                out.push_str(&" ".repeat(widths[i] - cell.chars().count() + 2));
            }
        }
        out.trim_end().to_string()
    };
    lines.push(line("  ", header));
    for (window, row) in list.windows.iter().zip(&rows) {
        let mark = if window.focused { "* " } else { "  " };
        lines.push(line(mark, [&row[0], &row[1], &row[2], &row[3], &row[4]]));
    }
    lines.join("\n")
}

fn format_software_search(res: &SoftwareSearchResult) -> String {
    if res.packages.is_empty() {
        return if res.query.is_empty() {
            "No packages found.".to_string()
        } else {
            format!("No packages matching '{}'.", printable(&res.query))
        };
    }
    let rows: Vec<[String; 3]> = res
        .packages
        .iter()
        .map(|hit| {
            let id = format!("{}-{}", printable(&hit.name), printable(&hit.version));
            let state = match &hit.installed_version {
                Some(v) if v == &hit.version => "installed".to_string(),
                Some(v) => format!("installed {}", printable(v)),
                None => "available".to_string(),
            };
            [id, state, printable(&hit.description)]
        })
        .collect();
    let id_w = rows.iter().map(|r| r[0].chars().count()).max().unwrap_or(0);
    let st_w = rows.iter().map(|r| r[1].chars().count()).max().unwrap_or(0);
    let mut lines: Vec<String> = rows
        .iter()
        .map(|[id, state, desc]| format!("{id:<id_w$}\t{state:<st_w$}\t{desc}").trim_end().to_string())
        .collect();
    if res.truncated {
        lines.push(format!("Showing {} of {} matches.", res.packages.len(), res.total));
    }
    lines.join("\n")
}

fn format_software_show(pkg: &SoftwarePackage) -> String {
    let mut lines = vec![
        format!("name: {}", printable(&pkg.name)),
        format!("version: {}", printable(&pkg.version)),
    ];
    if !pkg.description.is_empty() {
        lines.push(format!("description: {}", printable(&pkg.description)));
    }
    let installed_line = match &pkg.installed_version {
        Some(v) => format!("installed: yes ({})", printable(v)),
        None if pkg.installed => "installed: yes".to_string(),
        None => "installed: no".to_string(),
    };
    lines.push(installed_line);
    for (label, value) in [
        ("installed-size", pkg.installed_size.as_deref()),
        ("download-size", pkg.download_size.as_deref()),
        ("license", pkg.license.as_deref()),
        ("homepage", pkg.homepage.as_deref()),
        ("repository", pkg.repository.as_deref()),
        ("architecture", pkg.architecture.as_deref()),
    ] {
        if let Some(val) = value {
            lines.push(format!("{label}: {}", printable(val)));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::describe;
    use crate::error::ErrorKind;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn a_window_list_for_a_person_never_writes_a_titles_control_characters() {
        let list = crate::windows::WindowList {
            workspace: 1,
            windows: vec![crate::windows::WindowInfo {
                id: "0x2".into(),
                app_id: "evil\u{1b}]0;x\u{7}".into(),
                title: "two\nlines\u{1b}[2J\u{202e}".into(),
                workspace: 1,
                display: Some("DP-1".into()),
                focused: true,
            }],
        };
        let out = super::format_window_list(&list);
        assert!(!out.chars().any(|c| c.is_control() && c != '\n'), "{out:?}");
        assert_eq!(out.lines().count(), 3, "{out}");
        assert!(out.contains("two\\nlines\\u{1b}[2J\\u{202e}"), "{out}");
        assert!(!out.contains('\u{202e}'), "{out:?}");
    }

    #[test]
    fn a_window_in_an_agents_workspace_is_listed_as_the_agents() {
        let window = |id: &str, workspace| crate::windows::WindowInfo {
            id: id.into(),
            app_id: "foot".into(),
            title: "t".into(),
            workspace,
            display: None,
            focused: false,
        };
        let list = crate::windows::WindowList {
            workspace: 1,
            windows: vec![window("0x2", 1), window("0x7", 0)],
        };
        let out = super::format_window_list(&list);
        let row = |id: &str| {
            out.lines()
                .find(|l| l.contains(id))
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .to_string()
        };
        assert_eq!(row("0x2"), "1", "{out}");
        assert_eq!(row("0x7"), "agent", "{out}");
    }

    fn fixture(label: &str) -> (PathBuf, AppearancePaths) {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "cb-actions-dispatch-{label}-{}-{stamp}-{id}",
            std::process::id()
        ));
        let cfg = root.join("xdg/crowbaros");
        let sys = root.join("system-themes");
        fs::create_dir_all(&sys).unwrap();
        (root, AppearancePaths::in_dir(cfg, sys))
    }

    #[test]
    fn every_described_action_dispatches_and_unknown_action_is_invalid_input() {
        let (root, paths) = fixture("all");
        let catalog = describe();
        for desc in &catalog.actions {
            assert!(
                ActionId::from_parts(&desc.thing, &desc.act).is_some(),
                "Described action {} {} is not in ActionId",
                desc.thing,
                desc.act
            );
        }

        let (id, out) = run_json("appearance", "get", json!({}), &paths).unwrap();
        assert_eq!(id, ActionId::AppearanceGet);
        assert_eq!(out["theme"], "dark");
        assert!(format_human(id, &out).contains("theme: dark"));

        let (id, out) = run_json(
            "appearance",
            "set",
            json!({"theme": "warm-paper", "studio": true}),
            &paths,
        )
        .unwrap();
        assert_eq!(id, ActionId::AppearanceSet);
        assert_eq!(out["theme"], "warm-paper");
        assert_eq!(out["studio"], true);

        // Input get & set round-trip and bad value rejection.
        let (id, out) = run_json("input", "get", json!({}), &paths).unwrap();
        assert_eq!(id, ActionId::InputGet);
        assert_eq!(out["layout"], "us");
        assert!(format_human(id, &out).contains("layout: us"));

        let (id, out) = run_json(
            "input",
            "set",
            json!({"layout": "gb", "repeat_rate": 50, "pointer_speed": -3, "natural_scroll": true}),
            &paths,
        )
        .unwrap();
        assert_eq!(id, ActionId::InputSet);
        assert_eq!(out["layout"], "gb");
        assert_eq!(out["repeat_rate"], 50);
        assert_eq!(out["pointer_speed"], -3);
        assert_eq!(out["natural_scroll"], true);
        assert!(format_human(id, &out).contains("pointer-speed: -3"));

        let err = run_json("input", "set", json!({"repeat_rate": 500}), &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        let (_, after_input) = run_json("input", "get", json!({}), &paths).unwrap();
        assert_eq!(after_input["repeat_rate"], 50);

        // One-field typed struct serialized to JSON round-trips through dispatch without null errors.
        let one_input = serde_json::to_value(InputSetArgs {
            pointer_speed: Some(4),
            ..Default::default()
        })
        .unwrap();
        let (_, out) = run_json("input", "set", one_input, &paths).unwrap();
        assert_eq!(out["pointer_speed"], 4);

        // Power get & set round-trip and bad value rejection.
        let (id, out) = run_json("power", "get", json!({}), &paths).unwrap();
        assert_eq!(id, ActionId::PowerGet);
        assert_eq!(out["lock_after_secs"], 300);
        assert!(format_human(id, &out).contains("lock-after: 5 minutes (300s)"));

        let (id, out) = run_json(
            "power",
            "set",
            json!({"lock_after_secs": 900, "suspend_after_secs": 3600}),
            &paths,
        )
        .unwrap();
        assert_eq!(id, ActionId::PowerSet);
        assert_eq!(out["lock_after_secs"], 900);
        assert_eq!(out["suspend_after_secs"], 3600);
        assert!(format_human(id, &out).contains("suspend-after: 1 hour (3600s)"));

        let one_power = serde_json::to_value(PowerSetArgs {
            lock_after_secs: Some(600),
            suspend_after_secs: None,
        })
        .unwrap();
        let (_, out) = run_json("power", "set", one_power, &paths).unwrap();
        assert_eq!(out["lock_after_secs"], 600);
        assert_eq!(out["suspend_after_secs"], 3600);

        let err = run_json("power", "set", json!({"lock_after_secs": 99999}), &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        let (_, after_power) = run_json("power", "get", json!({}), &paths).unwrap();
        assert_eq!(after_power["lock_after_secs"], 600);

        let err = run_json("appearance", "set", json!({"theme": "neon"}), &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        let (_, after) = run_json("appearance", "get", json!({}), &paths).unwrap();
        assert_eq!(after["theme"], "warm-paper");

        let err = run_json("appearance", "set", json!({"unknown": 1}), &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);

        let err = run_json("appearance", "bogus", json!({}), &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);

        let _ = fs::remove_dir_all(&root);
    }

    struct FakeWindows {
        sent: std::cell::RefCell<Vec<windows::WindowOp>>,
    }

    impl WindowsPort for FakeWindows {
        fn list(&self) -> Result<windows::Answer<WindowList>, ActionError> {
            Ok(windows::Answer::Done(WindowList {
                workspace: 1,
                windows: vec![
                    windows::WindowInfo {
                        id: "0x2".into(),
                        app_id: "foot".into(),
                        title: "~/src".into(),
                        workspace: 1,
                        display: Some("HDMI-A-1".into()),
                        focused: true,
                    },
                    windows::WindowInfo {
                        id: "0x1f".into(),
                        app_id: String::new(),
                        title: "Notes".into(),
                        workspace: 4,
                        display: None,
                        focused: false,
                    },
                ],
            }))
        }

        fn perform(&self, op: &windows::WindowOp) -> Result<windows::Answer<()>, ActionError> {
            self.sent.borrow_mut().push(op.clone());
            Ok(windows::Answer::Done(()))
        }
    }

    #[test]
    fn actions_on_windows_dispatch_through_the_port_and_refuse_bad_input_before_sending() {
        let port = FakeWindows {
            sent: Default::default(),
        };
        let fulcrum = SocketFulcrumBridge::disabled();
        let socket = PathBuf::from("/nonexistent/root-helper");
        let ctx = DispatchContext {
            appearance_paths: None,
            input_paths: None,
            power_paths: None,
            fulcrum: &fulcrum,
            windows: &port,
            root_helper_socket: &socket,
        };

        let (id, out) = run_json_in("windows", "list", json!({}), &ctx).unwrap();
        assert_eq!(id, ActionId::WindowsList);
        assert_eq!(
            out,
            json!({
                "workspace": 1,
                "windows": [
                    {"id": "0x2", "app_id": "foot", "title": "~/src", "workspace": 1, "display": "HDMI-A-1", "focused": true},
                    {"id": "0x1f", "app_id": "", "title": "Notes", "workspace": 4, "display": null, "focused": false}
                ]
            })
        );
        let human = format_human(id, &out);
        assert_eq!(
            human,
            "Workspace 1 shows.\n  ID    WORKSPACE  DISPLAY   APP   TITLE\n* 0x2   1          HDMI-A-1  foot  ~/src\n  0x1f  4          -         -     Notes"
        );

        let (id, out) = run_json_in("workspaces", "show", json!({"workspace": 2}), &ctx).unwrap();
        assert_eq!(out, json!({"workspace": 2, "shown": true}));
        assert_eq!(format_human(id, &out), "Workspace 2 shows.");
        let (id, out) = run_json_in("windows", "move", json!({"window": "0x2", "workspace": 3}), &ctx).unwrap();
        assert_eq!(out, json!({"window": "0x2", "workspace": 3, "moved": true}));
        assert_eq!(format_human(id, &out), "Moved 0x2 to workspace 3.");
        let (id, out) = run_json_in("windows", "focus", json!({"window": "0x2"}), &ctx).unwrap();
        assert_eq!(out, json!({"window": "0x2", "focused": true}));
        assert_eq!(format_human(id, &out), "0x2 has the keyboard.");
        let (id, out) = run_json_in("windows", "close", json!({"window": "0x1f"}), &ctx).unwrap();
        assert_eq!(out, json!({"window": "0x1f", "asked_to_close": true}));
        assert_eq!(format_human(id, &out), "Asked 0x1f to close.");
        assert_eq!(port.sent.borrow().len(), 4);

        for (thing, act, args) in [
            ("windows", "list", json!({"all": true})),
            ("workspaces", "show", json!({})),
            ("workspaces", "show", json!({"workspace": 0})),
            ("workspaces", "show", json!({"workspace": 10})),
            ("workspaces", "show", json!({"workspace": -1})),
            ("workspaces", "show", json!({"workspace": "2"})),
            ("workspaces", "show", json!({"workspace": 2, "extra": 1})),
            ("windows", "move", json!({"window": "0x2"})),
            ("windows", "move", json!({"window": "0x2", "workspace": 12})),
            ("windows", "move", json!({"window": "2", "workspace": 2})),
            ("windows", "focus", json!({"window": "0xABC"})),
            ("windows", "focus", json!({"window": "0x2", "workspace": 1})),
            ("windows", "close", json!({})),
            ("windows", "close", json!({"window": "0x123456789abcdef01"})),
        ] {
            let err = run_json_in(thing, act, args.clone(), &ctx).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{thing} {act} {args}");
        }
        assert_eq!(port.sent.borrow().len(), 4, "bad input must send nothing");
    }

    #[test]
    fn post_commit_warnings_appear_in_json_and_human_output() {
        let (root, paths) = fixture("warnings");
        fs::create_dir_all(paths.xdg_config_dir().join("gtk-4.0/colors.css")).unwrap();

        let (id, out) = run_json("appearance", "set", json!({"theme": "light"}), &paths).unwrap();
        assert_eq!(id, ActionId::AppearanceSet);
        assert_eq!(out["theme"], "light");
        let warnings = out["warnings"]
            .as_array()
            .expect("warnings array should be present when theme sync fails");
        assert!(!warnings.is_empty());
        let human = format_human(id, &out);
        assert!(human.contains("warning: Appearance saved"), "{human}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn software_search_and_show_reject_bad_json_inputs_and_format_human_output() {
        let (_root, paths) = fixture("software");
        for (act, args) in [
            ("search", json!({})),
            ("search", json!({"query": "rg", "limit": 0})),
            ("search", json!({"query": "rg", "limit": 501})),
            ("search", json!({"query": "rg", "limit": null})),
            ("search", json!({"query": "rg", "extra": true})),
            ("show", json!({})),
            ("show", json!({"package": "--repository"})),
            ("show", json!({"package": "ripgrep", "extra": 1})),
        ] {
            let err = run_json("software", act, args.clone(), &paths).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "software {act} {args}");
        }

        let empty_human = format_human(
            ActionId::SoftwareSearch,
            &json!({ "query": "no\nsuch", "packages": [], "total": 0, "truncated": false }),
        );
        assert_eq!(empty_human, "No packages matching 'no\\nsuch'.");

        let list_human = format_human(
            ActionId::SoftwareSearch,
            &json!({
                "query": "rg",
                "packages": [
                    {
                        "name": "ripgrep",
                        "version": "16.0.0_1",
                        "description": "Fast\x1b[2J search",
                        "installed": true,
                        "installed_version": "16.0.0_1"
                    },
                    {
                        "name": "a-lib",
                        "version": "2_1",
                        "description": "Old installed",
                        "installed": true,
                        "installed_version": "1_1"
                    },
                    {
                        "name": "tree",
                        "version": "2.3.2_1",
                        "description": "Directory tree",
                        "installed": false,
                        "installed_version": null
                    }
                ],
                "total": 10,
                "truncated": true
            }),
        );
        assert!(list_human.contains("ripgrep-16.0.0_1"), "{list_human}");
        assert!(list_human.contains("installed 1_1"), "{list_human}");
        assert!(list_human.contains("available"), "{list_human}");
        assert!(list_human.contains("Fast\\u{1b}[2J search"), "{list_human}");
        assert!(list_human.contains("Showing 3 of 10 matches."), "{list_human}");

        let show_human = format_human(
            ActionId::SoftwareShow,
            &json!({
                "name": "ripgrep",
                "version": "16.0.0_1",
                "description": "Fast search",
                "installed": true,
                "installed_version": "16.0.0_1",
                "installed_size": "5388KB",
                "download_size": "1692KB",
                "license": "MIT",
                "homepage": null,
                "repository": null,
                "architecture": "x86_64"
            }),
        );
        assert!(show_human.contains("name: ripgrep\n"), "{show_human}");
        assert!(show_human.contains("installed: yes (16.0.0_1)\n"), "{show_human}");
        assert!(show_human.contains("installed-size: 5388KB\n"), "{show_human}");
        assert!(!show_human.contains("homepage:"), "{show_human}");
    }
}
