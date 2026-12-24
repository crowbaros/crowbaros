// SPDX-License-Identifier: MIT
//! The Agent domain module: Lever surface-socket types, wire codec, transport
//! adapter, core `AgentState`, the in-process MVU `AgentController`, and the
//! commands of the Agent's surface.

pub(crate) mod controller;
pub(crate) mod quote_place;
pub(crate) mod slash;
pub(crate) mod state;
pub(crate) mod transport;
pub(crate) mod types;
mod view;
pub(crate) mod wire;

#[cfg(test)]
mod controller_tests;
#[cfg(test)]
pub(crate) use controller_tests::connected_controller;
#[cfg(test)]
mod tests;

pub(crate) use controller::{
    AgentController, AgentEffect, AgentIntent, AgentRenderSnapshot, ClipboardShareMode, CopyWhat, DraftIntake,
    FocusTarget, GuidanceRead, IntakeContext, PendingAskKind, PendingAskSnapshot, PendingQuestionSnapshot, QuoteSource,
    QuoteTarget, ReadingPlace, ReviewTarget, RootOp, ShareGrant, ShareMenuKind, ShareScope, ShowGuidance,
    SkippedAtLimit, StagedDocument, StagedImage, StagedQuote, ThreadAction, UnsentThreadDraft, VisualShareMode,
    VisualShareTarget, WINDOW_APP_ID, YoloDuration, display_folder_path, validate_project_form,
};
pub(crate) use state::{AgentState, InstanceUnusable, ShownSwitch};
pub(crate) use transport::{CommandSender, start_from_env};
pub(crate) use types::{
    Act, ActTone, ActionField, ActionRequest, AgentEvent, AnswerPart, ControlBounds, DetailLine,
    DocumentAttachmentWire, ImageAttachmentWire, LiveCompaction, LiveFooter, MAX_SEND_IMAGES, Mark, PendingMoveWire,
    Provider, Request, RequestView, RootSign, ShareAudit, ShareRequest, Subagent, SubagentState, Thought,
    ThreadMoveWire, TimelineItem, Turn, TurnState, WorkEntry, WorkPart, act_display_status,
    compaction_state_for_legacy_act, compaction_state_for_turn, compaction_state_label, format_act_detail,
    format_elapsed, format_finished_time, format_share_audit_line, format_shares_summary,
    fullscreen_mark_overlay_output, mode_name, providers, request_detail_lines, request_view, share_request_view,
    single_line_excerpt, unix_now,
};
pub(crate) use view::AgentViewSnapshot;
