// SPDX-License-Identifier: MIT

use super::item::{AppItem, From, IconRef, ItemId, Mine, State, place};
use super::search::NOT_TESTED;
use super::setup::{self, of_the_app, turns_on};
use super::shelf::{CROWBAR, Shelf, VoidRow};
use super::system::{each_once, some_of};
use super::version::version_in;
use crowbar_actions::software::updates::listed;
use crowbar_actions::software::{PendingPackage, SoftwarePackage};
use crowbar_actions::text::size;
use crowbar_actions::vendor_apps::recipe::{TakenFrom, paragraphs};
use crowbar_actions::vendor_apps::{Held, VendorAppDetails};

const A_LITTLE: u64 = 5_000_000;
const ON_GITHUB: &str = "https://github.com/";
/// What is said of a web app that no installed browser can open.
pub const NO_BROWSER: &str = "None of your browsers can open it in a window of its own. Install Chromium for it.";
const A_SYSTEM_PACKAGE: &str = "Your yes once, to install a system package";
const SYSTEM_PACKAGES: &str = "Your yes once, to install system packages";
const RUNS_NOW: &str = "It is running now. Reopen it afterwards.";

/// What is read of one app or package once its page opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Details {
    App(Box<VendorAppDetails>),
    Web(Box<WebDetails>),
    Package(Box<PackageDetails>),
}

impl Details {
    /// What is read of an app of the catalog, a web app or not.
    pub fn of_an_app(&self) -> Option<&VendorAppDetails> {
        match self {
            Self::App(app) => Some(app),
            Self::Web(web) => Some(&web.app),
            Self::Package(_) => None,
        }
    }

    /// Whether no update takes the app until it is installed again.
    pub fn is_held(&self) -> bool {
        self.of_an_app().is_some_and(|app| app.held.is_some())
    }

    /// Takes a setup that was not done as done until it is read again, since
    /// the job that was at it has ended.
    pub fn forget_what_was_left(&mut self) {
        if let Self::App(app) = self
            && let Some(setup) = &mut app.setup
        {
            setup.unfinished = false;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebDetails {
    pub app: VendorAppDetails,
    /// The browser it opens in, or `None` when none that can is installed.
    pub browser: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageDetails {
    pub package: SoftwarePackage,
    /// The bytes an install would fetch, with everything it adds.
    pub download: Option<u64>,
    /// The other packages an install adds.
    pub also: Vec<String>,
    /// The IDs of the launcher entries of its apps that it brought and that are
    /// there now.
    pub opens: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub label: &'static str,
    pub value: String,
    pub small: Option<String>,
    /// Names, drawn small in the technical type.
    pub names: Option<String>,
}

fn fact(label: &'static str, value: impl Into<String>) -> Fact {
    Fact {
        label,
        value: value.into(),
        small: None,
        names: None,
    }
}

/// `item` with what its details say needs it, which they know better than the
/// lists do, and with no update while none takes it.
pub(super) fn as_told(item: &AppItem, details: Option<&Details>) -> AppItem {
    let knows = |app: &&VendorAppDetails| app.installed && app.removes_packages_error.is_none();
    let app = details.and_then(Details::of_an_app).filter(knows);
    let mut item = item.clone();
    if item.state == State::UpdateReady && details.is_some_and(Details::is_held) {
        item.state = State::Installed;
    }
    if let Some(setup) = app.and_then(|app| app.setup.as_ref()) {
        item.needed_by.clone_from(&setup.needed_by);
    }
    item
}

/// The apps in a Void package besides the one that names its page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Within {
    pub title: &'static str,
    pub apps: Vec<InIt>,
}

/// One app in a package. It comes and goes with the package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InIt {
    pub name: String,
    pub line: String,
    pub icon: IconRef,
    /// The ID of the launcher entry its **Open** starts, once it is there.
    pub opens: Option<String>,
}

pub(super) fn opens(item: &AppItem, details: Option<&Details>) -> Option<String> {
    let known = match details {
        Some(Details::Package(details)) if item.is_installed() && details.package.installed => {
            details.package.app.as_ref().map(|app| (&app.entry, details))
        }
        _ => None,
    };
    match known {
        Some((entry, details)) if item.opens.as_ref().is_none_or(|opens| opens == entry) => {
            details.opens.contains(entry).then(|| entry.clone())
        }
        _ => item.opens.clone(),
    }
}

pub(super) fn within(details: &Details, can_open: bool) -> Option<Within> {
    let Details::Package(details) = details else {
        return None;
    };
    let package = &details.package;
    let apps = package.other_apps.iter().map(|app| InIt {
        name: app.name.clone(),
        line: app.line.clone(),
        icon: IconRef::of_a_packaged(app),
        opens: Some(app.entry.clone()).filter(|entry| can_open && details.opens.contains(entry)),
    });
    (!package.other_apps.is_empty()).then(|| Within {
        title: if package.app.is_some() {
            "Also in it"
        } else {
            "Apps in it"
        },
        apps: apps.collect(),
    })
}

pub(super) fn what_it_has(item: &AppItem, details: Option<&Details>, shelf: &Shelf) -> Option<String> {
    let ItemId::Package(package) = &item.id else {
        return None;
    };
    let told = match details {
        Some(Details::Package(details)) => Some(&details.package),
        _ => None,
    };
    let told = told
        .into_iter()
        .flat_map(|package| package.app.as_deref().into_iter().chain(&package.other_apps));
    let mut apps = each_once(told.map(|app| app.name.as_str()));
    if apps.is_empty() {
        apps.extend(shelf.row(package).into_iter().flat_map(VoidRow::apps));
    }
    if apps.is_empty() && !item.is_technical() {
        apps.push(&item.name);
    }
    let says_no_more = matches!(apps[..], [only] if only.eq_ignore_ascii_case(package));
    (!apps.is_empty() && !says_no_more).then(|| format!("It has {}.", listed(&apps)))
}

pub(super) fn about(item: &AppItem, details: &Details) -> Vec<String> {
    if let Some(app) = details.of_an_app() {
        return app.about.as_deref().map_or_else(Vec::new, paragraphs);
    }
    if !item.needed_by.is_empty() || item.state == State::NotKnown {
        return Vec::new();
    }
    vec![NOT_TESTED.into()]
}

pub(super) fn facts(item: &AppItem, details: &Details, shelf: &Shelf) -> Vec<Fact> {
    let of_it = match details {
        Details::App(app) => of_an_app(item, app, shelf),
        Details::Web(web) => of_a_website(item, web),
        Details::Package(package) => of_a_package(item, package, shelf),
    };
    of_it.into_iter().flatten().collect()
}

fn of_an_app(item: &AppItem, app: &VendorAppDetails, shelf: &Shelf) -> Vec<Option<Fact>> {
    let is_own = item.mine != Mine::No;
    let is_new = !app.installed && item.can_be_installed();
    let of_void = app.setup.as_ref();
    let itself = item.packages.first().filter(|_| of_void.is_some());
    let adds = app
        .missing_packages
        .iter()
        .filter(|name| is_new && Some(*name) != itself);
    let adds: Vec<String> = adds.cloned().collect();
    let update = shelf
        .updates
        .apps
        .iter()
        .find(|ready| item.state == State::UpdateReady && ready.name == app.name);
    let latest = app.latest.as_ref().filter(|_| !app.installed && !is_own);
    let version = match (app.installed, latest) {
        (true, _) => app.version.as_ref().or(item.version.as_ref()),
        (false, latest) => latest.map(|latest| &latest.release),
    };
    let of_the_package = || {
        let is_it = |ready: &&PendingPackage| of_void.is_some() && Some(&ready.name) == itself;
        shelf.updates.packages.iter().find(is_it)?.to.as_ref()
    };
    let newer = update.and_then(|update| update.release.as_ref());
    let newer = newer.or_else(|| of_the_package().filter(|_| item.state == State::UpdateReady));
    let shown = |version| of_the_app(&item.from, version_in(version)).to_owned();
    let newer = newer.map(|newer| format!("{} is ready.", shown(newer)));
    let plain = match app.missing_packages.len() {
        0 | 1 => A_SYSTEM_PACKAGE,
        _ => SYSTEM_PACKAGES,
    };
    let runs = update.filter(|_| !app.running.is_empty()).map(|_| RUNS_NOW.to_owned());
    let of_the_update: Vec<String> = newer.into_iter().chain(runs).collect();
    let download = match update {
        Some(update) => update.download,
        None => latest.and_then(|latest| latest.bytes),
    };
    vec![
        Some(origin(item, app)),
        checked_by(app).filter(|_| is_own && !app.installed),
        its_commands(&app.commands).filter(|_| is_own && app.held.is_none()),
        adds_commands(&app.commands_added).filter(|_| is_own && app.held.is_none()),
        version.map(|version| Fact {
            small: (!of_the_update.is_empty()).then(|| of_the_update.join(" ")),
            ..fact("Version", shown(version))
        }),
        download.map(|bytes| fact("Download", size(bytes))),
        item.bytes
            .filter(|_| app.installed)
            .and_then(|bytes| installed_size(size(bytes))),
        also_adds(&adds, app.missing_packages_bytes.filter(|_| of_void.is_none())),
        turns_on(app).map(|words| fact("Also does", words)),
        is_new.then(|| Fact {
            small: is_own.then(|| match item.thread {
                Some(_) => "Recipes the Agent writes can never install the maker's files as root.".into(),
                None => "A recipe of your own can never install the maker's files as root.".into(),
            }),
            ..match of_void {
                Some(_) => fact("Needs", setup::needs(app).unwrap_or(plain)),
                None => fact("Needs", needs(adds.len(), app.system.is_some())),
            }
        }),
        match app.updates_itself {
            _ if app.held.is_some() => Some(fact("Updates", "Not until you install it again")),
            Some(true) => Some(fact("Updates", "It updates itself")),
            _ if item.has_no_recipe() => None,
            _ if app.system.is_some() => Some(fact("Updates", "When CrowbarOS lists a new release")),
            _ => is_own.then(|| fact("Updates", "With everything else")),
        },
        (app.installed && item.opens.is_none() && of_void.is_none()).then(|| {
            let program = app.links.keys().next().map_or(app.name.as_str(), String::as_str);
            fact("Start", format!("Type {program} in a terminal"))
        }),
        stays(&item.needed_by).map(|why| fact("Stays", why)),
        notes(app),
    ]
}

fn notes(app: &VendorAppDetails) -> Option<Fact> {
    (!app.notes.is_empty()).then(|| fact("Good to know", app.notes.join(" ")))
}

fn of_a_website(item: &AppItem, web: &WebDetails) -> Vec<Option<Fact>> {
    vec![
        Some(Fact {
            small: Some(match &web.browser {
                Some(browser) => format!("Opens in its own window in {browser}, with your sign-ins there."),
                None => NO_BROWSER.into(),
            }),
            ..origin(item, &web.app)
        }),
        (!web.app.installed).then(|| fact("Needs", needs(0, false))),
        notes(&web.app),
    ]
}

fn origin(item: &AppItem, app: &VendorAppDetails) -> Fact {
    let origin = app.origin.as_deref().unwrap_or_default();
    let github = origin.strip_prefix("github:");
    match &item.from {
        From::Maker(maker) => Fact {
            small: Some(match github {
                Some(repo) => format!("github.com/{repo}. The download must match the checksum published there."),
                None => format!(
                    "{}. The download must match the checksum {}.",
                    host(origin),
                    if app.system.is_some() {
                        "CrowbarOS lists".into()
                    } else {
                        format!("{maker} publishes")
                    }
                ),
            }),
            ..fact("From", maker)
        },
        From::Place(place) => {
            let latest = latest_from(app).filter(|_| !app.installed);
            let from = latest.or(app.taken_from.as_ref());
            from.map_or_else(|| fact("From", place), taken_from)
        }
        From::Web(place) => fact("From", place),
        From::Void => void(),
    }
}

fn latest_from(app: &VendorAppDetails) -> Option<&TakenFrom> {
    app.latest.as_ref()?.taken_from.as_ref()
}

fn taken_from(from: &TakenFrom) -> Fact {
    let is_on_github = from.address.starts_with(ON_GITHUB);
    let package = from.package.as_ref();
    let hosts: Vec<&str> = from.redirects.iter().map(String::as_str).collect();
    let small = [
        is_on_github.then(|| "Releases of this repository on GitHub.".to_owned()),
        package.map(|package| {
            format!(
                "The package {} of {}/{}.",
                package.name, package.suite, package.component
            )
        }),
        from.file
            .as_ref()
            .map(|file| format!("The file itself is at {}.", place(file))),
        from.checksum
            .as_ref()
            .map(|folder| format!("Its checksum is in {}.", place(folder))),
        from.latest
            .as_ref()
            .map(|folder| format!("Its latest version is read in {}.", place(folder))),
        (!from.redirects.is_empty()).then(|| format!("The files may come from {} instead.", listed(&hosts))),
    ];
    let small: Vec<String> = small.into_iter().flatten().collect();
    Fact {
        small: (!small.is_empty()).then(|| small.join(" ")),
        ..fact("From", place(&from.address))
    }
}

pub(super) fn its_commands(commands: &[String]) -> Option<Fact> {
    let value = match commands.len() {
        0 => return None,
        1 => "This command from its recipe, which can do anything you can",
        _ => "These commands from its recipe, which can do anything you can",
    };
    Some(Fact {
        names: Some(commands.join("\n")),
        ..fact("Runs", value)
    })
}

fn adds_commands(names: &[String]) -> Option<Fact> {
    let value = match names.len() {
        0 => return None,
        1 => "This command for your terminal",
        _ => "These commands for your terminal",
    };
    Some(Fact {
        names: Some(names.join(", ")),
        ..fact("Adds", value)
    })
}

pub(super) fn of_what_is_held(app: &VendorAppDetails, held: &Held) -> Vec<Fact> {
    let of_it = [
        Some(taken_from(&held.taken_from)),
        checked_by(app),
        its_commands(&app.commands),
        adds_commands(&app.commands_added),
        also_adds(&app.missing_packages, None),
    ];
    of_it.into_iter().flatten().collect()
}

fn host(origin: &str) -> &str {
    let rest = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    rest.split(['/', ' ', '?', '#']).next().unwrap_or(rest)
}

fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(char::to_uppercase);
    first.into_iter().flatten().chain(letters).collect()
}

fn checked_by(app: &VendorAppDetails) -> Option<Fact> {
    if let Some(latest) = &app.latest {
        return Some(Fact {
            small: Some("Looked up just now, and it is there.".into()),
            ..fact("Checked by", sentence(&latest.checksum_source))
        });
    }
    app.latest_error.as_ref().map(|why| fact("Checked by", why))
}

fn also_adds(names: &[String], bytes: Option<u64>) -> Option<Fact> {
    let little = if bytes.is_some_and(|bytes| bytes < A_LITTLE) {
        "small "
    } else {
        ""
    };
    let value = match names.len() {
        0 => return None,
        1 => format!("1 {little}Void package"),
        count => format!("{count} {little}Void packages"),
    };
    Some(Fact {
        names: Some(names.join(", ")),
        ..fact("Also adds", value)
    })
}

fn needs(adds: usize, has_system_files: bool) -> String {
    let packages = match adds {
        0 => None,
        1 => Some("the Void package".into()),
        _ => Some(format!("the {adds} Void packages")),
    };
    let files = has_system_files.then(|| "files that only root can change".into());
    let added: Vec<String> = packages.into_iter().chain(files).collect();
    if added.is_empty() {
        return "Nothing. It installs in your home folder".into();
    }
    format!("Your yes once, to add {}", added.join(" and "))
}

fn void() -> Fact {
    Fact {
        small: Some("Signed by Void, the system CrowbarOS is built on.".into()),
        ..fact("From", "Void Linux")
    }
}

fn of_a_package(item: &AppItem, details: &PackageDetails, shelf: &Shelf) -> Vec<Option<Fact>> {
    let package = &details.package;
    let installed = package.installed_version.as_ref();
    let is_new = installed.is_none();
    let newer = shelf
        .updates
        .packages
        .iter()
        .find(|ready| item.state == State::UpdateReady && ready.name == package.name)
        .and_then(|ready| ready.to.as_ref());
    vec![
        Some(void()),
        Some(Fact {
            small: newer.map(|newer| format!("{newer} is ready.")),
            ..fact("Version", installed.unwrap_or(&package.version))
        }),
        details
            .download
            .filter(|_| is_new)
            .map(|bytes| fact("Download", size(bytes))),
        match (item.bytes, &package.installed_size) {
            (Some(bytes), _) => installed_size(size(bytes)),
            (None, Some(told)) => installed_size(in_our_units(told)),
            (None, None) => None,
        },
        also_adds(&details.also, None).filter(|_| is_new),
        package.license.as_ref().map(|license| fact("Licence", license)),
        is_new.then(|| fact("Needs", A_SYSTEM_PACKAGE)),
        stays(&item.needed_by).map(|why| fact("Stays", why)),
    ]
}

fn installed_size(words: String) -> Option<Fact> {
    (words != size(0)).then(|| fact("Installed size", words))
}

fn in_our_units(told: &str) -> String {
    let digits = told.find(|c: char| !c.is_ascii_digit()).unwrap_or(told.len());
    let (count, unit) = told.split_at(digits);
    let of_1024 = match unit {
        "B" => 0,
        "KB" => 1,
        "MB" => 2,
        "GB" => 3,
        _ => return told.into(),
    };
    let bytes = count
        .parse::<u64>()
        .ok()
        .and_then(|count| count.checked_mul(1 << (10 * of_1024)));
    bytes.map_or_else(|| told.into(), size)
}

/// Why an installed package cannot be removed, or `None` for one that can.
pub(super) fn stays(needed_by: &[String]) -> Option<String> {
    let named: Vec<&str> = needed_by.iter().map(String::as_str).collect();
    match &named[..] {
        [] => None,
        [CROWBAR] => Some("Part of CrowbarOS".into()),
        [only] => Some(format!("{only} needs it")),
        named => Some(format!("{} need it", some_of(named))),
    }
}
