// SPDX-License-Identifier: MIT
//! What the lists say of the app or the package a page is about, before and
//! after a part is read: whether the page is out of date, and whether a question
//! is still about the same thing.

use crowbaros_software::model::act::Route;
use crowbaros_software::model::item::{AppItem, State};
use crowbaros_software::model::remove::no_longer_about;
use crowbaros_software::model::shelf::Shelf;
use crowbaros_software::model::system::SystemRow;

pub(super) struct Stand {
    pub(super) route: Route,
    pub(super) item: Option<AppItem>,
    has_setup_left: Option<bool>,
    decide_what_goes: Option<Vec<SystemRow>>,
    is_to_be_asked: bool,
    is_busy: bool,
    pub(super) is_online: bool,
}

impl Stand {
    pub(super) fn of(route: &Route, is_read: bool, shelf: &Shelf) -> Self {
        let item = match route {
            Route::Item(id) | Route::Remove(id) => shelf.item(id),
            _ => None,
        };
        let is_made_of_packages = item.as_ref().is_some_and(AppItem::is_made_of_packages);
        let packages = shelf.packages.ready();
        Self {
            has_setup_left: item.as_ref().and_then(|item| shelf.has_setup_left(item)),
            decide_what_goes: packages
                .filter(|_| is_made_of_packages && matches!(route, Route::Remove(_)))
                .cloned(),
            is_to_be_asked: is_read && matches!(route, Route::Item(id) if shelf.is_to_be_asked(id)),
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

    pub(super) fn is_out_of_date_since(&self, was: &Self) -> bool {
        let setups = was.has_setup_left.zip(self.has_setup_left);
        self.is_to_be_asked
            || self.route != was.route
            || self.state() != was.state()
            || self.decide_what_goes != was.decide_what_goes
            || setups.is_some_and(|(was, is)| was != is)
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
