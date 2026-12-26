// SPDX-License-Identifier: MIT

use super::details::once_added;
use super::{catalog, details_from, installed, installing, packages_with, updates, void_from};
use crate::calls::{Machine, Said, Tell, Watching};
use crate::model::item::ItemId;
use crate::model::page::Details;
use crate::model::shelf::{Loaded, Part, Reading};
use crowbar_actions::job::JobRequest;
use crowbar_vendor_apps::InUse;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A machine that answers what it was told to and writes down what it was
/// asked.
pub struct Scripted(Mutex<Script>);

#[derive(Default)]
struct Script {
    icons: PathBuf,
    readings: HashMap<Part, Reading>,
    details: HashMap<ItemId, Said<Details>>,
    owners: HashMap<String, Said<ItemId>>,
    refusal: Option<String>,
    asked: Vec<Asked>,
    tell: Option<Tell>,
}

impl Script {
    fn told(&self, id: &ItemId) -> Said<Details> {
        if let Some(told) = self.details.get(id) {
            return told.clone();
        }
        let told = details_from(id, &self.icons).ok_or("There is no such app.")?;
        Ok(match told {
            Details::Package(package) if self.has(id.name()) => Details::Package(Box::new(once_added(*package))),
            told => told,
        })
    }

    fn has(&self, package: &str) -> bool {
        let Some(Reading::Packages(Loaded::Ready(there))) = self.readings.get(&Part::Packages) else {
            return false;
        };
        there.rows.iter().any(|row| row.name == package)
    }
}

/// A call that a [`Scripted`] machine was given, but for its reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    Show { id: ItemId, release: bool },
    InUse(String),
    Start(JobRequest),
    Cancel(String),
    Seen(String),
    Open(String),
    Discard(String),
}

impl Scripted {
    /// The machine of the design's pictures, with the app icons in `icons`.
    pub fn new(icons: &Path) -> Self {
        let readings = [
            (
                Part::Catalog,
                Reading::Catalog {
                    apps: catalog(icons),
                    warnings: Vec::new(),
                },
            ),
            (Part::Installed, Reading::Installed(Loaded::Ready(installed()))),
            (
                Part::Packages,
                Reading::Packages(Loaded::Ready(packages_with(&[], icons))),
            ),
            (Part::Void, Reading::Void(Loaded::Ready(void_from(icons)))),
            (Part::Updates, Reading::Updates(updates::ready(0))),
            (
                Part::Job,
                Reading::Job {
                    app: None,
                    updating: None,
                },
            ),
            (Part::Network, Reading::Network { online: true }),
        ];
        Self(Mutex::new(Script {
            icons: icons.into(),
            readings: readings.into(),
            ..Script::default()
        }))
    }

    fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what a part reads as, and tells the window.
    pub fn set(&self, part: Part, reading: Reading) {
        let tell = {
            let mut script = self.script();
            script.readings.insert(part, reading);
            script.tell.clone()
        };
        if let Some(tell) = tell {
            tell(part);
        }
    }

    /// Changes what a page is told of `id`.
    pub fn say(&self, id: ItemId, details: Said<Details>) {
        self.script().details.insert(id, details);
    }

    pub fn owns(&self, entry: &str, id: ItemId) {
        self.script().owners.insert(entry.into(), Ok(id));
    }

    /// Fails to look up what brought `entry`, for this reason.
    pub fn cannot_look_up(&self, entry: &str, why: &str) {
        self.script().owners.insert(entry.into(), Err(why.into()));
    }

    /// Refuses every act from now on, for this reason.
    pub fn refuse(&self, why: &str) {
        self.script().refusal = Some(why.into());
    }

    /// What was asked since the last time, in order.
    pub fn asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.script().asked)
    }

    fn act(&self, asked: Asked) -> Said<()> {
        let mut script = self.script();
        script.asked.push(asked);
        script.refusal.clone().map_or(Ok(()), Err)
    }
}

impl Machine for Scripted {
    fn read(&self, part: Part) -> Reading {
        self.script().readings[&part].clone()
    }

    fn watch(&self, tell: Tell) -> Watching {
        self.script().tell = Some(tell);
        Watching::default()
    }

    fn show(&self, id: &ItemId, release: bool) -> Said<Details> {
        let mut script = self.script();
        script.asked.push(Asked::Show {
            id: id.clone(),
            release,
        });
        script.told(id)
    }

    fn in_use(&self, app: &str) -> Option<InUse> {
        let mut script = self.script();
        script.asked.push(Asked::InUse(app.into()));
        let told = script.told(&ItemId::App(app.into())).ok()?;
        let app = told.of_an_app()?;
        Some(InUse {
            running: app.running.clone(),
            trash_waits_for: app.trash_waits_for.clone(),
        })
    }

    fn owner_of(&self, entry: &str) -> Said<Option<ItemId>> {
        self.script().owners.get(entry).cloned().transpose()
    }

    fn start(&self, request: &JobRequest) -> Said<String> {
        self.act(Asked::Start(request.clone())).map(|()| installing().job)
    }

    fn cancel(&self, job: &str) -> Said<()> {
        self.act(Asked::Cancel(job.into()))
    }

    fn seen(&self, job: &str) -> Said<()> {
        self.act(Asked::Seen(job.into()))
    }

    fn open(&self, entry: &str) -> Said<()> {
        self.act(Asked::Open(entry.into()))
    }

    fn discard(&self, app: &str) -> Said<()> {
        self.act(Asked::Discard(app.into()))
    }
}
