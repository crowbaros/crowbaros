use super::*;
use crate::service::reminder::Authority;

impl Service {
    fn checked_reminder_access(
        &self,
        child: &str,
        active: &WorkingTurn,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<Authority, Facts> {
        let record = self.recorded();
        let authority = record.reminder_authority(child, active.turn)?;
        if result.unanswered {
            return Err(Facts::TimedOut);
        }
        if self.parent_starting(child, active)
            || self.starting_own_turn(child)
            || record.assignment_paused(child).map_err(|_| Facts::Storage)?
        {
            return Err(Facts::Paused);
        }
        if folders.revision != self.project_revision() {
            return Err(Facts::Recheck);
        }
        if result.assignment_folder_unavailable() {
            return Err(Facts::Missing);
        }
        match self.checked_assignment_parents(child, active.turn, result) {
            Ok(AssignmentAccess::Current) => {}
            Ok(AssignmentAccess::Retry) => return Err(Facts::Recheck),
            Ok(AssignmentAccess::Withdrawn) => return Err(Facts::Withdrawn),
            Err((facts, _)) => return Err(facts),
        }
        if !matches!(
            record.goal_turn(child, active.turn).map_err(|_| Facts::Storage)?,
            GoalTurn::Unscoped
        ) || record
            .unchecked_assignment(child, active.turn)
            .map_err(|_| Facts::Storage)?
            || active.parked_assignment().is_some() != (authority == Authority::Attached)
            || self.limited_slot(child).is_some()
        {
            return Err(Facts::Withdrawn);
        }
        Ok(authority)
    }

    pub(in crate::service) fn checked_reminder(
        &mut self,
        child: &str,
        turn: u64,
        check: Check,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn(child).filter(|active| {
            active.turn == turn && active.reminder.is_some() && matches!(active.dispatch, TurnDispatch::CheckingFolder)
        }) else {
            return Vec::new();
        };
        let access = if self.activity_generation(child).map(|slot| (turn, slot)) == check.run {
            self.checked_reminder_access(child, active, folders, result)
        } else {
            Err(Facts::Recheck)
        };
        let session = access.map(|authority| match authority {
            Authority::Attached => self.verified_delegate_session(child, active.into(), folders, result),
            Authority::Independent => self.verified_promoted_reminder(child, active, result),
        });
        let facts = match &session {
            Err(reason) => *reason,
            Ok(Ok(_)) => Facts::Current,
            Ok(Err(outcome)) if outcome.storage_failure() => Facts::Storage,
            Ok(Err(_)) => Facts::Withdrawn,
        };
        match (self.reminder_event(child, turn, Event::Checked(check), facts), session) {
            (Effect::Prepare, Ok(Ok(session))) => self.send_ready_prompt(child, session, None, log),
            (Effect::Refuse(reason), Ok(Err(outcome))) => {
                self.fail_turn(child, turn, refusal(outcome.reply.as_ref(), reason.message()), log)
            }
            (effect, _) => self.reminder_blocked(child, turn, effect, log),
        }
    }
}
