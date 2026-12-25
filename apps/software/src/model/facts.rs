// SPDX-License-Identifier: MIT

use super::item::{AppItem, From, Mine, State};
use super::search::NOT_TESTED;
use super::shelf::{CROWBAR, Shelf};
use super::version::version_in;
use crowbar_actions::software::SoftwarePackage;
use crowbar_actions::software::updates::listed;
use crowbar_actions::text::size;
use crowbar_actions::vendor_apps::VendorAppDetails;
use crowbar_actions::vendor_apps::recipe::paragraphs;

const A_LITTLE: u64 = 5_000_000;
const NAMED_AT_MOST: usize = 3;
/// What is said of a web app that no installed browser can open.
pub const NO_BROWSER: &str = "None of your browsers can open it in a window of its own. Install Chromium for it.";
const A_SYSTEM_PACKAGE: &str = "Your yes once, to install a system package";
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

/// `item` with what its details say needs it.
pub(super) fn with_needs(item: &AppItem, details: Option<&Details>) -> AppItem {
    let setup = details.and_then(Details::of_an_app).and_then(|app| app.setup.as_ref());
    let mut item = item.clone();
    item.needed_by
        .extend(setup.map_or_default(|setup| setup.needed_by.clone()));
    item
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
    let of_void = app.setup.as_ref();
    let itself = item.packages.first().filter(|_| of_void.is_some());
    let adds = app
        .missing_packages
        .iter()
        .filter(|name| !app.installed && Some(*name) != itself);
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
    let newer = update.and_then(|update| update.release.as_ref());
    let newer = newer.map(|newer| format!("{} is ready.", version_in(newer)));
    let runs = update.filter(|_| !app.running.is_empty()).map(|_| RUNS_NOW.to_owned());
    let of_the_update: Vec<String> = newer.into_iter().chain(runs).collect();
    let download = match update {
        Some(update) => update.download,
        None => latest.and_then(|latest| latest.bytes),
    };
    vec![
        Some(origin(item, app)),
        checked_by(app).filter(|_| is_own && !app.installed),
        version.map(|version| Fact {
            small: (!of_the_update.is_empty()).then(|| of_the_update.join(" ")),
            ..fact("Version", version_in(version))
        }),
        download.map(|bytes| fact("Download", size(bytes))),
        item.bytes
            .filter(|_| app.installed)
            .and_then(|bytes| installed_size(size(bytes))),
        also_adds(&adds, app.missing_packages_bytes.filter(|_| of_void.is_none())),
        (!app.installed).then(|| Fact {
            small: is_own.then(|| "A recipe of your own can never install the maker's files as root.".into()),
            ..match of_void {
                Some(setup) if !(setup.services.is_empty() && app.root_install.is_empty()) => {
                    fact("Needs", "Your yes once, to install it and set it up")
                }
                Some(_) => fact("Needs", A_SYSTEM_PACKAGE),
                None => fact("Needs", needs(adds.len())),
            }
        }),
        match app.updates_itself {
            Some(true) => Some(fact("Updates", "It updates itself")),
            _ => (is_own && !item.has_no_recipe()).then(|| fact("Updates", "With everything else")),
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
        (!web.app.installed).then(|| fact("Needs", needs(0))),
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
                    "{}. The download must match the checksum {maker} publishes.",
                    host(origin)
                ),
            }),
            ..fact("From", maker)
        },
        From::Place(place) => Fact {
            small: github.map(|_| "The project's own releases on GitHub.".into()),
            ..fact("From", place)
        },
        From::Web(place) => fact("From", place),
        From::Void => void(),
    }
}

fn host(origin: &str) -> &str {
    let rest = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    rest.split(['/', ' ', '?', '#']).next().unwrap_or(rest)
}

fn checked_by(app: &VendorAppDetails) -> Option<Fact> {
    if let Some(latest) = &app.latest {
        return Some(Fact {
            small: Some("Looked up just now, and it is there.".into()),
            ..fact("Checked by", &latest.checksum_source)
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

fn needs(adds: usize) -> String {
    match adds {
        0 => "Nothing. It installs in your home folder".into(),
        1 => "Your yes once, to add the Void package".into(),
        _ => format!("Your yes once, to add the {adds} Void packages"),
    }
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
    let named: Vec<&str> = needed_by.iter().take(NAMED_AT_MOST).map(String::as_str).collect();
    match (needed_by.len(), &named[..]) {
        (0, _) => None,
        (1, [CROWBAR]) => Some("Part of CrowbarOS".into()),
        (1, [only]) => Some(format!("{only} needs it")),
        (count, named) if count == named.len() => Some(format!("{} need it", listed(named))),
        (count, named) => {
            let others = count - named.len();
            let rest = if others == 1 {
                "1 other".into()
            } else {
                format!("{others} others")
            };
            Some(format!("{} and {rest} need it", named.join(", ")))
        }
    }
}
