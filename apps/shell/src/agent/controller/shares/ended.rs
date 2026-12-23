// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::controller::ProjectFormState;
use crate::agent::types::{AgentEvent, ErrorCode};

impl Shares {
    pub(in crate::agent::controller) fn disconnected(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        self.clear_new_thread_shares();
        self.pending_once_clipboard.clear();
        self.pending_once_visual.clear();
        self.pending_once_use.clear();
        self.clipboard_attach_on_next_send.clear();
        self.visual_attach_on_next_send.clear();
        self.use_attach_on_next_send.clear();
        self.unsent_attach = None;
        self.pending_clipboard_allowance.clear();
        self.pending_visual_allowance.clear();
        self.pending_use_allowance.clear();
        self.orphaned_allowances.clear();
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
                || (!state.has_allowance(&key.thread, key.kind, key.target.as_deref())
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
        let pending: Vec<_> = self.pending_share_answers.drain().collect();
        for (req_id, (keys, is_allowance)) in pending {
            for key in &keys {
                self.release_failed_share_card(key, &req_id, is_allowance, true, effects);
            }
        }
    }

    pub(in crate::agent::controller) fn lever_refused(
        &mut self,
        state: &AgentState,
        error_request: Option<&str>,
        error_code: Option<&ErrorCode>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if let Some(req_id) = error_request {
            // Correlate request-scoped errors to their share card rather than revoking unsent composer shares.
            if let Some((keys, is_allowance)) = self.pending_share_answers.remove(req_id) {
                let should_cleanup = !matches!(error_code, Some(ErrorCode::NotShared));
                for key in &keys {
                    self.release_failed_share_card(key, req_id, is_allowance, should_cleanup, effects);
                }
            }
        } else {
            self.revoke_unsent_shares(state, effects);
        }
    }

    pub(in crate::agent::controller) fn check_destinations(
        &mut self,
        state: &AgentState,
        saved: &ProjectFormState,
        event: &AgentEvent,
        effects: &mut Vec<AgentEffect>,
    ) {
        if !matches!(
            event,
            AgentEvent::Threads { .. } | AgentEvent::ThreadChanges { .. } | AgentEvent::Projects(..)
        ) {
            return;
        }
        let staged: HashSet<String> = self
            .pending_once_clipboard
            .iter()
            .chain(self.pending_once_visual.keys())
            .chain(self.pending_once_use.keys())
            .chain(&self.clipboard_attach_on_next_send)
            .chain(self.visual_attach_on_next_send.keys())
            .chain(self.use_attach_on_next_send.keys())
            .cloned()
            .collect();
        for thread in staged {
            let Some(row) = state.threads().iter().find(|t| t.thread == thread) else {
                continue;
            };
            let moved = match event {
                AgentEvent::Threads { threads, .. } | AgentEvent::ThreadChanges { threads, .. } => {
                    threads.iter().find(|t| t.thread == thread).is_some_and(|updated| {
                        updated.archived || updated.cwd != row.cwd || updated.project != row.project
                    })
                }
                AgentEvent::Projects(hidden, projects, _) => row.project.as_ref().is_some_and(|id| {
                    let previous = saved.recoverable(id).and_then(|p| p.folder_identity(&row.cwd));
                    let current = projects
                        .iter()
                        .chain(hidden)
                        .find(|p| p.id == *id)
                        .and_then(|p| p.folder_identity(&row.cwd));
                    hidden.iter().any(|p| p.id == *id && p.archive.is_some())
                        || previous.is_some_and(|previous| !current.is_some_and(|now| now.same_folder(&previous)))
                }),
                _ => false,
            };
            if moved {
                self.forget_ended_thread(&thread, effects);
            }
        }
    }

    pub(in crate::agent::controller) fn forget_ended_thread(&mut self, thread: &str, effects: &mut Vec<AgentEffect>) {
        self.pending_once_clipboard.remove(thread);
        self.pending_once_visual.remove(thread);
        self.pending_once_use.remove(thread);
        self.pending_clipboard_allowance.remove(thread);
        self.pending_visual_allowance.remove(thread);
        self.pending_use_allowance.remove(thread);
        self.clipboard_attach_on_next_send.remove(thread);
        self.visual_attach_on_next_send.remove(thread);
        self.use_attach_on_next_send.remove(thread);
        self.allowance_holders.retain(|key, _| key.thread != thread);
        self.orphaned_allowances.retain(|key| key.thread != thread);
        effects.push(AgentEffect::RevokeShare {
            thread: thread.to_string(),
            kind: None,
            target: None,
            token: None,
        });
    }

    pub(in crate::agent::controller) fn prune_stale_visual_targets(&mut self, desktop: &Desktop) -> bool {
        let mut changed = false;
        let live_windows: HashSet<&str> = desktop.shareable_windows().iter().map(|w| w.id.as_str()).collect();
        let live_displays: HashSet<&str> = desktop.shareable_displays().iter().map(String::as_str).collect();
        let is_live = |target: &VisualShareTarget| match target {
            VisualShareTarget::Window(id) => live_windows.contains(id.as_str()),
            VisualShareTarget::Display(name) => live_displays.contains(name.as_str()),
        };
        if let Some(target) = self.new_thread_visual.target()
            && !is_live(target)
        {
            self.new_thread_visual = VisualShareMode::Off;
            changed = true;
        }
        if let Some(target) = self.new_thread_use.target()
            && !is_live(target)
        {
            self.new_thread_use = VisualShareMode::Off;
            changed = true;
        }
        if let Some(target) = self.visual_picker_target.as_ref()
            && !is_live(target)
        {
            self.visual_picker_target = None;
            changed = true;
        }
        let before_once = self.pending_once_visual.len();
        self.pending_once_visual.retain(|_, target| is_live(target));
        if self.pending_once_visual.len() != before_once {
            changed = true;
        }
        let before_once_use = self.pending_once_use.len();
        self.pending_once_use.retain(|_, target| is_live(target));
        if self.pending_once_use.len() != before_once_use {
            changed = true;
        }
        let mut stale_pending_visual = Vec::new();
        self.pending_visual_allowance.retain(|tid, target| {
            let keep = is_live(target);
            if !keep {
                stale_pending_visual.push((tid.clone(), target.clone()));
            }
            keep
        });
        let mut stale_pending_use = Vec::new();
        self.pending_use_allowance.retain(|tid, target| {
            let keep = is_live(target);
            if !keep {
                stale_pending_use.push((tid.clone(), target.clone()));
            }
            keep
        });
        let before_attach = self.visual_attach_on_next_send.len();
        self.visual_attach_on_next_send.retain(|_, target| is_live(target));
        if self.visual_attach_on_next_send.len() != before_attach {
            changed = true;
        }
        let before_use_attach = self.use_attach_on_next_send.len();
        self.use_attach_on_next_send.retain(|_, target| is_live(target));
        if self.use_attach_on_next_send.len() != before_use_attach {
            changed = true;
        }
        if !stale_pending_visual.is_empty() {
            changed = true;
            for (tid, target) in stale_pending_visual {
                let key = AllowanceKey::visual(tid.clone(), &target);
                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                self.orphaned_allowances.remove(&key);
                if self.visual_attach_on_next_send.get(&tid) == Some(&target) {
                    self.visual_attach_on_next_send.remove(&tid);
                }
            }
        }
        if !stale_pending_use.is_empty() {
            changed = true;
            for (tid, target) in stale_pending_use {
                let key = AllowanceKey::use_target(tid.clone(), &target);
                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                self.orphaned_allowances.remove(&key);
                if self.use_attach_on_next_send.get(&tid) == Some(&target) {
                    self.use_attach_on_next_send.remove(&tid);
                }
            }
        }
        changed
    }
}
