// SPDX-License-Identifier: MIT
use super::{AgentEffect, AgentState, Composer, UNSENT_DRAFT_PREFIX, UnsentThreadDraft, has_meaningful_draft_text};
use crate::agent::controller::{DraftArchive, LinkedDraft, Submission, ThreadsInHand};
use crate::agent::types::AgentCommand;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const INTERRUPTED: &str = "The copy was interrupted. Nothing was sent. Try again or choose a folder.";

#[derive(Debug)]
pub(in crate::agent::controller) struct Archive {
    latest: Arc<DraftArchive>,
    next_key: u128,
}

impl Composer {
    pub(in crate::agent::controller) fn restore(&mut self, archive: DraftArchive, seed: u128) {
        self.next_unsent_id = archive.last_draft + 1;
        self.next_quote_id = archive.last_quote + 1;
        self.next_image_id = archive.last_image + 1;
        self.next_document_id = archive.last_document + 1;
        self.secrets.last_id = archive.last_secret;
        self.secrets.labels.clone_from(&archive.secrets);
        self.secrets.clear(None);
        self.unsent_threads.clone_from(&archive.drafts);
        self.drafts.clone_from(&archive.followups);
        self.drafts.retain(|_, text| !text.is_empty());
        self.rechecks.clone_from(&archive.rechecks);
        for draft in &archive.drafts {
            if !draft.text.is_empty() {
                self.drafts.insert(draft.id.clone(), draft.text.clone());
            }
        }
        self.quotes.clone_from(&archive.quotes);
        self.attached_images.clone_from(&archive.images);
        self.attached_documents.clone_from(&archive.documents);
        self.delegates.clone_from(&archive.delegates);
        self.goals.clone_from(&archive.goals);
        self.workspaces.clone_from(&archive.workspaces);
        for workspace in self.workspaces.values_mut() {
            workspace.fail(INTERRUPTED.into());
        }
        self.submitted = archive.pending.iter().cloned().collect();
        self.archive = Some(Archive {
            next_key: seed,
            latest: Arc::new(archive),
        });
    }

    pub(in crate::agent::controller) fn pending_key(&self) -> Option<&str> {
        self.first_message()?.key.as_deref()
    }

    fn first_message(&self) -> Option<&Submission> {
        self.submitted.iter().find(|sent| sent.key.is_some())
    }

    pub(in crate::agent::controller) fn submission_from(&self, thread: Option<&str>) -> Option<&Submission> {
        self.submitted.iter().find(|sent| sent.is_from(thread))
    }

    pub(in crate::agent::controller) fn forget_submission(&mut self, thread: Option<&str>) -> Option<Submission> {
        let at = self.submitted.iter().position(|sent| sent.is_from(thread))?;
        Some(self.submitted.remove(at))
    }

    pub(in crate::agent::controller) fn sent_draft(&self) -> Option<&str> {
        self.submitted
            .iter()
            .map(|sent| sent.owner.as_str())
            .find(|owner| is_draft(owner))
    }

    pub(in crate::agent::controller) fn pending_owner(&self) -> Option<&str> {
        self.first_message().map(|sent| sent.owner.as_str())
    }

    pub(in crate::agent::controller) fn pending_thread(&self) -> Option<&str> {
        self.pending_owner().filter(|owner| !is_draft(owner))
    }

    pub(in crate::agent::controller) fn receipt_for_other_draft(&self, state: &AgentState) -> bool {
        if let Some(thread) = self.pending_thread() {
            return state.thread() != Some(thread);
        }
        self.pending_owner().is_some_and(|owner| {
            self.active_unsent.as_deref() != Some(owner) || state.thread().is_some() || state.list_view()
        })
    }

    fn receipt_key(&self, state: &AgentState) -> Option<&str> {
        self.pending_key()
            .filter(|_| state.connected() && !self.checking_receipt && self.waiting_for_save.is_none())
    }

    pub(in crate::agent::controller) fn retryable_receipt(&self, state: &AgentState) -> Option<&str> {
        self.receipt_key(state)
            .filter(|_| !state.is_busy() && !state.sends_from(self.pending_thread()))
    }

    pub(in crate::agent::controller) fn retry_receipt(
        &mut self,
        state: &mut AgentState,
        expected: Option<&str>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let Some(key) = self.retryable_receipt(state) else {
            return false;
        };
        if expected.is_some_and(|id| id != key) {
            return false;
        }
        if !self.receipt_for_other_draft(state) {
            state.clear_error();
        }
        self.request_receipt(state, effects);
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
        true
    }

    pub(in crate::agent::controller) fn request_receipt(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        if let Some(key) = self.receipt_key(state) {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ResolveDraft {
                key: key.to_owned(),
            }));
            self.checking_receipt = true;
        }
    }

    pub(in crate::agent::controller) fn next_key(&mut self, owner: &str) -> Option<String> {
        if !self.unsent_threads.iter().any(|draft| draft.id == owner) {
            return None;
        }
        self.operation_key()
    }

    pub(in crate::agent::controller) fn operation_key(&mut self) -> Option<String> {
        let archive = self.archive.as_mut()?;
        let key = archive.next_key;
        archive.next_key = key.wrapping_add(1);
        Some(format!("{key:032x}"))
    }

    pub(in crate::agent::controller) fn draft_thread_ids(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        for (key, text) in &self.drafts {
            if !key.is_empty() && !key.starts_with(UNSENT_DRAFT_PREFIX) && has_meaningful_draft_text(text) {
                out.insert(key.clone());
            }
        }
        for (key, quotes) in &self.quotes {
            if !key.is_empty() && !key.starts_with(UNSENT_DRAFT_PREFIX) && !quotes.is_empty() {
                out.insert(key.clone());
            }
        }
        for (key, images) in &self.attached_images {
            if !key.is_empty() && !key.starts_with(UNSENT_DRAFT_PREFIX) && !images.is_empty() {
                out.insert(key.clone());
            }
        }
        for (key, docs) in &self.attached_documents {
            if !key.is_empty() && !key.starts_with(UNSENT_DRAFT_PREFIX) && !docs.is_empty() {
                out.insert(key.clone());
            }
        }
        for key in self.delegates.keys().chain(self.secrets.labels.keys()) {
            if !key.is_empty() && !key.starts_with(UNSENT_DRAFT_PREFIX) {
                out.insert(key.clone());
            }
        }
        out.extend(self.goals.keys().cloned());
        out.extend(self.pending_thread().map(str::to_owned));
        out
    }

    pub(in crate::agent::controller) fn saved_followup(&self, thread: &str) -> Option<&String> {
        self.archive.as_ref()?.latest.followups.get(thread)
    }

    pub(in crate::agent::controller) fn save_changes(
        &mut self,
        state: &AgentState,
        in_hand: &ThreadsInHand,
        linked: &[LinkedDraft],
        effects: &mut Vec<AgentEffect>,
    ) {
        let followups = self.draft_thread_ids();
        let Some(archive) = &mut self.archive else {
            return;
        };
        let last = &archive.latest;
        let history = &in_hand.history;
        let transient = in_hand.before_visit.is_some()
            || (!state.connected() && state.list_view() && in_hand.before_list.is_none());
        let active = if transient { &last.active } else { &self.active_unsent };
        let active = active
            .as_ref()
            .filter(|id| self.unsent_threads.iter().any(|d| &d.id == *id));
        let listed = if transient {
            last.listed
        } else {
            state.list_view()
                && (!self.unsent_threads.is_empty()
                    || history.selected.is_some()
                    || history.focused.is_some()
                    || history.list.focus.is_some()
                    || !history.list.expanded.is_empty())
        };
        let pending = self.submitted.iter().find(|submission| submission.key.is_some());
        let owners = || self.unsent_threads.iter().map(|d| &d.id).chain(&followups);
        if last.linked == linked
            && &last.history == history
            && last.active.as_ref() == active
            && last.listed == listed
            && last.pending.as_ref() == pending
            && last.drafts == self.unsent_threads
            && last.followups.len() == followups.len()
            && followups.iter().all(|id| {
                last.followups
                    .get(id)
                    .is_some_and(|t| Some(t).filter(|s| !s.is_empty()) == self.drafts.get(id))
            })
            && owners().all(|id| {
                self.rechecks.get(id) == last.rechecks.get(id)
                    && self.quotes.get(id) == last.quotes.get(id)
                    && self.attached_images.get(id) == last.images.get(id)
                    && self.attached_documents.get(id) == last.documents.get(id)
                    && self.secrets.labels.get(id) == last.secrets.get(id)
                    && self.delegates.get(id) == last.delegates.get(id)
                    && self.goals.get(id) == last.goals.get(id)
                    && self.workspaces.get(id) == last.workspaces.get(id)
            })
        {
            return;
        }
        let mut drafts = DraftArchive {
            linked: linked.to_vec(),
            history: history.clone(),
            active: active.cloned(),
            listed,
            drafts: self.unsent_threads.clone(),
            pending: pending.cloned(),
            last_draft: self.next_unsent_id - 1,
            last_quote: self.next_quote_id - 1,
            last_image: self.next_image_id - 1,
            last_document: self.next_document_id - 1,
            last_secret: self.secrets.last_id,
            ..DraftArchive::default()
        };
        for id in owners() {
            if !id.starts_with(UNSENT_DRAFT_PREFIX) {
                drafts
                    .followups
                    .insert(id.clone(), self.drafts.get(id).cloned().unwrap_or_default());
                copy_owner(id, &self.rechecks, &mut drafts.rechecks);
                copy_owner(id, &self.goals, &mut drafts.goals);
            }
            copy_owner(id, &self.quotes, &mut drafts.quotes);
            copy_owner(id, &self.attached_images, &mut drafts.images);
            copy_owner(id, &self.attached_documents, &mut drafts.documents);
            copy_owner(id, &self.secrets.labels, &mut drafts.secrets);
            copy_owner(id, &self.delegates, &mut drafts.delegates);
            copy_owner(id, &self.workspaces, &mut drafts.workspaces);
        }
        let next = Arc::new(drafts);
        archive.latest = next.clone();
        effects.push(AgentEffect::SaveDrafts(next));
    }

    pub(in crate::agent::controller) fn restore_selection(
        &mut self,
        state: &mut AgentState,
        draft: &UnsentThreadDraft,
    ) {
        self.active_unsent = (!draft.id.is_empty()).then(|| draft.id.clone());
        if let Some(side) = &draft.side {
            state.begin_side(side);
            return;
        }
        state.choose_destination(draft.project.clone());
        state.restore_new_thread_pick(
            draft.instance.as_deref(),
            draft.inherited_instance,
            draft.model.as_deref(),
            draft.mode.clone(),
            draft.effort.clone(),
            draft.switches.clone(),
        );
    }

    pub(in crate::agent::controller) fn submit(
        &mut self,
        submission: Submission,
        effect: AgentEffect,
        effects: &mut Vec<AgentEffect>,
    ) {
        if submission.key.is_some() {
            self.waiting_for_save = Some(effect);
        } else {
            effects.push(effect);
        }
        self.submitted.retain(|sent| sent.owner != submission.owner);
        self.submitted.push(submission);
    }
}

impl Submission {
    fn is_from(&self, thread: Option<&str>) -> bool {
        thread.map_or_else(|| is_draft(&self.owner), |thread| self.owner == thread)
    }
}

fn is_draft(owner: &str) -> bool {
    owner.is_empty() || owner.starts_with(UNSENT_DRAFT_PREFIX)
}

fn copy_owner<T: Clone>(key: &str, source: &HashMap<String, T>, destination: &mut HashMap<String, T>) {
    if let Some(value) = source.get(key) {
        destination.insert(key.to_owned(), value.clone());
    }
}
