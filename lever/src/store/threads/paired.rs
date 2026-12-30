mod moves;

use super::{Store, from_json, links::history};
use crate::project::ProjectError;
use crowbar_protocol::lever::{
    FLEET_THREAD_PAGE, FleetDestination, FleetMachine, FleetPair, PairedOwner, PairedThread, PairedThreadPage,
    PairedThreadRead, ThreadState,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

const PRIVATE: &str = "t.needs_history OR EXISTS(SELECT 1 FROM thread_sides WHERE child=t.id)
    OR EXISTS(SELECT 1 FROM tasks WHERE child_thread=t.id)
    OR EXISTS(SELECT 1 FROM promotions WHERE child_thread=t.id)
    OR EXISTS(SELECT 1 FROM thread_forks WHERE thread_id=t.id)";

fn public_turn() -> String {
    format!(
        "{} AND r.sent_input IS NULL
        AND NOT EXISTS(SELECT 1 FROM goal_note_inputs WHERE turn_id=r.id)
        AND NOT EXISTS(SELECT 1 FROM goal_note_sources WHERE turn_id=r.id)",
        history::PUBLIC_TURNS
    )
}

fn rows(remote: bool) -> String {
    let title = if remote {
        format!(
            "CASE WHEN ({PRIVATE}) OR EXISTS(SELECT 1 FROM turns r WHERE r.thread_id=t.id AND r.turn_number=1
                AND NOT ({})) THEN '' ELSE t.title END",
            public_turn()
        )
    } else {
        "t.title".to_owned()
    };
    format!(
        "SELECT t.id, {title}, p.name, t.updated_at, t.archived,
            CASE WHEN EXISTS(SELECT 1 FROM subagents WHERE thread_id=t.id AND state='working')
              THEN 'working' ELSE coalesce(r.state,'idle') END,
            EXISTS(SELECT 1 FROM pending_requests WHERE thread_id=t.id)
              OR EXISTS(SELECT 1 FROM pending_root_asks WHERE thread_id=t.id)
              OR EXISTS(SELECT 1 FROM waiting_shares WHERE thread_id=t.id)
         FROM threads t JOIN thread_activity a ON t.id=a.thread_id
         LEFT JOIN turns r ON r.thread_id=t.id AND r.turn_number=a.turn_number
         LEFT JOIN projects p ON p.id=t.project_id"
    )
}

fn label(mut text: String) -> String {
    text.retain(crowbar_protocol::lever::thread_label_char);
    if text.len() > 256 {
        text.truncate(text.floor_char_boundary(253));
        text.push('…');
    }
    text
}

fn summary(r: &Row<'_>) -> rusqlite::Result<PairedThread> {
    Ok(PairedThread {
        thread: r.get(0)?,
        title: label(r.get(1)?),
        project: r.get::<_, Option<String>>(2)?.map(label),
        updated: r.get(3)?,
        archived: r.get(4)?,
        state: ThreadState::from(r.get::<_, String>(5)?),
        waiting: r.get(6)?,
    })
}

fn page(mut threads: Vec<PairedThread>) -> PairedThreadPage {
    let more = threads.len() > FLEET_THREAD_PAGE;
    threads.truncate(FLEET_THREAD_PAGE);
    let next = threads.last().filter(|_| more).map(|t| t.thread.clone());
    PairedThreadPage { threads, next }
}

fn value<T: serde::de::DeserializeOwned>(db: &Connection, key: &str) -> rusqlite::Result<Option<T>> {
    db.query_row("SELECT value FROM meta WHERE key=?1", [key], |row| {
        from_json(row, "value", &row.get::<_, String>(0)?)
    })
    .optional()
}

fn encoded(item: &impl serde::Serialize) -> Result<String, ProjectError> {
    serde_json::to_string(item).map_err(|_| ProjectError::Storage("Could not save the paired thread record.".into()))
}

impl Store {
    pub(crate) fn paired_owners(&self, pairs: Vec<FleetPair>) -> Result<Vec<PairedOwner>, ProjectError> {
        pairs
            .into_iter()
            .map(|pair| {
                let address = value(&self.conn, &format!("thread_route:{}", pair.pairing))?;
                Ok(PairedOwner { pair, address })
            })
            .collect()
    }

    pub(crate) fn paired_threads(&self, after: Option<&str>, remote: bool) -> Result<PairedThreadPage, ProjectError> {
        let sql = format!(
            "{} WHERE t.id>?1 AND (NOT ?2 OR NOT EXISTS(
          SELECT 1 FROM meta WHERE key='thread_departure:'||t.id)) ORDER BY t.id LIMIT ?3",
            rows(remote)
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let threads = statement
            .query_map(
                params![after.unwrap_or(""), remote, FLEET_THREAD_PAGE as i64 + 1],
                summary,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(page(threads))
    }

    pub(crate) fn saved_threads(
        &self,
        pair: &FleetPair,
        after: Option<&str>,
    ) -> Result<PairedThreadPage, ProjectError> {
        let prefix = format!("thread_rows:{}:", pair.pairing);
        let mut statement = self
            .conn
            .prepare_cached("SELECT value FROM meta WHERE key>?1 AND key<?2 ORDER BY key LIMIT ?3")?;
        let threads = statement
            .query_map(
                params![
                    format!("{prefix}{}", after.unwrap_or("")),
                    format!("{prefix}~"),
                    FLEET_THREAD_PAGE as i64 + 1
                ],
                |row| from_json(row, "value", &row.get::<_, String>(0)?),
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(page(threads))
    }

    pub(crate) fn save_threads(
        &self,
        destination: &FleetDestination,
        after: Option<&str>,
        page: &PairedThreadPage,
    ) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let pairing = &destination.pair.pairing;
        let prefix = format!("thread_rows:{pairing}:");
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES (?1,?2)",
            params![format!("thread_route:{pairing}"), encoded(&destination.address)?],
        )?;
        tx.execute(
            "DELETE FROM meta WHERE key>?1 AND key<=?2",
            params![
                format!("{prefix}{}", after.unwrap_or("")),
                format!("{prefix}{}", page.next.as_deref().unwrap_or("~"))
            ],
        )?;
        {
            let mut save = tx.prepare("INSERT INTO meta(key,value) VALUES (?1,?2)")?;
            for row in &page.threads {
                save.execute(params![format!("{prefix}{}", row.thread), encoded(row)?])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn reconcile_thread_pairings(
        &self,
        saved: impl FnOnce() -> Option<(FleetMachine, Vec<FleetPair>)>,
    ) -> Result<(), String> {
        let pending = self.pending_thread_moves().map_err(|e| e.to_string())?;
        let cached: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM meta WHERE key GLOB 'thread_route:*' OR key GLOB 'thread_rows:*')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !cached && pending.is_empty() {
            return Ok(());
        }
        let Some((local, pairs)) = saved() else {
            return Ok(());
        };
        if cached {
            let bindings: Vec<_> = pairs.iter().map(|pair| &pair.pairing).collect();
            self.conn.execute(
                "DELETE FROM meta WHERE (key GLOB 'thread_route:*' OR key GLOB 'thread_rows:*')
                 AND NOT EXISTS(SELECT 1 FROM json_each(?1) binding
                    WHERE meta.key='thread_route:'||binding.value OR instr(meta.key,'thread_rows:'||binding.value||':')=1)",
                [serde_json::to_string(&bindings).map_err(|e| e.to_string())?],
            ).map_err(|e| e.to_string())?;
        }
        let mut lost = std::collections::HashSet::new();
        for entry in pending {
            let pair = entry.review.destination.pair;
            if pair.local == local && !pairs.contains(&pair) && lost.insert(pair.pairing.clone()) {
                self.fleet_revoked(&pair)?;
            }
        }
        Ok(())
    }

    pub(super) fn forget_thread_route(&self, pair: &FleetPair) -> rusqlite::Result<()> {
        for entry in self.pending_thread_moves()? {
            if entry.review.destination.pair == *pair {
                let id = &entry.review.transfer.thread;
                self.conn.execute(
                    "UPDATE meta SET value=json_set(value,'$.abandoned',json('true'))
                    WHERE key='thread_departure:'||?1",
                    [id],
                )?;
                self.conn
                    .execute("DELETE FROM meta WHERE key='thread_delivery:'||?1", [id])?;
            }
        }
        let prefix = format!("thread_rows:{}:", pair.pairing);
        self.conn.execute(
            "DELETE FROM meta WHERE key=?1 OR (key>?2 AND key<?3)",
            params![format!("thread_route:{}", pair.pairing), prefix, format!("{prefix}~")],
        )?;
        Ok(())
    }

    pub(crate) fn open_paired_thread(&self, id: &str, before: Option<u64>) -> Result<PairedThreadRead, ProjectError> {
        let sql = format!(
            "{} WHERE t.id=?1 AND NOT ({PRIVATE}) AND NOT EXISTS(
            SELECT 1 FROM meta WHERE key='thread_departure:'||t.id)",
            rows(true)
        );
        let row = self
            .conn
            .prepare_cached(&sql)?
            .query_row([id], summary)
            .optional()?
            .ok_or(ProjectError::Refused(
                "Open this thread on its own machine. It is private or no longer available.",
            ))?;
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT r.turn_number,substr(r.message,1,8193),substr(r.reply,1,8193),r.state,{}
             FROM live_turns r WHERE r.thread_id=?1 AND r.turn_number<?2 ORDER BY r.turn_number DESC LIMIT 9",
            public_turn()
        ))?;
        let mut cursor = statement.query(params![id, before.map_or(i64::MAX, |n| n as i64)])?;
        let mut read = PairedThreadRead {
            row,
            turns: Vec::new(),
            before: None,
            withheld: false,
        };
        let mut bytes = 0;
        let mut previous = None;
        for slot in 0..=8 {
            let Some(turn) = cursor.next()? else { break };
            if slot == 8 {
                read.before = previous;
                break;
            }
            let number = turn.get::<_, i64>(0)? as u64;
            if turn.get::<_, bool>(4)? {
                let projected = history::projected(turn)?;
                let size = encoded(&projected)?.len();
                if bytes + size > 32 * 1024 && previous.is_some() {
                    read.before = previous;
                    break;
                }
                if size > 32 * 1024 {
                    read.withheld = true;
                } else {
                    bytes += size;
                    read.turns.push(projected);
                }
            } else {
                read.withheld = true;
            }
            previous = Some(number);
        }
        read.turns.reverse();
        Ok(read)
    }
}
