use std::collections::{BTreeMap, BTreeSet};

use super::{Context, Other, other_apps};
use crate::output::Output;
use crowbar_actions::error::ActionError;
use crowbar_actions::software::{self, installed_versions};

#[derive(Default)]
pub(super) struct Adding {
    there: BTreeSet<String>,
    apps: BTreeMap<String, BTreeSet<String>>,
}

impl Adding {
    pub(super) fn of<'a>(missing: impl IntoIterator<Item = (&'a str, &'a [String])>, out: &Output<'_>) -> Self {
        let mut missing = missing
            .into_iter()
            .filter(|(_, packages)| !packages.is_empty())
            .peekable();
        if missing.peek().is_none() {
            return Self::default();
        }
        let there: BTreeSet<String> = match installed_versions() {
            Ok(there) => there.into_keys().collect(),
            Err(e) => {
                out.err_line(&format!(
                    "crowbar vendor-apps: which Void packages are installed is not known, so those installed now \
                     stay when the app is removed: {e}"
                ));
                return Self::default();
            }
        };
        let is_new = |name: &&String| !there.contains(*name);
        let apps = missing
            .map(|(app, packages)| (app.to_string(), packages.iter().filter(is_new).cloned().collect()))
            .collect();
        Self { there, apps }
    }

    pub(super) fn note(&self, cx: &Context) -> Result<(), String> {
        if self.apps.is_empty() {
            return Ok(());
        }
        cx.home.change_added_packages(|added| {
            for (app, packages) in &self.apps {
                let line = added.entry(app.clone()).or_default();
                line.retain(|name| self.there.contains(name));
                line.extend(packages.iter().cloned());
            }
        })
    }
}

pub(super) fn settle(cx: &Context, apps: &[&str]) -> Result<BTreeSet<String>, ActionError> {
    let there = installed_versions()?;
    let kept = cx.home.change_added_packages(|added| {
        let mut kept = BTreeSet::new();
        for app in apps {
            if let Some(line) = added.get_mut(*app) {
                line.retain(|name| there.contains_key(name));
                kept.extend(line.iter().cloned());
            }
        }
        kept
    });
    kept.map_err(ActionError::io)
}

fn others(cx: &Context, app: &str) -> Result<Vec<(String, BTreeSet<String>)>, String> {
    let mut added = cx.home.added_packages();
    let named_by = |Other { name, record, recipe }| {
        let mut named: BTreeSet<String> = added.remove(&name).unwrap_or_default();
        named.extend(record.packages);
        named.extend(
            recipe
                .and_then(|recipe| recipe.root)
                .map_or_default(|root| root.packages),
        );
        (name, named)
    };
    Ok(other_apps(cx, app)?.into_iter().map(named_by).collect())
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

pub(super) fn forget(cx: &Context, app: &str, gone: &BTreeSet<String>) -> Result<Vec<(String, Vec<String>)>, String> {
    let others = others(cx, app);
    cx.home.change_added_packages(|added| {
        let line = added.remove(app).unwrap_or_default();
        for (other, named) in others.iter().flatten() {
            let shared = line.intersection(named).filter(|name| !gone.contains(*name)).cloned();
            added.entry(other.clone()).or_default().extend(shared);
        }
    })?;
    let lacks = |(other, named): (String, BTreeSet<String>)| {
        let lacking: Vec<String> = named.intersection(gone).cloned().collect();
        (!lacking.is_empty()).then_some((other, lacking))
    };
    Ok(others?.into_iter().filter_map(lacks).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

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
