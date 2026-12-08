//! Active turn state, dispatch, Stop handling, update routing, and activity tracking.

use super::catalog::PendingSetModel;
use super::coords::CaptureCoords;
use super::share_audit::{PendingShareAudit, ShareActState};
use super::shares::{AttachedShareImage, AttachedSharePayload, WaitingShare};
use super::wire::{
    ACTIVITY, Broadcast, Effects, NOT_SENT_MESSAGE, PeerReply, RequestOutcome, UNSAVED_MESSAGE, error_json,
    error_outcome, refusal_about, store_failed, turn_shares_event_json, unix_now,
};
use super::{HarnessKey, Service};
use crate::fulcrum::DesktopContext;
use crate::log::Log;
use crate::store::{QueuedRecord, RequestRecord, StreamingPngRedactor, ThreadMeta};
use crowbar_protocol::lever::ShareAudit;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

pub(super) enum TurnDispatch {
    WaitingForInit,
    WaitingForSession,
    WaitingForModel,
    WaitingForEffort,
    WaitingForMode,
    /// The prompt is ready, and waits while a subagent of the thread asks:
    /// harnesses with `holds_prompt_during_subagent_request` (e.g. OpenCode
    /// 2.4.1) strand a subagent's request on a new prompt.
    WaitingForSubagentAnswer,
    PromptInFlight {
        session_id: String,
    },
    /// A turn the harness began itself, as when a subagent's report wakes its
    /// parent session: no prompt is in flight, and none ends it. It ends when
    /// the harness has been quiet for `wake_quiet`, when the person sends a
    /// message, which the harness takes into the work it is doing, or when
    /// the person stops it.
    HarnessStarted {
        session_id: String,
        last_heard: Instant,
        /// The turn's acts the harness says still work.
        open_acts: HashSet<String>,
    },
}

pub(super) struct WorkingTurn {
    pub(super) turn: u64,
    pub(super) message: String,
    /// Whether this turn came from the Agent's surface (as opposed to the
    /// terminal `crowbar-agent` person socket). Ambient desktop context is
    /// fetched and persisted at the `continue_turn` prompt dispatch boundary
    /// for surface turns only.
    pub(super) from_surface: bool,
    /// Bounded prior thread history handed to a fresh session when the thread
    /// moved to a new project folder. Kept apart from `context_prompt` so it
    /// is never recorded as desktop context.
    pub(super) handoff_prompt: Option<String>,
    /// True while this turn carries a pending `<thread-history>` handoff that
    /// the harness has not yet acknowledged; cleared in SQLite only once the
    /// harness answers or finishes the prompt so an early crash retries it.
    pub(super) handoff_pending: bool,
    /// Fenced explicit Share content fetched from Fulcrum once on send (held
    /// in memory only — never persisted to SQLite).
    pub(super) share_prompt: Option<String>,
    /// Attached image blocks from explicit Shares (held in memory only).
    pub(super) share_images: Vec<AttachedShareImage>,
    /// Lightweight audit metadata for explicit Shares attached to this turn.
    pub(super) share_audits: Vec<ShareAudit>,
    pub(super) cwd: String,
    pub(super) existing_session_id: Option<String>,
    pub(super) desired_model: Option<String>,
    /// The thread's effort, which the session is set to before the prompt
    /// when its Model offers it.
    pub(super) desired_effort: Option<String>,
    /// The thread's mode, which the session is set to before the prompt.
    pub(super) mode: String,
    pub(super) dispatch: TurnDispatch,
    /// Something of this turn did not reach the database.
    pub(super) unsaved: bool,
    /// When the person asked to stop this turn and the harness was told.
    pub(super) stop_asked: Option<Instant>,
    /// The harness said something in this turn before its prompt went out:
    /// the person's message took over what it was doing.
    pub(super) heard_before_prompt: bool,
}

/// A request that waits for the person, as Lever holds it: the harness's
/// handle for answering it, and its thread and turn.
pub(super) struct Waiting {
    pub(super) handle: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    /// The request as the record has it, so how it ends can be said though
    /// the database takes nothing.
    pub(super) record: RequestRecord,
}

/// A subagent currently working on a thread, tracked so the thread stays
/// working and the harness stays alive even after the parent turn ends.
pub(super) struct WorkingSubagent {
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) subagent_id: String,
    pub(super) harness_session_id: String,
    pub(super) title: String,
    pub(super) started: i64,
    /// When the person asked to stop this subagent's thread and the harness
    /// was told.
    pub(super) stop_asked: Option<Instant>,
}

/// A message steered into a thread's turn under way, whose taking the
/// harness has yet to answer.
pub(super) struct PendingSteer {
    /// Lever's number for it, which the harness's answer comes with.
    pub(super) steer: u64,
    /// Peer waiting for the reply, or `None` if it went away.
    pub(super) peer_id: Option<u64>,
    pub(super) thread_id: String,
    pub(super) session_id: String,
    pub(super) turn: u64,
    pub(super) text: String,
    /// The desktop context delta it carries, as the record keeps it.
    pub(super) context: Option<Value>,
    /// Lightweight audit metadata for explicit Shares attached to this steer.
    pub(super) shares: Vec<ShareAudit>,
    /// Pre-strip audit metadata preserved for `queue_untaken` fallback in case
    /// volatile capture storage failed on steer dispatch but succeeds on drain.
    pub(super) pre_strip_shares: Vec<ShareAudit>,
    /// In-memory share prompt block kept so a steer that falls back to the
    /// queue retains its exact send-time clipboard/selection payload.
    pub(super) share_prompt: Option<String>,
    /// In-memory share images kept so a steer that falls back to the queue
    /// retains its exact send-time clipboard/capture image payload.
    pub(super) share_images: Vec<AttachedShareImage>,
    /// Sequenced snapshot to record in `last_sent_desktop_context` once the
    /// harness confirms it took this steer (`None` when unchanged or when
    /// overlapping steers make harness application order uncertain).
    pub(super) ambient_snapshot: Option<(u64, DesktopContext)>,
    /// Whether this steer carried a `<desktop-context>` block (even if its
    /// `ambient_snapshot` was cleared due to overlapping in-flight steers).
    pub(super) had_context: bool,
    /// The person stopped its turn before the harness answered: a message
    /// the harness did not take is dropped, not queued.
    pub(super) stopped: bool,
    /// Its place in the thread's queue, kept until the harness answers, so a
    /// message it did not take waits ahead of those sent after it.
    pub(super) queued: QueuedRecord,
}

/// What a message asks of its thread besides its text.
pub(super) struct Wanted<'a> {
    pub(super) mode: Option<&'a str>,
    pub(super) model: Option<&'a str>,
    pub(super) effort: Option<&'a str>,
}

impl Wanted<'_> {
    /// Whether it asks for a mode, Model, or effort the thread is not at.
    pub(super) fn changes(&self, meta: &ThreadMeta) -> bool {
        self.mode.is_some_and(|m| m != meta.mode)
            || self.model.is_some_and(|m| meta.model.as_deref() != Some(m))
            || self.effort.is_some_and(|e| meta.effort.as_deref() != Some(e))
    }
}

pub(super) struct DeleteTarget {
    pub(super) session_id: String,
    pub(super) retired: bool,
}

pub(super) struct PendingDelete {
    pub(super) peer_id: u64,
    pub(super) thread: String,
    pub(super) harness_key: HarnessKey,
    pub(super) remaining: VecDeque<DeleteTarget>,
    pub(super) in_flight: Option<DeleteTarget>,
    pub(super) warning: Option<String>,
}

#[derive(Default)]
pub(super) struct TurnTracker {
    pub(super) working_turns: HashMap<String, WorkingTurn>,
    /// Subagents currently working, keyed by Lever's `sub-...` ID.
    pub(super) working_subagents: HashMap<String, WorkingSubagent>,
    /// Requests that wait, by Lever's request ID.
    pub(super) waiting: HashMap<String, Waiting>,
    /// Inline Share requests pausing MCP `read_clipboard`/`read_selection` calls.
    pub(super) waiting_shares: HashMap<String, WaitingShare>,
    /// In-memory explicit Share payloads attached at send time to queued
    /// messages (keyed by queued ID). Never persisted to SQLite; cleared on
    /// drain, unqueue, drop, stop, archive, delete, or Lever restart.
    pub(super) queued_shares: HashMap<String, AttachedSharePayload>,
    /// Maps a newly created `thread_id` to its `"pending:..."` Fulcrum share
    /// key until the shell finishes `bind_share` (or the thread ends).
    pub(super) pending_share_aliases: HashMap<String, String>,
    /// Lightweight audit records of recent MCP share reads keyed by
    /// `(thread_id, kind)` so completed act rows show audit metadata without
    /// ever storing raw clipboard text in SQLite.
    pub(super) share_audits: HashMap<(String, String), VecDeque<PendingShareAudit>>,
    /// Maps `(thread_id, scope_id, harness_call_id)` to Share classification
    /// (`scope_id` is `""` for root acts and the subagent ID for child acts),
    /// so late `ToolCallUpdate`s never leak raw output, wipe saved audits, or
    /// collide between root and subagent call IDs.
    pub(super) share_act_calls: HashMap<(String, String, String), ShareActState>,
    /// Acts already seen with a concrete non-share title while no share audit
    /// was pending (keyed by `(thread_id, scope_id, harness_call_id)` -> `turn`),
    /// so follow-up `title: None` updates on unrelated acts keep their detail
    /// even if a share read runs concurrently.
    pub(super) known_non_share_acts: HashMap<(String, String, String), u64>,
    /// Bounded in-memory fingerprints of all MCP Share payloads returned during
    /// the current turn on each thread (cleared on `end_turn` and archive/delete),
    /// so even after queued audits are consumed, raw clipboard/selection text
    /// from the same turn cannot leak into SQLite under an arbitrary title.
    pub(super) turn_share_fingerprints: HashMap<String, Vec<(&'static str, String)>>,
    /// Per-stream chunk-boundary-safe PNG redactors for live harness text
    /// (`(thread_id, "")` for main answers; `(thread_id, "{sub_id}:{role}")`
    /// for subagent messages) so a base64 PNG split across streamed chunks
    /// never reaches SQLite or its WAL.
    pub(super) text_redactors: HashMap<(String, String), StreamingPngRedactor>,
    pub(super) pending_deletes: Vec<PendingDelete>,
    /// Threads that moved to a new project folder while a turn was in flight,
    /// mapped to the last turn number that ran on the pre-move session. The
    /// old harness session stays mapped while idle so late outliving subagents
    /// or harness continuations still route to the thread, and is detached
    /// before the next turn or session-level control runs.
    pub(super) pending_session_resets: HashMap<String, Option<u64>>,
    /// Messages steered into turns under way, which the harness has yet to
    /// answer, and the number the next one gets.
    pub(super) pending_steers: Vec<PendingSteer>,
    pub(super) next_steer: u64,
    /// Threads whose next queued message may go as its own turn once the
    /// thread is free: its turn ended done or failed, or the person sent
    /// another message.
    pub(super) drain_wanted: HashSet<String>,
    /// Last confirmed desktop context snapshot (with its monotonic sequence
    /// number) sent to or pulled via MCP by each active harness session
    /// `(thread_id, harness_session_id)`. Cleared in memory on harness
    /// stop/restart, session detach/reset, failed/stopped turn, or deletion.
    pub(super) last_sent_desktop_context: HashMap<(String, String), (u64, DesktopContext)>,
    /// Monotonic sequence counter ordering desktop context snapshots across
    /// turns, steers, MCP pulls, and invalidations.
    pub(super) desktop_context_seq: u64,
    /// Minimum sequence accepted for a thread after an invalidation so an
    /// older in-flight steer cannot reinstate a forgotten baseline.
    pub(super) desktop_context_floor: HashMap<String, u64>,
    /// Threads whose next queued message Lever could not begin, logged once.
    pub(super) drain_stuck: HashSet<String>,
    /// Threads that had a subagent in the harness now running: what their
    /// session says after their turn ended is a turn the harness began.
    pub(super) subagent_threads: HashSet<String>,
    /// Threads whose Stop left nothing of them working, until the person's
    /// next message: a turn the harness begins on one is stopped as it
    /// begins, as what reports to it was.
    pub(super) held_stops: HashSet<String>,
    /// The harness session IDs of the subagents heard of per thread since that
    /// thread's harness last started.
    pub(super) harness_children: HashMap<String, HashSet<String>>,
    /// What `activity` last said: threads working, and threads waiting.
    pub(super) activity: (Vec<String>, Vec<String>),
    /// Last capture dimensions per `(thread_id, canonical_window_id)` for
    /// mapping capture pixel coordinates to window-local logical coordinates.
    pub(super) last_window_captures: HashMap<(String, String), CaptureCoords>,
    /// Threads whose active turn came from the Agent's surface or interacted
    /// with Fulcrum shares/input and therefore must send `end_turn` to Fulcrum
    /// when the turn finishes (keeping pure terminal turns pull-only).
    pub(super) fulcrum_turn_active: HashSet<String>,
    /// Harness `(thread_id, harness_call_id)` pairs for Crowbar input MCP tool
    /// calls whose duplicate ACP `ToolCall`/`ToolCallUpdate` rows are suppressed
    /// because `handle_mcp_input_tool` already records the canonical `input` act.
    pub(super) suppressed_input_act_calls: HashSet<(String, String)>,
}

impl TurnTracker {
    /// Whether a thread has active work on its current harness session that
    /// prevents detaching or switching sessions right now.
    pub(super) fn has_live_session_work(&self, thread_id: &str) -> bool {
        self.working_turns.contains_key(thread_id)
            || self.working_subagents.values().any(|s| s.thread_id == thread_id)
            || self.waiting.values().any(|w| w.thread_id == thread_id)
            || self.waiting_shares.values().any(|w| w.thread_id == thread_id)
            || self.pending_steers.iter().any(|p| p.thread_id == thread_id)
    }

    pub(super) fn has_waiting_subagent_request(&self, thread_id: &str) -> bool {
        self.waiting
            .values()
            .any(|w| w.thread_id == thread_id && w.record.subagent.is_some())
    }

    pub(super) fn has_working_subagent(&self, thread_id: &str) -> bool {
        self.working_subagents.values().any(|s| s.thread_id == thread_id)
    }

    pub(super) fn has_waiting_request(&self, thread_id: &str) -> bool {
        self.waiting.values().any(|w| w.thread_id == thread_id)
            || self.waiting_shares.values().any(|w| w.thread_id == thread_id)
    }

    pub(super) fn remember_window_capture(
        &mut self,
        thread_id: &str,
        window_id: &str,
        cap: &crate::fulcrum::CapturePayload,
    ) {
        let norm = super::shares::normalize_window_id(window_id);
        self.last_window_captures
            .insert((thread_id.to_string(), norm), CaptureCoords::from_capture(cap));
    }

    /// Remembers what a capture of the window would be, for the pointer
    /// tools, when the Agent found a place in its tree before it captured.
    pub(super) fn remember_window_coords(&mut self, thread_id: &str, window_id: &str, coords: CaptureCoords) {
        let norm = super::shares::normalize_window_id(window_id);
        self.last_window_captures.insert((thread_id.to_string(), norm), coords);
    }

    pub(super) fn last_window_capture(&self, thread_id: &str, window_id: &str) -> Option<CaptureCoords> {
        let norm = super::shares::normalize_window_id(window_id);
        self.last_window_captures.get(&(thread_id.to_string(), norm)).copied()
    }

    pub(super) fn clear_window_captures_for_thread(&mut self, thread_id: &str) {
        self.last_window_captures.retain(|(tid, _), _| tid != thread_id);
    }

    pub(super) fn latest_desktop_context_for_thread(&self, thread_id: &str) -> Option<&DesktopContext> {
        self.last_sent_desktop_context
            .iter()
            .filter(|((tid, _), _)| tid == thread_id)
            .max_by_key(|(_, (seq, _))| *seq)
            .map(|(_, (_, snap))| snap)
    }

    pub(super) fn has_pending_steer(&self, thread_id: &str) -> bool {
        self.pending_steers.iter().any(|p| p.thread_id == thread_id)
    }

    /// Whether any steer carrying ambient desktop context is already in flight
    /// on `(thread_id, session_id)` (including one whose delivery order became
    /// ambiguous after an earlier overlap).
    pub(super) fn has_pending_context_steer(&self, thread_id: &str, session_id: &str) -> bool {
        self.pending_steers
            .iter()
            .any(|p| p.thread_id == thread_id && p.session_id == session_id && p.had_context)
    }

    /// Marks every pending steer on `(thread_id, session_id)` as having
    /// ambiguous delivery order (because harnesses like OpenCode process
    /// overlapping steers asynchronously and may apply them out of dispatch
    /// order) and forgets the cached desktop snapshot so the next turn
    /// re-baselines cleanly.
    pub(super) fn mark_overlapping_steers_ambiguous(&mut self, thread_id: &str, session_id: &str) {
        for pending in &mut self.pending_steers {
            if pending.thread_id == thread_id && pending.session_id == session_id {
                pending.ambient_snapshot = None;
            }
        }
        self.forget_desktop_context(thread_id);
    }

    /// Whether a thread is being deleted: what its harness says of it now
    /// goes nowhere.
    pub(super) fn deleting(&self, thread_id: &str) -> bool {
        self.pending_deletes.iter().any(|p| p.thread == thread_id)
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        // Disconnecting peer detaches reply target only; an accepted steer remains part of the turn.
        for pending in &mut self.pending_steers {
            if pending.peer_id == Some(peer_id) {
                pending.peer_id = None;
            }
        }
    }

    pub(super) fn insert_harness_child(&mut self, thread_id: &str, child_sid: &str) -> bool {
        self.harness_children
            .entry(thread_id.to_string())
            .or_default()
            .insert(child_sid.to_string())
    }

    pub(super) fn contains_harness_child_where(
        &self,
        child_sid: &str,
        mut match_thread: impl FnMut(&str) -> bool,
    ) -> bool {
        self.harness_children
            .iter()
            .any(|(tid, set)| set.contains(child_sid) && match_thread(tid))
    }

    pub(super) fn subagent_owned_by_other_where(
        &self,
        thread_id: &str,
        child_sid: &str,
        mut match_thread: impl FnMut(&str) -> bool,
    ) -> bool {
        self.harness_children
            .iter()
            .any(|(tid, set)| tid != thread_id && set.contains(child_sid) && match_thread(tid))
            || self
                .working_subagents
                .values()
                .any(|s| s.thread_id != thread_id && s.harness_session_id == child_sid && match_thread(&s.thread_id))
    }

    pub(super) fn has_active_work_for(&self, key: &HarnessKey) -> bool {
        let has_delete = self.pending_deletes.iter().any(|p| p.harness_key == *key);
        match key {
            HarnessKey::Thread(tid) => {
                self.working_turns.contains_key(tid)
                    || self.has_working_subagent(tid)
                    || self.has_waiting_request(tid)
                    || self.waiting_shares.values().any(|w| w.thread_id == *tid)
                    || self.has_pending_steer(tid)
                    || has_delete
            }
            HarnessKey::Probe(_) | HarnessKey::Title(_) => has_delete,
        }
    }

    pub(super) fn harness_children_where(&self, mut match_thread: impl FnMut(&str) -> bool) -> Vec<String> {
        self.harness_children
            .iter()
            .filter(|(tid, _)| match_thread(tid))
            .flat_map(|(_, set)| set.iter().cloned())
            .collect()
    }

    pub(super) fn clear_thread_harness_ephemeral(&mut self, thread_id: &str) {
        self.pending_session_resets.remove(thread_id);
        self.forget_desktop_context(thread_id);
        self.subagent_threads.remove(thread_id);
        self.held_stops.remove(thread_id);
        self.harness_children.remove(thread_id);
    }

    pub(super) fn next_desktop_context_seq(&mut self) -> u64 {
        self.desktop_context_seq += 1;
        self.desktop_context_seq
    }

    pub(super) fn last_desktop_context(&self, thread_id: &str, session_id: &str) -> Option<&DesktopContext> {
        self.last_sent_desktop_context
            .get(&(thread_id.to_string(), session_id.to_string()))
            .map(|(_, snapshot)| snapshot)
    }

    pub(super) fn remember_desktop_context(
        &mut self,
        thread_id: &str,
        session_id: &str,
        seq: u64,
        snapshot: DesktopContext,
    ) {
        let floor = self.desktop_context_floor.get(thread_id).copied().unwrap_or(0);
        if seq < floor {
            return;
        }
        let key = (thread_id.to_string(), session_id.to_string());
        if self
            .last_sent_desktop_context
            .get(&key)
            .is_some_and(|(existing_seq, _)| *existing_seq > seq)
        {
            return;
        }
        self.last_sent_desktop_context.insert(key, (seq, snapshot));
    }

    pub(super) fn forget_desktop_context(&mut self, thread_id: &str) {
        let floor = self.next_desktop_context_seq();
        self.desktop_context_floor.insert(thread_id.to_string(), floor);
        self.last_sent_desktop_context.retain(|(tid, _), _| tid != thread_id);
    }

    /// Permanently removes all in-memory desktop context tracking for a deleted
    /// thread so `desktop_context_floor` does not retain dead keys.
    pub(super) fn purge_desktop_context(&mut self, thread_id: &str) {
        self.desktop_context_floor.remove(thread_id);
        self.last_sent_desktop_context.retain(|(tid, _), _| tid != thread_id);
    }

    pub(super) fn fail_pending_deletes_for(&mut self, key: &HarnessKey, message: &str, replies: &mut Vec<PeerReply>) {
        let mut remaining = Vec::new();
        for pending in self.pending_deletes.drain(..) {
            if pending.harness_key == *key {
                replies.push(PeerReply {
                    peer_id: pending.peer_id,
                    message: refusal_about(error_json("harness-error", message), &pending.thread),
                    subscribe: None,
                });
            } else {
                remaining.push(pending);
            }
        }
        self.pending_deletes = remaining;
    }

    /// Threads working (in their own turn or in a subagent), and threads with
    /// a request that waits, each sorted.
    pub(super) fn current_activity(&self) -> (Vec<String>, Vec<String>) {
        let mut working: Vec<String> = self
            .working_turns
            .keys()
            .chain(self.working_subagents.values().map(|s| &s.thread_id))
            .cloned()
            .collect();
        working.sort();
        working.dedup();
        let mut waiting: Vec<String> = self
            .waiting
            .values()
            .map(|w| w.thread_id.clone())
            .chain(self.waiting_shares.values().map(|w| w.thread_id.clone()))
            .collect();
        waiting.sort();
        waiting.dedup();
        (working, waiting)
    }

    /// An `activity` event for peers that watch, when what is working or
    /// waiting changed since it was last said.
    pub(super) fn activity_changed(&mut self) -> Option<Broadcast> {
        let now = self.current_activity();
        if now == self.activity {
            return None;
        }
        self.activity = now;
        Some(Broadcast {
            thread_id: ACTIVITY.to_string(),
            message: json!({
                "event": "activity",
                "working": self.activity.0,
                "waiting": self.activity.1,
            }),
        })
    }

    /// The turn the harness began itself that works on a thread, if one does.
    pub(super) fn harness_turn(&self, thread_id: &str) -> Option<u64> {
        self.working_turns
            .get(thread_id)
            .filter(|active| matches!(active.dispatch, TurnDispatch::HarnessStarted { .. }))
            .map(|active| active.turn)
    }

    /// The turn the harness began on a thread, when a message may take it
    /// over: not one the person asked to stop, whose Stop must go through, and
    /// not one running on a pre-move session awaiting detach.
    pub(super) fn harness_turn_to_take_over(&self, thread_id: &str) -> Option<u64> {
        if self.pending_session_resets.contains_key(thread_id) {
            return None;
        }
        self.harness_turn(thread_id).filter(|_| {
            self.working_turns
                .get(thread_id)
                .is_some_and(|t| t.stop_asked.is_none())
        })
    }

    /// Something that held a turn the harness began has let it go: a
    /// subagent or a request of its thread ended. The quiet it waits for
    /// counts from now, so the harness has time to answer.
    /// After a Stop, what ends is the Stop going through, not the harness
    /// going on: the clock is left as it was.
    pub(super) fn heard_from(&mut self, thread_id: &str) {
        if let Some(active) = self.working_turns.get_mut(thread_id)
            && active.stop_asked.is_none()
            && let TurnDispatch::HarnessStarted { last_heard, .. } = &mut active.dispatch
        {
            *last_heard = Instant::now();
        }
    }

    /// A turn the harness began is not quiet while an act of it works.
    pub(super) fn note_harness_act(&mut self, thread_id: &str, turn: u64, act_id: &str, state: &str) {
        if let Some(active) = self.working_turns.get_mut(thread_id)
            && active.turn == turn
            && let TurnDispatch::HarnessStarted { open_acts, .. } = &mut active.dispatch
        {
            if matches!(state, "pending" | "working") {
                open_acts.insert(act_id.to_string());
            } else {
                open_acts.remove(act_id);
            }
        }
    }

    /// When a turn the harness began may be taken as done: it has been quiet
    /// for `wake_quiet`, and none of its acts works, no request of its thread
    /// waits, and no subagent of its thread works. `None` while one of those
    /// still holds it.
    pub(super) fn harness_turn_quiet_in(
        &self,
        thread_id: &str,
        active: &WorkingTurn,
        wake_quiet: Duration,
    ) -> Option<Duration> {
        let TurnDispatch::HarnessStarted {
            last_heard, open_acts, ..
        } = &active.dispatch
        else {
            return None;
        };
        if active.stop_asked.is_some()
            || !open_acts.is_empty()
            || self.has_waiting_request(thread_id)
            || self.has_working_subagent(thread_id)
        {
            return None;
        }
        Some(wake_quiet.saturating_sub(last_heard.elapsed()))
    }
}

impl Service {
    /// Whether Lever is still setting a thread's session to what the thread
    /// asks: until it has, what the harness says the session is at is not
    /// the thread's.
    pub(super) fn settling(&self, thread_id: &str) -> bool {
        self.turns.working_turns.get(thread_id).is_some_and(|active| {
            !matches!(
                active.dispatch,
                TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
            )
        }) || self.catalog.has_pending_set_model(thread_id)
            || self.catalog.has_mode_in_flight(thread_id)
    }

    /// Whether a thread is busy: a turn works on it, or the harness has yet
    /// to answer a change Lever asked of its session. A subagent that works
    /// on does not make it busy: the person may send a message, or change
    /// the Model, mode, or effort, as the harness takes each in the session
    /// its subagents came from. A turn the harness began itself is taken over
    /// by the next message.
    pub(super) fn thread_busy(&self, thread_id: &str) -> bool {
        self.turns.working_turns.contains_key(thread_id) || self.session_change_pending(thread_id)
    }

    /// Whether the harness has yet to answer a change Lever asked of a
    /// thread's session, or the thread is being deleted or waiting on
    /// outliving subagents/requests/steers before detaching a pre-move session.
    pub(super) fn session_change_pending(&self, thread_id: &str) -> bool {
        self.turns.deleting(thread_id)
            || self.catalog.has_pending_set_model(thread_id)
            || self.catalog.has_mode_in_flight(thread_id)
            || self.discovery.is_loading_history(thread_id)
            || (!self.turns.working_turns.contains_key(thread_id)
                && self.turns.pending_session_resets.contains_key(thread_id)
                && self.turns.has_live_session_work(thread_id))
    }

    /// Ends a turn the harness began as done: it went quiet, or the person's
    /// message takes it over.
    pub(super) fn end_harness_turn(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.withdraw_waiting_shares(
            |w| w.thread_id == thread_id && w.turn == turn,
            "The turn ended before the share request was answered.",
        );
        self.cancel_terminal_reads(
            |r| r.thread_id == thread_id && r.turn == turn,
            "The turn ended before the terminal read finished.",
            true,
        );
        self.captures
            .cancel_for_turn(thread_id, Some(turn), "The turn ended before the capture finished.");
        let cancelled_actions =
            self.pending_actions
                .cancel_for_turn(thread_id, Some(turn), "The turn ended before the action finished.");
        self.pending_peer_replies.extend(cancelled_actions);
        let unsaved = self
            .turns
            .working_turns
            .remove(thread_id)
            .is_some_and(|active| active.unsaved);
        if unsaved {
            broadcasts.extend(self.end_turn(thread_id, turn, "failed", Some(UNSAVED_MESSAGE), log));
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: json!({ "event": "failed", "thread": thread_id, "turn": turn, "message": UNSAVED_MESSAGE }),
            });
            return broadcasts;
        }
        broadcasts.extend(self.end_turn(thread_id, turn, "done", None, log));
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: json!({ "event": "done", "thread": thread_id, "turn": turn }),
        });
        broadcasts
    }

    /// A thread's harness did not end a turn it was asked to stop. The turn
    /// ends as stopped, and that thread's harness ends with every process in
    /// its group, leaving other threads running.
    pub(super) fn force_stop(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Effects {
        self.turns.working_turns.remove(thread_id);
        let mut effects = Effects::default();
        effects
            .broadcasts
            .extend(self.end_turn(thread_id, turn, "stopped", None, log));
        effects.broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: json!({ "event": "stopped", "thread": thread_id, "turn": turn }),
        });
        effects.extend(self.kill_harness_slot(
            &HarnessKey::Thread(thread_id.to_string()),
            "it did not stop a turn when asked",
            log,
        ));
        effects
    }

    pub(super) fn handle_stop_all(&mut self, log: &mut Log) -> RequestOutcome {
        let mut threads: Vec<String> = self
            .turns
            .working_turns
            .keys()
            .cloned()
            .chain(self.turns.working_subagents.values().map(|s| s.thread_id.clone()))
            .chain(self.turns.waiting.values().map(|w| w.thread_id.clone()))
            .chain(self.turns.waiting_shares.values().map(|w| w.thread_id.clone()))
            .chain(
                self.terminal_reads
                    .active
                    .iter()
                    .filter(|a| !a.abandoned)
                    .map(|a| a.req.thread_id.clone()),
            )
            .chain(self.terminal_reads.queued.iter().map(|q| q.thread_id.clone()))
            .chain(self.captures.pending_thread_ids())
            .chain(self.waits.active_thread_ids())
            .chain(self.turns.drain_wanted.iter().cloned())
            .chain(self.turns.queued_shares.values().map(|s| s.thread_id.clone()))
            .chain(self.turns.pending_steers.iter().map(|s| s.thread_id.clone()))
            .chain(self.discovery.pending_sends.iter().map(|s| s.thread_id.clone()))
            .chain(self.root_ask_thread_ids())
            .chain(self.pending_actions.active_thread_ids())
            .collect();
        threads.sort();
        threads.dedup();
        let mut broadcasts = Vec::new();
        for tid in &threads {
            broadcasts.extend(self.stop_thread(tid, None, log));
        }
        // The global Stop holds every thread's waits, working or not (ADR 0058).
        broadcasts.extend(self.hold_waits_for_stop(None, log));
        RequestOutcome {
            reply: Some(json!({ "reply": "ok", "stopped": threads })),
            subscribe: None,
            broadcasts,
        }
    }

    pub(super) fn handle_stop(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(thread_id) = value.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string thread field.");
        };
        let requested_turn = match value.get("turn") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64() {
                Some(t) => Some(t),
                None => return error_outcome("invalid-request", "Expected turn to be a number or null."),
            },
        };

        // Skip SQLite lookup when the thread has live work so Stop succeeds even on DB error.
        let live = self.turns.working_turns.contains_key(thread_id)
            || self.turns.has_working_subagent(thread_id)
            || self.turns.has_waiting_request(thread_id)
            || self.terminal_reads.has_work_for_thread(thread_id)
            || self.captures.has_work_for_thread(thread_id)
            || self.waits.has_work_for_thread(thread_id)
            || self.has_root_ask(thread_id)
            || self.pending_actions.has_work_for_thread(thread_id);
        if !live {
            match self.store.thread_meta(thread_id) {
                Ok(None) => return error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
                Err(err) => return error_outcome("storage-error", &err),
                Ok(Some(_)) => {}
            }
        }

        let broadcasts = self.stop_thread(thread_id, requested_turn, log);
        RequestOutcome {
            reply: Some(json!({ "reply": "ok" })),
            subscribe: None,
            broadcasts,
        }
    }

    fn stop_thread(&mut self, thread_id: &str, requested_turn: Option<u64>, log: &mut Log) -> Vec<Broadcast> {
        // Withdraw matching requests unconditionally since harnesses can emit requests after turn end.
        let mut broadcasts = self.withdraw_requests(
            |w| w.thread_id == thread_id && requested_turn.is_none_or(|t| w.turn == t),
            log,
        );
        broadcasts.extend(self.withdraw_waiting_shares(
            |w| w.thread_id == thread_id && requested_turn.is_none_or(|t| w.turn == t),
            "This turn was stopped.",
        ));
        self.cancel_terminal_reads(
            |r| r.thread_id == thread_id && requested_turn.is_none_or(|t| r.turn == t),
            "This turn was stopped.",
            true,
        );
        broadcasts.extend(self.cancel_waits(
            |tid, t, _| tid == thread_id && requested_turn.is_none_or(|rt| t == rt),
            "This turn was stopped.",
            true,
        ));
        self.captures
            .cancel_for_stop(thread_id, requested_turn, "This turn was stopped.");
        // Withdraw all pending root asks for the thread across turns on Stop (ADR 0054).
        self.withdraw_root_asks(thread_id, "The person stopped the thread.", log);
        let cancelled_actions =
            self.pending_actions
                .cancel_for_turn(thread_id, requested_turn, "This turn was stopped.");
        self.pending_peer_replies.extend(cancelled_actions);

        broadcasts.extend(self.drop_queued(thread_id, None, log));
        broadcasts.extend(self.hold_waits_for_stop(Some(thread_id), log));
        for pending in &mut self.turns.pending_steers {
            if pending.thread_id == thread_id {
                pending.stopped = true;
            }
        }
        self.discovery.mark_pending_sends_stopped(thread_id);

        let now = Instant::now();
        let mut child_sessions_to_cancel = Vec::new();
        for sub in self.turns.working_subagents.values_mut() {
            if sub.thread_id == thread_id && requested_turn.is_none_or(|t| sub.turn == t) {
                if sub.stop_asked.is_none() {
                    sub.stop_asked = Some(now);
                }
                child_sessions_to_cancel.push(sub.harness_session_id.clone());
            }
        }
        // Hold against post-Stop harness turns (e.g. OpenCode replying to stopped subagents) until user sends next message.
        let leaves_nothing =
            self.turns
                .working_subagents
                .values()
                .all(|s| s.thread_id != thread_id || s.stop_asked.is_some())
                && self.turns.working_turns.get(thread_id).is_none_or(|active| {
                    active.stop_asked.is_some() || requested_turn.is_none_or(|t| active.turn == t)
                });
        if leaves_nothing {
            self.turns.held_stops.insert(thread_id.to_string());
        }
        let has_working_turn = self.turns.working_turns.contains_key(thread_id);
        if !child_sessions_to_cancel.is_empty()
            && let Some(harness) = self.thread_harness_mut(thread_id)
        {
            for child_sid in child_sessions_to_cancel {
                harness.cancel_session(&child_sid);
            }
            if !has_working_turn && let Some(parent_sid) = harness.session_for_thread(thread_id).map(str::to_string) {
                harness.cancel_session(&parent_sid);
            }
        }

        let Some(active) = self.turns.working_turns.get_mut(thread_id) else {
            return broadcasts;
        };
        if let Some(t) = requested_turn
            && active.turn != t
        {
            return broadcasts;
        }

        let ended = match &active.dispatch {
            // HarnessStarted turns share cancel_session + stop_timeout handling since they have no Lever prompt.
            TurnDispatch::PromptInFlight { session_id } | TurnDispatch::HarnessStarted { session_id, .. } => {
                let sid = session_id.clone();
                if active.stop_asked.is_none() {
                    active.stop_asked = Some(Instant::now());
                }
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.cancel_session(&sid);
                }
                Vec::new()
            }
            TurnDispatch::WaitingForMode | TurnDispatch::WaitingForEffort => {
                // End unprompted turn now, but track modes_in_flight so the thread stays busy until the mode/effort RPC settles.
                let turn = active.turn;
                self.turns.working_turns.remove(thread_id);
                self.catalog
                    .modes_in_flight
                    .push((thread_id.to_string(), Instant::now()));
                let mut ended = self.end_turn(thread_id, turn, "stopped", None, log);
                self.refresh_idle_timers();
                ended.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: json!({ "event": "stopped", "thread": thread_id, "turn": turn }),
                });
                ended
            }
            TurnDispatch::WaitingForInit
            | TurnDispatch::WaitingForSession
            | TurnDispatch::WaitingForModel
            | TurnDispatch::WaitingForSubagentAnswer => {
                let waiting_for_model = matches!(active.dispatch, TurnDispatch::WaitingForModel);
                let desired_model = active.desired_model.clone().unwrap_or_default();
                let turn = active.turn;
                self.turns.working_turns.remove(thread_id);
                if waiting_for_model {
                    // Keep the thread locked via pending_set_models until the in-flight set_config_option RPC settles.
                    let instance_id = self
                        .slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
                        .unwrap_or_default();
                    self.catalog.pending_set_models.push(PendingSetModel {
                        peer_id: None,
                        instance_id,
                        thread_id: thread_id.to_string(),
                        model: desired_model,
                        in_flight_on_session: true,
                    });
                }
                let mut ended = self.end_turn(thread_id, turn, "stopped", None, log);
                self.refresh_idle_timers();
                ended.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: json!({
                        "event": "stopped",
                        "thread": thread_id,
                        "turn": turn,
                    }),
                });
                ended
            }
        };
        broadcasts.extend(ended);
        broadcasts
    }

    pub(super) fn dispatch_turn(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        if self.turns.pending_session_resets.contains_key(thread_id) {
            let blocked = self.turns.has_working_subagent(thread_id)
                || self.turns.has_waiting_request(thread_id)
                || self.turns.has_pending_steer(thread_id);
            debug_assert!(
                !blocked,
                "dispatch_turn reached with live work still holding pre-move session on {thread_id}"
            );
            if !blocked {
                let retired_turn = self.turns.pending_session_resets.remove(thread_id).flatten();
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.detach_session(thread_id, retired_turn);
                }
                self.turns.forget_desktop_context(thread_id);
                self.drop_thread_capture_sessions(thread_id);
                self.mcp.forget_thread(thread_id);
            }
        }
        let has_session = self
            .thread_harness(thread_id)
            .and_then(|h| h.session_for_thread(thread_id))
            .is_some();
        if has_session {
            let Some(session_id) = self
                .thread_harness(thread_id)
                .and_then(|h| h.session_for_thread(thread_id))
                .map(str::to_string)
            else {
                return Vec::new();
            };
            let current_model = self
                .thread_harness(thread_id)
                .and_then(|h| h.session_current_model(&session_id))
                .map(str::to_string);
            let change = self.turns.working_turns.get(thread_id).and_then(|active| {
                let model = active.desired_model.as_ref()?;
                (current_model.as_deref() != Some(model.as_str())).then(|| (active.turn, model.clone()))
            });
            if let Some((turn, model)) = change {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.set_session_model(thread_id, Some(turn), &session_id, &model);
                }
                if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
                    active.dispatch = TurnDispatch::WaitingForModel;
                }
                Vec::new()
            } else {
                self.continue_turn(thread_id, log)
            }
        } else {
            let mcp_servers = self.mcp_servers_for_thread(thread_id);
            let (turn, cwd, existing_session_id) = {
                let Some(active) = self.turns.working_turns.get(thread_id) else {
                    return Vec::new();
                };
                (active.turn, active.cwd.clone(), active.existing_session_id.clone())
            };
            let slot_instance = self
                .slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
                .unwrap_or_else(|| crate::settings::OPENCODE_INSTANCE_ID.to_string());
            let effective_existing = match existing_session_id.as_deref() {
                Some(sid)
                    if !sid.is_empty() && self.session_owned_or_loading_elsewhere(&slot_instance, thread_id, sid) =>
                {
                    Some("")
                }
                other => other,
            };
            let tool_ids = self.store.harness_call_ids(thread_id).ok();
            let sub_ids = self.store.subagent_harness_session_ids(thread_id).ok();
            let Some(harness) = self.thread_harness_mut(thread_id) else {
                return Vec::new();
            };
            // Re-seed historical act/subagent IDs so a restarted harness's references resolve cleanly.
            if let Some(ids) = tool_ids {
                harness.remember_tool_ids(thread_id, ids);
            }
            if let Some(ids) = sub_ids {
                harness.remember_subagent_ids(thread_id, ids);
            }
            if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForSession;
            }
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.ensure_session(thread_id, turn, &cwd, effective_existing, &mcp_servers);
            }
            self.sync_fallback_pid(&HarnessKey::Thread(thread_id.to_string()));
            Vec::new()
        }
    }

    /// A turn whose session has its Model: the session is set to the
    /// thread's mode, when the harness has modes and it is in another, and
    /// then the prompt is sent.
    pub(super) fn continue_turn(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        let holds_prompt = self.holds_prompt_during_subagent_request(thread_id);
        let has_subagent_wait = self.turns.has_waiting_subagent_request(thread_id);
        let in_batch = self.in_harness_batch;
        let Some(session_id) = self
            .thread_harness(thread_id)
            .and_then(|h| h.session_for_thread(thread_id))
            .map(str::to_string)
        else {
            return Vec::new();
        };
        let (
            turn,
            from_surface,
            message,
            handoff_prompt,
            share_prompt,
            share_images,
            share_audits,
            desired_effort,
            mode,
        ) = {
            let Some(active) = self.turns.working_turns.get(thread_id) else {
                return Vec::new();
            };
            (
                active.turn,
                active.from_surface,
                active.message.clone(),
                active.handoff_prompt.clone(),
                active.share_prompt.clone(),
                active.share_images.clone(),
                active.share_audits.clone(),
                active.desired_effort.clone(),
                active.mode.clone(),
            )
        };
        let effort = desired_effort.as_deref().filter(|wanted| {
            self.thread_harness(thread_id)
                .and_then(|h| h.session_effort(&session_id))
                .is_some_and(|selector| selector.offers(wanted) && selector.current != *wanted)
        });
        if let Some(effort) = effort {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.set_session_effort(thread_id, turn, &session_id, effort);
            }
            if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForEffort;
            }
            return Vec::new();
        }
        let needs_mode = self.thread_harness(thread_id).is_some_and(|h| {
            h.capabilities().supports_modes && h.session_current_mode(&session_id) != Some(mode.as_str())
        });
        if needs_mode {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.set_session_mode(thread_id, Some(turn), &session_id, &mode);
            }
            if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForMode;
            }
            return Vec::new();
        }
        if holds_prompt && (in_batch || has_subagent_wait) {
            // Defer prompt during a harness batch (or active subagent wait) until send_held_prompts after the batch.
            if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForSubagentAnswer;
            }
            return Vec::new();
        }

        self.catalog.pending_effort_threads.remove(thread_id);
        // Bounded by fulcrum::SNAPSHOT_TIMEOUT (1 s) so a stalled Fulcrum cannot block harness dispatch.
        let ambient = self.ambient_desktop_context(!from_surface, thread_id, Some(&session_id));
        let mut share_audits = share_audits;
        let (resolved_images, image_fallback_blocks) =
            self.resolve_share_images(thread_id, share_images, &mut share_audits);
        let mut context_parts = Vec::new();
        if let Some(handoff) = &handoff_prompt {
            context_parts.push(handoff.as_str());
        }
        if let Some(ctx) = &ambient.prompt {
            context_parts.push(ctx.as_str());
        }
        if let Some(shared) = &share_prompt {
            context_parts.push(shared.as_str());
        }
        for block in &image_fallback_blocks {
            context_parts.push(block.as_str());
        }
        let combined_context = (!context_parts.is_empty()).then(|| context_parts.join("\n\n"));
        // Prime window-event baseline before send_prompt so early turn windows are not absorbed into a late snapshot.
        self.prime_turn_waits(thread_id);
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.send_prompt(
                thread_id,
                turn,
                &session_id,
                combined_context.as_deref(),
                &resolved_images,
                &message,
            );
        }
        if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
            active.dispatch = TurnDispatch::PromptInFlight {
                session_id: session_id.clone(),
            };
            active.share_prompt = None;
            active.share_images.clear();
        }
        if let Some((seq, snapshot)) = ambient.snapshot {
            self.turns
                .remember_desktop_context(thread_id, &session_id, seq, snapshot);
        }
        let mut broadcasts = Vec::new();
        if let Some(record) = ambient.record {
            if let Err(err) = self.store.set_turn_context(thread_id, turn, &record.to_string()) {
                self.could_not_save(thread_id, &err, log);
            }
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: json!({
                    "event": "turn-context",
                    "thread": thread_id,
                    "turn": turn,
                    "context": record,
                }),
            });
        }
        if !share_audits.is_empty() {
            if let Ok(encoded) = serde_json::to_string(&share_audits)
                && let Err(err) = self.store.set_turn_shares(thread_id, turn, &encoded)
            {
                self.could_not_save(thread_id, &err, log);
            }
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: turn_shares_event_json(thread_id, turn, &share_audits),
            });
        }
        broadcasts
    }

    /// Fails the working turn of a thread. A failure that comes for a turn
    /// that has ended already, or for one before the turn now working,
    /// changes nothing: that turn's end is in the record.
    pub(super) fn fail_turn(&mut self, thread_id: &str, turn: u64, message: &str, log: &mut Log) -> Vec<Broadcast> {
        if self
            .turns
            .working_turns
            .get(thread_id)
            .is_none_or(|active| active.turn != turn)
        {
            return Vec::new();
        }
        let mut broadcasts = self.withdraw_waiting_shares(
            |w| w.thread_id == thread_id && w.turn == turn,
            "The turn failed before the share request was answered.",
        );
        self.cancel_terminal_reads(
            |r| r.thread_id == thread_id && r.turn == turn,
            "The turn failed before the terminal read finished.",
            true,
        );
        self.captures
            .cancel_for_turn(thread_id, Some(turn), "The turn failed before the capture finished.");
        let cancelled_actions =
            self.pending_actions
                .cancel_for_turn(thread_id, Some(turn), "The turn failed before the action finished.");
        self.pending_peer_replies.extend(cancelled_actions);
        self.turns.working_turns.remove(thread_id);
        self.turns.forget_desktop_context(thread_id);
        self.drop_thread_capture_sessions(thread_id);
        broadcasts.extend(self.end_turn(thread_id, turn, "failed", Some(message), log));
        self.refresh_idle_timers();
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: json!({
                "event": "failed",
                "thread": thread_id,
                "turn": turn,
                "message": message,
            }),
        });
        broadcasts
    }

    /// Records how a turn ended. An end the database does not take is kept
    /// and tried again on each wake, so the thread is not left working in the
    /// record after its turn is over. Returns any flushed streaming text
    /// broadcasts that must precede the terminal turn event.
    pub(super) fn end_turn(
        &mut self,
        thread_id: &str,
        turn: u64,
        state: &'static str,
        error: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        if let Some(mut redactor) = self
            .turns
            .text_redactors
            .remove(&(thread_id.to_string(), String::new()))
        {
            let tail = redactor.flush();
            if !tail.is_empty() {
                match self.store.append_answer(thread_id, turn, &tail, unix_now()) {
                    Err(err) => store_failed(log, &err),
                    Ok(lead) => broadcasts.push(Broadcast {
                        thread_id: thread_id.to_string(),
                        message: json!({
                            "event": "text",
                            "thread": thread_id,
                            "turn": turn,
                            "text": format!("{lead}{tail}"),
                        }),
                    }),
                }
            }
        }
        // Flush redactors for non-working subagents so finished entries do not linger in memory.
        let orphan_subs: Vec<String> = self
            .turns
            .text_redactors
            .keys()
            .filter_map(|(tid, stream)| {
                if tid != thread_id || stream.is_empty() {
                    return None;
                }
                let (sub_id, _) = stream.split_once(':')?;
                (!self.turns.working_subagents.contains_key(sub_id)).then(|| sub_id.to_string())
            })
            .collect();
        for sub_id in orphan_subs {
            broadcasts.extend(self.flush_subagent_redactors(thread_id, turn, &sub_id, None, log));
        }
        // Clear unconsumed share audits at turn end (keeping share_act_calls for late updates) so future turns do not leak withholding.
        self.turns.clear_pending_share_audits_for_thread(thread_id);
        self.end_turn_in_fulcrum(thread_id);
        // Drain queued messages only after done/failed turns; stopped/interrupted turns wait for the user.
        if matches!(state, "done" | "failed") && self.has_queued(thread_id) {
            self.turns.drain_wanted.insert(thread_id.to_string());
        }
        if let Err(err) = self.store.finish_turn(thread_id, turn, state, error, unix_now()) {
            store_failed(log, &err);
            self.journal.push_turn_ending(thread_id, turn, state, error);
        }
        broadcasts
    }

    /// Sends the prompts that waited on a subagent's request, once no
    /// subagent of their thread asks.
    pub(super) fn send_held_prompts(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let ready: Vec<String> = self
            .turns
            .working_turns
            .iter()
            .filter(|(tid, active)| {
                matches!(active.dispatch, TurnDispatch::WaitingForSubagentAnswer)
                    && (!self.holds_prompt_during_subagent_request(tid)
                        || !self.turns.has_waiting_subagent_request(tid))
            })
            .map(|(tid, _)| tid.clone())
            .collect();
        let mut broadcasts = Vec::new();
        for thread_id in ready {
            broadcasts.extend(self.continue_turn(&thread_id, log));
        }
        broadcasts
    }

    pub(super) fn save_endings(&mut self) {
        self.journal.flush(&self.store);
    }

    /// The database did not take something of a thread. The log says so, and
    /// the turn the thread is working on ends as failed, not as done.
    pub(super) fn could_not_save(&mut self, thread_id: &str, err: &str, log: &mut Log) {
        store_failed(log, err);
        if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
            active.unsaved = true;
        }
    }

    /// Keeps a note on a thread's newest turn and tells who is watching.
    pub(super) fn record_note(
        &mut self,
        thread_id: &str,
        raw_json: &str,
        plain_text: &str,
        after_turn: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(turn) = self.turn_for_update(thread_id) else {
            return Vec::new();
        };
        let note = match self
            .store
            .insert_note(thread_id, turn, raw_json, plain_text, after_turn, unix_now())
        {
            Ok(note) => note,
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                return Vec::new();
            }
        };
        vec![Broadcast {
            thread_id: thread_id.to_string(),
            message: json!({
                "event": "note",
                "thread": thread_id,
                "turn": turn,
                "note": note.id,
                "text": note.text,
            }),
        }]
    }

    /// The turn that what a thread's own session says goes to. A thread whose
    /// subagents ran in this harness and that has no turn working is woken
    /// by it, when `opens`: the harness began a turn of its own, as OpenCode
    /// does when a subagent reports back. That turn is the thread's newest
    /// when the harness began the newest and Lever ended it as quiet;
    /// otherwise it is a new one. Each heard from keeps its turn working.
    pub(super) fn turn_for_session_update(
        &mut self,
        thread_id: &str,
        opens: bool,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<u64> {
        // If harness starts speaking before a subagent-held prompt dispatches (without prior speech), fail unsent turn so it becomes its own turn.
        if opens
            && self.turns.subagent_threads.contains(thread_id)
            && self.subagent_request_holds_prompt(thread_id)
            && let Some(active) = self.turns.working_turns.get(thread_id)
            && !active.heard_before_prompt
            && !matches!(
                active.dispatch,
                TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
            )
        {
            let turn = active.turn;
            let active = self.turns.working_turns.remove(thread_id)?;
            // Hold the thread via modes_in_flight/pending_set_models until in-flight session config RPCs settle.
            match active.dispatch {
                TurnDispatch::WaitingForMode | TurnDispatch::WaitingForEffort => {
                    self.catalog
                        .modes_in_flight
                        .push((thread_id.to_string(), Instant::now()));
                }
                TurnDispatch::WaitingForModel => {
                    let instance_id = self
                        .slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
                        .unwrap_or_default();
                    self.catalog.pending_set_models.push(PendingSetModel {
                        peer_id: None,
                        instance_id,
                        thread_id: thread_id.to_string(),
                        model: active.desired_model.clone().unwrap_or_default(),
                        in_flight_on_session: true,
                    });
                }
                _ => {}
            }
            broadcasts.extend(self.end_turn(thread_id, turn, "failed", Some(NOT_SENT_MESSAGE), log));
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: json!({ "event": "failed", "thread": thread_id, "turn": turn, "message": NOT_SENT_MESSAGE }),
            });
        }
        if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
            // Mark pre-prompt harness output so a later subagent wait cannot drop this taken-over turn as unsent.
            if opens
                && !matches!(
                    active.dispatch,
                    TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
                )
            {
                active.heard_before_prompt = true;
            }
            // Ignore non-opening updates (e.g., closing acts) after Stop so quiet stop timers still fire.
            let goes_on = opens || active.stop_asked.is_none();
            if let TurnDispatch::HarnessStarted { last_heard, .. } = &mut active.dispatch
                && goes_on
            {
                *last_heard = Instant::now();
            }
            return Some(active.turn);
        }
        let session_id = self
            .thread_harness(thread_id)
            .and_then(|h| h.session_for_thread(thread_id))
            .map(str::to_string);
        let settled = !self.turns.deleting(thread_id) && !self.journal.has_unsaved_turn_ending(thread_id);
        // Kill the harness under a held Stop when an unsaved ending prevents opening a turn to stop it with.
        if opens && self.turns.held_stops.contains(thread_id) && self.journal.has_unsaved_turn_ending(thread_id) {
            self.request_kill_for_thread(
                thread_id,
                "it went on under a Stop while Lever could not record a turn for it",
            );
            return None;
        }
        let (true, Some(session_id)) = (
            opens && settled && self.turns.subagent_threads.contains(thread_id),
            session_id,
        ) else {
            return self.turn_for_update(thread_id);
        };
        let meta = match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return None,
            Err(err) => {
                store_failed(log, &err);
                if self.turns.held_stops.contains(thread_id) {
                    self.request_kill_for_thread(
                        thread_id,
                        "it went on under a Stop, and Lever could not read its thread",
                    );
                    return None;
                }
                return self.turn_for_update(thread_id);
            }
        };
        let now = unix_now();
        // Do not reopen a prior done turn when a held Stop catches new harness work; start a separate turn.
        let held = self.turns.held_stops.contains(thread_id);
        let reopened = match self.store.latest_turn(thread_id) {
            Ok(Some((turn, state, true))) if state == "done" && !held => {
                match self.store.reopen_harness_turn(thread_id, turn, now) {
                    Ok(true) => Some(turn),
                    Ok(false) => None,
                    Err(err) => {
                        store_failed(log, &err);
                        None
                    }
                }
            }
            _ => None,
        };
        let turn = match reopened {
            Some(turn) => turn,
            None => match self.store.begin_harness_turn(thread_id, now) {
                Ok(turn) => turn,
                Err(err) => {
                    store_failed(log, &err);
                    // Under a held Stop, kill the harness if begin_harness_turn fails since there is no turn to stop.
                    if held {
                        self.request_kill_for_thread(
                            thread_id,
                            "it went on under a Stop, and Lever could not record a turn for it",
                        );
                        return None;
                    }
                    return self.turn_for_update(thread_id);
                }
            },
        };
        self.clear_idle_since(&HarnessKey::Thread(thread_id.to_string()));
        if let Some(slot) = self.turns.pending_session_resets.get_mut(thread_id) {
            *slot = Some(turn);
        }
        if held && let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.cancel_session(&session_id);
        }
        self.turns.working_turns.insert(
            thread_id.to_string(),
            WorkingTurn {
                turn,
                message: String::new(),
                from_surface: false,
                handoff_prompt: None,
                handoff_pending: false,
                share_prompt: None,
                share_images: Vec::new(),
                share_audits: Vec::new(),
                cwd: meta.cwd,
                existing_session_id: meta.harness_session_id,
                desired_model: None,
                desired_effort: None,
                mode: meta.mode,
                dispatch: TurnDispatch::HarnessStarted {
                    session_id,
                    last_heard: Instant::now(),
                    open_acts: HashSet::new(),
                },
                unsaved: false,
                // Stamp stop_asked after last_heard so a quiet turn caught by held_stops stops cleanly without killing the harness.
                stop_asked: held.then(Instant::now),
                heard_before_prompt: false,
            },
        );
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: json!({
                "event": "message",
                "thread": thread_id,
                "turn": turn,
                "text": "",
                "origin": "harness",
            }),
        });
        Some(turn)
    }

    pub(super) fn turn_for_update(&self, thread_id: &str) -> Option<u64> {
        if let Some(active) = self.turns.working_turns.get(thread_id) {
            return Some(active.turn);
        }
        self.store
            .thread_meta(thread_id)
            .ok()
            .flatten()
            .and_then(|m| m.latest_turn)
    }
}
