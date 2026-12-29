// SPDX-License-Identifier: MIT

use super::Model;
use crate::agent::controller::ProjectPanel;
use crate::agent::random_key;
use crate::agent::types::{RunFailure, SavedAction};
use crate::events::Event;
use crowbar_protocol::lever::{ProjectScriptRun, ProjectScriptStatus};
use gpui::{App, Entity};
use std::{collections::HashMap, sync::Arc};

const FINISHED_KEPT: usize = 8;
const UNKNOWN: &str = "Lever disconnected. Check the project before running the action again.";

#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct Reached {
    finished: bool,
    running: bool,
    elapsed_ms: u64,
}

impl Reached {
    fn by(run: &ProjectScriptRun) -> Self {
        Self {
            finished: run.status.finished(),
            running: run.status != ProjectScriptStatus::Starting,
            elapsed_ms: run.elapsed_ms,
        }
    }

    fn allows(self, next: Self) -> bool {
        !self.finished && self <= next
    }
}

#[derive(Default)]
pub(crate) struct Scripts {
    pub(crate) saved: Vec<Arc<SavedAction>>,
    pub(crate) runs: Vec<ActionRun>,
    pub(crate) loading: bool,
    pub(crate) failed: bool,
    changed: bool,
    dropped: HashMap<String, Reached>,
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
    awaited: bool,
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
            (Some(RunFailure::Refused(_) | RunFailure::Changed(_)), _) => "Did not start",
            (Some(RunFailure::Lost(_)), _) => "Result unknown",
            (None, ProjectScriptStatus::Starting | ProjectScriptStatus::Running) if self.stopping => "Stopping",
            (None, status) => status.label(),
        }
    }

    pub(crate) fn diagnostic(&self) -> Option<&str> {
        match &self.failure {
            Some(failure) => Some(failure.message()),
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
        self.ours && self.run.run_id.is_empty() && self.run.request_id == run.request_id
    }

    fn advance(&mut self, run: ProjectScriptRun) {
        if !Reached::by(&self.run).allows(Reached::by(&run)) {
            return;
        }
        if run.status.finished() {
            self.stopping = false;
            self.stop_error = None;
        }
        self.run = Arc::new(run);
        self.failure = None;
    }

    fn fail(&mut self, failure: RunFailure) {
        if !self.run.status.finished() {
            self.failure = Some(failure);
            self.stopping = false;
            self.stop_error = None;
        }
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
        let at = self.runs.iter().position(|entry| entry.key == key)?;
        self.runs[at + 1..]
            .iter()
            .rev()
            .find(|later| later.same_place(&self.runs[at].run))
    }

    pub(crate) fn in_project(&self, project: &str) -> impl Iterator<Item = &ActionRun> {
        let of_project = move |entry: &&ActionRun| entry.run.project == project;
        let result = self.runs.iter().rev().filter(of_project).find(|entry| !entry.active());
        let active = self.runs.iter().rev().filter(of_project).filter(|entry| entry.active());
        active.chain(result)
    }

    pub(crate) fn active(&self, action: &SavedAction, copy: Option<&str>) -> Option<&ActionRun> {
        self.latest(action, copy).filter(|entry| entry.active())
    }

    pub(crate) fn status(&self, action: &SavedAction) -> Option<&str> {
        let entry = self.latest(action, None)?;
        Some(match &entry.failure {
            Some(failure) => failure.message(),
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
                Some(id) if !run.setup => thread == Some(id.as_str()),
                _ => project == Some(run.project.as_str()),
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

    pub(crate) fn begin(&mut self, action: &SavedAction, copy: Option<&str>, request_id: String) -> u64 {
        let run = ProjectScriptRun {
            run_id: String::new(),
            request_id: Some(request_id),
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
            stdout_omitted_bytes: 0,
            stderr_omitted_bytes: 0,
            exit_code: None,
            signal: None,
            diagnostic: None,
        };
        self.insert(run, true)
    }

    fn insert(&mut self, run: ProjectScriptRun, ours: bool) -> u64 {
        self.keys += 1;
        let entry = ActionRun {
            key: self.keys,
            run: Arc::new(run),
            failure: None,
            stopping: false,
            stop_error: None,
            seen: false,
            ours,
            awaited: ours,
        };
        self.runs.push(entry);
        self.keys
    }

    fn tidy(&mut self, open: Option<u64>) {
        let mut kept = 0;
        for at in (0..self.runs.len()).rev() {
            let entry = &self.runs[at];
            if entry.active() || entry.awaited || open == Some(entry.key) {
                continue;
            }
            let replaced = self.runs[at + 1..].iter().any(|later| later.same_place(&entry.run));
            if replaced || kept == FINISHED_KEPT {
                let entry = self.runs.remove(at);
                self.dropped.insert(entry.run.run_id.clone(), Reached::by(&entry.run));
            } else {
                kept += 1;
            }
        }
    }

    pub(crate) fn observe(&mut self, run: ProjectScriptRun) -> bool {
        let before = self.dropped.get(&run.run_id);
        if before.is_some_and(|before| !before.allows(Reached::by(&run))) {
            return false;
        }
        let known = self
            .runs
            .iter()
            .position(|entry| entry.run.run_id == run.run_id)
            .or_else(|| self.runs.iter().position(|entry| entry.awaits(&run)));
        let Some(index) = known else {
            self.insert(run, false);
            return true;
        };
        let entry = &mut self.runs[index];
        let before = entry.state();
        entry.advance(run);
        before != entry.state()
    }

    pub(crate) fn finish(&mut self, key: u64, result: Result<ProjectScriptRun, RunFailure>) {
        let Some(entry) = self.runs.iter_mut().find(|entry| entry.key == key) else {
            return;
        };
        entry.awaited = false;
        match result {
            Ok(run) => entry.advance(run),
            Err(failure) => entry.fail(failure),
        }
    }

    pub(crate) fn stop_failed(&mut self, key: u64, message: String) {
        if let Some(entry) = self.runs.iter_mut().find(|entry| entry.key == key && entry.active()) {
            entry.stopping = false;
            entry.stop_error = Some(message);
        }
    }

    pub(crate) fn disconnected(&mut self) {
        for entry in self.runs.iter_mut().filter(|entry| entry.active()) {
            entry.fail(RunFailure::Lost(UNKNOWN.into()));
        }
    }

    pub(crate) fn see(&mut self, key: u64) {
        if let Some(entry) = self.runs.iter_mut().find(|entry| entry.key == key && !entry.active()) {
            entry.seen = true;
        }
    }
}

impl Model {
    pub(crate) fn tidy_action_runs(&mut self) {
        let open = match self.agent.project().panel {
            ProjectPanel::Run(key) => Some(key),
            _ => None,
        };
        if let Some(key) = open {
            self.scripts.see(key);
        }
        self.scripts.tidy(open);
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
    let Some(request) = random_key().map(|key| format!("{key:032x}")) else {
        return Err("Could not start the project action. Try again.");
    };
    let events = m.tx.clone();
    let key = model.update(cx, |m, _| {
        let key = m.scripts.begin(action, copy, request.clone());
        m.tidy_action_runs();
        key
    });
    let (saved, copy) = (action.clone(), copy.map(str::to_owned));
    let worker = std::thread::Builder::new()
        .name("project-action".into())
        .spawn(move || {
            let _ = events.send(Event::ProjectActionFinished(
                key,
                client.run(&saved, copy.as_deref(), request),
            ));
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
    use std::collections::{HashMap, HashSet};

    fn action(id: &str) -> SavedAction {
        SavedAction::sample("book", id, "/work/book")
    }

    fn run(id: &str, thread: Option<&str>, status: ProjectScriptStatus) -> ProjectScriptRun {
        let mut scripts = Scripts::default();
        let key = scripts.begin(&action("make"), None, String::new());
        ProjectScriptRun {
            run_id: id.into(),
            request_id: None,
            thread_id: thread.map(str::to_owned),
            status,
            ..(*scripts.run(key).unwrap().run).clone()
        }
    }

    fn ours(id: &str, status: ProjectScriptStatus) -> ProjectScriptRun {
        ProjectScriptRun {
            request_id: Some("ours".into()),
            ..run(id, None, status)
        }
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
        let key = scripts.begin(&action("make"), None, "ours".into());
        scripts.observe(run("agent", Some("t"), ProjectScriptStatus::Starting));
        scripts.observe(ours("person", ProjectScriptStatus::Running));
        assert_eq!(scripts.runs.len(), 2);
        assert_eq!(scripts.run(key).unwrap().run.run_id, "person");
        assert_eq!(scripts.runs[1].run.run_id, "agent");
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

    #[test]
    fn a_run_that_never_named_itself_before_a_disconnect_keeps_one_entry_and_its_result() {
        for announced in [false, true] {
            let mut scripts = Scripts::default();
            let key = scripts.begin(&action("make"), None, "ours".into());
            scripts.disconnected();
            scripts.tidy(None);
            if announced {
                scripts.observe(ours("person", ProjectScriptStatus::Running));
                assert_eq!(scripts.run(key).unwrap().state(), "Running");
            }
            scripts.tidy(None);
            scripts.finish(key, Ok(ours("person", ProjectScriptStatus::Succeeded)));
            scripts.tidy(None);
            assert_eq!(scripts.runs.len(), 1, "announced: {announced}");
            assert_eq!(scripts.run(key).unwrap().state(), "Succeeded");
        }
    }

    #[test]
    fn a_phones_run_of_the_same_action_is_never_taken_for_the_one_started_here() {
        for phone_first in [true, false] {
            let mut scripts = Scripts::default();
            let key = scripts.begin(&action("make"), None, "ours".into());
            let phone = ProjectScriptRun {
                request_id: Some("phone".into()),
                ..run("phone", None, ProjectScriptStatus::Starting)
            };
            let mut events = [phone, ours("desktop", ProjectScriptStatus::Starting)];
            if !phone_first {
                events.reverse();
            }
            for event in events {
                scripts.observe(event);
                scripts.tidy(None);
                assert_ne!(scripts.run(key).unwrap().run.run_id, "phone");
            }
            assert_eq!(scripts.runs.len(), 2);
            scripts.finish(key, Ok(ours("desktop", ProjectScriptStatus::Succeeded)));
            assert_eq!(scripts.run(key).unwrap().run.run_id, "desktop");
            assert!(
                scripts
                    .runs
                    .iter()
                    .any(|entry| entry.run.run_id == "phone" && entry.active())
            );
        }
    }

    #[test]
    fn copy_setup_shows_in_the_project_that_asked_for_it_and_other_threads_runs_stay_theirs() {
        let shown = |setup: bool, thread: Option<&str>, project: Option<&str>| {
            let mut scripts = Scripts::default();
            scripts.observe(ProjectScriptRun {
                setup,
                ..run("a", Some("t-new"), ProjectScriptStatus::Running)
            });
            scripts
                .notice(false, thread, project)
                .is_some_and(|(entry, _)| entry.can_stop())
        };
        assert!(shown(true, Some("t-asking"), Some("book")));
        assert!(!shown(true, Some("t-asking"), Some("other")));
        assert!(!shown(false, Some("t-asking"), Some("book")));
        assert!(shown(false, Some("t-new"), Some("book")));
    }

    #[test]
    fn the_project_menu_lists_every_active_run_and_only_the_latest_result() {
        let mut scripts = Scripts::default();
        for (id, status) in [
            ("one", ProjectScriptStatus::Failed),
            ("two", ProjectScriptStatus::Running),
            ("three", ProjectScriptStatus::Succeeded),
            ("four", ProjectScriptStatus::Running),
        ] {
            scripts.observe(ProjectScriptRun {
                script_id: id.into(),
                ..run(id, None, status)
            });
        }
        let listed: Vec<_> = scripts
            .in_project("book")
            .map(|entry| entry.run.run_id.as_str())
            .collect();
        assert_eq!(listed, ["four", "two", "three"]);
        assert_eq!(scripts.in_project("other").count(), 0);
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Begin(usize),
        Agent(usize),
        Tell(usize, u64),
        Reply(usize, bool),
        Stop(usize, bool),
        Disconnect,
        Open(Option<usize>),
    }

    fn step() -> impl Strategy<Value = Step> {
        let any_run = 0..40_usize;
        prop_oneof![
            2 => (0..12_usize).prop_map(Step::Begin),
            1 => (0..12_usize).prop_map(Step::Agent),
            6 => (any_run.clone(), 0..4_u64).prop_map(|(run, stage)| Step::Tell(run, stage)),
            2 => (any_run.clone(), any::<bool>()).prop_map(|(run, known)| Step::Reply(run, known)),
            1 => (any_run.clone(), any::<bool>()).prop_map(|(run, sent)| Step::Stop(run, sent)),
            1 => Just(Step::Disconnect),
            1 => prop::option::of(any_run).prop_map(Step::Open),
        ]
    }

    fn stage(run: &ProjectScriptRun) -> u64 {
        match run.status {
            ProjectScriptStatus::Starting => 0,
            ProjectScriptStatus::Running => run.elapsed_ms / 100,
            _ => 3,
        }
    }

    fn snapshot(of: &ProjectScriptRun, stage: u64) -> ProjectScriptRun {
        ProjectScriptRun {
            status: match stage {
                0 => ProjectScriptStatus::Starting,
                1 | 2 => ProjectScriptStatus::Running,
                _ => ProjectScriptStatus::Failed,
            },
            elapsed_ms: stage * 100,
            ..of.clone()
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]
        #[test]
        fn runs_only_move_forward_whatever_order_their_events_come_in(
            steps in prop::collection::vec(step(), 0..90)
        ) {
            let mut scripts = Scripts::default();
            let mut world: Vec<(ProjectScriptRun, Option<u64>)> = Vec::new();
            let mut unanswered = HashSet::new();
            let mut reached: HashMap<String, u64> = HashMap::new();
            let mut open = None;
            for step in steps {
                let picked = |index: usize| index.checked_rem(world.len()).map(|at| world[at].clone());
                match step {
                    Step::Begin(place) => {
                        let action = action(&place.to_string());
                        if scripts.active(&action, None).is_none() {
                            let key = scripts.begin(&action, None, world.len().to_string());
                            unanswered.insert(key);
                            let mut run = (*scripts.run(key).unwrap().run).clone();
                            run.run_id = format!("a-{}", world.len());
                            world.push((run, Some(key)));
                        }
                    }
                    Step::Agent(place) => {
                        let mut run = run(&format!("a-{}", world.len()), Some("t"), ProjectScriptStatus::Starting);
                        run.script_id = place.to_string();
                        world.push((run, None));
                    }
                    Step::Tell(index, at) => {
                        if let Some((run, _)) = picked(index) {
                            scripts.observe(snapshot(&run, at));
                            let shown = scripts.runs.iter().filter(|entry| entry.run.run_id == run.run_id).count();
                            let over = reached.get(&run.run_id).is_some_and(|before| *before == 3 || *before > at);
                            prop_assert!(shown == 1 || shown == 0 && over, "{} shown {shown}", run.run_id);
                        }
                    }
                    Step::Reply(index, known) => {
                        if let Some((run, Some(key))) = picked(index)
                            && unanswered.remove(&key)
                        {
                            let result = if known {
                                Ok(snapshot(&run, 3))
                            } else {
                                Err(RunFailure::Lost("Lost the result.".into()))
                            };
                            scripts.finish(key, result);
                            let entry = scripts.run(key).unwrap();
                            prop_assert!(!entry.active());
                            if known {
                                prop_assert_eq!(&entry.run.run_id, &run.run_id);
                                prop_assert_eq!(entry.state(), "Failed");
                            }
                        }
                    }
                    Step::Stop(index, sent) => {
                        if let Some(at) = index.checked_rem(scripts.runs.len()) {
                            scripts.runs[at].stopping |= sent && scripts.runs[at].can_stop();
                            let key = scripts.runs[at].key;
                            if !sent {
                                scripts.stop_failed(key, "Could not confirm Stop.".into());
                            }
                        }
                    }
                    Step::Disconnect => scripts.disconnected(),
                    Step::Open(index) => {
                        open = index
                            .and_then(|index| index.checked_rem(scripts.runs.len()))
                            .map(|at| scripts.runs[at].key);
                    }
                }
                for entry in &scripts.runs {
                    let before = reached.entry(entry.run.run_id.clone()).or_default();
                    prop_assert!(*before <= stage(&entry.run) || entry.run.run_id.is_empty(), "{} went back", entry.run.run_id);
                    *before = stage(&entry.run);
                }
                scripts.tidy(open);
                let mut names = HashSet::new();
                for entry in &scripts.runs {
                    if entry.run.status.finished() {
                        prop_assert!(!entry.active() && !entry.stopping && entry.diagnostic().is_none());
                    }
                    if !entry.run.run_id.is_empty() {
                        prop_assert!(names.insert(&entry.run.run_id), "{} shown twice", entry.run.run_id);
                    }
                }
                for key in &unanswered {
                    prop_assert!(scripts.run(*key).is_some(), "a run waiting for its reply was dropped");
                }
                if let Some(key) = open {
                    prop_assert!(scripts.run(key).is_some(), "the run being read was dropped");
                }
                let ended = |entry: &&ActionRun| {
                    !entry.active() && !entry.awaited && open != Some(entry.key)
                };
                prop_assert!(scripts.runs.iter().filter(ended).count() <= FINISHED_KEPT);
            }
        }
    }
}
