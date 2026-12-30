use super::{CopySetup, PAGE_SIZE, ProjectCopy, ProjectError, Store, USES_COPY, encode, invalid, read_copy};
use crate::project::copies::removal::{
    Approved, CHANGED, Inspection, Outcome, Plan, REMOVING, RESERVED, Recovery, Settled,
};
use crowbar_protocol::lever::{COPY_REMOVED, CopyReview, CopyStart, CopyWork, ReviewCopies, ReviewedCopy};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeSet;
use std::path::Path;

const UNAVAILABLE: &str = "Choose a remaining copy or a task group with copies in this thread.";
const WAIT: &str = "A task is waiting to start. Finish or stop it before removing the copy.";
const TURN: &str = "A turn is using this copy. Wait for it to finish or stop it first.";
const COMMAND: &str = "A command is still using this copy. Wait for it to finish or stop it first.";

type Result<T> = std::result::Result<T, ProjectError>;

impl Store {
    fn copies_to_review(&self, target: &ReviewCopies) -> Result<(Vec<ProjectCopy>, Option<String>)> {
        let (project, before, id, group, task) = match target {
            ReviewCopies::Project { project, before } => (Some(project), before.as_ref(), None, None, None),
            ReviewCopies::Copy { project, id } => (Some(project), None, Some(id), None, None),
            ReviewCopies::Group { group } => (None, None, None, Some(group), None),
            ReviewCopies::Task { task } => (None, None, None, None, Some(task)),
        };
        if [project, before, id, group, task]
            .into_iter()
            .flatten()
            .any(|s| !crate::project::copies::valid_id(s))
        {
            return Err(invalid(UNAVAILABLE));
        }
        let project = project
            .map(|name| match self.launch_project(Some(name), None) {
                Ok(found) => Ok(found.id),
                Err(error @ ProjectError::Ambiguous) => Err(error),
                Err(error) => {
                    if self
                        .conn
                        .query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)", [name], |r| {
                            r.get::<_, bool>(0)
                        })?
                    {
                        Ok(name.clone())
                    } else {
                        Err(error)
                    }
                }
            })
            .transpose()?;
        let upper = if let Some(before) = before {
            self.conn
                .query_row(
                    "SELECT sequence FROM project_copies WHERE id=?1 AND project=?2",
                    params![before, project],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .ok_or_else(|| invalid(UNAVAILABLE))?
        } else {
            i64::MAX
        };
        let mut statement = self.conn.prepare(
            "SELECT c.id,c.project,c.details,c.request_key,c.source_identity FROM project_copies c
             WHERE c.sequence<?1 AND json_extract(c.setup,'$') IS NOT 'removed'
               AND (c.project=?2 AND (?3 IS NULL OR c.id=?3) OR EXISTS (
                 SELECT 1 FROM tasks t WHERE (t.group_id=?4 OR t.id=?5) AND t.copy->>'$.copy_id'=c.id))
             ORDER BY c.sequence DESC LIMIT ?6",
        )?;
        let mut rows = statement.query(params![upper, project, id, group, task, PAGE_SIZE as i64 + 1])?;
        let mut copies = Vec::new();
        while let Some(row) = rows.next()? {
            copies.push(self.removal_copy(row)?);
        }
        if copies.is_empty() && !matches!(target, ReviewCopies::Project { .. }) {
            return Err(invalid(UNAVAILABLE));
        }
        let next = if copies.len() > PAGE_SIZE {
            if !matches!(target, ReviewCopies::Project { .. }) {
                return Err(invalid(UNAVAILABLE));
            }
            copies.pop();
            copies.last().map(|copy| copy.id.clone())
        } else {
            None
        };
        Ok((copies, next))
    }

    fn removal_copy(&self, row: &rusqlite::Row<'_>) -> Result<ProjectCopy> {
        let copy = read_copy(&row.get::<_, String>(2)?)?;
        let copies = self.copies_directory()?;
        let state = copies.parent().ok_or_else(|| invalid(UNAVAILABLE))?;
        let source = Path::new(&copy.source.path);
        if copy.id != row.get::<_, String>(0)?
            || copy.project != row.get::<_, String>(1)?
            || copy.key != row.get::<_, String>(3)?
            || copy.source.identity != row.get::<_, String>(4)?
            || !copy.id.starts_with("c-")
            || !copy.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || copies.join(&copy.id).to_str() != Some(&copy.working.path)
            || copy.source.identity == copy.working.identity
            || !source.is_absolute()
            || source.components().any(|part| part == std::path::Component::ParentDir)
            || source.starts_with(state)
            || state.starts_with(source)
        {
            return Err(invalid(UNAVAILABLE));
        }
        Ok(copy)
    }

    fn check_giver(&self, caller: &str, target: &ReviewCopies, copy: &ProjectCopy) -> Result<()> {
        let (task, group) = match target {
            ReviewCopies::Task { task } => (Some(task), None),
            ReviewCopies::Group { group } => (None, Some(group)),
            _ => return Err(invalid(UNAVAILABLE)),
        };
        let giver = copy.from.last().ok_or_else(|| invalid(UNAVAILABLE))?;
        let matches = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks t JOIN task_groups g ON g.id=t.group_id
             JOIN threads parent ON parent.id=g.parent_thread JOIN threads child ON child.id=t.child_thread
             JOIN thread_launches l ON l.thread=child.id
             WHERE (t.id=?1 OR g.id=?2) AND g.parent_thread=?3 AND t.cwd=?4 AND g.folder_id=?5
               AND parent.cwd=t.cwd AND NOT parent.archived AND child.copy_id=?6 AND child.cwd=?7
               AND child.project_id=?8 AND l.folder_identity=?9 AND t.copy->>'$.copy_id'=?6
               AND t.copy->>'$.copy_path'=?7 AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=child.id)
               AND (SELECT first.copy->>'$.copy_id'=?6 AND original.parent_thread=parent.id
                    FROM tasks first JOIN task_groups original ON original.id=first.group_id
                    WHERE first.child_thread=child.id ORDER BY original.seq,first.position LIMIT 1))",
            params![
                task,
                group,
                caller,
                giver.path,
                giver.identity,
                copy.id,
                copy.working.path,
                copy.project,
                copy.working.identity
            ],
            |row| row.get::<_, bool>(0),
        )?;
        if !matches {
            return Err(invalid(UNAVAILABLE));
        }
        Ok(())
    }

    fn uses_copy(
        &self,
        copy: &ProjectCopy,
        users: &[String],
        group: Option<&str>,
        revision: Option<(&str, u64)>,
    ) -> Result<Option<String>> {
        let (original, turn) = revision.unzip();
        let reason: Option<i64> = self.conn.query_row(
            "WITH users AS (SELECT value AS id FROM json_each(?1))
             SELECT CASE
               WHEN EXISTS(SELECT 1 FROM launch_requests WHERE preparing_copy=?2 AND thread IS NOT NULL) THEN 1
               WHEN EXISTS(SELECT 1 FROM turns WHERE state='working' AND thread_id IN users)
                 OR EXISTS(SELECT 1 FROM subagents WHERE state='working' AND thread_id IN users)
                 OR EXISTS(SELECT 1 FROM requests WHERE state='waiting' AND thread_id IN users) THEN 2
               WHEN EXISTS(SELECT 1 FROM acts WHERE state='background' AND thread_id IN users)
                 OR EXISTS(SELECT 1 FROM subagent_acts WHERE state='background' AND thread_id IN users) THEN 3
               WHEN EXISTS(SELECT 1 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                  WHERE (t.ended_at IS NULL OR t.state='interrupted' AND g.delivery='held' AND NOT EXISTS(
                      SELECT 1 FROM tasks first JOIN task_groups origin ON origin.id=first.group_id
                      WHERE first.id=?5 AND origin.parent_thread=g.parent_thread AND t.copy->>'$.copy_id'=?2
                        AND t.child_thread=first.child_thread AND t.child_turn>=first.child_turn AND t.child_turn<?6))
                    AND (t.child_thread IN users OR t.copy->>'$.copy_id'=?2 OR g.parent_thread IN users
                      OR t.cwd=?3 OR (t.cwd>=?3||'/' AND t.cwd<?3||'0') OR g.id=?4 AND t.state='starting'))
                 OR EXISTS(SELECT 1 FROM task_groups WHERE parent_thread IN users AND delivery IN ('collecting','held','ready'))
                 OR EXISTS(SELECT 1 FROM waiting_tasks w JOIN tasks t ON t.id=w.task
                     JOIN task_prerequisites p ON p.task=t.id JOIN tasks earlier ON earlier.id=p.prerequisite
                     WHERE t.ended_at IS NULL AND (earlier.copy->>'$.copy_id'=?2
                         OR w.assignment->>'$.continue_child' IN users)) THEN 4
               WHEN EXISTS(SELECT 1 FROM waits WHERE thread_id IN users) THEN 5
               WHEN EXISTS(SELECT 1 FROM queued WHERE thread_id IN users AND state IN ('queued','steering','confirming')) THEN 6
             END",
            params![encode(&users)?,copy.id,copy.working.path,group,original,turn.map(|n| n as i64)], |row| row.get(0)
        )?;
        Ok(reason.map(|reason| {
            match reason {
                1 => RESERVED,
                2 => TURN,
                3 => COMMAND,
                4 => WAIT,
                5 => "A thread here has a wait or schedule. End it before removing the copy.",
                _ => "A message is waiting in this copy. Send it or take it back first.",
            }
            .to_owned()
        }))
    }

    pub(crate) fn removal_plan(&self, target: ReviewCopies, caller: Option<&str>) -> Result<Plan> {
        self.review_plan(target, caller, None)
    }

    pub(crate) fn version_plan(&self, parent: &str, task: &str, revised: Option<u64>) -> Result<Plan> {
        self.review_plan(
            ReviewCopies::Task { task: task.into() },
            Some(parent),
            revised.map(|turn| (task, turn)),
        )
    }

    fn review_plan(&self, target: ReviewCopies, caller: Option<&str>, revision: Option<(&str, u64)>) -> Result<Plan> {
        let (copies, before) = self.copies_to_review(&target)?;
        let mut parents = BTreeSet::new();
        let mut rows = Vec::new();
        let mut users = Vec::new();
        let mut used = Vec::new();
        let mut prepared_only = BTreeSet::new();
        for copy in copies {
            if let Some(caller) = caller {
                self.check_giver(caller, &target, &copy)?;
            }
            let threads = self.copy_threads(&copy)?;
            let ids = threads.iter().map(|user| user.thread.clone()).collect::<Vec<_>>();
            let mut groups = self.conn.prepare_cached(
                "SELECT DISTINCT g.parent_thread,g.id,t.copy->>'$.alternative.chosen' FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 WHERE t.copy->>'$.copy_id'=?1 ORDER BY g.seq",
            )?;
            let mut groups = groups.query([&copy.id])?;
            let mut group = match &target {
                ReviewCopies::Group { group } => Some(group.clone()),
                _ => None,
            };
            let mut chosen = None;
            while let Some(row) = groups.next()? {
                parents.insert(row.get::<_, String>(0)?);
                if let Some(saved) = row.get::<_, Option<String>>(2)? {
                    chosen = Some(serde_json::from_str(&saved).map_err(|_| invalid(UNAVAILABLE))?);
                }
                if group.is_none() {
                    group = Some(row.get(1)?);
                }
            }
            let setup = self.copy_setup(&copy)?;
            used.push(setup == Some(CopySetup::Used));
            let mut blocked = match setup {
                None | Some(CopySetup::Used) => self.uses_copy(
                    &copy,
                    &ids,
                    match &target {
                        ReviewCopies::Group { group } => Some(group),
                        _ => None,
                    },
                    revision,
                )?,
                Some(CopySetup::Removed) => return Err(invalid(COPY_REMOVED)),
                Some(CopySetup::Removing(_)) => Some(REMOVING.into()),
                _ => Some(RESERVED.into()),
            };
            if blocked.is_none()
                && self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM launch_requests WHERE preparing_copy=?1)",
                    [&copy.id],
                    |row| row.get::<_, bool>(0),
                )?
            {
                if caller.is_none()
                    && matches!(target, ReviewCopies::Copy { .. } | ReviewCopies::Project { .. })
                    && setup.is_none()
                    && ids.is_empty()
                    && group.is_none()
                    && matches!(copy.start, CopyStart::RecoveryPoint(_))
                {
                    prepared_only.insert(copy.id.clone());
                } else {
                    blocked = Some(RESERVED.into());
                }
            }
            rows.push(ReviewedCopy {
                copy,
                chosen,
                used_by: threads.into_iter().next(),
                group,
                bytes: None,
                work: CopyWork::Unchecked,
                blocked,
            });
            users.push(ids);
        }
        let review = CopyReview {
            target,
            copies: rows,
            before,
            confirmation: None,
            discard: false,
        };
        Ok(Plan {
            review,
            users,
            parents: parents.into_iter().collect(),
            used,
            prepared_only,
        })
    }

    pub(crate) fn begin_removal(&self, plan: &Plan, caller: Option<&str>, seals: &[String]) -> Result<Vec<Approved>> {
        let approved = plan.approved(seals)?;
        self.with_full_sync(|| self.reserve_removal(plan, caller, &approved))?;
        Ok(approved)
    }

    pub(crate) fn begin_retention(&self, plan: &Plan, inspection: &Inspection) -> Result<Vec<Approved>> {
        if !inspection.clean()
            || !matches!(plan.review.target, ReviewCopies::Copy { .. })
            || inspection.review.target != plan.review.target
        {
            return Err(invalid(CHANGED));
        }
        let mut approved = plan.approved(&inspection.seals)?;
        let [entry] = approved.as_mut_slice() else {
            return Err(invalid(CHANGED));
        };
        if entry.copy != inspection.review.copies[0].copy {
            return Err(invalid(CHANGED));
        }
        entry.removal.automatic = true;
        self.with_full_sync(|| self.reserve_removal(plan, None, &approved))?;
        Ok(approved)
    }

    fn selected_for_return(&self, copy: &ProjectCopy) -> Result<bool> {
        Ok(self.conn.query_row(
            &format!(
                "WITH choices AS (
                    SELECT delegate FROM queued WHERE state IN ('queued','steering','confirming') AND delegate IS NOT NULL
                    UNION ALL SELECT delegate FROM turns WHERE state='working' AND delegate IS NOT NULL
                 )
                 SELECT EXISTS(SELECT 1 FROM choices, json_each(choices.delegate,'$.saved.members') member
                    WHERE member.value->>'$.continue_child' IN (SELECT id FROM threads WHERE {USES_COPY}))"
            ),
            params![copy.id, copy.working.path],
            |row| row.get(0),
        )?)
    }

    fn reserve_removal(&self, plan: &Plan, caller: Option<&str>, approved: &[Approved]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        if self.removal_plan(plan.review.target.clone(), caller)? != *plan {
            return Err(invalid(CHANGED));
        }
        for item in approved {
            let copy = &item.copy;
            if item.removal.automatic && self.selected_for_return(copy)? {
                return Err(invalid(CHANGED));
            }
            if tx.execute(
                "UPDATE project_copies SET setup=?2 WHERE id=?1 AND (setup IS NULL OR setup=?3)",
                params![
                    copy.id,
                    encode(&CopySetup::Removing(item.removal.clone()))?,
                    encode(&CopySetup::Used)?
                ],
            )? != 1
            {
                return Err(invalid(CHANGED));
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn interrupted_removals(&self) -> Result<Recovery> {
        let mut statement = self.conn.prepare(
            "SELECT id,project,details,request_key,source_identity,setup->>'$.removing.batch' FROM project_copies
             WHERE json_extract(setup,'$.removing') IS NOT NULL ORDER BY setup->>'$.removing.batch',sequence",
        )?;
        let mut rows = statement.query([])?;
        let mut pending = Vec::new();
        let mut held = BTreeSet::new();
        while let Some(row) = rows.next()? {
            let batch: String = row.get(5)?;
            if let Ok(copy) = self.removal_copy(row)
                && let Ok(Some(CopySetup::Removing(removal))) = self.copy_setup(&copy)
                && removal.batch == batch
            {
                pending.push(Approved { copy, removal });
            } else {
                held.insert(batch);
            }
        }
        pending.retain(|item| !held.contains(&item.removal.batch));
        Ok(Recovery {
            pending,
            held: !held.is_empty(),
        })
    }

    pub(crate) fn settle_removals(&self, entries: &[Approved], outcomes: &[Outcome]) -> Result<Settled> {
        if entries.len() != outcomes.len() {
            return Err(invalid(CHANGED));
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut affected = Settled::default();
        for (item, outcome) in entries.iter().zip(outcomes) {
            let copy = &item.copy;
            let removed = match outcome {
                Outcome::Interrupted => continue,
                Outcome::Kept(_) => false,
                Outcome::Removed => true,
            };
            let next = if removed {
                Some(CopySetup::Removed)
            } else {
                item.removal.used.then_some(CopySetup::Used)
            };
            if tx.execute(
                "UPDATE project_copies SET setup=?2,branch=CASE WHEN ?3 THEN NULL ELSE branch END
                 WHERE id=?1 AND setup=?4 AND json_extract(details,'$.working.identity')=?5",
                params![
                    copy.id,
                    next.as_ref().map(encode).transpose()?,
                    removed,
                    encode(&CopySetup::Removing(item.removal.clone()))?,
                    copy.working.identity
                ],
            )? != 1
            {
                return Err(invalid(CHANGED));
            }
            if removed {
                tx.execute(
                    "UPDATE launch_requests SET preparing_copy=NULL WHERE preparing_copy=?1 AND thread IS NULL",
                    [&copy.id],
                )?;
                affected
                    .threads
                    .extend(self.copy_threads(copy)?.into_iter().map(|user| user.thread));
                let mut stmt = tx.prepare(
                    "SELECT DISTINCT g.parent_thread,g.id FROM task_groups g JOIN tasks t ON t.group_id=g.id WHERE t.copy->>'$.copy_id'=?1"
                )?;
                let rows = stmt.query_map([&copy.id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (parent, group) = row?;
                    affected.threads.insert(parent.clone());
                    affected.groups.insert((parent, group));
                }
                tx.execute(
                    "UPDATE tasks SET copy=json_set(copy,'$.copy_removed',json('true')) WHERE copy->>'$.copy_id'=?1",
                    [&copy.id],
                )?;
            }
        }
        tx.commit()?;
        Ok(affected)
    }
}
