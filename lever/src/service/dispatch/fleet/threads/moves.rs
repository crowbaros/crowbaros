use super::{CHANGED, FleetDestination, Log, ProjectError, Report, Request, Service, report, wire};
use crate::fleet::Transfer;
use crowbar_protocol::lever::{MovedHistory, ReviewThreadMove, ThreadTransfer};

impl Service {
    pub(super) fn receiving_instance(&self, reviewed: Option<&str>) -> Result<String, ProjectError> {
        if let Some(id) = reviewed
            && self.instance_config(id).is_some_and(|config| config.enabled)
        {
            return Ok(id.to_owned());
        }
        self.default_instance_id().ok_or(ProjectError::Refused(
            "Enable a harness on the destination, then try the move again.",
        ))
    }

    pub(super) fn review_thread_move(
        &mut self,
        to: &FleetDestination,
        id: &str,
        instance: &str,
        log: &mut Log,
    ) -> Result<ReviewThreadMove, ProjectError> {
        self.check_departure(id, log)?;
        let review = self.recorded().thread_move_review(to, id, instance)?;
        if !review.transfer.goes_to(&to.pair) {
            return Err(CHANGED);
        }
        Ok(review)
    }

    pub(super) fn validate_move(&mut self, review: &ReviewThreadMove, log: &mut Log) -> Result<(), ProjectError> {
        let id = &review.transfer.thread;
        if let Some(departure) = self.recorded().departure(id)? {
            if departure.abandoned {
                return Err(ProjectError::Refused(
                    "The original pairing was removed. This archive stays read only.",
                ));
            }
            let mut saved = departure.review;
            saved.destination.address = review.destination.address;
            return if saved == *review { Ok(()) } else { Err(CHANGED) };
        }
        let current = self.review_thread_move(&review.destination, id, &review.transfer.instance, log)?;
        if current != *review {
            return Err(CHANGED);
        }
        Ok(())
    }

    fn release_move(
        &mut self,
        peer: u64,
        transfer: &ThreadTransfer,
        log: &mut Log,
        effects: &mut wire::Effects,
    ) -> Result<Vec<u8>, ProjectError> {
        let Some(Request::Move { review }) = self.peers.paired_threads.get(&peer) else {
            return Err(CHANGED);
        };
        if &review.transfer != transfer {
            return Err(CHANGED);
        }
        let thread = &transfer.thread;
        if self.recorded().departure(thread)?.is_some() {
            return self.recorded().pending_delivery(review);
        }
        let expected = review.clone();
        self.check_departure(thread, log)?;
        let body = self.record().release_thread(&expected)?;
        effects.broadcasts.extend(self.archive_effects(thread, true, &[], log));
        Ok(body)
    }

    fn arrive(
        &mut self,
        transfer: ThreadTransfer,
        history: MovedHistory,
        effects: &mut wire::Effects,
    ) -> Result<Report, ProjectError> {
        if let Some(thread) = self.recorded().thread_arrival(&transfer)? {
            return Ok(Report::Received { transfer, thread });
        }
        let instance = self.receiving_instance(Some(&transfer.instance))?;
        let name = self.resolve_thread_harness_name(&instance, None);
        let thread = self
            .record()
            .receive_thread(&transfer, &history, &wire::default_cwd(), &instance, &name)?;
        effects
            .broadcasts
            .push(wire::thread_updated(&thread, wire::ThreadChange::default()));
        Ok(Report::Received { transfer, thread })
    }

    pub(in crate::service::dispatch::fleet) fn transfer_thread(
        &mut self,
        peer: u64,
        transfer: Transfer,
        log: &mut Log,
        effects: &mut wire::Effects,
    ) {
        match transfer {
            Transfer::Release { pair, transfer, reply } => {
                if self.peers.fleet.serving(peer, &pair)
                    && transfer.goes_to(&pair)
                    && let Ok(body) = self.release_move(peer, &transfer, log, effects)
                {
                    let _ = reply.send(body);
                }
            }
            Transfer::Arrive {
                pair,
                transfer,
                history,
                reply,
            } => {
                if self.peers.fleet.serving(peer, &pair) && transfer.goes_to(&pair.reversed()) {
                    let result = self.arrive(transfer, history, effects);
                    let _ = reply.send(report(result));
                }
            }
        }
    }
}
