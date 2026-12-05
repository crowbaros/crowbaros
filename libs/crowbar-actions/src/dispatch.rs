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
use crate::snapshots::{self, SnapshotChange, SnapshotInventory, SnapshotLabelArgs, SnapshotsListArgs};
use crate::software::{self, SoftwareInstallArgs, SoftwareRemoveArgs, SoftwareResult, SoftwareUpdateArgs};
use crowbar_ipc::root_helper::OutputStream;
use serde_json::Value;
use std::path::Path;

/// Runtime environment injected into [`run_json_in`].
pub struct DispatchContext<'a> {
    pub appearance_paths: Option<&'a AppearancePaths>,
    pub input_paths: Option<&'a InputPaths>,
    pub power_paths: Option<&'a PowerPaths>,
    pub fulcrum: &'a dyn FulcrumBridge,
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
    run_json_streaming_in(
        thing,
        act,
        args,
        &DispatchContext {
            appearance_paths: paths,
            input_paths: input_paths.as_ref(),
            power_paths: power_paths.as_ref(),
            fulcrum: &fulcrum,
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
                format!("Started {} ({}).", started.name, started.id)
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
    }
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
}
