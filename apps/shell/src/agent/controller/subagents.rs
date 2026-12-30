// SPDX-License-Identifier: MIT
use super::{AgentEffect, AgentState, FocusTarget};
use crate::agent::types::{AgentCommand, SubagentTarget};
use std::collections::HashMap;

#[derive(Clone, Default, Debug)]
pub(crate) struct Draft {
    pub(crate) text: String,
    pub(crate) sending: Option<String>,
    pub(crate) stopping: bool,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Drafts(HashMap<SubagentTarget, Draft>);

impl Drafts {
    pub(super) fn get(&self, state: &AgentState, id: Option<&str>) -> Draft {
        id.and_then(|id| state.find_subagent(id))
            .and_then(|(_, sub)| sub.target(state.thread()?))
            .and_then(|target| self.0.get(&target).cloned())
            .unwrap_or_default()
    }

    pub(super) fn forget_finished(&mut self, state: &AgentState) {
        self.0.retain(|target, _| {
            state.thread() != Some(&target.thread)
                || state.find_subagent(&target.id).is_some_and(|(_, sub)| {
                    sub.state.is_working() && sub.controls.as_ref().is_none_or(|c| c.run == target.run)
                })
        });
    }

    pub(super) fn edit(&mut self, state: &AgentState, target: &SubagentTarget, text: String) {
        if !Self::matches(state, target, true) {
            return;
        }
        let draft = self.0.entry(target.clone()).or_default();
        if draft.text != text {
            draft.text = text;
            draft.error = None;
        }
    }

    fn matches(state: &AgentState, target: &SubagentTarget, message: bool) -> bool {
        state.connected()
            && state.thread() == Some(&target.thread)
            && state.find_subagent(&target.id).is_some_and(|(turn, sub)| {
                sub.state.is_working()
                    && sub.controls.as_ref().is_some_and(|c| {
                        c.run == target.run
                            && !c.stopping
                            && if message {
                                c.steer && turn.open_requests_of(&target.id).next().is_none()
                            } else {
                                c.stop
                            }
                    })
            })
    }

    pub(super) fn send(
        &mut self,
        state: &AgentState,
        target: SubagentTarget,
        message: bool,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        if !Self::matches(state, &target, message) {
            return false;
        }
        let draft = self.0.entry(target.clone()).or_default();
        if draft.stopping {
            return false;
        }
        let text = if message {
            if draft.sending.is_some() || draft.text.trim().is_empty() {
                return false;
            }
            draft.sending = Some(draft.text.clone());
            draft.sending.clone()
        } else {
            draft.stopping = true;
            None
        };
        draft.error = None;
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::ControlSubagent {
            target,
            text,
        }));
        effects.push(AgentEffect::Focus(if message {
            FocusTarget::SubagentInput
        } else {
            FocusTarget::Surface
        }));
        effects.push(AgentEffect::NotifyDrawer);
        true
    }

    pub(super) fn controlled(
        &mut self,
        target: &SubagentTarget,
        message: bool,
        error: Option<String>,
    ) -> Vec<AgentEffect> {
        let mut effects = Vec::new();
        let Some(draft) = self.0.get_mut(target) else {
            return effects;
        };
        if message {
            let Some(sent) = draft.sending.take() else {
                return effects;
            };
            if error.is_none() && draft.text == sent {
                draft.text.clear();
                effects.push(AgentEffect::ClearSubagentInput(target.clone(), sent));
            }
        } else {
            draft.stopping = false;
        }
        draft.error = error;
        if draft.text.is_empty() && draft.error.is_none() && draft.sending.is_none() && !draft.stopping {
            self.0.remove(target);
        }
        effects.push(AgentEffect::NotifyDrawer);
        effects
    }
}
