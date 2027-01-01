use super::super::delegate_access::{Giver, UNCONFIRMED, Unreviewed, give, same_harness};
use super::super::instances::{AssignmentAccess, FolderRules, ProjectResult};
use super::super::wire::RequestOutcome;
use super::super::{sides, thread_access};
use super::{DelegateSession, Service, ThreadMeta, refused, storage};
use crate::store::TaskEvidence;
use crowbar_protocol::lever::{DelegateAccess, HarnessInstanceConfig, TaskChild};
use std::borrow::Cow;

pub(super) const CHANGED: &str =
    "The parent, its access or the folder changed before the work could start. Nothing was sent.";

pub(super) struct Giving<'a> {
    pub(super) instance: &'a HarnessInstanceConfig,
    pub(super) mode: String,
    pub(super) limited: Option<DelegateAccess>,
    pub(super) unreviewed: Unreviewed,
}

impl Giving<'_> {
    pub(super) fn giver(&self) -> Giver<'_> {
        Giver {
            kind: self.instance.kind,
            mode: &self.mode,
            limited: self.limited,
            unreviewed: self.unreviewed,
        }
    }
}

fn reminder_changed() -> RequestOutcome {
    refused("The reminder’s session, folder or access changed. Nothing was sent.")
}

fn assignment_access<T>(checked: Result<T, RequestOutcome>) -> Result<AssignmentAccess, String> {
    match checked {
        Ok(_) => Ok(AssignmentAccess::Current),
        Err(outcome) if outcome.storage_failure() => Err("The assignment could not be read.".into()),
        Err(_) => Ok(AssignmentAccess::Withdrawn),
    }
}

impl Service {
    pub(super) fn delegate_policy(
        &self,
        giving: &Giving<'_>,
        instance: &HarnessInstanceConfig,
        cwd: &str,
    ) -> Cow<'_, [String]> {
        let mut forbidden = Cow::Borrowed(self.forbidden_modes(&instance.id, cwd));
        if thread_access::has_auto(giving.instance.kind, &giving.mode) || giving.unreviewed == Unreviewed::CannotPassOn
        {
            let target = crate::factory::auto_mode(instance.kind).unwrap_or(crate::harness::FULL_ACCESS);
            let offered = self
                .model_catalog(&instance.id, &self.models_dir(&instance.id, Some(cwd)))
                .filter(|catalog| !catalog.modes.is_empty())
                .map_or_else(
                    || self.instance_known_modes(&instance.id).contains(&target),
                    |catalog| catalog.modes.iter().any(|mode| mode == target),
                );
            if !offered {
                forbidden.to_mut().push(target.to_owned());
            }
        }
        forbidden
    }

    pub(super) fn giving(&self, thread: &str, parent: &ThreadMeta) -> Result<Giving<'_>, RequestOutcome> {
        let record = self.recorded();
        if record.being_deleted(thread)
            || record.archived(thread).map_err(storage)?
            || parent.has_pending_move()
            || self.giver_changes(thread)
            || !self.stands_under_parents(thread).map_err(storage)?
        {
            return Err(refused(CHANGED));
        }
        let instance = self
            .instance_config(parent.session_owner())
            .filter(|instance| instance.enabled)
            .ok_or_else(|| refused(UNCONFIRMED))?;
        if !sides::known(&parent.mode)
            || !thread_access::checked_live_session(self, thread, parent).map_err(storage)?
            || !self
                .access_confirmed(thread, instance.kind, &parent.cwd)
                .map_err(storage)?
        {
            return Err(refused(UNCONFIRMED));
        }
        let mode = self.access_now(thread, &parent.mode);
        Ok(Giving {
            instance,
            limited: self.own_limit(thread, &instance.id)?,
            unreviewed: self.unreviewed(thread, &mode).map_err(storage)?,
            mode,
        })
    }

    pub(super) fn own_limit(&self, thread: &str, instance: &str) -> Result<Option<DelegateAccess>, RequestOutcome> {
        let session = self
            .recorded()
            .limited_session(thread, instance)
            .map_err(super::session_error)?;
        Ok(session.map(|session| session.access))
    }

    /// Checks an ordinary delegate's live session against its parent right
    /// before a brief or a recheck is sent, and gives the session that takes it.
    pub(in crate::service) fn verified_delegate_session(
        &self,
        child: &str,
        active: DelegateSession<'_>,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<String, RequestOutcome> {
        let changed = || refused(CHANGED);
        let instance = self
            .slot_instance_id(&crate::service::HarnessKey::Thread(child.into()))
            .ok_or_else(changed)?;
        let assigned = self.verify_delegate_access(child, active, &instance, folders, result)?;
        self.confirmed_prompt_session(child, active, assigned, changed)
    }

    pub(in crate::service) fn verified_attached_reminder(
        &self,
        child: &str,
        active: &crate::service::turns::WorkingTurn,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<String, RequestOutcome> {
        let session = self.verified_delegate_session(child, active.into(), folders, result)?;
        let meta = self
            .recorded()
            .meta(child)
            .map_err(storage)?
            .ok_or_else(reminder_changed)?;
        if meta.working_turn != Some(active.turn)
            || meta.cwd != active.cwd
            || meta.has_pending_move()
            || self.configured_access(&meta.harness_instance)
                && !self.recorded().source_access(child, &active.cwd).map_err(storage)?
            || !thread_access::checked_live_session(self, child, &meta).map_err(storage)?
        {
            return Err(reminder_changed());
        }
        Ok(session)
    }

    pub(in crate::service) fn verified_promoted_reminder(
        &self,
        child: &str,
        active: &crate::service::turns::WorkingTurn,
        result: &ProjectResult,
    ) -> Result<String, RequestOutcome> {
        let assigned = active.reminder.as_ref().ok_or_else(reminder_changed)?.owner.child.turn;
        let folder = result.folder().ok_or_else(reminder_changed)?;
        self.delegate_directory(Some(child), &active.cwd, result)?;
        let session = self.confirmed_prompt_session(child, active.into(), assigned, reminder_changed)?;
        self.checked_task_recipient(
            child,
            active,
            &session,
            folder,
            TaskEvidence::PromotedReminder(active.turn),
        )
        .map_err(|error| match error {
            super::ProjectError::Storage(message) => storage(message),
            _ => reminder_changed(),
        })?;
        Ok(session)
    }

    fn confirmed_prompt_session(
        &self,
        child: &str,
        active: DelegateSession<'_>,
        assigned: u64,
        changed: impl Fn() -> RequestOutcome,
    ) -> Result<String, RequestOutcome> {
        let harness = self.thread_harness(child).ok_or_else(&changed)?;
        let session = harness.session_for_thread(child).ok_or_else(changed)?;
        if harness.thread_for_session(session) != Some(child)
            || harness.is_subagent_session(session)
            || harness.session_current_mode(session) != Some(active.mode.as_str())
            || active
                .effort
                .is_some_and(|effort| harness.session_effort(session).is_none_or(|now| now.current != effort))
            || assigned == active.turn && harness.planning() == Some(true)
            || active
                .model
                .is_some_and(|model| harness.session_current_model(session) != Some(model))
        {
            return Err(refused(
                "The harness did not confirm the access and Model this work was given. Nothing was sent.",
            ));
        }
        Ok(session.to_owned())
    }

    fn input_check_pending(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> bool {
        !self.project_settings_current(folders.revision)
            || result.assignment_folder_unavailable()
            || parent.has_pending_move()
            || self.giver_changes(thread)
            || !thread_access::live_session(self, thread, parent)
    }

    pub(in crate::service) fn verify_assignment_parent(
        &self,
        assignment: &TaskChild,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<AssignmentAccess, String> {
        let child = &assignment.thread;
        let record = self.recorded();
        let Some((link, instance)) = record.read_only_thread(child)? else {
            return self.verify_ordinary_assignment(assignment, folders, result);
        };
        let Some(parent) = record.meta(&link.thread)? else {
            return Ok(AssignmentAccess::Withdrawn);
        };
        let session = match record.limited_session(child, &instance) {
            Ok(session) => session,
            Err(super::ProjectError::Refused(_)) => return Ok(AssignmentAccess::Withdrawn),
            Err(error) => return Err(error.message().to_owned()),
        };
        let (Some(meta), Some(session), Some(target), Some(folder)) = (
            record.meta(child)?,
            session,
            self.instance_config(&instance),
            result.folder(),
        ) else {
            return Ok(AssignmentAccess::Withdrawn);
        };
        if link.independent
            || !link.can_delegate
            || record.being_deleted(child)
            || record.stop_pending(Some(child))
            || record.archived(child)?
            || meta.harness_instance != instance
            || meta.mode != super::LIMITED_ACCESS.id()
            || !target.enabled
            || meta.cwd != session.cwd
            || folder.cwd != session.cwd
            || parent.cwd != session.cwd
            || !record.task_folder_matches(child, folder, TaskEvidence::Assignment(assignment.turn))?
        {
            return Ok(AssignmentAccess::Withdrawn);
        }
        let check = || {
            let giving = self.giving(&link.thread, &parent)?;
            self.delegate_directory(Some(&link.thread), &session.cwd, result)?;
            let limits = self.delegate_project_limits(&session.cwd, folders, result.matches())?;
            self.delegate_permission(&instance, Some(&limits))
                .map_err(|status| refused(status.label()))?;
            give(
                Some(&giving.giver()),
                same_harness(giving.instance, target),
                target.kind,
                Some(session.access),
                self.read_only_offer(target, &session.cwd),
                &self.delegate_policy(&giving, target, &session.cwd),
            )
            .map_err(|why| refused(&why))
        };
        assignment_access(check())
    }

    pub(in crate::service) fn verify_input_assignment(
        &self,
        assignment: &TaskChild,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<AssignmentAccess, String> {
        let child = &assignment.thread;
        let record = self.recorded();
        let Some(link) = record.delegate_link(child)? else {
            return Ok(AssignmentAccess::Withdrawn);
        };
        let Some(parent) = record.meta(&link.parent)? else {
            return Ok(AssignmentAccess::Withdrawn);
        };
        if self.input_check_pending(&link.parent, &parent, folders, result) {
            return Ok(AssignmentAccess::Retry);
        }
        self.verify_ordinary_assignment(assignment, folders, result)
    }

    fn verify_ordinary_assignment(
        &self,
        assignment: &TaskChild,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<AssignmentAccess, String> {
        let child = &assignment.thread;
        let Some(meta) = self.recorded().meta(child)? else {
            return Ok(AssignmentAccess::Withdrawn);
        };
        let active = DelegateSession::saved(&meta, assignment.turn, assignment.turn);
        assignment_access(self.verify_delegate_access(child, active, &meta.harness_instance, folders, result))
    }

    pub(super) fn verify_delegate_access(
        &self,
        child: &str,
        active: DelegateSession<'_>,
        instance: &str,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<u64, RequestOutcome> {
        let changed = || refused(CHANGED);
        let record = self.recorded();
        let link = record.delegate_link(child).map_err(storage)?.ok_or_else(changed)?;
        let assigned = match active.paused_assignment {
            Some(turn) => turn,
            None => {
                record
                    .task_for_child(child)
                    .map_err(storage)?
                    .and_then(|(_, task)| task.child)
                    .ok_or_else(changed)?
                    .turn
            }
        };
        let parent = record.meta(&link.parent).map_err(storage)?.ok_or_else(changed)?;
        if record.stop_pending(Some(child))
            || record.being_deleted(child)
            || link.archived
            || link.instance != instance
            || self.instance_config(instance).is_none_or(|config| !config.enabled)
            || !record.assignment_project_matches(child, assigned).map_err(storage)?
        {
            return Err(changed());
        }
        self.giving(&link.parent, &parent)?;
        if !self
            .check_parent_access(&link, std::slice::from_ref(active.mode))
            .map_err(storage)?
        {
            return Err(refused(
                "The harness did not confirm the access and Model this work was given. Nothing was sent.",
            ));
        }
        let limits = self.delegate_project_limits(active.cwd, folders, result.matches())?;
        self.delegate_permission(&link.instance, Some(&limits))
            .map_err(|status| refused(status.label()))?;
        self.delegate_directory(Some(child), active.cwd, result)
            .map_err(|outcome| if outcome.storage_failure() { outcome } else { changed() })?;
        let folder = result.folder().ok_or_else(changed)?;
        if folder.cwd != active.cwd
            || !record
                .task_folder_matches(child, folder, TaskEvidence::Assignment(assigned))
                .map_err(storage)?
        {
            return Err(changed());
        }
        Ok(assigned)
    }
}
