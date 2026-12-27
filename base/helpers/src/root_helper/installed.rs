use super::clean_up::Tools;
use crowbar_ipc::package_use::{split_package, without_version};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Installed {
    names: BTreeSet<String>,
    set_up: BTreeSet<String>,
    providers: BTreeMap<String, BTreeSet<String>>,
    half_removed: BTreeSet<String>,
    dependencies: BTreeMap<String, BTreeSet<String>>,
}

impl Installed {
    pub(super) fn read(tools: &dyn Tools) -> Result<Self, String> {
        let listed = tools.query(&["-l"])?.unwrap_or_default();
        let provided = tools.query(&["-s", "", "-p", "provides"])?.unwrap_or_default();
        let mut providers = BTreeMap::<_, BTreeSet<_>>::new();
        for (package, name) in provided.lines().filter_map(|line| line.split_once(": ")) {
            if let (Some((package, _)), Some((name, _))) = (split_package(package), split_package(name.trim())) {
                providers.entry(name.into()).or_default().insert(package.into());
            }
        }
        let named = |is_listed: &dyn Fn(&str) -> bool| {
            let rows = listed.lines().filter(|line| is_listed(line));
            rows.filter_map(|line| split_package(line.split_whitespace().nth(1)?))
                .map(|(name, _)| name.to_string())
                .collect()
        };
        let mut installed = Self {
            names: named(&|_| true),
            set_up: named(&|line| line.starts_with("ii ")),
            half_removed: named(&|line| line.starts_with("hr ")),
            providers,
            dependencies: BTreeMap::new(),
        };
        if installed.names.len() > installed.set_up.len() + 1 {
            let rows = tools.query(&["-s", "", "-p", "run_depends"])?.unwrap_or_default();
            installed.read_dependencies(&rows);
        }
        Ok(installed)
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub(super) fn not_set_up<'a>(&self, asked: &'a [String]) -> Vec<&'a str> {
        let is_set_up = |package: &str| !self.packages_behind(package).is_disjoint(&self.set_up);
        let asked = asked.iter().map(String::as_str);
        asked.filter(|package| !is_set_up(package)).collect()
    }

    fn read_dependencies(&mut self, rows: &str) {
        for (package, needs) in rows.lines().filter_map(|line| line.split_once(": ")) {
            let Some((package, _)) = split_package(package) else {
                continue;
            };
            if self.set_up.contains(package) {
                continue;
            }
            let name = needs.split_once(['<', '>', '=']).map_or(needs, |(name, _)| name);
            let required = self.packages_behind(name);
            if !required.is_empty() && required.is_disjoint(&self.set_up) {
                self.dependencies.entry(package.into()).or_default().extend(required);
            }
        }
    }

    pub(super) fn half_installed(&self, asked: &[String]) -> Result<Vec<String>, String> {
        let left = self.not_set_up(asked).into_iter();
        let names: BTreeSet<_> = left.flat_map(|package| self.packages_behind(package)).collect();
        let mut pending: Vec<_> = names.into_iter().rev().map(|name| (name, false)).collect();
        let mut seen = BTreeSet::new();
        let mut ordered = Vec::new();
        while let Some((name, visited)) = pending.pop() {
            if self.half_removed.contains(&name) {
                return Err(format!(
                    "{name} was only partly removed. Remove {name} first, then try again."
                ));
            }
            if visited {
                ordered.push(name);
            } else if seen.insert(name.clone()) {
                let required = self.dependencies.get(&name);
                pending.push((name, true));
                if let Some(required) = required {
                    pending.extend(required.iter().rev().map(|name| (name.clone(), false)));
                }
            }
        }
        Ok(ordered)
    }

    pub(super) fn packages_behind(&self, asked: &str) -> BTreeSet<String> {
        let found = self.named(asked);
        match without_version(asked) {
            Some(name) if found.is_empty() => self.named(name),
            _ => found,
        }
    }

    fn named(&self, name: &str) -> BTreeSet<String> {
        if self.names.contains(name) {
            return BTreeSet::from([name.to_string()]);
        }
        self.providers.get(name).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn every_unfinished_dependency_precedes_its_users_and_nothing_else_is_configured(
            edges in any::<[u8; 8]>(), asked in any::<u8>(), ready in any::<u8>(),
        ) {
            let name = |i: usize| format!("pkg{i}");
            let named = |mask: u8| (0..8).filter(move |i| mask & (1 << i) != 0).map(name);
            let mut installed = Installed {
                names: named(u8::MAX).collect(),
                set_up: named(ready).collect(),
                ..Installed::default()
            };
            let mut required = asked & !ready;
            for (i, mask) in edges.into_iter().enumerate() {
                let later = mask & !((1u16 << (i + 1)) - 1) as u8;
                for other in named(later) {
                    installed.read_dependencies(&format!("{}-1_1: {other}>=0", name(i)));
                }
                if required & (1 << i) != 0 {
                    required |= later & !ready;
                }
            }
            let order = installed.half_installed(&named(asked).collect::<Vec<_>>()).unwrap();
            prop_assert_eq!(order.len(), named(required).count());
            prop_assert_eq!(order.iter().cloned().collect::<BTreeSet<_>>(), named(required).collect());
            for (i, mask) in edges.into_iter().enumerate() {
                if let Some(at) = order.iter().position(|p| *p == name(i)) {
                    for j in i + 1..8 {
                        if mask & !ready & (1 << j) != 0 {
                            prop_assert!(order[..at].contains(&name(j)));
                        }
                    }
                }
            }
        }
    }
}
