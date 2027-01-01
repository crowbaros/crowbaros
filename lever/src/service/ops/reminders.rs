use super::*;

impl Service {
    fn checked_reminder_session(
        &self,
        child: &str,
        active: &WorkingTurn,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<String, Facts> {
        let record = self.recorded();
        if active.stop_asked.is_some() {
            return Err(Facts::Stopped);
        }
        if result.unanswered {
            return Err(Facts::TimedOut);
        }
        if self.parent_starting(child, active)
            || self.starting_own_turn(child)
            || record.assignment_paused(child).map_err(|_| Facts::Storage)?
        {
            return Err(Facts::Paused);
        }
        if record.desktop_stop_pending(child).map_err(|_| Facts::Storage)? {
            return Err(Facts::Stopping);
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
            || active.parked_assignment().is_none()
            || self.limited_slot(child).is_some()
        {
            return Err(Facts::Withdrawn);
        }
        self.verified_delegate_session(child, active.into(), folders, result)
            .map_err(|outcome| {
                if outcome.storage_failure() {
                    Facts::Storage
                } else {
                    Facts::Withdrawn
                }
            })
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
        let session = if self.activity_generation(child).map(|slot| (turn, slot)) == check.run {
            self.checked_reminder_session(child, active, folders, result)
        } else {
            Err(Facts::Recheck)
        };
        let facts = session.as_ref().err().copied().unwrap_or(Facts::Current);
        let effect = self.reminder_event(child, turn, Event::Checked(check), facts);
        if effect == Effect::Prepare
            && let Ok(session) = session
        {
            return self.send_ready_prompt(child, session, None, log);
        }
        self.reminder_blocked(child, turn, effect, log)
    }
}
