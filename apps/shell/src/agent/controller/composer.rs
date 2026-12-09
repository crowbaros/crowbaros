// SPDX-License-Identifier: MIT
use std::collections::{HashMap, HashSet};

use super::types::{AgentEffect, StagedQuote, UnsentThreadDraft};
use crate::agent::slash;
use crate::agent::state::AgentState;
use crate::agent::types::draft_after_send;

const UNSENT_DRAFT_PREFIX: &str = "draft:";

#[derive(Debug)]
pub(super) struct Composer {
    pub(super) drafts: HashMap<String, String>,
    pub(super) quotes: HashMap<String, Vec<StagedQuote>>,
    pub(super) current_draft: String,
    pub(super) submitted: Option<(String, String)>,
    pub(super) submitted_quotes: Option<(String, Vec<u64>)>,
    pub(super) said_of: Option<String>,
    pub(super) unsent_threads: Vec<UnsentThreadDraft>,
    pub(super) active_unsent: Option<String>,
    next_quote_id: u64,
    next_unsent_id: u64,
}

impl Composer {
    pub(super) fn new() -> Self {
        Self {
            drafts: HashMap::new(),
            quotes: HashMap::new(),
            current_draft: String::new(),
            submitted: None,
            submitted_quotes: None,
            said_of: None,
            unsent_threads: Vec::new(),
            active_unsent: None,
            next_quote_id: 1,
            next_unsent_id: 1,
        }
    }

    pub(super) fn active_key(&self, state: &AgentState) -> String {
        if let Some(thread) = state.thread() {
            thread.to_string()
        } else if let Some(unsent) = &self.active_unsent {
            unsent.clone()
        } else {
            String::new()
        }
    }

    pub(super) fn allocate_unsent(&mut self) -> String {
        let id = format!("{UNSENT_DRAFT_PREFIX}{}", self.next_unsent_id);
        self.next_unsent_id += 1;
        id
    }

    pub(super) fn current_quotes(&self, state: &AgentState) -> Vec<StagedQuote> {
        let key = self.active_key(state);
        self.quotes.get(&key).cloned().unwrap_or_default()
    }

    pub(super) fn has_current_quotes(&self, state: &AgentState) -> bool {
        let key = self.active_key(state);
        self.quotes.get(&key).is_some_and(|list| !list.is_empty())
    }

    pub(super) fn clear_quotes(&mut self, state: &AgentState) -> bool {
        let key = self.active_key(state);
        self.quotes.remove(&key).is_some_and(|list| !list.is_empty())
    }

    pub(super) fn add_quote(
        &mut self,
        state: &AgentState,
        preview: String,
        markdown: String,
        is_code: bool,
        code_language: Option<String>,
        comment: String,
    ) -> u64 {
        let id = self.next_quote_id;
        self.next_quote_id += 1;
        let key = self.active_key(state);
        self.quotes.entry(key).or_default().push(StagedQuote {
            id,
            preview,
            markdown,
            is_code,
            code_language,
            comment,
        });
        id
    }

    pub(super) fn update_quote(&mut self, state: &AgentState, id: u64, comment: String) -> bool {
        let key = self.active_key(state);
        let Some(list) = self.quotes.get_mut(&key) else {
            return false;
        };
        let Some(quote) = list.iter_mut().find(|q| q.id == id) else {
            return false;
        };
        if quote.comment == comment {
            return false;
        }
        quote.id = self.next_quote_id;
        self.next_quote_id += 1;
        quote.comment = comment;
        true
    }

    pub(super) fn remove_quote(&mut self, state: &AgentState, id: u64) -> bool {
        let key = self.active_key(state);
        let Some(list) = self.quotes.get_mut(&key) else {
            return false;
        };
        let before = list.len();
        list.retain(|q| q.id != id);
        let removed = list.len() != before;
        if list.is_empty() {
            self.quotes.remove(&key);
        }
        removed
    }

    pub(super) fn sync_current_text(&mut self, state: &AgentState, text: &str) {
        if state.list_view() {
            return;
        }
        let meaningful = has_meaningful_draft_text(text);
        if let Some(thread) = state.thread() {
            if text.trim().is_empty() {
                self.drafts.remove(thread);
            } else {
                self.drafts.insert(thread.to_string(), text.to_string());
            }
            return;
        }
        if meaningful {
            let id = match &self.active_unsent {
                Some(id) => id.clone(),
                None => {
                    let id = self.allocate_unsent();
                    self.active_unsent = Some(id.clone());
                    id
                }
            };
            self.drafts.insert(id.clone(), text.to_string());
            let entry = UnsentThreadDraft {
                id: id.clone(),
                text: text.to_string(),
                instance: state.active_instance().map(str::to_string),
                model: state.new_thread_model(),
            };
            if let Some(existing) = self.unsent_threads.iter_mut().find(|d| d.id == id) {
                *existing = entry;
            } else {
                self.unsent_threads.insert(0, entry);
            }
        } else if let Some(id) = self.active_unsent.clone() {
            self.drafts.remove(&id);
            self.unsent_threads.retain(|d| d.id != id);
        } else {
            self.drafts.remove("");
        }
    }

    pub(super) fn discard_unsent(&mut self, id: &str) -> bool {
        let before = self.unsent_threads.len();
        self.unsent_threads.retain(|d| d.id != id);
        self.drafts.remove(id);
        self.quotes.remove(id);
        let was_active = self.active_unsent.as_deref() == Some(id);
        if was_active {
            self.active_unsent = None;
        }
        before != self.unsent_threads.len() || was_active
    }

    /// Drops only the virtual unsent-thread row after Lever acknowledges `Sent`,
    /// never removing reconciled drafts or quotes on real threads.
    pub(super) fn finish_sent_unsent(&mut self, key: &str) {
        if !key.starts_with(UNSENT_DRAFT_PREFIX) {
            return;
        }
        self.unsent_threads.retain(|d| d.id != key);
        if self.active_unsent.as_deref() == Some(key) {
            self.active_unsent = None;
        }
    }

    /// Refreshes the active unsent draft row's harness/Model metadata after a picker change.
    pub(super) fn refresh_active_unsent_meta(&mut self, state: &AgentState) {
        if state.thread().is_some() {
            return;
        }
        let Some(id) = self.active_unsent.as_deref() else {
            return;
        };
        if let Some(entry) = self.unsent_threads.iter_mut().find(|d| d.id == id) {
            entry.instance = state.active_instance().map(str::to_string);
            entry.model = state.new_thread_model();
        }
    }

    pub(super) fn draft_thread_ids(&self) -> HashSet<String> {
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
        out
    }

    pub(super) fn has_current_content(&self, state: &AgentState) -> bool {
        has_meaningful_draft_text(&self.current_draft) || !self.current_quotes(state).is_empty()
    }

    pub(super) fn set_composer_text_only(&mut self, text: impl Into<String>, effects: &mut Vec<AgentEffect>) {
        let text = text.into();
        self.current_draft.clone_from(&text);
        if let Some(prev) = effects
            .iter_mut()
            .rev()
            .find(|e| matches!(e, AgentEffect::SetComposerText(_)))
        {
            *prev = AgentEffect::SetComposerText(text);
        } else {
            effects.push(AgentEffect::SetComposerText(text));
        }
    }
}

pub(super) fn has_meaningful_draft_text(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty() && matches!(slash::typed(trimmed), slash::Typed::Words)
}

/// The key a thread's unsent words are kept under: its ID, or nothing for
/// the thread that has not begun.
pub(super) fn draft_key(state: &AgentState) -> String {
    state.thread().map_or_default(str::to_string)
}

/// Composes staged quote+comment cards and optional overall message text into
/// clean Markdown for Lever and every harness.
pub(crate) fn compose_message_with_quotes(quotes: &[StagedQuote], draft: &str) -> String {
    let trimmed_draft = draft.trim();
    if quotes.is_empty() {
        return trimmed_draft.to_string();
    }
    let mut sections: Vec<String> = Vec::with_capacity(quotes.len() + usize::from(!trimmed_draft.is_empty()));
    for quote in quotes {
        let quoted = if quote.is_code {
            quote.markdown.trim_end().to_string()
        } else {
            blockquote_lines(quote.markdown.trim_end())
        };
        let comment = quote.comment.trim();
        if comment.is_empty() {
            sections.push(quoted);
        } else {
            sections.push(format!("{quoted}\n\n{comment}"));
        }
    }
    if !trimmed_draft.is_empty() {
        sections.push(trimmed_draft.to_string());
    }
    sections.join("\n\n")
}

fn blockquote_lines(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            if line.is_empty() {
                ">".to_string()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reconciles staged quotes when Lever acknowledges `Sent`, removing only the
/// quote IDs included in the sent message and preserving any added in flight.
pub(crate) fn reconcile_quotes_on_sent(
    quotes: &mut HashMap<String, Vec<StagedQuote>>,
    submitted_key: &str,
    new_thread_key: &str,
    sent_ids: &[u64],
) {
    let Some(mut remaining) = quotes.remove(submitted_key) else {
        return;
    };
    remaining.retain(|q| !sent_ids.contains(&q.id));
    if remaining.is_empty() {
        return;
    }
    if submitted_key == new_thread_key {
        quotes.insert(submitted_key.to_string(), remaining);
    } else {
        quotes.entry(new_thread_key.to_string()).or_default().extend(remaining);
    }
}

/// Reconciles `drafts` when Lever acknowledges `Sent` for
/// `(submitted_key, submitted_text)`.
pub(crate) fn reconcile_draft_on_sent(
    drafts: &mut HashMap<String, String>,
    submitted_key: &str,
    new_thread_key: &str,
    submitted_text: &str,
    open_input: Option<&str>,
) -> Option<String> {
    let store = |drafts: &mut HashMap<String, String>, key: &str, text: &str| {
        if !has_meaningful_draft_text(text) {
            drafts.remove(key);
        } else {
            drafts.insert(key.to_string(), text.to_string());
        }
    };
    match open_input {
        Some(current) => {
            if let Some(next) = draft_after_send(current, submitted_text) {
                drafts.remove(submitted_key);
                store(drafts, new_thread_key, &next);
                Some(next)
            } else {
                if submitted_key != new_thread_key {
                    drafts.remove(submitted_key);
                }
                store(drafts, new_thread_key, current);
                None
            }
        }
        None => {
            let stored = drafts.get(submitted_key).cloned();
            if let Some(stored) = stored {
                if let Some(next) = draft_after_send(&stored, submitted_text) {
                    drafts.remove(submitted_key);
                    store(drafts, new_thread_key, &next);
                } else if submitted_key != new_thread_key {
                    drafts.remove(submitted_key);
                    store(drafts, new_thread_key, &stored);
                }
            }
            None
        }
    }
}
