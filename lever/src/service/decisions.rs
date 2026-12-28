use super::Service;
use super::wire::{RequestOutcome, error_outcome, store_failed};
use crate::log::Log;
use crowbar_protocol::lever::{DECISION_VERSION, DecisionLink, ErrorCode, Reply as WireReply, ResumedWire};

impl Service {
    pub(super) fn list_decisions(&self, log: &mut Log) -> RequestOutcome {
        let read = self.thread_summaries(false, None).and_then(|threads| {
            self.recorded().decisions(
                &threads,
                self.goal_confirmations(),
                |peer| self.bridge_decision_reason(peer),
                true,
            )
        });
        match read {
            Ok(decisions) => RequestOutcome {
                reply: Some(
                    WireReply::Decisions {
                        version: DECISION_VERSION,
                        decisions,
                    }
                    .into(),
                ),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(err) => {
                store_failed(log, &err);
                error_outcome(
                    ErrorCode::StorageError,
                    "Could not check outstanding decisions. Try again.",
                )
            }
        }
    }

    fn decision_source(&self, link: &DecisionLink) -> Result<Option<ResumedWire>, String> {
        let record = self.recorded();
        let Some(group) = link.target.group() else {
            return Ok(None);
        };
        if !record.check_task_decision(link)? || self.closings().told(&link.thread).is_some() {
            return Ok(None);
        }
        let Some(mut source) = self.resume_snapshot(&link.thread)? else {
            return Ok(None);
        };
        if source.more
            && source.turns.first().is_some_and(|t| t.turn > link.turn)
            && !source.earlier_tasks.iter().any(|task| task.group == group)
        {
            let mut tasks = record.group_tasks(&link.thread, group)?;
            tasks.append(&mut source.earlier_tasks);
            source.earlier_tasks = tasks;
        }
        let tasks = source
            .turns
            .iter()
            .find(|turn| turn.turn == link.turn)
            .map_or(source.earlier_tasks.as_slice(), |turn| &turn.tasks);
        Ok(link.matches_tasks(tasks).then_some(source))
    }

    pub(super) fn open_decision(&self, link: DecisionLink, log: &mut Log) -> RequestOutcome {
        let source = self.decision_source(&link).unwrap_or_else(|err| {
            store_failed(log, &err);
            None
        });
        RequestOutcome {
            subscribe: source.as_ref().map(|record| record.thread.clone()),
            reply: Some(
                WireReply::DecisionSource {
                    link,
                    source: source.map(Box::new),
                }
                .into(),
            ),
            broadcasts: Vec::new(),
        }
    }
}
