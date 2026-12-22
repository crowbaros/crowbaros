// SPDX-License-Identifier: MIT
use super::*;

/// What Fulcrum is to share for a card's yes. `selection` is part of `clipboard` there, and a
/// recording needs a look at what it shows and, for its sound, what the desktop plays.
fn shares_asked(asked: &ShareRequest) -> Vec<(ShareKind, Option<String>)> {
    let target = asked.target.clone();
    let shown = match asked.kind.as_str() {
        SHARE_KIND_RECORD_WINDOW => Some((ShareKind::Window, target)),
        SHARE_KIND_RECORD_DISPLAY => Some((ShareKind::Display, target)),
        SHARE_KIND_RECORD_SOUND => None,
        word => match ShareKind::from_word(word) {
            Some(kind) if kind != ShareKind::Clipboard => Some((kind, target)),
            _ => Some((ShareKind::Clipboard, None)),
        },
    };
    let sound = asked.is_recording() && asked.desktop_sound;
    shown
        .into_iter()
        .chain(sound.then_some((ShareKind::DesktopSound, None)))
        .collect()
}

impl Shares {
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
            ShareKind::DesktopSound => false,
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

    pub(in crate::agent::controller) fn share_request_resolved(
        &mut self,
        resolved_share_request: Option<(String, bool)>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if let Some((req_id, withdrawn)) = resolved_share_request
            && let Some((keys, is_allowance)) = self.pending_share_answers.remove(&req_id)
        {
            for key in keys {
                if withdrawn {
                    self.release_failed_share_card(&key, &req_id, is_allowance, true, effects);
                } else if is_allowance {
                    // Card succeeded with an Allowance: any prior deferred orphan is now owned by this card.
                    self.orphaned_allowances.remove(&key);
                } else if !key.kind.is_use() {
                    // Revoke one-time card grants on resolution (even if unused); `use_*` grants last the turn.
                    effects.push(AgentEffect::RevokeShare {
                        thread: key.thread,
                        kind: Some(key.kind),
                        target: key.target,
                        token: Some(req_id.clone()),
                    });
                }
            }
        }
    }

    pub(in crate::agent::controller) fn grant_failed(
        &mut self,
        state: &AgentState,
        thread: Option<&str>,
        request: Option<&str>,
        kind: Option<ShareKind>,
        target: Option<&str>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        if let Some(req_id) = request {
            let removed = self.pending_share_answers.remove(req_id);
            let card_keys = match removed {
                Some((keys, _)) => keys,
                None => thread
                    .map(|tid| AllowanceKey {
                        thread: tid.to_owned(),
                        kind: kind.unwrap_or(ShareKind::Clipboard),
                        target: target.map(str::to_owned),
                    })
                    .into_iter()
                    .collect(),
            };
            for key in card_keys {
                self.remove_allowance_holder(&key, &AllowanceHolder::Card(req_id.to_string()));
                if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                    effects.push(AgentEffect::RevokeShare {
                        thread: key.thread,
                        kind: Some(key.kind),
                        target: key.target,
                        token: None,
                    });
                }
            }
        } else {
            if let Some(pending) = self
                .pending_new_thread_shares
                .take_if(|pending| Some(pending.pending_key.as_str()) == thread)
            {
                effects.push(AgentEffect::RevokeShare {
                    thread: pending.pending_key,
                    kind: None,
                    target: None,
                    token: None,
                });
                return true;
            }
            let failed_tid = thread.or(state.thread()).map(str::to_string);
            if let Some(tid) = failed_tid {
                let affects_clip = kind.is_none() || kind == Some(ShareKind::Clipboard);
                let affects_vis = kind.is_none() || matches!(kind, Some(ShareKind::Window | ShareKind::Display));
                let affects_use = kind.is_none() || kind.is_some_and(ShareKind::is_use);
                if affects_clip {
                    let was_pending = self.pending_clipboard_allowance.remove(&tid);
                    self.clipboard_attach_on_next_send.remove(&tid);
                    if was_pending {
                        let key = AllowanceKey::clipboard(tid.clone());
                        self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                        if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                            effects.push(AgentEffect::RevokeShare {
                                thread: key.thread,
                                kind: Some(key.kind),
                                target: key.target,
                                token: None,
                            });
                        }
                    }
                }
                if affects_vis {
                    let matches_pending = self.pending_visual_allowance.get(&tid).is_some_and(|pending| {
                        kind.is_none_or(|k| k == pending.kind()) && target.is_none_or(|t| t == pending.target())
                    });
                    if matches_pending && let Some(pending_target) = self.pending_visual_allowance.remove(&tid) {
                        let key = AllowanceKey::visual(tid.clone(), &pending_target);
                        self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                        if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                            effects.push(AgentEffect::RevokeShare {
                                thread: key.thread,
                                kind: Some(key.kind),
                                target: key.target,
                                token: None,
                            });
                        }
                    }
                    self.visual_attach_on_next_send.remove(&tid);
                }
                if affects_use {
                    let matches_pending = self.pending_use_allowance.get(&tid).is_some_and(|pending| {
                        kind.is_none_or(|k| k == pending.use_kind()) && target.is_none_or(|t| t == pending.target())
                    });
                    if matches_pending && let Some(pending_target) = self.pending_use_allowance.remove(&tid) {
                        let key = AllowanceKey::use_target(tid.clone(), &pending_target);
                        self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                        if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                            effects.push(AgentEffect::RevokeShare {
                                thread: key.thread,
                                kind: Some(key.kind),
                                target: key.target,
                                token: None,
                            });
                        }
                    }
                    self.use_attach_on_next_send.remove(&tid);
                }
                self.pending_once_sends.retain(|(k, _)| {
                    !(k.thread == tid
                        && kind.is_none_or(|kd| kd == k.kind)
                        && target.is_none_or(|t| Some(t) == k.target.as_deref()))
                });
            } else {
                self.pending_once_sends.clear();
            }
        }
        false
    }

    pub(in crate::agent::controller) fn answer_share(
        &mut self,
        state: &mut AgentState,
        request: String,
        answer: String,
        effects: &mut Vec<AgentEffect>,
    ) {
        if let Some((thread, asked)) = state.begin_answer_share(&request, &answer)
            && state.configured()
        {
            effects.push(AgentEffect::LogRequestAnswer(format!("share:{answer}")));
            let grants: Vec<ShareGrant> = match ShareScope::from_word(&answer) {
                Some(scope) => {
                    let is_allowance = scope == ShareScope::Allowance;
                    let keys: Vec<AllowanceKey> = shares_asked(&asked)
                        .into_iter()
                        .map(|(kind, target)| AllowanceKey {
                            thread: thread.clone(),
                            kind,
                            target,
                        })
                        .collect();
                    if is_allowance {
                        for key in &keys {
                            self.add_allowance_holder(key.clone(), AllowanceHolder::Card(request.clone()));
                        }
                    }
                    let grants = keys
                        .iter()
                        .map(|key| ShareGrant {
                            thread: thread.clone(),
                            kind: key.kind,
                            target: key.target.clone(),
                            scope,
                            token: (!is_allowance).then(|| request.clone()),
                            for_recording: asked.is_recording(),
                        })
                        .collect();
                    self.pending_share_answers.insert(request.clone(), (keys, is_allowance));
                    grants
                }
                None => Vec::new(),
            };
            effects.push(AgentEffect::AnswerShareWithGrant {
                grants,
                thread,
                request,
                answer,
            });
        }
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(in crate::agent::controller) fn fulcrum_reported(&mut self, allowances: &[ShareAllowance]) -> bool {
        // Retain unconfirmed pending allowances so a stale `SharesChanged` cannot defeat a queued grant.
        let before_clip_len = self.pending_clipboard_allowance.len();
        let mut confirmed_keys = Vec::new();
        self.pending_clipboard_allowance.retain(|tid| {
            let confirmed = allowances
                .iter()
                .any(|a| a.thread == *tid && a.kind == ShareKind::Clipboard.as_str() && a.target.is_none());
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
                    && a.kind == target.kind().as_str()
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
                    && a.kind == target.use_kind().as_str()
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
        for a in allowances {
            if !a.turn_only
                && let Some(kind) = ShareKind::from_word(&a.kind)
            {
                let key = AllowanceKey {
                    thread: a.thread.clone(),
                    kind,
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
            let live_in_fulcrum = allowances.iter().any(|a| {
                !a.turn_only && a.thread == key.thread && a.kind == key.kind.as_str() && a.target == key.target
            });
            if !live_in_fulcrum {
                let composer_pending = match key.kind {
                    ShareKind::Clipboard => key.target.is_none() && pending_clip.contains(&key.thread),
                    ShareKind::Window | ShareKind::Display => pending_vis
                        .get(&key.thread)
                        .is_some_and(|t| t.kind() == key.kind && Some(t.target()) == key.target.as_deref()),
                    ShareKind::UseWindow | ShareKind::UseDisplay => pending_use
                        .get(&key.thread)
                        .is_some_and(|t| t.use_kind() == key.kind && Some(t.target()) == key.target.as_deref()),
                    ShareKind::DesktopSound => false,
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
                || ShareKind::from_word(&a.kind).is_none_or(|kind| {
                    self.has_allowance_holder(&AllowanceKey {
                        thread: a.thread.clone(),
                        kind,
                        target: a.target.clone(),
                    })
                })
        }));
        confirmed_pending
    }
}
