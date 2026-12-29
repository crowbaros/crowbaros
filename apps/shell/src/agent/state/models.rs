// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{
    AccessSource, HarnessInstanceStatus, InstanceState, ProjectStart, STARTING_MODES, StartDefaults, StartSource,
    SwitchInfo, Switches, is_auto_mode,
};

use super::super::types::{CommandInfo, EffortInfo, LastPick, Mark, ModeInfo, ModelInfo, NewThreadStart, Offer, Turn};
use super::{AgentState, ModePick, SettingPick};
use std::collections::BTreeMap;

fn model_id_label(id: &str) -> String {
    let bare = id
        .split_once('/')
        .map_or(id, |(_, rest)| if rest.is_empty() { id } else { rest });
    if !bare.contains('-')
        || !bare
            .split('-')
            .all(|word| word.len() >= 2 && word.bytes().all(|b| b.is_ascii_lowercase()))
    {
        return bare.to_owned();
    }
    bare.split('-')
        .map(|word| {
            let mut word = word.to_owned();
            word[..1].make_ascii_uppercase();
            word
        })
        .collect::<Vec<_>>()
        .join(" ")
}

const UNLISTED_SWITCH: &str = "What it costs is not listed here. It stays on until you turn it off.";

pub(crate) struct ShownSwitch<'a> {
    pub(crate) id: &'a str,
    pub(crate) name: &'a str,
    pub(crate) description: &'a str,
    pub(crate) on: bool,
    pub(crate) listed: bool,
}

impl AgentState {
    pub(crate) fn limited_turn(&self) -> Option<&Turn> {
        self.retry_turn().filter(|turn| {
            turn.failure.as_ref().is_some_and(|failure| {
                failure.cause == crowbar_protocol::lever::FailureCause::UsageLimit
                    && failure.instance.is_some()
                    && failure.instance.as_deref() == self.thread_instance()
            }) && self.pending_move().is_none()
        })
    }

    pub(crate) fn retry_wait(&self, turn: u64) -> Option<&crowbar_protocol::lever::WaitWire> {
        self.waits_of(self.thread()?)
            .into_iter()
            .find(|wait| wait.retry_turn == Some(turn))
    }

    pub(crate) fn retry_at(&self, turn: u64, now: i64) -> Option<i64> {
        self.limited_turn()
            .filter(|current| {
                current.turn == turn && self.promotion_source().is_none() && self.retry_wait(turn).is_none()
            })?
            .failure
            .as_ref()?
            .reset_after(now)
    }

    pub(crate) fn can_offer_retry_in(&self, instance: &HarnessInstanceStatus) -> bool {
        self.limited_turn().is_some_and(|turn| turn.delegate.is_none())
            && !self.mode_locked()
            && self.promotion_source().is_none()
            && self.cwd().is_some()
            && self.thread_instance() != Some(instance.config.id.as_str())
            && self
                .mode
                .as_deref()
                .and_then(|mode| instance.retry_mode(mode))
                .is_some()
            && self.access_problem().is_none()
    }

    pub(crate) fn retry_harnesses(&self) -> Vec<&HarnessInstanceStatus> {
        self.instances
            .iter()
            .filter(|instance| self.can_offer_retry_in(instance) && self.retry_models(instance).next().is_some())
            .collect()
    }

    pub(crate) fn retry_models<'a>(
        &'a self,
        instance: &'a HarnessInstanceStatus,
    ) -> impl Iterator<Item = &'a ModelInfo> {
        self.instance_offers
            .get(&instance.config.id)
            .into_iter()
            .flat_map(move |offer| instance.retry_models(self.mode.as_deref().unwrap_or_default(), offer))
    }

    pub(crate) fn retry_destination(
        &self,
        id: &str,
        selected: Option<&str>,
    ) -> Option<Box<crowbar_protocol::lever::RetryMove>> {
        let instance = self
            .retry_harnesses()
            .into_iter()
            .find(|instance| instance.config.id == id)?;
        let default = self.instance_offers.get(id)?.default_model.as_deref();
        let model = match selected {
            Some(id) => self.retry_models(instance).find(|m| m.id == id)?,
            None => self
                .retry_models(instance)
                .min_by_key(|m| Some(m.id.as_str()) != default)?,
        };
        Some(Box::new(crowbar_protocol::lever::RetryMove {
            instance: id.to_owned(),
            model: model.id.clone(),
            cwd: self.cwd()?.to_owned(),
            mode: self.mode.clone()?,
        }))
    }

    pub(crate) fn configured_access(&self, instance: Option<&str>) -> bool {
        self.instances
            .iter()
            .any(|i| instance == Some(i.config.id.as_str()) && i.config.kind.configured_access())
    }

    pub(crate) fn permits_mode(&self, mode: &str) -> bool {
        let active = self.active_instance();
        self.instances
            .iter()
            .find(|i| active == Some(i.config.id.as_str()))
            .is_none_or(|i| i.config.kind.permits_mode(mode))
    }

    pub(crate) fn picker_modes(&self) -> Vec<&str> {
        if self.modes.is_empty() && !self.configured_access(self.active_instance()) && self.access_problem().is_none() {
            STARTING_MODES.into_iter().filter(|id| self.permits_mode(id)).collect()
        } else {
            self.modes
                .iter()
                .map(|m| m.id.as_str())
                .filter(|id| self.permits_mode(id) && (!is_auto_mode(id) || self.auto_unavailable().is_none()))
                .collect()
        }
    }

    pub(super) fn draft_mode_pick(&self) -> Option<&str> {
        let picked = self.pending_mode.as_deref()?;
        if is_auto_mode(picked)
            && let Some(id) = self.active_instance()
            && let Some(instance) = self.instances.iter().find(|i| i.config.id == id)
        {
            return Some(if instance.config.kind.configured_access() {
                crowbar_protocol::lever::AccessMode::AUTO_ID
            } else {
                "auto"
            });
        }
        Some(picked)
    }

    pub(crate) fn pending_mode(&self) -> Option<&str> {
        self.draft_mode_pick()
            .filter(|mode| is_auto_mode(mode) || self.permits_mode(mode))
    }

    pub(crate) fn draft_project(&self) -> Option<&crowbar_protocol::lever::ProjectSummary> {
        self.new_thread.project.as_ref()
    }

    fn defaults_for<'a>(&'a self, project: &'a ProjectStart) -> StartDefaults<'a> {
        StartDefaults {
            project,
            settings: &self.new_thread.settings,
            last: &self.server_last_pick,
            default_instance: self.default_instance.as_deref(),
        }
    }

    fn project_defaults(&self) -> Option<StartDefaults<'_>> {
        self.draft_project().map(|project| self.defaults_for(&project.start))
    }

    pub(super) fn resolved_start(&self) -> ProjectStart {
        ProjectStart {
            instance: self.active_instance().map(str::to_owned),
            model: self.new_thread_model(),
            effort: self.new_thread_effort(),
            mode: self.shown_mode(),
            switches: self
                .shown_switches()
                .into_iter()
                .map(|shown| (shown.id.to_owned(), shown.on))
                .collect(),
        }
    }

    pub(crate) fn draft_picks(&self) -> ProjectStart {
        ProjectStart {
            instance: self.pending_instance.clone(),
            model: self.pending_model.clone(),
            effort: self.pending_effort.clone(),
            mode: self.draft_mode_pick().map(str::to_owned),
            switches: self.new_thread.switches.clone(),
        }
    }

    pub(crate) fn inherited_instance<'a>(&'a self, project: Option<&'a ProjectStart>) -> Option<&'a str> {
        project
            .and_then(|p| p.instance.as_deref())
            .or(self.default_instance.as_deref())
    }

    pub(crate) fn draft_labels(
        &self,
        project: Option<&ProjectStart>,
        in_current_folder: bool,
        inherited_instance: bool,
        instance: &mut Option<String>,
        model: &mut Option<String>,
    ) {
        if (inherited_instance || instance.is_none())
            && let Some(id) = self.inherited_instance(project)
        {
            *instance = Some(id.to_owned());
        }
        if model.is_some() {
            return;
        }
        let id = instance.as_deref();
        let available = |model: &str| {
            if in_current_folder && self.active_instance() == id {
                self.inherited_model_available(model)
            } else {
                !self.model_hidden(id, model)
            }
        };
        *model = match (project, id) {
            (Some(start), Some(id)) => self
                .defaults_for(start)
                .model(id)
                .filter(|(model, source)| *source == StartSource::Project || available(model))
                .map(|(model, _)| model.to_owned()),
            (None, _) => self.last_model.clone().filter(|model| available(model)),
            _ => None,
        };
    }

    pub(crate) fn project_sources(&self) -> Option<Vec<(&str, &'static str)>> {
        let start = self.project_defaults()?;
        let source = |explicit: &Option<String>, inherited: Option<StartSource>| {
            if explicit.is_some() {
                "This draft"
            } else {
                inherited.unwrap_or(StartSource::Harness).label()
            }
        };
        let harness = start
            .instance(self.instances.as_slice())
            .map_or(StartSource::Settings, |(_, source)| source);
        let mode = self.draft_mode().map(|(_, source)| source);
        let mut sources = vec![
            ("Harness", source(&self.pending_instance, Some(harness))),
            (
                "Model",
                source(&self.pending_model, self.project_model().map(|(_, s)| s)),
            ),
            (
                "Effort",
                source(&self.pending_effort, self.project_effort().map(|(_, s)| s)),
            ),
            (
                "Mode",
                self.shown_access_source()
                    .unwrap_or_else(|| source(&self.pending_mode, mode)),
            ),
        ];
        let defaults = self
            .active_instance()
            .map_or_default(|id| start.switches(id, self.shown_model().as_deref()));
        sources.extend(self.shown_switches().into_iter().filter_map(|shown| {
            let source = if self.new_thread.switches.contains_key(shown.id) {
                "This draft"
            } else {
                defaults.get(shown.id)?.1.label()
            };
            Some((shown.name, source))
        }));
        Some(sources)
    }

    pub(crate) fn setup_modes(&self) -> String {
        let empty = ProjectStart::default();
        let start = self.project_defaults().unwrap_or_else(|| self.defaults_for(&empty));
        start.setup_modes(
            self.instances.as_slice(),
            self.active_instance().zip(self.pending_mode()),
            |id| self.instance_offers.get(id),
        )
    }

    fn draft_mode(&self) -> Option<(&str, StartSource)> {
        let id = self.active_instance()?;
        let Some(instance) = self.instances.iter().find(|i| i.config.id == id) else {
            if let Some(start) = self.project_defaults()
                && let Some(mode) = start.project.mode_for(id, start.default_instance)
            {
                return Some((mode, StartSource::Project));
            }
            if let Some(mode) = self.new_thread.settings.remembered_modes.get(id) {
                return Some((mode, StartSource::Remembered));
            }
            if self.default_instance.as_deref() == Some(id)
                && let Some(mode) = self
                    .default_mode()
                    .filter(|mode| crowbar_protocol::lever::starting_mode(mode))
            {
                let settings = &self.new_thread.settings;
                let source = if settings.mode.as_deref().is_some_and(|m| STARTING_MODES.contains(&m))
                    || settings.access_for(id).is_some()
                {
                    StartSource::Settings
                } else if STARTING_MODES.contains(&mode) {
                    StartSource::BuiltIn
                } else {
                    return None;
                };
                return Some((mode, source));
            }
            return None;
        };
        let configured = self.instance_offers.get(id).and_then(Offer::configured_mode);
        if let Some(start) = self.project_defaults() {
            return Some(start.mode(&instance.config, None, configured));
        }
        Some(self.new_thread.settings.mode_in(&instance.config, configured))
    }

    pub(crate) fn awaiting_instance_access(&self) -> bool {
        if self.thread.is_some() || self.in_side() || self.instances.known() || self.active_instance().is_none() {
            return false;
        }
        if let Some(mode) = self.pending_mode() {
            return is_auto_mode(mode);
        }
        self.draft_mode()
            .is_none_or(|(_, source)| source == StartSource::Project)
    }

    pub(super) fn project_mode(&self) -> Option<&str> {
        self.draft_mode()
            .filter(|(_, source)| *source == StartSource::Project)
            .map(|(mode, _)| mode)
    }

    pub(crate) fn default_mode(&self) -> Option<&str> {
        self.default_mode.as_deref()
    }

    pub(crate) fn starting_choice(&self) -> &str {
        self.new_thread.settings.start_mode(None)
    }

    pub(super) fn project_mode_allowed(&self, mode: &str) -> bool {
        let Some(id) = self.active_instance() else { return false };
        let instance = self.instances.iter().find(|i| i.config.id == id).map(|i| &i.config);
        let baseline = self.instance_offers.get(id).and_then(Offer::starting_access);
        self.new_thread.settings.permits_project_mode(instance, baseline, mode)
    }

    pub(crate) fn needs_access_choice(&self, conversation_draft: bool) -> bool {
        match self.shown_mode().as_deref() {
            Some(mode) => mode == crowbar_protocol::lever::CHOOSE_ACCESS,
            None => self.thread.is_none() && (conversation_draft || self.configured_access(self.active_instance())),
        }
    }

    fn configured_mode(&self) -> Option<(&str, Option<AccessSource>)> {
        let instance = self.active_instance()?;
        if !self.offer_known || self.offer_instance.as_deref() != Some(instance) {
            self.draft_project()?;
            return self.pending_mode().or_else(|| self.project_mode()).map(|id| (id, None));
        }
        let (id, origin) = self
            .pending_mode()
            .map_or_else(|| self.draft_mode(), |id| Some((id, StartSource::Settings)))?;
        let Some(mode) = self.modes.iter().find(|mode| mode.id == id) else {
            return (is_auto_mode(id) && self.auto_unavailable().is_some()).then_some((id, None));
        };
        let source = self
            .instance_offers
            .get(instance)
            .filter(|_| origin == StartSource::Harness)
            .and_then(|offer| offer.access_source);
        Some((&mode.id, source))
    }

    pub(crate) fn access_source(&self) -> Option<AccessSource> {
        if self.thread.is_some() {
            return self.thread_instance.access_source;
        }
        if !self.configured_access(self.active_instance()) {
            return None;
        }
        self.configured_mode()?.1
    }

    pub(crate) fn shown_access_source(&self) -> Option<&'static str> {
        self.access_source().map(AccessSource::label)
    }

    pub(crate) fn shown_mode_name(&self, id: &str) -> String {
        let mut name = crowbar_protocol::lever::mode_name(id, &self.modes);
        if let Some(source) = self.shown_access_source() {
            name.push_str(" · ");
            name.push_str(source);
        }
        name
    }

    pub(crate) fn auto_unavailable(&self) -> Option<&'static str> {
        if self
            .pending_mode()
            .is_some_and(|mode| is_auto_mode(mode) && !self.permits_mode(mode))
        {
            return Some(crowbar_protocol::lever::HARNESS_WITHOUT_AUTO);
        }
        if !self.offer_known || self.offer_instance.as_deref() != self.active_instance() {
            return None;
        }
        if !self.modes.is_empty() && !self.modes.iter().any(|mode| is_auto_mode(&mode.id)) {
            return Some(crowbar_protocol::lever::HARNESS_WITHOUT_AUTO);
        }
        let selected = self.shown_model()?;
        self.active_models()?
            .iter()
            .any(|model| model.id == selected && model.auto_unavailable)
            .then_some(crowbar_protocol::lever::MODEL_WITHOUT_AUTO)
    }

    fn remembered_mode(&self) -> Option<&str> {
        if self.thread.is_some() || self.pending_mode().is_some() || self.project_mode().is_some() {
            return None;
        }
        self.new_thread
            .settings
            .remembered_modes
            .get(self.active_instance()?)
            .map(String::as_str)
    }

    pub(crate) fn access_problem(&self) -> Option<&'static str> {
        if self.selected_mode().as_deref().is_some_and(is_auto_mode) {
            return self.auto_unavailable();
        }
        let mode = self.remembered_mode()?;
        (!self.permits_mode(mode)
            || self.offer_known
                && self.offer_instance.as_deref() == self.active_instance()
                && !self.modes.is_empty()
                && !self.modes.iter().any(|offered| offered.id == mode))
        .then_some("Choose access. This harness no longer offers the remembered mode.")
    }

    pub(crate) fn remember_instance(&self) -> Option<&str> {
        if self.mode_locked()
            || !self.selected_mode().as_deref().is_some_and(is_auto_mode)
            || self.auto_unavailable().is_none()
        {
            return None;
        }
        self.active_instance()
    }

    pub(crate) fn remembered_choice(&self, mode: &str) -> Option<&str> {
        self.remember_instance().filter(|_| self.picker_modes().contains(&mode))
    }

    pub(crate) fn shown_mode(&self) -> Option<String> {
        if self.access_problem().is_some() {
            return Some(crowbar_protocol::lever::CHOOSE_ACCESS.to_owned());
        }
        self.selected_mode()
    }

    fn selected_mode(&self) -> Option<String> {
        if self.thread.is_some() {
            self.mode.clone()
        } else if self.awaiting_instance_access() {
            None
        } else if self.configured_access(self.active_instance()) {
            self.configured_mode().map(|(mode, _)| mode.to_owned())
        } else {
            self.pending_mode()
                .or_else(|| self.draft_mode().map(|(id, _)| id))
                .or_else(|| {
                    self.default_mode()
                        .filter(|id| self.active_instance().is_none() && STARTING_MODES.contains(id))
                })
                .map(str::to_owned)
        }
    }

    /// The Model the drawer shows.
    pub(crate) fn shown_model(&self) -> Option<String> {
        if self.thread.is_some() {
            return self.model.clone().or_else(|| self.default_model.clone());
        }
        self.new_thread_model().or_else(|| self.default_model.clone())
    }

    pub(super) fn hidden_project_model(&self) -> Option<(String, String)> {
        let project = self.draft_project()?;
        let target = self.inherited_instance(Some(&project.start))?;
        let model = project.start.model.as_ref()?;
        self.model_hidden(Some(target), model)
            .then(|| (target.to_owned(), model.clone()))
    }

    pub(super) fn filter_project_offer(&mut self, offer: &mut Offer, hidden: Option<(String, String)>) {
        if let Some((id, model)) = hidden
            && offer.instance.as_ref() == Some(&id)
            && let Some(instance) = self.instances.iter().find(|i| i.config.id == id)
        {
            self.new_thread.checked_hidden = offer.models.iter().find(|m| m.id == model).map(|m| {
                self.model_names.insert(model.clone(), m.label().to_string());
                (id, model)
            });
            offer.models.retain(|m| !instance.config.models.hidden.contains(&m.id));
        }
    }

    pub(super) fn confirmed_hidden_model(&self) -> Option<&str> {
        let (instance, model) = self.new_thread.checked_hidden.as_ref()?;
        (self.active_instance() == Some(instance.as_str()) && self.draft_project()?.start.model.as_ref() == Some(model))
            .then_some(model.as_str())
    }

    fn model_hidden(&self, instance: Option<&str>, model: &str) -> bool {
        self.instances
            .iter()
            .any(|i| Some(i.config.id.as_str()) == instance && i.config.models.hidden.iter().any(|id| id == model))
    }

    fn inherited_model_available(&self, model: &str) -> bool {
        !self.model_hidden(self.active_instance(), model)
            && (!self.offer_known || (!self.offer_unsupported && self.models.iter().any(|m| m.id == model)))
    }

    fn project_model(&self) -> Option<(&str, StartSource)> {
        self.project_defaults()?
            .model(self.active_instance()?)
            .filter(|(model, source)| *source == StartSource::Project || self.inherited_model_available(model))
    }

    /// The Model a new thread's first message asks for, if any.
    pub(crate) fn new_thread_model(&self) -> Option<String> {
        self.pending_model.clone().or_else(|| {
            if self.new_thread.project.is_some() {
                return self.project_model().map(|(id, _)| id.to_owned());
            }
            self.last_model
                .clone()
                .filter(|model| self.inherited_model_available(model))
        })
    }

    /// The effort the drawer shows.
    pub(crate) fn shown_effort(&self) -> Option<String> {
        if self.thread.is_some() {
            return self.effort.clone();
        }
        self.new_thread_effort()
    }

    fn project_effort(&self) -> Option<(&str, StartSource)> {
        let model = self.shown_model();
        self.project_defaults()?
            .effort(self.active_instance()?, model.as_deref())
            .filter(|(effort, source)| {
                if *source == StartSource::Project {
                    return true;
                }
                let Some(id) = model.as_deref() else {
                    return !self.offer_known;
                };
                self.efforts_for(id)
                    .is_none_or(|levels| levels.iter().any(|level| level.id == *effort))
            })
    }

    /// The effort a new thread's first message asks for, if any.
    pub(crate) fn new_thread_effort(&self) -> Option<String> {
        self.pending_effort.clone().or_else(|| {
            if self.new_thread.project.is_some() {
                return self.project_effort().map(|(id, _)| id.to_owned());
            }
            let model = self.new_thread_model()?;
            self.last_effort.clone().filter(|effort| {
                self.last_model.as_deref() == Some(model.as_str())
                    && self
                        .efforts_for(&model)
                        .is_none_or(|levels| levels.iter().any(|level| level.id == *effort))
            })
        })
    }

    /// The Model's catalog or saved name, falling back to a readable ID.
    pub(crate) fn model_label_for(&self, instance: Option<&str>, id: &str) -> String {
        self.offered_model_label(instance, id)
            .unwrap_or_else(|| model_id_label(id))
    }

    /// The Model name for the drawer's active harness.
    pub(crate) fn model_label(&self, id: &str) -> String {
        self.model_label_for(self.active_instance(), id)
    }

    pub(super) fn remember_model_names(&mut self, offer: &Offer) {
        for model in &offer.models {
            if !model.name.trim().is_empty() {
                self.model_names.insert(model.id.clone(), model.name.clone());
                if let Some((_, bare)) = model.id.split_once('/')
                    && bare.contains('-')
                    && !bare.contains('/')
                    && bare.bytes().any(|b| b.is_ascii_digit())
                    && model.name.to_ascii_lowercase().replace([' ', '.'], "-") == bare
                {
                    self.model_names
                        .entry(bare.to_string())
                        .or_insert_with(|| model.name.clone());
                }
            }
        }
    }

    /// The name of an effort level of a Model.
    pub(crate) fn effort_label(&self, model: Option<&str>, id: &str) -> String {
        if let Some(level) = model
            .and_then(|m| self.efforts_for(m))
            .and_then(|levels| levels.iter().find(|l| l.id == id))
            .filter(|level| !level.name.trim().is_empty())
        {
            return level.name.clone();
        }
        let mut chars = id.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        }
    }

    pub(crate) fn modes(&self) -> &[ModeInfo] {
        &self.modes
    }

    pub(crate) fn modes_loading(&self) -> bool {
        self.modes_loading
    }

    pub(crate) fn last_model(&self) -> Option<&str> {
        self.last_model.as_deref()
    }

    pub(crate) fn last_effort(&self) -> Option<&str> {
        self.last_effort.as_deref()
    }

    pub(crate) fn steering(&self) -> bool {
        self.steering
    }

    /// Whether the harness's Model/mode offer failed or is still empty.
    pub(crate) fn offer_incomplete(&self) -> bool {
        self.modes_error.is_some() || self.models.is_empty() || self.modes.is_empty()
    }

    /// Whether Lever has reported the effort levels for `(instance, model)`.
    pub(crate) fn has_efforts_for_instance(&self, instance: Option<&str>, model: &str) -> bool {
        self.efforts_for_instance(instance, model).is_some()
    }

    /// The effort levels Lever reported for `(instance, model)`, if known.
    pub(crate) fn efforts_for_instance(&self, instance: Option<&str>, model: &str) -> Option<&[EffortInfo]> {
        if let Some(inst) = instance
            && let Some(levels) = self.efforts.get(&(Some(inst.to_string()), model.to_string()))
        {
            return Some(levels.as_slice());
        }
        self.efforts.get(&(None, model.to_string())).map(Vec::as_slice)
    }

    /// Whether Lever has reported the effort levels for `model` on the active instance.
    pub(crate) fn has_efforts_for(&self, model: &str) -> bool {
        self.has_efforts_for_instance(self.active_instance(), model)
    }

    /// The effort levels Lever reported for `model` on the active instance, if known.
    pub(crate) fn efforts_for(&self, model: &str) -> Option<&[EffortInfo]> {
        self.efforts_for_instance(self.active_instance(), model)
    }

    /// The harness's commands for the drawer's thread.
    pub(crate) fn harness_commands(&self) -> &[CommandInfo] {
        self.thread_commands.as_deref().unwrap_or(&self.commands)
    }

    pub(super) fn apply_draft_offer(&mut self, instance: &str, model: Option<&str>, switched: bool, keep_mode: bool) {
        if let Some(offer) = self.instance_offers.get(instance).cloned() {
            self.offer_instance = Some(instance.to_string());
            self.models = offer.models;
            self.modes = offer.modes;
            if !keep_mode
                && model.is_some()
                && !self.modes.is_empty()
                && self
                    .pending_mode
                    .as_deref()
                    .is_some_and(|m| !is_auto_mode(m) && !self.modes.iter().any(|o| o.id == m))
            {
                self.pending_mode = None;
            }
            self.default_model = offer.default_model;
            self.steering = offer.steering;
            self.offer_known = true;
            self.offer_unsupported = !offer.supported;
        } else if switched {
            self.modes.clear();
            self.offer_known = false;
        }
        if switched {
            self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
        }
        let Some(model) = model else {
            return;
        };
        if switched || self.last_model.as_deref() != Some(model) {
            self.last_effort = None;
        }
        if switched || self.pending_model.as_deref() != Some(model) {
            self.pending_effort = None;
            self.new_thread.switches.clear();
        }
        self.last_model = Some(model.to_string());
        self.pending_model = Some(model.to_string());
    }

    /// The person picked a Model for the thread.
    pub(crate) fn pick_model(&mut self, model: &str) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if self.last_model.as_deref() != Some(model) {
            self.last_effort = None;
        }
        self.last_model = Some(model.to_string());
        match &self.thread {
            Some(thread) => SettingPick::SetThread {
                thread: thread.clone(),
                instance: None,
                value: model.to_string(),
            },
            None => {
                if self.pending_model.as_deref() != Some(model) {
                    self.pending_effort = None;
                    self.new_thread.switches.clear();
                }
                self.pending_model = Some(model.to_string());
                SettingPick::Pending
            }
        }
    }

    /// The person picked an effort for the thread, one of its Model's.
    pub(crate) fn pick_effort(&mut self, effort: &str) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if let Some(model) = self.shown_model() {
            if self.last_model.as_deref() != Some(model.as_str()) {
                self.last_model = Some(model);
            }
            self.last_effort = Some(effort.to_string());
        }
        match &self.thread {
            Some(thread) => SettingPick::SetThread {
                thread: thread.clone(),
                instance: None,
                value: effort.to_string(),
            },
            None => {
                self.pending_model = self.shown_model();
                self.pending_effort = Some(effort.to_string());
                SettingPick::Pending
            }
        }
    }

    pub(crate) fn pick_switch(&mut self, id: &str, on: bool) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if let Some(thread) = &self.thread {
            return SettingPick::SetThread {
                thread: thread.clone(),
                instance: None,
                value: id.to_string(),
            };
        }
        self.pending_model = self.shown_model();
        self.new_thread.switches.insert(id.to_string(), on);
        SettingPick::Pending
    }

    fn active_models(&self) -> Option<&[ModelInfo]> {
        self.active_instance()
            .map_or(Some(self.models.as_slice()), |id| self.offer_models(id))
    }

    fn offered_switches(&self) -> Option<&[SwitchInfo]> {
        let model = self.shown_model()?;
        self.active_models()?
            .iter()
            .find(|offered| offered.id == model)?
            .switches
            .as_deref()
    }

    fn unlisted_switch<'a>(&'a self, id: &'a str) -> ShownSwitch<'a> {
        let models = self.active_models().unwrap_or_default();
        let mut others = models.iter().flat_map(|model| model.switches.iter().flatten());
        ShownSwitch {
            id,
            name: others.find(|other| other.id == id).map_or(id, SwitchInfo::label),
            description: UNLISTED_SWITCH,
            on: true,
            listed: false,
        }
    }

    pub(crate) fn shown_switches(&self) -> Vec<ShownSwitch<'_>> {
        static NO_PROJECT: ProjectStart = ProjectStart {
            instance: None,
            model: None,
            effort: None,
            mode: None,
            switches: Switches::new(),
        };
        let start = self.defaults_for(self.draft_project().map_or(&NO_PROJECT, |project| &project.start));
        let defaults = self
            .active_instance()
            .filter(|_| self.thread.is_none())
            .map_or_default(|id| start.switches(id, self.shown_model().as_deref()));
        let mut chosen: BTreeMap<&str, bool> = defaults.into_iter().map(|(id, (on, _))| (id, on)).collect();
        let own = if self.thread.is_some() {
            &self.thread_instance.switches
        } else {
            &self.new_thread.switches
        };
        chosen.extend(own.iter().map(|(id, on)| (id.as_str(), *on)));
        let offered = self.offered_switches();
        let mut shown: Vec<_> = offered
            .unwrap_or_default()
            .iter()
            .map(|offered| ShownSwitch {
                id: &offered.id,
                name: offered.label(),
                description: &offered.description,
                on: chosen.remove(offered.id.as_str()).unwrap_or_default(),
                listed: true,
            })
            .collect();
        if self.thread.is_some() || offered.is_none() {
            let unlisted = chosen.into_iter().filter(|(_, on)| *on);
            shown.extend(unlisted.map(|(id, _)| self.unlisted_switch(id)));
        }
        shown
    }

    pub(crate) fn switches_on(&self) -> impl Iterator<Item = &str> {
        self.shown_switches()
            .into_iter()
            .filter(|shown| shown.on)
            .map(|shown| shown.name)
    }

    pub(crate) fn switches_to_send(&self) -> Switches {
        let offered = self.offered_switches();
        let mut switches = self.new_thread.switches.clone();
        switches.retain(|id, _| offered.is_none_or(|offered| offered.iter().any(|each| each.id == *id)));
        switches
    }

    pub(crate) fn in_side(&self) -> bool {
        self.thread_instance.side.is_some() || self.thread_instance.side_draft.is_some()
    }

    pub(crate) fn beside_a_parent(&self) -> bool {
        let place = &self.thread_instance;
        place.side_draft.is_some() || place.side.as_ref().is_some_and(|side| !side.independent)
    }

    pub(crate) fn takes_text_only(&self) -> bool {
        self.thread_instance.side_draft.is_some()
    }

    pub(crate) fn can_make_project(&self) -> bool {
        !self.mode_locked() && !self.in_side()
    }

    pub(crate) fn thread_options_available(&self) -> bool {
        !self.loading
            && !self.thread_instance.awaiting_history
            && self.thread_instance.parent.is_none()
            && self.thread_instance.side_draft.is_none()
    }

    /// The thread's mode, Model, and effort cannot change now.
    pub(crate) fn mode_locked(&self) -> bool {
        let turn_works =
            Turn::working_in(&self.turns).is_some() || self.turns.is_empty() && self.thread_mark == Mark::Working;
        !self.connected
            || self.no_harness
            || self.sending.waits_from(self.thread.as_deref())
            || turn_works
            || !self.thread_options_available()
    }

    /// A list needs what the harness offers: ask Lever for its Models and modes.
    pub(crate) fn ask_offer(&mut self) -> bool {
        if !self.connected || self.no_harness {
            return false;
        }
        self.modes_loading = true;
        self.modes_error = None;
        true
    }

    /// The person picked a mode for the thread.
    pub(crate) fn pick_mode(&mut self, mode: &str) -> ModePick {
        if self.mode_locked()
            || !self.permits_mode(mode)
            || is_auto_mode(mode) && self.auto_unavailable().is_some()
            || self.access_problem().is_some() && !self.picker_modes().contains(&mode)
        {
            return ModePick::Refused;
        }
        match &self.thread {
            Some(thread) => ModePick::SetThread {
                thread: thread.clone(),
                mode: mode.to_string(),
            },
            None => {
                self.pending_mode = Some(mode.to_string());
                ModePick::Pending
            }
        }
    }

    /// The person answered a request.
    pub(crate) fn active_instance(&self) -> Option<&str> {
        if self.thread.is_some() {
            self.thread_instance.as_deref()
        } else {
            self.pending_instance
                .as_deref()
                .or_else(|| self.inherited_instance(self.draft_project().map(|p| &p.start)))
                .or(self.new_thread.offline_instance.as_deref())
        }
    }

    /// The harness instance to save with a new-thread pick: the active
    /// instance, or the one that supplied the current offer.
    pub(crate) fn last_pick_instance(&self) -> Option<&str> {
        self.active_instance().or(self.offer_instance.as_deref())
    }

    /// Whether Lever's Model/mode offer for `instance` is cached.
    pub(crate) fn has_instance_offer(&self, instance: &str) -> bool {
        self.instance_offers.contains_key(instance)
    }

    pub(crate) fn active_offer_loaded_before(&self) -> bool {
        self.offer_instance.is_some() && self.offer_instance.as_deref() == self.active_instance()
    }

    pub(crate) fn offer_modes(&self, target: &str) -> Option<&[ModeInfo]> {
        self.instance_offers
            .get(target)
            .map(|offer| offer.modes.as_slice())
            .or_else(|| {
                (self.offer_known && self.offer_instance.as_deref() == Some(target)).then_some(self.modes.as_slice())
            })
    }

    pub(crate) fn offered_model_label(&self, instance: Option<&str>, id: &str) -> Option<String> {
        let named = |models: &[ModelInfo]| models.iter().find(|m| m.id == id).map(|m| m.label().to_string());
        instance
            .and_then(|inst| self.instance_offers.get(inst))
            .and_then(|offer| named(&offer.models))
            .or_else(|| {
                let instance = self.instances.iter().find(|i| Some(i.config.id.as_str()) == instance)?;
                instance
                    .config
                    .models
                    .added
                    .iter()
                    .find(|model| model.id == id && !model.name.trim().is_empty())
                    .map(|model| model.name.clone())
            })
            .or_else(|| named(&self.models))
            .or_else(|| self.model_names.get(id).cloned())
    }

    /// The harnesses on the Model picker's rail: each that is on, and the
    /// thread's own though it is off.
    pub(crate) fn picker_instances(&self) -> Vec<&HarnessInstanceStatus> {
        let own = self.thread.as_ref().and(self.thread_instance.as_deref());
        self.instances
            .iter()
            .filter(|inst| {
                let own = own == Some(inst.config.id.as_str());
                own || inst.config.enabled && !self.beside_a_parent()
            })
            .collect()
    }

    /// Whether the picker lists `instance`'s Models for the person to pick
    /// from. Idle threads can browse and move to any enabled instance; working
    /// threads stay locked to their own instance.
    pub(crate) fn picker_offers(&self, instance: &str) -> bool {
        if self.thread.is_none() {
            return true;
        }
        if self.mode_locked() {
            return self.thread_instance.as_deref() == Some(instance);
        }
        self.instances
            .iter()
            .find(|inst| inst.config.id == instance)
            .map_or(self.thread_instance.as_deref() == Some(instance), |inst| {
                inst.config.enabled && inst.state != InstanceState::Off
            })
    }

    /// The harness whose providers and Models the picker lists: the one
    /// the person turned to on the rail, else the thread's when enabled, else
    /// the first runnable enabled instance, else the first on the rail.
    pub(crate) fn picker_instance(&self, turned_to: Option<&str>) -> Option<&HarnessInstanceStatus> {
        let rail: Vec<_> = self
            .picker_instances()
            .into_iter()
            .filter(|inst| self.picker_offers(&inst.config.id))
            .collect();
        let by_id = |id: &str| rail.iter().copied().find(|inst| inst.config.id == id);
        turned_to
            .and_then(by_id)
            .or_else(|| self.active_instance().and_then(by_id))
            .or_else(|| {
                rail.iter().copied().find(|inst| {
                    matches!(
                        inst.state.for_work(inst.config.kind),
                        InstanceState::SignedIn | InstanceState::Ready
                    )
                })
            })
            .or_else(|| rail.first().copied())
    }

    /// What `instance` offers, once Lever has said: its own offer, or the
    /// drawer's where that is the instance the drawer is on.
    pub(crate) fn offer_models(&self, instance: &str) -> Option<&[ModelInfo]> {
        if let Some(offer) = self.instance_offers.get(instance) {
            return Some(offer.models.as_slice());
        }
        let shown = self.offer_instance.as_deref().or(self.active_instance());
        ((self.offer_known || !self.models.is_empty()) && shown == Some(instance)).then_some(self.models.as_slice())
    }

    fn recompute_default_instance(&mut self) {
        let is_enabled =
            |id: &str| self.enabled_instance_ids.is_empty() || self.enabled_instance_ids.iter().any(|e| e == id);
        self.default_instance = self
            .new_thread
            .settings
            .instance
            .as_deref()
            .filter(|id| is_enabled(id))
            .map(str::to_string)
            .or_else(|| {
                self.server_last_pick
                    .instance
                    .as_deref()
                    .filter(|id| is_enabled(id))
                    .map(str::to_string)
            })
            .or_else(|| self.enabled_instance_ids.first().cloned());
    }

    pub(crate) fn forget_folder_catalog(&mut self) {
        self.new_thread.checked_hidden = None;
        self.instance_offers.clear();
        self.offer_instance = None;
        self.offer_known = false;
        self.offer_unsupported = false;
        self.models.clear();
        self.default_model = None;
        self.modes.clear();
        self.modes_loading = false;
        self.modes_error = None;
        self.efforts.clear();
        self.commands.clear();
        self.thread_commands = None;
        self.steering = false;
        self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
    }

    pub(super) fn refresh_instance_catalog(&mut self, next: &str, switched: bool) {
        if !switched && self.offer_instance.as_deref().is_none_or(|id| id == next) {
            return;
        }
        self.commands.clear();
        self.thread_commands = None;
        self.modes_loading = false;
        self.modes_error = None;
        if let Some(offer) = self.instance_offers.get(next).cloned() {
            self.offer_instance = Some(next.to_string());
            self.models = offer.models;
            self.modes = offer.modes;
            self.default_model = offer.default_model;
            self.steering = offer.steering;
            self.offer_known = true;
            self.offer_unsupported = !offer.supported;
        } else {
            self.offer_known = false;
            self.offer_unsupported = false;
            self.offer_instance = None;
            self.models.clear();
            self.modes.clear();
            self.default_model = None;
        }
        self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
    }

    pub(super) fn apply_new_thread_defaults(
        &mut self,
        new_thread: &NewThreadStart,
        last_pick: &LastPick,
        effective_mode: Option<String>,
    ) -> bool {
        let previous = (self.draft_project().is_some() && !self.sending.waits_from(self.thread.as_deref()))
            .then(|| self.resolved_start());
        let previous_instance = self.default_instance.clone();
        let defaults_changed = self.new_thread.settings != *new_thread || self.server_last_pick != *last_pick;
        if defaults_changed {
            self.update_starting_picks(new_thread, last_pick);
            self.new_thread.settings.clone_from(new_thread);
            self.server_last_pick.clone_from(last_pick);
        }
        if effective_mode.is_some() {
            self.default_mode = effective_mode;
        }
        self.recompute_default_instance();
        if previous.is_some_and(|before| before != self.resolved_start()) {
            self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
            self.modes_loading = false;
        }
        defaults_changed || previous_instance != self.default_instance
    }

    fn update_starting_picks(&mut self, new_thread: &NewThreadStart, last_pick: &LastPick) {
        if new_thread.mode.is_some() {
            self.default_mode.clone_from(&new_thread.mode);
        } else if self.new_thread.settings.mode.is_some() || !self.new_thread.settings.remembered_modes.is_empty() {
            self.default_mode = Some("auto".to_string());
        }
        let last_pick_matches_start = new_thread.instance.is_none() || new_thread.instance == last_pick.instance;
        if new_thread.model.is_some() {
            self.last_model.clone_from(&new_thread.model);
            self.last_effort.clone_from(&new_thread.effort);
        } else if last_pick_matches_start && last_pick.model.is_some() {
            self.last_model.clone_from(&last_pick.model);
            self.last_effort.clone_from(&last_pick.effort);
        } else if self.new_thread.settings.model.is_some()
            || self.server_last_pick.model.is_some()
            || !last_pick_matches_start
        {
            self.last_model = None;
            self.last_effort = None;
        }
    }

    /// Mirrors Lever's `models_chosen()` rule on `Event::Instances` until `Status`/`Offer` arrives.
    pub(super) fn compute_models_chosen_from_instances(&self) -> bool {
        for inst in self.instances.iter().filter(|i| i.config.enabled) {
            if let Some(offer) = self.instance_offers.get(&inst.config.id) {
                if !offer.supported || !offer.models.is_empty() || !inst.config.models.added.is_empty() {
                    return true;
                }
                continue;
            }
            if inst.config.kind.supports_free_hosted_models() && inst.config.free_hosted_models {
                return true;
            }
            if !inst.config.models.added.is_empty()
                && !matches!(
                    inst.state,
                    InstanceState::NotInstalled
                        | InstanceState::Locked
                        | InstanceState::UnsupportedVersion
                        | InstanceState::Off
                )
            {
                return true;
            }
            if matches!(
                inst.state.for_work(inst.config.kind),
                InstanceState::Ready | InstanceState::SignedIn
            ) {
                return true;
            }
        }
        false
    }
}
