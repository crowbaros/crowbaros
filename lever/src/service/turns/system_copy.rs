use super::{Service, TurnDispatch};
use crate::harness::LimitedSession;
use crate::log::Log;
use crate::service::decode::MainCaller;
use crate::service::wire::{Broadcast, store_failed};
use crowbar_protocol::lever::{SystemCopyState, TaskSystemCopy};

pub(in crate::service) const COPY_SAVE_FAILED: &str =
    "Lever couldn’t save the system copy’s state. Check crowbar system-copy list and crowbar system-copy applied.";

pub(in crate::service) struct CopySession {
    revision: u64,
    isolation: Isolation,
    selection: Option<Selection>,
}

enum Isolation {
    Checking,
    Invalidated,
    Ready(String),
}

struct Selection {
    caller: Box<MainCaller>,
    digest: String,
}

impl CopySession {
    pub(super) fn invalidate(&mut self) {
        self.isolation = Isolation::Invalidated;
    }
}

impl Service {
    pub(in crate::service) fn save_copy(
        &mut self,
        child: &str,
        turn: u64,
        copy: &mut TaskSystemCopy,
        log: &mut Log,
    ) -> Result<Vec<Broadcast>, &'static str> {
        self.record().save_system_copy(child, turn, copy, log).map_err(|error| {
            store_failed(log, &error);
            COPY_SAVE_FAILED
        })
    }

    pub(in crate::service) fn experiment_current(
        &self,
        child: &str,
        turn: u64,
        session: &LimitedSession,
        copy: &TaskSystemCopy,
    ) -> bool {
        let Some(active) = self.turns.working_turn(child) else {
            return false;
        };
        let Some(harness) = self.thread_harness(child) else {
            return false;
        };
        let Some(sid) = harness.session_for_thread(child) else {
            return false;
        };
        active.turn == turn
            && active.stop_asked.is_none()
            && !active.unsaved
            && active.cwd == session.cwd
            && active.mode == crate::harness::LIMITED_ACCESS.id()
            && harness.session_current_mode(sid) == Some(&active.mode)
            && harness.session_current_model(sid) == Some(&session.model)
            && harness
                .session_effort(sid)
                .is_some_and(|effort| effort.current == session.effort)
            && active.system_copy.as_ref().is_none_or(|proof| {
                self.project_settings_current(proof.revision)
                    && match &proof.isolation {
                        Isolation::Ready(id) => copy.id.as_ref() == Some(id),
                        Isolation::Checking | Isolation::Invalidated => true,
                    }
            })
    }

    pub(in crate::service) fn begin_copy_session(&mut self, child: &str) {
        let revision = self.project_revision();
        if let Some(active) = self.turns.working_turn_mut(child) {
            active.system_copy = Some(Box::new(CopySession {
                revision,
                isolation: Isolation::Checking,
                selection: None,
            }));
        }
    }

    pub(in crate::service) fn confirm_copy_isolation(&mut self, child: &str, copy: &TaskSystemCopy) {
        if let Some(active) = self.turns.working_turn_mut(child)
            && let Some(session) = active.system_copy.as_mut()
            && let Some(id) = &copy.id
        {
            session.isolation = Isolation::Ready(id.clone());
            active.dispatch = TurnDispatch::ReadyForFolderCheck;
        }
    }

    pub(in crate::service) fn copy_check_invalidated(&self, child: &str) -> bool {
        self.turns
            .working_turn(child)
            .and_then(|active| active.system_copy.as_ref())
            .is_some_and(|session| matches!(session.isolation, Isolation::Invalidated))
    }

    pub(in crate::service) fn invalidate_held_isolation_checks(&mut self) {
        self.invalidate_isolation_checks(Self::parent_starting);
    }

    pub(in crate::service) fn invalidate_child_isolation(&mut self, parent: &str) {
        self.invalidate_isolation_checks(|service, child, turn| {
            turn.recovery
                .as_ref()
                .map(|recovery| recovery.thread.as_str())
                .or_else(|| service.turns.attached_task_parent(child))
                .is_some_and(|giver| giver == parent || service.turns.parents_above(giver).any(|above| above == parent))
        });
    }

    fn invalidate_isolation_checks(&mut self, affected: impl Fn(&Self, &str, &super::WorkingTurn) -> bool) {
        let held = self
            .turns
            .working_turns()
            .filter(|(child, turn)| {
                matches!(
                    turn.dispatch,
                    TurnDispatch::ReadyForFolderCheck | TurnDispatch::CheckingFolder
                ) && turn.system_copy.is_some()
                    && affected(self, child, turn)
            })
            .map(|(child, _)| child.clone())
            .collect::<Vec<_>>();
        for child in held {
            if let Some(session) = self
                .turns
                .working_turn_mut(&child)
                .and_then(|turn| turn.system_copy.as_mut())
            {
                session.invalidate();
            }
        }
    }

    pub(in crate::service) fn experiment_follow_up(&self, child: &str) -> bool {
        self.turns
            .working_turn(child)
            .is_some_and(|active| active.from_person && active.system_copy.is_none())
    }

    pub(in crate::service) fn verified_system_copy(&self, child: &str) -> bool {
        self.turns
            .working_turn(child)
            .and_then(|active| active.system_copy.as_ref())
            .is_some_and(|session| matches!(session.isolation, Isolation::Ready(_)))
    }

    pub(in crate::service) fn system_copy_ready(&self, child: &str, turn: u64) -> bool {
        self.verified_system_copy(child)
            && self
                .assigned_system_copy(child, turn)
                .is_some_and(|copy| copy.state == SystemCopyState::Ready)
    }

    pub(in crate::service) fn selection_for(&self, child: &str) -> Option<&str> {
        let selection = self
            .turns
            .working_turn(child)?
            .system_copy
            .as_ref()?
            .selection
            .as_ref()?;
        selection
            .caller
            .system_copy_valid(self, child)
            .then_some(&selection.digest)
    }

    pub(in crate::service) fn selection_arguments(
        &self,
        child: &str,
        copy: &TaskSystemCopy,
    ) -> Option<serde_json::Value> {
        let digest = self.selection_for(child)?;
        Some(serde_json::json!({"id":copy.id,"paths":copy.selected,"digest":digest}))
    }

    pub(in crate::service) fn clear_copy_selection(&mut self, child: &str) {
        if let Some(session) = self
            .turns
            .working_turn_mut(child)
            .and_then(|active| active.system_copy.as_mut())
        {
            session.selection = None;
        }
    }

    pub(in crate::service) fn set_copy_selection(&mut self, child: &str, caller: Box<MainCaller>, digest: String) {
        if let Some(session) = self
            .turns
            .working_turn_mut(child)
            .and_then(|active| active.system_copy.as_mut())
        {
            session.selection = Some(Selection { caller, digest });
        }
    }
}
