use super::super::{CopyExclusion, Path, Progress, Result, Written, text};
use super::source::{GitSource, OWN_RULES};
use super::{MAX_BLOB, entry};
use crate::project::entries::IGNORE_BYTES;
use git2::{AttrCheckFlags, AttrValue, Index, Oid, Repository, Signature};
use std::collections::BTreeMap;
use std::fs;

const MAX_START: u64 = 256 * 1024 * 1024;
const MAX_RULES: usize = 2000;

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
            let value = repository.get_attr(path, name, AttrCheckFlags::FILE_THEN_INDEX)?;
            match AttrValue::from_string(value) {
                AttrValue::Unspecified | AttrValue::False | AttrValue::String("auto") => {}
                _ => return Ok(true),
            }
        }
        Ok(false)
    }
}

pub(super) fn keep_rules(repository: &Repository, source: &GitSource) -> Result<()> {
    let info = repository.path().join("info");
    fs::create_dir_all(&info)?;
    fs::write(info.join("exclude"), source.exclude()?.unwrap_or_default())?;
    if let Some(rules) = source.attributes() {
        fs::write(info.join("attributes"), rules)?;
    }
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
    rules.push_str(start);
    let room = (IGNORE_BYTES as usize).saturating_sub(end.len());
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
) -> Result<()> {
    let Some(folder) = repository.workdir() else {
        return Err(super::failure("Missing Git working folder."));
    };
    let mut start = Index::new()?;
    let mut add = |file: &Written, id: Oid| {
        let mode = if file.executable { 0o100755 } else { 0o100644 };
        start.add(&entry(&file.path, id, mode))
    };
    let mut written = std::mem::take(&mut progress.written);
    written.sort_by(|a, b| (a.bytes, &a.path).cmp(&(b.bytes, &b.path)));
    let mut left = MAX_START;
    let mut hidden = Vec::new();
    for file in &written {
        progress.check()?;
        let indexed = index.get_path(&file.path, 0).map(|item| item.id);
        if indexed.is_none() && progress.is_setting(&file.path) && repository.is_path_ignored(&file.path)? {
            continue;
        }
        let converted = match file.known.and_then(|id| crlf.get(&id)) {
            Some(ends) => ends.may_change(repository, &file.path)?,
            None => false,
        };
        let id = match file.known {
            Some(_) if converted => repository.blob_path(&folder.join(&file.path))?,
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
    let parent = tip.map(|id| repository.find_commit(id)).transpose()?;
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
    Ok(())
}
