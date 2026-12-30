//! OpenCode-specific sign-in and first-run Model onboarding.
//!
//! Isolated from the harness-agnostic session driver in `talk.rs` so future
//! harness onboarding flows can live alongside or replace this cleanly.

use crate::connection::{Connection, Happening, Typing};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    AccessMode, ClientRequest, HarnessInstanceConfig, HarnessKind, InstancesSnapshot, OPENCODE_INSTANCE_ID, Offer,
    ProjectStart, Reply, StartDefaults, expand_tilde, full_mode_name, is_auto_mode, is_known_mode,
};
use std::io::{Result, Write, stderr};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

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

fn resolve_login_instance<'a>(
    snapshot: &'a InstancesSnapshot,
    requested: Option<&str>,
) -> Option<&'a HarnessInstanceConfig> {
    if let Some(id) = requested {
        return snapshot.instances.iter().map(|s| &s.config).find(|c| c.id == id);
    }
    resolve_opencode_instance(snapshot, None)
}

fn resolve_opencode_instance<'a>(
    snapshot: &'a InstancesSnapshot,
    requested: Option<&str>,
) -> Option<&'a HarnessInstanceConfig> {
    if let Some(id) = requested {
        return snapshot
            .instances
            .iter()
            .map(|s| &s.config)
            .find(|c| c.id == id && c.kind.supports_free_hosted_models());
    }
    let find_enabled_oc = |id: &str| {
        snapshot
            .instances
            .iter()
            .map(|s| &s.config)
            .find(|c| c.id == id && c.enabled && c.kind.supports_free_hosted_models())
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
    if let Some(inst) = find_enabled_oc(OPENCODE_INSTANCE_ID) {
        return Some(inst);
    }
    snapshot
        .instances
        .iter()
        .map(|s| &s.config)
        .find(|c| c.enabled && c.kind.supports_free_hosted_models())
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
                for (k, v) in inst.effective_env(default_opencode_config_dir().as_deref()) {
                    c.env(k, v);
                }
                c.args(["auth", "login"]);
                Ok(c)
            }
            HarnessKind::Codex => {
                let mut c = Command::new(expand_tilde(&inst.program));
                for key in [
                    "CODEX_API_KEY",
                    "OPENAI_API_KEY",
                    "CODEX_THREAD_ID",
                    "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
                ] {
                    c.env_remove(key);
                }
                for key in &inst.sensitive_env {
                    c.env_remove(key);
                }
                c.envs(inst.effective_env(None)).args(&inst.args).arg("login");
                Ok(c)
            }
            HarnessKind::ClaudeCode => {
                let program = if inst.program.trim().is_empty() {
                    PathBuf::from("claude")
                } else {
                    expand_tilde(&inst.program)
                };
                let mut c = Command::new(&program);
                for (k, v) in inst.effective_env(default_opencode_config_dir().as_deref()) {
                    c.env(k, v);
                }
                c.args(["auth", "login"]);
                Ok(c)
            }
            HarnessKind::Antigravity => {
                inst.validate_launch()?;
                let mut c = Command::new(expand_tilde(&inst.program));
                for key in crowbar_protocol::lever::ANTIGRAVITY_INHERITED_ENV {
                    c.env_remove(key);
                }
                for key in &inst.sensitive_env {
                    c.env_remove(key);
                }
                c.envs(inst.effective_env(None))
                    .args(inst.effective_args())
                    .arg("--login");
                Ok(c)
            }
            HarnessKind::Acp => Err(format!(
                "Harness '{}' ({}) has no sign-in flow.",
                inst.name,
                inst.kind.label()
            )),
        },
        None => {
            let mut c = Command::new("opencode");
            c.args(["auth", "login"]);
            Ok(c)
        }
    }
}

fn run_harness_login(instance: Option<&HarnessInstanceConfig>) -> ExitCode {
    let mut cmd = match build_sign_in_command(instance) {
        Ok(c) => c,
        Err(why) => {
            eprintln!("crowbar-agent: {why}");
            return ExitCode::FAILURE;
        }
    };
    let label = instance.map_or("opencode", |i| i.name.as_str());
    if instance.is_some_and(|inst| inst.kind == HarnessKind::Codex) {
        use std::os::unix::fs::DirBuilderExt;
        if let Some((_, Some(path))) = cmd
            .get_envs()
            .find(|(key, _)| *key == crowbar_protocol::lever::CODEX_HOME_ENV)
            && let Err(err) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
        {
            eprintln!("crowbar-agent: could not prepare the settings folder for {label}: {err}.");
            return ExitCode::FAILURE;
        }
    }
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
pub(crate) fn login(requested: Option<&str>) -> ExitCode {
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
                cwd: None,
                refresh: true,
                include_hidden: false,
            });
        }
    }
    code
}

pub(crate) fn effective_access(offer: &Offer, snapshot: &InstancesSnapshot, selected: Option<&str>) -> Option<String> {
    let instance = snapshot
        .instances
        .iter()
        .find(|i| Some(&i.config.id) == offer.instance.as_ref())?;
    let id = selected.unwrap_or_else(|| snapshot.new_thread.mode_in(&instance.config, offer.configured_mode()).0);
    offer
        .modes
        .iter()
        .find(|m| m.id == id && AccessMode::parse(id).is_some())
        .map(|m| m.id.clone())
}

pub(crate) fn check_project_mode(offer: &Offer, snapshot: &InstancesSnapshot, mode: &str) -> bool {
    let instance = snapshot
        .instances
        .iter()
        .find(|i| Some(&i.config.id) == offer.instance.as_ref());
    let baseline = offer.starting_access();
    let mode = instance.map_or(mode, |i| i.config.kind.starting_mode(mode));
    if instance.is_some_and(|i| {
        snapshot
            .new_thread
            .permits_project_mode(Some(&i.config), baseline, mode)
    }) && (offer.modes.is_empty() || offer.modes.iter().any(|m| m.id == mode))
    {
        return true;
    }
    eprintln!(
        "crowbar-agent: The project’s mode is unavailable or would widen access here. Choose another mode or reset it in Lever Settings."
    );
    false
}

pub(crate) fn show_access(id: &str) {
    if let Some(policy) = AccessMode::parse(id) {
        eprintln!("{} ({id}). {}", policy.label(), policy.description());
    } else if id == crowbar_protocol::lever::CHOOSE_ACCESS {
        eprintln!(
            "Choose access with --mode before continuing. Use `crowbar-agent modes --harness ID` to list choices."
        );
    }
}

pub(crate) const ALL_HIDDEN: &str =
    "All Models for this folder are hidden. Use --model with a Model ID or show Models in Lever Settings.";

pub(crate) fn complete_offer(lever: &mut Connection, visible: &Offer, project: &ProjectStart) -> Result<Option<Offer>> {
    let reply = lever.request(&ClientRequest::Models {
        instance: visible.instance.clone(),
        cwd: Some(crate::connection::current_cwd()?),
        refresh: false,
        include_hidden: true,
    })?;
    if refused(&reply).is_some() {
        return Ok(None);
    }
    if let Reply::Models { offer, project_start } = reply
        && offer.instance == visible.instance
        && &project_start == project
    {
        return Ok(Some(offer));
    }
    eprintln!("crowbar-agent: The project or harness changed. Check the folder and try again.");
    Ok(None)
}

pub(crate) fn empty_catalog_target(
    lever: &mut Connection,
    instance: Option<&str>,
) -> Result<Option<HarnessInstanceConfig>> {
    Ok(empty_catalog_context(lever, instance)?.map(|(target, _)| target))
}

fn empty_catalog_context(
    lever: &mut Connection,
    instance: Option<&str>,
) -> Result<Option<(HarnessInstanceConfig, InstancesSnapshot)>> {
    let Some(id) = instance.filter(|id| crowbar_protocol::lever::is_valid_instance_id(id)) else {
        return Ok(None);
    };
    let Reply::Instances(snapshot) = lever.request(&ClientRequest::Instances)? else {
        return Ok(None);
    };
    let target = snapshot
        .instances
        .iter()
        .map(|i| &i.config)
        .find(|c| c.id == id && c.enabled)
        .cloned();
    Ok(target.map(|target| (target, snapshot)))
}

#[derive(Default)]
pub(crate) struct Selection<'a> {
    pub(crate) instance: Option<&'a str>,
    pub(crate) model: Option<&'a str>,
    pub(crate) mode: Option<String>,
    pub(crate) project: Option<Box<ProjectStart>>,
    pub(crate) codex_access: bool,
}

impl Selection<'_> {
    pub(crate) fn mode_id(&self) -> Option<&str> {
        match self.mode.as_deref() {
            Some("auto") if self.codex_access => Some(AccessMode::AUTO_ID),
            mode => mode,
        }
    }
}

fn check_project_effort(
    lever: &mut Connection,
    offer: &Offer,
    project: &ProjectStart,
    model: Option<&str>,
    default_instance: Option<&str>,
) -> Result<bool> {
    let Some(effort) = &project.effort else { return Ok(true) };
    let Some(instance) = offer
        .instance
        .as_deref()
        .filter(|id| project.applies_to(id, default_instance))
    else {
        return Ok(true);
    };
    if project.model.is_some() && model != project.model.as_deref() {
        return Ok(true);
    }
    if let Some(model) = model {
        let reply = lever.request(&ClientRequest::Efforts {
            cwd: Some(crate::connection::current_cwd()?),
            instance: Some(instance.to_string()),
            model: model.to_string(),
        })?;
        if refused(&reply).is_some() {
            return Ok(false);
        }
        if let Reply::Efforts {
            instance: found,
            model: target,
            efforts,
        } = reply
            && found.as_deref() == Some(instance)
            && target == model
            && efforts.iter().any(|e| &e.id == effort)
        {
            return Ok(true);
        }
    }
    eprintln!(
        "crowbar-agent: This Model does not offer the project’s Effort here. Choose another Model or reset Effort in Lever Settings."
    );
    Ok(false)
}

enum HiddenChoice {
    Empty,
    Selected(Offer),
    Refused,
}

fn hidden_choice(
    lever: &mut Connection,
    offer: &Offer,
    target: Option<&HarnessInstanceConfig>,
    selection: &Selection<'_>,
) -> Result<HiddenChoice> {
    if target.is_none_or(|i| i.models.hidden.is_empty()) {
        return Ok(HiddenChoice::Empty);
    }
    let Some(project) = selection.project.as_deref() else {
        return Ok(HiddenChoice::Empty);
    };
    let Some(checked) = complete_offer(lever, offer, project)? else {
        return Ok(HiddenChoice::Refused);
    };
    if checked.models.is_empty() {
        return Ok(HiddenChoice::Empty);
    }
    let Some(model) = selection
        .model
        .or_else(|| project.model.as_deref().filter(|_| project.instance == offer.instance))
    else {
        eprintln!("crowbar-agent: {ALL_HIDDEN}");
        return Ok(HiddenChoice::Refused);
    };
    if checked.models.iter().any(|m| m.id == model) {
        return Ok(HiddenChoice::Selected(checked));
    }
    eprintln!(
        "crowbar-agent: Model {} is unavailable in this folder. Choose another Model or check Lever Settings.",
        crate::connection::plain(model)
    );
    Ok(HiddenChoice::Refused)
}

fn lacks_auto(offer: &Offer) -> bool {
    !offer.modes.is_empty() && !offer.modes.iter().any(|m| is_auto_mode(&m.id))
}

fn auto_problem(offer: &Offer, model: Option<&str>) -> Option<&'static str> {
    if lacks_auto(offer) {
        return Some(crowbar_protocol::lever::HARNESS_WITHOUT_AUTO);
    }
    let model = model.or(offer.default_model.as_deref())?;
    offer
        .models
        .iter()
        .any(|m| m.id == model && m.auto_unavailable)
        .then_some(crowbar_protocol::lever::MODEL_WITHOUT_AUTO)
}

fn choose_start_access(
    lever: &mut Connection,
    offer: &Offer,
    selected: &mut Option<String>,
    model: Option<&str>,
    interactive: bool,
    reason: &str,
) -> Result<Option<Ended>> {
    let options: Vec<_> = offer
        .modes
        .iter()
        .map(|m| m.id.as_str())
        .filter(|id| is_known_mode(id) && !is_auto_mode(id))
        .collect();
    eprintln!("{reason}");
    for id in &options {
        eprintln!("  {id}  {}", full_mode_name(id));
    }
    if options.is_empty() {
        eprintln!("This harness offers no other modes. Choose another harness or Model.");
        return Ok(Some(Ended::Failed));
    }
    if !interactive {
        eprintln!("Choose an available mode with --mode.");
        return Ok(Some(Ended::Failed));
    }
    eprintln!("For new threads on this harness too, type remember- before the mode.");
    loop {
        eprint!("Mode: ");
        let _ = stderr().flush();
        let line = match lever.next(Typing::Wanted)? {
            Happening::Line(line) => line,
            Happening::EndOfInput | Happening::Interrupt => return Ok(Some(Ended::Stopped)),
            Happening::Server(_) => continue,
        };
        let typed = line.trim();
        let save = typed.strip_prefix("remember-");
        let mode = save.unwrap_or(typed);
        if !options.contains(&mode) {
            continue;
        }
        if save.is_some() {
            let Some(instance) = offer.instance.as_ref() else {
                return Ok(Some(Ended::Failed));
            };
            let reply = lever.request(&ClientRequest::RememberMode {
                instance: instance.clone(),
                cwd: Some(crate::connection::current_cwd()?),
                model: model.map(str::to_owned),
                mode: mode.to_owned(),
            })?;
            if refused(&reply).is_some() || !matches!(reply, Reply::Ok) {
                return Ok(Some(Ended::Failed));
            }
        }
        *selected = Some(mode.to_owned());
        return Ok(None);
    }
}

fn check_start_choices(
    lever: &mut Connection,
    offer: &Offer,
    selection: &mut Selection<'_>,
    interactive: bool,
) -> Result<Option<Ended>> {
    if offer.requires_mode && offer.modes.is_empty() {
        eprintln!(
            "Codex offers no access modes in this folder. Choose another harness or check the folder’s settings."
        );
        return Ok(Some(Ended::Failed));
    }
    let empty = ProjectStart::default();
    let project = selection.project.as_deref().unwrap_or(&empty);
    let has_modes = offer.modes.iter().any(|m| AccessMode::parse(&m.id).is_some());
    let missing = |id: &str| !offer.models.iter().any(|m| m.id == id);
    selection.codex_access = has_modes;
    if !has_modes && selection.mode.as_deref() == Some(AccessMode::AUTO_ID) {
        eprintln!("Choose a mode offered by this harness.");
        return Ok(Some(Ended::Failed));
    }
    let check_auto = selection.mode.as_deref().is_none_or(is_auto_mode)
        && (offer.models.iter().any(|m| m.auto_unavailable)
            || lacks_auto(offer)
            || selection.model.is_some_and(missing)
            || project.model.as_deref().is_some_and(missing)
            || offer.default_model.as_deref().is_some_and(missing));
    if !has_modes && !check_auto && project.effort.is_none() {
        return Ok(None);
    }
    let Reply::Instances(snapshot) = lever.request(&ClientRequest::Instances)? else {
        return Ok(Some(Ended::Failed));
    };
    let defaults = StartDefaults {
        project,
        default_instance: snapshot.default_instance(),
        settings: &snapshot.new_thread,
        last: &snapshot.last_pick,
    };
    let model = selection.model.or_else(|| {
        let id = offer.instance.as_deref()?;
        defaults.model_in(id, Some(offer)).map(|(model, _)| model)
    });
    let instance = snapshot
        .instances
        .iter()
        .find(|i| Some(&i.config.id) == offer.instance.as_ref());
    let inherited = instance.map(|i| defaults.mode(&i.config, None, offer.configured_mode()).0);
    if selection.mode_id().or(inherited).is_some_and(is_auto_mode) {
        let complete;
        let checked = if model.is_some_and(missing) {
            let Some(all) = complete_offer(lever, offer, project)? else {
                return Ok(Some(Ended::Failed));
            };
            complete = all;
            &complete
        } else {
            offer
        };
        if let Some(reason) = auto_problem(checked, model)
            && let Some(ended) = choose_start_access(lever, checked, &mut selection.mode, model, interactive, reason)?
        {
            return Ok(Some(ended));
        }
    }
    if !check_project_effort(lever, offer, project, model, defaults.default_instance)? {
        return Ok(Some(Ended::Failed));
    }
    if has_modes {
        let project_mode = offer
            .instance
            .as_deref()
            .and_then(|id| project.mode_for(id, defaults.default_instance));
        if selection.mode.is_none() && project_mode.is_some_and(|mode| !check_project_mode(offer, &snapshot, mode)) {
            return Ok(Some(Ended::Failed));
        }
        let Some(access) = effective_access(offer, &snapshot, selection.mode_id().or(inherited)) else {
            eprintln!("Choose an available mode with `crowbar-agent modes`.");
            return Ok(Some(Ended::Failed));
        };
        show_access(&access);
    }
    Ok(None)
}

/// Before starting a fresh interactive thread, checks whether any Model is
/// available. When OpenCode's free hosted Models are off and no provider is
/// signed in, offers the choice on a terminal: enable free hosted Models, or
/// sign in. Non-interactive (piped) input is never read as a choice.
pub(crate) fn ensure_model_choice(
    lever: &mut Connection,
    selection: &mut Selection<'_>,
    interactive: bool,
    single: bool,
) -> Result<Option<Ended>> {
    let instance = selection.instance;
    let reply = lever.request(&ClientRequest::Models {
        instance: instance.map(str::to_string),
        cwd: Some(crate::connection::current_cwd()?),
        refresh: false,
        include_hidden: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Some(Ended::Failed));
    }
    let Reply::Models { offer, project_start } = reply else {
        return Ok(None);
    };
    selection.project = Some(Box::new(project_start));
    if !offer.supported || !offer.models.is_empty() {
        return check_start_choices(lever, &offer, selection, interactive);
    }
    let (target, snapshot) = empty_catalog_context(lever, offer.instance.as_deref().or(instance))?.unzip();
    match hidden_choice(lever, &offer, target.as_ref(), selection)? {
        HiddenChoice::Selected(checked) => return check_start_choices(lever, &checked, selection, interactive),
        HiddenChoice::Refused => return Ok(Some(Ended::Failed)),
        HiddenChoice::Empty => {}
    }
    if single && target.as_ref().is_some_and(|i| !i.kind.configured_access()) {
        return check_start_choices(lever, &offer, selection, interactive);
    }
    let hint = crowbar_protocol::lever::model_setup_hint(target.as_ref());
    let Some(target) = target.filter(|i| interactive && i.can_enable_free_models()) else {
        eprintln!("crowbar-agent: No Model is available. {hint}");
        return Ok(Some(Ended::Failed));
    };
    let resolved_instance = Some(target.id.clone());

    if let Some(snapshot) = snapshot {
        let empty = ProjectStart::default();
        let defaults = StartDefaults {
            project: selection.project.as_deref().unwrap_or(&empty),
            settings: &snapshot.new_thread,
            last: &snapshot.last_pick,
            default_instance: snapshot.default_instance(),
        };
        let modes = defaults.setup_modes(
            &snapshot.instances,
            resolved_instance.as_deref().zip(selection.mode.as_deref()),
            |id| (offer.instance.as_deref() == Some(id)).then_some(&offer),
        );
        eprintln!("{}", crate::connection::plain(&modes));
    }
    eprintln!("No Model is available yet. Choose how to connect {}:", target.id);
    eprintln!("  1. Use OpenCode's free hosted Models (requests go to OpenCode's makers)");
    eprintln!(
        "  2. Sign in to a provider (`crowbar-agent login --harness {}`)",
        target.id
    );
    eprint!("Choice [1/2]: ");
    let _ = stderr().flush();

    let choice = loop {
        match lever.next(Typing::Wanted)? {
            Happening::Line(line) => break line,
            Happening::EndOfInput => {
                eprintln!();
                eprintln!("crowbar-agent: No Model is available. {hint}");
                return Ok(Some(Ended::Failed));
            }
            Happening::Interrupt => {
                eprintln!();
                return Ok(Some(Ended::Stopped));
            }
            Happening::Server(_) => {}
        }
    };

    if matches!(choice.trim(), "1" | "2")
        && empty_catalog_target(lever, resolved_instance.as_deref())?.as_ref() != Some(&target)
    {
        eprintln!("crowbar-agent: The harness settings changed. Try again.");
        return Ok(Some(Ended::Failed));
    }
    let after = match choice.trim() {
        "1" => {
            let reply = lever.request(&ClientRequest::SetFreeModels {
                instance: resolved_instance.clone(),
                enabled: true,
            })?;
            if refused(&reply).is_some() {
                return Ok(Some(Ended::Failed));
            }
            eprintln!("Enabled OpenCode's free hosted Models.");
            "enabling free hosted Models"
        }
        "2" => {
            let code = run_harness_login(Some(&target));
            if code == ExitCode::from(130) {
                return Ok(Some(Ended::Stopped));
            }
            if code != ExitCode::SUCCESS {
                return Ok(Some(Ended::Failed));
            }
            let _ = lever.request(&ClientRequest::CheckInstances {
                id: resolved_instance.clone(),
            });
            "sign-in"
        }
        _ => {
            eprintln!("crowbar-agent: No Model chosen. {hint}");
            return Ok(Some(Ended::Failed));
        }
    };
    let refreshed = lever.request(&ClientRequest::Models {
        instance: resolved_instance.clone(),
        cwd: Some(crate::connection::current_cwd()?),
        refresh: true,
        include_hidden: false,
    })?;
    if refused(&refreshed).is_some() {
        return Ok(Some(Ended::Failed));
    }
    if let Reply::Models { offer, project_start } = refreshed {
        if offer.instance != resolved_instance || selection.project.as_deref() != Some(&project_start) {
            eprintln!("crowbar-agent: The project or harness changed. Check the folder and try again.");
            return Ok(Some(Ended::Failed));
        }
        if !offer.models.is_empty() {
            return check_start_choices(lever, &offer, selection, interactive);
        }
        let target = empty_catalog_target(lever, offer.instance.as_deref())?;
        match hidden_choice(lever, &offer, target.as_ref(), selection)? {
            HiddenChoice::Selected(checked) => return check_start_choices(lever, &checked, selection, interactive),
            HiddenChoice::Refused => return Ok(Some(Ended::Failed)),
            HiddenChoice::Empty => {}
        }
    }
    eprintln!("crowbar-agent: No Model is available after {after}.");
    Ok(Some(Ended::Failed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::{
        HarnessInstanceStatus, InstanceModelsConfig, InstanceState, LastPick, NewThreadStart,
    };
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
                HarnessKind::Codex => "/tmp/codex".into(),
                HarnessKind::Antigravity => "/tmp/agy".into(),
                HarnessKind::Acp => "/tmp/my-acp".into(),
            },
            config_dir: config_dir.map(str::to_string),
            args: vec![],
            env: BTreeMap::new(),
            sensitive_env: vec![],
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: true,
            models: InstanceModelsConfig::default(),
            watch_paths: vec![],
        }
    }

    #[test]
    fn terminal_checks_auto_on_the_selected_model_before_taking_a_message() {
        let offer: Offer = serde_json::from_value(serde_json::json!({
            "models":[{"id":"one"},{"id":"two","auto_unavailable":true}],
            "modes":[{"id":"auto","name":"Auto"},{"id":"plan","name":"Plan"}],
            "default":"one","supported":true
        }))
        .unwrap();
        assert_eq!(auto_problem(&offer, Some("one")), None);
        assert_eq!(
            auto_problem(&offer, Some("two")),
            Some(crowbar_protocol::lever::MODEL_WITHOUT_AUTO)
        );
    }

    #[test]
    fn thread_access_overrides_its_instance_then_follows_the_folder_offer() {
        let mut snapshot: InstancesSnapshot = serde_json::from_value(serde_json::json!({
            "instances":[{"id":"work","kind":"codex","name":"Work","program":"codex","state":"ready"}]
        }))
        .unwrap();
        let mut offer = Offer {
            instance: Some("work".into()),
            access_source: Some(crowbar_protocol::lever::AccessSource::User),
            modes: ["unrestricted", "workspace-write", "read-only", AccessMode::AUTO_ID]
                .into_iter()
                .map(|id| crowbar_protocol::lever::ModeInfo {
                    id: id.into(),
                    name: id.into(),
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(
            effective_access(&offer, &snapshot, None).as_deref(),
            Some("unrestricted")
        );
        offer.access_source = None;
        assert_eq!(
            effective_access(&offer, &snapshot, None).as_deref(),
            Some(AccessMode::AUTO_ID)
        );
        offer.access_source = Some(crowbar_protocol::lever::AccessSource::User);
        snapshot.new_thread.mode = Some("ask-first".into());
        assert_eq!(effective_access(&offer, &snapshot, None).as_deref(), Some("read-only"));
        snapshot.new_thread.mode = Some("workspace-write".into());
        snapshot.new_thread.instance = Some("personal".into());
        assert_eq!(
            effective_access(&offer, &snapshot, None).as_deref(),
            Some("unrestricted")
        );
        snapshot.new_thread.instance = Some("work".into());
        assert_eq!(
            effective_access(&offer, &snapshot, None).as_deref(),
            Some("workspace-write")
        );
        assert_eq!(
            effective_access(&offer, &snapshot, Some("read-only")).as_deref(),
            Some("read-only")
        );
        assert!(effective_access(&offer, &snapshot, Some("ask-first")).is_none());
    }

    #[test]
    fn antigravity_login_uses_the_session_folder_and_removes_inherited_credentials() {
        let mut inst = sample_instance("work", HarnessKind::Antigravity, Some("/tmp/work profile"));
        inst.args = vec!["acp".into(), "--disable-telemetry".into()];
        inst.sensitive_env = vec!["WORK_CREDENTIAL".into()];
        let cmd = build_sign_in_command(Some(&inst)).unwrap();
        assert_eq!(cmd.get_program(), "/tmp/agy");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "acp",
                "--disable-telemetry",
                "--gemini-dir",
                "/tmp/work profile",
                "--login"
            ]
        );
        for name in ["GOOGLE_API_KEY", "GEMINI_API_KEY", "WORK_CREDENTIAL"] {
            assert!(cmd.get_envs().any(|(key, value)| key == name && value.is_none()));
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
    fn codex_login_uses_the_selected_program_arguments_and_home() {
        let mut inst = sample_instance("codex-work", HarnessKind::Codex, Some("/tmp/ignored"));
        inst.env.insert("HOME".into(), "/tmp/work".into());
        inst.env
            .insert(crowbar_protocol::lever::CODEX_HOME_ENV.into(), "~/codex".into());
        inst.args = vec!["--profile".into(), "work".into()];
        inst.sensitive_env = vec!["WORK_CREDENTIAL".into()];
        let cmd = build_sign_in_command(Some(&inst)).unwrap();
        assert_eq!(cmd.get_program(), "/tmp/codex");
        for name in ["OPENAI_API_KEY", "CODEX_API_KEY", "WORK_CREDENTIAL"] {
            assert!(cmd.get_envs().any(|(key, value)| key == name && value.is_none()));
        }
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["--profile", "work", "login"]);
        assert!(
            cmd.get_envs()
                .any(|(key, value)| key == crowbar_protocol::lever::CODEX_HOME_ENV
                    && value == Some("/tmp/work/codex".as_ref()))
        );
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
    fn resolve_login_instance_finds_explicit_claude_or_falls_back_to_opencode() {
        let snap = InstancesSnapshot {
            copy_retention: Default::default(),
            project_delegation: vec![],
            delegation: Default::default(),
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

        assert!(validate_requested_target(None, false, None).is_ok());
    }

    #[test]
    fn sign_in_command_falls_back_by_kind_and_refuses_acp_with_its_label() {
        let mut oc = sample_instance("oc", HarnessKind::OpenCode, None);
        oc.program = "   ".into();
        let oc_cmd = build_sign_in_command(Some(&oc)).expect("opencode fallback");
        assert_eq!(oc_cmd.get_program(), "opencode");
        assert_eq!(oc_cmd.get_args().collect::<Vec<_>>(), ["auth", "login"]);

        let mut cc = sample_instance("cc", HarnessKind::ClaudeCode, None);
        cc.program = String::new();
        let cc_cmd = build_sign_in_command(Some(&cc)).expect("claude fallback");
        assert_eq!(cc_cmd.get_program(), "claude");
        assert_eq!(cc_cmd.get_args().collect::<Vec<_>>(), ["auth", "login"]);

        let acp = sample_instance("my-acp", HarnessKind::Acp, None);
        assert_eq!(
            build_sign_in_command(Some(&acp)).unwrap_err(),
            "Harness 'my-acp' (Agent Client Protocol) has no sign-in flow."
        );

        let none_cmd = build_sign_in_command(None).expect("default sign-in");
        assert_eq!(none_cmd.get_program(), "opencode");
        assert_eq!(none_cmd.get_args().collect::<Vec<_>>(), ["auth", "login"]);
    }
}
