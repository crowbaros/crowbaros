use super::{Assignment, DelegateGroup, IN_OWN_COPY, LIMITED_ACCESS, Store, from_json, limited_to};
use crate::store::{DelegatePlan, PreviousRole, ResolvedRole};
use crowbar_protocol::lever::{MemberTarget, SavedChoice, SavedMember, TaskRole, Teammate};
use rusqlite::{OptionalExtension, params};

#[derive(serde::Serialize)]
struct AssignedRole {
    #[serde(flatten)]
    task: TaskRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    choice: Option<SavedChoice>,
}

pub(super) fn assigned_role(
    request: &DelegateGroup,
    assignment: &Assignment,
    role: &ResolvedRole,
    prior: Option<&TaskRole>,
    chosen: Option<&DelegatePlan>,
) -> Result<String, String> {
    let team = request.team_offer.as_ref();
    let task = TaskRole {
        team: request.team.clone().or_else(|| prior?.team.clone()),
        team_revision: match team {
            Some(team) => team.source.as_ref().and(role.revision.clone()),
            None => prior.and_then(|role| role.team_revision.clone()),
        },
        team_source: match team {
            Some(team) => team.source.clone(),
            None => prior.and_then(|role| role.team_source.clone()),
        },
        role: role.offer.clone(),
        revision: role.offer.source.as_ref().and(role.revision.clone()),
        supplied: None,
    };
    let choice = chosen.map(|plan| SavedChoice {
        team: request.team.clone(),
        team_source: team
            .and_then(|team| team.source.as_ref())
            .map(|source| source.selected.clone()),
        team_blob: team.and_then(|team| team.blob.clone()),
        messages: request.messages,
        members: vec![SavedMember {
            role: role.offer.name.clone(),
            source: role.offer.source.as_ref().map(|source| source.selected.clone()),
            blob: role.offer.blob.clone(),
            target: MemberTarget {
                instance: assignment.instance.clone(),
                model: assignment.model.clone(),
                effort: assignment.effort.clone(),
            },
            access: plan.access(),
            mode: (!plan.access().limited())
                .then(|| plan.mode())
                .filter(|mode| !mode.is_empty()),
            continue_child: assignment.continue_child.clone(),
        }],
    });
    serde_json::to_string(&AssignedRole { task, choice }).map_err(|error| error.to_string())
}

fn failed(error: rusqlite::Error) -> String {
    format!("could not check previous teammates: {error}")
}

impl Store {
    pub(super) fn record_retry(&self, prior: &str, retry: &str) -> Result<(), String> {
        let recorded = self
            .conn
            .execute(
                "UPDATE meta SET value=json_set(value,'$.retried_by',?2)
                 WHERE key='task_role:'||?1 AND value->>'$.retried_by' IS NULL",
                params![prior, retry],
            )
            .map_err(failed)?;
        if recorded != 1 {
            return Err("That assignment already has a retry. Check the teammate again.".into());
        }
        Ok(())
    }

    pub(crate) fn previous_role(&self, request: &DelegateGroup, choice: &Assignment) -> Result<PreviousRole, String> {
        let Some(child) = &choice.continue_child else {
            return Ok(PreviousRole::Ordinary);
        };
        let row = self
            .conn
            .prepare_cached(
                "SELECT m.value AS saved_role,p.value,
                    t.instance=?3 AND t.model=?4 AND t.effort=?5 AS same_target
             FROM tasks t JOIN task_groups g ON g.id=t.group_id
             LEFT JOIN meta m ON m.key='task_role:'||t.id
             LEFT JOIN meta p ON p.key='task_project:'||g.id
             WHERE t.child_thread=?1 AND g.parent_thread=?2 ORDER BY t.child_turn DESC LIMIT 1",
            )
            .and_then(|mut query| {
                query
                    .query_row(
                        params![child, request.thread, choice.instance, choice.model, choice.effort],
                        |row| {
                            let saved: Option<Box<TaskRole>> = row
                                .get::<_, Option<String>>("saved_role")?
                                .map(|data| from_json(row, "saved_role", &data))
                                .transpose()?;
                            Ok((saved, row.get::<_, Option<String>>(1)?, row.get::<_, bool>(2)?))
                        },
                    )
                    .optional()
            })
            .map_err(failed)?;
        match (row, &choice.role) {
            (Some((None, _, _)), None) => Ok(PreviousRole::Ordinary),
            (Some((Some(saved), Some(project), true)), Some(role))
                if role == &saved.role.name
                    && (request.team.is_none() || request.team == saved.team)
                    && self.delegation_project(&request.thread)?.as_ref() == Some(&project) =>
            {
                Ok(PreviousRole::Same(saved))
            }
            _ => Ok(PreviousRole::Different),
        }
    }

    pub(crate) fn teammates(&self, parent: &str, project: &str) -> Result<Vec<Teammate>, String> {
        let mut query = self.conn.prepare_cached(&format!(
            "WITH ranked AS (
                SELECT t.id,
                       m.value->>'$.team' AS team,m.value->>'$.name' AS role,g.seq,
                       row_number() OVER (PARTITION BY m.value->>'$.team',m.value->>'$.name' ORDER BY g.seq DESC,t.position) AS number
                FROM task_groups g JOIN tasks t ON g.id=t.group_id
                JOIN meta m ON m.key='task_role:'||t.id
                JOIN meta p ON p.key='task_project:'||g.id AND p.value=?2
                WHERE g.parent_thread=?1 AND t.state<>'refused'
                  AND NOT EXISTS (SELECT 1 FROM waiting_tasks w WHERE w.task=t.id)
            )
            SELECT r.team,r.role,t.child_thread,t.id,t.limited_to,t.instance,t.model,t.effort,
                   t.limited_to<>'parent' AND EXISTS (SELECT 1 FROM task_discussions d WHERE d.group_id=t.group_id)
            FROM ranked r JOIN tasks t ON t.id=r.id JOIN threads c ON c.id=t.child_thread JOIN threads giver ON giver.id=?1
            WHERE r.number=1 AND t.ended_at IS NOT NULL AND t.cwd=giver.cwd
              AND ((t.limited_to='parent' AND (c.cwd=t.cwd OR {IN_OWN_COPY}))
                OR (t.limited_to<>'parent' AND t.cwd=c.cwd AND c.mode=?3 AND t.access=c.mode AND c.session_continuation_key<>''))
              AND NOT c.archived AND NOT c.waits_stopped AND NOT c.needs_history AND NOT c.needs_handoff
              AND c.harness_instance=t.instance AND c.session_instance=t.instance AND c.harness_session_id<>''
              AND c.model=t.model AND c.effort=t.effort
              AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.id)
              AND NOT EXISTS (SELECT 1 FROM tasks later WHERE later.child_thread=c.id AND later.child_turn>t.child_turn)
            ORDER BY r.seq DESC,r.role LIMIT 24"
        )).map_err(failed)?;
        query
            .query_map(params![parent, project, LIMITED_ACCESS.id()], |row| {
                Ok(Teammate {
                    team: row.get(0)?,
                    role: row.get(1)?,
                    child: row.get(2)?,
                    task: row.get(3)?,
                    messages: row.get(8)?,
                    access: limited_to(row)?,
                    mode: None,
                    target: MemberTarget {
                        instance: row.get(5)?,
                        model: row.get(6)?,
                        effort: row.get(7)?,
                    },
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }
}
