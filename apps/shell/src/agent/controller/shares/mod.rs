// SPDX-License-Identifier: MIT
use std::collections::{HashMap, HashSet};

use super::desktop::Desktop;
use super::types::{
    AgentEffect, ClipboardShareMode, FocusTarget, ShareGrant, ShareKind, ShareMenuKind, ShareScope, VisualShareMode,
    VisualShareTarget,
};
use crate::agent::state::AgentState;

#[derive(Debug)]
pub(super) struct Shares {
    /// Which composer Share popover is up, if any.
    pub(super) share_menu: Option<ShareMenuKind>,
    /// Selected target inside the open Visual Share popover.
    pub(super) visual_picker_target: Option<VisualShareTarget>,
    /// Clipboard share mode staged on a new thread before its first message is sent.
    pub(super) new_thread_clipboard: ClipboardShareMode,
    /// Visual share mode staged on a new thread before its first message is sent.
    pub(super) new_thread_visual: VisualShareMode,
    /// Use share mode staged on a new thread before its first message is sent.
    pub(super) new_thread_use: VisualShareMode,
    /// Existing threads with a one-shot clipboard share staged for their next send.
    pub(super) pending_once_clipboard: HashSet<String>,
    /// Existing threads with a one-shot visual share staged for their next send.
    pub(super) pending_once_visual: HashMap<String, VisualShareTarget>,
    /// Existing threads with a turn-scoped (`once`) use share staged for their next send.
    pub(super) pending_once_use: HashMap<String, VisualShareTarget>,
    /// Existing threads with an in-flight `GrantShare(clipboard, allowance)` before
    /// Fulcrum's `SharesChanged` event returns, so a quick `Enter` or off-click
    /// stays synchronized with the pending grant.
    pub(super) pending_clipboard_allowance: HashSet<String>,
    /// Existing threads with an in-flight `GrantShare(window|display, allowance)` before
    /// Fulcrum's `SharesChanged` event returns.
    pub(super) pending_visual_allowance: HashMap<String, VisualShareTarget>,
    /// Existing threads with an in-flight `GrantShare(use_window|use_display, allowance)` before
    /// Fulcrum's `SharesChanged` event returns.
    pub(super) pending_use_allowance: HashMap<String, VisualShareTarget>,
    /// Existing threads whose newly enabled clipboard Allowance should attach once on the next send.
    pub(super) clipboard_attach_on_next_send: HashSet<String>,
    /// Existing threads whose newly enabled visual Allowance should attach once on the next send.
    pub(super) visual_attach_on_next_send: HashMap<String, VisualShareTarget>,
    /// Existing threads whose newly enabled use Allowance should attach once on the next send.
    pub(super) use_attach_on_next_send: HashMap<String, VisualShareTarget>,
    /// Monotonic counter for new-thread `pending:<hex>` share keys.
    pub(super) pending_share_seq: u64,
    /// New-thread pending shares waiting for Lever's `Sent { thread }`.
    pub(super) pending_new_thread_shares: Option<PendingNewThreadShares>,
    /// Existing-thread one-shot grants (paired with their single-use token)
    /// awaiting Lever's `Sent` reply so a rejected send revokes only those
    /// exact unused tokens in Fulcrum.
    pub(super) pending_once_sends: Vec<(AllowanceKey, Option<String>)>,
    /// An existing thread's attach-on-next-send flags as they stood when the
    /// send awaiting Lever's `Sent` began, so a send that never reached Lever
    /// can attach its Allowances again.
    pub(super) unsent_attach: Option<UnsentAttach>,
    /// Active and provisional Allowance holders per `(thread, kind, target)`.
    pub(super) allowance_holders: HashMap<AllowanceKey, HashSet<AllowanceHolder>>,
    /// Keys where a failed Share card deferred revoking its Allowance because
    /// another provisional holder was still in flight; if that holder later
    /// fails and leaves zero holders, the orphaned Allowance is revoked.
    pub(super) orphaned_allowances: HashSet<AllowanceKey>,
    /// In-flight Share card answers keyed by exact `request_id`:
    /// `(key, is_allowance)`.
    pub(super) pending_share_answers: HashMap<String, (AllowanceKey, bool)>,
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

    pub(super) fn add_allowance_holder(&mut self, key: AllowanceKey, holder: AllowanceHolder) {
        self.allowance_holders.entry(key).or_default().insert(holder);
    }

    pub(super) fn remove_allowance_holder(&mut self, key: &AllowanceKey, holder: &AllowanceHolder) {
        if let Some(holders) = self.allowance_holders.get_mut(key) {
            holders.remove(holder);
            if holders.is_empty() {
                self.allowance_holders.remove(key);
            }
        }
    }

    pub(super) fn has_allowance_holder(&self, key: &AllowanceKey) -> bool {
        self.allowance_holders.get(key).is_some_and(|h| !h.is_empty())
    }

    pub(super) fn is_composer_allowance_pending(&self, key: &AllowanceKey) -> bool {
        match key.kind {
            ShareKind::Clipboard => key.target.is_none() && self.pending_clipboard_allowance.contains(&key.thread),
            ShareKind::Window | ShareKind::Display => self
                .pending_visual_allowance
                .get(&key.thread)
                .is_some_and(|t| t.kind() == key.kind && Some(t.target()) == key.target.as_deref()),
            ShareKind::UseWindow | ShareKind::UseDisplay => self
                .pending_use_allowance
                .get(&key.thread)
                .is_some_and(|t| t.use_kind() == key.kind && Some(t.target()) == key.target.as_deref()),
        }
    }

    pub(super) fn release_failed_share_card(
        &mut self,
        key: &AllowanceKey,
        request: &str,
        is_allowance: bool,
        should_cleanup: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        if is_allowance {
            self.remove_allowance_holder(key, &AllowanceHolder::Card(request.to_string()));
        }
        if !should_cleanup {
            return;
        }
        let other_holder = self.has_allowance_holder(key);
        let composer_pending = self.is_composer_allowance_pending(key);
        let confirmed_composer_holder = self
            .allowance_holders
            .get(key)
            .is_some_and(|h| h.contains(&AllowanceHolder::Composer))
            && !composer_pending;
        if is_allowance {
            if confirmed_composer_holder {
                // Thread already had a confirmed Composer Allowance; keep it and do not mark orphaned.
                self.orphaned_allowances.remove(key);
            } else if other_holder {
                // Track as orphaned so if the remaining provisional holder fails we still revoke the grant.
                self.orphaned_allowances.insert(key.clone());
            } else {
                self.orphaned_allowances.remove(key);
                effects.push(AgentEffect::RevokeShare {
                    thread: key.thread.clone(),
                    kind: Some(key.kind),
                    target: key.target.clone(),
                    token: None,
                });
            }
        } else {
            // Scope revoke by request token so concurrent one-shot or Allowance grants stay untouched.
            effects.push(AgentEffect::RevokeShare {
                thread: key.thread.clone(),
                kind: Some(key.kind),
                target: key.target.clone(),
                token: Some(request.to_string()),
            });
        }
    }

    /// Picks the composer again for a send that never reached Lever: a new
    /// thread's share modes and an existing thread's one-shot picks.
    pub(super) fn restore_unsent_picks(&mut self) {
        fn target_of(kind: ShareKind, target: Option<&String>) -> Option<VisualShareTarget> {
            let target = target?.clone();
            match kind {
                ShareKind::Window | ShareKind::UseWindow => Some(VisualShareTarget::Window(target)),
                ShareKind::Display | ShareKind::UseDisplay => Some(VisualShareTarget::Display(target)),
                ShareKind::Clipboard => None,
            }
        }
        if let Some(pending) = &self.pending_new_thread_shares {
            for &(kind, ref target, is_allowance) in &pending.grants {
                if kind == ShareKind::Clipboard {
                    self.new_thread_clipboard = if is_allowance {
                        ClipboardShareMode::Allowance
                    } else {
                        ClipboardShareMode::Once
                    };
                    continue;
                }
                let Some(target) = target_of(kind, target.as_ref()) else {
                    continue;
                };
                let mode = if is_allowance {
                    VisualShareMode::Allowance(target)
                } else {
                    VisualShareMode::Once(target)
                };
                if kind.is_use() {
                    self.new_thread_use = mode;
                } else {
                    self.new_thread_visual = mode;
                }
            }
        }
        for (key, _) in &self.pending_once_sends {
            if key.kind == ShareKind::Clipboard {
                self.pending_once_clipboard.insert(key.thread.clone());
            } else if let Some(target) = target_of(key.kind, key.target.as_ref()) {
                if key.kind.is_use() {
                    self.pending_once_use.insert(key.thread.clone(), target);
                } else {
                    self.pending_once_visual.insert(key.thread.clone(), target);
                }
            }
        }
        if let Some(attach) = self.unsent_attach.take() {
            if attach.clipboard {
                self.clipboard_attach_on_next_send.insert(attach.thread.clone());
            }
            if let Some(target) = attach.visual {
                self.visual_attach_on_next_send.insert(attach.thread.clone(), target);
            }
            if let Some(target) = attach.use_target {
                self.use_attach_on_next_send.insert(attach.thread, target);
            }
        }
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
        match state.thread.as_deref() {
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
        match state.thread.as_deref() {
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
        match state.thread.as_deref() {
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
        match state.thread.as_deref() {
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
        match state.thread.as_deref() {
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
        let Some(tid) = state.thread.as_deref() else {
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
        match state.thread.as_deref() {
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

    /// Archives or deletes `thread`, whichever thread is in front. Work in
    /// the thread in front is stopped before it is deleted, and Lever
    /// refuses to delete any other thread that is working.
    pub(super) fn clear_clipboard_share_for_thread(
        &mut self,
        state: &AgentState,
        tid: String,
        effects: &mut Vec<AgentEffect>,
    ) {
        let key = AllowanceKey::clipboard(tid.clone());
        self.pending_once_clipboard.remove(&tid);
        self.clipboard_attach_on_next_send.remove(&tid);
        self.allowance_holders.remove(&key);
        self.orphaned_allowances.remove(&key);
        let was_pending = self.pending_clipboard_allowance.remove(&tid);
        if was_pending || state.has_clipboard_allowance(&tid) {
            effects.push(AgentEffect::RevokeShare {
                thread: tid,
                kind: Some(ShareKind::Clipboard),
                target: None,
                token: None,
            });
        }
    }

    /// Revokes any pending or active visual (`window` / `display`) Allowance on
    /// `tid`, optionally keeping `keep_target` intact when re-pinning.
    pub(super) fn revoke_visual_allowance_for_thread(
        &mut self,
        state: &AgentState,
        tid: &str,
        keep_target: Option<&VisualShareTarget>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let mut to_revoke: Vec<VisualShareTarget> = Vec::new();
        if let Some(pending) = self.pending_visual_allowance.get(tid)
            && keep_target != Some(pending)
            && let Some(removed) = self.pending_visual_allowance.remove(tid)
        {
            to_revoke.push(removed);
        }
        for a in &state.active_allowances {
            if a.thread == tid
                && let Some(target_str) = a.target.as_ref()
                && let Some(parsed) = VisualShareTarget::from_kind_target(&a.kind, target_str.clone())
                && keep_target != Some(&parsed)
                && !to_revoke.contains(&parsed)
            {
                to_revoke.push(parsed);
            }
        }
        if let Some(attach) = self.visual_attach_on_next_send.get(tid)
            && keep_target != Some(attach)
        {
            self.visual_attach_on_next_send.remove(tid);
        }
        for target in to_revoke {
            let key = AllowanceKey::visual(tid.to_string(), &target);
            self.allowance_holders.remove(&key);
            self.orphaned_allowances.remove(&key);
            effects.push(AgentEffect::RevokeShare {
                thread: tid.to_string(),
                kind: Some(target.kind()),
                target: Some(target.target().to_string()),
                token: None,
            });
        }
    }

    /// Revokes all pending or active use (`use_window` / `use_display`) shares
    /// (both Allowances and live turn-scoped `once` uses) on `tid`.
    pub(super) fn revoke_use_shares_for_thread(
        &mut self,
        state: &AgentState,
        tid: &str,
        effects: &mut Vec<AgentEffect>,
    ) {
        let mut to_revoke: Vec<VisualShareTarget> = Vec::new();
        if let Some(removed) = self.pending_use_allowance.remove(tid) {
            to_revoke.push(removed);
        }
        for a in &state.active_allowances {
            if a.thread == tid
                && let Some(target_str) = a.target.as_ref()
                && let Some(parsed) = VisualShareTarget::from_use_kind_target(&a.kind, target_str.clone())
                && !to_revoke.contains(&parsed)
            {
                to_revoke.push(parsed);
            }
        }
        self.use_attach_on_next_send.remove(tid);
        for target in to_revoke {
            let key = AllowanceKey::use_target(tid.to_string(), &target);
            self.allowance_holders.remove(&key);
            self.orphaned_allowances.remove(&key);
            effects.push(AgentEffect::RevokeShare {
                thread: tid.to_string(),
                kind: Some(target.use_kind()),
                target: Some(target.target().to_string()),
                token: None,
            });
        }
    }

    pub(super) fn toggle_share_menu(&mut self, state: &mut AgentState) {
        if state.connected && !state.no_harness && !state.needs_model_choice() {
            self.share_menu = if self.share_menu == Some(ShareMenuKind::Clipboard) {
                None
            } else {
                Some(ShareMenuKind::Clipboard)
            };
            self.visual_picker_target = None;
            state.error = None;
        }
    }

    pub(super) fn pick_clipboard_share(
        &mut self,
        state: &mut AgentState,
        mode: ClipboardShareMode,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        state.error = None;
        match (state.thread.clone(), mode) {
            (None, ClipboardShareMode::Off) => {
                self.new_thread_clipboard = ClipboardShareMode::Off;
            }
            (None, ClipboardShareMode::Once) => {
                self.new_thread_clipboard = ClipboardShareMode::Once;
            }
            (None, ClipboardShareMode::Allowance) => {
                self.new_thread_clipboard = ClipboardShareMode::Allowance;
            }
            (Some(tid), ClipboardShareMode::Off) => {
                self.clear_clipboard_share_for_thread(state, tid, effects);
            }
            (Some(tid), ClipboardShareMode::Once) => {
                self.pending_once_clipboard.insert(tid);
            }
            (Some(tid), ClipboardShareMode::Allowance) => {
                self.pending_once_clipboard.remove(&tid);
                self.add_allowance_holder(AllowanceKey::clipboard(tid.clone()), AllowanceHolder::Composer);
                if !state.has_clipboard_allowance(&tid) {
                    self.pending_clipboard_allowance.insert(tid.clone());
                }
                self.clipboard_attach_on_next_send.insert(tid.clone());
                effects.push(AgentEffect::GrantShare(ShareGrant {
                    thread: tid,
                    kind: ShareKind::Clipboard,
                    target: None,
                    scope: ShareScope::Allowance,
                    token: None,
                }));
            }
        }
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    pub(super) fn clear_clipboard_share(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        self.share_menu = None;
        state.error = None;
        match state.thread.clone() {
            None => {
                self.new_thread_clipboard = ClipboardShareMode::Off;
            }
            Some(tid) => {
                self.clear_clipboard_share_for_thread(state, tid, effects);
            }
        }
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    pub(super) fn toggle_visual_share_menu(&mut self, state: &mut AgentState, desktop: &Desktop) {
        if state.connected && !state.no_harness && !state.needs_model_choice() {
            if self.share_menu == Some(ShareMenuKind::Visual) {
                self.share_menu = None;
                self.visual_picker_target = None;
            } else {
                self.share_menu = Some(ShareMenuKind::Visual);
                self.visual_picker_target = self.effective_visual_picker_target(state, desktop);
            }
            state.error = None;
        }
    }

    pub(super) fn select_visual_target(
        &mut self,
        state: &mut AgentState,
        desktop: &Desktop,
        target: VisualShareTarget,
    ) {
        match desktop.check_visual_target_capturable(&target) {
            Ok(()) => {
                self.visual_picker_target = Some(target);
                state.error = None;
            }
            Err(msg) => {
                state.error = Some(msg);
            }
        }
    }

    pub(super) fn pick_visual_share(
        &mut self,
        state: &mut AgentState,
        desktop: &Desktop,
        target: VisualShareTarget,
        scope: ShareScope,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        self.visual_picker_target = None;
        state.error = None;
        if let Err(msg) = desktop.check_visual_target_capturable(&target) {
            state.error = Some(msg);
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        } else {
            match (state.thread.clone(), scope) {
                (None, ShareScope::Once) => {
                    self.new_thread_visual = VisualShareMode::Once(target);
                }
                (None, ShareScope::Allowance) => {
                    self.new_thread_visual = VisualShareMode::Allowance(target);
                }
                (Some(tid), ShareScope::Once) => {
                    self.revoke_visual_allowance_for_thread(state, &tid, None, effects);
                    self.pending_once_visual.insert(tid, target);
                }
                (Some(tid), ShareScope::Allowance) => {
                    self.pending_once_visual.remove(&tid);
                    self.revoke_visual_allowance_for_thread(state, &tid, Some(&target), effects);
                    let key = AllowanceKey::visual(tid.clone(), &target);
                    self.add_allowance_holder(key, AllowanceHolder::Composer);
                    if !state.has_allowance(&tid, target.kind(), Some(target.target())) {
                        self.pending_visual_allowance.insert(tid.clone(), target.clone());
                    }
                    self.visual_attach_on_next_send.insert(tid.clone(), target.clone());
                    effects.push(AgentEffect::GrantShare(ShareGrant {
                        thread: tid,
                        kind: target.kind(),
                        target: Some(target.target().to_string()),
                        scope: ShareScope::Allowance,
                        token: None,
                    }));
                }
            }
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        }
    }

    pub(super) fn clear_visual_share(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        self.share_menu = None;
        self.visual_picker_target = None;
        state.error = None;
        match state.thread.clone() {
            None => {
                self.new_thread_visual = VisualShareMode::Off;
            }
            Some(tid) => {
                self.pending_once_visual.remove(&tid);
                self.revoke_visual_allowance_for_thread(state, &tid, None, effects);
            }
        }
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    pub(super) fn revoke_visual_allowance(
        &mut self,
        state: &mut AgentState,
        target: VisualShareTarget,
        effects: &mut Vec<AgentEffect>,
    ) {
        state.error = None;
        match state.thread.clone() {
            None => {
                if self.new_thread_visual.target() == Some(&target) {
                    self.new_thread_visual = VisualShareMode::Off;
                }
            }
            Some(tid) => {
                let key = AllowanceKey::visual(tid.clone(), &target);
                self.allowance_holders.remove(&key);
                self.orphaned_allowances.remove(&key);
                if self.pending_visual_allowance.get(&tid) == Some(&target) {
                    self.pending_visual_allowance.remove(&tid);
                }
                if self.visual_attach_on_next_send.get(&tid) == Some(&target) {
                    self.visual_attach_on_next_send.remove(&tid);
                }
                effects.push(AgentEffect::RevokeShare {
                    thread: tid,
                    kind: Some(target.kind()),
                    target: Some(target.target().to_string()),
                    token: None,
                });
            }
        }
    }

    pub(super) fn toggle_use_share_menu(&mut self, state: &mut AgentState, desktop: &Desktop) {
        if state.connected && !state.no_harness && !state.needs_model_choice() {
            if self.share_menu == Some(ShareMenuKind::Use) {
                self.share_menu = None;
                self.visual_picker_target = None;
            } else {
                self.share_menu = Some(ShareMenuKind::Use);
                self.visual_picker_target = self.effective_visual_picker_target(state, desktop);
            }
            state.error = None;
        }
    }

    pub(super) fn pick_use_share(
        &mut self,
        state: &mut AgentState,
        desktop: &Desktop,
        target: VisualShareTarget,
        scope: ShareScope,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        self.visual_picker_target = None;
        state.error = None;
        if let Err(msg) = desktop.check_visual_target_capturable_for(&target, true) {
            state.error = Some(msg);
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        } else {
            match (state.thread.clone(), scope) {
                (None, ShareScope::Once) => {
                    self.new_thread_use = VisualShareMode::Once(target);
                }
                (None, ShareScope::Allowance) => {
                    self.new_thread_use = VisualShareMode::Allowance(target);
                }
                (Some(tid), ShareScope::Once) => {
                    self.pending_once_use.insert(tid, target);
                }
                (Some(tid), ShareScope::Allowance) => {
                    if self.pending_once_use.get(&tid) == Some(&target) {
                        self.pending_once_use.remove(&tid);
                    }
                    let key = AllowanceKey::use_target(tid.clone(), &target);
                    self.add_allowance_holder(key, AllowanceHolder::Composer);
                    if !state.has_allowance(&tid, target.use_kind(), Some(target.target())) {
                        self.pending_use_allowance.insert(tid.clone(), target.clone());
                    }
                    self.use_attach_on_next_send.insert(tid.clone(), target.clone());
                    effects.push(AgentEffect::GrantShare(ShareGrant {
                        thread: tid,
                        kind: target.use_kind(),
                        target: Some(target.target().to_string()),
                        scope: ShareScope::Allowance,
                        token: None,
                    }));
                }
            }
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        }
    }

    pub(super) fn clear_use_share(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        self.share_menu = None;
        self.visual_picker_target = None;
        state.error = None;
        match state.thread.clone() {
            None => {
                self.new_thread_use = VisualShareMode::Off;
            }
            Some(tid) => {
                self.pending_once_use.remove(&tid);
                self.revoke_use_shares_for_thread(state, &tid, effects);
            }
        }
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    pub(super) fn revoke_use_share(
        &mut self,
        state: &mut AgentState,
        target: VisualShareTarget,
        effects: &mut Vec<AgentEffect>,
    ) {
        state.error = None;
        match state.thread.clone() {
            None => {
                if self.new_thread_use.target() == Some(&target) {
                    self.new_thread_use = VisualShareMode::Off;
                }
            }
            Some(tid) => {
                let was_staged = if self.pending_once_use.get(&tid) == Some(&target) {
                    self.pending_once_use.remove(&tid);
                    true
                } else {
                    false
                };
                let key = AllowanceKey::use_target(tid.clone(), &target);
                let had_holder = self.allowance_holders.remove(&key).is_some();
                self.orphaned_allowances.remove(&key);
                let was_pending_allow = if self.pending_use_allowance.get(&tid) == Some(&target) {
                    self.pending_use_allowance.remove(&tid);
                    true
                } else {
                    false
                };
                if self.use_attach_on_next_send.get(&tid) == Some(&target) {
                    self.use_attach_on_next_send.remove(&tid);
                }
                let is_live_in_fulcrum = state.has_allowance(&tid, target.use_kind(), Some(target.target()))
                    || state
                        .turn_uses(&tid)
                        .iter()
                        .any(|(k, t)| k == target.use_kind().as_str() && t == target.target());
                if !was_staged || had_holder || was_pending_allow || is_live_in_fulcrum {
                    effects.push(AgentEffect::RevokeShare {
                        thread: tid,
                        kind: Some(target.use_kind()),
                        target: Some(target.target().to_string()),
                        token: None,
                    });
                }
            }
        }
    }
}

/// Identifies one scoped Allowance slot in Fulcrum: `(thread, kind, target)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct AllowanceKey {
    pub(super) thread: String,
    pub(super) kind: ShareKind,
    pub(super) target: Option<String>,
}

impl AllowanceKey {
    pub(super) fn clipboard(thread: impl Into<String>) -> Self {
        Self {
            thread: thread.into(),
            kind: ShareKind::Clipboard,
            target: None,
        }
    }

    pub(super) fn visual(thread: impl Into<String>, target: &VisualShareTarget) -> Self {
        Self {
            thread: thread.into(),
            kind: target.kind(),
            target: Some(target.target().to_string()),
        }
    }

    pub(super) fn use_target(thread: impl Into<String>, target: &VisualShareTarget) -> Self {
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
pub(super) enum AllowanceHolder {
    Composer,
    Card(String),
}

/// New-thread pending shares waiting for Lever's `Sent { thread }`.
#[derive(Clone, Debug)]
pub(super) struct PendingNewThreadShares {
    pub(super) pending_key: String,
    /// `(kind, target, is_allowance)` entries granted under `pending_key`.
    pub(super) grants: Vec<(ShareKind, Option<String>, bool)>,
}

/// One existing thread's attach-on-next-send flags, kept while its send waits
/// for Lever.
#[derive(Debug)]
pub(super) struct UnsentAttach {
    pub(super) thread: String,
    pub(super) clipboard: bool,
    pub(super) visual: Option<VisualShareTarget>,
    pub(super) use_target: Option<VisualShareTarget>,
}
