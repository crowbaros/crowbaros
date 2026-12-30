use super::{
    AgentController, AgentEffect, AgentEvent, FocusTarget, HistoryDelivery, Origin, ProjectPanel, ThreadAction,
    ThreadSource, Visit,
};
use crate::agent::controller::{GoalPlace, asks::waiting_in_record};
use crate::agent::types::ResumedThread;
use crowbar_protocol::lever::{GoalDestination, HistoryLink};

impl AgentController {
    pub(super) fn history_delivery(&mut self, delivery: HistoryDelivery) -> Vec<AgentEffect> {
        let (opening, source) = match delivery {
            HistoryDelivery::Source { request, source, .. }
                if self.project.goals().is_some_and(|panel| panel.opening(request)) =>
            {
                (true, source)
            }
            HistoryDelivery::Source { request, source, .. }
                if matches!(&self.in_hand.before_visit, Some(Visit::Goals { returning: Some(key), .. }
                    | Visit::Search { returning: Some(key), .. }) if *key == request) =>
            {
                (false, source)
            }
            other => return vec![AgentEffect::History(other)],
        };
        let mut effects = Vec::new();
        if self.drawer_up
            && self.state.connected()
            && self.can_open_desktop_target()
            && !self.confirm_delete()
            && !self.confirm_promotion()
        {
            if opening {
                self.visit_goal(source, &mut effects);
            } else if self.can_open_from_launcher() {
                if self.visiting_history() {
                    self.fetches.reading_history = true;
                    self.return_history(source, &mut effects);
                } else {
                    self.return_to_goal(source, &mut effects);
                }
            }
            self.composer
                .save_changes(&self.state, &self.in_hand, &self.project.linked.drafts, &mut effects);
        }
        effects
    }

    fn visit_goal(&mut self, source: Option<Box<ResumedThread>>, effects: &mut Vec<AgentEffect>) {
        let source = source.filter(|record| !self.stopping_threads().contains(&record.thread));
        let ProjectPanel::Goals(panel) = &mut self.project.panel else {
            return;
        };
        let Some(place) = panel.take_link() else {
            panel.stale(effects);
            return;
        };
        let target = &place.link;
        let row = self.state.threads().iter().find(|row| {
            row.thread == target.thread
                && !row.archived
                && row.closing.is_none()
                && row.project_choices.is_empty()
                && row.parent.as_ref().is_none_or(|parent| !parent.independent)
                && (row.project.as_ref() == Some(&panel.project)
                    || row.project.is_none() && row.parent.as_ref().is_some_and(|parent| parent.access.limited()))
        });
        let ask = target.request();
        let Some((source, row)) = source.zip(row).filter(|(source, _)| {
            source.thread == target.thread
                && ask
                    .as_ref()
                    .is_none_or(|link| self.state.request_waits(link) && waiting_in_record(link, source))
        }) else {
            panel.stale(effects);
            return;
        };
        let origin = ThreadAction::OpenConversation {
            project: panel.project.clone(),
            thread: panel.thread.clone(),
        };
        let link = HistoryLink {
            thread: target.thread.clone(),
            project: row.project.clone(),
            point: None,
            position: None,
        };
        let point = target.point();
        let visit = self.goal_visit(origin, place, true);
        self.project.close();
        self.fetches.reading_history = true;
        self.show_visited_thread(ThreadSource::History(link), effects);
        self.in_hand.before_visit = Some(visit);
        if ask.is_some() {
            self.asks.choose(ask);
            effects.push(AgentEffect::Focus(FocusTarget::Request));
        } else {
            self.read_turn(source.thread.clone(), point.turn, Some(point.message), effects);
        }
        effects.extend(self.update_event(AgentEvent::Resumed(*source)));
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
    }

    pub(in crate::agent::controller) fn goal_visit(
        &mut self,
        destination: ThreadAction,
        place: Box<GoalPlace>,
        detail: bool,
    ) -> Visit {
        Visit::Goals {
            origin: Origin {
                destination,
                place: self.in_hand.place(&self.state),
                input: None,
            },
            previous: self.in_hand.before_visit.take().map(Box::new),
            place,
            request: self.asks.place(&self.state),
            returning: None,
            detail,
        }
    }

    fn return_to_goal(&mut self, source: Option<Box<ResumedThread>>, effects: &mut Vec<AgentEffect>) {
        let Some(Visit::Goals {
            origin:
                Origin {
                    destination: ThreadAction::OpenConversation { thread, project },
                    place: previous,
                    ..
                },
            place,
            request,
            previous: prior_visit,
            ..
        }) = self.in_hand.before_visit.take()
        else {
            return;
        };
        let Some(source) = source.filter(|s| s.thread == thread && self.matches_conversation(&project, &thread)) else {
            self.apply_action(ThreadAction::List, effects);
            self.in_hand.before_list = None;
            self.state
                .show_error("The project conversation is no longer available.");
            return;
        };
        if let Some(previous) = previous {
            self.in_hand.remember(thread.clone(), previous);
        }
        self.project.close();
        self.show_visited_thread(ThreadSource::Project { thread, project }, effects);
        self.in_hand.before_visit = prior_visit.map(|visit| *visit);
        self.asks.restore_place(request.as_ref(), &self.state, &source);
        effects.extend(self.update_event(AgentEvent::Resumed(*source)));
        self.project.restore_goals(&self.state, place, effects);
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
    }

    pub(super) fn goal_detail(&mut self, effects: &mut Vec<AgentEffect>) {
        let Some(Visit::Goals { place, detail, .. }) = &mut self.in_hand.before_visit else {
            return;
        };
        let link = &place.link;
        if !*detail || self.state.thread() != Some(&link.thread) {
            return;
        }
        let Some(turn) = self.state.turns().iter().find(|t| t.turn == link.turn) else {
            if self.state.earlier_before().is_some_and(|before| before > link.turn) {
                return;
            }
            *detail = false;
            self.state
                .show_error("This turn is no longer available. Go back to check the goal.");
            return;
        };
        *detail = false;
        match &link.target {
            GoalDestination::Check { id } if turn.acts.iter().any(|a| a.id == *id) => {
                self.unfolded.opened_turns.insert(link.turn);
                self.unfolded.expanded_acts.insert(id.clone());
            }
            GoalDestination::Changes if turn.changes.is_some() => {
                if let Some(command) = self
                    .unfolded
                    .toggle_changes(&self.state, link.thread.clone(), link.turn, None)
                {
                    effects.push(AgentEffect::SendLeverCommand(command));
                }
            }
            GoalDestination::Changes | GoalDestination::Check { .. } => {
                self.state
                    .show_error("These details are no longer available. Go back to check the goal.");
            }
            _ => {}
        }
    }
}
