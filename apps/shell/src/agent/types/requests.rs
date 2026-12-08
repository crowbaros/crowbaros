// SPDX-License-Identifier: MIT
use serde::{Deserialize, Serialize};

use super::turn::TurnState;
use super::{RequestAnswer, RequestQuestion, ShareAudit, answer_label};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RequestState {
    Waiting,
    Answered,
    Withdrawn,
}

/// A harness's request to the person before an act: the exact command, or
/// the file and the change, and the answers it offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Request {
    #[serde(rename = "request")]
    pub(crate) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) act: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) subagent: Option<String>,
    pub(crate) kind: String,
    pub(crate) title: String,
    pub(crate) detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    pub(crate) answers: Vec<RequestAnswer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) questions: Vec<RequestQuestion>,
    pub(crate) state: RequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<String>,
    /// The answer the person picked in the drawer, sent and not yet taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sending: Option<String>,
}

impl Request {
    /// The name of the answer given, from the answers the request offered.
    pub(crate) fn answer_name(&self, answer: &str) -> String {
        if let Some(found) = self.answers.iter().find(|a| a.answer == answer) {
            return found.label();
        }
        if self.kind == "question" && answer != "reply" {
            return answer.to_string();
        }
        answer_label(answer).to_string()
    }
}

/// How the drawer shows a request in its turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RequestView {
    /// It waits for the person, with one control per answer.
    Waiting,
    /// The person picked this answer; Lever has yet to take it.
    Sending(String),
    /// Answered, with the answer's name.
    Answered(String),
    /// Withdrawn, or no longer waiting because its turn was interrupted.
    Withdrawn,
}

/// A request waits as long as Lever says it does, after its turn ended too:
/// a harness may ask after a turn, and the request waits on it all the same.
/// Only one in a turn the drawer saw interrupted, as when Lever went away,
/// is shown as withdrawn, with no answer controls: Lever withdraws what a
/// harness asked when it ends.
pub(crate) fn request_view(turn_state: &TurnState, request: &Request) -> RequestView {
    match request.state {
        RequestState::Answered => RequestView::Answered(
            request
                .answer
                .as_deref()
                .map(|a| request.answer_name(a))
                .unwrap_or_else(|| "Answered".into()),
        ),
        RequestState::Withdrawn => RequestView::Withdrawn,
        RequestState::Waiting if matches!(turn_state, TurnState::Interrupted) => RequestView::Withdrawn,
        RequestState::Waiting => match &request.sending {
            Some(answer) => RequestView::Sending(request.answer_name(answer)),
            None => RequestView::Waiting,
        },
    }
}

/// An inline Share request raised when the Agent asks for an unshared resource
/// (clipboard, primary selection, window, or display) via MCP.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShareRequest {
    #[serde(rename = "request")]
    pub(crate) id: String,
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<String>,
    pub(crate) state: RequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sending: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

impl ShareRequest {
    pub(crate) fn is_use(&self) -> bool {
        matches!(self.kind.as_str(), "use_window" | "use_display")
    }

    pub(crate) fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "selection" => "Primary selection",
            "window" | "use_window" => "Window",
            "display" | "use_display" => "Display",
            _ => "Clipboard",
        }
    }

    #[cfg(test)]
    pub(crate) fn prompt_copy(&self) -> String {
        self.prompt_copy_with_label(None)
    }

    /// Renders the inline Share card prompt, preferring a shell-resolved
    /// `trusted_label` from Fulcrum's control snapshot over Lever's `label`.
    pub(crate) fn prompt_copy_with_label(&self, trusted_label: Option<&str>) -> String {
        let effective_label = trusted_label
            .or(self.label.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match self.kind.as_str() {
            "selection" => "The Agent wants to read your primary selection.".to_string(),
            "window" => {
                if let Some(label) = effective_label {
                    format!("The Agent wants to capture {label}.")
                } else if let Some(target) = self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    format!("The Agent wants to capture window {target}.")
                } else {
                    "The Agent wants to capture this window.".to_string()
                }
            }
            "display" => {
                if let Some(name) =
                    effective_label.or_else(|| self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                {
                    format!("The Agent wants to capture display {name}.")
                } else {
                    "The Agent wants to capture this display.".to_string()
                }
            }
            "use_window" => {
                if let Some(label) = effective_label {
                    format!("The Agent wants to use {label}.")
                } else if let Some(target) = self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    format!("The Agent wants to use window {target}.")
                } else {
                    "The Agent wants to use this window.".to_string()
                }
            }
            "use_display" => {
                if let Some(name) =
                    effective_label.or_else(|| self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                {
                    format!("The Agent wants to use display {name}.")
                } else {
                    "The Agent wants to use this display.".to_string()
                }
            }
            _ => "The Agent wants to read your clipboard.".to_string(),
        }
    }

    pub(crate) fn answer_label(answer: &str) -> &'static str {
        match answer {
            "once" => "Shared once",
            "allowance" => "Allowed for this thread",
            "no" => "Not shared",
            _ => "Answered",
        }
    }

    pub(crate) fn answer_label_for(&self, answer: &str) -> &'static str {
        if self.is_use() {
            match answer {
                "once" => "Use for this turn",
                "allowance" => "Allowed to use",
                "no" => "Not shared",
                _ => "Answered",
            }
        } else {
            Self::answer_label(answer)
        }
    }
}

/// Short human-friendly name from a Wayland `app_id` (e.g.
/// `com.crowbaros.Editor` -> `Editor`, `com.crowbaros.StudioSettings` -> `Studio Settings`).
pub(crate) fn human_app_name(app_id: &str) -> String {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some((_, last)) = trimmed.rsplit_once('.')
        && !last.is_empty()
    {
        return split_camel_case(last);
    }
    trimmed.to_string()
}

fn split_camel_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0
            && c.is_uppercase()
            && (chars[i - 1].is_lowercase() || chars.get(i + 1).is_some_and(|n| n.is_lowercase()))
        {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Short display name for a shared window (`Editor`, window title, or ID fallback).
pub(crate) fn window_short_label(app_id: Option<&str>, title: Option<&str>, target: Option<&str>) -> Option<String> {
    if let Some(app) = app_id.map(human_app_name).filter(|s| !s.is_empty()) {
        return Some(app);
    }
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(t.to_string());
    }
    target.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

pub(crate) fn share_request_view(turn_state: &TurnState, request: &ShareRequest) -> RequestView {
    match request.state {
        RequestState::Answered => RequestView::Answered(
            request
                .answer
                .as_deref()
                .map(|a| request.answer_label_for(a))
                .unwrap_or("Answered")
                .to_string(),
        ),
        RequestState::Withdrawn => RequestView::Withdrawn,
        RequestState::Waiting if matches!(turn_state, TurnState::Interrupted) => RequestView::Withdrawn,
        RequestState::Waiting => match &request.sending {
            Some(answer) => RequestView::Sending(request.answer_label_for(answer).to_string()),
            None => RequestView::Waiting,
        },
    }
}

/// Concise work-header label for turn-attached shares
/// (e.g. `Shared: Clipboard`, `Shared: Window (Editor)`, `Shared: Display (Virtual-1)`,
/// `Shared: Use window (Editor)`).
pub(crate) fn format_shares_summary(shares: &[ShareAudit]) -> Option<String> {
    if shares.is_empty() {
        return None;
    }
    let mut labels: Vec<String> = Vec::new();
    for audit in shares {
        let label = match audit.kind.as_str() {
            "selection" => "Selection".to_string(),
            "window" => {
                match window_short_label(audit.app_id.as_deref(), audit.title.as_deref(), audit.target.as_deref()) {
                    Some(name) => format!("Window ({name})"),
                    None => "Window".to_string(),
                }
            }
            "display" => {
                match audit
                    .target
                    .as_deref()
                    .or(audit.title.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(name) => format!("Display ({name})"),
                    None => "Display".to_string(),
                }
            }
            "use_window" => {
                match window_short_label(audit.app_id.as_deref(), audit.title.as_deref(), audit.target.as_deref()) {
                    Some(name) => format!("Use window ({name})"),
                    None => "Use window".to_string(),
                }
            }
            "use_display" => {
                match audit
                    .target
                    .as_deref()
                    .or(audit.title.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(name) => format!("Use display ({name})"),
                    None => "Use display".to_string(),
                }
            }
            _ => "Clipboard".to_string(),
        };
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    Some(format!("Shared: {}", labels.join(", ")))
}

/// Human-readable audit line for one share take (never contains raw clipboard text or image bytes).
pub(crate) fn format_share_audit_line(audit: &ShareAudit) -> String {
    let prefix = match audit.kind.as_str() {
        "selection" => "Primary selection".to_string(),
        "window" | "use_window" => {
            let lead = if audit.kind == "use_window" {
                "Use window"
            } else {
                "Window"
            };
            let app = audit.app_id.as_deref().map(human_app_name).filter(|s| !s.is_empty());
            let title = audit.title.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let desc = match (app, title) {
                (Some(a), Some(t)) if t != a => Some(format!("{a} — {t}")),
                (Some(a), _) => Some(a),
                (None, Some(t)) => Some(t.to_string()),
                (None, None) => audit
                    .target
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            };
            match desc {
                Some(d) => format!("{lead} · {d}"),
                None => lead.to_string(),
            }
        }
        "display" | "use_display" => {
            let lead = if audit.kind == "use_display" {
                "Use display"
            } else {
                "Display"
            };
            match audit
                .target
                .as_deref()
                .or(audit.title.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(name) => format!("{lead} · {name}"),
                None => lead.to_string(),
            }
        }
        _ => "Clipboard".to_string(),
    };
    if matches!(audit.kind.as_str(), "use_window" | "use_display") && audit.bytes == 0 {
        return prefix;
    }
    if audit.mime == "unchanged" {
        return format!("{prefix} · unchanged");
    }
    if audit.mime == "empty" || audit.bytes == 0 {
        return format!("{prefix} · empty");
    }
    let size = if audit.bytes >= 1024 * 1024 {
        format!("{:.1} MiB", audit.bytes as f64 / (1024.0 * 1024.0))
    } else if audit.bytes >= 1024 {
        format!("{:.1} KiB", audit.bytes as f64 / 1024.0)
    } else {
        format!("{} B", audit.bytes)
    };
    let mut line = prefix;
    if let (Some(w), Some(h)) = (audit.width, audit.height) {
        line.push_str(&format!(" · {w}×{h}"));
    }
    line.push_str(&format!(" · {} · {size}", audit.mime));
    if audit.truncated {
        line.push_str(" · truncated");
    }
    line
}

/// One line of a request's detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DetailLine {
    Plain,
    Removed,
    Added,
}

/// Splits a request's detail into lines for the drawer.
pub(crate) fn request_detail_lines(kind: &str, detail: &str) -> Vec<(DetailLine, String)> {
    const MAX_LINES: usize = 402;
    let diff = matches!(kind, "edit" | "delete" | "move");
    let lines: Vec<&str> = detail.trim_end_matches('\n').lines().collect();
    let mut out: Vec<(DetailLine, String)> = lines
        .iter()
        .take(MAX_LINES)
        .map(|line| {
            let tone = if !diff {
                DetailLine::Plain
            } else if line.starts_with('-') {
                DetailLine::Removed
            } else if line.starts_with('+') {
                DetailLine::Added
            } else {
                DetailLine::Plain
            };
            (tone, line.to_string())
        })
        .collect();
    if lines.len() > MAX_LINES {
        out.push((DetailLine::Plain, format!("… {} more lines", lines.len() - MAX_LINES)));
    }
    out
}

/// What a request for one of the OS actions shows the person: what the act
/// will do, and each field of its input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActionRequest {
    /// What the act will do: `Start Chromium`, or the action's summary.
    pub(crate) heading: String,
    /// The entry ID of the app an `apps start` asks to start.
    pub(crate) app: Option<String>,
    pub(crate) fields: Vec<ActionField>,
    /// The request's detail is not an input Lever wrote, and the action has
    /// no secret field, so the detail is drawn as it came.
    pub(crate) shows_detail: bool,
}

/// One field of an action's input, named, with its value a line at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActionField {
    pub(crate) label: String,
    pub(crate) lines: Vec<String>,
}

/// The card for a request whose title names one of the OS actions, as
/// `crowbar_apps_start` or `mcp__crowbar__apps_start`, after a subagent's
/// name or not, with its input in `detail` as Lever sends it. `app_name`
/// names an app by its entry's ID.
pub(crate) fn action_request(
    title: &str,
    detail: &str,
    app_name: impl Fn(&str) -> Option<String>,
) -> Option<ActionRequest> {
    use crowbar_actions::describe::{ActionId, descriptor_for};
    let lower = title.split_whitespace().last()?.to_ascii_lowercase();
    let tool = lower
        .strip_prefix("mcp__crowbar__")
        .or_else(|| lower.strip_prefix("crowbar_"))?;
    let id = ActionId::ALL
        .iter()
        .copied()
        .find(|id| format!("{}_{}", id.thing(), id.act()).replace('-', "_") == tool)?;
    Some(action_request_for(&descriptor_for(id), detail, app_name))
}

/// The card for a request for the action `action` describes.
pub(crate) fn action_request_for(
    action: &crowbar_actions::describe::ActionDescriptor,
    detail: &str,
    app_name: impl Fn(&str) -> Option<String>,
) -> ActionRequest {
    let secrets = action.secret_inputs();
    let Ok(serde_json::Value::Object(mut input)) = serde_json::from_str::<serde_json::Value>(detail) else {
        return ActionRequest {
            heading: action.summary.clone(),
            app: None,
            fields: Vec::new(),
            shows_detail: secrets.is_empty() && !detail.trim().is_empty(),
        };
    };
    input.retain(|name, _| !secrets.contains(&name.as_str()));
    let mut heading = action.summary.clone();
    let mut app = None;
    if crowbar_actions::describe::ActionId::from_parts(&action.thing, &action.act)
        == Some(crowbar_actions::describe::ActionId::AppsStart)
        && let Some(serde_json::Value::String(id)) = input.remove("id")
    {
        let name = app_name(&id).unwrap_or_else(|| id.trim_end_matches(".desktop").to_string());
        heading = format!("Start {name}");
        app = Some(id);
    }
    let mut names: Vec<String> = action
        .input_schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|props| props.keys())
        .filter(|name| input.contains_key(name.as_str()))
        .cloned()
        .collect();
    names.extend(
        input
            .keys()
            .filter(|name| !names.contains(name))
            .cloned()
            .collect::<Vec<_>>(),
    );
    let fields = names
        .into_iter()
        .filter_map(|name| {
            let lines = field_lines(&input[&name]);
            (!lines.is_empty()).then(|| ActionField {
                label: field_label(&name),
                lines,
            })
        })
        .collect();
    ActionRequest {
        heading,
        app,
        fields,
        shows_detail: false,
    }
}

fn field_label(name: &str) -> String {
    let words = name.replace(['_', '-'], " ");
    let mut chars = words.trim().chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn field_lines(value: &serde_json::Value) -> Vec<String> {
    use serde_json::Value;
    match value {
        Value::Null => Vec::new(),
        Value::Bool(true) => vec!["Yes".into()],
        Value::Bool(false) => vec!["No".into()],
        Value::Number(n) => vec![n.to_string()],
        Value::String(s) => s.lines().map(str::to_string).filter(|_| !s.trim().is_empty()).collect(),
        Value::Array(items) => items.iter().flat_map(field_lines).collect(),
        Value::Object(_) => vec![value.to_string()],
    }
}
