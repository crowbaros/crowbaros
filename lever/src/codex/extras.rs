use crate::harness::{HarnessCommand, HarnessEvent, SwitchInfo, SwitchTo, Switches, TypedSwitch};
use crowbar_protocol::lever::CommandKind;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const FAST: &str = "fast";

pub(crate) fn compact_command() -> HarnessCommand {
    HarnessCommand {
        kind: CommandKind::Compact,
        name: "compact".into(),
        description: "Summarize context and keep the thread's record".into(),
        hint: None,
    }
}

pub(super) fn probes(cwd: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("skills/list", json!({"cwds":[cwd]})),
        ("collaborationMode/list", json!({})),
        ("account/rateLimits/read", json!({"excludeResetCreditDetails":true})),
    ]
}

/// Something a later Codex version can stop offering without affecting the
/// rest of a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Ability {
    Skills,
    Planning,
    Limits,
    Fast,
    Compaction,
    BackgroundCompaction,
    Suggestions,
    Steering,
    Forks,
    SavedSessions,
    ReadOnlyChecks,
    Requests,
}

impl Ability {
    pub(super) fn of(method: &str) -> Option<Self> {
        match method {
            "skills/list" => Some(Self::Skills),
            "collaborationMode/list" => Some(Self::Planning),
            "account/rateLimits/read" => Some(Self::Limits),
            _ => None,
        }
    }

    /// Whether the person would otherwise see it stop working without a word.
    pub(super) fn silent(self) -> bool {
        matches!(
            self,
            Self::Skills | Self::BackgroundCompaction | Self::Suggestions | Self::Steering | Self::Forks
        )
    }

    pub(super) fn missing(self) -> String {
        if self == Self::ReadOnlyChecks {
            return crate::harness::task_failure::VERSION.into();
        }
        let what = match self {
            Self::Skills => "listing skills",
            Self::Planning => "planning",
            Self::Limits => "account limits",
            Self::Fast => "Fast",
            Self::Compaction => "compacting on request",
            Self::BackgroundCompaction => "background compaction",
            Self::Suggestions => "suggested replies",
            Self::Steering => "steering",
            Self::Forks => "native forks",
            Self::SavedSessions => "reading saved sessions",
            Self::ReadOnlyChecks | Self::Requests => "a request this thread needs",
        };
        format!("Lever cannot use {what} with this Codex version.")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Control {
    Send,
    Compact,
    Answer(String),
    Update(SettingsChange, Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsChange {
    Planning(bool),
    Fast(bool),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum StepStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Deserialize)]
struct Step {
    step: String,
    status: StepStatus,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    turn_id: String,
    explanation: Option<String>,
    plan: Vec<Step>,
}

pub(super) fn plan_update(thread: &str, sid: &str, child: bool, params: &Value) -> Option<HarnessEvent> {
    let Plan {
        turn_id,
        explanation,
        plan,
    } = Plan::deserialize(params).ok()?;
    let total = plan.len();
    let mut complete = 0;
    let mut lines = explanation.into_iter().collect::<Vec<_>>();
    for step in plan {
        let status = match step.status {
            StepStatus::Pending => "Pending",
            StepStatus::InProgress => "Working",
            StepStatus::Completed => {
                complete += 1;
                "Done"
            }
        };
        lines.push(format!("{status} · {}", step.step));
    }
    let thread_id = thread.to_string();
    let harness_call_id = format!("plan:{turn_id}");
    let title = Some(format!("Plan · {complete} of {total} complete"));
    let detail = Some(lines.join("\n").chars().take(16384).collect());
    let state = Some(if complete == total { "done" } else { "working" }.into());
    let kind = Some("plan".into());
    Some(if child {
        HarnessEvent::SubagentAct {
            thread_id,
            harness_subagent_id: sid.into(),
            subagent_title: None,
            harness_call_id,
            kind,
            title,
            state,
            detail,
        }
    } else {
        HarnessEvent::Act {
            thread_id,
            harness_call_id,
            is_new: true,
            kind,
            title,
            state,
            detail,
        }
    })
}

#[derive(Deserialize)]
struct Skill {
    name: String,
    path: String,
    enabled: bool,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    used_percent: u32,
    window_duration_mins: Option<u64>,
    resets_at: Option<i64>,
}

impl Window {
    fn describe(&self) -> String {
        let period = match self.window_duration_mins {
            Some(n) if n > 0 && n % 1440 == 0 => format!("{}d ", n / 1440),
            Some(n) if n > 0 && n % 60 == 0 => format!("{}h ", n / 60),
            Some(n) if n > 0 => format!("{n}min "),
            _ => String::new(),
        };
        let line = format!("{period}{}% used", self.used_percent);
        if let Some(at) = self.resets_at {
            let (y, m, d) = crate::sys::civil_from_days(at.div_euclid(86400));
            let h = at.rem_euclid(86400) / 3600;
            let min = at.rem_euclid(3600) / 60;
            return format!("{line}, resets {y:04}-{m:02}-{d:02} {h:02}:{min:02} UTC");
        }
        line
    }
}

#[derive(Default)]
pub(super) struct AccountLimits {
    windows: [Option<Window>; 2],
    spend_reached: Option<bool>,
    individual_reset: Option<i64>,
}

impl AccountLimits {
    fn update(&mut self, limits: &Value) {
        for (window, key) in self.windows.iter_mut().zip(["primary", "secondary"]) {
            if !limits[key].is_null() {
                *window = Window::deserialize(&limits[key]).ok();
            }
        }
        if let Some(reached) = limits["spendControlReached"].as_bool() {
            self.spend_reached = Some(reached);
        }
        let individual = &limits["individualLimit"];
        if !individual.is_null() {
            self.individual_reset = individual["resetsAt"].as_i64().filter(|_| {
                individual["remainingPercent"].as_i64().is_some_and(|left| left <= 0)
                    && individual["limit"]
                        .as_str()
                        .is_some_and(|limit| !limit.is_empty() && limit != "unlimited")
            });
        }
    }

    fn describe(&self) -> Option<String> {
        let rows: Vec<_> = self.windows.iter().flatten().map(Window::describe).collect();
        (!rows.is_empty()).then(|| rows.join(" · "))
    }

    pub(super) fn spend_reset(&self) -> Option<i64> {
        self.individual_reset.filter(|_| self.spend_reached != Some(false))
    }

    pub(super) fn usage_reset(&self) -> Option<i64> {
        let mut reset = if self.spend_reached == Some(true) {
            Some(self.spend_reset()?)
        } else {
            None
        };
        for window in self
            .windows
            .iter()
            .flatten()
            .filter(|window| window.used_percent >= 100)
        {
            reset = reset.max(Some(window.resets_at?));
        }
        reset
    }
}

#[derive(Default)]
pub(super) struct Extras {
    skills: BTreeMap<String, Skill>,
    pub(super) limits: AccountLimits,
    context: Option<String>,
    pub(super) last_usage_turn: Option<String>,
    fast_tiers: Option<HashMap<String, String>>,
    model: Option<String>,
    tier: Option<String>,
    fast: Option<bool>,
    planning: Option<bool>,
    offers_planning: bool,
    lost: BTreeSet<Ability>,
}

impl Extras {
    /// Returns whether `ability` was still offered until now.
    pub(super) fn lose(&mut self, ability: Ability) -> bool {
        if ability == Ability::Fast {
            self.fast = Some(false);
        }
        self.lost.insert(ability)
    }

    pub(super) fn lacks(&self, ability: Ability) -> bool {
        self.lost.contains(&ability)
    }

    pub(super) fn planning(&self) -> Option<bool> {
        self.planning
    }

    pub(super) fn reset_models(&mut self) {
        self.fast_tiers = None;
        self.model = None;
        self.skills.clear();
        self.offers_planning = false;
        self.limits = AccountLimits::default();
    }

    pub(super) fn clear_context(&mut self) {
        self.context = None;
    }

    pub(super) fn select_model(&mut self, model: Option<&str>) {
        if self.model.as_deref() != model {
            self.clear_context();
            self.last_usage_turn = None;
            self.fast = self.fast.map(|_| false);
        }
        self.model = model.map(str::to_owned);
    }

    pub(super) fn observe(&mut self, method: &str, payload: &Value, thread_id: Option<&str>) -> Option<HarnessEvent> {
        match method {
            "config/read" => {
                let config = &payload["config"];
                if (thread_id.is_none() || self.model.is_none())
                    && let Some(model) = config["model"].as_str()
                {
                    self.select_model(Some(model));
                }
                self.tier = config["service_tier"].as_str().map(str::to_owned);
            }
            "thread/start" | "thread/resume" | "thread/fork" | "thread/settings/updated" => {
                if method == "thread/fork" {
                    self.fast.get_or_insert(false);
                }
                let settings = payload.get("threadSettings").unwrap_or(payload);
                if let Some(model) = settings["model"].as_str() {
                    self.select_model(Some(model));
                }
                if let Some(mode) = settings["collaborationMode"]["mode"].as_str() {
                    self.planning = Some(mode == "plan");
                }
                if let Some(tier) = settings.get("serviceTier") {
                    self.tier = tier.as_str().map(str::to_owned);
                }
            }
            "model/list" => {
                let fast_tiers = self.fast_tiers.get_or_insert_default();
                for model in payload["data"].as_array()? {
                    let Some(name) = model["model"].as_str().or_else(|| model["id"].as_str()) else {
                        continue;
                    };
                    if self.model.is_none() && model["isDefault"] == true {
                        self.model = Some(name.to_owned());
                    }
                    let tiers = model["serviceTiers"]
                        .as_array()
                        .filter(|list| !list.is_empty())
                        .or_else(|| model["additionalSpeedTiers"].as_array());
                    if let Some(tier) = tiers
                        .into_iter()
                        .flatten()
                        .filter_map(|t| t["id"].as_str().or_else(|| t.as_str()))
                        .find(|t| matches!(*t, "fast" | "priority"))
                    {
                        fast_tiers.insert(name.to_owned(), tier.to_owned());
                        if let Some(id) = model["id"].as_str() {
                            fast_tiers.insert(id.to_owned(), tier.to_owned());
                        }
                    }
                }
            }
            "skills/list" => {
                self.skills.clear();
                for entry in payload["data"]
                    .as_array()?
                    .iter()
                    .filter_map(|group| group["skills"].as_array())
                    .flatten()
                {
                    let Ok(mut skill) = Skill::deserialize(entry) else {
                        continue;
                    };
                    if !skill.enabled
                        || skill.name.is_empty()
                        || skill.path.is_empty()
                        || skill.name.len() > 128
                        || !skill
                            .name
                            .chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
                    {
                        continue;
                    }
                    skill.description = skill
                        .description
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(240)
                        .collect();
                    self.skills.entry(skill.name.clone()).or_insert(skill);
                    if self.skills.len() >= 512 {
                        break;
                    }
                }
            }
            "collaborationMode/list" => {
                let modes = payload["data"].as_array()?;
                self.offers_planning = ["plan", "default"]
                    .iter()
                    .all(|m| modes.iter().any(|mode| mode["mode"] == *m));
            }
            "account/rateLimits/read" | "account/rateLimits/updated" => {
                if method == "account/rateLimits/read" {
                    self.limits = AccountLimits::default();
                }
                let limits = payload["rateLimitsByLimitId"]
                    .get("codex")
                    .unwrap_or(&payload["rateLimits"]);
                if limits["limitId"].as_str().is_some_and(|id| id != "codex") {
                    return None;
                }
                self.limits.update(limits);
            }
            "thread/tokenUsage/updated" if thread_id.is_some() => {
                let tokens = &payload["tokenUsage"];
                let used = tokens["last"]["totalTokens"].as_u64()?;
                self.context = Some(match tokens["modelContextWindow"].as_u64().filter(|n| *n > 0) {
                    Some(window) => crate::harness::ContextUsage {
                        used,
                        window,
                        compact_at: None,
                    }
                    .description(),
                    None => format!("{used} tokens used"),
                });
            }
            _ => return None,
        }
        matches!(
            method,
            "skills/list"
                | "collaborationMode/list"
                | "account/rateLimits/read"
                | "thread/start"
                | "thread/resume"
                | "thread/fork"
                | "thread/settings/updated"
                | "thread/tokenUsage/updated"
                | "account/rateLimits/updated"
        )
        .then(|| self.commands(thread_id))
    }

    fn fast_tier(&self) -> Option<&str> {
        if self.lacks(Ability::Fast) {
            return None;
        }
        let fast_tiers = self.fast_tiers.as_ref()?;
        fast_tiers.get(self.model.as_ref()?).map(String::as_str)
    }

    pub(super) fn offers(&self, model: &str) -> Option<Vec<SwitchInfo>> {
        let offered = self.fast_tiers.as_ref()?.contains_key(model) && !self.lacks(Ability::Fast);
        let fast = offered.then(|| SwitchInfo {
            id: FAST.into(),
            name: "Fast".into(),
            description: "Faster replies that can use more credits.".into(),
        });
        Some(fast.into_iter().collect())
    }

    pub(super) fn switches(&self) -> Switches {
        self.fast_tier()
            .map(|_| (FAST.to_owned(), self.runs_fast()))
            .into_iter()
            .collect()
    }

    pub(super) fn set_switches(&mut self, switches: &Switches) {
        if self.fast_tier().is_some()
            && let Some(on) = switches.get(FAST)
        {
            self.fast = Some(*on);
        }
    }

    fn runs_fast(&self) -> bool {
        self.fast == Some(true)
    }

    fn configured_fast(&self) -> bool {
        matches!(self.tier.as_deref(), Some("fast" | "priority"))
    }

    fn speed(&self) -> String {
        match self.fast {
            Some(true) => "Fast on".to_owned(),
            None if !self.configured_fast() => "Following configured speed".to_owned(),
            _ => "Fast off".to_owned(),
        }
    }

    pub(super) fn commands(&self, thread_id: Option<&str>) -> HarnessEvent {
        let mut commands = vec![];
        if thread_id.is_some() && !self.lacks(Ability::Compaction) {
            commands.push(compact_command());
        }
        let mut add = |kind, name: &str, description: &str, hint: Option<&str>| {
            commands.push(HarnessCommand {
                kind,
                name: name.to_owned(),
                description: description.to_owned(),
                hint: hint.map(str::to_owned),
            });
        };
        if thread_id.is_some()
            && let Some(context) = &self.context
        {
            add(CommandKind::Context, "context", context, None);
        }
        if let Some(limits) = self.limits.describe() {
            add(CommandKind::Limits, "limits", &limits, None);
        }
        if self.fast_tier().is_some() {
            add(
                CommandKind::Speed,
                "fast",
                &format!("{} · Fast can use more credits", self.speed()),
                Some("on | off"),
            );
        }
        if self.offers_planning && !self.lacks(Ability::Planning) {
            let state = if self.planning == Some(true) { "on" } else { "off" };
            add(
                CommandKind::Planning,
                "plan",
                &format!("Planning {state} · Keeps this thread's access"),
                Some("on | off"),
            );
        }
        for skill in self.skills.values() {
            add(CommandKind::Skill, &skill.name, &skill.description, None);
        }
        HarnessEvent::Commands {
            thread_id: thread_id.map(str::to_owned),
            commands,
        }
    }

    fn collaboration_mode(&self, planning: bool, params: &Value) -> Result<Value, String> {
        let model = self.model.as_deref().ok_or("Choose a Model before planning.")?;
        Ok(json!({
            "mode":if planning {"plan"} else {"default"},
            "settings":{"model":model, "reasoning_effort":params["effort"], "developer_instructions":null}
        }))
    }

    pub(super) fn applied(&mut self, change: SettingsChange) -> String {
        match change {
            SettingsChange::Planning(on) => {
                self.planning = Some(on);
                let state = if on { "on" } else { "off" };
                format!("Planning {state}. This thread's access stays the same.")
            }
            SettingsChange::Fast(on) => {
                self.fast = Some(on);
                self.speed()
            }
        }
    }

    pub(super) fn prepare(&mut self, message: &str, params: &mut Value) -> Result<Control, String> {
        if let Some(model) = params["model"].as_str() {
            self.select_model(Some(model));
        }
        let text = message.trim();
        if let Some(typed) = typed_switch(text)
            && (typed.to != SwitchTo::Unclear || !text.contains('\n'))
        {
            if self.lacks(Ability::Fast) {
                return Err(Ability::Fast.missing());
            }
            if self.fast_tier().is_none() {
                return Err("This Model does not offer Fast.".into());
            }
            let on = typed.state(self.runs_fast()).ok_or("Use /fast on or /fast off.")?;
            let tier = if on { self.fast_tier() } else { None };
            return Ok(Control::Update(
                SettingsChange::Fast(on),
                json!({"threadId":params["threadId"], "serviceTier":tier}),
            ));
        }
        if !text.contains('\n') && text.starts_with('/') {
            let (command, arg) = text
                .split_once(char::is_whitespace)
                .map_or((text, ""), |(name, arg)| (name, arg.trim()));
            let needs = match command {
                "/compact" => Some(Ability::Compaction),
                "/limits" => Some(Ability::Limits),
                "/plan" => Some(Ability::Planning),
                _ => None,
            };
            if let Some(ability) = needs.filter(|ability| self.lacks(*ability)) {
                return Err(ability.missing());
            }
            match command {
                "/compact" if arg.is_empty() => return Ok(Control::Compact),
                "/limits" if arg.is_empty() => {
                    return Ok(Control::Answer(
                        self.limits
                            .describe()
                            .unwrap_or_else(|| "Account limits are unavailable.".into()),
                    ));
                }
                "/context" if arg.is_empty() => {
                    return Ok(Control::Answer(
                        self.context
                            .clone()
                            .unwrap_or_else(|| "Context usage is unavailable.".into()),
                    ));
                }
                "/plan" => {
                    if !self.offers_planning {
                        return Err("Planning is unavailable for this instance.".into());
                    }
                    let on = toggle(arg, self.planning == Some(true), command)?;
                    let mode = self.collaboration_mode(on, params)?;
                    return Ok(Control::Update(
                        SettingsChange::Planning(on),
                        json!({"threadId":params["threadId"], "collaborationMode":mode}),
                    ));
                }
                _ => {}
            }
        }
        if self.fast.is_some() || self.configured_fast() {
            params["serviceTier"] = json!(self.fast_tier().filter(|_| self.runs_fast()));
        }
        if let Some(planning) = self.planning {
            params["collaborationMode"] = self.collaboration_mode(planning, params)?;
        }
        if let Some(input) = params.get_mut("input") {
            self.add_skills(message, input);
        }
        Ok(Control::Send)
    }

    pub(super) fn add_skills(&self, message: &str, blocks: &mut Value) {
        if let Some(input) = blocks.as_array_mut() {
            let mut seen = std::collections::HashSet::new();
            for name in message.split_whitespace().filter_map(|word| word.strip_prefix('$')) {
                if let Some(skill) = self.skills.get(name)
                    && seen.insert(name)
                {
                    input.push(json!({"type":"skill","name":name,"path":skill.path}));
                }
            }
        }
    }
}

pub(super) fn typed_switch(text: &str) -> Option<TypedSwitch> {
    TypedSwitch::read(FAST, "/fast", SwitchTo::Other, text)
}

fn toggle(arg: &str, current: bool, command: &str) -> Result<bool, String> {
    match arg {
        "" => Ok(!current),
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!("Use {command} on or {command} off.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_probes_publish_each_control_without_waiting_on_limits() {
        let mut extras = Extras::default();
        let skill = json!({"data":[{"skills":[{"name":"check","path":"SKILL.md","enabled":true}]}]});
        let modes = json!({"data":[{"mode":"plan"},{"mode":"default"}]});
        for (method, payload, expected) in [
            ("skills/list", skill, CommandKind::Skill),
            ("collaborationMode/list", modes, CommandKind::Planning),
        ] {
            let Some(HarnessEvent::Commands { commands, .. }) = extras.observe(method, &payload, None) else {
                panic!("expected commands from {method}")
            };
            assert!(commands.iter().any(|command| command.kind == expected));
        }
    }

    #[test]
    fn child_plans_show_only_normalized_steps_and_explanation() {
        let mut params = json!({"threadId":"child","turnId":"native","explanation":"Next steps","plan":[
            {"step":"Read","status":"completed"},
            {"step":"Check","status":"inProgress"},
            {"step":"Report","status":"pending"}
        ]});
        let Some(HarnessEvent::SubagentAct {
            harness_subagent_id,
            title,
            state,
            detail,
            ..
        }) = plan_update("local", "child", true, &params)
        else {
            panic!("expected child plan")
        };
        assert_eq!(harness_subagent_id, "child");
        assert_eq!(title.as_deref(), Some("Plan · 1 of 3 complete"));
        assert_eq!(state.as_deref(), Some("working"));
        assert_eq!(
            detail.as_deref(),
            Some("Next steps\nDone · Read\nWorking · Check\nPending · Report")
        );
        params["plan"][1]["status"] = json!("unknown");
        assert!(plan_update("local", "child", true, &params).is_none());
    }

    #[test]
    fn usage_limit_reset_retains_omitted_codex_windows_until_a_full_snapshot() {
        let mut extras = Extras::default();
        let read = "account/rateLimits/read";
        let update = "account/rateLimits/updated";
        let primary = json!({"rateLimits":{"primary":{"usedPercent":100,"resetsAt":200}}});
        let secondary = json!({"rateLimits":{"secondary":{"usedPercent":100,"resetsAt":100}}});
        extras.observe(read, &primary, None);
        extras.observe(update, &secondary, None);
        assert_eq!(extras.limits.usage_reset(), Some(200));
        let another = json!({"rateLimits":{"limitId":"another","primary":{"usedPercent":100,"resetsAt":900}}});
        extras.observe(update, &another, None);
        assert_eq!(extras.limits.usage_reset(), Some(200));
        let unknown = json!({"rateLimits":{"primary":{"usedPercent":100,"resetsAt":null}}});
        extras.observe(update, &unknown, None);
        assert_eq!(extras.limits.usage_reset(), None);
        extras.observe(read, &secondary, None);
        assert_eq!(extras.limits.usage_reset(), Some(100));
        extras.observe(
            update,
            &json!({"rateLimits":{"secondary":{"usedPercent":12,"resetsAt":100}}}),
            None,
        );
        assert_eq!(extras.limits.usage_reset(), None);
        extras.observe(read, &primary, None);
        extras.reset_models();
        assert_eq!(extras.limits.usage_reset(), None);
    }

    #[test]
    fn usage_limit_reset_requires_an_exhausted_individual_spend_cap() {
        let mut limits = AccountLimits::default();
        limits.update(&json!({"primary":{"usedPercent":100,"resetsAt":200},"spendControlReached":true}));
        assert_eq!(limits.usage_reset(), None);
        for (limit, remaining, at) in [("unlimited", 0, None), ("15", 25, None), ("15", 0, Some(100))] {
            limits.update(&json!({"individualLimit":{"limit":limit,"remainingPercent":remaining,"resetsAt":100}}));
            assert_eq!(limits.spend_reset(), at);
            assert_eq!(limits.usage_reset(), at.map(|_| 200));
        }
        limits.update(&json!({"spendControlReached":false}));
        assert_eq!(limits.spend_reset(), None);
        assert_eq!(limits.usage_reset(), Some(200));
    }

    #[test]
    fn limits_use_the_signed_in_accounts_windows_and_context_uses_only_the_latest_turn() {
        let mut extras = Extras::default();
        let limits = json!({
            "rateLimits":{"primary":{"usedPercent":99}},
            "rateLimitsByLimitId":{"codex":{
                "primary":{"usedPercent":10,"windowDurationMins":300,"resetsAt":3600},
                "secondary":{"usedPercent":47,"windowDurationMins":10080}
            }},
            "accountId":"private"
        });
        extras.observe("account/rateLimits/read", &limits, None);
        let mut params = json!({});
        assert_eq!(
            extras.prepare("/limits", &mut params),
            Ok(Control::Answer(
                "5h 10% used, resets 1970-01-01 01:00 UTC · 7d 47% used".into()
            ))
        );
        let usage =
            json!({"tokenUsage":{"last":{"totalTokens":150},"total":{"totalTokens":520},"modelContextWindow":500}});
        let Some(HarnessEvent::Commands { thread_id, commands }) =
            extras.observe("thread/tokenUsage/updated", &usage, Some("t-one"))
        else {
            panic!()
        };
        assert_eq!(thread_id.as_deref(), Some("t-one"));
        assert!(
            commands
                .iter()
                .any(|cmd| cmd.kind == CommandKind::Context && cmd.description == "150 of 500 tokens used · 350 left")
        );
        assert!(!format!("{commands:?}").contains("private"));
        let HarnessEvent::Commands { commands, .. } = extras.commands(None) else {
            panic!()
        };
        assert!(commands.iter().any(|cmd| cmd.kind == CommandKind::Limits));
        assert!(!commands.iter().any(|cmd| cmd.kind == CommandKind::Context));
        let other = Extras::default();
        assert!(other.context.is_none() && other.limits.describe().is_none());
        assert!(other.limits.usage_reset().is_none() && other.limits.spend_reset().is_none());
    }

    #[test]
    fn mentions_keep_the_entire_codex_prompt_and_leave_native_settings_alone() {
        let mut extras = Extras::default();
        let mut params = json!({});
        let before = extras.switches();
        for message in [
            "  Please /compact  \n",
            "Please run /review src/main.rs",
            "Explain /plan on",
            "Show /fast off",
            "Check /limits and /context",
        ] {
            assert_eq!(extras.prepare(message, &mut params), Ok(Control::Send), "{message:?}");
            assert_eq!(extras.switches(), before);
        }
        assert_eq!(extras.prepare("/compact\r\n", &mut params), Ok(Control::Compact));
    }

    #[test]
    fn unsupported_optional_controls_are_absent_and_cannot_be_sent_as_prompts() {
        let mut extras = Extras::default();
        extras.observe("collaborationMode/list", &json!({"data":[{"mode":"default"}]}), None);
        extras.observe("model/list", &json!({"data":[{"id":"small","isDefault":true}]}), None);
        extras.observe("account/rateLimits/read", &json!({"rateLimits":null}), None);
        let HarnessEvent::Commands { commands, .. } = extras.commands(None) else {
            panic!()
        };
        assert!(commands.is_empty());
        let mut params = json!({"model":"small"});
        assert!(extras.prepare("/fast on", &mut params).is_err());
        assert!(extras.prepare("/plan", &mut params).is_err());
        assert_eq!(extras.prepare("/compact", &mut params), Ok(Control::Compact));
        assert_eq!(extras.prepare("hello", &mut params), Ok(Control::Send));
        assert_eq!(params, json!({"model":"small"}));
    }

    #[test]
    fn the_catalog_follows_the_model_and_plan_and_speed_leave_access_untouched() {
        let mut extras = Extras::default();
        extras.observe(
            "model/list",
            &json!({"data":[
                {"id":"quick","model":"quick","serviceTiers":[{"id":"priority"}]},
                {"id":"slow","model":"slow"}
            ]}),
            None,
        );
        extras.observe(
            "config/read",
            &json!({"config":{"model":"quick","service_tier":"fast"}}),
            None,
        );
        extras.observe(
            "collaborationMode/list",
            &json!({"data":[{"mode":"default"},{"mode":"plan"}]}),
            None,
        );
        let mut params = json!({"model":"quick","effort":"high","sandboxPolicy":{"type":"readOnly"}});
        assert_eq!(extras.prepare("hello", &mut params), Ok(Control::Send));
        assert_eq!(params.get("serviceTier"), Some(&Value::Null));
        assert!(params.get("collaborationMode").is_none());
        params["threadId"] = json!("native");
        let Control::Update(change, update) = extras.prepare("/FAST Off", &mut params).unwrap() else {
            panic!()
        };
        assert_eq!(update, json!({"threadId":"native","serviceTier":null}));
        assert!(extras.fast.is_none());
        assert_eq!(extras.applied(change), "Fast off");
        let Control::Update(change, update) = extras.prepare("/plan on", &mut params).unwrap() else {
            panic!()
        };
        assert_eq!(update["collaborationMode"]["mode"], "plan");
        assert!(update.get("sandboxPolicy").is_none());
        assert!(extras.planning.is_none());
        extras.applied(change);
        assert_eq!(extras.prepare("plan this", &mut params), Ok(Control::Send));
        assert_eq!(params.get("serviceTier"), Some(&Value::Null));
        assert_eq!(params["collaborationMode"]["mode"], "plan");
        assert_eq!(params["collaborationMode"]["settings"]["reasoning_effort"], "high");
        assert_eq!(params["sandboxPolicy"]["type"], "readOnly");
        for command in ["/fast on", "/plan off"] {
            let Control::Update(change, _) = extras.prepare(command, &mut params).unwrap() else {
                panic!()
            };
            extras.applied(change);
        }
        assert_eq!(extras.prepare("next", &mut params), Ok(Control::Send));
        assert_eq!(params["serviceTier"], "priority");
        assert_eq!(params["collaborationMode"]["mode"], "default");
        params["model"] = json!("slow");
        assert!(extras.prepare("/fast", &mut params).is_err());
        extras.reset_models();
        assert!(!extras.offers_planning);
    }

    #[test]
    fn only_named_enabled_skills_are_passed_and_text_and_images_stay_in_place() {
        let mut extras = Extras::default();
        let skills = json!({"data":[{"skills":[
            {"name":"check","path":"/a/SKILL.md","enabled":true},
            {"name":"disabled","path":"/b/SKILL.md","enabled":false},
            {"name":"bad name","path":"/c/SKILL.md","enabled":true}
        ]}]});
        extras.observe("skills/list", &skills, None);
        let message = "Use $check $check $disabled $missing";
        let mut params = json!({"input":[{"type":"image"},{"type":"text","text":message}]});
        assert_eq!(extras.prepare(message, &mut params), Ok(Control::Send));
        assert_eq!(
            params["input"],
            json!([{"type":"image"},{"type":"text","text":message},{"type":"skill","name":"check","path":"/a/SKILL.md"}])
        );
        assert_eq!(extras.skills.len(), 1);
    }
}
