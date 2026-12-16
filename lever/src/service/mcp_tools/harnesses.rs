use super::super::catalog::Search;
use super::super::wire::ReplyFrame;
use super::{HarnessKey, Log, McpCall, PeerReply, RequestOutcome, Service, mcp_result};
use std::os::fd::RawFd;
use std::task::Poll;
use std::time::Duration;

const MAX_LOOKUPS: usize = 4;
const STALE: &str =
    "The calling session or folder changed, or the turn stopped. Run list_harnesses from an active turn.";

pub(super) struct Lookup {
    thread: String,
    turn: u64,
    subagent: Option<String>,
    auth: String,
    session: String,
    token: String,
    cwd: String,
    search: Search,
}

impl Lookup {
    fn current(&self, service: &Service) -> bool {
        let thread = &self.thread;
        let key = HarnessKey::Thread(thread.clone());
        if service.mcp.authenticate(&self.auth).as_ref() != Some(&key) || service.slot_is_stale(&key) {
            return false;
        }
        let Some(harness) = service.thread_harness(thread) else {
            return false;
        };
        if (harness.bridge_requires_confirmation().is_some() || !self.token.is_empty())
            && service.mcp.thread_for_session_token(&self.token) != Some(thread)
        {
            return false;
        }
        let record = service.recorded();
        let sub = self.subagent.is_some();
        let Ok((turn, child)) = record.tool_caller(thread, sub, Some(&self.session), STALE) else {
            return false;
        };
        let Ok(Some(meta)) = record.meta(thread) else {
            return false;
        };
        turn == self.turn
            && child == self.subagent
            && meta.working_turn == Some(turn)
            && !record.being_deleted(thread)
            && !record.stop_stands(thread)
            && !record.stop_pending(Some(thread))
            && matches!(record.archived(thread), Ok(false))
            && !meta.has_pending_move()
            && meta.cwd == self.cwd
            && meta.harness_instance == service.slot_instance_id(&key)
            && meta.harness_session_id.as_deref() == harness.session_for_thread(thread)
            && if sub {
                harness.is_subagent_session(&self.session)
            } else {
                harness.session_for_thread(thread) == Some(&self.session)
                    && harness.thread_for_session(&self.session) == Some(thread)
            }
    }

    fn advance(&mut self, service: &mut Service, peer: u64, log: &mut Log) -> Option<ReplyFrame> {
        if !self.current(service) {
            return Some(mcp_result(false, STALE.into(), None));
        }
        match self.search.advance(service, peer, &self.cwd, log) {
            Poll::Pending => None,
            Poll::Ready(Ok(text)) => Some(mcp_result(true, text, None)),
            Poll::Ready(Err(err)) => Some(mcp_result(false, err.into(), None)),
        }
    }
}

impl Service {
    pub(super) fn list_harnesses(
        &mut self,
        peer: u64,
        thread: String,
        session: Option<String>,
        is_subagent: bool,
        call: &McpCall<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let error = |msg: &str| RequestOutcome {
            reply: Some(mcp_result(false, msg.into(), None)),
            ..Default::default()
        };
        let Some(session) = session else {
            return error(STALE);
        };
        let Ok((turn, subagent)) = self.recorded().tool_caller(&thread, is_subagent, Some(&session), STALE) else {
            return error(STALE);
        };
        if self.mcp.lookups.len() >= MAX_LOOKUPS || self.mcp.lookups.contains_key(&peer) {
            return error("Harness searches are busy. Try again shortly.");
        }
        let Ok(Some(meta)) = self.recorded().meta(&thread) else {
            return error(STALE);
        };
        let search = match Search::new(call.arguments) {
            Ok(search) => search,
            Err(msg) => return error(msg),
        };
        let mut lookup = Lookup {
            thread,
            turn,
            subagent,
            auth: call.auth.into(),
            token: call.session.into(),
            session,
            cwd: meta.cwd,
            search,
        };
        if let Some(message) = lookup.advance(self, peer, log) {
            return RequestOutcome {
                reply: Some(message),
                ..Default::default()
            };
        }
        self.mcp.lookups.insert(peer, lookup);
        RequestOutcome::default()
    }

    pub(in super::super) fn catalog_search_fds(&self) -> impl Iterator<Item = RawFd> {
        self.mcp.lookups.values().filter_map(|l| l.search.fd())
    }

    pub(in super::super) fn next_catalog_search(&self) -> Option<Duration> {
        self.mcp.lookups.values().map(|l| l.search.remaining()).min()
    }

    pub(in super::super) fn advance_catalog_searches(&mut self, log: &mut Log, replies: &mut Vec<PeerReply>) {
        for (peer_id, mut lookup) in std::mem::take(&mut self.mcp.lookups) {
            if let Some(message) = lookup.advance(self, peer_id, log) {
                self.cancel_catalog_lookup(peer_id);
                replies.push(PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                });
            } else {
                self.mcp.lookups.insert(peer_id, lookup);
            }
        }
    }
}
