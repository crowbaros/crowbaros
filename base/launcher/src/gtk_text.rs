//! GTK's fonts and text scaling in GSettings, for the apps that read them there
//! and not from the portal, as GTK 3 apps do. The appearance watch notes each
//! saved choice and returns at once. One worker gives the latest to `gsettings`,
//! as the person on their session bus, through `CommandRunner`.
//!
//! What was there before a choice is kept in the person's settings and given
//! back when the choice goes. A value the person sets there later is theirs.

use super::CommandRunner;
use super::app::person_tool;
use crate::{person_state, sys::Account};
use crowbar_actions::gsettings::{self, KEYS};
use crowbar_theme::typography::{TextSize, Typography};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
};

const KEPT: &str = "gtk-settings.json";

type Values = [Option<String>; KEYS.len()];

#[derive(Default)]
struct Choices {
    wanted: Values,
    given: [Option<Option<String>>; KEYS.len()],
    pending: bool,
}

#[derive(Default)]
pub(super) struct GtkText {
    choices: Mutex<Choices>,
    changed: Condvar,
}

impl Choices {
    fn missing(&self) -> Vec<usize> {
        (0..KEYS.len())
            .filter(|&at| self.given[at].as_ref() != Some(&self.wanted[at]))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    given: String,
    giving: Option<String>,
    before: Option<String>,
}

impl Kept {
    fn is_ours(&self, now: &str) -> bool {
        same(&self.given, now) || self.giving.as_ref().is_some_and(|giving| same(giving, now))
    }
}

fn same(one: &str, other: &str) -> bool {
    match (one.parse::<f64>(), other.parse::<f64>()) {
        (Ok(one), Ok(other)) => (one - other).abs() < f64::EPSILON,
        _ => one == other,
    }
}

struct Desk<'a> {
    person: &'a Account,
    runner: &'a mut dyn CommandRunner,
    kept: BTreeMap<String, Kept>,
}

impl Desk<'_> {
    fn run(&mut self, args: &[&str], defaults: bool) -> Result<String, String> {
        let mut command = person_tool(gsettings::PROGRAM_PATH, self.person);
        command
            .env("DBUS_SESSION_BUS_ADDRESS", crate::session_bus::address(self.person.uid))
            .args(args);
        if defaults {
            let (name, value) = gsettings::DEFAULTS;
            command.env(name, value);
        }
        let out = self.runner.output(&mut command)?;
        if !out.success {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    fn keep(&mut self, key: &str, kept: Option<Kept>) -> Result<(), String> {
        match kept {
            Some(kept) => self.kept.insert(key.into(), kept),
            None => self.kept.remove(key),
        };
        let kept = serde_json::to_value(&self.kept).map_err(|error| error.to_string())?;
        person_state::save(self.person, KEPT, &kept).map(drop)
    }

    fn give(&mut self, key: &str, wanted: Option<&str>) -> Result<(), String> {
        let last = self.kept.get(key).cloned();
        let settled = |last: &Kept| last.giving.is_none().then(|| last.given.clone());
        if last.as_ref().map(settled) == wanted.map(|value| Some(value.to_owned())) {
            return Ok(());
        }
        let now = self.run(&gsettings::get_args(key), false)?;
        let ours = last.as_ref().is_some_and(|last| last.is_ours(&now));
        let Some(value) = wanted else {
            match last.and_then(|last| last.before) {
                _ if !ours => {}
                Some(before) => drop(self.run(&gsettings::set_args(key, &before), false)?),
                None => drop(self.run(&gsettings::reset_args(key), false)?),
            }
            return self.keep(key, None);
        };
        let before = match last {
            Some(last) if ours => last.before,
            _ => {
                let default = self.run(&gsettings::get_args(key), true);
                (!default.is_ok_and(|default| same(&default, &now))).then(|| now.clone())
            }
        };
        let giving = Kept {
            given: now,
            giving: Some(value.to_owned()),
            before,
        };
        self.keep(key, Some(giving.clone()))?;
        self.run(&gsettings::set_args(key, value), false)?;
        self.keep(
            key,
            Some(Kept {
                given: value.to_owned(),
                giving: None,
                ..giving
            }),
        )
    }
}

impl GtkText {
    fn choices(&self) -> MutexGuard<'_, Choices> {
        self.choices.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the saved choices and returns at once. One GSettings refused is
    /// offered again each time the saved appearance changes.
    pub(super) fn want(&self, size: TextSize, fonts: Typography) {
        let mut choices = self.choices();
        choices.wanted = gsettings::values(size, fonts);
        choices.pending = !choices.missing().is_empty();
        if choices.pending {
            self.changed.notify_one();
        }
    }

    /// Gives GSettings each of the latest choices it does not have, unless none
    /// is waiting. Whether any was.
    pub(super) fn give(&self, person: &Account, runner: &mut dyn CommandRunner) -> bool {
        let (wanted, missing) = {
            let mut choices = self.choices();
            if !std::mem::take(&mut choices.pending) {
                return false;
            }
            (choices.wanted.clone(), choices.missing())
        };
        let waiting = !missing.is_empty();
        let kept = person_state::preferences(&person.dir, person.uid, KEPT).ok().flatten();
        let mut desk = Desk {
            person,
            runner,
            kept: kept
                .and_then(|kept| serde_json::from_value(kept).ok())
                .unwrap_or_default(),
        };
        for at in missing {
            match desk.give(KEYS[at], wanted[at].as_deref()) {
                Ok(()) => {
                    let mut choices = self.choices();
                    choices.given[at] = Some(wanted[at].clone());
                    choices.pending |= choices.wanted[at] != wanted[at];
                }
                Err(error) => eprintln!("Could not give GTK {}: {error}", KEYS[at]),
            }
        }
        waiting
    }

    /// Gives each wanted choice as it arrives, for as long as the launcher runs.
    pub(super) fn run(&self, person: &Account, runner: &mut dyn CommandRunner) -> ! {
        loop {
            let mut choices = self.choices();
            while !choices.pending {
                choices = self.changed.wait(choices).unwrap_or_else(PoisonError::into_inner);
            }
            drop(choices);
            self.give(person, runner);
        }
    }
}
