use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::claims::{self, For};
use super::keeps::{self, for_the_trash};
use super::left_behind::{refuse_while_used, say_what_is_left};
use super::packages::PART_OF_THE_SYSTEM;
use super::{AsRoot, Context, Other, label, noting_packages, other_apps, packages, run_root_acts};
use crate::output::Output;
use crate::store::{Record, SetUp};
use crate::{journal, trash};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{NextStep, StepName};
use crowbar_actions::software::{self, installed_versions};
use crowbar_actions::vendor_apps::catalog::is_present;
use crowbar_actions::vendor_apps::recipe::{Found, PERSON, RootCommand, VoidApp};
use crowbar_actions::vendor_apps::{
    VendorAppInstallResult, VendorAppRelease, VendorAppRemoveResult, VendorAppSetup, VendorAppsRemoveArgs,
};
use crowbar_ipc::root_helper::{MAX_PACKAGES_PER_ACT, RootAct, SERVICE_SOURCE_DIR, ServiceAct};

pub(super) const VOID: &str = "Void";
const ACCOUNTS: &str = "/etc/passwd";

pub(super) struct Left {
    pub(super) missing: Vec<String>,
    pub(super) services_off: Vec<String>,
    commands_are_due: bool,
}

impl Left {
    pub(super) fn of(cx: &Context, app: &VoidApp, set_up: Option<&SetUp>, has: impl Fn(&str) -> bool) -> Self {
        let machine = cx.home.machine();
        let ran = has(app.package()) && set_up.is_some_and(|set_up| set_up.commands_ran);
        Self {
            missing: app.packages.iter().filter(|name| !has(name)).cloned().collect(),
            services_off: (app.services.iter())
                .filter(|name| !machine.service_is_on(name))
                .cloned()
                .collect(),
            commands_are_due: !app.setup.is_empty() && !ran,
        }
    }

    pub(super) fn is_any(&self) -> bool {
        !self.missing.is_empty() || !self.services_off.is_empty() || self.commands_are_due
    }
}

pub(super) fn installed(cx: &Context, name: &str) -> Option<Found> {
    let found = cx.places.find(name).ok().flatten()?;
    (found.entry.void().is_some() && is_present(name, &found.entry, &cx.home.machine())).then_some(found)
}

pub(super) fn left_of(cx: &Context, found: &Found, app: &VoidApp) -> Left {
    let machine = cx.home.machine();
    let set_up = cx.home.set_up().unwrap_or_default();
    Left::of(cx, app, set_up.get(&found.name), |name| machine.has_package(name))
}

pub(super) fn commands_shown(cx: &Context, app: &VoidApp) -> (Vec<String>, Vec<RootCommand>, Vec<RootCommand>) {
    let login = login_name(cx).unwrap_or_else(|_| PERSON.to_string());
    let shown = |commands: &[RootCommand]| commands.iter().map(|command| command.for_person(&login)).collect();
    (app.packages.clone(), shown(&app.setup), shown(&app.undo))
}

pub(super) fn latest(app: &VoidApp, missing: &[String]) -> Result<VendorAppRelease, String> {
    let checksum_source = "Void's signature".to_string();
    if !missing.iter().any(|name| name == app.package()) {
        let known = software::show(app.package()).map_err(|e| e.message)?;
        return Ok(VendorAppRelease {
            release: known.version,
            bytes: None,
            checksum_source,
        });
    }
    let pending = software::pending_install(missing).map_err(|e| e.message)?;
    let itself = pending.iter().find(|package| package.name == app.package());
    let release = itself.and_then(|package| package.to.clone());
    Ok(VendorAppRelease {
        release: release.ok_or_else(|| format!("Void's repositories do not say which {} they have.", app.package()))?,
        bytes: Some(pending.iter().map(|package| package.download).sum()),
        checksum_source,
    })
}

fn commands_for(cx: &Context, commands: &[RootCommand]) -> Result<Vec<RootAct>, ActionError> {
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let login = login_name(cx)?;
    let act = |command: &RootCommand| command.for_person(&login).to_root_act(None);
    let acts: Result<_, String> = commands.iter().map(act).collect();
    acts.map_err(ActionError::invalid_input)
}

fn login_name(cx: &Context) -> Result<String, ActionError> {
    let file = cx.home.machine().at(ACCOUNTS);
    let uid = crowbar_ipc::peer::current_euid().to_string();
    let accounts = std::fs::read_to_string(&file).map_err(|e| ActionError::io(format!("{ACCOUNTS}: {e}")))?;
    accounts
        .lines()
        .find_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            (fields.nth(1)? == uid).then(|| name.to_string())
        })
        .filter(|name| !name.is_empty() && !name.starts_with('-'))
        .ok_or_else(|| ActionError::unavailable(format!("{ACCOUNTS} names no account for this user.")))
}

pub(super) fn install(
    cx: &Context,
    root_helper_socket: &Path,
    found: &Found,
    app: &VoidApp,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, ActionError> {
    let name = &found.name;
    let title = &found.entry.app.name;
    out.out_line(&format!("{title}: {}", found.entry.description));
    out.out_line(&format!("  Origin:  Void's packages {}", app.packages.join(", ")));
    let there = installed_versions()?;
    let set_up = cx.home.set_up().unwrap_or_else(|e| {
        out.err_line(&format!("crowbar vendor-apps: {e}"));
        Default::default()
    });
    let left = Left::of(cx, app, set_up.get(name), |name| there.contains_key(name));
    let commands = if left.commands_are_due {
        commands_for(cx, &app.setup)?
    } else {
        Vec::new()
    };
    let _needs = {
        let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
        claims::for_what_it_needs(cx, name, For::Install, &app.packages)?
    };
    let mut acts = Vec::new();
    if !left.missing.is_empty() {
        software::pending_install(&left.missing)?;
        acts.push(RootAct::software_install(&left.missing, None));
    }
    acts.extend(
        left.services_off
            .iter()
            .map(|service| RootAct::service(ServiceAct::Enable, service)),
    );
    acts.extend(commands);
    let at_the_yes = if left.missing.is_empty() {
        StepName::SetUp
    } else {
        StepName::Download
    };
    let began = Cell::new(false);
    let ran = noting_packages(cx, name, For::Install, &left.missing, out, |note_packages| {
        let on_the_yes = || {
            began.set(true);
            note_packages();
            say_if_it_fails(note(cx, name, &left), out);
        };
        run_root_acts(root_helper_socket, "root", &acts, at_the_yes, on_the_yes, out)
    });
    if began.get() {
        say_if_it_fails(settle(cx, name, &left, ran.is_ok()), out);
    }
    let now = installed_versions();
    let version = |now: &HashMap<String, String>| now.get(app.package()).cloned();
    let AsRoot { acts: ran, .. } = ran.map_err(|e| {
        let is_there = now.as_ref().is_ok_and(|now| now.contains_key(app.package()));
        if !began.get() || !is_there {
            return e;
        }
        let rest = format!("{title} is installed, and its setup is unfinished. Install it again to finish that.");
        ActionError::new(e.kind, format!("{} {rest}", e.message))
    })?;
    if ran == 0 {
        out.out_line(&format!("{title} is installed and set up already."));
    }
    for service in &left.services_off {
        out.out_line(&format!("The {service} service is on, and starts with the machine."));
    }
    Ok(VendorAppInstallResult {
        name: name.clone(),
        origin: VOID.into(),
        release: None,
        asset: None,
        sha256: None,
        sha512: None,
        installed_path: None,
        version: now.ok().as_ref().and_then(version),
        links: Vec::new(),
        desktop_entries: Vec::new(),
        root_acts_ran: ran,
        next: found.entry.next.as_ref().map(NextStep::from),
    })
}

fn say_if_it_fails(noted: Result<(), String>, out: &Output<'_>) {
    if let Err(e) = noted {
        out.err_line(&format!(
            "crowbar vendor-apps: What was set up is not noted, so a removal leaves on the services it finds on: {e}"
        ));
    }
}

fn note(cx: &Context, name: &str, left: &Left) -> Result<(), String> {
    cx.home.change_set_up(|apps| {
        let app = apps.entry(name.to_string()).or_default();
        app.services.extend(left.services_off.iter().cloned());
        app.commands_ran &= !left.commands_are_due;
    })
}

fn settle(cx: &Context, name: &str, left: &Left, went_well: bool) -> Result<(), String> {
    let machine = cx.home.machine();
    cx.home.change_set_up(|apps| {
        let app = apps.entry(name.to_string()).or_default();
        app.services.retain(|service| machine.service_is_on(service));
        app.commands_ran |= left.commands_are_due && went_well;
    })
}

fn others_services(cx: &Context, name: &str) -> Result<BTreeSet<String>, String> {
    let services = |other: Other| Some(other.entry?.void()?.services.clone());
    Ok(other_apps(cx, name)?
        .into_iter()
        .filter_map(services)
        .flatten()
        .collect())
}

fn turned_off(
    cx: &Context,
    name: &str,
    app: &VoidApp,
    going: &BTreeSet<String>,
    set_up: Option<&SetUp>,
) -> Result<Vec<String>, ActionError> {
    let machine = cx.home.machine();
    let on: Vec<&String> = (app.services.iter())
        .filter(|service| machine.service_is_on(service))
        .collect();
    if on.is_empty() {
        return Ok(Vec::new());
    }
    let others = others_services(cx, name).map_err(ActionError::corrupt_state)?;
    let mut files = BTreeSet::new();
    for package in going {
        files.extend(software::files_of(package)?);
    }
    let goes_with_a_package = |service: &str| files.contains(&Path::new(SERVICE_SOURCE_DIR).join(service).join("run"));
    let is_its_alone =
        |service: &String| set_up.is_some_and(|set_up| set_up.services.contains(service)) && !others.contains(service);
    Ok(on
        .into_iter()
        .filter(|service| is_its_alone(service) || goes_with_a_package(service))
        .cloned()
        .collect())
}

pub(super) struct Shown {
    pub(super) setup: VendorAppSetup,
    pub(super) removes: Result<Vec<String>, String>,
}

pub(super) fn shown(cx: &Context, found: &Found, app: &VoidApp, others_known: &Result<(), String>) -> Shown {
    let mut setup = VendorAppSetup {
        services: app.services.clone(),
        ..VendorAppSetup::default()
    };
    if !is_present(&found.name, &found.entry, &cx.home.machine()) {
        return Shown {
            setup,
            removes: Ok(Vec::new()),
        };
    }
    let left = left_of(cx, found, app);
    setup.unfinished = left.is_any();
    setup.services_off = left.services_off;
    let removes = packages::app_going(cx, &found.name, app.package(), others_known).and_then(|going| {
        let going = match going {
            Ok(going) => going,
            Err(needed_by) => {
                setup.needed_by = needed_by;
                return Ok(Vec::new());
            }
        };
        let set_up = cx.home.set_up().unwrap_or_default();
        setup.turns_off = turned_off(cx, &found.name, app, &going, set_up.get(&found.name))?;
        Ok(going.into_iter().collect())
    });
    Shown {
        setup,
        removes: removes.map_err(|e| e.message),
    }
}

fn stays(cx: &Context, name: &str, needed_by: &[String]) -> ActionError {
    let title = label(cx, name);
    ActionError::conflict(match needed_by {
        [] => format!("{title} can't be removed: XBPS has it only in part. Install it again first."),
        [only] if only == PART_OF_THE_SYSTEM => format!("{title} can't be removed: it is part of CrowbarOS."),
        [only] => format!("{title} can't be removed: {only} needs it."),
        several => format!("{title} can't be removed: {} need it.", several.join(", ")),
    })
}

pub(super) fn remove(
    cx: &Context,
    root_helper_socket: &Path,
    found: &Found,
    app: &VoidApp,
    args: &VendorAppsRemoveArgs,
    out: &Output<'_>,
) -> Result<VendorAppRemoveResult, ActionError> {
    let name = found.name.as_str();
    let mut record = Record::default();
    let others_known = || journal::refuse_while_any_kept(&cx.home);
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let taken = match packages::take_app(cx, name, app.package())? {
        Ok(taken) => taken,
        Err(needed_by) => return Err(stays(cx, name, &needed_by)),
    };
    let going: Vec<String> = taken.going.iter().cloned().collect();
    let mut programs: Vec<PathBuf> = Vec::new();
    for package in &going {
        programs.extend(software::files_of(package)?);
    }
    let to_trash = || {
        let mut to_trash = for_the_trash(cx, name, &record, &others_known())?;
        to_trash.folders.extend(programs.iter().cloned());
        refuse_while_used(cx, name, &to_trash.folders, out)?;
        Ok::<_, ActionError>(to_trash)
    };
    if args.trash {
        to_trash()?;
    }
    let set_up = cx.home.set_up().unwrap_or_else(|e| {
        out.err_line(&format!("crowbar vendor-apps: {e}"));
        Default::default()
    });
    let set_up = set_up.get(name);
    let services = turned_off(cx, name, app, &taken.going, set_up)?;
    drop(lock);

    let mut acts = Vec::new();
    if set_up.is_some_and(|set_up| set_up.commands_ran) {
        acts.extend(commands_for(cx, &app.undo)?);
    }
    let undoes = !acts.is_empty();
    let began = Cell::new(false);
    acts.extend(
        services
            .iter()
            .map(|service| RootAct::service(ServiceAct::Disable, service)),
    );
    if acts.is_empty()
        && let Some(first) = going.chunks(MAX_PACKAGES_PER_ACT).next()
    {
        out.packages(first, first);
    }
    acts.extend(going.chunks(MAX_PACKAGES_PER_ACT).map(RootAct::software_remove));
    let on_the_yes = || began.set(true);
    let ran = run_root_acts(
        root_helper_socket,
        "root removal",
        &acts,
        StepName::Remove,
        on_the_yes,
        out,
    );
    let there = installed_versions();
    if let Ok(there) = &there
        && let Err(e) = packages::settle(cx, &[name], there)
    {
        out.err_line(&format!("crowbar vendor-apps: {e}"));
    }
    let is_gone = there.as_ref().is_ok_and(|there| !there.contains_key(app.package()));
    let machine = cx.home.machine();
    let noted = cx.home.change_set_up(|apps| {
        if is_gone {
            apps.remove(name);
        } else if let Some(app) = apps.get_mut(name) {
            app.services.retain(|service| machine.service_is_on(service));
            app.commands_ran &= !(undoes && began.get());
        }
    });
    if let Err(e) = noted {
        out.err_line(&format!("crowbar vendor-apps: {e}"));
    }
    let root_acts_ran = ran?;

    let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let title = &found.entry.app.name;
    out.out_line(&format!("Removed the Void packages {}.", going.join(", ")));
    for service in &services {
        out.out_line(&format!("The {service} service is off."));
    }
    packages::forget_and_say(cx, name, &taken.going, out);
    let trashed = if args.trash {
        let moved = to_trash()
            .and_then(|to_trash| trash::move_all(&cx.home, &to_trash.paths, &to_trash.trash).map_err(ActionError::io));
        moved.map_err(|e| {
            let where_they_were = format!("{title} is removed. Its settings and data are where they were:");
            ActionError::new(e.kind, format!("{where_they_were} {}", e.message))
        })?
    } else {
        Vec::new()
    };
    for path in &trashed {
        out.out_line(&format!("Moved {} to the Trash.", cx.home.show(path)));
    }
    let kept_error = keeps::removal_of(cx, name, &record).err().or(others_known().err());
    record.removal.clone_from(&app.removal);
    let left = say_what_is_left(cx, name, &record, kept_error, &programs, out);
    Ok(VendorAppRemoveResult {
        name: name.to_string(),
        removed_path: None,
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
        removed_packages: going,
        turned_off: services,
        trashed: trashed.iter().map(|path| path.display().to_string()).collect(),
    })
}
