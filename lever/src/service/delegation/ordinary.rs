use super::super::delegate_access::{Giver, UNCONFIRMED};
use super::super::instances::{FolderRules, ProjectResult};
use super::super::turns::WorkingTurn;
use super::super::wire::RequestOutcome;
use super::super::{sides, thread_access};
use super::{Service, ThreadMeta, refused, storage};
use crate::harness::GIVEN;
use crate::store::TaskEvidence;
use crowbar_protocol::lever::{AccessMode, HarnessInstanceConfig};

pub(super) const CHANGED: &str =
    "The parent, its access or the folder changed before the work could start. Nothing was sent.";

pub(super) struct Giving<'a> {
    pub(super) instance: &'a HarnessInstanceConfig,
    pub(super) mode: String,
    pub(super) in_copy: bool,
}

impl Giving<'_> {
    pub(super) fn giver(&self) -> Giver<'_> {
        Giver {
            kind: self.instance.kind,
            mode: &self.mode,
            in_copy: self.in_copy,
        }
    }
}

impl Service {
    pub(super) fn giving(&self, thread: &str, parent: &ThreadMeta) -> Result<Giving<'_>, RequestOutcome> {
        let record = self.recorded();
        if record.being_deleted(thread)
            || record.stop_pending(Some(thread))
            || record.archived(thread).map_err(storage)?
            || parent.has_pending_move()
            || self.session_change_pending(thread)
        {
            return Err(refused(CHANGED));
        }
        let instance = self
            .resolve_session_instance(parent)
            .and_then(|id| self.instance_config(&id))
            .filter(|instance| instance.enabled)
            .ok_or_else(|| refused(UNCONFIRMED))?;
        if !sides::known(&parent.mode)
            || !thread_access::live_session(self, thread, parent)
            || instance.kind.configured_access() && !record.source_access(thread, &parent.cwd).map_err(storage)?
        {
            return Err(refused(UNCONFIRMED));
        }
        Ok(Giving {
            instance,
            mode: self.access_now(thread, &parent.mode),
            in_copy: record.in_managed_copy(Some(thread), &parent.cwd).map_err(storage)?,
        })
    }

    pub(in crate::service) fn access_from(
        &self,
        source: &str,
        instance: &str,
        cwd: &str,
        mode: &str,
    ) -> Result<Option<String>, RequestOutcome> {
        if AccessMode::parse(mode).is_none() {
            return Ok(None);
        }
        let record = self.recorded();
        let shared = record
            .meta(source)
            .map_err(storage)?
            .is_some_and(|meta| self.resolve_session_instance(&meta).as_deref() == Some(instance));
        let baseline = if shared {
            record.access_config(source).map_err(storage)?
        } else {
            None
        };
        Ok(Some(match baseline {
            Some((baseline, folder)) if folder == cwd => format!("{baseline}/{mode}"),
            _ => format!("{GIVEN}{mode}"),
        }))
    }

    pub(in crate::service) fn carried_access(
        &self,
        thread: &str,
        instance: &str,
        cwd: &str,
        mode: &str,
    ) -> Result<Option<String>, RequestOutcome> {
        let record = self.recorded();
        if record.person_chose(thread, mode).map_err(storage)? {
            return Ok(None);
        }
        let source = match record.held_link(thread).map_err(storage)? {
            Some(link) => Some(link.parent),
            None => record.fork_source(thread).map_err(storage)?,
        };
        let Some(source) = source else { return Ok(None) };
        let same = record
            .meta(&source)
            .map_err(storage)?
            .is_some_and(|meta| self.access_now(&source, &meta.mode) == mode);
        if !same || !record.source_access(&source, cwd).map_err(storage)? {
            return Ok(None);
        }
        self.access_from(&source, instance, cwd, mode)
    }

    /// Checks an ordinary delegate's live session against its parent right
    /// before a brief or a recheck is sent, and gives the session that takes it.
    pub(in crate::service) fn verified_delegate_session(
        &self,
        child: &str,
        active: &WorkingTurn,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<String, RequestOutcome> {
        let changed = || refused(CHANGED);
        let record = self.recorded();
        let link = record.delegate_link(child).map_err(storage)?.ok_or_else(changed)?;
        let assigned = record
            .task_for_child(child)
            .map_err(storage)?
            .and_then(|(_, task)| task.child)
            .ok_or_else(changed)?
            .turn;
        let parent = record.meta(&link.parent).map_err(storage)?.ok_or_else(changed)?;
        if record.stop_pending(Some(child))
            || record.being_deleted(child)
            || link.archived
            || link.instance
                != self
                    .slot_instance_id(&crate::service::HarnessKey::Thread(child.into()))
                    .unwrap_or_default()
        {
            return Err(changed());
        }
        if self.giving(&link.parent, &parent)?.in_copy {
            return Err(changed());
        }
        let harness = self.thread_harness(child).ok_or_else(changed)?;
        let session = harness.session_for_thread(child).ok_or_else(changed)?;
        if harness.thread_for_session(session) != Some(child)
            || harness.is_subagent_session(session)
            || harness.session_current_mode(session) != Some(active.mode.as_str())
            || active
                .desired_effort
                .as_deref()
                .is_some_and(|effort| harness.session_effort(session).is_none_or(|now| now.current != effort))
            || assigned == active.turn && harness.planning() == Some(true)
            || self.over_parent(&link, std::slice::from_ref(&active.mode))
            || active
                .desired_model
                .as_deref()
                .is_some_and(|model| harness.session_current_model(session) != Some(model))
        {
            return Err(refused(
                "The harness did not confirm the access and Model this work was given. Nothing was sent.",
            ));
        }
        let limits = self.delegate_project_limits(&active.cwd, folders, result.matches())?;
        self.delegate_permission(&link.instance, Some(&limits))
            .map_err(|status| refused(status.label()))?;
        let folder = result.folder().ok_or_else(changed)?;
        if folder.cwd != active.cwd
            || !record
                .task_folder_matches(child, folder, TaskEvidence::Assignment(assigned))
                .map_err(storage)?
        {
            return Err(changed());
        }
        Ok(session.to_owned())
    }
}
