use super::*;
use crowbar_protocol::lever::IntegrationCheck;

const PAGE: usize = 8;

fn read(value: String) -> Result<IntegrationReceipt> {
    serde_json::from_str(&value).map_err(|_| lost("Lever couldn’t read this recovery point. Keep the copies."))
}

fn encoded(receipt: &IntegrationReceipt) -> Result<String> {
    serde_json::to_string(receipt).map_err(|_| lost("Lever couldn’t save this recovery point. Keep the copies."))
}

pub(super) fn history(book: &Book, project: &str, before: Option<&str>) -> Result<IntegrationResult> {
    let mut query = book.conn.prepare(
        "SELECT receipt FROM integrations WHERE project=?1
         AND (?2 IS NULL OR number<(SELECT number FROM integrations WHERE project=?1 AND point=?2))
         ORDER BY number DESC LIMIT ?3",
    )?;
    let mut receipts = Vec::new();
    for row in query.query_map(params![project, before, PAGE as i64 + 1], |row| row.get(0))? {
        let mut receipt = read(row?)?;
        for change in &mut receipt.selected {
            change.detail.clear();
        }
        receipts.push(receipt);
    }
    let before = if receipts.len() > PAGE {
        receipts.pop();
        receipts.last().map(|receipt| receipt.point.clone())
    } else {
        None
    };
    Ok(IntegrationResult::History { receipts, before })
}

fn get(book: &Book, project: &str, point: &str) -> Result<IntegrationReceipt> {
    let raw = book
        .conn
        .query_row(
            "SELECT receipt FROM integrations WHERE project=?1 AND point=?2",
            params![project, point],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(missing)?;
    let receipt = read(raw)?;
    if receipt.project != project || receipt.point != point {
        return Err(missing());
    }
    Ok(receipt)
}

fn begin(book: &mut Book, receipt: &IntegrationReceipt, preview: &str, scope: &Scope) -> Result<()> {
    let tx = book.conn.transaction()?;
    NewPoint {
        id: &receipt.point,
        project: &receipt.project,
        parent: None,
        at: receipt.at,
        scope,
        missing: BTreeSet::new(),
        partial: false,
        stopped: false,
    }
    .insert(&tx)?;
    tx.execute("UPDATE points SET ended=1 WHERE id=?1", [&receipt.point])?;
    if tx.execute(
        "INSERT INTO integrations(project,point,preview,receipt) VALUES (?1,?2,?3,?4) ON CONFLICT DO NOTHING",
        params![receipt.project, receipt.point, preview, encoded(receipt)?],
    )? != 1
    {
        return Err(lost(
            "This preview was used already. Review the saved result in project history.",
        ));
    }
    tx.commit()?;
    Ok(())
}

fn save(book: &Book, receipt: &IntegrationReceipt) -> Result<()> {
    if book.conn.execute(
        "UPDATE integrations SET receipt=?3 WHERE project=?1 AND point=?2",
        params![receipt.project, receipt.point, encoded(receipt)?],
    )? != 1
    {
        return Err(missing());
    }
    Ok(())
}

fn revision(receipt: &IntegrationReceipt, places: &Places<'_>) -> Result<String> {
    let head = compare::head(&receipt.destination)?;
    let mut files = BTreeMap::new();
    for change in &receipt.selected {
        if !files.contains_key(&change.path) {
            let now = places.look(&change.path);
            if matches!(now, Now::Unusable) {
                return Err(stale());
            }
            files.insert(&change.path, now.entry());
        }
    }
    Ok(fingerprint((&head, files)))
}

fn same(receipt: &IntegrationReceipt, places: &Places<'_>) -> bool {
    revision(receipt, places).is_ok_and(|current| current == receipt.destination_revision)
}

fn original(point: &str) -> String {
    format!("apply-{point}")
}

fn unchanged(expected: &BTreeMap<String, Option<Entry>>, places: &Places<'_>) -> bool {
    expected.iter().all(|(path, value)| places.look(path).matches(*value))
}

fn next(expected: &mut BTreeMap<String, Option<Entry>>, restore: &Restore<'_>, path: &str) -> bool {
    let Some(file) = restore.wanted.iter().find(|file| file.path == path) else {
        return false;
    };
    expected.insert(path.to_owned(), entry(&file.then));
    true
}

impl Job {
    pub(super) fn apply(
        &self,
        book: &mut Book,
        mut selection: compare::Selection,
        preview: &str,
        permit: &mut impl FnMut() -> bool,
    ) -> Result<IntegrationResult> {
        let destination = self.plan.destination()?;
        let root = scope(destination);
        let places = Places::open(Path::new(&destination.path), &root, &root, &self.plan.registered)?;
        if !permit() || !selection.matches(&self.plan) || !unchanged(&selection.expected, &places) {
            return Err(stale());
        }
        let mut receipt = IntegrationReceipt {
            point: format!("i-{}", crate::sys::random_hex(12)),
            project: self.plan.project.id.clone(),
            destination: destination.clone(),
            destination_revision: selection.destination_revision.clone(),
            at: self.at,
            sources: std::mem::take(&mut selection.sources),
            selected: std::mem::take(&mut selection.selected),
            parent: self.plan.parent.clone(),
            state: IntegrationState::Interrupted,
            written: Vec::new(),
            left: selection.wanted.iter().map(|file| file.path.clone()).collect(),
            other_acts: selection.other_acts,
            check: None,
        };
        begin(book, &receipt, preview, &root)?;
        let restore = Restore {
            id: original(&receipt.point),
            project: &receipt.project,
            parent: &receipt.point,
            at: self.at,
            scope: &root,
            folders: BTreeMap::new(),
            wanted: std::mem::take(&mut selection.wanted),
        };
        let done = restore.run_checked(book, &places, |path, clear| {
            clear
                && permit()
                && selection.matches(&self.plan)
                && unchanged(&selection.expected, &places)
                && next(&mut selection.expected, &restore, path)
        })?;
        receipt.written = done.restored;
        receipt.left = done.left;
        if receipt.left.is_empty() && same(&receipt, &places) {
            receipt.state = IntegrationState::Applied;
        }
        save(book, &receipt)?;
        Ok(IntegrationResult::Receipt(receipt))
    }

    pub(super) fn review(
        &self,
        book: &mut Book,
        point: &str,
        permit: &mut impl FnMut() -> bool,
    ) -> Result<IntegrationResult> {
        let mut receipt = get(book, &self.plan.project.id, point)?;
        self.plan.owns(&receipt.destination)?;
        let root = scope(&receipt.destination);
        restore::settle(book, point, &root, &self.plan.registered)?;
        let still_open: bool = book.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM points WHERE parent=?1 AND ended=0)",
            [point],
            |row| row.get(0),
        )?;
        if still_open {
            return Err(lost(
                "A file is unavailable. Check the project folders before recovering this change.",
            ));
        }
        let places = Places::open(
            Path::new(&receipt.destination.path),
            &root,
            &root,
            &self.plan.registered,
        )?;
        let changes = book.changes(&original(point))?;
        if receipt.state == IntegrationState::Interrupted && receipt.written.is_empty() {
            receipt.written = changes.iter().map(|file| file.path.clone()).collect();
            receipt.left.retain(|path| !receipt.written.contains(path));
        }
        let current = receipt.state == IntegrationState::Applied && same(&receipt, &places);
        let (mut files, mut wanted, mut stamps) = (Vec::new(), Vec::new(), Vec::new());
        for change in changes {
            let path = change.path;
            let expected = kept(book, change.after)?;
            let earlier = kept(book, change.before)?;
            let actual = places.look(&path);
            let result = contents(actual).and_then(|now| {
                let then = join(&expected, &earlier, &now)?;
                Ok((now, then))
            });
            let mut file = IntegrationFile {
                path: path.clone(),
                changes: Vec::new(),
                detail: String::new(),
                conflict: None,
                unchanged: false,
            };
            match result {
                Ok((now, then)) => {
                    file.unchanged = entry(&now) == entry(&then);
                    file.detail = compare::detail(&now, &then);
                    stamps.push((path.clone(), entry(&now), entry(&then)));
                    if !file.unchanged {
                        wanted.push(Wanted { path, now, then });
                    }
                }
                Err(error) => file.conflict = Some(error.message().into()),
            }
            files.push(file);
        }
        let head = compare::head(&receipt.destination)?;
        let digest = fingerprint((point, receipt.state, &head, &stamps));
        let mut expected = stamps.into_iter().map(|(path, now, _)| (path, now)).collect();
        let mut recovery = preview(&receipt.destination, files, digest);
        if receipt.state == IntegrationState::Recovered {
            recovery.digest = None;
        }
        let IntegrationAction::Recover { preview, .. } = &self.action else {
            let project = &self.plan.project;
            let checks = project
                .scripts
                .iter()
                .filter(|script| {
                    current && !script.run_on_copy_create && project.root(script).ok() == Some(&receipt.destination)
                })
                .cloned()
                .collect();
            let revision = project.revision()?;
            return Ok(IntegrationResult::Review {
                receipt,
                recovery,
                current,
                revision,
                checks,
            });
        };
        if recovery.digest.as_ref() != Some(preview)
            || !permit()
            || !unchanged(&expected, &places)
            || compare::head(&receipt.destination)? != head
        {
            return Err(stale());
        }
        let restore = Restore {
            id: crate::sys::random_hex(12),
            project: &receipt.project,
            parent: &receipt.point,
            at: self.at,
            scope: &root,
            folders: BTreeMap::new(),
            wanted,
        };
        receipt.state = IntegrationState::Interrupted;
        save(book, &receipt)?;
        let done = restore.run_checked(book, &places, |path, clear| {
            clear
                && permit()
                && compare::head(&receipt.destination).is_ok_and(|current| current == head)
                && unchanged(&expected, &places)
                && next(&mut expected, &restore, path)
        })?;
        receipt.left = done.left;
        if receipt.left.is_empty() && unchanged(&expected, &places) && compare::head(&receipt.destination)? == head {
            receipt.state = IntegrationState::Recovered;
        }
        save(book, &receipt)?;
        Ok(IntegrationResult::Receipt(receipt))
    }
}

pub(crate) struct Check {
    pub(crate) keeper: Keeper,
    pub(crate) point: String,
    pub(crate) parent: Option<String>,
    pub(crate) registered: Vec<String>,
    pub(crate) revision: String,
    pub(crate) at: i64,
}

impl Check {
    pub(crate) fn record(&self, run: &ProjectScriptRun, destination: &CopyFolder) -> Result<()> {
        let _lock = self.keeper.restoring.lock().map_err(|_| missing())?;
        let book = self.keeper.open()?;
        let mut receipt = get(&book, &run.project, &self.point)?;
        if receipt.state != IntegrationState::Applied
            || &receipt.destination != destination
            || run.cwd != destination.path
            || run.setup
            || self.parent.is_some() && self.parent != receipt.parent
            || run.status.finished() && !receipt.check.as_ref().is_some_and(|check| check.run == run.run_id)
        {
            return Err(stale());
        }
        let root = scope(destination);
        let changed = !Places::open(Path::new(&destination.path), &root, &root, &self.registered)
            .is_ok_and(|places| same(&receipt, &places));
        if changed && !run.status.finished() {
            return Err(stale());
        }
        receipt.check = Some(IntegrationCheck {
            run: run.run_id.clone(),
            name: run.name.clone(),
            script: run.script_id.clone(),
            revision: self.revision.clone(),
            status: run.status,
            exit_code: run.exit_code,
            at: self.at,
            changed,
        });
        save(&book, &receipt)?;
        if changed {
            return Err(stale());
        }
        Ok(())
    }
}
