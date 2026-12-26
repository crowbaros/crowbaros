// SPDX-License-Identifier: MIT
//! The step an installed app leaves to the person: what the app is asked about
//! it, and what its answer changes on the page.

use super::Notice;
use super::stand::Setup;
use super::view::Opened;
use crowbaros_software::calls::{Machine, Said};
use crowbaros_software::model::act::Route;
use crowbaros_software::model::elsewhere::step_left_by;
use crowbaros_software::model::item::ItemId;
use crowbaros_software::model::page::{Details, Head, Look, page};
use crowbaros_software::model::setup::{SET_UP_FIRST, STEP_IS_DONE};
use crowbaros_software::model::shelf::Shelf;
use crowbaros_software::model::step::{Question, Step};

/// The app that the last job left a step of, where a page that is not the app's
/// leads there.
pub(super) fn left_by_the_job(route: &Route, shelf: &Shelf) -> Option<ItemId> {
    let app = step_left_by(shelf.job.as_ref()?, shelf)?.id;
    let is_done = shelf.step(&app) == Some(Step::Done);
    (!is_done && *route != Route::Item(app.clone())).then_some(app)
}

pub(super) struct HowFar {
    app: ItemId,
    step: Option<Step>,
    setup: Option<Setup>,
}

impl HowFar {
    pub(super) fn of(app: &ItemId, opened: &Opened, shelf: &Shelf) -> Self {
        Self {
            app: app.clone(),
            step: shelf.step(app),
            setup: Setup::told(opened).or_else(|| Setup::listed(&shelf.item(app)?, shelf)),
        }
    }

    pub(super) fn is_over(&self, opened: &Opened, shelf: &Shelf) -> bool {
        let now = Self::of(&self.app, opened, shelf);
        self.step != now.step || self.setup.zip(now.setup).is_some_and(|(was, is)| was != is)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    WhetherItIsDone,
    /// The same once the window is in front again, when anything can have changed.
    Again,
    ToBegin,
}

/// What an app said of its step, and how the app is after that where the answer
/// can have changed it: a step that is done shows that the setup holds, and one
/// that cannot begin can show that it no longer does.
pub(super) struct Answer {
    pub(super) question: Question,
    is_done: Said<bool>,
    pub(super) details: Option<Details>,
}

impl Answer {
    pub(super) fn of(machine: &dyn Machine, question: Question, asked: Ask, has_setup_left: Option<bool>) -> Self {
        let app = question.app.name();
        let is_done = match asked {
            Ask::WhetherItIsDone | Ask::Again => machine.is_step_done(app),
            Ask::ToBegin => machine.begin_step(app),
        };
        let can_have_changed = match has_setup_left {
            _ if asked != Ask::WhetherItIsDone => true,
            Some(true) => is_done == Ok(true),
            Some(false) => false,
            None => true,
        };
        let details = can_have_changed.then(|| machine.show(&question.app, false).ok());
        Self {
            details: details.flatten(),
            question,
            is_done,
        }
    }

    pub(super) fn is_done(&self) -> Option<bool> {
        self.is_done.as_ref().ok().copied()
    }

    /// What the app's page says of it, for a step that was this far before.
    pub(super) fn said(self, before: Step) -> Option<Notice> {
        let app = self.details.as_ref().and_then(Details::of_an_app);
        let is_unfinished = app
            .and_then(|app| app.setup.as_ref())
            .is_some_and(|setup| setup.unfinished);
        match (self.is_done, before) {
            (Ok(true), Step::Beginning | Step::InTheBrowser) => Some(Notice::Done(STEP_IS_DONE.into())),
            (Err(_), Step::Beginning) if is_unfinished => Some(Notice::Problem(SET_UP_FIRST.into())),
            (Err(why), Step::Beginning) => Some(Notice::Problem(why)),
            _ => None,
        }
    }
}

/// Whether the page of `id` has a primary action now.
pub(super) fn has_a_main_action(id: &ItemId, opened: &Opened, shelf: &Shelf) -> bool {
    let head = shelf.item(id).map(|item| page(&item, &opened.details, shelf).head);
    matches!(head, Some(Head::Buttons(all)) if all.iter().any(|button| button.look == Look::Primary))
}
