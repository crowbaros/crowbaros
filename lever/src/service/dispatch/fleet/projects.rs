mod owner;

use super::{Failure, RequestSender, Service, wire};
use crate::fleet::ProjectJob;
use crate::project::{Folder, ProjectError};
use crowbar_protocol::lever::{
    ErrorCode, FleetCall, FleetProjectCall, FleetProjectReport, FleetReply, FleetReport, FleetRequest, LinkedProject,
    LinkedProjectReply as Answer, LinkedProjectRequest as Request, ProjectReport, ProjectVisit, Reply,
};
use std::collections::HashMap;

#[derive(Default)]
pub(in crate::service::dispatch) struct Projects {
    contacts: HashMap<u64, Request>,
    pending: HashMap<u64, owner::Pending>,
}

impl Projects {
    pub(in crate::service::dispatch) fn remove(&mut self, peer: u64) -> bool {
        self.contacts.remove(&peer);
        self.pending.remove(&peer).is_some()
    }
}

fn refused(reason: &str) -> wire::RequestOutcome {
    wire::error_outcome(ErrorCode::Refused, reason)
}

fn answered(answer: Answer) -> wire::RequestOutcome {
    wire::RequestOutcome {
        reply: Some(Reply::LinkedProject(Box::new(answer)).into()),
        ..Default::default()
    }
}

fn problem(error: ProjectError) -> wire::RequestOutcome {
    wire::error_outcome(error.code(), error.message())
}

fn unavailable(reason: &str) -> ProjectReport {
    ProjectReport::Unavailable { reason: reason.into() }
}

fn visit_unavailable(link: LinkedProject, operation: &ProjectVisit, reason: &str) -> wire::RequestOutcome {
    let reason = match operation {
        ProjectVisit::Threads { .. } => format!("Results are incomplete. {reason}"),
        ProjectVisit::Launch { .. } | ProjectVisit::Reply { .. } | ProjectVisit::Resolve { .. } => {
            format!("{reason} Check the receipt with the original key before sending again.")
        }
        _ => reason.to_owned(),
    };
    answered(Answer::Visited {
        link,
        response: Box::new(unavailable(&reason)),
    })
}

impl Service {
    pub(super) fn project_route(&self, project: &str) -> Result<ProjectJob, wire::RequestOutcome> {
        let saved = self.recorded().launch_project(Some(project), None).map_err(problem)?;
        if saved.id != project {
            return Err(refused("Use the project ID shown on this machine."));
        }
        Ok(ProjectJob::Share {
            folder: saved.folder,
            database: self.recorded().history_path(),
        })
    }

    pub(in crate::service::dispatch) fn handle_linked_project(
        &mut self,
        peer: u64,
        request: Request,
    ) -> wire::RequestOutcome {
        if !matches!(self.peers.request_sender(), Some(RequestSender::Person)) {
            return wire::error_outcome(ErrorCode::Unauthorized, "Only the person can use linked projects.");
        }
        if let Request::GoalTask { operation } = request {
            return self.handle_linked_task(peer, *operation);
        }
        if let Request::Unlink { link } = request {
            return match self.record().unlink_project(&link) {
                Ok(()) => answered(Answer::Unlinked { link }),
                Err(error) => problem(error),
            };
        }
        let Some(state) = self.store_dir() else {
            return refused("Could not open the fleet record.");
        };
        let mut job = ProjectJob::None;
        let action = match &request {
            Request::Links { .. } => FleetRequest::List {},
            Request::Inspect { destination } | Request::Link { destination, .. } => {
                if let Request::Inspect { .. } = &request {
                    let projects = match self.recorded().projects() {
                        Ok(catalog) => catalog.projects,
                        Err(error) => return problem(error),
                    };
                    job = ProjectJob::Inspect(
                        projects
                            .into_iter()
                            .filter(|p| p.archive.is_none())
                            .filter_map(|p| {
                                let identity = p.folder_identities.get(&p.primary)?.0.clone();
                                Some((
                                    p.id,
                                    Folder {
                                        path: p.primary,
                                        identity,
                                    },
                                ))
                            })
                            .collect(),
                    );
                }
                FleetRequest::Contact {
                    destination: destination.clone(),
                    operation: FleetCall::Project(Box::new(FleetProjectCall::Inspect {})),
                }
            }
            Request::Visit { link, operation } => {
                if !operation.valid_at(&link.place)
                    || link.place.owner != link.destination.pair.peer.id
                    || !self
                        .recorded()
                        .project_links(Some(&link.local))
                        .is_ok_and(|links| links.contains(link))
                {
                    return refused("This link no longer matches the destination. Check the saved links.");
                }
                if !matches!(operation.as_ref(), ProjectVisit::Resolve { .. })
                    && !self
                        .recorded()
                        .launch_project(Some(&link.local), None)
                        .is_ok_and(|p| p.id == link.local)
                {
                    return refused("Restore the local project before visiting this link.");
                }
                let call = FleetProjectCall::Visit {
                    place: link.place.clone(),
                    operation: operation.clone(),
                };
                if !self.can_send_to_peer(&call) {
                    return refused("Keep private or oversized messages on this machine.");
                }
                FleetRequest::Contact {
                    destination: link.destination.clone(),
                    operation: FleetCall::Project(Box::new(call)),
                }
            }
            Request::Unlink { .. } | Request::GoalTask { .. } => return refused("Check the selected link."),
        };
        if let Err(error) = self.peers.fleet.submit(peer, state, action, job, None) {
            return refused(&error.explanation().1);
        }
        self.peers.linked.contacts.insert(peer, request);
        wire::RequestOutcome::default()
    }

    pub(super) fn finish_project_request(
        &mut self,
        peer: u64,
        result: Result<FleetReply, Failure>,
        suggestions: Vec<String>,
    ) -> wire::PeerReply {
        let Some(request) = self.peers.linked.contacts.remove(&peer) else {
            return super::reply(peer, result);
        };
        let outcome = self.project_answer(request, result, suggestions);
        wire::PeerReply {
            peer_id: peer,
            subscribe: None,
            message: outcome
                .reply
                .unwrap_or_else(|| wire::error_reply(ErrorCode::Refused, "Check the selected project.")),
        }
    }

    fn project_answer(
        &mut self,
        request: Request,
        result: Result<FleetReply, Failure>,
        suggestions: Vec<String>,
    ) -> wire::RequestOutcome {
        let result = match result {
            Err(error) => {
                let (code, reason) = error.explanation();
                let reason = reason.as_ref();
                return match request {
                    Request::Visit { link, operation } => {
                        let reason = if error == Failure::Unavailable && operation.key().is_some() {
                            "No answer from the owner. It may still be checking the harness or processing the message."
                        } else {
                            reason
                        };
                        visit_unavailable(link, &operation, reason)
                    }
                    _ => wire::error_outcome(code, reason),
                };
            }
            Ok(reply) => reply,
        };
        if let (Request::Links { local }, FleetReply::List { pairs, .. }) = (&request, &result) {
            return match self.recorded().project_links(local.as_deref()) {
                Ok(links) => answered(Answer::Links {
                    links,
                    pairs: pairs.clone(),
                }),
                Err(error) => problem(error),
            };
        }
        let FleetReply::Received { destination, response } = result else {
            return refused("The destination could not be verified. Check the pairing.");
        };
        let FleetReport::Project(report) = response else {
            let reason = if matches!(response, FleetReport::Stale {}) {
                "The project or folder is unavailable or changed. Check it on the owning machine."
            } else {
                "This route does not share a project. Open a project route on the owning machine."
            };
            return match request {
                Request::Visit { link, operation } => visit_unavailable(link, &operation, reason),
                _ => refused(reason),
            };
        };
        match (request, *report) {
            (Request::Inspect { destination: selected }, FleetProjectReport::Offered(offer))
                if selected == destination =>
            {
                answered(Answer::Inspected { offer, suggestions })
            }
            (
                Request::Link {
                    local,
                    destination: selected,
                    place,
                },
                FleetProjectReport::Offered(offer),
            ) if selected == destination && place == offer.place => {
                let link = LinkedProject {
                    local,
                    destination,
                    place,
                    name: offer.name,
                };
                match self.record().link_project(&link) {
                    Ok(()) => answered(Answer::Linked { link }),
                    Err(error) => problem(error),
                }
            }
            (Request::Visit { link, operation }, FleetProjectReport::Visited { place, response })
                if link.destination == destination
                    && link.place == place
                    && operation.accepts(&place, &response)
                    && self
                        .recorded()
                        .project_links(Some(&link.local))
                        .is_ok_and(|links| links.contains(&link)) =>
            {
                answered(Answer::Visited { link, response })
            }
            _ => refused("The project or link changed. Check both destinations again."),
        }
    }
}
