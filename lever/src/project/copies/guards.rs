use super::super::entries::Ignores;
use super::rules::{Found, Within, find};
use super::{CopyExclusion, File, Path, PathBuf, Progress, Result};
use rustix::fs::Dir;
use serde_json::Value;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Component;

const MAX_NAME: usize = 255;

/// Every text in `value`, at any depth, without the names of its fields.
pub fn texts_in(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(items) => items.iter().flat_map(texts_in).collect(),
        Value::Object(fields) => fields.values().flat_map(texts_in).collect(),
        _ => Vec::new(),
    }
}

pub(super) fn paths_in(command: &str) -> BTreeSet<PathBuf> {
    let between = |c: char| c.is_whitespace() || c.is_control() || "\"'`\\;&|()<>=${}[],:".contains(c);
    let mut paths = BTreeSet::new();
    for word in command.split(between) {
        let mut parts = Path::new(word).components();
        while !parts.as_path().as_os_str().is_empty() {
            let path = parts.as_path();
            let is_name = |part| matches!(part, Component::Normal(name) if name.len() <= MAX_NAME);
            if path.components().all(is_name) {
                paths.insert(path.to_owned());
            }
            parts.next();
        }
    }
    paths
}

pub(super) struct Taken {
    pub(super) path: PathBuf,
    pub(super) left_out: Option<CopyExclusion>,
}

pub(super) fn taken(root: &File, names: &BTreeSet<PathBuf>, progress: &mut Progress<'_>) -> Result<Vec<Taken>> {
    let mut ignores = Ignores::default();
    if let Some(rules) = &progress.info_exclude
        && progress.knows_tracked
    {
        ignores.add(Path::new(""), rules)?;
    }
    let mut walk = Walk {
        ignores,
        progress,
        found: Vec::new(),
    };
    for name in names {
        let parts: Vec<_> = name.iter().collect();
        walk.folder(root, Path::new(""), &parts, None)?;
    }
    Ok(walk.found)
}

struct Walk<'w, 'p> {
    ignores: Ignores,
    progress: &'w mut Progress<'p>,
    found: Vec<Taken>,
}

impl Walk<'_, '_> {
    fn folder(&mut self, dir: &File, at: &Path, only: &[&OsStr], hidden: Option<CopyExclusion>) -> Result<()> {
        let within = Within {
            device: dir.metadata()?.dev(),
            hidden,
        };
        let previous = self.ignores.stack.len();
        if self.progress.knows_tracked {
            self.ignores.read(dir, at)?;
        }
        let (names, below) = match only.split_first() {
            Some((name, below)) => (BTreeSet::from([(*name).to_owned()]), below),
            None => (names_in(dir)?, only),
        };
        for name in names {
            let path = at.join(name);
            self.progress.visit(&path)?;
            match find(self.progress, &self.ignores, dir, &path, within)? {
                Found::Gone => {}
                Found::Named(why) | Found::Unusable(why) => self.found.push(Taken {
                    path,
                    left_out: Some(why),
                }),
                Found::Folder(child, hidden) => self.folder(&child, &path, below, hidden)?,
                Found::File(..) => self.found.push(Taken { path, left_out: None }),
            }
        }
        self.ignores.stack.truncate(previous);
        Ok(())
    }
}

pub(super) fn names_in(dir: &File) -> Result<BTreeSet<OsString>> {
    let mut names = BTreeSet::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name != "." && name != ".." {
            names.insert(name.to_owned());
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig { failure_persistence: None, ..Default::default() })]

        #[test]
        fn a_file_that_a_command_names_is_found_however_the_command_writes_its_folder(
            parts in proptest::collection::vec("[a-z\u{e9}._-]{0,8}[a-z]", 1..4),
            form in 0..9usize,
            tail in "( [ -~]{0,12}|[;&|)\"'].{0,8})?",
        ) {
            let file = parts.join("/");
            let before = [
                "", "./", "sh $CLAUDE_PROJECT_DIR/", "\"$CLAUDE_PROJECT_DIR\"/", "\"${CLAUDE_PROJECT_DIR:-.}/", "cd /home/person/proj && ./",
                "exec $(git rev-parse --show-toplevel)/", "RULES=~/proj/", "bash -c '../proj/",
            ][form];
            let command = format!("{before}{file}{tail}");
            proptest::prop_assert!(paths_in(&command).contains(Path::new(&file)), "{}", command);
        }
    }

    #[test]
    fn a_command_names_no_path_that_leaves_the_folder_or_that_no_file_can_have() {
        let long = "x".repeat(MAX_NAME + 1);
        let command = format!("a/../../b /etc/c {long}/d . .. / \0 e\0f");
        let found: Vec<_> = paths_in(&command).into_iter().collect();
        assert_eq!(found, ["b", "c", "d", "e", "etc/c", "f"].map(PathBuf::from));
    }
}
