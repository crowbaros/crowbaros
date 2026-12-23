// SPDX-License-Identifier: MIT
use super::*;

impl Shares {
    pub(in crate::agent::controller) fn toggle_share_menu(&mut self, state: &mut AgentState) {
        if state.can_share() {
            self.share_menu = if self.share_menu == Some(ShareMenuKind::Clipboard) {
                None
            } else {
                Some(ShareMenuKind::Clipboard)
            };
            self.visual_picker_target = None;
            state.clear_error();
        }
    }

    pub(in crate::agent::controller) fn pick_clipboard_share(
        &mut self,
        state: &mut AgentState,
        mode: ClipboardShareMode,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        if mode != ClipboardShareMode::Off && !state.can_share() {
            return;
        }
        state.clear_error();
        match (state.thread().map(str::to_string), mode) {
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
                    for_recording: false,
                }));
            }
        }
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    pub(in crate::agent::controller) fn clear_clipboard_share(
        &mut self,
        state: &mut AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        state.clear_error();
        match state.thread().map(str::to_string) {
            None => {
                self.new_thread_clipboard = ClipboardShareMode::Off;
            }
            Some(tid) => {
                self.clear_clipboard_share_for_thread(state, tid, effects);
            }
        }
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    pub(in crate::agent::controller) fn clear_desktop_sound_share(
        &mut self,
        state: &mut AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        state.clear_error();
        if let Some(thread) = state.thread().map(str::to_string) {
            let key = AllowanceKey {
                thread: thread.clone(),
                kind: ShareKind::DesktopSound,
                target: None,
            };
            self.allowance_holders.remove(&key);
            self.orphaned_allowances.remove(&key);
            effects.push(AgentEffect::RevokeShare {
                thread,
                kind: Some(ShareKind::DesktopSound),
                target: None,
                token: None,
            });
        }
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    /// Archives or deletes `thread`, whichever thread is in front. Work in
    /// the thread in front is stopped before it is deleted, and Lever
    /// refuses to delete any other thread that is working.
    fn clear_clipboard_share_for_thread(&mut self, state: &AgentState, tid: String, effects: &mut Vec<AgentEffect>) {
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

    pub(in crate::agent::controller) fn toggle_visual_share_menu(&mut self, state: &mut AgentState, desktop: &Desktop) {
        if state.can_share() {
            if self.share_menu == Some(ShareMenuKind::Visual) {
                self.share_menu = None;
                self.visual_picker_target = None;
            } else {
                self.share_menu = Some(ShareMenuKind::Visual);
                self.visual_picker_target = self.effective_visual_picker_target(state, desktop);
            }
            state.clear_error();
        }
    }

    pub(in crate::agent::controller) fn select_visual_target(
        &mut self,
        state: &mut AgentState,
        desktop: &Desktop,
        target: VisualShareTarget,
    ) {
        match desktop.check_visual_target_capturable(&target) {
            Ok(()) => {
                self.visual_picker_target = Some(target);
                state.clear_error();
            }
            Err(msg) => {
                state.show_error(msg);
            }
        }
    }

    pub(in crate::agent::controller) fn pick_visual_share(
        &mut self,
        state: &mut AgentState,
        desktop: &Desktop,
        target: VisualShareTarget,
        scope: ShareScope,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        self.visual_picker_target = None;
        if !state.can_share() {
            return;
        }
        state.clear_error();
        if let Err(msg) = desktop.check_visual_target_capturable(&target) {
            state.show_error(msg);
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        } else {
            match (state.thread().map(str::to_string), scope) {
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
                        for_recording: false,
                    }));
                }
            }
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        }
    }

    pub(in crate::agent::controller) fn clear_visual_share(
        &mut self,
        state: &mut AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        self.visual_picker_target = None;
        state.clear_error();
        match state.thread().map(str::to_string) {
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

    pub(in crate::agent::controller) fn revoke_visual_allowance(
        &mut self,
        state: &mut AgentState,
        target: VisualShareTarget,
        effects: &mut Vec<AgentEffect>,
    ) {
        state.clear_error();
        match state.thread().map(str::to_string) {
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

    /// Revokes any pending or active visual (`window` / `display`) Allowance on
    /// `tid`, optionally keeping `keep_target` intact when re-pinning.
    fn revoke_visual_allowance_for_thread(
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
        for a in state.active_allowances() {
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

    pub(in crate::agent::controller) fn toggle_use_share_menu(&mut self, state: &mut AgentState, desktop: &Desktop) {
        if state.can_share() {
            if self.share_menu == Some(ShareMenuKind::Use) {
                self.share_menu = None;
                self.visual_picker_target = None;
            } else {
                self.share_menu = Some(ShareMenuKind::Use);
                self.visual_picker_target = self.effective_visual_picker_target(state, desktop);
            }
            state.clear_error();
        }
    }

    pub(in crate::agent::controller) fn pick_use_share(
        &mut self,
        state: &mut AgentState,
        desktop: &Desktop,
        target: VisualShareTarget,
        scope: ShareScope,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        self.visual_picker_target = None;
        if !state.can_share() {
            return;
        }
        state.clear_error();
        if let Err(msg) = desktop.check_visual_target_capturable_for(&target, true) {
            state.show_error(msg);
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        } else {
            match (state.thread().map(str::to_string), scope) {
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
                        for_recording: false,
                    }));
                }
            }
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        }
    }

    pub(in crate::agent::controller) fn clear_use_share(
        &mut self,
        state: &mut AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.share_menu = None;
        self.visual_picker_target = None;
        state.clear_error();
        match state.thread().map(str::to_string) {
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

    pub(in crate::agent::controller) fn revoke_use_share(
        &mut self,
        state: &mut AgentState,
        target: VisualShareTarget,
        effects: &mut Vec<AgentEffect>,
    ) {
        state.clear_error();
        match state.thread().map(str::to_string) {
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

    /// Revokes all pending or active use (`use_window` / `use_display`) shares
    /// (both Allowances and live turn-scoped `once` uses) on `tid`.
    fn revoke_use_shares_for_thread(&mut self, state: &AgentState, tid: &str, effects: &mut Vec<AgentEffect>) {
        let mut to_revoke: Vec<VisualShareTarget> = Vec::new();
        if let Some(removed) = self.pending_use_allowance.remove(tid) {
            to_revoke.push(removed);
        }
        for a in state.active_allowances() {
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
}
