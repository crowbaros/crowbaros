use super::access::{Access, access_source, approval, reviewer, sandbox};
use super::setup::{Probe, configured_home, configured_store};
use crate::harness::HarnessConfig;
use crowbar_protocol::lever::{AccessChange, AccessChoice, AccessSource, InstanceAccess, WriteScope};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::Duration;

const UNREADABLE: &str = "Codex couldn’t read config.toml. Check the file in Codex, then try again.";
const READ_ONLY: &str = "Codex’s config.toml is read-only. Restore write permission and try again.";
const NOT_SAVED: &str = "Codex couldn’t save access. Check config.toml and its folder permissions, then try again.";
const CHANGED: &str = "Codex settings changed. Check the current settings and choose access again.";

fn file_version(path: &Path) -> Result<(u64, u64, i64, i64), &'static str> {
    let file = path.symlink_metadata().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "This instance has no config.toml. Set up Codex first, then try again.",
        _ => UNREADABLE,
    })?;
    if file.is_symlink() {
        return Err("Codex’s config.toml is a symbolic link. Change access in Codex.");
    }
    if !file.is_file() {
        return Err(UNREADABLE);
    }
    Ok((file.dev(), file.ino(), file.ctime(), file.ctime_nsec()))
}

fn writable(path: &Path) -> Result<(), &'static str> {
    if path
        .symlink_metadata()
        .map_err(|_| UNREADABLE)?
        .permissions()
        .readonly()
        || std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .is_err()
    {
        return Err(READ_ONLY);
    }
    Ok(())
}

struct Current {
    settings: InstanceAccess,
    version: String,
    file: (u64, u64, i64, i64),
    baselines: [String; 3],
    resets: Vec<&'static str>,
}

fn source(result: &Value, requirements: &Value, path: &Path) -> Option<AccessSource> {
    let limits = &requirements["requirements"];
    if [
        "allowedSandboxModes",
        "allowedApprovalPolicies",
        "allowedApprovalsReviewers",
        "allowedPermissionProfiles",
    ]
    .iter()
    .any(|key| !limits[key].is_null())
    {
        return Some(AccessSource::Managed);
    }
    let origins = &result["origins"];
    for (key, origin) in origins.as_object()? {
        if matches!(key.as_str(), "sandbox_mode" | "approval_policy" | "approvals_reviewer")
            || key.starts_with("sandbox_workspace_write.")
        {
            let name = &origin["name"];
            if name["type"] == "sessionFlags"
                || name["type"] == "user"
                    && name["profile"].is_null()
                    && name["file"].as_str().map(Path::new) != Some(path)
            {
                return Some(AccessSource::Managed);
            }
        }
    }
    access_source(origins, WriteScope::Workspace)
}

fn read(probe: &mut Probe, path: &Path, store: &str, cwd: &str) -> Result<Current, &'static str> {
    let file = file_version(path)?;
    let result = probe
        .request("config/read", json!({"cwd":cwd,"includeLayers":true}))
        .map_err(|_| UNREADABLE)?;
    let requirements = probe
        .request("configRequirements/read", json!({}))
        .map_err(|_| UNREADABLE)?;
    if !result["origins"].is_object() || requirements.get("requirements").is_none() {
        return Err(UNREADABLE);
    }
    let source = source(&result, &requirements, path);
    let access = Access::read(&result).map_err(|_| "Codex uses custom permissions. Check access in Codex.")?;
    let baselines = access.baselines();
    let mode = access.for_cwd(cwd).configured_id();
    let mut resets = Vec::new();
    let mut settings = InstanceAccess {
        mode,
        source,
        version: None,
        conflict: false,
        auto_notice: None,
    };
    let mut version = String::new();
    if matches!(source, None | Some(AccessSource::User)) {
        writable(path)?;
        let mut changes = Vec::new();
        for (field, effect) in [
            ("network_access", "restrict network access"),
            ("exclude_slash_tmp", "allow writes to /tmp"),
            ("exclude_tmpdir_env_var", "allow writes to $TMPDIR"),
        ] {
            if result["config"]["sandbox_workspace_write"][field] == true {
                let origin = &result["origins"][format!("sandbox_workspace_write.{field}")]["name"];
                if origin["type"] != "user"
                    || !origin["profile"].is_null()
                    || origin["file"].as_str().map(Path::new) != Some(path)
                {
                    return Err("Check custom workspace access in Codex.");
                }
                resets.push(field);
                changes.push(effect);
            }
        }
        if !changes.is_empty() {
            settings.auto_notice = Some(format!(
                "Auto will change your workspace settings to {}.",
                changes.join(", ")
            ));
        }
        let layer = result["layers"]
            .as_array()
            .and_then(|list| {
                list.iter().find(|layer| {
                    let name = &layer["name"];
                    name["type"] == "user"
                        && name["profile"].is_null()
                        && name["file"].as_str().map(Path::new) == Some(path)
                })
            })
            .ok_or(UNREADABLE)?;
        version = layer["version"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(UNREADABLE)?
            .into();
        let stamp = json!([store, file, version, resets]);
        settings.version = Some(format!("{:x}", Sha256::digest(stamp.to_string())));
    }
    if file_version(path)? != file {
        return Err(CHANGED);
    }
    Ok(Current {
        settings,
        version,
        file,
        baselines,
        resets,
    })
}

pub(crate) fn instance_access(
    config: &HarnessConfig,
    cwd: &str,
    change: Option<AccessChange>,
    current: impl Fn() -> bool,
) -> crate::harness::InstanceAccessResult {
    let path = configured_home(config).join("config.toml");
    file_version(&path)?;
    let store = configured_store(config).map_err(|_| UNREADABLE)?;
    let mut probe = Probe::start(config, Duration::from_secs(10)).map_err(|_| UNREADABLE)?;
    let mut before = read(&mut probe, &path, &store, cwd)?;
    let Some(change) = change else {
        return Ok((before.settings, None));
    };
    if before.settings.version.as_ref() != Some(&change.version) {
        before.settings.conflict = true;
        return Ok((before.settings, None));
    }
    let mode = change.choice.mode();
    let mut edits = vec![
        json!({"keyPath":"approval_policy","value":approval(mode),"mergeStrategy":"replace"}),
        json!({"keyPath":"sandbox_mode","value":sandbox(mode),"mergeStrategy":"replace"}),
        json!({"keyPath":"approvals_reviewer","value":reviewer(mode),"mergeStrategy":"replace"}),
    ];
    if change.choice == AccessChoice::Auto {
        for field in before.resets {
            edits.push(
                json!({"keyPath":format!("sandbox_workspace_write.{field}"),"value":false,"mergeStrategy":"replace"}),
            );
        }
    }
    let params = json!({"filePath":path, "expectedVersion":before.version, "edits":edits});
    if !current() || file_version(&path)? != before.file {
        return Err(CHANGED);
    }
    writable(&path)?;
    let written = probe.request("config/batchWrite", params);
    let mut after = read(&mut probe, &path, &store, cwd)?;
    if written
        .as_ref()
        .is_ok_and(|r| r["status"] == "ok" && r["version"] == after.version && after.settings.mode == mode.id())
    {
        return Ok((after.settings, Some(before.baselines)));
    }
    if after.settings.version == before.settings.version {
        return Err(NOT_SAVED);
    }
    after.settings.conflict = true;
    Ok((after.settings, None))
}
