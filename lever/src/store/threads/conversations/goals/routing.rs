use super::{ProjectError, Store, UNAVAILABLE};
use crate::store::DelegateGroup;
use crate::store::threads::ATTACHED_BRANCH;
use crowbar_protocol::lever::{DelegateAccess, GoalChange, GoalRevision, GoalRoute, GoalWork, TaskChild, TaskState};
use rusqlite::{OptionalExtension, params};

const DIFFERENT: ProjectError =
    ProjectError::Refused("The person chose a different goal. Keep this message with the goal they chose.");
const PERSON: ProjectError =
    ProjectError::Refused("Only the project conversation can route a message from the person.");
const RECENT: usize = 8;
const CONVERSATION: &str = "SELECT c.project FROM project_conversations c JOIN projects p ON p.id=c.project
    JOIN threads t ON t.id=c.thread AND t.project_id=c.project
    WHERE c.thread=?1 AND p.visibility='visible' AND p.archive_id IS NULL AND NOT t.archived
      AND t.project_choices IS NULL AND t.project_state IN ('chosen','matched')";

impl Store {
    pub(crate) fn goal_conversation(&self, thread: &str) -> Result<Option<String>, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(CONVERSATION)?
            .query_row([thread], |row| row.get(0))
            .optional()?)
    }

    pub(crate) fn has_open_goals(&self, thread: &str) -> Result<bool, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT 1 FROM project_goals g WHERE g.thread=?1 AND g.project=({CONVERSATION})
               AND (SELECT state FROM goal_revisions WHERE goal=g.id ORDER BY revision DESC LIMIT 1)
                   IN ('open','awaiting-review')"
            ))?
            .exists([thread])?)
    }

    pub(crate) fn routing_source(&self, thread: &str, turn: u64) -> Result<(String, Option<GoalWork>), ProjectError> {
        let project = self.goal_conversation(thread)?.ok_or(UNAVAILABLE)?;
        let target = self
            .conn
            .prepare_cached(
                "SELECT w.goal,w.revision FROM turns t
             LEFT JOIN goal_turns w ON w.thread=t.thread_id AND w.turn=t.turn_number
             WHERE t.thread_id=?1 AND t.turn_number=?2 AND t.state='working'
               AND t.from_person AND t.sent_by IS NULL AND w.assignment IS NULL",
            )?
            .query_row(params![thread, turn as i64], |row| {
                let goal: Option<String> = row.get(0)?;
                let revision: Option<i64> = row.get(1)?;
                Ok(goal.zip(revision).map(|(goal, revision)| GoalWork {
                    goal,
                    expected_revision: revision as u64,
                }))
            })
            .optional()?
            .ok_or(PERSON)?;
        Ok((project, target))
    }

    fn check_goal_target(&self, request: &DelegateGroup, work: &GoalWork) -> Result<(), ProjectError> {
        if !crate::project::copies::valid_id(&work.goal) || !(1..=i64::MAX as u64).contains(&work.expected_revision) {
            return Err(ProjectError::Invalid("Choose a goal and its current revision.".into()));
        }
        if let Some((pair, scope)) = request.linked_goal() {
            if scope.goal != work.goal
                || scope.revision != work.expected_revision
                || self.goal_conversation(&request.thread)?.as_ref() != Some(&scope.project)
                || !self
                    .project_links(Some(&scope.project))?
                    .iter()
                    .any(|link| scope.matches(pair, link))
            {
                return Err(ProjectError::Refused(
                    "Check the project conversation and the saved link before assigning work.",
                ));
            }
            let source = self
                .conn
                .prepare_cached(
                    "SELECT 1 FROM project_goals g JOIN turns t ON t.thread_id=g.thread AND t.turn_number=g.turn
                 WHERE g.id=?1 AND g.thread=?2 AND g.turn=?3 AND t.from_person AND t.sent_by IS NULL",
                )?
                .exists(params![work.goal, request.thread, request.turn as i64])?;
            if !source {
                return Err(ProjectError::Refused("Choose the original message for this goal."));
            }
            return self.check_goal_work(&scope.project, &request.thread, work);
        }
        let (project, target) = self.routing_source(&request.thread, request.turn)?;
        if target.as_ref().is_some_and(|chosen| chosen.goal != work.goal) {
            return Err(DIFFERENT);
        }
        if request.inherited_goal {
            if target.as_ref() != Some(work)
                || self
                    .goal_turn(&request.thread, request.turn)
                    .map_err(ProjectError::Storage)?
                    != crate::store::GoalTurn::Open
            {
                return Err(DIFFERENT);
            }
            Ok(())
        } else {
            self.check_goal_work(&project, &request.thread, work)
        }
    }

    pub(crate) fn check_goal_route(&self, request: &DelegateGroup) -> Result<(), ProjectError> {
        if let Some(work) = &request.goal {
            self.check_goal_target(request, work)?;
        }
        for child in request
            .assignments
            .iter()
            .filter_map(|choice| choice.continue_child.as_deref())
        {
            let eligible = self
                .conn
                .prepare_cached(&format!(
                    "WITH RECURSIVE roots(id,turn) AS (SELECT child_thread,NULL FROM promotions), {ATTACHED_BRANCH},
                          current(goal) AS (SELECT coalesce(?3,(SELECT goal FROM goal_turns WHERE thread=?1 AND turn=?4))),
                          previous AS (SELECT w.goal,w.assignment,g.parent_thread FROM tasks t JOIN task_groups g ON g.id=t.group_id
                              LEFT JOIN goal_group_origins w ON w.group_id=g.id
                              WHERE t.child_thread=?2 ORDER BY t.child_turn DESC LIMIT 1)
                     SELECT CASE
                       WHEN current.goal IS NULL AND previous.goal IS NULL THEN 1
                       WHEN previous.parent_thread IS NOT ?1 OR EXISTS (SELECT 1 FROM promotions WHERE child_thread=?2) THEN 0
                       WHEN current.goal IS NOT NULL THEN previous.goal IS current.goal
                       ELSE previous.assignment IS NOT NULL AND
                         (EXISTS (SELECT 1 FROM roots WHERE id=?1) OR EXISTS (SELECT 1 FROM branch WHERE child=?1)) END
                     FROM current LEFT JOIN previous ON true",
                ))?
                .query_row(
                    params![
                        request.thread,
                        child,
                        request.goal.as_ref().map(|w| &w.goal),
                        request.turn as i64
                    ],
                    |r| r.get::<_, bool>(0),
                )?;
            if !eligible {
                return Err(ProjectError::Refused(
                    "Choose a child from the same work or give a fresh assignment.",
                ));
            }
        }
        Ok(())
    }

    pub(in crate::store::threads) fn bind_goal_route(
        &self,
        request: &DelegateGroup,
        group: &str,
    ) -> Result<(), String> {
        self.check_goal_route(request).map_err(|e| e.message().to_owned())?;
        let Some(work) = &request.goal else {
            return Ok(());
        };
        self.conn
            .execute(
                "INSERT INTO goal_routes(group_id,goal,revision,linked_after_completion,linked_prior_denials)
                 VALUES(?1,?2,?3,
                     CASE WHEN ?4 THEN (SELECT coalesce(max(completed),0) FROM goal_turns WHERE thread=?5 AND goal=?2) END,
                     CASE WHEN ?4 THEN (SELECT json_group_array(r.id) FROM goal_denials r
                         LEFT JOIN goal_turns x ON x.thread=r.thread_id AND x.turn=r.turn_number
                         WHERE r.thread_id=?5 AND coalesce(r.proposed_goal,x.goal)=?2) END)",
                params![
                    group,
                    work.goal,
                    work.expected_revision as i64,
                    request.linked_goal().is_some(),
                    request.thread
                ],
            )
            .map_err(|e| format!("could not save the assignment’s goal: {e}"))?;
        Ok(())
    }

    pub(super) fn check_goal_request(&self, thread: &str, turn: u64, change: &GoalChange) -> Result<(), ProjectError> {
        let (_, chosen) = self.routing_source(thread, turn)?;
        match change {
            GoalChange::Add { turn: source, .. } if *source == turn && chosen.is_none() => Ok(()),
            GoalChange::Correct { goal, .. } if chosen.is_none_or(|target| target.goal == *goal) => Ok(()),
            _ => Err(DIFFERENT),
        }
    }

    pub(super) fn save_goal_request(&self, thread: &str, turn: u64, entry: &GoalRevision) -> Result<(), ProjectError> {
        if entry.change == super::GoalChangeKind::Correct
            && self.person_waits_on_goal(&entry.goal, entry.revision - 1)?
        {
            return Err(ProjectError::Refused(
                "A message from the person is waiting for this goal here or in an attached child. Check it before correcting the goal.",
            ));
        }
        self.conn.execute(
            "INSERT INTO goal_requests(goal,revision,thread,turn) VALUES(?1,?2,?3,?4)",
            params![entry.goal, entry.revision as i64, thread, turn as i64],
        )?;
        let scoped = self
            .conn
            .prepare_cached("SELECT w.id FROM goal_turns w WHERE w.thread=?1 AND w.turn=?2 AND w.goal=?3")?
            .query_row(params![thread, turn as i64, entry.goal], |r| r.get::<_, i64>(0))
            .optional()?;
        if let Some(id) = scoped {
            let updated = self.conn.execute(
                "UPDATE goal_turns SET revision=?2 WHERE id=?1
                 AND NOT EXISTS (SELECT 1 FROM task_groups WHERE parent_thread=?3 AND parent_turn=?4)
                 AND NOT EXISTS (SELECT 1 FROM waits WHERE goal_source=?1)
                 AND NOT EXISTS (SELECT 1 FROM queued WHERE goal_source=?1)
                 AND NOT EXISTS (SELECT 1 FROM root_asks WHERE thread_id=?3 AND turn_number=?4)
                 AND NOT EXISTS (SELECT 1 FROM subagents s WHERE s.thread_id=?3 AND (s.owner_turn=?4 OR
                       s.pending_launch IS NOT NULL AND (s.state='working' OR s.ended_at IS NULL OR s.turn_number=?4
                          OR s.ended_at>=(SELECT created_at FROM turns WHERE thread_id=?3 AND turn_number=?4)
                          OR EXISTS (SELECT 1 FROM subagent_acts a WHERE a.subagent_id=s.id AND a.state='background')
                          OR EXISTS (SELECT 1 FROM requests r WHERE r.thread_id=?3 AND r.subagent_id=s.id AND r.state='waiting'))))
                 AND NOT EXISTS (SELECT 1 FROM acts WHERE thread_id=?3 AND turn_number=?4 AND state='background')
                 AND NOT EXISTS (SELECT 1 FROM requests WHERE thread_id=?3 AND turn_number=?4 AND state='waiting')",
                params![id, entry.revision as i64, thread, turn as i64],
            )?;
            if updated != 1 {
                return Err(ProjectError::Refused(
                    "Work already belongs to this turn. Ask the person to use Correct goal to replace it.",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn goal_destinations(
        &self,
        thread: &str,
        row: &mut GoalRevision,
        first: u64,
        last: u64,
    ) -> Result<(), ProjectError> {
        let mut query = self.conn.prepare_cached(
            "WITH routes AS (
                SELECT w.revision,g.parent_turn,t.id AS task,t.child_thread AS thread,c.turn_number AS turn,
                       t.instance,coalesce(t.goal_copy_id,t.copy->>'$.copy_id') AS copy_id,t.access AS mode,t.limited_to,t.state,
                       t.goal_sent_turn IS NOT NULL AS sent,
                       t.goal_attempt_turn IS NOT NULL OR coalesce(dispatch.prompt_may_have_been_sent,0) AS uncertain,
                       EXISTS(SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread) AS independent,
                       g.seq,t.position
                FROM goal_group_origins w JOIN task_groups g ON g.id=w.group_id JOIN tasks t ON t.group_id=g.id
                LEFT JOIN task_dispatch dispatch ON dispatch.task=t.id
                LEFT JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=coalesce(t.goal_sent_turn,t.goal_attempt_turn,t.progress_turn,t.child_turn)
                WHERE w.goal=?1 AND g.parent_thread=?2 AND w.revision BETWEEN ?3 AND ?4
                  AND NOT EXISTS (SELECT 1 FROM fleet_outbox f WHERE f.task=t.id)
                UNION ALL
                SELECT w.revision,w.turn,NULL,w.thread,w.turn,w.instance,w.copy_id,coalesce(t.mode,''),'parent',t.state,
                       t.prompted,w.dispatch_attempted,0,0,0
                FROM goal_turns w JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
                WHERE w.goal=?1 AND w.thread=?2 AND t.from_person AND w.revision BETWEEN ?3 AND ?4)
             SELECT *,EXISTS(SELECT 1 FROM goal_revisions r
                    WHERE r.goal=?1 AND r.revision>routes.revision AND r.action='correct') AS review
             FROM routes ORDER BY parent_turn DESC,seq DESC,position LIMIT ?5",
        )?;
        let mut routes = query
            .query_map(
                params![row.goal, thread, first as i64, last as i64, RECENT as i64 + 1],
                |r| {
                    let destination = r
                        .get::<_, Option<String>>("thread")?
                        .zip(r.get::<_, Option<i64>>("turn")?)
                        .map(|(thread, turn)| TaskChild {
                            thread,
                            turn: turn as u64,
                        });
                    let sent: bool = r.get("sent")?;
                    let uncertain = !sent && r.get("uncertain")?;
                    Ok(GoalRoute {
                        revision: r.get::<_, i64>("revision")? as u64,
                        source_turn: r.get::<_, i64>("parent_turn")? as u64,
                        task: r.get("task")?,
                        destination,
                        instance: r.get("instance")?,
                        copy: r.get("copy_id")?,
                        mode: r.get("mode")?,
                        limit: DelegateAccess::parse(&r.get::<_, String>("limited_to")?)
                            .filter(|level| level.limited()),
                        state: TaskState::from(r.get::<_, String>("state")?),
                        sent,
                        uncertain,
                        independent: r.get("independent")?,
                        unavailable: false,
                        review: (sent || uncertain) && r.get("review")?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        row.earlier_routes = routes.len() > RECENT;
        routes.truncate(RECENT);
        row.routes = routes;
        Ok(())
    }
}
