use super::super::{CopyExclusion, CopyStart, Path, Progress, Result, Written, text};
use super::source::{GitSource, OWN_RULES};
use super::{MAX_BLOB, entry};
use crate::project::entries::IGNORE_BYTES;
use git2::{AttrCheckFlags, AttrValue, Config, Index, Oid, Repository, Signature};
use std::collections::BTreeMap;
use std::fs;

const MAX_START: u64 = 256 * 1024 * 1024;
const MAX_RULES: usize = 2000;
const FILES_AS_COMMITTED: &str = "* !working-tree-encoding\n";

pub(super) struct LineEnds {
    has_nul: bool,
}

impl LineEnds {
    pub(super) fn of(data: &[u8]) -> Option<Self> {
        let crlf = data
            .iter()
            .enumerate()
            .any(|(i, byte)| *byte == b'\r' && data.get(i + 1) == Some(&b'\n'));
        crlf.then(|| Self {
            has_nul: data.contains(&0),
        })
    }

    fn may_change(&self, repository: &Repository, path: &Path) -> Result<bool> {
        if !self.has_nul {
            return Ok(true);
        }
        for name in ["text", "crlf", "eol"] {
            match attribute(repository, path, name)? {
                AttrValue::Unspecified | AttrValue::False | AttrValue::String("auto") => {}
                _ => return Ok(true),
            }
        }
        Ok(false)
    }
}

fn attribute<'a>(repository: &'a Repository, path: &Path, name: &str) -> Result<AttrValue<'a>> {
    let value = repository.get_attr(path, name, AttrCheckFlags::FILE_THEN_INDEX)?;
    Ok(AttrValue::from_string(value))
}

fn converts(config: &Config, filter: &str) -> bool {
    ["clean", "process"].iter().any(|way| {
        config
            .get_string(&format!("filter.{filter}.{way}"))
            .is_ok_and(|command| !command.is_empty())
    })
}

struct Converted<'a> {
    repository: &'a Repository,
    config: Config,
    crlf: &'a BTreeMap<Oid, LineEnds>,
}

impl Converted<'_> {
    fn differs(&self, path: &Path, known: Oid) -> Result<bool> {
        if let AttrValue::String(filter) = attribute(self.repository, path, "filter")? {
            return Ok(!converts(&self.config, filter));
        }
        if matches!(attribute(self.repository, path, "ident")?, AttrValue::True) {
            return Ok(true);
        }
        self.crlf
            .get(&known)
            .map_or(Ok(false), |ends| ends.may_change(self.repository, path))
    }
}

pub(super) fn keep_rules(repository: &Repository, source: &GitSource, start: &CopyStart) -> Result<()> {
    let info = repository.path().join("info");
    fs::create_dir_all(&info)?;
    fs::write(info.join("exclude"), source.exclude()?.unwrap_or_default())?;
    let mut attributes = source.attributes().unwrap_or_default();
    if *start != CopyStart::Current && !attributes.ends_with(FILES_AS_COMMITTED) {
        attributes.push('\n');
        attributes.push_str(FILES_AS_COMMITTED);
    }
    fs::write(info.join("attributes"), attributes)?;
    let mut config = repository.config()?;
    config.set_str("core.safecrlf", "false")?;
    for (name, value) in source.line_endings() {
        config.set_str(name, &value)?;
    }
    Ok(())
}

fn rule(path: &Path) -> Option<String> {
    let path = path.to_str().filter(|path| text(path, 2048))?;
    let mut rule = String::from("/");
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ' ') {
            rule.push('\\');
        }
        rule.push(c);
    }
    rule.push('\n');
    Some(rule)
}

fn hide(repository: &Repository, files: &[&Path]) -> Result<()> {
    let exclude = repository.path().join("info/exclude");
    let mut rules = fs::read_to_string(&exclude)?;
    if !rules.is_empty() && !rules.ends_with('\n') {
        rules.push('\n');
    }
    let (start, end) = OWN_RULES;
    let room = (IGNORE_BYTES as usize).saturating_sub(end.len());
    if rules.len() + start.len() > room {
        return Ok(());
    }
    rules.push_str(start);
    for rule in files.iter().filter_map(|path| rule(path)).take(MAX_RULES) {
        if rules.len() + rule.len() <= room {
            rules.push_str(&rule);
        }
    }
    rules.push_str(end);
    fs::write(exclude, rules)?;
    Ok(())
}

pub(super) fn save(
    repository: &Repository,
    index: &Index,
    crlf: &BTreeMap<Oid, LineEnds>,
    tip: Option<Oid>,
    progress: &mut Progress<'_>,
) -> Result<Oid> {
    let Some(folder) = repository.workdir() else {
        return Err(super::failure("Missing Git working folder."));
    };
    let mut start = Index::new()?;
    let ignores_modes = progress.ignores_modes;
    let mut add = |file: &Written, id: Oid| {
        let indexed = || index.get_path(&file.path, 0).is_some_and(|item| item.mode == 0o100755);
        let executable = if ignores_modes { indexed() } else { file.executable };
        let mode = if executable { 0o100755 } else { 0o100644 };
        start.add(&entry(&file.path, id, mode))
    };
    let mut written = std::mem::take(&mut progress.written);
    written.sort_by(|a, b| (a.bytes, &a.path).cmp(&(b.bytes, &b.path)));
    let converted = Converted {
        repository,
        config: repository.config()?.snapshot()?,
        crlf,
    };
    let parent = tip.map(|id| repository.find_commit(id)).transpose()?;
    let committed = parent.as_ref().map(git2::Commit::tree).transpose()?;
    let is_committed = |path| committed.as_ref().is_some_and(|tree| tree.get_path(path).is_ok());
    let mut left = MAX_START;
    let mut hidden = Vec::new();
    for file in &written {
        progress.check()?;
        let indexed = index.get_path(&file.path, 0).map(|item| item.id);
        let is_kept = progress.kept.contains(&file.path) && !is_committed(&file.path);
        if indexed.is_none() && is_kept && repository.is_path_ignored(&file.path)? {
            continue;
        }
        let id = match file.known {
            Some(id) if converted.differs(&file.path, id)? => repository.blob_path(&folder.join(&file.path))?,
            Some(id) => id,
            None if file.bytes <= left.min(MAX_BLOB as u64) => {
                left -= file.bytes;
                repository.blob_path(&folder.join(&file.path))?
            }
            None => {
                progress.skip(&file.path, CopyExclusion::Uncompared);
                let Some(id) = indexed else {
                    hidden.push(file.path.as_path());
                    continue;
                };
                id
            }
        };
        add(file, id)?;
    }
    if !hidden.is_empty() {
        hide(repository, &hidden)?;
    }
    let tree = repository.find_tree(start.write_tree_to(repository)?)?;
    let commit = match &parent {
        Some(parent) if parent.tree_id() == tree.id() => parent.id(),
        _ => {
            let author = Signature::now("Lever", "lever@example.org")?;
            let parents: Vec<_> = parent.iter().collect();
            repository.commit(
                None,
                &author,
                &author,
                "The files this copy started with",
                &tree,
                &parents,
            )?
        }
    };
    repository.reference("refs/lever-start", commit, false, "start of the copy")?;
    Ok(commit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_converts_only_with_a_command_that_git_runs_when_it_adds_a_file() {
        let path = std::env::temp_dir().join(format!("lever-filters-{}", crate::sys::random_hex(8)));
        let config = r#"
            [filter "clean"]
                clean = tidy
            [filter "process"]
                process = tidy
            [filter "of.two"]
                clean =
                process = tidy
            [filter "empty"]
                clean =
            [filter "smudge"]
                smudge = tidy
                required = true
        "#;
        fs::write(&path, config).unwrap();
        let config = Config::open(&path).unwrap();
        fs::remove_file(&path).unwrap();
        for name in ["clean", "process", "of.two"] {
            assert!(converts(&config, name), "{name}");
        }
        for name in ["empty", "smudge", "missing", "Clean", ""] {
            assert!(!converts(&config, name), "{name}");
        }
    }
}
