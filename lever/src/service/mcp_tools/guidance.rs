use super::super::Service;
use super::super::wire::{RequestOutcome, guidance_refused};
use crate::guidance::{Harness, Inspection, no_channel};
use crate::harness::{GuidanceFiles, InstructionChannel};
use crate::mcp;
use crowbar_protocol::lever::{ErrorCode, GuidanceTarget, HarnessInstanceConfig, ThreadCapabilities};
use serde_json::Value;
use std::path::PathBuf;

const FOLLOWS_BRIEF: &str = "Reviews and other delegated work follow their brief.";
const READ_ONLY_SIDE: &str =
    "A read-only Side keeps what it started with. Choose a mode for it to give it your instructions.";
const READ_ONLY: &str = "A read-only session gets no skills and none of the other Crowbar tools.";
const DESKTOP: &str = "A desktop task gets no skills and only the tools for its own windows.";

impl Service {
    pub(in crate::service) fn handle_guidance(&mut self, peer: u64, target: GuidanceTarget) -> RequestOutcome {
        let inspection = match &target {
            GuidanceTarget::Thread(thread) => self.inspect_thread(thread),
            GuidanceTarget::Project(project) => self.inspect_project(project),
        };
        match inspection {
            Ok(inspection) => self.pending_actions.inspect_guidance(peer, inspection),
            Err((code, message)) => guidance_refused(target, code, message),
        }
    }

    fn guided_harness(&self, instance: &HarnessInstanceConfig, project: Option<String>) -> Harness {
        let spec = crate::factory::describe(instance.kind);
        Harness {
            id: instance.id.clone(),
            name: instance.name.clone(),
            context: self.definition_context(&instance.id, project),
            withheld: (spec.instructions == InstructionChannel::Missing).then(|| no_channel(&instance.name)),
            reads: spec.guidance_files,
        }
    }

    fn inspect_project(&self, project: &str) -> Result<Inspection, (ErrorCode, &'static str)> {
        let (folder, _) = self
            .recorded()
            .project_start(project)
            .map_err(|_| (ErrorCode::Refused, "This project is no longer available."))?;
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

    fn inspect_thread(&mut self, thread: &str) -> Result<Inspection, (ErrorCode, &'static str)> {
        let meta = match self.recorded().meta(thread) {
            Ok(Some(meta)) if !self.recorded().being_deleted(thread) => meta,
            _ => return Err((ErrorCode::NoThread, "This thread is no longer available.")),
        };
        let project = self.recorded().guided_project(thread, &meta.cwd);
        let instance = meta
            .harness_instance
            .as_deref()
            .and_then(|id| self.instance_config(id))
            .cloned();
        let restricted = self.restricted_bridge(thread);
        let follows_brief = self.recorded().follows_brief(thread);
        let side = !matches!(self.recorded().side_link(thread), Ok(None));
        let cwd = PathBuf::from(&meta.cwd);
        let top = project
            .as_deref()
            .and_then(|id| self.recorded().project_folder_over(id, &cwd))
            .unwrap_or_else(|| cwd.clone());
        let started = self.recorded().started_instructions(thread);
        let harness = instance.as_ref().map(|instance| {
            let mut harness = self.guided_harness(instance, project);
            if restricted {
                harness.reads = GuidanceFiles::NONE;
            }
            if follows_brief {
                harness.withheld = Some(if side { READ_ONLY_SIDE } else { FOLLOWS_BRIEF }.into());
            }
            harness
        });
        let missing = match &instance {
            None => Some("This thread’s harness is no longer set up.".to_owned()),
            Some(instance) if !instance.enabled => Some(format!("{} is turned off.", instance.name)),
            Some(_) => None,
        };
        let skills = instance
            .filter(|_| !restricted && missing.is_none())
            .zip(self.skill_targets());
        let capabilities = match missing {
            Some(reason) => ThreadCapabilities {
                unavailable: vec![reason],
                ..Default::default()
            },
            None => self.thread_capabilities(thread),
        };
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

    fn thread_capabilities(&mut self, thread: &str) -> ThreadCapabilities {
        let named = |tools: &[Value]| {
            tools
                .iter()
                .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        };
        if let Some(tools) = self.assignment_tools(thread) {
            let desktop = matches!(self.recorded().read_only_thread(thread), Ok(Some((link, _))) if link.desktop);
            return ThreadCapabilities {
                tools: named(&tools),
                unavailable: vec![if desktop { DESKTOP } else { READ_ONLY }.into()],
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
        if self.began_as_work(thread) {
            tools.retain(|tool| !mcp::delegates(tool) && !mcp::reaches_past_the_child(tool));
        }
        if self.actions.tools().is_empty() {
            unavailable.push("Lever could not read the system's actions.".into());
        }
        if !self.offers_main_tools(thread) {
            unavailable.push("Delegation and project tools need a running session that can use them.".into());
        } else if !self.may_delegate(thread) {
            unavailable.push(self.cannot_delegate(thread).into());
        }
        ThreadCapabilities {
            tools,
            unavailable,
            ..Default::default()
        }
    }
}
