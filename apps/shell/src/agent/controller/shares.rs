// SPDX-License-Identifier: MIT
use super::*;
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance};

impl AgentController {
    pub(super) fn apply_shares_state(
        &mut self,
        allowances: Vec<ShareAllowance>,
        active_uses: Vec<ActiveWindowUse>,
        active_streams: Vec<ActiveCaptureStream>,
        stopped: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        // Retain unconfirmed pending allowances so a stale `SharesChanged` cannot defeat a queued grant.
        let before_clip_len = self.pending_clipboard_allowance.len();
        let mut confirmed_keys = Vec::new();
        self.pending_clipboard_allowance.retain(|tid| {
            let confirmed = allowances
                .iter()
                .any(|a| a.thread == *tid && a.kind == "clipboard" && a.target.is_none());
            if confirmed {
                confirmed_keys.push(AllowanceKey::clipboard(tid.clone()));
            }
            !confirmed
        });
        let before_vis_len = self.pending_visual_allowance.len();
        self.pending_visual_allowance.retain(|tid, target| {
            let confirmed = allowances.iter().any(|a| {
                !a.turn_only
                    && a.thread == *tid
                    && a.kind == target.kind()
                    && a.target.as_deref() == Some(target.target())
            });
            if confirmed {
                confirmed_keys.push(AllowanceKey::visual(tid.clone(), target));
            }
            !confirmed
        });
        let before_use_len = self.pending_use_allowance.len();
        self.pending_use_allowance.retain(|tid, target| {
            let confirmed = allowances.iter().any(|a| {
                !a.turn_only
                    && a.thread == *tid
                    && a.kind == target.use_kind()
                    && a.target.as_deref() == Some(target.target())
            });
            if confirmed {
                confirmed_keys.push(AllowanceKey::use_target(tid.clone(), target));
            }
            !confirmed
        });
        let confirmed_pending = self.pending_clipboard_allowance.len() != before_clip_len
            || self.pending_visual_allowance.len() != before_vis_len
            || self.pending_use_allowance.len() != before_use_len;
        for key in &confirmed_keys {
            // Composer Allowance confirmed: any deferred orphan is now owned by Composer.
            self.orphaned_allowances.remove(key);
        }
        for a in &allowances {
            if !a.turn_only
                && matches!(
                    a.kind.as_str(),
                    "clipboard" | "window" | "display" | "use_window" | "use_display"
                )
            {
                let key = AllowanceKey {
                    thread: a.thread.clone(),
                    kind: a.kind.clone(),
                    target: a.target.clone(),
                };
                if !self.has_allowance_holder(&key) {
                    self.add_allowance_holder(key, AllowanceHolder::Composer);
                }
            }
        }
        let pending_cards: HashSet<&str> = self.pending_share_answers.keys().map(String::as_str).collect();
        let pending_clip = &self.pending_clipboard_allowance;
        let pending_vis = &self.pending_visual_allowance;
        let pending_use = &self.pending_use_allowance;
        self.allowance_holders.retain(|key, holders| {
            let live_in_fulcrum = allowances
                .iter()
                .any(|a| !a.turn_only && a.thread == key.thread && a.kind == key.kind && a.target == key.target);
            if !live_in_fulcrum {
                let composer_pending = match key.kind.as_str() {
                    "clipboard" => key.target.is_none() && pending_clip.contains(&key.thread),
                    "window" | "display" => pending_vis
                        .get(&key.thread)
                        .is_some_and(|t| t.kind() == key.kind && Some(t.target()) == key.target.as_deref()),
                    "use_window" | "use_display" => pending_use
                        .get(&key.thread)
                        .is_some_and(|t| t.use_kind() == key.kind && Some(t.target()) == key.target.as_deref()),
                    _ => false,
                };
                holders.retain(|h| match h {
                    AllowanceHolder::Composer => composer_pending,
                    AllowanceHolder::Card(req) => pending_cards.contains(req.as_str()),
                });
            }
            !holders.is_empty()
        });
        debug_assert!(self.allowance_holders.values().all(|holders| !holders.is_empty()));
        debug_assert!(allowances.iter().all(|a| {
            a.turn_only
                || !matches!(
                    a.kind.as_str(),
                    "clipboard" | "window" | "display" | "use_window" | "use_display"
                )
                || self.has_allowance_holder(&AllowanceKey {
                    thread: a.thread.clone(),
                    kind: a.kind.clone(),
                    target: a.target.clone(),
                })
        }));
        let prev_mark = self.state.mark;
        let prev_stream_active = self.state.any_capture_stream_active();
        if stopped {
            self.stop_unconfirmed = false;
        }
        let stopped = stopped || self.stop_unconfirmed;
        let changed = self
            .state
            .set_shares_state(allowances, active_uses, active_streams, stopped)
            || confirmed_pending;
        let mark_changed = self.state.mark != prev_mark;
        let stream_changed = self.state.any_capture_stream_active() != prev_stream_active;
        if mark_changed {
            effects.push(AgentEffect::LogMarkChange {
                prev: prev_mark,
                next: self.state.mark,
            });
        }
        effects.push(AgentEffect::SyncMarkOverlay);
        if mark_changed || stream_changed {
            effects.push(AgentEffect::NotifyMarkOverlay);
            effects.push(AgentEffect::RefreshWindows);
        }
        if changed && self.drawer_up {
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    /// Archives or deletes `thread`, whichever thread is in front. Work in
    /// the thread in front is stopped before it is deleted, and Lever
    /// refuses to delete any other thread that is working.
    pub(super) fn clear_clipboard_share_for_thread(&mut self, tid: String, effects: &mut Vec<AgentEffect>) {
        let key = AllowanceKey::clipboard(tid.clone());
        self.pending_once_clipboard.remove(&tid);
        self.clipboard_attach_on_next_send.remove(&tid);
        self.allowance_holders.remove(&key);
        self.orphaned_allowances.remove(&key);
        let was_pending = self.pending_clipboard_allowance.remove(&tid);
        if was_pending || self.state.has_clipboard_allowance(&tid) {
            effects.push(AgentEffect::RevokeShare {
                thread: tid,
                kind: Some("clipboard".to_string()),
                target: None,
                token: None,
            });
        }
    }

    /// Revokes any pending or active visual (`window` / `display`) Allowance on
    /// `tid`, optionally keeping `keep_target` intact when re-pinning.
    pub(super) fn revoke_visual_allowance_for_thread(
        &mut self,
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
        for a in &self.state.active_allowances {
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
                kind: Some(target.kind().to_string()),
                target: Some(target.target().to_string()),
                token: None,
            });
        }
    }

    /// Revokes all pending or active use (`use_window` / `use_display`) shares
    /// (both Allowances and live turn-scoped `once` uses) on `tid`.
    pub(super) fn revoke_use_shares_for_thread(&mut self, tid: &str, effects: &mut Vec<AgentEffect>) {
        let mut to_revoke: Vec<VisualShareTarget> = Vec::new();
        if let Some(removed) = self.pending_use_allowance.remove(tid) {
            to_revoke.push(removed);
        }
        for a in &self.state.active_allowances {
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
                kind: Some(target.use_kind().to_string()),
                target: Some(target.target().to_string()),
                token: None,
            });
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
        match key.kind.as_str() {
            "clipboard" => key.target.is_none() && self.pending_clipboard_allowance.contains(&key.thread),
            "window" | "display" => self
                .pending_visual_allowance
                .get(&key.thread)
                .is_some_and(|t| t.kind() == key.kind && Some(t.target()) == key.target.as_deref()),
            "use_window" | "use_display" => self
                .pending_use_allowance
                .get(&key.thread)
                .is_some_and(|t| t.use_kind() == key.kind && Some(t.target()) == key.target.as_deref()),
            _ => false,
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
                    kind: Some(key.kind.clone()),
                    target: key.target.clone(),
                    token: None,
                });
            }
        } else {
            // Scope revoke by request token so concurrent one-shot or Allowance grants stay untouched.
            effects.push(AgentEffect::RevokeShare {
                thread: key.thread.clone(),
                kind: Some(key.kind.clone()),
                target: key.target.clone(),
                token: Some(request.to_string()),
            });
        }
    }

    pub(super) fn answer_share(&mut self, request: String, answer: String, effects: &mut Vec<AgentEffect>) {
        if let Some((thread, req_kind, req_target)) = self.state.begin_answer_share(&request, &answer)
            && self.state.configured
        {
            effects.push(AgentEffect::LogRequestAnswer(format!("share:{answer}")));
            // Both `clipboard` and `selection` map to Fulcrum `clipboard` grants (ADR 0044, ADR 0046).
            let (fulcrum_kind, fulcrum_target) = match req_kind.as_str() {
                "window" => ("window".to_string(), req_target),
                "display" => ("display".to_string(), req_target),
                "use_window" => ("use_window".to_string(), req_target),
                "use_display" => ("use_display".to_string(), req_target),
                _ => ("clipboard".to_string(), None),
            };
            let grant = match answer.as_str() {
                "once" | "allowance" => {
                    let is_allowance = answer == "allowance";
                    let key = AllowanceKey {
                        thread: thread.clone(),
                        kind: fulcrum_kind.clone(),
                        target: fulcrum_target.clone(),
                    };
                    if is_allowance {
                        self.add_allowance_holder(key.clone(), AllowanceHolder::Card(request.clone()));
                    }
                    self.pending_share_answers.insert(request.clone(), (key, is_allowance));
                    Some(ShareGrant {
                        thread: thread.clone(),
                        kind: fulcrum_kind,
                        target: fulcrum_target,
                        scope: answer.clone(),
                        token: (!is_allowance).then(|| request.clone()),
                    })
                }
                _ => None,
            };
            effects.push(AgentEffect::AnswerShareWithGrant {
                grant,
                thread,
                request,
                answer,
            });
        }
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn answer_waiting(&mut self, place: usize, effects: &mut Vec<AgentEffect>) {
        if self.confirm_delete || self.project_form_open() {
            return;
        }
        let Some(head) = self.active_ask_queue().into_iter().next() else {
            return;
        };
        match head {
            QueuedAsk::Request { request, sending, .. } => {
                if sending.is_some() || (request.kind == "question" && !request.questions.is_empty()) {
                    return;
                }
                if let Some(choice) = request.answers.get(place) {
                    let req_id = request.id.clone();
                    let answer = choice.answer.clone();
                    self.answer_request(req_id, answer, effects);
                    self.sync_pending_question(effects);
                }
            }
            QueuedAsk::Share { request, sending } => {
                if sending.is_some() {
                    return;
                }
                const SHARE_ANSWERS: [&str; 3] = ["once", "allowance", "no"];
                if let Some(&answer) = SHARE_ANSWERS.get(place) {
                    let req_id = request.id.clone();
                    self.answer_share(req_id, answer.to_string(), effects);
                    self.sync_pending_question(effects);
                }
            }
        }
    }

    /// Revokes the grants staged for a send Lever never took: a new thread's
    /// pending shares and the one-shot grants of an existing thread's send.
    pub(super) fn revoke_unsent_shares(&mut self, effects: &mut Vec<AgentEffect>) {
        self.unsent_attach = None;
        if let Some(pending) = self.pending_new_thread_shares.take() {
            effects.push(AgentEffect::RevokeShare {
                thread: pending.pending_key,
                kind: None,
                target: None,
                token: None,
            });
        }
        for (key, token) in std::mem::take(&mut self.pending_once_sends) {
            if token.is_some()
                || (!self.state.has_allowance(&key.thread, &key.kind, key.target.as_deref())
                    && !self.is_composer_allowance_pending(&key)
                    && !self.has_allowance_holder(&key))
            {
                effects.push(AgentEffect::RevokeShare {
                    thread: key.thread,
                    kind: Some(key.kind),
                    target: key.target,
                    token,
                });
            }
        }
    }

    /// Picks the composer again for a send that never reached Lever: a new
    /// thread's share modes and an existing thread's one-shot picks.
    pub(super) fn restore_unsent_picks(&mut self) {
        fn target_of(kind: &str, target: Option<&String>) -> Option<VisualShareTarget> {
            let target = target?.clone();
            match kind {
                "window" | "use_window" => Some(VisualShareTarget::Window(target)),
                "display" | "use_display" => Some(VisualShareTarget::Display(target)),
                _ => None,
            }
        }
        if let Some(pending) = &self.pending_new_thread_shares {
            for (kind, target, is_allowance) in &pending.grants {
                if kind == "clipboard" {
                    self.new_thread_clipboard = if *is_allowance {
                        ClipboardShareMode::Allowance
                    } else {
                        ClipboardShareMode::Once
                    };
                    continue;
                }
                let Some(target) = target_of(kind, target.as_ref()) else {
                    continue;
                };
                let mode = if *is_allowance {
                    VisualShareMode::Allowance(target)
                } else {
                    VisualShareMode::Once(target)
                };
                if kind.starts_with("use_") {
                    self.new_thread_use = mode;
                } else {
                    self.new_thread_visual = mode;
                }
            }
        }
        for (key, _) in &self.pending_once_sends {
            if key.kind == "clipboard" {
                self.pending_once_clipboard.insert(key.thread.clone());
            } else if let Some(target) = target_of(&key.kind, key.target.as_ref()) {
                if key.kind.starts_with("use_") {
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

    pub(super) fn stop_all_hands(&mut self, effects: &mut Vec<AgentEffect>) {
        self.state.hands_stopped = true;
        self.stop_unconfirmed = true;
        effects.push(AgentEffect::StopAgentHands);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::SyncMarkOverlay);
        effects.push(AgentEffect::NotifyMarkOverlay);
        effects.push(AgentEffect::RefreshWindows);
    }
}
