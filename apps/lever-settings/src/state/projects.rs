use super::models::switches_to_show;
use super::project_actions::ProjectActions;
use crate::backend::{BackendError, LeverBackend};
use crowbar_protocol::lever::{
    EffortInfo, HarnessInstanceStatus, InstanceState, InstancesSnapshot, LastPick, NewThreadStart, Offer, ProjectStart,
    ProjectSummary, SetProjectStart, StartDefaults, StartSource, SwitchInfo,
};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Harness,
    Model,
    Effort,
    Mode,
}

impl Field {
    pub(crate) const ALL: [Self; 4] = [Self::Harness, Self::Model, Self::Effort, Self::Mode];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Harness => "Harness",
            Self::Model => "Model",
            Self::Effort => "Effort",
            Self::Mode => "Mode",
        }
    }

    pub(crate) fn value(self, start: &ProjectStart) -> Option<&str> {
        match self {
            Self::Harness => start.instance.as_deref(),
            Self::Model => start.model.as_deref(),
            Self::Effort => start.effort.as_deref(),
            Self::Mode => start.mode.as_deref(),
        }
    }

    fn change(self, start: &mut ProjectStart, value: Option<String>) {
        match self {
            Self::Harness => start.instance = value,
            Self::Model => start.model = value,
            Self::Effort => start.effort = value,
            Self::Mode => start.mode = value,
        }
    }
}

#[derive(Default)]
pub(crate) struct Projects {
    pub(crate) items: Vec<ProjectSummary>,
    pub(crate) loaded: bool,
    pub(crate) selected: Option<String>,
    pub(crate) choices: Option<Choices>,
    pub(crate) error: Option<String>,
    pub(crate) checking: bool,
    pub(crate) saving: bool,
    pub(crate) actions: ProjectActions,
    generation: u64,
}

pub(crate) struct Choices {
    pub(crate) offer: Offer,
    pub(crate) efforts: Option<Vec<EffortInfo>>,
    pub(crate) effort_error: Option<String>,
}

pub(crate) struct Query {
    generation: u64,
    project: ProjectSummary,
    instance: String,
    settings: NewThreadStart,
    last: LastPick,
    default_instance: Option<String>,
    refresh: bool,
}

pub(crate) struct Save {
    generation: u64,
    change: SetProjectStart,
    check: Option<Query>,
}

pub(crate) fn defaults<'a>(start: &'a ProjectStart, snapshot: &'a InstancesSnapshot) -> StartDefaults<'a> {
    StartDefaults {
        project: start,
        settings: &snapshot.new_thread,
        last: &snapshot.last_pick,
        default_instance: snapshot.default_instance(),
    }
}

fn available(instance: &HarnessInstanceStatus) -> bool {
    instance.config.enabled && instance.state != InstanceState::Off
}

fn same_model(before: &ProjectStart, after: &ProjectStart, choices: Option<&Choices>) -> bool {
    let checked = choices.and_then(|c| c.offer.instance.as_deref());
    before.model == after.model
        && (before.instance == after.instance || before.instance.is_none() && after.instance.as_deref() == checked)
}

impl Projects {
    pub(crate) fn new(selected: Option<String>) -> Self {
        Self {
            selected,
            ..Default::default()
        }
    }

    pub(crate) fn current(&self) -> Option<&ProjectSummary> {
        let id = self.selected.as_deref()?;
        self.items.iter().find(|project| project.id == id)
    }

    pub(crate) fn invalidate(&mut self) {
        self.choices = None;
        self.cancel_pending();
    }

    fn cancel_pending(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.error = None;
        self.checking = false;
        self.saving = false;
    }

    pub(crate) fn select(&mut self, id: String) {
        if self.selected.as_ref() != Some(&id) {
            self.invalidate();
            self.actions.form = None;
            self.selected = Some(id);
        }
    }

    pub(crate) fn replace(&mut self, result: Result<Vec<ProjectSummary>, String>) {
        let items = match result {
            Ok(items) => items,
            Err(message) => {
                self.invalidate();
                self.error = Some(message);
                self.loaded = false;
                self.items.clear();
                return;
            }
        };
        if self.selected.is_none() {
            self.selected = items.first().map(|project| project.id.clone());
        }
        let next = items.iter().find(|project| Some(&project.id) == self.selected.as_ref());
        if self.current() != next || !self.loaded {
            if self.current().zip(next).is_some_and(|(before, after)| {
                before.same_primary_folder(after) && same_model(&before.start, &after.start, self.choices.as_ref())
            }) {
                self.cancel_pending();
            } else {
                self.invalidate();
            }
        }
        self.loaded = true;
        self.items = items;
    }

    pub(crate) fn inspect(&mut self, snapshot: &InstancesSnapshot, refresh: bool) -> Option<Query> {
        if self.checking || self.saving {
            return None;
        }
        let project = self.current()?.clone();
        let (instance, _) = defaults(&project.start, snapshot).instance(&snapshot.instances)?;
        let instance = instance.to_string();
        if !snapshot
            .instances
            .iter()
            .any(|i| i.config.id == instance && available(i))
        {
            return None;
        }
        self.invalidate();
        self.checking = true;
        Some(Query {
            generation: self.generation,
            project,
            instance,
            settings: snapshot.new_thread.clone(),
            last: snapshot.last_pick.clone(),
            default_instance: snapshot.default_instance().map(str::to_owned),
            refresh,
        })
    }

    pub(crate) fn inspected(&mut self, query: Query, result: Result<Choices, BackendError>) {
        if self.generation != query.generation || !self.checking {
            return;
        }
        self.checking = false;
        match result {
            Ok(choices) => self.choices = Some(choices),
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    pub(crate) fn edit(&mut self, snapshot: &InstancesSnapshot, field: Field, value: Option<String>) -> Option<Save> {
        if self.saving {
            return None;
        }
        let mut project = self.current()?.clone();
        if field.value(&project.start) == value.as_deref() {
            return None;
        }
        let expected = project.start.clone();
        let reset = value.is_none();
        let another_harness = field == Field::Harness
            && (reset || expected.instance.as_deref().or(snapshot.default_instance()) != value.as_deref());
        if another_harness {
            let overrides: Vec<_> = [Field::Model, Field::Effort, Field::Mode]
                .into_iter()
                .filter(|field| field.value(&expected).is_some())
                .map(Field::label)
                .collect();
            if !overrides.is_empty() {
                self.cancel_pending();
                self.error = Some(format!(
                    "Reset {} in this project before changing the harness.",
                    overrides.join(", ")
                ));
                return None;
            }
        }
        if field != Field::Harness && !reset && project.start.instance.is_none() {
            project.start.instance = Some(snapshot.default_instance()?.to_owned());
        }
        field.change(&mut project.start, value);
        if another_harness || field == Field::Model {
            project.start.switches.clear();
        }
        let change = self.change(&project, expected);
        let check = if !reset && (field == Field::Harness || field == Field::Model && change.start.effort.is_some()) {
            defaults(&change.start, snapshot)
                .instance(&snapshot.instances)
                .map(|(id, _)| Query {
                    generation: self.generation,
                    project,
                    instance: id.to_owned(),
                    settings: snapshot.new_thread.clone(),
                    last: snapshot.last_pick.clone(),
                    default_instance: snapshot.default_instance().map(str::to_owned),
                    refresh: false,
                })
        } else {
            None
        };
        Some(Save {
            generation: self.generation,
            change,
            check,
        })
    }

    fn change(&mut self, project: &ProjectSummary, expected: ProjectStart) -> SetProjectStart {
        self.cancel_pending();
        self.saving = true;
        SetProjectStart {
            project: project.id.clone(),
            expected,
            start: project.start.clone(),
        }
    }

    pub(crate) fn set_switch(&mut self, snapshot: &InstancesSnapshot, id: String, on: Option<bool>) -> Option<Save> {
        if self.saving {
            return None;
        }
        let mut project = self.current()?.clone();
        let expected = project.start.clone();
        match on {
            Some(on) => {
                if project.start.instance.is_none() {
                    project.start.instance = Some(snapshot.default_instance()?.to_owned());
                }
                project.start.switches.insert(id, on);
            }
            None => {
                project.start.switches.remove(&id);
            }
        }
        if project.start == expected {
            return None;
        }
        let change = self.change(&project, expected);
        Some(Save {
            generation: self.generation,
            change,
            check: None,
        })
    }

    pub(crate) fn switches(&self, snapshot: &InstancesSnapshot) -> Vec<(SwitchInfo, bool, StartSource)> {
        let Some(project) = self.current() else {
            return Vec::new();
        };
        let start = defaults(&project.start, snapshot);
        let Some((instance, _)) = start.instance(&snapshot.instances) else {
            return Vec::new();
        };
        let offer = self.choices.as_ref().map(|c| &c.offer);
        let model = start.model_in(instance, offer).map(|(id, _)| id);
        let saved = start.switches(instance, model);
        let mut listed = project.start.switches.clone();
        let on = saved.iter().filter(|(_, (on, _))| *on);
        listed.extend(on.map(|(id, _)| ((*id).to_owned(), true)));
        switches_to_show(offer, model, &listed)
            .into_iter()
            .map(|offered| {
                let (on, source) = saved
                    .get(offered.id.as_str())
                    .copied()
                    .unwrap_or((false, StartSource::Settings));
                (offered, on, source)
            })
            .collect()
    }

    pub(crate) fn saved(&mut self, save: Save, result: Result<(), BackendError>) {
        if self.generation != save.generation || !self.saving {
            return;
        }
        self.saving = false;
        if let Err(err) = result {
            self.error = Some(err.to_string());
            return;
        }
        if let Some(row) = self
            .items
            .iter_mut()
            .find(|p| p.id == save.change.project && p.start == save.change.expected)
        {
            if !same_model(&row.start, &save.change.start, self.choices.as_ref()) {
                self.choices = None;
            }
            row.start = save.change.start;
        }
    }

    pub(crate) fn problem(&self, snapshot: &InstancesSnapshot) -> Option<String> {
        if let Some(message) = &self.error {
            return Some(message.clone());
        }
        let project = self.current()?;
        let start = defaults(&project.start, snapshot);
        let Some((id, _)) = start.instance(&snapshot.instances) else {
            return Some("Switch on a harness in Harnesses to choose how threads start.".into());
        };
        let Some(instance) = snapshot.instances.iter().find(|i| i.config.id == id && available(i)) else {
            return Some(format!(
                "Harness {id} is unavailable. Choose another harness or use Lever Settings."
            ));
        };
        let choices = self.choices.as_ref()?;
        if let Some(model) = &project.start.model
            && (!choices.offer.supported || !choices.offer.models.iter().any(|m| &m.id == model))
        {
            return Some(format!(
                "Model {model} is unavailable in this folder. Choose another Model or use Lever Settings."
            ));
        }
        if choices.offer.supported && choices.offer.models.is_empty() {
            return Some("No Model is available in this folder. Check the harness or choose another one.".into());
        }
        if let Some(message) = &choices.effort_error {
            return Some(message.clone());
        }
        if let Some(effort) = &project.start.effort
            && !choices
                .efforts
                .as_ref()
                .is_some_and(|levels| levels.iter().any(|e| &e.id == effort))
        {
            return Some(format!(
                "Effort {effort} is unavailable for this Model. Choose another Effort or use Lever Settings."
            ));
        }
        if let Some(mode) = project.start.mode.as_deref()
            && !permits_mode(snapshot, instance, Some(&choices.offer), mode)
        {
            return Some("This project’s mode is unavailable or would widen access. Choose a permitted mode or use Lever Settings.".into());
        }
        None
    }
}

impl Query {
    pub(crate) fn run(&self, backend: &dyn LeverBackend) -> Result<Choices, BackendError> {
        let folder = Some(self.project.primary.as_str());
        let offer = backend.models_in(folder, &self.instance, self.refresh, self.project.start.model.is_some())?;
        let start = StartDefaults {
            project: &self.project.start,
            settings: &self.settings,
            last: &self.last,
            default_instance: self.default_instance.as_deref(),
        };
        let model = start
            .model_in(&self.instance, Some(&offer))
            .map(|(model, _)| model)
            .filter(|model| offer.supported && offer.models.iter().any(|m| m.id == *model));
        let levels = model
            .map(|id| backend.efforts_in(folder, &self.instance, id))
            .transpose();
        let (efforts, effort_error) = match levels {
            Ok(efforts) => (efforts, None),
            Err(error) => (None, Some(error.to_string())),
        };
        Ok(Choices {
            offer,
            efforts,
            effort_error,
        })
    }
}

impl Save {
    pub(crate) fn run(&self, backend: &dyn LeverBackend) -> Result<(), BackendError> {
        if let Some(query) = &self.check {
            let choices = query.run(backend)?;
            if self.change.start.effort.is_some()
                && let Some(error) = choices.effort_error
            {
                return Err(BackendError::Transport(error));
            }
        }
        backend.set_project_start(self.change.clone())
    }
}

pub(crate) fn permits_mode(
    snapshot: &InstancesSnapshot,
    instance: &HarnessInstanceStatus,
    offer: Option<&Offer>,
    mode: &str,
) -> bool {
    let baseline = offer.and_then(Offer::starting_access);
    let mode = instance.config.kind.starting_mode(mode);
    snapshot
        .new_thread
        .permits_project_mode(Some(&instance.config), baseline, mode)
        && offer.is_none_or(|o| o.modes.is_empty() || o.modes.iter().any(|m| m.id == mode))
}

pub(crate) fn limits(snapshot: &InstancesSnapshot, project: &ProjectSummary) -> String {
    let start = defaults(&project.start, snapshot);
    let Some((id, _)) = start.instance(&snapshot.instances) else {
        return String::new();
    };
    let mut reasons = Vec::new();
    if snapshot.delegation.disabled.contains(id) {
        reasons.push("Lever Settings".to_string());
    }
    for rule in &snapshot.project_delegation {
        if !rule.allowed.contains(id)
            && std::iter::once(&project.primary)
                .chain(&project.folders)
                .any(|folder| Path::new(folder).starts_with(&rule.folder))
        {
            reasons.push(rule.folder.clone());
        }
    }
    if reasons.is_empty() {
        return format!(
            "Delegation · {}. Folder limits still apply. A new thread inherits no Share or root allowances.",
            snapshot.delegation.when.label()
        );
    }
    let reason = if !project.folders.is_empty() && !snapshot.delegation.disabled.contains(id) {
        format!("under {}", reasons.join(" · "))
    } else {
        format!("by {}", reasons.join(" · "))
    };
    format!("Delegation to {id} is blocked {reason}. You can still start your own thread.")
}

pub(crate) fn resolved<'a>(
    field: Field,
    project: &'a ProjectSummary,
    snapshot: &'a InstancesSnapshot,
    choices: Option<&'a Choices>,
) -> Option<(&'a str, StartSource)> {
    let start = defaults(&project.start, snapshot);
    let (instance, source) = start.instance(&snapshot.instances)?;
    let offer = choices.map(|c| &c.offer);
    let model = start.model_in(instance, offer);
    match field {
        Field::Harness => Some((instance, source)),
        Field::Model => model,
        Field::Effort => start.effort(instance, model.map(|(id, _)| id)).filter(|(id, source)| {
            *source == StartSource::Project
                || choices
                    .and_then(|c| c.efforts.as_ref())
                    .is_none_or(|levels| levels.iter().any(|level| level.id == *id))
        }),
        Field::Mode => Some(start.mode(
            &snapshot.instances.iter().find(|i| i.config.id == instance)?.config,
            None,
            offer.and_then(Offer::configured_mode),
        )),
    }
}
