use super::super::turns::Wanted;
use super::{ErrorCode, RequestOutcome, Service, Switches, error_outcome};
use crowbar_protocol::lever::{AccessMode, CONFIGURED_ACCESS, LaunchThread, ProjectStart, StartDefaults, StartSource};

pub(in super::super) enum StartRequest<'a> {
    Preference,
    Send(Wanted<'a>),
    Launch(&'a LaunchThread),
}

pub(in super::super) struct FirstChoices {
    pub(in super::super) model: Option<String>,
    pub(in super::super) effort: Option<String>,
    pub(in super::super) effort_required: bool,
    pub(in super::super) switches: Switches,
    pub(in super::super) mode: String,
    pub(in super::super) project_baseline: Option<String>,
    pub(in super::super) model_gave_way: bool,
}

impl Service {
    pub(in super::super) fn first_choices(
        &self,
        instance: &str,
        cwd: &str,
        project: &ProjectStart,
        request: StartRequest<'_>,
    ) -> Result<FirstChoices, RequestOutcome> {
        let implicit = self.default_instance_id();
        let defaults = StartDefaults {
            default_instance: implicit.as_deref(),
            project,
            settings: self.new_thread_start(),
            last: self.last_pick(),
        };
        let dir = self.models_dir(instance, Some(cwd));
        let catalog = self.model_catalog(instance, &dir);
        let (requested_model, requested_effort, requested_mode) = match request {
            StartRequest::Preference => (None, None, None),
            StartRequest::Send(ref r) => (r.model, r.effort, r.mode),
            StartRequest::Launch(r) => (r.model.as_deref(), r.effort.as_deref(), r.mode.as_deref()),
        };
        let probing = matches!(request, StartRequest::Launch(_));
        let inherited = defaults.model(instance);
        let (model, model_gave_way) = match (requested_model, inherited) {
            (Some(id), _) => (Some(id.to_string()), false),
            (None, Some((id, StartSource::Project))) => {
                if !probing {
                    let offered = catalog.ok_or_else(|| {
                        error_outcome(
                            ErrorCode::InvalidModel,
                            "Check Models in the project folder before using the project’s Model.",
                        )
                    })?;
                    self.check_model_offer(instance, offered, id)?;
                }
                (Some(id.to_string()), false)
            }
            (None, Some((id, _))) => {
                let taken = self.inherited_model(instance, cwd, Some(id.to_string()));
                let changed = taken.as_deref() != Some(id);
                (taken, changed)
            }
            (None, None) => (None, false),
        };
        let selected = model
            .as_deref()
            .or_else(|| catalog.and_then(|c| c.default_model.as_deref()));
        let (effort, effort_required) = match (requested_effort, defaults.effort(instance, selected)) {
            (Some(id), _) => (Some(id.to_string()), true),
            (None, Some((id, StartSource::Project))) => {
                if !probing {
                    if selected.and_then(|m| self.effort_levels(instance, &dir, m)).is_none() {
                        return Err(error_outcome(
                            ErrorCode::InvalidEffort,
                            "Check Effort for this Model in the project folder before sending.",
                        ));
                    }
                    self.check_effort(Some(instance), cwd, selected, id)?;
                }
                (Some(id.to_string()), true)
            }
            (None, Some((id, _))) if self.check_effort(Some(instance), cwd, selected, id).is_ok() => {
                (Some(id.to_string()), false)
            }
            _ => (None, false),
        };
        let without_defaults = matches!(&request, StartRequest::Launch(launch) if launch.no_default_switches);
        let asked = match request {
            StartRequest::Send(wanted) => wanted.switches,
            StartRequest::Launch(LaunchThread { switches, .. }) => switches.as_ref(),
            StartRequest::Preference => None,
        };
        let mut switches: Switches = defaults
            .switches(instance, selected)
            .into_iter()
            .filter(|_| !without_defaults)
            .map(|(id, (on, _))| (id.to_owned(), on))
            .collect();
        if let Some(asked) = asked {
            self.check_switches(Some(instance), cwd, selected, &switches, asked)?;
            switches.extend(asked.clone());
        } else {
            switches.clear();
        }
        if let Some(offers) = self.switch_offers(instance, cwd, selected) {
            switches.retain(|id, _| offers.iter().any(|offer| offer.id == *id));
        }
        let config = self
            .instance_config(instance)
            .ok_or_else(|| error_outcome(ErrorCode::NoInstance, "Choose an available harness for this thread."))?;
        let configured = catalog
            .is_none_or(|c| c.access_source.is_some())
            .then_some(CONFIGURED_ACCESS);
        let (mode, source) = defaults.mode(config, requested_mode, configured);
        if !probing && matches!(source, StartSource::Thread | StartSource::Project) {
            self.check_mode(Some(instance), Some(cwd), mode)?;
        }
        if source == StartSource::BuiltIn && catalog.is_some_and(|c| c.requires_mode) {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "Choose access for this thread before continuing.",
            ));
        }
        let baseline = catalog.and_then(|c| {
            let first = c.initial_mode()?;
            Some(if c.access_source.is_some() {
                first.as_str()
            } else {
                AccessMode::AUTO_ID
            })
        });
        if source == StartSource::Project && !defaults.settings.permits_project_mode(Some(config), baseline, mode) {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "This project’s mode would widen access. Choose a more restricted mode or reset it in Projects.",
            ));
        }
        let checks_folder = match source {
            StartSource::BuiltIn => config.kind.configured_access(),
            StartSource::Project => defaults.settings.project_checks_folder(config),
            _ => false,
        };
        Ok(FirstChoices {
            model,
            effort,
            effort_required,
            switches,
            mode: mode.to_owned(),
            project_baseline: baseline.filter(|_| checks_folder).map(str::to_owned),
            model_gave_way,
        })
    }
}
