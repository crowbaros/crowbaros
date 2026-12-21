use super::{
    Commit, DefinitionPath, MAX_DEFINITION_BYTES, MAX_DEFINITIONS, MISSING, Oid, Repository, Result, invalid, refused,
    validate,
};
use crowbar_protocol::lever::{AgentHomeReply as Answer, DefinitionChange, DefinitionVersion, is_definition_revision};
use git2::{ErrorCode, Index, ObjectType};
use std::collections::BTreeMap;
use std::path::Path;

const BAD_REVISION: &str = "Choose a full commit ID from this definition's history.";

pub(super) fn head(repo: &Repository) -> Result<Option<Commit<'_>>> {
    match repo.head() {
        Ok(reference) => Ok(Some(reference.peel_to_commit()?)),
        Err(error) if error.code() == ErrorCode::UnbornBranch => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn revision<'a>(repo: &'a Repository, head: Option<&Commit<'_>>, at: Option<&str>) -> Result<Commit<'a>> {
    let tip = head.ok_or_else(|| refused(MISSING))?.id();
    let Some(at) = at else {
        return Ok(repo.find_commit(tip)?);
    };
    if !is_definition_revision(at) {
        return Err(invalid(BAD_REVISION));
    }
    let id = Oid::from_str(at)?;
    if id != tip && !repo.graph_descendant_of(tip, id).unwrap_or(false) {
        return Err(refused(BAD_REVISION));
    }
    repo.find_commit(id).map_err(|_| refused(BAD_REVISION))
}

pub(super) fn catalog(head: Option<&Commit<'_>>) -> Result<BTreeMap<DefinitionPath, Oid>> {
    let mut entries = BTreeMap::new();
    let Some(head) = head else {
        return Ok(entries);
    };
    let mut index = Index::new()?;
    index.read_tree(&head.tree()?)?;
    if index.len() > MAX_DEFINITIONS {
        return Err(refused("The Agent's home can hold up to 4,096 definitions."));
    }
    for entry in index.iter() {
        let Some(path) = String::from_utf8(entry.path)
            .ok()
            .and_then(|raw| DefinitionPath::try_from(raw).ok())
            .filter(|_| entry.mode == 0o100644)
        else {
            return Err(refused(
                "The Agent's home contains a tracked file outside its definition format. Check the Git tree.",
            ));
        };
        entries.insert(path, entry.id);
    }
    Ok(entries)
}

pub(super) fn entry(commit: &Commit<'_>, path: &DefinitionPath) -> Result<Option<Oid>> {
    match commit.tree()?.get_path(Path::new(&path.to_string())) {
        Ok(item) if item.filemode_raw() == 0o100644 => Ok(Some(item.id())),
        Ok(_) => Err(refused("A definition must be a regular Markdown file.")),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn read(repo: &Repository, commit: &Commit<'_>, path: &DefinitionPath) -> Result<String> {
    let id = entry(commit, path)?.ok_or_else(|| refused(MISSING))?;
    read_blob(repo, path, id)
}

pub(super) fn read_blob(repo: &Repository, path: &DefinitionPath, id: Oid) -> Result<String> {
    let (size, kind) = repo.odb()?.read_header(id)?;
    if size > MAX_DEFINITION_BYTES || kind != ObjectType::Blob {
        return Err(refused("Choose a saved Markdown definition of up to 64 KiB."));
    }
    let blob = repo.find_blob(id)?;
    let text = std::str::from_utf8(blob.content()).map_err(|_| refused("Use UTF-8 for the definition."))?;
    validate(path, text).map_err(|error| refused(error.message))?;
    Ok(text.to_owned())
}

pub(super) fn versions(
    repo: Option<&Repository>,
    head: Option<Commit<'_>>,
    path: &DefinitionPath,
    before: Option<&str>,
) -> Result<Answer> {
    let mut next = match before {
        Some(id) => {
            let repo = repo.ok_or_else(|| refused(BAD_REVISION))?;
            first_parent(&revision(repo, head.as_ref(), Some(id))?)?
        }
        None => head,
    };
    let mut versions = Vec::new();
    let mut cursor = None;
    for _ in 0..256 {
        let Some(commit) = next.take() else {
            break;
        };
        next = first_parent(&commit)?;
        let current = entry(&commit, path)?;
        let previous = next.as_ref().map(|parent| entry(parent, path)).transpose()?.flatten();
        cursor = next.as_ref().map(|_| commit.id().to_string());
        if current != previous {
            let change = match (previous, current) {
                (_, None) => DefinitionChange::Removed,
                (None, Some(_)) => DefinitionChange::Created,
                (Some(_), Some(_)) => DefinitionChange::Edited,
            };
            versions.push(DefinitionVersion {
                revision: commit.id().to_string(),
                time: commit.time().seconds(),
                change,
            });
        }
    }
    Ok(Answer::History {
        versions,
        before: cursor,
    })
}

fn first_parent<'a>(commit: &Commit<'a>) -> Result<Option<Commit<'a>>> {
    Ok((commit.parent_count() > 0).then(|| commit.parent(0)).transpose()?)
}
