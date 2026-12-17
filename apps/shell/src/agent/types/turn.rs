// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{
    TOOL_CAPTURE, TOOL_CAPTURE_DISPLAY, TOOL_CAPTURE_WINDOW, TOOL_DESKTOP_CONTEXT, TOOL_READ_CLIPBOARD,
    TOOL_READ_SELECTION, TOOL_ZOOM, TaskSummary, names_tool,
};
use serde::Serialize;

use super::formatting::format_context_summary;
use super::requests::{Request, RequestState, RequestView, ShareRequest, format_share_audit_line, window_short_label};
use super::{DesktopContext, DocumentAttachmentWire, ImageAttachmentWire, QueuedState, ShareAudit, SubagentMessage};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ActState {
    Pending,
    Working,
    Done,
    Failed,
}

impl ActState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            ActState::Pending => "Waiting",
            ActState::Working => "Working…",
            ActState::Done => "Done",
            ActState::Failed => "Failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Act {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) title: String,
    pub(crate) state: ActState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<String>,
    /// How many bytes of the turn's answer had come when the act began:
    /// where in the answer it falls. A subagent's act falls so in what the
    /// subagent has answered, over all its messages that are no prompt. An
    /// act from a record kept before Lever marked it has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) at: Option<usize>,
}

impl Act {
    pub(crate) fn kind_label(&self) -> &'static str {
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
    pub(crate) fn is_desktop_context(&self) -> bool {
        self.matches_crowbar_tool(TOOL_DESKTOP_CONTEXT)
    }

    /// Whether this act is a `read_clipboard` MCP tool call.
    pub(crate) fn is_read_clipboard(&self) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        self.matches_crowbar_tool(TOOL_READ_CLIPBOARD) || lower == "read clipboard" || lower == "reading clipboard"
    }

    /// Whether this act is a `read_selection` MCP tool call.
    pub(crate) fn is_read_selection(&self) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        self.matches_crowbar_tool(TOOL_READ_SELECTION)
            || lower == "read selection"
            || lower == "reading selection"
            || lower == "read primary selection"
            || lower == "reading primary selection"
    }

    /// Whether this act is a `capture_window`, `capture`, or `zoom` MCP tool call.
    pub(crate) fn is_capture_window(&self) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        self.matches_crowbar_tool(TOOL_CAPTURE_WINDOW)
            || self.matches_crowbar_tool(TOOL_CAPTURE)
            || self.matches_crowbar_tool(TOOL_ZOOM)
            || lower == "capture window"
            || lower == "capturing window"
            || lower.starts_with("captured window")
    }

    /// Whether this act is a `capture_display` MCP tool call.
    pub(crate) fn is_capture_display(&self) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        self.matches_crowbar_tool(TOOL_CAPTURE_DISPLAY)
            || lower == "capture display"
            || lower == "capturing display"
            || lower.starts_with("captured display")
    }

    /// Whether this act is a visual capture (`capture_window` or `capture_display`).
    pub(crate) fn is_capture(&self) -> bool {
        self.is_capture_window() || self.is_capture_display()
    }

    /// Whether this act is a clipboard, selection, or visual share pull.
    pub(crate) fn is_share_read(&self) -> bool {
        self.is_read_clipboard() || self.is_read_selection() || self.is_capture()
    }

    fn matches_crowbar_tool(&self, tool: &str) -> bool {
        let lower = self.title.trim().to_ascii_lowercase();
        let crowbar_qualified = names_tool(&lower, tool);
        match self.kind.as_str() {
            "other" => lower == tool || crowbar_qualified,
            "read" => crowbar_qualified,
            _ => crowbar_qualified,
        }
    }

    /// Kind column label shown in the turn's work list.
    pub(crate) fn display_kind_label(&self) -> &'static str {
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
    pub(crate) fn display_title(&self) -> String {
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
    pub(crate) fn formatted_detail(&self) -> Option<String> {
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Note {
    pub(crate) id: String,
    pub(crate) text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "message", rename_all = "lowercase")]
pub(crate) enum SubagentState {
    Working,
    Done,
    Stopped,
    Interrupted,
    Failed(String),
}

impl SubagentState {
    pub(crate) fn is_working(&self) -> bool {
        matches!(self, SubagentState::Working)
    }

    pub(crate) fn label(&self) -> &'static str {
        match self {
            SubagentState::Working => "Working…",
            SubagentState::Done => "Done",
            SubagentState::Stopped => "Stopped",
            SubagentState::Interrupted => "Interrupted",
            SubagentState::Failed(_) => "Failed",
        }
    }

    pub(crate) fn as_turn_state(&self) -> TurnState {
        match self {
            SubagentState::Working => TurnState::Working,
            SubagentState::Done => TurnState::Done,
            SubagentState::Stopped => TurnState::Stopped,
            SubagentState::Interrupted => TurnState::Interrupted,
            SubagentState::Failed(msg) => TurnState::Failed(msg.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Subagent {
    #[serde(rename = "subagent")]
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) state: SubagentState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) started: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ended: Option<i64>,
    pub(crate) messages: Vec<SubagentMessage>,
    pub(crate) acts: Vec<Act>,
}

impl Subagent {
    fn answered(&self) -> impl Iterator<Item = &str> {
        self.messages
            .iter()
            .filter(|message| message.role != "prompt")
            .map(|message| message.text.as_str())
    }

    /// How many bytes the subagent has answered: where its next act falls.
    pub(crate) fn answered_len(&self) -> usize {
        self.answered().map(str::len).sum()
    }

    /// The subagent's work and its answer, as a turn's are told apart
    /// ([`Turn::parts`]): what it said before an act is work, with the act,
    /// and what it said after its last act is its answer. An act's place
    /// counts over all the subagent answered, and each message shows apart.
    pub(crate) fn parts(&self) -> TurnParts<'_> {
        let said: Vec<&str> = self.answered().collect();
        let whole: usize = said.iter().map(|text| text.len()).sum();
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "message", rename_all = "lowercase")]
pub(crate) enum TurnState {
    Working,
    Done,
    Stopped,
    Interrupted,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Turn {
    pub(crate) turn: u64,
    pub(crate) message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) context: Option<DesktopContext>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) shares: Vec<ShareAudit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<ImageAttachmentWire>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) documents: Vec<DocumentAttachmentWire>,
    pub(crate) acts: Vec<Act>,
    pub(crate) notes: Vec<Note>,
    pub(crate) requests: Vec<Request>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) share_requests: Vec<ShareRequest>,
    pub(crate) subagents: Vec<Subagent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tasks: Vec<TaskSummary>,
    /// The mode the turn began in, when Lever recorded one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mode: Option<String>,
    pub(crate) answer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) changes: Option<crowbar_protocol::lever::ChangeSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cut_answer: Option<u64>,
    pub(crate) state: TurnState,
    /// When the turn began and ended, in seconds: Lever's for a turn read
    /// from its record, and the shell's clock for one it watched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) started: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ended: Option<i64>,
    /// The harness began this turn itself, with no message from the person,
    /// as OpenCode does when a subagent reports back.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) from_harness: bool,
    /// A wait the thread set started this turn, with a message Lever wrote: it is not the person's.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) from_wait: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) from_task: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) assignment: Option<crowbar_protocol::lever::TaskKind>,
    /// Messages the person sent while the turn worked, which the harness
    /// took into it, in the order it took them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) steered: Vec<Steer>,
    /// Messages that wait behind the turn, and those a Stop dropped, in the
    /// order sent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) queued: Vec<Queued>,
}

/// A message that waits behind a turn, to go as its own turn once the turns
/// before it end, or one a Stop dropped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Queued {
    /// Lever's ID for it.
    pub(crate) id: String,
    pub(crate) text: String,
    /// `queued`, `dropped`, or, in an event alone, `sent` or `removed`.
    pub(crate) state: QueuedState,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<ImageAttachmentWire>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) documents: Vec<DocumentAttachmentWire>,
}

/// A message the harness took into a turn under way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Steer {
    pub(crate) text: String,
    /// How many bytes of the turn's answer had come when the harness took
    /// it: where in the answer it shows.
    pub(crate) at: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) context: Option<DesktopContext>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) shares: Vec<ShareAudit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<ImageAttachmentWire>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) documents: Vec<DocumentAttachmentWire>,
}

/// A piece of a turn's answer as it shows: the answer's own words, or a
/// message the harness took into the turn there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AnswerPart<'a> {
    Text(&'a str),
    Steered(&'a Steer),
}

/// A piece of what a turn did on the way to its answer, in the order it
/// came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkPart<'a> {
    /// What the Agent said before an act.
    Said(&'a str),
    Act(&'a Act),
    /// A message the harness took into the turn before its last act.
    Steered(&'a Steer),
}

/// A turn as it shows: its work, then its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TurnParts<'a> {
    /// The acts, with what the Agent said between them.
    pub(crate) work: Vec<WorkPart<'a>>,
    /// What the Agent said after its last act.
    pub(crate) answer: Vec<AnswerPart<'a>>,
}

impl TurnParts<'_> {
    pub(crate) fn has_answer_text(&self) -> bool {
        self.answer
            .iter()
            .any(|part| matches!(part, AnswerPart::Text(text) if !text.trim().is_empty()))
    }
}

pub(super) fn words(text: &str) -> Option<&str> {
    let text = text.trim_matches(['\n', '\r']);
    (!text.trim().is_empty()).then_some(text)
}

impl Turn {
    pub(crate) fn answer_bytes(&self) -> usize {
        self.cut_answer
            .and_then(|size| usize::try_from(size).ok())
            .unwrap_or(self.answer.len())
    }

    pub(crate) fn next_answer_offset(&self) -> Option<u64> {
        let bytes = self.cut_answer?;
        let offset = self.answer.strip_suffix('…')?.len() as u64;
        (offset < bytes).then_some(offset)
    }

    fn display_offset(&self, from: usize, at: usize) -> usize {
        if self.next_answer_offset().is_some_and(|loaded| at as u64 >= loaded) {
            self.answer.len()
        } else {
            crowbar_protocol::lever::steer_offset(&self.answer, from, at)
        }
    }

    pub(crate) fn append_answer(&mut self, part: crowbar_protocol::lever::TextSliceWire) -> bool {
        if self.cut_answer != Some(part.bytes)
            || self.next_answer_offset() != Some(part.offset)
            || part.slice.is_empty()
            || part.slice.len() as u64 > part.bytes.saturating_sub(part.offset)
        {
            return false;
        }
        self.answer.pop();
        self.answer.push_str(&part.slice);
        if self.answer.len() as u64 == part.bytes {
            self.cut_answer = None;
        } else {
            self.answer.push('…');
        }
        true
    }

    pub(crate) fn finding_excerpt(&self) -> Option<&str> {
        if self.cut_answer.is_some() || !matches!(self.state, TurnState::Done) {
            return None;
        }
        let answer = self.parts().answer.into_iter().find_map(|part| match part {
            AnswerPart::Text(text) if !text.trim().is_empty() => Some(text.trim_start()),
            _ => None,
        })?;
        let line = answer.lines().next()?.trim();
        let line = line
            .split_once(' ')
            .filter(|(prefix, _)| {
                matches!(*prefix, "-" | "*" | "+")
                    || prefix
                        .strip_suffix(['.', ')'])
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .map_or(line, |(_, text)| text.trim_start());
        let lead = line
            .strip_prefix("**")
            .and_then(|text| text.split_once("**").map(|(s, _)| s))
            .unwrap_or_else(|| line.find(". ").map_or(line, |end| &line[..=end]));
        (!lead.is_empty()
            && lead.chars().count() <= 96
            && !lead.contains(['“', '”', '\t'])
            && !lead.starts_with(['#', '`', '>', '[', '<']))
        .then_some(lead)
    }

    /// The turn's work and its answer. What the Agent said before an act is
    /// work, with the act; what it said after its last act is the answer.
    /// While the turn works, the words coming now are so the answer until
    /// an act follows them. A turn that ended on an act has the last words
    /// before it as its answer, so it never ends with none shown.
    ///
    /// A turn none of whose acts has a place, as one from a record kept
    /// before Lever marked them, has its acts as its work and every word as
    /// its answer.
    pub(crate) fn parts(&self) -> TurnParts<'_> {
        if self.acts.iter().all(|act| act.at.is_none()) {
            return TurnParts {
                work: self.acts.iter().map(WorkPart::Act).collect(),
                answer: self.answer_parts(),
            };
        }
        let whole = self.answer.as_str();
        let loaded = self.next_answer_offset();
        let mut work = Vec::new();
        let mut steers = self.steered.iter().peekable();
        let mut from = 0;
        for act in &self.acts {
            let at = act.at.map_or(from, |at| self.display_offset(from, at));
            let beyond = act.at.filter(|pos| loaded.is_some_and(|end| *pos as u64 >= end));
            while let Some(steer) = steers.next_if(|steer| match beyond {
                Some(recorded) => steer.at < recorded,
                None => self.display_offset(from, steer.at) < at,
            }) {
                let taken = self.display_offset(from, steer.at);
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
            let taken = self.display_offset(from, steer.at);
            answer.extend(words(&whole[from..taken]).map(AnswerPart::Text));
            answer.push(AnswerPart::Steered(steer));
            from = taken;
        }
        answer.extend(words(&whole[from..]).map(AnswerPart::Text));
        let mut parts = TurnParts { work, answer };
        if !parts.has_answer_text()
            && self.cut_answer.is_none()
            && !matches!(self.state, TurnState::Working)
            && let Some(last) = parts.work.iter().rposition(|part| matches!(part, WorkPart::Said(_)))
            && let WorkPart::Said(text) = parts.work.remove(last)
        {
            parts.answer.insert(0, AnswerPart::Text(text));
        }
        parts
    }

    /// The turn's answer, with each message the harness took into the turn
    /// at the place in the answer it took it. Words of no length are left
    /// out.
    pub(crate) fn answer_parts(&self) -> Vec<AnswerPart<'_>> {
        let mut parts = Vec::new();
        let mut from = 0;
        for steer in &self.steered {
            let at = self.display_offset(from, steer.at);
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
    pub(crate) fn elapsed(&self, now: i64) -> Option<i64> {
        let started = self.started?;
        let end = match self.state {
            TurnState::Working => now,
            _ => self.ended?,
        };
        Some((end - started).max(0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActTone {
    Active,
    Failed,
    Muted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ActDisplay {
    pub(crate) label: &'static str,
    pub(crate) tone: ActTone,
}

/// Returns display label and tone for rendering an act inside a turn.
/// Terminal turns never leave an unfinished act highlighted as `Working` or `Pending`.
pub(crate) fn act_display_status(turn_state: &TurnState, act: &Act) -> ActDisplay {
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
pub(crate) fn format_act_detail(raw: &str) -> String {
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
                .map_or_else(|| "Answered".into(), |a| request.answer_name(a)),
        ),
        RequestState::Withdrawn => RequestView::Withdrawn,
        RequestState::Waiting if matches!(turn_state, TurnState::Interrupted) => RequestView::Withdrawn,
        RequestState::Waiting => match &request.sending {
            Some(answer) => RequestView::Sending(request.answer_name(answer)),
            None => RequestView::Waiting,
        },
    }
}

pub(crate) fn share_request_view(turn_state: &TurnState, request: &ShareRequest) -> RequestView {
    match request.state {
        RequestState::Answered => RequestView::Answered(
            request
                .answer
                .as_deref()
                .map_or("Answered", |a| request.answer_label_for(a))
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
