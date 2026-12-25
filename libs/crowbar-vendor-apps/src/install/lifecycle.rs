use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::apply::{
    Checked, Fetched, Preflight, classify_install_error, fetch_checked, preflight_install, put_in_place,
};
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
use crowbar_actions::text::size;
use crowbar_actions::vendor_apps::recipe::{Format, Found, Recipe, Removal, check_keeps, check_work};
use crowbar_actions::vendor_apps::{
    VendorAppCheckItem, VendorAppCheckResult, VendorAppCheckStatus, VendorAppKept, VendorAppProcess,
    VendorAppRemoveResult, VendorAppUpdateItem, VendorAppUpdateResult, VendorAppsRemoveArgs,
};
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
    if installed.is_empty() {
        out.out_line("No vendor apps are installed.");
    }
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
        Ok(VendorAppUpdateResult { results })
    } else if failed.len() == 1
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
    let removal = removal_now(record.removal.as_ref(), Some(found.entry.download()));
    let keeps = removal.as_ref().map_or(&[][..], |removal| &removal.keeps[..]);
    let folder = cx.home.app(&found.name);
    let real = leftovers::resolved(&folder);
    let (folders, _) = own_folders(cx, [folder, real], keeps);
    leftovers::running_from(&folders)
}

/// The installed apps' records, or the named ones', each of which must be installed.
fn chosen(mut installed: BTreeMap<String, Record>, names: &[String]) -> Result<BTreeMap<String, Record>, ActionError> {
    if names.is_empty() {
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
            .asset(&self.found.entry.download().asset_of(&self.machine, &self.release.tag)?)
    }

    pub(super) fn asset_size(&self) -> Option<u64> {
        self.asset().ok()?.size
    }
}

/// Looks up an installed app's latest release and compares it with the one
/// installed. Only the release's metadata and published checksums are read.
pub(super) fn look_up(cx: &Context, name: &str, record: &Record) -> Result<Lookup, Missed> {
    let Some(found) = cx.places.find(name).map_err(ActionError::invalid_input)? else {
        return Err(ActionError::invalid_input("its recipe is gone, so it cannot be updated").into());
    };
    let recipe = found.entry.download();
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

fn update_one(
    cx: &Context,
    root_helper_socket: &Path,
    name: &str,
    record: &Record,
    out: &Output<'_>,
) -> Result<VendorAppUpdateItem, ActionError> {
    out.step(StepName::Look);
    let (found, machine, release, reported) = match look_up(cx, name, record)? {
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
    check_root_acts(found.entry.download(), &release.tag)?;
    let checked: Checked = match preflight_install(cx, &found, &release, &machine, Some(record), out)? {
        Preflight::Proceed(checked) => checked,
        Preflight::Skipped(message) => {
            out.out_line(&message);
            return Ok(skipped(name, &release, message, 0));
        }
    };
    let fetched = fetch_checked(cx, &found, &release, checked, &|| false, out)?;
    let as_root = run_unmet_root_acts(cx, root_helper_socket, &found, &release.tag, out)?;
    put_if_unchanged(cx, &found, &release, record, &as_root, &fetched, out).map_err(|e| as_root.naming_what_stays(e))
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

pub(super) fn put_if_unchanged(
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
    let res = put_in_place(cx, found, release, &lock, as_root, fetched, out).map_err(classify_install_error)?;
    Ok(VendorAppUpdateItem {
        name: res.name,
        status: "updated".to_string(),
        release: Some(res.release),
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

fn removal_of(cx: &Context, name: &str, record: &Record) -> Removal {
    let found = cx.places.find(name).ok().flatten();
    let recipe: Option<&Recipe> = found.as_ref().map(|found| found.entry.download());
    removal_now(record.removal.as_ref(), recipe).unwrap_or_default()
}

fn for_the_trash<'r>(cx: &Context, app: &Path, removal: &'r Removal) -> (Vec<PathBuf>, Vec<&'r String>) {
    let app = app.to_path_buf();
    let real = leftovers::resolved(&app);
    let (folders, mut named) = own_folders(cx, [app, real], &removal.keeps);
    let within = |inner: &str, outer: &str| Path::new(inner).starts_with(outer);
    named.retain(|path| !removal.work.iter().any(|work| within(path, work) || within(work, path)));
    (folders, named)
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
    let expected = {
        let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
        recorded(cx, name)?
    };
    if args.trash {
        let removal = removal_of(cx, name, &expected);
        let (folders, paths) = for_the_trash(cx, &folder, &removal);
        trash::check(&cx.home, &paths).map_err(ActionError::io)?;
        if removal.before.is_empty() {
            refuse_while_used(cx, name, &folders, out)?;
        }
    }
    let going: Vec<String> = match packages::going_with(cx, name) {
        Ok(going) => going.into_iter().collect(),
        Err(e) => {
            out.err_line(&format!(
                "crowbar vendor-apps: the Void packages installed for {name} stay: {}",
                e.message
            ));
            Vec::new()
        }
    };
    let mut acts = Vec::with_capacity(expected.root_remove.len() + 1);
    for command in &expected.root_remove {
        acts.push(command.to_root_act(None).map_err(ActionError::corrupt_state)?);
    }
    acts.extend(going.chunks(MAX_PACKAGES_PER_ACT).map(RootAct::software_remove));
    let root_acts_ran = run_root_acts(root_helper_socket, "root removal", &acts, StepName::Remove, out)?;

    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let mut record = recorded(cx, name)?;
    if !expected.install_id.is_empty() && record.install_id != expected.install_id {
        return Err(ActionError::conflict(format!(
            "{name} was reinstalled while waiting to remove it, so the newer install is left in place"
        )));
    }
    let removal = removal_of(cx, name, &record);
    record.removal = Some(removal.clone());
    run_before_removal(cx, name, &record, out);
    let (folders, for_trash) = for_the_trash(cx, &folder, &removal);
    if args.trash {
        refuse_while_used(cx, name, &folders, out)
            .and_then(|()| trash::check(&cx.home, &for_trash).map_err(ActionError::io))
            .map_err(|e| match root_acts_ran {
                0 => e,
                _ => ActionError::new(
                    e.kind,
                    format!("{} What it needed root for is done already.", e.message),
                ),
            })?;
    }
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
    if let Err(e) = packages::forget(cx, name, &lock) {
        out.err_line(&format!("crowbar vendor-apps: {e}"));
    }
    let trashed = if args.trash {
        crowbar_fs::trash::trash_root()
            .and_then(|trash| trash::move_all(&cx.home, &for_trash, &trash))
            .map_err(|e| {
                ActionError::io(format!(
                    "{} is removed. Its settings and data are where they were: {e}",
                    label(cx, name)
                ))
            })?
    } else {
        Vec::new()
    };
    for path in &trashed {
        out.out_line(&format!("Moved {} to the Trash.", cx.home.show(path)));
    }
    let left = say_what_is_left(cx, name, &record, [folder.clone(), real_folder], out);
    Ok(VendorAppRemoveResult {
        name: name.to_string(),
        removed_path: folder.display().to_string(),
        removed_links,
        removed_creates,
        removed_desktop_files,
        root_acts_ran,
        still_running: left.still_running,
        kept: left.kept,
        holds: left.holds,
        work: left.work,
        removed_packages: going,
        trashed: trashed.iter().map(|path| path.display().to_string()).collect(),
    })
}

/// What removing an app left in the home and running.
struct Left {
    still_running: Vec<VendorAppProcess>,
    kept: Vec<VendorAppKept>,
    holds: Option<String>,
    work: Vec<String>,
}

/// Where the app's own programs may run from: its folders, and each path it
/// keeps that passes the recipe's check, with the links above it resolved. A
/// link in the path's own place is not followed: what it points at is not the
/// app's. Also gives those kept paths, each once.
fn own_folders<'k>(cx: &Context, app_folders: [PathBuf; 2], keeps: &'k [String]) -> (Vec<PathBuf>, Vec<&'k String>) {
    let mut named: Vec<&String> = Vec::new();
    for path in keeps {
        if !named.contains(&path) && check_keeps(path).is_ok() {
            named.push(path);
        }
    }
    let mut folders = app_folders.to_vec();
    for kept_path in &named {
        folders.push(leftovers::resolved_above(&cx.home.root().join(kept_path)));
    }
    (folders, named)
}

/// Says which of the app's own processes still run, from its folder or
/// from what it keeps, and what it keeps, with each one's size, what they can
/// hold, and how to stop or delete them. Where the person's own work can be is named apart, with
/// no such command. Nothing is stopped or deleted.
fn say_what_is_left(cx: &Context, name: &str, record: &Record, app_folders: [PathBuf; 2], out: &Output<'_>) -> Left {
    let keeps: &[String] = record.removal.as_ref().map_or(&[], |removal| &removal.keeps);
    let (folders, named) = own_folders(cx, app_folders, keeps);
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
            })
        })
        .collect();
    let holds = record.removal.as_ref().and_then(|removal| removal.holds.clone());
    let holds = holds.filter(|_| !kept.is_empty());
    let still_running = leftovers::running_from(&folders);
    if !still_running.is_empty() {
        out.out_line(&format!("{name}'s own processes still run:"));
        for process in &still_running {
            out.out_line(&format!("  {}  {}", process.pid, process.command));
        }
        let pids: Vec<String> = still_running.iter().map(|p| p.pid.to_string()).collect();
        out.out_line(&format!("To stop them: kill {}", pids.join(" ")));
    }
    if named.is_empty() {
        out.out_line(&format!("{name}'s own settings and data in your home are kept."));
    } else if !kept.is_empty() {
        out.out_line(&format!("{name}'s own settings and data in your home are kept:"));
        let mut delete = String::new();
        for k in &kept {
            out.out_line(&format!("  ~/{}  {}", k.path, size(k.bytes)));
            delete.push_str(" ~/");
            delete.push_str(&leftovers::quoted(&k.path));
        }
        if let Some(holds) = &holds {
            out.out_line(&format!("They can hold {}.", leftovers::printable(holds)));
        }
        out.out_line(&format!("To delete them: rm -r{delete}"));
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
        kept,
        holds,
        work,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Home;
    use crowbar_actions::vendor_apps::recipe::Places;
    use proptest::prelude::*;

    fn paths() -> impl Strategy<Value = Vec<String>> {
        prop::collection::vec("\\.(a|b|ssh|local/share)(/(a|b|\\.\\.)){0,2}", 0..5)
    }

    proptest! {
        #[test]
        fn the_trash_is_never_offered_a_path_the_recipe_does_not_keep_or_one_that_can_hold_the_person_s_work(
            keeps in paths(),
            work in paths(),
        ) {
            let home = Home::at(Path::new("/nonexistent/home"));
            let cx = Context {
                places: Places { person: home.recipes(), shipped: "/nonexistent/recipes".into() },
                home,
                arch: "x86_64",
                musl: false,
            };
            let removal = Removal { keeps, work, ..Removal::default() };
            let (_, offered) = for_the_trash(&cx, &cx.home.app("tool"), &removal);
            let is_beneath = |inner: &str, outer: &str| inner == outer || inner.starts_with(&format!("{outer}/"));
            let can_go = |path: &String| {
                check_keeps(path).is_ok()
                    && !removal.work.iter().any(|work| is_beneath(path, work) || is_beneath(work, path))
            };
            for path in &removal.keeps {
                prop_assert_eq!(offered.contains(&path), can_go(path), "{}", path);
            }
            prop_assert!(offered.iter().all(|path| removal.keeps.contains(path)));
        }
    }
}
