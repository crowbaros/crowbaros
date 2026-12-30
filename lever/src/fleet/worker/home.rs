use super::{
    Channel, Failure, FleetCall, FleetPair, FleetReply, FleetReport, FleetRequest, News, Result, Role, Worker, accept,
    encode, listen, transport,
};
use crate::agent_home::sharing::{self, SharedFiles};
use crowbar_protocol::lever::{
    DEFINITION_CHUNK_BYTES, FleetHomeCall, FleetHomeReport, HomeOffer, HomeReview, HomeSelection, ReviewHome,
};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::mpsc;

impl Worker {
    pub(super) fn check_definition(&self, offer: &HomeOffer, text: Option<&str>) -> Result<()> {
        if offer
            .selection
            .definitions
            .iter()
            .any(|entry| crate::credentials::in_definition(&entry.path.to_string()))
        {
            return Err(Failure::HomePrivate);
        }
        let (reply, result) = mpsc::channel();
        self.notify(News::CheckHome {
            offer: Box::new(offer.clone()),
            text: text.map(str::to_owned),
            reply,
        })?;
        if result.recv().map_err(|_| Failure::Cancelled)? {
            Ok(())
        } else {
            Err(Failure::HomePrivate)
        }
    }
}

pub(super) fn serve(
    worker: &Worker,
    home: &Path,
    pair: FleetPair,
    address: SocketAddr,
    selection: HomeSelection,
) -> Result<FleetReply> {
    let key = worker.trust.key_for(&pair)?;
    let files = sharing::selected(home, &selection).map_err(|_| Failure::HomeSelection)?;
    let offer = HomeOffer {
        owner: pair,
        route: encode(&*transport::random()?),
        selection,
    };
    for text in files.values() {
        worker.check_definition(&offer, text.as_deref())?;
    }
    let listener = listen(address)?;
    let ready = FleetReply::SharingHome {
        offer: Box::new(offer.clone()),
        address: listener.local_addr()?,
    };
    match worker.next(ready, None)? {
        FleetRequest::Wait {} => (),
        FleetRequest::Cancel {} => return Ok(FleetReply::Cancelled {}),
        _ => return Err(Failure::Step),
    }
    loop {
        let stream = accept(&listener, &worker.stop, None)?;
        let Ok(mut channel) = Channel::paired(stream, &worker.stop, Role::Responder, &key, &offer.owner) else {
            continue;
        };
        let Ok(call) = channel.receive::<FleetCall>() else {
            continue;
        };
        worker.trust.key_for(&offer.owner)?;
        let report = match call {
            FleetCall::Verify {} => FleetReport::Verified {},
            FleetCall::Home(call) => {
                let report = respond(worker, &offer, &files, call)?;
                if !sharing::current(home, &offer.selection.revision) {
                    let _ = channel.send(&FleetReport::Stale {});
                    return Err(Failure::HomeSelection);
                }
                report
            }
            FleetCall::Project(_) | FleetCall::Pending {} => FleetReport::VerificationOnly {},
            FleetCall::Answer { .. } => FleetReport::Stale {},
            FleetCall::Threads(_) | FleetCall::Task(_) => FleetReport::Invalid {},
        };
        worker.trust.key_for(&offer.owner)?;
        let _ = channel.send(&report);
    }
}

fn respond(worker: &Worker, offer: &HomeOffer, files: &SharedFiles, call: FleetHomeCall) -> Result<FleetReport> {
    let report = match call {
        FleetHomeCall::Inspect {} => {
            worker.check_definition(offer, None)?;
            FleetHomeReport::Offered(offer.clone())
        }
        FleetHomeCall::Read { file, offset } => {
            let Some(text) = files.get(&file.path).filter(|_| file.offer == *offer) else {
                return Ok(FleetReport::Stale {});
            };
            worker.check_definition(offer, text.as_deref())?;
            match text {
                Some(text) => {
                    let Some(rest) = text.get(offset..).filter(|rest| !rest.is_empty()) else {
                        return Ok(FleetReport::Stale {});
                    };
                    let end = rest.floor_char_boundary(DEFINITION_CHUNK_BYTES);
                    FleetHomeReport::Text {
                        file: *file,
                        offset,
                        text: rest[..end].to_owned(),
                        more: end < rest.len(),
                    }
                }
                None if offset == 0 => FleetHomeReport::Removed { file: *file },
                None => return Ok(FleetReport::Stale {}),
            }
        }
    };
    Ok(FleetReport::Home(Box::new(report)))
}

fn fetch(worker: &Worker, request: &ReviewHome) -> Result<Option<String>> {
    worker.check_definition(&request.file.offer, None)?;
    let mut contents = String::new();
    loop {
        let operation = FleetCall::Home(FleetHomeCall::Read {
            file: Box::new(request.file.clone()),
            offset: contents.len(),
        });
        let FleetReply::Received {
            response: FleetReport::Home(report),
            ..
        } = worker.contact(request.destination.clone(), operation)?
        else {
            return Err(Failure::HomeRoute);
        };
        match *report {
            FleetHomeReport::Removed { .. } => return Ok(None),
            FleetHomeReport::Text { text, more, .. } => {
                contents.push_str(&text);
                if !more {
                    sharing::checked_text(&request.file.path, &contents).map_err(|_| Failure::HomeSelection)?;
                    return Ok(Some(contents));
                }
            }
            FleetHomeReport::Offered(_) => return Err(Failure::Verification),
        }
    }
}

pub(super) fn review(worker: &Worker, home: &Path, request: ReviewHome) -> Result<News> {
    let path = request.target().ok_or(Failure::HomeRoute)?;
    let incoming = fetch(worker, &request)?;
    worker.check_definition(&request.file.offer, incoming.as_deref())?;
    let (local_revision, local_text) = sharing::local(home, &path).map_err(|_| Failure::HomeLocal)?;
    let review = HomeReview {
        request,
        confirmation: encode(&*transport::random()?),
        local_revision,
        local_text,
        incoming,
    };
    let reply = FleetReply::HomeReview(Box::new(review.clone()));
    match worker.next(reply, None)? {
        FleetRequest::Cancel {} => return Ok(News::Done(Ok(FleetReply::Cancelled {}), Vec::new())),
        FleetRequest::ApplyHome { confirmation } if confirmation == review.confirmation => (),
        _ => return Err(Failure::Step),
    }
    if review.local_text == review.incoming {
        return Err(Failure::Step);
    }
    if fetch(worker, &review.request)? != review.incoming {
        return Err(Failure::HomeRoute);
    }
    let (_, current) = sharing::local(home, &path).map_err(|_| Failure::HomeLocal)?;
    if current != review.local_text {
        return Err(Failure::HomeConflict);
    }
    worker.trust.key_for(&review.request.destination.pair)?;
    Ok(News::ApplyHome(Box::new(review)))
}
