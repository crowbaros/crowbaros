use std::collections::BTreeSet;

use super::Context;
use crate::journal;
use crate::output::Output;
use crowbar_actions::error::ActionError;
use crowbar_actions::software::{self, installed_versions};

pub(super) fn note<'a>(
    cx: &Context,
    missing: impl IntoIterator<Item = (&'a str, &'a [String])>,
    out: &Output<'_>,
) -> Result<(), ActionError> {
    let there = match installed_versions() {
        Ok(there) => there,
        Err(e) => {
            out.err_line(&format!(
                "crowbar vendor-apps: which Void packages are installed is not known, so those installed now stay \
                 when the app is removed: {e}"
            ));
            return Ok(());
        }
    };
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let mut added = cx.home.added_packages();
    for (app, packages) in missing {
        let line = added.entry(app.to_string()).or_default();
        line.retain(|name| there.contains_key(name));
        line.extend(packages.iter().filter(|name| !there.contains_key(*name)).cloned());
    }
    cx.home.write_added_packages(&added, &lock).map_err(ActionError::io)
}

pub(super) fn settle(cx: &Context, apps: &[&str], out: &Output<'_>) -> Result<BTreeSet<String>, ActionError> {
    let there = installed_versions()?;
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    let mut added = cx.home.added_packages();
    let mut kept = BTreeSet::new();
    for app in apps {
        if let Some(line) = added.get_mut(*app) {
            line.retain(|name| there.contains_key(name));
            kept.extend(line.iter().cloned());
        }
    }
    cx.home.write_added_packages(&added, &lock).map_err(ActionError::io)?;
    Ok(kept)
}

fn named_by(cx: &Context, app: &str) -> Result<BTreeSet<String>, String> {
    let mut named: BTreeSet<String> = cx.home.added_packages().remove(app).unwrap_or_default();
    if let Some(record) = cx.home.record(app)? {
        named.extend(record.packages);
    }
    if let Some(found) = cx.places.find(app).ok().flatten()
        && let Some(root) = &found.entry.download().root
    {
        named.extend(root.packages.iter().cloned());
    }
    Ok(named)
}

fn others(cx: &Context, app: &str) -> Result<Vec<(String, BTreeSet<String>)>, String> {
    let installed = cx.home.installed()?;
    installed
        .into_keys()
        .filter(|other| other != app)
        .map(|other| named_by(cx, &other).map(|named| (other, named)))
        .collect()
}

pub(super) fn going_with(cx: &Context, app: &str) -> Result<BTreeSet<String>, ActionError> {
    let added = cx.home.added_packages().remove(app).unwrap_or_default();
    if added.is_empty() {
        return Ok(added);
    }
    let there: BTreeSet<String> = installed_versions()?.into_keys().collect();
    let base = software::base_packages()?;
    let others = others(cx, app).map_err(ActionError::corrupt_state)?;
    going(added, &there, &base, &others, software::needed_by)
}

fn going(
    added: BTreeSet<String>,
    there: &BTreeSet<String>,
    base: &BTreeSet<String>,
    others: &[(String, BTreeSet<String>)],
    needed_by: impl Fn(&str) -> Result<Vec<String>, ActionError>,
) -> Result<BTreeSet<String>, ActionError> {
    let stays = |name: &str| {
        !there.contains(name) || base.contains(name) || others.iter().any(|(_, named)| named.contains(name))
    };
    software::removable(added, stays, needed_by)
}

pub(super) fn forget(cx: &Context, app: &str, lock: &crate::store::Lock) -> Result<(), String> {
    let mut added = cx.home.added_packages();
    let Some(line) = added.remove(app) else {
        return Ok(());
    };
    for (other, named) in others(cx, app)? {
        let shared = line.intersection(&named).cloned();
        added.entry(other).or_default().extend(shared);
    }
    cx.home.write_added_packages(&added, lock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    fn some(most: usize) -> impl Strategy<Value = BTreeSet<String>> {
        prop::collection::btree_set("p[0-9]", 0..most)
    }

    proptest! {
        #[test]
        fn what_goes_with_an_app_was_installed_for_it_and_is_no_part_of_base_named_by_no_other_app_and_needed_by_nothing(
            added in some(8),
            installed in some(10),
            base in some(3),
            others in prop::collection::vec(some(3), 0..3),
            needs in prop::collection::btree_map("p[0-9]", some(3), 0..8),
        ) {
            let there: BTreeSet<String> = &installed | &base;
            let needs: BTreeMap<String, BTreeSet<String>> =
                needs.into_iter().filter(|(name, _)| there.contains(name)).collect();
            let needed_by = |package: &str| {
                let by = needs.iter().filter(|(_, needed)| needed.contains(package));
                Ok(by.map(|(name, _)| name.clone()).collect::<Vec<_>>())
            };
            let named: Vec<_> = others.into_iter().map(|named| ("other".to_string(), named)).collect();
            let goes = going(added.clone(), &there, &base, &named, needed_by).unwrap();
            prop_assert!(goes.is_subset(&added) && goes.is_subset(&there));
            prop_assert!(goes.is_disjoint(&base));
            prop_assert!(named.iter().all(|(_, named)| goes.is_disjoint(named)));
            for (stays, needed) in needs.iter().filter(|(name, _)| !goes.contains(*name)) {
                prop_assert!(goes.is_disjoint(needed), "{} stays and needs {:?}, but {:?} goes", stays, needed, goes);
            }
        }
    }
}
