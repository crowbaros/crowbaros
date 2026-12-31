use super::super::delegate_access::{give, same_harness};
use super::ordinary::Giving;
use super::{Service, factory};
use crowbar_protocol::lever::{DelegateAccess, HarnessInstanceConfig, TaskState, TaskSystemCopy, mode_can_write};

pub(super) const REQUIRES_WRITE: &str = "A system experiment needs a fresh local delegate with permission to edit. Leave out project files and group messages.";
const UNAVAILABLE: &str = "A verified read-only session and the system copy tools are required. Nothing was sent.";

pub(in crate::service) struct CopyAssignment {
    pub(in crate::service) copy: Box<TaskSystemCopy>,
    pub(in crate::service) waiting_for_parent: bool,
}

impl Service {
    pub(super) fn system_copy_access(
        &self,
        giving: &Giving<'_>,
        instance: &HarnessInstanceConfig,
        cwd: &str,
    ) -> Result<DelegateAccess, String> {
        if !mode_can_write(&giving.mode) || giving.limited.is_some() {
            return Err(REQUIRES_WRITE.into());
        }
        if !instance.enabled || !factory::can_collaborate(instance.kind) || !self.supports_system_copy() {
            return Err(UNAVAILABLE.into());
        }
        let access = self.read_only_offer(instance, cwd)?;
        let allowed = give(
            Some(&giving.giver()),
            same_harness(giving.instance, instance),
            instance.kind,
            Some(DelegateAccess::Parent),
            Ok(access),
            &self.delegate_policy(giving, instance, cwd),
        )?;
        if !allowed.writes() {
            return Err(REQUIRES_WRITE.into());
        }
        Ok(access)
    }

    pub(super) fn assignment_chain_starting(&self, parent: &str) -> bool {
        std::iter::once(parent)
            .chain(self.turns.parents_above(parent))
            .any(|giver| self.turn_starting(giver) || self.changing_model_or_mode(giver))
    }

    pub(in crate::service) fn assigned_system_copy(&self, child: &str, turn: u64) -> Option<Box<TaskSystemCopy>> {
        self.copy_assignment(child, turn)
            .filter(|assignment| !assignment.waiting_for_parent)
            .map(|assignment| assignment.copy)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn copy_waiting_for_parent_for_test(&self, child: &str, turn: u64) -> Option<bool> {
        self.copy_assignment(child, turn)
            .map(|assignment| assignment.waiting_for_parent)
    }

    pub(in crate::service) fn copy_assignment(&self, child: &str, turn: u64) -> Option<CopyAssignment> {
        let (instance, session, false) = self.limited_slot(child)? else {
            return None;
        };
        let record = self.recorded();
        let (parent, task) = record.task_for_child(child).ok()??;
        let paused_setup = task.group_paused() && !self.verified_system_copy(child);
        let copy = task.system_copy?;
        if !self.experiment_current(child, turn, session, &copy)
            || !session.system_copy
            || task.child.as_ref()?.turn != turn
            || task.state != TaskState::Working
            || task.group_stopped
            || task.independent
            || copy.owner.as_deref() != Some(child)
            || task.instance != instance
            || record.stop_pending(Some(child))
            || record.being_deleted(child)
            || record.archived(child).ok()?
            || record.limited_session(child, instance).ok()?? != *session
            || self.delegate_permission(instance, Some(&[])).is_err()
            || !self.settings_file_unchanged()
        {
            return None;
        }
        let owner = self.task_owner(&parent).ok()?;
        if owner.cwd != session.cwd {
            return None;
        }
        if paused_setup || self.assignment_chain_starting(&parent) {
            return (!record.stop_pending(Some(&parent))
                && !record.being_deleted(&parent)
                && !record.archived(&parent).ok()?
                && self.stands_under_parents(&parent).ok()?
                && mode_can_write(&self.access_now(&parent, &owner.mode))
                && self.supports_system_copy())
            .then_some(CopyAssignment {
                copy,
                waiting_for_parent: true,
            });
        }
        let giving = self.giving(&parent, &owner).ok()?;
        let access = self
            .system_copy_access(&giving, self.instance_config(instance)?, &owner.cwd)
            .ok()?;
        (access == task.access).then_some(CopyAssignment {
            copy,
            waiting_for_parent: false,
        })
    }
}
