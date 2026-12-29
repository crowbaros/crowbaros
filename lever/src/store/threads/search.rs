use super::Store;
use crate::store::NoteReplay;
use crate::store::connection::StoreConnection;
use crowbar_protocol::lever::{
    ForkMessage, ForkPoint, HistoryCursor, HistoryLink, HistoryMatch, HistoryPage, HistoryPassage, HistoryPosition,
    HistoryQuery,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use unicase::UniCase;

const PAGE_SIZE: usize = 32;

fn match_bytes(text: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    let index = UniCase::new(text).to_folded_case().find(needle)?;
    let end = index + needle.len();
    if text.is_ascii() {
        return Some(index..end);
    }
    let mut folded = 0;
    let mut start = 0;
    for (at, ch) in text.char_indices() {
        if folded <= index {
            start = at;
        }
        folded += if ch.is_ascii() {
            1
        } else {
            UniCase::unicode(ch.encode_utf8(&mut [0; 4])).to_folded_case().len()
        };
        if folded >= end {
            return Some(start..at + ch.len_utf8());
        }
    }
    None
}

fn excerpt(text: &str, needle: &str, keep_context: bool) -> Option<(String, HistoryPosition)> {
    const BEFORE: usize = 12;
    const AFTER: usize = 52;
    let matched = match_bytes(text, needle)?;
    let (left, right) = if text
        .chars()
        .nth(BEFORE + text[matched.clone()].chars().count() + AFTER)
        .is_none()
    {
        (0, text.len())
    } else {
        let left = text[..matched.start]
            .char_indices()
            .rev()
            .nth(BEFORE - 1)
            .map_or(0, |(i, _)| i);
        let right = text[matched.end..]
            .char_indices()
            .nth(AFTER)
            .map_or(text.len(), |(i, _)| matched.end + i);
        (left, right)
    };
    let mut excerpt = String::new();
    if left > 0 {
        excerpt.push('…');
    }
    excerpt.extend(
        text[left..right]
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch }),
    );
    if right < text.len() {
        excerpt.push('…');
    }
    let source = if keep_context { left..right } else { matched };
    let position = HistoryPosition {
        offset: source.start as u64,
        text: text[source].to_owned(),
    };
    Some((excerpt, position))
}

fn passage(position: &HistoryPosition, start: u64, bytes: u64, slice: &[u8]) -> Option<HistoryPassage> {
    let skip = slice.iter().position(|b| !matches!(b, 0x80..=0xbf))?;
    let slice = &slice[skip..];
    let text = match std::str::from_utf8(slice) {
        Ok(text) => text,
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&slice[..e.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    let offset = start + skip as u64;
    let at = position.offset.checked_sub(offset)? as usize;
    if !text.get(at..)?.starts_with(&position.text) {
        return None;
    }
    Some(HistoryPassage {
        offset,
        text: text.to_owned(),
        bytes,
    })
}

fn search_notes(
    db: &Connection,
    reader: &str,
    thread: &str,
    point: ForkPoint,
    unavailable: &[&str],
) -> rusqlite::Result<NoteReplay> {
    let part = match point.message {
        ForkMessage::Message => 0,
        ForkMessage::Reply => 1,
        ForkMessage::Steer(index) => i64::from(index) + 2,
    };
    let input = db.prepare_cached(
        "SELECT last_input FROM goal_note_readers
         WHERE thread_id=?1 AND turn_number=?2 AND CASE ?3
           WHEN 0 THEN EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2
                              AND (origin IS NOT NULL OR sender IS NOT NULL))
           WHEN 1 THEN 1
           ELSE (SELECT sender IS NOT NULL FROM steers WHERE thread_id=?1 AND turn_number=?2 ORDER BY id LIMIT 1 OFFSET max(?3-2,0))
         END",
    )?.query_row(params![thread, point.turn as i64, part], |row| row.get(0)).optional()?;
    Store::note_replay_on(db, input, Some(reader), unavailable)
}

impl Store {
    pub(crate) fn search_notes(
        &self,
        reader: &str,
        link: &HistoryLink,
        unavailable: &[&str],
    ) -> Result<NoteReplay, String> {
        let point = link.point.ok_or("Missing message.")?;
        search_notes(&self.conn, reader, &link.thread, point, unavailable).map_err(|e| e.to_string())
    }

    pub(crate) fn search_history(
        path: &Path,
        query: &HistoryQuery,
        cancelled: impl Fn() -> bool,
        mut deliver: impl FnMut(HistoryPage) -> bool,
    ) -> rusqlite::Result<()> {
        let mut page = HistoryPage::default();
        let mut stopped = false;
        Self::scan_history(path, query, None, &cancelled, |cursor, hit| {
            if page.matches.len() == PAGE_SIZE {
                page.next = Some(cursor);
                if !deliver(std::mem::take(&mut page)) {
                    stopped = true;
                    return false;
                }
            }
            page.matches.push(hit);
            true
        })?;
        if !stopped && !cancelled() {
            deliver(page);
        }
        Ok(())
    }

    pub(crate) fn search_threads(
        path: &Path,
        query: &HistoryQuery,
        reader: &str,
        excluded: &[&str],
        count: usize,
        cancelled: impl Fn() -> bool,
    ) -> rusqlite::Result<Vec<(HistoryCursor, HistoryMatch)>> {
        let mut matches = Vec::new();
        Self::scan_history(path, query, Some((reader, excluded)), cancelled, |cursor, hit| {
            matches.push((cursor, hit));
            matches.len() < count
        })?;
        Ok(matches)
    }

    fn scan_history(
        path: &Path,
        query: &HistoryQuery,
        reader: Option<(&str, &[&str])>,
        cancelled: impl Fn() -> bool,
        mut deliver: impl FnMut(HistoryCursor, HistoryMatch) -> bool,
    ) -> rusqlite::Result<()> {
        let needle = UniCase::new(query.text.trim()).to_folded_case();
        if needle.is_empty() {
            return Ok(());
        }
        let conn = StoreConnection::reader(path)?;
        let mut filter = match reader {
            Some((caller, excluded)) => Some((
                caller,
                excluded,
                conn.prepare(&format!(
                    "{} AND t.id=?1 AND t.beside IS NULL",
                    super::projects::AGENT_HISTORY
                ))?,
            )),
            None => None,
        };
        let mut statements = conn.prepare(
            "SELECT r.id, r.thread_id, t.project_id, r.turn_number,
                    CASE WHEN r.origin NOT IN ('wait','harness','task-result') OR r.origin IS NULL THEN r.message END, r.reply
             FROM live_turns r JOIN threads t ON t.id=r.thread_id
             WHERE r.id<=?1 AND NOT r.import_pending AND NOT t.archived
               AND (?2 IS NULL OR t.project_id=?2)
             ORDER BY r.id DESC",
        )?;
        let mut steers = conn.prepare("SELECT text FROM steers WHERE thread_id=?1 AND turn_number=?2 ORDER BY id")?;
        let mut turns = statements.query(params![query.cursor.map_or(i64::MAX, |c| c.record), query.project])?;
        while let Some(row) = turns.next()? {
            if cancelled() {
                return Ok(());
            }
            let record = row.get(0)?;
            let thread = row.get_ref(1)?.as_str()?;
            let turn: i64 = row.get(3)?;
            let mut add = |part, message, text: &str| -> rusqlite::Result<bool> {
                if query.cursor.is_some_and(|c| c.record == record && part < c.part) {
                    return Ok(false);
                }
                let Some((excerpt, position)) = excerpt(text, &needle, filter.is_some()) else {
                    return Ok(false);
                };
                let point = ForkPoint {
                    turn: turn as u64,
                    message,
                };
                if let Some((caller, excluded, eligible)) = &mut filter
                    && (excluded.contains(&thread)
                        || !eligible.exists([thread])?
                        || search_notes(&conn, caller, thread, point, excluded)? == NoteReplay::Withheld
                        || text.contains("<shared-") && crate::fulcrum::strip_share_fences(text) != text)
                {
                    return Ok(false);
                }
                Ok(!deliver(
                    HistoryCursor { record, part },
                    HistoryMatch {
                        link: HistoryLink {
                            thread: thread.to_owned(),
                            project: row.get(2)?,
                            position: Some(position),
                            point: Some(point),
                        },
                        excerpt,
                    },
                ))
            };
            if add(
                0,
                ForkMessage::Message,
                row.get_ref(4)?.as_str_or_null()?.unwrap_or_default(),
            )? || add(1, ForkMessage::Reply, row.get_ref(5)?.as_str()?)?
            {
                return Ok(());
            }
            let mut messages = steers.query(params![thread, turn])?;
            let mut index = 0;
            while let Some(steer) = messages.next()? {
                if cancelled() {
                    return Ok(());
                }
                if add(index + 2, ForkMessage::Steer(index), steer.get_ref(0)?.as_str()?)? {
                    return Ok(());
                }
                index += 1;
            }
        }
        Ok(())
    }

    pub(crate) fn history_link_visible(&self, link: &HistoryLink) -> rusqlite::Result<bool> {
        self.conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND project_id IS ?2 AND NOT archived)")?
            .query_row(params![link.thread, link.project], |r| r.get(0))
    }

    pub(crate) fn history_passage(&self, link: &HistoryLink) -> rusqlite::Result<Option<HistoryPassage>> {
        let (Some(point), Some(position)) = (link.point, &link.position) else {
            return Ok(None);
        };
        let part = match point.message {
            ForkMessage::Message => 0,
            ForkMessage::Reply => 1,
            ForkMessage::Steer(index) => 2 + i64::from(index),
        };
        let start = position.offset.saturating_sub(192);
        let count = (position.offset - start) as usize + position.text.len() + 512;
        let mut statement = self.conn.prepare_cached(
            "WITH original(body) AS (
              SELECT CASE ?3
                WHEN 0 THEN message
                WHEN 1 THEN reply
                ELSE (SELECT text FROM steers WHERE thread_id=?1 AND turn_number=?2 ORDER BY id LIMIT 1 OFFSET max(?3-2,0))
              END
              FROM live_turns WHERE thread_id=?1 AND turn_number=?2 AND NOT import_pending
                AND (?3!=0 OR origin IS NULL OR origin NOT IN ('wait','harness','task-result'))
            ) SELECT length(CAST(body AS BLOB)), substr(CAST(body AS BLOB),?4,?5) FROM original WHERE body IS NOT NULL"
        )?;
        statement
            .query_row(
                params![link.thread, point.turn as i64, part, (start + 1) as i64, count as i64],
                |row| {
                    let bytes: i64 = row.get(0)?;
                    let slice = row.get_ref(1)?.as_blob()?;
                    Ok(passage(position, start, bytes as u64, slice))
                },
            )
            .optional()
            .map(Option::flatten)
    }
}

#[cfg(test)]
mod tests {
    use super::excerpt;

    #[test]
    fn excerpts_keep_the_literal_match_and_bound_context_at_character_boundaries() {
        let reply = "Another blue heron.";
        assert_eq!(excerpt(reply, "heron", false).unwrap().0, reply);
        for sample in ["a", "字", "İ", "Ⱥ", "K", "🙂", "Σ"] {
            for left in 0..=65 {
                for right in 0..=65 {
                    let text = format!("{}BÉTA_100%\n{}", sample.repeat(left), sample.repeat(right));
                    let (found, position) = excerpt(&text, "béta_100%", false).unwrap();
                    assert_eq!(position.text, "BÉTA_100%");
                    assert_eq!(position.offset as usize, sample.len() * left);
                    assert!(found.contains("BÉTA_100% "));
                    if left + 1 + right <= 64 {
                        assert_eq!(found, text.replace('\n', " "));
                    } else {
                        assert_eq!(found.starts_with('…'), left > 12);
                        assert_eq!(found.ends_with('…'), right >= 52);
                    }
                    assert!(!found.contains('\n'));
                    assert!(found.chars().count() <= 12 + 9 + 52 + 2);
                    assert!(excerpt(&text, "béta_10%", false).is_none());
                }
            }
        }
    }
}
