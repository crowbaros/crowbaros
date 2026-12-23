use super::super::decode::SendRequest;
use super::{ErrorCode, RequestOutcome, Service, Switches, error_outcome};
use crowbar_protocol::lever::{LaunchThread, ProjectStart, StartDefaults, StartSource};

pub(in super::super) enum StartRequest<'a> {
    Preference,
    Send(&'a SendRequest),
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
            StartRequest::Send(r) => (r.model.as_deref(), r.effort.as_deref(), r.mode.as_deref()),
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
        let asked = match request {
            StartRequest::Send(SendRequest { switches, .. }) | StartRequest::Launch(LaunchThread { switches, .. }) => {
                switches.as_ref()
            }
            StartRequest::Preference => None,
        };
        let mut switches: Switches = defaults
            .switches(instance, selected)
            .into_iter()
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
        let project_mode = project
            .mode_for(instance, implicit.as_deref())
            .filter(|_| requested_mode.is_none());
        let selected_mode = requested_mode.or(project_mode);
        if !probing && let Some(id) = selected_mode {
            self.check_mode(Some(instance), Some(cwd), id)?;
        }
        let baseline = catalog.and_then(|c| c.modes.first());
        if let Some(mode) = project_mode
            && !defaults.settings.permits_project_mode(
                self.instance_config(instance),
                baseline.map(String::as_str),
                mode,
            )
        {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "This project’s mode would widen access. Choose a more restricted mode or reset it in Projects.",
            ));
        }
        Ok(FirstChoices {
            model,
            effort,
            effort_required,
            switches,
            mode: selected_mode.map_or_else(|| self.start_access(instance), str::to_string),
            project_baseline: baseline
                .filter(|_| project_mode.is_some() && self.configured_access(instance))
                .cloned(),
            model_gave_way,
        })
    }
}
