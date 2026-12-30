use super::{Recorded, Recorder};
use crate::project::ProjectError;
use crowbar_protocol::lever::{
    FleetDestination, FleetPair, MovedHistory, PairedOwner, PairedThreadPage, PairedThreadRead, ReviewThreadMove,
    ThreadDeparture, ThreadTransfer,
};

fn check_history(secrets: &crate::service::secrets::Secrets, history: &MovedHistory) -> Result<(), ProjectError> {
    let allowed =
        |text: &str| crate::service::requests::can_record_scope(text) && !secrets.private_on_this_machine(text);
    if allowed(&history.title)
        && history
            .turns
            .iter()
            .all(|turn| allowed(&turn.message) && allowed(&turn.answer))
    {
        Ok(())
    } else {
        Err(ProjectError::Refused(
            "Private text cannot move between machines. Check the conversation on its owner.",
        ))
    }
}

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
    ) -> Result<ReviewThreadMove, ProjectError> {
        let (review, _) = self
            .store
            .thread_move_review(to, id, instance, |history| check_history(self.turns.secrets(), history))?;
        Ok(review)
    }

    pub(in crate::service) fn pending_thread_moves(&self, pair: &FleetPair) -> Result<Vec<String>, ProjectError> {
        Ok(self
            .store
            .pending_thread_moves()?
            .into_iter()
            .filter(|entry| entry.review.destination.pair == *pair)
            .map(|entry| entry.review.transfer.thread)
            .collect())
    }

    pub(in crate::service) fn departure(&self, id: &str) -> Result<Option<ThreadDeparture>, ProjectError> {
        self.store.departure(id)
    }

    pub(in crate::service) fn pending_delivery(&self, review: &ReviewThreadMove) -> Result<Vec<u8>, ProjectError> {
        let body = self.store.pending_delivery(review)?;
        let history = serde_json::from_slice(&body)
            .map_err(|_| ProjectError::Refused("The saved conversation is unavailable. Check its archive."))?;
        check_history(self.turns.secrets(), &history)?;
        Ok(body)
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

    pub(in crate::service) fn release_thread(&mut self, review: &ReviewThreadMove) -> Result<Vec<u8>, ProjectError> {
        let body = self
            .store
            .release_thread(review, |history| check_history(self.turns.secrets(), history))?;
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
        instance: &str,
        harness: &str,
    ) -> Result<String, ProjectError> {
        check_history(self.turns.secrets(), history)?;
        self.store.receive_thread(
            transfer,
            history,
            cwd,
            instance,
            harness,
            crate::service::wire::unix_now(),
        )
    }
}
