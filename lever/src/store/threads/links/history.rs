use super::{Store, VISIBLE};
use crowbar_protocol::lever::{LinkedTurn, OwnedThread, ProjectPlace, TurnState};
use rusqlite::{Connection, OpenFlags, params};
use std::path::Path;
use unicase::UniCase;

const PUBLIC_TURNS: &str = "r.from_person AND r.origin IS NULL AND NOT r.import_pending
    AND r.images IS NULL AND r.documents IS NULL AND r.shares IS NULL AND r.sent_by IS NULL";

impl Store {
    pub(crate) fn search_linked_project(
        path: &Path,
        place: &ProjectPlace,
        query: &str,
        offset: u32,
    ) -> rusqlite::Result<(Vec<String>, Option<u32>)> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let needle = UniCase::new(query.trim()).to_folded_case();
        let matches = |text: &str| UniCase::new(text).to_folded_case().contains(&needle);
        let sql = format!("SELECT t.id,t.title FROM threads t WHERE {VISIBLE} ORDER BY t.updated_at DESC,t.id");
        let mut statement = conn.prepare(&sql)?;
        let mut rows = statement.query(params![place.project, place.folder])?;
        let mut turns = conn.prepare(&format!(
            "SELECT r.message,r.answer FROM turns r WHERE r.thread_id=?1 AND {PUBLIC_TURNS} ORDER BY r.turn_number DESC"
        ))?;
        let mut skipped = 0;
        let mut threads = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get_ref(0)?.as_str()?;
            let mut found = needle.is_empty() || matches(row.get_ref(1)?.as_str()?);
            if !found {
                let mut messages = turns.query([id])?;
                while let Some(turn) = messages.next()? {
                    if matches(turn.get_ref(0)?.as_str()?) || matches(turn.get_ref(1)?.as_str()?) {
                        found = true;
                        break;
                    }
                }
            }
            if found {
                if skipped < offset {
                    skipped += 1;
                } else if threads.len() == 12 {
                    return Ok((threads, Some(offset + 12)));
                } else {
                    threads.push(id.to_owned());
                }
            }
        }
        Ok((threads, None))
    }

    pub(crate) fn linked_turns(
        &self,
        target: &OwnedThread,
        before: Option<u64>,
    ) -> rusqlite::Result<(Vec<LinkedTurn>, Option<u64>)> {
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT r.turn_number, substr(r.message,1,8193), substr(r.answer,1,8193), r.state
             FROM turns r JOIN threads t ON t.id=r.thread_id
             WHERE {VISIBLE} AND t.id=?3 AND r.turn_number<?4 AND {PUBLIC_TURNS}
             ORDER BY r.turn_number DESC LIMIT 9"
        ))?;
        let mut rows = statement.query(params![
            target.place.project,
            target.place.folder,
            target.thread,
            before.map_or(i64::MAX, |n| n as i64)
        ])?;
        let mut turns = Vec::new();
        let mut bytes = 0;
        let mut next = None;
        while let Some(row) = rows.next()? {
            let mut message: String = row.get(1)?;
            let mut answer: String = row.get(2)?;
            let partial = message.len() > 8192 || answer.len() > 8192;
            message.truncate(message.floor_char_boundary(8192));
            answer.truncate(answer.floor_char_boundary(8192));
            let turn = LinkedTurn {
                turn: row.get::<_, i64>(0)? as u64,
                message,
                answer,
                state: TurnState::from(row.get::<_, String>(3)?),
                partial,
            };
            bytes += serde_json::to_vec(&turn).map_or(32768, |v| v.len());
            if !turns.is_empty() && (bytes > 32 * 1024 || turns.len() == 8) {
                next = turns.last().map(|turn: &LinkedTurn| turn.turn);
                break;
            }
            turns.push(turn);
        }
        turns.reverse();
        Ok((turns, next))
    }
}
