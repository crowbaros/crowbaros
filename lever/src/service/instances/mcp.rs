// SPDX-License-Identifier: MIT

mod cleanup;
mod refresh;
pub(super) use cleanup::Cleanup;
pub(super) use refresh::Refresh;

use super::super::wire::{Effects, PeerReply, ReplyFrame, RequestOutcome, error_outcome, error_reply};
use super::{InstanceCoordinator, start_worker};
use crate::keyring::Keyring;
use crate::probe::ProbeRunner;
use crate::shared_mcp::import::{Catalog, EXPIRED, Lease};
use crate::shared_mcp::{Change, ToolCache, key_status};
use crate::sys::WakeSender;
use crate::{factory, settings};
use crowbar_protocol::lever::{
    ErrorCode, HarnessInstanceConfig, McpChange, McpPreview, McpSelection, McpServerStatus, McpSnapshot, Reply,
    SharedMcpServer,
};
use std::sync::mpsc::{Receiver, TryRecvError};

const FAILED: &str = "Lever could not check the MCP servers. Try again.";
const STALE: &str = "Settings changed. Refresh the MCP servers and try again.";

pub(in crate::service) enum McpOperation {
    List,
    Preview,
    Import(McpSelection),
    Check(Box<SharedMcpServer>),
    Change(Box<McpChange>),
}

enum Answer {
    Reply(ReplyFrame),
    Preview(McpPreview, Lease),
    Save(Change),
}

type Result = std::result::Result<Answer, &'static str>;

pub(super) struct Pending {
    peer: Option<u64>,
    before: Vec<SharedMcpServer>,
    saved: Option<String>,
    wake: WakeSender,
    result: Receiver<Result>,
}

impl Pending {
    pub(super) fn forget(&mut self, peer: u64) {
        if self.peer == Some(peer) {
            self.peer = None;
        }
    }
}

fn catalog(sources: &[HarnessInstanceConfig], servers: &[SharedMcpServer], keys: &dyn Keyring) -> Catalog {
    let mut catalog = Catalog::default();
    for instance in sources {
        let mut source = catalog.source(format!("{} · {}", instance.kind.label(), instance.id));
        let variables = factory::describe(instance.kind).person_settings_variables;
        if instance
            .sensitive_env
            .iter()
            .any(|key| variables.contains(&key.as_str()))
        {
            source.problem("This harness uses a private settings location. Add its servers manually.");
            continue;
        }
        factory::import_mcp(&settings::to_harness_config(instance), &mut source);
    }
    catalog.compare(servers, keys);
    catalog
}

fn perform(
    operation: McpOperation,
    servers: Vec<SharedMcpServer>,
    harnesses: Vec<(String, String)>,
    sources: Vec<HarnessInstanceConfig>,
    lease: Option<Lease>,
    keys: &dyn Keyring,
    cache: ToolCache,
) -> Result {
    match operation {
        McpOperation::Preview => {
            let (preview, lease) = catalog(&sources, &servers, keys).preview()?;
            Ok(Answer::Preview(preview, lease))
        }
        McpOperation::Import(selection) => {
            let lease = lease.filter(|lease| lease.accepts(&selection)).ok_or(EXPIRED)?;
            let entries = catalog(&sources, &servers, keys);
            entries.apply(&lease, selection, servers, keys).map(Answer::Save)
        }
        McpOperation::List => {
            let servers = servers
                .into_iter()
                .map(|server| McpServerStatus {
                    key: key_status(&server, keys),
                    server,
                })
                .collect();
            Ok(Answer::Reply(
                Reply::McpServers(McpSnapshot { servers, harnesses }).into(),
            ))
        }
        McpOperation::Check(server) => {
            if !servers.contains(&server) {
                return Err(STALE);
            }
            let tools = cache.check(&server, keys)?;
            Ok(Answer::Reply(Reply::McpServerChecked { tools }.into()))
        }
        McpOperation::Change(edit) => Change::prepare(servers, *edit, keys).map(Answer::Save),
    }
}

impl InstanceCoordinator {
    pub(super) fn manage_mcp(&mut self, peer: u64, operation: McpOperation) -> RequestOutcome {
        if self.mcp.is_some() {
            return error_outcome(
                ErrorCode::Working,
                "Another server check or edit is in progress. Try again shortly.",
            );
        }
        if !self.settings.backing_file_unchanged() || self.provider_keys.writing() {
            return error_outcome(ErrorCode::Refused, STALE);
        }
        let Some(wake) = self.probe_runner.as_ref().map(ProbeRunner::wake_sender) else {
            return error_outcome(ErrorCode::HarnessError, FAILED);
        };
        let servers = self.settings().mcp_servers.clone();
        let before = servers.clone();
        let (sources, lease) = match &operation {
            McpOperation::Preview => {
                self.mcp_preview = None;
                (self.settings().instances.clone(), None)
            }
            McpOperation::Import(_) => (self.settings().instances.clone(), self.mcp_preview.clone()),
            _ => (Vec::new(), None),
        };
        let harnesses = self
            .settings()
            .instances
            .iter()
            .map(|i| (i.id.clone(), i.name.clone()))
            .collect();
        let saved = match &operation {
            McpOperation::Change(edit) => match edit.as_ref() {
                McpChange::Save { setup, .. } if setup.enabled && !setup.start_with_session => Some(setup.name.clone()),
                _ => None,
            },
            _ => None,
        };
        if matches!(operation, McpOperation::Check(_)) {
            self.mcp_refresh.request();
        }
        let cache = self.mcp_cache();
        let keys = self.keyring();
        let Ok(result) = start_worker(wake.clone(), move || {
            perform(operation, servers, harnesses, sources, lease, keys.as_ref(), cache)
        }) else {
            return error_outcome(ErrorCode::HarnessError, FAILED);
        };
        self.mcp = Some(Pending {
            peer: Some(peer),
            before,
            saved,
            wake,
            result,
        });
        RequestOutcome::default()
    }

    fn commit_mcp(&mut self, before: &[SharedMcpServer], change: &mut Change) -> ReplyFrame {
        if before != self.settings().mcp_servers
            || !self.settings.backing_file_unchanged()
            || self.provider_keys.writing()
        {
            return error_reply(ErrorCode::Refused, STALE);
        }
        let mut settings = self.settings().clone();
        settings.mcp_servers = std::mem::take(&mut change.servers);
        match self.save_settings(settings) {
            Ok(()) => {
                self.mcp_preview = None;
                Reply::Ok.into()
            }
            Err(_) => error_reply(
                ErrorCode::StorageError,
                "Could not save the servers. Check permission to write Lever settings and try again.",
            ),
        }
    }

    pub(super) fn collect_mcp(&mut self) -> Effects {
        self.collect_mcp_cleanup();
        let mut effects = Effects::default();
        let Some(mut pending) = self.mcp.take() else {
            return effects;
        };
        let message = match pending.result.try_recv() {
            Err(TryRecvError::Empty) => {
                self.mcp = Some(pending);
                return effects;
            }
            Err(TryRecvError::Disconnected) => error_reply(ErrorCode::HarnessError, FAILED),
            Ok(Err(reason)) => error_reply(ErrorCode::Refused, reason),
            Ok(Ok(Answer::Reply(reply))) => reply,
            Ok(Ok(Answer::Preview(preview, lease))) => {
                if pending.peer.is_some() {
                    self.mcp_preview = Some(lease);
                }
                Reply::McpPreview(preview).into()
            }
            Ok(Ok(Answer::Save(mut change))) => {
                let message = self.commit_mcp(&pending.before, &mut change);
                let committed = !message.is_error();
                let mut saved = None;
                if committed {
                    saved = self
                        .settings()
                        .mcp_servers
                        .iter()
                        .find(|server| Some(&server.setup.name) == pending.saved.as_ref())
                        .cloned();
                    if saved.is_some() {
                        self.mcp_refresh.after_save();
                    } else {
                        self.mcp_refresh.request();
                    }
                }
                if change.needs_cleanup(committed) || saved.is_some() {
                    let cache = self.mcp_cache();
                    let current = self.settings().mcp_servers.clone();
                    let keys = self.keyring();
                    let failure = if committed {
                        "Saved. Check the keyring. Lever could not remove the old MCP server values."
                    } else {
                        "Not saved. Check the keyring. Lever could not remove the new MCP server values."
                    };
                    if let Ok(result) = start_worker(pending.wake.clone(), move || {
                        let reply = match change.cleanup(committed, keys.as_ref()) {
                            Ok(()) => message,
                            Err(_) => error_reply(ErrorCode::KeyringError, failure),
                        };
                        if let Some(server) = saved {
                            cache.retain(&current, &std::sync::atomic::AtomicBool::new(false));
                            let _ = cache.check(&server, keys.as_ref());
                        }
                        Ok(Answer::Reply(reply))
                    }) {
                        pending.result = result;
                        self.mcp = Some(pending);
                        return effects;
                    }
                    error_reply(ErrorCode::KeyringError, failure)
                } else {
                    message
                }
            }
        };
        if let Some(peer_id) = pending.peer {
            effects.replies.push(PeerReply {
                peer_id,
                subscribe: None,
                message,
            });
        }
        effects
    }
}
