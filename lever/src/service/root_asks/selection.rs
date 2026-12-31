use super::{Log, RootAskRecord, RootOutcome, RootRequest, Service};
use crate::service::action_worker::CopyStep;
use crate::service::wire::Broadcast;
use crowbar_ipc::root_helper::{AppliedChanges, is_valid_applied_record};
use crowbar_protocol::lever::{SystemCopyApplication, SystemCopyState as State, TaskSystemCopy};
use serde_json::Value;
use std::sync::mpsc;

fn applied(copy: &mut TaskSystemCopy, result: &Value) -> Option<()> {
    let mut changes: AppliedChanges = serde_json::from_value(result.clone()).ok()?;
    changes.changed.sort();
    if !changes.left.is_empty()
        || changes.changed != copy.selected
        || !is_valid_applied_record(&changes.record)
        || copy.pending_record.as_deref() != Some(changes.record.as_str())
    {
        return None;
    }
    copy.applied.push(SystemCopyApplication {
        record: changes.record,
        changed: changes.changed,
        ..SystemCopyApplication::default()
    });
    Some(())
}

impl Service {
    pub(super) fn can_apply_selection(&self, child: &str, turn: u64) -> bool {
        self.selection_for(child).is_some() && self.copy_assignment(child, turn).is_some()
    }

    pub(super) fn recheck_selection(
        &mut self,
        record: &RootAskRecord,
        pending: String,
        answer: mpsc::Sender<bool>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let child = &record.thread_id;
        let turn = record.turn;
        let Ok(request) = serde_json::from_str::<RootRequest>(&record.request) else {
            return Vec::new();
        };
        let Some(mut copy) = self.copy_assignment(child, turn).map(|assignment| assignment.copy) else {
            return Vec::new();
        };
        if copy.state != State::Asking
            || copy.id.is_none()
            || request.delegated_copy() != copy.id.as_deref()
            || request.thread_id() != Some(child)
            || copy.selected.is_empty()
        {
            return Vec::new();
        }
        let RootRequest::Act { act: expected, .. } = request else {
            return Vec::new();
        };
        let Some(args) = self.selection_arguments(child, &copy) else {
            return Vec::new();
        };
        copy.state = State::Checking;
        copy.pending_record = Some(pending);
        let Ok(events) = self.save_copy(child, turn, &mut copy, log) else {
            return Vec::new();
        };
        let step = CopyStep::Recheck { expected, answer };
        let _ = self.start_copy_step(child, turn, step, "system_copy_apply", args, log);
        events
    }

    pub(in crate::service) fn record_copy_answer(
        &mut self,
        record: &RootAskRecord,
        outcome: Option<&RootOutcome>,
        log: &mut Log,
    ) -> (Vec<Broadcast>, bool) {
        let child = &record.thread_id;
        let turn = record.turn;
        let Some(mut copy) = self
            .recorded()
            .task_for_child(child)
            .ok()
            .flatten()
            .filter(|(_, task)| task.child.as_ref().is_some_and(|child| child.turn == turn))
            .and_then(|(_, task)| task.system_copy)
        else {
            return (Vec::new(), false);
        };
        let Ok(request) = serde_json::from_str::<RootRequest>(&record.request) else {
            return (Vec::new(), false);
        };
        if copy.id.is_none()
            || copy.owner.as_ref() != Some(child)
            || request.delegated_copy() != copy.id.as_deref()
            || request.thread_id() != Some(child)
            || !matches!(
                copy.state,
                State::Asking | State::Checking | State::Applying | State::Stale
            )
        {
            return (Vec::new(), false);
        }
        copy.state = match outcome {
            Some(RootOutcome::Refused) => State::Refused,
            Some(RootOutcome::Stopped) => State::Stopped,
            Some(RootOutcome::NotApplied(_)) => State::NotApplied,
            Some(RootOutcome::Stale(_)) => State::Stale,
            Some(RootOutcome::Ran { result, .. })
                if copy.state == State::Applying && applied(&mut copy, result).is_some() =>
            {
                State::Applied
            }
            _ if copy.state == State::Applying => State::Interrupted,
            None => State::Stopped,
            _ => State::Failed,
        };
        if copy.state == State::Interrupted {
            self.schedule_system_check();
        } else {
            copy.pending_record = None;
        }
        self.clear_copy_selection(child);
        match self.save_copy(child, turn, &mut copy, log) {
            Ok(events) => (events, copy.state == State::Applied),
            Err(_) => {
                self.schedule_system_check();
                (Vec::new(), false)
            }
        }
    }
}
