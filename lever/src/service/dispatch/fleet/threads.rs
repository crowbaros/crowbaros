mod moves;

use super::{Failure, RequestSender, Service, wire};
use crate::log::Log;
use crate::project::ProjectError;
use crowbar_protocol::lever::{
    ErrorCode, FleetCall, FleetDestination, FleetPair, FleetReply, FleetReport, FleetRequest, FleetThreadCall as Call,
    FleetThreadReport as Report, PairedThread, PairedThreadsReply as Answer, PairedThreadsRequest as Request, Reply,
};

const CHANGED: ProjectError =
    ProjectError::Refused("The machine or thread changed. Refresh Paired threads and check the owner.");
const PRIVATE: ProjectError = ProjectError::Refused("This record is private or too large. Open it on its own machine.");

fn answer(result: Result<Answer, ProjectError>) -> wire::RequestOutcome {
    match result {
        Ok(answer) => wire::RequestOutcome {
            reply: Some(Reply::PairedThreads(Box::new(answer)).into()),
            ..Default::default()
        },
        Err(error) => wire::error_outcome(error.code(), error.message()),
    }
}

fn report(result: Result<Report, ProjectError>) -> FleetReport {
    let message = result.unwrap_or_else(|error| Report::Refused {
        reason: match error {
            ProjectError::Refused(message) | ProjectError::Changed(message) => message,
            _ => "The owner could not read or save this thread. Check it on that machine.",
        }
        .into(),
    });
    FleetReport::Threads(Box::new(message))
}

fn operation(request: &Request) -> Option<(&FleetDestination, Call)> {
    match request {
        Request::Owners {} | Request::List { .. } => None,
        Request::Refresh { destination, after } => Some((destination, Call::List { after: after.clone() })),
        Request::Open {
            destination,
            thread,
            before,
        } => Some((
            destination,
            Call::Open {
                thread: thread.clone(),
                before: *before,
            },
        )),
        Request::Review { destination, .. } => Some((destination, Call::Offer {})),
        Request::Move { review } => Some((
            &review.destination,
            Call::Take {
                transfer: review.transfer.clone(),
            },
        )),
    }
}

impl Service {
    pub(in crate::service::dispatch) fn handle_paired_threads(
        &mut self,
        peer: u64,
        request: Request,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        if !matches!(self.peers.request_sender(), Some(RequestSender::Person)) {
            return wire::error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can browse or move paired threads.",
            );
        }
        if let Request::List { owner: None, after } = &request {
            return answer(self.local_threads(after.as_deref()));
        }
        if let Request::Move { review } = &request
            && let Err(error) = self.validate_move(review, log)
        {
            return answer(Err(error));
        }
        let retry = matches!(&request, Request::Review { thread, .. }
            if self.recorded().departure(thread).is_ok_and(|entry| entry.is_some()));
        let action = if retry {
            FleetRequest::List {}
        } else if let Some((destination, call)) = operation(&request) {
            if !call.valid_for(&destination.pair) || !self.can_send_to_peer(&call) {
                return answer(Err(CHANGED));
            }
            FleetRequest::Contact {
                destination: destination.clone(),
                operation: FleetCall::Threads(Box::new(call)),
            }
        } else {
            FleetRequest::List {}
        };
        let outcome = self.submit_fleet(peer, action);
        if outcome.reply.is_none() {
            self.peers.paired_threads.insert(peer, request);
        }
        outcome
    }

    fn local_threads(&self, after: Option<&str>) -> Result<Answer, ProjectError> {
        let recorded = self.recorded();
        let mut page = recorded.paired_threads(after, false)?;
        let mut departures = Vec::new();
        for row in &mut page.threads {
            row.waiting |= self.waiting_on_person(&row.thread);
            if row.archived
                && let Some(departure) = recorded.departure(&row.thread)?
            {
                departures.push(departure);
            }
        }
        Ok(Answer::Listed {
            owner: None,
            page,
            departures,
        })
    }

    pub(super) fn paired_answer(
        &mut self,
        request: Request,
        result: Result<FleetReply, Failure>,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        let reply = match result {
            Err(error) => {
                let (code, message) = error.explanation();
                if matches!(request, Request::Move { .. }) {
                    return wire::error_outcome(
                        code,
                        "Move not confirmed. Refresh Paired threads and check the original owner before trying again.",
                    );
                }
                return wire::error_outcome(code, &message);
            }
            Ok(reply) => reply,
        };
        answer(self.paired_result(request, reply, log))
    }

    fn paired_result(&mut self, request: Request, reply: FleetReply, log: &mut Log) -> Result<Answer, ProjectError> {
        if let FleetReply::List { local, pairs } = reply {
            return match request {
                Request::Owners {} => Ok(Answer::Owners {
                    local,
                    peers: self.recorded().paired_owners(pairs)?,
                }),
                Request::List {
                    owner: Some(owner),
                    after,
                } if pairs.contains(&owner) => {
                    let page = self.recorded().saved_threads(&owner, after.as_deref())?;
                    Ok(Answer::Listed {
                        owner: Some(owner),
                        page,
                        departures: Vec::new(),
                    })
                }
                Request::Review { destination, thread } if pairs.contains(&destination.pair) => {
                    let entry = self.recorded().departure(&thread)?.ok_or(CHANGED)?;
                    if entry.abandoned || entry.review.destination.pair != destination.pair {
                        return Err(ProjectError::Refused(
                            "This thread already moved or is waiting for a receipt from another machine. Check Paired threads.",
                        ));
                    }
                    if let Some(thread) = entry.received {
                        return Ok(Answer::Moved {
                            transfer: entry.review.transfer,
                            thread,
                        });
                    }
                    let mut review = entry.review;
                    review.destination = destination;
                    Ok(Answer::Review {
                        review: Box::new(review),
                        retry: true,
                    })
                }
                _ => Err(CHANGED),
            };
        }
        let FleetReply::Received {
            destination,
            response: FleetReport::Threads(report),
        } = reply
        else {
            return Err(CHANGED);
        };
        let (selected, call) = operation(&request).ok_or(CHANGED)?;
        if *selected != destination || !call.accepts(&destination.pair, &report) {
            return Err(CHANGED);
        }
        match (request, *report) {
            (_, Report::Refused { reason }) => Err(ProjectError::Invalid(reason)),
            (Request::Refresh { after, .. }, Report::List { page }) => {
                self.record().save_threads(&destination, after.as_deref(), &page)?;
                Ok(Answer::Refreshed { destination, page })
            }
            (Request::Open { .. }, Report::Opened { record }) => Ok(Answer::Opened { destination, record }),
            (Request::Review { thread, .. }, Report::Offered { instance }) => {
                let review = self.review_thread_move(&destination, &thread, &instance, log)?;
                Ok(Answer::Review {
                    review: Box::new(review),
                    retry: false,
                })
            }
            (Request::Move { .. }, Report::Received { transfer, thread }) => {
                self.record().confirm_departure(&transfer, &thread)?;
                Ok(Answer::Moved { transfer, thread })
            }
            _ => Err(CHANGED),
        }
    }

    fn shared_row(&mut self, row: &mut PairedThread) {
        row.waiting |= self.waiting_on_person(&row.thread);
        if !self.can_send_to_peer(&row.title) {
            row.title.clear();
        }
        if !self.can_send_to_peer(&row.project) {
            row.project = Some("Private project".into());
        }
    }

    pub(super) fn share_threads(&mut self, peer: u64, pair: &FleetPair, call: Call) -> FleetReport {
        if !self.peers.fleet.serving(peer, pair) || !call.valid_for(&pair.reversed()) {
            return FleetReport::Invalid {};
        }
        let result = self.thread_visit(call).and_then(|response| {
            if self.can_send_to_peer(&response) {
                Ok(response)
            } else {
                Err(PRIVATE)
            }
        });
        report(result)
    }

    fn thread_visit(&mut self, call: Call) -> Result<Report, ProjectError> {
        match call {
            Call::List { after } => {
                let mut page = self.recorded().paired_threads(after.as_deref(), true)?;
                for row in &mut page.threads {
                    self.shared_row(row);
                }
                Ok(Report::List { page })
            }
            Call::Open { thread, before } => {
                if self.recorded().being_deleted(&thread) {
                    return Err(CHANGED);
                }
                let mut record = self.recorded().open_paired_thread(&thread, before)?;
                self.shared_row(&mut record.row);
                let count = record.turns.len();
                record.turns.retain(|turn| self.can_send_to_peer(turn));
                record.withheld |= count != record.turns.len();
                Ok(Report::Opened {
                    record: Box::new(record),
                })
            }
            Call::Offer {} => Ok(Report::Offered {
                instance: self.receiving_instance(None)?,
            }),
            Call::Take { transfer } => {
                if let Some(thread) = self.recorded().thread_arrival(&transfer)? {
                    return Ok(Report::Received { transfer, thread });
                }
                self.receiving_instance(Some(&transfer.instance))?;
                Ok(Report::Ready { transfer })
            }
        }
    }
}
