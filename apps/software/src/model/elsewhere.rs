// SPDX-License-Identifier: MIT
//! What the pages that are not an app's own say of the last job for it: how it
//! ended, and what it left to do.

use super::item::AppItem;
use super::job::{Doing, How, JobView};
use super::page::{Panel, Sign, finish_button, not_set_up, result, step_button};
use super::setup::Step;
use super::shelf::Shelf;
use crowbar_actions::job::NextStep;

/// What is said of `job` beside another page, with the button that goes on from
/// there. A step that is the person's own is told once the app has said that it
/// is not done.
pub fn elsewhere(job: &JobView, shelf: &Shelf) -> Option<Panel> {
    let failed = result(job, shelf).filter(|panel| panel.sign == Sign::Alert);
    match failed {
        Some(failed) => Some(with_the_setup_left(failed, job, shelf)),
        None => leads_on(job, shelf),
    }
}

fn with_the_setup_left(failed: Panel, job: &JobView, shelf: &Shelf) -> Panel {
    let is_cut_off = job.doing == Doing::Install && job.ended.as_ref().is_some_and(|ended| ended.how != How::Done);
    let item = shelf.item(&job.item).filter(|_| is_cut_off);
    match item.filter(|item| shelf.has_setup_left(item) && !item.has_no_recipe()) {
        Some(item) => Panel {
            title: not_set_up(&item),
            button: Some(finish_button(&item, lacks_a_package(&item, shelf), shelf)),
            ..failed
        },
        None => failed,
    }
}

fn lacks_a_package(item: &AppItem, shelf: &Shelf) -> bool {
    shelf.packages.ready().is_some() && item.packages.iter().any(|name| shelf.package(name).is_none())
}

fn leads_on(job: &JobView, shelf: &Shelf) -> Option<Panel> {
    let (item, next) = step_left_by(job, shelf)?;
    let is_left = matches!(
        shelf.step(&item.id),
        Some(Step::Left | Step::Beginning | Step::InTheBrowser)
    );
    is_left.then(|| Panel {
        title: format!("{} is installed", item.label()),
        words: next.says.clone(),
        sign: Sign::Done,
        button: Some(step_button(&item, &next.label)),
        printed: None,
    })
}

/// The installed app that `job` left a step of to the person, and that step as
/// it was when the job ended.
pub fn step_left_by<'a>(job: &'a JobView, shelf: &Shelf) -> Option<(AppItem, &'a NextStep)> {
    let went_well = job.ended.as_ref()?.how == How::Done;
    let item = shelf.item(&job.item).filter(AppItem::is_installed)?;
    let next = job.next.as_ref()?;
    went_well.then_some((item, next))
}

/// Whether the step that `job` left is done and the job has nothing else to
/// tell.
pub fn is_over(job: &JobView, shelf: &Shelf) -> bool {
    let step = step_left_by(job, shelf).and_then(|(item, _)| shelf.step(&item.id));
    step == Some(Step::Done) && result(job, shelf).is_none()
}
