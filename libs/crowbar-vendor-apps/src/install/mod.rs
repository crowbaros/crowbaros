//! What the vendor-app engine does: install, list, show, save, update, and
//! remove.

mod apply;
mod claims;
mod installed;
mod keeps;
mod left_behind;
mod lifecycle;
mod names;
mod next_step;
mod packages;
mod planned;
mod query;
mod side_by_side;
mod system;
mod void_app;
mod web;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use claims::For;
use crowbar_ipc::root_helper::{RootAct, RootReply};

use crate::format::appimage;
use crate::output::Output;
use crate::store::{AppImageVersion, Home, Record};
use crate::{desktop_entry, is_systems_root, machine, version, void};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::StepName;
use crowbar_actions::root_helper;
use crowbar_actions::snapshots::{self, RESTORE_WAITS};
use crowbar_actions::software::{XBPS_INSTALL_NAME, installed_versions, plan_install};
use crowbar_actions::vendor_apps;
use crowbar_actions::vendor_apps::recipe::{
    App, Entry, Format, Found, Places, Recipe, Removal, Start, VoidApp, check_name,
};

pub(crate) use apply::install_app;
pub(crate) use keeps::in_use;
pub(crate) use lifecycle::{check_apps, remove_app, update_apps};
pub(crate) use next_step::next;
pub(crate) use packages::in_use as packages_in_use;
pub(crate) use packages::settle_all as settle_packages;
pub(crate) use planned::plan_updates;
pub(crate) use query::{discard_recipe, is_installed, kind, list_apps, save_recipe, show_app, size, told_by_recipe};
pub(crate) use web::{NAMED_FOR_A_WEBSITE, add_shown_website, add_website, look_up_site};

pub(crate) struct Context {
    pub(crate) home: Home,
    pub(crate) places: Places,
    pub(crate) arch: &'static str,
    /// Whether the system's libc is musl's.
    pub(crate) musl: bool,
}

impl Context {
    pub(crate) fn from_env() -> Result<Context, ActionError> {
        let home = Home::from_env()?;
        let places = Places::new(home.recipes());
        Ok(Context {
            home,
            places,
            arch: std::env::consts::ARCH,
            musl: machine::is_musl(),
        })
    }

    /// The recipe of this name, saying where it came from, or why there is
    /// none, with where else the name is.
    pub(super) fn recipe(&self, name: &str, out: &Output<'_>) -> Result<Found, ActionError> {
        check_asked_for(self, name)?;
        if let Some(found) = self.places.find(name).map_err(ActionError::invalid_input)? {
            out.out_line(&found.describe());
            return Ok(found);
        }
        Err(missing_recipe_error(self, name))
    }
}

pub(super) struct Other {
    pub(super) name: String,
    pub(super) record: Record,
    pub(super) entry: Option<Entry>,
}

impl Other {
    pub(super) fn packages(&self) -> &[String] {
        self.entry.as_ref().map_or(&[], Entry::void_packages)
    }
}

pub(super) fn other_apps(cx: &Context, app: &str) -> Result<Vec<Other>, String> {
    let installed = cx.home.installed()?.into_iter().filter(|(name, _)| name != app);
    let with_recipe = |(name, record): (String, Record)| {
        let found = cx.places.find(&name)?;
        let found = found.and_then(|found| installed::as_installed(found, Some(&record)).ok());
        Ok(Other {
            entry: found.map(|found| found.entry),
            name,
            record,
        })
    };
    let mut others: Vec<Other> = installed.map(with_recipe).collect::<Result<_, String>>()?;
    others.extend(void_apps_but(cx, Some(app))?.into_iter().map(|found| Other {
        name: found.name,
        record: Record::default(),
        entry: Some(found.entry),
    }));
    Ok(others)
}

pub(super) fn void_apps_but(cx: &Context, app: Option<&str>) -> Result<Vec<Found>, String> {
    let names = cx.places.shipped_names()?.into_iter();
    let has_no_record = |name: &String| !cx.home.machine().install_record(name).is_file();
    let others = names.filter(|name| app != Some(name.as_str()) && has_no_record(name));
    let found = others.filter_map(|name| cx.places.void_app(&name).transpose());
    let is_there = |found: &Result<Found, String>| {
        let app = found.as_ref().ok().and_then(|found| found.entry.void());
        app.is_none_or(|app| cx.home.machine().has_package(app.package()))
    };
    found.filter(is_there).collect()
}

fn carried_by_void(name: &str) -> String {
    format!(
        "Void's repositories carry {name}: install it with `sudo {XBPS_INSTALL_NAME} {name}`. Or run `crowbar software install {name}`."
    )
}

fn void_app_with(cx: &Context, package: &str) -> Option<String> {
    let has_it = |app: &VoidApp| app.packages.iter().any(|name| name == package);
    let (recipes, _) = cx.places.list_all();
    let app = recipes
        .into_iter()
        .find(|found| found.entry.void().is_some_and(has_it))?;
    Some(app.name)
}

pub(super) fn check_asked_for(cx: &Context, name: &str) -> Result<(), ActionError> {
    check_name(name).map_err(|why| match void_app_with(cx, name) {
        Some(_) => missing_recipe_error(cx, name),
        None => ActionError::invalid_input(why),
    })
}

pub(super) fn missing_recipe_error(cx: &Context, name: &str) -> ActionError {
    let elsewhere = match void_app_with(cx, name) {
        Some(app) => format!("It comes with `{app}` in the catalog."),
        None => match void::carries(name) {
            void::Carried::Yes => carried_by_void(name),
            void::Carried::No => format!(
                "Void's repositories do not carry {name} either. Create a recipe with `crowbar vendor-apps save`."
            ),
            void::Carried::Unknown(why) => format!("Whether Void's repositories carry {name} is not known: {why}."),
        },
    };
    ActionError::invalid_input(format!(
        "there is no recipe for {name} in {} or {}.\n{elsewhere}",
        cx.home.show(&cx.places.person),
        cx.places.shipped.display()
    ))
}

pub(super) fn refuse_systems_root() -> Result<(), ActionError> {
    if is_systems_root() {
        return Err(ActionError::permission_denied(
            "crowbar vendor-apps runs as the person, never as root: it asks for what an app needs root for",
        ));
    }
    Ok(())
}

pub(super) fn record_version(cx: &Context, name: &str, record: Option<&Record>) -> (Option<String>, Option<String>) {
    match record {
        Some(rec) if rec.web.is_some() => (None, None),
        Some(rec) => match reported_version(cx, name, rec) {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        },
        None => (None, None),
    }
}

/// What the app says its version is. An AppImage's is the one its launcher
/// entry gives, read from the AppImage as it is now.
pub(super) fn reported_version(cx: &Context, name: &str, record: &Record) -> Result<String, String> {
    if let Some(image) = &record.appimage {
        let path = cx.home.app(name).join(&image.file);
        return match &image.version {
            AppImageVersion::Entry(entry) => appimage::version(&path, entry),
            AppImageVersion::Release(tag) => {
                appimage::check_dwarfs(&path)?;
                Ok(tag.clone())
            }
        };
    }
    let (program, args) = record
        .version
        .split_first()
        .ok_or("its record names no version command")?;
    let path = installed_program(cx, name, record, program)
        .ok_or_else(|| format!("its version command names {program}, which it does not link"))?;
    crowbar_actions::vendor_apps::recipe::check_version_env(&record.version_env)?;
    version::reported(&path, args, &record.version_env)
}

/// Where the installed app keeps the program a record's command names: a
/// program it links, or one its install step made in `~/.local/bin`.
fn installed_program(cx: &Context, name: &str, record: &Record, program: &str) -> Option<PathBuf> {
    match record.links.get(program) {
        Some(target) => Some(cx.home.app(name).join(target)),
        None if crowbar_actions::vendor_apps::recipe::makes_program(&record.creates, program) => {
            Some(cx.home.bin().join(program))
        }
        None => None,
    }
}

/// What removing an app does: the step before it as the record of an installed
/// one has it, to match what is installed, and what the app keeps as the
/// recipe says today, which may know better where the person's own work can be.
/// A recipe that says nothing of it names nothing the app keeps. The record
/// speaks for all of it where there is no recipe, or where that is one of the
/// person's own that the app was not installed with.
pub(super) fn removal_now(record: Option<&Record>, found: Option<&Found>) -> Option<Removal> {
    let recorded = record.and_then(|record| record.removal.as_ref());
    let is_another =
        |found: &&Found| record.is_some_and(|record| installed::held_by_its_recipe(found, record).is_some());
    let Some(found) = found.filter(|found| !is_another(found)) else {
        return recorded.cloned();
    };
    let today = found.entry.removal().cloned();
    match recorded {
        Some(recorded) => Some(Removal {
            before: recorded.before.clone(),
            ..today.unwrap_or_default()
        }),
        None => today,
    }
}

#[derive(Clone, Copy)]
pub(super) enum StepOf<'a> {
    Download(&'a Record),
    Package,
}

pub(super) fn step_command(cx: &Context, name: &str, of: StepOf<'_>, argv: &[String]) -> Result<Command, String> {
    let (program, args) = argv.split_first().ok_or("it names no program")?;
    let path = match of {
        StepOf::Download(record) => own_program(cx, name, record, program)?,
        StepOf::Package => cx.home.machine().program(program),
    };
    let mut command = Command::new(path);
    command.args(args);
    Ok(command)
}

/// The program an app's own step names, where the installed app keeps it: a
/// link's target only as a plain path inside the app's folder, and a program
/// in `~/.local/bin` only where that folder is not a link to storage
/// elsewhere.
fn own_program(cx: &Context, name: &str, record: &Record, program: &str) -> Result<PathBuf, String> {
    check_name(program)?;
    let plain = |path: &Path| path.components().all(|c| matches!(c, std::path::Component::Normal(_)));
    if let Some(target) = record.links.get(program) {
        if target.is_empty() || !plain(Path::new(target)) {
            return Err(format!(
                "its link {program} points at {target:?}, outside the app's folder"
            ));
        }
        apply::check_program(&cx.home.app(name), target)?;
    }
    let path = installed_program(cx, name, record, program).ok_or_else(|| format!("{name} does not link {program}"))?;
    if std::fs::symlink_metadata(cx.home.bin()).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(format!(
            "{} is a link to storage elsewhere",
            cx.home.show(&cx.home.bin())
        ));
    }
    Ok(path)
}

/// How long the app's own step before removal may take.
const BEFORE_REMOVAL_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs the command the record says to run before the app is removed, as
/// the person, with no input, and says how it went. A step that fails or
/// runs out of time is said, and the removal goes on.
pub(super) fn run_before_removal(cx: &Context, name: &str, record: &Record, out: &Output<'_>) {
    let Some(before) = (record.removal.as_ref())
        .map(|removal| &removal.before)
        .filter(|before| !before.is_empty())
    else {
        return;
    };
    let shown = crate::leftovers::printable(
        &record
            .removal
            .as_ref()
            .map_or_default(|removal| removal.before.join(" ")),
    );
    let mut command = match step_command(cx, name, StepOf::Download(record), before) {
        Ok(command) => command,
        Err(why) => {
            out.err_line(&format!(
                "crowbar vendor-apps: {name}'s step before removal, {shown}, is not run: {}",
                crate::leftovers::printable(&why)
            ));
            return;
        }
    };
    out.out_line(&format!("Running {name}'s own step before removal: {shown}"));
    let ran = crate::exec::output_within(&mut command, BEFORE_REMOVAL_TIMEOUT);
    let failed = match ran {
        Ok(Some(output)) if output.status.success() => return,
        Ok(Some(output)) => {
            let first = |bytes: &[u8]| {
                String::from_utf8_lossy(bytes)
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .map(crate::leftovers::printable)
            };
            match first(&output.stderr).or_else(|| first(&output.stdout)) {
                Some(said) => format!("it failed ({}): {said}", output.status),
                None => format!("it failed ({})", output.status),
            }
        }
        Ok(None) => format!(
            "it did not end in {} seconds, and was stopped",
            BEFORE_REMOVAL_TIMEOUT.as_secs()
        ),
        Err(e) => format!("it cannot run: {e}"),
    };
    out.err_line(&format!(
        "crowbar vendor-apps: {name}'s step before removal, {shown}: {failed}. {name} is removed all the same."
    ));
}

pub(crate) fn label(cx: &Context, name: &str) -> String {
    let has_no_record = !cx.home.machine().install_record(name).is_file();
    if let Some(entry) = has_no_record.then(|| installed::void_app(cx, name)).flatten() {
        return vendor_apps::label(&entry.app.name, name, true);
    }
    match cx.places.find(name) {
        Ok(Some(found)) => vendor_apps::label(&found.entry.app.name, name, !found.mine),
        _ => title_with_no_recipe(cx, name, cx.home.record(name).ok().flatten().as_ref()),
    }
}

fn title_with_no_recipe(cx: &Context, name: &str, record: Option<&Record>) -> String {
    let own = |name: &str, record: Option<&Record>| match record.and_then(|record| record.void.as_ref()) {
        Some(entry) => entry.app.name.clone(),
        None => App::named_for(name).name,
    };
    let title = own(name, record);
    let folded = title.to_lowercase();
    let (recipes, _) = cx.places.list_all();
    let same_title = recipes
        .iter()
        .any(|found| found.name != name && found.entry.app.name.to_lowercase() == folded);
    let same_without_recipe = || {
        cx.home.installed_names().into_iter().any(|other| {
            other != name
                && !recipes.iter().any(|found| found.name == other)
                && own(&other, cx.home.record(&other).ok().flatten().as_ref()).to_lowercase() == folded
        })
    };
    vendor_apps::label(&title, name, !same_title && !same_without_recipe())
}

pub(super) fn unmet_packages(recipe: &Recipe, out: &Output<'_>) -> Vec<String> {
    let named = recipe.void_packages();
    let mut installed = Vec::new();
    if !named.is_empty() {
        match installed_versions() {
            Ok(there) => installed.extend(named.iter().filter(|name| there.contains_key(*name))),
            Err(e) => out.out_line(&format!(
                "Which Void packages are installed is not known, so all the recipe names are asked for: {e}"
            )),
        }
    }
    if !installed.is_empty() {
        let names: Vec<&str> = installed.iter().map(|name| name.as_str()).collect();
        out.out_line(&format!("Void packages already installed: {}.", names.join(", ")));
    }
    named.iter().filter(|name| !installed.contains(name)).cloned().collect()
}

#[derive(Default)]
pub(super) struct AsRoot {
    pub(super) acts: usize,
    packages: Vec<String>,
    files_in: Option<String>,
}

impl AsRoot {
    pub(super) fn naming_what_stays(&self, error: ActionError) -> ActionError {
        let packages = Some(self.packages.join(", "))
            .filter(|packages| !packages.is_empty())
            .map(|packages| format!(" The Void packages installed for it stay: {packages}."));
        let files = (self.files_in.as_ref())
            .map(|folder| format!(" Its files are in {folder}. Install it again, or remove it to take them away."));
        let message = [Some(error.message), packages, files]
            .into_iter()
            .flatten()
            .collect::<String>();
        ActionError::new(error.kind, message)
    }
}

pub(super) fn check_root_acts(recipe: &Recipe, tag: &str) -> Result<(), ActionError> {
    recipe
        .install_root_acts(tag, |_| false)
        .and_then(|_| recipe.remove_root_commands(tag))
        .map(|_| ())
        .map_err(ActionError::invalid_input)
}

pub(super) fn refuse_while_its_packages_need_an_update(
    root_helper_socket: &Path,
    recipe: &Recipe,
) -> Result<(), ActionError> {
    let missing = unmet_packages(recipe, &Output::Discard);
    if missing.is_empty() {
        return Ok(());
    }
    plan_install(root_helper_socket, &missing).map(drop)
}

fn run_unmet_root_acts(
    cx: &Context,
    root_helper_socket: &Path,
    found: &Found,
    of: For,
    tag: &str,
    unpacked: Option<&system::Unpacked>,
    out: &Output<'_>,
) -> Result<AsRoot, ActionError> {
    let recipe = found.download().map_err(ActionError::invalid_input)?;
    let missing = unmet_packages(recipe, out);
    let mut acts = recipe
        .install_root_acts(tag, |name| !missing.iter().any(|package| package == name))
        .map_err(ActionError::invalid_input)?;
    acts.extend(unpacked.map(system::Unpacked::act));
    let as_root = noting_packages(cx, &found.name, of, &missing, out, |on_the_yes| {
        run_root_acts(root_helper_socket, "root", &acts, StepName::Install, on_the_yes, out)
    })?;
    Ok(AsRoot {
        files_in: unpacked.map(|unpacked| unpacked.goes_in.clone()),
        ..as_root
    })
}

fn noting_packages(
    cx: &Context,
    name: &str,
    of: For,
    missing: &[String],
    out: &Output<'_>,
    ask: impl FnOnce(&dyn Fn()) -> Result<usize, ActionError>,
) -> Result<AsRoot, ActionError> {
    if missing.is_empty() {
        return ask(&|| {}).map(|acts| AsRoot {
            acts,
            ..AsRoot::default()
        });
    }
    let stay = |why: &dyn std::fmt::Display| {
        out.err_line(&format!(
            "crowbar vendor-apps: The Void packages installed now stay when {} is removed: {why}",
            label(cx, name)
        ));
    };
    let noted = cx.home.added_packages().inspect_err(|e| stay(e));
    let can_note = noted.is_ok();
    let noted = noted.unwrap_or_default().remove(name).unwrap_or_default();
    let noted: Vec<String> = missing.iter().filter(|name| noted.contains(*name)).cloned().collect();
    out.packages(missing, &noted);
    let ran = ask(&|| {
        if can_note && let Err(e) = packages::note(cx, name, of, missing) {
            stay(&e);
        }
    });
    let mut packages = Vec::new();
    if can_note {
        match installed_versions() {
            Ok(there) => {
                let settled = packages::settle(cx, &[name], &there).and_then(|()| cx.home.added_packages());
                let noted = settled.inspect_err(|e| stay(e)).unwrap_or_default().remove(name);
                let noted = noted.unwrap_or_default();
                packages.extend(missing.iter().filter(|name| noted.contains(*name)).cloned());
            }
            Err(e) => out.err_line(&format!("crowbar vendor-apps: {e}")),
        }
    }
    match ran {
        Ok(acts) => Ok(AsRoot {
            acts,
            packages,
            files_in: None,
        }),
        Err(e) => Err(AsRoot {
            packages,
            ..AsRoot::default()
        }
        .naming_what_stays(e)),
    }
}

pub(super) fn run_root_acts(
    root_helper_socket: &Path,
    label: &str,
    acts: &[RootAct],
    at_the_yes: StepName,
    on_the_yes: impl Fn(),
    out: &Output<'_>,
) -> Result<usize, ActionError> {
    if acts.is_empty() {
        out.step(at_the_yes);
        return Ok(0);
    }
    let are_commands_alone = acts.iter().all(|act| matches!(act, RootAct::Command { .. }));
    if are_commands_alone && snapshots::a_restore_waits_at(root_helper_socket) {
        return Err(ActionError::conflict(RESTORE_WAITS));
    }
    out.step(StepName::Ask);
    out.out_line(&format!(
        "Asking for {} {label} {}...",
        acts.len(),
        if acts.len() == 1 { "act" } else { "acts" }
    ));
    root_helper::run_acts_told(root_helper_socket, acts, |reply| match reply {
        RootReply::Running => {
            on_the_yes();
            out.step(at_the_yes);
        }
        RootReply::Output { stream, text } => out.chunk(stream, &text),
        _ => {}
    })?;
    Ok(acts.len())
}

/// Refuses, before anything is written, a home whose path the app's
/// launcher entry could not hold safely: its `Exec` line names the AppImage,
/// or the program an unpacked app's entry starts, by its full path.
pub(super) fn check_home(cx: &Context, found: &Found) -> Result<(), String> {
    let recipe = found.download()?;
    if recipe.format == Format::Appimage {
        desktop_entry::exec_argument(&kept_appimage(cx, &found.name))?;
    }
    if recipe.format != Format::Appimage && recipe.desktop.is_some() {
        desktop_entry::exec_argument(&vendor_program(cx, found)?)?;
    }
    Ok(())
}

/// The script a recipe's `[start]` puts in the app's folder.
pub(super) const START_FILE: &str = "crowbar-start";

/// Where Base keeps the programs a recipe's `[start]` names.
const START_PROGRAMS: &str = "/usr/local/lib/crowbaros/start";

/// The program an unpacked app's launcher entry starts, where it is kept:
/// the `[start]` script where the recipe has one, or the vendor's own.
pub(super) fn kept_program(cx: &Context, found: &Found) -> Result<PathBuf, String> {
    match &found.download()?.start {
        Some(_) => Ok(cx.home.app(&found.name).join(START_FILE)),
        None => vendor_program(cx, found),
    }
}

/// Writes the `[start]` script into the staged app folder. It hands the
/// vendor's program and every argument to Base's start program, or starts
/// the vendor's program itself on a Base that does not ship one. There it
/// refuses what only the start program keeps apart from the person's app:
/// the arguments of the recipe's own actions, and any start by a thread.
pub(super) fn write_start(cx: &Context, found: &Found, start: &Start, staged: &Path) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt;
    let program = vendor_program(cx, found)?;
    desktop_entry::exec_argument(&program)?;
    let program = program.display();
    let name = &found.name;
    let with = format!("{START_PROGRAMS}/{}", start.with);
    let arguments: Vec<&str> = start.actions.iter().map(|action| action.argument.as_str()).collect();
    let actions = if arguments.is_empty() {
        String::new()
    } else {
        format!(
            r#"case "${{1:-}}" in
  {})
    said="{name}: this action needs a newer CrowbarOS"
    echo "$said" >&2
    notify-send "$said" 2>/dev/null
    exit 64 ;;
esac
"#,
            arguments.join("|")
        )
    };
    let script = format!(
        r#"#!/bin/sh
if [ -x "{with}" ]; then
  exec "{with}" "{program}" "$@"
fi
{actions}if [ -n "${{CROWBAR_THREAD_ID:-}}" ] && [ "$*" != --version ]; then
  echo "{name}: a thread needs a newer CrowbarOS to start this app apart from the person's" >&2
  exit 64
fi
exec "{program}" "$@"
"#
    );
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(staged.join(START_FILE))
        .and_then(|mut file| file.write_all(script.as_bytes()))
        .map_err(|e| format!("cannot write the app's {START_FILE}: {e}"))
}

/// The vendor's program the recipe's `version` names, where the app keeps it.
fn vendor_program(cx: &Context, found: &Found) -> Result<PathBuf, String> {
    let recipe = found.download()?;
    let program = &recipe.version[0];
    let links = recipe.links_for(cx.arch);
    let target = links
        .get(program)
        .ok_or_else(|| format!("`version` starts with `{program}`, which is not one of the programs in `links`"))?;
    Ok(cx.home.app(&found.name).join(target))
}

/// Where an app's AppImage is kept, under its fixed name.
pub(super) fn kept_appimage(cx: &Context, name: &str) -> PathBuf {
    cx.home.app(name).join(appimage::file_name(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::error::ErrorKind;
    use crowbar_actions::vendor_apps::{VendorAppsInstallArgs, VendorAppsNextArgs, VendorAppsShowArgs};
    use std::collections::BTreeSet;

    #[test]
    fn a_personal_recipe_cannot_replace_a_confirmed_download() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path());
        let places = Places {
            person: home.recipes(),
            shipped: dir.path().join("shipped"),
        };
        std::fs::create_dir_all(&places.person).unwrap();
        std::fs::create_dir_all(&places.shipped).unwrap();
        let name = "antigravity-cli";
        let file = format!("{name}.toml");
        let shipped = include_str!("../../../crowbar-actions/recipes/antigravity-cli.toml");
        std::fs::write(places.shipped.join(&file), shipped).unwrap();
        let cx = Context {
            home,
            places,
            arch: "unsupported",
            musl: false,
        };
        let out = Output::Discard;
        let show = VendorAppsShowArgs {
            name: name.into(),
            release: false,
        };
        let shown = show_app(&cx, dir.path(), &show, &out).unwrap();
        assert_eq!(shown.toml.as_deref(), Some(shipped));
        let confirmed = VendorAppsInstallArgs {
            name: name.into(),
            revision: shown
                .toml
                .as_deref()
                .map(|toml| crate::RecipeRevision::of(toml).to_string()),
            release: None,
        };
        let unchanged = install_app(&cx, dir.path(), &confirmed, &out).unwrap_err();
        assert!(unchanged.message.contains("architecture"));
        let changed = shipped.replace("linux_amd64.json", "other.json");
        std::fs::write(cx.places.person.join(&file), changed).unwrap();
        let error = install_app(&cx, dir.path(), &confirmed, &out).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict, "{error}");
        assert!(error.message.contains("changed"));
        assert!(cx.home.record(name).unwrap().is_none());
    }

    #[test]
    fn what_root_has_in_place_is_asked_of_the_root_helper_that_was_named() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path());
        let places = Places {
            person: home.recipes(),
            shipped: dir.path().join("shipped"),
        };
        let cx = Context {
            home,
            places,
            arch: "x86_64",
            musl: false,
        };
        let record = Record {
            system: Some("/opt/crowbar-check-example".into()),
            ..crate::journal::tests::record("1")
        };
        let asks: [fn(&Context, &Path, &Record); 2] = [
            |cx, socket, record| assert!(lifecycle::look_up(cx, socket, "example", record).is_err()),
            |cx, socket, record| assert!(system::details(cx, socket, "example", Some(record)).error.is_some()),
        ];
        for (number, ask) in asks.into_iter().enumerate() {
            let socket = dir.path().join(format!("{number}.sock"));
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let asked = std::thread::spawn(move || listener.accept().is_ok());
            ask(&cx, &socket, &record);
            let given_up = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !asked.is_finished() && std::time::Instant::now() < given_up {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(asked.is_finished(), "another root helper was asked: {number}");
        }
    }

    #[test]
    fn a_record_s_variables_are_checked_before_the_version_command_runs_with_them() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path());
        let program = home.app("codex").join("codex-1");
        std::fs::create_dir_all(home.app("codex")).unwrap();
        std::fs::write(&program, "#!/bin/sh\necho \"codex 1.0 $A\"\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let places = Places::new(home.recipes());
        let cx = Context {
            home,
            places,
            arch: "x86_64",
            musl: false,
        };
        let mut record = crate::journal::tests::record("1");
        let mut reported = |name: &str, value: String| {
            record.version_env = [(name.to_string(), value)].into();
            reported_version(&cx, "codex", &record)
        };
        assert_eq!(reported("A", "set".into()).unwrap(), "codex 1.0 set");
        for (name, value) in [("A", "x".repeat(1025)), ("A", "x\ny".into()), ("1A", "x".into())] {
            let error = reported(name, value).unwrap_err();
            assert!(error.contains("`version_env"), "{error}");
        }
    }

    #[test]
    fn a_package_of_a_void_app_of_the_catalog_leads_to_its_recipe() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path());
        let places = Places {
            person: home.recipes(),
            shipped: Path::new(env!("CARGO_MANIFEST_DIR")).join("../crowbar-actions/recipes"),
        };
        let cx = Context {
            home,
            places,
            arch: "x86_64",
            musl: false,
        };
        let refused = |package: &str| {
            let name = package.to_string();
            let show = VendorAppsShowArgs {
                name: name.clone(),
                release: false,
            };
            let next = VendorAppsNextArgs { name, begin: false };
            [
                cx.recipe(package, &Output::Discard).err().unwrap(),
                show_app(&cx, Path::new("/nonexistent"), &show, &Output::Discard).unwrap_err(),
                next_step::next(&cx, &next).unwrap_err(),
            ]
        };
        let mut led = BTreeSet::new();
        for app in cx.places.list_all().0 {
            for package in app.entry.void().map_or(&[][..], |void| &void.packages) {
                if cx.places.file(package).is_some() {
                    assert_eq!(*package, app.name);
                    continue;
                }
                for error in refused(package) {
                    assert_eq!(error.kind, ErrorKind::InvalidInput);
                    let told = format!("\nIt comes with `{}` in the catalog.", app.name);
                    assert!(error.message.ends_with(&told), "{package}: {}", error.message);
                }
                led.insert(package.clone());
            }
        }
        for package in ["telegram-desktop", "Signal-Desktop", "moby", "docker-cli"] {
            assert!(led.contains(package), "{package}: {led:?}");
        }
        for error in refused("Not-A-Package") {
            assert!(error.message.contains("is not an app's name"), "{}", error.message);
        }
    }

    #[test]
    fn a_name_void_carries_is_sent_to_voids_installer_in_these_words() {
        assert_eq!(
            carried_by_void("restic"),
            "Void's repositories carry restic: install it with `sudo xbps-install restic`. Or run `crowbar software install restic`."
        );
    }
}
