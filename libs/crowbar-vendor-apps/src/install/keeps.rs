use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Context, Other, label, other_apps};
use crate::leftovers;
use crowbar_actions::error::ActionError;
use crowbar_actions::vendor_apps::recipe::{Removal, check_keeps};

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
    let used_by = |Other { name, record, recipe }| {
        let removals = [record.removal, recipe.and_then(|recipe| recipe.remove)];
        let of_removal = |removal: Removal| removal.keeps.into_iter().chain(removal.work);
        let paths = removals.into_iter().flatten().flat_map(of_removal);
        (name, paths.chain(record.creates).collect())
    };
    Ok(OthersPaths(other_apps(cx, app)?.into_iter().map(used_by).collect()))
}

/// Where the app's own programs may run from: its folders, and each path it
/// keeps that passes the recipe's check, with the links above it resolved. A
/// link in the path's own place is not followed: what it points at is not the
/// app's. Also gives those kept paths, each once.
pub(super) fn own_folders<'k>(
    cx: &Context,
    app_folders: [PathBuf; 2],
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

pub(super) fn for_the_trash<'r>(
    cx: &Context,
    name: &str,
    removal: &'r Removal,
) -> Result<(Vec<PathBuf>, Vec<&'r String>), ActionError> {
    let others = of_others(cx, name).map_err(|e| {
        ActionError::corrupt_state(format!(
            "Whether another app uses what {} keeps is not known, so nothing goes to the Trash: {e}",
            label(cx, name)
        ))
    })?;
    Ok(offered(cx, name, removal, &others))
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
    own_folders(cx, [app, real], removal.keeps.iter().filter(|path| !stays(path)))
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
