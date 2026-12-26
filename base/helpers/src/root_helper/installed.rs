use super::clean_up::Tools;
use crowbar_ipc::package_use::{split_package, without_version};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Installed {
    names: BTreeSet<String>,
    set_up: BTreeSet<String>,
    providers: BTreeMap<String, BTreeSet<String>>,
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
        Ok(Self {
            names: named(&|_| true),
            set_up: named(&|line| line.starts_with("ii ")),
            providers,
        })
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub(super) fn not_set_up<'a>(&self, asked: &'a [String]) -> Vec<&'a str> {
        let is_set_up = |package: &str| !self.packages_behind(package).is_disjoint(&self.set_up);
        let asked = asked.iter().map(String::as_str);
        asked.filter(|package| !is_set_up(package)).collect()
    }

    pub(super) fn half_installed(&self, asked: &[String]) -> BTreeSet<String> {
        let left = self.not_set_up(asked).into_iter();
        left.flat_map(|package| self.packages_behind(package)).collect()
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
