// SPDX-License-Identifier: MIT

use super::{AgentController, AgentEffect, FocusTarget, Visit};
use crate::agent::controller::asks::waiting_in_record;
use crate::agent::types::{AgentEvent, RequestState, ResumedThread, ThreadSource};
use crowbar_protocol::lever::{DecisionLink, DecisionTarget, ForkMessage};

fn task_location(link: &DecisionLink, source: &ResumedThread) -> Option<u64> {
    let turn = source.turns.iter().find(|turn| turn.turn == link.turn);
    let tasks = turn.map_or(&source.earlier_tasks, |turn| &turn.tasks);
    if !link.matches_tasks(tasks) {
        return None;
    }
    Some(turn.or_else(|| source.turns.first())?.turn)
}

impl AgentController {
    pub(super) fn receive_decision(
        &mut self,
        link: DecisionLink,
        source: Option<Box<ResumedThread>>,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<Box<ResumedThread>> {
        if self.in_hand.opening_request.as_ref() != Some(&link) {
            return None;
        }
        self.in_hand.opening_request = None;
        let source = source.filter(|s| self.drawer_up && s.thread == link.thread && self.can_follow_decision(&link))?;
        let request = link.request();
        let location = if let Some(request) = &request {
            if !waiting_in_record(request, &source) {
                return None;
            }
            None
        } else {
            Some(task_location(&link, &source)?)
        };
        let origin = self.visit_origin();
        let unsaved_input = match &self.in_hand.before_visit {
            Some(Visit::Decision { unsaved_input, .. }) => unsaved_input.clone(),
            _ => self.composer.unsaved_input(&self.state),
        };
        self.project.close();
        self.show_thread(ThreadSource::Conversation(link.thread.clone()), true, effects);
        if self.menu().is_some() {
            self.slash_menu.dismiss_for(self.composer.current_draft.clone());
        }
        self.asks.choose(request);
        if let Some(turn) = location {
            self.read_turn(link.thread.clone(), turn, Some(ForkMessage::Message), effects);
            effects.push(AgentEffect::Focus(FocusTarget::TaskDecision));
        } else {
            effects.push(AgentEffect::Focus(FocusTarget::Request));
        }
        self.in_hand.before_visit = Some(Visit::Decision {
            origin,
            link,
            unsaved_input,
        });
        Some(source)
    }

    pub(super) fn check_opening_decision(&mut self, event: &AgentEvent) {
        let Some(link) = &self.in_hand.opening_request else {
            return;
        };
        let cancelled = match event {
            AgentEvent::Disconnected | AgentEvent::Connected { .. } => true,
            AgentEvent::Lifecycle { thread, .. } => *thread == link.thread,
            AgentEvent::Request { thread, turn, request } => {
                *thread == link.thread
                    && *turn == link.turn
                    && request.state != RequestState::Waiting
                    && matches!(&link.target, DecisionTarget::Request { id } if *id == request.id)
            }
            AgentEvent::ShareRequest { thread, turn, request } => {
                *thread == link.thread
                    && *turn == link.turn
                    && request.state != RequestState::Waiting
                    && matches!(&link.target, DecisionTarget::Share { id } if *id == request.id)
            }
            AgentEvent::Task { thread, task }
                if *thread == link.thread && Some(task.group.as_str()) == link.target.group() =>
            {
                match &link.target {
                    DecisionTarget::Start { task: id, .. } => {
                        *id == task.id && !link.matches_tasks(std::slice::from_ref(task))
                    }
                    DecisionTarget::Recovery { revision, .. } | DecisionTarget::Review { revision, .. } => {
                        task.group_stopped || task.recovery.is_none_or(|r| r.revision != *revision)
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if cancelled {
            self.in_hand.opening_request = None;
        }
    }
}
