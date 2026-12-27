use super::*;

const CHANGED: &str = "The project or machine changed. Check the saved link before continuing.";

impl LinkedView {
    fn answer(
        &mut self,
        request: &Request,
        answer: Answer,
        drafts: &mut Vec<LinkedDraft>,
        effects: &mut Vec<AgentEffect>,
    ) -> Result<Option<Request>, String> {
        match (request, answer) {
            (Request::Links { local }, Answer::Links { links, pairs })
                if local.as_ref() == Some(&self.local)
                    && links
                        .iter()
                        .all(|l| l.local == self.local && l.place.owner == l.destination.pair.peer.id) =>
            {
                self.links = links;
                self.pairs = pairs;
                return Ok(None);
            }
            (Request::Inspect { destination }, Answer::Inspected { offer, suggestions })
                if destination.pair.peer.id == offer.place.owner =>
            {
                self.page = LinkedPage::Offer {
                    destination: destination.clone(),
                    offer: Box::new(offer),
                    suggested: suggestions.contains(&self.local),
                };
            }
            (
                Request::Link {
                    local,
                    destination,
                    place,
                },
                Answer::Linked { link },
            ) if local == &self.local
                && local == &link.local
                && destination == &link.destination
                && place == &link.place =>
            {
                self.links.retain(|l| l.place.owner != link.place.owner);
                self.links.push(link);
                self.notice = Some("Folders linked. Each machine keeps its own files and threads.".into());
                self.page = LinkedPage::Machines;
            }
            (Request::Unlink { link }, Answer::Unlinked { link: removed }) if link == &removed => {
                self.links.retain(|l| l != link);
                self.notice = Some("Unlinked. Both projects and their histories stay in place.".into());
                self.page = LinkedPage::Machines;
            }
            (
                Request::Visit { link, operation },
                Answer::Visited {
                    link: visited,
                    response,
                },
            ) if link == &visited && operation.accepts(&link.place, &response) => {
                let LinkedPage::Threads(peer) = &mut self.page else {
                    return Err(CHANGED.into());
                };
                if &peer.link != link {
                    return Err(CHANGED.into());
                }
                match *response {
                    ProjectReport::Threads { start, threads, next } => {
                        let Operation::Threads { query, offset } = operation.as_ref() else {
                            return Err(CHANGED.into());
                        };
                        if *offset == 0 {
                            peer.rows.clear();
                        }
                        peer.start = Some(start);
                        peer.searched = Some(query.clone());
                        for row in threads {
                            peer.rows.retain(|old| old.target != row.target);
                            peer.rows.push(row);
                        }
                        peer.next = next;
                        return Ok(None);
                    }
                    ProjectReport::Opened { thread, turns, before } => {
                        peer.composing = false;
                        peer.accepted = None;
                        peer.record = Some(PeerRecord { thread, turns, before });
                    }
                    ProjectReport::Accepted { key, target, turn, .. } => {
                        let Some(index) = drafts.iter().position(|draft| {
                            draft.belongs_to(link)
                                && draft.submitted.as_ref().is_some_and(|sent| sent.key == key)
                                && draft.thread.as_ref().map_or(turn == 1, |id| id == &target.thread)
                        }) else {
                            return Err(CHANGED.into());
                        };
                        drafts.remove(index);
                        peer.composing = false;
                        peer.accepted = Some(target.clone());
                        self.notice = Some(format!(
                            "{} accepted turn {turn} in {}.",
                            link.destination.pair.peer.name, target.thread
                        ));
                        focus(effects);
                        return Ok(Some(peer.read(&target, None)));
                    }
                    ProjectReport::Retired { .. } => {
                        return Err("The owner accepted this message. The thread was moved or deleted. Check it on that machine.".into());
                    }
                    ProjectReport::Unknown { .. } => {
                        peer.can_revise = true;
                        self.notice = Some("No receipt was found. Retry the same message with its original key, or edit it as a new message.".into());
                    }
                    ProjectReport::Stopping { target, turn } => {
                        self.notice = Some(format!(
                            "Asked {} to stop turn {turn}.",
                            link.destination.pair.peer.name
                        ));
                        return Ok(Some(peer.read(&target, None)));
                    }
                    ProjectReport::Unavailable { reason } => return Err(reason),
                }
            }
            _ => return Err(CHANGED.into()),
        }
        focus(effects);
        Ok(None)
    }
}

impl LinkedProjects {
    pub(in crate::agent::controller) fn hear(
        &mut self,
        serial: u64,
        outcome: Result<Box<Answer>, String>,
    ) -> Vec<AgentEffect> {
        let Some(view) = self.view.as_mut() else {
            return Vec::new();
        };
        if !view
            .pending
            .as_ref()
            .is_some_and(|pending| pending.serial == serial && !pending.saving)
        {
            return Vec::new();
        }
        let Some(pending) = view.pending.take() else {
            return Vec::new();
        };
        let mut effects = vec![AgentEffect::NotifyDrawer];
        let result = outcome.and_then(|answer| view.answer(&pending.request, *answer, &mut self.drafts, &mut effects));
        match result {
            Ok(Some(request)) => {
                self.serial = self.serial.wrapping_add(1);
                view.begin(self.serial, request, false, &mut effects);
            }
            Ok(None) => {}
            Err(message) => view.fail(&pending.request, message),
        }
        effects
    }
}
