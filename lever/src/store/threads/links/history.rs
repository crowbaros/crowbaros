use super::{Store, VISIBLE};
use crate::store::LinkedSearch;
use crate::store::connection::StoreConnection;
use crowbar_protocol::lever::{LinkedTurn, OwnedThread, ProjectPlace, TurnState};
use rusqlite::{Row, params};
use std::path::Path;
use unicase::UniCase;

pub(in crate::store::threads) const THREAD_STATE: &str =
    "CASE WHEN EXISTS(SELECT 1 FROM subagents WHERE thread_id=t.id AND state='working')
       THEN 'working' ELSE coalesce(r.state,'idle') END";

pub(in crate::store::threads) const PUBLIC_TURNS: &str = "r.from_person AND r.origin IS NULL AND NOT r.import_pending
    AND r.state IN ('done','failed','interrupted','stopped') AND NOT r.private_activity
    AND NOT EXISTS (SELECT 1 FROM subagents sub WHERE sub.thread_id=r.thread_id
        AND sub.turn_number=r.turn_number AND sub.state='working')
    AND r.images IS NULL AND r.documents IS NULL AND r.shares IS NULL
    AND r.sent_by IS NULL AND r.sender IS NULL AND r.delegate IS NULL
    AND NOT EXISTS (SELECT 1 FROM requests q WHERE q.thread_id=r.thread_id AND q.turn_number=r.turn_number)
    AND NOT EXISTS (SELECT 1 FROM steers s WHERE s.thread_id=r.thread_id AND s.turn_number=r.turn_number)";

const FIELDS: &str = "r.turn_number, substr(r.message,1,8193), substr(r.reply,1,8193), r.state";

pub(in crate::store::threads) fn private_title(public: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM turns r WHERE r.thread_id=t.id AND r.turn_number<=t.title_through_turn
            AND NOT ({public}))"
    )
}

pub(super) fn shared_title() -> String {
    format!("CASE WHEN {} THEN '' ELSE t.title END", private_title(PUBLIC_TURNS))
}

pub(in crate::store::threads) fn projected(row: &Row<'_>) -> rusqlite::Result<LinkedTurn> {
    let mut message: String = row.get(1)?;
    let mut answer: String = row.get(2)?;
    let partial = message.len() > 8192 || answer.len() > 8192;
    message.truncate(message.floor_char_boundary(8192));
    answer.truncate(answer.floor_char_boundary(8192));
    Ok(LinkedTurn {
        turn: row.get::<_, i64>(0)? as u64,
        message,
        answer,
        state: TurnState::from(row.get::<_, String>(3)?),
        partial,
    })
}

impl Store {
    pub(crate) fn search_linked_project(
        path: &Path,
        place: &ProjectPlace,
        query: &str,
        offset: u32,
    ) -> rusqlite::Result<LinkedSearch> {
        let conn = StoreConnection::reader(path)?;
        let needle = UniCase::new(query.trim()).to_folded_case();
        let matches = |text: &str| UniCase::new(text).to_folded_case().contains(&needle);
        let sql = format!(
            "SELECT t.id,{title} FROM threads t WHERE {VISIBLE} ORDER BY t.updated_at DESC,t.id",
            title = shared_title()
        );
        let mut statement = conn.prepare(&sql)?;
        let mut rows = statement.query(params![place.project, place.folder])?;
        let mut turns = conn.prepare(&format!(
            "SELECT {FIELDS} FROM live_turns r WHERE r.thread_id=?1 AND {PUBLIC_TURNS} ORDER BY r.turn_number DESC"
        ))?;
        let mut skipped = 0;
        let mut hits = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get_ref(0)?.as_str()?;
            let mut matched = None;
            if !needle.is_empty() && !matches(row.get_ref(1)?.as_str()?) {
                let mut messages = turns.query([id])?;
                while let Some(row) = messages.next()? {
                    let turn = projected(row)?;
                    if (matches(&turn.message) || matches(&turn.answer))
                        && [&turn.message, &turn.answer].into_iter().all(|text| {
                            !crate::store::contains_base64_png_payload(text)
                                && crate::fulcrum::strip_share_fences(text) == *text
                        })
                    {
                        matched = Some(turn);
                        break;
                    }
                }
                if matched.is_none() {
                    continue;
                }
            }
            if skipped < offset {
                skipped += 1;
            } else if hits.len() == 12 {
                return Ok(LinkedSearch {
                    hits,
                    next: Some(offset + 12),
                });
            } else {
                hits.push((id.to_owned(), matched));
            }
        }
        Ok(LinkedSearch { hits, next: None })
    }

    pub(crate) fn linked_turns(
        &self,
        target: &OwnedThread,
        before: Option<u64>,
    ) -> rusqlite::Result<(Vec<LinkedTurn>, Option<u64>)> {
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT {FIELDS} FROM live_turns r JOIN threads t ON t.id=r.thread_id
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
            let turn = projected(row)?;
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
