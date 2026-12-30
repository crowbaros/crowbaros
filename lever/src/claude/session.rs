//! A thread's Claude Code process and what a [`ClaudeHarness`] keeps beside
//! it: what both its operations and its handlers of messages ask.

use super::format::redact_claude_text;
use super::protocol::{
    control_request_line, flag_settings_request, initialize_request, new_uuid_v4, set_model_request,
};
use super::switches::{command, settings, typed_switch};
use super::transport::{self, ClaudeTransport, prepare_spawn_env, thread_args, unsaved_args, write_private_mcp_config};
use super::{ClaudeHarness, PendingControl, PendingSessionSpawn};
use crate::harness::{
    EffortSelector, EffortTarget, HarnessEvent, HarnessSpawnError, InstructionPrefix, ModelCatalog, SwitchInfo,
    Switches,
};
use crate::mcp;
use crowbar_protocol::lever::{MAX_SESSION_INSTRUCTION_BYTES, ProjectCopy};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const VISIBLE_REPLY: &str = "Text before a tool call can be hidden. Put anything the person needs to read in full in your final answer or, if they need it to answer a question, in the question itself.";

#[derive(Default)]
struct PromptArgs<'a> {
    file: Option<&'a str>,
    text: Option<&'a str>,
    other: Vec<&'a String>,
}

fn prompt_args(args: &[String]) -> PromptArgs<'_> {
    let mut prompt = PromptArgs::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            prompt.other.push(arg);
            prompt.other.extend(args);
            break;
        }
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(flag, value)| (flag, Some(value)));
        let slot = match flag {
            "--append-system-prompt" => &mut prompt.text,
            "--append-system-prompt-file" => &mut prompt.file,
            _ => {
                prompt.other.push(arg);
                continue;
            }
        };
        if let Some(value) = value.or_else(|| args.next().map(String::as_str)) {
            *slot = Some(value);
        } else {
            prompt.other.push(arg);
        }
    }
    prompt
}

pub(super) fn appended_prompt(args: &[String], cwd: &str) -> Option<InstructionPrefix> {
    let prompt = prompt_args(args);
    if prompt.file.is_none() && prompt.text.is_none() {
        return None;
    }
    let file = prompt.file.map(|path| Path::new(cwd).join(path));
    let text = prompt.text.map(str::to_owned);
    Some(Box::new(move || {
        let mut parts = Vec::new();
        if let Some(file) = file {
            let contents = crowbar_fs::read_regular_bounded(&file, MAX_SESSION_INSTRUCTION_BYTES as u64)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .ok_or("Lever couldn’t read Claude Code’s prompt file. Check that --append-system-prompt-file names a UTF-8 text file of at most 128 KiB.")?;
            parts.push(contents);
        }
        parts.extend(text);
        Ok(parts.join("\n\n"))
    }))
}

fn add_reply_instruction(args: &mut Vec<String>, start: usize) {
    for index in (start..args.len()).rev() {
        if let Some(text) = args[index].strip_prefix("--append-system-prompt=") {
            args[index] = format!("--append-system-prompt={VISIBLE_REPLY}\n\n{text}");
            return;
        }
        if args[index] == "--append-system-prompt" {
            if let Some(text) = args.get_mut(index + 1) {
                *text = format!("{VISIBLE_REPLY}\n\n{text}");
            }
            return;
        }
    }
    args.insert(start, format!("--append-system-prompt={VISIBLE_REPLY}"));
}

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
        self.session_initialized = false;
        self.startup_output.set(None);
        self.caller.close();
        self.pending_controls.clear();
        self.permissions.clear();
        self.action_permissions = spawn
            .mcp_servers
            .iter()
            .find(|m| m.name == mcp::MCP_SERVER_NAME)
            .map_or_default(|m| m.action_permissions.clone());

        // Unsaved runs omit thread ID and start with probe-mode env.
        let unsaved = self.options.unsaved;
        let limited = self.options.limited.as_ref();
        if let Some(session) = limited {
            if afresh || session.cwd != spawn.cwd || !PathBuf::from(&spawn.cwd).is_absolute() {
                return Err(HarnessSpawnError::Harness(
                    "Claude Code needs the original read-only session and folder.".into(),
                ));
            }
            if !self.config.args.is_empty() || !spawn.mcp_servers.is_empty() || self.options.mcp_server.is_some() {
                return Err(HarnessSpawnError::Harness(
                    "Use a Claude Code instance without extra arguments or tools for a read-only session.".into(),
                ));
            }
        }
        let (env_set, env_remove) = prepare_spawn_env(
            &self.config.env,
            (!unsaved && limited.is_none()).then_some(spawn.thread_id.as_str()),
            self.options.wayland_display.as_deref(),
            unsaved || limited.is_some(),
        );
        let sandbox = limited
            .filter(|session| session.access == crowbar_protocol::lever::DelegateAccess::CommandsWithScratch)
            .map(|session| super::sandbox::Sandbox::prepare(session, &self.config, &self.home, env_set.clone()))
            .transpose()?;
        let settings = sandbox.as_ref().map_or_else(
            || serde_json::json!({"disableAllHooks":true}),
            |sandbox| sandbox.settings.clone(),
        );
        let holds = |copy: &&ProjectCopy| Path::new(&spawn.cwd).starts_with(&copy.working.path);
        let copy = self
            .copy
            .as_ref()
            .filter(holds)
            .filter(|_| !unsaved && limited.is_none());
        let folders = copy
            .into_iter()
            .flat_map(|copy| [&copy.source].into_iter().chain(&copy.from));
        let folders: Vec<_> = folders.map(|folder| Path::new(&folder.path)).collect();
        let servers_off = super::settings::servers_off(&self.config, &folders);
        let servers_off = servers_off.map_err(HarnessSpawnError::Harness)?;
        let cwd_path = PathBuf::from(&spawn.cwd);
        let cwd_arg = (limited.is_some() || cwd_path.is_dir()).then_some(cwd_path.as_path());
        let launch = |cgroup| {
            let mcp_cfg = limited
                .is_none()
                .then(|| write_private_mcp_config(&spawn.mcp_servers))
                .transpose()?;
            let mut args = thread_args(
                &session_id,
                resume,
                mcp_cfg.as_ref().map(transport::TempMcpConfigFile::path),
            );
            if let Some(session) = limited {
                super::review::restrict(&mut args, session, &settings);
            } else {
                args.extend([
                    "--allow-dangerously-skip-permissions".into(),
                    "--permission-mode=default".into(),
                ]);
                if unsaved {
                    args.extend(unsaved_args());
                } else if !self
                    .config
                    .args
                    .iter()
                    .any(|arg| arg == "--thinking-display" || arg.starts_with("--thinking-display="))
                {
                    args.push("--thinking-display=summarized".into());
                }
                if !unsaved && self.instructions.is_some() {
                    args.extend(prompt_args(&self.config.args).other.into_iter().cloned());
                } else {
                    let start = args.len();
                    args.extend(self.config.args.iter().cloned());
                    if !unsaved {
                        add_reply_instruction(&mut args, start);
                    }
                }
                super::settings::turn_off(&mut args, &servers_off).map_err(HarnessSpawnError::Harness)?;
            }
            let program = sandbox
                .as_ref()
                .map_or(self.config.program.as_str(), |sandbox| sandbox.wrap(&mut args));
            ClaudeTransport::spawn(
                &self.config.name,
                program,
                &args,
                transport::SpawnEnv {
                    clear: sandbox.is_some(),
                    set: sandbox.as_ref().map_or(&env_set, |sandbox| &sandbox.env),
                    remove: &env_remove,
                },
                cwd_arg,
                cgroup,
                mcp_cfg,
            )
        };
        let transport = match launch(self.options.cgroup_dir.as_deref()) {
            Err(HarnessSpawnError::Cgroup(_)) => launch(None),
            result => result,
        }
        .map_err(|err| {
            if sandbox.is_some() && !matches!(err, HarnessSpawnError::Resources(_)) {
                HarnessSpawnError::Harness(crate::harness::task_failure::SANDBOX.into())
            } else {
                err
            }
        })?;
        self.in_cgroup = transport.is_in_cgroup();
        let mut transport = transport;
        let req_id = transport.next_request_id();
        if let Some(session) = limited {
            transport.send_json(&super::protocol::limited_initialize_request(&req_id));
            self.limited = Some(super::review::Limited::new(
                session.clone(),
                session_id,
                req_id,
                settings,
            ));
            self.transport = Some(transport);
            return Ok(());
        }
        let mut request = initialize_request(&req_id);
        request["request"]["promptSuggestions"] = serde_json::Value::Bool(self.options.prompt_suggestions && !unsaved);
        if let Some(text) = &self.instructions {
            let text = if unsaved {
                text.clone()
            } else {
                format!("{VISIBLE_REPLY}\n\n{text}")
            };
            request["request"]["appendSystemPrompt"] = text.into();
        }
        if !unsaved || self.instructions.is_some() {
            request["request"]["systemPromptSnapshot"] = false.into();
        }
        let requested_hooks = !unsaved && spawn.mcp_servers.iter().any(|s| s.name == mcp::MCP_SERVER_NAME);
        if !unsaved {
            request["request"]["hooks"] = super::caller::hooks();
        }
        let account_request = crate::harness::AccountRequest::start();
        transport.send_json(&request);
        self.pending_controls.insert(
            req_id,
            PendingControl::InitializeThread {
                request: account_request,
                thread_id: spawn.thread_id.clone(),
                turn: spawn.turn,
                session_id,
                afresh,
                requested_hooks,
            },
        );
        self.transport = Some(transport);
        Ok(())
    }

    pub(super) fn can_retry_missing_resume(&self) -> bool {
        self.options.limited.is_none()
            && self.resuming_existing
            && !self.retried_fresh
            && !self.session_initialized
            && self.pending_session.is_some()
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
                failure: err.into(),
                no_models: false,
            });
        }
        true
    }

    pub(super) fn sync_session_effort(&mut self, session_id: &str, model: &str) {
        if let Some(opts) = self
            .cached_catalog
            .as_ref()
            .and_then(|c| c.efforts.get(model))
            .filter(|opts| !opts.is_empty())
            .cloned()
        {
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
        self.pending_events.push_back(HarnessEvent::ModelsProbed {
            cwd: self.probe_cwd.clone(),
            result: Ok(catalog),
        });
        if let Some(commands) = self.cached_commands.clone() {
            self.pending_events.push_back(HarnessEvent::Commands {
                thread_id: None,
                commands,
            });
        }
    }

    pub(super) fn enqueue_probe_efforts_result(&mut self, target: EffortTarget) {
        let levels = self
            .cached_catalog
            .as_ref()
            .and_then(|c| c.efforts.get(&target.model))
            .cloned()
            .unwrap_or_default();
        self.pending_events.push_back(HarnessEvent::EffortsProbed {
            target,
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
                if self.task_to_thread.get(task).is_some_and(|owner| owner.thread == tid) {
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

    fn control(&mut self, request: impl FnOnce(&str) -> Value, then: PendingControl) {
        if let Some(transport) = self.transport.as_mut() {
            let id = transport.next_request_id();
            transport.send_json(&request(&id));
            self.pending_controls.insert(id, then);
        }
    }

    pub(super) fn read_settings(&mut self, then: PendingControl) {
        self.control(|id| control_request_line(id, json!({"subtype":"get_settings"})), then);
    }

    pub(super) fn probe_switches(&mut self) {
        let models = self.cached_catalog.iter().flat_map(|catalog| &catalog.models);
        self.switches.plan_probe(models.map(|model| model.id.clone()));
        self.probe_next_model();
    }

    fn probe_next_model(&mut self) {
        if let Some(model) = self.switches.next_to_probe() {
            self.control(
                |id| set_model_request(id, &model),
                PendingControl::ProbeModel(model.clone()),
            );
        }
    }

    pub(super) fn probing_switches(&self) -> bool {
        self.pending_controls.values().any(|control| {
            matches!(
                control,
                PendingControl::ProbeModel(_) | PendingControl::ProbeSwitches(_)
            )
        })
    }

    pub(super) fn model_probed(&mut self, model: String, ok: bool) {
        if ok {
            self.read_settings(PendingControl::ProbeSwitches(model));
        } else {
            self.switches_probed(&model, Some(&Value::Null));
        }
    }

    pub(super) fn switches_probed(&mut self, model: &str, body: Option<&Value>) {
        if let Some(body) = body {
            self.learn_switches(model, body);
        }
        self.probe_next_model();
    }

    pub(super) fn name_model(&mut self, model: &str, full_id: Option<&str>) {
        let (Some(catalog), Some(full_id)) = (&mut self.cached_catalog, full_id) else {
            return;
        };
        if !catalog.models.iter().any(|listed| listed.id == model) {
            self.switches.rename(catalog, full_id, model);
        }
    }

    pub(super) fn keep_known_name(&mut self, catalog: &mut ModelCatalog, session: &Value) {
        let mut listed = catalog.models.iter();
        let Some(own) = listed.find(|listed| session["applied"]["model"] == listed.id) else {
            return;
        };
        let known = self
            .known_models
            .iter()
            .find(|known| known.name == own.name && !catalog.models.iter().any(|listed| listed.id == known.id));
        if let Some(known) = known {
            let full_id = own.id.clone();
            self.switches.rename(catalog, &full_id, &known.id);
        }
    }

    pub(super) fn learn_switches(&mut self, model: &str, body: &Value) -> Vec<SwitchInfo> {
        let offers = self.switches.offers(model, body);
        if let Some(catalog) = &mut self.cached_catalog {
            catalog.switches.insert(model.to_owned(), offers.clone());
        }
        offers
    }

    pub(super) fn offered_in(&self, session_id: &str) -> Option<&[SwitchInfo]> {
        let model = self.session_models.get(session_id)?;
        let offers = self.cached_catalog.as_ref()?.switches.get(model)?;
        Some(offers)
    }

    pub(super) fn switches_in(&self, session_id: &str) -> Option<Switches> {
        Some(self.switches.now(self.offered_in(session_id)?))
    }

    pub(super) fn settled_in(&self, session_id: &str) -> bool {
        self.offered_in(session_id)
            .is_some_and(|offers| self.switches.settled(offers))
    }

    pub(super) fn send_switches(&mut self, thread_id: &str, asked: Switches, typed: bool) {
        if !asked.is_empty() {
            let number = self.switches.ask(asked.clone());
            let change = settings(&asked);
            self.control(
                |id| flag_settings_request(id, change),
                PendingControl::SwitchesSent {
                    thread_id: thread_id.to_owned(),
                    asked,
                    number,
                    typed,
                },
            );
        }
    }

    pub(super) fn forget_typed_switches(&mut self) {
        for control in self.pending_controls.values_mut() {
            if let PendingControl::SwitchesSent { typed, .. } | PendingControl::ReadSwitches { typed, .. } = control {
                *typed = false;
            }
        }
    }

    pub(super) fn apply_switches(&mut self, thread_id: &str, turn: u64, session_id: &str, wanted: &Switches) {
        if self.transport.is_none() {
            self.pending_events.push_back(HarnessEvent::SwitchesSetFailed {
                thread_id: thread_id.to_owned(),
                turn,
                message: "Claude Code process is not running.".to_owned(),
            });
            return;
        }
        let offers = self.offered_in(session_id).unwrap_or_default();
        let certain = self.switches.certain(offers);
        let now = self.switches.now(offers);
        let mut switches = now.clone();
        for (id, on) in &mut switches {
            *on = wanted.get(id).copied().unwrap_or(*on);
        }
        let thread_id = thread_id.to_owned();
        if switches == now && certain {
            let number = self.switches.number();
            self.read_settings(PendingControl::VerifySwitches {
                thread_id,
                turn,
                number,
            });
            return;
        }
        let change = settings(&switches);
        let number = self.switches.ask(switches);
        self.control(
            |id| flag_settings_request(id, change),
            PendingControl::SetSwitches {
                thread_id,
                turn,
                number,
            },
        );
    }

    pub(super) fn typed_switch(&mut self, thread_id: &str, session_id: &str, text: &str) -> Option<&'static str> {
        self.switches.said(text);
        let typed = typed_switch(text)?;
        let on = typed.state(*self.switches_in(session_id)?.get(typed.id)?)?;
        self.send_switches(thread_id, Switches::from([(typed.id.to_owned(), on)]), true);
        self.pending_events.push_back(HarnessEvent::SwitchesChanged {
            thread_id: thread_id.to_owned(),
            typed: true,
            note: None,
        });
        Some(command(typed.id, on))
    }
}
