use super::{Recorded, Recorder};
use crate::project::{Folder, ProjectError};
use crate::store::LinkedMessage;
use crowbar_protocol::lever::{LinkedProject, LinkedThread, LinkedTurn, OwnedThread, ProjectReport, ThreadState};

impl Recorded<'_> {
    pub(in crate::service) fn project_links(&self, local: Option<&str>) -> Result<Vec<LinkedProject>, ProjectError> {
        self.store.project_links(local)
    }

    pub(in crate::service) fn linked_thread(&self, target: &OwnedThread, folders: &[Folder]) -> Option<LinkedThread> {
        let thread = &target.thread;
        if self.being_deleted(thread)
            || self
                .verified_project(thread, &target.place.folder, folders)
                .ok()
                .flatten()
                .as_ref()
                != Some(&target.place.project)
            || self.meta(thread).ok().flatten()?.has_pending_move()
        {
            return None;
        }
        let mut found = self.store.linked_thread(target).ok()??;
        if found.state == ThreadState::Working {
            found.turn = self.working_turn_number(thread);
        }
        found.waiting = !self.pending_requests(thread).is_empty();
        Some(found)
    }

    pub(in crate::service) fn linked_turns(
        &self,
        target: &OwnedThread,
        before: Option<u64>,
    ) -> Option<(Vec<LinkedTurn>, Option<u64>)> {
        self.store.linked_turns(target, before).ok()
    }

    pub(in crate::service) fn linked_receipt(
        &self,
        message: &LinkedMessage,
    ) -> Result<Option<ProjectReport>, ProjectError> {
        self.store.linked_receipt(message)
    }
}

impl Recorder<'_> {
    pub(in crate::service) fn link_project(&self, link: &LinkedProject) -> Result<(), ProjectError> {
        self.store.link_project(link)
    }

    pub(in crate::service) fn unlink_project(&self, link: &LinkedProject) -> Result<(), ProjectError> {
        self.store.unlink_project(link)
    }
}
