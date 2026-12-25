use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::keeps::{self, running_now};
use super::{
    Context, check_home, missing_recipe_error, packages, record_version, refuse_systems_root, removal_now,
    unmet_packages,
    void_app::{self, Left, VOID},
};
use crate::digest::Algorithm;
use crate::output::Output;
use crate::store::{Record, SetUpApps, recipe_files};
use crate::{checksum, fetch, journal, leftovers, origin, trash};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::NextStep;
use crowbar_actions::software::{installed_versions, pending_install};
use crowbar_actions::vendor_apps::catalog::{self, CatalogApp, INSTALL_RECORD, is_present};
use crowbar_actions::vendor_apps::recipe::{
    App, AppKind, Entry, Found, Recipe, RecipeFile, Removal, Source, VoidApp, check_creates, check_keeps, check_name,
};
use crowbar_actions::vendor_apps::{
    CheckedRelease, VendorAppDetails, VendorAppDiscardResult, VendorAppKeeps, VendorAppList, VendorAppRelease,
    VendorAppSaveArgs, VendorAppSaveResult, VendorAppSummary, VendorAppsShowArgs,
};

/// Lists every known vendor-app recipe (shipped and person's own, plus any
/// installed app whose recipe is missing) with installed status and version.
pub(crate) fn list_apps(cx: &Context, out: &Output<'_>) -> Result<VendorAppList, ActionError> {
    refuse_systems_root()?;
    let _lock = journal::lock_if_free(&cx.home, out).map_err(ActionError::io)?;
    let installed = cx.home.installed().map_err(ActionError::io)?;
    let (known, mut warnings) = catalog::read(&cx.places, &cx.home.machine());
    let has_void_app = known.iter().any(|app| app.present && app.found.entry.void().is_some());
    let versions = if has_void_app {
        installed_versions()
    } else {
        Ok(HashMap::new())
    };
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
    let mut by_name: BTreeMap<String, CatalogApp> =
        known.into_iter().map(|app| (app.found.name.clone(), app)).collect();
    let all_names: BTreeSet<String> = by_name.keys().chain(installed.keys()).cloned().collect();

    let mut apps = Vec::with_capacity(all_names.len());
    for name in all_names {
        let record = installed.get(&name);
        let found = by_name
            .remove(&name)
            .and_then(|CatalogApp { found, present }| Some((as_installed(found, record).ok()?, present)));
        let (version, version_error) = record_version(cx, &name, record);
        let summary = match (found, record) {
            (Some((found, present)), record) => {
                let Entry { description, app, .. } = &found.entry;
                let recipe = found.entry.download();
                let void = found.entry.void();
                let installed_void = void.filter(|_| present && record.is_none());
                let (version, version_error) =
                    installed_void.map_or((version, version_error), |void| package_version(void, versions));
                let machine = cx.home.machine();
                let setup_unfinished = installed_void.is_some_and(|void| {
                    Left::of(cx, void, set_up.get(&name), |package| machine.has_package(package)).is_any()
                });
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
                    installed: record.is_some() || installed_void.is_some(),
                    setup_unfinished,
                    version,
                    version_error,
                }
            }
            (None, Some(record)) => VendorAppSummary {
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

pub(super) fn as_installed(mut found: Found, record: Option<&Record>) -> Result<Found, String> {
    let Some(record) = record else {
        return Ok(found);
    };
    match (&mut found.entry.source, &record.web) {
        (Source::Download(_), None) => Ok(found),
        (Source::Web(web), Some(address)) => {
            web.address.clone_from(address);
            Ok(found)
        }
        (Source::Web(_), None) => Err(of_another_kind("a download", "a website")),
        (Source::Void(_), None) => Err(of_another_kind("a download", "Void's packages")),
        (Source::Download(_), Some(_)) => Err(of_another_kind("a website", "a download")),
        (Source::Void(_), Some(_)) => Err(of_another_kind("a website", "Void's packages")),
    }
}

fn of_another_kind(installed: &str, now: &str) -> String {
    format!("It is installed as {installed}, but its recipe is for {now} now. Remove it before you install that.")
}

fn with_no_recipe(cx: &Context, name: &str, record: &Record) -> VendorAppSummary {
    let file = cx.places.file(name);
    VendorAppSummary {
        name: name.to_string(),
        title: App::named_for(name).name,
        description: String::new(),
        kind: record.kind(),
        group: None,
        maker: None,
        format: None,
        updates_itself: None,
        needs_root: !record.root_remove.is_empty(),
        source: source_with_no_recipe(file.as_ref()),
        replaces_shipped: file.as_ref().is_some_and(|f| f.replaces.is_some()),
        recipe_path: file.map(|f| f.path.display().to_string()),
        origin: Some(record.origin.clone()),
        packages: Vec::new(),
        address: record.web.clone(),
        entry: launcher_entry(name, None, Some(record)),
        installed: true,
        setup_unfinished: false,
        version: None,
        version_error: None,
    }
}

pub(crate) fn told_by_recipe(cx: &Context, known: Vec<CatalogApp>) -> (Vec<CatalogApp>, Vec<VendorAppSummary>) {
    let record = |name: &str| cx.home.record(name).ok().flatten();
    let by_recipe = |CatalogApp { found, present }: CatalogApp| {
        let record = if present { record(&found.name) } else { None };
        let found = as_installed(found, record.as_ref()).ok()?;
        Some(CatalogApp { found, present })
    };
    let known: Vec<CatalogApp> = known.into_iter().filter_map(by_recipe).collect();
    let is_known = |name: &String| known.iter().any(|app| app.found.name == *name);
    let names = cx.home.installed_names().into_iter().filter(|name| !is_known(name));
    let by_record = |name: String| Some(with_no_recipe(cx, &name, &record(&name)?));
    let rest = names.filter_map(by_record).collect();
    (known, rest)
}

pub(crate) fn size(cx: &Context, name: &str) -> Option<u64> {
    let record = cx.home.record(name).ok()??;
    if record.web.is_some() {
        return None;
    }
    let made = record.creates.iter().filter(|path| check_creates(path).is_ok());
    let made = made.filter_map(|path| leftovers::size(&cx.home.root().join(path)));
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
    if let Some(void) = entry.and_then(Entry::void) {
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
    args: &VendorAppsShowArgs,
    out: &Output<'_>,
) -> Result<VendorAppDetails, ActionError> {
    refuse_systems_root()?;
    let name = args.name.as_str();
    check_name(name).map_err(ActionError::invalid_input)?;
    let lock = journal::lock_if_free(&cx.home, out).map_err(ActionError::io)?;
    let record = cx.home.record(name).map_err(ActionError::io)?;
    let found = cx.places.find(name);
    let found = found.and_then(|found| found.map(|found| as_installed(found, record.as_ref())).transpose());
    let (found, recipe_error) = match found {
        Err(why) if record.is_some() => (None, Some(why)),
        found => (found.map_err(ActionError::invalid_input)?, None),
    };
    if found.is_none() && record.is_none() {
        return Err(missing_recipe_error(cx, name));
    }
    let void = (found.as_ref()).and_then(|found| Some((found, found.entry.void().filter(|_| record.is_none())?)));
    let has_package = void.is_some_and(|(found, _)| is_present(name, &found.entry, &cx.home.machine()));
    let is_installed = record.is_some() || has_package;
    let (version, version_error) = match void {
        Some((_, app)) if has_package => package_version(app, &installed_versions()),
        _ => record_version(cx, name, record.as_ref()),
    };
    let installed_path = record.as_ref().map(|_| cx.home.app(name).display().to_string());
    let others_known = match &lock {
        Some(_) => journal::refuse_while_any_kept(&cx.home),
        None => Ok(()),
    };
    drop(lock);
    let (setup, going) = match void {
        Some((found, app)) => {
            let shown = void_app::shown(cx, found, app, &others_known);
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
    let ((trash_waits_for, trash_error), others) = if is_installed {
        let none = Record::default();
        let to_trash = keeps::for_the_trash(cx, name, record.as_ref().unwrap_or(&none), &others_known);
        let others = keeps::of_others(cx, name).unwrap_or_default();
        let to_trash = to_trash.map_or_else(
            |error| (Vec::new(), Some(error.message)),
            |ready| (ready.waits_for(), None),
        );
        (to_trash, others)
    } else {
        Default::default()
    };
    let running = record
        .as_ref()
        .map_or_default(|record| running_now(cx, name, found.as_ref().map(|f| &f.entry), record));
    match (found, record) {
        (Some(f), record) => {
            let Entry { description, app, .. } = f.entry.clone();
            let recipe = f.entry.download();
            let recorded = record.as_ref().and_then(|r| r.removal.as_ref());
            let removal = removal_now(recorded, Some(&f.entry));
            let (root_packages, root_install, root_remove) =
                match (recipe.and_then(|r| r.root.as_ref()), f.entry.void()) {
                    (Some(r), _) => (r.packages.clone(), r.install.clone(), r.remove.clone()),
                    (None, Some(app)) => void_app::commands_shown(cx, app),
                    (None, None) => Default::default(),
                };
            let root_remove = record.as_ref().map_or(root_remove, |r| r.root_remove.clone());
            let links = recipe.map_or_default(|r| r.links_for(cx.arch));
            let creates = recipe
                .and_then(|r| r.install.as_ref())
                .map_or_default(|s| s.creates.clone());
            let missing_packages = match f.entry.void() {
                Some(app) => void_app::left_of(cx, &f, app).missing,
                None => recipe.map_or_default(|r| unmet_packages(r, out)),
            };
            let latest = args.release.then(|| match f.entry.void() {
                Some(app) => void_app::latest(app, &missing_packages),
                None => f.download().and_then(|recipe| latest_release(cx, recipe)),
            });
            let (latest, latest_error) = match latest {
                Some(Ok(latest)) => (Some(latest), None),
                Some(Err(why)) => (None, Some(why)),
                None => (None, None),
            };
            let missing_packages = recipe.map_or_default(|r| unmet_packages(r, out));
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
                needs_root: !(root_packages.is_empty() && root_install.is_empty() && root_remove.is_empty()),
                source: if f.mine { "person" } else { "shipped" }.to_string(),
                replaces_shipped: f.replaces.is_some(),
                recipe_path: Some(f.path.display().to_string()),
                recipe_error: None,
                entry: launcher_entry(name, Some(&f.entry), record.as_ref()),
                missing_packages_bytes: if args.release { room_of(&missing_packages) } else { None },
                missing_packages,
                removes_packages,
                removes_packages_error,
                keeps: kept_by(cx, removal.as_ref(), is_installed, &others),
                trash_error,
                trash_waits_for,
                work: removal.as_ref().map_or_default(|r| r.work.clone()),
                holds: removal.and_then(|r| r.holds),
                setup,
                next: f.entry.next.as_ref().map(NextStep::from),
                latest,
                latest_error,
                origin: Some(origin_of(&f.entry)),
                address: address_of(&f.entry),
                toml: Some(f.toml),
                installed: is_installed,
                version,
                version_error,
                running,
                installed_path,
                links,
                creates,
                root_packages,
                root_install,
                root_remove,
            })
        }
        (None, Some(rec)) => {
            let file = cx.places.file(name);
            Ok(VendorAppDetails {
                name: name.to_string(),
                title: App::named_for(name).name,
                description: String::new(),
                kind: rec.kind(),
                group: None,
                maker: None,
                about: None,
                notes: Vec::new(),
                homepage: None,
                format: None,
                updates_itself: None,
                needs_root: !rec.root_remove.is_empty(),
                source: source_with_no_recipe(file.as_ref()),
                replaces_shipped: file.as_ref().is_some_and(|f| f.replaces.is_some()),
                recipe_path: file.map(|f| f.path.display().to_string()),
                recipe_error,
                toml: None,
                origin: Some(rec.origin.clone()),
                address: rec.web.clone(),
                entry: launcher_entry(name, None, Some(&rec)),
                missing_packages: Vec::new(),
                missing_packages_bytes: None,
                removes_packages,
                removes_packages_error,
                keeps: kept_by(cx, rec.removal.as_ref(), true, &others),
                trash_error,
                trash_waits_for,
                work: rec.removal.as_ref().map_or_default(|r| r.work.clone()),
                holds: rec.removal.as_ref().and_then(|r| r.holds.clone()),
                setup: None,
                next: None,
                latest: None,
                latest_error: args.release.then(|| "It has no recipe that can be used.".to_string()),
                installed: true,
                version,
                version_error,
                running,
                installed_path,
                links: rec.links,
                creates: rec.creates,
                root_packages: Vec::new(),
                root_install: Vec::new(),
                root_remove: rec.root_remove,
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

fn latest_release(cx: &Context, recipe: &Recipe) -> Result<VendorAppRelease, String> {
    recipe.check_supported()?;
    let machine = recipe.machine(cx.arch, cx.musl)?;
    let release = origin::release(recipe, &machine)?;
    let asset = release.asset(&recipe.asset_of(&machine, &release.tag)?)?;
    let expected = checksum::expected(&recipe.checksum, &release, asset, &machine)?;
    Ok(VendorAppRelease {
        bytes: asset.size.or_else(|| fetch::length(&asset.url, &release.redirects)),
        checksum_source: expected.source,
        release: release.tag.clone(),
    })
}

pub(crate) fn is_installed(cx: &Context, name: &str) -> bool {
    cx.home.app(name).join(INSTALL_RECORD).exists() || void_app::installed(cx, name).is_some()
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
    if is_installed(cx, name) {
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

    let checked_release = if args.check_release.unwrap_or(false) {
        let recipe = found.download().map_err(ActionError::invalid_input)?;
        let machine = recipe.machine(cx.arch, cx.musl).map_err(ActionError::invalid_input)?;
        let release = origin::release(recipe, &machine).map_err(ActionError::unavailable)?;
        let asset_name = recipe
            .asset_of(&machine, &release.tag)
            .map_err(ActionError::invalid_input)?;
        let asset = release.asset(&asset_name).map_err(ActionError::unavailable)?;
        let expected =
            checksum::expected(&recipe.checksum, &release, asset, &machine).map_err(ActionError::unavailable)?;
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
    use crowbar_actions::vendor_apps::recipe::Places;
    use std::fs;
    use std::path::Path;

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
        let (known, rest) = told_by_recipe(&cx, known);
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
            let (known, rest) = told_by_recipe(&cx, read());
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
        assert_eq!(used("libgone"), ["Gone (gone)"]);
        assert_eq!(used("libplayer"), ["Gone (gone)", "Player (player)"]);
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
