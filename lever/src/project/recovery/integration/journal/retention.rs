use super::*;
use compare::CopyEdits;
use rusqlite::Transaction;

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

pub(super) fn remember(
    tx: &Transaction<'_>,
    receipt: &IntegrationReceipt,
    plan: &Plan,
    selection: &compare::Selection,
) -> Result<()> {
    for source in &plan.sources {
        let id = &source.copy.id;
        if let Some(revision) = selection.revisions.get(id)
            && let Some(edits) = selection.copy_edits.get(id)
            && complete(receipt, source, edits)
        {
            tx.execute(
                "INSERT INTO copy_applications(copy,start,point,revision) VALUES (?1,?2,?3,?4)",
                params![id, start_id(&source.copy), receipt.point, revision],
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
             WHERE a.copy>?1 AND i.receipt->>'$.state'='applied' ORDER BY a.copy LIMIT 32",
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
        self.check(keeper, source, registered, true).unwrap_or(false)
    }

    pub(crate) fn still_applied(&self, keeper: &Keeper, source: &Source, registered: &[String]) -> bool {
        self.check(keeper, source, registered, false).unwrap_or(false)
    }

    fn check(&self, keeper: &Keeper, source: &Source, registered: &[String], inspect_copy: bool) -> Result<bool> {
        if source.copy.id != self.copy || !keeper.settled() {
            return Ok(false);
        }
        let _lock = keeper.restoring.try_lock().map_err(|_| stale())?;
        let book = keeper.open()?;
        let (revision, edits): (String, String) = book.conn.query_row(
            "SELECT a.revision,e.value FROM copy_applications a JOIN integrations i ON i.point=a.point
             JOIN json_each(i.receipt,'$.copy_edits') e ON e.key=a.copy
             WHERE a.copy=?1 AND a.start=?2 AND a.point=?3",
            params![self.copy, start_id(&source.copy), self.point],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let edits: CopyEdits = serde_json::from_str(&edits).map_err(|_| stale())?;
        let receipt = get(&book, &self.project, &self.point)?;
        let mut sources = receipt.sources.iter().filter(|item| item.copy == self.copy);
        let Some(item) = sources.next() else { return Ok(false) };
        if sources.next().is_some()
            || item.folder != source.copy.working
            || item.thread != source.thread
            || item.task.as_ref() != source.assignment.as_ref().map(|task| &task.task)
            || item.basis.is_some()
            || receipt.at != self.at
            || !complete(&receipt, source, &edits)
            || pending(&book, &self.point)?
        {
            return Ok(false);
        }
        let root = scope(&receipt.destination);
        let apply = original(&self.point);
        let Some(point) = book.point(&apply)? else {
            return Ok(false);
        };
        if !point.ended || point.parent.as_ref() != Some(&self.point) || point.scope != root {
            return Ok(false);
        }
        if inspect_copy && !compare::matches_application(&book, &source.copy, registered, &item.start, &revision)? {
            return Ok(false);
        }
        for change in book.changes(&apply)? {
            for entry in [change.before, change.after].into_iter().flatten() {
                if book.contents(&entry.digest)?.is_none() {
                    return Ok(false);
                }
            }
        }
        let places = Places::for_integration(&root, registered)?;
        Ok(verified_result(&book, &receipt, &places))
    }
}
