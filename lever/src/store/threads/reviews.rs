use super::returns::{Arrival, HOLD_RETURNS, STILL_REPORTS, TO_REPORT};
use super::{
    GroupStop, NewThread, REVIEW_THREADS, ReviewFolder, ReviewGroup, ReviewPlan, ReviewResult, ReviewReturn, Store,
    TASK_COLUMNS, TaskConditions, TaskEvidence, TaskProgress, TaskResultPage, TurnOrigin, first_line_preview,
    task_summary,
};
use crate::harness::{REVIEW_ACCESS, ReviewSession};
use crate::observation::Observation;
use crate::sys;
use crowbar_protocol::lever::{
    MAX_ACTIVE_REVIEWS, REVIEW_EXCERPT_BYTES, ReviewAssignment, ReviewEvidence, ReviewMember, ReviewMembers,
    ReviewReceipt, ReviewTools, ReviewTurn, TaskChild, TaskKind, TaskReport, TaskState, TaskSummary, TurnDelegate,
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const HAS_WORKING_ASSIGNMENT: &str = "EXISTS (
    SELECT 1 FROM tasks live WHERE live.group_id=g.id AND live.ended_at IS NULL
      AND live.stop_scope IS NULL AND live.child_thread NOT IN (SELECT child_thread FROM promotions))";

const REPORTED: &str = "EXISTS (SELECT 1 FROM tasks told WHERE told.group_id=g.id AND told.return_turn=?3)";

const RESULT_COLUMNS: &str = "c.done_when,c.stop_when,t.person_chose,
    t.ended_at IS NOT NULL AND c.state IS NOT 'done' AS unfinished,
    CASE WHEN t.state IN ('failed','stopped') AND t.child_thread IS NOT NULL THEN NOT EXISTS (
        SELECT 1 FROM undispatched_attempts u WHERE u.thread_id=t.child_thread AND u.turn_number=t.child_turn
          AND u.review_admission IN ('initial','resume')) END AS prompt_sent,
    CASE WHEN t.state='failed' AND c.state='failed' THEN (
        SELECT substr(a.title,1,512) FROM acts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number
          AND a.kind<>'question' AND NOT EXISTS (SELECT 1 FROM requests q
            WHERE q.thread_id=a.thread_id AND q.turn_number=a.turn_number AND q.act_id=a.id)
        ORDER BY a.seq DESC LIMIT 1) END AS failed_act";

const PARTIAL_ANSWER: &str = "COALESCE(
    (SELECT p.answer FROM interrupted_progress p WHERE p.task=t.id),
    CASE WHEN t.state='failed' AND c.state='failed' THEN c.answer END)";

const TOLD_TURN: &str = "COALESCE(t.return_turn,t.read_turn,(
    SELECT COALESCE(g.heard_turn,g.parent_turn) FROM task_arrivals WHERE task=t.id AND arrival='never'))";

pub(super) const CHOICE_CAN_STAND: &str = "t.person_chose IS NOT 0 AND t.state<>'done'
    AND (t.ended_at IS NOT NULL OR t.stop_scope IS NOT NULL OR EXISTS (
        SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread AND c.turn_number=t.child_turn
          AND c.state NOT IN ('working','done')))";

fn standing_choices_of(columns: &str) -> String {
    format!(
        "SELECT {columns} FROM task_groups g JOIN tasks t ON t.group_id=g.id
         WHERE g.parent_thread=?1 AND g.parent_turn<=?2 AND {CHOICE_CAN_STAND}
           AND ({STILL_REPORTS} OR (t.replaced_turn IS NULL OR t.replaced_turn>=?2)
             AND (g.heard_turn IS ?2 OR NOT EXISTS (
               SELECT 1 FROM turns p WHERE p.thread_id=g.parent_thread AND p.turn_number<=?2
                 AND p.turn_number>{TOLD_TURN} AND p.from_person)))"
    )
}

fn request_hash(request: &ReviewGroup) -> String {
    let mut hash = Sha256::new();
    if matches!(request.assignment, crate::store::AssignmentKind::Desktop) {
        hash.update(b"desktop");
    }
    if let crate::store::AssignmentKind::Work(work) = &request.assignment {
        hash.update(b"work");
        if let Some(child) = &work.reuse_child {
            hash.update((child.len() as u64).to_le_bytes());
            hash.update(child);
        }
        for file in &work.files {
            hash.update(b"file");
            hash.update((file.len() as u64).to_le_bytes());
            hash.update(file);
        }
    }
    if let Some(research) = request.research() {
        hash.update(b"research");
        if research.collaborate {
            hash.update(b"collaboration");
            hash.update([u8::from(research.inherit)]);
        }
        let context = research.context.as_deref().unwrap_or_default();
        hash.update((context.len() as u64).to_le_bytes());
        hash.update(context);
        if let Some(child) = &research.reuse_child {
            hash.update(b"reuse child");
            hash.update((child.len() as u64).to_le_bytes());
            hash.update(child);
        }
    }
    if request.report != TaskReport::Each {
        hash.update(b"report");
        hash.update(request.report.as_str());
    }
    let named = request.purpose.is_some() || request.assignments.iter().any(|a| a.purpose.is_some());
    if named {
        hash.update(b"review purposes");
    }
    let conditions = request.assignments.iter().any(ReviewAssignment::has_conditions);
    if conditions {
        hash.update(b"assignment conditions");
    }
    let tools = request.assignments.iter().any(|a| a.tools.is_some());
    if tools {
        hash.update(b"assignment tools");
    }
    let mut field = |value: &str| {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    };
    for choice in &request.assignments {
        field(&choice.instance);
        field(&choice.model);
        field(&choice.effort);
        field(&choice.brief);
        if tools {
            field(choice.tools.map_or("", ReviewTools::id));
        }
        if conditions {
            field(choice.done_when.as_deref().unwrap_or_default());
            field(choice.stop_when.as_deref().unwrap_or_default());
        }
    }
    if named {
        field(request.purpose.as_deref().unwrap_or_default());
        for choice in &request.assignments {
            field(choice.purpose.as_deref().unwrap_or_default());
        }
    }
    format!("{:x}", hash.finalize())
}

fn receipt(request: &ReviewGroup, group: String, tasks: &[TaskSummary]) -> ReviewReceipt {
    let mut members: Vec<_> = tasks
        .iter()
        .map(|task| ReviewMember {
            task: task.id.clone(),
            child: task.child.as_ref().map(|c| c.thread.clone()),
            refusal: task.error.clone().filter(|_| task.state == TaskState::Refused),
            overlaps: task.overlaps.clone(),
        })
        .collect();
    ReviewReceipt {
        thread: request.thread.clone(),
        turn: request.turn,
        key: request.key.clone(),
        group,
        members: if members.len() == 1 {
            ReviewMembers::One(members.remove(0))
        } else {
            ReviewMembers::Group { tasks: members }
        },
    }
}

fn review_result(row: &rusqlite::Row<'_>, offset: u32) -> rusqlite::Result<ReviewResult> {
    let bytes = row.get::<_, Option<Vec<u8>>>("excerpt")?;
    let truncated = bytes.as_ref().is_some_and(|b| b.len() > REVIEW_EXCERPT_BYTES);
    let mut task = task_summary(row)?;
    let mut answer = bytes.map(|mut bytes| {
        if task.ended.is_none() {
            let text = String::from_utf8_lossy(&bytes);
            text[text.ceil_char_boundary(text.len().saturating_sub(REVIEW_EXCERPT_BYTES))..].to_owned()
        } else {
            bytes.truncate(REVIEW_EXCERPT_BYTES);
            bytes.utf8_chunks().next().map_or("", |chunk| chunk.valid()).to_owned()
        }
    });
    let activity = task.activity.take().or(first_line_preview(row.get("failed_act")?));
    let partial = if row.get::<_, bool>("unfinished")? {
        answer.take().filter(|text| !text.is_empty()).or(activity)
    } else {
        None
    };
    let next_task_result = answer
        .as_ref()
        .filter(|_| truncated && task.ended.is_some())
        .map(|text| TaskResultPage {
            task: task.id.clone(),
            offset: offset + text.len() as u32,
        });
    task.activity = None;
    task.recovery = None;
    task.report = TaskReport::Group;
    task.discussion = None;
    task.excerpt = None;
    task.at = None;
    task.seq = None;
    let done_when = row.get::<_, Option<String>>("done_when")?;
    let stop_when = row.get::<_, Option<String>>("stop_when")?;
    Ok(ReviewResult {
        task,
        untrusted_evidence: true,
        files: None,
        conditions: (done_when.is_some() || stop_when.is_some()).then_some(TaskConditions { done_when, stop_when }),
        prompt_sent: row.get("prompt_sent")?,
        person_chose_target: row.get("person_chose")?,
        answer,
        partial,
        truncated,
        next_task_result,
    })
}

impl Store {
    pub(crate) fn group_to_stop(
        &self,
        parent: &str,
        group: &str,
        by_person: bool,
    ) -> Result<Option<GroupStop>, String> {
        let failed = |e| format!("could not check the task group: {e}");
        let mut query = self
            .conn
            .prepare(
                "SELECT t.child_thread,t.child_turn
             FROM task_groups g JOIN threads p ON p.id=g.parent_thread
             LEFT JOIN tasks t ON t.group_id=g.id AND t.ended_at IS NULL AND NOT g.stopped
               AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
             WHERE g.parent_thread=?1 AND g.id=?2
               AND (g.stopped OR g.delivery IN ('collecting','ready','held') OR t.id IS NOT NULL)
               AND (?3 OR NOT EXISTS (SELECT 1 FROM tasks m WHERE m.group_id=g.id AND m.cwd<>p.cwd))
             ORDER BY t.position",
            )
            .map_err(failed)?;
        let members = query
            .query_map(params![parent, group, by_person], |r| {
                let Some(thread) = r.get(0)? else { return Ok(None) };
                Ok(Some(TaskChild {
                    thread,
                    turn: r.get::<_, i64>(1)? as u64,
                }))
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok((!members.is_empty()).then(|| GroupStop {
            parent: parent.into(),
            group: group.into(),
            children: members.into_iter().flatten().collect(),
            by_person,
        }))
    }

    pub(crate) fn stop_group(&self, stop: &GroupStop, now: i64) -> Result<Vec<TaskSummary>, String> {
        self.all_or_none("stop the task group", || {
            let changed = self
                .conn
                .execute(
                    "UPDATE task_groups SET delivery='suppressed',stopped=1
                 WHERE parent_thread=?1 AND id=?2 AND delivery<>'delivered' AND NOT stopped",
                    params![stop.parent, stop.group],
                )
                .map_err(|e| format!("could not suppress the group return: {e}"))?;
            if changed == 0 {
                return Ok(Vec::new());
            }
            if !stop.by_person {
                self.stopped_by_parent(&stop.group)?;
            }
            self.conn
                .execute(
                    "UPDATE tasks SET stop_scope=COALESCE(stop_scope,'task'),
                    stop_queue_through=CASE WHEN ?2 THEN (SELECT MAX(seq) FROM queued) END,
                    state=CASE WHEN child_thread IS NULL THEN 'stopped' ELSE state END,
                    ended_at=CASE WHEN child_thread IS NULL THEN ?3 ELSE NULL END
                 WHERE group_id=?1 AND ended_at IS NULL
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=tasks.child_thread)",
                    params![stop.group, stop.by_person, now],
                )
                .map_err(|e| format!("could not stop the group's assignments: {e}"))?;
            self.group_tasks(&stop.parent, &stop.group)
        })
    }

    pub(crate) fn group_tasks(&self, parent: &str, group: &str) -> Result<Vec<TaskSummary>, String> {
        let failed = |e| format!("could not read the review tasks: {e}");
        self.conn
            .prepare(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM task_groups g JOIN tasks t ON g.id=t.group_id
            WHERE g.parent_thread=?1 AND g.id=?2 ORDER BY t.position"
            ))
            .map_err(failed)?
            .query_map(params![parent, group], task_summary)
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn prior_review(&self, request: &ReviewGroup) -> Result<Option<(ReviewReceipt, bool)>, String> {
        let Some((group, hash)) = self
            .conn
            .query_row(
                "SELECT id,request_hash FROM task_groups WHERE parent_thread=?1 AND parent_turn=?2 AND caller_key=?3",
                params![request.thread, request.turn as i64, request.key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| format!("could not read the review receipt: {e}"))?
        else {
            return Ok(None);
        };
        let tasks = self.group_tasks(&request.thread, &group)?;
        Ok(Some((receipt(request, group, &tasks), hash == request_hash(request))))
    }

    pub(crate) fn turn_has_other_review(&self, thread: &str, turn: u64, key: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups WHERE parent_thread=?1 AND parent_turn=?2 AND caller_key!=?3)",
                params![thread, turn as i64, key],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check existing assignments on this turn: {e}"))
    }

    /// The tasks which were not done and whose target the person chose, or may
    /// have chosen, each with that target. A choice stands until a report or
    /// the parent's own reading has told the parent, or no report will come,
    /// and the person has written since or approved work that replaces it.
    pub(crate) fn standing_choices(
        &self,
        thread: &str,
        turn: u64,
    ) -> Result<Vec<(String, TurnDelegate, TaskKind)>, String> {
        let failed = |e| format!("could not read the chosen targets: {e}");
        self.conn
            .prepare(&standing_choices_of(
                "t.id,t.instance,t.model,COALESCE(t.effort,''),g.kind",
            ))
            .map_err(failed)?
            .query_map(params![thread, turn as i64], |row| {
                let target = TurnDelegate {
                    tools: None,
                    instance: row.get(1)?,
                    name: String::new(),
                    model: row.get(2)?,
                    effort: row.get(3)?,
                };
                Ok((row.get(0)?, target, row.get::<_, String>(4)?.into()))
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Whether the person chose the target of what the parent gives on this
    /// turn. Another target needs their approval while a choice of theirs
    /// stands, so everything given then is one they chose or approved.
    fn chosen_on_turn(&self, thread: &str, turn: u64) -> Result<Option<bool>, String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT CASE
                       WHEN EXISTS (SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND delegate IS NOT NULL)
                         THEN 1
                       WHEN EXISTS ({}) THEN ({})
                       ELSE 0 END",
                    standing_choices_of("1"),
                    standing_choices_of("max(t.person_chose)")
                ),
                params![thread, turn as i64],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check who chose the target: {e}"))
    }

    pub(crate) fn task_handoff_pending(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND pending_task_move=1)
                 OR EXISTS(SELECT 1 FROM task_groups WHERE parent_thread=?1 AND delivery IN ('collecting','ready'))",
                [thread],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check pending task handoff: {e}"))
    }

    pub(crate) fn tasks_collecting(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups WHERE parent_thread=?1 AND delivery='collecting')",
                [thread],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check running tasks: {e}"))
    }

    pub(crate) fn task_folder_matches(
        &self,
        thread: &str,
        identity: &str,
        evidence: TaskEvidence<'_>,
    ) -> Result<bool, String> {
        match evidence {
            TaskEvidence::Assignment(turn) => self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 WHERE t.child_thread=?1 AND t.child_turn=?3 AND same_folder(g.folder_id,?2)
                 UNION ALL SELECT 1 FROM promotions WHERE child_thread=?1 AND child_turn=?3 AND same_folder(folder_id,?2))",
                params![thread, identity, turn as i64],
                |row| row.get(0),
            ),
            TaskEvidence::Handoff(turn) => self.conn.query_row(
                &format!(
                    "SELECT NOT EXISTS(SELECT 1 FROM task_groups g WHERE g.parent_thread=?1
                 AND (g.delivery IN ('collecting','ready') OR {REPORTED} OR {HAS_WORKING_ASSIGNMENT})
                 AND NOT same_folder(g.folder_id,?2))"
                ),
                params![thread, identity, turn as i64],
                |row| row.get(0),
            ),
            TaskEvidence::Report(turn) => self.conn.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM task_groups g WHERE g.parent_thread=?1 AND same_folder(g.folder_id,?2) AND {REPORTED})"
                ),
                params![thread, identity, turn as i64],
                |row| row.get(0),
            ),
            TaskEvidence::Result(task) => self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups g JOIN tasks t ON t.group_id=g.id
                 WHERE g.parent_thread=?1 AND same_folder(g.folder_id,?2) AND t.id=?3)",
                params![thread, identity, task],
                |row| row.get(0),
            ),
            TaskEvidence::Discussion(group) => self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups g JOIN task_discussions d ON d.group_id=g.id
                 WHERE g.parent_thread=?1 AND same_folder(g.folder_id,?2) AND g.id=?3 AND g.kind='research')",
                params![thread, identity, group],
                |row| row.get(0),
            ),
        }
        .map_err(|e| format!("could not check the task folder: {e}"))
    }

    pub(crate) fn active_reviews(&self, thread: &str) -> Result<HashSet<String>, String> {
        let failed = |e| format!("could not check the parent's tasks: {e}");
        self.conn
            .prepare(
                "SELECT DISTINCT t.child_thread FROM task_groups g JOIN tasks t ON t.group_id=g.id
             WHERE g.parent_thread=?1 AND t.child_thread NOT IN (SELECT child_thread FROM promotions)
                AND (t.ended_at IS NULL
                 OR EXISTS (SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread AND c.state='working')
                 OR EXISTS (SELECT 1 FROM queued q WHERE q.thread_id=t.child_thread
                     AND q.state IN ('queued','steering','confirming')))",
            )
            .map_err(failed)?
            .query_map([thread], |r| r.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(super) fn record_assignment(
        &self,
        thread: &str,
        turn: i64,
        admission: &str,
        done_when: Option<&str>,
        stop_when: Option<&str>,
    ) -> Result<(), String> {
        let saved = self
            .conn
            .execute(
                "UPDATE turns SET review_admission=?3,done_when=?4,stop_when=?5
             WHERE thread_id=?1 AND turn_number=?2 AND state='working' AND review_admission IS NULL",
                params![thread, turn, admission, done_when, stop_when],
            )
            .map_err(|e| format!("could not save the assignment conditions: {e}"))?;
        if saved != 1 {
            return Err("This assignment no longer matches the turn.".into());
        }
        Ok(())
    }

    pub(crate) fn record_review_source(&self, thread: &str, turn: u64, source: &Observation) -> Result<(), String> {
        let saved = self
            .conn
            .execute(
                &format!("{REVIEW_THREADS}
                 UPDATE turns SET review_source=?3 WHERE thread_id=?1 AND turn_number=?2 AND state='working'
                 AND review_source IS NULL AND EXISTS (SELECT 1 FROM reviews WHERE child_thread=?1 AND access=turns.mode)
                 AND (review_admission IS NULL OR review_admission='initial' OR EXISTS (
                    SELECT 1 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                    JOIN threads p ON p.id=g.parent_thread JOIN threads c ON c.id=t.child_thread
                    WHERE t.child_thread=?1 AND t.child_turn=?2 AND g.delivery IN ('collecting','held')
                      AND NOT p.archived AND NOT p.waits_stopped AND NOT c.archived AND NOT c.waits_stopped
                      AND t.stop_scope IS NULL AND t.ended_at IS NULL
                      AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=?1)))"),
                params![
                    thread,
                    turn as i64,
                    serde_json::to_string(source).map_err(|e| e.to_string())?
                ],
            )
            .map_err(|e| format!("could not save the review source: {e}"))?;
        if saved != 1 {
            return Err("This review no longer matches the turn.".into());
        }
        Ok(())
    }

    pub(crate) fn review_evidence(
        &self,
        thread: &str,
        task: &TaskSummary,
        current: Option<&Observation>,
    ) -> Result<Option<ReviewEvidence>, String> {
        let Some(child) = task.child.as_ref().filter(|c| c.thread == thread) else {
            return Ok(None);
        };
        let failed = |e| format!("could not read the review source: {e}");
        let mut query = self
            .conn
            .prepare(
                "SELECT turn_number, length(CAST(answer AS BLOB)), review_source, mode
             FROM turns WHERE thread_id=?1 AND turn_number IN
             (?2, (SELECT max(turn_number) FROM turns WHERE thread_id=?1))
             ORDER BY turn_number",
            )
            .map_err(failed)?;
        let mut turns = query
            .query_map(params![thread, child.turn as i64], |row| {
                let saved: Option<String> = row.get(2)?;
                let access: Option<String> = row.get(3)?;
                let source = saved
                    .and_then(|s| serde_json::from_str::<Observation>(&s).ok())
                    .zip(access)
                    .map(|(snapshot, mode)| snapshot.compare(current, mode));
                Ok(ReviewTurn {
                    turn: row.get::<_, i64>(0)? as u64,
                    answer_bytes: row.get::<_, i64>(1)? as u64,
                    source,
                })
            })
            .map_err(failed)?;
        let Some(assigned) = turns
            .next()
            .transpose()
            .map_err(failed)?
            .filter(|t| t.turn == child.turn)
        else {
            return Ok(None);
        };
        let return_turn = self
            .conn
            .query_row(
                "SELECT COALESCE(return_turn,read_turn) FROM tasks WHERE id=?1",
                [&task.id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .map_err(failed)?
            .and_then(|turn| turn.try_into().ok());
        Ok(Some(ReviewEvidence {
            task: task.id.clone(),
            return_turn,
            outcome: task.state.clone(),
            assigned,
            latest: turns.next().transpose().map_err(failed)?,
            checked: current.map(|c| c.at),
            revision: current.and_then(|c| c.revision.clone()),
        }))
    }

    pub(crate) fn desktop_assignment(&self, child: &str) -> Result<Option<(String, u64)>, String> {
        self.conn
            .query_row(
                "SELECT g.parent_thread,t.child_turn FROM tasks t
             JOIN task_groups g ON g.id=t.group_id
             JOIN turns a ON a.thread_id=t.child_thread AND a.turn_number=t.child_turn
             JOIN threads c ON c.id=t.child_thread JOIN threads p ON p.id=g.parent_thread
             WHERE t.child_thread=?1 AND g.kind='desktop' AND a.origin='desktop'
               AND a.review_admission IS NOT NULL AND a.state='working'
               AND t.state='working' AND t.ended_at IS NULL AND t.stop_scope IS NULL
               AND NOT g.stopped AND NOT p.archived AND NOT p.waits_stopped
               AND NOT c.archived AND NOT c.waits_stopped AND p.cwd=t.cwd AND c.cwd=t.cwd
               AND c.harness_instance=t.instance AND c.model=t.model AND c.effort=t.effort
               AND c.mode=t.access AND t.access=?2
               AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.id)",
                params![child, REVIEW_ACCESS.id()],
                |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)),
            )
            .optional()
            .map_err(|e| format!("could not verify the desktop assignment: {e}"))
    }

    pub(crate) fn review_session(&self, thread: &str, instance: &str) -> Result<Option<ReviewSession>, String> {
        self.conn
            .query_row(
                &format!(
                    "{REVIEW_THREADS} SELECT instance,model,effort,cwd,access,
                      (SELECT review_tools FROM threads WHERE id=?1),discussion_profile FROM reviews WHERE child_thread=?1 AND kind<>'work'
                      UNION ALL SELECT instance,model,effort,cwd,access,NULL,0 FROM thread_sides WHERE child=?1 AND read_only=1"
                ),
                [thread],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        ReviewSession {
                            collaborate: row.get(6)?,
                            tools: None,
                            model: row.get(1)?,
                            effort: row.get(2)?,
                            cwd: row.get(3)?,
                        },
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not check the review assignment: {e}"))?
            .map(|(id, mut session, access, tools)| {
                if let Some(tools) = tools {
                    session.tools = Some(ReviewTools::parse(&tools).ok_or("The saved review tools are unknown.")?);
                }
                if id != instance || access != crate::harness::REVIEW_ACCESS.id() {
                    return Err("The harness or access does not match the review.".into());
                }
                Ok(session)
            })
            .transpose()
    }

    pub(crate) fn research_session(
        &self,
        request: &ReviewGroup,
        folder: &ReviewFolder,
        continuation_key: &str,
    ) -> Result<Option<String>, String> {
        let (Some(child), [choice]) = (request.reuse_child(), request.assignments.as_slice()) else {
            return Ok(None);
        };
        self.conn.query_row(
            "SELECT c.harness_session_id FROM threads c
             JOIN tasks t ON t.child_thread=c.id AND t.child_turn=(SELECT max(child_turn) FROM tasks WHERE child_thread=c.id)
             JOIN task_groups g ON g.id=t.group_id
             WHERE c.id=?1 AND g.parent_thread=?2 AND t.ended_at IS NOT NULL AND g.kind IN ('review','research')
               AND EXISTS(SELECT 1 FROM task_discussions d WHERE d.group_id=g.id)=?10
               AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.id)
               AND c.archived=0 AND c.waits_stopped=0 AND c.needs_history=0 AND c.needs_handoff=0
               AND (g.folder_id IS NULL OR same_folder(g.folder_id,?9))
               AND c.cwd=?3 AND t.cwd=c.cwd AND c.harness_instance=?4 AND t.instance=c.harness_instance
               AND c.session_instance=c.harness_instance AND c.session_continuation_key=?5 AND c.harness_session_id<>''
               AND c.model=?6 AND t.model=c.model AND c.effort=?7 AND t.effort=c.effort
               AND c.mode=?8 AND t.access=c.mode
               AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=c.id AND state='working')
               AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id=c.id AND state IN ('queued','steering','confirming'))
               AND NOT EXISTS (SELECT 1 FROM requests WHERE thread_id=c.id AND state='waiting')
               AND NOT EXISTS (SELECT 1 FROM subagents WHERE thread_id=c.id AND state='working')",
            params![child,request.thread,folder.cwd,choice.instance,continuation_key,choice.model,choice.effort,REVIEW_ACCESS.id(),folder.identity,request.collaborating()],
            |row| row.get(0)
        ).optional().map_err(|e| format!("could not check the child's session: {e}"))
    }

    pub(crate) fn work_session(&self, request: &ReviewGroup, folder: &ReviewFolder) -> Result<Option<String>, String> {
        let (Some(child), [choice]) = (request.reuse_child(), request.assignments.as_slice()) else {
            return Ok(None);
        };
        self.conn
            .query_row(
                "SELECT c.harness_session_id FROM threads c
                 JOIN tasks t ON t.child_thread=c.id AND t.child_turn=(SELECT max(child_turn) FROM tasks WHERE child_thread=c.id)
                 JOIN task_groups g ON g.id=t.group_id
                 WHERE c.id=?1 AND g.parent_thread=?2 AND g.kind='work' AND t.ended_at IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.id)
                   AND NOT c.archived AND NOT c.waits_stopped AND NOT c.needs_history AND NOT c.needs_handoff
                   AND same_folder(g.folder_id,?4) AND c.cwd=?3 AND t.cwd=c.cwd
                   AND c.harness_instance=?5 AND c.session_instance=c.harness_instance AND c.harness_session_id<>''
                   AND c.model=?6 AND c.effort=?7
                   AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=c.id AND state='working')
                   AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id=c.id AND state IN ('queued','steering','confirming'))
                   AND NOT EXISTS (SELECT 1 FROM requests WHERE thread_id=c.id AND state='waiting')
                   AND NOT EXISTS (SELECT 1 FROM subagents WHERE thread_id=c.id AND state='working')",
                params![
                    child,
                    request.thread,
                    folder.cwd,
                    folder.identity,
                    choice.instance,
                    choice.model,
                    choice.effort
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("could not check the child's session: {e}"))
    }

    pub(crate) fn is_work_group(&self, group: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups WHERE id=?1 AND kind='work')",
                [group],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check the group's kind: {e}"))
    }

    /// Whether everything `evidence` hands to the parent came from children
    /// that worked with the parent's own access.
    pub(crate) fn only_work_evidence(&self, thread: &str, evidence: &TaskEvidence<'_>) -> Result<bool, String> {
        let group = "SELECT count(*)>0 AND count(*)=sum(g.kind='work') FROM task_groups g WHERE g.parent_thread=?1";
        match evidence {
            TaskEvidence::Report(turn) => self.conn.query_row(
                &format!("{group} AND {REPORTED}"),
                params![thread, None::<i64>, *turn as i64],
                |row| row.get(0),
            ),
            TaskEvidence::Handoff(turn) => self.conn.query_row(
                &format!(
                    "{group} AND (g.delivery IN ('collecting','ready') OR {REPORTED} OR {HAS_WORKING_ASSIGNMENT})"
                ),
                params![thread, None::<i64>, *turn as i64],
                |row| row.get(0),
            ),
            TaskEvidence::Result(task) => self.conn.query_row(
                &format!("{group} AND g.id=(SELECT group_id FROM tasks WHERE id=?2)"),
                params![thread, task],
                |row| row.get(0),
            ),
            TaskEvidence::Assignment(_) | TaskEvidence::Discussion(_) => return Ok(false),
        }
        .map_err(|e| format!("could not check what the tasks could do: {e}"))
    }

    pub(crate) fn begin_review(
        &self,
        request: &ReviewGroup,
        folder: &ReviewFolder,
        plans: &[ReviewPlan],
        by_person: bool,
        now: i64,
    ) -> Result<(ReviewReceipt, Vec<TaskSummary>), String> {
        let cwd = folder.cwd.as_str();
        let group = format!("g-{}", sys::random_hex(12));
        let count = plans.iter().filter(|p| !matches!(p, ReviewPlan::Refused(_))).count();
        self.all_or_none("record the review", || {
            if count == 0
                || matches!(request.assignment, crate::store::AssignmentKind::Desktop)
                    && !matches!(plans, [ReviewPlan::Launch { .. }])
                || plans.len() != request.assignments.len()
                || plans.len() > MAX_ACTIVE_REVIEWS
                || self.active_reviews(&request.thread)?.len() + count > MAX_ACTIVE_REVIEWS
                || self.task_parent(&request.thread)?.is_some()
            {
                return Err("This parent cannot take the requested reviews.".into());
            }
            let person_chose = if by_person {
                Some(true)
            } else {
                self.chosen_on_turn(&request.thread, request.turn)?
            };
            for task in &request.replaces {
                self.conn
                    .execute(
                        &format!(
                            "UPDATE tasks SET replaced_turn=?2 WHERE id=?3 AND id IN ({})",
                            standing_choices_of("t.id")
                        ),
                        params![request.thread, request.turn as i64, task],
                    )
                    .map_err(|e| format!("could not record which chosen target this replaces: {e}"))?;
            }
            self.conn
                .execute(
                    "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,delivery,
                                           created_at,purpose,kind,folder_id,report)
                 SELECT ?1,?2,?3,?4,?5,CASE WHEN waits_stopped THEN 'suppressed' ELSE 'collecting' END,?6,?7,?8,?9,?10
                 FROM threads WHERE id=?2 AND archived=0",
                    params![
                        group,
                        request.thread,
                        request.turn as i64,
                        request.key,
                        request_hash(request),
                        now,
                        request.purpose,
                        request.kind().as_str(),
                        folder.identity,
                        request.report.as_str(),
                    ],
                )
                .map_err(|e| format!("could not save the review group: {e}"))?;
            if request.collaborating() {
                self.conn
                    .execute("INSERT INTO task_discussions (group_id) VALUES (?1)", [&group])
                    .map_err(|e| format!("could not start the task discussion: {e}"))?;
            }
            for (index, (choice, plan)) in request.assignments.iter().zip(plans).enumerate() {
                let id = format!("task-{}", sys::random_hex(12));
                let mode = match plan {
                    ReviewPlan::Work { mode, .. } => mode.clone(),
                    _ => REVIEW_ACCESS.id(),
                };
                let (state, child, turn, ended, error) = match plan {
                    ReviewPlan::Launch {
                        tools,
                        child,
                        name,
                        continuation_key,
                    } => {
                        if request.reuse_child().is_some() {
                            return Err("The selected child cannot be replaced by a new one.".into());
                        }
                        let title = choice
                            .purpose
                            .clone()
                            .unwrap_or_else(|| format!("{} with {name}", request.kind().label()));
                        let thread = NewThread {
                            project: None,
                            title: &title,
                            cwd,
                            harness_instance: Some(&choice.instance),
                            harness_name: Some(name),
                            mode: &mode,
                        };
                        self.create_thread(child, &thread, now)?;
                        self.conn
                            .execute(
                                "UPDATE threads SET review_tools=?2 WHERE id=?1",
                                params![child, tools.id()],
                            )
                            .map_err(|e| format!("could not save the review tools: {e}"))?;
                        if let Some(key) = continuation_key {
                            self.set_thread_session_continuation_key(child, Some(key))?;
                        }
                        self.set_thread_model(child, &choice.model, now)?;
                        self.set_thread_effort(child, Some(&choice.effort), now)?;
                        let turn =
                            self.create_turn(child, &request.prompt(choice), None, Some(request.origin()), now)?;
                        ("working", Some(child), Some(turn as i64), None, None)
                    }
                    ReviewPlan::Resume {
                        child,
                        session_id,
                        continuation_key,
                        ..
                    } => {
                        if request.reuse_child() != Some(child.as_str())
                            || self.research_session(request, folder, continuation_key)?.as_ref() != Some(session_id)
                        {
                            return Err("This child can no longer take the assignment.".into());
                        }
                        let turn =
                            self.create_turn(child, &request.prompt(choice), None, Some(request.origin()), now)?;
                        ("working", Some(child), Some(turn as i64), None, None)
                    }
                    ReviewPlan::Work {
                        child,
                        name,
                        session_id,
                        ..
                    } => {
                        if session_id.is_some() {
                            if request.reuse_child() != Some(child.as_str())
                                || self.work_session(request, folder)?.as_ref() != session_id.as_ref()
                            {
                                return Err("This child can no longer take the assignment.".into());
                            }
                            self.set_thread_mode(child, &mode, now)?;
                        } else {
                            if request.reuse_child().is_some() {
                                return Err("The selected child cannot be replaced by a new one.".into());
                            }
                            let title = choice.purpose.clone().unwrap_or_else(|| format!("Work with {name}"));
                            let thread = NewThread {
                                project: None,
                                title: &title,
                                cwd,
                                harness_instance: Some(&choice.instance),
                                harness_name: Some(name),
                                mode: &mode,
                            };
                            self.create_thread(child, &thread, now)?;
                            self.conn
                                .execute(
                                    "UPDATE threads SET (project_id,project_state)=
                                     (SELECT project_id,project_state FROM threads WHERE id=?1)
                                     WHERE id=?2",
                                    params![request.thread, child],
                                )
                                .map_err(|e| format!("could not save the child's project: {e}"))?;
                            self.set_thread_model(child, &choice.model, now)?;
                            self.set_thread_effort(child, Some(&choice.effort), now)?;
                        }
                        let turn =
                            self.create_turn(child, &request.prompt(choice), None, Some(request.origin()), now)?;
                        ("working", Some(child), Some(turn as i64), None, None)
                    }
                    ReviewPlan::Refused(reason) => ("refused", None, None, Some(now), Some(*reason)),
                };
                if let (Some(child), Some(turn)) = (child, turn) {
                    self.record_assignment(
                        child,
                        turn,
                        "initial",
                        choice.done_when.as_deref(),
                        choice.stop_when.as_deref(),
                    )?;
                }
                let task_at = self.turn_answer_bytes(&request.thread, request.turn)?;
                let task_seq = self.next_activity_seq(&request.thread)?;
                self.conn
                    .execute(
                        "INSERT INTO tasks (id,group_id,position,instance,model,effort,cwd,access,state,created_at,
                                        child_thread,child_turn,ended_at,error,purpose,at,seq,person_chose)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
                        params![
                            id,
                            group,
                            index as i64,
                            choice.instance,
                            choice.model,
                            choice.effort,
                            cwd,
                            mode,
                            state,
                            now,
                            child,
                            turn,
                            ended,
                            error,
                            choice.purpose,
                            task_at.map(|at| at as i64),
                            task_seq,
                            person_chose
                        ],
                    )
                    .map_err(|e| format!("could not save the review task: {e}"))?;
                if let ReviewPlan::Work { own_mode, .. } = plan {
                    self.conn
                        .execute(
                            "UPDATE tasks SET chosen=nullif(?1,access) WHERE id=?2",
                            params![own_mode, id],
                        )
                        .map_err(|e| format!("could not save the child's own mode: {e}"))?;
                    self.expect_files(&request.thread, &id, request.expected_files())?;
                }
            }
            let tasks = self.group_tasks(&request.thread, &group)?;
            if tasks.len() != plans.len() {
                return Err("The review group is incomplete.".into());
            }
            Ok((receipt(request, group, &tasks), tasks))
        })
    }

    pub(super) fn finish_review_group(&self, parent: &str, task: &TaskSummary) -> Result<Option<ReviewReturn>, String> {
        if task.state == TaskState::Interrupted {
            self.conn
                .execute(
                    "UPDATE task_groups SET delivery='held' WHERE id=?1 AND delivery IN ('collecting','held')",
                    [&task.group],
                )
                .map_err(|e| format!("could not hold the interrupted assignment: {e}"))?;
            return Ok(None);
        }
        let settled = self
            .conn
            .execute(
                "UPDATE task_groups SET delivery='ready'
                 WHERE id=?1 AND delivery='collecting'
                   AND NOT EXISTS (SELECT 1 FROM tasks WHERE group_id=?1 AND ended_at IS NULL)",
                [&task.group],
            )
            .map_err(|e| format!("could not mark the review ready: {e}"))?;
        self.conn
            .execute(
                "UPDATE task_groups SET on_hold=0 WHERE id=?1 AND report='each' AND delivery IN ('collecting','held')",
                [&task.group],
            )
            .map_err(|e| format!("could not queue the result: {e}"))?;
        self.conn
            .query_row(
                "SELECT COALESCE(p.session_instance,p.harness_instance),(SELECT cwd FROM tasks WHERE id=?3),g.recovery_version>0
                 FROM task_groups g JOIN threads p ON p.id=?2
                 WHERE g.id=?1 AND (?4 OR g.report='each' AND g.delivery IN ('collecting','held'))",
                params![task.group, parent, task.id, settled != 0],
                |row| {
                    Ok(ReviewReturn {
                        tasks: Vec::new(),
                        recovered: row.get(2)?,
                        parent: parent.into(),
                        turn: task.turn,
                        group: task.group.clone(),
                        instance: row.get(0)?,
                        cwd: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("could not mark the review ready: {e}"))
    }

    pub(crate) fn review_results(&self, target: &ReviewReturn) -> Result<Vec<ReviewResult>, String> {
        self.results_for(&target.parent, Some(&target.group), None)
    }

    pub(crate) fn task_result(&self, parent: &str, page: &TaskResultPage) -> Result<Option<ReviewResult>, String> {
        self.results_for(parent, None, Some(page)).map(|mut rows| rows.pop())
    }

    fn results_for(
        &self,
        parent: &str,
        group: Option<&str>,
        page: Option<&TaskResultPage>,
    ) -> Result<Vec<ReviewResult>, String> {
        let task = page.map(|p| &p.task);
        let offset = page.map_or(0, |p| p.offset);
        let failed = |e| format!("could not read the review results: {e}");
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS},{RESULT_COLUMNS},
                    CASE WHEN t.state IN ('done','interrupted') AND c.state='done' THEN substr(CAST(c.answer AS BLOB),?5+1,?3)
                         WHEN t.ended_at IS NOT NULL THEN substr(CAST({PARTIAL_ANSWER} AS BLOB),1,?3)
                    END AS excerpt
             FROM task_groups g JOIN tasks t ON t.group_id=g.id
             LEFT JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
             WHERE g.parent_thread=?2 AND ((g.id=?1 AND {TO_REPORT})
                OR (t.id=?4 AND t.cwd=(SELECT cwd FROM threads WHERE id=?2)))
             ORDER BY t.position"
            ))
            .map_err(failed)?;
        statement
            .query_map(
                params![group, parent, REVIEW_EXCERPT_BYTES as i64 + 1, task, offset],
                |row| review_result(row, offset),
            )
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn task_progress(&self, parent: &str, cwd: &str) -> Result<Vec<TaskProgress>, String> {
        let failed = |e| format!("could not read current assignments: {e}");
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS},{RESULT_COLUMNS},t.cwd AS folder,
                CASE WHEN t.state IN ('done','interrupted') AND c.state='done' THEN substr(CAST(c.answer AS BLOB),1,?2)
                     WHEN t.ended_at IS NOT NULL THEN substr(CAST({PARTIAL_ANSWER} AS BLOB),1,?2)
                     WHEN t.ended_at IS NULL AND c.state='working' THEN substr(CAST(c.answer AS BLOB),-?2)
                     END AS excerpt,
                CASE WHEN t.ended_at IS NULL THEN
                    (SELECT substr(a.title,1,256) FROM acts a WHERE a.thread_id=t.child_thread
                     AND a.turn_number=t.child_turn ORDER BY a.seq DESC LIMIT 1) END AS activity
             FROM task_groups g JOIN tasks t ON t.group_id=g.id
             LEFT JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
             WHERE g.parent_thread=?1 AND {HAS_WORKING_ASSIGNMENT}
               AND NOT EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread)
               AND (t.ended_at IS NOT NULL OR t.stop_scope IS NULL)
             ORDER BY g.seq,t.position LIMIT ?3"
            ))
            .map_err(failed)?;
        let limit = MAX_ACTIVE_REVIEWS * MAX_ACTIVE_REVIEWS;
        let tasks = statement
            .query_map(
                params![parent, REVIEW_EXCERPT_BYTES as i64 + 1, (limit + 1) as i64],
                |row| {
                    let mut result = review_result(row, 0)?;
                    let progress = if result.task.ended.is_none() {
                        result.answer.take()
                    } else {
                        None
                    };
                    Ok((
                        row.get::<_, String>("folder")?,
                        TaskProgress {
                            result,
                            progress,
                            activity: row.get("activity")?,
                            report_suppressed: matches!(row.get("arrival")?, Arrival::OnHold | Arrival::Never),
                        },
                    ))
                },
            )
            .map_err(failed)?;
        let mut snapshot = Vec::new();
        for task in tasks {
            let (folder, progress) = task.map_err(failed)?;
            if folder != cwd || snapshot.len() == limit {
                return Err("The active assignments no longer match this parent and folder.".into());
            }
            snapshot.push(progress);
        }
        Ok(snapshot)
    }

    pub(crate) fn hold_review(&self, target: &ReviewReturn) -> Result<(), String> {
        self.conn
            .execute(
                &format!("UPDATE task_groups SET {HOLD_RETURNS} AND id=?1 AND parent_thread=?2"),
                params![target.group, target.parent],
            )
            .map(|_| ())
            .map_err(|e| format!("could not hold the review: {e}"))
    }

    pub(crate) fn begin_result_turn(&self, target: &ReviewReturn, message: &str, now: i64) -> Result<u64, String> {
        self.all_or_none("return the review", || {
            let turn = self.create_turn(&target.parent, message, None, Some(TurnOrigin::TaskResult), now)?;
            let tasks = serde_json::to_string(&target.tasks).map_err(|e| e.to_string())?;
            let claimed = self.conn.execute(
                &format!(
                    "UPDATE tasks AS t SET return_turn=?3 FROM task_groups g JOIN threads p ON p.id=g.parent_thread
                     WHERE g.id=?1 AND p.id=?2 AND t.group_id=g.id AND g.return_turn IS NULL AND {TO_REPORT}
                       AND t.id IN (SELECT value FROM json_each(?5)) AND t.cwd=p.cwd
                       AND NOT p.archived AND NOT p.waits_stopped AND p.harness_instance IS ?4
                       AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id=?2 AND state IN ('queued','steering','confirming'))
                       AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=?2 AND state='working' AND turn_number<>?3)"
                ),
                params![target.group, target.parent, turn as i64, target.instance, tasks],
            ).map_err(|e| format!("could not claim the review: {e}"))?;
            if claimed == 0 || claimed != target.tasks.len() {
                return Err("The review is no longer ready to return.".into());
            }
            self.conn
                .execute(
                    "UPDATE task_groups SET delivery='delivered',return_turn=?2 WHERE id=?1 AND delivery='ready'",
                    params![target.group, turn as i64],
                )
                .map_err(|e| format!("could not close the group's report: {e}"))?;
            self.heard_of(&target.parent, turn, &[&target.group])?;
            Ok(turn)
        })
    }
}
