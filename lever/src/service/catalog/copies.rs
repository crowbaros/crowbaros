use super::super::instances::ProjectCheck;
use super::search::TIMEOUT;
use super::{CatalogChoice, Folder, Log, PeerReply, SendClient, Service};
use crowbar_protocol::lever::{ClientRequest, SendDelegate};
use std::time::{Duration, Instant};

pub(super) struct WaitingRequest {
    pub(super) client: SendClient,
    pub(super) request: ClientRequest,
    pub(super) models: Option<CopyModels>,
}

pub(super) struct CopyModels {
    cwd: String,
    folders: Vec<Folder>,
    choices: Vec<CatalogChoice>,
    deadline: Instant,
}

impl Service {
    fn unread_choices(&self, target: &SendDelegate, cwd: &str, folders: &[Folder]) -> Vec<CatalogChoice> {
        self.instances
            .settings()
            .enabled_instances()
            .filter(|inst| self.delegate_permission(&inst.id, Some(&[])).is_ok())
            .filter_map(|inst| match target {
                SendDelegate::Exact {
                    instance,
                    model,
                    effort,
                    ..
                } => (*instance == inst.id).then(|| CatalogChoice::new(&inst.id, cwd, Some(model), Some(effort), None)),
                SendDelegate::Named { .. } => Some(CatalogChoice::new(&inst.id, cwd, None, None, None)),
            })
            .filter(|choice| choice.needed(self, Some(folders)).is_ok_and(|probe| probe.is_some()))
            .collect()
    }

    pub(in super::super) fn wait_for_copy_models(
        &mut self,
        client: SendClient,
        request: ClientRequest,
        cwd: &str,
        folders: &[Folder],
    ) -> Option<ClientRequest> {
        let ClientRequest::Send {
            thread: None,
            delegate: Some(target),
            ..
        } = &request
        else {
            return Some(request);
        };
        let choices = self.unread_choices(target, cwd, folders);
        if choices.is_empty() {
            return Some(request);
        }
        self.catalog.checking.push(WaitingRequest {
            client,
            request,
            models: Some(CopyModels {
                cwd: cwd.to_owned(),
                folders: folders.to_vec(),
                choices,
                deadline: Instant::now() + TIMEOUT,
            }),
        });
        None
    }

    pub(in super::super) fn next_copy_models(&self) -> Option<Duration> {
        let now = Instant::now();
        self.catalog
            .checking
            .iter()
            .filter_map(|waiting| waiting.models.as_ref())
            .map(|models| models.deadline.saturating_duration_since(now))
            .min()
    }

    pub(super) fn end_model_reads(&mut self, peer: u64) {
        let reads = |waiting: &WaitingRequest| waiting.client.peer_id == peer && waiting.models.is_some();
        if !self.catalog.checking.iter().any(reads) {
            self.cancel_catalog_lookup(peer);
        }
    }

    pub(in super::super) fn advance_copy_models(&mut self, log: &mut Log, replies: &mut Vec<PeerReply>) {
        let mut read = Vec::new();
        for mut waiting in std::mem::take(&mut self.catalog.checking) {
            let peer = waiting.client.peer_id;
            let Some(models) = &mut waiting.models else {
                self.catalog.checking.push(waiting);
                continue;
            };
            models
                .choices
                .retain_mut(|choice| choice.validate(self, peer, Some(&models.folders), log).is_pending());
            if !models.choices.is_empty() && Instant::now() < models.deadline {
                self.catalog.checking.push(waiting);
                continue;
            }
            let folders = self.folder_rules(std::mem::take(&mut models.cwd));
            let draft = match &waiting.request {
                ClientRequest::Send { draft_key, .. } => draft_key.clone(),
                _ => None,
            };
            let outcome = self.check_project_folders(
                peer,
                ProjectCheck::SendDelegate {
                    client: waiting.client,
                    request: Box::new(waiting.request),
                    folders,
                    models_read: true,
                },
            );
            replies.extend(outcome.reply.map(|reply| PeerReply {
                peer_id: peer,
                message: reply.for_draft(draft),
                subscribe: None,
            }));
            read.push(peer);
        }
        for peer in read {
            self.end_model_reads(peer);
        }
    }
}
