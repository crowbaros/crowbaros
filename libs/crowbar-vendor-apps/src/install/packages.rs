use std::collections::{BTreeSet, HashMap};

use super::claims::{self, Claim, For, Held};
use super::{Context, Other, label, other_apps};
use crate::beneath::Dir;
use crate::journal;
use crate::store::AddedPackages;
use crowbar_actions::error::ActionError;
use crowbar_actions::software::{self, installed_versions};
use crowbar_ipc::package_use::without_version;

pub(super) fn note(cx: &Context, app: &str, of: For, packages: &[String]) -> Result<(), ActionError> {
    let there = installed_versions()?;
    let noted = cx.home.change_added_packages(|_, added| {
        if of == For::Update && cx.home.is_gone(app) {
            return Ok(());
        }
        let line = added.entry(app.to_string()).or_default();
        line.retain(|name| there.contains_key(name));
        line.extend(packages.iter().filter(|name| !there.contains_key(*name)).cloned());
        Ok(())
    });
    noted.map_err(ActionError::io)
}

pub(super) fn settle(cx: &Context, own: &[&str], there: &HashMap<String, String>) -> Result<(), String> {
    cx.home.change_added_packages(|alone, added| {
        let under_way = claims::live(alone)?;
        let is_anothers = |app: &String| {
            !own.contains(&app.as_str())
                && under_way
                    .iter()
                    .any(|claim| claim.of != For::Removal && claim.app == *app)
        };
        for (_, line) in added.iter_mut().filter(|(app, _)| !is_anothers(app)) {
            line.retain(|name| there.contains_key(name));
        }
        Ok(())
    })
}

pub(crate) fn settle_all(cx: &Context, chosen: &[String]) -> Result<(), ActionError> {
    if cx.home.added_packages().map_err(ActionError::io)?.is_empty() {
        return Ok(());
    }
    let there = installed_versions();
    let is_there = |name: &str| there.as_ref().is_ok_and(|there| there.contains_key(name));
    let named = |asked| without_version(asked).filter(|_| !is_there(asked)).unwrap_or(asked);
    let chosen: BTreeSet<&str> = chosen.iter().map(|asked| named(asked)).collect();
    let left = cx.home.change_added_packages(|_, added| {
        for line in added.values_mut() {
            line.retain(|name| !chosen.contains(name.as_str()));
        }
        Ok(())
    });
    left.map_err(ActionError::io)?;
    settle(cx, &[], &there?).map_err(ActionError::io)
}

pub(super) fn noted_or_claimed(cx: &Context) -> Result<BTreeSet<String>, String> {
    let alone = cx.home.apps_alone()?;
    let claimed = claims::live(&alone)?.into_iter().flat_map(|claim| claim.packages);
    let noted = cx.home.added_packages_in(&alone)?.into_values().flatten();
    Ok(claimed.chain(noted).collect())
}

fn others(
    cx: &Context,
    app: &str,
    alone: &Dir,
    added: &AddedPackages,
) -> Result<Vec<(String, BTreeSet<String>)>, String> {
    let under_way = claims::live(alone)?;
    let named_by = |Other { name, record, recipe }| {
        let mut named: BTreeSet<String> = added.get(&name).cloned().unwrap_or_default();
        named.extend(record.packages);
        named.extend(
            recipe
                .and_then(|recipe| recipe.root)
                .map_or_default(|root| root.packages),
        );
        (name, named)
    };
    let mut others: Vec<_> = other_apps(cx, app)?.into_iter().map(named_by).collect();
    let still_needs = |claim: &Claim| match claim.of {
        For::Install => true,
        For::Update => claim.app != app && !cx.home.is_gone(&claim.app),
        For::Removal => false,
    };
    others.extend(
        under_way
            .into_iter()
            .filter(still_needs)
            .map(|claim| (claim.app, claim.packages)),
    );
    Ok(others)
}

/// The Void packages the installed apps need, each with those apps as they
/// are named to people. A record that cannot be read hides none that its app's
/// recipe names or that was installed for it.
pub(crate) fn in_use(cx: &Context) -> BTreeMap<String, Vec<String>> {
    let mut added = cx.home.added_packages().unwrap_or_default();
    let mut in_use: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for app in cx.home.installed_names() {
        let record = cx.home.record(&app).ok().flatten();
        let recipe = cx.places.find(&app).ok().flatten();
        let root = recipe.and_then(|found| found.entry.download()?.root.clone());
        let mut named = added.remove(&app).unwrap_or_default();
        named.extend(record.map_or_default(|record| record.packages));
        named.extend(root.map_or_default(|root| root.packages));
        for package in named {
            in_use.entry(package).or_default().push(label(cx, &app));
        }
    }
    in_use
}

#[derive(Default)]
pub(super) struct Taken {
    pub(super) going: BTreeSet<String>,
    pub(super) kept_for_an_install: Vec<String>,
    _claim: Option<Held>,
}

pub(super) fn going_with(
    cx: &Context,
    app: &str,
    others_known: &Result<(), String>,
) -> Result<BTreeSet<String>, ActionError> {
    let alone = cx.home.apps_alone().map_err(ActionError::io)?;
    set_of(cx, app, &alone, others_known).map(|taken| taken.going)
}

pub(super) fn take(cx: &Context, app: &str) -> Result<Taken, ActionError> {
    let alone = cx.home.apps_alone().map_err(ActionError::io)?;
    let taken = set_of(cx, app, &alone, &journal::refuse_while_any_kept(&cx.home))?;
    if taken.going.is_empty() {
        return Ok(taken);
    }
    let claim = Claim {
        app: app.to_string(),
        of: For::Removal,
        packages: taken.going.clone(),
    };
    let held = claims::hold(cx, &alone, &claim).map_err(ActionError::io)?;
    Ok(Taken {
        _claim: Some(held),
        ..taken
    })
}

fn set_of(cx: &Context, app: &str, alone: &Dir, others_known: &Result<(), String>) -> Result<Taken, ActionError> {
    let mut added = cx.home.added_packages_in(alone).map_err(ActionError::io)?;
    let own = added.remove(app).unwrap_or_default();
    if own.is_empty() {
        return Ok(Taken::default());
    }
    cx.places.find(app).map_err(ActionError::corrupt_state)?;
    let others = others(cx, app, alone, &added).map_err(ActionError::corrupt_state)?;
    let there: BTreeSet<String> = installed_versions()?.into_keys().collect();
    let base = software::base_packages()?;
    let its_installs = others.iter().filter(|(name, _)| name == app);
    let needed: BTreeSet<&String> = its_installs.flat_map(|(_, needed)| needed).collect();
    let is_kept = |name: &&String| needed.contains(name) && there.contains(*name);
    let kept_for_an_install = own.iter().filter(is_kept).cloned().collect();
    let going = going(own, &there, &base, &others, software::needed_by)?;
    if !going.is_empty() {
        others_known.clone().map_err(ActionError::io)?;
    }
    Ok(Taken {
        going,
        kept_for_an_install,
        _claim: None,
    })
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
    let others = cx.home.change_added_packages(|alone, added| {
        let line = added.remove(app).unwrap_or_default();
        if line.is_empty() && gone.is_empty() {
            return Ok(Ok(Vec::new()));
        }
        let others = others(cx, app, alone, added);
        for (other, named) in others.iter().flatten() {
            let shared = line.intersection(named).filter(|name| !gone.contains(*name)).cloned();
            added.entry(other.clone()).or_default().extend(shared);
        }
        Ok(others)
    })?;
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let lacks = |(other, named): (String, BTreeSet<String>)| {
        let lacking: Vec<String> = named.intersection(gone).cloned().collect();
        (!lacking.is_empty()).then_some((other, lacking))
    };
    Ok(others?.into_iter().filter_map(lacks).collect())
}

pub(super) fn forget_if_removed(cx: &Context, app: &str) -> Result<(), String> {
    cx.home.change_added_packages(|alone, added| {
        let awaits = |claim: &Claim| claim.of == For::Install && claim.app == app;
        if cx.home.is_gone(app) && !claims::live(alone)?.iter().any(awaits) {
            added.remove(app);
        }
        Ok(())
    })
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
