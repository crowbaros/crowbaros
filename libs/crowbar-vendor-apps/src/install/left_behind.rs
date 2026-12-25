use std::path::PathBuf;

use super::keeps::{self, own_folders};
use super::{Context, label};
use crate::leftovers;
use crate::output::Output;
use crate::store::Record;
use crowbar_actions::error::ActionError;
use crowbar_actions::text::size;
use crowbar_actions::vendor_apps::recipe::{WebApp, check_keeps, check_work};
use crowbar_actions::vendor_apps::{OWN_STILL_RUN, VendorAppKept, VendorAppProcess};

pub(super) fn refuse_while_used(
    cx: &Context,
    name: &str,
    folders: &[PathBuf],
    out: &Output<'_>,
) -> Result<(), ActionError> {
    let using = leftovers::using(folders);
    if using.is_empty() {
        return Ok(());
    }
    out.err_line(&format!("These run from {name}'s folders or have a file open there:"));
    for process in &using {
        out.err_line(&format!("  {}  {}", process.pid, process.command));
    }
    Err(ActionError::conflict(format!(
        "Close {} first, so nothing writes to its folder.",
        label(cx, name)
    )))
}

/// What removing an app left in the home and running.
pub(super) struct Left {
    pub(super) still_running: Vec<VendorAppProcess>,
    pub(super) kept: Vec<VendorAppKept>,
    pub(super) kept_error: Option<String>,
    pub(super) holds: Option<String>,
    pub(super) work: Vec<String>,
}

/// Says which of the app's own processes still run, from its folder or
/// from what it keeps, and what it keeps, with each one's size, what they can
/// hold, and how to stop or delete them. What another app uses too is said to
/// stay for it. Where the person's own work can be is named apart, with
/// no such command. While a recipe or a record that says whose a kept path is
/// cannot be read, no kept path counts as the app's own: what runs from one is
/// not named, and none is given a command. Nothing is stopped or deleted.
pub(super) fn say_what_is_left(
    cx: &Context,
    name: &str,
    record: &Record,
    kept_error: Option<String>,
    app_folders: &[PathBuf],
    stays: Option<&str>,
    out: &Output<'_>,
) -> Left {
    let keeps: &[String] = record.removal.as_ref().map_or(&[], |removal| &removal.keeps);
    let others = keeps::of_others(cx, name);
    let app = label(cx, name);
    let kept_error = kept_error
        .or_else(|| others.as_ref().err().cloned())
        .map(|e| format!("{}: {e}", keeps::whose_is_unknown(&app)));
    let used_by = |path: &str| others.as_ref().map_or_default(|others| others.using(path));
    let is_its_alone = |path: &str| kept_error.is_none() && used_by(path).is_empty();
    let own = keeps.iter().filter(|path| is_its_alone(path));
    let (folders, _) = own_folders(cx, app_folders, own);
    let (_, named) = own_folders(cx, app_folders, keeps);
    for path in keeps {
        if let Err(e) = check_keeps(path) {
            out.err_line(&format!(
                "crowbar vendor-apps: {name}'s record is not followed here, and the path is left: {e}"
            ));
        }
    }
    let kept: Vec<VendorAppKept> = named
        .iter()
        .filter_map(|path| {
            leftovers::size(&cx.home.root().join(path)).map(|bytes| VendorAppKept {
                path: (*path).clone(),
                bytes,
                used_by: used_by(path),
            })
        })
        .collect();
    let holds = record.removal.as_ref().and_then(|removal| removal.holds.clone());
    let holds = holds.filter(|_| !kept.is_empty());
    let still_running = leftovers::running_from(&folders);
    if !still_running.is_empty() {
        out.out_line(&format!("{name}{OWN_STILL_RUN}"));
        for process in &still_running {
            out.out_line(&format!("  {}  {}", process.pid, process.command));
        }
        let pids: Vec<String> = still_running.iter().map(|p| p.pid.to_string()).collect();
        out.out_line(&format!("To stop them: kill {}", pids.join(" ")));
    }
    if let Some(address) = &record.web {
        let host = WebApp {
            address: address.clone(),
        }
        .host();
        out.out_line(&format!("Your browser keeps {host}'s data and your sign-in there."));
    } else if named.is_empty() {
        if stays.is_none() {
            out.out_line(&format!("{name}'s own settings and data in your home are kept."));
        }
    } else if !kept.is_empty() {
        out.out_line(&format!("{name}'s own settings and data in your home are kept:"));
        let mut delete = String::new();
        for k in &kept {
            out.out_line(&format!("  ~/{}  {}", k.path, size(k.bytes)));
            if is_its_alone(&k.path) {
                delete.push_str(" ~/");
                delete.push_str(&leftovers::quoted(&k.path));
            }
        }
        if let Some(holds) = &holds {
            out.out_line(&format!("They can hold {}.", leftovers::printable(holds)));
        }
        for k in kept.iter().filter(|k| !k.used_by.is_empty()) {
            let users: Vec<String> = k.used_by.iter().map(|other| label(cx, other)).collect();
            out.out_line(&format!("~/{} stays: {} uses it too.", k.path, users.join(" and ")));
        }
        if let Some(e) = &kept_error {
            out.err_line(&format!("crowbar vendor-apps: {e}"));
        }
        if !delete.is_empty() {
            out.out_line(&format!("To delete them: rm -r{delete}"));
        }
    }
    if let Some(stays) = stays {
        out.out_line(&leftovers::printable(stays));
    }
    let work: Vec<String> = record.removal.as_ref().map_or_default(|removal| {
        let holds_any = |path: &&String| {
            check_work(path).is_ok()
                && std::fs::read_dir(cx.home.root().join(path)).is_ok_and(|mut files| files.next().is_some())
        };
        removal.work.iter().filter(holds_any).cloned().collect()
    });
    for path in &work {
        out.out_line(&format!(
            "Your own work can be in ~/{path}. It stays, and is not the app's to delete."
        ));
    }
    Left {
        still_running,
        kept_error: kept_error.filter(|_| !kept.is_empty()),
        kept,
        holds,
        work,
    }
}
