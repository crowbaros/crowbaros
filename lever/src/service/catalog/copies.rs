use super::super::instances::ProjectCheck;
use super::search::TIMEOUT;
use super::{CatalogChoice, Folder, Log, PeerReply, SendClient, Service};
use crowbar_protocol::lever::{ClientRequest, SendDelegate};
use std::time::{Duration, Instant};

pub(super) struct WaitingRequest {
    pub(super) client: SendClient,
    pub(super) request: ClientRequest,
    pub(super) models: Option<ModelReads>,
}

pub(in super::super) struct ModelReads {
    cwd: String,
    folders: Option<Vec<Folder>>,
    choices: Vec<CatalogChoice>,
    deadline: Instant,
}

impl ModelReads {
    pub(in super::super) fn new(cwd: &str, folders: Option<&[Folder]>, choices: Vec<CatalogChoice>) -> Self {
        Self {
            cwd: cwd.to_owned(),
            folders: folders.map(<[_]>::to_vec),
            choices,
            deadline: Instant::now() + TIMEOUT,
        }
    }
}

impl Service {
    fn unread_choices(&self, target: &SendDelegate, cwd: &str, folders: &[Folder]) -> Vec<CatalogChoice> {
        self.instances
            .settings()
            .enabled_instances()
            .filter(|inst| self.delegate_permission(&inst.id, Some(&[])).is_ok())
            .flat_map(|inst| {
                let exact =
                    |model: &str, effort: &str| CatalogChoice::new(&inst.id, cwd, Some(model), Some(effort), None);
                match target {
                    SendDelegate::Exact {
                        instance,
                        model,
                        effort,
                        ..
                    } if *instance == inst.id => vec![exact(model, effort)],
                    SendDelegate::Exact { .. } => Vec::new(),
                    SendDelegate::Named { .. } => vec![CatalogChoice::new(&inst.id, cwd, None, None, None)],
                    SendDelegate::Saved { choice } => choice
                        .members
                        .iter()
                        .map(|member| &member.target)
                        .filter(|target| target.instance == inst.id)
                        .map(|target| (&target.model, &target.effort))
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .map(|(model, effort)| exact(model, effort))
                        .collect(),
                }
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
        self.wait_for_models(client, request, ModelReads::new(cwd, Some(folders), choices));
        None
    }

    pub(in super::super) fn wait_for_models(&mut self, client: SendClient, request: ClientRequest, reads: ModelReads) {
        self.catalog.checking.push(WaitingRequest {
            client,
            request,
            models: Some(reads),
        });
    }

    pub(in super::super) fn next_model_reads(&self) -> Option<Duration> {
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

    pub(in super::super) fn advance_model_reads(&mut self, log: &mut Log, replies: &mut Vec<PeerReply>) {
        let mut read = Vec::new();
        for mut waiting in std::mem::take(&mut self.catalog.checking) {
            let peer = waiting.client.peer_id;
            let Some(models) = &mut waiting.models else {
                self.catalog.checking.push(waiting);
                continue;
            };
            models
                .choices
                .retain_mut(|choice| choice.validate(self, peer, models.folders.as_deref(), log).is_pending());
            if !models.choices.is_empty() && Instant::now() < models.deadline {
                self.catalog.checking.push(waiting);
                continue;
            }
            let cwd = std::mem::take(&mut models.cwd);
            read.push(peer);
            let reply = match waiting.request {
                ClientRequest::RecoverTasks(request) => {
                    let group = request.group.clone();
                    let outcome = self.check_recovery(waiting.client, request, true);
                    outcome.reply.map(|reply| reply.for_request(group))
                }
                request => {
                    let draft = match &request {
                        ClientRequest::Send { draft_key, .. } => draft_key.clone(),
                        _ => None,
                    };
                    let check = ProjectCheck::SendDelegate {
                        client: waiting.client,
                        request: Box::new(request),
                        folders: self.folder_rules(cwd),
                        models_read: true,
                    };
                    let outcome = self.check_project_folders(peer, check);
                    outcome.reply.map(|reply| reply.for_draft(draft))
                }
            };
            replies.extend(reply.map(|message| PeerReply {
                peer_id: peer,
                message,
                subscribe: None,
            }));
        }
        for peer in read {
            self.end_model_reads(peer);
        }
    }
}
