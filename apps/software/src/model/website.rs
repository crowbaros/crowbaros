// SPDX-License-Identifier: MIT
//! The form that adds a website: what is typed, what was found at the address,
//! and what can be done next. The websites that are apps already are in the
//! [`Shelf`] with the other apps.

use super::act::{Act, FormAct, Route};
use super::address::line;
use super::item::{AppItem, From, IconRef, ItemId, Mine, Picture, Symbol};
use super::job::{How, JobView};
use super::page::{Button, Look as ButtonLook, blocked};
use super::shelf::Shelf;
use crowbar_actions::text::printable;
use crowbar_actions::vendor_apps::recipe::check_app_name;
use crowbar_vendor_apps::{LookedUp, Website, website_address};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const ADD_A_WEBSITE: &str = "Add a website";
pub const ADD_IT: &str = "Add it as a website";
const NO_ANSWER: &str = "It can't be looked up right now. Try again.";
const NO_PICKER: &str = "A file can't be chosen right now. Try again.";
/// What is said when the chosen file could neither be drawn nor refused.
pub const NOT_DRAWN: &str = "The file can't be read right now. Try again.";

const HELP: &str = "The address of any website, such as calendar.google.com.";
const HOW_TO_LOOK: &str = "Press Enter to look up its name and icon.";
const LOOKING: &str = "Looking it up…";
const STOPPED: &str = "The look-up was stopped.";
const LOOK_FIRST: &str = "Look up the address first.";
const NAMELESS: &str = "Type a name for it.";
const ICON_IS_READ: &str = "Its icon is still being read. Wait for it, or leave it out.";
const SITE_IS_READ: &str = "Its name and icon are still being read. Wait for them, or stop.";
const LONGEST_NAME: usize = 40;

/// The form as far as it is filled in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebsiteForm {
    address: String,
    name: String,
    is_name_theirs: bool,
    look: Look,
    sites_icon: Option<Arc<[u8]>>,
    chosen: Option<Chosen>,
    wrong_icon: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Look {
    #[default]
    Waiting,
    Checking,
    Refused(String),
    Unanswered,
    Known(String),
    Reading(Website),
    Found(Website),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Chosen {
    file: PathBuf,
    picture: Option<Arc<[u8]>>,
}

/// A line under a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub words: String,
    /// Whether something is wrong that only the person can put right.
    pub is_wrong: bool,
}

/// The icon the website is to have, and where it is from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconRow {
    pub icon: IconRef,
    pub words: String,
    pub buttons: Vec<Button>,
    /// Why the last file that was chosen can't be the icon.
    pub wrong: Option<String>,
}

impl WebsiteForm {
    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Takes the address as it is typed. A new one ends what was found at the
    /// one before, but keeps a name and an icon of the person's own.
    pub fn type_address(&mut self, typed: &str) -> bool {
        let is_new = self.address != typed;
        if is_new {
            typed.clone_into(&mut self.address);
            self.look = Look::Waiting;
            self.sites_icon = None;
            if !self.is_name_theirs {
                self.name.clear();
            }
        }
        is_new
    }

    pub fn type_name(&mut self, typed: &str) {
        if self.name != typed {
            typed.clone_into(&mut self.name);
            self.is_name_theirs = !typed.trim().is_empty();
        }
    }

    pub const fn is_looking(&self) -> bool {
        matches!(self.look, Look::Checking | Look::Reading(_))
    }

    /// Whether an address is there that nothing is known of.
    pub fn is_unknown(&self) -> bool {
        self.look == Look::Waiting && !self.address.trim().is_empty()
    }

    /// Whether Enter in the address looks it up, and does not only repeat what
    /// was found.
    pub const fn enter_looks_up(&self) -> bool {
        matches!(self.look, Look::Waiting | Look::Refused(_) | Look::Unanswered)
    }

    pub fn begin_looking(&mut self) {
        self.look = Look::Checking;
        self.sites_icon = None;
    }

    /// Takes one answer of the look-up. A name the person typed stays.
    pub fn hear(&mut self, answer: Result<LookedUp, String>) {
        if !self.is_looking() {
            return;
        }
        self.look = match answer {
            Err(why) => Look::Refused(why),
            Ok(LookedUp::Known { name }) => Look::Known(name),
            Ok(LookedUp::Reading(site)) => Look::Reading(site),
            Ok(LookedUp::New(mut site)) => {
                self.sites_icon = site.icon.take().map(Arc::from);
                self.find(site)
            }
        };
    }

    /// Takes note that the look-up ended, however it did, and nothing more will
    /// be heard.
    pub fn no_more(&mut self) {
        if self.look == Look::Checking {
            self.look = Look::Unanswered;
        }
        self.stop();
    }

    /// Calls off the look-up. A website that was only being read can be added
    /// under the name its address gives it.
    pub fn stop(&mut self) {
        self.look = match std::mem::take(&mut self.look) {
            Look::Checking => Look::Waiting,
            Look::Reading(site) => self.find(Website {
                unread: Some(STOPPED.into()),
                ..site
            }),
            other => other,
        };
    }

    fn find(&mut self, site: Website) -> Look {
        if !self.is_name_theirs {
            self.name.clone_from(&site.name);
        }
        Look::Found(site)
    }

    /// Takes note that the person goes to another page. What may be another
    /// way when they are back has to be looked up again.
    pub fn leave(&mut self) {
        if matches!(self.look, Look::Checking | Look::Reading(_) | Look::Known(_)) {
            self.look = Look::Waiting;
        }
    }

    pub fn choose(&mut self, file: PathBuf) {
        self.wrong_icon = None;
        self.chosen = Some(Chosen { file, picture: None });
    }

    /// The chosen file while it has no picture yet.
    pub fn undrawn(&self) -> Option<&Path> {
        let chosen = self.chosen.as_ref().filter(|chosen| chosen.picture.is_none());
        chosen.map(|chosen| chosen.file.as_path())
    }

    /// Takes the picture that was drawn of the chosen file, or why there is
    /// none.
    pub fn draw(&mut self, drawn: Result<Vec<u8>, String>) {
        match (drawn, &mut self.chosen) {
            (Ok(png), Some(chosen)) => chosen.picture = Some(png.into()),
            (Ok(_), None) => {}
            (Err(why), _) => self.refuse_icon(why),
        }
    }

    fn refuse_icon(&mut self, why: String) {
        self.chosen = None;
        self.wrong_icon = Some(why);
    }

    /// Takes note that no file could be asked for, which leaves the icon as it
    /// is.
    pub fn cannot_choose(&mut self) {
        self.wrong_icon = Some(NO_PICKER.into());
    }

    pub fn use_sites_icon(&mut self) {
        self.chosen = None;
        self.wrong_icon = None;
    }

    const fn found(&self) -> Option<&Website> {
        match &self.look {
            Look::Reading(site) | Look::Found(site) => Some(site),
            Look::Waiting | Look::Checking | Look::Refused(_) | Look::Unanswered | Look::Known(_) => None,
        }
    }

    /// Whether the website that was found is the one at `address`.
    pub fn is_for(&self, address: &str) -> bool {
        self.found().is_some_and(|site| site.address == address)
    }

    /// What is known of the address. Of a website that can be added it begins
    /// with the host, which no name can pass for.
    pub fn about_the_address(&self, shelf: &Shelf) -> Line {
        let words = match &self.look {
            Look::Waiting if self.address.trim().is_empty() => HELP.into(),
            Look::Waiting => HOW_TO_LOOK.into(),
            Look::Checking => LOOKING.into(),
            Look::Refused(why) => why.clone(),
            Look::Unanswered => NO_ANSWER.into(),
            Look::Known(name) => match shelf.item(&ItemId::App(name.clone())) {
                Some(app) if app.is_installed() => {
                    format!("{} is this website already, and it is installed.", app.label())
                }
                Some(app) => format!("{} is this website already.", app.label()),
                None => format!("{name} is this website already."),
            },
            Look::Reading(site) => format!("{}. Reading its name and icon…", line(&site.address)),
            Look::Found(site) => match &site.unread {
                None => line(&site.address),
                Some(why) => {
                    let can_be_added = if shelf.online { " You can still add it." } else { "" };
                    let host = line(&site.address);
                    format!("{host}. The site was not read. {why}{can_be_added}")
                }
            },
        };
        let is_wrong = matches!(self.look, Look::Refused(_) | Look::Unanswered | Look::Known(_));
        Line { words, is_wrong }
    }

    /// What stands at the end of the address.
    pub fn beside_the_address(&self, shelf: &Shelf) -> Option<Button> {
        let button = |label: &str, name: &str, act| Button {
            label: label.into(),
            name: name.into(),
            act,
            look: ButtonLook::Quiet,
            blocked: None,
        };
        match &self.look {
            Look::Waiting if self.address.trim().is_empty() => None,
            Look::Waiting => Some(button("Look up", "Look up the address", Act::Form(FormAct::LookUp))),
            Look::Checking | Look::Reading(_) => Some(button("Stop", "Stop looking it up", Act::Form(FormAct::Stop))),
            Look::Known(name) => {
                let id = ItemId::App(name.clone());
                let title = shelf.item(&id).map_or_else(|| name.clone(), |app| app.label());
                Some(button("Show it", &format!("Show {title}"), Act::Go(Route::Item(id))))
            }
            Look::Unanswered | Look::Found(Website { unread: Some(_), .. }) => Some(button(
                "Try again",
                "Look up the address again",
                Act::Form(FormAct::LookUp),
            )),
            Look::Refused(_) | Look::Found(_) => None,
        }
    }

    /// What is wrong with the name.
    pub fn wrong_name(&self) -> Option<&'static str> {
        let name = self.name.trim();
        if name.is_empty() {
            return matches!(self.look, Look::Found(_)).then_some(NAMELESS);
        }
        check_app_name(name).err()?;
        Some(if name.chars().count() > LONGEST_NAME {
            "A name has at most 40 characters."
        } else if name.contains('\\') {
            "A name can't have a backslash in it."
        } else {
            "This name has a character in it that can't be seen. Type it without that."
        })
    }

    fn picture(&self) -> Option<&Arc<[u8]>> {
        match &self.chosen {
            Some(chosen) => chosen.picture.as_ref(),
            None => self.sites_icon.as_ref(),
        }
    }

    pub fn icon(&self) -> IconRef {
        IconRef {
            picture: self.picture().cloned().map(Picture::Read),
            ..IconRef::symbol(Symbol::Website)
        }
    }

    pub fn icon_row(&self) -> IconRow {
        let button = |label: &str, name: &str, act| Button {
            label: label.into(),
            name: name.into(),
            act: Act::Form(act),
            look: ButtonLook::Plain,
            blocked: None,
        };
        let file = |chosen: &Chosen| file_name(&chosen.file);
        let words = match (&self.chosen, &self.look) {
            (Some(chosen), _) if chosen.picture.is_none() => format!("Reading {}… Add waits for it.", file(chosen)),
            (Some(chosen), _) => file(chosen),
            (None, Look::Found(_)) if self.sites_icon.is_some() => "Icon from the site".into(),
            (None, Look::Found(site)) if site.unread.is_none() => "The site gives no icon that can be used".into(),
            (None, Look::Found(_)) => "No icon of its own".into(),
            (None, Look::Reading(_)) => "Reading the site's icon… Add waits for it.".into(),
            (None, _) => "Icon".into(),
        };
        let has_one = self.chosen.is_some() || self.sites_icon.is_some();
        let mut buttons = vec![if has_one {
            button("Choose another", "Choose another icon", FormAct::ChooseIcon)
        } else {
            button("Choose one", "Choose an icon", FormAct::ChooseIcon)
        }];
        if self.chosen.is_some() {
            buttons.push(if self.sites_icon.is_some() {
                button("Use the site's", "Use the site's icon", FormAct::UseSitesIcon)
            } else {
                button("Leave it out", "Leave the icon out", FormAct::UseSitesIcon)
            });
        }
        IconRow {
            icon: self.icon(),
            words,
            buttons,
            wrong: self.wrong_icon.clone(),
        }
    }

    fn waits(&self) -> Option<&'static str> {
        match (&self.chosen, &self.look) {
            (Some(_), _) => self.undrawn().map(|_| ICON_IS_READ),
            (None, Look::Reading(_)) => Some(SITE_IS_READ),
            (None, _) => None,
        }
    }

    /// The button that adds the website that was found as the form shows it. It
    /// waits for an icon that is on its way.
    pub fn add(&self, shelf: &Shelf) -> Button {
        let name = self.name.trim();
        let wrong = || match self.found() {
            None => Some(LOOK_FIRST),
            Some(_) => self.waits().or_else(|| match name {
                "" => Some(NAMELESS),
                _ => self.wrong_name(),
            }),
        };
        Button {
            label: "Add".into(),
            name: if name.is_empty() {
                "Add the website".into()
            } else {
                format!("Add {name}")
            },
            act: Act::AddWebsite {
                address: self.found().map_or_default(|site| site.address.clone()),
                name: name.into(),
                icon: self.picture().map(|png| png.to_vec()),
            },
            look: ButtonLook::Primary,
            blocked: blocked(shelf, true).or_else(|| wrong().map(str::to_owned)),
        }
    }
}

fn file_name(file: &Path) -> String {
    let name = file.file_name().unwrap_or(file.as_os_str()).to_string_lossy();
    printable(&name)
}

/// The name and the line of the website that `job` adds.
pub fn head(job: &JobView) -> (String, String) {
    let name = job.website().map_or(job.name.as_str(), |(name, _)| name);
    (name.to_owned(), line(job.item.name()))
}

/// The job that adds a website now, or is about to.
pub fn under_way(shelf: &Shelf) -> Option<&JobView> {
    shelf.under_way().filter(|job| matches!(job.item, ItemId::Website(_)))
}

/// Whether the last job added the website `item`.
pub fn is_added(item: &ItemId, shelf: &Shelf) -> bool {
    let ended = shelf.job.as_ref().filter(|job| job.item == *item);
    let ended = ended.and_then(|job| job.ended.as_ref());
    ended.is_some_and(|ended| ended.how == How::Done)
}

/// The app of the website `item` once it is there.
pub fn app_of<'a>(item: &ItemId, shelf: &'a Shelf) -> Option<&'a AppItem> {
    let ItemId::Website(address) = item else {
        return None;
    };
    let from = From::address(address);
    let is_it = |app: &&AppItem| app.mine != Mine::No && app.is_installed() && app.from == from;
    shelf.catalog.iter().find(is_it)
}

/// Whether what was typed to search for is a website's address.
pub fn is_an_address(typed: &str) -> bool {
    website_address(typed).is_ok()
}
