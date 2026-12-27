use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::keeps::{self, running_now};
use super::names::refuse_a_name_in_use;
use super::{
    Context, check_asked_for, check_home, installed, missing_recipe_error, packages, record_version,
    refuse_systems_root, removal_now, system, title_with_no_recipe, unmet_packages,
    void_app::{self, Left, VOID},
};
use crate::digest::Algorithm;
use crate::output::Output;
use crate::store::{Record, SetUpApps, recipe_files};
use crate::{Catalog, checksum, journal, leftovers, origin, trash};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::NextStep;
use crowbar_actions::root_helper;
use crowbar_actions::software::{installed_versions, pending_install};
use crowbar_actions::vendor_apps::catalog::{self, CatalogApp, INSTALL_RECORD};
use crowbar_actions::vendor_apps::recipe::{
    AppKind, Entry, Found, Recipe, RecipeFile, Removal, Source, TakenFrom, VoidApp, check_creates, check_keeps,
    check_name, saved_by,
};
use crowbar_actions::vendor_apps::{
    CheckedRelease, Held, HeldBy, VendorAppDetails, VendorAppDiscardResult, VendorAppKeeps, VendorAppList,
    VendorAppRelease, VendorAppSaveArgs, VendorAppSaveResult, VendorAppSummary, VendorAppsShowArgs,
};

/// Lists every known vendor-app recipe (shipped and person's own, plus any
/// installed app whose recipe is missing) with installed status and version.
pub(crate) fn list_apps(cx: &Context, out: &Output<'_>) -> Result<VendorAppList, ActionError> {
    refuse_systems_root()?;
    let _lock = journal::lock_if_free(&cx.home, out).map_err(ActionError::io)?;
    let mut installed = cx.home.installed().map_err(ActionError::io)?;
    let (known, mut warnings) = catalog::read(&cx.places, &cx.home.machine());
    let void_apps = installed::void_apps(cx);
    let versions = if void_apps.is_empty() {
        Ok(HashMap::new())
    } else {
        installed_versions()
    };
    installed.extend(void_apps);
    let set_up = cx.home.set_up().unwrap_or_else(|e| {
        warnings.push(e);
        SetUpApps::new()
    });
    Ok(VendorAppList {
        apps: listed(cx, known, &installed, &versions, &set_up),
        warnings,
    })
}

fn package_version(
    app: &VoidApp,
    versions: &Result<HashMap<String, String>, ActionError>,
) -> (Option<String>, Option<String>) {
    match versions {
        Ok(versions) => (versions.get(app.package()).cloned(), None),
        Err(e) => (None, Some(e.message.clone())),
    }
}

fn listed(
    cx: &Context,
    known: Vec<CatalogApp>,
    installed: &BTreeMap<String, Record>,
    versions: &Result<HashMap<String, String>, ActionError>,
    set_up: &SetUpApps,
) -> Vec<VendorAppSummary> {
    let mut by_name: BTreeMap<String, Found> = known
        .into_iter()
        .map(|app| (app.found.name.clone(), app.found))
        .collect();
    let machine = cx.home.machine();
    let all_names: BTreeSet<String> = by_name.keys().chain(installed.keys()).cloned().collect();

    let mut apps = Vec::with_capacity(all_names.len());
    for name in all_names {
        let record = installed.get(&name);
        let found = by_name
            .remove(&name)
            .and_then(|found| installed::as_installed(found, record).ok());
        let is_there = record.is_some_and(installed::is_there);
        let installed_path = record.and_then(|record| installed::folder(cx, &name, record));
        let record = record.filter(|_| found.is_none() || is_there);
        let installed_void = record.and_then(Record::void_app);
        let (version, version_error) = match installed_void {
            Some(app) => package_version(app, versions),
            None => record_version(cx, &name, record.filter(|_| is_there)),
        };
        let setup_unfinished = installed_void
            .is_some_and(|app| Left::of(cx, app, set_up.get(&name), |package| machine.has_package(package)).is_any());
        let summary = match (found, record) {
            (Some(found), record) => {
                let Entry { description, app, .. } = &found.entry;
                let recipe = found.entry.download();
                let void = found.entry.void();
                VendorAppSummary {
                    name: name.clone(),
                    title: app.name.clone(),
                    description: description.clone(),
                    kind: found.entry.source.kind(),
                    group: app.group,
                    maker: app.maker.clone(),
                    format: recipe.map(|r| r.format.as_str().to_string()),
                    updates_itself: recipe.map(|r| r.updates_itself),
                    needs_root: void.is_some()
                        || recipe.is_some_and(Recipe::needs_root)
                        || record.is_some_and(|r| !r.root_remove.is_empty()),
                    source: if found.mine { "person" } else { "shipped" }.to_string(),
                    replaces_shipped: found.replaces.is_some(),
                    recipe_path: found.mine.then(|| found.path.display().to_string()),
                    origin: void.is_none().then(|| origin_of(&found.entry)),
                    packages: void.map_or_default(|void| void.packages.clone()),
                    address: address_of(&found.entry),
                    entry: launcher_entry(&name, Some(&found.entry), record),
                    installed: record.is_some(),
                    installed_path,
                    setup_unfinished,
                    version,
                    version_error,
                }
            }
            (None, Some(record)) => VendorAppSummary {
                setup_unfinished,
                version,
                version_error,
                ..with_no_recipe(cx, &name, record)
            },
            (None, None) => continue,
        };
        apps.push(summary);
    }
    apps
}

fn with_no_recipe(cx: &Context, name: &str, record: &Record) -> VendorAppSummary {
    let file = cx.places.file(name);
    VendorAppSummary {
        name: name.to_string(),
        title: title_with_no_recipe(cx, name, Some(record)),
        description: String::new(),
        kind: record.kind(),
        group: None,
        maker: None,
        format: None,
        updates_itself: None,
        needs_root: record.void.is_some() || record.system.is_some() || !record.root_remove.is_empty(),
        source: source_with_no_recipe(file.as_ref()),
        replaces_shipped: file.as_ref().is_some_and(|f| f.replaces.is_some()),
        recipe_path: file.map(|f| f.path.display().to_string()),
        origin: record.void.is_none().then(|| record.origin.clone()),
        packages: record.void_app().map_or_default(|app| app.packages.clone()),
        address: record.web.clone(),
        entry: launcher_entry(name, None, Some(record)),
        installed: installed::is_there(record),
        installed_path: installed::folder(cx, name, record),
        setup_unfinished: false,
        version: None,
        version_error: None,
    }
}

pub(crate) fn told_by_recipe(cx: &Context, known: Vec<CatalogApp>) -> Catalog {
    let mut installed = installed::void_apps(cx);
    for name in cx.home.installed_names() {
        installed.extend(cx.home.record(&name).ok().flatten().map(|record| (name, record)));
    }
    let by_recipe = |CatalogApp { found, present }: CatalogApp| {
        let record = installed.get(&found.name);
        let present = record.map_or(present, installed::is_there);
        let found = installed::as_installed(found, record).ok()?;
        Some(CatalogApp { found, present })
    };
    let apps: Vec<CatalogApp> = known.into_iter().filter_map(by_recipe).collect();
    let is_known = |name: &String| apps.iter().any(|app| app.found.name == *name);
    let rest = installed.iter().filter(|(name, _)| !is_known(name));
    let with_no_recipe = rest.map(|(name, record)| with_no_recipe(cx, name, record)).collect();
    let taken_from = apps.iter().filter_map(|CatalogApp { found, .. }| {
        let place = match installed.get(&found.name).filter(|record| installed::is_there(record)) {
            Some(record) => record.came_from(),
            None => found.entry.download().and_then(|recipe| takes_from(cx, recipe)),
        };
        Some((found.name.clone(), place?))
    });
    Catalog {
        taken_from: taken_from.collect(),
        apps,
        with_no_recipe,
        files_missing: with_files_missing(cx),
        warnings: Vec::new(),
    }
}

fn with_files_missing(cx: &Context) -> Vec<String> {
    let record = |name: &String| cx.home.record(name).ok().flatten();
    let is_missing = |name: &String| record(name).is_some_and(|record| !installed::is_there(&record));
    cx.home.installed_names().into_iter().filter(is_missing).collect()
}

pub(crate) fn size(cx: &Context, name: &str) -> Option<u64> {
    let record = cx.home.record(name).ok()??;
    if record.web.is_some() {
        return None;
    }
    let made = record.creates.iter().filter(|path| check_creates(path).is_ok());
    let made = made.map(|path| cx.home.root().join(path));
    let made = made.chain(record.system.iter().map(PathBuf::from));
    let made = made.filter_map(|path| leftovers::size(&path));
    Some(made.fold(leftovers::size(&cx.home.app(name))?, u64::saturating_add))
}

fn source_with_no_recipe(file: Option<&RecipeFile>) -> String {
    if file.is_some() { "refused" } else { "missing" }.to_string()
}

fn origin_of(entry: &Entry) -> String {
    match &entry.source {
        Source::Download(recipe) => recipe.origin_summary(),
        Source::Void(_) => VOID.into(),
        Source::Web(web) => web.host(),
    }
}

fn address_of(entry: &Entry) -> Option<String> {
    entry.web().map(|web| web.address.clone())
}

fn launcher_entry(name: &str, entry: Option<&Entry>, record: Option<&Record>) -> Option<String> {
    let void = record.and_then(Record::void_app).or_else(|| entry?.void());
    if let Some(void) = void {
        return void.entry.clone();
    }
    let has = match (record, entry.map(|entry| &entry.source)) {
        (Some(record), _) => !record.desktop.is_empty(),
        (None, Some(Source::Download(recipe))) => recipe.has_launcher_entry(),
        (None, Some(Source::Web(_))) => true,
        (None, Some(Source::Void(_)) | None) => false,
    };
    has.then(|| format!("{name}.desktop"))
}

/// Shows one vendor app's recipe, installed status, version, and root acts.
/// An installed app whose recipe is refused, or is for an app of another kind
/// than is installed, is shown from its record, with the reason, so that it
/// can still be removed. With `release`, its latest release is looked up too,
/// which is the only part that reads the network.
pub(crate) fn show_app(
    cx: &Context,
    root_helper_socket: &Path,
    args: &VendorAppsShowArgs,
    out: &Output<'_>,
) -> Result<VendorAppDetails, ActionError> {
    refuse_systems_root()?;
    let name = args.name.as_str();
    check_asked_for(cx, name)?;
    let lock = journal::lock_if_free(&cx.home, out).map_err(ActionError::io)?;
    let record = installed::now(cx, name)?;
    let (found, recipe_error) = match installed::recipe_of(cx, name, record.as_ref()) {
        Err(why) if record.is_some() => (None, Some(why)),
        found => (found.map_err(ActionError::invalid_input)?, None),
    };
    if found.is_none() && record.is_none() {
        return Err(missing_recipe_error(cx, name));
    }
    let is_there = record.as_ref().is_some_and(installed::is_there);
    let installed_void = record.as_ref().and_then(Record::void_app);
    let void = installed_void.or_else(|| found.as_ref()?.entry.void());
    let (version, version_error) = match installed_void {
        Some(app) => package_version(app, &installed_versions()),
        None => record_version(cx, name, record.as_ref().filter(|_| is_there)),
    };
    let recipe = found.as_ref().and_then(|found| found.entry.download());
    let has_system_files = recipe.is_some_and(|recipe| recipe.system.is_some())
        || record.as_ref().is_some_and(|record| record.system.is_some());
    let system = has_system_files.then(|| system::details(cx, root_helper_socket, name, record.as_ref()));
    let installed_path = record.as_ref().and_then(|record| installed::folder(cx, name, record));
    let its_commands = void.map(|app| void_app::commands_shown(cx, app));
    let missing_of_void = void.map(|app| void_app::left_of(cx, name, app).missing);
    let others_known = match &lock {
        Some(_) => journal::refuse_while_any_kept(&cx.home),
        None => Ok(()),
    };
    drop(lock);
    let (setup, going) = match void {
        Some(app) => {
            let shown = void_app::shown(cx, name, app, &others_known);
            (Some(shown.setup), shown.removes)
        }
        None if record.is_some() => {
            let going = packages::going_with(cx, name, &others_known);
            let going = going.map(|going| going.into_iter().collect());
            (None, going.map_err(|e| e.message))
        }
        None => (None, Ok(Vec::new())),
    };
    let removes_packages_error = going.as_ref().err().cloned();
    let removes_packages: Vec<String> = going.unwrap_or_default();
    let for_the_trash = record
        .as_ref()
        .map(|record| keeps::for_the_trash(cx, name, record, &others_known));
    let (trash_waits_for, trash_error) = match for_the_trash {
        Some(Ok(ready)) => (ready.waits_for(), None),
        Some(Err(e)) => (Vec::new(), Some(e.message)),
        None => (Vec::new(), None),
    };
    let others = match &record {
        Some(_) => keeps::of_others(cx, name).unwrap_or_default(),
        None => keeps::OthersPaths::default(),
    };
    let running = record
        .as_ref()
        .map_or_default(|record| running_now(cx, name, found.as_ref(), record));
    match (found, record) {
        (Some(f), record) => {
            let Entry { description, app, .. } = f.entry.clone();
            let recipe = f.entry.download();
            let removal = removal_now(record.as_ref(), Some(&f));
            let (root_packages, root_install, root_remove) = match recipe.and_then(|r| r.root.as_ref()) {
                Some(r) => (r.packages.clone(), r.install.clone(), r.remove.clone()),
                None => its_commands.unwrap_or_default(),
            };
            let in_home = record.as_ref().filter(|record| record.void.is_none());
            let root_remove = in_home.map_or(root_remove, |r| r.root_remove.clone());
            let links = recipe.map_or_default(|r| r.links_for(cx.arch));
            let creates = recipe
                .and_then(|r| r.install.as_ref())
                .map_or_default(|s| s.creates.clone());
            let missing_packages = missing_of_void.unwrap_or_else(|| recipe.map_or_default(|r| unmet_packages(r, out)));
            let as_it_is = record.as_ref().filter(|_| is_there);
            let by_recipe = as_it_is.and_then(|r| installed::held_by_its_recipe(&f, r));
            let latest = args.release.then(|| match f.entry.void() {
                Some(app) => void_app::latest(app, &missing_packages).map(|latest| (latest, None)),
                None => latest_release(cx, &f, as_it_is),
            });
            let (latest, by_release, latest_error) = match latest {
                Some(Ok((latest, by))) => (Some(latest), by, None),
                Some(Err(why)) => (None, None, Some(why)),
                None => (None, None, None),
            };
            let of_the_release = latest.as_ref().and_then(|latest| latest.taken_from.clone());
            let held = by_recipe.or(by_release).and_then(|why| {
                let taken_from = of_the_release.or_else(|| takes_from(cx, recipe?))?;
                Some(Held { why, taken_from })
            });
            Ok(VendorAppDetails {
                name: name.to_string(),
                title: app.name,
                description,
                kind: f.entry.source.kind(),
                group: app.group,
                maker: app.maker,
                about: app.about,
                notes: app.notes,
                homepage: app.homepage,
                format: recipe.map(|r| r.format.as_str().to_string()),
                updates_itself: recipe.map(|r| r.updates_itself),
                needs_root: system.is_some()
                    || !(root_packages.is_empty() && root_install.is_empty() && root_remove.is_empty()),
                source: if f.mine { "person" } else { "shipped" }.to_string(),
                replaces_shipped: f.replaces.is_some(),
                recipe_path: Some(f.path.display().to_string()),
                recipe_error: None,
                entry: launcher_entry(name, Some(&f.entry), record.as_ref()),
                missing_packages_bytes: if args.release { room_of(&missing_packages) } else { None },
                missing_packages,
                removes_packages,
                removes_packages_error,
                keeps: kept_by(cx, removal.as_ref(), record.is_some(), &others),
                trash_error,
                trash_waits_for,
                work: match &record {
                    Some(_) => keeps::work_there(cx, removal.as_ref()),
                    None => removal.as_ref().map_or_default(|r| r.work.clone()),
                },
                holds: removal.and_then(|r| r.holds),
                setup,
                next: f.entry.next.as_ref().map(NextStep::from),
                latest,
                latest_error,
                origin: Some(origin_of(&f.entry)),
                taken_from: match as_it_is {
                    Some(record) => record.came_from(),
                    None => recipe.and_then(|recipe| takes_from(cx, recipe)),
                },
                commands: recipe.map_or_default(commands_of),
                commands_added: recipe.map_or_default(commands_added),
                held,
                address: address_of(&f.entry),
                toml: Some(f.toml),
                installed: is_there,
                version,
                version_error,
                running,
                installed_path,
                links,
                creates,
                root_packages,
                root_install,
                root_remove,
                system,
            })
        }
        (None, Some(rec)) => {
            let file = cx.places.file(name);
            let (root_packages, root_install, root_remove) =
                its_commands.unwrap_or_else(|| (Vec::new(), Vec::new(), rec.root_remove.clone()));
            Ok(VendorAppDetails {
                name: name.to_string(),
                title: title_with_no_recipe(cx, name, Some(&rec)),
                description: String::new(),
                kind: rec.kind(),
                group: None,
                maker: None,
                about: None,
                notes: Vec::new(),
                homepage: None,
                format: None,
                updates_itself: None,
                needs_root: system.is_some()
                    || !(root_packages.is_empty() && root_install.is_empty() && root_remove.is_empty()),
                source: source_with_no_recipe(file.as_ref()),
                replaces_shipped: file.as_ref().is_some_and(|f| f.replaces.is_some()),
                recipe_path: file.map(|f| f.path.display().to_string()),
                recipe_error,
                toml: None,
                origin: Some(rec.void.as_ref().map_or_else(|| rec.origin.clone(), |_| VOID.into())),
                taken_from: rec.came_from(),
                commands: Vec::new(),
                commands_added: Vec::new(),
                held: None,
                address: rec.web.clone(),
                entry: launcher_entry(name, None, Some(&rec)),
                missing_packages: missing_of_void.unwrap_or_default(),
                missing_packages_bytes: None,
                removes_packages,
                removes_packages_error,
                keeps: kept_by(cx, rec.removal.as_ref(), true, &others),
                trash_error,
                trash_waits_for,
                work: keeps::work_there(cx, rec.removal.as_ref()),
                holds: rec.removal.as_ref().and_then(|r| r.holds.clone()),
                setup,
                next: rec
                    .void
                    .as_ref()
                    .and_then(|entry| entry.next.as_ref().map(NextStep::from)),
                latest: None,
                latest_error: args.release.then(|| "It has no recipe that can be used.".to_string()),
                installed: is_there,
                version,
                version_error,
                running,
                installed_path,
                links: rec.links,
                creates: rec.creates,
                root_packages,
                root_install,
                root_remove,
                system,
            })
        }
        (None, None) => Err(missing_recipe_error(cx, name)),
    }
}

fn room_of(packages: &[String]) -> Option<u64> {
    if packages.is_empty() {
        return None;
    }
    let pending = pending_install(packages).ok()?;
    Some(pending.iter().map(|package| package.size).fold(0, u64::saturating_add))
}

fn kept_by(
    cx: &Context,
    removal: Option<&Removal>,
    is_installed: bool,
    others: &keeps::OthersPaths,
) -> Vec<VendorAppKeeps> {
    let size_of = |path: &String| {
        let is_measured = is_installed && check_keeps(path).is_ok();
        is_measured.then(|| leftovers::size(&cx.home.root().join(path)))?
    };
    let keeps = removal.map_or(&[][..], |removal| &removal.keeps[..]);
    keeps
        .iter()
        .map(|path| VendorAppKeeps {
            path: path.clone(),
            bytes: size_of(path),
            used_by: others.using(path),
        })
        .collect()
}

fn latest_release(
    cx: &Context,
    found: &Found,
    record: Option<&Record>,
) -> Result<(VendorAppRelease, Option<HeldBy>), String> {
    let recipe = found.download()?;
    recipe.check_supported()?;
    let machine = recipe.machine(cx.arch, cx.musl)?;
    let release = system::release(cx, found, &machine)?;
    let held = record.map(|record| installed::held_by_its_release(found, record, &release));
    let expected = system::expected(recipe, &release, &machine)?;
    let latest = VendorAppRelease {
        bytes: release.size(),
        checksum_source: expected.source,
        release: release.tag.clone(),
        taken_from: Some(release.taken_from()?),
        id: Some(release.id(&found.toml)?),
    };
    Ok((latest, held.transpose()?.flatten()))
}

fn commands_added(recipe: &Recipe) -> Vec<String> {
    recipe.commands_added().into_iter().map(str::to_owned).collect()
}

fn takes_from(cx: &Context, recipe: &Recipe) -> Option<TakenFrom> {
    let of_this = recipe.machine(cx.arch, cx.musl).ok();
    let machine = of_this.as_ref().or_else(|| recipe.assets.keys().next())?;
    TakenFrom::of(recipe, machine, None).ok()
}

fn commands_of(recipe: &Recipe) -> Vec<String> {
    let commands = recipe.commands().into_iter();
    commands
        .map(|(variables, words)| {
            let set = variables
                .iter()
                .map(|(name, value)| format!("{name}={}", leftovers::quoted(value)));
            let said = words.iter().map(|word| leftovers::quoted(word));
            set.chain(said).collect::<Vec<_>>().join(" ")
        })
        .collect()
}

pub(crate) fn is_installed(cx: &Context, name: &str) -> bool {
    cx.home.app(name).join(INSTALL_RECORD).exists() || installed::void_app(cx, name).is_some()
}

pub(crate) fn kind(cx: &Context, name: &str) -> Option<AppKind> {
    let found = cx.places.find(name).ok().flatten()?;
    Some(found.entry.source.kind())
}

pub(crate) fn discard_recipe(
    cx: &Context,
    name: &str,
    out: &Output<'_>,
) -> Result<VendorAppDiscardResult, ActionError> {
    refuse_systems_root()?;
    check_name(name).map_err(ActionError::invalid_input)?;
    let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let Some(file) = cx.places.file(name) else {
        return Err(ActionError::invalid_input(format!("There is no recipe for {name}.")));
    };
    if !file.mine {
        return Err(ActionError::invalid_input(format!(
            "The {name} recipe comes with CrowbarOS, so it stays."
        )));
    }
    if cx.home.app(name).join(INSTALL_RECORD).exists() {
        return Err(ActionError::conflict(format!(
            "{name} is installed. Remove it before its recipe."
        )));
    }
    let files = recipe_files(name);
    let trash = crowbar_fs::trash::trash_root().map_err(ActionError::io)?;
    trash::check(&cx.home, &files, &trash).map_err(ActionError::io)?;
    trash::move_all(&cx.home, &files, &trash).map_err(ActionError::io)?;
    Ok(VendorAppDiscardResult {
        name: name.to_string(),
        path: file.path.display().to_string(),
    })
}

/// Validates and saves a person's recipe to `~/.config/crowbaros/recipes/<name>.toml`.
pub(crate) fn save_recipe(cx: &Context, args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
    refuse_systems_root()?;
    check_name(&args.name).map_err(ActionError::invalid_input)?;
    let (entry, rendered_toml) = match (&args.recipe, &args.toml) {
        (Some(input), None) => {
            let entry = input.clone().named(&args.name).map_err(ActionError::invalid_input)?;
            let toml = entry.to_toml();
            // Verify canonical TOML round-trips cleanly before writing.
            let reparsed = Entry::parse(&args.name, &toml).map_err(ActionError::internal)?;
            (reparsed, toml)
        }
        (None, Some(raw)) => {
            let parsed = Entry::parse(&args.name, raw).map_err(ActionError::invalid_input)?;
            let normalized = if raw.ends_with('\n') {
                raw.clone()
            } else {
                format!("{raw}\n")
            };
            (parsed, normalized)
        }
        (Some(_), Some(_)) => {
            return Err(ActionError::invalid_input(
                "Pass either 'recipe' (structured object) or 'toml' (raw TOML string), not both.",
            ));
        }
        (None, None) => {
            return Err(ActionError::invalid_input(
                "Missing recipe definition: pass either 'recipe' or 'toml'.",
            ));
        }
    };

    if let Some(recipe) = entry.download() {
        recipe.check_supported().map_err(ActionError::invalid_input)?;
    }
    let thread = root_helper::own_thread();
    let (entry, rendered_toml) = saved_by(&args.name, entry, rendered_toml, thread.as_deref());

    let found = Found {
        name: args.name.clone(),
        path: cx.places.person.join(format!("{}.toml", args.name)),
        toml: rendered_toml.clone(),
        entry,
        mine: true,
        replaces: None,
    };
    found.allowed().map_err(ActionError::invalid_input)?;
    if found.entry.download().is_some() {
        check_home(cx, &found).map_err(ActionError::invalid_input)?;
    }
    refuse_a_name_in_use(cx, &found).map_err(|e| ActionError::invalid_input(e.message))?;

    let checked_release = if args.check_release.unwrap_or(false) {
        let recipe = found.download().map_err(ActionError::invalid_input)?;
        let machine = recipe.machine(cx.arch, cx.musl).map_err(ActionError::invalid_input)?;
        let release = origin::release(&found, &machine).map_err(ActionError::unavailable)?;
        let asset = release.file().map_err(ActionError::unavailable)?;
        let expected = checksum::expected(recipe, &release, asset, &machine).map_err(ActionError::unavailable)?;
        let matched_asset = asset.name.clone();
        Some(CheckedRelease {
            origin: release.origin,
            release: release.tag,
            asset: matched_asset,
            sha256: (expected.algorithm == Algorithm::Sha256).then(|| expected.hex.clone()),
            sha512: (expected.algorithm == Algorithm::Sha512).then_some(expected.hex),
            checksum_source: expected.source,
        })
    } else {
        None
    };

    let replaces_shipped = cx.places.shipped.join(format!("{}.toml", args.name)).is_file();
    let path = cx
        .home
        .write_recipe(&args.name, &rendered_toml)
        .map_err(ActionError::io)?;

    Ok(VendorAppSaveResult {
        name: args.name.clone(),
        path: path.display().to_string(),
        replaces_shipped,
        needs_root: found.entry.download().is_some_and(Recipe::needs_root),
        toml: rendered_toml,
        checked_release,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::record;
    use crate::store::{AddedPackages, Home};
    use crowbar_actions::vendor_apps::VendorAppProcess;
    use crowbar_actions::vendor_apps::recipe::Places;
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    const RECIPE: &str = r#"
description = "A player"
format = "appimage"
updates_itself = false

[app]
name = "Player"

[origin]
github = "example/player"

[assets]
x86_64 = "player.AppImage"

[checksum]
source = "github-digest"

[links]
player = "player.AppImage"

[root]
packages = ["libplayer"]
"#;

    fn context(home: &Path) -> Context {
        let home = Home::at(home);
        let places = Places {
            person: home.recipes(),
            shipped: home.root().join("shipped"),
        };
        Context {
            places,
            home,
            arch: "x86_64",
            musl: false,
        }
    }

    fn installed(cx: &Context, name: &str) {
        fs::create_dir_all(cx.home.app(name)).unwrap();
        cx.home.write_record(name, &record(name)).unwrap();
    }

    #[test]
    fn an_installed_app_is_listed_with_its_size_whether_its_recipe_is_there_refused_or_gone() {
        let dir = tempfile::tempdir().unwrap();
        let cx = context(dir.path());
        fs::create_dir_all(cx.home.recipes()).unwrap();
        fs::write(cx.home.recipes().join("player.toml"), RECIPE).unwrap();
        fs::write(cx.home.recipes().join("broken.toml"), "format = 1").unwrap();
        for name in ["player", "broken", "gone"] {
            installed(&cx, name);
        }
        let (known, warnings) = catalog::read(&cx.places, &cx.home.machine());
        assert!(warnings[0].contains("broken.toml"), "{warnings:?}");
        let Catalog {
            apps: known,
            with_no_recipe: rest,
            ..
        } = told_by_recipe(&cx, known);
        assert_eq!(known.len(), 1);
        let rest: Vec<_> = rest
            .iter()
            .map(|app| (app.name.as_str(), app.source.as_str(), app.installed))
            .collect();
        assert_eq!(rest, [("broken", "refused", true), ("gone", "missing", true)]);

        let before = size(&cx, "player").unwrap();
        fs::write(cx.home.app("player").join("program"), [0; 1000]).unwrap();
        assert_eq!(size(&cx, "player"), Some(before + 1000));
        assert_eq!(size(&cx, "absent"), None);
        let mut website = record("site");
        website.web = Some("https://notes.example.org/".into());
        fs::create_dir_all(cx.home.app("site")).unwrap();
        cx.home.write_record("site", &website).unwrap();
        assert_eq!(size(&cx, "site"), None);
    }

    #[test]
    fn only_another_apps_title_disambiguates_one_without_a_recipe() {
        let dir = tempfile::tempdir().unwrap();
        let cx = context(dir.path());
        fs::create_dir_all(cx.home.recipes()).unwrap();
        installed(&cx, "music-player");
        installed(&cx, "music_player");
        let title = || title_with_no_recipe(&cx, "music-player", None);
        assert_eq!(title(), "Music Player (music-player)");
        let recipe = cx.home.recipes().join("music_player.toml");
        fs::write(&recipe, RECIPE).unwrap();
        assert_eq!(title(), "Music Player");
        fs::write(recipe, RECIPE.replace("Player", "Music player")).unwrap();
        assert_eq!(title(), "Music Player (music-player)");
    }

    #[test]
    fn an_app_counts_the_files_root_put_in_place_and_is_named_once_they_are_missing() {
        let dir = tempfile::tempdir().unwrap();
        let cx = context(dir.path());
        installed(&cx, "player");
        installed(&cx, "gone");
        let system = dir.path().join("system");
        let record = Record {
            system: Some(system.display().to_string()),
            ..record("1")
        };
        cx.home.write_record("gone", &record).unwrap();
        assert_eq!(with_files_missing(&cx), ["gone"]);
        let summary = |cx: &Context| told_by_recipe(cx, Vec::new()).with_no_recipe.remove(0);
        assert!(summary(&cx).files_are_missing());

        fs::create_dir(&system).unwrap();
        let before = size(&cx, "gone").unwrap();
        fs::write(system.join("program"), [0; 1000]).unwrap();
        assert_eq!(size(&cx, "gone"), Some(before + 1000));
        assert_eq!(with_files_missing(&cx), [""; 0]);
        assert!(summary(&cx).installed);
    }

    #[test]
    fn an_app_of_the_catalog_whose_files_are_missing_is_told_as_installed_only_once_they_are_back() {
        let dir = tempfile::tempdir().unwrap();
        let cx = context(dir.path());
        fs::create_dir_all(cx.home.recipes()).unwrap();
        fs::write(cx.home.recipes().join("player.toml"), RECIPE).unwrap();
        let system = dir.path().join("system");
        fs::create_dir_all(cx.home.app("player")).unwrap();
        let record = Record {
            system: Some(system.display().to_string()),
            ..record("1")
        };
        cx.home.write_record("player", &record).unwrap();
        for is_back in [false, true] {
            if is_back {
                fs::create_dir(&system).unwrap();
            }
            let (known, _) = catalog::read(&cx.places, &cx.home.machine());
            let told = told_by_recipe(&cx, known);
            assert_eq!((told.apps[0].present, told.with_no_recipe.len()), (is_back, 0));
            assert_eq!(told.files_missing.is_empty(), is_back);
            let listed = &list_apps(&cx, &Output::Discard).unwrap().apps[0];
            assert_eq!((listed.installed, listed.files_are_missing()), (is_back, !is_back));
            let args = VendorAppsShowArgs {
                name: "player".into(),
                release: false,
            };
            let shown = show_app(&cx, dir.path(), &args, &Output::Discard).unwrap();
            assert_eq!((shown.installed, shown.files_are_missing()), (is_back, !is_back));
            assert!(keeps::in_use(&cx, "player").is_ok(), "it can be removed either way");
        }
    }

    #[test]
    fn a_recipe_of_the_person_s_own_is_told_as_a_new_one_while_the_files_of_the_app_are_missing() {
        let dir = tempfile::tempdir().unwrap();
        let cx = context(dir.path());
        fs::create_dir_all(cx.home.recipes()).unwrap();
        fs::write(cx.home.recipes().join("player.toml"), RECIPE).unwrap();
        fs::create_dir_all(cx.home.app("player")).unwrap();
        let system = dir.path().join("system");
        let record = Record {
            origin: "https://old.example.org".into(),
            system: Some(system.display().to_string()),
            ..record("1")
        };
        cx.home.write_record("player", &record).unwrap();
        for is_there in [false, true] {
            if is_there {
                fs::create_dir(&system).unwrap();
            }
            let args = VendorAppsShowArgs {
                name: "player".into(),
                release: false,
            };
            let shown = show_app(&cx, dir.path(), &args, &Output::Discard).unwrap();
            let (known, _) = catalog::read(&cx.places, &cx.home.machine());
            let told = told_by_recipe(&cx, known);
            for from in [shown.taken_from.as_ref(), told.taken_from.get("player")] {
                assert_eq!(from.unwrap().address == record.origin, is_there);
            }
            assert_eq!(shown.held.is_some(), is_there);
        }
    }

    #[test]
    fn an_installed_app_is_told_by_its_recipe_only_where_that_is_for_the_kind_that_is_installed() {
        const SITE: &str = "description = \"A site\"\n[web]\naddress = \"https://new.example.org/\"\n";
        const OPENS: &str = "https://old.example.org/";
        for (recipe, web, address) in [
            (RECIPE, None, Some(None)),
            (SITE, Some(OPENS), Some(Some(OPENS))),
            (SITE, None, None),
            (RECIPE, Some(OPENS), None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let cx = context(dir.path());
            fs::create_dir_all(cx.home.recipes()).unwrap();
            fs::create_dir_all(cx.home.app("app")).unwrap();
            fs::write(cx.home.recipes().join("app.toml"), recipe).unwrap();
            let web = web.map(str::to_owned);
            let record = Record { web, ..record("1") };
            let kind = record.kind();
            cx.home.write_record("app", &record).unwrap();
            let read = || catalog::read(&cx.places, &cx.home.machine()).0;
            let Catalog {
                apps: known,
                with_no_recipe: rest,
                ..
            } = told_by_recipe(&cx, read());
            let by_recipe = known.first().map(|app| address_of(&app.found.entry));
            assert_eq!(
                by_recipe,
                address.map(|address: Option<&str>| address.map(str::to_owned))
            );
            assert_eq!(rest.len(), usize::from(address.is_none()));
            let installed = BTreeMap::from([("app".into(), record)]);
            let listed = listed(&cx, read(), &installed, &Ok(HashMap::new()), &SetUpApps::new());
            assert_eq!(listed[0].kind, kind);
            assert_eq!(listed[0].source == "refused", address.is_none());
            for summary in rest {
                assert_eq!((summary.kind, summary.source.as_str()), (kind, "refused"));
            }
        }
    }

    const VOID_PLAYER: &str = "description = \"A player\"\n[app]\nname = \"Player\"\ngroup = \"create\"\n[void]\npackages = [\"player\", \"codecs\"]\n";

    fn on_void(dir: &Path, packages: &[&str]) -> Context {
        let mut cx = context(dir);
        let system = dir.join("system");
        cx.home = cx.home.on_system(&system);
        fs::create_dir_all(&cx.places.shipped).unwrap();
        fs::create_dir_all(cx.home.recipes()).unwrap();
        fs::create_dir_all(system.join("usr/bin")).unwrap();
        fs::write(cx.places.shipped.join("player.toml"), VOID_PLAYER).unwrap();
        for package in packages {
            let list = cx.home.machine().package_list(package);
            let file = |path: &str| format!("<dict><key>file</key><string>{path}</string></dict>");
            let files = file("/usr/bin") + &file(&format!("/usr/bin/{package}")) + &file("/usr/share/doc/readme");
            fs::create_dir_all(list.parent().unwrap()).unwrap();
            fs::write(
                list,
                format!("<plist><dict><key>files</key><array>{files}</array></dict></plist>"),
            )
            .unwrap();
        }
        cx
    }

    #[test]
    fn a_void_app_and_an_app_whose_recipe_is_for_one_now_are_each_told_as_what_is_installed() {
        const SITE: &str = "description = \"A site\"\n[web]\naddress = \"https://player.example.org/\"\n";
        for (packages, has_record, own, kind, by_recipe) in [
            (&["player"][..], false, None, Some(AppKind::Void), true),
            (&["player"], false, Some(RECIPE), Some(AppKind::Void), false),
            (&["player"], false, Some(SITE), Some(AppKind::Void), false),
            (&["player"], false, Some("broken = "), Some(AppKind::Void), false),
            (&["player"], true, None, Some(AppKind::Download), false),
            (&["player"], true, Some(RECIPE), Some(AppKind::Download), true),
            (&[], true, None, Some(AppKind::Download), false),
            (&["codecs"], false, None, None, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let cx = on_void(dir.path(), packages);
            if let Some(own) = own {
                fs::write(cx.home.recipes().join("player.toml"), own).unwrap();
            }
            if has_record {
                installed(&cx, "player");
            }
            let (known, _) = catalog::read(&cx.places, &cx.home.machine());
            let Catalog {
                apps: known,
                with_no_recipe: rest,
                ..
            } = told_by_recipe(&cx, known);
            let present = known.first().map(|app| app.present);
            assert_eq!(present, by_recipe.then_some(kind.is_some()), "{own:?}");
            assert_eq!(rest.first().map(|app| app.kind), kind.filter(|_| !by_recipe));
            let listed = list_apps(&cx, &Output::Discard).unwrap().apps;
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].installed.then_some(listed[0].kind), kind, "{own:?}");
            assert_eq!(listed[0].source == "refused", !by_recipe);
            if kind == Some(AppKind::Void) {
                assert_eq!((listed[0].title.as_str(), listed[0].needs_root), ("Player", true));
                assert_eq!(listed[0].packages, ["player", "codecs"]);
            }
        }
    }

    #[test]
    fn what_runs_of_a_void_app_is_the_same_by_itself_as_in_all_there_is_to_show_whatever_its_recipe_is_for_now() {
        let dir = tempfile::tempdir().unwrap();
        let cx = on_void(dir.path(), &["player", "codecs"]);
        let runs = |program: &str| {
            let program = cx.home.machine().program(program);
            let copied = Command::new("cp").arg("/usr/bin/sleep").arg(&program).status();
            assert!(copied.unwrap().success());
            Command::new(&program).arg("300").spawn().unwrap()
        };
        let mut of_another = runs("other");
        let told = || {
            let args = VendorAppsShowArgs {
                name: "player".into(),
                release: false,
            };
            let shown = show_app(&cx, dir.path(), &args, &Output::Discard).unwrap();
            let in_use = keeps::in_use(&cx, "player").unwrap();
            assert_eq!(shown.running, in_use.running);
            assert_eq!(shown.trash_waits_for, in_use.trash_waits_for);
            assert_eq!((shown.trash_error, shown.kind), (None, AppKind::Void));
            let pids = |processes: Vec<VendorAppProcess>| processes.iter().map(|it| it.pid).collect::<Vec<_>>();
            (pids(in_use.running), pids(in_use.trash_waits_for))
        };
        assert_eq!(told(), (vec![], vec![]));
        let mut its = runs("codecs");
        for own in ["", RECIPE, "broken = "] {
            if !own.is_empty() {
                fs::write(cx.home.recipes().join("player.toml"), own).unwrap();
            }
            assert_eq!(told(), (vec![its.id()], vec![its.id()]), "{own}");
        }
        fs::write(cx.home.machine().package_list("codecs"), "no list").unwrap();
        let unknown = keeps::in_use(&cx, "player").err().unwrap().message;
        for running in [&mut its, &mut of_another] {
            running.kill().unwrap();
            running.wait().unwrap();
        }
        assert!(unknown.contains("nothing goes to the Trash"), "{unknown}");
        fs::remove_file(cx.home.machine().package_list("player")).unwrap();
        assert!(keeps::in_use(&cx, "player").is_err());
    }

    #[test]
    fn what_runs_from_the_folder_root_put_an_app_s_files_in_is_the_app_s() {
        let dir = tempfile::tempdir().unwrap();
        let cx = context(dir.path());
        fs::create_dir_all(cx.home.app("player")).unwrap();
        let system = dir.path().join("system");
        fs::create_dir(&system).unwrap();
        let record = Record {
            system: Some(system.display().to_string()),
            ..record("1")
        };
        cx.home.write_record("player", &record).unwrap();
        let program = system.join("helper");
        let copied = Command::new("cp").arg("/usr/bin/sleep").arg(&program).status();
        assert!(copied.unwrap().success());
        let mut runs = Command::new(&program).arg("300").spawn().unwrap();
        let in_use = keeps::in_use(&cx, "player").unwrap();
        runs.kill().unwrap();
        runs.wait().unwrap();
        for found in [in_use.running, in_use.trash_waits_for] {
            assert_eq!(found.iter().map(|it| it.pid).collect::<Vec<_>>(), [runs.id()]);
        }
        assert!(keeps::in_use(&cx, "player").unwrap().running.is_empty());
    }

    #[test]
    fn a_void_app_needs_its_other_packages_and_its_own_is_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let cx = on_void(dir.path(), &["player", "codecs"]);
        let needed = BTreeMap::from([("codecs".to_string(), vec!["Player".to_string()])]);
        assert_eq!(packages::in_use(&cx), needed);
        fs::remove_file(cx.home.machine().package_list("player")).unwrap();
        assert_eq!(packages::in_use(&cx), BTreeMap::new());
    }

    #[test]
    fn a_package_is_in_use_by_each_app_that_names_it_or_had_it_installed_even_with_an_unreadable_record() {
        let dir = tempfile::tempdir().unwrap();
        let cx = context(dir.path());
        fs::create_dir_all(cx.home.recipes()).unwrap();
        fs::write(cx.home.recipes().join("player.toml"), RECIPE).unwrap();
        installed(&cx, "player");
        installed(&cx, "gone");
        let note = |_: &_, added: &mut AddedPackages| {
            added.insert("gone".into(), ["libgone".into(), "libplayer".into()].into());
            Ok(())
        };
        cx.home.change_added_packages(note).unwrap();
        fs::write(cx.home.app("gone").join(INSTALL_RECORD), "not a record").unwrap();
        fs::write(cx.home.app("player").join(INSTALL_RECORD), "not a record").unwrap();
        let used = |name: &str| packages::in_use(&cx).remove(name).unwrap_or_default();
        assert_eq!(used("libgone"), ["Gone"]);
        assert_eq!(used("libplayer"), ["Gone", "Player (player)"]);
        assert_eq!(used("other"), Vec::<String>::new());
    }

    #[test]
    fn whether_an_app_is_installed_and_its_version_come_from_the_one_record_that_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let cx = context(dir.path());
        fs::create_dir_all(&cx.places.shipped).unwrap();
        let recipe = include_str!("../../../crowbar-actions/recipes/codex.toml");
        fs::write(cx.places.shipped.join("codex.toml"), recipe).unwrap();
        let record = BTreeMap::from([("codex".to_string(), record("1"))]);
        for (present, installed) in [(true, BTreeMap::new()), (false, record)] {
            let (mut known, _) = catalog::read(&cx.places, &cx.home.machine());
            known[0].present = present;
            let apps = listed(&cx, known, &installed, &Ok(HashMap::new()), &SetUpApps::new());
            assert_eq!(apps[0].installed, !installed.is_empty());
            assert_eq!(apps[0].version_error.is_some(), apps[0].installed);
        }
    }
}
