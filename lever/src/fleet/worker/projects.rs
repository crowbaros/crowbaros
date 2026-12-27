use super::{
    Channel, Failure, FleetCall, FleetPair, FleetReply, FleetReport, FleetRequest, News, Result, Role, Worker, accept,
    listen,
};
use crate::project::Folder;
use crate::store::{LinkedMessage, Store};
use crowbar_protocol::lever::{FleetProjectCall, FleetProjectReport, ProjectPlace, ProjectVisit};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

#[derive(Default)]
pub(crate) enum ProjectJob {
    #[default]
    None,
    Inspect(Vec<(String, Folder)>),
    Share {
        folder: Folder,
        database: PathBuf,
    },
}

pub(crate) struct ProjectContact {
    pub(crate) pair: FleetPair,
    pub(crate) place: ProjectPlace,
    pub(crate) folders: Vec<Folder>,
    pub(crate) repository: Option<String>,
    pub(crate) call: FleetProjectCall,
    pub(crate) matches: Option<(Vec<String>, Option<u32>)>,
    pub(crate) reply: mpsc::Sender<FleetReport>,
}

fn repository_name(url: &str) -> Option<String> {
    if url.is_empty() || url.len() > 4096 || url.chars().any(char::is_whitespace) {
        return None;
    }
    let url = url.split(['?', '#']).next()?.trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let (host, path) = if let Some((scheme, url)) = url.split_once("://") {
        if !matches!(scheme, "https" | "http" | "ssh" | "git") {
            return None;
        }
        url.split_once('/')?
    } else {
        url.split_once(':')?
    };
    let host = host.rsplit('@').next()?;
    if host.is_empty() || host.contains('/') || path.is_empty() || path.starts_with('/') {
        return None;
    }
    Some(format!("{}/{path}", host.to_ascii_lowercase()))
}

fn repository(folder: &Folder, pairing: &str) -> Option<String> {
    let repo = git2::Repository::open(&folder.path).ok()?;
    if repo.workdir()? != Path::new(&folder.path) {
        return None;
    }
    let origin = repo.find_remote("origin").ok()?;
    let name = repository_name(origin.url().ok()?)?;
    let mut digest = Sha256::new();
    digest.update(pairing);
    digest.update([0]);
    digest.update(name);
    Some(format!("{:x}", digest.finalize()))
}

impl ProjectJob {
    pub(super) fn suggestions(&self, result: &Result<FleetReply>) -> Vec<String> {
        if let Self::Inspect(candidates) = self
            && let Ok(FleetReply::Received {
                destination,
                response: FleetReport::Project(report),
            }) = result
            && let FleetProjectReport::Offered(offer) = report.as_ref()
            && let Some(remote) = &offer.repository
        {
            return candidates
                .iter()
                .filter(|(_, folder)| {
                    Folder::ancestors(&folder.path).first() == Some(folder)
                        && repository(folder, &destination.pair.pairing).as_ref() == Some(remote)
                })
                .map(|(id, _)| id.clone())
                .collect();
        }
        Vec::new()
    }
}

impl Worker {
    pub(super) fn serve_project(
        &self,
        pair: FleetPair,
        project: String,
        address: SocketAddr,
        job: &ProjectJob,
    ) -> Result<FleetReply> {
        let ProjectJob::Share { folder, database } = job else {
            return Err(Failure::Step);
        };
        let key = self.trust.key_for(&pair)?;
        let folders = Folder::ancestors(&folder.path);
        if folders.first() != Some(folder) {
            return Err(Failure::ProjectFolder);
        }
        let place = ProjectPlace {
            owner: pair.local.id.clone(),
            project: project.clone(),
            folder: folder.path.clone(),
            identity: LinkedMessage::identity(&folders),
        };
        let listener = listen(address)?;
        let offered = FleetReply::SharingProject {
            pair: pair.clone(),
            project,
            address: listener.local_addr()?,
        };
        match self.next(offered, None)? {
            FleetRequest::Wait {} => (),
            FleetRequest::Cancel {} => return Ok(FleetReply::Cancelled {}),
            _ => return Err(Failure::Step),
        }
        loop {
            let stream = accept(&listener, &self.stop, None)?;
            let Ok(mut channel) = Channel::paired(stream, &self.stop, Role::Responder, &key, &pair) else {
                continue;
            };
            let Ok(call) = channel.receive::<FleetCall>() else {
                continue;
            };
            self.trust.key_for(&pair)?;
            let report = match call {
                FleetCall::Verify {} => FleetReport::Verified {},
                FleetCall::Pending {} => FleetReport::VerificationOnly {},
                FleetCall::Answer { .. } => FleetReport::Stale {},
                FleetCall::Project(call) => self.project_call(&pair, &place, folder, database, *call)?,
            };
            self.trust.key_for(&pair)?;
            let _ = channel.send(&report);
        }
    }

    fn project_call(
        &self,
        pair: &FleetPair,
        place: &ProjectPlace,
        folder: &Folder,
        database: &Path,
        call: FleetProjectCall,
    ) -> Result<FleetReport> {
        let folders = Folder::ancestors(&folder.path);
        if folders.first() != Some(folder) || LinkedMessage::identity(&folders) != place.identity {
            return Ok(FleetReport::Stale {});
        }
        let mut matches = None;
        let mut origin = None;
        match &call {
            FleetProjectCall::Inspect {} => origin = repository(folder, &pair.pairing),
            FleetProjectCall::Visit {
                place: requested,
                operation,
            } => {
                if requested != place || !operation.valid_at(place) {
                    return Ok(FleetReport::Stale {});
                }
                if let ProjectVisit::Threads { query, offset } = operation.as_ref() {
                    matches = Store::search_linked_project(database, place, query, *offset).ok();
                }
            }
        }
        self.trust.key_for(pair)?;
        let (reply, result) = mpsc::channel();
        self.notify(News::Project(Box::new(ProjectContact {
            pair: pair.clone(),
            place: place.clone(),
            folders,
            repository: origin,
            call,
            matches,
            reply,
        })))?;
        result.recv().map_err(|_| Failure::Cancelled)
    }
}
