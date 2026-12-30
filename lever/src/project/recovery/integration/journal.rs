mod proposals;
mod resume;
mod retention;

pub(crate) use retention::Application;

use super::*;
use crowbar_protocol::lever::{IntegrationCheck, ProjectScriptStatus};

const PAGE: usize = 8;
const MAX_RESOLVED: i64 = 32;

fn read(value: String) -> Result<IntegrationReceipt> {
    serde_json::from_str(&value).map_err(|_| lost("Lever couldn’t read this recovery point. Keep the copies."))
}

fn encoded(receipt: &IntegrationReceipt) -> Result<String> {
    serde_json::to_string(receipt).map_err(|_| lost("Lever couldn’t save this recovery point. Keep the copies."))
}

fn include_kept(book: &Book, receipt: &mut IntegrationReceipt) -> Result<()> {
    for path in book.kept_beside(&receipt.point)? {
        if !receipt.left.contains(&path) {
            receipt.left.push(path);
        }
    }
    Ok(())
}

pub(super) fn history(book: &Book, project: &str, before: Option<&str>) -> Result<IntegrationResult> {
    let mut query = book.conn.prepare(
        "SELECT receipt,EXISTS(SELECT 1 FROM points WHERE parent=integrations.point
              AND (ended=0 OR id<>('apply-'||integrations.point)))
         FROM integrations WHERE project=?1
         AND (?2 IS NULL OR number<(SELECT number FROM integrations WHERE project=?1 AND point=?2))
         ORDER BY number DESC LIMIT ?3",
    )?;
    let mut receipts = Vec::new();
    for row in query.query_map(params![project, before, PAGE as i64 + 1], |row| {
        Ok((row.get(0)?, row.get::<_, bool>(1)?))
    })? {
        let (raw, pending) = row?;
        let mut receipt = read(raw)?;
        include_kept(book, &mut receipt)?;
        if pending && !receipt.state.resolved() {
            receipt.state = IntegrationState::Interrupted;
        }
        if receipt.state == IntegrationState::Interrupted {
            resume::Remaining::show_pending(book, &mut receipt)?;
        }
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
    let mut receipt = read(raw)?;
    if receipt.project != project || receipt.point != point {
        return Err(missing());
    }
    include_kept(book, &mut receipt)?;
    Ok(receipt)
}

fn begin(
    book: &mut Book,
    receipt: &IntegrationReceipt,
    preview: &str,
    scope: &Scope,
    edits: &BTreeMap<String, compare::CopyEdits>,
) -> Result<()> {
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
        "INSERT INTO integrations(project,point,preview,receipt)
         VALUES (?1,?2,?3,json_set(?4,'$.copy_edits',json(?5))) ON CONFLICT DO NOTHING",
        params![
            receipt.project,
            receipt.point,
            preview,
            encoded(receipt)?,
            serde_json::json!(edits).to_string()
        ],
    )? != 1
    {
        return Err(lost(
            "This preview was used already. Review the saved result in project history.",
        ));
    }
    for source in &receipt.sources {
        tx.execute("DELETE FROM copy_applications WHERE copy=?1", [&source.copy])?;
    }
    tx.commit()?;
    Ok(())
}

fn save(book: &mut Book, receipt: &IntegrationReceipt) -> Result<()> {
    save_result(book, receipt, None)
}

fn save_result(
    book: &mut Book,
    receipt: &IntegrationReceipt,
    applied: Option<(&Plan, &compare::Selection)>,
) -> Result<()> {
    let tx = book.conn.unchecked_transaction()?;
    let mut expired = Vec::new();
    if tx.execute(
        "UPDATE integrations SET receipt=json_set(?3,'$.copy_edits',receipt->'$.copy_edits')
         WHERE project=?1 AND point=?2",
        params![receipt.project, receipt.point, encoded(receipt)?],
    )? != 1
    {
        return Err(missing());
    }
    if let Some((plan, selection)) = applied {
        if receipt.state == IntegrationState::Applied {
            tx.execute(
                "UPDATE points SET at=?1 WHERE id IN (?2,?3)",
                params![receipt.at, receipt.point, original(&receipt.point)],
            )?;
        }
        retention::remember(book, &tx, receipt, plan, selection)?;
    }
    if receipt.state.resolved() {
        tx.execute("DELETE FROM points WHERE parent=?1 AND ended", [&receipt.point])?;
        expired = tx
            .prepare(
                "DELETE FROM points WHERE id IN (
               SELECT point FROM integrations WHERE project=?1
                 AND receipt->>'$.state' IN ('recovered','unchanged')
                 AND NOT EXISTS(SELECT 1 FROM points child WHERE child.parent=integrations.point AND child.ended=0)
               ORDER BY number DESC LIMIT -1 OFFSET ?2
             ) RETURNING id",
            )?
            .query_map(params![receipt.project, MAX_RESOLVED], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        tx.execute(
            "DELETE FROM contents WHERE NOT EXISTS (SELECT 1 FROM files WHERE files.digest=contents.digest)",
            [],
        )?;
    }
    tx.commit()?;
    book.expired_integrations.append(&mut expired);
    Ok(())
}

fn result_files(receipt: &IntegrationReceipt, places: &Places<'_>) -> Result<BTreeMap<String, Version>> {
    let mut files = BTreeMap::new();
    for change in &receipt.selected {
        if !files.contains_key(&change.path) {
            let now = places.look(&change.path);
            if matches!(now, Now::Unusable) {
                return Err(stale());
            }
            files.insert(change.path.clone(), Version::observed(&now));
        }
    }
    Ok(files)
}

fn revision(receipt: &IntegrationReceipt, places: &Places<'_>) -> Result<String> {
    let head = compare::head(&receipt.destination)?;
    Ok(fingerprint((&head, result_files(receipt, places)?)))
}

fn same(receipt: &IntegrationReceipt, places: &Places<'_>) -> bool {
    revision(receipt, places).is_ok_and(|current| current == receipt.destination_revision)
}

fn verified_result(book: &Book, receipt: &IntegrationReceipt, places: &Places<'_>) -> bool {
    same(receipt, places)
        && book
            .changes(&original(&receipt.point))
            .is_ok_and(|changes| verified_targets(book, receipt, places, &changes))
}

fn verified_targets(
    book: &Book,
    receipt: &IntegrationReceipt,
    places: &Places<'_>,
    changes: &[super::super::keep::Change],
) -> bool {
    let apply = original(&receipt.point);
    changes.len() == receipt.written.len() && changes.iter().all(|change| {
        receipt.written.contains(&change.path)
            && matches!(restore::Target::review(places, book, &apply, change), Ok(Some(target)) if target.can_check())
    })
}

pub(crate) struct ProjectFiles {
    head: String,
    snapshot: history::Snapshot,
    files: BTreeMap<std::path::PathBuf, [u8; 32]>,
}

impl ProjectFiles {
    fn covered(&self) -> Option<String> {
        let snapshot = &self.snapshot;
        snapshot
            .covers_project()
            .then(|| fingerprint((&self.head, &self.files, &snapshot.entries)))
    }

    fn differs(&self, other: &Self) -> bool {
        let (start, end) = (&self.snapshot, &other.snapshot);
        self.head != other.head
            || start.entries.keys().chain(end.entries.keys()).any(|path| {
                start.observed(path)
                    && end.observed(path)
                    && (self.files.get(path) != other.files.get(path)
                        || start.entries.get(path) != end.entries.get(path))
            })
    }
}

fn project_files(destination: &CopyFolder, registered: &[String]) -> Option<ProjectFiles> {
    let mut snapshot = history::capture_project(&scope(destination), registered, LOOK_LIMITS);
    let [head] = snapshot.git_heads.as_deref()? else {
        return None;
    };
    let head = fingerprint(head);
    drop(snapshot.take_large());
    let files = std::mem::take(&mut snapshot.files)
        .into_iter()
        .filter(|(_, file)| !matches!(file, history::Contents::WatcherProbe(_)))
        .map(|(path, file)| (path, file.digest()))
        .collect();
    Some(ProjectFiles { head, files, snapshot })
}

fn original(point: &str) -> String {
    format!("apply-{point}")
}

fn pending(book: &Book, point: &str) -> Result<bool> {
    Ok(book.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM points WHERE parent=?1 AND (id<>?2 OR ended=0))",
        params![point, original(point)],
        |row| row.get(0),
    )?)
}

fn restored(book: &Book, point: &str) -> Result<BTreeSet<String>> {
    Ok(book
        .conn
        .prepare_cached(
            "SELECT DISTINCT f.path FROM points p JOIN files f ON f.point=p.id
         WHERE p.parent=?1 AND p.id<>?2 AND (p.ended OR f.temporary IS NULL) AND f.after",
        )?
        .query_map(params![point, original(point)], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn unchanged(expected: &BTreeMap<String, Version>, places: &Places<'_>) -> bool {
    expected.iter().all(|(path, value)| value.matches(&places.look(path)))
}

fn advance_expected(
    expected: &mut BTreeMap<String, Version>,
    restore: &Restore<'_>,
    places: &Places<'_>,
    path: &str,
) -> bool {
    if Path::new(path).ends_with(".gitignore")
        && !expected
            .keys()
            .all(|target| places.stays_visible(target, &restore.wanted))
    {
        return false;
    }
    let Some(file) = restore.wanted.iter().find(|file| file.path == path) else {
        return false;
    };
    expected.insert(path.to_owned(), Version::of(file.then.as_ref()));
    true
}

impl Job {
    fn check_current(&self, receipt: &IntegrationReceipt, revision: &str) -> bool {
        receipt.check.as_ref().is_some_and(|check| {
            !check.changed
                && check.status.finished()
                && check.revision == revision
                && check.files.is_some()
                && check.files
                    == project_files(&receipt.destination, &self.plan.registered)
                        .as_ref()
                        .and_then(ProjectFiles::covered)
        })
    }

    pub(super) fn inspect(
        &self,
        book: &Book,
        point: &str,
        selected: &mut Vec<SelectedCopy>,
    ) -> Result<IntegrationResult> {
        let mut receipt = get(book, &self.plan.project.id, point)?;
        if !receipt.state.resolved() && pending(book, point)? {
            receipt.state = IntegrationState::Interrupted;
        }
        if receipt.state == IntegrationState::Interrupted {
            resume::Remaining::show_pending(book, &mut receipt)?;
        }
        let root = scope(&receipt.destination);
        let current = receipt.state == IntegrationState::Applied
            && self.plan.owns(&receipt.destination).is_ok()
            && Places::for_integration(&root, &self.plan.registered)
                .is_ok_and(|places| verified_result(book, &receipt, &places));
        let check_current = current && self.check_current(&receipt, &self.plan.project.revision()?);
        receipt.goal.clone_from(&self.plan.goal);
        *selected = proposals::inspect(book, &self.plan, &mut receipt)?;
        for change in &mut receipt.selected {
            change.detail.clear();
        }
        Ok(IntegrationResult::Inspection {
            verified: receipt.verified(current, check_current),
            receipt,
            current,
            check_current,
        })
    }

    pub(super) fn apply(
        &self,
        book: &mut Book,
        mut selection: compare::Selection,
        preview: &str,
        permit: &mut impl FnMut(Option<&str>) -> bool,
    ) -> Result<IntegrationResult> {
        let destination = self.plan.destination()?;
        let root = scope(destination);
        let places = Places::for_integration(&root, &self.plan.registered)?;
        if !permit(None)
            || !self.reports_current()
            || !self.plan.choices_current()
            || !selection.matches(&self.plan)
            || !unchanged(&selection.expected, &places)
        {
            return Err(stale());
        }
        let mut receipt = IntegrationReceipt {
            goal: None,
            point: format!("i-{}", crate::sys::random_hex(12)),
            project: self.plan.project.id.clone(),
            destination: destination.clone(),
            destination_revision: selection.destination_revision.clone(),
            at: self.at,
            sources: std::mem::take(&mut selection.preview.sources),
            other_applications: BTreeMap::new(),
            other_application_tasks: BTreeMap::new(),
            fully_selected_tasks: BTreeMap::new(),
            more_applications: false,
            selected: std::mem::take(&mut selection.selected),
            parent: self.plan.parent.clone(),
            state: IntegrationState::Interrupted,
            written: Vec::new(),
            left: selection.wanted.iter().map(|file| file.path.clone()).collect(),
            restored: Vec::new(),
            other_acts: selection.preview.other_acts,
            check: None,
            earlier_checks: Vec::new(),
        };
        for source in &self.plan.sources {
            selection
                .copy_edits
                .entry(source.copy.id.clone())
                .or_default()
                .turn_watermark = Some(source.turn_watermark);
        }
        begin(book, &receipt, preview, &root, &selection.copy_edits)?;
        if self.plan.goal.is_some() && !permit(Some(&receipt.point)) {
            receipt.state = IntegrationState::Unchanged;
            save(book, &receipt)?;
            return Err(stale());
        }
        let restore = Restore {
            id: original(&receipt.point),
            project: &receipt.project,
            parent: &receipt.point,
            at: self.at,
            scope: &root,
            folders: BTreeMap::new(),
            wanted: std::mem::take(&mut selection.wanted),
        };
        let mut chosen = self.plan.chosen_versions();
        let has_choices = !chosen.is_empty();
        let mut choices_current = || chosen.iter_mut().all(copies::version::Recheck::current);
        let result = restore.run_checked(book, &places, None, &self.cancelled, |path, clear| {
            clear
                && permit(None)
                && self.reports_current()
                && (!has_choices || choices_current() && permit(None) && choices_current())
                && selection.matches(&self.plan)
                && unchanged(&selection.expected, &places)
                && advance_expected(&mut selection.expected, &restore, &places, path)
        });
        let done = match result {
            Ok(done) => done,
            Err(error) => {
                if matches!(book.point(&restore.id), Ok(None)) {
                    receipt.state = IntegrationState::Unchanged;
                    save(book, &receipt)?;
                }
                return Err(error);
            }
        };
        receipt.written = done.restored;
        receipt.left = done.left;
        if receipt.written.is_empty() {
            receipt.state = IntegrationState::Unchanged;
        } else if receipt.left.is_empty() && same(&receipt, &places) {
            receipt.state = IntegrationState::Applied;
            receipt.at = receipt
                .at
                .max(book.conn.query_row("SELECT unixepoch()", [], |row| row.get(0))?);
        }
        save_result(book, &receipt, Some((&self.plan, &selection)))?;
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
        restore::settle(
            book,
            point,
            &[&root],
            &self.plan.registered,
            Some(&original(point)),
            &self.settlement,
        )?;
        include_kept(book, &mut receipt)?;
        let places = Places::for_integration(&root, &self.plan.registered)?;
        let mut remaining = resume::remaining(book, &mut receipt, &places, &self.settlement)?;
        let current = receipt.state == IntegrationState::Applied
            && remaining.held.is_empty()
            && remaining.targets.values().all(restore::Target::can_check)
            && same(&receipt, &places);
        let (mut files, mut wanted, mut stamps) = (Vec::new(), Vec::new(), Vec::new());
        for change in std::mem::take(&mut remaining.files) {
            let path = change.path;
            let expected = kept(book, change.after)?;
            let mut earlier = kept(book, change.before)?;
            if let Some(file) = &mut earlier {
                file.group = change.group;
            }
            let actual = places.look(&path);
            let result = contents(actual).and_then(|now| {
                if remaining.targets.get(&path).is_some_and(|target| target.changed_group)
                    || now.as_ref().is_some_and(|file| change.group.is_some() && file.group != change.group)
                {
                    return Err(lost("The file’s group changed. Check its access before recovering it."));
                }
                if now.is_none() && earlier.as_ref().is_some_and(|file| file.group.is_none() && file.entry.mode & 0o070 != 0) {
                    return Err(lost("Lever didn’t record the deleted file’s group. Check the saved copy before restoring it by hand."));
                }
                if earlier.is_none() && now.is_some() && entry(now.as_ref()) != entry(expected.as_ref()) {
                    return Err(lost(CONFLICT));
                }
                let mut then = join(expected.as_ref(), earlier.as_ref(), now.as_ref())?;
                group_for_addition(&places, &path, now.as_ref(), then.as_mut())?;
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
                    file.unchanged = entry(now.as_ref()) == entry(then.as_ref());
                    file.detail = compare::detail(now.as_ref(), then.as_ref());
                    stamps.push((path.clone(), Version::of(now.as_ref()), Version::of(then.as_ref())));
                    if !file.unchanged {
                        wanted.push(Wanted { path, now, then });
                    }
                }
                Err(error) => file.conflict = Some(error.message().into()),
            }
            files.push(file);
        }
        let head = compare::head(&receipt.destination)?;
        let digest = fingerprint((
            point,
            receipt.state,
            &head,
            &stamps,
            &remaining.targets,
            &remaining.held,
        ));
        let mut expected = stamps.into_iter().map(|(path, now, _)| (path, now)).collect();
        wanted.sort_by_key(|file| {
            Path::new(&file.path)
                .ends_with(".gitignore")
                .then(|| std::cmp::Reverse(file.path.clone()))
        });
        let mut recovery = preview(&receipt.destination, files, digest, &places, &wanted);
        if receipt.state.resolved() {
            recovery.digest = None;
        }
        let IntegrationAction::Recover { preview, .. } = &self.action else {
            remaining.show_beside(&mut receipt);
            if recovery.digest.is_none() {
                for path in &remaining.held {
                    recovery.files.push(IntegrationFile {
                        path: path.clone(),
                        changes: Vec::new(),
                        conflict: Some(
                            "Lever can’t verify the file or folder. Return the original if you can, or use the selected edits to recover by hand.".into(),
                        ),
                        detail: String::new(),
                        unchanged: false,
                    });
                }
            }
            let project = &self.plan.project;
            let checks = project
                .scripts
                .iter()
                .filter(|script| {
                    current
                        && self
                            .plan
                            .goal
                            .as_ref()
                            .is_none_or(|goal| goal.state == crowbar_protocol::lever::GoalState::Open)
                        && !script.run_on_copy_create
                        && project.root(script).ok() == Some(&receipt.destination)
                })
                .cloned()
                .collect();
            let revision = project.revision()?;
            let check_current = current && self.check_current(&receipt, &revision);
            receipt.goal.clone_from(&self.plan.goal);
            return Ok(IntegrationResult::Review {
                verified: receipt.verified(current, check_current),
                review_id: (self.settlement.files_edited() || self.settlement.receipt_changed())
                    .then(|| crate::sys::random_hex(12).into_boxed_str()),
                check_current,
                receipt,
                recovery,
                current,
                revision,
                checks,
            });
        };
        if recovery.digest.as_ref() != Some(preview)
            || !permit()
            || !remaining.same_targets(&places)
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
            folders: remaining.targets.values().flat_map(restore::Target::modes).collect(),
            wanted,
        };
        let places = places.reviewed(std::mem::take(&mut remaining.targets));
        let done = restore.run_checked(book, &places, None, &self.cancelled, |path, clear| {
            clear
                && permit()
                && compare::head(&receipt.destination).is_ok_and(|current| current == head)
                && unchanged(&expected, &places)
                && advance_expected(&mut expected, &restore, &places, path)
        })?;
        if done.restored.is_empty() {
            return Err(lost(
                "No files were restored. Review the saved result before trying again.",
            ));
        }
        receipt.restored.extend(done.restored);
        if remaining.held.is_empty()
            && done.left.is_empty()
            && unchanged(&expected, &places)
            && compare::head(&receipt.destination)? == head
        {
            receipt.state = IntegrationState::Recovered;
        } else {
            receipt.state = IntegrationState::Interrupted;
            receipt
                .left
                .extend(done.left.into_iter().filter(|path| !receipt.written.contains(path)));
        }
        save(book, &receipt)?;
        remaining.show_beside(&mut receipt);
        Ok(IntegrationResult::Receipt(receipt))
    }
}

pub(crate) struct Check {
    pub(crate) keeper: Keeper,
    pub(crate) point: String,
    pub(crate) parent: Option<String>,
    pub(crate) goal_revision: Option<u64>,
    pub(crate) registered: Vec<String>,
    pub(crate) revision: String,
    pub(crate) at: i64,
    pub(crate) readable_at_start: Option<Box<ProjectFiles>>,
}

impl Check {
    pub(crate) fn record(&mut self, run: &ProjectScriptRun, destination: &CopyFolder) -> Result<()> {
        let _lock = self.keeper.restoring.lock().map_err(|_| missing())?;
        let mut book = self.keeper.open()?;
        let mut receipt = get(&book, &run.project, &self.point)?;
        if receipt.state != IntegrationState::Applied
            || pending(&book, &self.point)?
            || &receipt.destination != destination
            || run.cwd != destination.path
            || run.setup
            || self.parent.is_some() && self.parent != receipt.parent
            || run.status.finished()
                && !receipt.check.as_ref().is_some_and(|check| {
                    check.run == run.run_id
                        && !check.status.finished()
                        && check.script == run.script_id
                        && check.revision == self.revision
                        && check.goal_revision == self.goal_revision
                })
        {
            return Err(stale());
        }
        let root = scope(destination);
        let observed = project_files(destination, &self.registered);
        let finished = run.status.finished();
        let covered_start = !finished
            || self.readable_at_start.is_some() && receipt.check.as_ref().is_some_and(|check| check.files.is_some());
        let files = observed
            .as_ref()
            .filter(|_| covered_start)
            .and_then(ProjectFiles::covered);
        let changed = !Places::for_integration(&root, &self.registered)
            .is_ok_and(|places| verified_result(&book, &receipt, &places))
            || finished && files.is_some() && receipt.check.as_ref().is_some_and(|check| check.files != files)
            || finished
                && self
                    .readable_at_start
                    .as_ref()
                    .zip(observed.as_ref())
                    .is_some_and(|(start, end)| start.differs(end));
        if changed && !finished {
            return Err(stale());
        }
        if !finished {
            self.readable_at_start = observed.map(Box::new);
            if let Some(earlier) = receipt.check.take() {
                receipt.earlier_checks.push(earlier);
                if receipt.earlier_checks.len() > 16 {
                    receipt.earlier_checks.remove(0);
                }
            }
        }
        let invalidated = changed && run.status == ProjectScriptStatus::Succeeded;
        receipt.check = Some(IntegrationCheck {
            goal_revision: self.goal_revision,
            files,
            run: run.run_id.clone(),
            name: run.name.clone(),
            script: run.script_id.clone(),
            revision: self.revision.clone(),
            status: if invalidated {
                ProjectScriptStatus::Failed
            } else {
                run.status
            },
            exit_code: run.exit_code,
            at: self.at,
            changed,
        });
        save(&mut book, &receipt)?;
        if invalidated {
            return Err(stale());
        }
        Ok(())
    }
}
