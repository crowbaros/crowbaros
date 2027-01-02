use super::{Assignment, DelegateGroup, IN_OWN_COPY, LIMITED_ACCESS, Store, from_json, limited_to};
use crate::store::{DelegatePlan, DelegateTools, PreviousRole, ReaderRelease, RefusedLimit, ResolvedRole};
use crowbar_protocol::lever::{
    DelegateAccess, MemberTarget, SavedChoice, SavedMember, TaskRole, Teammate, TurnDelegate,
};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};

impl DelegateGroup {
    pub(super) fn matching_sources(&self, plans: &[DelegatePlan], by_person: bool) -> bool {
        let mut named = BTreeSet::new();
        let mut retries = 0;
        let mut replaced = BTreeMap::new();
        for (index, (choice, plan)) in self.assignments.iter().zip(plans).enumerate() {
            let Some(task) = &choice.replaces_task else { continue };
            let Some(facts) = &self.evidence else { return false };
            let chain = facts.retry_chain(task);
            let Some(source) = chain.first() else { return false };
            if by_person || self.fleet.is_some() || !source.available_for(choice) || !named.insert(task) {
                return false;
            }
            let refused = matches!(plan, DelegatePlan::Refused { .. });
            if self.unapproved.contains_key(&index) != refused {
                return false;
            }
            if refused {
                continue;
            }
            let copy = plan.tools() == DelegateTools::SystemCopy;
            let same = source.same_role(choice);
            if let Some(prior) = self.retries.get(&index) {
                if prior != task
                    || !same
                    || source.refused_child.is_some()
                    || source.system_copy != copy
                    || plan.access().exceeds(source.effective(&facts.saved).target.access)
                {
                    return false;
                }
                retries += 1;
            } else {
                if self.reviewed_target != Some(true) {
                    return false;
                }
                let in_place = same && !source.system_copy && !copy;
                for link in chain {
                    replaced.insert(&link.task, (index, in_place));
                }
            }
        }
        if let Some(facts) = &self.evidence {
            for (task, limit) in &facts.limits.ordinary {
                if let Some(source) = limit.replacement_source()
                    && let Some(&(index, true)) = replaced.get(source)
                {
                    if let Some(remaining) = facts.surviving_limit(limit, |id| replaced.get(id).map(|entry| entry.1)) {
                        if !self
                            .reassigned_limits
                            .iter()
                            .any(|(id, transfer)| id == task && *transfer == remaining)
                        {
                            return false;
                        }
                    } else {
                        replaced.insert(task, (index, false));
                    }
                }
            }
        }
        retries == self.retries.len()
            && replaced.len() == self.replaces.len()
            && replaced.len() == self.replacements.len()
            && self.replaces.iter().all(|task| {
                self.replacements
                    .get(task)
                    .is_some_and(|replacement| replaced.remove(task) == Some((replacement.index, replacement.in_place)))
            })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct AssignedRole {
    #[serde(flatten)]
    task: TaskRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    choice: Option<SavedChoice>,
}

pub(super) fn chosen_member(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Box<SavedChoice>>> {
    let Some(data) = row.get::<_, Option<String>>("task_role")? else {
        return row
            .get::<_, Option<String>>("choice")?
            .map(|value| from_json(row, "choice", &value))
            .transpose();
    };
    let AssignedRole { task, choice } = from_json(row, "task_role", &data)?;
    let role = &task.role;
    if let Some(choice) = choice
        && let [member] = choice.members.as_slice()
        && member.role == role.name
        && member.blob == role.blob
        && member.source.as_ref() == role.source.as_ref().map(|source| &source.selected)
        && (choice.team.is_none()
            || choice.team == task.team
                && choice.team_source.as_ref() == task.team_source.as_ref().map(|source| &source.selected))
    {
        return Ok(Some(Box::new(choice)));
    }
    Err(rusqlite::Error::FromSqlConversionFailure(
        row.as_ref().column_index("task_role")?,
        rusqlite::types::Type::Text,
        "The saved member does not match this task’s role.".into(),
    ))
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
            access: if plan.tools() == DelegateTools::SystemCopy {
                DelegateAccess::Parent
            } else {
                plan.access()
            },
            mode: match plan {
                DelegatePlan::Refused { chosen_mode, .. } => chosen_mode.clone(),
                _ => (!plan.access().limited()).then(|| plan.mode()),
            },
            continue_child: assignment.continue_child.clone(),
        }],
    });
    serde_json::to_string(&AssignedRole { task, choice }).map_err(|error| error.to_string())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "kebab-case")]
enum MemberUse {
    Chosen,
    Alternate,
    Limit,
}

#[derive(serde::Serialize)]
struct MemberIndex {
    turn: u64,
    member: usize,
}

#[derive(serde::Serialize)]
pub(super) struct MessageMember {
    claim: MemberUse,
    #[serde(skip_serializing_if = "Option::is_none")]
    kept: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    ends_with_requested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    prior: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    released: BTreeMap<String, ReaderRelease>,
    #[serde(flatten)]
    index: Option<MemberIndex>,
    refused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved: Option<Box<SavedChoice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    access: Option<DelegateAccess>,
}

impl MessageMember {
    fn limit(limit: &RefusedLimit) -> Self {
        Self {
            claim: MemberUse::Limit,
            kept: limit.kept.clone(),
            ends_with_requested: limit.ends_with_requested,
            prior: limit.prior.clone(),
            released: limit.released.clone(),
            index: None,
            refused: true,
            saved: limit.target.saved.clone(),
            access: Some(limit.target.access),
        }
    }

    fn new(turn: u64, target: &TurnDelegate, member: usize, refused: bool, claim: MemberUse) -> Self {
        let saved = target.saved.as_ref().filter(|_| refused).map(|choice| {
            let mut selected = choice.clone();
            selected.members = vec![choice.members[member].clone()];
            selected
        });
        let access = refused.then(|| saved.as_ref().map_or(target.access, |choice| choice.members[0].access));
        Self {
            claim,
            kept: None,
            ends_with_requested: false,
            prior: None,
            released: BTreeMap::new(),
            index: Some(MemberIndex { turn, member }),
            refused,
            saved,
            access,
        }
    }
}

struct EarlierMember {
    task: String,
    refused: bool,
    alternate: bool,
}

fn named_member(target: &TurnDelegate, choice: &Assignment) -> Option<usize> {
    let Some(saved) = &target.saved else {
        return target
            .matches_assignment(&choice.instance, &choice.model, &choice.effort)
            .then_some(0);
    };
    saved.members.iter().position(|member| {
        choice.role.as_ref() == Some(&member.role)
            && member.target.matches(&choice.instance, &choice.model, &choice.effort)
    })
}

impl Store {
    fn earlier_members(&self, request: &DelegateGroup, turn: u64) -> Result<BTreeMap<usize, EarlierMember>, String> {
        let failed = |e| format!("could not check the chosen members: {e}");
        self.conn
            .prepare_cached(
                "SELECT m.value->>'$.member', t.id, m.value->>'$.refused',
                coalesce(m.value->>'$.claim'='alternate', NOT EXISTS (SELECT 1 FROM meta WHERE key='task_role:'||t.id))
                  AND NOT EXISTS (SELECT 1 FROM meta WHERE key='task_retry:'||t.id)
             FROM task_groups g JOIN tasks t ON t.group_id=g.id JOIN meta m ON m.key='message_member:'||t.id
             WHERE g.parent_thread=?1 AND g.parent_turn BETWEEN ?2 AND ?3 AND t.replaced_turn IS NULL
               AND m.value->>'$.turn'=?2 AND m.value->>'$.retry' IS NULL AND m.value->>'$.claim' IS NOT 'limit'",
            )
            .map_err(failed)?
            .query_map(params![request.thread, turn as i64, request.turn as i64], |row| {
                Ok((
                    usize::from(row.get::<_, u16>(0)?),
                    EarlierMember {
                        task: row.get(1)?,
                        refused: row.get(2)?,
                        alternate: row.get(3)?,
                    },
                ))
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    fn reserve_named_members(
        &self,
        turn: u64,
        target: &TurnDelegate,
        reserved: &BTreeSet<usize>,
        starts: &BTreeSet<usize>,
        prior: &mut BTreeMap<usize, EarlierMember>,
    ) -> Result<(), String> {
        let Some(saved) = &target.saved else {
            return Ok(());
        };
        for &named in starts.iter().chain(reserved.difference(starts)) {
            let Some(previous) = prior.get(&named).filter(|member| member.alternate) else {
                continue;
            };
            let original = &saved.members[named];
            let free = saved
                .members
                .iter()
                .enumerate()
                .filter(|(index, other)| {
                    !starts.contains(index)
                        && (!reserved.contains(index) || starts.contains(&named) && !previous.refused)
                        && !prior.contains_key(index)
                        && original.target == other.target
                        && original.continue_child == other.continue_child
                })
                .min_by_key(|(index, other)| {
                    (
                        reserved.contains(index),
                        original.access != other.access,
                        original.mode != other.mode,
                    )
                });
            if let Some((next, _)) = free {
                let pick = MessageMember::new(turn, target, next, previous.refused, MemberUse::Alternate);
                self.save_message_member(&previous.task, &pick)?;
                if let Some(previous) = prior.remove(&named) {
                    prior.insert(next, previous);
                }
            }
        }
        Ok(())
    }

    pub(super) fn message_members(&self, request: &DelegateGroup) -> Result<BTreeMap<usize, MessageMember>, String> {
        let Some((turn, target)) = &request.message_choice else {
            for (task, limit) in &request.reassigned_limits {
                self.save_message_member(task, &MessageMember::limit(limit))?;
            }
            return Ok(request
                .unapproved
                .iter()
                .filter_map(|(&index, held)| Some((index, MessageMember::limit(held.as_ref()?))))
                .collect());
        };
        let mut result = BTreeMap::new();
        let mut order = request
            .assignments
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                (
                    index,
                    request.unapproved.contains_key(&index),
                    named_member(target, choice),
                )
            })
            .collect::<Vec<_>>();
        let reserved = order
            .iter()
            .filter_map(|&(_, _, member)| member)
            .collect::<BTreeSet<_>>();
        let mut prior = self.earlier_members(request, *turn)?;
        let starts = order
            .iter()
            .filter(|(_, refused, _)| !refused)
            .filter_map(|&(_, _, member)| member)
            .collect();
        self.reserve_named_members(*turn, target, &reserved, &starts, &mut prior)?;
        let mut assigned = BTreeSet::new();
        for (_, refused, named) in &mut order {
            if !*refused
                && named.is_some_and(|at| prior.get(&at).is_some_and(|old| !old.refused) || !assigned.insert(at))
            {
                *named = None;
            }
        }
        order.sort_by_key(|&(_, refused, named)| (refused, named.is_none()));
        let mut used = BTreeSet::new();
        let mut alternates = BTreeSet::new();
        let limited = |at: usize| {
            target
                .saved
                .as_ref()
                .is_some_and(|saved| saved.members[at].access.limited())
        };
        for (index, refused, named) in order {
            let choice = &request.assignments[index];
            if let Some(at) = named
                && refused
                && limited(at)
                && (alternates.contains(&at) || prior.get(&at).is_some_and(|old| old.alternate && !old.refused))
            {
                result.insert(index, MessageMember::new(*turn, target, at, true, MemberUse::Limit));
                continue;
            }
            let member = named.or_else(|| {
                let limit = target.chosen_access(choice)?;
                target
                    .saved
                    .as_ref()?
                    .members
                    .iter()
                    .enumerate()
                    .filter(|(at, member)| {
                        member.target.matches(&choice.instance, &choice.model, &choice.effort)
                            && !used.contains(at)
                            && prior.get(at).is_none_or(|old| !refused && old.refused)
                    })
                    .min_by_key(|(at, member)| {
                        (
                            reserved.contains(at),
                            prior.contains_key(at),
                            member.access != limit,
                            choice.continue_child != member.continue_child,
                        )
                    })
                    .map(|(at, _)| at)
            });
            let Some(member) = member.filter(|m| used.insert(*m)) else {
                continue;
            };
            if let Some(old) = prior.get(&member) {
                if !old.refused || refused {
                    continue;
                }
                if named.is_none() && !old.alternate && limited(member) {
                    let limit = MessageMember::new(*turn, target, member, true, MemberUse::Limit);
                    self.save_message_member(&old.task, &limit)?;
                } else {
                    self.conn
                        .query_row(
                            "UPDATE tasks SET replaced_turn=?2 WHERE id=?1 AND replaced_turn IS NULL RETURNING id",
                            params![old.task, request.turn as i64],
                            |_| Ok(()),
                        )
                        .map_err(|e| format!("could not replace the chosen member: {e}"))?;
                }
            }
            let claim = if named.is_some() {
                MemberUse::Chosen
            } else {
                if !refused {
                    alternates.insert(member);
                }
                MemberUse::Alternate
            };
            result.insert(index, MessageMember::new(*turn, target, member, refused, claim));
        }
        Ok(result)
    }

    pub(super) fn save_message_member(&self, id: &str, member: &MessageMember) -> Result<(), String> {
        let data = serde_json::to_string(member).map_err(|e| e.to_string())?;
        self.conn
            .query_row(
                "INSERT INTO meta (key,value) VALUES ('message_member:'||?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value RETURNING key",
                params![id, data],
                |_| Ok(()),
            )
            .map_err(|e| format!("could not save the chosen member: {e}"))?;
        Ok(())
    }
}

fn failed(error: rusqlite::Error) -> String {
    format!("could not check previous teammates: {error}")
}

impl Store {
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
                WHERE g.parent_thread=?1 AND t.state<>'refused' AND t.system_copy IS NULL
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
