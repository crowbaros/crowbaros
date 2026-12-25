// SPDX-License-Identifier: MIT

use super::act::{Act, Route};
use super::facts;
pub use super::facts::{Details, Fact, InIt, NO_BROWSER, PackageDetails, WebDetails, Within};
use super::item::{AppItem, FILES_MISSING, From, IconRef, ItemId, Mine, State, WEB_APP};
use super::job::{Doing, How, JobView};
use super::shelf::{Loaded, Shelf};
use super::system::SystemRow;
use crowbar_actions::apps::end_of_host;

/// The page of an app or a package, in the order it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppPage {
    pub name: String,
    /// Whether the name is a package's own, drawn in the technical type.
    pub is_technical: bool,
    /// The Void package it is in, beside the name of its app.
    pub package: Option<String>,
    pub line: String,
    pub icon: IconRef,
    pub head: Head,
    pub panels: Vec<Panel>,
    pub about: Vec<String>,
    pub facts: Vec<Fact>,
    pub within: Option<Within>,
    /// The text of the person's own recipe.
    pub recipe: Option<String>,
    /// Why the facts are not all there: `Reading…`, or what failed.
    pub missing: Option<Missing>,
}

/// What stands beside the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    Job(JobView),
    Buttons(Vec<Button>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    /// What a screen reader says: `Install Spotify`.
    pub name: String,
    pub act: Act,
    pub look: Look,
    /// Why it cannot be used now.
    pub blocked: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The one primary action of a page.
    Primary,
    Plain,
    /// Plain without an edge, for what is done already.
    Quiet,
}

/// Words set apart above the facts, with what to do about them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    pub title: String,
    pub words: String,
    /// Whether something failed, or another app needs the person's attention.
    pub is_alert: bool,
    pub button: Option<Button>,
    /// What **Details** holds: what the job printed.
    pub printed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    Reading,
    Failed(String),
}

/// What stands at the end of an app's row in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowEnd {
    Percent(u8),
    /// The job for it, before it can say how far it is.
    Working,
    Button(Button),
    /// It is there, and there is nothing to do with it from a list.
    Installed,
    Nothing,
}

const WAITS: &str = "It waits for the network.";

const LONGEST_IN_THE_SIDEBAR: usize = 40;
const LONGEST_IN_THE_BAR: usize = 28;

/// What runs now, for the pages that are not about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Working {
    pub name: String,
    /// The host of a website that CrowbarOS doesn't ship, whole or its end.
    pub host: Option<String>,
    /// What it does, as a screen reader names it.
    pub title: String,
    pub stage: &'static str,
    pub percent: Option<u8>,
    /// The page that shows it.
    pub at: Route,
    short: String,
}

impl Working {
    /// `Downloading · 62%`.
    pub fn how_far(&self) -> String {
        with_percent(self.stage, self.percent)
    }

    /// `Installing Spotify · 62%`. A website goes by its host there, since one
    /// line has no room for its name too.
    pub fn in_short(&self) -> String {
        with_percent(&self.short, self.percent)
    }
}

fn with_percent(words: &str, percent: Option<u8>) -> String {
    percent.map_or_else(|| words.to_owned(), |percent| format!("{words} · {percent}%"))
}

pub fn working(shelf: &Shelf) -> Option<Working> {
    if let Some(update) = shelf.updating {
        let title = "Updating everything";
        return Some(Working {
            name: title.into(),
            host: None,
            title: title.into(),
            short: title.into(),
            stage: update.stage,
            percent: update.percent,
            at: Route::Updates,
        });
    }
    let job = shelf.job.as_ref().filter(|job| job.ended.is_none())?;
    let (name, host) = match job.website() {
        Some((name, host)) => (name.to_owned(), Some(host)),
        None => shelf
            .item(&job.item)
            .and_then(|app| Some((app.named_host()?, app.name)))
            .map_or_else(|| (job.name.clone(), None), |(host, name)| (name, Some(host))),
    };
    let short = host.as_deref().map_or_else(
        || job.title(),
        |host| format!("{} {}", job.doing.words(), end_of_host(host, LONGEST_IN_THE_BAR)),
    );
    Some(Working {
        name,
        host: host.map(|host| end_of_host(&host, LONGEST_IN_THE_SIDEBAR)),
        title: job.title(),
        short,
        stage: job.stage,
        percent: job.percent,
        at: Route::of(&job.item),
    })
}

/// Why nothing else can begin now, or `None` when something can.
pub fn busy(shelf: &Shelf) -> Option<String> {
    if shelf.updating.is_some() {
        return Some("An update is running. One at a time.".into());
    }
    let job = shelf.job.as_ref().filter(|job| job.ended.is_none())?;
    Some(format!("{} is being {}. One at a time.", job.name, job.doing.done()))
}

pub(super) fn blocked(shelf: &Shelf, needs_network: bool) -> Option<String> {
    busy(shelf).or_else(|| (needs_network && !shelf.online).then(|| WAITS.into()))
}

fn running<'a>(id: &ItemId, shelf: &'a Shelf) -> Option<&'a JobView> {
    shelf.under_way().filter(|job| job.item == *id)
}

fn button(label: &str, about: &str, act: Act, look: Look, blocked: Option<String>) -> Button {
    let (verb, dots) = match label.strip_suffix('…') {
        Some(verb) => (verb, "…"),
        None => (label, ""),
    };
    Button {
        label: label.into(),
        name: format!("{verb} {about}{dots}"),
        act,
        look,
        blocked,
    }
}

fn install(id: &ItemId, name: &str, look: Look, shelf: &Shelf) -> Button {
    button("Install", name, Act::Install(id.clone()), look, blocked(shelf, true))
}

pub fn row_end(item: &AppItem, shelf: &Shelf) -> RowEnd {
    if let Some(job) = running(&item.id, shelf) {
        return job.percent.map_or(RowEnd::Working, RowEnd::Percent);
    }
    if item.can_be_installed() {
        return RowEnd::Button(install(&item.id, &item.label(), Look::Plain, shelf));
    }
    match (&item.opens, item.state) {
        (Some(entry), _) => RowEnd::Button(open(item, entry, Look::Quiet)),
        (None, State::NotKnown | State::NotInstalled | State::FilesMissing) => RowEnd::Nothing,
        (None, State::Installed | State::UpdateReady) => RowEnd::Installed,
    }
}

/// What stands at the end of a package's row, which has no [`AppItem`] of its
/// own.
pub fn package_end(name: &str, shelf: &Shelf) -> RowEnd {
    let id = ItemId::Package(name.into());
    match running(&id, shelf) {
        Some(job) => job.percent.map_or(RowEnd::Working, RowEnd::Percent),
        None if shelf.packages.ready().is_none() => RowEnd::Nothing,
        None if shelf.package(name).is_some() => RowEnd::Installed,
        None => RowEnd::Button(install(&id, name, Look::Plain, shelf)),
    }
}

/// The button that asks whether to remove an installed app, or `None` for one
/// that stays.
pub fn remove_button(item: &AppItem, shelf: &Shelf) -> Option<Button> {
    let can_go = item.can_be_removed() && item.needed_by.is_empty();
    let ask = Act::Go(Route::Remove(item.id.clone()));
    can_go.then(|| button("Remove…", &item.label(), ask, Look::Quiet, busy(shelf)))
}

/// Asks to remove an installed package, or the app of the catalog that is made
/// of it. `None` for one that something needs.
pub fn remove_package_button(row: &SystemRow, shelf: &Shelf) -> Option<Button> {
    if !row.why.can_be_removed() {
        return None;
    }
    match shelf.apps().find(|app| app.packages.contains(&row.name)) {
        Some(app) => remove_button(app, shelf),
        None => remove_button(&shelf.item(&ItemId::Package(row.name.clone()))?, shelf),
    }
}

fn open(item: &AppItem, entry: &str, look: Look) -> Button {
    let app = match &item.id {
        ItemId::App(_) | ItemId::Website(_) => item.label(),
        ItemId::Package(_) => item.name.clone(),
    };
    button("Open", &app, Act::Open(entry.into()), look, None)
}

/// The button that starts one of the apps in a package, or `None` while it is
/// not there.
pub fn open_button(app: &InIt) -> Option<Button> {
    let entry = app.opens.clone()?;
    Some(button("Open", &app.name, Act::Open(entry), Look::Quiet, None))
}

fn buttons(item: &AppItem, shelf: &Shelf) -> Vec<Button> {
    let mut buttons = Vec::new();
    if item.state == State::NotKnown {
        return buttons;
    }
    if item.can_be_installed() {
        buttons.push(install(&item.id, &item.label(), Look::Primary, shelf));
    }
    if item.state == State::NotInstalled {
        if item.mine != Mine::No {
            let discard = Act::Discard(item.id.name().into());
            buttons.push(button(
                "Discard recipe",
                &item.label(),
                discard,
                Look::Plain,
                busy(shelf),
            ));
        }
        return buttons;
    }
    if item.state == State::UpdateReady && matches!(item.id, ItemId::App(_)) {
        let update = Act::Update(item.id.clone());
        buttons.push(button(
            "Update",
            &item.label(),
            update,
            Look::Primary,
            blocked(shelf, true),
        ));
    }
    if let Some(entry) = &item.opens {
        let look = if buttons.is_empty() { Look::Primary } else { Look::Plain };
        buttons.push(open(item, entry, look));
    }
    buttons.extend(remove_button(item, shelf).map(|remove| Button {
        look: Look::Plain,
        ..remove
    }));
    buttons
}

/// The page of `item`. `details` may still be on their way: what is known
/// without them is shown first.
pub fn page(item: &AppItem, details: &Loaded<Details>, shelf: &Shelf) -> AppPage {
    let read = details.ready();
    let item = &AppItem {
        opens: facts::opens(item, read),
        ..facts::with_needs(item, read)
    };
    let job = running(&item.id, shelf);
    AppPage {
        name: item.name.clone(),
        is_technical: item.is_technical(),
        package: item.package().map(str::to_owned),
        line: if item.is_web() {
            format!("{} · {WEB_APP}", item.line)
        } else {
            item.line.clone()
        },
        icon: item.icon.clone(),
        head: match job {
            Some(job) => Head::Job(job.clone()),
            None => Head::Buttons(buttons(item, shelf)),
        },
        panels: panels(item, read, shelf),
        about: read.map_or_else(Vec::new, |read| facts::about(item, read)),
        facts: read.map_or_else(Vec::new, |read| facts::facts(item, read, shelf)),
        within: read.and_then(|read| facts::within(read, item.is_installed() && job.is_none())),
        recipe: read
            .and_then(Details::of_an_app)
            .filter(|_| item.mine != Mine::No)
            .and_then(|app| app.toml.clone()),
        missing: missing(item, details, shelf),
    }
}

fn missing(item: &AppItem, details: &Loaded<Details>, shelf: &Shelf) -> Option<Missing> {
    match details {
        Loaded::Loading => Some(Missing::Reading),
        Loaded::Failed(why) => Some(Missing::Failed(why.clone())),
        Loaded::Ready(Details::App(app))
            if item.can_be_installed() && !app.installed && app.latest.is_none() && shelf.online =>
        {
            match &app.latest_error {
                None => Some(Missing::Reading),
                Some(why) if item.mine == Mine::No => Some(Missing::Failed(why.clone())),
                Some(_) => None,
            }
        }
        Loaded::Ready(_) => None,
    }
}

fn panels(item: &AppItem, details: Option<&Details>, shelf: &Shelf) -> Vec<Panel> {
    let job = shelf.job.as_ref().filter(|job| job.item == item.id);
    let ended = job.and_then(|job| result(job, shelf));
    let unfinished = unfinished_setup(item, details, shelf);
    let of_the_setup = match (ended, unfinished) {
        (Some(ended), Some(Panel { button, .. })) => Some(Panel { button, ..ended }),
        (ended, unfinished) => ended.or(unfinished),
    };
    let standing = no_recipe(item, details)
        .or_else(|| own_recipe(item))
        .or_else(|| waiting_update(item));
    of_the_setup
        .into_iter()
        .chain(files_missing(item, details))
        .chain(standing)
        .collect()
}

fn unfinished_setup(item: &AppItem, details: Option<&Details>, shelf: &Shelf) -> Option<Panel> {
    let setup = details?.of_an_app()?.setup.as_ref()?;
    let can_finish = item.is_installed() && !item.has_no_recipe() && running(&item.id, shelf).is_none();
    (setup.unfinished && can_finish).then(|| {
        let label = item.label();
        Panel {
            title: format!("{label} isn't fully set up"),
            words: "Part of its setup is not done. Install it again to finish that.".into(),
            is_alert: false,
            button: Some(Button {
                label: "Install again".into(),
                name: format!("Install {label} again"),
                ..install(&item.id, &label, Look::Plain, shelf)
            }),
            printed: None,
        }
    })
}

/// What a job that ended has to tell the person, or `None` when the lists and
/// the app's page show all there is to know.
pub fn result(job: &JobView, shelf: &Shelf) -> Option<Panel> {
    let ended = job.ended.as_ref()?;
    let done = job.doing.done();
    let is_done = format!("{} is {done}", job.name);
    let item = shelf.item(&job.item);
    let is_there = item.as_ref().map(|item| item.state);
    let it_went = job.doing == Doing::Remove && (is_there == Some(State::NotInstalled) || shelf.is_gone(&job.item));
    let has_its_package = |item: &AppItem| item.from == From::Void && item.is_installed();
    let is_there_all_the_same = job.doing == Doing::Install && item.as_ref().is_some_and(has_its_package);
    let why = ended.why.as_deref();
    let why = why.map(|why| why.strip_prefix(&format!("{is_done}. ")).unwrap_or(why));
    let mut words: Vec<&str> = why.into_iter().collect();
    words.extend(ended.notes.iter().map(String::as_str));
    if words.is_empty() {
        return None;
    }
    Some(Panel {
        title: match ended.how {
            How::Done => is_done,
            How::Failed if it_went => is_done,
            _ if is_there_all_the_same => is_done,
            How::CalledOff | How::Failed | How::CutShort => format!("{} wasn't {done}", job.name),
        },
        words: words.join(" "),
        is_alert: ended.how != How::CalledOff,
        button: None,
        printed: ended.printed.clone(),
    })
}

/// What is said once the person's own recipe of `app` is discarded.
pub fn in_the_trash(app: &str) -> String {
    format!("{app}.toml is in the Trash.")
}

fn files_missing(item: &AppItem, details: Option<&Details>) -> Option<Panel> {
    if item.state != State::FilesMissing {
        return None;
    }
    let system = details.and_then(Details::of_an_app).and_then(|app| app.system.as_ref());
    let folder = system.and_then(|system| system.folder.as_deref());
    let gone = format!(
        "{} is gone, as after a snapshot is restored.",
        folder.unwrap_or("The folder they were in")
    );
    let next = match refusal(details) {
        _ if item.can_be_installed() => "Install the app again, or remove it.".into(),
        Some(why) => format!("You can only remove the app: {why}"),
        None => format!("{}, so you can only remove the app.", item.line),
    };
    Some(Panel {
        title: FILES_MISSING.into(),
        words: format!("{gone} {next}"),
        is_alert: true,
        button: None,
        printed: None,
    })
}

fn refusal(details: Option<&Details>) -> Option<&str> {
    details?.of_an_app()?.recipe_error.as_deref()
}

fn no_recipe(item: &AppItem, details: Option<&Details>) -> Option<Panel> {
    if !item.has_no_recipe() || item.state == State::FilesMissing {
        return None;
    }
    let refused = refusal(details);
    let still = match item.from {
        From::Web(_) => "It still works. You can remove it.",
        From::Void => "It still works, and it is updated with the system. You can remove it.",
        From::Maker(_) | From::Place(_) => "It still works, and nothing updates it. You can remove it.",
    };
    let what = item.line.rsplit(" · ").next();
    Some(Panel {
        title: what.unwrap_or(&item.line).to_owned(),
        words: refused.map_or_else(|| still.into(), |why| format!("{why} {still}")),
        is_alert: false,
        button: None,
        printed: None,
    })
}

fn own_recipe(item: &AppItem) -> Option<Panel> {
    let Mine::Own { replaces_shipped } = item.mine else {
        return None;
    };
    let replaces = if replaces_shipped {
        format!(" It replaces CrowbarOS's own for {}.", item.name)
    } else {
        String::new()
    };
    let check = if item.is_web() {
        "Check that this is the website you expect."
    } else {
        "Check that this is where you expect it to come from."
    };
    Some(Panel {
        title: "A recipe in your own folder".into(),
        words: format!(
            "CrowbarOS hasn't tested it. {check} The recipe is {}.toml.{replaces}",
            item.id.name()
        ),
        is_alert: false,
        button: None,
        printed: None,
    })
}

fn waiting_update(item: &AppItem) -> Option<Panel> {
    let comes_with_the_rest = item.state == State::UpdateReady && matches!(item.id, ItemId::Package(_));
    comes_with_the_rest.then(|| Panel {
        title: "An update is ready".into(),
        words: "Void's packages are updated together, never one alone.".into(),
        is_alert: false,
        button: Some(Button {
            name: "See updates".into(),
            ..button("See updates", "", Act::Go(Route::Updates), Look::Plain, None)
        }),
        printed: None,
    })
}

impl Doing {
    pub(super) const fn done(self) -> &'static str {
        match self {
            Self::Add => "added",
            Self::Install => "installed",
            Self::Update => "updated",
            Self::Remove => "removed",
        }
    }
}
