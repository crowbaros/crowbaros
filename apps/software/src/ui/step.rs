// SPDX-License-Identifier: MIT
//! The step an installed app leaves to the person: when the app is asked about
//! it, and what its answer changes on the page.

use super::Notice;
use super::view::Opened;
use crowbaros_software::calls::{Machine, Said};
use crowbaros_software::model::act::Route;
use crowbaros_software::model::elsewhere::step_left_by;
use crowbaros_software::model::item::ItemId;
use crowbaros_software::model::page::{Details, Head, Look, page};
use crowbaros_software::model::setup::{READY, SET_UP_FIRST, Step};
use crowbaros_software::model::shelf::{Loaded, Shelf};

/// The app of the open page, where it has to be asked how far its step is.
pub(super) fn to_ask(route: &Route, opened: &Opened, shelf: &Shelf) -> Option<ItemId> {
    let Route::Item(id) = route else {
        return None;
    };
    let read = opened.details.ready().and_then(Details::of_an_app)?;
    let is_at_work = shelf.under_way().is_some_and(|job| job.item == *id);
    let is_asked = shelf.step(id) == Some(Step::Beginning);
    (read.installed && read.next.is_some() && !is_at_work && !is_asked).then(|| id.clone())
}

pub(super) fn to_ask_of_the_job(route: &Route, shelf: &Shelf) -> Option<ItemId> {
    let (app, _) = step_left_by(shelf.job.as_ref()?, shelf)?;
    let is_known = matches!(shelf.step(&app.id), Some(Step::Beginning | Step::Done));
    (!is_known && *route != Route::Item(app.id.clone())).then_some(app.id)
}

pub(super) enum Ask {
    WhetherItIsDone,
    ToBegin,
}

/// What an app said of its step, and how the app is after that: a step that
/// cannot begin can show that the setup no longer holds.
pub(super) struct Answer {
    id: ItemId,
    asked: Ask,
    is_done: Said<bool>,
    details: Option<Details>,
}

impl Answer {
    pub(super) fn of(machine: &dyn Machine, id: ItemId, asked: Ask) -> Self {
        let is_done = match asked {
            Ask::WhetherItIsDone => machine.is_step_done(id.name()),
            Ask::ToBegin => machine.begin_step(id.name()),
        };
        Self {
            is_done,
            details: machine.show(&id, false).ok(),
            id,
            asked,
        }
    }

    pub(super) fn without_details(self) -> Self {
        Self { details: None, ..self }
    }

    pub(super) fn take_in(self, route: &Route, opened: &mut Opened, shelf: &mut Shelf) -> Option<Notice> {
        let before = shelf.step(&self.id);
        let step = match (&self.is_done, self.asked) {
            (_, Ask::WhetherItIsDone) if before == Some(Step::Beginning) => return None,
            (Ok(true), _) => Step::Done,
            (Ok(false), Ask::ToBegin) => Step::InTheBrowser,
            (_, Ask::WhetherItIsDone) if before == Some(Step::InTheBrowser) => Step::InTheBrowser,
            _ => Step::Left,
        };
        shelf.set_step(self.id.clone(), step);
        if *route != Route::Item(self.id) {
            return None;
        }
        let was_begun = matches!(before, Some(Step::Beginning | Step::InTheBrowser));
        if let Some(details) = self.details {
            opened.details = Loaded::Ready(details);
        }
        match self.is_done {
            Ok(true) if was_begun => Some(Notice::Done(READY.into())),
            Err(_) if before == Some(Step::Beginning) && is_unfinished(opened) == Some(true) => {
                Some(Notice::Problem(SET_UP_FIRST.into()))
            }
            Err(why) if before == Some(Step::Beginning) => Some(Notice::Problem(why)),
            _ => None,
        }
    }
}

/// Whether part of the setup of the installed app on the page is not done.
pub(super) fn is_unfinished(opened: &Opened) -> Option<bool> {
    let app = opened.details.ready().and_then(Details::of_an_app)?;
    let setup = app.setup.as_ref().filter(|_| app.installed)?;
    Some(setup.unfinished)
}

/// Whether the page of `id` has a primary action now.
pub(super) fn has_a_main_action(id: &ItemId, opened: &Opened, shelf: &Shelf) -> bool {
    let head = shelf.item(id).map(|item| page(&item, &opened.details, shelf).head);
    matches!(head, Some(Head::Buttons(all)) if all.iter().any(|button| button.look == Look::Primary))
}
