//! One-shot administrative subcommands for `crowbar-agent`: listing threads,
//! status, models, efforts, commands, modes, projects, answers, unqueue, stop,
//! and thread lifecycle (archive/delete).

mod activity;
mod decisions;
mod paired;
mod versions;

use crate::connection::{Connection, Happening, Typing, plain};
use crate::ended::Ended;
use crate::places::Folders;
use crate::render::{
    OWN_COPY, WatchedTask, access_name, assignment_origin, continues_assignment, copy_lines, discussion_lines,
    mode_name, refusal_message, refused, switched_on, task_line, task_line_in, task_origin, writes_in_a_shared_folder,
};
pub(crate) use activity::activity;
use crowbar_protocol::lever::{
    Assignment, BranchCapacity, CancelCapabilityRequest, CapabilityAvailability, CapabilityBackend,
    CapabilityResolvedTarget, CapabilityTarget, ClientRequest, CopyOffer, DelegateAccess, DelegateDepth, DelegateModel,
    DelegateOutcome, DelegateRequest, DelegateStatus, DelegateTarget, ErrorCode, Event, FleetTaskView,
    GenerateImageRequest, GroupAction, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig,
    InstancesSnapshot, LaunchThread, LaunchWorkspace, ModelInfo, NewThreadStart, ProviderKeyStatus, REPEAT_WARNING,
    RecoverTasks, RecoveryAction, RemoveCopies, Reply, ReviewCopies, SHARE_INSTEAD, TaskHistory, TaskOverlap,
    TaskParent, TaskSummary, ThreadState, ThreadSummary, WindowsClosing, task_start_status,
};
pub(crate) use decisions::decisions;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read, Result};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
pub(crate) use versions::versions;

#[derive(Debug, PartialEq)]
pub(crate) struct GenerateImageArgs {
    pub(crate) prompt: String,
    pub(crate) reference_images: Vec<String>,
    pub(crate) aspect_ratio: Option<String>,
    pub(crate) size: Option<String>,
    pub(crate) output_path: Option<String>,
    pub(crate) provider: Option<String>,
    pub(crate) harness: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) json: bool,
}

fn resolve_cli_path(raw: &str) -> Result<String> {
    let path = std::path::Path::new(raw);
    if raw.ends_with('/') || matches!(raw.rsplit('/').next(), Some("" | "." | "..")) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "An image path must name a file.",
        ));
    }
    let absolute = std::path::absolute(path)?;
    absolute
        .into_os_string()
        .into_string()
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "An image path must be valid UTF-8."))
}

fn format_harness_capability(capability_label: Option<&str>, model: Option<&str>) -> Option<String> {
    match (capability_label, model) {
        (Some(label), Some(model)) if label != model => Some(format!("{label} ({model})")),
        (Some(label), _) => Some(label.to_string()),
        (None, Some(model)) => Some(model.to_string()),
        (None, None) => None,
    }
}

pub(crate) fn capability_status(lever: &mut Connection, json: bool) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::CapabilityStatus)?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::CapabilityStatus(status) = reply else {
        return Ok(Ended::Failed);
    };
    if json {
        let rendered = serde_json::to_string_pretty(&status)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        println!("{rendered}");
        return Ok(Ended::Done);
    }
    if let Some(err) = status.settings_error.as_deref() {
        eprintln!("crowbar-agent: settings error: {}", plain(err));
    }
    let ig = &status.image_generation;
    let state_word = match ig.state {
        CapabilityAvailability::Ready => "ready",
        CapabilityAvailability::Unavailable => "unavailable",
        CapabilityAvailability::Ambiguous => "ambiguous",
        CapabilityAvailability::Off => "off",
    };
    println!("Image generation: {state_word}");
    if let Some(target) = ig.resolved.as_ref() {
        match target {
            CapabilityResolvedTarget::Provider {
                provider,
                provider_name,
                model,
            } => println!(
                "  Target: {} ({}) · {}",
                plain(provider_name),
                plain(provider),
                plain(model)
            ),
            CapabilityResolvedTarget::Harness {
                instance,
                name,
                model,
                capability_label,
            } => {
                if let Some(desc) = format_harness_capability(capability_label.as_deref(), model.as_deref()) {
                    println!("  Target: {} ({}) · {}", plain(name), plain(instance), plain(&desc));
                } else {
                    println!("  Target: {} ({})", plain(name), plain(instance));
                }
            }
        }
    }
    if let Some(reason) = ig.reason.as_deref() {
        println!("  Note:   {}", plain(reason));
    }
    if !ig.harnesses.is_empty() {
        println!("Image-capable harnesses:");
        for harness in &ig.harnesses {
            let state = if harness.ready { "ready" } else { "not ready" };
            if let Some(desc) = format_harness_capability(harness.capability_label.as_deref(), harness.model.as_deref())
            {
                println!(
                    "  {} ({}, {state}) · {}",
                    plain(&harness.name),
                    plain(&harness.instance),
                    plain(&desc)
                );
            } else {
                println!("  {} ({}, {state})", plain(&harness.name), plain(&harness.instance));
            }
        }
    }
    if ig.providers.is_empty() {
        println!("Providers: none configured.");
    } else {
        println!("Providers:");
        for provider in &ig.providers {
            let enabled = if provider.enabled { "on" } else { "off" };
            let key = provider.key_status.label();
            let http_note = if provider.insecure_http_warning {
                " [plain HTTP]"
            } else {
                ""
            };
            println!(
                "  {} ({}, {enabled}, {key}) · {} · {}{http_note}",
                plain(&provider.id),
                provider.kind.as_str(),
                plain(&provider.default_model),
                plain(&provider.base_url),
            );
        }
    }
    Ok(Ended::Done)
}

struct DisclosedImageTarget {
    backend: CapabilityBackend,
    id: String,
    name: String,
    display_model: String,
    request_model: Option<String>,
}

fn disclosed_harness(
    id: &str,
    name: &str,
    capability_label: Option<&str>,
    verified_model: Option<&str>,
    requested_model: Option<&str>,
) -> std::result::Result<DisclosedImageTarget, String> {
    if let (Some(verified), Some(requested)) = (verified_model, requested_model)
        && requested != verified
    {
        return Err(format!("{name} can only generate images with {verified}."));
    }
    let model = verified_model.or(requested_model);
    Ok(DisclosedImageTarget {
        backend: CapabilityBackend::Harness,
        id: id.to_owned(),
        name: name.to_owned(),
        display_model: format_harness_capability(capability_label, model)
            .unwrap_or_else(|| "image-generator".to_string()),
        request_model: model.map(str::to_string),
    })
}

fn select_disclosed_target(
    status: &crowbar_protocol::lever::CapabilityStatus,
    provider_override: Option<&str>,
    harness_override: Option<&str>,
    model_override: Option<&str>,
) -> std::result::Result<DisclosedImageTarget, String> {
    let ig = &status.image_generation;
    if ig.state == CapabilityAvailability::Off {
        return Err(ig
            .reason
            .clone()
            .unwrap_or_else(|| "Image generation is off. Turn it on in Lever Settings.".to_string()));
    }
    let explicit_model = match model_override {
        Some(raw) => {
            if !crowbar_protocol::lever::is_valid_model_id(raw) {
                return Err("Enter a valid Model ID.".to_string());
            }
            Some(raw)
        }
        None => None,
    };
    if let Some(req_id) = harness_override {
        let Some(harness) = ig.harnesses.iter().find(|h| h.instance == req_id) else {
            return Err(format!("There is no ready image-capable harness '{req_id}'."));
        };
        if !harness.ready {
            return Err(format!(
                "Harness {} ({}) is not installed, signed in or able to run.",
                harness.name, harness.instance
            ));
        }
        return disclosed_harness(
            &harness.instance,
            &harness.name,
            harness.capability_label.as_deref(),
            harness.model.as_deref(),
            explicit_model,
        );
    }
    if let Some(req_id) = provider_override {
        let Some(provider) = ig.providers.iter().find(|p| p.id == req_id) else {
            return Err(format!("There is no configured Provider '{req_id}'."));
        };
        if !provider.enabled {
            return Err(format!("Provider {} is switched off.", provider.name));
        }
        match provider.key_status {
            ProviderKeyStatus::Locked => {
                return Err(format!(
                    "The keyring is locked. Unlock the desktop to use Provider {} for image generation.",
                    provider.name
                ));
            }
            ProviderKeyStatus::NotSet => {
                return Err(format!("Provider {} has no API key set in the keyring.", provider.name));
            }
            ProviderKeyStatus::Set | ProviderKeyStatus::NotRequired => {}
        }
        let pinned_model = match &ig.configured {
            CapabilityTarget::Provider { provider: p, model } if p == req_id => model.as_deref(),
            _ => None,
        };
        let model = explicit_model
            .or(pinned_model)
            .unwrap_or(&provider.default_model)
            .to_string();
        return Ok(DisclosedImageTarget {
            backend: CapabilityBackend::Provider,
            id: provider.id.clone(),
            name: provider.name.clone(),
            display_model: model.clone(),
            request_model: Some(model),
        });
    }

    match ig.resolved.as_ref() {
        Some(CapabilityResolvedTarget::Provider {
            provider,
            provider_name,
            model,
        }) => {
            let chosen_model = explicit_model.unwrap_or(model).to_string();
            Ok(DisclosedImageTarget {
                backend: CapabilityBackend::Provider,
                id: provider.clone(),
                name: provider_name.clone(),
                display_model: chosen_model.clone(),
                request_model: Some(chosen_model),
            })
        }
        Some(CapabilityResolvedTarget::Harness {
            instance,
            name,
            model,
            capability_label,
        }) => disclosed_harness(
            instance,
            name,
            capability_label.as_deref(),
            model.as_deref(),
            explicit_model,
        ),
        None => Err(ig
            .reason
            .clone()
            .unwrap_or_else(|| "Image generation is unavailable.".to_string())),
    }
}

pub(crate) fn generate_image(lever: &mut Connection, args: &GenerateImageArgs) -> Result<Ended> {
    let mut reference_images = Vec::with_capacity(args.reference_images.len());
    for raw in &args.reference_images {
        reference_images.push(resolve_cli_path(raw)?);
    }
    let output_path = args.output_path.as_deref().map(resolve_cli_path).transpose()?;

    let status_reply = match lever.request(&ClientRequest::CapabilityStatus) {
        Ok(reply) => reply,
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
            eprintln!("crowbar-agent: cancelled image generation.");
            return Ok(Ended::Stopped);
        }
        Err(err) => return Err(err),
    };
    if refused(&status_reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::CapabilityStatus(status) = status_reply else {
        return Ok(Ended::Failed);
    };
    let target = match select_disclosed_target(
        &status,
        args.provider.as_deref(),
        args.harness.as_deref(),
        args.model.as_deref(),
    ) {
        Ok(target) => target,
        Err(why) => {
            eprintln!("crowbar-agent: {}", plain(&why));
            return Ok(Ended::Failed);
        }
    };

    let expected = match target.backend {
        CapabilityBackend::Provider => {
            let Some(provider) = status
                .image_generation
                .providers
                .into_iter()
                .find(|p| p.id == target.id)
            else {
                eprintln!("crowbar-agent: The selected Provider is no longer configured.");
                return Ok(Ended::Failed);
            };
            Some(provider)
        }
        CapabilityBackend::Harness => None,
    };
    let endpoint = expected
        .as_ref()
        .map_or_default(|p| format!(" · {}", plain(&p.base_url)));
    eprintln!(
        "Generating image via {} ({}) · {}{endpoint}",
        plain(&target.name),
        plain(&target.id),
        plain(&target.display_model)
    );
    if !reference_images.is_empty() {
        let refs: Vec<String> = reference_images.iter().map(|p| plain(p).into_owned()).collect();
        eprintln!("  References: {}", refs.join(", "));
    }
    if let Some(out) = output_path.as_deref() {
        eprintln!("  Output:     {}", plain(out));
    }

    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let request_id = format!("cli-{}-{stamp}", std::process::id());
    let request = ClientRequest::GenerateImage(GenerateImageRequest {
        request_id: Some(request_id.clone()),
        prompt: args.prompt.clone(),
        reference_images,
        aspect_ratio: args.aspect_ratio.clone(),
        size: args.size.clone(),
        output_path,
        backend: Some(target.backend),
        provider: Some(target.id),
        model: target.request_model,
        expected_provider: expected.map(Box::new),
    });

    let reply = match lever.request(&request) {
        Ok(reply) => reply,
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
            let _ = lever.send(&ClientRequest::CancelCapability(CancelCapabilityRequest { request_id }));
            eprintln!("crowbar-agent: requested cancellation. The image may already have been saved.");
            return Ok(Ended::Stopped);
        }
        Err(err) => return Err(err),
    };
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::GeneratedImage(result) = reply else {
        return Ok(Ended::Failed);
    };
    if args.json {
        let rendered = serde_json::to_string_pretty(&result)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        println!("{rendered}");
    } else {
        println!("Generated image: {}", plain(&result.path));
        println!(
            "  Format:   {} ({}x{}, {} bytes)",
            plain(&result.mime_type),
            result.width,
            result.height,
            result.bytes
        );
        println!("  SHA-256:  {}", plain(&result.sha256));
        let label = match target.backend {
            CapabilityBackend::Provider => "Provider",
            CapabilityBackend::Harness => "Harness",
        };
        println!("  {label}: {} ({})", plain(&result.provider), plain(&result.model));
    }
    Ok(Ended::Done)
}

fn build_set_model_request(thread: &str, instance: Option<&str>, model: &str) -> ClientRequest {
    ClientRequest::SetModel {
        thread: thread.to_string(),
        model: model.to_string(),
        instance: instance.map(str::to_string),
    }
}

fn format_model_set(
    thread: &str,
    model: &str,
    instance: Option<&str>,
    harness_name: Option<&str>,
    mode: Option<&str>,
    requested_instance: Option<&str>,
) -> String {
    let thread = plain(thread);
    let model = plain(model);
    let harness = harness_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| instance.map(str::trim).filter(|s| !s.is_empty()))
        .or_else(|| requested_instance.map(str::trim).filter(|s| !s.is_empty()))
        .map(plain);
    let mode_suffix = mode
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_default(|m| format!(" (Mode: {})", mode_name(m)));
    match harness {
        Some(harness) => format!("Model for {thread} set to {model} on {harness}{mode_suffix}."),
        None => format!("Model for {thread} set to {model}{mode_suffix}."),
    }
}

/// `crowbar-agent --resume ID [--harness H] --model M`: set a thread's Model or move it to another harness instance.
pub(crate) fn set_model(lever: &mut Connection, thread: &str, instance: Option<&str>, model: &str) -> Result<Ended> {
    let reply = lever.request(&build_set_model_request(thread, instance, model))?;
    if let Some(code) = refused(&reply) {
        return Ok(if *code == ErrorCode::Working {
            Ended::Refused
        } else {
            Ended::Failed
        });
    }
    let Reply::ModelSet {
        thread,
        model,
        instance: reply_instance,
        harness_name,
        mode,
    } = reply
    else {
        return Ok(Ended::Failed);
    };
    eprintln!(
        "{}",
        format_model_set(
            &thread,
            &model,
            reply_instance.as_deref(),
            harness_name.as_deref(),
            mode.as_deref(),
            instance,
        )
    );
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --mode M`: set a thread's mode.
pub(crate) fn set_mode(lever: &mut Connection, thread: &str, mode: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::SetMode {
        thread: thread.to_string(),
        mode: mode.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::ModeSet { thread, mode } = reply else {
        return Ok(Ended::Failed);
    };
    eprintln!("{} is now in {}.", plain(&thread), mode_name(&mode));
    Ok(Ended::Done)
}

fn parse_answer_responses(answer: &str) -> Option<std::collections::BTreeMap<String, String>> {
    let trimmed = answer.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let parsed: std::collections::BTreeMap<String, String> = serde_json::from_str(trimmed).ok()?;
    (!parsed.is_empty()).then_some(parsed)
}

/// `crowbar-agent --resume ID --answer REQUEST ANSWER`: answer a request.
pub(crate) fn answer(lever: &mut Connection, thread: &str, request: &str, answer: &str) -> Result<Ended> {
    let responses = parse_answer_responses(answer);
    let reply = lever.request(&ClientRequest::Answer {
        thread: thread.to_string(),
        request: request.to_string(),
        answer: if responses.is_some() {
            "reply".to_string()
        } else {
            answer.to_string()
        },
        responses,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Answered {answer}.");
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --unqueue Q`: take back a message that waits.
pub(crate) fn unqueue(lever: &mut Connection, thread: &str, queued: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Unqueue {
        thread: thread.to_string(),
        queued: queued.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Taken back.");
    Ok(Ended::Done)
}

fn from_now(at: i64, now: i64) -> String {
    let secs = (at - now).max(0);
    match secs {
        0..60 => "in under a minute".to_string(),
        60..3600 => format!("in {} min", secs / 60),
        3600..172_800 => format!("in {} h {} min", secs / 3600, (secs % 3600) / 60),
        _ => format!("in {} days", secs / 86_400),
    }
}

/// `crowbar-agent waits`: every wait that outlasts its turn, with its thread,
/// what it waits on, and how it stands.
pub(crate) fn waits(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Waits {
        thread: None,
        watch: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Waits { waits } = reply else {
        return Ok(Ended::Failed);
    };
    if waits.is_empty() {
        eprintln!("No thread waits on anything.");
        return Ok(Ended::Done);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    for wait in &waits {
        let mut how = Vec::new();
        match wait.held.as_deref() {
            Some("stop") if wait.retry_turn.is_some() => {
                how.push(crowbar_protocol::lever::WaitWire::STOPPED_RETRY.to_string());
            }
            Some("too-often") => how.push("held: it came too often".to_string()),
            Some("assignment-changed") => how.push("assignment changed, reminder will not be sent".to_string()),
            Some("passed") => how.push("passed while it was held: it will not come".to_string()),
            Some(held) => how.push(
                crowbar_protocol::lever::goal_hold_reason(held)
                    .unwrap_or("held until your next message to the thread")
                    .to_string(),
            ),
            None => {}
        }
        if wait.came {
            how.push("came, waiting to start a turn".to_string());
        } else if let (Some(next), None) = (wait.next, wait.held.as_ref()) {
            how.push(format!("next {}", from_now(next, now)));
        }
        if !wait.repeat && !matches!(wait.on.as_str(), "time" | "session") {
            how.push("once".to_string());
        }
        let how = if how.is_empty() {
            String::new()
        } else {
            format!("  ({})", how.join(", "))
        };
        println!(
            "{}  {}  {}{how}",
            plain(&wait.wait),
            plain(&wait.thread),
            plain(&wait.what)
        );
        if let Some(note) = &wait.note {
            for line in plain(note).lines() {
                if line.is_empty() {
                    println!();
                } else {
                    println!("    {line}");
                }
            }
        }
    }
    Ok(Ended::Done)
}

/// `crowbar-agent end-wait W`: end a wait.
pub(crate) fn end_wait(lever: &mut Connection, wait: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::EndWait { wait: wait.to_string() })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Ended.");
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --project NAME [--place DIR | --path DIR]`:
/// make a thread a project tied to a folder.
pub(crate) fn make_project(
    lever: &mut Connection,
    thread: &str,
    name: Option<&str>,
    place: Option<&str>,
    path: Option<&str>,
) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::MakeProject {
        thread: thread.to_string(),
        name: name.map(str::to_string),
        place: place.map(str::to_string),
        path: path.map(str::to_string),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::ProjectMade { thread, cwd, created } = reply else {
        return Ok(Ended::Failed);
    };
    let thread = plain(&thread);
    let cwd = plain(&cwd);
    if created {
        eprintln!("{thread} is now a project at {cwd} (created).");
    } else {
        eprintln!("{thread} is now a project at {cwd}.");
    }
    Ok(Ended::Done)
}

fn show_start_mode(mode: &str) {
    match mode {
        crowbar_protocol::lever::CONFIGURED_ACCESS => {
            println!("Codex uses config.toml when set and otherwise starts in Auto.");
        }
        crowbar_protocol::lever::CHOOSE_ACCESS => println!("Choose access before starting a thread."),
        _ => println!("New threads start in {}.", mode_name(mode)),
    }
}

/// `crowbar-agent default-mode [auto|ask-first|full-access]`: show or set the mode
/// new threads start in.
pub(crate) fn default_mode(lever: &mut Connection, mode: Option<&str>) -> Result<Ended> {
    let Some(mode) = mode else {
        let reply = lever.request(&ClientRequest::Status)?;
        if refused(&reply).is_some() {
            return Ok(Ended::Failed);
        }
        let Reply::Status(status) = reply else {
            return Ok(Ended::Failed);
        };
        let default = status.default_mode.unwrap_or_default();
        show_start_mode(&default);
        if crowbar_protocol::lever::is_auto_mode(&default) {
            println!("{}", crowbar_protocol::lever::AUTO_START_HINT);
        }
        return Ok(Ended::Done);
    };
    let reply = lever.request(&ClientRequest::SetDefaultMode { mode: mode.to_string() })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::DefaultMode { mode } = reply else {
        return Ok(Ended::Failed);
    };
    eprintln!("New threads start in {}.", mode_name(&mode));
    if mode == "auto" {
        eprintln!("{}", crowbar_protocol::lever::AUTO_START_HINT);
    }
    Ok(Ended::Done)
}

pub(crate) fn modes(lever: &mut Connection, instance: Option<&str>) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Models {
        instance: instance.map(str::to_string),
        cwd: Some(crate::connection::current_cwd()?),
        refresh: true,
        include_hidden: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Models { offer, project_start } = reply else {
        return Ok(Ended::Failed);
    };
    let Reply::Instances(snapshot) = lever.request(&ClientRequest::Instances)? else {
        return Ok(Ended::Failed);
    };
    let project_mode = offer
        .instance
        .as_deref()
        .and_then(|id| project_start.mode_for(id, snapshot.default_instance()));
    let instance = snapshot
        .instances
        .iter()
        .find(|i| Some(&i.config.id) == offer.instance.as_ref());
    let access = crate::onboarding::effective_access(&offer, &snapshot, None);
    let start = if let Some(mode) = project_mode {
        crate::onboarding::check_project_mode(&offer, &snapshot, mode)
            .then(|| instance.map_or(mode, |i| i.config.kind.starting_mode(mode)))
    } else {
        Some(
            access
                .as_deref()
                .unwrap_or_else(|| snapshot.new_thread.start_mode(instance.map(|i| &i.config))),
        )
    };
    for mode in &offer.modes {
        let mark = match (Some(mode.id.as_str()) == start, project_mode.is_some()) {
            (true, true) => " (default) · This project",
            (true, false) => " (default)",
            _ => "",
        };
        println!(
            "{}  {}{mark}  {}",
            plain(&mode.id),
            plain(&mode.name),
            mode.description()
        );
    }
    if offer.modes.is_empty() {
        eprintln!("The harness offered no modes for this folder.");
    }
    Ok(Ended::Done)
}

/// `crowbar-agent models [--harness ID]`: list the Models the harness offers.
pub(crate) fn models(lever: &mut Connection, instance: Option<&str>) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Models {
        instance: instance.map(str::to_string),
        cwd: Some(crate::connection::current_cwd()?),
        refresh: false,
        include_hidden: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Models { offer, project_start } = reply else {
        return Ok(Ended::Failed);
    };
    if !offer.supported {
        eprintln!("The harness does not list Models.");
        return Ok(Ended::Done);
    }
    if offer.models.is_empty() {
        let target = crate::onboarding::empty_catalog_target(lever, offer.instance.as_deref().or(instance))?;
        if target.as_ref().is_some_and(|i| !i.models.hidden.is_empty()) {
            let Some(complete) = crate::onboarding::complete_offer(lever, &offer, &project_start)? else {
                return Ok(Ended::Failed);
            };
            if !complete.models.is_empty() {
                eprintln!("{}", crate::onboarding::ALL_HIDDEN);
                return Ok(Ended::Done);
            }
        }
        let hint = crowbar_protocol::lever::model_setup_hint(target.as_ref());
        eprintln!("No Models are available. {hint}");
        return Ok(if target.is_some_and(|i| i.kind.configured_access()) {
            Ended::Failed
        } else {
            Ended::Done
        });
    }
    let project_model = if project_start.model.is_some() && instance.is_some() && project_start.instance.is_none() {
        let Reply::Instances(snapshot) = lever.request(&ClientRequest::Instances)? else {
            return Ok(Ended::Failed);
        };
        project_start
            .model
            .as_deref()
            .filter(|_| offer.instance.as_deref() == snapshot.default_instance())
    } else {
        project_start
            .model
            .as_deref()
            .filter(|_| project_start.instance.is_none() || offer.instance == project_start.instance)
    };
    let default = project_model.or(offer.default_model.as_deref());
    for entry in &offer.models {
        let id = plain(&entry.id);
        let name = plain(&entry.name);
        let mark = match (default == Some(entry.id.as_str()), project_model.is_some()) {
            (true, true) => "  (default) · This project",
            (true, false) => "  (default)",
            _ => "",
        };
        if name.is_empty() || name == id {
            println!("{id}{mark}");
        } else {
            println!("{id}  {name}{mark}");
        }
    }
    if project_model.is_some_and(|id| !offer.models.iter().any(|m| m.id == id)) {
        eprintln!(
            "crowbar-agent: The project’s Model is not listed here. Choose another Model or check Lever Settings."
        );
    }
    Ok(Ended::Done)
}

fn listed_threads(lever: &mut Connection) -> Result<Option<Vec<ThreadSummary>>> {
    let reply = lever.request(&ClientRequest::List {
        watch: false,
        archived: false,
    })?;
    let Reply::List { threads } = reply else {
        refused(&reply);
        return Ok(None);
    };
    Ok(Some(threads))
}

fn originating<'a>(threads: &'a [ThreadSummary], thread: &'a str) -> &'a str {
    let given_by = |thread: &&str| {
        let parent = threads
            .iter()
            .find(|listed| listed.thread == **thread)?
            .parent
            .as_ref()?;
        (!parent.independent).then_some(parent.thread.as_str())
    };
    std::iter::successors(Some(thread), given_by)
        .take(threads.len() + 1)
        .last()
        .unwrap_or(thread)
}

fn branch_line(branch: BranchCapacity, depth: DelegateDepth, originating: &str) -> String {
    format!(
        "{} of {} places taken under {} · level {} of {}",
        branch.active,
        branch.limit,
        plain(originating),
        depth.level,
        depth.levels
    )
}

pub(crate) fn promote(lever: &mut Connection, thread: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Tasks {
        thread: thread.into(),
        before: None,
        watch: false,
    })?;
    let Reply::Tasks(page) = reply else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    let attached = page
        .parent
        .filter(|source| !source.independent && page.thread == thread);
    if attached.as_ref().is_some_and(|source| source.system_copy.is_some()) {
        eprintln!("A system experiment stays with its parent. Start a fresh thread for independent work.");
        return Ok(Ended::Refused);
    }
    let Some(threads) = listed_threads(lever)? else {
        return Ok(Ended::Failed);
    };
    let request = if let Some(source) = attached {
        eprintln!("{} · {}", plain(thread), task_origin(&source));
        let gave_work = threads.iter().any(|listed| listed.is_delegate_of(thread));
        eprintln!("{}", source.promotion_explanation(gave_work));
        ClientRequest::Promote {
            thread: thread.into(),
            task: source.task,
        }
    } else if let Some(row) = threads.iter().find(|row| row.thread == thread && page.thread == thread)
        && let Some(side) = row.side.as_ref().filter(|side| !side.independent)
    {
        eprintln!("{} · {}", plain(thread), crate::render::side_origin(side));
        if let Some(copy) = &row.copy {
            if copy.copy_removed {
                eprintln!("{}", crowbar_protocol::lever::COPY_REMOVED);
            } else if !threads
                .iter()
                .any(|parent| parent.thread == side.thread && !parent.archived && parent.cwd == row.cwd)
            {
                eprintln!("It stays in the same copy at {}.", plain(&row.cwd));
            } else {
                eprintln!(
                    "Both threads will still see edits in the same copy at {}.",
                    plain(&row.cwd)
                );
            }
        }
        eprintln!(
            "This thread will keep working when its parent stops. It keeps its access unless Lever can’t keep to both its mode and the parent’s. In that case it asks first and only reads until you pick another mode. Other threads can find it where history access allows."
        );
        ClientRequest::PromoteSide {
            thread: thread.into(),
            parent: side.thread.clone(),
        }
    } else {
        eprintln!("Choose a child thread or Side that is still attached.");
        return Ok(Ended::Refused);
    };
    if let Some(ended) = confirm(lever, "Make this thread independent?", None)? {
        return Ok(ended);
    }
    let reply = lever.request(&request)?;
    if !matches!(reply, Reply::Ok) {
        refused(&reply);
        return Ok(Ended::Failed);
    }
    println!(
        "{} is independent. Stop this branch with crowbar-agent --stop {}.",
        plain(thread),
        plain(thread)
    );
    Ok(Ended::Done)
}

pub(crate) fn remove_copy(lever: &mut Connection, target: &ReviewCopies) -> Result<Ended> {
    let mut reply = lever.request(&ClientRequest::ReviewCopies(target.clone()))?;
    while let Reply::CopyReview(review) = reply {
        let Some(confirmation) = review.confirmation.clone() else {
            eprintln!("Review the copies again before removing them.");
            return Ok(Ended::Refused);
        };
        if review.target != *target || review.copies.is_empty() || review.copies.iter().any(|row| row.blocked.is_some())
        {
            eprintln!("The copies changed. Check them again before removing them.");
            return Ok(Ended::Refused);
        }
        for row in &review.copies {
            eprintln!("{}", crate::places::review_lines(row));
        }
        eprintln!("\n{}", review.consequence());
        if let Some(ended) = confirm(lever, review.question(), None)? {
            return Ok(ended);
        }
        reply = lever.request(&ClientRequest::RemoveCopies(RemoveCopies { confirmation }))?;
    }
    let Reply::CopiesRemoved { copies } = reply else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    for id in copies {
        println!("Removed {}", plain(&id));
    }
    Ok(Ended::Done)
}

pub(crate) fn confirm(lever: &mut Connection, question: &str, repeat: Option<&RecoverTasks>) -> Result<Option<Ended>> {
    eprint!("{question} Type yes to confirm: ");
    loop {
        match lever.next(Typing::Wanted)? {
            Happening::Server(message) => {
                if let Some(request) = repeat
                    && let Some(Event::Task { thread, task }) = message.as_event()
                    && request.invalidated_by(thread, task)
                {
                    eprintln!(
                        "\nCancelled. The group changed. Check crowbar-agent tasks {}.",
                        plain(thread)
                    );
                    return Ok(Some(Ended::Refused));
                }
            }
            Happening::Line(line) if line.trim() == "yes" => return Ok(None),
            Happening::Line(_) | Happening::EndOfInput => {
                eprintln!("Cancelled.");
                return Ok(Some(Ended::Refused));
            }
            Happening::Interrupt => return Ok(Some(Ended::Stopped)),
        }
    }
}

fn read_tasks(lever: &mut Connection, thread: &str, before: Option<u64>, watch: bool) -> Result<Reply> {
    let reply = lever.request(&ClientRequest::Tasks {
        thread: thread.into(),
        before,
        watch,
    })?;
    if let Reply::Tasks(page) = &reply
        && (page.thread != thread
            || page
                .before
                .is_some_and(|cursor| cursor == 0 || before.is_some_and(|prev| cursor >= prev)))
    {
        return Err(std::io::Error::other("Lever returned an unexpected task history page."));
    }
    Ok(reply)
}

fn task_page(lever: &mut Connection, thread: &str, before: Option<u64>) -> Result<Option<TaskHistory>> {
    let reply = read_tasks(lever, thread, before, false)?;
    let Reply::Tasks(page) = reply else {
        refused(&reply);
        return Ok(None);
    };
    Ok(Some(page))
}

pub(crate) fn task_parent(lever: &mut Connection, child: &str) -> Result<Option<TaskParent>> {
    Ok(match read_tasks(lever, child, None, false)? {
        Reply::Tasks(page) => page.parent,
        _ => None,
    })
}

pub(crate) fn parent_task(
    lever: &mut Connection,
    child: &str,
    parent: &TaskParent,
    watch: bool,
) -> Result<Option<WatchedTask>> {
    if parent.access.limited() {
        return Ok(None);
    }
    let mut before = None;
    let mut latest = None;
    loop {
        let reply = read_tasks(lever, &parent.thread, before, watch && before.is_none())?;
        let Reply::Tasks(page) = reply else {
            if !matches!(
                reply,
                Reply::Error {
                    code: ErrorCode::NoThread,
                    ..
                }
            ) {
                refused(&reply);
            }
            return Ok(None);
        };
        for task in page
            .tasks
            .into_iter()
            .filter(|row| row.child.as_ref().is_some_and(|link| link.thread == child))
        {
            if task.turn == parent.turn && task.group == parent.group && task.id == parent.task {
                let row = latest
                    .filter(|next| !parent.independent && continues_assignment(&task, next))
                    .unwrap_or(task);
                return Ok(Some(WatchedTask::new(page.thread, row, page.archived)));
            }
            latest.get_or_insert(task);
        }
        let Some(cursor) = page.before else {
            return Ok(None);
        };
        before = Some(cursor);
    }
}

pub(crate) fn recover(
    lever: &mut Connection,
    thread: &str,
    group: Option<&str>,
    action: &RecoveryAction,
) -> Result<Ended> {
    if matches!(action, RecoveryAction::SendAgain { .. }) {
        let reply = lever.request(&ClientRequest::Resume {
            thread: thread.into(),
            conversation: None,
        })?;
        if !matches!(&reply, Reply::Resumed(record) if record.thread == thread) {
            refused(&reply);
            return Ok(Ended::Failed);
        }
    }
    let mut before = None;
    loop {
        let Some(page) = task_page(lever, thread, before)? else {
            return Ok(Ended::Failed);
        };
        for tasks in page.tasks.chunk_by(|a, b| a.group == b.group) {
            if group.is_some_and(|id| id != tasks[0].group) {
                continue;
            }
            let returning = matches!(action, RecoveryAction::ReturnResults {});
            let request = if returning && group.is_some() {
                RecoveryAction::return_rechecking_folder(thread, tasks)
            } else {
                action.request(thread, tasks)
            };
            let Some(request) = request else {
                if returning && let Some(reason) = TaskSummary::return_hold(tasks) {
                    eprintln!("{reason}");
                    return Ok(Ended::Failed);
                }
                continue;
            };
            if let RecoveryAction::SendAgain { .. } = action {
                let Some(task) = tasks.iter().find(|t| action.selects(t)) else {
                    continue;
                };
                eprintln!("{}", task_line(task, None));
                eprintln!("{REPEAT_WARNING}");
                if let Some(ended) = confirm(lever, "Send this assignment again?", Some(&request))? {
                    return Ok(ended);
                }
            }
            let reply = lever.request(&ClientRequest::RecoverTasks(request))?;
            if !matches!(reply, Reply::Ok) {
                refused(&reply);
                return Ok(Ended::Failed);
            }
            if matches!(action, RecoveryAction::ReturnResults {}) {
                println!("Report requested. No assignments will be repeated.");
            } else {
                for task in tasks.iter().filter(|t| action.selects(t)) {
                    println!("Resuming {}.", plain(&task.id));
                }
            }
            return Ok(Ended::Done);
        }
        let Some(cursor) = page.before else {
            eprintln!(
                "That choice is unavailable. Check crowbar-agent tasks {}.",
                plain(thread)
            );
            return Ok(Ended::Refused);
        };
        before = Some(cursor);
    }
}

pub(crate) fn tasks(lever: &mut Connection, thread: &str) -> Result<Ended> {
    let mut paired = paired::Actions::default();
    let mut before = None;
    let mut folders = None;
    loop {
        let Some(page) = task_page(lever, thread, before)? else {
            return Ok(Ended::Failed);
        };
        if before.is_none() {
            if let Some(parent) = page.parent {
                let task = parent_task(lever, thread, &parent, false)?.map(|task| task.row);
                println!("{}", assignment_origin(&parent, task.as_ref()));
                if let Some(task) = task {
                    for overlap in task.overlaps {
                        println!("  {}", plain(&overlap.warning()));
                    }
                }
            } else if page.tasks.is_empty() {
                println!("No tasks for this thread.");
            }
        }
        if let Some(activity) = page.parent_activity {
            println!("{}", activity.label());
        }
        if folders.is_none() && page.tasks.iter().any(writes_in_a_shared_folder) {
            folders = Some(Folders::read(lever)?);
        }
        for tasks in page.tasks.chunk_by(|a, b| a.group == b.group) {
            let first = &tasks[0];
            let group = plain(&first.group);
            if let Some(purpose) = &first.group_purpose {
                print!("{} · ", plain(purpose));
            }
            let status = TaskSummary::group_recovery(tasks);
            print!("{group} · turn {}", first.turn);
            if let Some(label) = TaskSummary::group_status(tasks) {
                print!(" · {label}");
            } else if let Some(state) = status {
                print!(" · {}", state.label());
            }
            if let Some(choice) = TaskSummary::report_choice(tasks) {
                print!(" · {choice}");
            }
            println!();
            if first.alternative().is_some() {
                println!("  Compare with crowbar-agent versions {} {group}", plain(thread));
            }
            for task in tasks {
                let shared = folders.as_ref().and_then(|folders| folders.of_task(task, thread));
                println!("  {}", task_line_in(task, status, shared));
                if task.state.is_active() {
                    paired.show(lever, thread, task)?;
                }
                if let Some(choice) = task.alternative().and_then(|version| version.chosen.as_ref()) {
                    println!(
                        "    Chosen at turn {} · compare again to check for later edits",
                        choice.turn
                    );
                }
                if task.waits_to_start() {
                    println!("    crowbar-agent withdraw-task {} {}", plain(thread), plain(&task.id));
                }
                if let Some(activity) = task.activity.as_deref().filter(|_| task.state.is_active()) {
                    println!("    {}", plain(activity));
                }
                if let Some(child) = task.child.as_ref().filter(|_| task.delegates_status().is_some()) {
                    println!("    crowbar-agent tasks {}", plain(&child.thread));
                    for source in task
                        .pending_stop_threads(thread)
                        .filter(|source| *source != child.thread)
                    {
                        println!("    crowbar-agent tasks {}", plain(source));
                    }
                }
                if let Some(answer) = task.excerpt.as_deref().filter(|_| {
                    task.recovery.is_some() && task.fleet.as_deref().and_then(FleetTaskView::status).is_none()
                }) {
                    println!("    {}", plain(answer));
                }
                if let Some(action) = RecoveryAction::for_task(task)
                    && action.request(thread, tasks).is_some()
                {
                    let flag = if matches!(action, RecoveryAction::SendAgain { .. }) {
                        "--send-again"
                    } else {
                        "--task"
                    };
                    println!("    crowbar-agent recover {} {flag} {}", plain(thread), plain(&task.id));
                }
            }
            for line in discussion_lines(thread, first, None, tasks.iter()) {
                println!("  {line}");
            }
            let remaining = RecoveryAction::ResumeRemaining {};
            if tasks.iter().filter(|t| remaining.selects(t)).count() > 1 && remaining.request(thread, tasks).is_some() {
                println!("  crowbar-agent recover {} --remaining {group}", plain(thread));
            }
            if let Some(reason) = TaskSummary::return_hold(tasks) {
                println!("  {reason}");
            } else if (RecoveryAction::ReturnResults {}).request(thread, tasks).is_some() {
                println!("  crowbar-agent recover {} --return {group}", plain(thread));
            }
            if let Some(action) = TaskSummary::group_action(tasks) {
                let command = match action {
                    GroupAction::Pause => "pause-group",
                    GroupAction::Resume => "resume-group",
                };
                println!("  crowbar-agent {command} {} {group}", plain(thread));
            }
            if !tasks.iter().any(|task| task.group_stopped) && tasks.iter().any(TaskSummary::can_stop_group) {
                println!("  crowbar-agent stop-group {} {group}", plain(thread));
            }
        }
        let Some(cursor) = page.before else {
            return Ok(Ended::Done);
        };
        before = Some(cursor);
    }
}

pub(crate) fn retry_key() -> Result<String> {
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

pub(crate) fn projects(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Projects { watch: false })?;
    let Reply::Projects { projects, .. } = reply else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    if projects.is_empty() {
        eprintln!("No projects yet. Open a folder in the Agent drawer to add one.");
    }
    for project in projects {
        println!(
            "{}  {}  {}",
            plain(&project.id),
            plain(&project.name),
            plain(&project.primary)
        );
    }
    Ok(Ended::Done)
}

pub(crate) fn launch(lever: &mut Connection, mut request: LaunchThread) -> Result<Ended> {
    let key = match request.request_id {
        Some(key) => key,
        None => retry_key()?,
    };
    eprintln!("To retry this launch, use --key {}", plain(&key));
    request.request_id = Some(key);
    let named = request.project.is_some();
    let chosen = matches!(request.workspace, Some(LaunchWorkspace::ExistingCopy { .. }));
    if !crate::places::settle(lever, &mut request)? {
        return Ok(Ended::Failed);
    }
    let made = match &request.workspace {
        Some(LaunchWorkspace::ExistingCopy { id, .. }) if !chosen => id.clone(),
        _ => None,
    };
    let reply = lever.request(&ClientRequest::LaunchThread(request))?;
    let Reply::ThreadLaunched(receipt) = reply else {
        if refused(&reply) == Some(&ErrorCode::InvalidRequest) && named {
            eprintln!("Use crowbar-agent projects to check project IDs and folders.");
        }
        if let Some(copy) = made {
            eprintln!("The copy is kept. Start there with --use-copy {}", plain(&copy));
        }
        return Ok(Ended::Failed);
    };
    println!("{}", plain(&receipt.link));
    eprintln!(
        "{} · {} · {}{}{} · {}",
        plain(&receipt.cwd),
        plain(&receipt.harness_name),
        plain(&receipt.model),
        receipt
            .effort
            .as_deref()
            .map_or_else(String::new, |effort| format!(" · {}", plain(effort))),
        switched_on(&receipt.switches).map_or_else(String::new, |names| format!(" · {names} on")),
        mode_name(&receipt.mode),
    );
    eprintln!(
        "Open the thread with crowbar-agent --resume {}",
        plain(&receipt.thread_id)
    );
    Ok(Ended::Done)
}

const QUIET: Duration = Duration::from_secs(2);

fn in_the_terminals_words(refusal: &str) -> (&str, Vec<&'static str>) {
    let mut ways = Vec::new();
    let lever_chose = refusal.strip_suffix(SHARE_INSTEAD);
    let not_made = refusal.starts_with("A copy could not be made.");
    if not_made {
        ways.push(if lever_chose.is_some() {
            "To leave part of a large folder out of the copy, use --copy current --exclude PATH."
        } else {
            "To leave part of a large folder out of the copy, use --exclude PATH."
        });
    }
    if not_made || lever_chose.is_some() {
        ways.push("To share the thread’s folder instead, use --copy none.");
    }
    (lever_chose.map_or(refusal, str::trim_end), ways)
}

pub(crate) fn delegate(lever: &mut Connection, mut request: DelegateRequest) -> Result<Ended> {
    if request.key.is_empty() {
        request.key = retry_key()?;
    }
    eprintln!("To retry this task, use --key {}", plain(&request.key));
    let instance = request
        .assignments
        .first()
        .map_or_default(|choice| choice.instance.clone());
    let copies = |choice: &Assignment| matches!(choice.workspace, Some(LaunchWorkspace::Copy(_)));
    let copying = request.assignments.iter().any(copies);
    let thread = request.thread.clone();
    let count = request.assignments.len();
    let turn = request.turn;
    let alternatives = request.alternatives;
    if copying {
        let folders = Folders::read(lever)?;
        let of = folders
            .of(&thread)
            .map_or_else(String::new, |works| format!(" of {}", plain(works.root())));
        if alternatives {
            eprintln!("Preparing {count} copies{of} from the same starting files. Ctrl-C cancels.");
        } else {
            eprintln!("Preparing a copy{of}. Ctrl-C cancels.");
        }
    }
    let (answered, waits) = mpsc::channel::<()>();
    let tells = std::thread::spawn(move || {
        if !copying && waits.recv_timeout(QUIET) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("Lever is still preparing the task. Ctrl-C cancels.");
        }
    });
    let reply = lever.request(&ClientRequest::Delegate(request));
    drop(answered);
    let _ = tells.join();
    let reply = match reply {
        Err(error) if error.kind() == ErrorKind::Interrupted => {
            eprintln!(
                "Cancelled. If the task had already begun, crowbar-agent tasks {} shows it.",
                plain(&thread)
            );
            return Ok(Ended::Stopped);
        }
        reply => reply?,
    };
    let Reply::Delegated(receipt) = reply else {
        if let Reply::Error { code, message, .. } = &reply {
            let (said, ways) = in_the_terminals_words(message);
            eprintln!("crowbar-agent: {}", refusal_message(code, said));
            let command = unread_models(message, &instance);
            for line in command.as_deref().into_iter().chain(ways) {
                eprintln!("{line}");
            }
        }
        return Ok(Ended::Failed);
    };
    if receipt.tasks.len() != count || receipt.thread != thread || receipt.turn != turn {
        eprintln!(
            "This receipt doesn’t match the requested work. Check crowbar-agent tasks {}.",
            plain(&thread)
        );
        return Ok(Ended::Failed);
    }
    let mut ended = Ended::Done;
    for (i, member) in receipt.tasks.iter().enumerate() {
        if alternatives {
            println!("Version {}", i + 1);
        }
        if show_member(&receipt, member) != Ended::Done {
            ended = Ended::Failed;
        }
    }
    if alternatives {
        println!(
            "Compare with crowbar-agent versions {} {}",
            plain(&thread),
            plain(&receipt.group)
        );
    }
    Ok(ended)
}

fn show_member(
    receipt: &crowbar_protocol::lever::DelegateReceipt,
    member: &crowbar_protocol::lever::DelegateMember,
) -> Ended {
    let place = format!(
        "{} · turn {} · {} · {}",
        plain(&receipt.thread),
        receipt.turn,
        plain(&receipt.group),
        plain(&member.task)
    );
    match &member.outcome {
        DelegateOutcome::Paired { fleet, access } => {
            println!("{place}\n{} · {}", plain(&fleet.details()), access.label());
            Ended::Done
        }
        DelegateOutcome::Refused { refusal } => {
            let (said, ways) = in_the_terminals_words(refusal);
            eprintln!("{place}\n{}", plain(said));
            ways.iter().for_each(|line| eprintln!("{line}"));
            Ended::Failed
        }
        DelegateOutcome::Started {
            child,
            access,
            mode,
            why,
            overlaps,
            copy,
            system_copy,
        } => {
            let own = copy.as_ref().map_or_else(String::new, |_| format!(" · {OWN_COPY}"));
            println!("{place} · {}{own}", access_name(*access, mode));
            if let Some(copy) = system_copy {
                for line in copy.details() {
                    println!("{}", plain(&line));
                }
                println!("{}", crowbar_protocol::lever::TaskSystemCopy::SCOPE);
            }
            let left_out = copy.iter().flat_map(|copy| &copy.left_out);
            for line in copy
                .iter()
                .flat_map(|copy| copy_lines(copy))
                .chain(left_out.map(|line| format!("Left out  {line}")))
                .chain(why.clone())
                .chain(overlaps.iter().map(TaskOverlap::warning))
            {
                println!("{}", plain(&line));
            }
            println!("Open the task with crowbar-agent --resume {}", plain(child));
            Ended::Done
        }
        DelegateOutcome::Waits {
            after,
            project_limit,
            needs,
            access,
            mode,
            why,
            copy,
            system_copy,
        } => {
            println!("{place} · {}", access_name(*access, mode));
            if let Some(copy) = system_copy {
                println!("{}", plain(&copy.summary()));
            }
            if let Some(line) = why {
                println!("{}", plain(line));
            }
            let preparing = copy.as_ref().is_some_and(|copy| copy.preparing && copy.made.is_none());
            if let Some(status) = task_start_status(needs.as_ref(), *project_limit, preparing) {
                println!("{} · {status}", plain(&member.task));
            } else {
                println!("{} waits for {}", plain(&member.task), plain(&after.join(" and ")));
            }
            Ended::Done
        }
    }
}

fn show_models(models: &[DelegateModel]) {
    for model in models {
        let efforts = match &model.efforts {
            None => "effort unknown".into(),
            Some(levels) if levels.is_empty() => "no effort selector".into(),
            Some(levels) => levels.join(", "),
        };
        println!("  {}  {}", plain(&model.id), plain(&efforts));
    }
}

fn unread_models(reason: &str, instance: &str) -> Option<String> {
    reason.contains(DelegateStatus::CatalogUnknown.label()).then(|| {
        format!(
            "Run crowbar-agent models --harness {} in the thread’s folder, then try again.",
            plain(instance)
        )
    })
}

fn target_access(target: &DelegateTarget) -> String {
    match target.access.filter(|_| target.status == DelegateStatus::Available) {
        None => unread_models(target.reason(), &target.instance).map_or_else(
            || plain(target.reason()).into_owned(),
            |command| format!("{}. {command}", plain(target.reason())),
        ),
        Some(access) => {
            let name = access_name(access, target.mode.as_deref().unwrap_or_default());
            if access.limited() {
                name
            } else {
                format!("{name} · the parent’s access")
            }
        }
    }
}

fn show_target(target: &DelegateTarget) {
    println!(
        "{}  {} · {}",
        plain(&target.instance),
        plain(&target.name),
        target_access(target)
    );
    for line in target.why.iter().chain(&target.allows) {
        println!("  {}", plain(line));
    }
    show_models(&target.models);
    let Some(limited) = target
        .read_only
        .as_ref()
        .filter(|limited| limited.status == DelegateStatus::Available && !limited.access.is_empty())
    else {
        return;
    };
    let choices: Vec<_> = limited.access.iter().map(|access| access.id()).collect();
    let choices = choices.join(" or ");
    if target.status == DelegateStatus::Available && target.access.is_some_and(DelegateAccess::limited) {
        println!("  Give it a task with --access {choices}");
    } else {
        println!("  To ask for less, use --access {choices}");
    }
    if limited.models != target.models {
        println!("  With less access it offers");
        show_models(&limited.models);
    }
}

fn copies_lines(offer: &CopyOffer) -> Vec<String> {
    let mut lines = vec![match &offer.why {
        Some(why) => format!("Own copy · {why}"),
        None => "Own copy · Use --copy current for a child that can change files".into(),
    }];
    let source = offer.source.iter();
    lines.extend(source.map(|source| format!("Find a commit for --compare-with in {source}")));
    lines
}

pub(crate) fn targets(lever: &mut Connection, thread: &str, instance: Option<&str>) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::DelegateTargets {
        thread: Some(thread.into()),
        project: None,
        cwd: None,
        parent_instance: None,
        parent_mode: None,
        instance: instance.map(str::to_string),
    })?;
    let Reply::DelegateTargets {
        thread,
        parent_mode,
        delegation,
        capacity,
        copies,
        saved,
        targets,
    } = reply
    else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    println!("{} · {}", plain(&thread), mode_name(&parent_mode));
    if let Some(when) = delegation {
        println!("Delegation · {}", when.label());
    }
    if let Some(capacity) = capacity {
        println!("{} of {} places free", capacity.available, capacity.limit);
        if let Some(project) = capacity.project {
            println!(
                "Project · {} of {} working · {} waiting",
                project.active, project.limit, project.queued
            );
        }
        if let (Some(branch), Some(depth)) = (capacity.branch, capacity.depth)
            && (depth.level > 0 || branch.active > 0)
        {
            let originating = if depth.level == 0 {
                thread.clone()
            } else {
                let Some(threads) = listed_threads(lever)? else {
                    return Ok(Ended::Failed);
                };
                originating(&threads, &thread).to_owned()
            };
            println!("{}", branch_line(branch, depth, &originating));
        }
    }
    for line in copies.iter().flat_map(copies_lines) {
        println!("{}", plain(&line));
    }
    if targets.is_empty() {
        println!("No harness instances are configured.");
    }
    targets.iter().for_each(show_target);
    if let Some(saved) = saved {
        for member in saved.members {
            let access = if member.access.limited() {
                let messages = if member.messages { " --messages on" } else { "" };
                format!(" --access {}{messages}", member.access.id())
            } else {
                String::new()
            };
            let mode = member
                .mode
                .as_deref()
                .map_or_else(String::new, |mode| format!(" · {}", mode_name(mode)));
            println!(
                "Return · {} · {} · {} · {} · {}{mode} · --role {} --child {}{access}",
                plain(&member.role),
                plain(&member.target.instance),
                plain(&member.target.model),
                plain(&member.target.effort),
                plain(&member.task),
                plain(&member.role),
                plain(&member.child),
            );
        }
        for team in saved.teams {
            let members = team
                .members
                .iter()
                .map(|member| match &member.target {
                    Some(target) => format!(
                        "{} ({} · {} · {})",
                        member.role, target.instance, target.model, target.effort
                    ),
                    None => member.role.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            println!(
                "Team · {} · {} · {}",
                plain(&team.name),
                plain(&team.source_label()),
                plain(&members)
            );
            if let Some(reason) = team.problem {
                println!("  {}", plain(&reason));
            }
        }
        for (instance, roles) in saved.roles {
            for role in roles {
                println!(
                    "Role · {} · {} · {}",
                    plain(&instance),
                    plain(&role.name),
                    plain(&role.details())
                );
            }
        }
    }
    Ok(Ended::Done)
}

/// `crowbar-agent efforts [--harness ID] M`: list the effort levels of a Model.
pub(crate) fn efforts(lever: &mut Connection, instance: Option<&str>, model: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Efforts {
        cwd: Some(crate::connection::current_cwd()?),
        instance: instance.map(str::to_string),
        model: model.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Efforts { efforts: levels, .. } = reply else {
        return Ok(Ended::Failed);
    };
    if levels.is_empty() {
        eprintln!("{model} has no effort levels.");
        return Ok(Ended::Done);
    }
    for level in &levels {
        let id = plain(&level.id);
        let name = plain(&level.name);
        if name.is_empty() || name == id {
            println!("{id}");
        } else {
            println!("{id}  {name}");
        }
    }
    Ok(Ended::Done)
}

fn no_switches(model: &ModelInfo) -> Option<String> {
    let id = plain(&model.id);
    match &model.switches {
        None => Some(format!(
            "Lever has not read which switches {id} has. It reads them when it lists the harness's Models or runs a turn on this one."
        )),
        Some(switches) => switches.is_empty().then(|| format!("{id} has no switches.")),
    }
}

pub(crate) fn switches(lever: &mut Connection, instance: Option<&str>, model: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Models {
        instance: instance.map(str::to_string),
        cwd: Some(crate::connection::current_cwd()?),
        refresh: false,
        include_hidden: true,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Models { offer, .. } = reply else {
        return Ok(Ended::Failed);
    };
    let Some(found) = offer.models.iter().find(|offered| offered.id == model) else {
        eprintln!("crowbar-agent: The harness does not offer the Model {}.", plain(model));
        return Ok(Ended::Failed);
    };
    if let Some(none) = no_switches(found) {
        eprintln!("{none}");
    }
    for switch in found.switches.iter().flatten() {
        println!(
            "{}  {}  {}",
            plain(&switch.id),
            plain(switch.label()),
            plain(&switch.description)
        );
    }
    Ok(Ended::Done)
}

pub(crate) fn set_switch(lever: &mut Connection, thread: &str, switch: &str, on: bool) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::SetSwitch {
        thread: thread.to_string(),
        switch: switch.to_string(),
        on,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::SwitchesSet { switches, .. } = reply else {
        return Ok(Ended::Failed);
    };
    let state = if switches.get(switch) == Some(&true) {
        "on"
    } else {
        "off"
    };
    eprintln!("{thread} has {} {state} from its next turn.", plain(switch));
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --effort E`: set a thread's effort.
pub(crate) fn set_effort(lever: &mut Connection, thread: &str, effort: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::SetEffort {
        thread: thread.to_string(),
        effort: Some(effort.to_string()),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::EffortSet { effort, .. } = reply else {
        return Ok(Ended::Failed);
    };
    let applied = effort.unwrap_or_default();
    eprintln!("{thread} is now at effort {}.", plain(&applied));
    Ok(Ended::Done)
}

/// `crowbar-agent commands [--harness ID]`: list the commands the harness offers. Lever
/// has the harness say when it has not yet, so this asks again for a while.
pub(crate) fn commands(lever: &mut Connection, instance: Option<&str>, thread: Option<&str>) -> Result<Ended> {
    let req = ClientRequest::Commands {
        thread: thread.map(str::to_owned),
        instance: instance.map(str::to_string),
    };
    let mut reply = lever.request(&req)?;
    for _ in 0..50 {
        if refused(&reply).is_some() {
            return Ok(Ended::Failed);
        }
        if matches!(reply, Reply::Commands { known: true, .. }) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        reply = lever.request(&req)?;
    }
    let Reply::Commands { commands: list, .. } = reply else {
        return Ok(Ended::Failed);
    };
    if list.is_empty() {
        eprintln!("The harness offers no commands.");
        return Ok(Ended::Done);
    }
    for entry in &list {
        let name = plain(&entry.name);
        let description = plain(&entry.description);
        let prefix = entry.kind.prefix();
        if description.is_empty() {
            println!("{prefix}{name}");
        } else {
            println!("{prefix}{name}  {description}");
        }
    }
    Ok(Ended::Done)
}

/// `crowbar-agent free-models [--harness ID] [on|off]`: show or switch OpenCode's free hosted Models.
pub(crate) fn free_models(lever: &mut Connection, instance: Option<&str>, enabled: Option<bool>) -> Result<Ended> {
    match enabled {
        None => {
            if let Some(id) = instance {
                let reply = lever.request(&ClientRequest::Instances)?;
                if refused(&reply).is_some() {
                    return Ok(Ended::Failed);
                }
                let Reply::Instances(snapshot) = reply else {
                    return Ok(Ended::Failed);
                };
                let Some(inst) = snapshot.instances.iter().find(|i| i.config.id == id) else {
                    eprintln!("crowbar-agent: No harness instance named {}.", plain(id));
                    return Ok(Ended::Failed);
                };
                println!(
                    "Free hosted Models ({}): {}.",
                    plain(&inst.config.name),
                    if inst.config.free_hosted_models { "on" } else { "off" }
                );
                return Ok(Ended::Done);
            }
            let reply = lever.request(&ClientRequest::Status)?;
            if refused(&reply).is_some() {
                return Ok(Ended::Failed);
            }
            let Reply::Status(status) = reply else {
                return Ok(Ended::Failed);
            };
            println!(
                "Free hosted Models: {}.",
                if status.free_hosted_models { "on" } else { "off" }
            );
            Ok(Ended::Done)
        }
        Some(enable) => {
            let reply = lever.request(&ClientRequest::SetFreeModels {
                instance: instance.map(str::to_string),
                enabled: enable,
            })?;
            if refused(&reply).is_some() {
                return Ok(Ended::Failed);
            }
            let Reply::FreeModels { enabled, .. } = reply else {
                return Ok(Ended::Failed);
            };
            eprintln!("Free hosted Models turned {}.", if enabled { "on" } else { "off" });
            Ok(Ended::Done)
        }
    }
}

pub(crate) fn withdraw_task(lever: &mut Connection, thread: &str, task: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::WithdrawTask {
        thread: thread.into(),
        task: task.into(),
    })?;
    if refused(&reply).is_some() || !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Stopped task {} before it started.", plain(task));
    Ok(Ended::Done)
}

pub(crate) fn stop_command(lever: &mut Connection, thread: &str, act: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::StopCommand {
        thread: thread.into(),
        act: act.into(),
    })?;
    if refused(&reply).is_some() || !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Asked the Agent to stop the command.");
    Ok(Ended::Done)
}

pub(crate) fn pending_stop_notice(thread: &str) -> String {
    crowbar_protocol::lever::paired_stop_notice(&plain(thread))
}

fn paired_stop_threads(lever: &mut Connection, thread: &str, group: Option<&str>) -> Option<BTreeSet<String>> {
    let mut before = None;
    let mut threads = BTreeSet::new();
    loop {
        let page = task_page(lever, thread, before).ok()??;
        threads.extend(
            page.tasks
                .iter()
                .filter(|task| group.is_none_or(|id| id == task.group))
                .flat_map(|task| task.pending_stop_threads(thread))
                .map(str::to_owned),
        );
        let Some(cursor) = page.before else {
            return Some(threads);
        };
        before = Some(cursor);
    }
}

pub(crate) fn group_activity(lever: &mut Connection, thread: &str, group: &str, action: GroupAction) -> Result<Ended> {
    let reply = lever.request(&action.request(thread.into(), group.into()))?;
    if refused(&reply).is_some() || !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    let group = plain(group);
    match action {
        GroupAction::Pause => eprintln!("New starts paused for group {group}. Work already in progress may finish."),
        GroupAction::Resume => {
            eprintln!("Resumed group {group}. Requests and interrupted work still need your decision.");
        }
    }
    eprintln!("Run crowbar-agent tasks {} to check the group.", plain(thread));
    Ok(Ended::Done)
}

/// `crowbar-agent --stop ID`: stop a working turn in a thread.
pub(crate) fn stop(lever: &mut Connection, thread: &str, group: Option<&str>) -> Result<Ended> {
    let request = match group {
        Some(group) => ClientRequest::StopGroup {
            thread: thread.into(),
            group: group.into(),
        },
        None => ClientRequest::Stop {
            thread: thread.into(),
            turn: None,
        },
    };
    let reply = lever.request(&request)?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    // Lever only acknowledges the stop request here; `--resume` or `--list` shows whether the turn stopped.
    match group {
        Some(group) => eprintln!(
            "Asked the Agent to stop group {}. Its results won’t return automatically.",
            plain(group)
        ),
        None => eprintln!("Asked the Agent to stop."),
    }
    match paired_stop_threads(lever, thread, group) {
        Some(threads) => {
            for source in threads {
                eprintln!("{}", pending_stop_notice(&source));
            }
        }
        None => eprintln!(
            "Couldn’t check paired tasks. Run crowbar-agent tasks {} to check each Stop.",
            plain(thread)
        ),
    }
    Ok(Ended::Done)
}

/// `crowbar-agent status`: Lever's version and configured harnesses.
pub(crate) fn status(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Status)?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Status(info) = reply else {
        return Ok(Ended::Failed);
    };
    let version = plain(&info.lever_version);
    if let Some(err) = info.settings_error.as_deref() {
        eprintln!("crowbar-agent: harness settings error: {}", plain(err));
    }
    if info.harnesses.is_empty() {
        println!("Lever {version} is running with no harness available.");
        return Ok(Ended::Failed);
    }
    let names: Vec<String> = info
        .harnesses
        .iter()
        .map(|h| plain(&h.name).into_owned())
        .filter(|n| !n.is_empty())
        .collect();
    let running = if info.harness_started { "running" } else { "idle" };
    println!("Lever {version}: {} ({running}).", names.join(", "));
    show_start_mode(info.default_mode.as_deref().unwrap_or_default());
    let activity = lever.request(&ClientRequest::Watch)?;
    if refused(&activity).is_some() {
        return Ok(Ended::Failed);
    }
    if let Reply::Activity { working, waiting } = activity {
        let working: Vec<String> = working.iter().map(|id| plain(id).into_owned()).collect();
        let waiting: Vec<String> = waiting.iter().map(|id| plain(id).into_owned()).collect();
        if !working.is_empty() {
            println!("Working: {}.", working.join(", "));
        }
        if !waiting.is_empty() {
            println!("Waiting for you: {}.", waiting.join(", "));
        }
    }
    Ok(Ended::Done)
}

pub(crate) fn ago(seconds: u64) -> String {
    let count = |count: u64, unit: &str| format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" });
    match seconds {
        0..60 => "just now".to_string(),
        60..3600 => count(seconds / 60, "minute"),
        3600..86400 => count(seconds / 3600, "hour"),
        _ => count(seconds / 86400, "day"),
    }
}

/// `crowbar-agent --list`: each thread on a line, the newest first.
pub(crate) fn list(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::List {
        watch: false,
        archived: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::List { threads } = reply else {
        return Ok(Ended::Failed);
    };
    if threads.is_empty() {
        eprintln!("No threads yet.");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs());
    for thread in &threads {
        let updated = u64::try_from(if thread.updated > 0 {
            thread.updated
        } else {
            thread.started
        })
        .unwrap_or(now);
        let sub_note = match thread.subagents {
            0 => String::new(),
            1 => "  (1 subagent)".to_string(),
            n => format!("  ({n} subagents)"),
        };
        let badge = match &thread.state {
            _ if thread.waiting => "  (waiting for you)",
            _ if thread.working => "  (working)",
            ThreadState::Working => "  (working)",
            ThreadState::Failed => "  (failed)",
            ThreadState::Stopped => "  (stopped)",
            ThreadState::Interrupted => "  (interrupted)",
            ThreadState::Idle | ThreadState::Done | ThreadState::Other(_) => "",
        };
        let side = thread.side.as_ref().map_or_else(String::new, |side| {
            let copy = match &thread.copy {
                Some(copy) if !copy.copy_removed && side.independent => " · managed copy",
                Some(copy) if !copy.copy_removed => " · shared copy",
                _ => "",
            };
            format!("  ({}{copy})", crate::render::side_origin(side))
        });
        let independent = if thread.parent.as_ref().is_some_and(|source| source.independent) {
            "  (independent)"
        } else {
            ""
        };
        let held = if thread.result_on_hold {
            "  (result on hold)"
        } else {
            ""
        };
        let removed = if thread.copy.as_ref().is_some_and(|copy| copy.copy_removed) {
            "  (copy removed)"
        } else {
            ""
        };
        println!(
            "{}  {:<14}  {} turn{}  {}{sub_note}{side}{badge}{held}{independent}{removed}",
            plain(&thread.thread),
            ago(now.saturating_sub(updated)),
            thread.turns,
            if thread.turns == 1 { " " } else { "s" },
            plain(&thread.title),
        );
    }
    Ok(Ended::Done)
}

fn waits_for_windows(op: &str, closing: &WindowsClosing) -> [String; 2] {
    let more = closing.count.saturating_sub(closing.windows.len());
    let mut windows: Vec<String> = closing
        .windows
        .iter()
        .map(|window| plain(window).into_owned())
        .collect();
    if more > 0 {
        windows.push(format!("{more} more"));
    }
    let done = if op == "archive" { "archived" } else { "deleted" };
    [
        format!(
            "Not {done} yet. These windows must close first: {}.",
            windows.join(", ")
        ),
        if closing.asked {
            "They were asked to close and may be asking about unsaved work. The drawer can end them anyway or keep the thread.".into()
        } else {
            "Lever couldn't ask them to close. Close them, or end them or keep the thread in the drawer.".into()
        },
    ]
}

/// Archive preserves the record; delete asks the harness to remove its session too.
pub(crate) fn lifecycle(lever: &mut Connection, op: &str, thread: &str) -> Result<Ended> {
    let req = if op == "archive" {
        ClientRequest::Archive {
            thread: thread.to_string(),
            archived: None,
        }
    } else {
        ClientRequest::Delete {
            thread: thread.to_string(),
            reviewed_archive: false,
        }
    };
    let mut reply = lever.request(&req)?;
    if op == "delete"
        && let Reply::Error {
            code: ErrorCode::ConfirmArchiveDelete,
            thread: Some(id),
            message,
            ..
        } = &reply
        && id == thread
    {
        use std::io::IsTerminal;
        eprintln!("{}", plain(message));
        if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
            eprintln!("Confirm deletion in a terminal.");
            return Ok(Ended::Refused);
        }
        lever.start_terminal_choice()?;
        let question = format!("Delete the local archive for {}?", thread.escape_debug());
        if let Some(ended) = confirm(lever, &question, None)? {
            return Ok(ended);
        }
        reply = lever.request(&ClientRequest::Delete {
            thread: thread.to_string(),
            reviewed_archive: true,
        })?;
    }
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    match (op, reply) {
        ("archive", Reply::Archived { .. }) => {}
        (_, Reply::Closing { closing, .. }) => {
            for line in waits_for_windows(op, &closing) {
                eprintln!("{line}");
            }
            return Ok(Ended::Failed);
        }
        ("delete", Reply::Deleted { warning, .. }) => {
            if let Some(warning) = warning {
                eprintln!("{}", plain(&warning));
            }
        }
        _ => return Ok(Ended::Failed),
    }
    eprintln!("Thread {}.", if op == "archive" { "archived" } else { "deleted" });
    Ok(Ended::Done)
}

fn print_instance(inst: &HarnessInstanceStatus) {
    let mut notes = Vec::new();
    if let Some(ver) = inst.version.as_deref() {
        notes.push(format!("v{}", plain(ver)));
    }
    if let Some(who) = inst.signed_in_as.as_deref() {
        notes.push(format!("signed in as {}", plain(who)));
    }
    if let Some(detail) = inst.state_detail.as_deref() {
        notes.push(plain(detail).into_owned());
    }
    let tail = if notes.is_empty() {
        String::new()
    } else {
        format!("  ({})", notes.join("; "))
    };
    println!(
        "{}  {}  {}  {}{tail}",
        plain(&inst.config.id),
        plain(&inst.config.name),
        inst.config.kind.as_str(),
        inst.state.as_str(),
    );
}

fn print_instances_snapshot(snapshot: &InstancesSnapshot) {
    if let Some(err) = snapshot.settings_error.as_deref() {
        eprintln!("crowbar-agent: harness settings error: {}", plain(err));
    }
    if snapshot.instances.is_empty() {
        eprintln!("No harness instances configured.");
        return;
    }
    for inst in &snapshot.instances {
        print_instance(inst);
    }
}

/// `crowbar-agent harnesses`: list configured harness instances with their state.
pub(crate) fn harnesses(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Instances)?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Instances(snapshot) = reply else {
        return Ok(Ended::Failed);
    };
    print_instances_snapshot(&snapshot);
    Ok(Ended::Done)
}

/// `crowbar-agent harnesses check [ID]`: re-probe harness instances and print their state.
pub(crate) fn harnesses_check(lever: &mut Connection, instance: Option<&str>) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::CheckInstances {
        id: instance.map(str::to_string),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Instances(snapshot) = reply else {
        return Ok(Ended::Failed);
    };
    print_instances_snapshot(&snapshot);
    Ok(Ended::Done)
}

/// Parameters for `crowbar-agent harnesses add`.
#[derive(Debug, PartialEq)]
pub(crate) struct AddHarnessArgs {
    pub(crate) id: String,
    pub(crate) kind: HarnessKind,
    pub(crate) program: String,
    pub(crate) name: Option<String>,
    pub(crate) accent: Option<String>,
    pub(crate) config_dir: Option<String>,
    pub(crate) args: Vec<String>,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) enabled: bool,
}

/// `crowbar-agent harnesses add ...`: add a new harness instance.
pub(crate) fn harnesses_add(lever: &mut Connection, opts: &AddHarnessArgs) -> Result<Ended> {
    let name = opts.name.clone().unwrap_or_else(|| opts.id.clone());
    let config = HarnessInstanceConfig {
        id: opts.id.clone(),
        kind: opts.kind,
        name,
        // Empty accent lets Lever fill its canonical per-kind default.
        accent: opts.accent.clone().unwrap_or_default(),
        enabled: opts.enabled,
        program: opts.program.clone(),
        config_dir: opts.config_dir.clone(),
        args: opts.args.clone(),
        env: opts.env.clone(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    };
    let reply = lever.request(&ClientRequest::AddInstance {
        instance: config,
        secrets: BTreeMap::new(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Instance { instance } = reply else {
        return Ok(Ended::Failed);
    };
    print_instance(&instance);
    Ok(Ended::Done)
}

/// Parameters for `crowbar-agent harnesses set`.
#[derive(Debug, PartialEq)]
pub(crate) struct SetHarnessArgs {
    pub(crate) id: String,
    pub(crate) name: Option<String>,
    pub(crate) accent: Option<String>,
    pub(crate) enabled: Option<bool>,
    pub(crate) program: Option<String>,
    pub(crate) config_dir: Option<Option<String>>,
    pub(crate) args: Option<Vec<String>>,
    pub(crate) env_set: BTreeMap<String, String>,
    pub(crate) env_unset: Vec<String>,
}

/// `crowbar-agent harnesses set <id> ...`: update an existing harness instance.
pub(crate) fn harnesses_set(lever: &mut Connection, opts: &SetHarnessArgs) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Instances)?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Instances(snapshot) = reply else {
        return Ok(Ended::Failed);
    };
    let Some(existing) = snapshot.instances.iter().find(|i| i.config.id == opts.id) else {
        eprintln!("crowbar-agent: No harness instance named {}.", plain(&opts.id));
        return Ok(Ended::Failed);
    };
    let mut cfg = existing.config.clone();
    if let Some(ref name) = opts.name {
        cfg.name.clone_from(name);
    }
    if let Some(ref accent) = opts.accent {
        cfg.accent.clone_from(accent);
    }
    if let Some(enabled) = opts.enabled {
        cfg.enabled = enabled;
    }
    if let Some(ref program) = opts.program {
        cfg.program.clone_from(program);
    }
    if let Some(ref dir) = opts.config_dir {
        cfg.config_dir.clone_from(dir);
    }
    if let Some(ref args) = opts.args {
        cfg.args.clone_from(args);
    }
    for (k, v) in &opts.env_set {
        cfg.env.insert(k.clone(), v.clone());
    }
    for k in &opts.env_unset {
        cfg.env.remove(k);
    }
    let updated = lever.request(&ClientRequest::UpdateInstance { instance: cfg })?;
    if refused(&updated).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Instance { instance } = updated else {
        return Ok(Ended::Failed);
    };
    print_instance(&instance);
    Ok(Ended::Done)
}

/// `crowbar-agent harnesses remove <id>`: remove a custom harness instance.
pub(crate) fn harnesses_remove(lever: &mut Connection, id: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::RemoveInstance { id: id.to_string() })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Removed harness instance {}.", plain(id));
    Ok(Ended::Done)
}

/// `crowbar-agent harnesses reset <id>`: reset a built-in harness instance to defaults.
pub(crate) fn harnesses_reset(lever: &mut Connection, id: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::ResetInstance { id: id.to_string() })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Instance { instance } = reply else {
        return Ok(Ended::Failed);
    };
    print_instance(&instance);
    Ok(Ended::Done)
}

/// `crowbar-agent default-start [...]`: show or set how new threads start.
pub(crate) fn default_start(lever: &mut Connection, update: Option<NewThreadStart>) -> Result<Ended> {
    let (nt, lp) = match update {
        None => {
            let reply = lever.request(&ClientRequest::Instances)?;
            if refused(&reply).is_some() {
                return Ok(Ended::Failed);
            }
            let Reply::Instances(snapshot) = reply else {
                return Ok(Ended::Failed);
            };
            (snapshot.new_thread, Some(snapshot.last_pick))
        }
        Some(mut new_thread) => {
            let current = lever.request(&ClientRequest::Instances)?;
            let Reply::Instances(snapshot) = current else {
                refused(&current);
                return Ok(Ended::Failed);
            };
            new_thread.remembered_modes = snapshot.new_thread.remembered_modes;
            let reply = lever.request(&ClientRequest::SetNewThread { new_thread })?;
            if refused(&reply).is_some() {
                return Ok(Ended::Failed);
            }
            let Reply::NewThread { new_thread } = reply else {
                return Ok(Ended::Failed);
            };
            (new_thread, None)
        }
    };
    let mut parts = Vec::new();
    if let Some(ref inst) = nt.instance {
        parts.push(format!("harness={}", plain(inst)));
    }
    if let Some(ref model) = nt.model {
        parts.push(format!("model={}", plain(model)));
    }
    if let Some(ref effort) = nt.effort {
        parts.push(format!("effort={}", plain(effort)));
    }
    for (switch, on) in &nt.switches {
        parts.push(format!("{}={}", plain(switch), if *on { "on" } else { "off" }));
    }
    if let Some(ref mode) = nt.mode {
        parts.push(format!("mode={}", mode_name(mode)));
    }
    if parts.is_empty() {
        println!("New threads follow your last pick.");
    } else {
        println!("New threads start with: {}.", parts.join(", "));
    }
    for (id, mode) in &nt.remembered_modes {
        println!("New threads on {} use {}.", plain(id), mode_name(mode));
    }
    if let Some(lp) = lp {
        let mut lp_parts = Vec::new();
        if let Some(ref inst) = lp.instance {
            lp_parts.push(format!("harness={}", plain(inst)));
        }
        if let Some(ref model) = lp.model {
            lp_parts.push(format!("model={}", plain(model)));
        }
        if let Some(ref effort) = lp.effort {
            lp_parts.push(format!("effort={}", plain(effort)));
        }
        if !lp_parts.is_empty() {
            println!("Last pick: {}.", lp_parts.join(", "));
        }
    }
    Ok(Ended::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_that_was_not_made_is_explained_with_the_options_of_the_terminal() {
        let exclude = "To leave part of a large folder out of the copy, use --exclude PATH.";
        let copy_without = "To leave part of a large folder out of the copy, use --copy current --exclude PATH.";
        let share = "To share the thread’s folder instead, use --copy none.";
        let failed = "A copy could not be made. No space. Nothing was sent.";
        let changed = "This thread works in /work/Book/art.";
        for (refusal, said, ways) in [
            (failed.to_owned(), failed, vec![exclude, share]),
            (format!("{failed} {SHARE_INSTEAD}"), failed, vec![copy_without, share]),
            (format!("{changed} {SHARE_INSTEAD}"), changed, vec![share]),
            (changed.to_owned(), changed, vec![]),
        ] {
            assert_eq!(in_the_terminals_words(&refusal), (said, ways), "{refusal}");
        }
    }

    #[test]
    fn the_targets_say_whether_a_child_can_have_its_own_copy_and_where_its_commits_are() {
        use serde_json::json;
        let lines = |offer| copies_lines(&serde_json::from_value(offer).unwrap());
        let offered = "Own copy · Use --copy current for a child that can change files";
        assert_eq!(lines(json!({"available":true})), [offered]);
        assert_eq!(
            lines(json!({"available":true,"source":"/work/Book"})),
            [offered, "Find a commit for --compare-with in /work/Book"]
        );
        assert_eq!(
            lines(json!({"available":false,"why":"This folder is in no project."})),
            ["Own copy · This folder is in no project."]
        );
    }

    #[test]
    fn the_originating_thread_is_the_first_one_upward_that_nobody_holds() {
        use serde_json::json;
        let threads: Vec<ThreadSummary> = [
            ("low", Some(("middle", false))),
            ("middle", Some(("top", false))),
            ("top", None),
            ("freed", Some(("top", true))),
            ("below-freed", Some(("freed", false))),
            ("orphan", Some(("gone", false))),
            ("one", Some(("other", false))),
            ("other", Some(("one", false))),
        ]
        .into_iter()
        .map(|(thread, parent)| {
            let parent = parent.map(|(parent, independent)| {
                json!({"thread":parent,"turn":1,"group":"work","task":thread,"access":"parent","independent":independent})
            });
            serde_json::from_value(json!({"thread":thread,"title":"","parent":parent})).unwrap()
        })
        .collect();
        for (thread, top) in [
            ("low", "top"),
            ("middle", "top"),
            ("top", "top"),
            ("below-freed", "freed"),
            ("freed", "freed"),
            ("orphan", "gone"),
            ("unlisted", "unlisted"),
        ] {
            assert_eq!(originating(&threads, thread), top, "{thread}");
        }
        assert!(["one", "other"].contains(&originating(&threads, "one")));
        let line = branch_line(
            BranchCapacity { limit: 8, active: 6 },
            DelegateDepth { level: 1, levels: 3 },
            "t-top\u{1b}[2J",
        );
        assert_eq!(line, "6 of 8 places taken under t-top␛[2J · level 1 of 3");
    }

    #[test]
    fn a_harness_whose_models_are_unread_names_the_command_that_reads_them() {
        use super::{target_access, unread_models};
        use crowbar_protocol::lever::DelegateTarget;
        let target = |status: &str| -> DelegateTarget {
            serde_json::from_value(serde_json::json!({
                "instance":"work","name":"Work","status":status,"models":[]
            }))
            .unwrap()
        };
        let command = "Run crowbar-agent models --harness work in the thread’s folder, then try again.";
        assert_eq!(
            target_access(&target("catalog-unknown")),
            format!("Models for this folder have not been checked. {command}")
        );
        assert_eq!(target_access(&target("off")), "switched off");
        let refused = "Assignment 1 (work): Models for this folder have not been checked";
        assert_eq!(unread_models(refused, "work").as_deref(), Some(command));
        assert_eq!(unread_models("Assignment 1 (work): switched off", "work"), None);
    }

    #[test]
    fn waits_show_hours_and_minutes_until_two_full_days_remain() {
        let now = 1_798_304_400;
        for (minutes, expected) in [
            (1_440, "in 24 h 0 min"),
            (43 * 60 + 13, "in 43 h 13 min"),
            (48 * 60 - 1, "in 47 h 59 min"),
            (48 * 60, "in 2 days"),
        ] {
            assert_eq!(from_now(now + minutes * 60, now), expected);
        }
    }

    #[test]
    fn a_time_is_said_in_the_largest_unit_that_fits() {
        assert_eq!(ago(0), "just now");
        assert_eq!(ago(59), "just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(7199), "1 hour ago");
        assert_eq!(ago(7200), "2 hours ago");
        assert_eq!(ago(3 * 86400 + 5), "3 days ago");
    }

    #[test]
    fn a_thread_that_waits_for_windows_is_said_to_be_kept_until_they_close() {
        let mut closing = WindowsClosing {
            revision: "r1".into(),
            end: crowbar_protocol::lever::ThreadEnding::Archive,
            project: None,
            windows: vec![
                "Workspace 1: Editor — \u{1b}[2Jnotes.txt".into(),
                "Workspace 2: foot — make".into(),
            ],
            count: 4,
            asked: true,
            paused: false,
        };
        let [waits, asked] = waits_for_windows("archive", &closing);
        assert_eq!(
            waits,
            "Not archived yet. These windows must close first: Workspace 1: Editor — ␛[2Jnotes.txt, Workspace 2: foot — make, 2 more."
        );
        assert!(asked.contains("unsaved work"));
        closing.asked = false;
        let [waits, unasked] = waits_for_windows("delete", &closing);
        assert!(waits.starts_with("Not deleted yet."));
        assert!(unasked.contains("couldn't ask"));
    }

    #[test]
    fn a_model_whose_switches_are_unread_is_not_said_to_have_none() {
        let mut model = ModelInfo {
            id: "extra".into(),
            ..Default::default()
        };
        assert!(no_switches(&model).unwrap().contains("has not read"));
        model.switches = Some(Vec::new());
        assert_eq!(no_switches(&model).as_deref(), Some("extra has no switches."));
        model.switches = Some(vec![Default::default()]);
        assert_eq!(no_switches(&model), None);
    }

    #[test]
    fn parses_json_structured_responses_for_cli_answer() {
        assert_eq!(parse_answer_responses("once"), None);
        assert_eq!(parse_answer_responses("{}"), None);
        let parsed = parse_answer_responses(r#"{"q-1":"Blue","q-2":"A, B"}"#).unwrap();
        assert_eq!(parsed.get("q-1").map(String::as_str), Some("Blue"));
        assert_eq!(parsed.get("q-2").map(String::as_str), Some("A, B"));
    }

    #[test]
    fn builds_set_model_requests_with_and_without_instance() {
        assert_eq!(
            build_set_model_request("t-1", None, "stub/stub-2"),
            ClientRequest::SetModel {
                thread: "t-1".into(),
                model: "stub/stub-2".into(),
                instance: None,
            }
        );
        assert_eq!(
            build_set_model_request("t-1", Some("claude-code"), "sonnet"),
            ClientRequest::SetModel {
                thread: "t-1".into(),
                model: "sonnet".into(),
                instance: Some("claude-code".into()),
            }
        );
    }

    #[test]
    fn formats_model_set_confirmation_with_harness_and_mode_tightening() {
        assert_eq!(
            format_model_set("t-1", "stub/stub-2", None, None, None, None),
            "Model for t-1 set to stub/stub-2."
        );
        assert_eq!(
            format_model_set(
                "t-1",
                "openai/gpt-5",
                Some("opencode"),
                Some("OpenCode"),
                None,
                Some("opencode"),
            ),
            "Model for t-1 set to openai/gpt-5 on OpenCode."
        );
        assert_eq!(
            format_model_set(
                "t-1",
                "openai/gpt-5",
                Some("opencode"),
                Some("OpenCode"),
                Some("ask-first"),
                Some("opencode"),
            ),
            "Model for t-1 set to openai/gpt-5 on OpenCode (Mode: Ask first)."
        );
        assert_eq!(
            format_model_set("t-1", "sonnet", Some("claude-work"), None, Some("plan"), None),
            "Model for t-1 set to sonnet on claude-work (Mode: Plan)."
        );
    }

    #[test]
    fn set_model_sends_instance_and_maps_move_refusals_cleanly() {
        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"model-set","thread":"t-1","model":"sonnet","instance":"claude-code","harness_name":"Claude Code","mode":"ask-first"}"#
                    .to_string(),
            ],
        );
        assert_eq!(
            set_model(&mut lever, "t-1", Some("claude-code"), "sonnet").unwrap(),
            Ended::Done
        );
        drop(lever);
        assert_eq!(
            handle.join().unwrap(),
            vec![ClientRequest::SetModel {
                thread: "t-1".into(),
                model: "sonnet".into(),
                instance: Some("claude-code".into()),
            }]
        );

        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"error","code":"working","message":"This thread is already working on a turn."}"#
                    .to_string(),
            ],
        );
        assert_eq!(
            set_model(&mut lever, "t-1", Some("claude-code"), "sonnet").unwrap(),
            Ended::Refused
        );
        drop(lever);
        handle.join().unwrap();

        for reply in [
            r#"{"reply":"error","code":"needs-history","message":"Turn OpenCode back on to load this thread's history before moving it."}"#,
            r#"{"reply":"error","code":"instance-off","message":"Claude Code is off."}"#,
            r#"{"reply":"error","code":"instance-removed","message":"Work was removed."}"#,
        ] {
            let (mut lever, handle, _quiet) = crate::connection::mock_lever(1, vec![reply.to_string()]);
            assert_eq!(
                set_model(&mut lever, "t-1", Some("claude-code"), "sonnet").unwrap(),
                Ended::Failed
            );
            drop(lever);
            handle.join().unwrap();
        }
    }

    #[test]
    fn generate_image_queries_status_first_and_pins_disclosed_provider_and_model() {
        let ready_status = r#"{
            "reply":"capability-status",
            "image_generation":{
                "state":"ready",
                "configured":{"mode":"auto"},
                "resolved":{"kind":"provider","provider":"local-images","provider_name":"Local Images","model":"gpt-image-1"},
                "providers":[{
                    "id":"local-images",
                    "kind":"openai-images",
                    "name":"Local Images",
                    "base_url":"http://127.0.0.1:8080",
                    "default_model":"gpt-image-1",
                    "enabled":true,
                    "key_status":"not-required"
                }]
            }
        }"#;
        let generated = r#"{
            "reply":"generated-image",
            "path":"/tmp/out.png",
            "mime_type":"image/png",
            "width":64,
            "height":64,
            "sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "bytes":123,
            "provider":"local-images",
            "model":"dall-e-3"
        }"#;
        let (mut lever, handle, _quiet) =
            crate::connection::mock_lever_turns(vec![ready_status.to_string(), generated.to_string()]);
        let args = GenerateImageArgs {
            prompt: "A red circle".into(),
            reference_images: Vec::new(),
            aspect_ratio: Some("1:1".into()),
            size: None,
            output_path: Some("/tmp/out.png".into()),
            provider: None,
            harness: None,
            model: Some("dall-e-3".into()),
            json: true,
        };
        assert_eq!(generate_image(&mut lever, &args).unwrap(), Ended::Done);
        drop(lever);
        let sent = handle.join().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], ClientRequest::CapabilityStatus);
        let ClientRequest::GenerateImage(req) = &sent[1] else {
            panic!("expected GenerateImage");
        };
        let payload = serde_json::to_value(req).unwrap();
        assert_eq!(payload["expected_provider"]["base_url"], "http://127.0.0.1:8080");
        assert_eq!(req.backend, Some(CapabilityBackend::Provider));
        assert_eq!(req.provider.as_deref(), Some("local-images"));
        assert_eq!(req.model.as_deref(), Some("dall-e-3"));

        let off_status = r#"{
            "reply":"capability-status",
            "image_generation":{
                "state":"off",
                "configured":{"mode":"off"},
                "reason":"Image generation is off."
            }
        }"#;
        let (mut lever, handle, _quiet) = crate::connection::mock_lever(1, vec![off_status.to_string()]);
        assert_eq!(generate_image(&mut lever, &args).unwrap(), Ended::Failed);
        drop(lever);
        let sent = handle.join().unwrap();
        assert_eq!(sent, vec![ClientRequest::CapabilityStatus]);
    }

    const SHARED_ID_STATUS: &str = r#"{
        "reply":"capability-status",
        "image_generation":{
            "state":"ready",
            "configured":{"mode":"harness","instance":"shared"},
            "resolved":{"kind":"harness","instance":"shared","name":"Antigravity","model":"gemini-4-neon","capability_label":"image-generator"},
            "harnesses":[{
                "instance":"shared",
                "name":"Antigravity",
                "model":"gemini-4-neon",
                "capability_label":"image-generator",
                "ready":true
            }],
            "providers":[{
                "id":"shared",
                "kind":"openai-images",
                "name":"Shared Provider",
                "base_url":"http://127.0.0.1:8080",
                "default_model":"gpt-image-1",
                "enabled":true,
                "key_status":"not-required"
            }]
        }
    }"#;

    #[test]
    fn generate_image_only_offers_the_verified_model_for_a_default_or_named_harness() {
        let Reply::CapabilityStatus(status) = serde_json::from_str(SHARED_ID_STATUS).unwrap() else {
            panic!("expected capability status");
        };
        for harness in [None, Some("shared")] {
            let selected = |model| select_disclosed_target(&status, None, harness, Some(model));
            assert!(matches!(selected("other-model"), Err(message) if message.contains("gemini-4-neon")));
            let target = selected("gemini-4-neon").unwrap();
            assert_eq!(target.display_model, "image-generator (gemini-4-neon)");
            assert_eq!(target.request_model.as_deref(), Some("gemini-4-neon"));
        }
    }

    #[test]
    fn generate_image_discloses_and_pins_harness_and_disambiguates_shared_ids() {
        let generated = r#"{
            "reply":"generated-image",
            "path":"/tmp/out.png",
            "mime_type":"image/png",
            "width":32,
            "height":32,
            "sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "bytes":64,
            "provider":"shared",
            "model":"gemini-4-neon"
        }"#;

        let (mut lever, handle, _quiet) =
            crate::connection::mock_lever_turns(vec![SHARED_ID_STATUS.to_string(), generated.to_string()]);
        let resolved_harness = GenerateImageArgs {
            prompt: "A bridge".into(),
            reference_images: Vec::new(),
            aspect_ratio: None,
            size: None,
            output_path: Some("/tmp/out.png".into()),
            provider: None,
            harness: None,
            model: None,
            json: true,
        };
        assert_eq!(generate_image(&mut lever, &resolved_harness).unwrap(), Ended::Done);
        drop(lever);
        let sent = handle.join().unwrap();
        let ClientRequest::GenerateImage(req) = &sent[1] else {
            panic!("expected GenerateImage");
        };
        assert_eq!(req.backend, Some(CapabilityBackend::Harness));
        assert_eq!(req.provider.as_deref(), Some("shared"));
        assert_eq!(req.model.as_deref(), Some("gemini-4-neon"));

        let (mut lever, handle, _quiet) =
            crate::connection::mock_lever_turns(vec![SHARED_ID_STATUS.to_string(), generated.to_string()]);
        let explicit_provider = GenerateImageArgs {
            provider: Some("shared".into()),
            ..resolved_harness
        };
        assert_eq!(generate_image(&mut lever, &explicit_provider).unwrap(), Ended::Done);
        drop(lever);
        let sent = handle.join().unwrap();
        let ClientRequest::GenerateImage(req) = &sent[1] else {
            panic!("expected GenerateImage");
        };
        assert_eq!(req.backend, Some(CapabilityBackend::Provider));
        assert_eq!(req.provider.as_deref(), Some("shared"));
        assert_eq!(req.model.as_deref(), Some("gpt-image-1"));
    }
}
