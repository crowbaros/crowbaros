//! A thread's Claude Code process and what a [`ClaudeHarness`] keeps beside
//! it: what both its operations and its handlers of messages ask.

use super::format::redact_claude_text;
use super::protocol::{initialize_request, new_uuid_v4};
use super::transport::{self, ClaudeTransport, prepare_spawn_env, thread_args, unsaved_args, write_private_mcp_config};
use super::{ClaudeHarness, PendingControl, PendingSessionSpawn};
use crate::harness::{EffortSelector, HarnessEvent, HarnessSpawnError};
use crate::mcp;
use std::path::PathBuf;

impl ClaudeHarness {
    pub(super) fn depart(&mut self, transport: ClaudeTransport) {
        self.departing.extend(transport.stop());
    }

    pub(super) fn spawn_thread_process(
        &mut self,
        spawn: &PendingSessionSpawn,
        session_id: String,
        resume: bool,
        afresh: bool,
    ) -> Result<(), HarnessSpawnError> {
        if resume {
            for departing in std::mem::take(&mut self.departing) {
                departing.finish();
            }
        }
        self.session_initialized = false;
        self.pending_controls.clear();
        self.permissions.clear();
        self.action_permissions = spawn
            .mcp_servers
            .iter()
            .find(|m| m.name == mcp::MCP_SERVER_NAME)
            .map_or_default(|m| m.action_permissions.clone());

        // Unsaved runs omit thread ID and start with probe-mode env.
        let unsaved = self.options.unsaved;
        let (env_set, env_remove) = prepare_spawn_env(
            &self.config.env,
            (!unsaved).then_some(spawn.thread_id.as_str()),
            self.options.wayland_display.as_deref(),
            unsaved,
        );
        let cwd_path = PathBuf::from(&spawn.cwd);
        let cwd_arg = cwd_path.is_dir().then_some(cwd_path.as_path());

        let mcp_cfg = write_private_mcp_config(&spawn.mcp_servers)?;
        let mut args = thread_args(&session_id, resume, mcp_cfg.path());
        if unsaved {
            args.extend(unsaved_args());
        }
        args.extend(self.config.args.iter().cloned());

        let env = transport::SpawnEnv {
            set: &env_set,
            remove: &env_remove,
        };
        let transport = match ClaudeTransport::spawn(
            &self.config.name,
            &self.config.program,
            &args,
            env,
            cwd_arg,
            self.options.cgroup_dir.as_deref(),
            Some(mcp_cfg),
        ) {
            Ok(t) => t,
            Err(HarnessSpawnError::Cgroup(_)) => {
                // Retry once without cgroup; Service records fallback PID via sync_fallback_pid.
                let retry_cfg = write_private_mcp_config(&spawn.mcp_servers)?;
                let mut retry_args = thread_args(&session_id, resume, retry_cfg.path());
                if unsaved {
                    retry_args.extend(unsaved_args());
                }
                retry_args.extend(self.config.args.iter().cloned());
                ClaudeTransport::spawn(
                    &self.config.name,
                    &self.config.program,
                    &retry_args,
                    transport::SpawnEnv {
                        set: &env_set,
                        remove: &env_remove,
                    },
                    cwd_arg,
                    None,
                    Some(retry_cfg),
                )?
            }
            Err(err) => return Err(err),
        };
        self.in_cgroup = transport.is_in_cgroup();
        let mut transport = transport;
        let req_id = transport.next_request_id();
        transport.send_json(&initialize_request(&req_id));
        self.pending_controls.insert(
            req_id,
            PendingControl::InitializeThread {
                thread_id: spawn.thread_id.clone(),
                turn: spawn.turn,
                session_id,
                afresh,
            },
        );
        self.transport = Some(transport);
        Ok(())
    }

    pub(super) fn can_retry_missing_resume(&self) -> bool {
        self.resuming_existing && !self.retried_fresh && !self.session_initialized && self.pending_session.is_some()
    }

    pub(super) fn perform_missing_resume_retry(&mut self, events: &mut Vec<HarnessEvent>) -> bool {
        if !self.can_retry_missing_resume() {
            return false;
        }
        let Some(spawn) = self.pending_session.clone() else {
            return false;
        };
        self.retried_fresh = true;
        if let Some(old) = self.transport.take() {
            self.depart(old);
        }
        let fresh_sid = new_uuid_v4();
        if let Err(err) = self.spawn_thread_process(&spawn, fresh_sid, false, true) {
            self.pending_session = None;
            self.resuming_existing = false;
            events.push(HarnessEvent::SessionFailed {
                thread_id: spawn.thread_id,
                turn: spawn.turn,
                message: err.to_string(),
                no_models: false,
            });
        }
        true
    }

    pub(super) fn sync_session_effort(&mut self, session_id: &str, model: &str) {
        if let Some(opts) = self.model_efforts.get(model).cloned() {
            let cur = self
                .session_current_effort
                .get(session_id)
                .filter(|c| opts.iter().any(|o| o.id == **c))
                .cloned()
                .unwrap_or_default();
            self.session_efforts.insert(
                session_id.to_string(),
                EffortSelector {
                    options: opts,
                    current: cur,
                },
            );
        } else {
            self.session_efforts.remove(session_id);
        }
    }

    pub(super) fn enqueue_probe_models_result(&mut self) {
        let Some(catalog) = self.cached_catalog.clone() else {
            return;
        };
        self.pending_events.push_back(HarnessEvent::ModelsProbed(Ok(catalog)));
        if let Some(commands) = self.cached_commands.clone() {
            self.pending_events.push_back(HarnessEvent::Commands {
                thread_id: None,
                commands,
            });
        }
    }

    pub(super) fn enqueue_probe_efforts_result(&mut self, model: &str) {
        self.probing_efforts.remove(model);
        let levels = self.model_efforts.get(model).cloned().unwrap_or_default();
        self.pending_events.push_back(HarnessEvent::EffortsProbed {
            model: model.to_string(),
            result: Ok(levels),
        });
    }

    pub(super) fn known_ids(&self, thread_id: Option<&str>) -> Vec<&str> {
        let mut ids = Vec::new();
        if let Some(tid) = thread_id {
            ids.extend(self.thread_to_session.get(tid).map(String::as_str));
            if let Some(tools) = self.thread_tool_ids.get(tid) {
                ids.extend(tools.iter().map(String::as_str));
            }
            if let Some(subs) = self.thread_subagent_ids.get(tid) {
                ids.extend(subs.iter().map(String::as_str));
            }
            for (launcher, task) in &self.launcher_to_task {
                if self.task_to_thread.get(task).map(String::as_str) == Some(tid) {
                    ids.push(launcher.as_str());
                }
            }
        } else {
            ids.extend(self.session_to_thread.keys().map(String::as_str));
            ids.extend(self.task_to_thread.keys().map(String::as_str));
            ids.extend(self.launcher_to_task.keys().map(String::as_str));
        }
        ids
    }

    pub(super) fn redact_for_thread(&self, thread_id: Option<&str>, text: &str) -> String {
        redact_claude_text(text, self.known_ids(thread_id))
    }
}
