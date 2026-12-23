//! What an [`AcpHarness`] keeps of its sessions, and the requests that open
//! and close one: what its handlers of responses and of updates both ask.

use super::format::{ModeSelector, extract_effort, extract_modes, model_option, to_acp_mcp_servers};
use super::{AcpHarness, PendingRpc};
use crate::harness::{FULL_ACCESS, STARTING_MODE};
use crate::mcp::McpServerSpec;
use agent_client_protocol_schema::v1::{
    AGENT_METHOD_NAMES, CloseSessionRequest, NewSessionRequest, SessionConfigOption, SessionId,
};
use std::path::PathBuf;

impl AcpHarness {
    pub(super) fn current_session_gen(&self, thread_id: &str) -> u64 {
        self.session_gen.get(thread_id).copied().unwrap_or(0)
    }

    pub(super) fn remember_probe_session(&mut self, session_id: String) {
        if self.probe_sessions.iter().any(|s| s == &session_id) {
            return;
        }
        const MAX_PROBE_SESSIONS: usize = 16;
        if self.probe_sessions.len() >= MAX_PROBE_SESSIONS {
            self.probe_sessions.pop_front();
        }
        self.new_probe_sessions.push(session_id.clone());
        self.probe_sessions.push_back(session_id);
    }

    pub(super) fn close_probe(&mut self, session_id: SessionId) {
        if session_id.0.is_empty() {
            return;
        }
        self.remember_probe_session(session_id.0.as_ref().to_string());
        if self.caps.close_session {
            let close = CloseSessionRequest::new(session_id);
            let id = self.transport.send_request(AGENT_METHOD_NAMES.session_close, &close);
            self.pending.insert(id, PendingRpc::CloseProbe);
            let _ = self.transport.process.on_writable();
        }
    }

    pub(super) fn take_effort(&mut self, session_id: &str, options: &[SessionConfigOption]) {
        match extract_effort(options) {
            Some((selector, config_id)) => {
                self.session_efforts.insert(session_id.to_string(), selector);
                self.session_effort_config_ids.insert(session_id.to_string(), config_id);
            }
            None if model_option(options).is_some() => {
                self.session_efforts.remove(session_id);
                self.session_effort_config_ids.remove(session_id);
            }
            None => {}
        }
    }

    pub(super) fn invalidate_mode(&mut self, session_id: &str) {
        if self.dialect.requires_mode_confirmation() {
            self.session_modes.confirmed.remove(session_id);
        }
    }

    pub(super) fn reported_mode(&mut self, session_id: &str, value: &str) -> Option<&'static str> {
        if self.dialect.harness_mode(FULL_ACCESS) != Some(value) {
            self.session_modes.full_access.remove(session_id);
        } else if self.session_modes.full_access.contains(session_id) {
            return Some(FULL_ACCESS);
        }
        self.dialect.lever_mode(value)
    }

    pub(super) fn mode_to_save(&self, reported: Option<&str>, had_full_access: bool) -> Option<String> {
        match reported {
            Some(FULL_ACCESS) if self.dialect.answers_in_full_access() => None,
            None if had_full_access && self.dialect.answers_in_full_access() => Some(STARTING_MODE.to_string()),
            reported => reported.map(str::to_string),
        }
    }

    pub(super) fn take_modes(
        &mut self,
        session_id: &str,
        options: Option<&[SessionConfigOption]>,
    ) -> Option<ModeSelector> {
        self.invalidate_mode(session_id);
        let mut selector = options.and_then(|opts| extract_modes(opts, self.dialect.as_ref()))?;
        selector.current = self
            .reported_mode(session_id, &selector.current_value)
            .map(str::to_string);
        self.mode_config_id = Some(selector.config_id.clone());
        match &selector.current {
            Some(mode) => {
                self.session_modes
                    .confirmed
                    .insert(session_id.to_string(), mode.clone());
            }
            None => {
                self.session_modes.confirmed.remove(session_id);
            }
        }
        Some(selector)
    }

    pub(super) fn thread_loading(&self, thread_id: &str) -> bool {
        let cur = self.current_session_gen(thread_id);
        self.pending.values().any(|pending| {
            matches!(
                pending,
                PendingRpc::LoadSession(ctx) if ctx.thread_id == thread_id && ctx.epoch == cur
            )
        })
    }

    pub(super) fn request_new_session(
        &mut self,
        thread_id: &str,
        turn: u64,
        cwd: &str,
        afresh: bool,
        mcp_servers: &[McpServerSpec],
        epoch: u64,
    ) {
        self.dialect.folder_opened(cwd);
        let req = NewSessionRequest::new(PathBuf::from(cwd))
            .mcp_servers(to_acp_mcp_servers(mcp_servers, self.dialect.as_ref()));
        let id = self.transport.send_request(AGENT_METHOD_NAMES.session_new, &req);
        self.pending.insert(
            id,
            PendingRpc::NewSession {
                thread_id: thread_id.to_string(),
                turn,
                afresh,
                epoch,
            },
        );
        let _ = self.transport.process.on_writable();
    }

    pub(crate) fn bind_session(&mut self, thread_id: &str, session_id: &str) -> bool {
        if self.loading_sessions.contains(session_id)
            || self.history_loads.contains_key(session_id)
            || self
                .session_to_thread
                .get(session_id)
                .is_some_and(|owner| owner != thread_id)
            || self.child_to_thread.contains_key(session_id)
        {
            return false;
        }
        if let Some(old) = self
            .thread_to_session
            .insert(thread_id.to_string(), session_id.to_string())
            && old != session_id
        {
            self.session_to_thread.remove(&old);
            self.session_models.remove(&old);
            self.session_modes.forget(&old);
            self.session_efforts.remove(&old);
            self.session_effort_config_ids.remove(&old);
        }
        self.retired_root_to_thread.remove(session_id);
        self.session_to_thread
            .insert(session_id.to_string(), thread_id.to_string());
        true
    }
}
