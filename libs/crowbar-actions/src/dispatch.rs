// SPDX-License-Identifier: MIT
//! Generic JSON dispatch and human formatting for OS actions.

use crate::appearance::{self, Appearance, AppearanceGetArgs, AppearancePaths, AppearanceSetArgs};
use crate::describe::ActionId;
use crate::error::ActionError;
use crate::root_helper;
use crate::snapshots::{self, SnapshotInventory, SnapshotsListArgs};
use serde_json::Value;
use std::path::Path;

/// Execute a named OS action from a JSON arguments object and return its typed
/// JSON answer using the default root helper socket.
pub fn run_json(
    thing: &str,
    act: &str,
    args: Value,
    paths: &AppearancePaths,
) -> Result<(ActionId, Value), ActionError> {
    run_json_with(thing, act, args, Some(paths), &root_helper::default_socket_path())
}

/// Execute a named OS action from a JSON arguments object using optional
/// appearance paths and an explicit root helper socket path.
pub fn run_json_with(
    thing: &str,
    act: &str,
    args: Value,
    paths: Option<&AppearancePaths>,
    root_helper_socket: &Path,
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
            let paths = paths.ok_or_else(|| ActionError::unavailable("Appearance paths are unavailable."))?;
            let _: AppearanceGetArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for appearance get: {e}")))?;
            let result = appearance::get(paths)?;
            serde_json::to_value(result).map_err(|e| ActionError::internal(e.to_string()))?
        }
        ActionId::AppearanceSet => {
            let paths = paths.ok_or_else(|| ActionError::unavailable("Appearance paths are unavailable."))?;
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
        ActionId::SnapshotsList => {
            let _: SnapshotsListArgs = serde_json::from_value(args)
                .map_err(|e| ActionError::invalid_input(format!("Invalid arguments for snapshots list: {e}")))?;
            let result = snapshots::list_at(root_helper_socket)?;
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

        let err = run_json("appearance", "set", json!({"theme": "neon"}), &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        // Bad value changed nothing.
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
