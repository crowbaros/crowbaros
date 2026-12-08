// SPDX-License-Identifier: MIT
//! Generic JSON dispatch and human formatting for OS actions.

mod human;
#[cfg(test)]
mod tests;

pub use human::format_human;
#[cfg(test)]
use human::format_window_list;

use crate::appearance::{self, AppearanceGetArgs, AppearancePaths, AppearanceSetArgs};
use crate::apps::{self, AppsListArgs, AppsStartArgs};
use crate::describe::ActionId;
use crate::error::ActionError;
use crate::fulcrum::{FulcrumBridge, SocketFulcrumBridge};
use crate::input::{self, InputGetArgs, InputPaths, InputSetArgs};
use crate::power::{self, PowerAct, PowerActArgs, PowerGetArgs, PowerPaths, PowerSetArgs};
#[cfg(test)]
use crate::root_helper;
use crate::services::{self, ServiceAct, ServiceNameArgs, ServicesListArgs};
use crate::snapshots::{self, SnapshotLabelArgs, SnapshotsListArgs};
use crate::software::{
    self, SoftwareInstallArgs, SoftwareRemoveArgs, SoftwareSearchArgs, SoftwareShowArgs, SoftwareUpdateArgs,
};
use crate::vendor_apps::{
    self, VendorAppSaveArgs, VendorAppsInstallArgs, VendorAppsListArgs, VendorAppsRemoveArgs, VendorAppsShowArgs,
    VendorAppsUpdateArgs,
};
use crate::windows::{
    self, SocketWindows, WindowsCloseArgs, WindowsFocusArgs, WindowsListArgs, WindowsMoveArgs, WindowsPort,
    WorkspacesShowArgs,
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
#[cfg(test)]
pub(crate) fn run_json(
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
