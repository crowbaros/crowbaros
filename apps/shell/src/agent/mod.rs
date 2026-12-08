// SPDX-License-Identifier: MIT
//! The Agent domain module: Lever surface-socket types, wire codec, transport
//! adapter, core `AgentState`, and the in-process MVU `AgentController`.

pub mod controller;
pub mod state;
pub mod transport;
pub mod types;
pub mod wire;

#[cfg(test)]
mod controller_tests;
#[cfg(test)]
mod tests;

pub use controller::{
    AgentController, AgentEffect, AgentIntent, AgentRenderSnapshot, ClipboardShareMode, CopyWhat, FocusTarget,
    PendingAskKind, PendingAskSnapshot, PendingQuestionSnapshot, RootOp, ShareGrant, ShareMenuKind, ShareScope,
    ThreadAction, VisualShareMode, VisualShareTarget, display_folder_path, join_project_place, validate_project_form,
};
pub use state::AgentState;
pub use transport::{CommandSender, start_from_env};
pub use types::{
    Act, ActTone, ActionField, ActionRequest, AgentEvent, AgentViewSnapshot, AnswerPart, ControlBounds, DEFAULT_MODES,
    DetailLine, Mark, Provider, Request, RequestView, RootSign, ShareAudit, ShareRequest, Subagent, SubagentState,
    Turn, TurnState, WorkPart, act_display_status, action_request, format_act_detail, format_context_summary,
    format_elapsed, format_share_audit_line, format_shares_summary, fullscreen_mark_overlay_output, mode_name,
    providers, request_detail_lines, request_view, share_request_view, unix_now,
};
