use super::clean_up::Tools;
use crowbar_ipc::package_use::split_package;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Installed {
    names: BTreeSet<String>,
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
        Ok(Self {
            names: listed
                .lines()
                .filter_map(|line| split_package(line.split_whitespace().nth(1)?))
                .map(|(name, _)| name.into())
                .collect(),
            providers,
        })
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

fn without_version(asked: &str) -> Option<&str> {
    let (name, version) = split_package(asked)?;
    let (version, revision) = version.rsplit_once('_')?;
    let is_version = !version.is_empty() && !revision.is_empty() && revision.bytes().all(|b| b.is_ascii_digit());
    is_version.then_some(name)
}
