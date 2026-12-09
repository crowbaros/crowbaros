// SPDX-License-Identifier: MIT
use std::collections::HashMap;

use super::types::AgentEffect;
use crate::agent::slash;
use crate::agent::state::AgentState;
use crate::agent::types::draft_after_send;

#[derive(Debug)]
pub(super) struct Composer {
    pub(super) drafts: HashMap<String, String>,
    pub(super) current_draft: String,
    pub(super) submitted: Option<(String, String)>,
    pub(super) said_of: Option<String>,
}

impl Composer {
    pub(super) fn new() -> Self {
        Self {
            drafts: HashMap::new(),
            current_draft: String::new(),
            submitted: None,
            said_of: None,
        }
    }

    pub(super) fn set_composer_text_only(&mut self, text: impl Into<String>, effects: &mut Vec<AgentEffect>) {
        let text = text.into();
        self.current_draft = text.clone();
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

/// The key a thread's unsent words are kept under: its ID, or nothing for
/// the thread that has not begun.
pub(super) fn draft_key(state: &AgentState) -> String {
    state.thread().map(str::to_string).unwrap_or_default()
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
        if text.trim().is_empty() || slash::is_drawer_command(text) {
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
