use std::collections::{BTreeMap, BTreeSet};

use super::{Context, check_home, missing_recipe_error, record_version, refuse_systems_root, reported_version};
use crate::digest::Algorithm;
use crate::output::Output;
use crate::{checksum, journal, origin};
use crowbar_actions::error::ActionError;
use crowbar_actions::vendor_apps::recipe::Found;
use crowbar_actions::vendor_apps::{
    CheckedRelease, VendorAppDetails, VendorAppList, VendorAppSaveArgs, VendorAppSaveResult, VendorAppSummary,
};

/// Lists every known vendor-app recipe (shipped and person's own, plus any
/// installed app whose recipe is missing) with installed status and version.
pub(crate) fn list_apps(cx: &Context, out: &mut Output<'_>) -> Result<VendorAppList, ActionError> {
    refuse_systems_root()?;
    let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let installed = cx.home.installed().map_err(ActionError::io)?;
    let (found_list, warnings) = cx.places.list_all();
    let by_name: BTreeMap<String, Found> = found_list.into_iter().map(|f| (f.name.clone(), f)).collect();
    let all_names: BTreeSet<String> = by_name.keys().chain(installed.keys()).cloned().collect();

    let mut apps = Vec::with_capacity(all_names.len());
    for name in all_names {
        let found = by_name.get(&name);
        let record = installed.get(&name);
        let (version, version_error) = record_version(cx, &name, record);
        let summary = match (found, record) {
            (Some(f), record) => VendorAppSummary {
                name: name.clone(),
                description: f.recipe.description.clone(),
                format: Some(f.recipe.format.as_str().to_string()),
                updates_itself: Some(f.recipe.updates_itself),
                needs_root: f.recipe.needs_root() || record.is_some_and(|r| !r.root_remove.is_empty()),
                source: if f.mine { "person" } else { "shipped" }.to_string(),
                replaces_shipped: f.replaces.is_some(),
                recipe_path: Some(f.path.display().to_string()),
                origin: Some(f.recipe.origin_summary()),
                installed: record.is_some(),
                version,
                version_error,
            },
            (None, Some(rec)) => VendorAppSummary {
                name: name.clone(),
                description: String::new(),
                format: None,
                updates_itself: None,
                needs_root: !rec.root_remove.is_empty(),
                source: "missing".to_string(),
                replaces_shipped: false,
                recipe_path: None,
                origin: Some(rec.origin.clone()),
                installed: true,
                version,
                version_error,
            },
            (None, None) => continue,
        };
        apps.push(summary);
    }

    Ok(VendorAppList { apps, warnings })
}

/// Shows one vendor app's recipe, installed status, version, and root acts.
pub(crate) fn show_app(cx: &Context, name: &str, out: &mut Output<'_>) -> Result<VendorAppDetails, ActionError> {
    refuse_systems_root()?;
    crowbar_actions::vendor_apps::recipe::check_name(name).map_err(ActionError::invalid_input)?;
    let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let found = cx.places.find(name).map_err(ActionError::invalid_input)?;
    let record = cx.home.record(name).map_err(ActionError::io)?;
    if found.is_none() && record.is_none() {
        return Err(missing_recipe_error(cx, name));
    }
    let (version, version_error) = record_version(cx, name, record.as_ref());
    let installed_path = record.as_ref().map(|_| cx.home.app(name).display().to_string());
    match (found, record) {
        (Some(f), record) => {
            let toml_text = std::fs::read_to_string(&f.path).ok();
            let (root_packages, root_install, root_remove) = match &f.recipe.root {
                Some(r) => (r.packages.clone(), r.install.clone(), r.remove.clone()),
                None => (
                    Vec::new(),
                    Vec::new(),
                    record.as_ref().map(|r| r.root_remove.clone()).unwrap_or_default(),
                ),
            };
            let links = f.recipe.links_for(cx.arch);
            let creates = f.recipe.install.as_ref().map(|s| s.creates.clone()).unwrap_or_default();
            Ok(VendorAppDetails {
                name: name.to_string(),
                description: f.recipe.description.clone(),
                format: Some(f.recipe.format.as_str().to_string()),
                updates_itself: Some(f.recipe.updates_itself),
                needs_root: f.recipe.needs_root() || !root_remove.is_empty(),
                source: if f.mine { "person" } else { "shipped" }.to_string(),
                replaces_shipped: f.replaces.is_some(),
                recipe_path: Some(f.path.display().to_string()),
                toml: toml_text,
                origin: Some(f.recipe.origin_summary()),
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
        (None, Some(rec)) => Ok(VendorAppDetails {
            name: name.to_string(),
            description: String::new(),
            format: None,
            updates_itself: None,
            needs_root: !rec.root_remove.is_empty(),
            source: "missing".to_string(),
            replaces_shipped: false,
            recipe_path: None,
            toml: None,
            origin: Some(rec.origin.clone()),
            installed: true,
            version,
            version_error,
            installed_path,
            links: rec.links,
            creates: rec.creates,
            root_packages: Vec::new(),
            root_install: Vec::new(),
            root_remove: rec.root_remove,
        }),
        (None, None) => Err(missing_recipe_error(cx, name)),
    }
}

/// Validates and saves a person's recipe to `~/.config/crowbaros/recipes/<name>.toml`.
pub(crate) fn save_recipe(cx: &Context, args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
    refuse_systems_root()?;
    crowbar_actions::vendor_apps::recipe::check_name(&args.name).map_err(ActionError::invalid_input)?;
    let (recipe, rendered_toml) = match (&args.recipe, &args.toml) {
        (Some(recipe), None) => {
            recipe.validate().map_err(ActionError::invalid_input)?;
            let toml = recipe.to_toml();
            // Verify canonical TOML round-trips cleanly before writing.
            let reparsed = crowbar_actions::vendor_apps::recipe::parse(&toml).map_err(ActionError::internal)?;
            reparsed.check_supported().map_err(ActionError::internal)?;
            (reparsed, toml)
        }
        (None, Some(raw)) => {
            let parsed = crowbar_actions::vendor_apps::recipe::parse(raw).map_err(ActionError::invalid_input)?;
            parsed.check_supported().map_err(ActionError::invalid_input)?;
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

    let tmp_found = Found {
        name: args.name.clone(),
        path: cx.places.person.join(format!("{}.toml", args.name)),
        recipe: recipe.clone(),
        mine: true,
        replaces: None,
    };
    check_home(cx, &tmp_found).map_err(ActionError::invalid_input)?;

    let checked_release = if args.check_release.unwrap_or(false) {
        let machine = recipe.machine(cx.arch, cx.musl).map_err(ActionError::invalid_input)?;
        let release = origin::release(&recipe, &machine).map_err(ActionError::unavailable)?;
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
        needs_root: recipe.needs_root(),
        toml: rendered_toml,
        checked_release,
    })
}

/// `crowbar-install --list` (legacy CLI output: installed apps only).
pub fn list(cx: &Context) -> Result<(), String> {
    let mut out = Output::Stdio;
    // The lock puts right an install that was stopped partway.
    let _lock = journal::lock(&cx.home, &mut out)?;
    let installed = cx.home.installed()?;
    if installed.is_empty() {
        out.out_line("No vendor apps are installed.");
    }
    let width = installed.keys().map(String::len).max().unwrap_or(0);
    for (name, record) in &installed {
        let version = reported_version(cx, name, record).unwrap_or_else(|e| format!("(no version: {e})"));
        out.out_line(&format!("{name:width$}  {version}"));
    }
    Ok(())
}
