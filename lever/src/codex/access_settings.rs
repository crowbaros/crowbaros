use super::access::{Access, access_source, approval, reviewer, sandbox};
use super::setup::{Probe, configured_home, configured_store};
use crate::harness::{AccessProjection, HarnessConfig};
use crowbar_protocol::lever::{AccessChange, AccessChoice, AccessSource, InstanceAccess, WriteScope};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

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
    resets: Vec<&'static str>,
}

fn source(result: &Value, requirements: &Value, path: &Path) -> Option<AccessSource> {
    let limits = &requirements["requirements"];
    if !limits.is_null()
        && limits
            .as_object()
            .is_none_or(|values| values.values().any(|v| !v.is_null()))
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
    let mut access = access.for_cwd(cwd);
    let mode = access.configured_id();
    let mode = if access.limit(&requirements).is_err() || !access.modes().contains(&mode) {
        crowbar_protocol::lever::CHOOSE_ACCESS.into()
    } else {
        mode
    };
    let mut resets = Vec::new();
    let mut settings = InstanceAccess {
        mode,
        source,
        version: None,
        conflict: false,
        auto_notice: None,
        complete: ["approval_policy", "sandbox_mode", "approvals_reviewer"]
            .iter()
            .all(|key| result["origins"][key]["name"]["type"] == "user"),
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
        resets,
    })
}

fn projected_access(mut config: Value, cwd: &str, edits: &[Value], path: &Path) -> Option<AccessProjection> {
    let before = Access::read(&config).ok()?;
    let inherited = before
        .select(crowbar_protocol::lever::CONFIGURED_ACCESS, cwd)
        .ok()?
        .configured_mode();
    let configured = before.for_cwd(cwd).configured_mode();
    for edit in edits {
        let key = edit["keyPath"].as_str()?;
        if let Some(origin) = config["origins"].as_object()?.get(key) {
            let name = &origin["name"];
            if name["type"] != "packagedDefaults"
                && !(name["type"] == "user"
                    && name["profile"].is_null()
                    && name["file"].as_str().map(Path::new) == Some(path))
            {
                continue;
            }
        }
        let mut setting = &mut config["config"];
        for part in key.split('.') {
            setting = &mut setting[part];
        }
        *setting = edit["value"].clone();
        config["origins"][key] = json!({"name":{"type":"user","file":path}});
    }
    let after = Access::read(&config).ok()?.for_cwd(cwd).configured_id();
    Some(AccessProjection {
        configured,
        inherited,
        after,
    })
}

pub(crate) fn instance_access(
    config: &HarnessConfig,
    cwd: &str,
    change: Option<AccessChange>,
    targets: Vec<crate::harness::AccessTarget>,
    current: impl Fn() -> bool,
    deadline: Instant,
) -> crate::harness::InstanceAccessResult {
    let home = configured_home(config);
    let resolved = home
        .canonicalize()
        .map_err(|_| "Check this instance’s Codex folder, then try again.")?;
    let path = resolved.join("config.toml");
    file_version(&path)?;
    let store = configured_store(config).map_err(|_| UNREADABLE)?;
    let check_by = if change.is_some() {
        deadline - Duration::from_secs(6)
    } else {
        deadline
    };
    let mut probe = Probe::start_until(config, check_by).map_err(|_| UNREADABLE)?;
    let mut before = read(&mut probe, &path, &store, cwd)?;
    let Some(change) = change else {
        return Ok((Ok(before.settings), None));
    };
    if before.settings.version.as_ref() != Some(&change.version) {
        before.settings.conflict = true;
        return Ok((Ok(before.settings), None));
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
    const FOLDERS: &str =
        "Lever couldn’t check access in an existing thread’s folder. Restore access to the folder and try again.";
    let mut baselines = crate::harness::AccessBaselines::new();
    for target in targets {
        if configured_home(&target.config).canonicalize().ok().as_ref() != Some(&resolved) {
            return Err(CHANGED);
        }
        let mut other;
        let reader = if target.config.id == config.id {
            &mut probe
        } else {
            other = Probe::start_until(&target.config, check_by).map_err(
                |_| "Lever couldn’t start another instance using this Codex folder. Check that instance and try again.",
            )?;
            &mut other
        };
        'folders: for crate::harness::AccessFolder {
            folder,
            source,
            archived,
        } in target.folders
        {
            for dir in [&folder, &source] {
                match std::fs::metadata(dir) {
                    Ok(meta)
                        if meta.is_dir()
                            && std::fs::read_dir(dir).is_ok()
                            && Path::new(dir).join(".git").try_exists().is_ok()
                            && Path::new(dir).join(".codex/config.toml").try_exists().is_ok() => {}
                    Err(error) if archived && error.kind() == std::io::ErrorKind::NotFound => continue 'folders,
                    _ => return Err(FOLDERS),
                }
            }
            let layer = reader
                .request("config/read", json!({"cwd":source,"includeLayers":true}))
                .map_err(|_| "Codex couldn’t check all the thread folders. Try again.")?;
            let change = projected_access(layer, &source, &edits, &path)
                .ok_or("An existing thread uses custom permissions. Check access in Codex.")?;
            baselines
                .entry(target.config.id.clone())
                .or_default()
                .insert(folder, change);
        }
    }
    let params = json!({"filePath":path, "expectedVersion":before.version, "edits":edits});
    if !current() || home.canonicalize().ok().as_ref() != Some(&resolved) {
        return Err(CHANGED);
    }
    if file_version(&path)? != before.file {
        let mut latest = read(&mut probe, &path, &store, cwd)?;
        latest.settings.conflict = true;
        return Ok((Ok(latest.settings), None));
    }
    writable(&path)?;
    if Instant::now() >= check_by {
        return Err("Checking access took too long. Try again.");
    }
    probe.set_deadline(Instant::now() + Duration::from_secs(3));
    let written = probe.request("config/batchWrite", params);
    let saved = written.as_ref().is_ok_and(|r| r["status"] == "ok");
    let uncertain = written
        .as_ref()
        .is_err_and(|error| error.kind() != std::io::ErrorKind::InvalidData);
    let checked = if uncertain {
        drop(probe);
        Probe::start_until(config, deadline)
            .map_err(|_| UNREADABLE)
            .and_then(|mut fresh| read(&mut fresh, &path, &store, cwd))
    } else {
        probe.set_deadline(deadline);
        read(&mut probe, &path, &store, cwd)
    };
    let mut after = match checked {
        Ok(after) => after,
        Err(_) if saved => {
            return Ok((
                Err("Codex saved access. Check it again to see the current settings."),
                Some(baselines),
            ));
        }
        Err(_) if uncertain => {
            return Ok((
                Err("Codex didn’t confirm the save. Check access before continuing."),
                None,
            ));
        }
        Err(error) => return Err(error),
    };
    if saved {
        after.settings.conflict =
            written.is_ok_and(|r| r["version"] != after.version || after.settings.mode != mode.id());
        return Ok((Ok(after.settings), Some(baselines)));
    }
    if after.settings.version == before.settings.version {
        return Err(NOT_SAVED);
    }
    let matches = uncertain
        && after.version != before.version
        && after.settings.version.is_some()
        && after.settings.complete
        && after.settings.mode == mode.id()
        && (change.choice != AccessChoice::Auto || after.resets.is_empty());
    after.settings.conflict = true;
    Ok((Ok(after.settings), matches.then_some(baselines)))
}
