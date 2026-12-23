// SPDX-License-Identifier: MIT

use super::Model;
use crate::agent::types::{RunFailure, SavedAction};
use crate::events::Event;
use crowbar_protocol::lever::{ProjectScriptRun, ProjectScriptStatus};
use gpui::{App, Entity};
use std::sync::Arc;

const FINISHED_KEPT: usize = 8;

#[derive(Default)]
pub(crate) struct Scripts {
    pub(crate) saved: Vec<Arc<SavedAction>>,
    pub(crate) runs: Vec<ActionRun>,
    pub(crate) loading: bool,
    pub(crate) failed: bool,
    changed: bool,
    viewed: Option<u64>,
    keys: u64,
}

pub(crate) struct ActionRun {
    pub(crate) key: u64,
    pub(crate) run: Arc<ProjectScriptRun>,
    pub(crate) failure: Option<RunFailure>,
    pub(crate) stopping: bool,
    pub(crate) stop_error: Option<String>,
    pub(crate) seen: bool,
    ours: bool,
}

impl ActionRun {
    pub(crate) fn active(&self) -> bool {
        self.failure.is_none() && !self.run.status.finished()
    }

    pub(crate) fn can_stop(&self) -> bool {
        self.active() && !self.stopping && !self.run.run_id.is_empty()
    }

    pub(crate) fn state(&self) -> &'static str {
        match (&self.failure, self.run.status) {
            (Some(RunFailure::Refused(_)), _) => "Did not start",
            (Some(RunFailure::Lost(_)), _) => "Result unknown",
            (None, ProjectScriptStatus::Starting | ProjectScriptStatus::Running) if self.stopping => "Stopping",
            (None, ProjectScriptStatus::Starting) => "Starting",
            (None, ProjectScriptStatus::Running) => "Running",
            (None, ProjectScriptStatus::Succeeded) => "Succeeded",
            (None, ProjectScriptStatus::Failed) => "Failed",
            (None, ProjectScriptStatus::Stopped) => "Stopped",
            (None, ProjectScriptStatus::TimedOut) => "Timed out",
        }
    }

    pub(crate) fn diagnostic(&self) -> Option<&str> {
        match &self.failure {
            Some(RunFailure::Refused(message) | RunFailure::Lost(message)) => Some(message),
            None => self.run.diagnostic.as_deref().or(self.stop_error.as_deref()),
        }
    }

    fn same_place(&self, run: &ProjectScriptRun) -> bool {
        self.run.project == run.project
            && self.run.script_id == run.script_id
            && self.run.cwd == run.cwd
            && self.run.thread_id == run.thread_id
    }

    fn awaits(&self, run: &ProjectScriptRun) -> bool {
        self.ours && self.run.run_id.is_empty() && self.failure.is_none() && self.same_place(run)
    }
}

impl Scripts {
    pub(crate) fn refresh(&mut self, invalidate: bool) -> bool {
        if self.loading {
            self.changed |= invalidate;
            return false;
        }
        self.loading = true;
        true
    }

    pub(crate) fn receive(&mut self, actions: Option<Vec<Arc<SavedAction>>>) -> bool {
        self.loading = false;
        if std::mem::take(&mut self.changed) {
            return false;
        }
        self.failed = actions.is_none();
        self.saved = actions.unwrap_or_default();
        true
    }

    pub(crate) fn current(&self, action: &SavedAction) -> bool {
        !self.loading && self.saved.iter().any(|saved| **saved == *action)
    }

    pub(crate) fn run(&self, key: u64) -> Option<&ActionRun> {
        self.runs.iter().find(|entry| entry.key == key)
    }

    pub(crate) fn newer(&self, key: u64) -> Option<&ActionRun> {
        let entry = self.run(key)?;
        self.runs
            .iter()
            .rev()
            .find(|other| other.key > key && other.same_place(&entry.run))
    }

    pub(crate) fn active(&self, action: &SavedAction, copy: Option<&str>) -> Option<&ActionRun> {
        self.latest(action, copy).filter(|entry| entry.active())
    }

    pub(crate) fn status(&self, action: &SavedAction) -> Option<&str> {
        let entry = self.latest(action, None)?;
        Some(match &entry.failure {
            Some(RunFailure::Refused(message) | RunFailure::Lost(message)) => message,
            None => entry.state(),
        })
    }

    fn latest(&self, action: &SavedAction, copy: Option<&str>) -> Option<&ActionRun> {
        self.runs.iter().rev().find(|entry| {
            entry.run.project == action.project
                && entry.run.script_id == action.script_id
                && entry.run.command == action.command
                && entry.run.cwd == action.destination(copy)
                && entry.run.thread_id.is_none()
        })
    }

    pub(crate) fn notice(&self, all: bool, thread: Option<&str>, project: Option<&str>) -> Option<(&ActionRun, usize)> {
        let shown = |entry: &&ActionRun| {
            let run = &entry.run;
            let here = match &run.thread_id {
                Some(id) => thread == Some(id.as_str()),
                None => project == Some(run.project.as_str()),
            };
            (all || here) && (entry.active() || entry.ours && !entry.seen)
        };
        let latest = self
            .runs
            .iter()
            .rev()
            .filter(shown)
            .find(|entry| entry.active())
            .or_else(|| self.runs.iter().rev().find(shown))?;
        Some((latest, self.runs.iter().filter(shown).count() - 1))
    }

    pub(crate) fn begin(&mut self, action: &SavedAction, copy: Option<&str>) -> u64 {
        let run = ProjectScriptRun {
            run_id: String::new(),
            project: action.project.clone(),
            script_id: action.script_id.clone(),
            name: action.name.clone(),
            command: action.command.clone(),
            cwd: action.destination(copy).to_owned(),
            thread_id: None,
            setup: false,
            status: ProjectScriptStatus::Starting,
            elapsed_ms: 0,
            stdout: String::new(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
            exit_code: None,
            signal: None,
            diagnostic: None,
        };
        self.push(run, true)
    }

    fn push(&mut self, run: ProjectScriptRun, ours: bool) -> u64 {
        let viewed = self.viewed;
        let held = |entry: &ActionRun| entry.active() || viewed == Some(entry.key);
        self.runs.retain(|entry| held(entry) || !entry.same_place(&run));
        let mut spare = self.runs.iter().filter(|entry| !entry.active()).count();
        self.runs.retain(|entry| {
            let keep = held(entry) || spare < FINISHED_KEPT;
            spare -= usize::from(!keep);
            keep
        });
        self.keys += 1;
        self.runs.push(ActionRun {
            key: self.keys,
            run: Arc::new(run),
            failure: None,
            stopping: false,
            stop_error: None,
            seen: false,
            ours,
        });
        self.keys
    }

    pub(crate) fn observe(&mut self, run: ProjectScriptRun) -> bool {
        let known = self
            .runs
            .iter()
            .position(|entry| entry.run.run_id == run.run_id)
            .or_else(|| self.runs.iter().position(|entry| entry.awaits(&run)));
        let Some(index) = known else {
            self.push(run, false);
            return true;
        };
        let entry = &mut self.runs[index];
        let before = entry.state();
        if !entry.run.status.finished() {
            entry.run = Arc::new(run);
            entry.failure = None;
        }
        before != entry.state()
    }

    pub(crate) fn finish(&mut self, key: u64, result: Result<ProjectScriptRun, RunFailure>) {
        if let Ok(run) = &result {
            self.runs
                .retain(|entry| entry.key == key || entry.run.run_id != run.run_id);
        }
        let Some(entry) = self.runs.iter_mut().find(|entry| entry.key == key) else {
            return;
        };
        match result {
            Ok(run) => {
                entry.run = Arc::new(run);
                entry.failure = None;
            }
            Err(failure) if !entry.run.status.finished() => entry.failure = Some(failure),
            Err(_) => {}
        }
    }

    pub(crate) fn stop_failed(&mut self, key: u64, message: String) {
        if let Some(entry) = self.runs.iter_mut().find(|entry| entry.key == key) {
            entry.stopping = false;
            entry.stop_error = Some(message);
        }
    }

    pub(crate) fn disconnected(&mut self) {
        for entry in self.runs.iter_mut().filter(|entry| entry.active()) {
            entry.stopping = false;
            entry.failure = Some(RunFailure::Lost(
                "Lever disconnected. Check the project before running the action again.".into(),
            ));
        }
    }

    pub(crate) fn see(&mut self, key: u64) {
        self.viewed = Some(key);
        if let Some(entry) = self.runs.iter_mut().find(|entry| entry.key == key && !entry.active()) {
            entry.seen = true;
        }
    }
}

pub(crate) fn run_action(
    model: &Entity<Model>,
    action: &Arc<SavedAction>,
    copy: Option<&str>,
    cx: &mut App,
) -> Result<u64, &'static str> {
    let m = model.read(cx);
    if !m.agent.state().connected() || !m.scripts.current(action) || !action.offers(copy) {
        return Err("Project action unavailable. Choose it again.");
    }
    if m.scripts.active(action, copy).is_some() {
        return Err("This action is already running in this folder.");
    }
    let Some(client) = m.agent_tx.as_ref().map(|tx| tx.projects.clone()) else {
        return Err("Project action unavailable. Choose it again.");
    };
    let events = m.tx.clone();
    let key = model.update(cx, |m, _| m.scripts.begin(action, copy));
    let (saved, copy) = (action.clone(), copy.map(str::to_owned));
    let worker = std::thread::Builder::new()
        .name("project-action".into())
        .spawn(move || {
            let _ = events.send(Event::ProjectActionFinished(key, client.run(&saved, copy.as_deref())));
        });
    if worker.is_err() {
        let failure = RunFailure::Refused("Could not start the project action. Try again.".into());
        model.update(cx, |m, _| m.scripts.finish(key, Err(failure)));
    }
    Ok(key)
}

pub(crate) fn stop_action(model: &Entity<Model>, key: u64, cx: &mut App) {
    model.update(cx, |m, _| {
        let Some(client) = m.agent_tx.as_ref().map(|tx| tx.projects.clone()) else {
            return;
        };
        let Some(entry) = m
            .scripts
            .runs
            .iter_mut()
            .find(|entry| entry.key == key && entry.can_stop())
        else {
            return;
        };
        entry.stopping = true;
        entry.stop_error = None;
        let run = entry.run.run_id.clone();
        let events = m.tx.clone();
        let worker = std::thread::Builder::new()
            .name("project-action-stop".into())
            .spawn(move || {
                if let Err(message) = client.stop(&run) {
                    let _ = events.send(Event::ProjectActionStopFailed(key, message));
                }
            });
        if worker.is_err() {
            m.scripts.stop_failed(key, "Could not send Stop. Try again.".into());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn run(id: &str, thread: Option<&str>, status: ProjectScriptStatus) -> ProjectScriptRun {
        let action = action("make");
        let mut scripts = Scripts::default();
        let key = scripts.begin(&action, None);
        ProjectScriptRun {
            run_id: id.into(),
            thread_id: thread.map(str::to_owned),
            status,
            ..(*scripts.run(key).unwrap().run).clone()
        }
    }

    fn action(id: &str) -> SavedAction {
        SavedAction::sample("book", id, "/work/book")
    }

    #[test]
    fn a_change_during_a_refresh_discards_the_old_reply_and_needs_only_one_new_read() {
        let mut catalog = Scripts::default();
        assert!(catalog.refresh(false));
        assert!(!catalog.refresh(false));
        assert!(catalog.receive(Some(vec![])));
        assert!(catalog.refresh(true));
        for _ in 0..10 {
            assert!(!catalog.refresh(true));
        }
        assert!(!catalog.receive(Some(vec![])));
        assert!(catalog.refresh(false));
        assert!(!catalog.failed);
        assert!(catalog.receive(None));
        assert!(catalog.saved.is_empty() && catalog.failed);
    }

    #[test]
    fn a_run_started_here_and_one_the_agent_started_stay_apart() {
        let mut scripts = Scripts::default();
        let ours = scripts.begin(&action("make"), None);
        scripts.observe(run("agent", Some("t"), ProjectScriptStatus::Starting));
        scripts.observe(run("person", None, ProjectScriptStatus::Running));
        assert_eq!(scripts.runs.len(), 2);
        assert_eq!(scripts.run(ours).unwrap().run.run_id, "person");
        assert_eq!(scripts.runs[1].run.run_id, "agent");
        scripts.finish(ours, Ok(run("person", None, ProjectScriptStatus::Failed)));
        scripts.observe(run("person", None, ProjectScriptStatus::Running));
        assert_eq!(scripts.run(ours).unwrap().state(), "Failed");
        assert!(scripts.runs[1].active());
    }

    #[test]
    fn a_disconnect_reports_an_unknown_result_until_lever_describes_the_run_again() {
        let mut scripts = Scripts::default();
        scripts.observe(run("agent", Some("t"), ProjectScriptStatus::Running));
        scripts.disconnected();
        assert_eq!(scripts.runs[0].state(), "Result unknown");
        assert!(!scripts.runs[0].can_stop());
        scripts.observe(run("agent", Some("t"), ProjectScriptStatus::Running));
        assert!(scripts.runs[0].can_stop());
        assert_eq!(scripts.runs.len(), 1);
    }

    proptest! {
        #[test]
        fn active_runs_are_never_dropped_and_finished_ones_stay_bounded(
            steps in prop::collection::vec((0..24_usize, any::<bool>(), any::<bool>()), 0..80)
        ) {
            let mut scripts = Scripts::default();
            let mut active = std::collections::BTreeSet::new();
            let mut viewed = None;
            for (id, finished, view) in steps {
                let status = if finished { ProjectScriptStatus::Succeeded } else { ProjectScriptStatus::Running };
                let known = scripts.runs.iter().any(|entry| entry.run.run_id == id.to_string());
                let kept = |scripts: &Scripts| scripts.runs.iter().filter(|entry| !entry.active()).count();
                let before = kept(&scripts);
                let mut next = run(&id.to_string(), None, status);
                next.script_id = id.to_string();
                scripts.observe(next);
                if finished {
                    active.remove(&id);
                } else if !known {
                    active.insert(id);
                }
                let bound = if known { before + 1 } else { FINISHED_KEPT };
                prop_assert!(kept(&scripts) <= bound);
                for id in &active {
                    prop_assert!(scripts.runs.iter().any(|entry| entry.active() && entry.run.run_id == id.to_string()));
                }
                prop_assert!(viewed.is_none_or(|key| scripts.run(key).is_some()));
                if view {
                    viewed = scripts.runs.last().map(|entry| entry.key);
                    viewed.into_iter().for_each(|key| scripts.see(key));
                }
            }
            let mut keys: Vec<_> = scripts.runs.iter().map(|entry| entry.key).collect();
            keys.dedup();
            prop_assert_eq!(keys.len(), scripts.runs.len());
        }
    }
}
