use super::Store;
use super::returns::{HELD_RESULTS, OWNER_ENDED};
use crowbar_protocol::lever::{DecisionLink, DecisionTarget, StartNeed};
use rusqlite::params;

fn failed(error: rusqlite::Error) -> String {
    format!("Could not check outstanding decisions. {error}")
}

impl Store {
    pub(crate) fn desktop_decisions(&self) -> Result<Vec<DecisionLink>, String> {
        self.conn
            .prepare_cached("SELECT thread_id,turn_number,id FROM pending_root_asks ORDER BY created_at,position")
            .and_then(|mut q| {
                q.query_map([], |row| {
                    Ok(DecisionLink {
                        thread: row.get(0)?,
                        turn: row.get::<_, i64>(1)? as u64,
                        target: DecisionTarget::DesktopAsk { id: row.get(2)? },
                    })
                })?
                .collect()
            })
            .map_err(failed)
    }

    pub(crate) fn task_decision_links(&self, thread: &str) -> Result<Vec<DecisionLink>, String> {
        let mut links = self
            .conn
            .prepare_cached(&format!(
                "SELECT DISTINCT h.parent_turn,h.id,h.recovery_version,
                    EXISTS (SELECT 1 FROM tasks x WHERE x.group_id=h.id AND x.state IN ('interrupted','starting'))
                 FROM threads t CROSS JOIN {HELD_RESULTS}
                   AND t.id=?1 AND NOT t.archived AND h.id NOT IN (SELECT id FROM paused_groups) AND ({OWNER_ENDED}
                       OR EXISTS (SELECT 1 FROM tasks_waiting_for_delegates w WHERE w.task=h.within_task))
                 ORDER BY h.seq"
            ))
            .and_then(|mut q| {
                q.query_map([thread], |row| {
                    let group = row.get(1)?;
                    let revision = row.get::<_, i64>(2)? as u64;
                    Ok(DecisionLink {
                        thread: thread.to_owned(),
                        turn: row.get::<_, i64>(0)? as u64,
                        target: if row.get(3)? {
                            DecisionTarget::Recovery { group, revision }
                        } else {
                            DecisionTarget::Review { group, revision }
                        },
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)?;
        let mut starts = self
            .conn
            .prepare_cached(
                "SELECT g.parent_turn,g.id,t.id,n.need FROM task_groups g
             JOIN tasks t ON t.group_id=g.id JOIN start_needs n ON n.task=t.id
             JOIN threads h ON h.id=g.parent_thread
             WHERE g.parent_thread=?1 AND NOT h.archived AND NOT g.stopped AND t.state='starting' AND g.id NOT IN (SELECT id FROM paused_groups)
             ORDER BY g.seq,t.position",
            )
            .map_err(failed)?;
        for start in starts
            .query_map(params![thread], |row| {
                Ok(DecisionLink {
                    thread: thread.to_owned(),
                    turn: row.get::<_, i64>(0)? as u64,
                    target: DecisionTarget::Start {
                        group: row.get(1)?,
                        task: row.get(2)?,
                        need: StartNeed::from(row.get::<_, String>(3)?),
                    },
                })
            })
            .map_err(failed)?
        {
            let start = start.map_err(failed)?;
            if !matches!(
                start.target,
                DecisionTarget::Start {
                    need: StartNeed::Decision,
                    ..
                }
            ) || !links
                .iter()
                .any(|link| link.target.held() && link.target.group() == start.target.group())
            {
                links.push(start);
            }
        }
        Ok(links)
    }
}
