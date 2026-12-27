// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{
    RecordingSound, SHARE_KIND_DISPLAY, SHARE_KIND_RECORD_DISPLAY, SHARE_KIND_RECORD_SOUND, SHARE_KIND_RECORD_WINDOW,
    SHARE_KIND_SELECTION, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW, action_tool_name,
    bare_tool_name, share_kind_is_recording, share_kind_is_use,
};
use serde::Serialize;
use std::fmt::Write as _;

use super::{RequestAnswer, RequestQuestion, ShareAudit, answer_label};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RequestState {
    Waiting,
    Answered,
    Withdrawn,
}

/// A harness's request to the person before an act: the exact command, or
/// the file and the change, and the answers it offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Request {
    #[serde(rename = "request")]
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) act: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subagent: Option<String>,
    pub(crate) kind: String,
    pub(crate) title: String,
    pub(crate) detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    pub(crate) answers: Vec<RequestAnswer>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) questions: Vec<RequestQuestion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) secret: Option<crowbar_protocol::lever::SecretRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) choice: Option<Box<crowbar_protocol::lever::ThreadRequest>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<Box<crowbar_protocol::lever::NoteDraft>>,
    pub(crate) state: RequestState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<String>,
    /// The answer the person picked in the drawer, sent and not yet taken.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sending: Option<String>,
}

impl Request {
    pub(crate) fn private(&self) -> bool {
        self.kind == crowbar_protocol::lever::TOOL_REQUEST_SECRET
    }

    pub(crate) fn chooses_thread(&self) -> bool {
        self.kind == crowbar_protocol::lever::TOOL_REQUEST_THREAD
    }

    pub(crate) fn suggests_note(&self) -> bool {
        self.kind == crowbar_protocol::lever::TOOL_KEEP_NOTE
    }

    pub(crate) fn gives_work(&self) -> bool {
        self.kind != "command" && crowbar_protocol::lever::gives_work(self.title.trim())
    }

    pub(crate) fn wire_state(&self) -> crowbar_protocol::lever::RequestState {
        use crowbar_protocol::lever::RequestState as Wire;
        match self.state {
            RequestState::Waiting => Wire::Waiting,
            RequestState::Answered => Wire::Answered,
            RequestState::Withdrawn => Wire::Withdrawn,
        }
    }

    pub(crate) fn action_card(&self, app_name: impl Fn(&str) -> Option<String>) -> Option<ActionRequest> {
        if self.kind == "command" || self.private() || self.chooses_thread() || self.suggests_note() {
            return None;
        }
        action_request(&self.title, &self.detail, app_name)
    }

    pub(super) fn covers_act_detail(&self, detail: &str) -> bool {
        let detail = detail.trim();
        let full = self.detail.trim();
        if detail.is_empty() || full == detail {
            return true;
        }
        if self.kind == "command"
            && let Some((preview, notice)) = detail.rsplit_once('\n')
            && let Some(rest) = full.strip_prefix(preview).and_then(|s| s.strip_prefix('\n'))
        {
            return notice == omitted_lines(rest.lines().count());
        }
        false
    }

    pub(crate) fn declined(&self) -> bool {
        self.state == RequestState::Answered && matches!(self.answer.as_deref(), Some("no" | "never"))
    }

    /// The name of the answer given, from the answers the request offered.
    pub(crate) fn answer_name(&self, answer: &str) -> String {
        if self.private() {
            return match answer {
                "provided" => "Provided",
                "declined" => "Declined",
                "timed_out" => "Timed out",
                _ => "Withdrawn",
            }
            .to_owned();
        }
        if self.chooses_thread() {
            return if answer == "no" { "Not allowed" } else { "Allowed" }.to_owned();
        }
        if self.suggests_note() {
            return if answer == "no" { "Not kept" } else { "Kept" }.to_owned();
        }
        if let Some(found) = self.answers.iter().find(|a| a.answer == answer) {
            let name = found.label();
            if self.kind != "question"
                && let Some((choice, _)) = name.split_once('\n')
            {
                return choice.trim_end().to_string();
            }
            return name;
        }
        if self.kind == "question" && answer != "reply" {
            return answer.to_string();
        }
        answer_label(answer).to_string()
    }

    /// Takes back an answer Lever did not take, with what it showed for each question.
    pub(crate) fn stop_sending(&mut self) {
        self.sending = None;
        if self.state == RequestState::Waiting {
            for question in &mut self.questions {
                question.answer = None;
            }
        }
    }

    /// How a question request reads once the person no longer answers it, or
    /// `None` for another kind of request and for one that still waits.
    pub(crate) fn question_record(&self, view: &RequestView) -> Option<QuestionRecord> {
        if self.kind != "question" || self.questions.is_empty() {
            return None;
        }
        let all = |outcome: QuestionOutcome| (vec![Some(outcome); self.questions.len()], None);
        let own = |kept: QuestionOutcome, each: fn(String) -> QuestionOutcome| {
            let given = self
                .questions
                .iter()
                .map(|q| q.answer.as_deref().map(str::trim).filter(|a| !a.is_empty()))
                .collect::<Vec<_>>();
            if given.iter().any(Option::is_some) {
                (given.into_iter().map(|a| a.map(|a| each(a.to_owned()))).collect(), None)
            } else {
                (vec![None; self.questions.len()], Some(kept))
            }
        };
        let (mut outcomes, mut kept) = match view {
            RequestView::Waiting => return None,
            RequestView::Withdrawn => all(QuestionOutcome::Withdrawn),
            RequestView::Answered(_) if self.declined() => all(QuestionOutcome::Skipped),
            RequestView::Answered(name) => own(QuestionOutcome::Answer(name.clone()), QuestionOutcome::Answer),
            RequestView::Sending(name) => own(QuestionOutcome::Sending(name.clone()), QuestionOutcome::Sending),
        };
        if let [only] = outcomes.as_mut_slice() {
            *only = only.take().or_else(|| kept.take());
        }
        Some(QuestionRecord {
            questions: self
                .questions
                .iter()
                .zip(outcomes)
                .map(|(q, outcome)| AnsweredQuestion {
                    prompt: q.prompt.trim().to_owned(),
                    outcome,
                })
                .collect(),
            kept,
        })
    }
}

/// What stands where a question's answer goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuestionOutcome {
    /// What the person answered.
    Answer(String),
    /// What the person answered, which Lever has yet to take.
    Sending(String),
    Skipped,
    Withdrawn,
}

impl QuestionOutcome {
    /// Whether these are the person's own words, taken by Lever.
    pub(crate) fn answered(&self) -> bool {
        matches!(self, Self::Answer(_))
    }

    pub(crate) fn text(&self) -> String {
        match self {
            Self::Answer(answer) => answer.clone(),
            Self::Sending(answer) => format!("Sending: {answer}…"),
            Self::Skipped => "Skipped".into(),
            Self::Withdrawn => "Withdrawn".into(),
        }
    }

    fn spoken(&self) -> String {
        match self {
            Self::Answer(answer) => format!("Answer: {answer}"),
            Self::Sending(answer) => format!("Sending: {answer}"),
            Self::Skipped => "Skipped".into(),
            Self::Withdrawn => "Withdrawn".into(),
        }
    }
}

/// One question of a settled request with what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnsweredQuestion {
    pub(crate) prompt: String,
    pub(crate) outcome: Option<QuestionOutcome>,
}

impl AnsweredQuestion {
    /// The question and its answer as assistive technology says them.
    pub(crate) fn spoken(&self) -> String {
        match &self.outcome {
            Some(outcome) => format!("Question: {} {}", self.prompt, outcome.spoken()),
            None => format!("Question: {}", self.prompt),
        }
    }
}

/// A settled question request: each question with its own answer, and the
/// one answer kept for them all where the record has none for each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuestionRecord {
    pub(crate) questions: Vec<AnsweredQuestion>,
    pub(crate) kept: Option<QuestionOutcome>,
}

impl QuestionRecord {
    /// The kept answer as assistive technology says it.
    pub(crate) fn kept_spoken(&self) -> Option<String> {
        self.kept.as_ref().map(QuestionOutcome::spoken)
    }
}

/// The words for what the person gave one question: the names of the options
/// chosen, or the text as typed.
pub(crate) fn question_answer_name(question: &RequestQuestion, given: &str) -> String {
    let given = given.trim();
    let name = |part: &str| {
        question
            .options
            .iter()
            .find(|option| option.id == part || option.label == part)
            .map(|option| option.label.clone())
    };
    if let Some(found) = question.options.iter().find(|option| option.id == given) {
        return found.label.clone();
    }
    if question.multi_select {
        let parts = given.split(',').map(str::trim).filter(|part| !part.is_empty());
        if let Some(names) = parts.map(name).collect::<Option<Vec<_>>>()
            && !names.is_empty()
        {
            return names.join(", ");
        }
    }
    given.to_owned()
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

/// An inline Share request raised when the Agent asks for an unshared resource
/// (clipboard, primary selection, window, display, or a recording) via MCP.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ShareRequest {
    #[serde(rename = "request")]
    pub(crate) id: String,
    pub(crate) kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<String>,
    /// What a recording is to have besides its picture, shared already or not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) hears: Option<RecordingSound>,
    /// Whether a yes shares what the desktop plays too.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) desktop_sound: bool,
    pub(crate) state: RequestState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sending: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

impl ShareRequest {
    pub(crate) fn is_use(&self) -> bool {
        share_kind_is_use(&self.kind)
    }

    pub(crate) fn is_recording(&self) -> bool {
        share_kind_is_recording(&self.kind)
    }

    pub(crate) fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            SHARE_KIND_SELECTION => "Primary selection",
            SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW | SHARE_KIND_RECORD_WINDOW => "Window",
            SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY | SHARE_KIND_RECORD_DISPLAY => "Display",
            SHARE_KIND_RECORD_SOUND => "Desktop sound",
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
            SHARE_KIND_SELECTION => "The Agent wants to read your primary selection.".to_string(),
            SHARE_KIND_WINDOW => {
                if let Some(label) = effective_label {
                    format!("The Agent wants to capture {label}.")
                } else if let Some(target) = self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    format!("The Agent wants to capture window {target}.")
                } else {
                    "The Agent wants to capture this window.".to_string()
                }
            }
            SHARE_KIND_DISPLAY => {
                if let Some(name) =
                    effective_label.or_else(|| self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                {
                    format!("The Agent wants to capture display {name}.")
                } else {
                    "The Agent wants to capture this display.".to_string()
                }
            }
            SHARE_KIND_USE_WINDOW => {
                if let Some(label) = effective_label {
                    format!("The Agent wants to use {label}.")
                } else if let Some(target) = self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    format!("The Agent wants to use window {target}.")
                } else {
                    "The Agent wants to use this window.".to_string()
                }
            }
            SHARE_KIND_USE_DISPLAY => {
                if let Some(name) =
                    effective_label.or_else(|| self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                {
                    format!("The Agent wants to use display {name}.")
                } else {
                    "The Agent wants to use this display.".to_string()
                }
            }
            SHARE_KIND_RECORD_WINDOW | SHARE_KIND_RECORD_DISPLAY | SHARE_KIND_RECORD_SOUND => {
                let what = effective_label
                    .or_else(|| self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                    .unwrap_or("this");
                let (first, rest) = self.recorded_sound().split_at(1);
                format!("The Agent wants to record {what}, {}{rest}", first.to_lowercase())
            }
            _ => "The Agent wants to read your clipboard.".to_string(),
        }
    }

    /// Whether a recording is to have any sound.
    pub(crate) fn is_heard(&self) -> bool {
        let sound = self.sound();
        sound.desktop || sound.microphone
    }

    fn sound(&self) -> RecordingSound {
        self.hears.unwrap_or(RecordingSound {
            desktop: self.desktop_sound,
            microphone: false,
        })
    }

    /// Every sound a recording is to have.
    pub(crate) fn recorded_sound(&self) -> &'static str {
        match self.sound() {
            RecordingSound {
                desktop: false,
                microphone: false,
            } => "Without sound.",
            RecordingSound {
                desktop: true,
                microphone: false,
            } => "With everything the desktop plays, calls included.",
            RecordingSound {
                desktop: false,
                microphone: true,
            } => "With your microphone, which is asked for next.",
            RecordingSound {
                desktop: true,
                microphone: true,
            } => "With everything the desktop plays, calls included, and your microphone, which is asked for next.",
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
        match answer {
            "once" if self.is_use() => "Allowed for one turn",
            "once" if self.is_recording() => "Allowed once",
            "no" if self.is_recording() => "Not allowed",
            _ => Self::answer_label(answer),
        }
    }

    pub(crate) fn sending_label(&self, answer: &str) -> &'static str {
        match answer {
            "no" => "Declining…",
            "once" if self.is_use() => "Allowing this turn…",
            "once" if self.is_recording() => "Allowing once…",
            "once" => "Sharing once…",
            "allowance" => "Allowing in thread…",
            _ => "Sending decision…",
        }
    }

    pub(crate) fn recorded_target(&self) -> Option<String> {
        let label = self
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| self.target.as_deref().map(str::trim).filter(|s| !s.is_empty()))?;
        match self.kind.as_str() {
            SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW | SHARE_KIND_RECORD_WINDOW | SHARE_KIND_RECORD_SOUND => {
                let (app, title) = label.split_once(" — ").unwrap_or((label, ""));
                if is_terminal_app(app) {
                    if title.is_empty() || title == app {
                        return Some("Terminal".into());
                    }
                    return Some(format!("Terminal — {title}"));
                }
                Some(label.into())
            }
            SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY | SHARE_KIND_RECORD_DISPLAY => Some(label.into()),
            _ => None,
        }
    }
}

pub(crate) fn is_terminal_app(app_id: &str) -> bool {
    matches!(app_id.trim(), "foot" | "footclient")
}

/// Short human-friendly name from a Wayland `app_id` (e.g.
/// `com.crowbaros.Editor` -> `Editor`, `com.crowbaros.StudioSettings` -> `Studio Settings`).
pub(crate) fn human_app_name(app_id: &str) -> String {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(host) = crowbar_actions::apps::web_app_host(trimmed) {
        return host.to_string();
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
            SHARE_KIND_SELECTION => "Selection".to_string(),
            SHARE_KIND_WINDOW => {
                match window_short_label(audit.app_id.as_deref(), audit.title.as_deref(), audit.target.as_deref()) {
                    Some(name) => format!("Window ({name})"),
                    None => "Window".to_string(),
                }
            }
            SHARE_KIND_DISPLAY => {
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
            SHARE_KIND_USE_WINDOW => {
                match window_short_label(audit.app_id.as_deref(), audit.title.as_deref(), audit.target.as_deref()) {
                    Some(name) => format!("Use window ({name})"),
                    None => "Use window".to_string(),
                }
            }
            SHARE_KIND_USE_DISPLAY => {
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
        SHARE_KIND_SELECTION => "Primary selection".to_string(),
        SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW => {
            let lead = if audit.kind == SHARE_KIND_USE_WINDOW {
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
        SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY => {
            let lead = if audit.kind == SHARE_KIND_USE_DISPLAY {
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
    if share_kind_is_use(&audit.kind) && audit.bytes == 0 {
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
        let _ = write!(line, " · {w}×{h}");
    }
    let _ = write!(line, " · {} · {size}", audit.mime);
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

fn omitted_lines(count: usize) -> String {
    format!("… {count} more lines")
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
        out.push((DetailLine::Plain, omitted_lines(lines.len() - MAX_LINES)));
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

/// The card for a request whose title names one of the OS actions with
/// either prefix a harness puts before a tool's name
/// ([`crowbar_protocol::lever::bare_tool_name`]), after a subagent's name or
/// not, with its input in `detail` as Lever sends it. `app_name`
/// names an app by its entry's ID.
pub(crate) fn action_request(
    title: &str,
    detail: &str,
    app_name: impl Fn(&str) -> Option<String>,
) -> Option<ActionRequest> {
    use crowbar_actions::describe::{ActionId, descriptor_for};
    let lower = title.split_whitespace().last()?.to_ascii_lowercase();
    let tool = bare_tool_name(&lower)?;
    let id = ActionId::ALL
        .iter()
        .copied()
        .find(|id| action_tool_name(id.thing(), id.act()) == tool)?;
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
        .map_or_default(|first| first.to_uppercase().chain(chars).collect())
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
