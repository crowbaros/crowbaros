use super::super::project_actions::{progress, supported};
use super::request::{copy_detail, detail_text, project_error};
use super::{CHANGED, LaunchChoice, PendingLaunch, RequestOutcome, Service, Stage, refused, respond};
use crate::actions::project::Printed;
use crate::project::actions::CopySetup;
use crowbar_protocol::lever::{LaunchWorkspace, ProjectScript, ProjectScriptRun, ProjectScriptStatus};
use std::collections::VecDeque;

pub(super) struct Setup {
    pub(super) thread: String,
    pub(super) trusted: bool,
    revision: String,
    remaining: VecDeque<ProjectScript>,
    saved: CopySetup,
}

impl Setup {
    pub(super) fn next(&self) -> Option<ProjectScript> {
        self.remaining.front().cloned()
    }

    pub(super) fn detail(&self) -> String {
        let mut lines = vec![
            format!("New thread    {}", self.thread),
            "Run these shell commands in the separate copy before the first message. They can change files outside the copy.".into(),
            "Each command has up to 170 seconds. The Agent’s bridge allows 210 seconds for the whole launch, including review.".into(),
        ];
        for script in &self.remaining {
            lines.push(format!("Setup    {} ({})", script.name, script.id));
            lines.push(format!("Command    {}", script.command));
        }
        lines.join("\n")
    }

    pub(super) fn stop(&self, service: &Service) {
        if let CopySetup::Attempt { run, .. } = &self.saved {
            service.pending_actions.cancel_script(run);
        }
    }
}

impl PendingLaunch {
    pub(super) fn check_setup(&mut self, service: &mut Service, choice: &LaunchChoice) -> Result<(), RequestOutcome> {
        let Some(copy) = self.workspace.copy() else {
            return Ok(());
        };
        let saved = service.recorded().copy_setup(copy).map_err(project_error)?;
        let project = service
            .recorded()
            .action_project(&copy.project)
            .map_err(project_error)?;
        let revision = project.revision().map_err(project_error)?;
        if let Some(setup) = &self.setup {
            if saved.as_ref() != Some(&setup.saved) || revision != setup.revision {
                return Err(refused(CHANGED));
            }
            return Ok(());
        }
        let existing = matches!(self.args.workspace, Some(LaunchWorkspace::ExistingCopy { .. }));
        match &saved {
            Some(CopySetup::Used) => return Ok(()),
            Some(CopySetup::Attempt {
                thread, action, result, ..
            }) => {
                let active = service.pending_actions.has_initial_script(thread) || service.setup_pending(thread);
                if !active
                    && existing
                    && self.source.is_none()
                    && self.args.message.is_none()
                    && self.args.request_id.is_some()
                    && service
                        .recorded()
                        .saved_workspace(None, &self.args)
                        .map_err(project_error)?
                        .is_none()
                {
                    if !service.cgroups.project_action_idle(thread) {
                        return Err(refused(
                            "Lever could not confirm that the setup control group is empty. Check for running commands before trying again.",
                        ));
                    }
                    return Ok(());
                }
                let reason = result.as_deref().unwrap_or("Setup is running or was interrupted.");
                return Err(refused(&format!(
                    "{action} in {}. {reason} The copy is kept. This request cannot repeat setup or send a message. After inspecting the copy, the person can open it idle with existing_copy and a new request ID.",
                    copy.working.path
                )));
            }
            _ => {}
        }
        let mut remaining = VecDeque::new();
        let mut trusted = true;
        let mut any_trusted = false;
        for script in &project.scripts {
            if script.run_on_copy_create && copy.source == *project.root(script).map_err(project_error)? {
                let granted = project.trusted_setup(script, copy);
                trusted &= granted;
                any_trusted |= granted;
                remaining.push_back(script.clone());
            }
        }
        if remaining.is_empty() || (existing && saved.is_none() && !any_trusted) {
            return Ok(());
        }
        if matches!(self.stage, Stage::Approved) {
            return Err(refused(CHANGED));
        }
        if !supported(&choice.mode) || self.source.as_ref().is_some_and(|s| !supported(&s.mode)) {
            return Err(refused(
                "Setup cannot keep the selected access restrictions. The copy is kept. Check the launch and project settings.",
            ));
        }
        let thread = match saved {
            Some(CopySetup::Review(thread)) => thread,
            _ => {
                let thread = format!("t-{}", crate::sys::random_hex(12));
                service
                    .record()
                    .save_copy_setup(copy, None, &CopySetup::Review(thread.clone()), None)
                    .map_err(project_error)?;
                thread
            }
        };
        let setup = Setup {
            saved: CopySetup::Review(thread.clone()),
            thread,
            trusted,
            revision,
            remaining,
        };
        if !trusted && self.source.is_none() {
            return Err(refused(&detail_text(format!(
                "The copy is kept. Review and trust the exact commands and copy with update-project before retrying. Without a request ID, choose this existing_copy.\nProject    {} ({})\n{}\n{}",
                project.name,
                project.id,
                copy_detail(copy),
                setup.detail()
            ))?));
        }
        self.setup = Some(setup);
        Ok(())
    }
}

impl Service {
    pub(in crate::service) fn launch_setups(&self) -> Vec<crowbar_protocol::lever::ActivitySetup> {
        let mut setups: Vec<_> = self
            .mcp
            .launches
            .values()
            .filter_map(|launch| {
                let CopySetup::Attempt { thread, run, .. } = &launch.setup.as_ref()?.saved else {
                    return None;
                };
                matches!(launch.stage, Stage::SettingUp).then_some(crowbar_protocol::lever::ActivitySetup {
                    thread: thread.clone(),
                    caller: launch.source.as_ref().map(|source| source.thread.clone()),
                    project: launch.workspace.copy()?.project.clone(),
                    run: run.clone(),
                    processes: Vec::new(),
                })
            })
            .collect();
        setups.sort_by(|a, b| a.run.cmp(&b.run));
        setups
    }

    pub(in crate::service) fn setup_pending(&self, thread: &str) -> bool {
        self.mcp
            .launches
            .values()
            .any(|launch| launch.setup.as_ref().is_some_and(|setup| setup.thread == thread))
    }

    pub(super) fn start_launch_setup(
        &mut self,
        peer: u64,
        mut launch: PendingLaunch,
        step: ProjectScript,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let setup = launch.setup.as_mut().ok_or_else(|| refused(CHANGED))?;
        let copy = launch.workspace.copy().ok_or_else(|| refused(CHANGED))?;
        let script = self.project_command(
            copy.project.clone(),
            step,
            copy.source.clone(),
            Some(Box::new(copy.clone())),
            Some(setup.thread.clone()),
            true,
        )?;
        let event = progress(&script.run);
        let next = CopySetup::Attempt {
            thread: setup.thread.clone(),
            run: script.run.run_id.clone(),
            action: script.run.name.clone(),
            result: None,
        };
        let caller = launch.source.as_ref().map(|s| s.thread.as_str());
        if let Err(error) = self
            .record()
            .save_copy_setup(copy, Some(&setup.saved), &next, Some((caller, &launch.args)))
        {
            drop(script);
            self.release_drained_copies();
            return Err(project_error(error));
        }
        if let Err(reason) = self.pending_actions.start_script(peer, script, None) {
            self.release_drained_copies();
            self.record()
                .save_copy_setup(copy, Some(&next), &setup.saved, None)
                .map_err(project_error)?;
            return Err(refused(reason));
        }
        setup.saved = next;
        setup.remaining.pop_front();
        launch.stage = Stage::SettingUp;
        self.mcp.launches.insert(peer, launch);
        Ok(RequestOutcome {
            broadcasts: vec![event],
            ..Default::default()
        })
    }

    pub(in crate::service) fn launch_setup_update(
        &mut self,
        peer: u64,
        run: ProjectScriptRun,
        printed: &Printed,
    ) -> RequestOutcome {
        let Some(launch) = self.mcp.launches.get(&peer) else {
            return RequestOutcome::default();
        };
        if !matches!(launch.stage, Stage::SettingUp)
            || !matches!(launch.setup.as_ref().map(|s| &s.saved), Some(CopySetup::Attempt { run: id, .. }) if *id == run.run_id)
        {
            return RequestOutcome::default();
        }
        let stale = launch.approval(self).is_err() || launch.revision != self.project_revision();
        if !stale && !run.status.finished() {
            return RequestOutcome::default();
        }
        let Some(mut launch) = self.mcp.launches.remove(&peer) else {
            return RequestOutcome::default();
        };
        let bridge = launch.source.is_some();
        let outcome = (|| {
            let setup = launch.setup.as_mut().ok_or_else(|| refused(CHANGED))?;
            let copy = launch.workspace.copy().ok_or_else(|| refused(CHANGED))?;
            if stale {
                setup.stop(self);
                return Err(refused(
                    "The calling session or access changed. Setup was stopped and the copy is kept.",
                ));
            }
            let mut finished = setup.saved.clone();
            if let CopySetup::Attempt { result, .. } = &mut finished {
                *result = Some(
                    run.diagnostic
                        .clone()
                        .unwrap_or_else(|| "The command finished before launch completed.".into()),
                );
            }
            self.record()
                .save_copy_setup(copy, Some(&setup.saved), &finished, None)
                .map_err(project_error)?;
            if run.status != ProjectScriptStatus::Succeeded {
                let run = if bridge { printed.for_agent(run) } else { run };
                return Err(refused(&format!(
                    "Setup failed. The copy is kept and no message was sent.\nAction    {}\nRun in    {}\n{}\nStandard output\n{}\nStandard error\n{}",
                    run.name,
                    run.cwd,
                    run.diagnostic.as_deref().unwrap_or("Check the command and copy."),
                    run.stdout,
                    run.stderr
                )));
            }
            setup.saved = finished;
            launch.stage = Stage::Approved;
            Ok(self.check_launch(peer, launch))
        })();
        respond(outcome.unwrap_or_else(|error| error), bridge)
    }
}
