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

fn fetch_opencode_instance(lever: &mut Connection, requested: Option<&str>) -> Option<HarnessInstanceConfig> {
    let Ok(Reply::Instances(snapshot)) = lever.request(&ClientRequest::Instances) else {
        return None;
    };
    resolve_opencode_instance(&snapshot, requested).cloned()
}

/// Runs OpenCode's own sign-in directly in this terminal against `instance`
/// (using its configured program and isolated config/XDG environment when
/// present), or the default `opencode` binary on `PATH` if Lever is not
/// reachable. Lever holds no credential and relays none.
fn run_opencode_login(instance: Option<&HarnessInstanceConfig>) -> ExitCode {
    let mut cmd = match instance {
        Some(inst) if !inst.program.trim().is_empty() => {
            let program = expand_tilde(&inst.program);
            let mut c = Command::new(&program);
            for (k, v) in opencode_effective_env(inst) {
                c.env(k, v);
            }
            c
        }
        _ => Command::new("opencode"),
    };
    match cmd.args(["auth", "login"]).status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) if status.signal() == Some(libc::SIGINT) => ExitCode::from(130),
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("crowbar-agent: could not run `opencode auth login`: {err}.");
            ExitCode::FAILURE
        }
    }
}

/// `crowbar-agent login`: runs OpenCode's own sign-in in this terminal against
/// the active OpenCode instance (when Lever is reachable), and refreshes its
/// state and Model list afterwards.
pub fn login() -> ExitCode {
    let target = Connection::connect()
        .ok()
        .and_then(|mut lever| fetch_opencode_instance(&mut lever, None));
    let code = run_opencode_login(target.as_ref());
    if code == ExitCode::SUCCESS
        && let Ok(mut lever) = Connection::connect()
    {
        let target_id = target.as_ref().map(|i| i.id.clone());
        let _ = lever.request(&ClientRequest::CheckInstances { id: target_id.clone() });
        let _ = lever.request(&ClientRequest::Models {
            instance: target_id,
            refresh: true,
            include_hidden: false,
        });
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
            let target_cfg = fetch_opencode_instance(lever, resolved_instance.as_deref());
            let code = run_opencode_login(target_cfg.as_ref());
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
