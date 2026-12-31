use super::super::instances::ProjectCheck;
use super::super::record::ReadOnlyLink;
use super::super::wire::RequestOutcome;
use super::{Service, refused, storage};
use crate::observation::Observation;
use crowbar_protocol::lever::{DelegateEvidence, ErrorCode, Reply, TaskSummary};

const FIRST_TURN: u64 = 1;
const GONE: &str = "This assignment is no longer available.";
const BUSY: &str = "Wait for this thread to finish, then send the recheck again.";
const INDEPENDENT: &str =
    "This thread is independent, so there is no parent to check it against. Send it a message instead.";
const CHANGED_FILES: &str = "This thread, or one it gave work to, changed files, so its answer can’t be compared with the folder. Send it a message instead.";

fn reply(thread: String, evidence: Option<DelegateEvidence>) -> RequestOutcome {
    RequestOutcome {
        reply: Some(
            Reply::TaskEvidence {
                thread,
                evidence: evidence.map(Box::new),
            }
            .into(),
        ),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

impl Service {
    fn evidence_target(&self, child: &str) -> Result<(TaskSummary, String), RequestOutcome> {
        let record = self.recorded();
        let gone = || refused(GONE);
        let (parent, task) = record.task_for_child(child).map_err(storage)?.ok_or_else(gone)?;
        let assigned = task.child.as_ref().ok_or_else(gone)?.turn;
        if !record.delegate_available(&parent, child) {
            return Err(gone());
        }
        let cwd = if task.access.limited() {
            let session = record
                .limited_session(child, &task.instance)
                .map_err(super::session_error)?;
            session.ok_or_else(gone)?.cwd
        } else if task.independent {
            return Err(refused(INDEPENDENT));
        } else {
            let given_in = record.folder_beside_copy(child).map_err(storage)?;
            let since = if given_in.is_some() { FIRST_TURN } else { assigned };
            if record.edited_its_folder_since(child, since).map_err(storage)? {
                return Err(refused(CHANGED_FILES));
            }
            match given_in {
                Some(folder) => folder,
                None => record.meta(child).map_err(storage)?.ok_or_else(gone)?.cwd,
            }
        };
        Ok((task, cwd))
    }

    pub(in crate::service) fn handle_task_evidence(&mut self, peer: u64, child: String) -> RequestOutcome {
        let Ok((task, cwd)) = self.evidence_target(&child) else {
            return reply(child, None);
        };
        let check = ProjectCheck::Evidence {
            child: child.clone(),
            task: task.id.clone(),
            cwd: cwd.clone(),
        };
        let outcome = self.check_project_folders(peer, check);
        if outcome.reply.is_none() {
            return outcome;
        }
        self.checked_task_evidence(child, &task.id, &cwd, None)
    }

    pub(in crate::service) fn checked_task_evidence(
        &self,
        child: String,
        task_id: &str,
        cwd: &str,
        current: Option<&Observation>,
    ) -> RequestOutcome {
        let evidence = self
            .evidence_target(&child)
            .ok()
            .filter(|(task, folder)| task.id == task_id && folder == cwd)
            .and_then(|(task, _)| self.recorded().delegate_evidence(&child, &task, current).ok().flatten());
        reply(child, evidence)
    }

    pub(in crate::service) fn check_recheck(
        &self,
        thread: &str,
        expected: &str,
        reader: Option<&ReadOnlyLink>,
    ) -> Result<(), RequestOutcome> {
        let record = self.recorded();
        let task = match reader {
            Some(source) if record.delegate_available(&source.thread, thread) => {
                record.task_for_child(thread).map_err(storage)?.map(|(_, task)| task)
            }
            Some(_) => None,
            None => Some(self.evidence_target(thread)?.0),
        };
        let task = task.filter(|task| task.id == expected).ok_or_else(|| refused(GONE))?;
        if task.state.is_active()
            || self.thread_busy(thread)
            || self.updating_review(thread)
            || record.holds_work(thread)
            || record.task_pending(thread)
        {
            return Err(super::error_outcome(ErrorCode::Working, BUSY));
        }
        Ok(())
    }
}
