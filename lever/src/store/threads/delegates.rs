mod fleet;
mod members;

use super::returns::{Arrival, CHOICE_CAN_STAND, HOLD_RETURNS, STILL_REPORTS, TO_REPORT};
use super::{
    AT_WORK, Admission, AssignmentLimits, CHILD_FOLDER_ID, CheckedFolder, DELEGATE_THREADS, DelegateGroup,
    DelegatePlan, GroupStop, IN_OWN_COPY, NewThread, StandingChoice, Store, TASK_COLUMNS, TakenCopy, TaskConditions,
    TaskEvidence, TaskProgress, TaskResult, TaskResultPage, TaskReturn, TurnOrigin, first_line_preview, from_json,
    limited_to, task_summary,
};
use crate::harness::{LIMITED_ACCESS, LimitedSession, task_failure};
use crate::observation::Observation;
use crate::project::ProjectError;
use crate::project::copies::version::StartingPaths;
use crate::store::{AssignmentEvidence, DisplacedChoice, NoteInput, NoteReplay, RefusedLimit};
use crate::sys;
use crowbar_protocol::lever::{
    Assignment, DelegateAccess, DelegateEvidence, DelegateMember, DelegateOutcome, DelegateReceipt, EvidenceTurn,
    MAX_ACTIVE_DELEGATES, ProjectCopy, RESULT_EXCERPT_BYTES, Switches, TaskChild, TaskReport, TaskState, TaskSummary,
    ThreadLaunch, ThreadState, TurnDelegate, TurnState, VersionReview, VersionTurn, thread_link,
};
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

const LEFT_OUT_BYTES: usize = 480;

const HAS_WORKING_ASSIGNMENT: &str = "EXISTS (
    SELECT 1 FROM tasks live WHERE live.group_id=g.id AND live.ended_at IS NULL
      AND live.stop_scope IS NULL AND live.id NOT IN (SELECT task FROM fleet_outbox WHERE summary->>'$.independent')
      AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=live.child_thread))";

const REPORTED: &str = "EXISTS (SELECT 1 FROM tasks told WHERE told.group_id=g.id AND told.return_turn=?3)";

const RESULT_COLUMNS: &str = "g.note_input IS NOT NULL AS protected_brief,
    (SELECT value FROM meta WHERE key='task_deadline:'||t.id) AS deadline,
    coalesce(c.done_when,(SELECT work->>'$.done_when' FROM fleet_outbox WHERE task=t.id),
        (SELECT assignment->>'$.done_when' FROM waiting_tasks WHERE task=t.id)) AS done_when,
    coalesce(c.stop_when,(SELECT work->>'$.stop_when' FROM fleet_outbox WHERE task=t.id),
        (SELECT assignment->>'$.stop_when' FROM waiting_tasks WHERE task=t.id)) AS stop_when,t.person_chose,
    t.ended_at IS NOT NULL AND coalesce(c.state,CASE WHEN t.id IN (SELECT task FROM fleet_outbox) THEN t.state END) IS NOT 'done' AS unfinished,
    CASE WHEN t.ended_at IS NOT NULL AND t.id IN (SELECT task FROM waiting_tasks) THEN 0
         WHEN t.state IN ('failed','stopped') AND t.child_thread IS NOT NULL THEN NOT EXISTS (
        SELECT 1 FROM undispatched_attempts u WHERE u.thread_id=t.child_thread AND u.turn_number=t.child_turn
          AND u.assignment_start IN ('initial','resume')) END AS prompt_sent,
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

const REPLACEMENT_GROUP: &str = "(SELECT other.seq FROM meta r JOIN tasks next ON next.id=r.value
    JOIN task_groups other ON other.id=next.group_id
    WHERE r.key='task_replaced_by:'||t.id AND other.parent_thread=g.parent_thread
      AND other.parent_turn=t.replaced_turn AND other.seq>g.seq)";

fn choice_columns() -> String {
    format!(
        "t.id,t.instance,t.model,t.effort,g.parent_turn,t.position,
         m.key IS NOT NULL AS from_message,m.value->>'$.turn' AS message_turn,m.value->>'$.member' AS member,
         coalesce(m.value->>'$.access',t.limited_to) AS limited_to,
         t.system_copy IS NOT NULL AS in_system_copy,
         EXISTS (SELECT 1 FROM meta WHERE key='refused_system_copy:'||t.id) AS refused_system_copy,
         (SELECT summary FROM fleet_outbox WHERE task=t.id) AS remote,
         m.value->>'$.saved' AS choice,
         CASE WHEN m.value->>'$.refused' IS NOT TRUE THEN (SELECT value FROM meta WHERE key='task_role:'||t.id) END AS task_role,
         t.replaced_turn IS NOT NULL AS replaced,
         g.seq AS admission, {REPLACEMENT_GROUP} AS replacement, t.child_thread, t.child_turn, t.refused_child,
         (SELECT value FROM meta WHERE key='task_retry:'||t.id) AS retry",
    )
}

fn standing_choice(row: &rusqlite::Row<'_>) -> rusqlite::Result<StandingChoice> {
    Ok(StandingChoice {
        task: row.get(0)?,
        position: row.get("position")?,
        parent_turn: row.get::<_, i64>("parent_turn")? as u64,
        child: match row.get::<_, Option<String>>("child_thread")? {
            Some(thread) => Some(TaskChild {
                thread,
                turn: row.get::<_, i64>("child_turn")? as u64,
            }),
            None => None,
        },
        refused_child: row.get("refused_child")?,
        replaced: row.get("replaced")?,
        admission: row.get("admission")?,
        replacement: row.get("replacement")?,
        retry: row.get("retry")?,
        message_member: if row.get("from_message")? {
            Some((row.get("message_turn")?, row.get("member")?))
        } else {
            None
        },
        system_copy: row.get("in_system_copy")? || row.get("refused_system_copy")?,
        target: chosen_target(row)?,
        remote: row
            .get::<_, Option<String>>("remote")?
            .map(|value| from_json(row, "remote", &value))
            .transpose()?,
    })
}

fn standing_choices_of(columns: &str) -> String {
    let mut query = chosen_tasks(
        columns,
        &format!(
            "m.value->>'$.claim' IS NOT 'limit'
        AND (t.replaced_turn IS NULL OR t.replaced_turn>=?2 OR {REPLACEMENT_GROUP} IS NULL)"
        ),
    );
    query.push_str(" ORDER BY g.seq,t.position");
    query
}

fn chosen_tasks(columns: &str, matches: &str) -> String {
    format!(
        "SELECT {columns} FROM task_groups g JOIN tasks t ON t.group_id=g.id
         LEFT JOIN meta m ON m.key='message_member:'||t.id
         WHERE g.parent_thread=?1 AND g.parent_turn<=?2 AND {CHOICE_CAN_STAND} AND {matches}
           AND ({STILL_REPORTS} OR (t.replaced_turn IS NULL OR t.replaced_turn>=?2)
             AND (EXISTS (SELECT 1 FROM tasks r WHERE r.group_id=g.id AND r.return_turn=?2) OR NOT EXISTS (
               SELECT 1 FROM turns p WHERE p.thread_id=g.parent_thread AND p.turn_number<=?2
                 AND p.turn_number>{TOLD_TURN} AND p.from_person)))"
    )
}

fn task_target(row: &rusqlite::Row<'_>) -> rusqlite::Result<TurnDelegate> {
    Ok(TurnDelegate {
        saved: None,
        access: if row.get("in_system_copy")? {
            DelegateAccess::Parent
        } else {
            limited_to(row)?
        },
        instance: row.get("instance")?,
        name: String::new(),
        model: row.get("model")?,
        effort: row.get("effort")?,
    })
}

fn chosen_target(row: &rusqlite::Row<'_>) -> rusqlite::Result<TurnDelegate> {
    let mut target = task_target(row)?;
    target.saved = members::chosen_member(row)?;
    if let Some(choice) = &target.saved
        && !matches!(choice.members.as_slice(), [member]
            if member.target.matches(&target.instance, &target.model, &target.effort)
                && member.access == target.access
                && crowbar_protocol::lever::DefinitionPath::try_from(format!("global/roles/{}.md", member.role)).is_ok())
    {
        return Err(rusqlite::Error::FromSqlConversionFailure(
            row.as_ref().column_index("choice")?,
            rusqlite::types::Type::Text,
            "The saved member does not match this assignment.".into(),
        ));
    }
    Ok(target)
}

fn receipt(request: &DelegateGroup, group: String, tasks: &[TaskSummary]) -> DelegateReceipt {
    let tasks = tasks
        .iter()
        .map(|task| DelegateMember {
            task: task.id.clone(),
            outcome: match (&task.child, &task.fleet) {
                (None, Some(fleet)) if request.is_outgoing() => DelegateOutcome::Paired {
                    access: task.access,
                    fleet: fleet.clone(),
                },
                (Some(child), _) => DelegateOutcome::Started {
                    child: child.thread.clone(),
                    access: task.access,
                    mode: task.mode.clone(),
                    why: task.why.clone(),
                    overlaps: task.overlaps.clone(),
                    copy: task.copy.clone(),
                    system_copy: task.system_copy.clone(),
                },
                (None, _) if task.waits_to_start() => DelegateOutcome::Waits {
                    project_limit: task.project_limit,
                    needs: task.needs.clone(),
                    after: task.after.iter().map(|before| before.task.clone()).collect(),
                    access: task.access,
                    mode: task.mode.clone(),
                    why: task.why.clone(),
                    copy: task.copy.clone(),
                    system_copy: task.system_copy.clone(),
                },
                (None, _) => DelegateOutcome::Refused {
                    refusal: task.error.clone().unwrap_or_else(|| {
                        if !task.unstarted() {
                            "The child that took this work was deleted.".into()
                        } else {
                            "This task was stopped before it started.".into()
                        }
                    }),
                },
            },
        })
        .collect();
    DelegateReceipt {
        thread: request.thread.clone(),
        turn: request.turn,
        key: request.key.clone(),
        group,
        tasks,
    }
}

pub(super) fn system_copy_start(plan: &DelegatePlan, child: Option<&str>) -> Result<Option<String>, String> {
    use crowbar_protocol::lever::{SystemCopyState, TaskSystemCopy};
    if plan.tools() != crate::store::DelegateTools::SystemCopy {
        return Ok(None);
    }
    let copy = TaskSystemCopy {
        owner: child.map(str::to_owned),
        state: if child.is_some() {
            SystemCopyState::Preparing
        } else {
            SystemCopyState::Waiting
        },
        ..TaskSystemCopy::default()
    };
    serde_json::to_string(&copy)
        .map(Some)
        .map_err(|error| error.to_string())
}

pub(crate) fn left_out(copy: &ProjectCopy) -> Vec<String> {
    let short = |mut line: String| {
        if line.len() > LEFT_OUT_BYTES {
            line.truncate(line.floor_char_boundary(LEFT_OUT_BYTES));
            line.push('…');
        }
        line
    };
    copy.left_out().map(short).collect()
}

fn read_result(row: &rusqlite::Row<'_>, offset: u32, withhold: bool) -> rusqlite::Result<TaskResult> {
    let mut task = super::task_for_agent(row)?;
    let bytes = if withhold {
        None
    } else {
        row.get::<_, Option<Vec<u8>>>("excerpt")?
    };
    let truncated = bytes.as_ref().is_some_and(|b| b.len() > RESULT_EXCERPT_BYTES);
    let mut answer = bytes.map(|mut bytes| {
        if task.ended.is_none() {
            let text = String::from_utf8_lossy(&bytes);
            text[text.ceil_char_boundary(text.len().saturating_sub(RESULT_EXCERPT_BYTES))..].to_owned()
        } else {
            bytes.truncate(RESULT_EXCERPT_BYTES);
            bytes.utf8_chunks().next().map_or("", |chunk| chunk.valid()).to_owned()
        }
    });
    let activity = if withhold {
        None
    } else {
        task.activity.take().or(first_line_preview(row.get("failed_act")?))
    };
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
    task.why = None;
    task.error = task.error.take().map(|error| task_failure::for_the_parent(&error));
    task.activity = None;
    task.recovery = None;
    task.report = TaskReport::Group;
    task.discussion = None;
    task.excerpt = None;
    task.at = None;
    task.seq = None;
    let done_when = row.get::<_, Option<String>>("done_when")?;
    let stop_when = row.get::<_, Option<String>>("stop_when")?;
    let deadline = row.get::<_, Option<String>>("deadline")?;
    Ok(TaskResult {
        note_input: None,
        task,
        untrusted_evidence: true,
        note: withhold.then(|| super::goal_notes::WITHHELD.into()),
        files: None,
        conditions: (done_when.is_some() || stop_when.is_some() || deadline.is_some()).then_some(TaskConditions {
            done_when,
            stop_when,
            deadline,
        }),
        prompt_sent: row.get("prompt_sent")?,
        person_chose_target: row.get("person_chose")?,
        answer,
        partial,
        truncated,
        next_task_result,
    })
}

impl Store {
    pub(crate) fn received_unreviewed(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached("SELECT 1 FROM meta WHERE key='received_unreviewed:'||?1 AND value='yes'")
            .and_then(|mut query| query.exists([thread]))
            .map_err(|e| format!("Could not check the delegate’s access: {e}"))
    }

    pub(in crate::store) fn independent_access_choice(&self, thread: &str, mode: &str) -> Result<(), String> {
        if crowbar_protocol::lever::same_access(mode, crate::harness::FULL_ACCESS) {
            self.conn
                .execute(
                    "DELETE FROM meta WHERE key='received_unreviewed:'||?1
                 AND EXISTS(SELECT 1 FROM promotions WHERE child_thread=?1)",
                    [thread],
                )
                .map_err(|e| format!("Could not record the independent access choice: {e}"))?;
        }
        Ok(())
    }

    pub(crate) fn allows_unreviewed(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached("SELECT 1 FROM meta WHERE key='unreviewed_delegates:'||?1 AND value='yes'")
            .and_then(|mut query| query.exists([thread]))
            .map_err(|e| format!("Could not check delegate access: {e}"))
    }

    pub(crate) fn allow_unreviewed(&self, thread: &str, mode: &str) -> Result<(), String> {
        if !crate::factory::is_auto(mode) {
            return Err("Choose Auto before allowing delegates without review.".into());
        }
        let saved = self
            .conn
            .execute(
                "INSERT OR REPLACE INTO meta (key,value)
             SELECT 'unreviewed_delegates:'||id,'yes' FROM threads
             WHERE id=?1 AND mode=?2 AND planning_session IS NULL",
                params![thread, mode],
            )
            .map_err(|e| format!("Could not save delegate access: {e}"))?;
        if saved != 1 {
            return Err("The thread’s access changed. Give the work again.".into());
        }
        Ok(())
    }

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
                "SELECT CASE WHEN t.ended_at IS NULL OR t.id IN (SELECT id FROM assignment_inputs_to_stop WHERE whole_thread)
                         THEN t.child_thread END,t.child_turn
             FROM task_groups g JOIN threads p ON p.id=g.parent_thread
             LEFT JOIN assignments_to_stop t ON t.group_id=g.id AND NOT g.stopped
             WHERE g.parent_thread=?1 AND g.id=?2 AND g.delivery<>'delivered'
               AND (g.stopped OR g.delivery IN ('collecting','ready','held') OR t.id IS NOT NULL
                    OR EXISTS (SELECT 1 FROM suppressed_groups_to_stop s WHERE s.id=g.id AND s.by_person=?3))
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
        if members.is_empty() {
            return Ok(None);
        }
        let mut children: Vec<_> = members.into_iter().flatten().collect();
        let mut attached = Vec::new();
        if by_person {
            let working = self.threads_working_on(group, &children)?;
            let mut threads = self.threads_attached_below(&working)?;
            threads.extend(working.into_iter().skip(children.len()));
            attached.extend(threads);
        } else {
            let below = self.work_below(&self.attached_tasks(group)?)?;
            children.extend(below.into_iter().filter_map(|task| task.child));
        }
        let mut input_turns = self.group_input_turns(group)?;
        input_turns.retain(|input| {
            !attached.contains(&input.thread)
                && !children
                    .iter()
                    .any(|child| child.thread == input.thread && (by_person || child.turn == input.turn))
        });
        Ok(Some(GroupStop {
            parent: parent.into(),
            group: group.into(),
            children,
            attached,
            input_turns,
            input_owners: if by_person {
                self.group_input_owners(group)?
            } else {
                Vec::new()
            },
            by_person,
        }))
    }

    fn receipt(
        &self,
        request: &DelegateGroup,
        group: String,
        tasks: &[TaskSummary],
    ) -> Result<DelegateReceipt, String> {
        let mut receipt = receipt(request, group, tasks);
        for member in &mut receipt.tasks {
            if let DelegateOutcome::Started { copy: Some(copy), .. } = &mut member.outcome
                && let Some(made) = &copy.made
                && let Some(saved) = self.saved_copy(&made.copy_id).map_err(|e| e.message().to_owned())?
            {
                copy.left_out = left_out(&saved);
            }
        }
        Ok(receipt)
    }

    pub(super) fn attached_tasks(&self, group: &str) -> Result<Vec<String>, String> {
        self.conn
            .prepare_cached(
                "SELECT id FROM tasks t WHERE group_id=?1
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread) ORDER BY position",
            )
            .and_then(|mut q| q.query_map([group], |row| row.get(0))?.collect())
            .map_err(|e| format!("could not read the group's assignments: {e}"))
    }

    pub(super) fn stop_group_assignments(&self, group: &str, by_person: bool, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE tasks SET stop_scope=COALESCE(stop_scope,'task'),
                    stop_queue_through=CASE WHEN ?2 THEN (SELECT MAX(seq) FROM queued) ELSE stop_queue_through END,
                    state=CASE WHEN child_thread IS NULL AND id NOT IN (SELECT task FROM fleet_outbox) THEN 'stopped' ELSE state END,
                    ended_at=CASE WHEN child_thread IS NULL AND id NOT IN (SELECT task FROM fleet_outbox) THEN ?3 ELSE NULL END
                 WHERE id IN (SELECT id FROM assignments_to_stop WHERE group_id=?1 AND ended_at IS NULL)",
                params![group, by_person, now],
            )
            .map_err(|e| format!("could not stop the group's assignments: {e}"))?;
        Ok(())
    }

    pub(crate) fn stop_group(&self, stop: &GroupStop, now: i64) -> Result<Vec<TaskSummary>, String> {
        let threads = stop.by_person.then(|| {
            let reached: Vec<_> = stop.whole_threads().collect();
            serde_json::json!(reached).to_string()
        });
        let roots = "SELECT id FROM task_groups WHERE parent_thread=?1 AND id=?2
                     OR parent_thread IN (SELECT value FROM json_each(?3))";
        let scope = params![stop.parent, stop.group, threads];
        self.save_task_stop(roots, scope, stop.by_person, || {
            for (task, thread) in &stop.input_owners {
                if stop.whole_threads().any(|id| id == thread) {
                    self.stage_unassigned_messages(stop, task, thread)?;
                }
            }
            let giver: Option<Option<String>> = self
                .conn
                .query_row(
                    "UPDATE task_groups SET delivery='suppressed',report_only_stop=0,stopped=1
                 WHERE parent_thread=?1 AND id=?2 AND delivery<>'delivered' AND NOT stopped RETURNING within_task",
                    params![stop.parent, stop.group],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("could not suppress the group return: {e}"))?;
            let Some(giver) = giver else {
                return Ok(Vec::new());
            };
            if !stop.by_person {
                self.stopped_by_parent(&stop.group)?;
            }
            self.stop_group_assignments(&stop.group, stop.by_person, now)?;
            self.stop_work_below(&self.attached_tasks(&stop.group)?, stop.by_person)?;
            if stop.by_person {
                for thread in stop.whole_threads() {
                    self.stop_deferred_steer(thread, None)?;
                }
                for input in &stop.input_turns {
                    self.stop_deferred_steer(&input.thread, Some(input.turn))?;
                }
                self.stop_attached_work(&self.threads_working_on(&stop.group, &stop.children)?)?;
                for (task, _) in &stop.input_owners {
                    self.finish_group_input_stop(task)?;
                }
            }
            self.stop_unanswered(giver.as_slice())?;
            self.group_tasks(&stop.parent, &stop.group)
        })
    }

    pub(crate) fn has_alternative(&self, child: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE child_thread=?1 AND copy->'$.alternative' IS NOT NULL)",
                [child],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check the child's starting files: {e}"))
    }

    pub(crate) fn version_paths(&self, parent: &str, group: &str, basis: &str) -> Result<StartingPaths, String> {
        self.conn
            .query_row(
                "SELECT p.paths,p.fingerprint FROM task_version_paths p JOIN task_groups g ON g.id=p.group_id
                 WHERE p.group_id=?1 AND g.parent_thread=?2",
                params![group, parent],
                |row| {
                    Ok(StartingPaths::read(
                        row.get_ref(0)?.as_blob()?,
                        basis,
                        row.get_ref(1)?.as_blob()?,
                    ))
                },
            )
            .map_err(|e| format!("could not read the starting paths: {e}"))?
            .ok_or_else(|| "the starting paths do not match this group".into())
    }

    pub(crate) fn version_turn(&self, child: &str) -> Result<VersionTurn, String> {
        let last = self
            .waited_turn(child, None)
            .map_err(|e| format!("could not read this version: {e}"))?;
        let turn = last.turn.ok_or("the version has no turn")?;
        let mut files = self.task_files(child, turn)?;
        let mut omitted = files.omitted;
        for paths in [&mut files.reported, &mut files.unattributed] {
            omitted += paths.len().saturating_sub(8);
            paths.truncate(8);
        }
        let outcome = TurnState::from(last.state.as_str());
        Ok(VersionTurn {
            turn,
            excerpt: (outcome == TurnState::Done)
                .then(|| super::single_line_preview(last.preview))
                .flatten(),
            outcome,
            reported: files.reported,
            unattributed: files.unattributed,
            comparison: files.comparison.into(),
            omitted,
        })
    }

    pub(crate) fn save_versions(&self, review: &VersionReview) -> Result<Vec<TaskSummary>, String> {
        self.all_or_none("save the chosen versions", || {
            let tasks = self.group_tasks(&review.thread, &review.group)?;
            let changed = "the alternatives changed";
            let project = &tasks.first().and_then(TaskSummary::alternative).ok_or(changed)?.project;
            let goal = self.version_goal(project, &review.group).map_err(|_| changed)?;
            if tasks.len() != review.versions.len() || goal.as_ref() != review.goal.as_deref() || !review.can_choose() {
                return Err(changed.into());
            }
            for (task, version) in tasks.iter().zip(&review.versions) {
                let previous = task.alternative().ok_or(changed)?;
                let mut next = previous.clone();
                next.decision = previous.decision.checked_add(1).ok_or(changed)?;
                next.chosen.clone_from(&version.alternative.chosen);
                if task.id != version.task
                    || version.alternative != next
                    || version.child != task.child
                    || version.assigned != task.state
                    || task.copy.as_ref().and_then(|c| c.made.as_ref()) != Some(&version.copy)
                    || next.chosen.is_some() && !review.current(version)
                {
                    return Err(changed.into());
                }
                let saved = serde_json::to_string(&next).map_err(|e| e.to_string())?;
                if self
                    .conn
                    .execute(
                        "UPDATE tasks SET copy=json_set(copy,'$.alternative',json(?1))
                     WHERE id=?2 AND group_id=?3 AND copy->>'$.alternative.decision'=?4",
                        params![
                            saved,
                            task.id,
                            review.group,
                            i64::try_from(previous.decision).map_err(|_| changed)?
                        ],
                    )
                    .map_err(|e| format!("could not save the selection: {e}"))?
                    != 1
                {
                    return Err(changed.into());
                }
            }
            self.group_tasks(&review.thread, &review.group)
        })
    }

    pub(crate) fn group_tasks(&self, parent: &str, group: &str) -> Result<Vec<TaskSummary>, String> {
        let failed = |e| format!("could not read the tasks: {e}");
        let mut tasks = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM task_groups g JOIN tasks t ON g.id=t.group_id
            WHERE g.parent_thread=?1 AND g.id=?2 ORDER BY t.position"
            ))
            .map_err(failed)?
            .query_map(params![parent, group], task_summary)
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        self.add_task_details(&mut tasks)?;
        Ok(tasks)
    }

    pub(crate) fn prior_group(&self, request: &DelegateGroup) -> Result<Option<(DelegateReceipt, bool)>, String> {
        let Some((group, hash)) = self
            .conn
            .query_row(
                "SELECT id,request_hash FROM task_groups WHERE parent_thread=?1 AND parent_turn=?2 AND caller_key=?3",
                params![request.thread, request.turn as i64, request.key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| format!("could not read the receipt: {e}"))?
        else {
            return Ok(None);
        };
        let same = hash == request.digest()?;
        if same {
            let mut query = self
                .conn
                .prepare_cached("SELECT replaces_task FROM tasks WHERE group_id=?1 ORDER BY position")
                .map_err(|e| format!("could not check the assignment sources: {e}"))?;
            let sources = query
                .query_map([&group], |row| row.get::<_, Option<String>>(0))
                .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
                .map_err(|e| format!("could not read the assignment sources: {e}"))?;
            if sources
                .iter()
                .ne(request.assignments.iter().map(|choice| &choice.replaces_task))
            {
                return Err("The saved assignment does not match the request.".into());
            }
        }
        let tasks = self.group_tasks(&request.thread, &group)?;
        Ok(Some((self.receipt(request, group, &tasks)?, same)))
    }

    pub(crate) fn turn_has_other_group(&self, thread: &str, first: u64, turn: u64, key: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups WHERE parent_thread=?1 AND parent_turn BETWEEN ?2 AND ?3
                 AND (parent_turn!=?3 OR caller_key!=?4))",
                params![thread, first as i64, turn as i64, key],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check existing assignments on this turn: {e}"))
    }

    /// The tasks which were not done and whose target the person chose, each
    /// with that target. A choice stands until a report or
    /// the parent's own reading has told the parent, or no report will come,
    /// and the person has written since or approved work that replaces it.
    pub(crate) fn standing_choices(&self, thread: &str, turn: u64) -> Result<Vec<StandingChoice>, String> {
        let failed = |e| format!("could not read the chosen targets: {e}");
        self.conn
            .prepare(&standing_choices_of(&choice_columns()))
            .map_err(failed)?
            .query_map(params![thread, turn as i64], standing_choice)
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)
    }

    pub(crate) fn assignment_evidence(
        &self,
        thread: &str,
        turn: u64,
        source: u64,
    ) -> Result<AssignmentEvidence, String> {
        let current = self
            .turn_delegate(thread, source)?
            .map(|choice| (source, Box::new(choice)));
        let (saved, limits) = if current.is_some() {
            (Vec::new(), AssignmentLimits::default())
        } else {
            (
                self.standing_choices(thread, turn)?,
                self.assignment_limits(thread, turn)?,
            )
        };
        let parent_mode = self
            .conn
            .query_row("SELECT mode FROM threads WHERE id=?1", [thread], |row| row.get(0))
            .map_err(|e| format!("could not check the parent’s access: {e}"))?;
        Ok(AssignmentEvidence {
            source,
            parent_mode: (parent_mode, self.planning(thread)?),
            current,
            saved,
            limits,
        })
    }

    pub(crate) fn report_limits(&self, thread: &str, turn: u64) -> Result<Vec<TurnDelegate>, String> {
        let failed = |e| format!("could not read the access chosen for the report: {e}");
        let mut query = self
            .conn
            .prepare_cached(
                "WITH RECURSIVE results(turn) AS (
                    SELECT turn_number FROM turns WHERE thread_id=?1 AND turn_number=?2 AND origin='task-result'
                    UNION
                    SELECT g.parent_turn FROM results r
                    JOIN task_groups g ON g.parent_thread=?1 AND g.parent_turn<r.turn
                    JOIN tasks t ON t.group_id=g.id AND (t.return_turn=r.turn OR t.read_turn=r.turn)),
                 request(turn) AS (
                    SELECT turn_number FROM turns WHERE thread_id=?1 AND from_person AND turn_number<=?2
                    ORDER BY turn_number DESC LIMIT 1)
                 SELECT DISTINCT request.turn,t.instance,t.model,t.effort,t.limited_to,t.system_copy IS NOT NULL AS in_system_copy,
                        t.id IN (SELECT task FROM fleet_outbox) AS paired
                 FROM request JOIN task_groups g ON g.parent_thread=?1 AND g.parent_turn>request.turn
                 JOIN turns h ON h.thread_id=g.parent_thread AND h.turn_number=g.parent_turn
                 JOIN tasks t ON t.group_id=g.id
                 WHERE h.origin='harness' AND h.continuation_ref<>'' AND g.parent_turn IN results AND t.person_chose",
            )
            .map_err(failed)?;
        let mut rows = query.query(params![thread, turn as i64]).map_err(failed)?;
        let mut limits = Vec::new();
        let mut source = None;
        while let Some(row) = rows.next().map_err(failed)? {
            source = Some(row.get::<_, i64>(0).map_err(failed)? as u64);
            let target = task_target(row).map_err(failed)?;
            if target.access.limited() && !row.get::<_, bool>("paired").map_err(failed)? {
                limits.push(target);
            }
        }
        if let Some(source) = source
            && let Some(target) = self.turn_delegate(thread, source)?
        {
            limits.retain(|other| !target.matches_assignment(&other.instance, &other.model, &other.effort));
            if target.has_limited_member() {
                limits.push(target);
            }
        }
        Ok(limits)
    }

    fn assignment_limits(&self, thread: &str, turn: u64) -> Result<AssignmentLimits, String> {
        let failed = |e| format!("could not read the access limits for refused assignments: {e}");
        let mut limits = AssignmentLimits {
            report: self.report_limits(thread, turn)?,
            ..AssignmentLimits::default()
        };
        let original = |id: &str, prior: Option<&str>| {
            self.conn
                .prepare_cached(&format!(
                    "SELECT {} FROM tasks t JOIN task_groups g ON g.id=t.group_id
                     LEFT JOIN meta m ON m.key='message_member:'||t.id
                     WHERE t.id=?1 AND g.parent_thread=?2 AND g.parent_turn<=?3 AND t.person_chose
                       AND m.value->>'$.claim' IS NOT 'limit' AND (?4 IS NULL OR t.replaces_task=?4)",
                    choice_columns()
                ))
                .and_then(|mut query| query.query_row(params![id, thread, turn as i64, prior], standing_choice))
                .map_err(failed)
        };
        let mut held = self
            .conn
            .prepare_cached(&chosen_tasks(
                "t.instance,t.model,t.effort,m.value->>'$.access' AS limited_to,0 AS in_system_copy,
             m.value->>'$.saved' AS choice,NULL AS task_role,
             m.value->>'$.turn' AS message_turn,m.value->>'$.member' AS member,
             t.id,t.replaces_task,m.value->>'$.kept' AS kept,m.value->>'$.prior' AS prior,
             coalesce(m.value->>'$.ends_with_requested',0) AS ends_with_requested,
             coalesce(m.value->>'$.released','{}') AS released",
                "m.value->>'$.claim'='limit' AND (t.replaced_turn IS NULL OR t.replaced_turn>=?2)",
            ))
            .map_err(failed)?;
        let mut rows = held.query(params![thread, turn as i64]).map_err(failed)?;
        while let Some(row) = rows.next().map_err(failed)? {
            let target = chosen_target(row).map_err(failed)?;
            let kept: Option<String> = row.get("kept").map_err(failed)?;
            let message: Option<i64> = row.get("message_turn").map_err(failed)?;
            let member: Option<u16> = row.get("member").map_err(failed)?;
            match (&kept, message, member) {
                (Some(id), None, None) => {
                    let source = original(id, None)?;
                    if !source.supports_limit(&target) {
                        return Err("The saved limit does not match its assignment.".into());
                    }
                    let task = row.get("id").map_err(failed)?;
                    let requested: Option<String> = row.get("replaces_task").map_err(failed)?;
                    let ends_with_requested = row.get("ends_with_requested").map_err(failed)?;
                    if ends_with_requested {
                        let Some(id) = &requested else {
                            return Err("The saved limit has no original assignment.".into());
                        };
                        let named = original(id, None)?;
                        if !named.target.access.limited()
                            || !named.same_target(&source)
                            || !named.target.access.exceeds(source.target.access)
                        {
                            return Err("The saved limit does not narrow the original assignment.".into());
                        }
                    }
                    let prior: Option<String> = row.get("prior").map_err(failed)?;
                    for earlier in requested.iter().chain(&prior) {
                        if earlier == id || limits.displaced.contains_key(earlier) {
                            continue;
                        }
                        let mut named = original(earlier, None)?;
                        if named.replaced && !named.replaced_in_place() {
                            let original_access = named.target.access;
                            while let Some(next) = &named.retry {
                                let retry = original(next, Some(&named.task))?;
                                if retry.admission <= named.admission
                                    || !named.retried_by(&retry)
                                    || retry.target.access.exceeds(named.target.access)
                                {
                                    return Err("The saved retry does not match its assignment.".into());
                                }
                                named = retry;
                            }
                            if !named.replaced || named.replaced_in_place() {
                                continue;
                            }
                            limits.displaced.insert(
                                earlier.clone(),
                                DisplacedChoice {
                                    original_access,
                                    latest: named,
                                },
                            );
                        }
                    }
                    limits.ordinary.push((
                        task,
                        RefusedLimit {
                            target,
                            kept,
                            requested,
                            ends_with_requested,
                            prior,
                            released: from_json(row, "released", &row.get::<_, String>("released").map_err(failed)?)
                                .map_err(failed)?,
                        },
                    ));
                }
                (None, Some(_), Some(_)) if target.access.limited() => limits.report.push(target),
                _ => return Err("The saved limit has no matching member.".into()),
            }
        }
        Ok(limits)
    }

    /// Whether the person chose the target of what the parent gives on this
    /// turn. Another target needs their approval while a choice of theirs
    /// stands, so everything given then is one they chose or approved.
    fn chosen_on_turn(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT CASE
                       WHEN EXISTS (SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND delegate IS NOT NULL)
                         THEN 1
                       ELSE EXISTS ({}) END",
                    standing_choices_of("1")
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
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 JOIN threads c ON c.id=t.child_thread
                 WHERE t.child_thread=?1 AND t.child_turn=?3 AND {CHILD_FOLDER_ID}=?2
                 UNION ALL SELECT 1 FROM promotions WHERE child_thread=?1 AND child_turn=?3 AND folder_id=?2)"
                ),
                params![thread, identity, turn as i64],
                |row| row.get(0),
            ),
            TaskEvidence::Handoff(turn) => self.conn.query_row(
                &format!(
                    "SELECT NOT EXISTS(SELECT 1 FROM task_groups g WHERE g.parent_thread=?1
                 AND (g.delivery IN ('collecting','ready') OR {REPORTED} OR {HAS_WORKING_ASSIGNMENT})
                 AND g.folder_id<>?2)"
                ),
                params![thread, identity, turn as i64],
                |row| row.get(0),
            ),
            TaskEvidence::Report(turn) => self.conn.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM task_groups g WHERE g.parent_thread=?1 AND g.folder_id=?2 AND {REPORTED})"
                ),
                params![thread, identity, turn as i64],
                |row| row.get(0),
            ),
            TaskEvidence::Result(task) => self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups g JOIN tasks t ON t.group_id=g.id
                 WHERE g.parent_thread=?1 AND g.folder_id=?2 AND t.id=?3)",
                params![thread, identity, task],
                |row| row.get(0),
            ),
            TaskEvidence::Discussion(group) => self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups g JOIN task_discussions d ON d.group_id=g.id
                 WHERE g.parent_thread=?1 AND g.folder_id=?2 AND g.id=?3)",
                params![thread, identity, group],
                |row| row.get(0),
            ),
        }
        .map_err(|e| format!("could not check the task folder: {e}"))
    }

    pub(crate) fn active_delegates(&self, thread: &str) -> Result<HashSet<String>, String> {
        let failed = |e| format!("could not check the parent's tasks: {e}");
        self.conn
            .prepare(&format!(
                "SELECT DISTINCT COALESCE(t.child_thread,t.id) FROM task_groups g JOIN tasks t ON t.group_id=g.id
             WHERE g.parent_thread=?1 AND {AT_WORK}"
            ))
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
                "UPDATE turns SET assignment_start=?3,done_when=?4,stop_when=?5
             WHERE thread_id=?1 AND turn_number=?2 AND state='working' AND assignment_start IS NULL",
                params![thread, turn, admission, done_when, stop_when],
            )
            .map_err(|e| format!("could not save the assignment conditions: {e}"))?;
        if saved != 1 {
            return Err("This assignment no longer matches the turn.".into());
        }
        Ok(())
    }

    pub(crate) fn record_delegate_source(
        &self,
        thread: &str,
        turn: u64,
        source: &Observation,
        inputs: &[NoteInput],
    ) -> Result<(), String> {
        self.all_or_none("record what the task started from", || {
            self.check_goal_turn(thread, turn)?;
            self.check_assignment_project(thread, turn)
                .map_err(|error| error.message().to_owned())?;
            self.save_delegate_source(thread, turn, source)?;
            self.bind_note_inputs(thread, turn, inputs.iter().copied())
        })
    }

    fn save_delegate_source(&self, thread: &str, turn: u64, source: &Observation) -> Result<(), String> {
        let saved = self
            .conn
            .execute(
                &format!(
                    "{DELEGATE_THREADS}
                 UPDATE turns SET started_from=coalesce((SELECT t.copy->>'$.read' FROM tasks t
                     WHERE t.child_thread=?1 AND t.child_turn=?2),?3) WHERE thread_id=?1 AND turn_number=?2 AND state='working'
                 AND started_from IS NULL AND EXISTS (SELECT 1 FROM delegates WHERE child_thread=?1
                     AND (limited_to='parent' OR access=turns.mode))
                 AND (assignment_start IS NULL OR assignment_start='initial' OR EXISTS (
                    SELECT 1 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                    JOIN threads p ON p.id=g.parent_thread JOIN threads c ON c.id=t.child_thread
                    WHERE t.child_thread=?1 AND t.child_turn=?2 AND g.delivery IN ('collecting','held')
                      AND NOT p.archived AND NOT p.waits_stopped AND NOT c.archived AND NOT c.waits_stopped
                      AND t.stop_scope IS NULL AND t.ended_at IS NULL
                      AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=?1)))"
                ),
                params![
                    thread,
                    turn as i64,
                    serde_json::to_string(source).map_err(|e| e.to_string())?
                ],
            )
            .map_err(|e| format!("could not save what the task started from: {e}"))?;
        if saved != 1 {
            return Err("This assignment no longer matches the turn.".into());
        }
        Ok(())
    }

    pub(crate) fn delegate_evidence(
        &self,
        thread: &str,
        task: &TaskSummary,
        current: Option<&Observation>,
    ) -> Result<Option<DelegateEvidence>, String> {
        let Some(child) = task.child.as_ref().filter(|c| c.thread == thread) else {
            return Ok(None);
        };
        let failed = |e| format!("could not read what the task started from: {e}");
        let mut query = self
            .conn
            .prepare(
                "SELECT turn_number, reply_bytes, started_from, mode
             FROM live_turns WHERE thread_id=?1 AND turn_number IN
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
                Ok(EvidenceTurn {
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
        Ok(Some(DelegateEvidence {
            task: task.id.clone(),
            return_turn,
            outcome: task.state.clone(),
            assigned,
            latest: turns.next().transpose().map_err(failed)?,
            checked: current.map(|c| c.at),
            revision: current.and_then(|c| c.revision.clone()),
            folder: self.folder_beside_copy(thread)?,
        }))
    }

    pub(crate) fn briefed_before(&self, child: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number<?2
                     AND assignment_start IS NOT NULL AND started_from IS NOT NULL)",
            )
            .and_then(|mut q| q.query_row(params![child, turn as i64], |row| row.get(0)))
            .map_err(|e| format!("could not check which work this thread was given before: {e}"))
    }

    pub(crate) fn folder_beside_copy(&self, child: &str) -> Result<Option<String>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT t.cwd FROM tasks t JOIN threads c ON c.id=t.child_thread
                 WHERE t.child_thread=?1 AND {IN_OWN_COPY} ORDER BY t.child_turn DESC LIMIT 1"
            ))
            .and_then(|mut q| q.query_row([child], |row| row.get(0)).optional())
            .map_err(|e| format!("could not find the folder this work was given in: {e}"))
    }

    pub(crate) fn limited_session(&self, thread: &str, instance: &str) -> Result<Option<LimitedSession>, ProjectError> {
        self.conn
            .query_row(
                &format!(
                    "{DELEGATE_THREADS} SELECT instance,model,effort,cwd,access,limited_to,discussion_profile,can_delegate,
                      EXISTS (SELECT 1 FROM tasks WHERE id=delegates.task_id AND system_copy IS NOT NULL)
                      FROM delegates WHERE child_thread=?1 AND limited_to<>'parent'"
                ),
                [thread],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        LimitedSession {
                            collaborate: row.get(6)?,
                            delegates: row.get(7)?,
                            system_copy: row.get(8)?,
                            access: limited_to(row)?,
                            model: row.get(1)?,
                            effort: row.get(2)?,
                            cwd: row.get(3)?,
                        },
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ProjectError::Storage(format!("could not check the assignment: {e}")))?
            .map(|(id, session, access)| {
                if id != instance || access != crate::harness::LIMITED_ACCESS.id() {
                    return Err(ProjectError::Refused("The harness or access does not match the assignment."));
                }
                Ok(session)
            })
            .transpose()
    }

    fn saved_limit(&self, child: &str) -> Result<DelegateAccess, String> {
        self.conn
            .query_row(
                "SELECT limited_to FROM tasks WHERE child_thread=?1 ORDER BY child_turn DESC LIMIT 1",
                [child],
                limited_to,
            )
            .map_err(|e| format!("could not read what the child may do: {e}"))
    }

    pub(crate) fn exchanges_messages(&self, group: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_discussions WHERE group_id=?1)",
                [group],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check how the group works: {e}"))
    }

    pub(crate) fn limited_session_id(
        &self,
        request: &DelegateGroup,
        choice: &Assignment,
        folder: &CheckedFolder,
        continuation_key: &str,
    ) -> Result<Option<String>, String> {
        self.conn.query_row(
            "SELECT c.harness_session_id FROM threads c
             JOIN tasks t ON t.child_thread=c.id AND t.child_turn=(SELECT max(child_turn) FROM tasks WHERE child_thread=c.id)
             JOIN task_groups g ON g.id=t.group_id
             WHERE c.id=?1 AND g.parent_thread=?2 AND t.ended_at IS NOT NULL AND t.limited_to<>'parent'
               AND EXISTS(SELECT 1 FROM task_discussions d WHERE d.group_id=g.id)=?10
               AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.id)
               AND c.archived=0 AND c.waits_stopped=0 AND c.needs_history=0 AND c.needs_handoff=0
               AND g.folder_id=?9
               AND c.cwd=?3 AND t.cwd=c.cwd AND c.harness_instance=?4 AND t.instance=c.harness_instance
               AND c.session_instance=c.harness_instance AND c.session_continuation_key=?5 AND c.harness_session_id<>''
               AND c.model=?6 AND t.model=c.model AND c.effort=?7 AND t.effort=c.effort
               AND c.mode=?8 AND t.access=c.mode
               AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=c.id AND state='working')
               AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id=c.id AND state IN ('queued','steering','confirming'))
               AND NOT EXISTS (SELECT 1 FROM requests WHERE thread_id=c.id AND state='waiting')
               AND NOT EXISTS (SELECT 1 FROM subagents WHERE thread_id=c.id AND state='working')",
            params![choice.continue_child,request.thread,folder.cwd,choice.instance,continuation_key,choice.model,choice.effort,LIMITED_ACCESS.id(),folder.identity,request.messages],
            |row| row.get(0)
        ).optional().map_err(|e| format!("could not check the child's session: {e}"))
    }

    pub(crate) fn ordinary_session_id(
        &self,
        parent: &str,
        choice: &Assignment,
        folder: &CheckedFolder,
    ) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT c.harness_session_id FROM threads c
                 JOIN tasks t ON t.child_thread=c.id AND t.child_turn=(SELECT max(child_turn) FROM tasks WHERE child_thread=c.id)
                 JOIN task_groups g ON g.id=t.group_id
                 WHERE c.id=?1 AND g.parent_thread=?2 AND t.limited_to='parent' AND t.ended_at IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.id)
                   AND NOT c.archived AND NOT c.waits_stopped AND NOT c.needs_history AND NOT c.needs_handoff
                   AND g.folder_id=?4 AND t.cwd=?3 AND (c.cwd=t.cwd OR {IN_OWN_COPY})
                   AND c.harness_instance=?5 AND c.session_instance=c.harness_instance AND c.harness_session_id<>''
                   AND c.model=?6 AND c.effort=?7
                   AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=c.id AND state='working')
                   AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id=c.id AND state IN ('queued','steering','confirming'))
                   AND NOT EXISTS (SELECT 1 FROM requests WHERE thread_id=c.id AND state='waiting')
                   AND NOT EXISTS (SELECT 1 FROM subagents WHERE thread_id=c.id AND state='working')"
                ),
                params![
                    choice.continue_child,
                    parent,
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

    fn record_retry(&self, prior: &StandingChoice, retry: &str) -> Result<(), String> {
        let recorded = self
            .conn
            .execute(
                "INSERT INTO meta (key,value)
                 SELECT 'task_retry:'||id,?2 FROM tasks WHERE id=?1 AND replaced_turn IS NULL
                 ON CONFLICT(key) DO NOTHING",
                params![prior.task, retry],
            )
            .map_err(|e| format!("could not record the retry: {e}"))?;
        if recorded != 1 {
            return Err("That assignment already has a retry or replacement. Check the task again.".into());
        }
        if let Some((turn, member)) = prior.message_member {
            self.conn
                .query_row(
                    "INSERT INTO meta (key,value)
                     VALUES ('message_member:'||?1,json_object('turn',?2,'member',?3,'retry',1)) RETURNING key",
                    params![retry, turn, member],
                    |_| Ok(()),
                )
                .map_err(|e| format!("could not keep the retry’s chosen member: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn record_task_start<T>(
        &self,
        what: &str,
        plans: &[DelegatePlan],
        write: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let save = || self.all_or_none(what, write);
        if plans.iter().any(|plan| plan.copy().is_some()) {
            self.with_full_sync(|| save().map_err(ProjectError::Storage))
                .map_err(|error| error.message().to_owned())
        } else {
            save()
        }
    }

    pub(crate) fn begin_group(
        &self,
        request: &DelegateGroup,
        folder: &CheckedFolder,
        plans: &[DelegatePlan],
        Admission {
            by_person,
            limits,
            project_limit,
            now,
        }: Admission,
    ) -> Result<(DelegateReceipt, Vec<TaskSummary>), String> {
        let cwd = folder.cwd.as_str();
        let group = format!("g-{}", sys::random_hex(12));
        let count = plans
            .iter()
            .filter(|p| !matches!(p, DelegatePlan::Refused { .. }))
            .count();
        self.record_task_start("record the tasks", plans, || {
            if let Some(expected) = request.evidence.as_deref()
                && self.assignment_evidence(&request.thread, request.turn, expected.source)? != *expected
            {
                return Err("The choice of delegate changed. Give the work again.".into());
            }
            if request.inherits_turn_goal() {
                self.check_goal_turn(&request.thread, request.turn)?;
            }
            let note_input = self.note_reader(&request.thread, request.turn)?;
            if let Some(input) = note_input {
                if !Self::goal_notes_visible(&self.conn, input, &request.thread, &[]).map_err(|e| e.to_string())? {
                    return Err(crowbar_protocol::lever::GoalHold::Note.reason().into());
                }
                if plans.iter().any(|plan| !matches!(plan, DelegatePlan::Refused { .. }) && plan.access().limited()) {
                    return Err("Read-only delegates cannot receive work based on project notes.".into());
                }
            }
            let within = self.giving_task(&request.thread, request.turn)?;
            let taken = self.places_taken(&request.thread)?;
            let below_last_level = taken.level + 1 < limits.levels;
            if count == 0
                || plans.len() != request.assignments.len()
                || !request.matching_alternatives(plans)
                || !request.matching_sources(plans, by_person)
                || !limits.room(taken).is_ok_and(|room| count <= room)
                || within.as_ref().is_some_and(|task| task.stopped)
            {
                return Err("This parent cannot take the requested tasks.".into());
            }
            if let Some(mode) = &request.allow_unreviewed
                && plans.iter().any(|plan| matches!(plan, DelegatePlan::Parent {mode,..} | DelegatePlan::Waits {mode,..} if crowbar_protocol::lever::same_access(mode, crate::harness::FULL_ACCESS)))
            {
                self.allow_unreviewed(&request.thread, mode)?;
            }
            let person_chose = by_person || request.is_outgoing() || match request.reviewed_target {
                Some(chosen) => chosen,
                None => self.chosen_on_turn(&request.thread, request.turn)?,
            };
            for task in &request.replaces {
                let updated = self.conn
                    .execute(
                        &format!(
                            "UPDATE tasks SET replaced_turn=?2 WHERE id=?3 AND id IN ({})",
                            chosen_tasks("t.id", "(m.value->>'$.claim' IS NOT 'limit' OR m.value->>'$.kept' IS NOT NULL)")
                        ),
                        params![request.thread, request.turn as i64, task],
                    )
                    .map_err(|e| format!("could not record which chosen target this replaces: {e}"))?;
                if updated != 1 {
                    return Err("The assignment to replace changed. Give the work again.".into());
                }
            }
            self.conn
                .execute(
                    "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,delivery,
                                           created_at,purpose,folder_id,report,within_task,note_input)
                 SELECT ?1,?2,?3,?4,?5,CASE WHEN waits_stopped THEN 'suppressed' ELSE 'collecting' END,?6,?7,?8,?9,?10,?11
                 FROM threads WHERE id=?2 AND archived=0",
                    params![
                        group,
                        request.thread,
                        request.turn as i64,
                        request.key,
                        request.digest()?,
                        now,
                        request.purpose,
                        folder.identity,
                        request.report.as_str(),
                        within.map(|task| task.id),
                        note_input,
                    ],
                )
                .map_err(|e| format!("could not save the group: {e}"))?;
            self.bind_goal_route(request, &group)?;
            self.conn
                .execute(
                    "INSERT INTO goal_wakes(group_id,instance,mode,model,cwd,copy_id)
                 SELECT ?1,harness_instance,mode,model,cwd,copy_id FROM threads
                 WHERE id=?2 AND EXISTS(SELECT 1 FROM goal_group_origins WHERE group_id=?1)",
                    params![group, request.thread],
                )
                .map_err(|e| format!("could not record the goal’s return destination: {e}"))?;
            if request.alternatives {
                let version = plans
                    .first()
                    .and_then(DelegatePlan::copy)
                    .and_then(|copy| copy.alternative.as_ref())
                    .ok_or("the group has no starting files")?;
                self.conn
                    .execute(
                        "INSERT INTO task_version_paths (group_id,paths,fingerprint) VALUES (?1,?2,?3)",
                        params![
                            group,
                            version.paths.bytes(),
                            version.paths.fingerprint(&version.details.basis)
                        ],
                    )
                    .map_err(|e| format!("could not save the starting paths: {e}"))?;
            }
            if request.messages {
                self.conn
                    .execute("INSERT INTO task_discussions (group_id) VALUES (?1)", [&group])
                    .map_err(|e| format!("could not start the task discussion: {e}"))?;
            }
            let mut places = self.reserve_project_places(&request.thread, &group, project_limit)?;
            let members = if person_chose { self.message_members(request)? } else { Default::default() };
            let mut given = Vec::new();
            for (index, (choice, plan)) in request.assignments.iter().zip(plans).enumerate() {
                let id = format!("task-{}", sys::random_hex(12));
                let pick = members.get(&index);
                if let Some(member) = pick {
                    self.save_message_member(&id, member)?;
                }
                let person_chose = person_chose && (pick.is_some() || !request.unapproved.contains_key(&index));
                if !choice.after.is_empty()
                    && !matches!(plan, DelegatePlan::Waits { .. } | DelegatePlan::Refused { .. })
                {
                    return Err("A task with an order starts after the tasks it names.".into());
                }
                if choice.after.is_empty() && !matches!(plan, DelegatePlan::Refused { .. }) {
                    let queued = matches!(plan, DelegatePlan::Waits { .. });
                    if queued != (places == Some(0)) {
                        return Err("The project’s available places changed. Check the task again.".into());
                    }
                    if queued && (request.messages || choice.continue_child.is_some()) {
                        return Err("This assignment needs a project place before it can be given.".into());
                    }
                    if let Some(free) = &mut places {
                        *free = free.saturating_sub(1);
                    }
                }
                let prior = if matches!(plan, DelegatePlan::Refused { .. }) {
                    None
                } else {
                    match self.previous_role(request, choice)? {
                        crate::store::PreviousRole::Ordinary => None,
                        crate::store::PreviousRole::Same(role) => Some(role),
                        crate::store::PreviousRole::Different => return Err(crate::store::DIFFERENT_MEMBER.into()),
                    }
                };
                self.check_continued(request, folder, choice, plan, now)?;
                let (child, turn) = self
                    .begin_child(&request.thread, cwd, choice, &request.prompt(choice), plan, now)?
                    .unzip();
                let (state, ended, error) = match plan {
                    DelegatePlan::Refused { reason, .. } => ("refused", Some(now), Some(reason)),
                    DelegatePlan::Waits { .. } => ("starting", None, None),
                    _ => ("working", None, None),
                };
                let task_at = self.save_answer_position(&request.thread, request.turn)?;
                let task_seq = self.next_activity_seq(&request.thread)?;
                self.conn
                    .execute(
                        "INSERT INTO tasks (id,group_id,position,instance,model,effort,cwd,access,state,created_at,
                                        child_thread,child_turn,ended_at,error,purpose,at,seq,person_chose,limited_to,
                                        why,can_delegate,system_copy,replaces_task,refused_child)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,COALESCE((
                         SELECT can_delegate FROM tasks WHERE child_thread=?11 ORDER BY child_turn DESC LIMIT 1),?21),?22,?23,?24)",
                        params![
                            id,
                            group,
                            index as i64,
                            choice.instance,
                            choice.model,
                            choice.effort,
                            cwd,
                            plan.mode(),
                            state,
                            now,
                            child,
                            turn,
                            ended,
                            error,
                            choice.purpose.as_ref().or(choice.role.as_ref()),
                            task_at as i64,
                            task_seq,
                            person_chose,
                            plan.access().id(),
                            plan.why(),
                            request.fleet.is_none() && below_last_level && plan.tools() == crate::store::DelegateTools::Tasks,
                            system_copy_start(plan,child.as_deref())?,
                            choice.replaces_task,
                            choice.continue_child.as_deref().filter(|_| by_person && choice.role.is_none() && state == "refused"),
                        ],
                    )
                    .map_err(|e| format!("could not save the task: {e}"))?;
                if person_chose && matches!(plan, DelegatePlan::Refused { system_copy: true, .. }) {
                    self.conn.query_row(
                        "INSERT INTO meta (key,value) VALUES ('refused_system_copy:'||?1,'1') RETURNING key",
                        [&id],
                        |_| Ok(()),
                    ).map_err(|e| format!("could not save the experiment’s placement: {e}"))?;
                }
                if let Some(deadline) = &choice.deadline {
                    self.conn.execute(
                        "INSERT INTO meta(key,value) VALUES('task_deadline:'||?1,?2)",
                        params![id,deadline],
                    ).map_err(|e| format!("Could not save the assignment deadline. {e}"))?;
                }
                if let Some(role) = request.role(choice) {
                    let approved = person_chose && !request.unapproved.contains_key(&index);
                    let data = members::assigned_role(request, choice, role, prior.as_deref(), approved.then_some(plan))?;
                    self.conn.query_row(
                        "INSERT INTO meta (key,value) VALUES ('task_role:'||?1,?2) RETURNING key",
                        params![id, data],
                        |_| Ok(()),
                    ).map_err(|e| format!("could not save the task’s role: {e}"))?;
                }
                let source = |task: &str| request.evidence.as_ref()
                    .and_then(|facts| facts.saved.iter().find(|item| item.task == task))
                    .ok_or("The chosen assignment is missing. Give the work again.");
                if let Some(prior) = request.retries.get(&index) {
                    self.record_retry(source(prior)?, &id)?;
                }
                if !matches!(plan, DelegatePlan::Refused { .. }) {
                    for (prior, _) in request.replacements.iter().filter(|(_, member)| member.in_place && member.index == index) {
                        if source(prior)?.replaced_in_place() {
                            continue;
                        }
                        self.conn.query_row(
                            "INSERT INTO meta (key,value)
                             SELECT 'task_replaced_by:'||id,?2 FROM tasks WHERE id=?1 AND replaced_turn=?3
                             RETURNING key",
                            params![prior, id, request.turn as i64],
                            |_| Ok(()),
                        ).map_err(|e| format!("could not record the replacement assignment: {e}"))?;
                    }
                }
                if let Some(fleet) = &request.fleet {
                    self.bind_fleet_task(fleet, &request.thread, request.turn, &group, &id, index)?;
                }
                self.bind_assignment_goal(&id)?;
                if let (Some(child), Some(turn)) = (&choice.continue_child, turn) {
                    self.continue_assignment_notes(child, turn as u64)?;
                }
                self.save_own_mode(&request.thread, &id, choice, plan)?;
                if let DelegatePlan::Waits { allowed, copy, .. } = plan {
                    self.save_waiting(&id, &request.expanded(choice), (*allowed, copy.as_deref(), plan.tools()), &given)?;
                    if choice.after.is_empty() {
                        self.note_project_wait(&id, project_limit)?;
                    }
                }
                given.push((state != "refused").then_some(id));
            }
            self.stop_waiting()?;
            let tasks = self.group_tasks(&request.thread, &group)?;
            if tasks.len() != plans.len() {
                return Err("The group is incomplete.".into());
            }
            Ok((self.receipt(request, group, &tasks)?, tasks))
        })
    }

    fn check_continued(
        &self,
        request: &DelegateGroup,
        folder: &CheckedFolder,
        choice: &Assignment,
        plan: &DelegatePlan,
        now: i64,
    ) -> Result<(), String> {
        let taken = "This child can no longer take the assignment.";
        match plan {
            DelegatePlan::Limited {
                child,
                access,
                continuation_key,
                session_id: Some(session),
                ..
            } => {
                let key = continuation_key.as_deref().ok_or(taken)?;
                if choice.continue_child.as_ref() != Some(child)
                    || self.saved_limit(child)? != *access
                    || self.limited_session_id(request, choice, folder, key)?.as_ref() != Some(session)
                {
                    return Err(taken.into());
                }
            }
            DelegatePlan::Parent {
                child,
                mode,
                session_id: Some(session),
                copy,
                ..
            } => {
                if choice.continue_child.as_ref() != Some(child)
                    || self.ordinary_session_id(&request.thread, choice, folder)?.as_ref() != Some(session)
                    || self.own_copy(child)?.as_ref() != copy.as_ref().map(|taken| &taken.copy.id)
                {
                    return Err(taken.into());
                }
                if choice.workspace.is_some() {
                    let copy = &copy.as_ref().ok_or(taken)?.copy;
                    self.update_task_copy(child, copy)
                        .map_err(|error| error.message().to_owned())?;
                }
                self.set_thread_mode(child, mode, now)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn own_copy(&self, thread: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT copy_id FROM threads WHERE id=?1", [thread], |row| row.get(0))
            .map_err(|e| format!("could not read the child's copy: {e}"))
    }

    fn take_copy(
        &self,
        parent: &str,
        thread: (&str, &NewThread<'_>),
        choice: &Assignment,
        taken: &TakenCopy,
    ) -> Result<(), String> {
        let (child, new) = thread;
        let copy = &taken.copy;
        let receipt = ThreadLaunch {
            thread_id: child.into(),
            title: new.title.into(),
            link: thread_link(child, new.title).unwrap_or_default(),
            project_id: Some(copy.project.clone()),
            cwd: new.cwd.into(),
            copy: Some(Box::new(copy.into())),
            copy_start: Some(copy.start.clone()),
            copy_exclusions: copy.exclusions.iter().map(|e| (e.reason, e.count)).collect(),
            instance: choice.instance.clone(),
            harness_name: new.harness_name.into(),
            model: choice.model.clone(),
            effort: Some(choice.effort.clone()),
            switches: Switches::default(),
            mode: new.mode.into(),
            state: ThreadState::Working,
            turn: Some(1),
        };
        self.claim_task_copy(parent, copy, &receipt, taken.folder)
            .map_err(|e| e.message().to_owned())
    }

    pub(super) fn begin_child(
        &self,
        parent: &str,
        cwd: &str,
        choice: &Assignment,
        message: &str,
        plan: &DelegatePlan,
        now: i64,
    ) -> Result<Option<(String, i64)>, String> {
        let (child, name, session_id) = match plan {
            DelegatePlan::Limited {
                child,
                name,
                session_id,
                ..
            }
            | DelegatePlan::Parent {
                child,
                name,
                session_id,
                ..
            } => (child, name, session_id),
            DelegatePlan::Paired { .. } | DelegatePlan::Waits { .. } | DelegatePlan::Refused { .. } => return Ok(None),
        };
        if session_id.is_none() {
            if choice.continue_child.is_some() {
                return Err("The selected child cannot be replaced by a new one.".into());
            }
            let title = choice.purpose.clone().unwrap_or_else(|| format!("Task with {name}"));
            let copy = match plan {
                DelegatePlan::Parent { copy, .. } => copy.as_deref(),
                _ => None,
            };
            let mode = plan.mode();
            let thread = NewThread {
                project: None,
                title: &title,
                cwd: copy.map_or(cwd, |taken| &taken.copy.working.path),
                harness_instance: &choice.instance,
                harness_name: name,
                mode: &mode,
            };
            self.create_thread(child, &thread, now)?;
            self.conn
                .execute(
                    "UPDATE threads SET (project_id,project_state,project_choices)=
                     (SELECT project_id,project_state,project_choices FROM threads WHERE id=?1)
                     WHERE id=?2",
                    params![parent, child],
                )
                .map_err(|e| format!("could not save the child's project: {e}"))?;
            if let DelegatePlan::Limited {
                continuation_key: Some(key),
                ..
            } = plan
            {
                self.set_thread_session_continuation_key(child, Some(key))?;
            }
            if let Some(taken) = copy {
                self.take_copy(parent, (child, &thread), choice, taken)?;
            } else {
                self.inherit_copy_folder(child, parent)
                    .map_err(|e| format!("could not save the delegate’s working folder: {e}"))?;
            }
            self.set_thread_model(child, &choice.model, now)?;
            self.set_thread_effort(child, Some(&choice.effort), now)?;
        }
        if matches!(plan, DelegatePlan::Parent { mode, .. } if crowbar_protocol::lever::same_access(mode, crate::harness::FULL_ACCESS))
        {
            self.conn
                .execute(
                    "INSERT OR REPLACE INTO meta (key,value)
                 SELECT 'received_unreviewed:'||?2,'yes' FROM meta
                 WHERE key='unreviewed_delegates:'||?1 AND value='yes'",
                    params![parent, child],
                )
                .map_err(|e| format!("Could not save the delegate’s access: {e}"))?;
        }
        let turn = self.create_turn(child, message, Some(TurnOrigin::Assignment), now)? as i64;
        if matches!(plan, DelegatePlan::Parent { session_id: None, .. }) {
            self.inherit_access(child, parent)?;
        }
        self.record_assignment(
            child,
            turn,
            "initial",
            choice.done_when.as_deref(),
            choice.stop_when.as_deref(),
        )?;
        Ok(Some((child.clone(), turn)))
    }

    pub(super) fn save_own_mode(
        &self,
        parent: &str,
        task: &str,
        choice: &Assignment,
        plan: &DelegatePlan,
    ) -> Result<(), String> {
        let DelegatePlan::Parent {
            own_mode,
            copy,
            session_id,
            ..
        } = plan
        else {
            return Ok(());
        };
        let copy = copy
            .as_ref()
            .filter(|_| session_id.is_none() || choice.workspace.is_some())
            .map(|taken| taken.saved())
            .transpose()
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "UPDATE tasks AS t SET chosen=nullif(?1,access),copy=coalesce(?3,(
                     SELECT json_remove(e.copy,'$.alternative') FROM tasks e WHERE e.child_thread=t.child_thread AND e.child_turn<t.child_turn
                     ORDER BY e.child_turn DESC LIMIT 1))
                 WHERE id=?2",
                params![own_mode, task, copy],
            )
            .map_err(|e| format!("could not save where the child works and its own mode: {e}"))?;
        self.expect_files(parent, task, &choice.files)
    }

    pub(super) fn finish_group(&self, parent: &str, task: &TaskSummary) -> Result<Option<TaskReturn>, String> {
        if task.state == TaskState::Interrupted {
            self.conn
                .execute(
                    "UPDATE task_groups SET delivery='held' WHERE id=?1 AND delivery IN ('collecting','held')",
                    [&task.group],
                )
                .map_err(|e| format!("could not hold the interrupted assignment: {e}"))?;
            return Ok(None);
        }
        self.conn
            .execute(
                "UPDATE task_groups SET delivery='ready'
                 WHERE id=?1 AND delivery='collecting'
                   AND NOT EXISTS (SELECT 1 FROM tasks WHERE group_id=?1 AND ended_at IS NULL)",
                [&task.group],
            )
            .map_err(|e| format!("could not mark the results ready: {e}"))?;
        self.conn
            .execute(
                "UPDATE task_groups SET on_hold=0,needs_decision=0 WHERE id=?1 AND (delivery='collecting'
                    OR delivery='held' AND EXISTS (SELECT 1 FROM releasing_tasks WHERE task=?2))",
                [&task.group, &task.id],
            )
            .map_err(|e| format!("could not queue the result: {e}"))?;
        self.report_of(parent, &task.group)
    }

    pub(super) fn report_of(&self, parent: &str, group: &str) -> Result<Option<TaskReturn>, String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT COALESCE(p.session_instance,p.harness_instance),t.cwd,g.recovery_version>0,g.parent_turn
                     FROM task_groups g JOIN threads p ON p.id=g.parent_thread JOIN tasks t ON t.group_id=g.id
                     WHERE g.id=?1 AND p.id=?2 AND t.state<>'refused' AND {TO_REPORT} LIMIT 1"
                ),
                params![group, parent],
                |row| {
                    Ok(TaskReturn {
                        tasks: Vec::new(),
                        recovered: row.get(2)?,
                        parent: parent.into(),
                        turn: row.get::<_, i64>(3)? as u64,
                        group: group.into(),
                        instance: row.get(0)?,
                        cwd: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("could not check whether the group reports: {e}"))
    }

    pub(crate) fn group_results(&self, target: &TaskReturn, unavailable: &[&str]) -> Result<Vec<TaskResult>, String> {
        self.results_for(&target.parent, Some(&target.group), None, unavailable)
    }

    pub(crate) fn task_result(
        &self,
        parent: &str,
        page: &TaskResultPage,
        unavailable: &[&str],
    ) -> Result<Option<TaskResult>, String> {
        self.results_for(parent, None, Some(page), unavailable)
            .map(|mut rows| rows.pop())
    }

    fn results_for(
        &self,
        parent: &str,
        group: Option<&str>,
        page: Option<&TaskResultPage>,
        unavailable: &[&str],
    ) -> Result<Vec<TaskResult>, String> {
        let task = page.map(|p| &p.task);
        let offset = page.map_or(0, |p| p.offset);
        let failed = |e| format!("could not read the results: {e}");
        let mut statement = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS},{RESULT_COLUMNS},(SELECT max(id) FROM goal_note_inputs WHERE turn_id=c.id) AS answer_input,
                    CASE WHEN t.id IN (SELECT task FROM fleet_outbox) THEN
                        (SELECT substr(CAST(answer AS BLOB),?5+1,?3) FROM fleet_outbox WHERE task=t.id)
                         WHEN t.state IN ('done','interrupted') AND c.state='done'
                         THEN coalesce(substr(CAST(c.answer AS BLOB),?5+1,?3),X'')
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
                params![group, parent, RESULT_EXCERPT_BYTES as i64 + 1, task, offset],
                |row| {
                    let replay = self.task_answer_replay(row, Some(parent), unavailable)?;
                    let mut result = read_result(row, offset, replay == NoteReplay::Withheld)?;
                    let text = result.answer.as_deref().or(result.partial.as_deref());
                    result.note_input = replay.delivered(text.is_some_and(|text| !text.is_empty()));
                    Ok(result)
                },
            )
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn task_progress(&self, parent: &str, cwd: &str) -> Result<Vec<TaskProgress>, String> {
        let failed = |e| format!("could not read current assignments: {e}");
        let mut statement = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS},{RESULT_COLUMNS},t.cwd AS folder,
                CASE WHEN t.id IN (SELECT task FROM fleet_outbox) THEN
                    (SELECT substr(CAST(answer AS BLOB),1,?2) FROM fleet_outbox WHERE task=t.id)
                     WHEN t.state IN ('done','interrupted') AND c.state='done'
                     THEN coalesce(substr(CAST(c.answer AS BLOB),1,?2),X'')
                     WHEN t.ended_at IS NOT NULL THEN substr(CAST({PARTIAL_ANSWER} AS BLOB),1,?2)
                     WHEN t.ended_at IS NULL AND c.state='working' THEN substr(CAST(c.reply AS BLOB),-?2)
                     END AS excerpt,
                CASE WHEN t.ended_at IS NULL THEN
                    (SELECT substr(a.title,1,256) FROM acts a WHERE a.thread_id=t.child_thread
                     AND a.turn_number=t.child_turn ORDER BY a.seq DESC LIMIT 1) END AS activity
             FROM task_groups g JOIN tasks t ON t.group_id=g.id
             LEFT JOIN live_turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
             WHERE g.parent_thread=?1 AND {HAS_WORKING_ASSIGNMENT}
               AND NOT EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread)
               AND (t.ended_at IS NOT NULL OR t.stop_scope IS NULL)
             ORDER BY g.seq,t.position LIMIT ?3"
            ))
            .map_err(failed)?;
        let limit = MAX_ACTIVE_DELEGATES * MAX_ACTIVE_DELEGATES;
        let tasks = statement
            .query_map(
                params![parent, RESULT_EXCERPT_BYTES as i64 + 1, (limit + 1) as i64],
                |row| {
                    let used_goal_notes = row.get("used_goal_notes")?;
                    let mut result = read_result(row, 0, used_goal_notes)?;
                    let activity = if used_goal_notes { None } else { row.get("activity")? };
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
                            activity,
                            used_goal_notes,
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
        self.add_task_details(snapshot.iter_mut().map(|progress| &mut progress.result.task))?;
        Ok(snapshot)
    }

    pub(crate) fn hold_goal_return(&self, target: &TaskReturn, reason: &str) -> Result<(), String> {
        self.all_or_none("hold the goal’s report", || {
            self.conn
                .execute(
                    "UPDATE goal_wakes SET held=?2 WHERE group_id=?1",
                    params![target.group, reason],
                )
                .map_err(|e| format!("could not record why the report is held: {e}"))?;
            self.hold_group(target)
        })
    }

    pub(crate) fn failed_goal_return(&self, target: &TaskReturn, retry: bool) -> Result<bool, String> {
        self.all_or_none("check the goal’s report", || {
            let reason = (!retry).then_some("goal-access");
            if self
                .goal_wake_failed(crate::store::GoalWake::Group(&target.group), reason)?
                .is_some()
            {
                self.hold_group(target)?;
                Ok(true)
            } else {
                Ok(false)
            }
        })
    }

    pub(crate) fn hold_group(&self, target: &TaskReturn) -> Result<(), String> {
        self.conn
            .execute(
                &format!("UPDATE task_groups SET {HOLD_RETURNS} AND id=?1 AND parent_thread=?2"),
                params![target.group, target.parent],
            )
            .map(|_| ())
            .map_err(|e| format!("could not hold the results: {e}"))
    }

    pub(crate) fn begin_result_turn(
        &self,
        target: &TaskReturn,
        message: &str,
        now: i64,
        inputs: &[NoteInput],
    ) -> Result<(u64, Option<u64>), String> {
        self.all_or_none("return the results", || {
            self.check_goal_wake(&target.parent, crate::store::GoalWake::Report(&target.group))?;
            let turn = self.create_turn(&target.parent, message, Some(TurnOrigin::TaskResult), now)?;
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
            ).map_err(|e| format!("could not claim the results: {e}"))?;
            if claimed == 0 || claimed != target.tasks.len() {
                return Err("The results are no longer ready to return.".into());
            }
            self.conn
                .execute(
                    "UPDATE task_groups SET delivery='delivered',return_turn=?2 WHERE id=?1 AND delivery='ready'",
                    params![target.group, turn as i64],
                )
                .map_err(|e| format!("could not close the group's report: {e}"))?;
            self.heard_of(&target.parent, turn, &[&target.group])?;
            self.carry_assignment(&target.group, &target.parent, turn)?;
            self.conn.execute(
                "INSERT INTO goal_turns(thread,turn,goal,revision,assignment,wake_turn)
                 SELECT g.parent_thread,?3,w.goal,w.revision,w.assignment,g.parent_turn FROM task_groups g
                 JOIN goal_group_origins w ON w.group_id=g.id
                 WHERE g.id=?1 AND g.parent_thread=?2",
                params![target.group, target.parent, turn as i64],
            ).map_err(|e| format!("could not keep the report’s origin: {e}"))?;
            self.check_goal_turn(&target.parent, turn)?;
            self.bind_note_inputs(&target.parent, turn, inputs.iter().copied())?;
            self.conn.execute("UPDATE goal_wakes SET failures=0,held=NULL WHERE group_id=?1", [&target.group])
                .map_err(|e| format!("could not reset the goal’s report: {e}"))?;
            let assignment = self.input_assignment(&target.parent, turn)?;
            self.inherit_wait_origin(&target.parent, turn, target.turn, assignment.is_some())?;
            Ok((turn, assignment))
        })
    }
}
