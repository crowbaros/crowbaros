use super::*;
use crate::project::recovery::keep::Change;

#[derive(Default)]
pub(super) struct Remaining {
    pub(super) files: Vec<Change>,
    pub(super) targets: BTreeMap<String, restore::Target>,
    pub(super) held: BTreeSet<String>,
    beside: Vec<String>,
}

impl Remaining {
    fn read_pending(&mut self, book: &Book, point: &str, apply: &str) -> Result<BTreeSet<String>> {
        let mut steps = book.conn.prepare_cached(
            "SELECT p.id,f.path,f.temporary,coalesce(s.written,0),s.original IS NOT NULL,p.interrupted
             FROM points p JOIN files f ON p.id=f.point
             LEFT JOIN restore_steps s ON s.point=p.id AND s.path=f.path
             WHERE p.parent=?1 AND (NOT p.ended OR s.written) AND f.after AND f.temporary IS NOT NULL ORDER BY f.path",
        )?;
        let mut uncertain = BTreeSet::new();
        let mut rows = steps.query([point])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            let written: bool = row.get(3)?;
            if !written && row.get::<_, String>(0)? == apply {
                uncertain.insert(name.clone());
            }
            if row.get::<_, bool>(5)? && (!written || row.get::<_, bool>(4)?) {
                let path = Path::new(&name).with_file_name(row.get::<_, String>(2)?);
                self.beside.push(path.to_string_lossy().into_owned());
            }
            self.held.insert(name);
        }
        Ok(uncertain)
    }

    pub(super) fn show_beside(&self, receipt: &mut IntegrationReceipt) {
        for path in &self.beside {
            if !receipt.left.contains(path) {
                receipt.left.push(path.clone());
            }
        }
    }

    pub(super) fn show_pending(book: &Book, receipt: &mut IntegrationReceipt) -> Result<()> {
        let mut remaining = Self::default();
        remaining.read_pending(book, &receipt.point, &original(&receipt.point))?;
        remaining.show_beside(receipt);
        Ok(())
    }

    pub(super) fn same_targets(&self, places: &Places<'_>) -> bool {
        self.targets
            .iter()
            .all(|(path, target)| target.matches(places, path, None))
    }

    fn hold_related_rules(&mut self) {
        if self.held.is_empty() {
            return;
        }
        self.files.retain(|change| {
            let path = Path::new(&change.path);
            if path.ends_with(".gitignore")
                && path
                    .parent()
                    .is_some_and(|dir| self.held.iter().any(|held| Path::new(held).starts_with(dir)))
            {
                self.held.insert(change.path.clone());
                self.targets.remove(&change.path);
                return false;
            }
            true
        });
    }
}

pub(super) fn remaining(
    book: &mut Book,
    receipt: &mut IntegrationReceipt,
    places: &Places<'_>,
    settlement: &Settlement,
) -> Result<Remaining> {
    let mut remaining = Remaining::default();
    if receipt.state.resolved() {
        return Ok(remaining);
    }
    let apply = original(&receipt.point);
    let uncertain = remaining.read_pending(book, &receipt.point, &apply)?;
    let pending = !remaining.held.is_empty();
    let completed = restored(book, &receipt.point)?;
    let mut written = Vec::new();
    for change in book.changes(&apply)? {
        if uncertain.contains(&change.path) {
            continue;
        }
        written.push(change.path.clone());
        if completed.contains(&change.path) || remaining.held.contains(&change.path) {
            continue;
        }
        let Some(target) = restore::Target::review(places, book, &apply, &change)? else {
            remaining.held.insert(change.path);
            continue;
        };
        remaining.targets.insert(change.path.clone(), target);
        remaining.files.push(change);
    }
    remaining.hold_related_rules();
    if receipt.written.iter().any(|path| !written.contains(path)) {
        return Err(lost(
            "Lever couldn’t verify the saved files for this recovery point. Keep the copies.",
        ));
    }
    let mut left: Vec<_> = receipt
        .left
        .iter()
        .filter(|path| !written.contains(path))
        .cloned()
        .collect();
    for path in &remaining.held {
        if !left.contains(path) {
            left.push(path.clone());
        }
    }
    if receipt.state == IntegrationState::Applied && !pending && completed.is_empty() {
        receipt.left = left;
        return Ok(remaining);
    }
    let state = if !remaining.held.is_empty() {
        IntegrationState::Interrupted
    } else if written.is_empty() {
        IntegrationState::Unchanged
    } else if !completed.is_empty() {
        if remaining.files.is_empty() {
            IntegrationState::Recovered
        } else {
            IntegrationState::Interrupted
        }
    } else if left.is_empty() && same(receipt, places) {
        IntegrationState::Applied
    } else {
        IntegrationState::Interrupted
    };
    if state != receipt.state
        || receipt.written.len() != written.len()
        || receipt.left != left
        || receipt.restored.len() != completed.len()
    {
        receipt.state = state;
        receipt.written = written;
        receipt.left = left;
        receipt.restored = completed.into_iter().collect();
        save(book, receipt)?;
        settlement.record_receipt_change();
    }
    Ok(remaining)
}
