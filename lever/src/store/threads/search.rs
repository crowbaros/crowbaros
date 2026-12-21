use super::Store;
use crowbar_protocol::lever::{
    ForkMessage, ForkPoint, HistoryCursor, HistoryLink, HistoryMatch, HistoryPage, HistoryQuery,
};
use rusqlite::{Connection, OpenFlags, params};
use std::path::Path;

const PAGE_SIZE: usize = 32;

fn excerpt(text: &str, needle: &str) -> Option<String> {
    const BEFORE: usize = 12;
    const AFTER: usize = 52;
    let index = text.to_lowercase().find(needle)?;
    let tail = needle.chars().count() + AFTER;
    let (left, right) = if text.chars().nth(BEFORE + tail).is_none() {
        (0, text.len())
    } else {
        let start = if text.is_ascii() {
            index
        } else {
            let mut folded = 0;
            text.char_indices().find_map(|(at, ch)| {
                folded += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                (folded > index).then_some(at)
            })?
        };
        let left = text[..start].char_indices().rev().nth(BEFORE - 1).map_or(0, |(i, _)| i);
        let right = text[start..]
            .char_indices()
            .nth(tail)
            .map_or(text.len(), |(i, _)| start + i);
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
    Some(excerpt)
}

impl Store {
    pub(crate) fn search_history(
        path: &Path,
        query: &HistoryQuery,
        cancelled: impl Fn() -> bool,
    ) -> rusqlite::Result<HistoryPage> {
        let mut page = HistoryPage::default();
        let needle = query.text.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(page);
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut statements = conn.prepare(
            "SELECT r.id, r.thread_id, t.project_id, r.turn_number, r.message, r.answer
             FROM turns r JOIN threads t ON t.id=r.thread_id
             WHERE r.id<=?1 AND NOT r.import_pending AND NOT t.archived
               AND (?2 IS NULL OR t.project_id=?2)
             ORDER BY r.id DESC",
        )?;
        let mut steers = conn.prepare("SELECT text FROM steers WHERE thread_id=?1 AND turn_number=?2 ORDER BY id")?;
        let mut turns = statements.query(params![query.cursor.map_or(i64::MAX, |c| c.record), query.project])?;
        while let Some(row) = turns.next()? {
            if cancelled() {
                return Ok(HistoryPage::default());
            }
            let record = row.get(0)?;
            let thread = row.get_ref(1)?.as_str()?;
            let turn: i64 = row.get(3)?;
            let mut add = |part, message, text: &str| -> rusqlite::Result<bool> {
                if query.cursor.is_some_and(|c| c.record == record && part < c.part) {
                    return Ok(false);
                }
                let Some(excerpt) = excerpt(text, &needle) else {
                    return Ok(false);
                };
                if page.matches.len() == PAGE_SIZE {
                    page.next = Some(HistoryCursor { record, part });
                    return Ok(true);
                }
                page.matches.push(HistoryMatch {
                    link: HistoryLink {
                        thread: thread.to_owned(),
                        project: row.get(2)?,
                        point: Some(ForkPoint {
                            turn: turn as u64,
                            message,
                        }),
                    },
                    excerpt,
                });
                Ok(false)
            };
            if add(0, ForkMessage::Message, row.get_ref(4)?.as_str()?)?
                || add(1, ForkMessage::Reply, row.get_ref(5)?.as_str()?)?
            {
                break;
            }
            let mut messages = steers.query(params![thread, turn])?;
            let mut index = 0;
            while let Some(steer) = messages.next()? {
                if cancelled() {
                    return Ok(HistoryPage::default());
                }
                if add(index + 2, ForkMessage::Steer(index), steer.get_ref(0)?.as_str()?)? {
                    return Ok(page);
                }
                index += 1;
            }
        }
        Ok(page)
    }

    pub(crate) fn history_link_visible(&self, link: &HistoryLink) -> rusqlite::Result<bool> {
        let steer = link.point.and_then(|point| match point.message {
            ForkMessage::Steer(index) => Some(index),
            _ => None,
        });
        self.conn
            .prepare_cached(
                "SELECT EXISTS(
                SELECT 1 FROM threads WHERE id=?1 AND project_id IS ?2 AND NOT archived
                  AND (?3 IS NULL OR EXISTS(
                      SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?3 AND NOT import_pending
                  ))
                  AND (?4 IS NULL OR EXISTS(
                      SELECT 1 FROM steers WHERE thread_id=?1 AND turn_number=?3 LIMIT 1 OFFSET coalesce(?4,0)
                  ))
             )",
            )?
            .query_row(
                params![link.thread, link.project, link.point.map(|p| p.turn as i64), steer],
                |r| r.get(0),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::excerpt;

    #[test]
    fn excerpts_keep_the_literal_match_and_bound_context_at_character_boundaries() {
        let reply = "Another blue heron.";
        assert_eq!(excerpt(reply, "heron").as_deref(), Some(reply));
        for sample in ["a", "字", "İ", "Ⱥ", "K", "🙂", "Σ"] {
            for left in 0..=65 {
                for right in 0..=65 {
                    let text = format!("{}BÉTA_100%\n{}", sample.repeat(left), sample.repeat(right));
                    let found = excerpt(&text, "béta_100%").unwrap();
                    assert!(found.contains("BÉTA_100% "));
                    if left + 1 + right <= 64 {
                        assert_eq!(found, text.replace('\n', " "));
                    } else {
                        assert_eq!(found.starts_with('…'), left > 12);
                        assert_eq!(found.ends_with('…'), right >= 52);
                    }
                    assert!(!found.contains('\n'));
                    assert!(found.chars().count() <= 12 + 9 + 52 + 2);
                    assert!(excerpt(&text, "béta_10%").is_none());
                }
            }
        }
    }
}
