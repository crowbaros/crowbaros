//! Shows the person what applies to a thread or a project's next one, and
//! what Lever offers it.

use super::super::Service;
use super::super::wire::{RequestOutcome, error_outcome};
use crate::guidance::{Harness, Inspection, Started, no_channel};
use crate::mcp;
use crowbar_protocol::lever::{ErrorCode, GuidanceTarget, HarnessInstanceConfig, ThreadCapabilities};
use serde_json::Value;
use std::path::PathBuf;

const FOLLOWS_BRIEF: &str = "Reviews and other delegated work follow their brief.";

impl Service {
    pub(in crate::service) fn handle_guidance(&mut self, peer: u64, target: GuidanceTarget) -> RequestOutcome {
        let inspection = match &target {
            GuidanceTarget::Thread(thread) => self.inspect_thread(thread),
            GuidanceTarget::Project(project) => self.inspect_project(project),
        };
        match inspection {
            Ok(inspection) => self.pending_actions.inspect_guidance(peer, inspection),
            Err(outcome) => outcome,
        }
    }

    fn guided_harness(&self, instance: &HarnessInstanceConfig, project: Option<String>) -> Harness {
        let spec = crate::factory::describe(instance.kind);
        Harness {
            id: instance.id.clone(),
            name: instance.name.clone(),
            context: self.definition_context(&instance.id, project),
            withheld: (!spec.takes_instructions).then(|| no_channel(&instance.name)),
            reads: spec.guidance_files,
        }
    }

    fn inspect_project(&self, project: &str) -> Result<Inspection, RequestOutcome> {
        let (folder, _) = self
            .recorded()
            .project_start(project)
            .map_err(|_| error_outcome(ErrorCode::Refused, "This project is no longer available."))?;
        Ok(Inspection {
            harnesses: self
                .enabled_instances()
                .map(|instance| self.guided_harness(instance, Some(project.into())))
                .collect(),
            target: GuidanceTarget::Project(project.into()),
            cwd: PathBuf::from(&folder),
            top: PathBuf::from(folder),
            started: None,
            capabilities: None,
            skills: None,
        })
    }

    fn inspect_thread(&mut self, thread: &str) -> Result<Inspection, RequestOutcome> {
        let meta = match self.recorded().meta(thread) {
            Ok(Some(meta)) if !self.recorded().being_deleted(thread) => meta,
            _ => {
                return Err(error_outcome(
                    ErrorCode::NoThread,
                    "This thread is no longer available.",
                ));
            }
        };
        let project = self.recorded().guided_project(thread, &meta.cwd);
        let instance = meta
            .harness_instance
            .as_deref()
            .and_then(|id| self.instance_config(id))
            .cloned();
        let restricted = self.restricted_bridge(thread);
        let follows_brief = self.recorded().follows_brief(thread);
        let cwd = PathBuf::from(&meta.cwd);
        let top = project
            .as_deref()
            .and_then(|id| self.recorded().project_folder_over(id, &cwd))
            .unwrap_or_else(|| cwd.clone());
        let started = self
            .recorded()
            .started_instructions(thread)
            .map(|(given, digest)| Started { given, digest });
        let harness = instance.as_ref().map(|instance| {
            let mut harness = self.guided_harness(instance, project);
            if restricted {
                harness.reads = &[];
            }
            if follows_brief {
                harness.withheld = Some(FOLLOWS_BRIEF.into());
            }
            harness
        });
        let capabilities = self.thread_capabilities(thread, restricted);
        let skills = instance.filter(|_| !restricted).zip(self.skill_targets());
        Ok(Inspection {
            target: GuidanceTarget::Thread(thread.into()),
            harnesses: harness.into_iter().collect(),
            cwd,
            top,
            started,
            capabilities: Some(capabilities),
            skills: skills.map(|(instance, skills)| (skills, instance)),
        })
    }

    fn thread_capabilities(&mut self, thread: &str, restricted: bool) -> ThreadCapabilities {
        let named = |tools: &[Value]| {
            tools
                .iter()
                .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        };
        if restricted {
            let tools = if self.discussion_bridge(thread) {
                named(&mcp::discussion_tool_definitions())
            } else {
                Vec::new()
            };
            return ThreadCapabilities {
                tools,
                unavailable: vec!["A read-only session gets no skills and none of the other Crowbar tools.".into()],
                ..Default::default()
            };
        }
        let limit = if self.has_project_capabilities() {
            Err(())
        } else {
            Ok(None)
        };
        let mut unavailable = Vec::new();
        if limit.is_err() {
            unavailable.push("Image generation is checked against this project's limits when the Agent asks.".into());
        }
        let mut tools = named(mcp::tool_definitions().as_array().map_or(&[], Vec::as_slice));
        tools.extend(named(&self.thread_tools(thread, limit)));
        if self.actions.tools().is_empty() {
            unavailable.push("Lever could not read the system's actions.".into());
        }
        if !self.offers_main_tools(thread) {
            unavailable.push("Delegation and project tools need a running session that can use them.".into());
        }
        ThreadCapabilities {
            tools,
            unavailable,
            ..Default::default()
        }
    }
}
