mod integration;
mod routing;
mod status;
mod stop;

use super::super::idle_branch;
use super::{ConversationTarget, ProjectError, Store};
use crate::store::{AssignmentProgress, GoalPageOptions, GoalRequest, GoalStop};
use crate::sys;
use crowbar_protocol::lever::{
    ChangeGoal, GOAL_VERSION, GoalActor, GoalChange, GoalChangeKind, GoalChanged, GoalDestination, GoalPage,
    GoalRevision, GoalSource, GoalState, MAX_GOAL_BYTES, OpenGoalSource, ProjectGoals, note_hides_text,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};

const PAGE: usize = 32;
const UNAVAILABLE: ProjectError =
    ProjectError::Changed("The project conversation is unavailable. Reopen the project to check its goals.");
const STALE: ProjectError = ProjectError::Refused("This goal changed. Check its latest revision and try again.");
const KEY_USED: ProjectError = ProjectError::Refused("That key was already used. Check the project’s goals.");
const SELECT: &str = "SELECT g.id,g.turn,substr(t.message,1,257),r.revision,r.text,r.done_when,r.stop_when,
               r.state,r.actor,r.action,r.changed,g.sequence,
               (SELECT turn FROM goal_requests q WHERE q.goal=r.goal AND q.revision=r.revision)
        FROM project_goals g JOIN goal_revisions r ON r.goal=g.id
        JOIN turns t ON t.thread_id=g.thread AND t.turn_number=g.turn
        WHERE g.project=?1 AND g.thread=?2 AND t.from_person=1";

fn excerpt(mut source: String) -> String {
    if let Some((end, _)) = source.char_indices().nth(256) {
        source.truncate(end);
        source.push('…');
    }
    source
}

fn revision(row: &rusqlite::Row<'_>) -> rusqlite::Result<GoalRevision> {
    Ok(GoalRevision {
        goal: row.get(0)?,
        turn: row.get::<_, i64>(1)? as u64,
        source: excerpt(row.get(2)?),
        revision: row.get::<_, i64>(3)? as u64,
        text: row.get(4)?,
        done_when: row.get(5)?,
        stop_when: row.get(6)?,
        state: GoalState::from(row.get::<_, String>(7)?),
        actor: GoalActor::from(row.get::<_, String>(8)?),
        change: GoalChangeKind::from(row.get::<_, String>(9)?),
        changed: row.get(10)?,
        changed_turn: row.get::<_, Option<i64>>(12)?.map(|n| n as u64),
        routes: Vec::new(),
        earlier_routes: false,
        continuations: Vec::new(),
        earlier_continuations: false,
        scope: None,
        pending_stops: Vec::new(),
    })
}

fn goal_source(conn: &Connection, thread: &str, turn: Option<u64>) -> rusqlite::Result<Option<GoalSource>> {
    conn.prepare_cached(
        "SELECT turn_number,substr(message,1,?2) FROM turns
         WHERE thread_id=?1 AND from_person=1 AND (?3 IS NULL OR turn_number=?3) ORDER BY turn_number DESC LIMIT 1",
    )?
    .query_row(
        params![thread, MAX_GOAL_BYTES as i64 + 1, turn.map(|n| n as i64)],
        |row| {
            let mut message: String = row.get(1)?;
            let shortened = message.len() > MAX_GOAL_BYTES;
            message.truncate(message.floor_char_boundary(MAX_GOAL_BYTES));
            Ok(GoalSource {
                turn: row.get::<_, i64>(0)? as u64,
                message,
                shortened,
            })
        },
    )
    .optional()
}

fn checked(text: &str) -> Result<&str, ProjectError> {
    if text.len() > MAX_GOAL_BYTES {
        return Err(ProjectError::Invalid("Keep each goal field within 4 KB.".into()));
    }
    if text.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\t')) || note_hides_text(text) {
        return Err(ProjectError::Invalid(
            "Remove hidden or control characters from the goal.".into(),
        ));
    }
    Ok(text.trim())
}

fn wording(text: &str) -> Result<String, ProjectError> {
    let text = checked(text)?;
    if text.is_empty() {
        return Err(ProjectError::Invalid("Write what you want to accomplish.".into()));
    }
    Ok(text.to_owned())
}

fn condition(text: Option<&str>, saved: Option<String>) -> Result<Option<String>, ProjectError> {
    match text {
        Some(text) => Ok(Some(checked(text)?.to_owned()).filter(|s| !s.is_empty())),
        None => Ok(saved),
    }
}

fn change(
    conn: &Connection,
    request: &ChangeGoal,
    idle: bool,
    actor: GoalActor,
    now: i64,
) -> Result<GoalRevision, ProjectError> {
    let (goal, expected) =
        match &request.change {
            GoalChange::Add {
                turn,
                text,
                done_when,
                stop_when,
            } => {
                let source = conn.query_row(
                "SELECT substr(message,1,257) FROM turns WHERE thread_id=?1 AND turn_number=?2 AND from_person=1",
                params![request.thread, *turn as i64],
                |row| row.get(0),
            ).optional()?.ok_or_else(|| ProjectError::Invalid(
                "Choose one of your messages in this project conversation.".into(),
            ))?;
                let goal = GoalRevision {
                    goal: format!("g-{}", sys::random_hex(12)),
                    turn: *turn,
                    source: excerpt(source),
                    revision: 1,
                    text: wording(text)?,
                    done_when: condition(done_when.as_deref(), None)?,
                    stop_when: condition(stop_when.as_deref(), None)?,
                    state: GoalState::Open,
                    actor,
                    change: GoalChangeKind::Add,
                    changed: now,
                    changed_turn: None,
                    routes: Vec::new(),
                    earlier_routes: false,
                    continuations: Vec::new(),
                    earlier_continuations: false,
                    scope: None,
                    pending_stops: Vec::new(),
                };
                conn.execute(
                    "INSERT INTO project_goals(id,project,thread,turn) VALUES(?1,?2,?3,?4)",
                    params![goal.goal, request.project, request.thread, *turn as i64],
                )?;
                return Ok(goal);
            }
            GoalChange::Edit {
                goal,
                expected_revision,
                ..
            }
            | GoalChange::Correct {
                goal,
                expected_revision,
                ..
            }
            | GoalChange::Finish {
                goal,
                expected_revision,
            }
            | GoalChange::Stop {
                goal,
                expected_revision,
            }
            | GoalChange::Resume {
                goal,
                expected_revision,
            }
            | GoalChange::Reopen {
                goal,
                expected_revision,
            } => (goal, expected_revision),
        };
    let mut current = conn
        .prepare_cached(&format!("{SELECT} AND g.id=?3 ORDER BY r.revision DESC LIMIT 1"))?
        .query_row(params![request.project, request.thread, goal], revision)
        .optional()?
        .ok_or(UNAVAILABLE)?;
    if current.revision != *expected {
        return Err(STALE);
    }
    match &request.change {
        GoalChange::Edit {
            text,
            done_when,
            stop_when,
            ..
        }
        | GoalChange::Correct {
            text,
            done_when,
            stop_when,
            ..
        } if current.state == GoalState::Open => {
            current.text = wording(text)?;
            current.done_when = condition(done_when.as_deref(), current.done_when)?;
            current.stop_when = condition(stop_when.as_deref(), current.stop_when)?;
            current.change = if matches!(request.change, GoalChange::Correct { .. }) {
                GoalChangeKind::Correct
            } else {
                GoalChangeKind::Edit
            };
        }
        GoalChange::Stop { .. } if current.state == GoalState::Open => {
            current.state = GoalState::Stopped;
            current.change = GoalChangeKind::Stop;
        }
        GoalChange::Resume { .. } if current.state == GoalState::Stopped => {
            current.state = GoalState::Open;
            current.change = GoalChangeKind::Resume;
        }
        GoalChange::Finish { .. } | GoalChange::Reopen { .. } if !idle => {
            return Err(ProjectError::Refused(
                "Wait for the conversation to be idle before finishing or reopening a goal.",
            ));
        }
        GoalChange::Finish { .. } if current.state == GoalState::Open => {
            current.state = GoalState::Finished;
            current.change = GoalChangeKind::Finish;
        }
        GoalChange::Reopen { .. } if current.state == GoalState::Finished => {
            current.state = GoalState::Open;
            current.change = GoalChangeKind::Reopen;
        }
        _ => {
            return Err(ProjectError::Refused(
                "Check whether this goal is open, stopped or finished first.",
            ));
        }
    }
    current.revision += 1;
    current.actor = actor;
    current.changed_turn = None;
    current.changed = now;
    Ok(current)
}

impl Store {
    fn goal_idle(&self, project: &str, thread: &str, idle: bool) -> Result<bool, ProjectError> {
        match self.conversation_target(project, None) {
            Ok(ConversationTarget::Bound(id)) if id == thread => Ok(idle
                && self
                    .conn
                    .prepare_cached(&idle_branch("pending_root_asks"))?
                    .query_row([thread], |row| row.get(0))?),
            Err(e @ ProjectError::Storage(_)) => Err(e),
            _ => Err(UNAVAILABLE),
        }
    }

    fn unmatched_helpers(&self, thread: &str) -> Result<u32, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT count(*) FROM subagents s WHERE s.thread_id=?1 AND s.owner_turn IS NULL
             AND (s.state='working' OR EXISTS (
                 SELECT 1 FROM subagent_acts a WHERE a.subagent_id=s.id AND a.state='background'))",
            )?
            .query_row([thread], |row| row.get(0))?)
    }

    #[cfg(test)]
    pub(crate) fn read_project_goals(
        &self,
        query: &ProjectGoals,
        idle: bool,
        pending: &[GoalRequest<'_>],
        unavailable: &[&str],
    ) -> Result<GoalPage, ProjectError> {
        self.goal_page_with_capacity(
            query,
            GoalPageOptions {
                idle,
                pending: Some(pending),
                unavailable,
                settings: Some(&crowbar_protocol::lever::DelegationSettings::default()),
                progress: |_: &str, _: u64| None,
                handoff_limit: None,
            },
        )
    }

    pub(crate) fn goal_page(
        &self,
        query: &ProjectGoals,
        idle: bool,
        pending: &[GoalRequest<'_>],
        unavailable: &[&str],
        handoff_limit: Option<usize>,
    ) -> Result<GoalPage, ProjectError> {
        self.goal_page_with_capacity(
            query,
            GoalPageOptions {
                idle,
                pending: Some(pending),
                unavailable,
                settings: None,
                progress: |_: &str, _: u64| None,
                handoff_limit,
            },
        )
    }

    pub(crate) fn goal_page_with_capacity<F>(
        &self,
        query: &ProjectGoals,
        options: GoalPageOptions<'_, '_, F>,
    ) -> Result<GoalPage, ProjectError>
    where
        F: for<'a> Fn(&'a str, u64) -> Option<AssignmentProgress>,
    {
        let GoalPageOptions {
            idle,
            pending,
            unavailable,
            settings,
            progress,
            handoff_limit,
        } = options;
        let tx = self.conn.unchecked_transaction()?;
        let idle = self.goal_idle(&query.project, &query.thread, idle)?;
        let capacity = if query.goal.is_none() && pending.is_some() && handoff_limit.is_none() {
            Some(Box::new(
                self.project_queue(&query.project, settings, unavailable, progress)
                    .map_err(ProjectError::Storage)?,
            ))
        } else {
            None
        };
        let limit = handoff_limit.unwrap_or(PAGE).clamp(1, PAGE);
        let filter = if handoff_limit.is_some() {
            "AND g.sequence>?3 AND ?4 IS NULL AND r.state IN ('open','awaiting-review')
             AND r.revision=(SELECT max(revision) FROM goal_revisions WHERE goal=g.id)
             ORDER BY EXISTS(SELECT 1 FROM goal_turns w JOIN turns a ON a.thread_id=w.thread AND a.turn_number=w.turn
                             WHERE w.goal=g.id AND w.thread=g.thread AND a.state='working') DESC,
                      r.changed DESC,g.sequence DESC"
        } else if query.goal.is_some() {
            "AND g.id=?4 AND r.revision>?3 ORDER BY r.revision"
        } else {
            "AND g.sequence>?3 AND ?4 IS NULL
             AND r.revision=(SELECT max(revision) FROM goal_revisions WHERE goal=g.id)
             ORDER BY g.sequence"
        };
        let after = query.after.unwrap_or_default() as i64;
        let mut rows = tx
            .prepare_cached(&format!("{SELECT} {filter} LIMIT ?5"))?
            .query_map(
                params![query.project, query.thread, after, query.goal, limit as i64 + 1],
                |row| {
                    let cursor = row.get::<_, i64>(if query.goal.is_some() { 3 } else { 11 })? as u64;
                    Ok((cursor, revision(row)?))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.is_empty() && query.goal.is_some() && query.after.is_none() {
            return Err(UNAVAILABLE);
        }
        let next = (rows.len() > limit).then(|| rows[limit - 1].0);
        rows.truncate(limit);
        let mut status = std::collections::BTreeMap::new();
        if !rows.is_empty() {
            let mut activity = status::Activity::new(
                &tx,
                &query.project,
                &query.thread,
                pending.unwrap_or_default(),
                unavailable,
            )?;
            let mut work = tx.prepare_cached(
                "SELECT 1 FROM goal_turns WHERE goal=?1
                 UNION ALL SELECT 1 FROM goal_routes WHERE goal=?1
                 UNION ALL SELECT 1 FROM queued WHERE goal=?1 AND state='queued'",
            )?;
            for (_, goal) in &mut rows {
                if work.exists([&goal.goal])? {
                    let first = if query.goal.is_some() { goal.revision } else { 1 };
                    self.goal_destinations(&query.thread, goal, first, goal.revision)?;
                    activity.check_destinations(goal)?;
                    activity.continuations(goal, first, &query.thread)?;
                    if query.goal.is_none() {
                        goal.pending_stops = self.pending_goal_stops(&goal.goal)?;
                        if goal.state == GoalState::Open {
                            goal.scope = self.goal_scope(&goal.goal, goal.revision)?;
                        }
                    }
                }
                if query.goal.is_none() && pending.is_some() {
                    status.insert(
                        goal.goal.clone(),
                        activity.read(goal, capacity.as_deref(), handoff_limit.is_none())?,
                    );
                }
            }
        }
        let unmatched_helpers = self.unmatched_helpers(&query.thread)?;
        let latest = goal_source(&tx, &query.thread, None)?;
        let source = match query.source_turn {
            Some(turn) => goal_source(&tx, &query.thread, Some(turn))?,
            None => None,
        };
        tx.commit()?;
        Ok(GoalPage {
            version: GOAL_VERSION,
            project: query.project.clone(),
            thread: query.thread.clone(),
            request: query.request.clone(),
            goal: query.goal.clone(),
            latest,
            source,
            idle,
            session_jobs: false,
            unmatched_helpers,
            status,
            capacity,
            goals: rows.into_iter().map(|(_, goal)| goal).collect(),
            next,
        })
    }

    pub(crate) fn goal_source_available(
        &self,
        query: &OpenGoalSource,
        pending: &[GoalRequest<'_>],
        unavailable: &[&str],
    ) -> Result<bool, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        self.goal_idle(&query.project, &query.thread, false)?;
        let source = matches!(
            query.link.target,
            GoalDestination::Source | GoalDestination::Instruction
        );
        let historical = source
            || matches!(
                query.link.target,
                GoalDestination::Route { history: true, .. } | GoalDestination::Continuation { history: true, .. }
            );
        let Some(mut goal) = tx
            .prepare_cached(&format!(
                "{SELECT} AND g.id=?3 AND r.revision=?4 AND
                 (?5 OR r.revision=(SELECT max(revision) FROM goal_revisions WHERE goal=g.id))"
            ))?
            .query_row(
                params![
                    query.project,
                    query.thread,
                    query.goal,
                    query.revision as i64,
                    historical
                ],
                revision,
            )
            .optional()?
        else {
            return Ok(false);
        };
        let status = if source {
            None
        } else if let GoalDestination::Continuation { history, .. } = query.link.target {
            let first = if history { goal.revision } else { 1 };
            let activity = status::Activity::new(&tx, &query.project, &query.thread, &[], unavailable)?;
            activity.continuations(&mut goal, first, &query.thread)?;
            None
        } else if let GoalDestination::Route { history, .. } = query.link.target {
            let last = goal.revision;
            self.goal_destinations(&query.thread, &mut goal, if history { last } else { 1 }, last)?;
            let activity = status::Activity::new(&tx, &query.project, &query.thread, &[], unavailable)?;
            if !activity.visible_turn(&goal.goal, &query.link.thread, query.link.turn)? {
                return Ok(false);
            }
            None
        } else {
            if goal.state == GoalState::Open {
                goal.scope = self.goal_scope(&goal.goal, goal.revision)?;
            }
            let mut activity = status::Activity::new(&tx, &query.project, &query.thread, pending, unavailable)?;
            Some(activity.read(&goal, None, true)?)
        };
        tx.commit()?;
        Ok(query.link.available(&query.thread, &goal, status.as_ref()))
    }

    pub(crate) fn change_goal(
        &self,
        request: &ChangeGoal,
        idle: bool,
        actor: GoalActor,
        now: i64,
    ) -> Result<(GoalChanged, GoalStop), ProjectError> {
        self.save_goal(request, idle, actor, None, now)
    }

    pub(crate) fn route_goal(
        &self,
        request: &ChangeGoal,
        turn: u64,
        now: i64,
    ) -> Result<(GoalChanged, GoalStop), ProjectError> {
        self.save_goal(request, false, GoalActor::Agent, Some(turn), now)
    }

    fn save_goal(
        &self,
        request: &ChangeGoal,
        idle: bool,
        actor: GoalActor,
        agent_turn: Option<u64>,
        now: i64,
    ) -> Result<(GoalChanged, GoalStop), ProjectError> {
        let begin = || rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate);
        let tx = begin()?;
        let linked = match &request.change {
            GoalChange::Add { .. } => false,
            GoalChange::Edit { goal, .. }
            | GoalChange::Correct { goal, .. }
            | GoalChange::Finish { goal, .. }
            | GoalChange::Stop { goal, .. }
            | GoalChange::Resume { goal, .. }
            | GoalChange::Reopen { goal, .. } => tx
                .prepare_cached("SELECT 1 FROM goal_integrations WHERE goal=?1")?
                .exists([goal])?,
        };
        let save = |tx| self.write_goal(tx, request, idle, actor, agent_turn, now);
        if linked {
            tx.rollback()?;
            self.with_full_sync(|| save(begin()?))
        } else {
            save(tx)
        }
    }

    fn write_goal(
        &self,
        tx: rusqlite::Transaction<'_>,
        request: &ChangeGoal,
        idle: bool,
        actor: GoalActor,
        agent_turn: Option<u64>,
        now: i64,
    ) -> Result<(GoalChanged, GoalStop), ProjectError> {
        let idle = self.goal_idle(&request.project, &request.thread, idle)?;
        let mut key = Sha256::new();
        if let Some(turn) = agent_turn {
            self.check_goal_request(&request.thread, turn, &request.change)?;
            key.update(b"project-goal\0");
            key.update(request.thread.as_bytes());
            key.update([0]);
        }
        key.update(request.key.as_bytes());
        let key = key.finalize();
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, &request.change).map_err(|e| ProjectError::Storage(e.to_string()))?;
        let digest = hash.finalize();
        let replayed = tx.execute(
            "INSERT INTO goal_keys(key_hash) VALUES(?1) ON CONFLICT DO NOTHING",
            [key.as_slice()],
        )? == 0;
        let mut goal = if replayed {
            tx.prepare_cached(&format!("{SELECT} AND r.key_hash=?3 AND r.digest=?4"))?
                .query_row(
                    params![request.project, request.thread, key.as_slice(), digest.as_slice()],
                    revision,
                )
                .optional()?
                .ok_or(KEY_USED)?
        } else {
            let mut entry = change(&tx, request, idle, actor, now)?;
            if entry.change == GoalChangeKind::Finish {
                if self.goal_scope(&entry.goal, entry.revision)?.is_some() {
                    return Err(ProjectError::Refused(
                        "This goal still has work attached. Check its tasks, waits and reports first.",
                    ));
                }
                self.clear_goal_asks(&entry.goal, entry.revision)?;
            }
            tx.execute(
                "INSERT INTO goal_revisions(goal,revision,text,done_when,stop_when,state,actor,action,changed,key_hash,digest)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![entry.goal, entry.revision as i64, entry.text, entry.done_when, entry.stop_when, entry.state.as_str(),
                    entry.actor.as_str(), entry.change.as_str(), entry.changed, key.as_slice(), digest.as_slice()],
            )?;
            if let Some(turn) = agent_turn {
                self.save_goal_request(&request.thread, turn, &entry)?;
                entry.changed_turn = Some(turn);
            }
            entry
        };
        let stop = if !replayed && matches!(goal.change, GoalChangeKind::Stop | GoalChangeKind::Correct) {
            self.stop_goal_work(&goal.goal, goal.revision - 1, now)?
        } else {
            GoalStop::default()
        };
        if goal.change == GoalChangeKind::Correct {
            let previous = goal.revision - 1;
            self.goal_destinations(&request.thread, &mut goal, 1, previous)?;
            status::Activity::new(&tx, &request.project, &request.thread, &[], &[])?.check_destinations(&mut goal)?;
        }
        let unmatched_helpers = self.unmatched_helpers(&request.thread)?;
        let pending_stops = self.pending_goal_stops(&goal.goal)?;
        tx.commit()?;
        Ok((
            GoalChanged {
                pending_stops,
                unmatched_helpers,
                version: GOAL_VERSION,
                project: request.project.clone(),
                thread: request.thread.clone(),
                key: request.key.clone(),
                goal,
                replayed,
            },
            stop,
        ))
    }
}
