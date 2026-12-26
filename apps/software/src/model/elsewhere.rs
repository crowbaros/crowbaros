// SPDX-License-Identifier: MIT
//! What the pages that are not an app's own say of the last job for it: how it
//! ended, and what it left to do.

use super::item::AppItem;
use super::job::{Doing, How, JobView};
use super::page::{Panel, Sign, leads, result, what_is_left};
use super::setup::{Left, left};
use super::shelf::Shelf;
use super::step::Step;

/// What is said of `job` beside another page, with the button that goes on from
/// there: the one the app's page has. A step that is the person's own is told
/// once the app has said that it is not done.
pub fn elsewhere(job: &JobView, shelf: &Shelf) -> Option<Panel> {
    let failed = result(job, shelf).filter(|panel| panel.sign == Sign::Alert);
    let rest = shelf.item(&job.item).and_then(|item| {
        let left = left_by(job, &item, shelf);
        let button = leads(&item, &left, shelf);
        Some(Panel {
            button,
            ..what_is_left(&item, &left)?
        })
    });
    match (failed, rest) {
        (Some(failed), Some(rest)) => Some(Panel {
            button: failed.button.or(rest.button),
            title: rest.title,
            ..failed
        }),
        (failed, rest) => failed.or(rest),
    }
}

fn left_by(job: &JobView, item: &AppItem, shelf: &Shelf) -> Left {
    let how = job.ended.as_ref().map(|ended| ended.how);
    let leaves_a_step = how == Some(How::Done) && job.next.is_some();
    let was_cut_off = job.doing == Doing::Install && matches!(how, Some(How::Failed | How::CutShort));
    match left(item, None, shelf) {
        left @ Left::Setup { .. } if leaves_a_step || was_cut_off => left,
        left @ Left::Next { .. } if leaves_a_step => left,
        _ => Left::Nothing,
    }
}

/// The installed app that `job` left a step of to the person.
pub fn step_left_by(job: &JobView, shelf: &Shelf) -> Option<AppItem> {
    let went_well = job.ended.as_ref()?.how == How::Done;
    let item = shelf.item(&job.item).filter(AppItem::is_installed)?;
    (went_well && job.next.is_some()).then_some(item)
}

/// Whether the step that `job` left is done, and neither the app nor the job has
/// anything else to tell.
pub fn is_over(job: &JobView, shelf: &Shelf) -> bool {
    step_left_by(job, shelf)
        .is_some_and(|item| shelf.step(&item.id) == Some(Step::Done) && left(&item, None, shelf) == Left::Nothing)
        && result(job, shelf).is_none()
}
