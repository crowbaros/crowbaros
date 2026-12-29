use super::super::own_act::OwnAct;
use super::super::turns::{RequestTarget, SearchHits, SearchPage, SearchRecipient};
use super::super::{requests, thread_access, wire};
use super::{Broadcast, Confirmation, Log, McpCall, PeerReply, RequestOutcome, Service, boottime, mcp, mcp_result};
use crate::store::{NewRequest, Store, ThreadPlace};
use crowbar_protocol::lever::{ActState, HistoryQuery, RequestState};
use serde_json::Value;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const RESTRICTED: &str = "Only the main session of a turn the person started can search across projects.";
const CHANGED: &str =
    "Search across projects ended for this turn because the session, harness, Model, access or project changed.";
const DECLINED: &str = "Search across projects was not allowed for this turn.";
const BUSY: &str = "A search is already waiting. Try again when it finishes.";
const FAILED: &str = "Could not search messages across projects.";

#[derive(Clone)]
struct Search {
    thread: String,
    turn: u64,
    recipient: SearchRecipient,
    auth: String,
    token: String,
    evidence: String,
    arguments: Value,
    query: HistoryQuery,
    limit: usize,
}

pub(super) struct Pending {
    search: Search,
    id: String,
    pub(super) deadline: Duration,
}

pub(super) struct Job {
    search: Search,
    wake: UnixStream,
    result: mpsc::Receiver<SearchHits>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn refused(reason: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(mcp_result(false, reason.into(), None)),
        ..RequestOutcome::default()
    }
}

impl Search {
    fn check_recipient(&self, service: &Service) -> Result<(), &'static str> {
        let call = McpCall {
            auth: &self.auth,
            session: &self.token,
            meta_session: Some(&self.evidence),
            tool: mcp::TOOL_LIST_THREADS,
            arguments: &self.arguments,
        };
        let (turn, recipient, _) = service.search_recipient(&self.thread, &call)?;
        if self.turn != turn {
            return Err(RESTRICTED);
        }
        if self.recipient != recipient {
            return Err(CHANGED);
        }
        Ok(())
    }

    fn disclosure(&self) -> String {
        let harness = &self.recipient.harness;
        let model = self
            .recipient
            .reported_model
            .as_deref()
            .or(self.recipient.selected_model.as_deref())
            .unwrap_or("the default");
        format!("Excerpts and messages go to this thread’s harness ({harness}) and Model ({model}).")
    }
}

impl Service {
    fn search_recipient(
        &self,
        thread: &str,
        call: &McpCall<'_>,
    ) -> Result<(u64, SearchRecipient, ThreadPlace), &'static str> {
        if let Some(reason) = self
            .thread_harness(thread)
            .and_then(crate::harness::Harness::callers_unknown)
        {
            return Err(reason);
        }
        call.meta_session
            .filter(|id| !id.is_empty() && *id != mcp::OTHER_AGENT)
            .ok_or(RESTRICTED)?;
        let Ok((session, turn, None)) = self.request_caller(thread, call) else {
            return Err(RESTRICTED);
        };
        let access = self.turns.search_access(thread, turn);
        let (recipient, place) =
            self.live_search_recipient(thread, turn)
                .ok_or(if access.is_some() { CHANGED } else { RESTRICTED })?;
        if recipient.session != session {
            return Err(RESTRICTED);
        }
        if access.is_some_and(|access| !access.current(&recipient, &place)) {
            return Err(CHANGED);
        }
        Ok((turn, recipient, place))
    }

    fn live_search_recipient(&self, thread: &str, turn: u64) -> Option<(SearchRecipient, ThreadPlace)> {
        let record = self.recorded();
        let meta = record.meta(thread).ok()??;
        if !record.may_ask_the_person(thread, turn)
            || self.restricted_bridge(thread)
            || self.session_change_pending(thread)
            || meta.has_pending_move()
            || meta.working_turn != Some(turn)
            || record.working_mode(thread, turn)? != meta.mode
            || !thread_access::live_session(self, thread, &meta)
        {
            return None;
        }
        let harness = self.thread_harness(thread)?;
        let session = harness.session_for_thread(thread)?;
        let instance = self.instance_config(self.ordinary_slot(thread)?)?;
        let confirmation = harness.bridge_requires_confirmation();
        if !instance.enabled
            || harness.callers_unknown().is_some()
            || instance.kind.configured_access() != confirmation.is_some()
        {
            return None;
        }
        let full = thread_access::has_full_access(instance.kind, &meta.mode)
            && confirmation != Some(true)
            && !harness.is_planning();
        let model = harness.session_current_model(session).map(str::to_owned);
        if [Some(&meta.harness_name), model.as_ref(), meta.model.as_ref()]
            .into_iter()
            .flatten()
            .any(|name| {
                name.len() > 512 || name.contains(mcp::unsafe_launch_character) || !requests::can_record_scope(name)
            })
        {
            return None;
        }
        let recipient = SearchRecipient {
            session: session.into(),
            full,
            planning: harness.is_planning(),
            confirmation,
            mode: meta.mode,
            harness: meta.harness_name,
            reported_model: model,
            selected_model: meta.model,
        };
        Some((recipient, record.place_of(thread)?.2))
    }

    pub(in crate::service) fn recheck_search_recipients(&mut self) -> Vec<Broadcast> {
        let checks = self
            .turns
            .working_turns()
            .filter_map(|(thread, turn)| {
                let access = turn.search.as_deref().filter(|access| access.active())?;
                let place = self
                    .live_search_recipient(thread, turn.turn)
                    .filter(|(recipient, place)| access.current(recipient, place))
                    .map(|(_, place)| place);
                Some((thread.clone(), place))
            })
            .collect::<Vec<_>>();
        let mut events = Vec::new();
        for (thread, place) in checks {
            if let Some(place) = place {
                if let Some(search) = self
                    .turns
                    .working_turn_mut(&thread)
                    .and_then(|turn| turn.search.as_mut())
                {
                    search.remember_place(place);
                }
            } else {
                events.extend(self.record().end_search(&thread));
            }
        }
        events
    }

    pub(in crate::service) fn withdraw_ended_searches(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let ended = self
            .mcp
            .confirmations
            .iter()
            .filter_map(|(&peer, held)| {
                let Confirmation::Search(pending) = held else {
                    return None;
                };
                let search = &pending.search;
                self.turns
                    .search_access(&search.thread, search.turn)
                    .is_none_or(|access| !access.active())
                    .then_some(peer)
            })
            .collect::<Vec<_>>();
        ended
            .into_iter()
            .flat_map(|peer| self.withdraw_search(peer, log))
            .collect()
    }

    pub(super) fn can_read_search(&self, thread: &str, turn: u64, call: &McpCall<'_>) -> bool {
        let Some(access) = self.turns.search_access(thread, turn) else {
            return false;
        };
        self.search_recipient(thread, call)
            .is_ok_and(|(current, recipient, _)| current == turn && access.allows(&recipient))
    }

    pub(super) fn search_threads(
        &mut self,
        peer: u64,
        thread: &str,
        call: &McpCall<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let (turn, recipient, place) = match self.search_recipient(thread, call) {
            Ok(current) => current,
            Err(reason) => return refused(reason),
        };
        if self.mcp.confirmations.contains_key(&peer)
            || self.pending_thread_calls().any(|other| other == peer)
            || self.mcp.confirmations.values().any(|held| {
                matches!(held,
                Confirmation::Search(pending) if pending.search.thread == thread && pending.search.turn == turn)
            })
        {
            return refused(BUSY);
        }
        let Some((text, limit, token)) = crate::thread_read::parse_search(call.arguments) else {
            return refused(
                "Give one line of search words (up to 512 bytes), an optional limit from 1 to 100 and a cursor from the same search.",
            );
        };
        if !requests::task_scope(self.secret_files(), thread, call.arguments)
            || self.share_cards().note_contains_share(thread, text)
        {
            return refused("Use search words without private data.");
        }
        let active = self.turns.search_access(thread, turn);
        if active.is_some_and(|access| !access.allows(&recipient)) {
            return refused(DECLINED);
        }
        let cursor = match token {
            None => None,
            Some(token) => {
                let Some(cursor) = active.and_then(|access| access.cursor(text, token)) else {
                    return refused("Use a cursor from this search in this turn.");
                };
                Some(cursor)
            }
        };
        let search = Search {
            thread: thread.into(),
            turn,
            recipient,
            auth: call.auth.into(),
            token: call.session.into(),
            evidence: call.meta_session.unwrap_or_default().into(),
            arguments: call.arguments.clone(),
            query: HistoryQuery {
                request: 0,
                text: text.into(),
                project: None,
                cursor,
            },
            limit,
        };
        let Some(access) = self.turns.begin_search(thread, turn, &search.recipient, place) else {
            return refused(RESTRICTED);
        };
        if access.allows(&search.recipient) {
            return self.start_search(peer, search, Vec::new());
        }
        let detail = format!(
            "The Agent can search all projects and threads without one, then read matching threads this turn. {}\nSearch for “{text}”",
            search.disclosure()
        );
        let request = NewRequest {
            thread_id: thread,
            turn_number: turn,
            act: None,
            subagent: None,
            kind: mcp::TOOL_LIST_THREADS,
            title: mcp::SEARCH_APPROVAL_TITLE,
            detail: Some(&detail),
            path: None,
            answers: &[
                ("once".into(), "Allow this turn".into()),
                ("no".into(), "Decline".into()),
            ],
            questions: &[],
        };
        let Some((id, event)) = self
            .record()
            .hold_request(&request, RequestTarget::Bridge(peer), |_| {}, log)
        else {
            return refused(FAILED);
        };
        let deadline = boottime().saturating_add(mcp::thread_request::THREAD_REQUEST_WAIT);
        self.mcp
            .confirmations
            .insert(peer, Confirmation::Search(Box::new(Pending { search, id, deadline })));
        RequestOutcome {
            broadcasts: vec![event],
            ..RequestOutcome::default()
        }
    }

    pub(super) fn answer_search(
        &mut self,
        peer: u64,
        id: &str,
        pending: Pending,
        accepted: bool,
        log: &mut Log,
    ) -> Option<RequestOutcome> {
        if id != pending.id || pending.deadline <= boottime() || pending.search.check_recipient(self).is_err() {
            let events = self.search_withdrawn(peer, &pending, log);
            self.defer_broadcasts(events);
            return None;
        }
        if !accepted {
            return Some(refused(DECLINED));
        }
        let search = pending.search;
        self.turns
            .approve_search(&search.thread, search.turn, &search.recipient);
        Some(self.start_search(peer, search, Vec::new()))
    }

    pub(super) fn withdraw_search(&mut self, peer: u64, log: &mut Log) -> Vec<Broadcast> {
        let Some(Confirmation::Search(pending)) = self.mcp.confirmations.remove(&peer) else {
            return Vec::new();
        };
        self.search_withdrawn(peer, &pending, log)
    }

    fn search_withdrawn(&mut self, peer: u64, pending: &Pending, log: &mut Log) -> Vec<Broadcast> {
        let (reason, answer) = if pending.deadline <= boottime() {
            ("Search approval timed out.", Some("timed_out"))
        } else {
            (CHANGED, None)
        };
        self.reply_later(PeerReply {
            peer_id: peer,
            subscribe: None,
            message: mcp_result(false, reason.into(), None),
        });
        self.record()
            .request_ended(&pending.id, RequestState::Withdrawn, answer, log)
    }

    fn start_search(&mut self, peer: u64, search: Search, mut kept: SearchHits) -> RequestOutcome {
        let Some(excluded) = self
            .turns
            .search_exclusions(&search.thread, search.turn, &search.recipient)
        else {
            return refused(DECLINED);
        };
        if self.mcp.searches.len() >= 4 || self.mcp.searches.contains_key(&peer) {
            return refused(BUSY);
        }
        let path = self.recorded().history_path();
        let count = search.limit + 2 - kept.len();
        let query = search.query.clone();
        let thread = search.thread.clone();
        let Ok((wake, signal)) = UnixStream::pair() else {
            return refused(FAILED);
        };
        let (tx, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let started = std::thread::Builder::new()
            .name("lever-thread-search".into())
            .spawn(move || {
                let excluded = excluded.iter().map(String::as_str).collect::<Vec<_>>();
                if let Ok(matches) = Store::search_threads(&path, &query, &thread, &excluded, count, || {
                    stop.load(Ordering::Relaxed)
                }) {
                    kept.extend(matches);
                    let _ = tx.send(kept);
                }
                drop(tx);
                drop(signal);
            });
        if started.is_err() {
            return refused(FAILED);
        }
        self.mcp.searches.insert(
            peer,
            Job {
                search,
                wake,
                result,
                cancelled,
            },
        );
        RequestOutcome::default()
    }

    pub(in crate::service) fn thread_search_fds(&self) -> impl Iterator<Item = RawFd> {
        self.mcp.searches.values().map(|job| job.wake.as_raw_fd())
    }

    pub(in crate::service) fn advance_thread_searches(&mut self, effects: &mut wire::Effects) {
        for (peer, job) in std::mem::take(&mut self.mcp.searches) {
            let search = &job.search;
            let outcome = match self.turns.search_access(&search.thread, search.turn) {
                Some(access) if !access.active() => refused(CHANGED),
                Some(access) if access.allows(&search.recipient) => match job.result.try_recv() {
                    Ok(matches) => match search.check_recipient(self) {
                        Ok(()) => self.finish_search(peer, search, matches),
                        Err(reason) => refused(reason),
                    },
                    Err(mpsc::TryRecvError::Disconnected) => refused(FAILED),
                    Err(mpsc::TryRecvError::Empty) => {
                        self.mcp.searches.insert(peer, job);
                        continue;
                    }
                },
                _ => refused(RESTRICTED),
            };
            effects.push_outcome(Some(peer), outcome);
        }
    }

    fn finish_search(&mut self, peer: u64, search: &Search, matches: SearchHits) -> RequestOutcome {
        let act = OwnAct {
            call_id: &crate::sys::random_hex(16),
            kind: mcp::TOOL_LIST_THREADS,
            title: mcp::SEARCH_RECEIPT_TITLE,
            state: &ActState::Done,
            detail: Some(&search.disclosure()),
        };
        match self.record().search_page(
            &search.thread,
            search.turn,
            &search.query.text,
            search.limit,
            matches,
            act,
        ) {
            Ok(SearchPage::Ready(text, broadcasts)) => RequestOutcome {
                reply: Some(mcp_result(true, text, None)),
                broadcasts,
                subscribe: None,
            },
            Ok(SearchPage::More(cursor, kept)) => {
                let mut resume = search.clone();
                resume.query.cursor = Some(cursor);
                self.start_search(peer, resume, kept)
            }
            Err(_) => refused(FAILED),
        }
    }
}
