use super::{Activity, GoalRequest, ProjectError, preview};
use crate::store::{Store, threads::DELEGATE_THREADS};
use crowbar_protocol::lever::{Decision, DecisionGoal, DecisionLink, DecisionOrigin, DecisionTarget};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, HashMap};

const ATTACHED_OWNERS: &str = "owners(id) AS (
    VALUES (?1)
    UNION SELECT d.parent_thread FROM owners o JOIN delegates d ON d.child_thread=o.id WHERE NOT d.independent
    UNION SELECT s.parent FROM owners o JOIN thread_sides s ON s.child=o.id WHERE NOT s.independent)";

#[derive(Default)]
struct Targets<'a> {
    requests: Vec<GoalRequest<'a>>,
    work: Vec<(DecisionLink, String, bool)>,
}

impl Store {
    fn decision_owners(
        &self,
        decisions: &[Decision],
        pending: Vec<GoalRequest<'_>>,
        unavailable: &[&str],
    ) -> Result<HashMap<DecisionLink, String>, ProjectError> {
        let mut by_owner = BTreeMap::<_, Targets>::new();
        for request in pending {
            let link = &request.link;
            let owner = if request.target.is_some() {
                self.goal_conversation(&link.thread)?
                    .map(|project| (project, link.thread.clone()))
            } else {
                self.goal_owner(&link.thread, link.turn)
                    .map_err(ProjectError::Storage)?
            };
            if let Some(owner) = owner {
                by_owner.entry(owner).or_default().requests.push(request);
            }
        }
        let mut work = self.conn.prepare_cached(
            "WITH origin(goal,revision) AS (
                SELECT w.goal,w.revision FROM goal_group_origins w JOIN task_groups g ON g.id=w.group_id
                WHERE w.group_id=?1 AND g.parent_thread=?2 AND g.parent_turn=?3
                UNION ALL
                SELECT w.goal,w.revision FROM goal_turns w WHERE ?1 IS NULL AND w.thread=?2 AND w.turn=?3)
             SELECT p.project,p.thread,p.id,EXISTS (
                SELECT 1 FROM goal_routes r WHERE r.goal=p.id AND r.group_id=?1 AND p.thread=?2)
             FROM origin w JOIN project_goals p ON p.id=w.goal
             WHERE NOT EXISTS (SELECT 1 FROM goal_revisions r WHERE r.goal=w.goal
                 AND r.revision>w.revision AND (r.state IN ('finished','stopped') OR r.action='correct'))",
        )?;
        for row in decisions {
            let link = &row.link;
            if matches!(
                link.target,
                DecisionTarget::Request { .. } | DecisionTarget::Share { .. }
            ) {
                continue;
            }
            let owner = work
                .query_row(params![link.target.group(), link.thread, link.turn as i64], |r| {
                    Ok(((r.get(0)?, r.get(1)?), r.get(2)?, r.get(3)?))
                })
                .optional()?;
            if let Some((owner, goal, direct)) = owner {
                by_owner
                    .entry(owner)
                    .or_default()
                    .work
                    .push((link.clone(), goal, direct));
            }
        }
        let mut owners = HashMap::new();
        for ((project, thread), targets) in by_owner {
            let activity = Activity::new(&self.conn, &project, &thread, &targets.requests, unavailable)?;
            for (link, goal, direct) in targets.work {
                if direct || activity.visible_turn(&goal, &link.thread, link.turn)? {
                    owners.insert(link, goal);
                }
            }
            for (goal, links) in activity.requests {
                owners.extend(links.into_iter().map(|link| (link.into(), goal.clone())));
            }
        }
        Ok(owners)
    }

    pub(crate) fn attached_goal_conversations(&self, thread: &str) -> rusqlite::Result<Vec<(String, String)>> {
        self.conn
            .prepare_cached(&format!(
                "{DELEGATE_THREADS}, {ATTACHED_OWNERS}
                 SELECT c.project,c.thread FROM owners o JOIN project_conversations c ON c.thread=o.id
                 JOIN projects p ON p.id=c.project JOIN threads t ON t.id=c.thread AND t.project_id=c.project
                 WHERE p.visibility='visible' AND p.archive_id IS NULL AND NOT t.archived"
            ))?
            .query_map([thread], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    fn attached_project(&self, thread: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .prepare_cached(&format!(
                "{DELEGATE_THREADS}, {ATTACHED_OWNERS}
                 SELECT min(project_id) FROM owners o JOIN threads h ON h.id=o.id
                 WHERE NOT h.archived AND h.project_choices IS NULL AND h.project_state IN ('chosen','matched')
                 HAVING count(DISTINCT project_id)=1"
            ))?
            .query_row([thread], |row| row.get(0))
            .optional()
    }

    pub(crate) fn label_decisions(
        &self,
        decisions: &mut [Decision],
        pending: Vec<GoalRequest<'_>>,
        unavailable: &[&str],
    ) -> Result<(), ProjectError> {
        if decisions.is_empty() {
            return Ok(());
        }
        let owners = self.decision_owners(decisions, pending, unavailable)?;
        let mut goal = self.conn.prepare_cached(
            "SELECT g.project,g.thread,g.id,r.revision,substr(r.text,1,512)
             FROM project_goals g JOIN goal_revisions r ON r.goal=g.id
             JOIN projects p ON p.id=g.project JOIN threads h ON h.id=g.thread
             WHERE g.id=?1 AND p.visibility='visible' AND p.archive_id IS NULL
               AND h.project_id=g.project AND h.project_state IN ('chosen','matched')
               AND NOT h.archived AND h.project_choices IS NULL
               AND r.revision=(SELECT max(revision) FROM goal_revisions WHERE goal=g.id)",
        )?;
        let mut project = self.conn.prepare_cached(
            "SELECT substr(name,1,512) FROM projects WHERE id=?1 AND visibility='visible' AND archive_id IS NULL",
        )?;
        for row in decisions {
            if row.project.is_none() && row.origin != DecisionOrigin::Thread {
                row.project = self.attached_project(&row.link.thread)?;
            }
            if let Some(id) = owners.get(&row.link)
                && let Some((owner, label)) = goal
                    .query_row([id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            DecisionGoal {
                                thread: r.get(1)?,
                                goal: r.get(2)?,
                                revision: r.get::<_, i64>(3)? as u64,
                                text: preview(r.get(4)?).unwrap_or_default(),
                            },
                        ))
                    })
                    .optional()?
                && !unavailable.contains(&label.thread.as_str())
                && row.project.as_ref().is_none_or(|project| project == &owner)
            {
                row.project = Some(owner);
                row.goal = Some(label);
            }
            if let Some(id) = &row.project {
                row.project_name = preview(project.query_row([id], |r| r.get(0)).optional()?);
            }
        }
        Ok(())
    }
}
