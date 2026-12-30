use super::{CHANGED, DefinitionPath, MISSING, Result, checkout, history, refused, validate};
use crowbar_protocol::lever::{HomeSelection, UpdateProject};
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) type SharedFiles = BTreeMap<DefinitionPath, Option<String>>;

pub(crate) fn checked_text(path: &DefinitionPath, text: &str) -> Result<()> {
    validate(path, text)?;
    public_text(text)
}

fn public_text(text: &str) -> Result<()> {
    if text
        .chars()
        .any(|c| UpdateProject::unsafe_character(c) && !matches!(c, '\n' | '\r' | '\t'))
        || crate::credentials::in_definition(text)
    {
        return Err(refused("Keep credentials and hidden text out of shared definitions."));
    }
    Ok(())
}

pub(crate) fn selected(home: &Path, selection: &HomeSelection) -> Result<SharedFiles> {
    if !selection.valid() {
        return Err(refused("Choose distinct definitions at one saved revision."));
    }
    let repo = checkout::open(home, false)?.ok_or_else(|| refused(MISSING))?;
    let head = history::head(&repo)?.ok_or_else(|| refused(MISSING))?;
    if head.id().to_string() != selection.revision {
        return Err(refused(CHANGED));
    }
    let catalog = history::catalog(Some(&head))?;
    let mut files = BTreeMap::new();
    for entry in &selection.definitions {
        let path = &entry.path;
        if crate::credentials::in_definition(&path.to_string()) {
            return Err(refused("Choose a definition without credentials in its name."));
        }
        let text = match (&entry.removed_at, catalog.get(path)) {
            (None, Some(id)) => {
                let text = history::read_blob(&repo, path, *id)?;
                public_text(&text)?;
                Some(text)
            }
            (Some(at), None) => {
                let removal = history::revision(&repo, Some(&head), Some(at))?;
                if history::entry(&removal, path)?.is_some()
                    || removal.parent_count() == 0
                    || history::entry(&removal.parent(0)?, path)?.is_none()
                {
                    return Err(refused(CHANGED));
                }
                None
            }
            _ => return Err(refused(CHANGED)),
        };
        files.insert(path.clone(), text);
    }
    Ok(files)
}

pub(crate) fn current(home: &Path, revision: &str) -> bool {
    let Ok(Some(repo)) = checkout::open(home, false) else {
        return false;
    };
    matches!(history::head(&repo), Ok(Some(head)) if head.id().to_string() == revision)
}

pub(crate) fn local(home: &Path, path: &DefinitionPath) -> Result<(Option<String>, Option<String>)> {
    let Some(repo) = checkout::open(home, false)? else {
        return Ok((None, None));
    };
    let head = history::head(&repo)?;
    let catalog = history::catalog(head.as_ref())?;
    let text = catalog
        .get(path)
        .map(|id| history::read_blob(&repo, path, *id))
        .transpose()?;
    Ok((head.map(|head| head.id().to_string()), text))
}
