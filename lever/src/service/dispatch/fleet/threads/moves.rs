use super::{CHANGED, FleetDestination, Log, PRIVATE, ProjectError, Report, Request, Service, report, wire};
use crate::fleet::Transfer;
use crate::service::requests::public_fields;
use crowbar_protocol::lever::{MovedHistory, ReviewThreadMove, ThreadTransfer};

impl Service {
    pub(super) fn receiving_instance(&self) -> Result<String, ProjectError> {
        self.default_instance_id().ok_or(ProjectError::Refused(
            "Choose a harness on the destination before moving a thread there.",
        ))
    }

    fn check_text(&mut self, history: &MovedHistory) -> Result<(), ProjectError> {
        let secrets = self.secret_files();
        if serde_json::to_value(history)
            .is_ok_and(|value| public_fields(&value, &|text| !secrets.private_on_this_machine(text)))
        {
            Ok(())
        } else {
            Err(PRIVATE)
        }
    }

    pub(super) fn review_thread_move(
        &mut self,
        to: &FleetDestination,
        id: &str,
        instance: &str,
        log: &mut Log,
    ) -> Result<(ReviewThreadMove, MovedHistory), ProjectError> {
        self.check_departure(id, log)?;
        let (review, history) = self.recorded().thread_move_review(to, id, instance)?;
        if !review.transfer.goes_to(&to.pair) {
            return Err(CHANGED);
        }
        self.check_text(&history)?;
        Ok((review, history))
    }

    pub(super) fn validate_move(&mut self, review: &ReviewThreadMove, log: &mut Log) -> Result<(), ProjectError> {
        let id = &review.transfer.thread;
        if let Some(departure) = self.recorded().departure(id)? {
            let mut saved = departure.review;
            saved.destination.address = review.destination.address;
            return if saved == *review { Ok(()) } else { Err(CHANGED) };
        }
        let (current, _) = self.review_thread_move(&review.destination, id, &review.transfer.instance, log)?;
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
            let body = self.recorded().pending_delivery(review)?;
            let history = serde_json::from_slice(&body).map_err(|_| CHANGED)?;
            self.check_text(&history)?;
            return Ok(body);
        }
        let expected = review.clone();
        let (current, history) = self.review_thread_move(&expected.destination, thread, &transfer.instance, log)?;
        if current != *expected {
            return Err(CHANGED);
        }
        let body = self.record().release_thread(&current, &history)?;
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
        if self.receiving_instance()? != transfer.instance {
            return Err(CHANGED);
        }
        self.check_text(&history)?;
        let name = self.resolve_thread_harness_name(&transfer.instance, None);
        let thread = self
            .record()
            .receive_thread(&transfer, &history, &wire::default_cwd(), &name)?;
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
