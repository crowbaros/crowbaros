//! OpenCode-specific sign-in and first-run Model onboarding.
//!
//! Isolated from the harness-agnostic session driver in `talk.rs` so future
//! harness onboarding flows can live alongside or replace this cleanly.

use crate::connection::{Connection, Happening, Typing};
use crate::render::refused;
use crate::talk::Ended;
use crowbar_ipc::protocol::{ClientRequest, HarnessInstanceConfig, HarnessKind, InstancesSnapshot, Reply};
use std::io::{Result, Write, stderr};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~"
        && let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty())
    {
        return PathBuf::from(home);
    }
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty())
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

fn default_opencode_config_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("opencode"));
        }
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| PathBuf::from(h).join(".config").join("opencode"))
}

fn opencode_effective_env(instance: &HarnessInstanceConfig) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = instance.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let has_key = |env: &[(String, String)], key: &str| env.iter().any(|(k, _)| k == key);

    if let Some(raw_dir) = instance.config_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let dir = expand_tilde(raw_dir);
        let is_default = default_opencode_config_dir().as_deref() == Some(dir.as_path());
        if !is_default {
            if !has_key(&env, "OPENCODE_CONFIG_DIR") {
                env.push(("OPENCODE_CONFIG_DIR".to_string(), dir.to_string_lossy().into_owned()));
            }
            if !has_key(&env, "XDG_DATA_HOME") {
                env.push((
                    "XDG_DATA_HOME".to_string(),
                    dir.join("data").to_string_lossy().into_owned(),
                ));
            }
            if !has_key(&env, "XDG_STATE_HOME") {
                env.push((
                    "XDG_STATE_HOME".to_string(),
                    dir.join("state").to_string_lossy().into_owned(),
                ));
            }
            if !has_key(&env, "XDG_CACHE_HOME") {
                env.push((
                    "XDG_CACHE_HOME".to_string(),
                    dir.join("cache").to_string_lossy().into_owned(),
                ));
            }
        }
    }
    env
}

fn claude_effective_env(instance: &HarnessInstanceConfig) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = instance.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let has_key = |env: &[(String, String)], key: &str| env.iter().any(|(k, _)| k == key);

    if let Some(raw_dir) = instance.config_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let dir = expand_tilde(raw_dir);
        if !has_key(&env, "CLAUDE_CONFIG_DIR") {
            env.push(("CLAUDE_CONFIG_DIR".to_string(), dir.to_string_lossy().into_owned()));
        }
    }
    env
}

/// Resolves which harness instance `login` should target from Lever's
/// `InstancesSnapshot`: an explicit `requested` ID matches any configured
/// instance; otherwise falls back to the active OpenCode instance.
fn resolve_login_instance<'a>(
    snapshot: &'a InstancesSnapshot,
    requested: Option<&str>,
) -> Option<&'a HarnessInstanceConfig> {
    if let Some(id) = requested {
        return snapshot.instances.iter().map(|s| &s.config).find(|c| c.id == id);
    }
    resolve_opencode_instance(snapshot, None)
}

/// Resolves which OpenCode instance `login` or onboarding sign-in should target
/// from Lever's `InstancesSnapshot`: explicit `requested` ID if given, else
/// `new_thread.instance` (if enabled OpenCode), else `last_pick.instance` (if
/// enabled OpenCode), else built-in `opencode` (if enabled), else first enabled
/// OpenCode instance.
fn resolve_opencode_instance<'a>(
    snapshot: &'a InstancesSnapshot,
    requested: Option<&str>,
) -> Option<&'a HarnessInstanceConfig> {
    if let Some(id) = requested {
        return snapshot
            .instances
            .iter()
            .map(|s| &s.config)
            .find(|c| c.id == id && c.kind == HarnessKind::OpenCode);
    }
    let find_enabled_oc = |id: &str| {
        snapshot
            .instances
            .iter()
            .map(|s| &s.config)
            .find(|c| c.id == id && c.enabled && c.kind == HarnessKind::OpenCode)
    };
    if let Some(id) = snapshot.new_thread.instance.as_deref()
        && let Some(inst) = find_enabled_oc(id)
    {
        return Some(inst);
    }
    if let Some(id) = snapshot.last_pick.instance.as_deref()
        && let Some(inst) = find_enabled_oc(id)
    {
        return Some(inst);
    }
    if let Some(inst) = find_enabled_oc("opencode") {
        return Some(inst);
    }
    snapshot
        .instances
        .iter()
        .map(|s| &s.config)
        .find(|c| c.enabled && c.kind == HarnessKind::OpenCode)
}

fn fetch_login_instance(lever: &mut Connection, requested: Option<&str>) -> Option<HarnessInstanceConfig> {
    let Ok(Reply::Instances(snapshot)) = lever.request(&ClientRequest::Instances) else {
        return None;
    };
    resolve_login_instance(&snapshot, requested).cloned()
}

fn build_sign_in_command(instance: Option<&HarnessInstanceConfig>) -> std::result::Result<Command, String> {
    match instance {
        Some(inst) => match inst.kind {
            HarnessKind::OpenCode => {
                let program = if inst.program.trim().is_empty() {
                    PathBuf::from("opencode")
                } else {
                    expand_tilde(&inst.program)
                };
                let mut c = Command::new(&program);
                for (k, v) in opencode_effective_env(inst) {
                    c.env(k, v);
                }
                c.args(["auth", "login"]);
                Ok(c)
            }
            HarnessKind::ClaudeCode => {
                let program = if inst.program.trim().is_empty() {
                    PathBuf::from("claude")
                } else {
                    expand_tilde(&inst.program)
                };
                let mut c = Command::new(&program);
                for (k, v) in claude_effective_env(inst) {
                    c.env(k, v);
                }
                c.args(["auth", "login"]);
                Ok(c)
            }
            HarnessKind::Acp => Err(format!(
                "Harness '{}' (Agent Client Protocol) has no sign-in flow.",
                inst.name
            )),
        },
        None => {
            let mut c = Command::new("opencode");
            c.args(["auth", "login"]);
            Ok(c)
        }
    }
}

/// Runs the harness's own sign-in directly in this terminal against `instance`
/// (using its configured program and isolated config environment when present),
/// or the default `opencode` binary on `PATH` if Lever is not reachable.
/// Lever holds no credential and relays none.
fn run_harness_login(instance: Option<&HarnessInstanceConfig>) -> ExitCode {
    let mut cmd = match build_sign_in_command(instance) {
        Ok(c) => c,
        Err(why) => {
            eprintln!("crowbar-agent: {why}");
            return ExitCode::FAILURE;
        }
    };
    let label = instance.map(|i| i.name.as_str()).unwrap_or("opencode");
    match cmd.status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) if status.signal() == Some(libc::SIGINT) => ExitCode::from(130),
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("crowbar-agent: could not run sign-in for {label}: {err}.");
            ExitCode::FAILURE
        }
    }
}

fn validate_requested_target(
    requested: Option<&str>,
    lever_reached: bool,
    target: Option<&HarnessInstanceConfig>,
) -> std::result::Result<(), String> {
    if let Some(id) = requested {
        if !lever_reached {
            return Err(format!(
                "Lever is not running, so harness instance '{id}' cannot be looked up."
            ));
        }
        if target.is_none() {
            return Err(format!("There is no harness instance '{id}'."));
        }
    }
    Ok(())
}

/// `crowbar-agent login [--harness ID]`: runs the harness's own sign-in in this
/// terminal against the named instance (or active OpenCode instance when none
/// is named), then asks Lever to look again and refreshes Models on success.
pub fn login(requested: Option<&str>) -> ExitCode {
    let mut lever_reached = false;
    let target = Connection::connect().ok().and_then(|mut lever| {
        lever_reached = true;
        fetch_login_instance(&mut lever, requested)
    });
    if let Err(why) = validate_requested_target(requested, lever_reached, target.as_ref()) {
        eprintln!("crowbar-agent: {why}");
        return ExitCode::FAILURE;
    }
    let code = run_harness_login(target.as_ref());
    if let Ok(mut lever) = Connection::connect() {
        let target_id = target.as_ref().map(|i| i.id.clone());
        let _ = lever.request(&ClientRequest::CheckInstances { id: target_id.clone() });
        if code == ExitCode::SUCCESS {
            let _ = lever.request(&ClientRequest::Models {
                instance: target_id,
                refresh: true,
                include_hidden: false,
            });
        }
    }
    code
}

/// Before starting a fresh interactive thread, checks whether any Model is
/// available. When OpenCode's free hosted Models are off and no provider is
/// signed in, offers the choice on a terminal: enable free hosted Models, or
/// sign in. Non-interactive (piped) input is never read as a choice.
pub fn ensure_model_choice(lever: &mut Connection, instance: Option<&str>, interactive: bool) -> Result<Option<Ended>> {
    let inst_owned = instance.map(str::to_string);
    let reply = lever.request(&ClientRequest::Models {
        instance: inst_owned.clone(),
        refresh: false,
        include_hidden: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Some(Ended::Failed));
    }
    let Reply::Models(offer) = reply else {
        return Ok(None);
    };
    if !offer.supported || !offer.models.is_empty() {
        return Ok(None);
    }
    let resolved_instance = offer.instance.clone().or(inst_owned);

    if !interactive {
        eprintln!("crowbar-agent: No Model is available. Run `crowbar-agent free-models on` or `crowbar-agent login`.");
        return Ok(Some(Ended::Failed));
    }

    eprintln!("No Model is available yet. Choose how to connect:");
    eprintln!("  1. Use OpenCode's free hosted Models (requests go to OpenCode's makers)");
    eprintln!("  2. Sign in to a provider (`opencode auth login`)");
    eprint!("Choice [1/2]: ");
    let _ = stderr().flush();

    let choice = loop {
        match lever.next(Typing::Wanted)? {
            Happening::Line(line) => break line,
            Happening::EndOfInput => {
                eprintln!();
                eprintln!(
                    "crowbar-agent: No Model is available. Run `crowbar-agent free-models on` or `crowbar-agent login`."
                );
                return Ok(Some(Ended::Failed));
            }
            Happening::Interrupt => {
                eprintln!();
                return Ok(Some(Ended::Stopped));
            }
            Happening::Server(_) => continue,
        }
    };

    match choice.trim() {
        "1" => {
            let reply = lever.request(&ClientRequest::SetFreeModels {
                instance: resolved_instance.clone(),
                enabled: true,
            })?;
            if refused(&reply).is_some() {
                return Ok(Some(Ended::Failed));
            }
            eprintln!("Enabled OpenCode's free hosted Models.");
            let refreshed = lever.request(&ClientRequest::Models {
                instance: resolved_instance.clone(),
                refresh: true,
                include_hidden: false,
            })?;
            if refused(&refreshed).is_some() {
                return Ok(Some(Ended::Failed));
            }
            let now_has_models = matches!(refreshed, Reply::Models(ref o) if !o.models.is_empty());
            if !now_has_models {
                eprintln!("crowbar-agent: No Model is available after enabling free hosted Models.");
                return Ok(Some(Ended::Failed));
            }
            Ok(None)
        }
        "2" => {
            let target_cfg = fetch_login_instance(lever, resolved_instance.as_deref());
            let code = run_harness_login(target_cfg.as_ref());
            if code == ExitCode::from(130) {
                return Ok(Some(Ended::Stopped));
            }
            if code != ExitCode::SUCCESS {
                return Ok(Some(Ended::Failed));
            }
            let target_id = target_cfg.as_ref().map(|i| i.id.clone()).or(resolved_instance);
            let _ = lever.request(&ClientRequest::CheckInstances { id: target_id.clone() });
            let refreshed = lever.request(&ClientRequest::Models {
                instance: target_id,
                refresh: true,
                include_hidden: false,
            })?;
            if refused(&refreshed).is_some() {
                return Ok(Some(Ended::Failed));
            }
            let now_has_models = matches!(refreshed, Reply::Models(ref o) if !o.models.is_empty());
            if !now_has_models {
                eprintln!("crowbar-agent: No Model is available after sign-in.");
                return Ok(Some(Ended::Failed));
            }
            Ok(None)
        }
        _ => {
            eprintln!("crowbar-agent: No Model chosen. Run `crowbar-agent free-models on` or `crowbar-agent login`.");
            Ok(Some(Ended::Failed))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::protocol::{HarnessInstanceStatus, InstanceModelsConfig, InstanceState, LastPick, NewThreadStart};
    use std::collections::BTreeMap;

    fn sample_instance(id: &str, kind: HarnessKind, config_dir: Option<&str>) -> HarnessInstanceConfig {
        HarnessInstanceConfig {
            id: id.into(),
            kind,
            name: id.into(),
            accent: "#49D7E8".into(),
            enabled: true,
            program: match kind {
                HarnessKind::OpenCode => "/usr/local/bin/opencode".into(),
                HarnessKind::ClaudeCode => "/tmp/claude".into(),
                HarnessKind::Acp => "/tmp/my-acp".into(),
            },
            config_dir: config_dir.map(str::to_string),
            args: vec![],
            env: BTreeMap::new(),
            sensitive_env: vec![],
            free_hosted_models: false,
            models: InstanceModelsConfig::default(),
            watch_paths: vec![],
        }
    }

    #[test]
    fn claude_code_login_sets_config_dir_and_auth_login() {
        let inst = sample_instance("claude-work", HarnessKind::ClaudeCode, Some("/tmp/claude-work"));
        let cmd = build_sign_in_command(Some(&inst)).expect("claude command");
        assert_eq!(cmd.get_program(), "/tmp/claude");
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["auth", "login"]);
        let envs: Vec<_> = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string())))
            .collect();
        assert!(envs.contains(&("CLAUDE_CONFIG_DIR".into(), "/tmp/claude-work".into())));
    }

    #[test]
    fn opencode_login_sets_isolated_xdg_env() {
        let inst = sample_instance("oc-work", HarnessKind::OpenCode, Some("/tmp/oc-work"));
        let cmd = build_sign_in_command(Some(&inst)).expect("opencode command");
        assert_eq!(cmd.get_program(), "/usr/local/bin/opencode");
        let envs: Vec<_> = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string())))
            .collect();
        assert!(envs.contains(&("OPENCODE_CONFIG_DIR".into(), "/tmp/oc-work".into())));
        assert!(envs.contains(&("XDG_DATA_HOME".into(), "/tmp/oc-work/data".into())));
    }

    #[test]
    fn acp_login_is_refused() {
        let inst = sample_instance("custom-acp", HarnessKind::Acp, None);
        let err = build_sign_in_command(Some(&inst)).unwrap_err();
        assert!(err.contains("no sign-in flow"), "unexpected error: {err}");
    }

    #[test]
    fn resolve_login_instance_finds_explicit_claude_or_falls_back_to_opencode() {
        let snap = InstancesSnapshot {
            instances: vec![
                HarnessInstanceStatus {
                    config: sample_instance("opencode", HarnessKind::OpenCode, None),
                    builtin: true,
                    installed: true,
                    state: InstanceState::NotSignedIn,
                    version: None,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set: vec![],
                    keyring_locked: false,
                },
                HarnessInstanceStatus {
                    config: sample_instance("claude-work", HarnessKind::ClaudeCode, Some("/tmp/cw")),
                    builtin: false,
                    installed: true,
                    state: InstanceState::NotSignedIn,
                    version: None,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set: vec![],
                    keyring_locked: false,
                },
            ],
            new_thread: NewThreadStart::default(),
            last_pick: LastPick::default(),
            titles: Default::default(),
            settings_path: None,
            settings_error: None,
        };
        assert_eq!(
            resolve_login_instance(&snap, Some("claude-work")).map(|i| i.id.as_str()),
            Some("claude-work")
        );
        assert_eq!(resolve_login_instance(&snap, Some("missing")), None);
        assert_eq!(
            resolve_login_instance(&snap, None).map(|i| i.id.as_str()),
            Some("opencode")
        );
    }

    #[test]
    fn named_login_refuses_when_lever_is_unreachable() {
        let err = validate_requested_target(Some("claude-work"), false, None).unwrap_err();
        assert!(err.contains("Lever is not running"), "{err}");
        assert!(err.contains("claude-work"), "{err}");

        let err = validate_requested_target(Some("missing"), true, None).unwrap_err();
        assert!(err.contains("missing"), "{err}");

        // Unnamed login still falls back when Lever is down.
        assert!(validate_requested_target(None, false, None).is_ok());
    }
}
