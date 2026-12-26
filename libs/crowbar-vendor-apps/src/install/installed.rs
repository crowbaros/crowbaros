use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::Context;
use crate::RecipeRevision;
use crate::origin::Release;
use crate::store::Record;
use crowbar_actions::error::ActionError;
use crowbar_actions::vendor_apps::HeldBy;
use crowbar_actions::vendor_apps::recipe::{AppKind, Entry, Found, Source};

pub(super) fn now(cx: &Context, name: &str) -> Result<Option<Record>, ActionError> {
    let record = cx.home.record(name).map_err(ActionError::io)?;
    Ok(record.or_else(|| void_app(cx, name).map(Record::of_void)))
}

pub(super) fn is_there(record: &Record) -> bool {
    record.system.as_ref().is_none_or(|folder| Path::new(folder).is_dir())
}

pub(super) fn folder(cx: &Context, name: &str, record: &Record) -> Option<String> {
    let is_in_the_home = record.void.is_none();
    is_in_the_home.then(|| cx.home.app(name).display().to_string())
}

pub(super) fn recipe_of(cx: &Context, name: &str, record: Option<&Record>) -> Result<Option<Found>, String> {
    let found = cx.places.find(name)?;
    found.map(|found| as_installed(found, record)).transpose()
}

pub(super) fn as_installed(mut found: Found, record: Option<&Record>) -> Result<Found, String> {
    let Some(record) = record else {
        return Ok(found);
    };
    check_kind(&found.entry, record)?;
    if let (Source::Web(web), Some(address)) = (&mut found.entry.source, &record.web) {
        web.address.clone_from(address);
    }
    Ok(found)
}

pub(super) const fn why_held(by: HeldBy) -> &'static str {
    match by {
        HeldBy::RecipeChanged => {
            "Its recipe has changed since you installed it, so CrowbarOS leaves it as it is until you install it again."
        }
        HeldBy::RecipeNotNoted => {
            "It was installed before CrowbarOS noted which recipe an app was installed with, so it stays as it is until you install it again."
        }
        HeldBy::ReleaseMoved => {
            "Its files come from another place than when you installed it, so CrowbarOS leaves it as it is until you install it again."
        }
    }
}

pub(super) fn why_nothing_updates(refused: Option<&str>) -> String {
    let still = "It still works, and CrowbarOS doesn't update it.";
    match refused {
        None => format!("Its recipe is gone. {still}"),
        Some(why) => format!("Its recipe can't be used. {still}\n{why}"),
    }
}

pub(super) fn held_by_its_recipe(found: &Found, record: &Record) -> Option<HeldBy> {
    if !found.mine || record.kind() != AppKind::Download {
        return None;
    }
    match &record.revision {
        None => Some(HeldBy::RecipeNotNoted),
        Some(revision) if *revision == RecipeRevision::of(&found.toml).to_string() => None,
        Some(_) => Some(HeldBy::RecipeChanged),
    }
}

pub(super) fn held_by_its_release(found: &Found, record: &Record, release: &Release) -> Result<Option<HeldBy>, String> {
    if !found.mine || found.entry.download().is_some_and(|recipe| recipe.updates_itself) {
        return Ok(None);
    }
    let then = record.taken_from.clone().unwrap_or_default();
    let tag = record.release.as_deref().unwrap_or_default();
    Ok((!release.is_where_it_was(&then, tag)?).then_some(HeldBy::ReleaseMoved))
}

pub(super) fn check_kind(recipe: &Entry, record: &Record) -> Result<(), String> {
    let (installed, now) = (record.kind(), recipe.source.kind());
    if installed == now {
        return Ok(());
    }
    let named = |kind| match kind {
        AppKind::Download => "a download",
        AppKind::Void => "a Void app",
        AppKind::Web => "a website",
    };
    Err(format!(
        "It is installed as {}, but its recipe is for {} now. Remove it before you install that.",
        named(installed),
        named(now)
    ))
}

pub(super) fn void_app(cx: &Context, name: &str) -> Option<Entry> {
    let entry = cx.places.void_app(name).ok().flatten()?.entry;
    let is_there = cx.home.machine().has_package(entry.void()?.package());
    is_there.then_some(entry)
}

pub(super) fn void_apps(cx: &Context) -> BTreeMap<String, Record> {
    let names = cx.places.shipped_names().unwrap_or_default().into_iter();
    let has_no_record = |name: &String| !cx.home.machine().install_record(name).is_file();
    let as_record = |name: String| Some((name.clone(), Record::of_void(void_app(cx, &name)?)));
    names.filter(has_no_record).filter_map(as_record).collect()
}

pub(super) fn programs<'a>(
    cx: &Context,
    packages: impl IntoIterator<Item = &'a String>,
) -> Result<Vec<PathBuf>, String> {
    let machine = cx.home.machine();
    let is_a_program = |file: &PathBuf| {
        let about = std::fs::metadata(file);
        about.is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0)
    };
    let mut programs = Vec::new();
    for package in packages.into_iter().filter(|package| machine.has_package(package)) {
        let list = machine.package_list(package);
        let unread = |e: &dyn std::fmt::Display| format!("cannot read {}: {e}", list.display());
        let files = files_in(&std::fs::read_to_string(&list).map_err(|e| unread(&e))?).map_err(|e| unread(&e))?;
        programs.extend(files.iter().map(|file| machine.at(file)).filter(is_a_program));
    }
    Ok(programs)
}

fn files_in(list: &str) -> Result<Vec<String>, roxmltree::Error> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let list = roxmltree::Document::parse_with_options(list, options)?;
    let keys = list
        .descendants()
        .filter(|node| node.has_tag_name("key") && node.text() == Some("file"));
    let files = keys.filter_map(|key| key.next_sibling_element()?.text());
    Ok(files.map(str::to_owned).collect())
}
