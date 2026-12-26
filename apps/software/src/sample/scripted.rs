// SPDX-License-Identifier: MIT

use super::details::once_added;
use super::{catalog, details_from, installed, installing, packages_with, updates, void_from};
use crate::calls::website::{Awaited, Hears};
use crate::calls::{Machine, Said, Tell, Watching};
use crate::model::item::ItemId;
use crate::model::job::JobView;
use crate::model::page::Details;
use crate::model::shelf::{Loaded, Part, Reading};
use crowbar_actions::job::JobRequest;
use crowbar_vendor_apps::{InUse, LookedUp};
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
    steps: HashMap<String, Said<bool>>,
    refusal: Option<String>,
    begun: Option<Reading>,
    not_sent: Option<String>,
    asked: Vec<Asked>,
    tell: Option<Tell>,
    sites: HashMap<String, Site>,
    look_ups: Vec<Request<LookedUp>>,
    drawings: Vec<Request<Vec<u8>>>,
}

struct Site {
    answers: Vec<Said<LookedUp>>,
    has_more: bool,
}

struct Request<T> {
    tell: Hears<Said<T>>,
    goes_on: Box<dyn Fn() -> bool + Send>,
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
    LookUp(String),
    DrawIcon(PathBuf),
    IsStepDone(String),
    BeginStep(String),
    Agent(String),
    Thread(String),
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

    /// What `app` answers from now on when it is asked about the step it leaves
    /// to the person. It is not done until this says so.
    pub fn step(&self, app: &str, is_done: Said<bool>) {
        self.script().steps.insert(app.into(), is_done);
    }

    /// Refuses every act from now on, for this reason.
    pub fn refuse(&self, why: &str) {
        self.script().refusal = Some(why.into());
    }

    /// Answers every look-up of `typed` with these, in order, and then nothing
    /// more. Any other stays open for [`Scripted::finds`].
    pub fn has_site(&self, typed: &str, answers: Vec<Said<LookedUp>>) {
        let site = Site {
            answers,
            has_more: false,
        };
        self.script().sites.insert(typed.into(), site);
    }

    /// Answers every look-up of `typed` with these, in order, and leaves it
    /// open.
    pub fn finds_later(&self, typed: &str, answers: Vec<Said<LookedUp>>) {
        let site = Site {
            answers,
            has_more: true,
        };
        self.script().sites.insert(typed.into(), site);
    }

    /// Answers the look-up that began as the `nth` of those that stayed open,
    /// whether or not anybody still waits for it.
    pub fn finds(&self, nth: usize, answer: Said<LookedUp>) {
        (self.script().look_ups[nth].tell)(answer);
    }

    /// Whether anybody still waits for the `nth` look-up that stayed open.
    pub fn is_wanted(&self, nth: usize) -> bool {
        (self.script().look_ups[nth].goes_on)()
    }

    /// Ends every look-up that stayed open, with no more answers.
    pub fn ends_looking(&self) {
        self.script().look_ups.clear();
    }

    /// Answers the request to draw an icon that was the `nth`.
    pub fn draws(&self, nth: usize, picture: Said<Vec<u8>>) {
        (self.script().drawings[nth].tell)(picture);
    }

    /// Whether anybody still waits for the `nth` icon to be drawn.
    pub fn is_drawing(&self, nth: usize) -> bool {
        (self.script().drawings[nth].goes_on)()
    }

    /// Has the next job that is started read as this from then on.
    pub fn begins(&self, app: JobView) {
        let app = Some(app);
        self.script().begun = Some(Reading::Job { app, updating: None });
    }

    /// Leaves what the Agent is asked in a draft from now on, for this reason.
    pub fn sends_nothing(&self, why: &str) {
        self.script().not_sent = Some(why.into());
    }

    /// What was asked since the last time, in order.
    pub fn asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.script().asked)
    }

    fn of_the_step(&self, app: &str, asked: Asked) -> Said<bool> {
        let mut script = self.script();
        script.asked.push(asked);
        script.steps.get(app).cloned().unwrap_or(Ok(false))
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
        let mut told = script.told(id);
        if let (false, Ok(Details::App(app))) = (release, &mut told) {
            (app.latest, app.latest_error) = (None, None);
        }
        told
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
        self.act(Asked::Start(request.clone()))?;
        let mut script = self.script();
        if let Some(job) = script.begun.take() {
            script.readings.insert(Part::Job, job);
        }
        Ok(installing().job)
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

    fn look_up_site(&self, typed: &str, tell: Hears<Said<LookedUp>>) -> Awaited {
        let looking = Awaited::default();
        let mut script = self.script();
        script.asked.push(Asked::LookUp(typed.into()));
        let site = script.sites.get(typed);
        site.into_iter().flat_map(|site| &site.answers).cloned().for_each(&tell);
        if site.is_none_or(|site| site.has_more) {
            let goes_on = Box::new(looking.goes_on());
            script.look_ups.push(Request { tell, goes_on });
        }
        looking
    }

    fn draw_icon(&self, file: &Path, tell: Hears<Said<Vec<u8>>>) -> Awaited {
        let drawing = Awaited::default();
        let goes_on = Box::new(drawing.goes_on());
        let mut script = self.script();
        script.asked.push(Asked::DrawIcon(file.into()));
        script.drawings.push(Request { tell, goes_on });
        drawing
    }

    fn is_step_done(&self, app: &str) -> Said<bool> {
        self.of_the_step(app, Asked::IsStepDone(app.into()))
    }

    fn begin_step(&self, app: &str) -> Said<bool> {
        self.of_the_step(app, Asked::BeginStep(app.into()))
    }

    fn ask_agent(&self, app: &str) -> Said<Option<String>> {
        self.act(Asked::Agent(app.into()))?;
        Ok(self.script().not_sent.clone())
    }

    fn open_thread(&self, thread: &str) -> Said<()> {
        self.act(Asked::Thread(thread.into()))
    }
}
