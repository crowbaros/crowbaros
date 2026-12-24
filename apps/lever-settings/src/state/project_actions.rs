// SPDX-License-Identifier: MIT
use crate::backend::{BackendError, LeverBackend};
use crowbar_protocol::lever::{
    MAX_PROJECT_ACTION_COMMAND_BYTES, MAX_PROJECT_ACTION_NAME_BYTES, MAX_PROJECT_ACTIONS, ProjectInfo, ProjectScript,
    ProjectSetupTrust, UpdateProject,
};

const CHANGED: &str = "The project changed, so nothing was saved. Check its actions and try again.";
const UNCONFIRMED: &str = "Lever did not confirm this change. Check the actions before trying again.";

#[derive(Default)]
pub(crate) struct ProjectActions {
    info: Option<ProjectInfo>,
    loading: Option<String>,
    stale: bool,
    failed: Option<String>,
    generation: u64,
    pub(crate) form: Option<ActionForm>,
    forms_opened: u64,
    pub(crate) saving: bool,
    pub(crate) error: Option<String>,
    removed: Option<(String, usize, ProjectScript)>,
    sent: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActionForm {
    number: u64,
    pub(crate) project: String,
    pub(crate) script: ProjectScript,
    base: Option<ProjectScript>,
    seen: Editable,
    pub(crate) changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Editable {
    scripts: Vec<ProjectScript>,
    path: String,
    folders: Vec<String>,
}

impl Editable {
    fn of(info: &ProjectInfo) -> Self {
        Self {
            scripts: info.scripts.clone(),
            path: info.path.clone(),
            folders: info.folders.clone(),
        }
    }
}

pub(crate) struct Load {
    generation: u64,
    project: String,
}

#[derive(Clone)]
pub(crate) struct Change {
    generation: u64,
    request: UpdateProject,
    removed: Option<(String, usize, ProjectScript)>,
    from_form: Option<(u64, ProjectScript)>,
}

pub(crate) struct Saved {
    revision: Result<String, BackendError>,
    current: Result<ProjectInfo, BackendError>,
}

impl ActionForm {
    pub(crate) fn adding(&self) -> bool {
        self.base.is_none()
    }

    pub(crate) fn dirty(&self) -> bool {
        match &self.base {
            Some(base) => *base != self.script,
            None => !self.script.name.trim().is_empty() || !self.script.command.trim().is_empty(),
        }
    }

    fn trimmed(&self) -> ProjectScript {
        ProjectScript {
            name: self.script.name.trim().into(),
            command: self.script.command.trim().into(),
            ..self.script.clone()
        }
    }

    pub(crate) fn name_problem(&self) -> Option<&'static str> {
        let name = self.script.name.trim();
        if name.len() > MAX_PROJECT_ACTION_NAME_BYTES {
            Some("Shorten the name. It can take up to 128 bytes.")
        } else if name.chars().any(UpdateProject::unsafe_character) {
            Some("Remove the hidden characters from the name.")
        } else {
            None
        }
    }

    pub(crate) fn command_problem(&self) -> Option<&'static str> {
        let command = self.script.command.trim();
        if command.len() > MAX_PROJECT_ACTION_COMMAND_BYTES {
            Some("Shorten the command to 4 KB or put it in a script file and run that.")
        } else if command.chars().any(UpdateProject::unsafe_character) {
            Some("Remove the hidden characters from the command.")
        } else {
            None
        }
    }

    pub(crate) fn complete(&self) -> bool {
        !self.script.name.trim().is_empty()
            && !self.script.command.trim().is_empty()
            && self.name_problem().is_none()
            && self.command_problem().is_none()
    }
}

fn next_id(scripts: &[ProjectScript]) -> String {
    let last = scripts
        .iter()
        .filter_map(|script| script.id.strip_prefix("action-")?.parse::<u32>().ok())
        .max()
        .unwrap_or_default();
    (last.saturating_add(1)..=u32::MAX)
        .chain(1..)
        .map(|n| format!("action-{n}"))
        .find(|id| !scripts.iter().any(|script| script.id == *id))
        .unwrap_or_default()
}

impl ProjectActions {
    pub(crate) fn info(&self, project: &str) -> Option<&ProjectInfo> {
        self.info.as_ref().filter(|info| info.id == project)
    }

    pub(crate) fn full(&self, project: &str) -> bool {
        self.info(project)
            .is_some_and(|info| info.scripts.len() >= MAX_PROJECT_ACTIONS)
    }

    pub(crate) fn dirty(&self) -> bool {
        self.form.as_ref().is_some_and(ActionForm::dirty)
    }

    pub(crate) fn removed(&self, project: &str) -> Option<&ProjectScript> {
        self.removed
            .as_ref()
            .filter(|(id, ..)| id == project)
            .map(|(_, _, script)| script)
    }

    pub(crate) fn refresh(&mut self) {
        self.stale = true;
        self.failed = None;
    }

    pub(crate) fn disconnected(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = None;
        if std::mem::take(&mut self.saving) {
            self.error = Some("Lever disconnected before confirming. Check the actions when it reconnects.".into());
        }
        self.refresh();
    }

    pub(crate) fn load(&mut self, project: &str) -> Option<Load> {
        let known = self.info(project).is_some();
        if self.saving
            || self.loading.as_deref() == Some(project)
            || known && !self.stale
            || self.failed.as_deref() == Some(project)
        {
            return None;
        }
        if !known {
            self.info = None;
            self.error = None;
        }
        self.failed = None;
        self.stale = false;
        self.generation = self.generation.wrapping_add(1);
        self.loading = Some(project.into());
        Some(Load {
            generation: self.generation,
            project: project.into(),
        })
    }

    pub(crate) fn loaded(&mut self, load: &Load, result: Result<ProjectInfo, BackendError>) {
        if self.generation != load.generation {
            return;
        }
        self.loading = None;
        match result {
            Ok(info) => self.receive(info),
            Err(error) => {
                self.failed = Some(load.project.clone());
                self.error = Some(error.to_string());
            }
        }
    }

    fn settle(&mut self, change: Change) {
        let Some((number, saved)) = change.from_form else {
            self.removed = change.removed;
            self.error = None;
            return;
        };
        let Some(form) = self.form.as_mut().filter(|form| form.number == number) else {
            return;
        };
        self.error = None;
        let typed = ProjectScript {
            id: saved.id.clone(),
            ..form.trimmed()
        };
        if typed == saved {
            self.form = None;
        } else {
            form.script.id.clone_from(&saved.id);
            form.base = Some(saved);
            form.changed = true;
        }
    }

    fn receive(&mut self, info: ProjectInfo) {
        for change in std::mem::take(&mut self.sent) {
            if change.request.project != info.id {
                continue;
            }
            if change.holds(&info) {
                self.settle(change);
            } else if change.request.expected_revision.as_ref() == Some(&info.revision) {
                self.sent.push(change);
            }
        }
        if let Some(form) = self.form.as_mut().filter(|form| form.project == info.id) {
            form.changed |= form.seen != Editable::of(&info);
        }
        self.info = Some(info);
    }

    pub(crate) fn add(&mut self, project: &str) -> bool {
        let Some(info) = self.info(project).filter(|_| !self.full(project)) else {
            return false;
        };
        let script = ProjectScript {
            id: next_id(&info.scripts),
            name: String::new(),
            command: String::new(),
            icon: None,
            folder: None,
            run_on_copy_create: false,
        };
        self.open(script, None)
    }

    pub(crate) fn edit(&mut self, project: &str, id: &str) -> bool {
        let Some(script) = self
            .info(project)
            .and_then(|info| info.scripts.iter().find(|script| script.id == id).cloned())
        else {
            return false;
        };
        self.open(script.clone(), Some(script))
    }

    fn open(&mut self, script: ProjectScript, base: Option<ProjectScript>) -> bool {
        let Some(info) = self.info.as_ref().filter(|_| !self.saving && self.form.is_none()) else {
            return false;
        };
        self.forms_opened = self.forms_opened.wrapping_add(1);
        self.form = Some(ActionForm {
            number: self.forms_opened,
            project: info.id.clone(),
            script,
            base,
            seen: Editable::of(info),
            changed: false,
        });
        self.error = None;
        self.removed = None;
        true
    }

    fn saved_version(&self) -> Option<&ProjectScript> {
        let form = self.form.as_ref()?;
        self.info(&form.project)?
            .scripts
            .iter()
            .find(|script| form.base.is_some() && script.id == form.script.id)
    }

    pub(crate) fn conflict(&self) -> Option<(&'static str, Option<&ProjectScript>)> {
        let form = self.form.as_ref().filter(|form| form.changed)?;
        Some(match (self.saved_version(), &form.base) {
            (None, Some(_)) => (
                "The project changed while you were editing. Your text is kept. This action was removed. Saving adds it again.",
                None,
            ),
            (Some(now), Some(base)) if now != base => (
                "The project changed while you were editing. Your text is kept. Saving again replaces the version saved now.",
                Some(now),
            ),
            _ => (
                "The project changed while you were editing. Your text is kept. Check the other actions, then save again.",
                None,
            ),
        })
    }

    pub(crate) fn save_form(&mut self) -> Option<Change> {
        let form = self.form.as_ref().filter(|form| form.complete())?;
        let info = self.info(&form.project)?;
        let mut script = form.trimmed();
        if script
            .folder
            .as_ref()
            .is_some_and(|path| *path != info.path && !info.folders.contains(path))
        {
            self.error = Some("The chosen folder is no longer in this project. Choose another folder.".into());
            return None;
        }
        let mut scripts = info.scripts.clone();
        match scripts.iter_mut().find(|saved| saved.id == script.id) {
            Some(saved) if form.base.is_some() => saved.clone_from(&script),
            _ => {
                script.id = next_id(&scripts);
                scripts.push(script.clone());
            }
        }
        let (project, number) = (form.project.clone(), form.number);
        self.replace(&project, scripts, None, Some((number, script)))
    }

    pub(crate) fn remove(&mut self, project: &str, id: &str) -> Option<Change> {
        let mut scripts = self.info(project)?.scripts.clone();
        let index = scripts.iter().position(|script| script.id == id)?;
        let script = scripts.remove(index);
        self.replace(project, scripts, Some((project.into(), index, script)), None)
    }

    pub(crate) fn restore(&mut self, project: &str) -> Option<Change> {
        let (_, index, script) = self.removed.clone().filter(|(id, ..)| id == project)?;
        let mut scripts = self.info(project)?.scripts.clone();
        let mut script = script;
        if scripts.iter().any(|saved| saved.id == script.id) {
            script.id = next_id(&scripts);
        }
        scripts.insert(index.min(scripts.len()), script);
        self.replace(project, scripts, None, None)
    }

    pub(crate) fn shift(&mut self, project: &str, id: &str, up: bool) -> Option<Change> {
        let mut scripts = self.info(project)?.scripts.clone();
        let index = scripts.iter().position(|script| script.id == id)?;
        let other = index.checked_add_signed(if up { -1 } else { 1 })?;
        if other >= scripts.len() {
            return None;
        }
        scripts.swap(index, other);
        self.replace(project, scripts, None, None)
    }

    pub(crate) fn run_after_copy(&mut self, project: &str, id: &str, on: bool) -> Option<Change> {
        let mut scripts = self.info(project)?.scripts.clone();
        scripts.iter_mut().find(|script| script.id == id)?.run_on_copy_create = on;
        self.replace(project, scripts, None, None)
    }

    pub(crate) fn revoke(&mut self, project: &str, trust: &ProjectSetupTrust) -> Option<Change> {
        let trusted = self.info(project)?.trusted_setup.as_ref()?;
        let kept: Vec<_> = trusted.iter().filter(|other| *other != trust).cloned().collect();
        self.begin(
            project,
            UpdateProject {
                trusted_setup: Some(kept),
                ..Default::default()
            },
            None,
            None,
        )
    }

    fn replace(
        &mut self,
        project: &str,
        scripts: Vec<ProjectScript>,
        removed: Option<(String, usize, ProjectScript)>,
        from_form: Option<(u64, ProjectScript)>,
    ) -> Option<Change> {
        if scripts.len() > MAX_PROJECT_ACTIONS {
            self.error = Some("A project can have 16 actions. Remove one before adding another.".into());
            return None;
        }
        if !ProjectScript::fit(&scripts) {
            self.error =
                Some("This project’s actions take more than 12 KB together. Shorten a command or remove one.".into());
            return None;
        }
        self.begin(
            project,
            UpdateProject {
                scripts: Some(scripts),
                ..Default::default()
            },
            removed,
            from_form,
        )
    }

    fn begin(
        &mut self,
        project: &str,
        change: UpdateProject,
        removed: Option<(String, usize, ProjectScript)>,
        from_form: Option<(u64, ProjectScript)>,
    ) -> Option<Change> {
        if self.saving || self.form.is_some() && from_form.is_none() {
            return None;
        }
        let revision = self.info(project)?.revision.clone();
        self.saving = true;
        self.error = None;
        self.loading = None;
        self.generation = self.generation.wrapping_add(1);
        let change = Change {
            generation: self.generation,
            request: UpdateProject {
                project: project.into(),
                expected_revision: Some(revision),
                ..change
            },
            removed,
            from_form,
        };
        self.sent.push(change.clone());
        Some(change)
    }

    pub(crate) fn saved(&mut self, change: Change, result: Saved) -> bool {
        if self.generation != change.generation {
            return false;
        }
        self.saving = false;
        let Saved { revision, current } = result;
        let refused = matches!(revision, Err(BackendError::Refused { .. }));
        let from_form = change.from_form.is_some();
        let expected = change.request.expected_revision.clone();
        let done = revision.is_ok() || (!refused || from_form) && current.as_ref().is_ok_and(|info| change.holds(info));
        let mut unchanged = true;
        if done {
            self.sent.clear();
            self.settle(change);
        } else if refused {
            self.sent.pop();
        }
        match current {
            Ok(info) => {
                unchanged = expected.as_deref() == Some(info.revision.as_str());
                self.receive(info);
            }
            Err(_) => self.refresh(),
        }
        if let Err(error) = revision
            && !done
        {
            self.error = if unchanged {
                Some(error.to_string())
            } else if !refused {
                Some(UNCONFIRMED.into())
            } else if self.form.as_ref().is_some_and(|form| form.changed) {
                None
            } else {
                Some(CHANGED.into())
            };
        }
        done
    }
}

impl Load {
    pub(crate) fn run(&self, backend: &dyn LeverBackend) -> Result<ProjectInfo, BackendError> {
        backend.project_info(&self.project)
    }
}

impl Change {
    fn holds(&self, info: &ProjectInfo) -> bool {
        if let Some((_, script)) = &self.from_form {
            return info.scripts.contains(script);
        }
        let UpdateProject {
            scripts, trusted_setup, ..
        } = &self.request;
        scripts.as_ref().is_none_or(|scripts| *scripts == info.scripts)
            && (trusted_setup.is_none() || *trusted_setup == info.trusted_setup)
    }

    pub(crate) fn run(&self, backend: &dyn LeverBackend) -> Saved {
        Saved {
            revision: backend.update_project(self.request.clone()),
            current: backend.project_info(&self.request.project),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(id: &str, name: &str, command: &str) -> ProjectScript {
        ProjectScript {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            icon: None,
            folder: None,
            run_on_copy_create: false,
        }
    }

    #[test]
    fn a_new_id_is_never_one_the_project_already_uses() {
        for ids in [
            &[][..],
            &["action-1"],
            &["action-3", "pdf"],
            &["action-4294967295", "action-1"],
            &["action-x", "action--2", "action-007"],
        ] {
            let scripts: Vec<_> = ids.iter().map(|id| script(id, "Build", "make")).collect();
            let id = next_id(&scripts);
            assert!(
                id.starts_with("action-") && !ids.contains(&id.as_str()),
                "{ids:?} gave {id}"
            );
        }
    }

    fn info(revision: &str, scripts: &[ProjectScript]) -> ProjectInfo {
        ProjectInfo {
            id: "book".into(),
            revision: revision.into(),
            name: "Book".into(),
            path: "/work/book".into(),
            folders: Vec::new(),
            pinned: false,
            defaults: Default::default(),
            default_workspace: String::new(),
            scripts: scripts.to_vec(),
            trusted_setup: Some(Vec::new()),
            thread_count: 0,
            exists_on_disk: true,
            is_git_repo: false,
            copies: Vec::new(),
            copies_before: None,
        }
    }

    fn read(actions: &mut ProjectActions, info: ProjectInfo) {
        actions.refresh();
        let load = actions.load("book").unwrap();
        actions.loaded(&load, Ok(info));
    }

    #[test]
    fn a_new_action_saved_as_lever_disconnects_is_never_saved_twice() {
        let saved = script("action-1", "Build PDF", "make");
        for seen_before_it_was_saved in [false, true] {
            for typed_on in [false, true] {
                for save_before_the_read in [false, true] {
                    let mut actions = ProjectActions::default();
                    read(&mut actions, info("one", &[]));
                    assert!(actions.add("book"));
                    let form = actions.form.as_mut().unwrap();
                    (form.script.name, form.script.command) = ("Build PDF".into(), " make".into());
                    let change = actions.save_form().unwrap();
                    actions.disconnected();
                    assert!(!actions.saved(
                        change,
                        Saved {
                            revision: Ok("two".into()),
                            current: Ok(info("two", std::slice::from_ref(&saved))),
                        },
                    ));
                    if seen_before_it_was_saved {
                        read(&mut actions, info("one", &[]));
                    }
                    if typed_on {
                        actions.form.as_mut().unwrap().script.command = "make all".into();
                    }
                    let now = info("two", std::slice::from_ref(&saved));
                    if save_before_the_read {
                        let again = actions.save_form().unwrap();
                        let refused = Saved {
                            revision: Err(BackendError::Refused {
                                code: "project-changed".into(),
                                message: "The project changed.".into(),
                            }),
                            current: Ok(now),
                        };
                        assert_eq!(actions.saved(again, refused), !typed_on);
                    } else {
                        read(&mut actions, now);
                    }
                    if typed_on {
                        let next = actions.save_form().unwrap().request.scripts.unwrap();
                        assert_eq!(next, [script("action-1", "Build PDF", "make all")]);
                    } else {
                        assert!(actions.form.is_none() && actions.error.is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn a_save_from_a_cancelled_form_leaves_the_form_open_now_alone() {
        let (tests, pdf) = (
            script("tests", "Run tests", "check"),
            script("action-1", "Build PDF", "make"),
        );
        for editing in [false, true] {
            for save_before_the_read in [false, true] {
                let mut actions = ProjectActions::default();
                read(&mut actions, info("one", std::slice::from_ref(&tests)));
                assert!(actions.add("book"));
                let form = actions.form.as_mut().unwrap();
                (form.script.name, form.script.command) = ("Build PDF".into(), "make".into());
                assert!(actions.save_form().is_some());
                actions.disconnected();
                actions.form = None;
                assert!(if editing {
                    actions.edit("book", "tests")
                } else {
                    actions.add("book")
                });
                let form = actions.form.as_mut().unwrap();
                (form.script.name, form.script.command) = ("Deploy".into(), "deploy".into());
                let now = info("two", &[tests.clone(), pdf.clone()]);
                if save_before_the_read {
                    let change = actions.save_form().unwrap();
                    let refused = Saved {
                        revision: Err(BackendError::Refused {
                            code: "project-changed".into(),
                            message: "The project changed.".into(),
                        }),
                        current: Ok(now),
                    };
                    assert!(!actions.saved(change, refused));
                } else {
                    read(&mut actions, now);
                }
                let form = actions.form.as_ref().unwrap();
                assert_eq!(form.base, editing.then(|| tests.clone()));
                assert!(form.changed);
                let next = actions.save_form().unwrap().request.scripts.unwrap();
                if editing {
                    assert_eq!(next, [script("tests", "Deploy", "deploy"), pdf.clone()]);
                } else {
                    assert_eq!(
                        next,
                        [tests.clone(), pdf.clone(), script("action-2", "Deploy", "deploy")]
                    );
                }
            }
        }
    }

    #[test]
    fn a_save_lever_never_received_keeps_the_form_for_another_try() {
        let mut actions = ProjectActions::default();
        read(&mut actions, info("one", &[]));
        assert!(actions.add("book"));
        let form = actions.form.as_mut().unwrap();
        (form.script.name, form.script.command) = ("Build PDF".into(), "make".into());
        assert!(actions.save_form().is_some());
        actions.disconnected();
        read(&mut actions, info("one", &[]));
        assert!(actions.form.is_some() && actions.error.is_some());
        let again = actions.save_form().unwrap().request.scripts.unwrap();
        assert_eq!(again, [script("action-1", "Build PDF", "make")]);
    }

    #[test]
    fn a_form_reports_a_change_only_to_the_actions_or_folders_it_edits() {
        let pdf = script("pdf", "Build PDF", "make");
        let start = info("one", std::slice::from_ref(&pdf));
        type Elsewhere = fn(&mut ProjectInfo);
        let changes: [(Elsewhere, bool); 7] = [
            (|info| info.defaults.model = Some("another".into()), false),
            (|info| _ = info.defaults.switches.insert("fast".into(), true), false),
            (|info| info.pinned = true, false),
            (|info| info.trusted_setup = None, false),
            (|info| info.scripts[0].run_on_copy_create = true, true),
            (|info| info.folders.push("/work/notes".into()), true),
            (|info| info.path = "/work/moved".into(), true),
        ];
        for (at, (change, conflicts)) in changes.into_iter().enumerate() {
            for announced in [true, false] {
                let mut actions = ProjectActions::default();
                read(&mut actions, start.clone());
                assert!(actions.edit("book", "pdf"));
                actions.form.as_mut().unwrap().script.command = "make all".into();
                let mut now = info("two", std::slice::from_ref(&pdf));
                change(&mut now);
                if announced {
                    read(&mut actions, now);
                } else {
                    let early = actions.save_form().unwrap();
                    let refused = Saved {
                        revision: Err(BackendError::Refused {
                            code: "project-changed".into(),
                            message: "Read the latest project.".into(),
                        }),
                        current: Ok(now),
                    };
                    assert!(!actions.saved(early, refused));
                }
                assert_eq!(actions.conflict().is_some(), conflicts, "{at}, {announced}");
                assert_eq!(actions.error.is_some(), !announced && !conflicts, "{at}, {announced}");
                let next = actions.save_form().unwrap().request;
                assert_eq!(next.expected_revision.as_deref(), Some("two"));
                assert_eq!(next.scripts.unwrap()[0].command, "make all");
            }
        }
    }

    #[test]
    fn a_lost_reply_is_checked_against_the_actions_lever_saved() {
        let lost = || BackendError::Transport("The reply did not arrive.".into());
        let refused = || BackendError::Refused {
            code: "project-changed".into(),
            message: "Read the latest project.".into(),
        };
        let (pdf, tests) = (
            script("pdf", "Build PDF", "make"),
            script("tests", "Run tests", "check"),
        );
        let both = [pdf.clone(), tests.clone()];
        for (error, now, done, says) in [
            (lost(), info("two", &both[1..]), true, None),
            (lost(), info("one", &both), false, Some("The reply did not arrive.")),
            (lost(), info("two", &both[..1]), false, Some(UNCONFIRMED)),
            (refused(), info("two", &both[1..]), false, Some(CHANGED)),
        ] {
            let mut actions = ProjectActions::default();
            actions.receive(info("one", &both));
            let change = actions.remove("book", "pdf").unwrap();
            let reply = Saved {
                revision: Err(error),
                current: Ok(now),
            };
            assert_eq!(actions.saved(change, reply), done);
            assert_eq!(actions.error.as_deref(), says);
            assert_eq!(actions.removed("book").is_some(), done);
        }
        let mut actions = ProjectActions::default();
        actions.receive(info("one", &[]));
        assert!(actions.add("book"));
        let form = actions.form.as_mut().unwrap();
        (form.script.name, form.script.command) = ("Build PDF".into(), "make".into());
        let change = actions.save_form().unwrap();
        let reply = Saved {
            revision: Err(lost()),
            current: Ok(info("two", &[script("action-1", "Build PDF", "make")])),
        };
        assert!(actions.saved(change, reply));
        assert!(actions.form.is_none());
    }

    #[test]
    fn limits_are_named_beside_the_field_before_anything_is_sent() {
        let form = |name: &str, command: &str| ActionForm {
            number: 1,
            project: "book".into(),
            script: script("pdf", name, command),
            base: None,
            seen: Editable::of(&info("one", &[])),
            changed: false,
        };
        assert!(form(" Build PDF ", " make pdf ").complete());
        assert!(form(&"é".repeat(64), &"a".repeat(4096)).complete());
        for blank in [form("", "make"), form("Build", "  ")] {
            assert!(!blank.complete());
            assert!(blank.name_problem().is_none() && blank.command_problem().is_none());
        }
        assert!(
            form(&"é".repeat(65), "make")
                .name_problem()
                .unwrap()
                .contains("128 bytes")
        );
        assert!(
            form("Build", &"a".repeat(4097))
                .command_problem()
                .unwrap()
                .contains("4 KB")
        );
        assert!(
            form("Build", "make \u{202e}fdp")
                .command_problem()
                .unwrap()
                .contains("hidden")
        );
    }
}
