// SPDX-License-Identifier: MIT
use super::*;

impl Shares {
    pub(in crate::agent::controller) fn sent(
        &mut self,
        state: &AgentState,
        thread: &str,
        first_message: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        let thread = thread.to_owned();
        self.pending_once_sends.retain(|(key, _)| key.thread != thread);
        self.unsent_attach.remove(&thread);
        if first_message && let Some(pending) = self.pending_new_thread_shares.take() {
            let mut any_bind = false;
            for (kind, target, is_allowance) in pending.grants {
                if kind.is_use() {
                    any_bind = true;
                }
                if is_allowance {
                    any_bind = true;
                    let key = AllowanceKey {
                        thread: thread.clone(),
                        kind,
                        target: target.clone(),
                    };
                    self.add_allowance_holder(key, AllowanceHolder::Composer);
                    if kind == ShareKind::Clipboard {
                        if !state.has_clipboard_allowance(&thread) {
                            self.pending_clipboard_allowance.insert(thread.clone());
                        }
                    } else if let Some(t) = target.clone()
                        && let Some(parsed) = VisualShareTarget::from_kind_target(kind.as_str(), t)
                        && !state.has_allowance(&thread, parsed.kind(), Some(parsed.target()))
                    {
                        self.pending_visual_allowance.insert(thread.clone(), parsed);
                    } else if let Some(t) = target
                        && let Some(parsed) = VisualShareTarget::from_use_kind_target(kind.as_str(), t)
                        && !state.has_allowance(&thread, parsed.use_kind(), Some(parsed.target()))
                    {
                        self.pending_use_allowance.insert(thread.clone(), parsed);
                    }
                }
            }
            if any_bind {
                effects.push(AgentEffect::BindShare {
                    from: pending.pending_key,
                    thread,
                });
            }
        }
    }

    pub(in crate::agent::controller) fn sends_with(&self, thread: &str) -> bool {
        self.pending_once_sends.iter().any(|(key, _)| key.thread == thread)
    }

    /// Revokes the grants staged for a send Lever never took: a new thread's
    /// pending shares and the one-shot grants of an existing thread's send.
    pub(in crate::agent::controller) fn revoke_unsent_shares(
        &mut self,
        state: &AgentState,
        thread: Option<&str>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let Some(thread) = thread else {
            if let Some(pending) = self.pending_new_thread_shares.take() {
                effects.push(AgentEffect::RevokeShare {
                    thread: pending.pending_key,
                    kind: None,
                    target: None,
                    token: None,
                });
            }
            return;
        };
        self.unsent_attach.remove(thread);
        let unsent: Vec<_> = self
            .pending_once_sends
            .extract_if(.., |(key, _)| key.thread == thread)
            .collect();
        for (key, token) in unsent {
            if token.is_some()
                || (!state.has_allowance(&key.thread, key.kind, key.target.as_deref())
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

    pub(in crate::agent::controller) fn staged_visual_to_attach(
        &self,
        state: &AgentState,
        desktop: &Desktop,
        thread: Option<&str>,
    ) -> Option<VisualShareTarget> {
        match thread {
            None => self
                .new_thread_visual
                .target()
                .filter(|t| desktop.is_visual_target_live(t))
                .cloned(),
            Some(tid) => self
                .pending_once_visual
                .get(tid)
                .filter(|t| desktop.is_visual_target_live(t))
                .cloned()
                .or_else(|| {
                    self.visual_attach_on_next_send
                        .get(tid)
                        .filter(|t| {
                            let pending_allow = self.pending_visual_allowance.get(tid) == Some(*t);
                            let confirmed_allow = state.has_allowance(tid, t.kind(), Some(t.target()));
                            (confirmed_allow || pending_allow) && desktop.is_visual_target_live(t)
                        })
                        .cloned()
                }),
        }
    }

    pub(in crate::agent::controller) fn staged_use_to_attach(
        &self,
        state: &AgentState,
        desktop: &Desktop,
        thread: Option<&str>,
    ) -> Option<VisualShareTarget> {
        match thread {
            None => self
                .new_thread_use
                .target()
                .filter(|t| desktop.is_visual_target_live(t))
                .cloned(),
            Some(tid) => self
                .pending_once_use
                .get(tid)
                .filter(|t| desktop.is_visual_target_live(t))
                .cloned()
                .or_else(|| {
                    self.use_attach_on_next_send
                        .get(tid)
                        .filter(|t| {
                            let pending_allow = self.pending_use_allowance.get(tid) == Some(*t);
                            let confirmed_allow = state.has_allowance(tid, t.use_kind(), Some(t.target()));
                            (confirmed_allow || pending_allow) && desktop.is_visual_target_live(t)
                        })
                        .cloned()
                }),
        }
    }

    pub(in crate::agent::controller) fn has_pending_once_use(&self, tid: &str) -> bool {
        self.pending_once_use.contains_key(tid)
    }

    pub(in crate::agent::controller) fn take_for_send(
        &mut self,
        state: &AgentState,
        desktop: &Desktop,
        thread: Option<&str>,
    ) -> (Vec<SendShare>, Vec<ShareGrant>, bool) {
        let mut shares = Vec::new();
        let mut grants_before_send: Vec<ShareGrant> = Vec::new();
        let mut route_via_share_worker = false;
        match thread {
            None => {
                let clip_mode = self.new_thread_clipboard;
                let vis_mode = self.new_thread_visual.clone();
                let use_mode = self.new_thread_use.clone();
                let vis_active = match &vis_mode {
                    VisualShareMode::Off => None,
                    VisualShareMode::Once(t) if desktop.is_visual_target_live(t) => Some((t.clone(), false)),
                    VisualShareMode::Allowance(t) if desktop.is_visual_target_live(t) => Some((t.clone(), true)),
                    _ => None,
                };
                let use_active = match &use_mode {
                    VisualShareMode::Off => None,
                    VisualShareMode::Once(t) if desktop.is_visual_target_live(t) => Some((t.clone(), false)),
                    VisualShareMode::Allowance(t) if desktop.is_visual_target_live(t) => Some((t.clone(), true)),
                    _ => None,
                };
                self.new_thread_clipboard = ClipboardShareMode::Off;
                self.new_thread_visual = VisualShareMode::Off;
                self.new_thread_use = VisualShareMode::Off;

                if clip_mode != ClipboardShareMode::Off || vis_active.is_some() || use_active.is_some() {
                    self.pending_share_seq = self.pending_share_seq.wrapping_add(1);
                    let pending_key = format!("pending:{:x}-{:x}", std::process::id(), self.pending_share_seq);
                    let mut pending_grants = Vec::new();

                    if clip_mode != ClipboardShareMode::Off {
                        let is_allowance = clip_mode == ClipboardShareMode::Allowance;
                        let scope = if is_allowance {
                            ShareScope::Allowance
                        } else {
                            ShareScope::Once
                        };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:clip"));
                        pending_grants.push((ShareKind::Clipboard, None, is_allowance));
                        shares.push(SendShare {
                            kind: ShareKind::Clipboard.as_str().to_string(),
                            scope: scope.as_str().to_string(),
                            target: None,
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: ShareKind::Clipboard,
                            target: None,
                            scope,
                            token,
                            for_recording: false,
                        });
                    }
                    if let Some((target, is_allowance)) = vis_active {
                        let scope = if is_allowance {
                            ShareScope::Allowance
                        } else {
                            ShareScope::Once
                        };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:vis"));
                        pending_grants.push((target.kind(), Some(target.target().to_string()), is_allowance));
                        shares.push(SendShare {
                            kind: target.kind().as_str().to_string(),
                            scope: scope.as_str().to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: target.kind(),
                            target: Some(target.target().to_string()),
                            scope,
                            token,
                            for_recording: false,
                        });
                    }
                    if let Some((target, is_allowance)) = use_active {
                        let scope = if is_allowance {
                            ShareScope::Allowance
                        } else {
                            ShareScope::Once
                        };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:use"));
                        pending_grants.push((target.use_kind(), Some(target.target().to_string()), is_allowance));
                        shares.push(SendShare {
                            kind: target.use_kind().as_str().to_string(),
                            scope: scope.as_str().to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: target.use_kind(),
                            target: Some(target.target().to_string()),
                            scope,
                            token,
                            for_recording: false,
                        });
                    }
                    self.pending_new_thread_shares = Some(PendingNewThreadShares {
                        pending_key,
                        grants: pending_grants,
                    });
                    route_via_share_worker = true;
                }
            }
            Some(tid) => {
                let attach = UnsentAttach {
                    clipboard: self.clipboard_attach_on_next_send.contains(tid),
                    visual: self.visual_attach_on_next_send.get(tid).cloned(),
                    use_target: self.use_attach_on_next_send.get(tid).cloned(),
                };
                self.unsent_attach.insert(tid.to_owned(), attach);
                if self.pending_once_clipboard.remove(tid) {
                    self.pending_share_seq = self.pending_share_seq.wrapping_add(1);
                    let token = Some(format!(
                        "tok:{:x}-{:x}:clip",
                        std::process::id(),
                        self.pending_share_seq
                    ));
                    self.pending_once_sends
                        .push((AllowanceKey::clipboard(tid), token.clone()));
                    shares.push(SendShare {
                        kind: ShareKind::Clipboard.as_str().to_string(),
                        scope: ShareScope::Once.as_str().to_string(),
                        target: None,
                        share_thread: None,
                        token: token.clone(),
                    });
                    grants_before_send.push(ShareGrant {
                        thread: tid.to_string(),
                        kind: ShareKind::Clipboard,
                        target: None,
                        scope: ShareScope::Once,
                        token,
                        for_recording: false,
                    });
                    route_via_share_worker = true;
                } else {
                    let pending_allow = self.pending_clipboard_allowance.contains(tid);
                    if (state.has_clipboard_allowance(tid) || pending_allow)
                        && self.clipboard_attach_on_next_send.remove(tid)
                    {
                        shares.push(SendShare {
                            kind: ShareKind::Clipboard.as_str().to_string(),
                            scope: ShareScope::Allowance.as_str().to_string(),
                            target: None,
                            share_thread: None,
                            token: None,
                        });
                        // Serialize `Send` on the share worker so a pending `GrantShare` finishes in Fulcrum first.
                        route_via_share_worker |= pending_allow;
                    }
                }

                if let Some(target) = self.pending_once_visual.remove(tid) {
                    if desktop.is_visual_target_live(&target) {
                        self.pending_share_seq = self.pending_share_seq.wrapping_add(1);
                        let token = Some(format!("tok:{:x}-{:x}:vis", std::process::id(), self.pending_share_seq));
                        self.pending_once_sends
                            .push((AllowanceKey::visual(tid, &target), token.clone()));
                        shares.push(SendShare {
                            kind: target.kind().as_str().to_string(),
                            scope: ShareScope::Once.as_str().to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: None,
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: tid.to_string(),
                            kind: target.kind(),
                            target: Some(target.target().to_string()),
                            scope: ShareScope::Once,
                            token,
                            for_recording: false,
                        });
                        route_via_share_worker = true;
                    }
                } else if let Some(attach_target) = self.visual_attach_on_next_send.remove(tid) {
                    let pending_allow = self.pending_visual_allowance.get(tid) == Some(&attach_target);
                    let confirmed_allow = state.has_allowance(tid, attach_target.kind(), Some(attach_target.target()));
                    if (confirmed_allow || pending_allow) && desktop.is_visual_target_live(&attach_target) {
                        shares.push(SendShare {
                            kind: attach_target.kind().as_str().to_string(),
                            scope: ShareScope::Allowance.as_str().to_string(),
                            target: Some(attach_target.target().to_string()),
                            share_thread: None,
                            token: None,
                        });
                        route_via_share_worker |= pending_allow;
                    }
                }

                if let Some(target) = self.pending_once_use.remove(tid) {
                    if desktop.is_visual_target_live(&target) {
                        self.pending_share_seq = self.pending_share_seq.wrapping_add(1);
                        let token = Some(format!("tok:{:x}-{:x}:use", std::process::id(), self.pending_share_seq));
                        self.pending_once_sends
                            .push((AllowanceKey::use_target(tid, &target), token.clone()));
                        shares.push(SendShare {
                            kind: target.use_kind().as_str().to_string(),
                            scope: ShareScope::Once.as_str().to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: None,
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: tid.to_string(),
                            kind: target.use_kind(),
                            target: Some(target.target().to_string()),
                            scope: ShareScope::Once,
                            token,
                            for_recording: false,
                        });
                        route_via_share_worker = true;
                    }
                } else if let Some(attach_target) = self.use_attach_on_next_send.remove(tid) {
                    let pending_allow = self.pending_use_allowance.get(tid) == Some(&attach_target);
                    let confirmed_allow =
                        state.has_allowance(tid, attach_target.use_kind(), Some(attach_target.target()));
                    if (confirmed_allow || pending_allow) && desktop.is_visual_target_live(&attach_target) {
                        shares.push(SendShare {
                            kind: attach_target.use_kind().as_str().to_string(),
                            scope: ShareScope::Allowance.as_str().to_string(),
                            target: Some(attach_target.target().to_string()),
                            share_thread: None,
                            token: None,
                        });
                        route_via_share_worker |= pending_allow;
                    }
                }
            }
        }
        (shares, grants_before_send, route_via_share_worker)
    }

    /// Picks the composer again for a send that never reached Lever: a new
    /// thread's share modes and an existing thread's one-shot picks.
    pub(in crate::agent::controller) fn restore_unsent_picks(&mut self, thread: Option<&str>) {
        fn target_of(kind: ShareKind, target: Option<&String>) -> Option<VisualShareTarget> {
            let target = target?.clone();
            match kind {
                ShareKind::Window | ShareKind::UseWindow => Some(VisualShareTarget::Window(target)),
                ShareKind::Display | ShareKind::UseDisplay => Some(VisualShareTarget::Display(target)),
                ShareKind::Clipboard | ShareKind::DesktopSound => None,
            }
        }
        if thread.is_none()
            && let Some(pending) = &self.pending_new_thread_shares
        {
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
        let Some(thread) = thread else {
            return;
        };
        for (key, _) in self.pending_once_sends.iter().filter(|(key, _)| key.thread == thread) {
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
        if let Some(attach) = self.unsent_attach.remove(thread) {
            if attach.clipboard {
                self.clipboard_attach_on_next_send.insert(thread.to_owned());
            }
            if let Some(target) = attach.visual {
                self.visual_attach_on_next_send.insert(thread.to_owned(), target);
            }
            if let Some(target) = attach.use_target {
                self.use_attach_on_next_send.insert(thread.to_owned(), target);
            }
        }
    }
}
