use std::time::Duration;

use super::{Context, StepOf, missing_recipe_error, refuse_systems_root, step_command, void_app};
use crate::exec;
use crate::leftovers::printable;
use crowbar_actions::error::ActionError;
use crowbar_actions::vendor_apps::recipe::check_name;
use crowbar_actions::vendor_apps::{VendorAppNextResult, VendorAppsNextArgs};

const SAYS_WHETHER_IT_IS_DONE_WITHIN: Duration = Duration::from_secs(5);
const SAYS_WHERE_WITHIN: Duration = Duration::from_secs(20);
const MOST_IT_SAYS: usize = 64 << 10;

pub(crate) fn next(cx: &Context, args: &VendorAppsNextArgs) -> Result<VendorAppNextResult, ActionError> {
    refuse_systems_root()?;
    let name = args.name.as_str();
    check_name(name).map_err(ActionError::invalid_input)?;
    let Some(found) = cx.places.find(name).map_err(ActionError::invalid_input)? else {
        return Err(missing_recipe_error(cx, name));
    };
    let title = &found.entry.app.name;
    let Some(next) = &found.entry.next else {
        return Err(ActionError::invalid_input(format!(
            "{title} leaves no step to you once it is installed."
        )));
    };
    let record = cx.home.record(name).map_err(ActionError::io)?;
    let of = match (&record, found.entry.void()) {
        (Some(record), None) => StepOf::Download(record),
        (None, Some(app)) if void_app::installed(cx, name).is_some() => {
            if args.begin && void_app::left_of(cx, &found, app).is_any() {
                return Err(ActionError::conflict(format!(
                    "{title}'s setup is unfinished. Install it again to finish that first."
                )));
            }
            StepOf::Package
        }
        _ => return Err(ActionError::invalid_input(format!("{title} is not installed."))),
    };
    let answer = |done, link| {
        Ok(VendorAppNextResult {
            name: name.to_string(),
            done,
            link,
        })
    };
    let cannot = |why: &dyn std::fmt::Display| {
        ActionError::unavailable(format!("{title} does not say how its next step goes: {why}"))
    };
    let is_done = || {
        let mut command = step_command(cx, name, of, &next.done).map_err(|e| cannot(&e))?;
        let ended = exec::output_within(&mut command, SAYS_WHETHER_IT_IS_DONE_WITHIN).map_err(|e| cannot(&e))?;
        Ok::<_, ActionError>(ended.is_some_and(|output| output.status.success()))
    };
    if is_done()? {
        return answer(true, None);
    }
    if !args.begin {
        return answer(false, None);
    }
    let mut command = step_command(cx, name, of, &next.run).map_err(|e| cannot(&e))?;
    let found = exec::read_until(&mut command, SAYS_WHERE_WITHIN, MOST_IT_SAYS, |said, all| {
        next.address_in(said, all)
    });
    match found.map_err(|e| cannot(&e))? {
        Ok(link) => answer(false, Some(link)),
        Err(_) if is_done()? => answer(true, None),
        Err(said) => {
            let last = said.lines().map(str::trim).rfind(|line| !line.is_empty());
            Err(cannot(&match last {
                Some(line) => format!("it gave no address, and said {}", printable(line)),
                None => "it gave no address.".to_string(),
            }))
        }
    }
}
