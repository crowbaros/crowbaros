use std::time::Duration;

use super::{Context, StepOf, installed, missing_recipe_error, refuse_systems_root, step_command, void_app};
use crate::exec::{self, NotFound};
use crate::leftovers::printable;
use crate::store::Record;
use crowbar_actions::error::ActionError;
use crowbar_actions::job::NextStep;
use crowbar_actions::vendor_apps::recipe::{Entry, Found, Next, check_name};
use crowbar_actions::vendor_apps::{VendorAppNextResult, VendorAppsNextArgs};

const SAYS_WHETHER_IT_IS_DONE_WITHIN: Duration = Duration::from_secs(5);
const SAYS_WHERE_WITHIN: Duration = Duration::from_secs(20);
const MOST_IT_SAYS: usize = 64 << 10;
const MOST_SHOWN_OF_IT: usize = 1000;

fn installed_as<'r>(cx: &Context, name: &str, entry: &Entry, record: Option<&'r Record>) -> Option<StepOf<'r>> {
    match (record, entry.void()) {
        (Some(record), None) => Some(StepOf::Download(record)),
        (None, Some(_)) => installed::void_app(cx, name).map(|_| StepOf::Package),
        _ => None,
    }
}

fn is_done(cx: &Context, name: &str, of: StepOf<'_>, next: &Next) -> Result<bool, String> {
    let mut command = step_command(cx, name, of, &next.done)?;
    let ended = exec::output_within(&mut command, SAYS_WHETHER_IT_IS_DONE_WITHIN).map_err(|e| e.to_string())?;
    Ok(ended.is_some_and(|output| {
        let said = [output.stdout, b"\n".to_vec(), output.stderr].concat();
        next.is_done(output.status.success(), &String::from_utf8_lossy(&said))
    }))
}

fn on_one_line(said: &str) -> String {
    let words: Vec<&str> = said.split_whitespace().collect();
    let line = printable(&words.join(" "));
    match line.char_indices().nth(MOST_SHOWN_OF_IT) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line,
    }
}

pub(super) fn left_after_install(cx: &Context, found: &Found) -> Option<NextStep> {
    let next = found.entry.next.as_ref()?;
    let record = cx.home.record(&found.name).ok().flatten();
    let of = installed_as(cx, &found.name, &found.entry, record.as_ref())?;
    let is_done = is_done(cx, &found.name, of, next).unwrap_or(false);
    (!is_done).then(|| NextStep::from(next))
}

pub(crate) fn next(cx: &Context, args: &VendorAppsNextArgs) -> Result<VendorAppNextResult, ActionError> {
    refuse_systems_root()?;
    let name = args.name.as_str();
    check_name(name).map_err(ActionError::invalid_input)?;
    let record = cx.home.record(name).map_err(ActionError::io)?;
    let entry = match installed::void_app(cx, name).filter(|_| record.is_none()) {
        Some(entry) => entry,
        None => match cx.places.find(name).map_err(ActionError::invalid_input)? {
            Some(found) => found.entry,
            None => return Err(missing_recipe_error(cx, name)),
        },
    };
    let title = &entry.app.name;
    let Some(next) = &entry.next else {
        return Err(ActionError::invalid_input(format!(
            "{title} leaves no step to you once it is installed."
        )));
    };
    let Some(of) = installed_as(cx, name, &entry, record.as_ref()) else {
        return Err(ActionError::invalid_input(format!("{title} is not installed.")));
    };
    if args.begin
        && let Some(app) = entry.void()
        && void_app::left_of(cx, name, app).is_any()
    {
        return Err(ActionError::conflict(format!(
            "{title}'s setup is unfinished. Install it again to finish that first."
        )));
    }
    let answer = |done, link| {
        if done {
            void_app::note_that_its_setup_holds(cx, name);
        }
        Ok(VendorAppNextResult {
            name: name.to_string(),
            done,
            link,
        })
    };
    let unknown = format!("{title} does not say how its next step goes");
    let cannot = |why: &dyn std::fmt::Display| ActionError::unavailable(format!("{unknown}: {why}"));
    let is_done = || is_done(cx, name, of, next).map_err(|e| cannot(&e));
    if is_done()? {
        return answer(true, None);
    }
    if !args.begin {
        return answer(false, None);
    }
    let mut command = step_command(cx, name, of, &next.run).map_err(|e| cannot(&e))?;
    let begun = exec::read_until(&mut command, SAYS_WHERE_WITHIN, MOST_IT_SAYS, |said, all| {
        next.address_in(said, all)
    });
    match begun.map_err(|e| cannot(&e))? {
        Ok(link) => answer(false, Some(link)),
        Err(_) if is_done()? => answer(true, None),
        Err(NotFound { said, has_ended }) => {
            let why = match on_one_line(&said) {
                said if said.is_empty() => "it gave no address.".to_string(),
                said => format!("it gave no address, and said: {said}"),
            };
            let is_due = |app| void_app::has_to_be_repeated(cx, name, app);
            if has_ended && entry.void().is_some_and(is_due) {
                return Err(ActionError::unavailable(format!(
                    "{unknown}. Install it again to repeat its setup, then begin once more. This time {why}"
                )));
            }
            Err(cannot(&why))
        }
    }
}
