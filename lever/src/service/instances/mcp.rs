// SPDX-License-Identifier: MIT

use super::super::wire::{Effects, PeerReply, ReplyFrame, RequestOutcome, error_outcome, error_reply};
use super::{InstanceCoordinator, start_worker};
use crate::keyring::Keyring;
use crate::probe::ProbeRunner;
use crate::shared_mcp::{Change, check, key_status};
use crate::sys::WakeSender;
use crowbar_protocol::lever::{ErrorCode, McpChange, McpServerStatus, McpSnapshot, Reply, SharedMcpServer};
use std::sync::mpsc::{Receiver, TryRecvError};

const FAILED: &str = "Lever could not check the MCP servers. Try again.";
const STALE: &str = "Settings changed. Refresh the MCP servers and try again.";

pub(in crate::service) enum McpOperation {
    List,
    Check(Box<SharedMcpServer>),
    Change(Box<McpChange>),
}

enum Answer {
    Reply(Box<Reply>),
    Save(Change),
}

type Result = std::result::Result<Answer, &'static str>;

pub(super) struct Pending {
    peer: Option<u64>,
    before: Vec<SharedMcpServer>,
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

fn perform(
    operation: McpOperation,
    servers: Vec<SharedMcpServer>,
    harnesses: Vec<(String, String)>,
    keys: &dyn Keyring,
) -> Result {
    match operation {
        McpOperation::List => {
            let servers = servers
                .into_iter()
                .map(|server| McpServerStatus {
                    key: key_status(&server, keys),
                    server,
                })
                .collect();
            Ok(Answer::Reply(Box::new(Reply::McpServers(McpSnapshot {
                servers,
                harnesses,
            }))))
        }
        McpOperation::Check(server) => {
            if !servers.contains(&server) {
                return Err(STALE);
            }
            let tools = check(&server, keys)?;
            Ok(Answer::Reply(Box::new(Reply::McpServerChecked { tools })))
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
        let harnesses = self
            .settings()
            .instances
            .iter()
            .map(|i| (i.id.clone(), i.name.clone()))
            .collect();
        let keys = self.keyring();
        let Ok(result) = start_worker(wake.clone(), move || {
            perform(operation, servers, harnesses, keys.as_ref())
        }) else {
            return error_outcome(ErrorCode::HarnessError, FAILED);
        };
        self.mcp = Some(Pending {
            peer: Some(peer),
            before,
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
            Ok(()) => Reply::Ok.into(),
            Err(_) => error_reply(
                ErrorCode::StorageError,
                "Could not save the servers. Check permission to write Lever settings and try again.",
            ),
        }
    }

    pub(super) fn collect_mcp(&mut self) -> Effects {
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
            Ok(Ok(Answer::Reply(reply))) => (*reply).into(),
            Ok(Ok(Answer::Save(mut change))) => {
                let message = self.commit_mcp(&pending.before, &mut change);
                let committed = !message.is_error();
                let keys = self.keyring();
                if let Ok(result) = start_worker(pending.wake.clone(), move || {
                    change.cleanup(committed, keys.as_ref())?;
                    Ok(Answer::Reply(Box::new(Reply::Ok)))
                }) {
                    if committed {
                        pending.result = result;
                        self.mcp = Some(pending);
                        return effects;
                    }
                    message
                } else {
                    error_reply(
                        ErrorCode::KeyringError,
                        "Refresh the server list. Lever could not remove unused keyring entries.",
                    )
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
