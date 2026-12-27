use super::*;
use crate::project::recovery::keep::Point;
use crowbar_protocol::lever::{CopyExclusion, CopyStart};
use std::time::{Duration, Instant};

pub(super) fn start(book: &mut Book, source: &Source) -> Result<(Point, Option<String>)> {
    let copy = &source.copy;
    if copy.git.as_ref().is_none_or(|git| git.previous_revision.is_none())
        && let Some(turn) = &source.first_turn
        && let Some(point) = book.point(turn)?
        && point.scope == scope(&copy.working)
        && point.parent.is_none()
        && !point.partial
    {
        return Ok((
            point,
            Some("Compared with the first turn’s starting files. Earlier changes are outside this comparison.".into()),
        ));
    }
    let git = copy.git.as_ref().ok_or_else(|| lost(NO_START))?;
    if copy
        .exclusions
        .iter()
        .any(|item| item.reason == CopyExclusion::Uncompared)
    {
        return Err(lost(NO_START));
    }
    let revision = git
        .start_revision
        .as_ref()
        .or_else(|| {
            if copy.start != CopyStart::Current || !copy.from.is_empty() {
                git.base_revision.as_ref()
            } else {
                None
            }
        })
        .ok_or_else(|| lost(NO_START))?;
    let key = format!("{}:git", start_id(copy));
    if book.point(&key)?.is_none() {
        let mut snapshot = history::Snapshot::default();
        let mut large = history::Large::new();
        let until = Instant::now() + Duration::from_secs(3);
        copies::read_start(copy, revision, until, |path, executable, bytes| {
            let digest = Sha256::digest(bytes).into();
            snapshot
                .modes
                .insert(path.clone(), if executable { 0o700 } else { 0o600 });
            snapshot.files.insert(path, history::Contents::Digest(digest));
            large.entry(digest).or_insert_with(|| bytes.to_vec());
        })
        .map_err(|_| lost(NO_START))?;
        copies::verify_launch(copy)?;
        book.save_start(&Start {
            point: key.clone(),
            project: copy.project.clone(),
            at: copy.created_at,
            scope: scope(&copy.working),
            snapshot: Arc::new(snapshot),
            large,
        })?;
    }
    let saved = book.point(&key)?.ok_or_else(|| lost(NO_START))?;
    Ok((
        saved,
        Some(format!("Compared with the recorded Git starting revision {revision}.")),
    ))
}
