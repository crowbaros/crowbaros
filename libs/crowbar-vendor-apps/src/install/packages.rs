use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::claims::{self, Claim, For, Held};
use super::{Context, Other, installed, label, other_apps};
use crate::beneath::Dir;
use crate::journal;
use crate::output::Output;
use crate::store::AddedPackages;
use crowbar_actions::error::ActionError;
use crowbar_actions::software::{self, installed_versions};
use crowbar_actions::vendor_apps::LOST_A_PACKAGE;
use crowbar_actions::vendor_apps::recipe::VoidApp;
use crowbar_ipc::package_use::without_version;

pub(super) const PART_OF_THE_SYSTEM: &str = "CrowbarOS";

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
    let named_by = |other: Other| {
        let mut named: BTreeSet<String> = added.get(&other.name).cloned().unwrap_or_default();
        named.extend(other.packages().iter().cloned());
        named.extend(other.record.packages);
        (other.name, named)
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
/// are named to people. The package that is a Void app is not in it for that
/// app. A record that cannot be read hides none that its app's
/// recipe names or that was installed for it.
pub(crate) fn in_use(cx: &Context) -> BTreeMap<String, Vec<String>> {
    let mut added = cx.home.added_packages().unwrap_or_default();
    let mut in_use: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for app in cx.home.installed_names() {
        let record = cx.home.record(&app).ok().flatten();
        let recipe = cx.places.find(&app).ok().flatten();
        let recipe = recipe.and_then(|found| installed::as_installed(found, record.as_ref()).ok());
        let mut named = added.remove(&app).unwrap_or_default();
        named.extend(record.map_or_default(|record| record.packages));
        named.extend(recipe.map_or_default(|found| found.entry.void_packages().to_vec()));
        for package in named {
            in_use.entry(package).or_default().push(label(cx, &app));
        }
    }
    for (name, record) in installed::void_apps(cx) {
        let Some(app) = record.void_app() else { continue };
        let mut named = added.remove(&name).unwrap_or_default();
        named.extend(app.packages.iter().cloned());
        named.remove(app.package());
        for package in named {
            in_use.entry(package).or_default().push(label(cx, &name));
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
    set_of(cx, app, None, &alone, others_known).map(|taken| taken.going)
}

pub(super) fn take(cx: &Context, app: &str) -> Result<Taken, ActionError> {
    let alone = cx.home.apps_alone().map_err(ActionError::io)?;
    let taken = set_of(cx, app, None, &alone, &journal::refuse_while_any_kept(&cx.home))?;
    hold(cx, app, &alone, taken)
}

fn hold(cx: &Context, app: &str, alone: &Dir, taken: Taken) -> Result<Taken, ActionError> {
    if taken.going.is_empty() {
        return Ok(taken);
    }
    let claim = Claim {
        app: app.to_string(),
        of: For::Removal,
        packages: taken.going.clone(),
    };
    let held = claims::hold(cx, alone, &claim).map_err(ActionError::io)?;
    Ok(Taken {
        _claim: Some(held),
        ..taken
    })
}

pub(super) fn app_going(
    cx: &Context,
    app: &str,
    void: &VoidApp,
    others_known: &Result<(), String>,
) -> Result<Result<BTreeSet<String>, Vec<String>>, ActionError> {
    let alone = cx.home.apps_alone().map_err(ActionError::io)?;
    let itself = with_what_needs_it(void)?;
    let taken = set_of(cx, app, Some(&itself), &alone, others_known)?;
    if taken.going.contains(void.package()) {
        return Ok(Ok(taken.going));
    }
    needs(cx, app, &itself, &alone).map(Err)
}

pub(super) fn take_app(cx: &Context, app: &str, void: &VoidApp) -> Result<Result<Taken, Vec<String>>, ActionError> {
    let alone = cx.home.apps_alone().map_err(ActionError::io)?;
    let itself = with_what_needs_it(void)?;
    let taken = set_of(
        cx,
        app,
        Some(&itself),
        &alone,
        &journal::refuse_while_any_kept(&cx.home),
    )?;
    if !taken.going.contains(void.package()) {
        return needs(cx, app, &itself, &alone).map(Err);
    }
    hold(cx, app, &alone, taken).map(Ok)
}

fn with_what_needs_it(void: &VoidApp) -> Result<BTreeSet<String>, ActionError> {
    if !installed_versions()?.contains_key(void.package()) {
        return Ok(BTreeSet::from([void.package().to_string()]));
    }
    needing(void.package(), &void.packages, software::needed_by)
}

fn needing(
    itself: &str,
    packages: &[String],
    needed_by: impl Fn(&str) -> Result<Vec<String>, ActionError>,
) -> Result<BTreeSet<String>, ActionError> {
    let mut all = BTreeSet::new();
    let mut left = vec![itself.to_string()];
    while let Some(name) = left.pop() {
        if !all.contains(&name) {
            left.extend(needed_by(&name)?.into_iter().filter(|by| packages.contains(by)));
            all.insert(name);
        }
    }
    Ok(all)
}

fn needs(cx: &Context, app: &str, itself: &BTreeSet<String>, alone: &Dir) -> Result<Vec<String>, ActionError> {
    if !software::base_packages()?.is_disjoint(itself) {
        return Ok(vec![PART_OF_THE_SYSTEM.to_string()]);
    }
    let added = cx.home.added_packages_in(alone).map_err(ActionError::io)?;
    let others = others(cx, app, alone, &added).map_err(ActionError::corrupt_state)?;
    let named = others.iter().filter(|(_, named)| !named.is_disjoint(itself));
    if let Some((other, _)) = named.clone().find(|(other, _)| other == app) {
        return Err(ActionError::conflict(format!(
            "{} is being installed. Try again when it is done.",
            label(cx, other)
        )));
    }
    let mut by: Vec<String> = named.map(|(other, _)| label(cx, other)).collect();
    let mut packages = BTreeSet::new();
    for package in itself {
        packages.extend(software::needed_by(package)?);
    }
    by.extend(packages.difference(itself).cloned());
    Ok(by)
}

fn set_of(
    cx: &Context,
    app: &str,
    itself: Option<&BTreeSet<String>>,
    alone: &Dir,
    others_known: &Result<(), String>,
) -> Result<Taken, ActionError> {
    let mut added = cx.home.added_packages_in(alone).map_err(ActionError::io)?;
    let mut own = added.remove(app).unwrap_or_default();
    own.extend(itself.into_iter().flatten().cloned());
    if own.is_empty() {
        return Ok(Taken::default());
    }
    if itself.is_none() {
        cx.places.find(app).map_err(ActionError::corrupt_state)?;
    }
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

fn forget(cx: &Context, app: &str, gone: &BTreeSet<String>) -> Result<Vec<(String, Vec<String>)>, String> {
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

pub(super) fn forget_and_say(cx: &Context, app: &str, gone: &BTreeSet<String>, out: &Output<'_>) {
    match forget(cx, app, gone) {
        Ok(lacking) => {
            for (other, packages) in lacking {
                out.err_line(&format!(
                    "crowbar vendor-apps: {0} needs {1}{LOST_A_PACKAGE} {app}. Install {0} again to have it back.",
                    label(cx, &other),
                    packages.join(", ")
                ));
            }
        }
        Err(e) => out.err_line(&format!("crowbar vendor-apps: {e}")),
    }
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

        #[test]
        fn an_app_goes_with_those_of_its_packages_that_need_it_unless_a_package_that_is_not_its_own_needs_one(
            packages in some(6),
            needs in prop::collection::btree_map("p[0-9]", some(3), 0..10),
        ) {
            let itself = "p0".to_string();
            let packages: Vec<String> = packages.into_iter().chain([itself.clone()]).collect();
            let needed_by = |package: &str| {
                let by = needs.iter().filter(|(_, needed)| needed.contains(package));
                Ok(by.map(|(name, _)| name.clone()).collect::<Vec<_>>())
            };
            let own = needing(&itself, &packages, needed_by).unwrap();
            prop_assert!(own.contains(&itself) && own.iter().all(|name| packages.contains(name)));
            for package in &packages {
                let needs_one = needs.get(package).is_some_and(|needed| !needed.is_disjoint(&own));
                prop_assert_eq!(own.contains(package), *package == itself || needs_one);
            }
            let there = needs.keys().cloned().chain(packages).collect();
            let goes = going(own.clone(), &there, &BTreeSet::new(), &[], needed_by).unwrap();
            let is_held = needs.iter().any(|(name, needed)| !own.contains(name) && !needed.is_disjoint(&own));
            prop_assert_eq!(goes.contains(&itself), !is_held);
        }
    }
}
