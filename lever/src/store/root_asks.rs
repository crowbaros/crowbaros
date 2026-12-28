//! A thread's acts as root that wait on the person's answer to an ask. Lever keeps each until it is
//! answered, stopped, or its thread
//! goes, so an ask waits through Lever's restart: Lever sends it again then.

use super::Store;
use rusqlite::params;

/// One act as root a thread asked for, as Lever keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootAskRecord {
    pub id: String,
    pub thread_id: String,
    /// The turn that asked.
    pub turn: u64,
    /// The root helper request, as JSON.
    pub request: String,
    /// What the act is, in a few words, for the thread's next turn.
    pub title: String,
}

impl Store {
    /// Keeps an act as root that waits on an ask.
    pub fn insert_root_ask(&self, record: &RootAskRecord, now: i64) -> Result<(), String> {
        self.check_goal_turn(&record.thread_id, record.turn)?;
        self.conn
            .execute(
                "INSERT INTO root_asks (id, thread_id, turn_number, request, title, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    record.id,
                    record.thread_id,
                    record.turn as i64,
                    record.request,
                    record.title,
                    now
                ],
            )
            .map_err(|e| format!("could not keep the act as root: {e}"))?;
        Ok(())
    }

    /// Every act as root that waits, oldest first.
    pub fn root_asks(&self) -> Result<Vec<RootAskRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, thread_id, turn_number, request, title FROM pending_root_asks ORDER BY created_at ASC, position ASC",
            )
            .map_err(|e| format!("could not prepare the acts as root query: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(RootAskRecord {
                    id: r.get(0)?,
                    thread_id: r.get(1)?,
                    turn: r.get::<_, i64>(2)? as u64,
                    request: r.get(3)?,
                    title: r.get(4)?,
                })
            })
            .map_err(|e| format!("could not read the acts as root: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("could not read an act as root: {e}"))
    }

    pub(crate) fn root_asks_to_stop(&self, thread: &str) -> rusqlite::Result<Vec<(String, Option<u64>)>> {
        self.conn
            .prepare_cached(
                "SELECT id,CASE WHEN NOT desktop_ask_ended(id) THEN turn_number END
                 FROM root_asks WHERE thread_id=?1 ORDER BY id",
            )?
            .query_map([thread], |row| {
                Ok((row.get(0)?, row.get::<_, Option<i64>>(1)?.map(|turn| turn as u64)))
            })?
            .collect()
    }

    pub(crate) fn stored_root_ask_threads(&self) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare_cached("SELECT DISTINCT thread_id FROM root_asks")?
            .query_map([], |row| row.get(0))?
            .collect()
    }

    /// Withdraws a stopped thread's acts as root even if the record cannot be updated.
    pub fn forget_root_asks_of(&self, thread_id: &str) -> Result<(), String> {
        let ids: Vec<_> = self
            .root_asks_to_stop(thread_id)
            .map_err(|e| format!("could not find the thread's acts as root: {e}"))?
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        self.retire_root_asks(thread_id, &ids)
    }

    /// Forgets an act as root: it was answered, stopped, or its thread went.
    /// Returns whether this call deleted the persisted ask.
    pub fn forget_root_ask(&self, id: &str) -> Result<bool, String> {
        let result = self.delete_root_asks("id=?1", [id]);
        self.desktop_ends.set(id, result.is_err());
        result
            .map(|removed| removed != 0)
            .map_err(|error| format!("could not forget the act as root: {error}"))
    }

    pub(crate) fn retire_root_asks(&self, thread: &str, ids: &[String]) -> Result<(), String> {
        let retired;
        let targets = if ids.is_empty() {
            retired = self
                .root_asks_to_stop(thread)
                .map_err(|err| err.to_string())?
                .into_iter()
                .filter_map(|(id, turn)| turn.is_none().then_some(id))
                .collect::<Vec<_>>();
            &retired[..]
        } else {
            ids
        };
        if targets.is_empty() {
            return Ok(());
        }
        let encoded = serde_json::to_string(targets).map_err(|err| err.to_string())?;
        let result = self.delete_root_asks(
            "thread_id=?1 AND id IN (SELECT value FROM json_each(?2))",
            [thread, encoded.as_str()],
        );
        for id in targets {
            self.desktop_ends.set(id, result.is_err());
        }
        result
            .map(drop)
            .map_err(|error| format!("could not forget the thread's acts as root: {error}"))
    }

    pub(in crate::store) fn delete_root_asks(
        &self,
        predicate: &str,
        values: impl rusqlite::Params + Copy,
    ) -> Result<usize, String> {
        let removed = self
            .conn
            .execute(&format!("DELETE FROM root_asks WHERE {predicate}"), values)
            .map_err(|err| err.to_string())?;
        if self
            .conn
            .prepare_cached(&format!("SELECT 1 FROM root_asks WHERE {predicate}"))
            .and_then(|mut stmt| stmt.exists(values))
            .map_err(|err| err.to_string())?
        {
            return Err("Some desktop questions were not removed.".into());
        }
        Ok(removed)
    }
}
