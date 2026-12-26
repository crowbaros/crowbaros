// SPDX-License-Identifier: MIT
//! How far the step is that an installed app leaves to the person, such as
//! signing in, and the one question the app is asked about it at a time.

use super::item::ItemId;
use std::collections::HashMap;

/// How far the person's own step of an installed app is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The app is asked whether it is done, for the first time.
    NotKnown,
    Left,
    /// The app is asked for the page the step goes on at.
    Beginning,
    /// That page is open in the person's browser.
    InTheBrowser,
    Done,
}

/// A question an app is asked about its step. Only the answer to the newest one
/// about that install of the app is heard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub app: ItemId,
    number: u64,
}

/// What an answer that was heard changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heard {
    /// How far the step was before the answer.
    pub before: Step,
    /// Whether the app was to be asked again while it had not answered.
    pub again: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Known {
    step: Step,
    open: Option<Open>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Open {
    number: u64,
    again: bool,
}

/// What is known of the step of each installed app, for as long as that install
/// lasts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Steps {
    known: HashMap<ItemId, Known>,
    asked: u64,
}

impl Steps {
    pub(super) fn of(&self, app: &ItemId) -> Option<Step> {
        self.known.get(app).map(|known| known.step)
    }

    pub(super) fn waits_for(&self, app: &ItemId) -> bool {
        self.known.get(app).is_some_and(|known| known.open.is_some())
    }

    /// Asks whether the step is done, unless the app has not answered the last
    /// question yet. It is then to be asked again once it has, but for one that
    /// begins the step.
    pub(super) fn ask(&mut self, app: &ItemId) -> Option<Question> {
        if let Some(known) = self.known.get_mut(app)
            && let Some(open) = &mut known.open
        {
            open.again |= known.step != Step::Beginning;
            return None;
        }
        Some(self.open(app, self.of(app).unwrap_or(Step::NotKnown)))
    }

    /// Begins the step, in place of any question about it.
    pub(super) fn begin(&mut self, app: &ItemId) -> Option<Question> {
        (self.of(app) != Some(Step::Beginning)).then(|| self.open(app, Step::Beginning))
    }

    fn open(&mut self, app: &ItemId, step: Step) -> Question {
        self.asked += 1;
        let number = self.asked;
        let open = Some(Open { number, again: false });
        self.known.insert(app.clone(), Known { step, open });
        let app = app.clone();
        Question { app, number }
    }

    /// Takes in whether the step is done, or `None` where the app could not say.
    pub(super) fn hear(&mut self, question: &Question, is_done: Option<bool>) -> Option<Heard> {
        let known = self.known.get_mut(&question.app)?;
        let open = known.open.take_if(|open| open.number == question.number)?;
        let before = known.step;
        known.step = match (is_done, before) {
            (Some(true), _) => Step::Done,
            (Some(false), Step::Beginning) | (_, Step::InTheBrowser) => Step::InTheBrowser,
            _ => Step::Left,
        };
        let again = open.again;
        Some(Heard { before, again })
    }

    /// Forgets the step of an app that is installed anew, and with it every
    /// question that is open.
    pub(super) fn forget(&mut self, app: &ItemId) {
        self.known.remove(app);
    }

    pub(super) fn keep(&mut self, is_installed: impl Fn(&ItemId) -> bool) {
        self.known.retain(|app, _| is_installed(app));
    }
}
