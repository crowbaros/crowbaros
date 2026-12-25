use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::apply::{
    Checked, Fetched, Preflight, classify_install_error, fetch_checked, preflight_install, put_in_place,
};
use super::claims::{self, For};
use super::keeps::{self, for_the_trash, own_folders, removal_of};
use super::side_by_side::side_by_side;
use super::{
    AsRoot, Context, check_home, check_root_acts, label, packages, refuse_systems_root, removal_now, reported_version,
    run_before_removal, run_root_acts, run_unmet_root_acts,
};
use crate::origin::{Asset, Release};
use crate::output::Output;
use crate::store::Record;
use crate::{checksum, journal, launcher, leftovers, origin, trash, version};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::StepName;
use crowbar_actions::software::installed_versions;
use crowbar_actions::text::size;
use crowbar_actions::vendor_apps::recipe::{Format, Found, WebApp, check_keeps, check_work};
use crowbar_actions::vendor_apps::{
    LOST_A_PACKAGE, OWN_STILL_RUN, PutInPlace, ROOT_PART_IS_DONE, RUNS_ITS_OLD_VERSION, VendorAppCheckItem,
    VendorAppCheckResult, VendorAppCheckStatus, VendorAppKept, VendorAppProcess, VendorAppRemoveResult,
    VendorAppUpdateItem, VendorAppUpdateResult, VendorAppsRemoveArgs,
};
use crowbar_ipc::process::start_time;
use crowbar_ipc::root_helper::{MAX_PACKAGES_PER_ACT, RootAct};

/// Typed `vendor-apps update`.
pub(crate) fn update_apps(
    cx: &Context,
    root_helper_socket: &Path,
    names: &[String],
    out: &Output<'_>,
) -> Result<VendorAppUpdateResult, ActionError> {
    refuse_systems_root()?;
    // Acquire and drop the lock first to finish any interrupted recovery before listing installed apps.
    drop(journal::lock(&cx.home, out).map_err(ActionError::io)?);
    let installed = chosen(cx.home.installed().map_err(ActionError::io)?, names)?;
    let mut failed = Vec::new();
    let mut first_error: Option<ActionError> = None;
    let mut results = Vec::new();
    for (name, record) in &installed {
        match update_one(cx, root_helper_socket, name, record, out) {
            Ok(item) => results.push(item),
            Err(err) => {
                out.err_line(&format!("crowbar vendor-apps: {name}: {}", err.message));
                results.push(VendorAppUpdateItem {
                    name: name.clone(),
                    status: "failed".to_string(),
                    release: None,
                    version: None,
                    message: Some(err.message.clone()),
                    root_acts_ran: 0,
                });
                if first_error.is_none() {
                    first_error = Some(err);
                }
                failed.push(name.as_str());
            }
        }
    }
    if failed.is_empty() {
        return Ok(VendorAppUpdateResult { results });
    }
    for item in results.iter().filter(|item| item.status == "nothing_to_update") {
        out.out_line(&nothing_to_update(&item.name));
    }
    if failed.len() == 1
        && let Some(err) = first_error
    {
        Err(err)
    } else {
        let (kind, detail) = match first_error {
            Some(err) => (
                err.kind,
                format!("not updated: {} ({})", failed.join(", "), err.message),
            ),
            None => (
                crowbar_actions::error::ErrorKind::IoError,
                format!("not updated: {}", failed.join(", ")),
            ),
        };
        Err(ActionError::new(kind, detail))
    }
}

/// Typed `vendor-apps check`: looks up each installed app's latest release
/// as `update` does, and installs nothing.
pub(crate) fn check_apps(
    cx: &Context,
    names: &[String],
    out: &Output<'_>,
) -> Result<VendorAppCheckResult, ActionError> {
    refuse_systems_root()?;
    let installed = {
        let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
        chosen(cx.home.installed().map_err(ActionError::io)?, names)?
    };
    let results = side_by_side(installed.iter().collect(), |(name, record)| {
        let item = |status, release, version, message| VendorAppCheckItem {
            name: name.clone(),
            label: label(cx, name),
            status,
            release,
            version,
            message,
            running: Vec::new(),
            download: None,
        };
        match look_up(cx, name, record) {
            Ok(Lookup::NothingToUpdate) => item(
                VendorAppCheckStatus::NothingToUpdate,
                None,
                None,
                Some(nothing_to_update(name)),
            ),
            Ok(Lookup::UpdatesItself { version }) => item(
                VendorAppCheckStatus::UpdatesItself,
                None,
                version,
                Some(format!("{name} updates itself, so it is left to.")),
            ),
            Ok(Lookup::UpToDate {
                release,
                version,
                message,
            }) => item(VendorAppCheckStatus::UpToDate, Some(release), version, Some(message)),
            Ok(Lookup::Newer(newer)) => VendorAppCheckItem {
                running: running_now(cx, &newer.found, record),
                download: newer.asset_size(),
                ..item(
                    VendorAppCheckStatus::Available,
                    Some(newer.release.tag),
                    newer.reported.ok(),
                    None,
                )
            },
            Err(Missed::Unreached(err)) => item(VendorAppCheckStatus::Unreachable, None, None, Some(err.message)),
            Err(Missed::Unusable(err)) => item(VendorAppCheckStatus::Failed, None, None, Some(err.message)),
        }
    });
    Ok(VendorAppCheckResult { results })
}

pub(super) fn running_now(cx: &Context, found: &Found, record: &Record) -> Vec<VendorAppProcess> {
    let removal = removal_now(record.removal.as_ref(), found.entry.download());
    let keeps = removal.as_ref().map_or(&[][..], |removal| &removal.keeps[..]);
    let folder = cx.home.app(&found.name);
    let real = leftovers::resolved(&folder);
    let (folders, _) = own_folders(cx, [folder, real], keeps);
    leftovers::running_from(&folders)
}

/// The records of the installed apps that have releases, or the named ones', each of which must be installed.
fn chosen(mut installed: BTreeMap<String, Record>, names: &[String]) -> Result<BTreeMap<String, Record>, ActionError> {
    if names.is_empty() {
        installed.retain(|_, record| record.web.is_none());
        return Ok(installed);
    }
    let mut chosen = BTreeMap::new();
    for name in names {
        crowbar_actions::vendor_apps::recipe::check_name(name).map_err(ActionError::invalid_input)?;
        let record = installed
            .remove(name)
            .ok_or_else(|| ActionError::invalid_input(format!("{name} is not installed")))?;
        chosen.insert(name.clone(), record);
    }
    Ok(chosen)
}

/// Why looking up an installed app's latest release found nothing to compare.
pub(super) enum Missed {
    /// The vendor could not be reached for its release.
    Unreached(ActionError),
    /// The release, or what the app needs to use it, could not be had.
    Unusable(ActionError),
}

impl From<ActionError> for Missed {
    fn from(error: ActionError) -> Self {
        Self::Unusable(error)
    }
}

impl From<Missed> for ActionError {
    fn from(missed: Missed) -> Self {
        match missed {
            Missed::Unreached(error) | Missed::Unusable(error) => error,
        }
    }
}

/// What looking up an installed app's latest release found.
pub(super) enum Lookup {
    NothingToUpdate,
    UpdatesItself {
        version: Option<String>,
    },
    UpToDate {
        release: String,
        version: Option<String>,
        message: String,
    },
    Newer(Box<Newer>),
}

/// An installed app whose latest release is not the one installed.
pub(super) struct Newer {
    pub(super) found: Found,
    pub(super) machine: String,
    pub(super) release: Release,
    pub(super) reported: Result<String, String>,
}

impl Newer {
    pub(super) fn asset(&self) -> Result<&Asset, String> {
        self.release
            .asset(&self.found.download()?.asset_of(&self.machine, &self.release.tag)?)
    }

    pub(super) fn asset_size(&self) -> Option<u64> {
        self.asset().ok()?.size
    }
}

/// Looks up an installed app's latest release and compares it with the one
/// installed. Only the release's metadata and published checksums are read.
pub(super) fn look_up(cx: &Context, name: &str, record: &Record) -> Result<Lookup, Missed> {
    if record.web.is_some() {
        return Ok(Lookup::NothingToUpdate);
    }
    let Some(found) = cx.places.find(name).map_err(ActionError::invalid_input)? else {
        return Err(ActionError::invalid_input("its recipe is gone, so it cannot be updated").into());
    };
    let recipe = found.download().map_err(ActionError::invalid_input)?;
    if recipe.updates_itself {
        return Ok(Lookup::UpdatesItself {
            version: reported_version(cx, name, record).ok(),
        });
    }
    recipe.check_supported().map_err(ActionError::invalid_input)?;
    check_home(cx, &found).map_err(ActionError::invalid_input)?;
    let machine = recipe.machine(cx.arch, cx.musl).map_err(ActionError::invalid_input)?;
    let release = origin::release(recipe, &machine).map_err(|e| Missed::Unreached(ActionError::unavailable(e)))?;
    let reported = reported_version(cx, name, record);
    let up_to_date = |message: String, version: Option<String>, release: Release| {
        Ok(Lookup::UpToDate {
            release: release.tag,
            version,
            message,
        })
    };
    if recipe.format == Format::Deb {
        let asset_name = recipe
            .asset_of(&machine, &release.tag)
            .map_err(ActionError::invalid_input)?;
        let asset = release.asset(&asset_name).map_err(ActionError::unavailable)?;
        let expected =
            checksum::expected(&recipe.checksum, &release, asset, &machine).map_err(ActionError::unavailable)?;
        if record.is_file(&asset.name, &expected) {
            let msg = match &reported {
                Ok(line) => format!("{name} is up to date: {line}"),
                Err(_) => format!(
                    "{name} is up to date: the release {} is the one installed.",
                    release.tag
                ),
            };
            return up_to_date(msg, reported.ok(), release);
        }
        if let Some(installed) = &record.deb_version
            && crate::origin::apt::compare(&release.tag, installed) == std::cmp::Ordering::Less
        {
            let msg = format!(
                "{name} has {installed} installed, which is newer than the repository's {}; leaving it.",
                release.tag
            );
            return up_to_date(msg, reported.ok(), release);
        }
    } else {
        let latest = version::number(&release.tag);
        if let Ok(line) = &reported
            && latest.is_some()
            && version::number(line) == latest
        {
            let msg = format!("{name} is up to date: {line}");
            return up_to_date(msg, reported.ok(), release);
        }
        // Fall back to asset/checksum match when tag has no version or differs from --version output.
        let asset_name = recipe
            .asset_of(&machine, &release.tag)
            .map_err(ActionError::invalid_input)?;
        let asset = release.asset(&asset_name).map_err(ActionError::unavailable)?;
        let expected =
            checksum::expected(&recipe.checksum, &release, asset, &machine).map_err(ActionError::unavailable)?;
        if record.is_file(&asset.name, &expected) {
            let msg = format!(
                "{name} is up to date: the release {} is the one installed.",
                release.tag
            );
            return up_to_date(msg, reported.ok(), release);
        }
    }
    Ok(Lookup::Newer(Box::new(Newer {
        found,
        machine,
        release,
        reported,
    })))
}

fn nothing_to_update(name: &str) -> String {
    format!("{name} is a website, so there is nothing to update.")
}

fn update_one(
    cx: &Context,
    root_helper_socket: &Path,
    name: &str,
    record: &Record,
    out: &Output<'_>,
) -> Result<VendorAppUpdateItem, ActionError> {
    out.step(StepName::Look);
    let (found, machine, release, reported) = match look_up(cx, name, record)? {
        Lookup::NothingToUpdate => {
            let msg = nothing_to_update(name);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "nothing_to_update".to_string(),
                release: None,
                version: None,
                message: Some(msg),
                root_acts_ran: 0,
            });
        }
        Lookup::UpdatesItself { version } => {
            let msg = format!("{name} updates itself, so it is left to.");
            out.out_line(&msg);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "updates_itself".to_string(),
                release: None,
                version,
                message: Some(msg),
                root_acts_ran: 0,
            });
        }
        Lookup::UpToDate {
            release,
            version,
            message,
        } => {
            out.out_line(&message);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "up_to_date".to_string(),
                release: Some(release),
                version,
                message: Some(message),
                root_acts_ran: 0,
            });
        }
        Lookup::Newer(newer) => {
            let Newer {
                found,
                machine,
                release,
                reported,
            } = *newer;
            (found, machine, release, reported)
        }
    };
    match reported {
        Ok(line) => out.out_line(&format!(
            "{name} reports {line}; the latest release is {}.",
            release.tag
        )),
        Err(e) => out.out_line(&format!(
            "{name} gives no version ({e}); the latest release is {}.",
            release.tag
        )),
    }
    out.out_line(&found.describe());
    check_root_acts(found.download().map_err(ActionError::invalid_input)?, &release.tag)?;
    let checked: Checked = match preflight_install(cx, &found, &release, &machine, Some(record), out)? {
        Preflight::Proceed(checked) => checked,
        Preflight::Skipped(message) => {
            out.out_line(&message);
            return Ok(skipped(name, &release, message, 0));
        }
    };
    let fetched = fetch_checked(cx, &found, &release, checked, &|| false, out)?;
    let as_root = run_unmet_root_acts(cx, root_helper_socket, &found, For::Update, &release.tag, out)?;
    let put = put(cx, &found, &release, record, &as_root, &fetched, out).map_err(|e| as_root.naming_what_stays(e))?;
    if put.item.status == "updated" && !put.still_running.is_empty() {
        out.out_line(&format!("{name}{RUNS_ITS_OLD_VERSION}"));
    }
    Ok(put.item)
}

fn skipped(name: &str, release: &Release, message: String, root_acts_ran: usize) -> VendorAppUpdateItem {
    VendorAppUpdateItem {
        name: name.to_string(),
        status: "skipped".to_string(),
        release: Some(release.tag.clone()),
        version: None,
        message: Some(message),
        root_acts_ran,
    }
}

pub(super) fn put(
    cx: &Context,
    found: &Found,
    release: &Release,
    record: &Record,
    as_root: &AsRoot,
    fetched: &Fetched,
    out: &Output<'_>,
) -> Result<PutInPlace, ActionError> {
    let ran: Vec<(VendorAppProcess, Option<u64>)> = running_now(cx, found, record)
        .into_iter()
        .map(|process| {
            let began = start_time(process.pid);
            (process, began)
        })
        .collect();
    let item = put_if_unchanged(cx, found, release, record, as_root, fetched, out)?;
    let still_running = ran
        .into_iter()
        .filter(|(process, began)| began.is_some() && start_time(process.pid) == *began)
        .map(|(process, _)| process)
        .collect();
    Ok(PutInPlace { item, still_running })
}

fn put_if_unchanged(
    cx: &Context,
    found: &Found,
    release: &Release,
    record: &Record,
    as_root: &AsRoot,
    fetched: &Fetched,
    out: &Output<'_>,
) -> Result<VendorAppUpdateItem, ActionError> {
    let name = &found.name;
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    // Re-verify installed record under lock because lookup/preflight ran unlocked.
    let root_note = if as_root.acts > 0 {
        " Note: the recipe's root acts already ran."
    } else {
        ""
    };
    match cx.home.record(name).map_err(ActionError::io)? {
        Some(now) if now == *record => {}
        None => {
            let msg =
                format!("{name} was removed while its update was looked up, so it is not installed again.{root_note}");
            out.out_line(&msg);
            return Ok(skipped(name, release, msg, as_root.acts));
        }
        Some(_) => {
            let msg = format!(
                "{name} was installed again while its update was looked up, so it is left as it now is.{root_note}"
            );
            out.out_line(&msg);
            return Ok(skipped(name, release, msg, as_root.acts));
        }
    }
    if claims::is_being_removed(cx, name)? {
        let msg = format!("{name} is being removed, so it is not updated.{root_note}");
        out.out_line(&msg);
        return Ok(skipped(name, release, msg, as_root.acts));
    }
    let res = put_in_place(cx, found, release, &lock, as_root, fetched, out).map_err(classify_install_error)?;
    Ok(VendorAppUpdateItem {
        name: res.name,
        status: "updated".to_string(),
        release: res.release,
        version: res.version,
        message: None,
        root_acts_ran: res.root_acts_ran,
    })
}

fn recorded(cx: &Context, name: &str) -> Result<Record, ActionError> {
    journal::refuse_while_kept(&cx.home, name, "removed").map_err(ActionError::conflict)?;
    cx.home
        .record(name)
        .map_err(ActionError::io)?
        .ok_or_else(|| ActionError::invalid_input(format!("{name} is not installed")))
}

fn refuse_while_used(cx: &Context, name: &str, folders: &[PathBuf], out: &Output<'_>) -> Result<(), ActionError> {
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

/// Typed `vendor-apps remove`: has root run any recorded `root_remove`
/// commands and remove the Void packages installed for this app that nothing
/// else needs, behind one Fulcrum ask, before removing files in home (on a
/// `no`, nothing is removed). It then runs the recipe's step before removal as
/// the person, and deletes the app's folder, links, `creates`, and launcher
/// files. The app's own settings and data stay, or go to the Trash last where
/// that was asked for, which is refused while a program uses them. It says
/// which of the app's own processes still run and what it keeps.
pub(crate) fn remove_app(
    cx: &Context,
    root_helper_socket: &Path,
    args: &VendorAppsRemoveArgs,
    out: &Output<'_>,
) -> Result<VendorAppRemoveResult, ActionError> {
    refuse_systems_root()?;
    let name = args.name.as_str();
    crowbar_actions::vendor_apps::recipe::check_name(name).map_err(ActionError::invalid_input)?;
    let folder = cx.home.app(name);
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let expected = recorded(cx, name)?;
    if args.trash {
        let to_trash = for_the_trash(cx, name, &expected, &journal::refuse_while_any_kept(&cx.home))?;
        if to_trash.removal.before.is_empty() {
            refuse_while_used(cx, name, &to_trash.folders, out)?;
        }
    }
    let taken = match packages::take(cx, name) {
        Ok(taken) => taken,
        Err(e) => {
            out.err_line(&format!(
                "crowbar vendor-apps: the Void packages installed for {name} stay: {}",
                e.message
            ));
            packages::Taken::default()
        }
    };
    drop(lock);
    let going = &taken.going;
    let packages: Vec<String> = going.iter().cloned().collect();
    let mut acts = Vec::with_capacity(expected.root_remove.len() + 1);
    for command in &expected.root_remove {
        acts.push(command.to_root_act(None).map_err(ActionError::corrupt_state)?);
    }
    acts.extend(packages.chunks(MAX_PACKAGES_PER_ACT).map(RootAct::software_remove));
    if expected.root_remove.is_empty()
        && let Some(first) = packages.chunks(MAX_PACKAGES_PER_ACT).next()
    {
        out.packages(first, first);
    }
    let ran = run_root_acts(root_helper_socket, "root removal", &acts, StepName::Remove, || {}, out);
    if !going.is_empty()
        && let Err(e) =
            installed_versions().and_then(|there| packages::settle(cx, &[name], &there).map_err(ActionError::io))
    {
        out.err_line(&format!("crowbar vendor-apps: {e}"));
    }
    let root_acts_ran = ran?;

    let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let mut record = recorded(cx, name)?;
    if !expected.install_id.is_empty() && record.install_id != expected.install_id {
        return Err(ActionError::conflict(format!(
            "{name} was reinstalled while waiting to remove it, so the newer install is left in place"
        )));
    }
    let kept_error = match removal_of(cx, name, &record) {
        Ok(removal) => {
            record.removal = Some(removal);
            journal::refuse_while_any_kept(&cx.home).err()
        }
        Err(e) => Some(e),
    };
    run_before_removal(cx, name, &record, out);
    let to_trash = if args.trash {
        let ready = || {
            let to_trash = for_the_trash(cx, name, &record, &journal::refuse_while_any_kept(&cx.home))?;
            refuse_while_used(cx, name, &to_trash.folders, out)?;
            Ok(to_trash)
        };
        Some(ready().map_err(|e: ActionError| match root_acts_ran {
            0 => e,
            _ => ActionError::new(e.kind, format!("{} {ROOT_PART_IS_DONE}", e.message)),
        })?)
    } else {
        None
    };
    let mut removed_links = Vec::new();
    for link in record.links.keys() {
        if cx.home.unlink(link, name).map_err(ActionError::io)? {
            let link_path = cx.home.bin().join(link);
            out.out_line(&format!("Removed the link {}.", cx.home.show(&link_path)));
            removed_links.push(link_path.display().to_string());
        }
    }
    let mut removed_creates = Vec::new();
    for path in &record.creates {
        // A record that names more than a step may make is not followed.
        if let Err(e) = crowbar_actions::vendor_apps::recipe::check_creates(path) {
            out.err_line(&format!(
                "crowbar vendor-apps: {name}'s record is not followed here, and the path is left: {e}"
            ));
            continue;
        }
        if cx.home.remove(path).map_err(ActionError::io)? {
            out.out_line(&format!("Removed ~/{path}, which {name}'s install step made."));
            removed_creates.push(path.clone());
        }
    }
    let removed_desktop_files = launcher::remove(&cx.home, &record.desktop).map_err(ActionError::io)?;
    if removed_desktop_files > 0 {
        out.out_line(&format!(
            "Removed its launcher entry and icons, {removed_desktop_files} files."
        ));
    }
    let real_folder = leftovers::resolved(&folder);
    cx.home.remove_app(name).map_err(ActionError::io)?;
    out.out_line(&format!("Removed {}.", cx.home.show(&folder)));
    if !taken.kept_for_an_install.is_empty() {
        out.out_line(&format!(
            "These Void packages stay, because {} is being installed: {}.",
            label(cx, name),
            taken.kept_for_an_install.join(", ")
        ));
    }
    match packages::forget(cx, name, going) {
        Ok(lacking) => {
            for (other, packages) in lacking {
                out.err_line(&format!(
                    "crowbar vendor-apps: {0} needs {1}{LOST_A_PACKAGE} {name}. Install {0} again to have it back.",
                    label(cx, &other),
                    packages.join(", ")
                ));
            }
        }
        Err(e) => out.err_line(&format!("crowbar vendor-apps: {e}")),
    }
    let trashed = match &to_trash {
        Some(to_trash) => trash::move_all(&cx.home, &to_trash.paths, &to_trash.trash).map_err(|e| {
            ActionError::io(format!(
                "{} is removed. Its settings and data are where they were: {e}",
                label(cx, name)
            ))
        })?,
        None => Vec::new(),
    };
    for path in &trashed {
        out.out_line(&format!("Moved {} to the Trash.", cx.home.show(path)));
    }
    let removed_recipe = match &record.web {
        Some(_) => remove_own_web_recipe(cx, name, out),
        None => None,
    };
    let left = say_what_is_left(cx, name, &record, kept_error, [folder.clone(), real_folder], out);
    Ok(VendorAppRemoveResult {
        name: name.to_string(),
        removed_path: folder.display().to_string(),
        removed_links,
        removed_creates,
        removed_desktop_files,
        removed_recipe,
        root_acts_ran,
        still_running: left.still_running,
        kept: left.kept,
        kept_error: left.kept_error,
        holds: left.holds,
        work: left.work,
        removed_packages: packages,
        trashed: trashed.iter().map(|path| path.display().to_string()).collect(),
    })
}

fn remove_own_web_recipe(cx: &Context, name: &str, out: &Output<'_>) -> Option<String> {
    let found = cx.places.find(name).ok().flatten()?;
    if !found.mine || found.entry.web().is_none() {
        return None;
    }
    if let Err(e) = cx.home.remove_recipe(name) {
        out.err_line(&format!("crowbar vendor-apps: {e}"));
        return None;
    }
    out.out_line(&format!("Removed your recipe {}.", cx.home.show(&found.path)));
    Some(found.path.display().to_string())
}

/// What removing an app left in the home and running.
struct Left {
    still_running: Vec<VendorAppProcess>,
    kept: Vec<VendorAppKept>,
    kept_error: Option<String>,
    holds: Option<String>,
    work: Vec<String>,
}

/// Says which of the app's own processes still run, from its folder or
/// from what it keeps, and what it keeps, with each one's size, what they can
/// hold, and how to stop or delete them. What another app uses too is said to
/// stay for it. Where the person's own work can be is named apart, with
/// no such command. While a recipe or a record that says whose a kept path is
/// cannot be read, no kept path counts as the app's own: what runs from one is
/// not named, and none is given a command. Nothing is stopped or deleted.
fn say_what_is_left(
    cx: &Context,
    name: &str,
    record: &Record,
    kept_error: Option<String>,
    app_folders: [PathBuf; 2],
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
    let (folders, _) = own_folders(cx, app_folders.clone(), own);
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
        out.out_line(&format!("{name}'s own settings and data in your home are kept."));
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
