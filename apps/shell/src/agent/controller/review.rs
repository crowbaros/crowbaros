// SPDX-License-Identifier: MIT
use super::{AgentEffect, AgentState};
use crate::agent::types::{AgentCommand, AgentEvent, ResumedThread};
use std::sync::Arc;

#[derive(Debug, Default)]
pub(super) struct Review {
    waiting: Option<(String, String)>,
    parent: Option<Arc<AgentState>>,
}

impl Review {
    pub(super) fn parent(&self, state: &AgentState) -> Option<Arc<AgentState>> {
        let link = state.visible_parent()?;
        self.parent
            .as_ref()
            .filter(|p| p.thread() == Some(&link.thread))
            .cloned()
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    fn open(&mut self, child: &ResumedThread, effects: &mut Vec<AgentEffect>) {
        self.clear();
        if let Some(link) = &child.parent {
            self.waiting = Some((child.thread.clone(), link.thread.clone()));
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReviewParent {
                thread: child.thread.clone(),
            }));
        }
    }

    fn receive(&mut self, state: &AgentState, thread: &str, parent: Option<&ResumedThread>) -> bool {
        let Some((child, expected)) = self.waiting.as_ref() else {
            return false;
        };
        if thread != child
            || state.thread() != Some(thread)
            || state.task_parent().is_none_or(|link| &link.thread != expected)
            || parent.is_some_and(|p| &p.thread != expected || p.parent.is_some())
        {
            return false;
        }
        self.waiting = None;
        if let Some(parent) = parent {
            let mut record = AgentState::new(false);
            record.apply(AgentEvent::Resumed(parent.clone()), false);
            self.parent = Some(Arc::new(record));
        }
        true
    }

    pub(super) fn update(&mut self, state: &AgentState, event: &AgentEvent, effects: &mut Vec<AgentEffect>) -> bool {
        match event {
            AgentEvent::Connected { resumed, .. } => {
                self.clear();
                if let Some(record) = resumed {
                    self.open(record, effects);
                }
            }
            AgentEvent::Resumed(r) | AgentEvent::Recovered(r) if state.thread() == Some(&r.thread) => {
                self.open(r, effects);
            }
            AgentEvent::ReviewParent { thread, parent } => return self.receive(state, thread, parent.as_deref()),
            AgentEvent::Disconnected => self.clear(),
            AgentEvent::Lifecycle { thread, .. }
                if state.thread() == Some(thread) || state.task_parent().is_some_and(|p| &p.thread == thread) =>
            {
                self.clear();
                return true;
            }
            _ => {
                if let Some(record) = self.parent.as_mut()
                    && event
                        .record_thread()
                        .is_some_and(|thread| record.thread() == Some(thread))
                {
                    return Arc::make_mut(record).apply(event.clone(), false);
                }
            }
        }
        false
    }
}
