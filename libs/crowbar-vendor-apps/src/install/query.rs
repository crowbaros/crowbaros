use std::collections::{BTreeMap, BTreeSet};

use super::{
    Context, check_home, keeps, missing_recipe_error, packages, record_version, refuse_systems_root, removal_now,
    unmet_packages,
};
use crate::digest::Algorithm;
use crate::output::Output;
use crate::store::Record;
use crate::{checksum, fetch, journal, leftovers, origin};
use crowbar_actions::error::ActionError;
use crowbar_actions::vendor_apps::catalog::{self, CatalogApp, INSTALL_RECORD};
use crowbar_actions::vendor_apps::recipe::{
    App, Entry, Found, Recipe, RecipeFile, Removal, Source, check_keeps, check_name,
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
    let (known, warnings) = catalog::read(&cx.places, &cx.home.machine());
    Ok(VendorAppList {
        apps: listed(cx, known, &installed),
        warnings,
    })
}

fn listed(cx: &Context, known: Vec<CatalogApp>, installed: &BTreeMap<String, Record>) -> Vec<VendorAppSummary> {
    let by_name: BTreeMap<String, CatalogApp> = known.into_iter().map(|app| (app.found.name.clone(), app)).collect();
    let all_names: BTreeSet<String> = by_name.keys().chain(installed.keys()).cloned().collect();

    let mut apps = Vec::with_capacity(all_names.len());
    for name in all_names {
        let found = by_name.get(&name);
        let record = installed.get(&name);
        let (version, version_error) = record_version(cx, &name, record);
        let summary = match (found, record) {
            (Some(CatalogApp { found, .. }), record) => {
                let Entry { description, app, .. } = &found.entry;
                let recipe = found.entry.download();
                VendorAppSummary {
                    name: name.clone(),
                    title: app.name.clone(),
                    description: description.clone(),
                    kind: found.entry.source.kind(),
                    group: app.group,
                    maker: app.maker.clone(),
                    format: recipe.map(|r| r.format.as_str().to_string()),
                    updates_itself: recipe.map(|r| r.updates_itself),
                    needs_root: recipe.is_some_and(Recipe::needs_root)
                        || record.is_some_and(|r| !r.root_remove.is_empty()),
                    source: if found.mine { "person" } else { "shipped" }.to_string(),
                    replaces_shipped: found.replaces.is_some(),
                    recipe_path: Some(found.path.display().to_string()),
                    origin: Some(origin_of(&found.entry)),
                    address: address_of(&found.entry),
                    entry: launcher_entry(&name, Some(&found.entry), record),
                    installed: record.is_some(),
                    version,
                    version_error,
                }
            }
            (None, Some(rec)) => {
                let file = cx.places.file(&name);
                VendorAppSummary {
                    name: name.clone(),
                    title: App::named_for(&name).name,
                    description: String::new(),
                    kind: rec.kind(),
                    group: None,
                    maker: None,
                    format: None,
                    updates_itself: None,
                    needs_root: !rec.root_remove.is_empty(),
                    source: source_with_no_recipe(file.as_ref()),
                    replaces_shipped: file.as_ref().is_some_and(|f| f.replaces.is_some()),
                    recipe_path: file.map(|f| f.path.display().to_string()),
                    origin: Some(rec.origin.clone()),
                    address: rec.web.clone(),
                    entry: launcher_entry(&name, None, record),
                    installed: true,
                    version,
                    version_error,
                }
            }
            (None, None) => continue,
        };
        apps.push(summary);
    }
    apps
}

fn source_with_no_recipe(file: Option<&RecipeFile>) -> String {
    if file.is_some() { "refused" } else { "missing" }.to_string()
}

fn origin_of(entry: &Entry) -> String {
    match &entry.source {
        Source::Download(recipe) => recipe.origin_summary(),
        Source::Web(web) => web.host(),
    }
}

fn address_of(entry: &Entry) -> Option<String> {
    entry.web().map(|web| web.address.clone())
}

fn launcher_entry(name: &str, entry: Option<&Entry>, record: Option<&Record>) -> Option<String> {
    let has = match (record, entry.map(|entry| &entry.source)) {
        (Some(record), _) => !record.desktop.is_empty(),
        (None, Some(Source::Download(recipe))) => recipe.has_launcher_entry(),
        (None, Some(Source::Web(_))) => true,
        (None, None) => false,
    };
    has.then(|| format!("{name}.desktop"))
}

/// Shows one vendor app's recipe, installed status, version, and root acts.
/// An installed app whose recipe is refused is shown from its record, with
/// the reason, so that it can still be removed. With `release`, its latest
/// release is looked up too, which is the only part that reads the network.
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
    let (found, recipe_error) = match cx.places.find(name) {
        Err(why) if record.is_some() => (None, Some(why)),
        found => (found.map_err(ActionError::invalid_input)?, None),
    };
    if found.is_none() && record.is_none() {
        return Err(missing_recipe_error(cx, name));
    }
    let (version, version_error) = record_version(cx, name, record.as_ref());
    let installed_path = record.as_ref().map(|_| cx.home.app(name).display().to_string());
    let others_known = match &lock {
        Some(_) => journal::refuse_while_any_kept(&cx.home),
        None => Ok(()),
    };
    drop(lock);
    let going = record
        .as_ref()
        .map(|_| packages::going_with(cx, name, &others_known))
        .transpose();
    let removes_packages_error = going.as_ref().err().map(|e| e.message.clone());
    let removes_packages: Vec<String> = going.ok().flatten().unwrap_or_default().into_iter().collect();
    let trash_error = record
        .as_ref()
        .and_then(|record| keeps::for_the_trash(cx, name, record, &others_known).err())
        .map(|e| e.message);
    let others = match &record {
        Some(_) => keeps::of_others(cx, name).unwrap_or_default(),
        None => keeps::OthersPaths::default(),
    };
    match (found, record) {
        (Some(f), record) => {
            let Entry { description, app, .. } = f.entry.clone();
            let recipe = f.entry.download();
            let recorded = record.as_ref().and_then(|r| r.removal.as_ref());
            let removal = removal_now(recorded, recipe);
            let (root_packages, root_install, root_remove) = match recipe.and_then(|r| r.root.as_ref()) {
                Some(r) => (r.packages.clone(), r.install.clone(), r.remove.clone()),
                None => Default::default(),
            };
            let root_remove = record.as_ref().map_or(root_remove, |r| r.root_remove.clone());
            let links = recipe.map_or_default(|r| r.links_for(cx.arch));
            let creates = recipe
                .and_then(|r| r.install.as_ref())
                .map_or_default(|s| s.creates.clone());
            let latest = args
                .release
                .then(|| f.download().and_then(|recipe| latest_release(cx, recipe)));
            let (latest, latest_error) = match latest {
                Some(Ok(latest)) => (Some(latest), None),
                Some(Err(why)) => (None, Some(why)),
                None => (None, None),
            };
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
                missing_packages: recipe.map_or_default(|r| unmet_packages(r, out)),
                removes_packages,
                removes_packages_error,
                keeps: kept_by(cx, removal.as_ref(), record.is_some(), &others),
                trash_error,
                work: removal.as_ref().map_or_default(|r| r.work.clone()),
                holds: removal.and_then(|r| r.holds),
                latest,
                latest_error,
                origin: Some(origin_of(&f.entry)),
                address: address_of(&f.entry),
                toml: Some(f.toml),
                installed: record.is_some(),
                version,
                version_error,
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
                removes_packages,
                removes_packages_error,
                keeps: kept_by(cx, rec.removal.as_ref(), true, &others),
                trash_error,
                work: rec.removal.as_ref().map_or_default(|r| r.work.clone()),
                holds: rec.removal.as_ref().and_then(|r| r.holds.clone()),
                latest: None,
                latest_error: args.release.then(|| "It has no recipe that can be used.".to_string()),
                installed: true,
                version,
                version_error,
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
    cx.home.app(name).join(INSTALL_RECORD).exists()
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
    cx.home.remove_recipe(name).map_err(ActionError::io)?;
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
    use crate::store::Home;
    use crowbar_actions::vendor_apps::recipe::Places;

    #[test]
    fn whether_an_app_is_installed_and_its_version_come_from_the_one_record_that_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path());
        let places = Places {
            person: home.recipes(),
            shipped: dir.path().join("shipped"),
        };
        std::fs::create_dir_all(&places.shipped).unwrap();
        let recipe = include_str!("../../../crowbar-actions/recipes/codex.toml");
        std::fs::write(places.shipped.join("codex.toml"), recipe).unwrap();
        let cx = Context {
            home,
            places,
            arch: "x86_64",
            musl: false,
        };
        let record = BTreeMap::from([("codex".to_string(), crate::journal::tests::record("1"))]);
        for (present, installed) in [(true, BTreeMap::new()), (false, record)] {
            let (mut known, _) = catalog::read(&cx.places, &cx.home.machine());
            known[0].present = present;
            let apps = listed(&cx, known, &installed);
            assert_eq!(apps[0].installed, !installed.is_empty());
            assert_eq!(apps[0].version_error.is_some(), apps[0].installed);
        }
    }
}
