use crate::harness::{ModelCatalog, SwitchInfo, SwitchTo, Switches, TypedSwitch};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};

const FAST: &str = "fast";
const ULTRACODE: &str = "ultracode";

const NEEDS_OPT_IN: &str = "sdk_opt_in_required";

#[derive(Default)]
pub(super) struct SwitchState {
    fast_models: HashSet<String>,
    full_ids: Vec<(String, String)>,
    changes: BTreeMap<u64, Change>,
    asked: u64,
    last_read: u64,
    to_probe: VecDeque<String>,
    said_command: bool,
}

#[derive(Default)]
struct Change {
    switches: Switches,
    answered: Vec<&'static str>,
}

pub(super) fn typed_switch(text: &str) -> Option<TypedSwitch> {
    TypedSwitch::read(FAST, "/fast", SwitchTo::Other, text)
        .or_else(|| TypedSwitch::read(ULTRACODE, "/effort ultracode", SwitchTo::On, text))
}

pub(super) fn command(id: &str, on: bool) -> &'static str {
    match (id == FAST, on) {
        (true, true) => "/fast on",
        (true, false) => "/fast off",
        (false, true) => "/effort ultracode on",
        (false, false) => "/effort ultracode off",
    }
}

pub(super) fn settings(switches: &Switches) -> Value {
    let settings: Map<_, _> = switches
        .iter()
        .map(|(id, on)| (if id == FAST { "fastMode" } else { id }.to_owned(), json!(on)))
        .collect();
    Value::Object(settings)
}

pub(super) fn refusal(asked: &Switches) -> String {
    let changes: Vec<_> = asked
        .iter()
        .map(|(id, on)| {
            let name = if id == FAST { "Fast" } else { "Ultracode" };
            format!("{name} {}", if *on { "on" } else { "off" })
        })
        .collect();
    format!("Claude Code did not turn {}.", changes.join(" and "))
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

    pub(super) fn rename(&mut self, catalog: &mut ModelCatalog, from: &str, to: &str) {
        let Some(listed) = catalog.models.iter_mut().find(|listed| listed.id == from) else {
            return;
        };
        to.clone_into(&mut listed.id);
        if let Some(efforts) = catalog.efforts.get(from).cloned() {
            catalog.efforts.insert(to.to_owned(), efforts);
        }
        for (id, _) in self.full_ids.iter_mut().filter(|(id, _)| id == from) {
            to.clone_into(id);
        }
        if self.fast_models.contains(from) {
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
        self.changes.clear();
        let read = self.number();
        self.read_ultracode(read, session);
    }

    pub(super) fn number(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    pub(super) fn ask(&mut self, switches: Switches) -> u64 {
        let number = self.number();
        let answered = Vec::new();
        self.changes.insert(number, Change { switches, answered });
        number
    }

    pub(super) fn ask_ultracode(&mut self) -> u64 {
        self.last_read = self.number();
        self.last_read
    }

    pub(super) fn answered(&mut self, change: u64, ok: bool) {
        if ok {
            self.took(change, FAST);
            self.took(change, ULTRACODE);
        } else {
            self.changes.remove(&change);
        }
    }

    pub(super) fn took_fast(&mut self, change: u64) {
        self.took(change, FAST);
    }

    fn took(&mut self, change: u64, id: &'static str) {
        let asked = self.changes.get_mut(&change);
        if let Some(taken) = asked.filter(|asked| asked.switches.contains_key(id)) {
            taken.answered.push(id);
            for (_, earlier) in self.changes.range_mut(..change) {
                earlier.switches.remove(id);
            }
            self.changes.retain(|_, change| !change.switches.is_empty());
        }
    }

    fn is_on(&self, id: &str) -> bool {
        let mut asked = self.changes.values().rev().filter_map(|change| change.switches.get(id));
        asked.next() == Some(&true)
    }

    pub(super) fn settled(&self, offers: &[SwitchInfo]) -> bool {
        let mut since_command = self.changes.range(self.last_read..);
        let read = since_command.any(|(_, change)| change.answered.contains(&ULTRACODE));
        self.certain(offers) && (read || offers.iter().all(|offer| offer.id != ULTRACODE))
    }

    pub(super) fn certain(&self, offers: &[SwitchInfo]) -> bool {
        offers.iter().all(|offer| self.same_whatever_is_answered(&offer.id))
    }

    fn same_whatever_is_answered(&self, id: &str) -> bool {
        let now = self.is_on(id);
        for change in self.changes.values().rev() {
            match change.switches.get(id) {
                Some(on) if *on != now => return false,
                Some(_) if change.answered.contains(&id) => return true,
                _ => {}
            }
        }
        !now
    }

    pub(super) fn now(&self, offers: &[SwitchInfo]) -> Switches {
        offers
            .iter()
            .map(|offer| (offer.id.clone(), self.is_on(&offer.id)))
            .collect()
    }

    pub(super) fn all_off(&self) -> Switches {
        let on = [FAST, ULTRACODE].into_iter().filter(|id| self.is_on(id));
        on.map(|id| (id.to_owned(), false)).collect()
    }

    pub(super) fn effort_settings(&mut self, effort: &str) -> (Value, Option<u64>) {
        let mut settings = json!({"effortLevel":effort});
        if !self.is_on(ULTRACODE) {
            return (settings, None);
        }
        settings[ULTRACODE] = json!(true);
        let kept = self.ask(Switches::from([(ULTRACODE.to_owned(), true)]));
        (settings, Some(kept))
    }

    pub(super) fn settle(&mut self, change: u64, session: &Value) -> Result<(), String> {
        let asked = self.changes.get(&change);
        let wanted = asked.and_then(|change| change.switches.get(ULTRACODE).copied());
        self.read_ultracode(change, session);
        let ultracode = session["applied"][ULTRACODE] == true;
        if wanted.is_some_and(|wanted| wanted != ultracode) {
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

    pub(super) fn refused_fast(&self, offers: &[SwitchInfo], turn: &Value) -> Option<(Switches, String)> {
        if self.now(offers).get(FAST) != Some(&true) || turn["fast_mode_state"] != "off" {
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

    pub(super) fn read_ultracode(&mut self, change: u64, session: &Value) -> bool {
        let before = self.is_on(ULTRACODE);
        let on = session["applied"][ULTRACODE] == true;
        let read = self.changes.entry(change).or_default();
        read.switches.insert(ULTRACODE.to_owned(), on);
        self.took(change, ULTRACODE);
        self.is_on(ULTRACODE) != before
    }
}
