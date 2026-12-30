use super::{BackendError, LiveLeverBackend, REQUEST_TIMEOUT, reply_before};
use crowbar_protocol::lever::{
    AgentHomeReply, ClientRequest, DefinitionPath, FleetCall, FleetDestination, FleetHomeCall, FleetHomeReport,
    FleetPair, FleetReply, FleetReport, FleetRequest, HomeFile, HomeOffer, HomeReview, LinkedProject,
    LinkedProjectReply, LinkedProjectRequest, Reply, ReviewHome, is_definition_revision,
};
use std::net::SocketAddr;
use std::time::Instant;

#[derive(Clone)]
pub(crate) struct Source {
    pub pair: FleetPair,
    pub link: Option<LinkedProject>,
}

impl Source {
    pub(crate) fn definitions(&self, address: SocketAddr, offer: &HomeOffer) -> Vec<ReviewHome> {
        let destination = FleetDestination {
            pair: self.pair.clone(),
            address,
        };
        offer
            .selection
            .definitions
            .iter()
            .filter_map(|entry| {
                let request = ReviewHome {
                    destination: destination.clone(),
                    file: HomeFile {
                        offer: offer.clone(),
                        path: entry.path.clone(),
                    },
                    link: self.link.clone(),
                };
                request.target().map(|_| request)
            })
            .collect()
    }
}

pub(crate) enum Query {
    Machines(Option<String>),
    Inspect(Box<Source>, SocketAddr),
    Compare(Box<ReviewHome>),
}

pub(crate) struct Pending {
    pub review: HomeReview,
    pub save: Box<dyn FnOnce() -> Result<String, BackendError> + Send>,
}

pub(crate) enum Answer {
    Machines(Vec<Source>),
    Files(Vec<ReviewHome>),
    Compared(Box<Pending>),
    Saved {
        path: DefinitionPath,
        revision: String,
        removed: bool,
    },
}

fn fleet(request: FleetRequest) -> ClientRequest {
    ClientRequest::Fleet(Box::new(request))
}

fn changed() -> BackendError {
    BackendError::Transport("The pairing or offer changed. Check both machines and start a new review.".into())
}

impl LiveLeverBackend {
    pub(super) fn home_query(&self, query: Query) -> Result<Answer, BackendError> {
        match query {
            Query::Machines(None) => {
                if let Reply::Fleet(reply) = self.request(&fleet(FleetRequest::List {}))?
                    && let FleetReply::List { local, pairs } = *reply
                {
                    let sources = pairs
                        .into_iter()
                        .filter(|pair| Some(&pair.local) == local.as_ref())
                        .map(|pair| Source { pair, link: None })
                        .collect();
                    return Ok(Answer::Machines(sources));
                }
                Err(changed())
            }
            Query::Machines(Some(local)) => {
                let links = LinkedProjectRequest::Links {
                    local: Some(local.clone()),
                };
                if let Reply::LinkedProject(reply) = self.request(&ClientRequest::LinkedProject(Box::new(links)))?
                    && let LinkedProjectReply::Links { pairs, links } = *reply
                {
                    let sources = links
                        .into_iter()
                        .filter(|link| link.local == local && pairs.contains(&link.destination.pair))
                        .map(|link| Source {
                            pair: link.destination.pair.clone(),
                            link: Some(link),
                        })
                        .collect();
                    return Ok(Answer::Machines(sources));
                }
                Err(changed())
            }
            Query::Inspect(source, address) => {
                let destination = FleetDestination {
                    pair: source.pair.clone(),
                    address,
                };
                let contact = FleetRequest::Contact {
                    destination: destination.clone(),
                    operation: FleetCall::Home(FleetHomeCall::Inspect {}),
                };
                if let Reply::Fleet(reply) = self.request(&fleet(contact))?
                    && let FleetReply::Received {
                        destination: from,
                        response: FleetReport::Home(report),
                    } = *reply
                    && from == destination
                    && let FleetHomeReport::Offered(offer) = *report
                    && offer.comes_from(&source.pair)
                {
                    return Ok(Answer::Files(source.definitions(address, &offer)));
                }
                Err(changed())
            }
            Query::Compare(request) => {
                let path = request.target().ok_or_else(changed)?;
                let deadline = Instant::now() + REQUEST_TIMEOUT;
                let mut stream = self.connect(deadline)?;
                stream
                    .write_frame_before(&fleet(FleetRequest::ReviewHome(request.clone())), deadline)
                    .map_err(|_| changed())?;
                let reply = reply_before(&mut stream, deadline, |_| changed().to_string())?;
                if let Reply::Fleet(reply) = reply
                    && let FleetReply::HomeReview(review) = *reply
                    && review.answers(&request)
                {
                    let confirmation = review.confirmation.clone();
                    let save = Box::new(move || {
                        let deadline = Instant::now() + REQUEST_TIMEOUT;
                        let uncertain =
                            || format!("Could not confirm the save. Check the history of {path} before trying again.");
                        stream
                            .write_frame_before(&fleet(FleetRequest::ApplyHome { confirmation }), deadline)
                            .map_err(|_| BackendError::Transport(uncertain()))?;
                        match reply_before(&mut stream, deadline, |_| uncertain())? {
                            Reply::AgentHome(AgentHomeReply::Saved { path: saved, revision })
                                if saved == path && is_definition_revision(&revision) =>
                            {
                                Ok(revision)
                            }
                            _ => Err(BackendError::Transport(uncertain())),
                        }
                    });
                    return Ok(Answer::Compared(Box::new(Pending { review: *review, save })));
                }
                Err(changed())
            }
        }
    }
}

#[cfg(test)]
mod tests;
