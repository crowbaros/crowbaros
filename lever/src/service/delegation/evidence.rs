use super::super::instances::ProjectCheck;
use super::super::record::ReadOnlyLink;
use super::super::wire::RequestOutcome;
use super::{Service, refused, storage};
use crate::observation::Observation;
use crowbar_protocol::lever::{ErrorCode, Reply, ReviewEvidence, TaskSummary};

const GONE: &str = "This assignment is no longer available.";
const BUSY: &str = "Wait for this thread to finish, then send the recheck again.";
const INDEPENDENT: &str =
    "This thread is independent, so there is no parent to check it against. Send it a message instead.";
const CHANGED_FILES: &str =
    "This thread changed files itself, so its answer can’t be compared with the folder. Send it a message instead.";

/// Which operation asked, since each has a reply of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::service) enum EvidenceOp {
    Review,
    Task,
}

fn reply(thread: String, evidence: Option<ReviewEvidence>, op: EvidenceOp) -> RequestOutcome {
    let evidence = evidence.map(Box::new);
    RequestOutcome {
        reply: Some(
            match op {
                EvidenceOp::Review => Reply::ReviewEvidence { thread, evidence },
                EvidenceOp::Task => Reply::TaskEvidence { thread, evidence },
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
        if !record.review_available(&parent, child) {
            return Err(gone());
        }
        let cwd = if task.access.limited() {
            let session = record.review_session(child, &task.instance).map_err(storage)?;
            session.ok_or_else(gone)?.cwd
        } else if task.independent {
            return Err(refused(INDEPENDENT));
        } else if record.edited_since(child, assigned).map_err(storage)? {
            return Err(refused(CHANGED_FILES));
        } else {
            record.meta(child).map_err(storage)?.ok_or_else(gone)?.cwd
        };
        Ok((task, cwd))
    }

    pub(in crate::service) fn handle_task_evidence(
        &mut self,
        peer: u64,
        child: String,
        op: EvidenceOp,
    ) -> RequestOutcome {
        let Ok((task, cwd)) = self.evidence_target(&child) else {
            return reply(child, None, op);
        };
        let check = ProjectCheck::Evidence {
            child: child.clone(),
            task: task.id.clone(),
            cwd: cwd.clone(),
            op,
        };
        let outcome = self.check_project_folders(peer, check);
        if outcome.reply.is_none() {
            return outcome;
        }
        self.checked_task_evidence(child, &task.id, &cwd, op, None)
    }

    pub(in crate::service) fn checked_task_evidence(
        &self,
        child: String,
        task_id: &str,
        cwd: &str,
        op: EvidenceOp,
        current: Option<&Observation>,
    ) -> RequestOutcome {
        let evidence = self
            .evidence_target(&child)
            .ok()
            .filter(|(task, folder)| task.id == task_id && folder == cwd)
            .and_then(|(task, _)| self.recorded().review_evidence(&child, &task, current).ok().flatten());
        reply(child, evidence, op)
    }

    pub(in crate::service) fn check_recheck(
        &self,
        thread: &str,
        expected: &str,
        reader: Option<&ReadOnlyLink>,
    ) -> Result<(), RequestOutcome> {
        let record = self.recorded();
        let current = match reader {
            Some(source) => source.task.as_deref() == Some(expected) && record.review_available(&source.thread, thread),
            None => self.evidence_target(thread)?.0.id == expected,
        };
        if !current {
            return Err(refused(GONE));
        }
        if self.thread_busy(thread) || record.holds_work(thread) || record.task_pending(thread) {
            return Err(super::error_outcome(ErrorCode::Working, BUSY));
        }
        Ok(())
    }
}
