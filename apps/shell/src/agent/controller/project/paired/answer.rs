use super::*;

impl PairedView {
    fn accept(&mut self, serial: u64, job: PairedJob, answer: PairedAnswer) -> Result<(), String> {
        match (job, answer) {
            (PairedJob::Call(Request::Owners {}), PairedAnswer::Reply(Reply::Owners { local, peers }))
                if peers.iter().all(|p| Some(&p.pair.local) == local.as_ref()) =>
            {
                self.local = local;
                self.owners = std::iter::once(None)
                    .chain(peers.into_iter().map(Some))
                    .map(OwnerList::new)
                    .collect();
            }
            (PairedJob::Connect(destination), PairedAnswer::List(list))
                if list.online
                    && list.owner.as_ref().and_then(PairedOwner::destination).as_ref() == Some(&destination) =>
            {
                let owner = self
                    .owners
                    .iter_mut()
                    .find(|row| row.owner.as_ref().is_some_and(|peer| peer.pair == destination.pair))
                    .ok_or(CHANGED)?;
                owner.loading = None;
                owner.owner.clone_from(&list.owner);
                owner.error = None;
                owner.list = Some(Arc::new(list));
                self.page = PairedPage::Index;
            }
            (
                PairedJob::Call(Request::Open {
                    destination,
                    thread,
                    before,
                }),
                PairedAnswer::Reply(Reply::Opened {
                    destination: from,
                    record,
                }),
            ) if from == destination
                && record.row.thread == thread
                && record.before.is_none_or(|n| before.is_none_or(|limit| n < limit)) =>
            {
                self.page = PairedPage::Remote {
                    destination: Box::new(destination),
                    record: Arc::from(record),
                };
            }
            (
                PairedJob::Call(Request::Review { destination, thread }),
                PairedAnswer::Reply(Reply::Review { review, retry }),
            ) if review.destination == destination
                && review.transfer.goes_to(&destination.pair)
                && review.transfer.thread == thread =>
            {
                self.page = PairedPage::Review { serial, review, retry };
            }
            (
                PairedJob::Call(Request::Review {
                    destination,
                    thread: id,
                }),
                PairedAnswer::Reply(Reply::Moved { transfer, thread }),
            ) if transfer.goes_to(&destination.pair) && transfer.thread == id => {
                self.page = PairedPage::Moved {
                    destination: Box::new(destination),
                    thread,
                };
            }
            (PairedJob::Call(Request::Move { review }), PairedAnswer::Reply(Reply::Moved { transfer, thread }))
                if transfer == review.transfer && transfer.goes_to(&review.destination.pair) =>
            {
                self.page = PairedPage::Moved {
                    destination: Box::new(review.destination),
                    thread,
                };
            }
            (PairedJob::Call(Request::Move { .. }), _) => return Err(UNCONFIRMED.into()),
            _ => return Err(CHANGED.into()),
        }
        Ok(())
    }

    fn loaded(&mut self, serial: u64, outcome: Result<Box<PairedAnswer>, String>) -> bool {
        let Some(row) = self.owners.iter_mut().find(|row| row.loading == Some(serial)) else {
            return false;
        };
        row.loading = None;
        match outcome.map(|answer| *answer) {
            Ok(PairedAnswer::List(list)) if list.owner == row.owner => row.list = Some(Arc::new(list)),
            Ok(_) => row.error = Some(CHANGED.into()),
            Err(message) => row.error = Some(message),
        }
        true
    }

    pub(in crate::agent::controller::project) fn hear(
        &mut self,
        sequence: &mut u64,
        serial: u64,
        outcome: Result<Box<PairedAnswer>, String>,
    ) -> Vec<AgentEffect> {
        let mut effects = Vec::new();
        if self.pending.as_ref().is_some_and(|(key, _)| *key == serial) {
            let Some((_, job)) = self.pending.take() else {
                return effects;
            };
            if outcome.is_err()
                && let PairedJob::Call(Request::Open { destination, .. }) = job.as_ref()
                && let Some(row) = self
                    .owners
                    .iter_mut()
                    .find(|row| row.online().as_ref() == Some(destination))
            {
                row.list = None;
                self.page = PairedPage::Index;
            }
            let moving = matches!(job.as_ref(), PairedJob::Call(Request::Move { .. }));
            let first = matches!(job.as_ref(), PairedJob::Call(Request::Owners {}));
            if let Err(message) = outcome.and_then(|answer| self.accept(serial, *job, *answer)) {
                if moving {
                    self.refresh(sequence, &mut effects);
                }
                self.error = Some(message);
            }
            if !first {
                focus(&mut effects);
            }
        } else if !self.loaded(serial, outcome) {
            return effects;
        }
        self.next_owners(sequence, &mut effects);
        effects.push(AgentEffect::NotifyDrawer);
        effects
    }
}
