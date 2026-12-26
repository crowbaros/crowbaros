use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Context, Other, installed, label, other_apps, removal_now};
use crate::store::Record;
use crate::{InUse, leftovers, trash};
use crowbar_actions::error::ActionError;
use crowbar_actions::vendor_apps::catalog::INSTALL_RECORD;
use crowbar_actions::vendor_apps::recipe::{Entry, Removal, check_creates, check_keeps, check_work};
use crowbar_actions::vendor_apps::{VendorAppProcess, WHOSE_IS_UNKNOWN};

#[derive(Default)]
pub(super) struct OthersPaths(BTreeMap<String, Vec<String>>);

impl OthersPaths {
    pub(super) fn using(&self, path: &str) -> Vec<String> {
        let users = self.0.iter().filter(|(_, paths)| meets_any(path, paths));
        users.map(|(name, _)| name.clone()).collect()
    }
}

fn meets_any(path: &str, others: &[String]) -> bool {
    let within = |inner: &str, outer: &str| Path::new(inner).starts_with(outer);
    others.iter().any(|other| within(path, other) || within(other, path))
}

pub(super) fn of_others(cx: &Context, app: &str) -> Result<OthersPaths, String> {
    let used_by = |Other { name, record, entry }| {
        check_record(cx, &name, record.removal.as_ref(), &record.creates)?;
        let removals = [record.removal, entry.and_then(|entry| entry.removal().cloned())];
        let of_removal = |removal: Removal| removal.keeps.into_iter().chain(removal.work);
        let paths = removals.into_iter().flatten().flat_map(of_removal);
        Ok::<_, String>((name, paths.chain(record.creates).collect()))
    };
    let mut others: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for other in other_apps(cx, app)? {
        let (name, paths): (String, Vec<String>) = used_by(other)?;
        others.entry(name).or_default().extend(paths);
    }
    Ok(OthersPaths(others))
}

fn check_record(cx: &Context, name: &str, removal: Option<&Removal>, creates: &[String]) -> Result<(), String> {
    let (keeps, work) = removal.map_or((&[][..], &[][..]), |removal| (&removal.keeps, &removal.work));
    let checks = (keeps.iter().map(|path| check_keeps(path)))
        .chain(work.iter().map(|path| check_work(path)))
        .chain(creates.iter().map(|path| check_creates(path)));
    checks.collect::<Result<(), String>>().map_err(|e| {
        let record = cx.home.show(&cx.home.app(name).join(INSTALL_RECORD));
        format!("the record {record} is not followed: {e}")
    })
}

pub(super) fn removal_of(cx: &Context, name: &str, record: &Record) -> Result<Removal, String> {
    let found = match record.void {
        Some(_) => None,
        None => cx
            .places
            .find(name)?
            .and_then(|found| installed::as_installed(found, Some(record)).ok()),
    };
    let entry = found.as_ref().map(|found| &found.entry);
    let removal = removal_now(record.removal.as_ref(), entry).unwrap_or_default();
    check_record(cx, name, Some(&removal), &[]).map(|()| removal)
}

pub(super) fn work_there(cx: &Context, removal: Option<&Removal>) -> Vec<String> {
    let holds_any = |path: &&String| {
        check_work(path).is_ok()
            && std::fs::read_dir(cx.home.root().join(path)).is_ok_and(|mut files| files.next().is_some())
    };
    removal.map_or_default(|removal| removal.work.iter().filter(holds_any).cloned().collect())
}

pub(super) fn running_now(cx: &Context, name: &str, entry: Option<&Entry>, record: &Record) -> Vec<VendorAppProcess> {
    let removal = removal_now(record.removal.as_ref(), entry);
    running_beside(
        cx,
        name,
        record,
        removal.as_ref().map_or(&[][..], |removal| &removal.keeps[..]),
    )
}

fn running_beside(cx: &Context, name: &str, record: &Record, keeps: &[String]) -> Vec<VendorAppProcess> {
    let folder = cx.home.app(name);
    let real = leftovers::resolved(&folder);
    let (mut folders, _) = own_folders(cx, &[folder, real], keeps);
    folders.extend(outside_the_home(cx, record).unwrap_or_default());
    leftovers::running_from(&folders)
}

fn outside_the_home(cx: &Context, record: &Record) -> Result<Vec<PathBuf>, String> {
    let programs = match record.void_app() {
        Some(app) => installed::programs(cx, &app.packages)?,
        None => Vec::new(),
    };
    Ok(programs
        .into_iter()
        .chain(record.system.iter().map(PathBuf::from))
        .collect())
}

/// Where the app's own programs may run from: its folders, and each path it
/// keeps that passes the recipe's check, with the links above it resolved. A
/// link in the path's own place is not followed: what it points at is not the
/// app's. Also gives those kept paths, each once.
pub(super) fn own_folders<'k>(
    cx: &Context,
    app_folders: &[PathBuf],
    keeps: impl IntoIterator<Item = &'k String>,
) -> (Vec<PathBuf>, Vec<&'k String>) {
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

pub(super) struct ForTheTrash {
    pub(super) removal: Removal,
    pub(super) folders: Vec<PathBuf>,
    pub(super) paths: Vec<String>,
    pub(super) trash: PathBuf,
}

pub(super) fn for_the_trash(
    cx: &Context,
    name: &str,
    record: &Record,
    others_known: &Result<(), String>,
) -> Result<ForTheTrash, ActionError> {
    let unknown = |e: String| nothing_goes(cx, name, &e);
    let removal = removal_of(cx, name, record).map_err(unknown)?;
    let others = if removal.keeps.is_empty() {
        OthersPaths::default()
    } else {
        of_others(cx, name).map_err(unknown)?
    };
    let (mut folders, paths) = offered(cx, name, &removal, &others);
    let paths: Vec<String> = paths.into_iter().cloned().collect();
    let trash = crowbar_fs::trash::trash_root().map_err(ActionError::io)?;
    if !paths.is_empty() {
        others_known.clone().map_err(unknown)?;
        trash::check(&cx.home, &paths, &trash).map_err(ActionError::io)?;
    }
    folders.extend(outside_the_home(cx, record).map_err(|e| {
        let app = label(cx, name);
        ActionError::corrupt_state(format!(
            "The programs of {app} are not known, so nothing goes to the Trash: {e}"
        ))
    })?);
    Ok(ForTheTrash {
        removal,
        folders,
        paths,
        trash,
    })
}

impl ForTheTrash {
    pub(super) fn waits_for(&self) -> Vec<VendorAppProcess> {
        if self.removal.before.is_empty() {
            leftovers::using(&self.folders)
        } else {
            Vec::new()
        }
    }
}

pub(crate) fn in_use(cx: &Context, name: &str) -> Result<InUse, ActionError> {
    let record = installed::now(cx, name)?;
    let record = record.ok_or_else(|| ActionError::invalid_input(format!("{name} is not installed")))?;
    let ready = for_the_trash(cx, name, &record, &Ok(()))?;
    Ok(InUse {
        running: running_beside(cx, name, &record, &ready.removal.keeps),
        trash_waits_for: ready.waits_for(),
    })
}

fn nothing_goes(cx: &Context, name: &str, why: &str) -> ActionError {
    ActionError::corrupt_state(format!(
        "{}, so nothing goes to the Trash: {why}",
        whose_is_unknown(&label(cx, name))
    ))
}

pub(super) fn whose_is_unknown(app: &str) -> String {
    format!("Whether what {app} {WHOSE_IS_UNKNOWN}")
}

fn offered<'r>(
    cx: &Context,
    name: &str,
    removal: &'r Removal,
    others: &OthersPaths,
) -> (Vec<PathBuf>, Vec<&'r String>) {
    let app = cx.home.app(name);
    let real = leftovers::resolved(&app);
    let stays = |path: &str| meets_any(path, &removal.work) || !others.using(path).is_empty();
    own_folders(cx, &[app, real], removal.keeps.iter().filter(|path| !stays(path)))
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
        fn the_trash_is_offered_what_the_recipe_keeps_but_for_the_person_s_work_and_what_another_app_uses(
            keeps in paths(),
            work in paths(),
            of_others in prop::collection::vec(paths(), 0..3),
        ) {
            let home = Home::at(Path::new("/nonexistent/home"));
            let cx = Context {
                places: Places { person: home.recipes(), shipped: "/nonexistent/recipes".into() },
                home,
                arch: "x86_64",
                musl: false,
            };
            let removal = Removal { keeps, work, ..Removal::default() };
            let others = OthersPaths(
                of_others.into_iter().enumerate().map(|(n, paths)| (format!("other{n}"), paths)).collect(),
            );
            let (folders, offered) = offered(&cx, "tool", &removal, &others);
            let is_beneath = |inner: &str, outer: &str| inner == outer || inner.starts_with(&format!("{outer}/"));
            let can_go = |path: &String| {
                check_keeps(path).is_ok()
                    && !removal
                        .work
                        .iter()
                        .chain(others.0.values().flatten())
                        .any(|left| is_beneath(path, left) || is_beneath(left, path))
            };
            for path in &removal.keeps {
                prop_assert_eq!(offered.contains(&path), can_go(path), "{}", path);
                prop_assert!(others.using(path).is_empty() || !offered.contains(&path), "{}", path);
            }
            prop_assert!(offered.iter().all(|path| removal.keeps.contains(path)));
            prop_assert_eq!(folders.len(), 2 + offered.len());
        }
    }
}
