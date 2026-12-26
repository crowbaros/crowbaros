// SPDX-License-Identifier: MIT

use super::super::PendingPackage;
use super::{UpdateSource, UpdatesFound};
use crate::error::ActionError;
use crate::job::{Jobs, keep, kept, lock_in, now};
use crate::vendor_apps::catalog::Machine;
use crate::vendor_apps::{VendorAppCheckItem, VendorAppCheckStatus};
use rustix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub(super) const FILE: &str = "ready.json";
const LOCK: &str = "ready.lock";
const LOOK_AGAIN_AFTER: u64 = 10 * 60;

/// How long ago the machine started, in seconds, its sleep included.
pub fn uptime() -> u64 {
    clock_gettime(ClockId::Boottime).tv_sec.unsigned_abs()
}

/// The updates that wait, as the last look and the last update left them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyUpdates {
    /// When the last look began, in Unix seconds.
    pub checked_at: u64,
    /// When the last look began that Void and the vendors answered.
    pub complete_at: u64,
    /// When an update last ended. A look that began before it says nothing of
    /// what the update left.
    pub settled_at: u64,
    /// When an install was refused since the system has to be updated first,
    /// until a look at Void that began later. It knows more than the last look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind_since: Option<u64>,
    pub packages: Vec<PendingPackage>,
    /// The apps with a newer release, those that an update of everything
    /// [leaves out](VendorAppCheckItem::is_updated_alone) among them.
    pub apps: Vec<VendorAppCheckItem>,
    /// The apps that no update takes until the person installs them again or
    /// gives them a recipe that can be used, each with the reason as its
    /// `message`. They are no updates that wait.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<VendorAppCheckItem>,
}

impl ReadyUpdates {
    /// The file in `jobs` that keeps them.
    pub fn file(jobs: &Jobs) -> PathBuf {
        jobs.folder().join(FILE)
    }

    /// The updates kept in `jobs`, or none when nothing readable is kept.
    pub fn read(jobs: &Jobs) -> Self {
        kept(&Self::file(jobs)).ok().flatten().unwrap_or_default()
    }

    /// Whether to look again before trusting this: an install found the system
    /// behind since, the last look is more than 10 minutes old or of a time yet
    /// to come, or the machine has started since, perhaps on a snapshot from
    /// before an update.
    pub fn is_old(&self) -> bool {
        self.is_old_at(now(), uptime())
    }

    pub(super) fn is_old_at(&self, now: u64, up: u64) -> bool {
        let age = now.checked_sub(self.checked_at);
        self.is_behind() || age.is_none_or(|age| age > up.min(LOOK_AGAIN_AFTER))
    }

    /// Whether an install found, since the last look, that the system has to be
    /// updated first.
    pub const fn is_behind(&self) -> bool {
        self.behind_since.is_some()
    }

    /// Whether a look found nothing for an update of everything to bring, and
    /// nothing says otherwise since. An app that is updated alone may wait.
    pub fn is_up_to_date(&self) -> bool {
        self.count_of_everything() == 0 && self.checked_at > 0 && !self.is_behind()
    }

    pub fn count(&self) -> usize {
        self.packages.len() + self.apps.len()
    }

    /// Whether updates wait that a look found after `at`.
    pub fn wait_since(&self, at: u64) -> bool {
        self.count() > 0 && self.checked_at > at
    }

    /// How many of them an update of everything brings.
    pub fn count_of_everything(&self) -> usize {
        let is_brought = |app: &&VendorAppCheckItem| !app.is_updated_alone();
        self.packages.len() + self.apps.iter().filter(is_brought).count()
    }

    pub(super) fn found(jobs: &Jobs, found: &UpdatesFound) -> Result<(), ActionError> {
        change(jobs, |ready| ready.take_in(found, now()))
    }

    fn take_in(&mut self, found: &UpdatesFound, now: u64) {
        let is_real = |at: &u64| *at <= now;
        let settled = Some(self.settled_at).filter(is_real);
        let checked = Some(self.checked_at).filter(is_real);
        if settled.is_some_and(|at| found.checked_at <= at) || checked.is_some_and(|at| found.checked_at < at) {
            return;
        }
        self.checked_at = found.checked_at;
        if found.out_of_reach().is_none() {
            self.complete_at = found.checked_at;
        }
        if let Some(packages) = &found.packages {
            self.packages.clone_from(packages);
            self.behind_since
                .take_if(|since| *since <= found.checked_at || *since > now);
        }
        if found
            .problems
            .iter()
            .any(|problem| problem.source == UpdateSource::Vendors)
        {
            return;
        }
        let mut had = std::mem::take(&mut self.apps);
        had.append(&mut self.held);
        let is_held = |app: &VendorAppCheckItem| app.status == VendorAppCheckStatus::Held;
        let as_it_was = |app: &VendorAppCheckItem| had.iter().find(|had| had.name == app.name).cloned();
        let known = found.apps.iter().filter_map(|app| match app.status {
            VendorAppCheckStatus::Available | VendorAppCheckStatus::Held => Some(app.clone()),
            VendorAppCheckStatus::Unreachable => as_it_was(app),
            VendorAppCheckStatus::Failed => as_it_was(app).filter(is_held),
            _ => None,
        });
        (self.held, self.apps) = known.partition(is_held);
    }

    pub(in crate::software) fn note_behind(jobs: &Jobs, at: u64) -> Result<(), ActionError> {
        change(jobs, |ready| ready.behind_since = Some(at))
    }

    pub(in crate::software) fn settle(
        jobs: &Jobs,
        installed: Option<&HashMap<String, String>>,
        put_in_place: &[String],
        ended_at: u64,
    ) -> Result<(), ActionError> {
        change(jobs, |ready| {
            if let Some(installed) = installed {
                ready.packages.retain(|package| is_at_its_from(package, installed));
            }
            let is_as_it_was = |app: &VendorAppCheckItem| !put_in_place.contains(&app.name);
            ready.apps.retain(is_as_it_was);
            ready.held.retain(is_as_it_was);
            ready.settled_at = ended_at;
        })
    }

    pub(super) fn waits_no_more(jobs: &Jobs, app: &str) -> Result<(), ActionError> {
        if !Self::file(jobs).exists() {
            return Ok(());
        }
        Self::settle(jobs, None, &[app.to_string()], now())
    }

    pub(super) fn leave_what_waits(
        jobs: &Jobs,
        installed: &HashMap<String, String>,
        machine: &Machine,
        now: u64,
    ) -> Result<(), ActionError> {
        let waits = |ready: &Self| {
            let mut left = ready.clone();
            left.packages.retain(|package| is_at_its_from(package, installed));
            left.apps
                .retain(|app| !machine.was_changed_between(&app.name, ready.checked_at, now));
            left.held
                .retain(|app| !machine.was_installed_or_removed_between(&app.name, ready.checked_at, now));
            left
        };
        let ready = Self::read(jobs);
        if waits(&ready) == ready {
            return Ok(());
        }
        change(jobs, |ready| *ready = waits(ready))
    }
}

fn is_at_its_from(package: &PendingPackage, installed: &HashMap<String, String>) -> bool {
    installed.get(&package.name) == package.from.as_ref()
}

fn change(jobs: &Jobs, change: impl FnOnce(&mut ReadyUpdates)) -> Result<(), ActionError> {
    let lock = lock_in(jobs.folder(), LOCK)?;
    lock.lock()
        .map_err(|e| ActionError::io(format!("Cannot keep the updates that are ready: {e}")))?;
    let mut ready = ReadyUpdates::read(jobs);
    change(&mut ready);
    keep(&ReadyUpdates::file(jobs), &ready)
}
