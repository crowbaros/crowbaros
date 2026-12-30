use super::{Recorded, Recorder};
use crate::project::ProjectError;
use crowbar_protocol::lever::{
    FleetDestination, FleetPair, MovedHistory, PairedOwner, PairedThreadPage, PairedThreadRead, ReviewThreadMove,
    ThreadDeparture, ThreadTransfer,
};

impl Recorded<'_> {
    pub(in crate::service) fn paired_owners(&self, pairs: Vec<FleetPair>) -> Result<Vec<PairedOwner>, ProjectError> {
        self.store.paired_owners(pairs)
    }

    pub(in crate::service) fn paired_threads(
        &self,
        after: Option<&str>,
        remote: bool,
    ) -> Result<PairedThreadPage, ProjectError> {
        self.store.paired_threads(after, remote)
    }

    pub(in crate::service) fn saved_threads(
        &self,
        pair: &FleetPair,
        after: Option<&str>,
    ) -> Result<PairedThreadPage, ProjectError> {
        self.store.saved_threads(pair, after)
    }

    pub(in crate::service) fn open_paired_thread(
        &self,
        id: &str,
        before: Option<u64>,
    ) -> Result<PairedThreadRead, ProjectError> {
        self.store.open_paired_thread(id, before)
    }

    pub(in crate::service) fn thread_move_review(
        &self,
        to: &FleetDestination,
        id: &str,
        instance: &str,
    ) -> Result<(ReviewThreadMove, MovedHistory), ProjectError> {
        self.store.thread_move_review(to, id, instance)
    }

    pub(in crate::service) fn departure(&self, id: &str) -> Result<Option<ThreadDeparture>, ProjectError> {
        self.store.departure(id)
    }

    pub(in crate::service) fn pending_delivery(&self, review: &ReviewThreadMove) -> Result<Vec<u8>, ProjectError> {
        self.store.pending_delivery(review)
    }

    pub(in crate::service) fn thread_arrival(&self, transfer: &ThreadTransfer) -> Result<Option<String>, ProjectError> {
        self.store.thread_arrival(transfer)
    }
}

impl Recorder<'_> {
    pub(in crate::service) fn save_threads(
        &self,
        destination: &FleetDestination,
        after: Option<&str>,
        page: &PairedThreadPage,
    ) -> Result<(), ProjectError> {
        self.store.save_threads(destination, after, page)
    }

    pub(in crate::service) fn forget_thread_route(&self, pair: &FleetPair) -> Result<(), ProjectError> {
        self.store.forget_thread_route(pair)
    }

    pub(in crate::service) fn release_thread(
        &mut self,
        review: &ReviewThreadMove,
        history: &MovedHistory,
    ) -> Result<Vec<u8>, ProjectError> {
        let body = self.store.release_thread(review, history)?;
        self.turns.retire_secret_files(&review.transfer.thread, "archived");
        self.forget_branch_returns(Some(&review.transfer.thread), None, &[]);
        Ok(body)
    }

    pub(in crate::service) fn confirm_departure(
        &self,
        transfer: &ThreadTransfer,
        id: &str,
    ) -> Result<(), ProjectError> {
        self.store.confirm_departure(transfer, id)
    }

    pub(in crate::service) fn receive_thread(
        &self,
        transfer: &ThreadTransfer,
        history: &MovedHistory,
        cwd: &str,
        harness: &str,
    ) -> Result<String, ProjectError> {
        self.store
            .receive_thread(transfer, history, cwd, harness, crate::service::wire::unix_now())
    }
}
