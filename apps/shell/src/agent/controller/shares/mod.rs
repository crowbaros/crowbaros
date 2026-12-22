// SPDX-License-Identifier: MIT
use std::collections::{HashMap, HashSet};

use super::desktop::Desktop;
use super::types::{
    AgentEffect, ClipboardShareMode, FocusTarget, ShareGrant, ShareKind, ShareMenuKind, ShareScope, VisualShareMode,
    VisualShareTarget,
};
use crate::agent::state::AgentState;
use crate::agent::types::{SendShare, ShareRequest};
use crate::compositor::ShareAllowance;
use crowbar_protocol::lever::{SHARE_KIND_RECORD_DISPLAY, SHARE_KIND_RECORD_SOUND, SHARE_KIND_RECORD_WINDOW};

mod ended;
mod holders;
mod picks;
mod send;

#[derive(Debug)]
pub(super) struct Shares {
    /// Which composer Share popover is up, if any.
    share_menu: Option<ShareMenuKind>,
    /// Selected target inside the open Visual Share popover.
    visual_picker_target: Option<VisualShareTarget>,
    /// Clipboard share mode staged on a new thread before its first message is sent.
    new_thread_clipboard: ClipboardShareMode,
    /// Visual share mode staged on a new thread before its first message is sent.
    new_thread_visual: VisualShareMode,
    /// Use share mode staged on a new thread before its first message is sent.
    new_thread_use: VisualShareMode,
    /// Existing threads with a one-shot clipboard share staged for their next send.
    pending_once_clipboard: HashSet<String>,
    /// Existing threads with a one-shot visual share staged for their next send.
    pending_once_visual: HashMap<String, VisualShareTarget>,
    /// Existing threads with a turn-scoped (`once`) use share staged for their next send.
    pending_once_use: HashMap<String, VisualShareTarget>,
    /// Existing threads with an in-flight `GrantShare(clipboard, allowance)` before
    /// Fulcrum's `SharesChanged` event returns, so a quick `Enter` or off-click
    /// stays synchronized with the pending grant.
    pending_clipboard_allowance: HashSet<String>,
    /// Existing threads with an in-flight `GrantShare(window|display, allowance)` before
    /// Fulcrum's `SharesChanged` event returns.
    pending_visual_allowance: HashMap<String, VisualShareTarget>,
    /// Existing threads with an in-flight `GrantShare(use_window|use_display, allowance)` before
    /// Fulcrum's `SharesChanged` event returns.
    pending_use_allowance: HashMap<String, VisualShareTarget>,
    /// Existing threads whose newly enabled clipboard Allowance should attach once on the next send.
    clipboard_attach_on_next_send: HashSet<String>,
    /// Existing threads whose newly enabled visual Allowance should attach once on the next send.
    visual_attach_on_next_send: HashMap<String, VisualShareTarget>,
    /// Existing threads whose newly enabled use Allowance should attach once on the next send.
    use_attach_on_next_send: HashMap<String, VisualShareTarget>,
    /// Monotonic counter for new-thread `pending:<hex>` share keys.
    pending_share_seq: u64,
    /// New-thread pending shares waiting for Lever's `Sent { thread }`.
    pending_new_thread_shares: Option<PendingNewThreadShares>,
    /// Existing-thread one-shot grants (paired with their single-use token)
    /// awaiting Lever's `Sent` reply so a rejected send revokes only those
    /// exact unused tokens in Fulcrum.
    pending_once_sends: Vec<(AllowanceKey, Option<String>)>,
    /// An existing thread's attach-on-next-send flags as they stood when the
    /// send awaiting Lever's `Sent` began, so a send that never reached Lever
    /// can attach its Allowances again.
    unsent_attach: Option<UnsentAttach>,
    /// Active and provisional Allowance holders per `(thread, kind, target)`.
    allowance_holders: HashMap<AllowanceKey, HashSet<AllowanceHolder>>,
    /// Keys where a failed Share card deferred revoking its Allowance because
    /// another provisional holder was still in flight; if that holder later
    /// fails and leaves zero holders, the orphaned Allowance is revoked.
    orphaned_allowances: HashSet<AllowanceKey>,
    /// In-flight Share card answers keyed by exact `request_id`:
    /// what each gives, and whether as an Allowance.
    pending_share_answers: HashMap<String, (Vec<AllowanceKey>, bool)>,
}

impl Shares {
    pub(super) fn new() -> Self {
        Self {
            share_menu: None,
            visual_picker_target: None,
            new_thread_clipboard: ClipboardShareMode::Off,
            new_thread_visual: VisualShareMode::Off,
            new_thread_use: VisualShareMode::Off,
            pending_once_clipboard: HashSet::new(),
            pending_once_visual: HashMap::new(),
            pending_once_use: HashMap::new(),
            pending_clipboard_allowance: HashSet::new(),
            pending_visual_allowance: HashMap::new(),
            pending_use_allowance: HashMap::new(),
            clipboard_attach_on_next_send: HashSet::new(),
            visual_attach_on_next_send: HashMap::new(),
            use_attach_on_next_send: HashMap::new(),
            pending_share_seq: 0,
            pending_new_thread_shares: None,
            pending_once_sends: Vec::new(),
            unsent_attach: None,
            allowance_holders: HashMap::new(),
            orphaned_allowances: HashSet::new(),
            pending_share_answers: HashMap::new(),
        }
    }

    pub(super) fn share_menu(&self) -> Option<ShareMenuKind> {
        self.share_menu
    }

    pub(super) fn share_menu_open(&self) -> bool {
        self.share_menu.is_some()
    }

    pub(super) fn close_share_menu(&mut self) {
        self.share_menu = None;
        self.visual_picker_target = None;
    }

    pub(super) fn close_share_menu_keeping_its_target(&mut self) {
        self.share_menu = None;
    }

    pub(super) fn clear_new_thread_shares(&mut self) {
        self.new_thread_clipboard = ClipboardShareMode::Off;
        self.new_thread_visual = VisualShareMode::Off;
        self.new_thread_use = VisualShareMode::Off;
    }

    /// Active clipboard share mode for the currently open thread (or new thread).
    pub(super) fn current_clipboard_share(&self, state: &AgentState) -> ClipboardShareMode {
        match state.thread() {
            Some(tid) => {
                if state.has_clipboard_allowance(tid) || self.pending_clipboard_allowance.contains(tid) {
                    ClipboardShareMode::Allowance
                } else if self.pending_once_clipboard.contains(tid) {
                    ClipboardShareMode::Once
                } else {
                    ClipboardShareMode::Off
                }
            }
            None => self.new_thread_clipboard,
        }
    }

    /// Active visual (Window or Display) share mode for the currently open thread (or new thread).
    pub(super) fn current_visual_share(&self, state: &AgentState) -> VisualShareMode {
        match state.thread() {
            Some(tid) => {
                if let Some(target) = self.pending_visual_allowance.get(tid) {
                    VisualShareMode::Allowance(target.clone())
                } else if let Some((kind, target)) = state.visual_allowance(tid)
                    && let Some(parsed) = VisualShareTarget::from_kind_target(&kind, target)
                {
                    VisualShareMode::Allowance(parsed)
                } else if let Some(target) = self.pending_once_visual.get(tid) {
                    VisualShareMode::Once(target.clone())
                } else {
                    VisualShareMode::Off
                }
            }
            None => self.new_thread_visual.clone(),
        }
    }

    /// All live (or in-flight) visual Allowances on the currently open thread.
    pub(super) fn active_visual_allowances(&self, state: &AgentState) -> Vec<VisualShareTarget> {
        match state.thread() {
            Some(tid) => {
                let mut out: Vec<VisualShareTarget> = state
                    .visual_allowances(tid)
                    .into_iter()
                    .filter_map(|(k, t)| VisualShareTarget::from_kind_target(&k, t))
                    .collect();
                if let Some(pending) = self.pending_visual_allowance.get(tid)
                    && !out.contains(pending)
                {
                    out.insert(0, pending.clone());
                }
                out
            }
            None => match &self.new_thread_visual {
                VisualShareMode::Allowance(target) => vec![target.clone()],
                _ => Vec::new(),
            },
        }
    }

    /// Staged or active use share mode for the currently open thread (or new thread).
    pub(super) fn current_use_share(&self, state: &AgentState) -> VisualShareMode {
        match state.thread() {
            Some(tid) => {
                if let Some(target) = self.pending_use_allowance.get(tid) {
                    VisualShareMode::Allowance(target.clone())
                } else if let Some((kind, target)) = state.use_allowances(tid).into_iter().next()
                    && let Some(parsed) = VisualShareTarget::from_use_kind_target(&kind, target)
                {
                    VisualShareMode::Allowance(parsed)
                } else if let Some(target) = self.pending_once_use.get(tid) {
                    VisualShareMode::Once(target.clone())
                } else if let Some((kind, target)) = state.turn_uses(tid).into_iter().next()
                    && let Some(parsed) = VisualShareTarget::from_use_kind_target(&kind, target)
                {
                    VisualShareMode::Once(parsed)
                } else {
                    VisualShareMode::Off
                }
            }
            None => self.new_thread_use.clone(),
        }
    }

    /// All live (or in-flight) use Allowances on the currently open thread.
    pub(super) fn active_use_allowances(&self, state: &AgentState) -> Vec<VisualShareTarget> {
        match state.thread() {
            Some(tid) => {
                let mut out: Vec<VisualShareTarget> = state
                    .use_allowances(tid)
                    .into_iter()
                    .filter_map(|(k, t)| VisualShareTarget::from_use_kind_target(&k, t))
                    .collect();
                if let Some(pending) = self.pending_use_allowance.get(tid)
                    && !out.contains(pending)
                {
                    out.insert(0, pending.clone());
                }
                out
            }
            None => match &self.new_thread_use {
                VisualShareMode::Allowance(target) => vec![target.clone()],
                _ => Vec::new(),
            },
        }
    }

    /// All live turn-scoped (`once`) use shares confirmed in Fulcrum for the open thread.
    pub(super) fn active_live_turn_uses(&self, state: &AgentState) -> Vec<VisualShareTarget> {
        let Some(tid) = state.thread() else {
            return Vec::new();
        };
        let allowances = self.active_use_allowances(state);
        state
            .turn_uses(tid)
            .into_iter()
            .filter_map(|(k, t)| VisualShareTarget::from_use_kind_target(&k, t))
            .filter(|t| !allowances.contains(t))
            .collect()
    }

    /// Unsent staged `Once` use share for the current thread (or new thread),
    /// kept independent of `current_use_share()` so it stays visible and
    /// clearable even when the thread already holds a use Allowance.
    pub(super) fn staged_once_use(&self, state: &AgentState) -> Option<VisualShareTarget> {
        match state.thread() {
            Some(tid) => self.pending_once_use.get(tid).cloned(),
            None => match &self.new_thread_use {
                VisualShareMode::Once(target) => Some(target.clone()),
                _ => None,
            },
        }
    }

    pub(super) fn effective_visual_picker_target(
        &self,
        state: &AgentState,
        desktop: &Desktop,
    ) -> Option<VisualShareTarget> {
        if let Some(target) = self.visual_picker_target.as_ref()
            && desktop.check_visual_target_capturable(target).is_ok()
        {
            return Some(target.clone());
        }
        if self.share_menu == Some(ShareMenuKind::Use) {
            if let Some(staged) = self.staged_once_use(state)
                && desktop.check_visual_target_capturable(&staged).is_ok()
            {
                return Some(staged);
            }
            if let Some(active) = self.current_use_share(state).target().cloned()
                && desktop.check_visual_target_capturable(&active).is_ok()
            {
                return Some(active);
            }
        } else if let Some(active) = self.current_visual_share(state).target().cloned()
            && desktop.check_visual_target_capturable(&active).is_ok()
        {
            return Some(active);
        }
        desktop.default_visual_target()
    }
}

/// Identifies one scoped Allowance slot in Fulcrum: `(thread, kind, target)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AllowanceKey {
    thread: String,
    kind: ShareKind,
    target: Option<String>,
}

impl AllowanceKey {
    fn clipboard(thread: impl Into<String>) -> Self {
        Self {
            thread: thread.into(),
            kind: ShareKind::Clipboard,
            target: None,
        }
    }

    fn visual(thread: impl Into<String>, target: &VisualShareTarget) -> Self {
        Self {
            thread: thread.into(),
            kind: target.kind(),
            target: Some(target.target().to_string()),
        }
    }

    fn use_target(thread: impl Into<String>, target: &VisualShareTarget) -> Self {
        Self {
            thread: thread.into(),
            kind: target.use_kind(),
            target: Some(target.target().to_string()),
        }
    }
}

/// Tracks which UI action(s) currently hold or provisionally requested an
/// Allowance for a specific `(thread, kind, target)` so failed/rejected grants
/// revoke orphaned Allowances accurately without disturbing any other active
/// or pending holder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AllowanceHolder {
    Composer,
    Card(String),
}

/// New-thread pending shares waiting for Lever's `Sent { thread }`.
#[derive(Clone, Debug)]
struct PendingNewThreadShares {
    pending_key: String,
    /// `(kind, target, is_allowance)` entries granted under `pending_key`.
    grants: Vec<(ShareKind, Option<String>, bool)>,
}

/// One existing thread's attach-on-next-send flags, kept while its send waits
/// for Lever.
#[derive(Debug)]
struct UnsentAttach {
    thread: String,
    clipboard: bool,
    visual: Option<VisualShareTarget>,
    use_target: Option<VisualShareTarget>,
}
