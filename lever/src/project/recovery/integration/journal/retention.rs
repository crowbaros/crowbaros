use super::*;
use crate::project::recovery::keep::Change;
use compare::CopyEdits;
use rusqlite::Transaction;
use std::sync::MutexGuard;

pub(crate) struct Application {
    pub(crate) project: String,
    pub(crate) copy: String,
    pub(crate) at: i64,
    point: String,
}

fn complete(receipt: &IntegrationReceipt, source: &Source, edits: &CopyEdits) -> bool {
    let mut selected = receipt.selected.iter().filter(|edit| edit.copy == source.copy.id);
    receipt.state == IntegrationState::Applied
        && receipt.left.is_empty()
        && receipt.restored.is_empty()
        && receipt.destination == source.copy.source
        && receipt.project == source.copy.project
        && !edits.pending
        && edits.remaining.is_empty()
        && edits.turn_watermark == Some(source.turn_watermark)
        && (1..=MAX_SELECTED).contains(&edits.contributed.len())
        && selected.clone().count() == edits.contributed.len()
        && selected.all(|change| change.blocked.is_none() && receipt.written.contains(&change.path))
}

fn evidence(
    receipt: &IntegrationReceipt,
    edits: &CopyEdits,
    changes: &[Change],
    result: &BTreeMap<String, Version>,
    git: &copies::removal::GitFiles,
) -> String {
    fingerprint((
        &receipt.point,
        &receipt.project,
        &receipt.destination,
        &receipt.destination_revision,
        &receipt.sources,
        &receipt.selected,
        &receipt.written,
        edits,
        changes,
        result,
        git,
    ))
}

pub(super) fn remember(
    book: &Book,
    tx: &Transaction<'_>,
    receipt: &IntegrationReceipt,
    plan: &Plan,
    selection: &compare::Selection,
) -> Result<()> {
    if receipt.state != IntegrationState::Applied || selection.revisions.is_empty() {
        return Ok(());
    }
    let changes = book.changes(&original(&receipt.point))?;
    for source in &plan.sources {
        let id = &source.copy.id;
        if let Some(revision) = selection.revisions.get(id)
            && let Some(edits) = selection.copy_edits.get(id)
            && complete(receipt, source, edits)
            && let Some(git) = git_at_start(book, &source.copy)
        {
            tx.execute(
                "INSERT INTO copy_applications(copy,start,point,revision,evidence) VALUES (?1,?2,?3,?4,?5)",
                params![
                    id,
                    start_id(&source.copy),
                    receipt.point,
                    revision,
                    evidence(receipt, edits, &changes, &selection.expected, &git)
                ],
            )?;
        }
    }
    Ok(())
}

impl Keeper {
    pub(crate) fn copy_applications(&self, after: &str) -> Result<Vec<Application>> {
        let book = self.open()?;
        let mut query = book.conn.prepare(
            "SELECT a.copy,i.project,i.point,i.receipt->>'$.at'
             FROM copy_applications a JOIN integrations i ON i.point=a.point
             WHERE a.copy>?1 AND CASE WHEN json_valid(i.receipt) THEN
               i.receipt->>'$.state'='applied' AND typeof(i.receipt->>'$.at')='integer'
             ELSE 0 END ORDER BY a.copy LIMIT 32",
        )?;
        let applications = query.query_map([after], |row| {
            Ok(Application {
                copy: row.get(0)?,
                project: row.get(1)?,
                point: row.get(2)?,
                at: row.get(3)?,
            })
        })?;
        Ok(applications.collect::<rusqlite::Result<_>>()?)
    }
}

impl Application {
    pub(crate) fn matches_copy(&self, keeper: &Keeper, source: &Source, registered: &[String]) -> bool {
        self.hold(keeper, source, registered, true).is_some()
    }

    pub(crate) fn hold_result<'a>(
        &self,
        keeper: &'a Keeper,
        source: &Source,
        registered: &[String],
    ) -> Option<MutexGuard<'a, ()>> {
        self.hold(keeper, source, registered, false)
    }

    fn hold<'a>(
        &self,
        keeper: &'a Keeper,
        source: &Source,
        registered: &[String],
        inspect_copy: bool,
    ) -> Option<MutexGuard<'a, ()>> {
        if source.copy.id != self.copy || !keeper.settled() {
            return None;
        }
        let guard = keeper.restoring.try_lock().ok()?;
        self.check(&keeper.open().ok()?, source, registered, inspect_copy)
            .ok()?
            .then_some(guard)
    }

    fn check(&self, book: &Book, source: &Source, registered: &[String], inspect_copy: bool) -> Result<bool> {
        let (revision, edits, saved): (String, String, String) = book.conn.query_row(
            "SELECT a.revision,e.value,a.evidence FROM copy_applications a JOIN integrations i ON i.point=a.point
             JOIN json_each(i.receipt,'$.copy_edits') e ON e.key=a.copy
             JOIN points s ON s.id=a.start AND s.project=i.project AND NOT s.interrupted
             JOIN points p ON p.id=i.point AND p.project=i.project AND p.parent IS NULL
             JOIN points w ON w.id=('apply-'||i.point) AND w.project=i.project AND w.parent=i.point
             WHERE a.copy=?1 AND a.start=?2 AND a.point=?3 AND p.at=?4 AND w.at=?4
               AND p.ended AND NOT (p.staged OR p.partial OR p.stopped OR p.interrupted OR w.interrupted)
               AND p.missing='[]' AND p.scope=w.scope",
            params![self.copy, start_id(&source.copy), self.point, self.at],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let edits: CopyEdits = serde_json::from_str(&edits).map_err(|_| stale())?;
        let receipt = get(book, &self.project, &self.point)?;
        let mut sources = receipt.sources.iter().filter(|item| item.copy == self.copy);
        let Some(item) = sources.next() else { return Ok(false) };
        if sources.next().is_some()
            || item.folder != source.copy.working
            || item.thread != source.thread
            || item.task.as_ref() != source.assignment.as_ref().map(|task| &task.task)
            || item.basis.is_some()
            || receipt.at != self.at
            || !complete(&receipt, source, &edits)
            || pending(book, &self.point)?
        {
            return Ok(false);
        }
        let root = scope(&receipt.destination);
        let apply = original(&self.point);
        let Some(point) = book.point(&apply)? else {
            return Ok(false);
        };
        if !point.ended
            || !point.staged
            || point.partial
            || point.stopped
            || !point.missing.is_empty()
            || point.scope != root
        {
            return Ok(false);
        }
        if !compare::matches_start(book, &source.copy, &item.start)?
            || inspect_copy && !compare::matches_application(&source.copy, registered, &item.start, &revision)?
        {
            return Ok(false);
        }
        let changes = book.changes(&apply)?;
        let places = Places::for_integration(&root, registered)?;
        let result = result_files(&receipt, &places)?;
        let Some(git) = git_at_start(book, &source.copy) else {
            return Ok(false);
        };
        if evidence(&receipt, &edits, &changes, &result, &git) != saved {
            return Ok(false);
        }
        for change in &changes {
            for entry in [change.before, change.after].into_iter().flatten() {
                if book.contents(&entry.digest)?.is_none() {
                    return Ok(false);
                }
            }
        }
        Ok(verified_targets(book, &receipt, &places, &changes))
    }
}
