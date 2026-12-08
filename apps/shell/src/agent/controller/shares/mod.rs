// SPDX-License-Identifier: MIT
use std::collections::{HashMap, HashSet};

use super::types::{AgentEffect, ClipboardShareMode, ShareKind, ShareMenuKind, VisualShareMode, VisualShareTarget};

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
