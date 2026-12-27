use super::super::{CopyExclusion, excluded_name, filtered_details};
use super::{MAX_ENTRIES, ObjectType, Oid, Path, Repository, Result, check, invalid, path_for, source};
use std::io::Write;

impl Repository {
    fn filtered_tree(&self, id: Oid, path: &Path, exclude: &[String], left: &mut usize) -> Result<Option<Oid>> {
        let tree = self.tree_at(id, path)?;
        let mut bytes = Vec::new();
        for entry in &tree {
            check(self.until)?;
            *left = left.checked_sub(1).ok_or_else(invalid)?;
            let name = entry.name_bytes();
            let child = path.join(path_for(name)?);
            if excluded_name(&child) == Some(CopyExclusion::GitMetadata)
                || exclude.iter().any(|p| child == Path::new(p))
            {
                continue;
            }
            let mode = entry.filemode_raw();
            let kept = match mode {
                0o100644 | 0o100755 => entry.id(),
                0o040000 => {
                    let Some(subtree) = self.filtered_tree(entry.id(), &child, exclude, left)? else {
                        continue;
                    };
                    subtree
                }
                0o120000 | 0o160000 => continue,
                _ => return Err(invalid()),
            };
            write!(bytes, "{mode:o} ")?;
            bytes.extend_from_slice(name);
            bytes.push(0);
            bytes.extend_from_slice(kept.as_bytes());
        }
        if bytes.is_empty() && !path.as_os_str().is_empty() {
            return Ok(None);
        }
        Ok(Some(Oid::hash_object(ObjectType::Tree, &bytes)?))
    }

    pub(super) fn filtered_from(&self, id: Oid, source: &Self, exclude: &[String]) -> Result<Option<Oid>> {
        check(self.until)?;
        let _pin = self.objects.pin(id)?;
        let repo = &self.objects.repository;
        let candidate = repo.find_commit(id)?;
        let Some(original) = candidate
            .message_raw()
            .ok()
            .and_then(|s| s.strip_prefix("Project copy of "))
            .and_then(|s| s.strip_suffix(" with exclusions"))
            .and_then(|s| source::oid(s).ok())
        else {
            return Ok(None);
        };
        if candidate.parent_count() != 0 || !source.objects.has_commit(original)? {
            return Ok(None);
        }
        let _source = source.objects.pin(original)?;
        if source.kind(original)? != ObjectType::Commit {
            return Err(invalid());
        }
        let commit = source.objects.repository.find_commit(original)?;
        let root = Path::new("");
        let tree = candidate.tree_id();
        if tree == commit.tree_id()
            || source.filtered_tree(commit.tree_id(), root, exclude, &mut { MAX_ENTRIES })? != Some(tree)
        {
            return Ok(None);
        }
        let (author, message) = filtered_details(&commit)?;
        let _tree = self.objects.pin(tree)?;
        if self.kind(tree)? != ObjectType::Tree {
            return Err(invalid());
        }
        let bytes = repo.commit_create_buffer(&author, &author, &message, &repo.find_tree(tree)?, &[])?;
        Ok((Oid::hash_object(ObjectType::Commit, &bytes)? == id).then_some(original))
    }
}
