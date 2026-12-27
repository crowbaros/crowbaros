use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::apply::{
    Checked, Fetched, Preflight, classify_install_error, fetch_checked, preflight_install, put_in_place,
};
use super::claims::{self, For};
use super::keeps::{ForTheTrash, for_the_trash, removal_of, running_now};
use super::left_behind::{refuse_while_used, say_what_is_left};
use super::side_by_side::side_by_side;
use super::{
    AsRoot, Context, check_home, check_root_acts, installed, label, packages, refuse_systems_root,
    refuse_while_its_packages_need_an_update, reported_version, run_before_removal, run_root_acts, run_unmet_root_acts,
    system, void_app,
};
use crate::origin::Release;
use crate::output::Output;
use crate::store::Record;
use crate::{checksum, journal, launcher, leftovers, trash, version};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::StepName;
use crowbar_actions::software::installed_versions;
use crowbar_actions::vendor_apps::recipe::{Format, Found};
use crowbar_actions::vendor_apps::{
    A_PART_IS_OLD, PutInPlace, ROOT_PART_IS_DONE, RUNS_ITS_OLD_VERSION, VendorAppCheckItem, VendorAppCheckResult,
    VendorAppCheckStatus, VendorAppProcess, VendorAppRemoveResult, VendorAppUpdateItem, VendorAppUpdateResult,
    VendorAppsRemoveArgs,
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
    let (installed, with_system) = chosen(cx, cx.home.installed().map_err(ActionError::io)?, names)?;
    let mut failed = Vec::new();
    let mut first_error: Option<ActionError> = None;
    let mut results = Vec::new();
    for (name, record) in &installed {
        let updated = update_one(cx, root_helper_socket, name, record, out).and_then(|item| match item {
            None if !names.is_empty() => Err(system::files_are_gone()),
            item => Ok(item),
        });
        match updated {
            Ok(item) => {
                if let Some(item) = &item {
                    out.updated(item);
                }
                results.extend(item);
            }
            Err(err) => {
                let err = crowbar_actions::software::updates::note_install_refusal(err);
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
    results.extend(with_system.iter().map(|name| VendorAppUpdateItem {
        name: name.clone(),
        status: "with_system".to_string(),
        release: None,
        version: None,
        message: Some(updates_with_the_system(name)),
        root_acts_ran: 0,
    }));
    if failed.is_empty() {
        return Ok(VendorAppUpdateResult { results });
    }
    let was_left = |item: &&VendorAppUpdateItem| matches!(item.status.as_str(), "nothing_to_update" | "with_system");
    for message in results.iter().filter(was_left).filter_map(|item| item.message.as_ref()) {
        out.out_line(message);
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
    root_helper_socket: &Path,
    names: &[String],
    out: &Output<'_>,
) -> Result<VendorAppCheckResult, ActionError> {
    refuse_systems_root()?;
    let (installed, with_system) = {
        let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
        chosen(cx, cx.home.installed().map_err(ActionError::io)?, names)?
    };
    let checked = side_by_side(installed.iter().collect(), |(name, record)| {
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
        let checked = match look_up(cx, root_helper_socket, name, record) {
            Ok(Lookup::Gone) if names.is_empty() => return None,
            Ok(Lookup::Gone) => item(
                VendorAppCheckStatus::Failed,
                None,
                None,
                Some(system::files_are_gone().message),
            ),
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
                running: running_now(cx, &newer.found.name, Some(&newer.found), record),
                download: newer.release.size_told(),
                ..item(
                    VendorAppCheckStatus::Available,
                    Some(newer.release.tag.clone()),
                    newer.reported.clone().ok(),
                    newer.why_alone().map(str::to_string),
                )
            },
            Err(missed) => item(missed.status(), None, None, Some(ActionError::from(missed).message)),
        };
        Some(checked)
    });
    let mut results: Vec<_> = checked.into_iter().flatten().collect();
    results.extend(with_system.iter().map(|name| VendorAppCheckItem {
        name: name.clone(),
        label: label(cx, name),
        status: VendorAppCheckStatus::WithSystem,
        release: None,
        version: None,
        message: Some(updates_with_the_system(name)),
        running: Vec::new(),
        download: None,
    }));
    Ok(VendorAppCheckResult { results })
}

/// The records of the installed apps that have releases, or the named ones',
/// and those named that are Void's packages. Each named one must be installed.
fn chosen(
    cx: &Context,
    mut installed: BTreeMap<String, Record>,
    names: &[String],
) -> Result<(BTreeMap<String, Record>, BTreeSet<String>), ActionError> {
    if names.is_empty() {
        installed.retain(|_, record| record.web.is_none());
        return Ok((installed, BTreeSet::new()));
    }
    let (mut chosen, mut with_system) = (BTreeMap::new(), BTreeSet::new());
    for name in names {
        crowbar_actions::vendor_apps::recipe::check_name(name).map_err(ActionError::invalid_input)?;
        if !installed.contains_key(name) && installed::void_app(cx, name).is_some() {
            with_system.insert(name.clone());
            continue;
        }
        let record = installed
            .remove(name)
            .ok_or_else(|| ActionError::invalid_input(format!("{name} is not installed")))?;
        chosen.insert(name.clone(), record);
    }
    Ok((chosen, with_system))
}

/// Why looking up an installed app's latest release found nothing to compare.
pub(super) enum Missed {
    /// The vendor could not be reached for its release.
    Unreached(ActionError),
    /// The release, or what the app needs to use it, could not be had.
    Unusable(ActionError),
    Held(ActionError),
}

impl Missed {
    pub(super) const fn status(&self) -> VendorAppCheckStatus {
        match self {
            Self::Unreached(_) => VendorAppCheckStatus::Unreachable,
            Self::Unusable(_) => VendorAppCheckStatus::Failed,
            Self::Held(_) => VendorAppCheckStatus::Held,
        }
    }
}

impl From<ActionError> for Missed {
    fn from(error: ActionError) -> Self {
        Self::Unusable(error)
    }
}

impl From<Missed> for ActionError {
    fn from(missed: Missed) -> Self {
        match missed {
            Missed::Unreached(error) | Missed::Unusable(error) | Missed::Held(error) => error,
        }
    }
}

/// What looking up an installed app's latest release found.
pub(super) enum Lookup {
    Gone,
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

const HAS_SYSTEM_FILES: &str = "Only root can change its files, so update it on its own.";
const RUNS_A_COMMAND_AS_ROOT: &str = "Its recipe runs a command as root, so update it on its own.";

impl Newer {
    pub(super) fn why_alone(&self) -> Option<&'static str> {
        let recipe = self.found.entry.download()?;
        if recipe.system.is_some() {
            return Some(HAS_SYSTEM_FILES);
        }
        let runs_a_command = recipe.root.as_ref().is_some_and(|root| !root.install.is_empty());
        runs_a_command.then_some(RUNS_A_COMMAND_AS_ROOT)
    }
}

/// Looks up an installed app's latest release and compares it with the one
/// installed. Only the release's metadata and published checksums are read.
pub(super) fn look_up(cx: &Context, root_helper_socket: &Path, name: &str, record: &Record) -> Result<Lookup, Missed> {
    if record.web.is_some() {
        return Ok(Lookup::NothingToUpdate);
    }
    let there = match &record.system {
        Some(_) => system::release_in_place(root_helper_socket, name)?,
        None => None,
    };
    if record.system.is_some() && there.is_none() {
        return Ok(Lookup::Gone);
    }
    let with_no_recipe =
        |refused: Option<&str>| Missed::Held(ActionError::invalid_input(installed::why_nothing_updates(refused)));
    let found = installed::recipe_of(cx, name, Some(record)).map_err(|why| with_no_recipe(Some(&why)))?;
    let found = found.ok_or_else(|| with_no_recipe(None))?;
    let held = |by| Err(Missed::Held(ActionError::conflict(installed::why_held(by))));
    if let Some(by) = installed::held_by_its_recipe(&found, record) {
        return held(by);
    }
    let recipe = found.download().map_err(ActionError::invalid_input)?;
    if recipe.updates_itself {
        return Ok(Lookup::UpdatesItself {
            version: reported_version(cx, name, record).ok(),
        });
    }
    recipe.check_supported().map_err(ActionError::invalid_input)?;
    check_home(cx, &found).map_err(ActionError::invalid_input)?;
    let machine = recipe.machine(cx.arch, cx.musl).map_err(ActionError::invalid_input)?;
    let release = system::release(cx, &found, &machine).map_err(|e| Missed::Unreached(ActionError::unavailable(e)))?;
    if let Some(by) = installed::held_by_its_release(&found, record, &release).map_err(ActionError::unavailable)? {
        return held(by);
    }
    let reported = reported_version(cx, name, record);
    let up_to_date = |message: String, version: Option<String>, release: Release| {
        Ok(Lookup::UpToDate {
            release: release.tag,
            version,
            message,
        })
    };
    if recipe.system.is_some() {
        if system::is_up_to_date(cx, name, there.as_ref())? {
            let msg = format!("{name} is up to date: {} is the release CrowbarOS lists.", release.tag);
            return up_to_date(msg, reported.ok(), release);
        }
    } else if recipe.format == Format::Deb {
        let asset = release.file().map_err(ActionError::unavailable)?;
        let expected = checksum::expected(recipe, &release, asset, &machine).map_err(ActionError::unavailable)?;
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
        let asset = release.file().map_err(ActionError::unavailable)?;
        let expected = checksum::expected(recipe, &release, asset, &machine).map_err(ActionError::unavailable)?;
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

fn updates_with_the_system(name: &str) -> String {
    format!("{name} comes from Void's packages, so it updates with the system.")
}

fn update_one(
    cx: &Context,
    root_helper_socket: &Path,
    name: &str,
    record: &Record,
    out: &Output<'_>,
) -> Result<Option<VendorAppUpdateItem>, ActionError> {
    out.step(StepName::Look);
    let (found, machine, release, reported) = match look_up(cx, root_helper_socket, name, record)? {
        Lookup::Gone => return Ok(None),
        Lookup::NothingToUpdate => {
            let msg = nothing_to_update(name);
            return Ok(Some(VendorAppUpdateItem {
                name: name.to_string(),
                status: "nothing_to_update".to_string(),
                release: None,
                version: None,
                message: Some(msg),
                root_acts_ran: 0,
            }));
        }
        Lookup::UpdatesItself { version } => {
            let msg = format!("{name} updates itself, so it is left to.");
            out.out_line(&msg);
            return Ok(Some(VendorAppUpdateItem {
                name: name.to_string(),
                status: "updates_itself".to_string(),
                release: None,
                version,
                message: Some(msg),
                root_acts_ran: 0,
            }));
        }
        Lookup::UpToDate {
            release,
            version,
            message,
        } => {
            out.out_line(&message);
            return Ok(Some(VendorAppUpdateItem {
                name: name.to_string(),
                status: "up_to_date".to_string(),
                release: Some(release),
                version,
                message: Some(message),
                root_acts_ran: 0,
            }));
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
            return Ok(Some(skipped(name, &release, message, 0)));
        }
    };
    let recipe = found.download().map_err(ActionError::invalid_input)?;
    refuse_while_its_packages_need_an_update(root_helper_socket, recipe)?;
    let fetched = fetch_checked(cx, &found, &release, checked, &|| false, out)?;
    let as_root = run_unmet_root_acts(
        cx,
        root_helper_socket,
        &found,
        For::Update,
        &release.tag,
        fetched.unpacked.as_ref(),
        out,
    )?;
    let put = put(cx, &found, &release, record, &as_root, &fetched, out).map_err(|e| as_root.naming_what_stays(e))?;
    if put.item.status == "updated" && !put.still_running.is_empty() {
        let what = if record.system.is_some() {
            A_PART_IS_OLD
        } else {
            RUNS_ITS_OLD_VERSION
        };
        out.out_line(&format!("{name}{what}"));
    }
    Ok(Some(put.item))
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
    let ran: Vec<(VendorAppProcess, Option<u64>)> = running_now(cx, &found.name, Some(found), record)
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
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    if cx.home.record(name).map_err(ActionError::io)?.is_none()
        && let Some(entry) = installed::void_app(cx, name)
        && let Some(app) = entry.void()
    {
        return void_app::remove(cx, root_helper_socket, (&entry, app), args, lock, out);
    }
    let folder = cx.home.app(name);
    if cx.home.record(name).map_err(ActionError::io)?.is_none() && !journal::kept(&cx.home, name) {
        let there = system::in_place(root_helper_socket, name)
            .map_err(|e| ActionError::new(e.kind, format!("{name} is not installed in your home. {}", e.message)))?
            .ok_or_else(|| ActionError::invalid_input(format!("{name} is not installed")))?;
        drop(lock);
        return remove_root_s_files_alone(cx, root_helper_socket, args, there.folder, out);
    }
    let mut expected = recorded(cx, name)?;
    let of_root = system::of_the_app(cx, root_helper_socket, name, &expected)?.map(|there| there.folder);
    let has_system_files = of_root.is_some();
    expected.system = of_root.or(expected.system);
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
    if has_system_files {
        acts.push(RootAct::system_files_remove(name));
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
    record.system = expected.system.take();
    let kept_error = match removal_of(cx, name, &record) {
        Ok(removal) => {
            record.removal = Some(removal);
            journal::refuse_while_any_kept(&cx.home).err()
        }
        Err(e) => Some(e),
    };
    run_before_removal(cx, name, &record, out);
    let to_trash = if args.trash {
        Some(
            ready_for_the_trash(cx, name, &record, out).map_err(|e| match root_acts_ran {
                0 => e,
                _ => ActionError::new(e.kind, format!("{} {ROOT_PART_IS_DONE}", e.message)),
            })?,
        )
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
    let mut links = launcher::Links::default();
    let removed = remove_files(cx, name, &record, &mut links, out);
    links.refresh(&cx.home, out);
    let (removed_creates, removed_desktop_files) = removed.map_err(ActionError::io)?;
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
    packages::forget_and_say(cx, name, going, out);
    let trashed = match &to_trash {
        Some(to_trash) => move_to_the_trash(cx, name, to_trash, out)?,
        None => Vec::new(),
    };
    let removed_recipe = match &record.web {
        Some(_) => remove_own_web_recipe(cx, name, out),
        None => None,
    };
    let mut folders = vec![folder.clone(), real_folder];
    folders.extend(record.system.iter().map(PathBuf::from));
    let left = say_what_is_left(cx, name, &record, kept_error, &folders, None, out);
    Ok(VendorAppRemoveResult {
        name: name.to_string(),
        removed_path: Some(folder.display().to_string()),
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
        turned_off: Vec::new(),
        stays: None,
        trashed,
    })
}

fn remove_files(
    cx: &Context,
    name: &str,
    record: &Record,
    links: &mut launcher::Links,
    out: &Output<'_>,
) -> Result<(Vec<String>, usize), String> {
    let mut removed_creates = Vec::new();
    for path in &record.creates {
        // A record that names more than a step may make is not followed.
        if let Err(e) = crowbar_actions::vendor_apps::recipe::check_creates(path) {
            out.err_line(&format!(
                "crowbar vendor-apps: {name}'s record is not followed here, and the path is left: {e}"
            ));
            continue;
        }
        let removed = cx.home.remove(path)?;
        links.changed(Path::new(path));
        if removed {
            out.out_line(&format!("Removed ~/{path}, which {name}'s install step made."));
            removed_creates.push(path.clone());
        }
    }
    let removed_desktop_files = launcher::remove(&cx.home, &record.desktop, links)?;
    Ok((removed_creates, removed_desktop_files))
}

fn ready_for_the_trash(
    cx: &Context,
    name: &str,
    record: &Record,
    out: &Output<'_>,
) -> Result<ForTheTrash, ActionError> {
    let to_trash = for_the_trash(cx, name, record, &journal::refuse_while_any_kept(&cx.home))?;
    refuse_while_used(cx, name, &to_trash.folders, out)?;
    Ok(to_trash)
}

fn move_to_the_trash(
    cx: &Context,
    name: &str,
    to_trash: &ForTheTrash,
    out: &Output<'_>,
) -> Result<Vec<String>, ActionError> {
    let trashed = trash::move_all(&cx.home, &to_trash.paths, &to_trash.trash).map_err(|e| {
        ActionError::io(format!(
            "{} is removed. Its settings and data are where they were: {e}",
            label(cx, name)
        ))
    })?;
    for path in &trashed {
        out.out_line(&format!("Moved {} to the Trash.", cx.home.show(path)));
    }
    Ok(trashed.iter().map(|path| path.display().to_string()).collect())
}

fn remove_root_s_files_alone(
    cx: &Context,
    root_helper_socket: &Path,
    args: &VendorAppsRemoveArgs,
    folder: String,
    out: &Output<'_>,
) -> Result<VendorAppRemoveResult, ActionError> {
    let name = args.name.as_str();
    out.out_line(&format!(
        "{} has no install in your home. Its files in {folder} are still there.",
        label(cx, name)
    ));
    let mut record = Record {
        system: Some(folder.clone()),
        ..Record::default()
    };
    if args.trash {
        let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
        ready_for_the_trash(cx, name, &record, out)?;
    }
    let acts = [RootAct::system_files_remove(name)];
    let root_acts_ran = run_root_acts(root_helper_socket, "root removal", &acts, StepName::Remove, || {}, out)?;
    let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let kept_error = match removal_of(cx, name, &record) {
        Ok(removal) => {
            record.removal = Some(removal);
            journal::refuse_while_any_kept(&cx.home).err()
        }
        Err(e) => Some(e),
    };
    let trashed = if args.trash {
        let ready = match cx.home.record(name).map_err(ActionError::io)? {
            None => ready_for_the_trash(cx, name, &record, out),
            Some(_) => Err(ActionError::conflict(format!(
                "{name} was installed while waiting to remove it, so its settings and data stay."
            ))),
        };
        let to_trash =
            ready.map_err(|e| ActionError::new(e.kind, format!("{} {folder} is removed already.", e.message)))?;
        move_to_the_trash(cx, name, &to_trash, out)?
    } else {
        Vec::new()
    };
    let left = say_what_is_left(cx, name, &record, kept_error, &[PathBuf::from(&folder)], None, out);
    Ok(VendorAppRemoveResult {
        name: name.to_string(),
        removed_path: Some(folder),
        removed_links: Vec::new(),
        removed_creates: Vec::new(),
        removed_desktop_files: 0,
        removed_recipe: None,
        root_acts_ran,
        still_running: left.still_running,
        kept: left.kept,
        kept_error: left.kept_error,
        holds: left.holds,
        work: left.work,
        removed_packages: Vec::new(),
        turned_off: Vec::new(),
        stays: None,
        trashed,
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
