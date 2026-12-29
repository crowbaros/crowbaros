use super::{Recorded, Recorder};
use crate::service::own_act::OwnAct;
use crate::service::turns::{SearchHits, SearchPage};
use crate::store::{NoteInput, NoteReplay, ThreadPlace};
use crate::thread_read::{HISTORY_NOTICE, MAX_LIST_THREADS_BYTES};
use crowbar_protocol::lever::{ForkMessage, HistoryMatch, ThreadChoice, thread_link};
use serde::Serialize;

#[derive(Serialize)]
struct Match {
    #[serde(flatten)]
    choice: ThreadChoice,
    link: String,
    turn: u64,
    message: ForkMessage,
    excerpt: String,
}

#[derive(Serialize)]
struct Page {
    notice: &'static str,
    threads: Vec<Match>,
    has_more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

fn label(text: &str) -> String {
    crate::fulcrum::strip_share_fences(text).chars().take(256).collect()
}

struct Visible {
    item: Match,
    place: ThreadPlace,
    notes: Option<NoteInput>,
}

impl Recorded<'_> {
    fn visible_match(&self, caller: &str, hit: &HistoryMatch) -> Result<Option<Visible>, String> {
        let target = &hit.link.thread;
        let Some(point) = hit.link.point else { return Ok(None) };
        let Some(search) = self
            .turns
            .working_turn(caller)
            .and_then(|active| active.search.as_deref())
        else {
            return Ok(None);
        };
        if search.withheld(target) || !self.ordinary_thread(target) || self.history_passage(&hit.link)?.is_none() {
            return Ok(None);
        }
        let notes = match self
            .store
            .search_notes(caller, &hit.link, &self.turns.unavailable_history())?
        {
            NoteReplay::Withheld => return Ok(None),
            NoteReplay::Current(input) => Some(input),
            NoteReplay::Ordinary => None,
        };
        let Some((title, project, place)) = self.place_of(target) else {
            return Ok(None);
        };
        let choice = ThreadChoice::new(target.clone(), &label(&title), project.as_deref().map(label));
        let Some(link) = thread_link(target, &choice.title) else {
            return Ok(None);
        };
        Ok(Some(Visible {
            item: Match {
                choice,
                link,
                turn: point.turn,
                message: point.message,
                excerpt: hit.excerpt.clone(),
            },
            place,
            notes,
        }))
    }
}

impl Recorder<'_> {
    pub(in crate::service) fn search_page(
        &mut self,
        caller: &str,
        turn: u64,
        query: &str,
        limit: usize,
        mut matches: SearchHits,
        act: OwnAct<'_>,
    ) -> Result<SearchPage, String> {
        let record = Recorded::new(self.store, self.journal, self.turns);
        let mut found = Vec::new();
        let mut next = None;
        let mut result = self.store.replay_notes(caller, turn, || {
            let resume = if matches.len() > limit + 1 { matches.pop() } else { None };
            let mut kept = Vec::new();
            let token = crate::sys::random_hex(16);
            let mut page = Page {
                notice: HISTORY_NOTICE,
                threads: Vec::new(),
                has_more: true,
                next_cursor: Some(token.clone()),
            };
            let mut bytes = serde_json::to_vec(&page).map_err(|e| e.to_string())?.len();
            let mut notes = Vec::new();
            for (cursor, hit) in matches {
                let Some(visible) = record.visible_match(caller, &hit)? else {
                    continue;
                };
                bytes += serde_json::to_vec(&visible.item).map_err(|e| e.to_string())?.len() + 1;
                if page.threads.len() >= limit || bytes > MAX_LIST_THREADS_BYTES {
                    next = Some((token, query.to_owned(), cursor));
                    break;
                }
                found.push((visible.item.choice.thread.clone(), visible.place));
                notes.extend(visible.notes);
                page.threads.push(visible.item);
                kept.push((cursor, hit));
            }
            if next.is_none() {
                if let Some((cursor, _)) = resume {
                    return Ok((SearchPage::More(cursor, kept), Vec::new()));
                }
                page.has_more = false;
                page.next_cursor = None;
            }
            let text = serde_json::to_string(&page).map_err(|e| e.to_string())?;
            Ok((SearchPage::Ready(text, Vec::new()), notes))
        })?;
        if let SearchPage::Ready(_, broadcasts) = &mut result {
            *broadcasts = self.own_act(caller, turn, None, act);
            if broadcasts.is_empty() {
                return Err("Could not record the search.".into());
            }
            let active = self.turns.working_turn_mut(caller).ok_or("The turn ended.")?;
            let access = active.search.as_mut().ok_or("The search ended.")?;
            access.delivered(found, next);
        }
        Ok(result)
    }
}
