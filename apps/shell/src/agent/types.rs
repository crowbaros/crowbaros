// SPDX-License-Identifier: MIT
//! Domain types, wire message representations, and pure formatting helpers
//! for Lever's surface socket (ADR 0036).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::compositor;
pub use crowbar_ipc::protocol::{
    CommandInfo, DesktopContext, DirEntry, DirListing, EffortInfo, InstancesSnapshot, LastPick, ModeInfo, ModelInfo,
    NewThreadStart, Offer, RequestAnswer, RequestQuestion, RequestQuestionOption, SendShare, ShareAudit,
    SubagentMessage, ThreadSummary, WaitWire, answer_label, mode_name,
};
#[cfg(test)]
pub use crowbar_ipc::protocol::{DesktopDisplay, DesktopWindow};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActState {
    Pending,
    Working,
    Done,
    Failed,
}

impl ActState {
    pub fn label(self) -> &'static str {
        match self {
            ActState::Pending => "Waiting",
            ActState::Working => "Working…",
            ActState::Done => "Done",
            ActState::Failed => "Failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Act {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub state: ActState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// How many bytes of the turn's answer had come when the act began:
    /// where in the answer it falls. A subagent's act falls so in what the
    /// subagent has answered, over all its messages that are no prompt. An
    /// act from a record kept before Lever marked it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<usize>,
}

impl Act {
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "read" => "Read",
            "edit" => "Edit",
            "delete" => "Delete",
            "move" => "Move",
            "search" => "Search",
            "command" => "Command",
            "think" => "Think",
            "fetch" => "Fetch",
            "mode" => "Mode",
            "input" => "Use",
            _ => "Act",
        }
    }

    /// Whether this act is an on-demand `desktop_context` MCP tool call.
    pub fn is_desktop_context(&self) -> bool {
        self.matches_crowbar_tool("desktop_context")
    }

    /// Whether this act is a `read_clipboard` MCP tool call.
    pub fn is_read_clipboard(&self) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        self.matches_crowbar_tool("read_clipboard") || lower == "read clipboard" || lower == "reading clipboard"
    }

    /// Whether this act is a `read_selection` MCP tool call.
    pub fn is_read_selection(&self) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        self.matches_crowbar_tool("read_selection")
            || lower == "read selection"
            || lower == "reading selection"
            || lower == "read primary selection"
            || lower == "reading primary selection"
    }

    /// Whether this act is a `capture_window`, `capture`, or `zoom` MCP tool call.
    pub fn is_capture_window(&self) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        self.matches_crowbar_tool("capture_window")
            || self.matches_crowbar_tool("capture")
            || self.matches_crowbar_tool("zoom")
            || lower == "capture window"
            || lower == "capturing window"
            || lower.starts_with("captured window")
    }

    /// Whether this act is a `capture_display` MCP tool call.
    pub fn is_capture_display(&self) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        self.matches_crowbar_tool("capture_display")
            || lower == "capture display"
            || lower == "capturing display"
            || lower.starts_with("captured display")
    }

    /// Whether this act is a visual capture (`capture_window` or `capture_display`).
    pub fn is_capture(&self) -> bool {
        self.is_capture_window() || self.is_capture_display()
    }

    /// Whether this act is a clipboard, selection, or visual share pull.
    pub fn is_share_read(&self) -> bool {
        self.is_read_clipboard() || self.is_read_selection() || self.is_capture()
    }

    fn matches_crowbar_tool(&self, tool: &str) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        let crowbar_qualified = lower == format!("mcp__crowbar__{tool}")
            || lower
                .strip_prefix("crowbar")
                .and_then(|rest| rest.strip_suffix(tool))
                .is_some_and(|sep| {
                    !sep.is_empty() && sep.chars().all(|c| matches!(c, '_' | ':' | '/' | '.' | '-' | ' '))
                });
        match self.kind.as_str() {
            "other" => lower == tool || crowbar_qualified,
            "read" => crowbar_qualified,
            _ => crowbar_qualified,
        }
    }

    /// Kind column label shown in the turn's work list.
    pub fn display_kind_label(&self) -> &'static str {
        if self.is_desktop_context() {
            "Desktop"
        } else if self.is_read_clipboard() {
            "Clipboard"
        } else if self.is_read_selection() {
            "Selection"
        } else if self.is_capture_window() {
            "Window"
        } else if self.is_capture_display() {
            "Display"
        } else {
            self.kind_label()
        }
    }

    /// Readable act title shown in the turn's work list.
    pub fn display_title(&self) -> String {
        if self.is_desktop_context() {
            match self.state {
                ActState::Pending | ActState::Working => "Checking desktop context".to_string(),
                ActState::Done => "Checked desktop context".to_string(),
                ActState::Failed => "Check desktop context".to_string(),
            }
        } else if self.is_read_clipboard() {
            match self.state {
                ActState::Pending | ActState::Working => "Reading clipboard".to_string(),
                ActState::Done => "Read clipboard".to_string(),
                ActState::Failed => "Read clipboard".to_string(),
            }
        } else if self.is_read_selection() {
            match self.state {
                ActState::Pending | ActState::Working => "Reading primary selection".to_string(),
                ActState::Done => "Read primary selection".to_string(),
                ActState::Failed => "Read primary selection".to_string(),
            }
        } else if self.is_capture_window() {
            let label = self
                .detail
                .as_deref()
                .and_then(|raw| serde_json::from_str::<ShareAudit>(raw).ok())
                .and_then(|audit| {
                    window_short_label(audit.app_id.as_deref(), audit.title.as_deref(), audit.target.as_deref())
                });
            match (self.state, label) {
                (ActState::Pending | ActState::Working, Some(name)) => format!("Capturing {name}"),
                (ActState::Pending | ActState::Working, None) => "Capturing window".to_string(),
                (ActState::Done, Some(name)) => format!("Captured {name}"),
                (ActState::Done, None) => "Captured window".to_string(),
                (ActState::Failed, Some(name)) => format!("Capture {name}"),
                (ActState::Failed, None) => "Capture window".to_string(),
            }
        } else if self.is_capture_display() {
            let label = self
                .detail
                .as_deref()
                .and_then(|raw| serde_json::from_str::<ShareAudit>(raw).ok())
                .and_then(|audit| {
                    audit
                        .target
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| audit.title.filter(|s| !s.trim().is_empty()))
                });
            match (self.state, label) {
                (ActState::Pending | ActState::Working, Some(name)) => format!("Capturing {name}"),
                (ActState::Pending | ActState::Working, None) => "Capturing display".to_string(),
                (ActState::Done, Some(name)) => format!("Captured {name}"),
                (ActState::Done, None) => "Captured display".to_string(),
                (ActState::Failed, Some(name)) => format!("Capture {name}"),
                (ActState::Failed, None) => "Capture display".to_string(),
            }
        } else {
            self.title.clone()
        }
    }

    /// Human-readable expandable detail for this act. Formats JSON payloads
    /// returned by `desktop_context` or `ShareAudit` into concise summary lines.
    /// Never renders raw clipboard/selection contents.
    pub fn formatted_detail(&self) -> Option<String> {
        let raw = self.detail.as_deref().map(str::trim).filter(|d| !d.is_empty())?;
        if self.is_desktop_context()
            && let Ok(ctx) = serde_json::from_str::<DesktopContext>(raw)
        {
            return Some(format_context_summary(&ctx).join("\n"));
        }
        if self.is_share_read() {
            return serde_json::from_str::<ShareAudit>(raw)
                .ok()
                .map(|audit| format_share_audit_line(&audit));
        }
        Some(raw.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", rename_all = "lowercase")]
pub enum SubagentState {
    Working,
    Done,
    Stopped,
    Interrupted,
    Failed(String),
}

impl SubagentState {
    pub fn is_working(&self) -> bool {
        matches!(self, SubagentState::Working)
    }

    pub fn label(&self) -> &'static str {
        match self {
            SubagentState::Working => "Working…",
            SubagentState::Done => "Done",
            SubagentState::Stopped => "Stopped",
            SubagentState::Interrupted => "Interrupted",
            SubagentState::Failed(_) => "Failed",
        }
    }

    pub fn as_turn_state(&self) -> TurnState {
        match self {
            SubagentState::Working => TurnState::Working,
            SubagentState::Done => TurnState::Done,
            SubagentState::Stopped => TurnState::Stopped,
            SubagentState::Interrupted => TurnState::Interrupted,
            SubagentState::Failed(msg) => TurnState::Failed(msg.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subagent {
    #[serde(rename = "subagent")]
    pub id: String,
    pub title: String,
    pub state: SubagentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    #[serde(default)]
    pub messages: Vec<SubagentMessage>,
    #[serde(default)]
    pub acts: Vec<Act>,
}

impl Subagent {
    /// What the subagent has answered: its messages that are no prompt, in
    /// the order they came.
    fn answered(&self) -> impl Iterator<Item = &str> {
        self.messages
            .iter()
            .filter(|message| message.role != "prompt")
            .map(|message| message.text.as_str())
    }

    /// How many bytes the subagent has answered: where its next act falls.
    pub fn answered_len(&self) -> usize {
        self.answered().map(str::len).sum()
    }

    /// The subagent's work and its answer, as a turn's are told apart
    /// ([`Turn::parts`]): what it said before an act is work, with the act,
    /// and what it said after its last act is its answer. An act's place
    /// counts over all the subagent answered, and each message shows apart.
    pub fn parts(&self) -> TurnParts<'_> {
        let said: Vec<&str> = self.answered().collect();
        let whole: usize = said.iter().map(|text| text.len()).sum();
        // What was said between two places, a piece for each message.
        let between = |from: usize, to: usize| {
            let mut start = 0;
            let mut pieces = Vec::new();
            for text in &said {
                let end = start + text.len();
                let (a, b) = (from.max(start), to.min(end));
                if a < b {
                    pieces.extend(text.get(a - start..b - start).and_then(words));
                }
                start = end;
            }
            pieces
        };
        if self.acts.iter().all(|act| act.at.is_none()) {
            return TurnParts {
                work: self.acts.iter().map(WorkPart::Act).collect(),
                answer: between(0, whole).into_iter().map(AnswerPart::Text).collect(),
            };
        }
        // A place the answer does not have, or one inside a letter, falls
        // where the act before it did.
        let place = |from: usize, at: usize| {
            let at = at.min(whole);
            let mut start = 0;
            for text in &said {
                let end = start + text.len();
                if (start..=end).contains(&at) {
                    return if at >= from && text.is_char_boundary(at - start) {
                        at
                    } else {
                        from
                    };
                }
                start = end;
            }
            from
        };
        let mut work = Vec::new();
        let mut from = 0;
        for act in &self.acts {
            let at = act.at.map_or(from, |at| place(from, at));
            work.extend(between(from, at).into_iter().map(WorkPart::Said));
            work.push(WorkPart::Act(act));
            from = at;
        }
        let mut answer: Vec<AnswerPart<'_>> = between(from, whole).into_iter().map(AnswerPart::Text).collect();
        if answer.is_empty()
            && !self.state.is_working()
            && let Some(last) = work.iter().rposition(|part| matches!(part, WorkPart::Said(_)))
            && let WorkPart::Said(text) = work.remove(last)
        {
            answer.push(AnswerPart::Text(text));
        }
        TurnParts { work, answer }
    }
}

/// Where a harness's request stands, as Lever says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestState {
    Waiting,
    Answered,
    Withdrawn,
}

/// A harness's request to the person before an act: the exact command, or
/// the file and the change, and the answers it offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    #[serde(rename = "request")]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub answers: Vec<RequestAnswer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<RequestQuestion>,
    pub state: RequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// The answer the person picked in the drawer, sent and not yet taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sending: Option<String>,
}

impl Request {
    /// The name of the answer given, from the answers the request offered.
    pub fn answer_name(&self, answer: &str) -> String {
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
pub enum RequestView {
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
pub fn request_view(turn_state: &TurnState, request: &Request) -> RequestView {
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
pub struct ShareRequest {
    #[serde(rename = "request")]
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub state: RequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sending: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ShareRequest {
    pub fn is_use(&self) -> bool {
        matches!(self.kind.as_str(), "use_window" | "use_display")
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "selection" => "Primary selection",
            "window" | "use_window" => "Window",
            "display" | "use_display" => "Display",
            _ => "Clipboard",
        }
    }

    #[cfg(test)]
    pub fn prompt_copy(&self) -> String {
        self.prompt_copy_with_label(None)
    }

    /// Renders the inline Share card prompt, preferring a shell-resolved
    /// `trusted_label` from Fulcrum's control snapshot over Lever's `label`.
    pub fn prompt_copy_with_label(&self, trusted_label: Option<&str>) -> String {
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

    pub fn answer_label(answer: &str) -> &'static str {
        match answer {
            "once" => "Shared once",
            "allowance" => "Allowed for this thread",
            "no" => "Not shared",
            _ => "Answered",
        }
    }

    pub fn answer_label_for(&self, answer: &str) -> &'static str {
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
pub fn human_app_name(app_id: &str) -> String {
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
pub fn window_short_label(app_id: Option<&str>, title: Option<&str>, target: Option<&str>) -> Option<String> {
    if let Some(app) = app_id.map(human_app_name).filter(|s| !s.is_empty()) {
        return Some(app);
    }
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(t.to_string());
    }
    target.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

pub fn share_request_view(turn_state: &TurnState, request: &ShareRequest) -> RequestView {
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
pub fn format_shares_summary(shares: &[ShareAudit]) -> Option<String> {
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
pub fn format_share_audit_line(audit: &ShareAudit) -> String {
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
pub enum DetailLine {
    Plain,
    Removed,
    Added,
}

/// Splits a request's detail into lines for the drawer.
pub fn request_detail_lines(kind: &str, detail: &str) -> Vec<(DetailLine, String)> {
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
pub struct ActionRequest {
    /// What the act will do: `Start Chromium`, or the action's summary.
    pub heading: String,
    /// The entry ID of the app an `apps start` asks to start.
    pub app: Option<String>,
    pub fields: Vec<ActionField>,
    /// The request's detail is not an input Lever wrote, and the action has
    /// no secret field, so the detail is drawn as it came.
    pub shows_detail: bool,
}

/// One field of an action's input, named, with its value a line at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionField {
    pub label: String,
    pub lines: Vec<String>,
}

/// The card for a request whose title names one of the OS actions, as
/// `crowbar_apps_start` or `mcp__crowbar__apps_start`, after a subagent's
/// name or not, with its input in `detail` as Lever sends it. `app_name`
/// names an app by its entry's ID.
pub fn action_request(title: &str, detail: &str, app_name: impl Fn(&str) -> Option<String>) -> Option<ActionRequest> {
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
pub fn action_request_for(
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
    // In the order the catalog lists them, then any it does not.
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

/// `reduced_motion` as `Reduced motion`.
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

/// The modes new threads may start in.
pub const DEFAULT_MODES: [&str; 2] = ["ask-first", "full-access"];

/// A provider in the Model picker's rail: its ID, and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub name: String,
}

/// The providers the Models come from, in the order the harness lists them.
/// Models with no provider go under one with no ID, named `Other`.
pub fn providers(models: &[ModelInfo]) -> Vec<Provider> {
    let mut out: Vec<Provider> = Vec::new();
    for model in models {
        let id = model.provider.clone().unwrap_or_default();
        if out.iter().any(|p| p.id == id) {
            continue;
        }
        let name = match (&model.provider_name, id.is_empty()) {
            (Some(name), _) if !name.trim().is_empty() => name.clone(),
            (_, true) => "Other".to_string(),
            (_, false) => id.clone(),
        };
        out.push(Provider { id, name });
    }
    out
}

/// How long a turn worked, as the thread shows it: `8s`, `1m 05s`, `1h 02m`.
pub fn format_elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {:02}m", seconds / 3600, (seconds % 3600) / 60)
    }
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", rename_all = "lowercase")]
pub enum TurnState {
    Working,
    Done,
    Stopped,
    Interrupted,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub turn: u64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<DesktopContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<ShareAudit>,
    #[serde(default)]
    pub acts: Vec<Act>,
    #[serde(default)]
    pub notes: Vec<Note>,
    #[serde(default)]
    pub requests: Vec<Request>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub share_requests: Vec<ShareRequest>,
    #[serde(default)]
    pub subagents: Vec<Subagent>,
    /// The mode the turn began in, when Lever recorded one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub answer: String,
    pub state: TurnState,
    /// When the turn began and ended, in seconds: Lever's for a turn read
    /// from its record, and the shell's clock for one it watched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    /// The harness began this turn itself, with no message from the person,
    /// as OpenCode does when a subagent reports back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_harness: bool,
    /// A wait the thread set started this turn, with a message Lever wrote
    /// (ADR 0052): it is not the person's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_wait: bool,
    /// Messages the person sent while the turn worked, which the harness
    /// took into it, in the order it took them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steered: Vec<Steer>,
    /// Messages that wait behind the turn, and those a Stop dropped, in the
    /// order sent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<Queued>,
}

/// A message that waits behind a turn, to go as its own turn once the turns
/// before it end, or one a Stop dropped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queued {
    /// Lever's ID for it.
    pub id: String,
    pub text: String,
    /// `queued`, `dropped`, or, in an event alone, `sent` or `removed`.
    pub state: String,
}

/// A message the harness took into a turn under way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Steer {
    pub text: String,
    /// How many bytes of the turn's answer had come when the harness took
    /// it: where in the answer it shows.
    pub at: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<DesktopContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<ShareAudit>,
}

/// A piece of a turn's answer as it shows: the answer's own words, or a
/// message the harness took into the turn there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerPart<'a> {
    Text(&'a str),
    Steered(&'a Steer),
}

/// A piece of what a turn did on the way to its answer, in the order it
/// came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkPart<'a> {
    /// What the Agent said before an act.
    Said(&'a str),
    Act(&'a Act),
    /// A message the harness took into the turn before its last act.
    Steered(&'a Steer),
}

/// A turn as it shows: its work, then its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnParts<'a> {
    /// The acts, with what the Agent said between them.
    pub work: Vec<WorkPart<'a>>,
    /// What the Agent said after its last act.
    pub answer: Vec<AnswerPart<'a>>,
}

/// Words as they show apart from what is around them: without the blank
/// lines at their ends, and nothing where they are blank.
fn words(text: &str) -> Option<&str> {
    let text = text.trim_matches(['\n', '\r']);
    (!text.trim().is_empty()).then_some(text)
}

impl Turn {
    /// The turn's work and its answer. What the Agent said before an act is
    /// work, with the act; what it said after its last act is the answer.
    /// While the turn works, the words coming now are so the answer until
    /// an act follows them. A turn that ended on an act has the last words
    /// before it as its answer, so it never ends with none shown.
    ///
    /// A turn none of whose acts has a place, as one from a record kept
    /// before Lever marked them, has its acts as its work and every word as
    /// its answer.
    pub fn parts(&self) -> TurnParts<'_> {
        if self.acts.iter().all(|act| act.at.is_none()) {
            return TurnParts {
                work: self.acts.iter().map(WorkPart::Act).collect(),
                answer: self.answer_parts(),
            };
        }
        let whole = self.answer.as_str();
        let place = |from: usize, at: usize| crowbar_ipc::protocol::steer_offset(whole, from, at);
        let mut work = Vec::new();
        let mut steers = self.steered.iter().peekable();
        let mut from = 0;
        for act in &self.acts {
            // An act with no place falls where the one before it did.
            let at = act.at.map_or(from, |at| place(from, at));
            // A message the harness took before the act shows before it.
            while let Some(steer) = steers.next_if(|steer| place(from, steer.at) < at) {
                let taken = place(from, steer.at);
                work.extend(words(&whole[from..taken]).map(WorkPart::Said));
                work.push(WorkPart::Steered(steer));
                from = taken;
            }
            work.extend(words(&whole[from..at]).map(WorkPart::Said));
            work.push(WorkPart::Act(act));
            from = at;
        }
        let mut answer = Vec::new();
        for steer in steers {
            let taken = place(from, steer.at);
            answer.extend(words(&whole[from..taken]).map(AnswerPart::Text));
            answer.push(AnswerPart::Steered(steer));
            from = taken;
        }
        answer.extend(words(&whole[from..]).map(AnswerPart::Text));
        let said_after = answer.iter().any(|part| matches!(part, AnswerPart::Text(_)));
        if !said_after
            && !matches!(self.state, TurnState::Working)
            && let Some(last) = work.iter().rposition(|part| matches!(part, WorkPart::Said(_)))
            && let WorkPart::Said(text) = work.remove(last)
        {
            answer.insert(0, AnswerPart::Text(text));
        }
        TurnParts { work, answer }
    }

    /// The turn's answer, with each message the harness took into the turn
    /// at the place in the answer it took it. Words of no length are left
    /// out.
    pub fn answer_parts(&self) -> Vec<AnswerPart<'_>> {
        let mut parts = Vec::new();
        let mut from = 0;
        for steer in &self.steered {
            // Past what the record kept of the answer, it shows at its end.
            let at = crowbar_ipc::protocol::steer_offset(&self.answer, from, steer.at);
            if at > from {
                parts.push(AnswerPart::Text(&self.answer[from..at]));
            }
            parts.push(AnswerPart::Steered(steer));
            from = at;
        }
        if from < self.answer.len() {
            parts.push(AnswerPart::Text(&self.answer[from..]));
        }
        parts
    }

    /// How long the turn has worked, or worked: to `now` while it works.
    pub fn elapsed(&self, now: i64) -> Option<i64> {
        let started = self.started?;
        let end = match self.state {
            TurnState::Working => now,
            _ => self.ended?,
        };
        Some((end - started).max(0))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    #[default]
    Idle,
    Working,
    /// One or more threads have the Agent's pointer at work in a window.
    Using,
    /// One or more threads hold a live Share Allowance in Fulcrum.
    Looking,
    /// A request of some thread waits for the person.
    Waiting,
    Done,
}

/// What the mark shows of root beside its state, for as long as it holds
/// (ADR 0054): YOLO mode, which one click on it turns off, or that a thread
/// holds a root allowance, which its thread's header turns off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootSign {
    Yolo,
    Allowance,
}

impl Mark {
    pub fn label(self) -> &'static str {
        match self {
            Mark::Idle => "idle",
            Mark::Working => "working",
            Mark::Using => "using",
            Mark::Looking => "looking",
            Mark::Waiting => "waiting",
            Mark::Done => "done",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusInfo {
    pub lever_version: String,
    pub harness_started: bool,
    pub harnesses: Vec<String>,
    /// Enabled harness instance IDs, matching `harnesses` order when supplied.
    #[serde(default)]
    pub harness_ids: Vec<String>,
    pub free_hosted_models: bool,
    /// Whether the person has chosen a Model source (free hosted Models or a
    /// signed-in/configured provider).
    #[serde(default = "default_true")]
    pub models_chosen: bool,
    /// The mode new threads start in, when Lever says.
    pub default_mode: Option<String>,
    /// Configured starting harness, Model, effort, and mode for new threads.
    #[serde(default)]
    pub new_thread: NewThreadStart,
    /// Person's last picked harness, Model, and effort persisted by Lever.
    #[serde(default)]
    pub last_pick: LastPick,
    /// Error from Lever's harness settings file, if unreadable or invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_error: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumedThread {
    pub thread: String,
    pub title: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub working: bool,
    pub turns: Vec<Turn>,
}

/// Every reply or event Lever sends on its surface socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeverMessage {
    Threads {
        threads: Vec<ThreadSummary>,
        finished: bool,
    },
    Lifecycle {
        thread: String,
        deleted: bool,
        warning: Option<String>,
    },
    Status(StatusInfo),
    List {
        threads: Vec<ThreadSummary>,
    },
    Resumed(ResumedThread),
    Sent {
        thread: String,
        turn: u64,
    },
    SteerTaken {
        thread: String,
        turn: u64,
    },
    Steered {
        thread: String,
        turn: u64,
        steer: Steer,
    },
    QueueTaken {
        thread: String,
        turn: u64,
    },
    Queued {
        thread: String,
        turn: u64,
        queued: Queued,
    },
    Ok,
    Error {
        code: String,
        message: String,
        request: Option<String>,
    },
    Message {
        thread: String,
        turn: u64,
        text: String,
        context: Option<DesktopContext>,
        from_harness: bool,
        from_wait: bool,
    },
    TurnContext {
        thread: String,
        turn: u64,
        context: DesktopContext,
    },
    TurnShares {
        thread: String,
        turn: u64,
        shares: Vec<ShareAudit>,
    },
    Text {
        thread: String,
        turn: u64,
        text: String,
    },
    Act {
        thread: String,
        turn: u64,
        act: Act,
    },
    Note {
        thread: String,
        turn: u64,
        note: Note,
    },
    Request {
        thread: String,
        turn: u64,
        request: Request,
    },
    ShareRequest {
        thread: String,
        turn: u64,
        request: ShareRequest,
    },
    Subagent {
        thread: String,
        turn: u64,
        subagent: Subagent,
    },
    SubagentText {
        thread: String,
        turn: u64,
        subagent: String,
        role: String,
        text: String,
    },
    SubagentAct {
        thread: String,
        turn: u64,
        subagent: String,
        act: Act,
    },
    ThreadUpdated {
        thread: String,
        title: Option<String>,
        cwd: Option<String>,
        mode: Option<String>,
        model: Option<String>,
        effort: Option<Option<String>>,
    },
    ProjectMade {
        thread: String,
        cwd: String,
        created: bool,
    },
    Dirs(DirListing),
    Done {
        thread: String,
        turn: u64,
    },
    Stopped {
        thread: String,
        turn: u64,
    },
    Failed {
        thread: String,
        turn: u64,
        message: String,
    },
    Interrupted {
        thread: String,
        turn: u64,
    },
    Models(Offer),
    FreeModels {
        enabled: bool,
        models_chosen: Option<bool>,
    },
    Efforts {
        instance: Option<String>,
        model: String,
        efforts: Vec<EffortInfo>,
    },
    Commands {
        thread: Option<String>,
        instance: Option<String>,
        commands: Vec<CommandInfo>,
        known: bool,
    },
    ModelSet {
        thread: String,
        model: String,
    },
    EffortSet {
        thread: String,
        effort: Option<String>,
    },
    ModeSet {
        thread: String,
        mode: String,
    },
    DefaultMode {
        mode: String,
    },
    Activity {
        working: Vec<String>,
        waiting: Vec<String>,
    },
    /// Every wait that outlasts its turn, as `waits` lists them.
    Waits(Vec<WaitWire>),
    /// A wait was set, came, was held or lifted, or ended.
    Wait {
        ended: bool,
        wait: WaitWire,
    },
    /// Harness instances snapshot from Lever.
    Instances(InstancesSnapshot),
    /// A thread as Markdown, which the person asked to copy.
    Transcript {
        thread: String,
        markdown: String,
    },
    /// Something the person asked of a thread from its row was refused, or
    /// a title they asked a Model for was not written, and why.
    RowRefused {
        thread: String,
        message: String,
    },
    /// Lever refused to archive or delete a thread, and why. The thread
    /// may be a row's and not the one in front.
    EndRefused {
        thread: String,
        code: String,
        message: String,
    },
}

/// Events sent from the surface-socket client to the shell's UI loop
/// (carried inside `Event::Agent(Box<AgentEvent>)`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum AgentEvent {
    Threads {
        threads: Vec<ThreadSummary>,
        finished: bool,
    },
    Lifecycle {
        thread: String,
        deleted: bool,
        warning: Option<String>,
    },
    Connected {
        status: StatusInfo,
        resumed: Option<ResumedThread>,
        preserved_thread: Option<String>,
        resume_error: Option<String>,
    },
    Disconnected,
    Status(StatusInfo),
    Resumed(ResumedThread),
    Recovered(ResumedThread),
    Sent {
        thread: String,
        turn: u64,
    },
    SteerTaken {
        thread: String,
        turn: u64,
    },
    Steered {
        thread: String,
        turn: u64,
        steer: Steer,
    },
    QueueTaken {
        thread: String,
        turn: u64,
    },
    Queued {
        thread: String,
        turn: u64,
        queued: Queued,
    },
    Message {
        thread: String,
        turn: u64,
        text: String,
        context: Option<DesktopContext>,
        from_harness: bool,
        from_wait: bool,
    },
    TurnContext {
        thread: String,
        turn: u64,
        context: DesktopContext,
    },
    TurnShares {
        thread: String,
        turn: u64,
        shares: Vec<ShareAudit>,
    },
    Text {
        thread: String,
        turn: u64,
        text: String,
    },
    Act {
        thread: String,
        turn: u64,
        act: Act,
    },
    Note {
        thread: String,
        turn: u64,
        note: Note,
    },
    Request {
        thread: String,
        turn: u64,
        request: Request,
    },
    ShareRequest {
        thread: String,
        turn: u64,
        request: ShareRequest,
    },
    Subagent {
        thread: String,
        turn: u64,
        subagent: Subagent,
    },
    SubagentText {
        thread: String,
        turn: u64,
        subagent: String,
        role: String,
        text: String,
    },
    SubagentAct {
        thread: String,
        turn: u64,
        subagent: String,
        act: Act,
    },
    ThreadUpdated {
        thread: String,
        title: Option<String>,
        cwd: Option<String>,
        mode: Option<String>,
        model: Option<String>,
        effort: Option<Option<String>>,
    },
    ProjectMade {
        thread: String,
        cwd: String,
        created: bool,
    },
    Dirs(DirListing),
    Done {
        thread: String,
        turn: u64,
    },
    Stopped {
        thread: String,
        turn: u64,
    },
    Failed {
        thread: String,
        turn: u64,
        message: String,
    },
    Interrupted {
        thread: String,
        turn: u64,
    },
    Offer(Offer),
    FreeModels {
        enabled: bool,
        models_chosen: Option<bool>,
    },
    Efforts {
        instance: Option<String>,
        model: String,
        efforts: Vec<EffortInfo>,
    },
    Commands {
        thread: Option<String>,
        instance: Option<String>,
        commands: Vec<CommandInfo>,
        known: bool,
    },
    ModelSet {
        thread: String,
        model: String,
    },
    EffortSet {
        thread: String,
        effort: Option<String>,
    },
    ModeSet {
        thread: String,
        mode: String,
    },
    DefaultMode(String),
    Activity {
        working: Vec<String>,
        waiting: Vec<String>,
    },
    /// Every wait that outlasts its turn (ADR 0052, ADR 0058).
    Waits(Vec<WaitWire>),
    /// One wait changed, or ended.
    WaitChanged {
        ended: bool,
        wait: WaitWire,
    },
    /// Harness instances or new-thread defaults changed in Lever.
    Instances(InstancesSnapshot),
    /// A thread as Markdown, which the person asked to copy.
    Transcript {
        thread: String,
        markdown: String,
    },
    /// Something the person asked of a thread from its row was refused, or
    /// a title they asked a Model for was not written, and why.
    RowRefused {
        thread: String,
        message: String,
    },
    /// Lever refused to archive or delete a thread, and why. The thread
    /// may be a row's and not the one in front.
    EndRefused {
        thread: String,
        code: String,
        message: String,
    },
    Error {
        code: String,
        message: String,
        request: Option<String>,
    },
}

impl LeverMessage {
    pub(super) fn into_agent_event(self) -> Option<AgentEvent> {
        match self {
            LeverMessage::Threads { threads, finished } => Some(AgentEvent::Threads { threads, finished }),
            LeverMessage::List { threads } => Some(AgentEvent::Threads {
                threads,
                finished: false,
            }),
            LeverMessage::Lifecycle {
                thread,
                deleted,
                warning,
            } => Some(AgentEvent::Lifecycle {
                thread,
                deleted,
                warning,
            }),
            LeverMessage::Status(s) => Some(AgentEvent::Status(s)),
            LeverMessage::Resumed(r) => Some(AgentEvent::Resumed(r)),
            LeverMessage::Sent { thread, turn } => Some(AgentEvent::Sent { thread, turn }),
            LeverMessage::SteerTaken { thread, turn } => Some(AgentEvent::SteerTaken { thread, turn }),
            LeverMessage::Steered { thread, turn, steer } => Some(AgentEvent::Steered { thread, turn, steer }),
            LeverMessage::QueueTaken { thread, turn } => Some(AgentEvent::QueueTaken { thread, turn }),
            LeverMessage::Queued { thread, turn, queued } => Some(AgentEvent::Queued { thread, turn, queued }),
            LeverMessage::Message {
                thread,
                turn,
                text,
                context,
                from_harness,
                from_wait,
            } => Some(AgentEvent::Message {
                thread,
                turn,
                text,
                context,
                from_harness,
                from_wait,
            }),
            LeverMessage::TurnContext { thread, turn, context } => {
                Some(AgentEvent::TurnContext { thread, turn, context })
            }
            LeverMessage::TurnShares { thread, turn, shares } => Some(AgentEvent::TurnShares { thread, turn, shares }),
            LeverMessage::Text { thread, turn, text } => Some(AgentEvent::Text { thread, turn, text }),
            LeverMessage::Act { thread, turn, act } => Some(AgentEvent::Act { thread, turn, act }),
            LeverMessage::Note { thread, turn, note } => Some(AgentEvent::Note { thread, turn, note }),
            LeverMessage::Request { thread, turn, request } => Some(AgentEvent::Request { thread, turn, request }),
            LeverMessage::ShareRequest { thread, turn, request } => {
                Some(AgentEvent::ShareRequest { thread, turn, request })
            }
            LeverMessage::Subagent { thread, turn, subagent } => Some(AgentEvent::Subagent { thread, turn, subagent }),
            LeverMessage::SubagentText {
                thread,
                turn,
                subagent,
                role,
                text,
            } => Some(AgentEvent::SubagentText {
                thread,
                turn,
                subagent,
                role,
                text,
            }),
            LeverMessage::SubagentAct {
                thread,
                turn,
                subagent,
                act,
            } => Some(AgentEvent::SubagentAct {
                thread,
                turn,
                subagent,
                act,
            }),
            LeverMessage::ThreadUpdated {
                thread,
                title,
                cwd,
                mode,
                model,
                effort,
            } => Some(AgentEvent::ThreadUpdated {
                thread,
                title,
                cwd,
                mode,
                model,
                effort,
            }),
            LeverMessage::ProjectMade { thread, cwd, created } => {
                Some(AgentEvent::ProjectMade { thread, cwd, created })
            }
            LeverMessage::Dirs(listing) => Some(AgentEvent::Dirs(listing)),
            LeverMessage::Models(offer) => Some(AgentEvent::Offer(offer)),
            LeverMessage::FreeModels { enabled, models_chosen } => {
                Some(AgentEvent::FreeModels { enabled, models_chosen })
            }
            LeverMessage::Efforts {
                instance,
                model,
                efforts,
            } => Some(AgentEvent::Efforts {
                instance,
                model,
                efforts,
            }),
            LeverMessage::Commands {
                thread,
                instance,
                commands,
                known,
            } => Some(AgentEvent::Commands {
                thread,
                instance,
                commands,
                known,
            }),
            LeverMessage::ModelSet { thread, model } => Some(AgentEvent::ModelSet { thread, model }),
            LeverMessage::EffortSet { thread, effort } => Some(AgentEvent::EffortSet { thread, effort }),
            LeverMessage::ModeSet { thread, mode } => Some(AgentEvent::ModeSet { thread, mode }),
            LeverMessage::DefaultMode { mode } => Some(AgentEvent::DefaultMode(mode)),
            LeverMessage::Activity { working, waiting } => Some(AgentEvent::Activity { working, waiting }),
            LeverMessage::Waits(waits) => Some(AgentEvent::Waits(waits)),
            LeverMessage::Wait { ended, wait } => Some(AgentEvent::WaitChanged { ended, wait }),
            LeverMessage::Instances(snapshot) => Some(AgentEvent::Instances(snapshot)),
            LeverMessage::Done { thread, turn } => Some(AgentEvent::Done { thread, turn }),
            LeverMessage::Stopped { thread, turn } => Some(AgentEvent::Stopped { thread, turn }),
            LeverMessage::Failed { thread, turn, message } => Some(AgentEvent::Failed { thread, turn, message }),
            LeverMessage::Interrupted { thread, turn } => Some(AgentEvent::Interrupted { thread, turn }),
            // End on a wait that had already ended, as one that came just
            // before the click: its `wait` event has taken it off the list,
            // and the reply is nobody's error.
            LeverMessage::Error { code, .. } if code == "no-wait" => None,
            LeverMessage::Error { code, message, request } => Some(AgentEvent::Error { code, message, request }),
            LeverMessage::Ok => None,
            LeverMessage::Transcript { thread, markdown } => Some(AgentEvent::Transcript { thread, markdown }),
            LeverMessage::RowRefused { thread, message } => Some(AgentEvent::RowRefused { thread, message }),
            LeverMessage::EndRefused { thread, code, message } => {
                Some(AgentEvent::EndRefused { thread, code, message })
            }
        }
    }
}

/// Commands sent from the shell's UI/controller to the surface-socket adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentCommand {
    Select {
        thread: Option<String>,
    },
    Lifecycle {
        thread: String,
        delete: bool,
    },
    /// The person names a thread.
    Rename {
        thread: String,
        title: String,
    },
    /// Have a Model write a thread's title again.
    RegenerateTitle {
        thread: String,
    },
    /// The person marks a thread unread, or has looked at it.
    MarkUnread {
        thread: String,
        unread: bool,
    },
    /// Ask for a thread as Markdown, to copy.
    Transcript {
        thread: String,
    },
    MakeProject {
        thread: String,
        name: Option<String>,
        place: Option<String>,
        path: Option<String>,
    },
    ListDirs {
        path: Option<String>,
    },
    Send {
        thread: Option<String>,
        instance: Option<String>,
        text: String,
        mode: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        shares: Vec<SendShare>,
    },
    SetModel {
        thread: String,
        model: String,
    },
    SetEffort {
        thread: String,
        effort: Option<String>,
    },
    FetchEfforts {
        instance: Option<String>,
        model: String,
    },
    FetchCommands {
        thread: Option<String>,
        instance: Option<String>,
    },
    Stop {
        thread: String,
        turn: Option<u64>,
    },
    StopAll,
    Answer {
        thread: String,
        request: String,
        answer: String,
    },
    AnswerQuestion {
        thread: String,
        request: String,
        responses: BTreeMap<String, String>,
    },
    AnswerShare {
        thread: String,
        request: String,
        answer: String,
    },
    Unqueue {
        thread: String,
        queued: String,
    },
    SetMode {
        thread: String,
        mode: String,
    },
    SetDefaultMode {
        mode: String,
    },
    SetLastPick {
        instance: Option<String>,
        model: Option<String>,
        effort: Option<String>,
    },
    SetFreeModels {
        instance: Option<String>,
        enabled: bool,
    },
    FetchInstances,
    FetchModes {
        instance: Option<String>,
        refresh: bool,
    },
    RefreshStatus,
    /// End a wait that outlasts its turn.
    EndWait {
        wait: String,
    },
    /// Tell Lever which app sent a notification the shell was given, for a
    /// thread's wait on one. Never its text.
    Notified {
        app: String,
    },
}

/// Where a control the drawer drew is on its display, in the display's
/// logical pixels, so a check can click it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ControlBounds {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Snapshot exposed on the shell's own `crowbar-shell`-only control socket for
/// desktop checks to inspect drawer and mark state without touching logs.
#[derive(Clone, Debug, Default, Serialize)]
pub struct AgentViewSnapshot {
    pub drawer_up: bool,
    /// The display the drawer is on. None while the surface is a window.
    pub drawer_output: Option<String>,
    /// The surface is up as a window of its own, not as the drawer. Its
    /// controls are then placed from the window's corner, not the display's.
    pub popped_out: bool,
    pub mark_overlay: bool,
    pub mark_overlay_output: Option<String>,
    /// Bounds of the stop control on the Agent mark (bar or fullscreen overlay),
    /// in the display's logical pixels, when shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_stop: Option<ControlBounds>,
    /// Bounds of YOLO mode's state on the mark, which turns it off, when
    /// shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_yolo: Option<ControlBounds>,
    /// Last rendered width of the top bar (display width), used to compute
    /// display-relative coordinates for `MarkOverlay`'s right-anchored stop button.
    #[serde(skip)]
    pub bar_width: f32,
    /// The list open above the message box, if one is.
    pub list: Option<ListSnapshot>,
    /// What the message box holds.
    pub draft: String,
    /// The drawer's controls in view as it last drew.
    pub controls: Vec<ControlBounds>,
    pub state: super::state::AgentState,
}

/// The list open above the drawer's message box, as the control socket
/// says it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ListSnapshot {
    /// `commands`, `models`, `efforts`, `modes`, or `defaultmodes`.
    pub kind: String,
    pub items: Vec<String>,
    pub highlighted: Option<String>,
    /// The provider whose Models a list of Models shows.
    pub provider: Option<String>,
    /// What the list says in place of rows.
    pub note: Option<String>,
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let before_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle.len();
    }
    false
}

fn is_network_error(lower: &str) -> bool {
    lower.contains("econnrefused")
        || lower.contains("enotfound")
        || lower.contains("eai_again")
        || lower.contains("enetunreach")
        || lower.contains("ehostunreach")
        || lower.contains("ehostdown")
        || lower.contains("etimedout")
        || lower.contains("econnreset")
        || lower.contains("fetch failed")
        || lower.contains("connection error")
        || lower.contains("connect timeout")
        || lower.contains("socket hang up")
        || lower.contains("network error")
        || lower.contains("network unreachable")
        || lower.contains("host unreachable")
        || lower.contains("connection refused")
        || lower.contains("could not connect")
        || lower.contains("unable to connect")
}

fn is_auth_error(lower: &str) -> bool {
    contains_word(lower, "401")
        || contains_word(lower, "403")
        || contains_word(lower, "unauthorized")
        || lower.contains("authentication_error")
        || lower.contains("api key not valid")
        || lower.contains("invalid api key")
        || lower.contains("authentication failed")
}

/// Computes the composer contents after `Sent` acknowledges `submitted`.
pub fn draft_after_send(current: &str, submitted: &str) -> Option<String> {
    if current == submitted {
        Some(String::new())
    } else {
        current
            .strip_prefix(submitted)
            .map(|rest| rest.trim_start().to_string())
    }
}

/// Maps raw network or provider failure diagnostics into calm, person-facing copy.
pub fn calm_turn_error(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = if trimmed
        .get(.."internal error:".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("internal error:"))
    {
        trimmed["internal error:".len()..].trim()
    } else {
        trimmed
    };
    let lower = stripped.to_ascii_lowercase();
    if is_network_error(&lower) {
        return "Could not reach the Model right now. Check your connection and try again.".into();
    }
    if is_auth_error(&lower) {
        return "The Model refused the current sign-in. Run `crowbar-agent login` in a terminal to sign in again."
            .into();
    }
    if lower.contains("lever is restarting") {
        return "The Agent is restarting after a settings change; try again once active turns finish.".into();
    }
    if lower.contains("lever is still saving") {
        return "The Agent is still finishing the previous turn; try again in a moment.".into();
    }
    if stripped.is_empty() {
        "The Model could not answer right now.".into()
    } else {
        stripped.to_string()
    }
}

/// Returns the display name where the floating fullscreen mark overlay should
/// appear, or `None` when it should be hidden.
/// While YOLO mode or a root allowance is on, the overlay shows whatever the
/// mark's state, so its sign is always in view.
pub fn fullscreen_mark_overlay_output(
    mark: Mark,
    root_sign: Option<RootSign>,
    snapshot: &compositor::Snapshot,
    drawer_up: bool,
) -> Option<String> {
    if (mark == Mark::Idle && root_sign.is_none()) || drawer_up || snapshot.locked || !snapshot.connected {
        return None;
    }
    if snapshot.active.fullscreen && snapshot.active.workspace.id == snapshot.workspace {
        return Some(snapshot.active.output.clone());
    }
    snapshot
        .clients
        .iter()
        .find(|c| c.fullscreen && c.workspace.id == snapshot.workspace)
        .map(|c| c.output.clone())
}

fn format_window_summary(win: &crowbar_ipc::protocol::DesktopWindow) -> String {
    let base = if win.title.trim().is_empty() {
        format!("(untitled) ({})", win.app_id)
    } else {
        format!("{} ({})", win.title.trim(), win.app_id)
    };
    let mut extras = Vec::new();
    if let Some(mode) = win.mode.as_deref().filter(|m| !m.is_empty()) {
        extras.push(mode.to_string());
    }
    if let Some(display) = win.display.as_deref().filter(|d| !d.is_empty()) {
        extras.push(display.to_string());
    }
    if let Some(rect) = &win.rect {
        extras.push(format!("{}x{} at {},{}", rect.width, rect.height, rect.x, rect.y));
    }
    if win.attention {
        extras.push("attention".to_string());
    }
    let id_part = if win.id.trim().is_empty() {
        String::new()
    } else {
        format!(" [{}]", win.id.trim())
    };
    if extras.is_empty() {
        format!("{base}{id_part}")
    } else {
        format!("{base}{id_part} ({})", extras.join(" · "))
    }
}

/// Concise, readable lines summarizing the desktop context (baseline, delta,
/// or full MCP snapshot) carried by a turn or `desktop_context` act.
pub fn format_context_summary(ctx: &DesktopContext) -> Vec<String> {
    if let Some(delta) = &ctx.delta {
        let mut lines = Vec::new();
        if let Some((from, to)) = delta.workspace_changed {
            lines.push(format!("Workspace {from} → {to}"));
        }
        if delta.active_changed {
            match &ctx.active {
                Some(win) => lines.push(format!("Active: {}", format_window_summary(win))),
                None => lines.push("Active: none".to_string()),
            }
        }
        if !delta.opened.is_empty() {
            let items: Vec<String> = delta
                .opened
                .iter()
                .map(|w| format!("W{}: {}", w.workspace, format_window_summary(w)))
                .collect();
            lines.push(format!("Opened: {}", items.join(" · ")));
        }
        if !delta.closed.is_empty() {
            let items: Vec<String> = delta
                .closed
                .iter()
                .map(|w| format!("W{}: {}", w.workspace, format_window_summary(w)))
                .collect();
            lines.push(format!("Closed: {}", items.join(" · ")));
        }
        if !delta.moved.is_empty() {
            let items: Vec<String> = delta
                .moved
                .iter()
                .map(|m| {
                    format!(
                        "{} W{} → W{}",
                        format_window_summary(&m.window),
                        m.from_workspace,
                        m.window.workspace
                    )
                })
                .collect();
            lines.push(format!("Moved: {}", items.join(" · ")));
        }
        if !delta.retitled.is_empty() {
            let items: Vec<String> = delta
                .retitled
                .iter()
                .map(|r| {
                    let prev = if r.previous_title.trim().is_empty() {
                        "(untitled)"
                    } else {
                        r.previous_title.trim()
                    };
                    let curr = if r.window.title.trim().is_empty() {
                        "(untitled)"
                    } else {
                        r.window.title.trim()
                    };
                    let app = match &r.previous_app_id {
                        Some(prev_app) => format!("{prev_app} → {}", r.window.app_id),
                        None => r.window.app_id.clone(),
                    };
                    format!("[{}] \"{prev}\" → \"{curr}\" ({app})", r.window.id)
                })
                .collect();
            lines.push(format!("Retitled: {}", items.join(" · ")));
        }
        if lines.is_empty() {
            lines.push(format!("Workspace {}", ctx.workspace));
        }
        return lines;
    }

    let mut lines = Vec::new();
    let active = match &ctx.active {
        Some(win) => format_window_summary(win),
        None => "none".to_string(),
    };
    let mut header = format!("Workspace {} · Active: {active}", ctx.workspace);
    if let Some(pd) = ctx.pointer_display.as_deref().filter(|s| !s.is_empty()) {
        header.push_str(&format!(" · Pointer: {pd}"));
    }
    if ctx.locked {
        header.push_str(" · Locked");
    }
    lines.push(header);

    if !ctx.windows.is_empty() {
        let mut by_ws: BTreeMap<i32, Vec<String>> = BTreeMap::new();
        for win in &ctx.windows {
            by_ws.entry(win.workspace).or_default().push(format_window_summary(win));
        }
        let groups: Vec<String> = by_ws
            .into_iter()
            .map(|(ws, wins)| format!("W{ws}: {}", wins.join(", ")))
            .collect();
        lines.push(format!("Windows: {}", groups.join(" · ")));
    }

    if !ctx.displays.is_empty() {
        let displays: Vec<String> = ctx
            .displays
            .iter()
            .map(|d| {
                let pos = format!("({},{})", d.x, d.y);
                if d.scale == 120 {
                    format!("{} {}x{} at {pos}", d.name, d.width, d.height)
                } else {
                    let scale = d.scale as f32 / 120.0;
                    format!("{} {}x{} at {pos} @{:.2}x", d.name, d.width, d.height, scale)
                }
            })
            .collect();
        lines.push(format!("Displays: {}", displays.join(", ")));
    }
    lines
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActTone {
    Active,
    Failed,
    Muted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActDisplay {
    pub label: &'static str,
    pub tone: ActTone,
}

/// Returns display label and tone for rendering an act inside a turn.
/// Terminal turns never leave an unfinished act highlighted as `Working` or `Pending`.
pub fn act_display_status(turn_state: &TurnState, act: &Act) -> ActDisplay {
    let tone_for = |state: ActState| match state {
        ActState::Working => ActTone::Active,
        ActState::Failed => ActTone::Failed,
        ActState::Pending | ActState::Done => ActTone::Muted,
    };
    match turn_state {
        TurnState::Working => ActDisplay {
            label: act.state.label(),
            tone: tone_for(act.state),
        },
        TurnState::Stopped => {
            let interrupted_by_stop = matches!(act.state, ActState::Pending | ActState::Working)
                || (act.state == ActState::Failed
                    && act
                        .detail
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains("interrupted by the user")));
            if interrupted_by_stop {
                ActDisplay {
                    label: "Stopped",
                    tone: ActTone::Muted,
                }
            } else {
                ActDisplay {
                    label: act.state.label(),
                    tone: tone_for(act.state),
                }
            }
        }
        TurnState::Done => {
            if matches!(act.state, ActState::Pending | ActState::Working) {
                ActDisplay {
                    label: "Done",
                    tone: ActTone::Muted,
                }
            } else {
                ActDisplay {
                    label: act.state.label(),
                    tone: tone_for(act.state),
                }
            }
        }
        TurnState::Interrupted | TurnState::Failed(_) => {
            if matches!(act.state, ActState::Pending | ActState::Working) {
                ActDisplay {
                    label: "Interrupted",
                    tone: ActTone::Muted,
                }
            } else {
                ActDisplay {
                    label: act.state.label(),
                    tone: tone_for(act.state),
                }
            }
        }
    }
}

/// Truncates long act detail output to a bounded number of lines and characters.
pub fn format_act_detail(raw: &str) -> String {
    const MAX_LINES: usize = 12;
    const MAX_CHARS: usize = 800;
    let trimmed = raw.trim();
    let mut out = String::new();
    let mut truncated = false;
    for (idx, line) in trimmed.lines().enumerate() {
        if idx >= MAX_LINES {
            truncated = true;
            break;
        }
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    if out.chars().count() > MAX_CHARS {
        out = out.chars().take(MAX_CHARS).collect();
        truncated = true;
    }
    if truncated {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_share_audit_line_distinguishes_unchanged_empty_png_and_jpeg() {
        let unchanged = ShareAudit {
            kind: "window".to_string(),
            target: Some("0x2".to_string()),
            title: Some("Terminal".to_string()),
            app_id: Some("foot".to_string()),
            width: None,
            height: None,
            scale: None,
            mime: "unchanged".to_string(),
            bytes: 0,
            truncated: false,
            timestamp: 1,
        };
        assert_eq!(
            format_share_audit_line(&unchanged),
            "Window · foot — Terminal · unchanged"
        );

        let unchanged_display = ShareAudit {
            kind: "display".to_string(),
            target: Some("Virtual-1".to_string()),
            mime: "unchanged".to_string(),
            bytes: 0,
            ..Default::default()
        };
        assert_eq!(
            format_share_audit_line(&unchanged_display),
            "Display · Virtual-1 · unchanged"
        );

        let empty_clip = ShareAudit {
            kind: "clipboard".to_string(),
            mime: "empty".to_string(),
            bytes: 0,
            ..Default::default()
        };
        assert_eq!(format_share_audit_line(&empty_clip), "Clipboard · empty");

        let jpeg_win = ShareAudit {
            kind: "window".to_string(),
            target: Some("0x4".to_string()),
            title: Some("photo.png".to_string()),
            app_id: Some("com.crowbaros.Viewer".to_string()),
            width: Some(1916),
            height: Some(1004),
            scale: Some(120),
            mime: "image/jpeg".to_string(),
            bytes: 285_158,
            truncated: false,
            timestamp: 2,
        };
        assert_eq!(
            format_share_audit_line(&jpeg_win),
            "Window · Viewer — photo.png · 1916×1004 · image/jpeg · 278.5 KiB"
        );
    }
}
