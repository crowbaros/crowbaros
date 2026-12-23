use crate::harness::{SwitchInfo, Switches};
use serde_json::{Map, Value, json};
use std::collections::{HashSet, VecDeque};

const FAST: &str = "fast";
const ULTRACODE: &str = "ultracode";

const NEEDS_OPT_IN: &str = "sdk_opt_in_required";

#[derive(Default)]
pub(super) struct SwitchState {
    fast_models: HashSet<String>,
    full_ids: Vec<(String, String)>,
    set: Switches,
    to_probe: VecDeque<String>,
    said_command: bool,
}

pub(super) fn turns_on(text: &str) -> bool {
    let text = text.to_lowercase();
    match text.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["/fast", to @ ..] => to != ["off"],
        ["/effort", to @ ..] => to.contains(&ULTRACODE) && to != [ULTRACODE, "off"],
        _ => false,
    }
}

pub(super) fn settings(switches: &Switches) -> Value {
    let settings: Map<_, _> = switches
        .iter()
        .map(|(id, on)| (if id == FAST { "fastMode" } else { id }.to_owned(), json!(on)))
        .collect();
    Value::Object(settings)
}

impl SwitchState {
    pub(super) fn read_models(&mut self, init: &Value) {
        self.full_ids = init["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|model| {
                let id = model["value"].as_str()?.trim();
                Some((id.to_owned(), model["resolvedModel"].as_str().unwrap_or(id).to_owned()))
            })
            .collect();
        let usable = init["fast_mode_disabled_reason"]
            .as_str()
            .is_none_or(|reason| reason == NEEDS_OPT_IN);
        self.fast_models = init["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|model| usable && model["supportsFastMode"] == true)
            .filter_map(|model| model["value"].as_str().map(|id| id.trim().to_owned()))
            .collect();
    }

    pub(super) fn listed_as(&self, session: &Value) -> Vec<String> {
        let Some(on) = session["applied"]["model"].as_str() else {
            return Vec::new();
        };
        let listed = self.full_ids.iter().filter(|(id, full)| id == on || full == on);
        let listed: Vec<_> = listed.map(|(id, _)| id.clone()).collect();
        if listed.is_empty() { vec![on.to_owned()] } else { listed }
    }

    pub(super) fn rename(&mut self, from: &str, to: &str) {
        for (id, _) in self.full_ids.iter_mut().filter(|(id, _)| id == from) {
            to.clone_into(id);
        }
        if self.fast_models.remove(from) {
            self.fast_models.insert(to.to_owned());
        }
    }

    pub(super) fn plan_probe(&mut self, models: impl Iterator<Item = String>) {
        self.to_probe = models.collect();
    }

    pub(super) fn next_to_probe(&mut self) -> Option<String> {
        self.to_probe.pop_front()
    }

    pub(super) fn offers(&self, model: &str, session: &Value) -> Vec<SwitchInfo> {
        let offer = |id: &str, name: &str, description: &str| SwitchInfo {
            id: id.into(),
            name: name.into(),
            description: description.into(),
        };
        let fast = self.fast_models.contains(model).then(|| {
            offer(
                FAST,
                "Fast",
                "Faster replies that use credits at a higher rate, even when your plan has usage left.",
            )
        });
        let ultracode = (session["applied"]["ultracodeAvailable"] == true).then(|| {
            offer(
                ULTRACODE,
                "Ultracode",
                "Can start many subagents on each task and use many more tokens.",
            )
        });
        fast.into_iter().chain(ultracode).collect()
    }

    pub(super) fn start(&mut self, session: &Value) {
        self.set.clear();
        if session["applied"][ULTRACODE] == true {
            self.set.insert(ULTRACODE.to_owned(), true);
        }
    }

    fn is_on(&self, id: &str) -> bool {
        self.set.get(id).is_some_and(|on| *on)
    }

    pub(super) fn now(&self, offers: &[SwitchInfo]) -> Switches {
        offers
            .iter()
            .map(|offer| (offer.id.clone(), self.is_on(&offer.id)))
            .collect()
    }

    pub(super) fn all_off(&self) -> Switches {
        let on = self.set.iter().filter(|(_, on)| **on);
        on.map(|(id, _)| (id.clone(), false)).collect()
    }

    pub(super) fn change(&mut self, switches: &Switches) -> Switches {
        let before = switches.keys().map(|id| (id.clone(), self.is_on(id))).collect();
        self.set.extend(switches.clone());
        before
    }

    pub(super) fn revert(&mut self, before: Switches) {
        self.set.extend(before);
    }

    pub(super) fn effort_settings(&self, effort: &str) -> Value {
        let mut settings = json!({"effortLevel":effort});
        if self.is_on(ULTRACODE) {
            settings[ULTRACODE] = json!(true);
        }
        settings
    }

    pub(super) fn settle(&mut self, mut asked: Switches, session: &Value) -> Result<(), String> {
        let ultracode = session["applied"][ULTRACODE] == true;
        let refused = asked
            .insert(ULTRACODE.to_owned(), ultracode)
            .is_some_and(|wanted| wanted != ultracode);
        self.set = asked;
        if refused {
            let state = if ultracode { "off" } else { "on" };
            return Err(format!(
                "Claude Code did not turn Ultracode {state}. Check that its dynamic workflows are on. The message was not sent."
            ));
        }
        Ok(())
    }

    pub(super) fn said(&mut self, text: &str) {
        self.said_command |= text.trim_start().starts_with('/');
    }

    pub(super) fn take_said_command(&mut self) -> bool {
        std::mem::take(&mut self.said_command)
    }

    pub(super) fn typed(&self, now: &Switches, text: &str) -> Option<Switches> {
        let now = *now.get(FAST)?;
        let on = match text.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["/fast"] => !now,
            ["/fast", to] if to.eq_ignore_ascii_case("on") => true,
            ["/fast", to] if to.eq_ignore_ascii_case("off") => false,
            _ => return None,
        };
        Some(Switches::from([(FAST.to_owned(), on)]))
    }

    pub(super) fn typed_command(typed: &Switches) -> &'static str {
        if typed.get(FAST) == Some(&true) {
            "/fast on"
        } else {
            "/fast off"
        }
    }

    pub(super) fn refused_fast(&self, turn: &Value) -> Option<(Switches, String)> {
        if !self.is_on(FAST) || turn["fast_mode_state"] != "off" {
            return None;
        }
        let why = turn["fast_mode_disabled_reason"]
            .as_str()
            .map(|reason| reason.chars().filter(|c| !c.is_control()).take(80).collect::<String>())
            .map_or_else(String::new, |reason| {
                format!(" Its reason: {}.", reason.replace('_', " "))
            });
        Some((
            Switches::from([(FAST.to_owned(), false)]),
            format!("Claude Code turned Fast off.{why}"),
        ))
    }

    pub(super) fn read_ultracode(&mut self, session: &Value) -> bool {
        let Some(on) = session["applied"][ULTRACODE].as_bool() else {
            return false;
        };
        let changed = self.is_on(ULTRACODE) != on;
        if changed {
            self.set.insert(ULTRACODE.to_owned(), on);
        }
        changed
    }
}
