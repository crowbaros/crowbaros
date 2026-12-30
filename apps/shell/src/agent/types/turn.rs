// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{
    CompactionState, GeneratedImageLaunchStatus, RetryOffer, TOOL_CAPTURE, TOOL_CAPTURE_DISPLAY, TOOL_CAPTURE_WINDOW,
    TOOL_DESKTOP_CONTEXT, TOOL_LIST_THREADS, TOOL_READ_CLIPBOARD, TOOL_READ_SELECTION, TOOL_READ_TERMINAL,
    TOOL_READ_TREE, TOOL_START_RECORDING, TOOL_STOP_RECORDING, TOOL_ZOOM, TaskSummary, TurnFailure, VideoWire,
    ViewedImageWire, names_tool,
};
use serde::Serialize;
use std::fmt::Write as _;
use std::path::Path;

use super::formatting::{format_context_summary, format_elapsed, single_line_excerpt};
use super::requests::{Request, RequestState, RequestView, ShareRequest, format_share_audit_line, window_short_label};
use super::{
    DesktopContext, DocumentAttachmentWire, ImageAttachmentWire, QueuedState, ShareAudit, SubagentMessage, TurnDelegate,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ActState {
    Pending,
    Working,
    Background,
    Stopped,
    Done,
    Failed,
}

impl ActState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            ActState::Pending => "Waiting",
            ActState::Working => "Working…",
            ActState::Background => "In the background",
            ActState::Stopped => "Stopped",
            ActState::Done => "Done",
            ActState::Failed => "Failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageLaunch {
    Ready,
    Opening(std::time::Instant),
    Missing,
    Changed,
    Unavailable,
}

impl From<GeneratedImageLaunchStatus> for ImageLaunch {
    fn from(status: GeneratedImageLaunchStatus) -> Self {
        match status {
            GeneratedImageLaunchStatus::Opened => Self::Ready,
            GeneratedImageLaunchStatus::Missing => Self::Missing,
            GeneratedImageLaunchStatus::Changed => Self::Changed,
            GeneratedImageLaunchStatus::Unavailable => Self::Unavailable,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GeneratedImageCard {
    pub(crate) image: std::sync::Arc<crowbar_protocol::lever::GeneratedImageWire>,
    pub(crate) launch: ImageLaunch,
}

/// A video Lever has a row for, and how its last opening went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VideoCard {
    pub(crate) video: std::sync::Arc<VideoWire>,
    pub(crate) launch: ImageLaunch,
}

impl From<VideoWire> for VideoCard {
    fn from(video: VideoWire) -> Self {
        Self {
            video: video.into(),
            launch: ImageLaunch::Ready,
        }
    }
}

/// A video a subagent's message embeds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SubagentVideo {
    /// Which of the subagent's messages, its prompts included.
    pub(crate) message: usize,
    pub(crate) card: VideoCard,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Act {
    #[serde(skip)]
    pub(crate) generated_image: Option<GeneratedImageCard>,
    /// The pictures the act looked at, in the order it saw them.
    #[serde(skip)]
    pub(crate) viewed_images: Vec<std::sync::Arc<ViewedImageWire>>,
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) title: String,
    pub(crate) state: ActState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<String>,
    /// How many bytes of the turn's answer had come when the act began:
    /// where in the answer it falls. A subagent's act falls so in what the
    /// subagent has answered, counting only its answer messages. An
    /// act read from a harness's own history can have none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) at: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cut_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowRead {
    Terminal,
    Controls,
}

impl WindowRead {
    fn subject(self) -> &'static str {
        match self {
            Self::Terminal => "terminal text",
            Self::Controls => "window controls",
        }
    }

    fn request(self, count: usize, running: bool) -> String {
        let verb = if running { "requesting" } else { "requested" };
        let mut description = format!("{verb} {}", self.subject());
        if count > 1 {
            let _ = write!(description, " {count} times");
        }
        description
    }
}

impl Act {
    pub(crate) fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "read" => "Read",
            "edit" => "Edit",
            "delete" => "Delete",
            "move" => "Move",
            "search" => "Search",
            TOOL_LIST_THREADS => "List threads",
            "command" | "execute" | "shell" | "bash" => "Command",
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

    fn window_read(&self) -> Option<WindowRead> {
        let lower = self.title.trim().to_ascii_lowercase();
        let plain = self.kind == "other";
        if names_tool(&lower, TOOL_READ_TERMINAL)
            || plain
                && matches!(
                    lower.as_str(),
                    TOOL_READ_TERMINAL | "read terminal" | "reading terminal"
                )
        {
            Some(WindowRead::Terminal)
        } else if names_tool(&lower, TOOL_READ_TREE)
            || plain && matches!(lower.as_str(), TOOL_READ_TREE | "read tree" | "reading tree")
        {
            Some(WindowRead::Controls)
        } else {
            None
        }
    }

    pub(crate) fn is_share_read(&self) -> bool {
        self.is_read_clipboard() || self.is_read_selection() || self.is_capture() || self.window_read().is_some()
    }

    pub(crate) fn is_command(&self) -> bool {
        matches!(self.kind.as_str(), "command" | "execute" | "shell" | "bash")
            && !self.is_share_read()
            && !self.is_desktop_context()
    }

    fn empty_shell_start(&self) -> bool {
        self.state == ActState::Pending
            && self.kind == "command"
            && self.title == "shell"
            && self.detail.as_deref().is_none_or(|text| text.trim().is_empty())
            && self.cut_bytes.is_none()
            && self.generated_image.is_none()
    }

    pub(crate) fn unfinished(&self) -> bool {
        matches!(self.state, ActState::Pending | ActState::Working)
    }

    pub(crate) fn is_waiting_command(&self) -> bool {
        if !self.unfinished() || self.is_share_read() {
            return false;
        }
        if self.kind == "wait" {
            return true;
        }
        self.is_command() && waiting_command_matches(&self.title)
    }

    pub(crate) fn shows_live_tail(&self) -> bool {
        !self.is_share_read()
            && self.kind != "wait"
            && (self.state != ActState::Background
                || self
                    .detail
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|text| !text.is_empty() && text != self.title.trim()))
    }

    pub(crate) fn live_icon(&self) -> &'static str {
        if let Some(read) = self.window_read() {
            return match read {
                WindowRead::Terminal => "terminal",
                WindowRead::Controls => "application",
            };
        }
        match self.kind.as_str() {
            "edit" | "write" => "pencil",
            "command" | "execute" | "shell" | "bash" => "terminal",
            "read" => "file",
            "search" | "fetch" => "search",
            "wait" => "clock",
            "think" => "brain",
            _ => "wrench",
        }
    }

    pub(crate) fn live_label(&self, turn: &Turn, subagent: Option<&str>) -> String {
        if turn.preparing_command(self, subagent) {
            return "Preparing a command…".into();
        }
        if let Some(command) = turn.unconfirmed_command(self, subagent) {
            return format!("Command · {command}");
        }
        let title = self.display_title();
        if self.is_share_read() || self.is_desktop_context() {
            return title;
        }
        let lower = title.to_ascii_lowercase();
        match self.kind.as_str() {
            "edit" | "write" => {
                if lower.starts_with("edit") || lower.starts_with("writ") || lower.starts_with("creat") {
                    title
                } else {
                    format!("Editing {title}")
                }
            }
            "read" => {
                if lower.starts_with("read") {
                    title
                } else {
                    format!("Reading {title}")
                }
            }
            "search" | "fetch" => {
                if lower.starts_with("search")
                    || lower.starts_with("find")
                    || lower.starts_with("fetch")
                    || lower.starts_with("look")
                {
                    title
                } else {
                    format!("Searching {title}")
                }
            }
            "command" | "execute" | "shell" | "bash" => {
                if lower.starts_with("run ") || lower.starts_with("running ") {
                    title
                } else {
                    format!("Running {title}")
                }
            }
            _ => title,
        }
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
        } else if let Some(read) = self.window_read() {
            match read {
                WindowRead::Terminal => "Terminal",
                WindowRead::Controls => "Window",
            }
        } else if self.is_capture_window() {
            "Window"
        } else if self.is_capture_display() {
            "Display"
        } else {
            self.kind_label()
        }
    }

    /// The recording the act stands for, once it is over and has a file.
    pub(crate) fn recording(&self) -> Option<crowbar_protocol::lever::ThreadRecording> {
        if self.kind != crowbar_protocol::lever::RECORDING_ACT || self.state != ActState::Done {
            return None;
        }
        let recording: crowbar_protocol::lever::ThreadRecording = serde_json::from_str(self.detail.as_deref()?).ok()?;
        recording.path.is_some().then_some(recording)
    }

    /// Readable act title shown in the turn's work list.
    pub(crate) fn display_title(&self) -> String {
        if self.is_desktop_context() {
            match self.state {
                ActState::Pending | ActState::Working | ActState::Background => "Checking desktop context".to_string(),
                ActState::Done => "Checked desktop context".to_string(),
                ActState::Failed | ActState::Stopped => "Check desktop context".to_string(),
            }
        } else if self.is_read_clipboard() {
            match self.state {
                ActState::Pending | ActState::Working | ActState::Background => "Reading clipboard".to_string(),
                ActState::Done => "Read clipboard".to_string(),
                ActState::Failed | ActState::Stopped => "Read clipboard".to_string(),
            }
        } else if self.is_read_selection() {
            match self.state {
                ActState::Pending | ActState::Working | ActState::Background => "Reading primary selection".to_string(),
                ActState::Done => "Read primary selection".to_string(),
                ActState::Failed | ActState::Stopped => "Read primary selection".to_string(),
            }
        } else if let Some(read) = self.window_read() {
            match (self.state, read) {
                (ActState::Pending | ActState::Working | ActState::Background, WindowRead::Terminal) => {
                    "Terminal text requested".into()
                }
                (ActState::Pending | ActState::Working | ActState::Background, WindowRead::Controls) => {
                    "Window controls requested".into()
                }
                _ => format!("Read {}", read.subject()),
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
                (ActState::Pending | ActState::Working | ActState::Background, Some(name)) => {
                    format!("Capturing {name}")
                }
                (ActState::Pending | ActState::Working | ActState::Background, None) => "Capturing window".to_string(),
                (ActState::Done, Some(name)) => format!("Captured {name}"),
                (ActState::Done, None) => "Captured window".to_string(),
                (ActState::Failed | ActState::Stopped, Some(name)) => format!("Capture {name}"),
                (ActState::Failed | ActState::Stopped, None) => "Capture window".to_string(),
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
                (ActState::Pending | ActState::Working | ActState::Background, Some(name)) => {
                    format!("Capturing {name}")
                }
                (ActState::Pending | ActState::Working | ActState::Background, None) => "Capturing display".to_string(),
                (ActState::Done, Some(name)) => format!("Captured {name}"),
                (ActState::Done, None) => "Captured display".to_string(),
                (ActState::Failed | ActState::Stopped, Some(name)) => format!("Capture {name}"),
                (ActState::Failed | ActState::Stopped, None) => "Capture display".to_string(),
            }
        } else if self.matches_crowbar_tool(TOOL_START_RECORDING) {
            match self.state {
                ActState::Pending | ActState::Working | ActState::Background => "Asking to record".into(),
                ActState::Done => "Began to record".into(),
                ActState::Failed | ActState::Stopped => "Did not record".into(),
            }
        } else if self.matches_crowbar_tool(TOOL_STOP_RECORDING) {
            match self.state {
                ActState::Pending | ActState::Working | ActState::Background => "Saving the recording".into(),
                ActState::Done => "Got the recording".into(),
                ActState::Failed | ActState::Stopped => "Found no recording".into(),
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
        if self.kind == crowbar_protocol::lever::RECORDING_ACT {
            let recording: crowbar_protocol::lever::ThreadRecording = serde_json::from_str(raw).ok()?;
            return Some(recording.path.unwrap_or(recording.what));
        }
        if self.is_share_read() {
            return serde_json::from_str::<ShareAudit>(raw)
                .ok()
                .map(|audit| format_share_audit_line(&audit));
        }
        Some(raw.to_string())
    }

    pub(crate) fn next_detail_offset(&self) -> Option<u64> {
        let bytes = self.cut_bytes?;
        let offset = self.detail.as_deref()?.strip_suffix('…')?.len() as u64;
        (offset < bytes).then_some(offset)
    }

    pub(crate) fn append_detail_slice(&mut self, part: crowbar_protocol::lever::TextSliceWire) -> bool {
        if self.cut_bytes != Some(part.bytes)
            || self.next_detail_offset() != Some(part.offset)
            || part.slice.is_empty()
            || part.slice.len() as u64 > part.bytes.saturating_sub(part.offset)
        {
            return false;
        }
        let Some(detail) = self.detail.as_mut() else {
            return false;
        };
        detail.pop();
        detail.push_str(&part.slice);
        if detail.len() as u64 == part.bytes {
            self.cut_bytes = None;
        } else {
            detail.push('…');
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Note {
    pub(crate) id: String,
    pub(crate) text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) told: Option<crowbar_protocol::lever::NotePlace>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) progress: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Thought {
    pub(crate) id: String,
    pub(crate) text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) at: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cut_bytes: Option<u64>,
}

impl Thought {
    /// Single-line headline extracted from the reasoning text.
    pub(crate) fn headline(&self) -> String {
        single_line_excerpt(&self.text, 120).unwrap_or_else(|| "Thought".to_string())
    }

    /// Continuously updating single-line headline for an actively streaming
    /// reasoning trace: prefers the latest markdown heading if present, falling
    /// back to [`Self::headline`].
    pub(crate) fn live_headline(&self) -> String {
        for raw_line in self.text.lines().rev() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix('#') {
                let heading = rest.trim_start_matches('#').trim();
                if let Some(excerpt) = single_line_excerpt(heading, 120) {
                    return excerpt;
                }
            }
            if let Some(rest) = trimmed.strip_prefix("**")
                && let Some(end) = rest.find("**")
            {
                let heading = rest[..end].trim();
                let trailing = rest[end + 2..].trim();
                if !heading.is_empty()
                    && (trailing.is_empty() || trailing.starts_with(':'))
                    && let Some(excerpt) = single_line_excerpt(heading, 120)
                {
                    return excerpt;
                }
            }
        }
        self.headline()
    }

    pub(crate) fn next_offset(&self) -> Option<u64> {
        let bytes = self.cut_bytes?;
        let offset = self.text.strip_suffix('…')?.len() as u64;
        (offset < bytes).then_some(offset)
    }

    pub(crate) fn append_slice(&mut self, part: crowbar_protocol::lever::TextSliceWire) -> bool {
        if self.cut_bytes != Some(part.bytes)
            || self.next_offset() != Some(part.offset)
            || part.slice.is_empty()
            || part.slice.len() as u64 > part.bytes.saturating_sub(part.offset)
        {
            return false;
        }
        self.text.pop();
        self.text.push_str(&part.slice);
        if self.text.len() as u64 == part.bytes {
            self.cut_bytes = None;
        } else {
            self.text.push('…');
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Compaction {
    pub(crate) id: String,
    pub(crate) state: CompactionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) started: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ended: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) at: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) seq: Option<u64>,
}

pub(crate) fn compaction_state_label(state: &CompactionState) -> &'static str {
    match state {
        CompactionState::Completed => "Context compacted",
        CompactionState::Failed => "Compaction failed",
        CompactionState::Cancelled => "Compaction cancelled",
        CompactionState::InProgress => "Compacting…",
        CompactionState::Other(_) => "Context compaction",
    }
}

pub(crate) fn compaction_state_for_turn(state: &TurnState) -> CompactionState {
    match state {
        TurnState::Working => CompactionState::InProgress,
        TurnState::Done => CompactionState::Completed,
        TurnState::Failed(_) => CompactionState::Failed,
        TurnState::Stopped | TurnState::Interrupted => CompactionState::Cancelled,
    }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) controls: Option<crowbar_protocol::lever::SubagentControls>,
    #[serde(rename = "subagent")]
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) state: SubagentState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) started: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ended: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) at: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) seq: Option<u64>,
    pub(crate) messages: Vec<SubagentMessage>,
    /// The local videos its messages embed.
    #[serde(skip)]
    pub(crate) videos: Vec<SubagentVideo>,
    pub(crate) acts: Vec<Act>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SubagentTarget {
    pub(crate) thread: String,
    pub(crate) id: String,
    pub(crate) run: u64,
}

impl Subagent {
    pub(crate) fn target(&self, thread: &str) -> Option<SubagentTarget> {
        let controls = self.controls.as_ref()?;
        self.state.is_working().then(|| SubagentTarget {
            thread: thread.into(),
            id: self.id.clone(),
            run: controls.run,
        })
    }

    fn answered(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.messages
            .iter()
            .filter(|message| message.role == "answer")
            .map(|message| message.text.as_str())
    }

    /// How many bytes the subagent has answered: where its next act falls.
    pub(crate) fn answered_len(&self) -> usize {
        self.answered().map(str::len).sum()
    }

    /// Concise single-line activity or settled excerpt for inline subagent rows.
    pub(crate) fn preview(&self, turn: &Turn) -> Option<String> {
        if self.state.is_working() {
            if let Some(act) = self
                .acts
                .iter()
                .rev()
                .find(|a| matches!(a.state, ActState::Working | ActState::Pending))
                .or_else(|| self.acts.last())
            {
                if let Some(command) = turn.unconfirmed_command(act, Some(&self.id)) {
                    return single_line_excerpt(command, 160);
                }
                return single_line_excerpt(&act.display_title(), 160);
            }
            if let Some(text) = self.answered().rev().find_map(|t| single_line_excerpt(t, 160)) {
                return Some(text);
            }
            return None;
        }
        if let SubagentState::Failed(err) = &self.state {
            return single_line_excerpt(err, 160);
        }
        if let Some(text) = self.answered().rev().find_map(|t| single_line_excerpt(t, 160)) {
            return Some(text);
        }
        if !self.acts.is_empty() {
            let entries: Vec<WorkEntry<'_>> = self.acts.iter().map(WorkEntry::Act).collect();
            return Some(turn.burst_summary(&entries, Some(&self.id)).1);
        }
        None
    }

    pub(crate) fn timeline_settled(&self, turn: &Turn, live: Option<&LiveFooter<'_>>) -> Vec<TimelineItem<'_>> {
        let settled =
            |act: &Act| !turn.preparing_command(act, Some(&self.id)) && !live.is_some_and(|footer| footer.shows(act));
        let mut acts = self
            .placed_acts()
            .into_iter()
            .filter(|(_, act)| settled(act))
            .peekable();
        let mut items = Vec::new();
        let mut pending = Vec::new();
        let mut start = 0;
        for (message, said) in self.messages.iter().enumerate() {
            let text = said.text.as_str();
            if matches!(said.role.as_str(), "prompt" | "person") {
                let earlier = |act: &Act| act.seq.zip(said.seq).is_some_and(|(act, prompt)| act < prompt);
                while let Some((_, act)) = acts.next_if(|(_, act)| earlier(act)) {
                    place_act(act, &mut pending, &mut items);
                }
                if !text.trim().is_empty() {
                    flush_work_entries(&mut pending, &mut items);
                    items.push(TimelineItem::Prompt { message, text });
                }
                continue;
            }
            let end = start + text.len();
            let mut from = start;
            loop {
                let next = acts.next_if(|(at, _)| *at < end);
                let to = next.map_or(end, |(at, _)| at);
                if let Some(prose) = words(&text[from - start..to - start]) {
                    flush_work_entries(&mut pending, &mut items);
                    items.push(TimelineItem::Prose(prose));
                }
                from = to;
                let Some((_, act)) = next else { break };
                place_act(act, &mut pending, &mut items);
            }
            start = end;
        }
        for (_, act) in acts {
            place_act(act, &mut pending, &mut items);
        }
        flush_work_entries(&mut pending, &mut items);
        items
    }

    fn placed_acts(&self) -> Vec<(usize, &Act)> {
        let whole = self.answered_len();
        let mut from = 0;
        self.acts
            .iter()
            .map(|act| {
                let at = act.at.map_or(from, |at| at.min(whole));
                if at >= from && self.answered_boundary(at) {
                    from = at;
                }
                (from, act)
            })
            .collect()
    }

    fn answered_boundary(&self, at: usize) -> bool {
        let mut start = 0;
        self.answered().any(|text| {
            let here = at.checked_sub(start).is_some_and(|at| text.is_char_boundary(at));
            start += text.len();
            here
        })
    }

    pub(crate) fn live_footer(&self, turn: &Turn) -> Option<LiveFooter<'_>> {
        self.live_footer_without(turn, |_| false)
    }

    pub(crate) fn live_footer_without(&self, turn: &Turn, hold: impl Fn(&Act) -> bool) -> Option<LiveFooter<'_>> {
        if !self.state.is_working() {
            return None;
        }
        let (held, shown) = turn.live_acts(&self.acts, Some(&self.id), self.answered_len(), hold);
        Some(LiveFooter {
            compaction: None,
            thought: None,
            act: shown.first().copied(),
            held,
            waiting_commands: Vec::new(),
        })
    }

    pub(crate) fn elapsed(&self, now: i64) -> Option<i64> {
        let end = if self.state.is_working() { now } else { self.ended? };
        Some((end - self.started?).max(0))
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
    pub(crate) sender: Option<crowbar_protocol::lever::MessageSender>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) shares: Vec<ShareAudit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<ImageAttachmentWire>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) documents: Vec<DocumentAttachmentWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) delegate: Option<TurnDelegate>,
    pub(crate) acts: Vec<Act>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) thoughts: Vec<Thought>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) compactions: Vec<Compaction>,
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
    /// The local videos the answer embeds.
    #[serde(skip)]
    pub(crate) videos: Vec<VideoCard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) changes: Option<crowbar_protocol::lever::ChangeSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cut_message: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cut_answer: Option<u64>,
    pub(crate) state: TurnState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) failure: Option<TurnFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) retry: Option<RetryOffer>,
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
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) assignment: bool,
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
    /// `queued`, `steering`, `confirming`, `dropped`, `uncertain`, or, in an
    /// event alone, `sent` or `removed`.
    pub(crate) state: QueuedState,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<ImageAttachmentWire>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) documents: Vec<DocumentAttachmentWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) delegate: Option<TurnDelegate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sender: Option<crowbar_protocol::lever::MessageSender>,
}

/// A message the harness took into a turn under way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Steer {
    pub(crate) text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sender: Option<crowbar_protocol::lever::MessageSender>,
    /// How many bytes of the turn's answer had come when the harness took
    /// it: where in the answer it shows.
    pub(crate) at: usize,
    #[serde(rename = "order", skip_serializing_if = "Option::is_none")]
    pub(crate) seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) created_at: Option<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) shares: Vec<ShareAudit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<ImageAttachmentWire>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) documents: Vec<DocumentAttachmentWire>,
}

/// One item inside a grouped work burst, in chronological order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkEntry<'a> {
    Thought(&'a Thought),
    Act(&'a Act),
}

/// A picture as a run of acts shows it, with the act that saw it first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RunPicture<'a> {
    pub(crate) act: &'a str,
    pub(crate) image: &'a std::sync::Arc<ViewedImageWire>,
    pub(crate) in_reply: Option<&'a ViewedImageWire>,
}

/// The pictures a run of acts looked at, in the order they were first seen.
/// Identical pictures share an id and show once.
pub(crate) fn pictures_of_run<'a>(
    acts: impl IntoIterator<Item = &'a Act>,
    replies: &[&'a ViewedImageWire],
) -> Vec<RunPicture<'a>> {
    let mut seen = std::collections::HashMap::new();
    let mut pictures = Vec::new();
    for act in acts {
        for image in &act.viewed_images {
            let at = *seen.entry(image.id.as_str()).or_insert_with(|| {
                pictures.push(RunPicture {
                    act: &act.id,
                    image,
                    in_reply: None,
                });
                pictures.len() - 1
            });
            let picture = &mut pictures[at];
            if picture.in_reply.is_none() {
                picture.in_reply = replies.iter().copied().find(|reply| {
                    image.id == reply.id || image.original_id.is_some() && image.original_id == reply.original_id
                });
            }
        }
    }
    pictures
}

/// Representative icon asset for a collapsed work-burst summary row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkBurstIcon {
    Terminal,
    Pencil,
    File,
    Search,
    Clipboard,
    Display,
    Wrench,
}

impl<'a> WorkEntry<'a> {
    pub(crate) fn act(self) -> Option<&'a Act> {
        match self {
            Self::Act(act) => Some(act),
            Self::Thought(_) => None,
        }
    }
}

impl WorkBurstIcon {
    pub(crate) fn asset(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Pencil => "pencil",
            Self::File => "file",
            Self::Search => "search",
            Self::Clipboard => "clipboard",
            Self::Display => "display",
            Self::Wrench => "wrench",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BurstCategory {
    Command,
    Edit,
    Read,
    Search,
    Fetch,
    DesktopContext,
    ReadClipboard,
    ReadSelection,
    WindowRead(WindowRead),
    CaptureWindow,
    CaptureDisplay,
    Input,
    Other,
}

impl BurstCategory {
    fn of(act: &Act) -> Self {
        if act.is_desktop_context() {
            Self::DesktopContext
        } else if act.is_read_clipboard() {
            Self::ReadClipboard
        } else if act.is_read_selection() {
            Self::ReadSelection
        } else if let Some(read) = act.window_read() {
            Self::WindowRead(read)
        } else if act.is_capture_window() {
            Self::CaptureWindow
        } else if act.is_capture_display() {
            Self::CaptureDisplay
        } else {
            match act.kind.as_str() {
                "command" | "execute" | "shell" | "bash" => Self::Command,
                "edit" | "delete" | "move" => Self::Edit,
                "read" => Self::Read,
                "search" => Self::Search,
                "fetch" => Self::Fetch,
                "input" => Self::Input,
                _ => Self::Other,
            }
        }
    }

    fn icon(self) -> WorkBurstIcon {
        match self {
            Self::Command | Self::WindowRead(WindowRead::Terminal) => WorkBurstIcon::Terminal,
            Self::Edit => WorkBurstIcon::Pencil,
            Self::Read => WorkBurstIcon::File,
            Self::Search => WorkBurstIcon::Search,
            Self::ReadClipboard | Self::ReadSelection => WorkBurstIcon::Clipboard,
            Self::DesktopContext
            | Self::CaptureWindow
            | Self::CaptureDisplay
            | Self::WindowRead(WindowRead::Controls) => WorkBurstIcon::Display,
            Self::Fetch | Self::Input | Self::Other => WorkBurstIcon::Wrench,
        }
    }

    fn phrase(self, count: usize, multi_category: bool, running: bool, known_edit_files: bool) -> String {
        if running {
            return match self {
                Self::Command => {
                    if count == 1 {
                        "running 1 command".into()
                    } else {
                        format!("running {count} commands")
                    }
                }
                Self::Edit if known_edit_files => {
                    if count == 1 {
                        "changing 1 file".into()
                    } else {
                        format!("changing {count} files")
                    }
                }
                Self::Edit => {
                    if count == 1 {
                        "making 1 edit".into()
                    } else {
                        format!("making {count} edits")
                    }
                }
                Self::Read => {
                    if count == 1 {
                        "reading 1 file".into()
                    } else {
                        format!("reading {count} files")
                    }
                }
                Self::Search => {
                    if count == 1 {
                        "searching".into()
                    } else {
                        format!("running {count} searches")
                    }
                }
                Self::Fetch => {
                    if count == 1 {
                        "fetching 1 page".into()
                    } else {
                        format!("fetching {count} pages")
                    }
                }
                Self::DesktopContext => {
                    if count == 1 {
                        "checking desktop context".into()
                    } else {
                        format!("checking desktop context {count} times")
                    }
                }
                Self::ReadClipboard => {
                    if count == 1 {
                        "reading clipboard".into()
                    } else {
                        format!("reading clipboard {count} times")
                    }
                }
                Self::ReadSelection => {
                    if count == 1 {
                        "reading selection".into()
                    } else {
                        format!("reading selection {count} times")
                    }
                }
                Self::WindowRead(read) => read.request(count, true),
                Self::CaptureWindow => {
                    if count == 1 {
                        "capturing 1 window".into()
                    } else {
                        format!("capturing {count} windows")
                    }
                }
                Self::CaptureDisplay => {
                    if count == 1 {
                        "capturing 1 display".into()
                    } else {
                        format!("capturing {count} displays")
                    }
                }
                Self::Input => {
                    if count == 1 {
                        "performing 1 desktop action".into()
                    } else {
                        format!("performing {count} desktop actions")
                    }
                }
                Self::Other => match (count, multi_category) {
                    (1, true) => "performing 1 other action".into(),
                    (n, true) => format!("performing {n} other actions"),
                    (1, false) => "performing 1 action".into(),
                    (n, false) => format!("performing {n} actions"),
                },
            };
        }
        match self {
            Self::Command => {
                if count == 1 {
                    "ran 1 command".into()
                } else {
                    format!("ran {count} commands")
                }
            }
            Self::Edit if known_edit_files => {
                if count == 1 {
                    "changed 1 file".into()
                } else {
                    format!("changed {count} files")
                }
            }
            Self::Edit => {
                if count == 1 {
                    "made 1 edit".into()
                } else {
                    format!("made {count} edits")
                }
            }
            Self::Read => {
                if count == 1 {
                    "read 1 file".into()
                } else {
                    format!("read {count} files")
                }
            }
            Self::Search => {
                if count == 1 {
                    "searched 1 time".into()
                } else {
                    format!("searched {count} times")
                }
            }
            Self::Fetch => {
                if count == 1 {
                    "fetched 1 page".into()
                } else {
                    format!("fetched {count} pages")
                }
            }
            Self::DesktopContext => {
                if count == 1 {
                    "checked desktop context".into()
                } else {
                    format!("checked desktop context {count} times")
                }
            }
            Self::ReadClipboard => {
                if count == 1 {
                    "read clipboard".into()
                } else {
                    format!("read clipboard {count} times")
                }
            }
            Self::ReadSelection => {
                if count == 1 {
                    "read selection".into()
                } else {
                    format!("read selection {count} times")
                }
            }
            Self::WindowRead(read) => read.request(count, false),
            Self::CaptureWindow => {
                if count == 1 {
                    "captured 1 window".into()
                } else {
                    format!("captured {count} windows")
                }
            }
            Self::CaptureDisplay => {
                if count == 1 {
                    "captured 1 display".into()
                } else {
                    format!("captured {count} displays")
                }
            }
            Self::Input => {
                if count == 1 {
                    "performed 1 desktop action".into()
                } else {
                    format!("performed {count} desktop actions")
                }
            }
            Self::Other => match (count, multi_category) {
                (1, true) => "performed 1 other action".into(),
                (n, true) => format!("performed {n} other actions"),
                (1, false) => "performed 1 action".into(),
                (n, false) => format!("performed {n} actions"),
            },
        }
    }
}

impl Act {
    pub(crate) fn may_have_edited(&self, folder: Option<&Path>) -> bool {
        matches!(self.kind.as_str(), "edit" | "delete" | "move")
            && edit_act_paths(self).is_none_or(|paths| {
                paths.iter().map(Path::new).any(|path| {
                    let inside = folder.is_none_or(|folder| path.starts_with(folder));
                    path.is_relative() || inside
                })
            })
    }
}

fn edit_act_paths(act: &Act) -> Option<Vec<String>> {
    if let Some(detail) = act.detail.as_deref()
        && let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(detail.trim())
    {
        let mut paths = Vec::new();
        for item in items {
            if let Some(path) = item
                .get("path")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty())
            {
                paths.push(path.to_owned());
            }
        }
        if !paths.is_empty() {
            return Some(paths);
        }
    }
    let title = act.title.trim();
    for prefix in [
        "Edit ", "Edited ", "Write ", "Wrote ", "Create ", "Created ", "Delete ", "Deleted ", "Move ", "Moved ",
        "Patch ", "Change ",
    ] {
        if let Some(rest) = title.strip_prefix(prefix) {
            let candidate = rest.trim();
            if !candidate.is_empty()
                && !matches!(
                    candidate.to_ascii_lowercase().as_str(),
                    "file" | "files" | "patch" | "code"
                )
                && !candidate.contains(' ')
            {
                return Some(vec![candidate.to_owned()]);
            }
        }
    }
    if !title.is_empty() && !title.contains(' ') && (title.contains('/') || title.contains('.')) {
        return Some(vec![title.to_owned()]);
    }
    None
}

/// Formats a consecutive work burst into a representative icon and a
/// natural-language one-line summary ordered by first appearance.
pub(crate) fn format_work_burst_summary(entries: &[WorkEntry<'_>], running: bool) -> (WorkBurstIcon, String) {
    let mut counts: Vec<(BurstCategory, usize)> = Vec::new();
    let mut edit_paths: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut edit_acts = 0usize;
    let mut all_edits_have_paths = true;
    for entry in entries {
        let WorkEntry::Act(act) = entry else { continue };
        let category = BurstCategory::of(act);
        if category == BurstCategory::Edit {
            edit_acts += 1;
            if let Some(paths) = edit_act_paths(act) {
                edit_paths.extend(paths);
            } else {
                all_edits_have_paths = false;
            }
        }
        if let Some((_, count)) = counts.iter_mut().find(|(c, _)| *c == category) {
            *count += 1;
        } else {
            counts.push((category, 1));
        }
    }
    let known_edit_files = edit_acts > 0 && all_edits_have_paths && !edit_paths.is_empty();
    if known_edit_files && let Some((_, count)) = counts.iter_mut().find(|(c, _)| *c == BurstCategory::Edit) {
        *count = edit_paths.len();
    }
    if counts.is_empty() {
        return (
            WorkBurstIcon::Wrench,
            if running { "Working…" } else { "Worked" }.into(),
        );
    }
    let icon = if counts.len() == 1 {
        counts[0].0.icon()
    } else if counts
        .iter()
        .all(|(c, _)| matches!(c, BurstCategory::ReadClipboard | BurstCategory::ReadSelection))
    {
        WorkBurstIcon::Clipboard
    } else if counts.iter().all(|(c, _)| {
        matches!(
            c,
            BurstCategory::DesktopContext
                | BurstCategory::CaptureWindow
                | BurstCategory::CaptureDisplay
                | BurstCategory::WindowRead(WindowRead::Controls)
        )
    }) {
        WorkBurstIcon::Display
    } else {
        WorkBurstIcon::Wrench
    };
    let multi = counts.len() > 1;
    let phrases: Vec<String> = counts
        .into_iter()
        .map(|(cat, count)| cat.phrase(count, multi, running, known_edit_files))
        .collect();
    let joined = match phrases.as_slice() {
        [only] => only.clone(),
        [a, b] => format!("{a} and {b}"),
        [head @ .., last] => format!("{}, and {last}", head.join(", ")),
        [] => "worked".into(),
    };
    let mut chars = joined.chars();
    let mut summary: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Worked".into(),
    };
    if running {
        summary.push('…');
    }
    (icon, summary)
}

/// One chronological element in a turn's permanently interleaved timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TimelineItem<'a> {
    /// A recording made for the thread, with its file.
    Recording(&'a str, crowbar_protocol::lever::ThreadRecording),
    InspectViewer(&'a str, crowbar_protocol::viewer::Presentation),
    GeneratedImage(&'a GeneratedImageCard),
    ThreadSearch(&'a str, &'a str, &'a str),
    Compaction(&'a Compaction),
    Thought(&'a Thought),
    WorkBurst {
        key: String,
        entries: Vec<WorkEntry<'a>>,
    },
    Prompt {
        message: usize,
        text: &'a str,
    },
    Subagent(&'a Subagent),
    TaskGroup(&'a [TaskSummary]),
    Prose(&'a str),
    Steer(&'a Steer),
    Told(&'a Note),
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
impl LiveFooter<'_> {
    pub(crate) fn has_rows(&self) -> bool {
        self.rows() > 0
    }

    fn shows(&self, act: &Act) -> bool {
        self.act.is_some_and(|shown| shown.id == act.id)
            || self.held.iter().any(|held| held.id == act.id)
            || self.waiting_commands.iter().any(|waiting| waiting.id == act.id)
    }

    pub(crate) fn rows(&self) -> usize {
        usize::from(self.compaction.is_some()) + usize::from(self.thought.is_some()) + usize::from(self.act.is_some())
    }
}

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

fn place_act<'a>(act: &'a Act, pending: &mut Vec<WorkEntry<'a>>, items: &mut Vec<TimelineItem<'a>>) {
    if act.kind == crowbar_protocol::viewer::INSPECT
        && act.state == ActState::Done
        && act.cut_bytes.unwrap_or_default() == 0
        && let Some(presentation) = act.detail.as_deref().and_then(|s| serde_json::from_str(s).ok())
        && crowbar_actions::viewer::validate_presentation(&presentation).is_ok()
    {
        flush_work_entries(pending, items);
        items.push(TimelineItem::InspectViewer(&act.id, presentation));
    } else if let Some(recording) = act.recording() {
        flush_work_entries(pending, items);
        items.push(TimelineItem::Recording(&act.id, recording));
    } else if let Some(card) = &act.generated_image {
        flush_work_entries(pending, items);
        items.push(TimelineItem::GeneratedImage(card));
    } else if act.kind == TOOL_LIST_THREADS
        && act.state == ActState::Done
        && let Some(detail) = act.detail.as_deref().filter(|text| !text.trim().is_empty())
    {
        flush_work_entries(pending, items);
        items.push(TimelineItem::ThreadSearch(&act.id, &act.title, detail));
    } else {
        pending.push(WorkEntry::Act(act));
    }
}

fn flush_work_entries<'a>(pending: &mut Vec<WorkEntry<'a>>, out: &mut Vec<TimelineItem<'a>>) {
    if pending.is_empty() {
        return;
    }
    let first_key = pending.iter().find_map(|entry| match entry {
        WorkEntry::Act(act) => Some(format!("burst:{}", act.id)),
        WorkEntry::Thought(_) => None,
    });
    if let Some(key) = first_key {
        let entries = std::mem::take(pending);
        out.push(TimelineItem::WorkBurst { key, entries });
    } else {
        for entry in pending.drain(..) {
            if let WorkEntry::Thought(thought) = entry {
                out.push(TimelineItem::Thought(thought));
            }
        }
    }
}

impl Turn {
    pub(crate) fn working_in(turns: &[Self]) -> Option<&Self> {
        turns.iter().rev().find(|turn| turn.state == TurnState::Working)
    }

    pub(crate) fn is_background_compaction(&self) -> bool {
        self.from_harness && self.message.trim() == "/compact"
    }

    pub(crate) fn has_agent_activity(&self) -> bool {
        !self.answer.trim().is_empty()
            || !self.acts.is_empty()
            || !self.thoughts.is_empty()
            || !self.compactions.is_empty()
            || !self.notes.is_empty()
            || !self.requests.is_empty()
            || !self.share_requests.is_empty()
            || !self.subagents.is_empty()
            || !self.tasks.is_empty()
            || self.changes.is_some()
    }

    pub(crate) fn has_waiting_ask(&self) -> bool {
        self.requests
            .iter()
            .any(|req| request_view(&self.state, req) == RequestView::Waiting)
            || self
                .share_requests
                .iter()
                .any(|req| share_request_view(&self.state, req) == RequestView::Waiting)
    }

    pub(crate) fn sending_answer(&self) -> bool {
        self.requests
            .iter()
            .any(|r| r.state == RequestState::Waiting && r.sending.is_some())
            || self
                .share_requests
                .iter()
                .any(|r| r.state == RequestState::Waiting && r.sending.is_some())
    }

    pub(crate) fn open_requests_of<'a>(&'a self, subagent: &'a str) -> impl Iterator<Item = &'a Request> {
        self.requests.iter().filter(move |req| {
            req.subagent.as_deref() == Some(subagent)
                && matches!(
                    request_view(&self.state, req),
                    RequestView::Waiting | RequestView::Sending(_)
                )
        })
    }

    fn request_for_act(&self, act: &Act, subagent: Option<&str>) -> Option<&Request> {
        let linked =
            |req: &&Request| req.subagent.as_deref() == subagent && req.act.as_deref() == Some(act.id.as_str());
        let mut requests = self.requests.iter().rev().filter(linked);
        let last = requests.next()?;
        if last.state == RequestState::Waiting {
            return Some(last);
        }
        Some(requests.find(|req| req.state == RequestState::Waiting).unwrap_or(last))
    }

    fn blocked_request(&self, act: &Act, subagent: Option<&str>) -> Option<&Request> {
        self.request_for_act(act, subagent)
            .filter(|req| req.state != RequestState::Answered || req.declined())
    }

    pub(crate) fn preparing_command(&self, act: &Act, subagent: Option<&str>) -> bool {
        act.empty_shell_start() && self.request_for_act(act, subagent).is_none()
    }

    pub(crate) fn unconfirmed_command<'a>(&self, act: &'a Act, subagent: Option<&str>) -> Option<&'a str> {
        if !matches!(act.state, ActState::Pending | ActState::Working) || !act.is_command() {
            return None;
        }
        let allowed = match self.request_for_act(act, subagent) {
            Some(req) => {
                req.state == RequestState::Answered && matches!(req.answer.as_deref(), Some("once" | "always"))
            }
            None => self.mode.as_deref() != Some("ask-first"),
        };
        if act.state == ActState::Working && allowed {
            return None;
        }
        Some(strip_command_prefix(act.title.trim()))
    }

    pub(crate) fn burst_summary(
        &self,
        entries: &[WorkEntry<'_>],
        subagent: Option<&str>,
    ) -> (WorkBurstIcon, String, bool) {
        let mut work = Vec::new();
        let mut blocked = Vec::<(&str, usize)>::new();
        let mut unconfirmed = 0;
        let mut single = (WorkBurstIcon::Wrench, "");
        let mut running = false;
        let working = match subagent {
            None => matches!(self.state, TurnState::Working),
            Some(id) => self.subagents.iter().any(|sub| sub.id == id && sub.state.is_working()),
        };
        for &entry in entries {
            let WorkEntry::Act(act) = entry else { continue };
            if let Some(req) = self.blocked_request(act, subagent) {
                let category = BurstCategory::of(act);
                let (status, label) = match request_view(&self.state, req) {
                    RequestView::Answered(_) if category == BurstCategory::Command => ("declined", "Command declined"),
                    RequestView::Answered(_) => ("declined", "Request declined"),
                    RequestView::Withdrawn => ("withdrawn", "Request withdrawn"),
                    RequestView::Sending(_) => ("sending", "Sending decision…"),
                    RequestView::Waiting if category == BurstCategory::Command => ("waiting", "Command requested"),
                    RequestView::Waiting => ("waiting", "Waiting for you"),
                };
                single = (category.icon(), label);
                if let Some((_, n)) = blocked.iter_mut().find(|(kind, _)| *kind == status) {
                    *n += 1;
                } else {
                    blocked.push((status, 1));
                }
            } else if self.unconfirmed_command(act, subagent).is_some() {
                unconfirmed += 1;
            } else {
                running |= act.state == ActState::Background || working && act.unfinished();
                work.push(entry);
            }
        }
        let (icon, mut summary) = if work.is_empty() && (unconfirmed > 0 || !blocked.is_empty()) {
            if blocked.is_empty() {
                let label = if unconfirmed == 1 {
                    "Command".into()
                } else {
                    format!("{unconfirmed} commands")
                };
                return (WorkBurstIcon::Terminal, label, false);
            }
            if unconfirmed == 0 && matches!(blocked.as_slice(), [(_, 1)]) {
                return (single.0, single.1.into(), false);
            }
            (WorkBurstIcon::Wrench, String::new())
        } else {
            format_work_burst_summary(&work, running)
        };
        if unconfirmed > 0 {
            blocked.push((
                if unconfirmed == 1 {
                    "other command"
                } else {
                    "other commands"
                },
                unconfirmed,
            ));
        }
        for (status, count) in blocked {
            if !summary.is_empty() {
                summary.push_str(" · ");
            }
            let _ = write!(summary, "{count} {status}");
        }
        (icon, summary, running)
    }

    pub(crate) fn act_in_request(&self, request: &Request) -> Option<&Act> {
        let id = request.act.as_deref()?;
        let act = self.acts.iter().find(|a| a.id == id)?;
        if !matches!(act.state, ActState::Pending | ActState::Working)
            || self.blocked_request(act, None) != Some(request)
            || act.next_detail_offset().is_some()
            || act
                .detail
                .as_deref()
                .is_some_and(|detail| !request.covers_act_detail(detail))
        {
            return None;
        }
        if act.is_command() && !act.empty_shell_start() {
            let command = strip_command_prefix(act.title.trim());
            if command.is_empty() || (command != request.detail.trim() && command != request.title.trim()) {
                return None;
            }
        }
        Some(act)
    }

    pub(crate) fn approval_label(&self, act: &Act, subagent: Option<&str>) -> Option<String> {
        let request = self.blocked_request(act, subagent)?;
        let label = match request_view(&self.state, request) {
            RequestView::Waiting if act.empty_shell_start() => "Command requested".into(),
            RequestView::Waiting if act.is_command() => {
                format!("Wants to run {}", strip_command_prefix(act.title.trim()))
            }
            RequestView::Waiting => format!("{} requested", act.display_kind_label()),
            RequestView::Sending(_) => "Sending decision…".into(),
            RequestView::Withdrawn => "Request withdrawn".into(),
            RequestView::Answered(_) => "Request declined".into(),
        };
        Some(label)
    }

    fn command_in_waiting_bar(&self, act: &Act) -> bool {
        if !act.is_waiting_command() || self.blocked_request(act, None).is_some() {
            return false;
        }
        let Some(command) = self.unconfirmed_command(act, None) else {
            return true;
        };
        act.state == ActState::Working
            && act.detail.as_deref().is_some_and(|detail| {
                let text = detail.trim();
                !text.is_empty() && text != command && text != act.title.trim()
            })
    }

    pub(crate) fn next_local_seq(&self) -> u64 {
        let max_act = self.acts.iter().filter_map(|a| a.seq).max().unwrap_or(0);
        let max_thought = self.thoughts.iter().filter_map(|t| t.seq).max().unwrap_or(0);
        let max_comp = self.compactions.iter().filter_map(|c| c.seq).max().unwrap_or(0);
        let max_sub = self.subagents.iter().filter_map(|s| s.seq).max().unwrap_or(0);
        let max_task = self.tasks.iter().filter_map(|t| t.seq).max().unwrap_or(0);
        let max_steer = self.steered.iter().filter_map(|s| s.seq).max().unwrap_or(0);
        let max_told = self
            .notes
            .iter()
            .filter_map(|n| n.told)
            .map(|t| t.order)
            .max()
            .unwrap_or(0);
        max_act
            .max(max_thought)
            .max(max_comp)
            .max(max_sub)
            .max(max_task)
            .max(max_steer)
            .max(max_told)
            .saturating_add(1)
    }

    pub(crate) fn append_thought_slice(&mut self, part: crowbar_protocol::lever::TextSliceWire) -> bool {
        let Some(thought_id) = part.thought.as_deref() else {
            return false;
        };
        self.thoughts
            .iter_mut()
            .find(|t| t.id == thought_id)
            .is_some_and(|t| t.append_slice(part))
    }

    pub(crate) fn append_act_slice(&mut self, part: crowbar_protocol::lever::TextSliceWire) -> bool {
        let Some(act_id) = part.act.as_deref() else {
            return false;
        };
        if let Some(sub_id) = part.subagent.as_deref() {
            self.subagents
                .iter_mut()
                .find(|s| s.id == sub_id)
                .and_then(|s| s.acts.iter_mut().find(|a| a.id == act_id))
                .is_some_and(|a| a.append_detail_slice(part))
        } else {
            self.acts
                .iter_mut()
                .find(|a| a.id == act_id)
                .is_some_and(|a| a.append_detail_slice(part))
        }
    }

    pub(crate) fn has_yet_to_read(&self, steer: &Steer) -> bool {
        let Some(taken) = steer.seq else {
            return false;
        };
        let after = |seq: Option<u64>| seq.is_none_or(|seq| seq > taken);
        self.state == TurnState::Working
            && steer.at >= self.answer_bytes()
            && self.acts.iter().any(|act| {
                matches!(act.state, ActState::Pending | ActState::Working) && act.seq.is_some_and(|seq| seq < taken)
            })
            && !self.acts.iter().any(|act| after(act.seq))
            && !self.thoughts.iter().any(|thought| after(thought.seq))
            && !self.subagents.iter().any(|subagent| after(subagent.seq))
    }

    /// Chronologically interleaved timeline of compactions, standalone reasoning,
    /// grouped work bursts, inline agents, assistant prose, and user steers.
    pub(crate) fn timeline(&self) -> Vec<TimelineItem<'_>> {
        self.timeline_settled(None, None)
    }

    /// Active in-turn waiting/background commands that surface in the unified
    /// `Waiting` row.
    pub(crate) fn waiting_commands(&self) -> Vec<&Act> {
        if !matches!(self.state, TurnState::Working) {
            return Vec::new();
        }
        self.acts.iter().filter(|a| self.command_in_waiting_bar(a)).collect()
    }

    /// Live active-turn footer elements for a working turn (below settled prose,
    /// collapsed earlier bursts, and inline agent rows).
    pub(crate) fn live_footer(&self) -> Option<LiveFooter<'_>> {
        self.live_footer_without(|_| false)
    }

    pub(crate) fn live_footer_without(&self, hold: impl Fn(&Act) -> bool) -> Option<LiveFooter<'_>> {
        if !matches!(self.state, TurnState::Working) || self.is_background_compaction() {
            return None;
        }
        let live_compaction = self
            .compactions
            .iter()
            .rev()
            .find(|c| matches!(c.state, crowbar_protocol::lever::CompactionState::InProgress));

        let (held, shown) = self.live_acts(&self.acts, None, self.answer_bytes(), hold);

        let waiting_commands = self.waiting_commands();

        let answer_len = self.answer_bytes();
        let last_steer_at = self.steered.iter().map(|s| s.at).max().unwrap_or(0);
        let trailing_offset = answer_len.max(last_steer_at);
        let live_thought = self.thoughts.last().filter(|thought| {
            let at_ok = match thought.at {
                Some(at) => at >= trailing_offset,
                None => trailing_offset == 0 && self.answer.trim().is_empty(),
            };
            if !at_ok {
                return false;
            }
            let Some(thought_seq) = thought.seq else {
                return true;
            };
            let thought_at = thought.at.unwrap_or(0);
            let settled_act_after = self.acts.iter().any(|a| {
                matches!(a.state, ActState::Done | ActState::Stopped | ActState::Failed)
                    && a.at.unwrap_or(0) >= thought_at
                    && a.seq.is_some_and(|seq| seq > thought_seq)
            });
            let settled_compaction_after = self.compactions.iter().any(|c| {
                !matches!(c.state, crowbar_protocol::lever::CompactionState::InProgress)
                    && c.at.unwrap_or(0) >= thought_at
                    && c.seq.is_some_and(|seq| seq > thought_seq)
            });
            let subagent_after = self
                .subagents
                .iter()
                .any(|s| s.at.unwrap_or(0) >= thought_at && s.seq.is_some_and(|seq| seq > thought_seq));
            let task_after = self.tasks.iter().any(|t| {
                t.at.and_then(|v| usize::try_from(v).ok()).unwrap_or(answer_len) >= thought_at
                    && t.seq.is_some_and(|seq| seq > thought_seq)
            });
            !settled_act_after && !settled_compaction_after && !subagent_after && !task_after
        });

        Some(LiveFooter {
            compaction: live_compaction,
            thought: live_thought,
            act: shown.first().copied(),
            held,
            waiting_commands,
        })
    }

    fn live_acts<'a>(
        &self,
        acts: &'a [Act],
        subagent: Option<&str>,
        answered: usize,
        hold: impl Fn(&Act) -> bool,
    ) -> (Vec<&'a Act>, Vec<&'a Act>) {
        let newest = acts.last().map(|act| act.id.as_str());
        acts.iter()
            .rev()
            .filter(|act| {
                act.unfinished()
                    && (!self.preparing_command(act, subagent)
                        || (newest == Some(act.id.as_str()) && act.at.unwrap_or(0) >= answered))
                    && (subagent.is_some() || !self.command_in_waiting_bar(act))
            })
            .partition(|act| hold(act))
    }

    pub(crate) fn split_unconfirmed<'t, 'a>(
        &self,
        timeline: &'t [TimelineItem<'a>],
        latest: Option<&Act>,
        subagent: Option<&str>,
    ) -> (&'t [TimelineItem<'a>], Option<(&'t str, &'t [WorkEntry<'a>])>) {
        let unconfirmed = |act: &Act| self.unconfirmed_command(act, subagent).is_some();
        if let (Some((TimelineItem::WorkBurst { key, entries }, earlier)), Some(latest)) =
            (timeline.split_last(), latest.filter(|act| unconfirmed(act)))
            && entries
                .iter()
                .all(|entry| matches!(entry, WorkEntry::Act(act) if act.at == latest.at && unconfirmed(act)))
        {
            (earlier, Some((key, entries)))
        } else {
            (timeline, None)
        }
    }

    fn subagent_rows(&self) -> impl Iterator<Item = (usize, &Subagent, &Subagent)> {
        let mut roots = std::collections::HashMap::new();
        let mut rows = Vec::with_capacity(self.subagents.len());
        for (index, sub) in self.subagents.iter().enumerate() {
            let root = sub
                .parent
                .as_deref()
                .and_then(|parent| roots.get(parent))
                .copied()
                .unwrap_or(index);
            roots.insert(sub.id.as_str(), root);
            rows.push((root, sub));
        }
        rows.sort_by_key(|(root, _)| *root);
        rows.into_iter()
            .enumerate()
            .map(move |(index, (root, sub))| (index, sub, &self.subagents[root]))
    }

    pub(crate) fn timeline_settled(
        &self,
        live: Option<&LiveFooter<'_>>,
        requested: Option<&Act>,
    ) -> Vec<TimelineItem<'_>> {
        let exclude_compaction_id = live.and_then(|f| f.compaction.map(|c| c.id.as_str()));
        let exclude_thought_id = live.and_then(|f| f.thought.map(|t| t.id.as_str()));
        let exclude_act = |act: &Act| {
            self.preparing_command(act, None)
                || live.is_some_and(|f| f.shows(act) || requested.is_some_and(|a| a.id == act.id && a.is_command()))
        };
        let task_groups: Vec<&[TaskSummary]> = self.tasks.chunk_by(|a, b| a.group == b.group).collect();

        let placeless = self.acts.iter().all(|a| a.at.is_none())
            && self.thoughts.iter().all(|t| t.at.is_none())
            && self.compactions.iter().all(|c| c.at.is_none())
            && self.subagents.iter().all(|s| s.at.is_none())
            && self.tasks.iter().all(|t| t.at.is_none())
            && self.notes.iter().all(|n| n.told.is_none());

        let mut items = Vec::new();
        let mut pending: Vec<WorkEntry<'_>> = Vec::new();

        if placeless {
            enum PlacelessWork<'a> {
                Compaction(&'a Compaction),
                Thought(&'a Thought),
                Act(&'a Act),
                Subagent(&'a Subagent),
            }
            let mut work: Vec<(u64, u8, usize, PlacelessWork<'_>)> = Vec::new();
            for (idx, c) in self.compactions.iter().enumerate() {
                if exclude_compaction_id == Some(c.id.as_str()) {
                    continue;
                }
                work.push((c.seq.unwrap_or(u64::MAX), 0, idx, PlacelessWork::Compaction(c)));
            }
            for (idx, t) in self.thoughts.iter().enumerate() {
                if exclude_thought_id == Some(t.id.as_str()) {
                    continue;
                }
                work.push((t.seq.unwrap_or(u64::MAX), 1, idx, PlacelessWork::Thought(t)));
            }
            for (idx, a) in self.acts.iter().enumerate() {
                if exclude_act(a) {
                    continue;
                }
                work.push((a.seq.unwrap_or(u64::MAX), 2, idx, PlacelessWork::Act(a)));
            }
            for (idx, s, root) in self.subagent_rows() {
                work.push((root.seq.unwrap_or(u64::MAX), 3, idx, PlacelessWork::Subagent(s)));
            }
            work.sort_by_key(|(seq, rank, idx, _)| (*seq, *rank, *idx));
            for (_, _, _, entry) in work {
                match entry {
                    PlacelessWork::Compaction(c) => {
                        flush_work_entries(&mut pending, &mut items);
                        items.push(TimelineItem::Compaction(c));
                    }
                    PlacelessWork::Thought(t) => pending.push(WorkEntry::Thought(t)),
                    PlacelessWork::Act(a) => place_act(a, &mut pending, &mut items),
                    PlacelessWork::Subagent(s) => {
                        flush_work_entries(&mut pending, &mut items);
                        items.push(TimelineItem::Subagent(s));
                    }
                }
            }
            flush_work_entries(&mut pending, &mut items);
            for part in self.answer_parts() {
                match part {
                    AnswerPart::Text(text) => {
                        if let Some(prose) = words(text) {
                            items.push(TimelineItem::Prose(prose));
                        }
                    }
                    AnswerPart::Steered(steer) => items.push(TimelineItem::Steer(steer)),
                }
            }
            for group in task_groups {
                items.push(TimelineItem::TaskGroup(group));
            }
            return items;
        }

        enum Positioned<'a> {
            Compaction(&'a Compaction),
            Thought(&'a Thought),
            Act(&'a Act),
            Subagent(&'a Subagent),
            TaskGroup(&'a [TaskSummary]),
            Steer(&'a Steer),
            Told(&'a Note),
        }

        type EventKey = (usize, u8, u64, u8, usize);
        let mut events: Vec<(EventKey, Positioned<'_>)> = Vec::new();
        let mut max_work_at = 0usize;

        let mut prev = 0usize;
        for (idx, c) in self.compactions.iter().enumerate() {
            let at = c.at.unwrap_or(prev);
            prev = prev.max(at);
            max_work_at = max_work_at.max(prev);
            if exclude_compaction_id == Some(c.id.as_str()) {
                continue;
            }
            events.push(((prev, 0, c.seq.unwrap_or(u64::MAX), 0, idx), Positioned::Compaction(c)));
        }
        prev = 0;
        for (idx, t) in self.thoughts.iter().enumerate() {
            let at = t.at.unwrap_or(prev);
            prev = prev.max(at);
            max_work_at = max_work_at.max(prev);
            if exclude_thought_id == Some(t.id.as_str()) {
                continue;
            }
            events.push(((prev, 0, t.seq.unwrap_or(u64::MAX), 1, idx), Positioned::Thought(t)));
        }
        prev = 0;
        for (idx, a) in self.acts.iter().enumerate() {
            let at = a.at.unwrap_or(prev);
            prev = prev.max(at);
            max_work_at = max_work_at.max(prev);
            if exclude_act(a) {
                continue;
            }
            events.push(((prev, 0, a.seq.unwrap_or(u64::MAX), 2, idx), Positioned::Act(a)));
        }
        prev = max_work_at;
        for (idx, s, root) in self.subagent_rows() {
            let at = root.at.unwrap_or(prev);
            prev = prev.max(at);
            events.push(((at, 0, root.seq.unwrap_or(u64::MAX), 3, idx), Positioned::Subagent(s)));
        }
        let end_at = self.answer_bytes();
        for (idx, group) in task_groups.into_iter().enumerate() {
            let at = group
                .iter()
                .filter_map(|t| t.at)
                .next()
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(end_at);
            let seq = group.iter().filter_map(|t| t.seq).min().unwrap_or(u64::MAX);
            events.push(((at, 0, seq, 4, idx), Positioned::TaskGroup(group)));
        }
        prev = 0;
        for (idx, s) in self.steered.iter().enumerate() {
            let at = s.at.max(prev);
            prev = at;
            let key = match s.seq {
                Some(seq) => (at, 0, seq, 5, idx),
                None => (at, 1, u64::MAX, 5, idx),
            };
            events.push((key, Positioned::Steer(s)));
        }
        for (idx, note) in self.notes.iter().enumerate() {
            if let Some(place) = note.told {
                let at = usize::try_from(place.at).unwrap_or(end_at);
                events.push(((at, 0, place.order, 6, idx), Positioned::Told(note)));
            }
        }
        events.sort_by_key(|(key, _)| *key);

        let whole = self.answer.as_str();
        let mut from = 0usize;
        for ((raw_at, _, _, _, _), event) in events {
            let at = self.display_offset(from, raw_at).max(from).min(whole.len());
            if at > from
                && let Some(prose) = words(&whole[from..at])
            {
                flush_work_entries(&mut pending, &mut items);
                items.push(TimelineItem::Prose(prose));
            }
            from = at;
            match event {
                Positioned::Compaction(c) => {
                    flush_work_entries(&mut pending, &mut items);
                    items.push(TimelineItem::Compaction(c));
                }
                Positioned::Thought(t) => pending.push(WorkEntry::Thought(t)),
                Positioned::Act(a) => place_act(a, &mut pending, &mut items),
                Positioned::Subagent(s) => {
                    flush_work_entries(&mut pending, &mut items);
                    items.push(TimelineItem::Subagent(s));
                }
                Positioned::TaskGroup(group) => {
                    flush_work_entries(&mut pending, &mut items);
                    items.push(TimelineItem::TaskGroup(group));
                }
                Positioned::Steer(s) => {
                    flush_work_entries(&mut pending, &mut items);
                    items.push(TimelineItem::Steer(s));
                }
                Positioned::Told(note) => {
                    flush_work_entries(&mut pending, &mut items);
                    items.push(TimelineItem::Told(note));
                }
            }
        }
        flush_work_entries(&mut pending, &mut items);
        if from < whole.len()
            && let Some(prose) = words(&whole[from..])
        {
            items.push(TimelineItem::Prose(prose));
        }
        items
    }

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

    pub(crate) fn next_message_offset(&self) -> Option<u64> {
        let bytes = self.cut_message?;
        let offset = self.message.strip_suffix('…')?.len() as u64;
        (offset < bytes).then_some(offset)
    }

    pub(crate) fn append_message(&mut self, part: crowbar_protocol::lever::TextSliceWire) -> bool {
        if self.cut_message != Some(part.bytes)
            || self.next_message_offset() != Some(part.offset)
            || part.slice.is_empty()
            || part.slice.len() as u64 > part.bytes.saturating_sub(part.offset)
        {
            return false;
        }
        self.message.pop();
        self.message.push_str(&part.slice);
        if self.message.len() as u64 == part.bytes {
            self.cut_message = None;
        } else {
            self.message.push('…');
        }
        true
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
    /// A turn none of whose acts has a place, as one read from the harness's
    /// own history, has its acts as its work and every word as its answer.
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
/// Terminal turns never leave an unfinished act highlighted as `Working` or
/// `Pending`. One in the background runs on after its turn and says so.
pub(crate) fn act_display_status(turn_state: &TurnState, act: &Act) -> ActDisplay {
    let tone_for = |state: ActState| match state {
        ActState::Working | ActState::Background => ActTone::Active,
        ActState::Failed => ActTone::Failed,
        ActState::Pending | ActState::Done | ActState::Stopped => ActTone::Muted,
    };
    match turn_state {
        _ if act.state == ActState::Background => ActDisplay {
            label: act.state.label(),
            tone: tone_for(act.state),
        },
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

const FIRST_LINES: usize = 12;
const FIRST_CHARS: usize = 800;
const LONG_WORD: usize = 100;

pub(crate) fn brief_start(raw: &str) -> Option<String> {
    let text = raw.trim();
    let line_end = text.match_indices('\n').nth(FIRST_LINES - 1).map(|(at, _)| at);
    let limit = text.char_indices().nth(FIRST_CHARS).map(|(at, _)| at);
    if let Some(limit) = limit.filter(|limit| line_end.is_none_or(|end| *limit < end)) {
        let gap = text[..limit]
            .char_indices()
            .rev()
            .take(LONG_WORD)
            .find(|(_, c)| c.is_whitespace())
            .map(|(at, _)| at);
        let end = gap.or_else(|| address_across(text, limit)).unwrap_or(limit);
        return Some(format!("{} …", text[..end].trim_end()));
    }
    line_end.map(|end| format!("{}\n…", text[..end].trim_end()))
}

fn address_across(text: &str, at: usize) -> Option<usize> {
    let ends = |c: char| !c.is_ascii_graphic() || matches!(c, '"' | '<' | '>');
    if text[at..].starts_with(ends) {
        return None;
    }
    let ended = |address: &str| {
        let mut open = 0_usize;
        address.chars().any(|c| match c {
            '(' => {
                open += 1;
                false
            }
            ')' if open > 0 => {
                open -= 1;
                false
            }
            c => c == ')' || ends(c),
        })
    };
    text.match_indices("://")
        .map(|(mark, _)| {
            let letters = text[..mark].bytes().rev().take(LONG_WORD);
            let scheme = letters.take_while(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b));
            (mark - scheme.count(), mark)
        })
        .take_while(|(scheme, _)| *scheme < at)
        .find(|(_, mark)| !ended(text.get(*mark..at).unwrap_or_default()))
        .map(|(scheme, _)| scheme)
}

/// Truncates long act detail output to a bounded number of lines and characters.
pub(crate) fn format_act_detail(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut out = String::new();
    let mut truncated = false;
    for (idx, line) in trimmed.lines().enumerate() {
        if idx >= FIRST_LINES {
            truncated = true;
            break;
        }
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    if out.chars().count() > FIRST_CHARS {
        out = out.chars().take(FIRST_CHARS).collect();
        truncated = true;
    }
    if truncated {
        out.push('…');
    }
    out
}

/// A request waits as long as Lever says it does, after its turn ended too:
/// a harness may ask after a turn, and the request waits on it all the same.
/// On an interrupted turn only a private form still held by Lever can wait.
pub(crate) fn request_view(turn_state: &TurnState, request: &Request) -> RequestView {
    match request.state {
        RequestState::Answered => RequestView::Answered(
            request
                .answer
                .as_deref()
                .map_or_else(|| "Answered".into(), |a| request.answer_name(a)),
        ),
        RequestState::Withdrawn => RequestView::Withdrawn,
        RequestState::Waiting
            if matches!(turn_state, TurnState::Interrupted) && !(request.private() && request.secret.is_some()) =>
        {
            RequestView::Withdrawn
        }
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
            Some(answer) => RequestView::Sending(request.sending_label(answer).to_string()),
            None => RequestView::Waiting,
        },
    }
}

impl Compaction {
    /// Elapsed label while compaction is in progress: `"Compacting for <elapsed>"`
    /// when `started` is known and positive elapsed time has passed, else `"Compacting…"`.
    pub(crate) fn label(&self, now: i64) -> String {
        match self.started.map(|s| now.saturating_sub(s)).filter(|&secs| secs > 0) {
            Some(secs) => format!("Compacting for {}", format_elapsed(secs)),
            None => "Compacting…".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveFooter<'a> {
    /// Active compaction shown in the live bottom footer of a working turn.
    pub(crate) compaction: Option<&'a Compaction>,
    pub(crate) thought: Option<&'a Thought>,
    pub(crate) act: Option<&'a Act>,
    pub(crate) held: Vec<&'a Act>,
    pub(crate) waiting_commands: Vec<&'a Act>,
}

pub(crate) fn waiting_command_matches(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let command = strip_command_prefix(trimmed);
    let unwrapped = unwrap_shell_command(command);
    if unwrapped.ends_with('&') && !unwrapped.ends_with("&&") && !unwrapped.ends_with(">&") {
        return true;
    }
    for segment in unwrapped.split([';', '|', '&']) {
        let mut tokens = segment.split_whitespace().peekable();
        while let Some(tok) = tokens.peek().copied() {
            let unquoted = tok.trim_matches(['"', '\'']);
            if unquoted.eq_ignore_ascii_case("env")
                || unquoted.eq_ignore_ascii_case("nohup")
                || unquoted.eq_ignore_ascii_case("exec")
                || (unquoted.contains('=') && !unquoted.starts_with('-'))
            {
                tokens.next();
            } else {
                break;
            }
        }
        let Some(head) = tokens.next() else {
            continue;
        };
        let bin = head.rsplit('/').next().unwrap_or(head).trim_matches(['"', '\'']);
        if segment_is_waiting(bin, tokens) {
            return true;
        }
    }
    false
}

fn strip_command_prefix(raw: &str) -> &str {
    for prefix in ["running ", "run "] {
        if raw
            .as_bytes()
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
        {
            return raw[prefix.len()..].trim();
        }
    }
    raw
}

fn unwrap_shell_command(command: &str) -> &str {
    let mut rest = command.trim();
    loop {
        let Some((word, after)) = split_first_word(rest) else {
            return command;
        };
        if word.eq_ignore_ascii_case("env")
            || word.eq_ignore_ascii_case("nohup")
            || word.eq_ignore_ascii_case("exec")
            || (word.contains('=') && !word.starts_with('-'))
        {
            rest = after;
            continue;
        }
        let bin = word.rsplit('/').next().unwrap_or(word);
        if bin.eq_ignore_ascii_case("sh") || bin.eq_ignore_ascii_case("bash") || bin.eq_ignore_ascii_case("zsh") {
            let mut body = after;
            while let Some((flag, tail)) = split_first_word(body) {
                if flag.starts_with('-') {
                    body = tail;
                } else {
                    break;
                }
            }
            let body = body.trim();
            if body.len() >= 2
                && ((body.starts_with('\'') && body.ends_with('\'')) || (body.starts_with('"') && body.ends_with('"')))
            {
                return body[1..body.len() - 1].trim();
            }
            if !body.is_empty() {
                return body;
            }
        }
        return command;
    }
}

fn split_first_word(s: &str) -> Option<(&str, &str)> {
    let trimmed = s.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.find(char::is_whitespace) {
        Some(ix) => Some((&trimmed[..ix], trimmed[ix..].trim_start())),
        None => Some((trimmed, "")),
    }
}

fn segment_is_waiting<'a>(bin: &str, mut rest: impl Iterator<Item = &'a str>) -> bool {
    let bin = bin.to_ascii_lowercase();
    match bin.as_str() {
        "sleep" | "watch" | "wait" | "monitor" => true,
        "tail" => rest.any(|arg| {
            let arg = arg.trim_matches(['"', '\'']);
            arg == "-f"
                || arg == "-F"
                || arg == "--follow"
                || arg.starts_with("--follow=")
                || (arg.starts_with('-') && !arg.starts_with("--") && (arg.contains('f') || arg.contains('F')))
        }),
        "journalctl" => rest.any(|arg| {
            let arg = arg.trim_matches(['"', '\'']);
            arg == "-f" || arg == "--follow"
        }),
        "docker" | "podman" => {
            let args: Vec<&str> = rest.map(|a| a.trim_matches(['"', '\''])).collect();
            args.contains(&"logs") && (args.contains(&"-f") || args.contains(&"--follow"))
        }
        "kubectl" => {
            let args: Vec<&str> = rest.map(|a| a.trim_matches(['"', '\''])).collect();
            (args.contains(&"logs") && (args.contains(&"-f") || args.contains(&"--follow")))
                || ((args.contains(&"get") || args.contains(&"rollout"))
                    && (args.contains(&"--watch") || args.contains(&"-w")))
        }
        "gh" => {
            let args: Vec<&str> = rest.map(|a| a.trim_matches(['"', '\''])).collect();
            args.contains(&"watch") || args.contains(&"--watch")
        }
        _ => false,
    }
}
