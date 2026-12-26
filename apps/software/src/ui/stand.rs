// SPDX-License-Identifier: MIT
//! What the lists say of the app or the package a page is about, before and
//! after a part is read, beside what the page was told: whether the page is out of
//! date, and whether a question is still about the same thing.

use super::view::Opened;
use crowbaros_software::model::act::Route;
use crowbaros_software::model::item::{AppItem, State};
use crowbaros_software::model::page::Details;
use crowbaros_software::model::remove::no_longer_about;
use crowbaros_software::model::shelf::Shelf;
use crowbaros_software::model::system::SystemRow;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Setup {
    is_there: bool,
    is_unfinished: bool,
}

impl Setup {
    pub(super) fn told(opened: &Opened) -> Option<Self> {
        let app = opened.details.ready().and_then(Details::of_an_app)?;
        Some(Self {
            is_there: app.installed,
            is_unfinished: app.setup.as_ref()?.unfinished,
        })
    }

    pub(super) fn listed(item: &AppItem, shelf: &Shelf) -> Option<Self> {
        let is_there = item.is_installed() && item.is_made_of_packages();
        let is_unfinished = is_there.then(|| shelf.has_setup_left(item))??;
        Some(Self {
            is_there,
            is_unfinished,
        })
    }
}

pub(super) struct Stand {
    pub(super) route: Route,
    pub(super) item: Option<AppItem>,
    told: Option<Setup>,
    listed: Option<Setup>,
    is_read: bool,
    decide_what_goes: Option<Vec<SystemRow>>,
    is_to_be_asked: bool,
    is_busy: bool,
    pub(super) is_online: bool,
}

impl Stand {
    pub(super) fn of(route: &Route, opened: &Opened, shelf: &Shelf) -> Self {
        let item = match route {
            Route::Item(id) | Route::Remove(id) => shelf.item(id),
            _ => None,
        };
        let is_made_of_packages = item.as_ref().is_some_and(AppItem::is_made_of_packages);
        let packages = shelf.packages.ready();
        Self {
            told: Setup::told(opened),
            listed: item.as_ref().and_then(|item| Setup::listed(item, shelf)),
            is_read: opened.is_read,
            decide_what_goes: packages
                .filter(|_| is_made_of_packages && matches!(route, Route::Remove(_)))
                .cloned(),
            is_to_be_asked: opened.is_read && matches!(route, Route::Item(id) if shelf.is_to_be_asked(id)),
            is_busy: shelf.is_busy(),
            is_online: shelf.online,
            route: route.clone(),
            item,
        }
    }

    fn state(&self) -> Option<(State, Option<&str>)> {
        let item = self.item.as_ref()?;
        Some((item.state, item.revision.as_deref()))
    }

    pub(super) fn has_another_recipe_since(&self, was: &Self) -> bool {
        let recipe_of = |stand: &Self| stand.item.as_ref().and_then(|item| item.revision.clone());
        was.item.is_some() && recipe_of(self) != recipe_of(was)
    }

    fn has_another_setup_since(&self, was: &Self) -> bool {
        let known = if self.is_read {
            self.told.or(was.listed)
        } else {
            was.listed.or(self.told)
        };
        known.zip(self.listed).is_some_and(|(known, listed)| known != listed)
    }

    pub(super) fn is_out_of_date_since(&self, was: &Self) -> bool {
        self.is_to_be_asked
            || self.route != was.route
            || self.state() != was.state()
            || self.decide_what_goes != was.decide_what_goes
            || self.has_another_setup_since(was)
            || was.is_busy && !self.is_busy
            || self.is_online && !was.is_online
    }

    pub(super) fn why_the_question_is_left(&self, was: &Self, shelf: &Shelf) -> Option<String> {
        let (Route::Remove(id), Some(was)) = (&self.route, &was.item) else {
            return None;
        };
        let is_known = self.item.is_some() || shelf.knows_what_is_installed_of(id);
        is_known.then(|| no_longer_about(was, self.item.as_ref()))?
    }
}
