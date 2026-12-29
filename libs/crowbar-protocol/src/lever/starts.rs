use super::access::{AccessMode, CONFIGURED_ACCESS};
use super::harness::{
    HarnessInstanceConfig, HarnessInstanceStatus, InstancesSnapshot, LastPick, NewThreadStart, Offer, STARTING_MODES,
    Switches,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectStart {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Switches::is_empty")]
    pub switches: Switches,
}

impl ProjectStart {
    pub fn is_empty(&self) -> bool {
        self.instance.is_none()
            && self.model.is_none()
            && self.effort.is_none()
            && self.mode.is_none()
            && self.switches.is_empty()
    }

    pub fn for_send(mut self, default_instance: Option<&str>) -> Self {
        if self.instance.is_none() && !self.is_empty() {
            self.instance = default_instance.map(str::to_owned);
        }
        self
    }

    pub fn applies_to(&self, instance: &str, default_instance: Option<&str>) -> bool {
        self.instance.as_deref().or(default_instance) == Some(instance)
    }

    pub fn mode_for(&self, instance: &str, default_instance: Option<&str>) -> Option<&str> {
        self.mode
            .as_deref()
            .filter(|_| self.applies_to(instance, default_instance))
    }
}

macro_rules! sent_with_switches_beside {
    ($module:ident, $start:tt, $switches:tt) => {
        pub(super) mod $module {
            use super::{ProjectStart, Switches};
            use serde::{Deserialize, Deserializer, Serialize, Serializer};

            #[derive(Serialize, Deserialize)]
            struct Sent {
                #[serde(rename = $start, default, skip_serializing_if = "ProjectStart::is_empty")]
                start: ProjectStart,
                #[serde(rename = $switches, default, skip_serializing_if = "Switches::is_empty")]
                switches: Switches,
            }

            pub(in super::super) fn serialize<S: Serializer>(start: &ProjectStart, to: S) -> Result<S::Ok, S::Error> {
                let mut start = start.clone();
                let switches = std::mem::take(&mut start.switches);
                Sent { start, switches }.serialize(to)
            }

            pub(in super::super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<ProjectStart, D::Error> {
                let Sent { mut start, switches } = Sent::deserialize(from)?;
                start.switches.extend(switches);
                Ok(start)
            }
        }
    };
}

sent_with_switches_beside!(summary_start, "start", "start_switches");
sent_with_switches_beside!(offer_start, "project_start", "project_start_switches");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetProjectStart {
    pub project: String,
    pub expected: ProjectStart,
    pub start: ProjectStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartSource {
    Thread,
    Project,
    Remembered,
    Settings,
    BuiltIn,
    LastPick,
    Harness,
}

impl StartSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Thread => "This draft",
            Self::Project => "This project",
            Self::Remembered => "Remembered for this harness",
            Self::BuiltIn => "Built-in default",
            Self::Settings => "Lever Settings",
            Self::LastPick => "Lever Settings · Last picked",
            Self::Harness => "Harness default in this folder",
        }
    }
}

#[derive(Clone, Copy)]
pub struct StartDefaults<'a> {
    pub project: &'a ProjectStart,
    pub settings: &'a NewThreadStart,
    pub last: &'a LastPick,
    pub default_instance: Option<&'a str>,
}

impl<'a> StartDefaults<'a> {
    pub fn instance(self, instances: &'a [HarnessInstanceStatus]) -> Option<(&'a str, StartSource)> {
        if let Some(id) = self.project.instance.as_deref() {
            return Some((id, StartSource::Project));
        }
        default_instance(self.settings, self.last, instances)
    }

    pub fn mode(
        self,
        instance: &HarnessInstanceConfig,
        picked: Option<&'a str>,
        configured: Option<&'a str>,
    ) -> (&'a str, StartSource) {
        if let Some(mode) = picked {
            return (mode, StartSource::Thread);
        }
        if let Some(mode) = self.project.mode_for(&instance.id, self.default_instance) {
            return (instance.kind.starting_mode(mode), StartSource::Project);
        }
        self.settings.mode_in(instance, configured)
    }

    pub fn setup_modes(
        self,
        instances: &[HarnessInstanceStatus],
        picked: Option<(&str, &'a str)>,
        offer_for: impl Fn(&str) -> Option<&'a Offer>,
    ) -> String {
        instances
            .iter()
            .filter(|status| status.config.enabled)
            .map(|status| {
                let instance = &status.config;
                let offer = offer_for(&instance.id);
                let pick = picked.filter(|(id, _)| *id == instance.id).map(|(_, mode)| mode);
                let (mode, source) = self.mode(instance, pick, offer.and_then(Offer::configured_mode));
                let name = &instance.name;
                if mode == super::CHOOSE_ACCESS
                    || !instance.kind.permits_mode(mode)
                    || source == StartSource::Project
                        && !self.settings.permits_project_mode(
                            Some(instance),
                            offer.and_then(Offer::starting_access),
                            mode,
                        )
                {
                    return format!("Choose access for {name} before starting a thread.");
                }
                if source == StartSource::BuiltIn && instance.kind.configured_access() && offer.is_none() {
                    return format!("{name} uses config.toml when set and otherwise starts in Auto.");
                }
                format!("{name} starts in {}.", super::full_mode_name(mode))
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn model_in(self, instance: &str, offer: Option<&'a Offer>) -> Option<(&'a str, StartSource)> {
        let inherited = self.model(instance);
        let Some(offer) = offer.filter(|o| o.instance.as_deref() == Some(instance)) else {
            return inherited;
        };
        if let Some((id, source)) = inherited
            && (source == StartSource::Project || offer.models.iter().any(|m| m.id == id))
        {
            return Some((id, source));
        }
        offer
            .default_model
            .as_deref()
            .map(|model| (model, StartSource::Harness))
    }

    pub fn model(self, instance: &str) -> Option<(&'a str, StartSource)> {
        if self.project.applies_to(instance, self.default_instance)
            && let Some(model) = self.project.model.as_deref()
        {
            return Some((model, StartSource::Project));
        }
        if self.settings.instance.as_deref().or(self.default_instance) == Some(instance)
            && let Some(model) = self.settings.model.as_deref()
        {
            return Some((model, StartSource::Settings));
        }
        self.last
            .model
            .as_deref()
            .filter(|_| self.last.instance.as_deref() == Some(instance))
            .map(|id| (id, StartSource::LastPick))
    }

    pub fn effort(self, instance: &str, model: Option<&str>) -> Option<(&'a str, StartSource)> {
        if self.project_covers(instance, model)
            && let Some(effort) = self.project.effort.as_deref()
        {
            return Some((effort, StartSource::Project));
        }
        if self.settings_cover(instance, model)
            && let Some(effort) = self.settings.effort.as_deref()
        {
            return Some((effort, StartSource::Settings));
        }
        self.last
            .effort
            .as_deref()
            .filter(|_| {
                (self.settings.model.is_none()
                    || self.settings.instance.as_deref().or(self.default_instance) != Some(instance))
                    && self.last.instance.as_deref() == Some(instance)
                    && self.last.model.as_deref() == model
            })
            .map(|id| (id, StartSource::LastPick))
    }

    /// Each switch with a default for this Model, and where the default is
    /// set. The last pick has none.
    pub fn switches(self, instance: &str, model: Option<&str>) -> BTreeMap<&'a str, (bool, StartSource)> {
        let mut chosen = BTreeMap::new();
        for (covers, switches, source) in [
            (
                self.settings_cover(instance, model),
                &self.settings.switches,
                StartSource::Settings,
            ),
            (
                self.project_covers(instance, model),
                &self.project.switches,
                StartSource::Project,
            ),
        ] {
            if covers {
                chosen.extend(switches.iter().map(|(id, on)| (id.as_str(), (*on, source))));
            }
        }
        chosen
    }

    fn project_covers(self, instance: &str, model: Option<&str>) -> bool {
        self.project.applies_to(instance, self.default_instance)
            && (self.project.model.is_none() || self.project.model.as_deref() == model)
    }

    fn settings_cover(self, instance: &str, model: Option<&str>) -> bool {
        self.settings.instance.as_deref().or(self.default_instance) == Some(instance)
            && (self.settings.model.is_none() || self.settings.model.as_deref() == model)
    }
}

impl InstancesSnapshot {
    pub fn default_instance(&self) -> Option<&str> {
        default_instance(&self.new_thread, &self.last_pick, &self.instances).map(|(id, _)| id)
    }
}

fn default_instance<'a>(
    settings: &'a NewThreadStart,
    last: &'a LastPick,
    instances: &'a [HarnessInstanceStatus],
) -> Option<(&'a str, StartSource)> {
    let enabled = |id: &&str| instances.iter().any(|i| i.config.enabled && i.config.id == *id);
    if let Some(id) = settings.instance.as_deref().filter(enabled) {
        return Some((id, StartSource::Settings));
    }
    if let Some(id) = last.instance.as_deref().filter(enabled) {
        return Some((id, StartSource::LastPick));
    }
    instances
        .iter()
        .find(|i| i.config.enabled)
        .map(|i| (i.config.id.as_str(), StartSource::Settings))
}

impl NewThreadStart {
    pub fn chosen_mode(&self, instance: &HarnessInstanceConfig) -> Option<(&str, StartSource)> {
        if let Some(mode) = self.remembered_modes.get(&instance.id) {
            return Some((mode, StartSource::Remembered));
        }
        let mode = self.mode.as_deref()?;
        if STARTING_MODES.contains(&mode) {
            return Some((instance.kind.starting_mode(mode), StartSource::Settings));
        }
        self.access_for(&instance.id).map(|mode| (mode, StartSource::Settings))
    }

    pub fn mode_in<'a>(
        &'a self,
        instance: &HarnessInstanceConfig,
        configured: Option<&'a str>,
    ) -> (&'a str, StartSource) {
        if let Some(choice) = self.chosen_mode(instance) {
            return choice;
        }
        if instance.kind.configured_access()
            && let Some(mode) = configured
        {
            return (mode, StartSource::Harness);
        }
        (instance.kind.default_mode(), StartSource::BuiltIn)
    }

    pub fn start_mode(&self, instance: Option<&HarnessInstanceConfig>) -> &str {
        let Some(instance) = instance else {
            return self
                .mode
                .as_deref()
                .filter(|id| STARTING_MODES.contains(id))
                .unwrap_or("auto");
        };
        self.mode_in(instance, Some(CONFIGURED_ACCESS)).0
    }

    pub fn project_checks_folder(&self, instance: &HarnessInstanceConfig) -> bool {
        instance.kind.configured_access()
            && match self.chosen_mode(instance) {
                None => true,
                Some((_, StartSource::Settings)) => {
                    self.mode.as_deref().is_some_and(|id| AccessMode::parse(id).is_some())
                }
                _ => false,
            }
    }

    pub fn permits_project_mode(
        &self,
        instance: Option<&HarnessInstanceConfig>,
        baseline: Option<&str>,
        mode: &str,
    ) -> bool {
        let Some(instance) = instance else {
            return false;
        };
        let mode = instance.kind.starting_mode(mode);
        if !instance.kind.permits_mode(mode) {
            return false;
        }
        let limit = self.start_mode(Some(instance));
        if !self.project_checks_folder(instance) {
            return project_mode_fits(mode, limit);
        }
        let Some(baseline) = baseline else {
            return false;
        };
        if limit == CONFIGURED_ACCESS {
            return project_mode_fits(mode, baseline);
        }
        project_mode_fits(mode, limit) && project_mode_fits(mode, baseline)
    }
}

fn project_mode_fits(mode: &str, limit: &str) -> bool {
    let rank = |id: &str| STARTING_MODES.iter().position(|m| *m == id);
    if let Some((mode, limit)) = rank(mode).zip(rank(limit)) {
        return mode <= limit;
    }
    matches!(
        (mode, limit),
        ("ask-first" | "accept-edits", "accept-edits") | ("plan", "plan")
    ) || (mode == AccessMode::AUTO_ID && limit == "unrestricted")
        || AccessMode::parse(mode)
            .zip(AccessMode::parse(limit))
            .is_some_and(|(mode, limit)| mode.within(limit))
}

impl Offer {
    pub fn configured_mode(&self) -> Option<&str> {
        if self.requires_mode {
            return Some(super::CHOOSE_ACCESS);
        }
        self.access_source?;
        Some(&self.initial_mode()?.id)
    }

    pub fn starting_access(&self) -> Option<&str> {
        self.initial_mode()?;
        Some(self.configured_mode().unwrap_or(AccessMode::AUTO_ID))
    }
}

pub fn project_settings_page(project: &str) -> String {
    format!("projects/{project}")
}

pub fn project_settings_id(page: &str) -> Option<&str> {
    let id = page.strip_prefix("projects/")?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::super::{ProjectSummary, Reply};
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_remembered_mode_only_changes_one_instance_until_it_is_cleared() {
        let mut instance: HarnessInstanceConfig = serde_json::from_value(serde_json::json!({
            "id":"work","name":"Work","kind":"claude-code","program":"claude"
        }))
        .unwrap();
        let mut settings = NewThreadStart::default();
        settings.remembered_modes.insert("work".into(), "plan".into());
        assert_eq!(settings.start_mode(Some(&instance)), "plan");
        instance.id = "personal".into();
        assert_eq!(settings.start_mode(Some(&instance)), "auto");
        instance.id = "work".into();
        settings.remembered_modes.clear();
        assert_eq!(settings.start_mode(Some(&instance)), "auto");
        assert!(settings.is_empty());
    }

    #[test]
    fn project_picks_are_specific_to_their_harness_and_model() {
        let project = ProjectStart {
            instance: Some("work".into()),
            model: Some("writer".into()),
            effort: Some("high".into()),
            mode: Some("ask-first".into()),
            ..Default::default()
        };
        let settings = NewThreadStart {
            instance: Some("work".into()),
            model: Some("reader".into()),
            effort: Some("low".into()),
            ..Default::default()
        };
        let last = LastPick {
            instance: Some("personal".into()),
            model: Some("writer".into()),
            effort: Some("medium".into()),
        };
        let defaults = StartDefaults {
            project: &project,
            settings: &settings,
            last: &last,
            default_instance: Some("work"),
        };
        assert_eq!(defaults.model("work"), Some(("writer", StartSource::Project)));
        assert_eq!(
            defaults.effort("work", Some("writer")),
            Some(("high", StartSource::Project))
        );
        assert_eq!(
            defaults.effort("work", Some("reader")),
            Some(("low", StartSource::Settings))
        );
        assert_eq!(defaults.model("personal"), Some(("writer", StartSource::LastPick)));
        assert_eq!(defaults.model("other"), None);
        assert_eq!(defaults.effort("other", Some("writer")), None);
        assert_eq!(project.mode_for("other", defaults.default_instance), None);
        let reset = ProjectStart::default();
        assert_eq!(
            StartDefaults {
                project: &reset,
                ..defaults
            }
            .model("work"),
            Some(("reader", StartSource::Settings))
        );
    }

    fn some_switches() -> impl Strategy<Value = Switches> {
        proptest::collection::btree_map(
            prop_oneof![Just("fast".to_owned()), Just("deep".to_owned())],
            any::<bool>(),
            0..3,
        )
    }

    fn one_of(ids: [&'static str; 2]) -> impl Strategy<Value = Option<String>> {
        proptest::option::of(proptest::sample::select(ids.map(str::to_owned).to_vec()))
    }

    proptest! {
        #[test]
        fn each_switch_starts_as_the_nearest_default_that_covers_its_model(
            (project_instance, settings_instance) in (one_of(["a", "b"]), one_of(["a", "b"])),
            (project_model, settings_model) in (one_of(["m", "n"]), one_of(["m", "n"])),
            (project_switches, settings_switches) in (some_switches(), some_switches()),
            effort in one_of(["low", "high"]),
        ) {
            let project = ProjectStart {
                instance: project_instance,
                model: project_model,
                effort: effort.clone(),
                switches: project_switches,
                ..Default::default()
            };
            let settings = NewThreadStart {
                instance: settings_instance,
                model: settings_model,
                effort: effort.clone(),
                switches: settings_switches,
                ..Default::default()
            };
            let last = LastPick::default();
            let defaults = StartDefaults { project: &project, settings: &settings, last: &last, default_instance: Some("a") };
            for (instance, model) in [("a", "m"), ("a", "n"), ("b", "m"), ("b", "n")] {
                let covers = |chosen: &Option<String>, chosen_model: &Option<String>| {
                    chosen.as_deref().unwrap_or("a") == instance
                        && chosen_model.as_deref().is_none_or(|id| id == model)
                };
                let started = defaults.switches(instance, Some(model));
                for id in ["fast", "deep"] {
                    let of = |covered: bool, switches: &Switches| switches.get(id).copied().filter(|_| covered);
                    let expected = of(covers(&project.instance, &project.model), &project.switches)
                        .map(|on| (on, StartSource::Project))
                        .or_else(|| {
                            of(covers(&settings.instance, &settings.model), &settings.switches)
                                .map(|on| (on, StartSource::Settings))
                        });
                    prop_assert_eq!(started.get(id).copied(), expected);
                }
            }
        }

        #[test]
        fn saved_choices_keep_their_switches_and_older_ones_have_none(switches in some_switches()) {
            let start = NewThreadStart { model: Some("m".into()), switches: switches.clone(), ..Default::default() };
            let mut saved = serde_json::to_value(&start).unwrap();
            prop_assert_eq!(saved.get("switches").is_none(), switches.is_empty());
            prop_assert_eq!(serde_json::from_value::<NewThreadStart>(saved.clone()).unwrap(), start.clone());
            prop_assert_eq!(serde_json::from_value::<ProjectStart>(saved.clone()).unwrap().switches, switches);
            saved.as_object_mut().unwrap().remove("switches");
            let older = serde_json::from_value::<NewThreadStart>(saved).unwrap();
            prop_assert_eq!(older, NewThreadStart { switches: Switches::new(), ..start });
        }
    }

    #[test]
    fn a_client_from_before_switches_still_reads_projects_and_models_that_have_them() {
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct OlderStart {
            instance: Option<String>,
            model: Option<String>,
            effort: Option<String>,
            mode: Option<String>,
        }
        #[derive(Deserialize)]
        struct OlderProject {
            start: OlderStart,
        }
        #[derive(Deserialize)]
        struct OlderModels {
            project_start: OlderStart,
        }
        let start = ProjectStart {
            model: Some("writer".into()),
            switches: [("fast".to_owned(), true)].into(),
            ..Default::default()
        };
        let summary: ProjectSummary =
            serde_json::from_value(serde_json::json!({"id":"p","name":"Book","primary":"/b"})).unwrap();
        assert!(summary.start.is_empty());
        let summary = ProjectSummary {
            start: start.clone(),
            ..summary
        };
        let sent = serde_json::to_value(&summary).unwrap();
        assert_eq!(serde_json::from_value::<ProjectSummary>(sent.clone()).unwrap(), summary);
        let older = serde_json::from_value::<OlderProject>(sent).unwrap().start;
        assert_eq!(older.model.as_deref(), Some("writer"));
        assert!(older.instance.is_none() && older.effort.is_none() && older.mode.is_none());

        let models = Reply::Models {
            offer: Offer::default(),
            project_start: start,
        };
        let sent = serde_json::to_value(&models).unwrap();
        assert_eq!(serde_json::from_value::<Reply>(sent.clone()).unwrap(), models);
        let older = serde_json::from_value::<OlderModels>(sent).unwrap().project_start;
        assert_eq!(older.model.as_deref(), Some("writer"));
    }

    #[test]
    fn preferences_without_a_harness_follow_only_the_default_instance() {
        let project = ProjectStart {
            model: Some("writer".into()),
            effort: Some("high".into()),
            mode: Some("read-only".into()),
            ..Default::default()
        };
        let settings = NewThreadStart {
            instance: Some("desk".into()),
            ..Default::default()
        };
        let last = LastPick {
            instance: Some("other".into()),
            model: Some("reader".into()),
            effort: Some("low".into()),
        };
        let defaults = StartDefaults {
            project: &project,
            settings: &settings,
            last: &last,
            default_instance: Some("desk"),
        };
        assert_eq!(defaults.model("desk"), Some(("writer", StartSource::Project)));
        assert_eq!(
            defaults.effort("desk", Some("writer")),
            Some(("high", StartSource::Project))
        );
        assert_eq!(defaults.model("other"), Some(("reader", StartSource::LastPick)));
        assert_eq!(defaults.effort("other", Some("writer")), None);
        assert_eq!(
            defaults.effort("other", Some("reader")),
            Some(("low", StartSource::LastPick))
        );
        assert_eq!(project.mode_for("other", defaults.default_instance), None);
    }

    #[test]
    fn setup_never_advertises_a_project_mode_above_the_current_ceiling() {
        let instances: Vec<HarnessInstanceStatus> = serde_json::from_value(serde_json::json!([
            {"id":"work","kind":"opencode","name":"Work","program":"opencode","state":"ready"},
            {"id":"off","kind":"codex","name":"Off","program":"codex","state":"off","enabled":false}
        ]))
        .unwrap();
        let project = ProjectStart {
            mode: Some("auto".into()),
            ..Default::default()
        };
        let last = LastPick::default();
        for (saved, expected) in [
            ("ask-first", "Choose access for Work before starting a thread."),
            ("full-access", "Work starts in Full access."),
        ] {
            let settings = NewThreadStart {
                mode: Some(saved.into()),
                ..Default::default()
            };
            let start = StartDefaults {
                project: &project,
                settings: &settings,
                last: &last,
                default_instance: Some("work"),
            };
            assert_eq!(start.setup_modes(&instances, None, |_| None), expected);
            assert_eq!(
                start.setup_modes(&instances, Some(("work", "ask-first")), |_| None),
                "Work starts in Ask first."
            );
            for picked in ["auto", AccessMode::AUTO_ID] {
                assert_eq!(
                    start.setup_modes(&instances, Some(("work", picked)), |_| None),
                    "Choose access for Work before starting a thread."
                );
            }
        }
    }

    #[test]
    fn each_harness_uses_the_first_applicable_choice_for_every_combination_of_sources() {
        use super::super::harness::HarnessKind;
        assert_eq!(AccessMode::AUTO.id(), AccessMode::AUTO_ID);
        for (kind, built_in, ask, auto, full) in [
            (
                HarnessKind::OpenCode,
                "full-access",
                "ask-first",
                "full-access",
                "full-access",
            ),
            (HarnessKind::ClaudeCode, "auto", "ask-first", "auto", "full-access"),
            (
                HarnessKind::Codex,
                "workspace-write+automatic",
                "read-only",
                "workspace-write+automatic",
                "unrestricted",
            ),
            (HarnessKind::Antigravity, "auto", "ask-first", "auto", "full-access"),
            (HarnessKind::Acp, "ask-first", "ask-first", "auto", "full-access"),
        ] {
            let instance: HarnessInstanceConfig = serde_json::from_value(serde_json::json!({
                "id":"work", "kind":kind, "program":"example", "name":"Work"
            }))
            .unwrap();
            let last = LastPick::default();
            for (saved, effective) in [("ask-first", ask), ("auto", auto), ("full-access", full)] {
                for mask in 0..32 {
                    let present = |bit| mask & (1 << bit) != 0;
                    let project = ProjectStart {
                        mode: present(1).then(|| ask.to_owned()),
                        ..Default::default()
                    };
                    let mut settings = NewThreadStart {
                        mode: present(3).then(|| saved.to_owned()),
                        ..Default::default()
                    };
                    settings.remembered_modes.insert("other".into(), full.to_owned());
                    if present(2) {
                        settings.remembered_modes.insert("work".into(), full.to_owned());
                    }
                    let defaults = StartDefaults {
                        project: &project,
                        settings: &settings,
                        last: &last,
                        default_instance: Some("work"),
                    };
                    let expected = if present(0) {
                        (auto, StartSource::Thread)
                    } else if present(1) {
                        (ask, StartSource::Project)
                    } else if present(2) {
                        (full, StartSource::Remembered)
                    } else if present(3) {
                        (effective, StartSource::Settings)
                    } else if present(4) && kind == HarnessKind::Codex {
                        ("workspace-write", StartSource::Harness)
                    } else {
                        (built_in, StartSource::BuiltIn)
                    };
                    assert_eq!(
                        defaults.mode(
                            &instance,
                            present(0).then_some(auto),
                            present(4).then_some("workspace-write")
                        ),
                        expected,
                        "{kind:?} {saved} {mask:05b}"
                    );
                }
            }
            let order = [ask, auto, full];
            for (i, saved) in ["ask-first", "auto", "full-access"].into_iter().enumerate() {
                let settings = NewThreadStart {
                    mode: Some(saved.to_owned()),
                    ..Default::default()
                };
                for (j, mode) in order.into_iter().enumerate() {
                    let allowed = j <= i || order[i] == mode;
                    let remembered = NewThreadStart {
                        remembered_modes: [(instance.id.clone(), order[i].to_owned())].into(),
                        ..Default::default()
                    };
                    for inherited in [&settings, &remembered] {
                        for baseline in [None, Some(ask)] {
                            assert_eq!(
                                inherited.permits_project_mode(Some(&instance), baseline, mode),
                                allowed,
                                "{kind:?} {saved} {mode} {baseline:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn inherited_modes_can_only_tighten_comparable_access() {
        use super::super::access::{CHOOSE_ACCESS, tests::canonical_modes};
        use super::super::harness::HarnessKind;
        use std::collections::BTreeMap;

        let canonical = canonical_modes();
        assert_eq!(canonical.len(), 60);

        for (a, id_a) in &canonical {
            for (b, id_b) in &canonical {
                assert_eq!(
                    project_mode_fits(id_a, id_b),
                    a.within(*b) || *a == AccessMode::AUTO && id_b == "unrestricted",
                    "{id_a} <= {id_b}"
                );
            }
            for other in [
                "ask-first",
                "full-access",
                "plan",
                CONFIGURED_ACCESS,
                CHOOSE_ACCESS,
                "yolo",
                "",
            ] {
                assert!(!project_mode_fits(id_a, other), "{id_a} must not fit {other}");
                assert!(!project_mode_fits(other, id_a), "{other} must not fit {id_a}");
            }
        }

        let non_structured = [
            "ask-first",
            "full-access",
            "plan",
            "accept-edits",
            "auto",
            CONFIGURED_ACCESS,
            CHOOSE_ACCESS,
            "yolo",
            "",
        ];
        let allowed_non_structured = [
            ("ask-first", "ask-first"),
            ("ask-first", "accept-edits"),
            ("accept-edits", "accept-edits"),
            ("plan", "plan"),
            ("ask-first", "auto"),
            ("ask-first", "full-access"),
            ("auto", "auto"),
            ("auto", "full-access"),
            ("full-access", "full-access"),
        ];
        for choice in non_structured {
            for limit in non_structured {
                assert_eq!(
                    project_mode_fits(choice, limit),
                    allowed_non_structured.contains(&(choice, limit)),
                    "{choice} <= {limit}"
                );
            }
        }

        let codex = HarnessInstanceConfig {
            id: "codex".into(),
            kind: HarnessKind::Codex,
            name: "Codex".into(),
            accent: String::new(),
            enabled: true,
            program: "codex".into(),
            config_dir: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: true,
            models: Default::default(),
            watch_paths: Vec::new(),
        };
        let settings = NewThreadStart {
            instance: Some("codex".into()),
            mode: Some("workspace-write+no-tmp".into()),
            ..Default::default()
        };
        let settings_limit = AccessMode::parse("workspace-write+no-tmp").unwrap();
        let baseline_limit = AccessMode::parse("workspace-write+no-tmpdir").unwrap();
        assert!(!settings.permits_project_mode(
            Some(&codex),
            Some("workspace-write+no-tmpdir"),
            "workspace-write+no-tmp"
        ));
        assert!(!settings.permits_project_mode(
            Some(&codex),
            Some("workspace-write+no-tmpdir"),
            "workspace-write+no-tmpdir"
        ));
        assert!(settings.permits_project_mode(
            Some(&codex),
            Some("workspace-write+no-tmpdir"),
            "workspace-write+no-tmp+no-tmpdir"
        ));

        let configured_defaults = NewThreadStart::default();
        let workspace_limit = AccessMode::parse("workspace-write").unwrap();
        for (mode, id) in &canonical {
            assert!(
                !settings.permits_project_mode(Some(&codex), None, id),
                "configured-access harness must require a baseline for {id}"
            );
            assert!(
                !configured_defaults.permits_project_mode(Some(&codex), None, id),
                "configured-access defaults must require a baseline for {id}"
            );
            assert_eq!(
                settings.permits_project_mode(Some(&codex), Some("workspace-write+no-tmpdir"), id),
                mode.within(settings_limit) && mode.within(baseline_limit),
                "{id}"
            );
            assert_eq!(
                configured_defaults.permits_project_mode(Some(&codex), Some("workspace-write"), id),
                mode.within(workspace_limit),
                "baseline alone must gate configured-access defaults for {id}"
            );
        }
        for invalid in ["plan", "full-access", CONFIGURED_ACCESS] {
            assert!(!configured_defaults.permits_project_mode(Some(&codex), Some("workspace-write"), invalid));
        }

        let full_access_settings = NewThreadStart {
            mode: Some("full-access".into()),
            ..Default::default()
        };
        for kind in HarnessKind::ALL {
            if kind.configured_access() {
                continue;
            }
            let inst = HarnessInstanceConfig { kind, ..codex.clone() };
            let defaults = NewThreadStart::default();
            assert_eq!(
                defaults.permits_project_mode(Some(&inst), None, "full-access"),
                kind == HarnessKind::OpenCode
            );
            assert!(defaults.permits_project_mode(Some(&inst), None, "ask-first"));
            assert!(full_access_settings.permits_project_mode(Some(&inst), None, "full-access"));
            assert!(full_access_settings.permits_project_mode(Some(&inst), None, "ask-first"));
        }
    }

    #[test]
    fn a_project_link_only_names_an_id() {
        assert_eq!(project_settings_id(&project_settings_page("p-123")), Some("p-123"));
        for invalid in ["projects/", "projects/../work", "projects/p-123?other", "projects/%2f"] {
            assert_eq!(project_settings_id(invalid), None);
        }
    }
}
