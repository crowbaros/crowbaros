//! What the shares part keeps in memory: the Share cards that wait, what
//! each thread was shown and its audit, turn-wide payload fingerprinting,
//! and FIPS 180-4 SHA-256.

use super::coords::CaptureCoords;
use super::share_audit_state::{
    ActCapture, CaptureId, PendingShareAudit, ShareActState, ShareAuditMatch, TakenAudit, Waits,
};
use super::shared_pictures::SharedPictures;
use super::shares::{AttachedSharePayload, ShareActFields, ShareActTarget, WaitingShare, normalize_window_id};
use crate::fulcrum::{self, CapturePayload};
use crowbar_protocol::lever::{
    ActState, SHARE_KIND_CLIPBOARD, SHARE_KIND_DISPLAY, SHARE_KIND_SELECTION, SHARE_KIND_WINDOW, ShareAudit,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque, hash_map};
use std::time::Duration;

fn static_share_kind(kind: &str) -> &'static str {
    match kind {
        SHARE_KIND_SELECTION => SHARE_KIND_SELECTION,
        SHARE_KIND_WINDOW => SHARE_KIND_WINDOW,
        SHARE_KIND_DISPLAY => SHARE_KIND_DISPLAY,
        "terminal" => "terminal",
        _ => SHARE_KIND_CLIPBOARD,
    }
}

/// What the shares part keeps of the cards that wait on the person and of
/// what each thread was shown.
#[derive(Default)]
pub(super) struct ShareLedger {
    /// Inline Share requests pausing MCP `read_clipboard`/`read_selection` calls.
    waiting_shares: HashMap<String, WaitingShare>,
    /// In-memory explicit Share payloads attached at send time to queued
    /// messages (keyed by queued ID). Never persisted to SQLite; cleared on
    /// drain, unqueue, drop, stop, archive, delete, or Lever restart.
    queued_shares: HashMap<String, AttachedSharePayload>,
    /// Maps a newly created `thread_id` to its `"pending:..."` Fulcrum share
    /// key until the shell finishes `bind_share` (or the thread ends).
    pending_share_aliases: HashMap<String, String>,
    /// Lightweight audit records of recent MCP share reads keyed by
    /// `(thread_id, kind)` so completed act rows show audit metadata without
    /// ever storing raw clipboard text in SQLite.
    share_audits: HashMap<(String, String), VecDeque<PendingShareAudit>>,
    /// Maps `(thread_id, scope_id, harness_call_id)` to Share classification
    /// (`scope_id` is `""` for root acts and the subagent ID for child acts),
    /// so late `ToolCallUpdate`s never leak raw output, wipe saved audits, or
    /// collide between root and subagent call IDs.
    share_act_calls: HashMap<(String, String, String), ShareActState>,
    /// Acts already seen with a concrete non-share title while no share audit
    /// was pending (keyed by `(thread_id, scope_id, harness_call_id)` -> `turn`),
    /// so follow-up `title: None` updates on unrelated acts keep their detail
    /// even if a share read runs concurrently.
    known_non_share_acts: HashMap<(String, String, String), u64>,
    /// Bounded in-memory fingerprints of all MCP Share payloads returned during
    /// the current turn on each thread (cleared on `end_turn` and archive/delete),
    /// so even after queued audits are consumed, raw clipboard/selection text
    /// from the same turn cannot leak into SQLite under an arbitrary title.
    turn_share_fingerprints: HashMap<String, Vec<(&'static str, String)>>,
    attached_text: HashMap<String, Vec<String>>,
    /// Last capture dimensions per `(thread_id, canonical_window_id)` for
    /// mapping capture pixel coordinates to window-local logical coordinates.
    last_window_captures: HashMap<(String, String), CaptureCoords>,
    /// Threads whose active turn came from the Agent's surface or interacted
    /// with Fulcrum shares/input and therefore must send `end_turn` to Fulcrum
    /// when the turn finishes (keeping pure terminal turns pull-only).
    fulcrum_turn_active: HashSet<String>,
    /// Harness `(thread_id, harness_call_id)` pairs for Crowbar input MCP tool
    /// calls whose duplicate ACP `ToolCall`/`ToolCallUpdate` rows are suppressed
    /// because `handle_mcp_input_tool` already records the canonical `input` act.
    suppressed_input_act_calls: HashSet<(String, String)>,
    suppressed_image_acts: HashMap<(String, String, String), u64>,
    pictures: SharedPictures,
}

impl ShareLedger {
    pub(super) fn waiting_share(&self, request_id: &str) -> Option<&WaitingShare> {
        self.waiting_shares.get(request_id)
    }

    /// Every Share request that waits.
    pub(super) fn waiting_shares(&self) -> hash_map::Values<'_, String, WaitingShare> {
        self.waiting_shares.values()
    }

    /// Every Share request that waits, with Lever's ID for it.
    pub(super) fn waiting_shares_by_id(&self) -> hash_map::Iter<'_, String, WaitingShare> {
        self.waiting_shares.iter()
    }

    /// How long until the card that has waited longest, with no answer
    /// under way, has waited for `timeout`.
    pub(super) fn next_request_timeout(&self, timeout: Duration) -> Option<Duration> {
        self.waiting_shares
            .values()
            .filter(|w| !w.resolving)
            .map(|w| timeout.saturating_sub(w.created_at.elapsed()))
            .min()
    }

    pub(super) fn any_share_waits(&self) -> bool {
        !self.waiting_shares.is_empty()
    }

    /// Holds a card that waits for the person, under its own ID.
    pub(super) fn hold(&mut self, waiting: WaitingShare) {
        self.waiting_shares.insert(waiting.id.clone(), waiting);
    }

    /// Lets go of a card that waited, and gives it back.
    pub(super) fn take(&mut self, request_id: &str) -> Option<WaitingShare> {
        self.waiting_shares.remove(request_id)
    }

    /// The act a card's answer lets through is under way: the card takes
    /// no other answer unless that act does not find its share.
    pub(super) fn answer_under_way(&mut self, request_id: &str) {
        if let Some(waiting) = self.waiting_shares.get_mut(request_id) {
            waiting.resolving = true;
        }
    }

    /// The act a card's answer let through did not find its share: the card
    /// waits on, to be answered again.
    pub(super) fn answer_fell_through(&mut self, request_id: &str) -> Option<&str> {
        let waiting = self.waiting_shares.get_mut(request_id)?;
        waiting.resolving = false;
        Some(&waiting.thread_id)
    }

    /// Keeps the Share a queued message was sent with until the message goes.
    pub(super) fn keep_queued_share(
        &mut self,
        queued_id: String,
        share: AttachedSharePayload,
    ) -> Option<AttachedSharePayload> {
        self.queued_shares.insert(queued_id, share)
    }

    pub(super) fn take_queued_share(&mut self, queued_id: &str) -> Option<AttachedSharePayload> {
        self.queued_shares.remove(queued_id)
    }

    pub(super) fn queued_shares(&self) -> hash_map::Values<'_, String, AttachedSharePayload> {
        self.queued_shares.values()
    }

    /// Forgets the Shares of a thread's queued messages.
    pub(super) fn drop_queued_shares_of(&mut self, thread_id: &str) {
        self.queued_shares.retain(|_, payload| payload.thread_id != thread_id);
    }

    /// The pending Fulcrum share key a new thread's shares were granted
    /// under, until the shell binds them to the thread.
    pub(super) fn alias(&self, thread_id: &str) -> Option<String> {
        self.pending_share_aliases.get(thread_id).cloned()
    }

    pub(super) fn take_pending_share_alias(&mut self, thread_id: &str) -> Option<String> {
        self.pending_share_aliases.remove(thread_id)
    }

    /// Whether a thread already holds this pending share key.
    pub(super) fn share_alias_in_use(&self, alias: &str) -> bool {
        self.pending_share_aliases.values().any(|used| used == alias)
    }

    pub(super) fn share_act_call(&self, call_key: &(String, String, String)) -> Option<&ShareActState> {
        self.share_act_calls.get(call_key)
    }

    pub(super) fn forget_share_act_call(&mut self, call_key: &(String, String, String)) -> Option<ShareActState> {
        self.share_act_calls.remove(call_key)
    }

    /// What Lever knows of a Share tool's call, which is `state` when it
    /// knew nothing of the call.
    pub(super) fn share_act_call_or(
        &mut self,
        call_key: (String, String, String),
        state: ShareActState,
    ) -> &mut ShareActState {
        self.share_act_calls.entry(call_key).or_insert(state)
    }

    pub(super) fn is_known_non_share_act(&self, call_key: &(String, String, String)) -> bool {
        self.known_non_share_acts.contains_key(call_key)
    }

    /// The turn an act known to be no Share tool's was seen in.
    pub(super) fn non_share_act_turn(&self, call_key: &(String, String, String)) -> Option<&u64> {
        self.known_non_share_acts.get(call_key)
    }

    pub(super) fn note_non_share_act(&mut self, call_key: (String, String, String), turn: u64) -> Option<u64> {
        self.known_non_share_acts.insert(call_key, turn)
    }

    pub(super) fn forget_non_share_act(&mut self, call_key: &(String, String, String)) -> Option<u64> {
        self.known_non_share_acts.remove(call_key)
    }

    /// Notes that a thread's turn must tell Fulcrum when it ends.
    pub(super) fn turn_reached_fulcrum(&mut self, thread_id: &str) {
        self.fulcrum_turn_active.insert(thread_id.to_string());
    }

    /// Says whether a thread's turn must tell Fulcrum it ended, and forgets
    /// that it must.
    pub(super) fn end_fulcrum_turn(&mut self, thread_id: &str) -> bool {
        self.fulcrum_turn_active.remove(thread_id)
    }

    pub(super) fn suppress_image_act(&mut self, target: &ShareActTarget<'_>, image: bool) -> bool {
        if !image && self.suppressed_image_acts.is_empty() {
            return false;
        }
        let key = (
            target.thread_id.to_owned(),
            target.scope_id.to_owned(),
            target.harness_call_id.to_owned(),
        );
        if image {
            self.suppressed_image_acts.insert(key, target.turn);
            return true;
        }
        let Some(&turn) = self.suppressed_image_acts.get(&key) else {
            return false;
        };
        if target.is_new && turn != target.turn {
            self.suppressed_image_acts.remove(&key);
            return false;
        }
        true
    }

    /// Has the harness's own row for an input tool's call left out, since
    /// Lever records the act itself.
    pub(super) fn suppress_input_act(&mut self, call: (String, String)) -> bool {
        self.suppressed_input_act_calls.insert(call)
    }

    pub(super) fn input_act_suppressed(&self, call: &(String, String)) -> bool {
        self.suppressed_input_act_calls.contains(call)
    }

    pub(super) fn forget_suppressed_input_acts(&mut self, thread_id: &str) {
        self.suppressed_input_act_calls.retain(|(tid, _)| tid != thread_id);
    }

    /// Remembers the size of a window's capture, for the pointer tools.
    pub(super) fn captured(&mut self, thread_id: &str, window_id: &str, capture: &CapturePayload) {
        let norm = normalize_window_id(window_id);
        self.last_window_captures
            .insert((thread_id.to_string(), norm), CaptureCoords::from_capture(capture));
    }

    /// Remembers what a capture of the window would be, for the pointer
    /// tools, when the Agent found a place in its tree before it captured.
    pub(super) fn would_capture(&mut self, thread_id: &str, window_id: &str, coords: CaptureCoords) {
        let norm = normalize_window_id(window_id);
        self.last_window_captures.insert((thread_id.to_string(), norm), coords);
    }

    /// The size of the last capture a thread had of a window.
    pub(super) fn last_capture(&self, thread_id: &str, window_id: &str) -> Option<CaptureCoords> {
        let norm = normalize_window_id(window_id);
        self.last_window_captures.get(&(thread_id.to_string(), norm)).copied()
    }

    pub(super) fn clear_window_captures_for_thread(&mut self, thread_id: &str) {
        self.last_window_captures.retain(|(tid, _), _| tid != thread_id);
    }

    /// Keeps the pending Fulcrum share key a new thread's shares were
    /// granted under. With thirty-two kept it puts one out to make room,
    /// and gives it back: a thread's that does not work, by `works`, before
    /// any other's.
    pub(super) fn insert_pending_alias(
        &mut self,
        thread_id: String,
        alias: String,
        works: impl Fn(&str) -> bool,
    ) -> Option<String> {
        let mut evicted = None;
        if self.pending_share_aliases.len() >= 32
            && !self.pending_share_aliases.contains_key(&thread_id)
            && let Some(evict_key) = self
                .pending_share_aliases
                .keys()
                .find(|k| !works(k))
                .cloned()
                .or_else(|| self.pending_share_aliases.keys().next().cloned())
        {
            evicted = self.pending_share_aliases.remove(&evict_key);
        }
        self.pending_share_aliases.insert(thread_id, alias);
        evicted
    }

    /// Keeps what a share gave a thread, without what it held, so the act
    /// the harness reports for it shows the share and never its content.
    pub(super) fn shown(
        &mut self,
        thread_id: &str,
        kind: &str,
        audit: ShareAudit,
        payload_text: Option<&str>,
        extra_payload: Option<&str>,
    ) {
        if let Some(image) = extra_payload {
            self.pictures.shown(thread_id, image);
        }
        self.await_act(thread_id, kind, audit, payload_text, extra_payload, Waits::default());
    }

    /// As [`Self::shown`], for the window an input tool captured. `own` says
    /// that the thread opened it, and then it is no share.
    pub(super) fn shown_by_input(
        &mut self,
        thread_id: &str,
        own: bool,
        audit: ShareAudit,
        text: &str,
        image: Option<&str>,
    ) {
        if let Some(image) = image.filter(|_| !own) {
            self.pictures.shown(thread_id, image);
        }
        let waits = Waits {
            of_input: true,
            ..Waits::default()
        };
        self.await_act(thread_id, SHARE_KIND_WINDOW, audit, Some(text), image, waits);
    }

    /// As [`Self::shown`], for what a capture tool gave the thread. `waits`
    /// has the picture when the thread opened the window, which is no share.
    pub(super) fn captured_shown(
        &mut self,
        thread_id: &str,
        kind: &str,
        audit: ShareAudit,
        text: &str,
        image: Option<&str>,
        waits: Waits,
    ) {
        if let Some(image) = image.filter(|_| waits.capture.is_none()) {
            self.pictures.shown(thread_id, image);
        }
        self.await_act(thread_id, kind, audit, Some(text), image, waits);
    }

    fn await_act(
        &mut self,
        thread_id: &str,
        kind: &str,
        audit: ShareAudit,
        payload_text: Option<&str>,
        extra_payload: Option<&str>,
        waits: Waits,
    ) {
        let fingerprint = payload_text
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(bounded_share_fingerprint);
        let normalized_image = extra_payload.map(normalize_base64_str).filter(|s| !s.is_empty());
        let image_digest = normalized_image.as_deref().map(|s| sha256_bytes(s.as_bytes()));
        let image_prefix = normalized_image.as_deref().map(bounded_share_fingerprint);
        for fp in [fingerprint.as_ref(), image_prefix.as_ref()].into_iter().flatten() {
            let fps = self.turn_share_fingerprints.entry(thread_id.to_string()).or_default();
            keep_fingerprint(fps, (static_share_kind(kind), fp.clone()));
        }
        let queue = self
            .share_audits
            .entry((thread_id.to_string(), kind.to_string()))
            .or_default();
        if queue.len() >= 16 {
            queue.pop_front();
        }
        queue.push_back(PendingShareAudit {
            audit,
            fingerprint,
            image_digest,
            image_prefix,
            waits,
        });
    }

    /// Takes the picture that is an act's by the audit the act took, and
    /// whether the act's own output told so. The act counts as one with no
    /// picture until [`Self::act_shows_capture`].
    pub(super) fn take_capture_of_act(&mut self, call: &(String, String, String)) -> Option<(CaptureId, bool)> {
        let state = self.share_act_calls.get_mut(call)?;
        let ActCapture::Held { id, named } = state.capture else {
            return None;
        };
        state.capture = ActCapture::NoPicture;
        Some((id, named))
    }

    pub(super) fn act_shows_capture(&mut self, call: &(String, String, String)) {
        if let Some(state) = self.share_act_calls.get_mut(call) {
            state.capture = ActCapture::Shown;
        }
    }

    /// Whether an act shows a picture Lever captured itself.
    pub(super) fn shows_capture(&self, call: &(String, String, String)) -> bool {
        self.share_act_calls
            .get(call)
            .is_some_and(|state| state.capture == ActCapture::Shown)
    }

    /// Whether an act of `turn` captured a window, or may have, and nothing is
    /// known of which capture is its own.
    pub(super) fn may_have_captured(&self, call: &(String, String, String), turn: u64) -> bool {
        self.share_act_calls.get(call).is_some_and(|state| {
            state.turn == turn && state.kind == SHARE_KIND_WINDOW && state.capture == ActCapture::Unknown
        })
    }

    pub(super) fn has_pending_share_audit(&self, thread_id: &str) -> bool {
        self.share_audits
            .iter()
            .any(|((tid, _), queue)| tid == thread_id && !queue.is_empty())
    }

    /// Matches `raw_detail` against pending in-memory Share payloads for
    /// `thread_id` in priority order (exact text or full image SHA-256 digest
    /// -> strong `>= 12`-byte text / `>= 64`-byte image prefix match -> bounded
    /// short-wrapped match) and removes that exact `ShareAudit` from the queue.
    /// Ambiguous ties across distinct pending audits return
    /// [`ShareAuditMatch::Ambiguous`] so one capture is never misattributed to
    /// another; ties across identical repeated captures of the same target take
    /// the oldest queued audit.
    pub(super) fn take_matching_share_audit(
        &mut self,
        thread_id: &str,
        preferred_kind: Option<&str>,
        act_kind: Option<&str>,
        allow_short_wrapped: bool,
        raw_detail: &str,
    ) -> ShareAuditMatch {
        let haystack = raw_detail.trim();
        if haystack.is_empty() {
            return ShareAuditMatch::None;
        }
        let allow_short = allow_short_wrapped && !matches!(act_kind, Some("command" | "edit" | "delete" | "move"));
        let extracted_pngs: Vec<(String, [u8; 32])> = extract_base64_png_runs(haystack)
            .into_iter()
            .map(|run| {
                let digest = sha256_bytes(run.as_bytes());
                (run, digest)
            })
            .collect();
        let mut best: Option<(u8, String, usize)> = None;
        let mut ambiguous = false;
        for ((tid, kind), queue) in &self.share_audits {
            if tid != thread_id {
                continue;
            }
            if preferred_kind.is_some_and(|pk| pk != kind) {
                continue;
            }
            for (idx, item) in queue.iter().enumerate() {
                let mut item_rank: Option<u8> = None;
                if let Some(fp) = item.fingerprint.as_deref()
                    && let Some(rank) = fingerprint_match_rank(haystack, fp, allow_short)
                {
                    item_rank = Some(item_rank.map_or(rank, |cur| cur.min(rank)));
                }
                if !extracted_pngs.is_empty() {
                    for (run, digest) in &extracted_pngs {
                        let rank = if item.image_digest == Some(*digest) {
                            Some(0)
                        } else if run.len() >= 64
                            && item
                                .image_prefix
                                .as_deref()
                                .is_some_and(|prefix| prefix.starts_with(run.as_str()) || run.starts_with(prefix))
                        {
                            Some(1)
                        } else {
                            None
                        };
                        if let Some(r) = rank {
                            item_rank = Some(item_rank.map_or(r, |cur| cur.min(r)));
                        }
                    }
                }
                if let Some(rank) = item_rank {
                    match &best {
                        None => {
                            best = Some((rank, kind.clone(), idx));
                            ambiguous = false;
                        }
                        Some((best_rank, _, _)) if rank < *best_rank => {
                            best = Some((rank, kind.clone(), idx));
                            ambiguous = false;
                        }
                        Some((best_rank, best_kind, best_idx)) if rank == *best_rank => {
                            let same_identical_capture = rank == 0
                                && best_kind == kind
                                && item.image_digest.is_some()
                                && self
                                    .share_audits
                                    .get(&(thread_id.to_string(), best_kind.clone()))
                                    .and_then(|q| q.get(*best_idx))
                                    .is_some_and(|prev| {
                                        prev.image_digest == item.image_digest
                                            && prev.audit.target == item.audit.target
                                            && prev.audit.title == item.audit.title
                                    });
                            if !same_identical_capture {
                                ambiguous = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if ambiguous {
            return ShareAuditMatch::Ambiguous;
        }
        let Some((_, kind_key, idx)) = best else {
            return ShareAuditMatch::None;
        };
        let key = (thread_id.to_string(), kind_key.clone());
        let Some(pending) = self.share_audits.get_mut(&key).and_then(|q| q.remove(idx)) else {
            return ShareAuditMatch::None;
        };
        if self.share_audits.get(&key).is_some_and(VecDeque::is_empty) {
            self.share_audits.remove(&key);
        }
        let static_kind = static_share_kind(&kind_key);
        ShareAuditMatch::Matched(static_kind, Box::new(pending.taken(true)))
    }

    /// Fallback check against all Share fingerprints returned in the current
    /// turn on `thread_id` (rank 0 exact and rank 1 `>= 12`-byte matches only,
    /// so common short words never over-redact unrelated reads for the rest of
    /// the turn). Used strictly to redact raw detail without consuming another
    /// read's queued audit.
    pub(super) fn matches_turn_share_fingerprint(&self, thread_id: &str, raw_detail: &str) -> Option<&'static str> {
        let haystack = raw_detail.trim();
        if haystack.is_empty() {
            return None;
        }
        let fps = self.turn_share_fingerprints.get(thread_id)?;
        let mut best: Option<(u8, &'static str)> = None;
        for (kind, fp) in fps {
            if let Some(rank) = fingerprint_match_rank(haystack, fp, false)
                && best.as_ref().is_none_or(|(best_rank, _)| rank < *best_rank)
            {
                best = Some((rank, *kind));
                if rank == 0 {
                    break;
                }
            }
        }
        best.map(|(_, kind)| kind)
    }

    pub(super) fn pictures(&self) -> &SharedPictures {
        &self.pictures
    }

    pub(super) fn pictures_mut(&mut self) -> &mut SharedPictures {
        &mut self.pictures
    }

    pub(super) fn text_attached(&mut self, thread: &str, prompt: &str) {
        for kind in [SHARE_KIND_CLIPBOARD, SHARE_KIND_SELECTION] {
            let start = format!("<shared-{kind}>\n");
            let end = format!("\n</shared-{kind}>");
            for block in prompt.split(&start).skip(1) {
                if let Some((_, body)) = block.split_once('\n')
                    && let Some((text, _)) = body.split_once(&end)
                {
                    let text = text.trim();
                    if !text.is_empty() {
                        let fps = self.attached_text.entry(thread.to_string()).or_default();
                        keep_fingerprint(fps, bounded_share_fingerprint(text));
                    }
                }
            }
        }
    }

    pub(super) fn note_contains_share(&self, thread: &str, note: &str) -> bool {
        if note.trim().is_empty() {
            return false;
        }
        let excerpts = std::cell::LazyCell::new(|| wait_excerpts(note).collect::<HashSet<_>>());
        let shown = self
            .turn_share_fingerprints
            .get(thread)
            .into_iter()
            .flatten()
            .map(|(_, text)| share_payload(text));
        let attached = self.attached_text.get(thread).into_iter().flatten().map(String::as_str);
        shown.chain(attached).any(|payload| {
            fingerprint_match_rank(note.trim(), payload.trim(), false).is_some()
                || !excerpts.is_empty() && wait_excerpts(payload).any(|excerpt| excerpts.contains(excerpt))
        })
    }

    pub(super) fn image_attached(&mut self, thread_id: &str, kind: &str, data_base64: &str) {
        self.pictures.shown(thread_id, data_base64);
        let trimmed = data_base64.trim();
        if !trimmed.is_empty() {
            let fps = self.turn_share_fingerprints.entry(thread_id.to_string()).or_default();
            keep_fingerprint(fps, (static_share_kind(kind), bounded_share_fingerprint(trimmed)));
        }
    }

    /// Pops the sole pending image Share audit on `thread_id`. Returns `None`
    /// if zero or multiple image audits are pending so an unattributed image
    /// echo never consumes another capture's audit.
    pub(super) fn take_pending_image_share_audit(&mut self, thread_id: &str) -> Option<(&'static str, TakenAudit)> {
        let mut sole: Option<(String, usize)> = None;
        for ((tid, kind), queue) in &self.share_audits {
            if tid != thread_id {
                continue;
            }
            for (idx, item) in queue.iter().enumerate() {
                if !item.waits.of_input && item.audit.mime.starts_with("image/") {
                    if sole.is_some() {
                        return None;
                    }
                    sole = Some((kind.clone(), idx));
                }
            }
        }
        let (kind_key, idx) = sole?;
        let key = (thread_id.to_string(), kind_key.clone());
        let pending = self.share_audits.get_mut(&key)?.remove(idx)?;
        if self.share_audits.get(&key).is_some_and(VecDeque::is_empty) {
            self.share_audits.remove(&key);
        }
        Some((static_share_kind(&kind_key), pending.taken(false)))
    }

    pub(super) fn take_share_audit(&mut self, thread_id: &str, kind: &str, scope: &str) -> Option<TakenAudit> {
        let key = (thread_id.to_string(), kind.to_string());
        let queue = self.share_audits.get_mut(&key)?;
        let subagent = Some(scope).filter(|scope| !scope.is_empty());
        let oldest = |agent: Option<&str>| {
            queue
                .iter()
                .position(|pending| !pending.waits.of_input && pending.waits.subagent.as_deref() == agent)
        };
        let at = oldest(subagent).or_else(|| oldest(None))?;
        let pending = queue.remove(at)?;
        if self.share_audits.get(&key).is_some_and(VecDeque::is_empty) {
            self.share_audits.remove(&key);
        }
        Some(pending.taken(false))
    }

    /// Forgets what a turn that ended was shown, but for the pictures.
    pub(super) fn turn_ended(&mut self, thread_id: &str, turn: u64) {
        self.pictures.turn_ended(thread_id, turn);
        self.share_audits.retain(|(tid, _), _| tid != thread_id);
        self.known_non_share_acts.retain(|(tid, _, _), _| tid != thread_id);
        self.turn_share_fingerprints.remove(thread_id);
        self.attached_text.remove(thread_id);
    }

    pub(super) fn clear_share_audits_for_thread(&mut self, thread_id: &str) {
        self.share_audits.retain(|(tid, _), _| tid != thread_id);
        self.share_act_calls.retain(|(tid, _, _), _| tid != thread_id);
        self.suppressed_image_acts.retain(|(tid, _, _), _| tid != thread_id);
        self.pictures.forget_thread(thread_id);
        self.known_non_share_acts.retain(|(tid, _, _), _| tid != thread_id);
        self.turn_share_fingerprints.remove(thread_id);
        self.attached_text.remove(thread_id);
    }

    pub(super) fn act_output_blocked(
        &self,
        thread_id: &str,
        turn: u64,
        harness_call_id: &str,
        kind: &str,
        title: &str,
    ) -> bool {
        let input_key = (thread_id.to_string(), harness_call_id.to_string());
        if self.input_act_suppressed(&input_key)
            || crate::mcp::private_tool_detail(kind, title)
            || fulcrum::share_tool_kind(title).is_some()
        {
            return true;
        }
        let call_key = (thread_id.to_string(), String::new(), harness_call_id.to_string());
        if self.share_act_call(&call_key).is_some_and(|s| s.turn == turn) {
            return true;
        }
        !self.is_known_non_share_act(&call_key)
            && (crate::mcp::unnamed_act(kind, title)
                || (self.has_pending_share_audit(thread_id) && crate::mcp::is_placeholder_act_title(title)))
    }

    pub(super) fn act_output_share_holdback(&self, thread_id: &str) -> usize {
        let Some(fps) = self.turn_share_fingerprints.get(thread_id) else {
            return 0;
        };
        let max_len = fps.iter().map(|(_, fp)| fp.len()).max().unwrap_or(0);
        if max_len == 0 {
            0
        } else {
            max_len.saturating_mul(2).clamp(64, 8192)
        }
    }

    pub(super) fn act_output_share_match(
        &self,
        thread_id: &str,
        chunk: &str,
        prior_tail: Option<&str>,
    ) -> Option<&'static str> {
        if let Some(kind) = self.matches_turn_share_fingerprint(thread_id, chunk) {
            return Some(kind);
        }
        if let Some(prev) = prior_tail {
            let start = prev.ceil_char_boundary(prev.len().saturating_sub(4096));
            let mut window = String::with_capacity(prev.len().saturating_sub(start) + chunk.len());
            window.push_str(&prev[start..]);
            window.push_str(chunk);
            return self.matches_turn_share_fingerprint(thread_id, &window);
        }
        None
    }

    pub(super) fn taint_act_output_share(
        &mut self,
        thread_id: &str,
        turn: u64,
        harness_call_id: &str,
        kind: &'static str,
    ) {
        let call_key = (thread_id.to_string(), String::new(), harness_call_id.to_string());
        self.forget_non_share_act(&call_key);
        let entry = self.share_act_call_or(
            call_key,
            ShareActState {
                kind,
                turn,
                pending_audit: None,
                ambiguous_audit: false,
                audit_consumed: true,
                capture: ActCapture::default(),
            },
        );
        entry.kind = kind;
        entry.turn = turn;
        entry.audit_consumed = true;
    }

    /// Sanitizes an act's `detail` before persisting to SQLite so raw clipboard
    /// or primary selection contents returned by MCP can never enter the database
    /// or its WAL.
    ///
    /// - Keyed by `(thread_id, scope_id, harness_call_id)` (`""` for root acts,
    ///   subagent ID for child acts) so root and subagent call IDs stay isolated.
    /// - When `is_new` is true (`ToolCall`), resets prior tracking ONLY when
    ///   `prev_turn != turn` to match `Store::upsert_act`, so a call ID reused
    ///   on a later turn records its own fresh `ShareAudit` while duplicate
    ///   same-turn `ToolCall`s keep their classification and consumed state.
    /// - Matches exact/strong payload fingerprints in priority order (even when
    ///   the share title is already known) so concurrent reads bind their own
    ///   exact `ShareAudit` and raw text from the current turn never leaks.
    ///
    /// Returns `(safe_detail, replace_detail)`.
    pub(super) fn sanitize_act_detail(
        &mut self,
        target: ShareActTarget<'_>,
        fields: ShareActFields<'_>,
    ) -> (Option<String>, bool) {
        let ShareActTarget {
            thread_id,
            scope_id,
            turn,
            harness_call_id,
            is_new,
        } = target;
        let ShareActFields {
            kind: act_kind,
            title,
            state,
            detail: raw_detail,
        } = fields;
        let call_key = (thread_id.to_string(), scope_id.to_string(), harness_call_id.to_string());
        if is_new {
            if self.share_act_call(&call_key).is_some_and(|s| s.turn != turn) {
                self.forget_share_act_call(&call_key);
            }
            if self
                .non_share_act_turn(&call_key)
                .is_some_and(|&prev_turn| prev_turn != turn)
            {
                self.forget_non_share_act(&call_key);
            }
        }
        let known_non_share = self.is_known_non_share_act(&call_key);
        let title_or_prior_kind = title
            .and_then(fulcrum::share_tool_kind)
            .or_else(|| self.share_act_call(&call_key).map(|s| s.kind));
        let mut matched_audit = None;
        let mut ambiguous_audit = false;
        let mut fingerprint_only_redaction = false;
        let mut capture = ActCapture::default();
        let detected = if let Some(kind) = title_or_prior_kind {
            let needs_audit = self
                .share_act_call(&call_key)
                .is_none_or(|s| !s.audit_consumed && s.pending_audit.is_none());
            if needs_audit && let Some(d) = raw_detail {
                match self.take_matching_share_audit(thread_id, Some(kind), act_kind, true, d) {
                    ShareAuditMatch::Matched(_, audit) => matched_audit = Some(*audit),
                    ShareAuditMatch::Ambiguous => ambiguous_audit = true,
                    ShareAuditMatch::None => {}
                }
            }
            Some(kind)
        } else if let Some(d) = raw_detail {
            match self.take_matching_share_audit(thread_id, None, act_kind, true, d) {
                ShareAuditMatch::Matched(kind, audit) => {
                    matched_audit = Some(*audit);
                    Some(kind)
                }
                ShareAuditMatch::Ambiguous => {
                    ambiguous_audit = true;
                    fingerprint_only_redaction = true;
                    Some(SHARE_KIND_WINDOW)
                }
                ShareAuditMatch::None => {
                    if let Some(kind) = self.matches_turn_share_fingerprint(thread_id, d) {
                        // Redact echoed payload via turn-wide fingerprint without consuming another read's queued audit.
                        fingerprint_only_redaction = true;
                        capture = ActCapture::NoPicture;
                        Some(kind)
                    } else if crate::store::contains_base64_png_payload(d) {
                        if let Some((kind, audit)) = self.take_pending_image_share_audit(thread_id) {
                            matched_audit = Some(audit);
                            Some(kind)
                        } else {
                            fingerprint_only_redaction = true;
                            Some(SHARE_KIND_WINDOW)
                        }
                    } else {
                        None
                    }
                }
            }
        } else {
            None
        };
        let Some(kind) = detected else {
            debug_assert!(
                !raw_detail.is_some_and(crate::store::contains_base64_png_payload),
                "raw base64 PNG payload must never pass sanitize_share_act_detail"
            );
            if known_non_share {
                return (raw_detail.map(str::to_string), false);
            }
            if self.has_pending_share_audit(thread_id) {
                if title.is_none_or(crate::mcp::is_placeholder_act_title) {
                    return (None, false);
                }
                // Cache unmatched concrete-title acts as non-share so concurrent unrelated acts keep their output.
                self.note_non_share_act(call_key, turn);
                return (raw_detail.map(str::to_string), false);
            }
            if let Some(t) = title
                && !crate::mcp::is_placeholder_act_title(t)
            {
                self.note_non_share_act(call_key, turn);
            }
            return (raw_detail.map(str::to_string), false);
        };
        self.forget_non_share_act(&call_key);
        let entry = self.share_act_call_or(
            call_key.clone(),
            ShareActState {
                kind,
                turn,
                pending_audit: None,
                ambiguous_audit,
                audit_consumed: fingerprint_only_redaction,
                capture,
            },
        );
        entry.kind = kind;
        if let Some(audit) = matched_audit {
            entry.pending_audit = Some(audit);
            entry.ambiguous_audit = false;
        } else if ambiguous_audit {
            entry.ambiguous_audit = true;
        }
        if entry.audit_consumed {
            // Preserve already-saved `ShareAudit` rows (`replace_detail=false`) unless redacting a fingerprint-only echo.
            return (None, fingerprint_only_redaction);
        }
        if state == Some(&ActState::Done) {
            entry.audit_consumed = true;
            let is_ambiguous = entry.ambiguous_audit;
            let audit = entry.pending_audit.take().or_else(|| {
                (!is_ambiguous)
                    .then(|| self.take_share_audit(thread_id, kind, scope_id))
                    .flatten()
            });
            if let Some(taken) = &audit
                && let Some(state) = self.share_act_calls.get_mut(&call_key)
            {
                state.capture = taken
                    .capture
                    .map_or(ActCapture::NoPicture, |id| ActCapture::Held { id, named: taken.named });
            }
            let detail = audit.and_then(|taken| serde_json::to_string(&taken.audit).ok());
            (detail, true)
        } else {
            (None, true)
        }
    }
}

fn keep_fingerprint<T>(fingerprints: &mut Vec<T>, fingerprint: T) {
    if fingerprints.len() >= 16 {
        fingerprints.remove(0);
    }
    fingerprints.push(fingerprint);
}

fn share_payload(text: &str) -> &str {
    let Some(body) = text
        .strip_prefix("<shared-")
        .and_then(|rest| rest.splitn(3, '\n').nth(2))
    else {
        return text;
    };
    match body.rsplit_once('\n') {
        Some((payload, end)) if end.starts_with("</shared-") && end.ends_with('>') => payload,
        _ => body,
    }
}

fn wait_excerpts(text: &str) -> impl Iterator<Item = &str> {
    text.char_indices().map_while(|(start, _)| {
        let end = start + 12;
        (end <= text.len()).then(|| &text[start..text.ceil_char_boundary(end)])
    })
}

fn bounded_share_fingerprint(trimmed: &str) -> String {
    const MAX_FINGERPRINT_BYTES: usize = 4096;
    if trimmed.len() <= MAX_FINGERPRINT_BYTES {
        return trimmed.to_string();
    }
    let mut end = MAX_FINGERPRINT_BYTES;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].to_string()
}

/// Ranks how strongly `haystack` echoes a Share payload fingerprint (lower is
/// stronger so exact matches always win over fuzzy substring matches):
/// - `0`: exact text or exact JSON-escaped text match
/// - `1`: strong `>= 12` byte substring, prefix (with optional trailing `...`/`…`),
///   first-line, or JSON-escaped substring match
/// - `2`: bounded short-wrapped match (`< 12` bytes, at least 3 bytes or
///   JSON-quoted) on eligible acts
fn fingerprint_match_rank(haystack: &str, fp: &str, allow_short_wrapped: bool) -> Option<u8> {
    if haystack == fp {
        return Some(0);
    }
    let json_quoted = serde_json::to_string(fp).ok();
    let json_escaped = json_quoted
        .as_deref()
        .and_then(|q| q.strip_prefix('"').and_then(|s| s.strip_suffix('"')));
    if json_escaped.is_some_and(|e| haystack == e) {
        return Some(0);
    }
    if fp.len() >= 12 && haystack.contains(fp) {
        return Some(1);
    }
    // Match truncated payload prefix after stripping any trailing ASCII/Unicode ellipsis.
    let prefix_candidate = haystack
        .strip_suffix("...")
        .or_else(|| haystack.strip_suffix('…'))
        .unwrap_or(haystack)
        .trim_end();
    if prefix_candidate.len() >= 12 && fp.starts_with(prefix_candidate) {
        return Some(1);
    }
    if let Some(first_line) = fp.lines().next().map(str::trim)
        && first_line.len() >= 12
        && haystack.contains(first_line)
    {
        return Some(1);
    }
    if let Some(escaped) = json_escaped
        && escaped.len() >= 12
        && haystack.contains(escaped)
    {
        return Some(1);
    }
    if allow_short_wrapped && fp.len() < 12 && haystack.len() <= fp.len() + 96 {
        let quoted_match = json_quoted.as_deref().is_some_and(|q| haystack.contains(q));
        if quoted_match || (fp.len() >= 3 && haystack.contains(fp)) {
            return Some(2);
        }
    }
    None
}

fn is_base64_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_')
}

fn normalize_base64_str(raw: &str) -> String {
    raw.bytes().filter(|&b| is_base64_byte(b)).map(char::from).collect()
}

fn collect_png_runs_from_plain(text: &str, out: &mut Vec<String>) {
    const MAGICS: &[&str] = &["iVBORw0KGgo", "/9j/", r"\/9j\/"];
    let bytes = text.as_bytes();
    let mut offset = 0usize;
    while let Some((rel, magic)) = MAGICS
        .iter()
        .filter_map(|&m| text[offset..].find(m).map(|pos| (pos, m)))
        .min_by_key(|(pos, _)| *pos)
    {
        let start = offset + rel;
        let mut end = start;
        let mut run = String::new();
        while end < bytes.len() {
            let b = bytes[end];
            if is_base64_byte(b) {
                run.push(char::from(b));
                end += 1;
            } else if b == b'\\' && end + 1 < bytes.len() && bytes[end + 1] == b'/' {
                run.push('/');
                end += 2;
            } else if matches!(b, b'\r' | b'\n') {
                end += 1;
            } else {
                break;
            }
        }
        if run.len() >= 48 {
            out.push(run);
            offset = end;
        } else {
            offset = start + magic.len();
        }
    }
}

fn collect_png_runs_from_json(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => collect_png_runs_from_plain(s, out),
        Value::Array(items) => {
            for item in items {
                collect_png_runs_from_json(item, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                collect_png_runs_from_json(v, out);
            }
        }
        _ => {}
    }
}

/// Extracts normalized base64 PNG/JPEG payloads (`>= 48` base64 chars starting
/// with `iVBORw0KGgo` or `/9j/`) from plain text or decoded JSON string fields
/// so full-payload digest matching works even when JSON escapes line breaks
/// (`\n`) or forward slashes (`\/`).
fn extract_base64_png_runs(text: &str) -> Vec<String> {
    if !text.contains("iVBORw0KGgo") && !text.contains("/9j/") && !text.contains(r"\/9j\/") {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        collect_png_runs_from_json(&value, &mut out);
    }
    if out.is_empty() {
        collect_png_runs_from_plain(text, &mut out);
    }
    out
}

/// The SHA-256 digest a full share payload is matched by in memory.
fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audit(target: &str) -> ShareAudit {
        ShareAudit {
            kind: SHARE_KIND_WINDOW.into(),
            target: Some(target.into()),
            title: None,
            app_id: None,
            width: Some(1),
            height: Some(1),
            scale: None,
            mime: "image/png".into(),
            bytes: 3,
            truncated: false,
            timestamp: 1,
        }
    }

    fn reported(ledger: &mut ShareLedger, call: &str, turn: u64, state: &ActState, said: Option<&str>) {
        let target = ShareActTarget {
            thread_id: "thread",
            scope_id: "",
            turn,
            harness_call_id: call,
            is_new: false,
        };
        let fields = ShareActFields {
            kind: Some("other"),
            title: Some("crowbar_capture_window"),
            state: Some(state),
            detail: said,
        };
        ledger.sanitize_act_detail(target, fields);
    }

    #[test]
    fn an_act_takes_the_picture_of_the_audit_it_took_once_and_only_when_it_is_done() {
        let key = |call: &str| ("thread".to_owned(), String::new(), call.to_owned());
        let mut ledger = ShareLedger::default();
        let texts = ["Captured the first window.", "Captured the second window."];
        for (id, text) in (1..).zip(texts) {
            ledger.shown_by_input("thread", true, audit("0x2"), "Clicked. Captured it.", Some("cG5m"));
            let waits = Waits {
                capture: Some(CaptureId(id)),
                ..Waits::default()
            };
            ledger.captured_shown("thread", SHARE_KIND_WINDOW, audit(text), text, Some("cG5n"), waits);
        }
        ledger.shown(
            "thread",
            SHARE_KIND_WINDOW,
            audit("0x1"),
            Some("Captured a share."),
            None,
        );
        assert!(!ledger.pictures().shown_by("thread", 1));

        reported(&mut ledger, "second", 1, &ActState::Working, Some(texts[1]));
        assert_eq!(ledger.take_capture_of_act(&key("second")), None);
        reported(&mut ledger, "second", 1, &ActState::Done, None);
        reported(&mut ledger, "first", 1, &ActState::Done, None);
        reported(&mut ledger, "share", 1, &ActState::Done, None);
        reported(&mut ledger, "none", 1, &ActState::Done, None);
        assert!(!ledger.may_have_captured(&key("first"), 1));
        assert!(!ledger.may_have_captured(&key("share"), 1));
        assert!(ledger.may_have_captured(&key("none"), 1));
        assert!(!ledger.may_have_captured(&key("none"), 2));
        assert!(!ledger.may_have_captured(&key("unknown"), 1));
        for (call, taken) in [
            ("second", Some((CaptureId(2), true))),
            ("first", Some((CaptureId(1), false))),
            ("share", None),
            ("none", None),
        ] {
            assert_eq!(ledger.take_capture_of_act(&key(call)), taken, "{call}");
            assert_eq!(ledger.take_capture_of_act(&key(call)), None, "{call}");
            ledger.act_shows_capture(&key(call));
            assert!(!ledger.may_have_captured(&key(call), 1), "{call}");
        }
    }

    #[test]
    fn an_attached_share_rejects_a_bounded_multi_word_excerpt() {
        let mut ledger = ShareLedger::default();
        ledger.text_attached(
            "thread",
            &crate::fulcrum::format_shared_clipboard_text("Client contact: Jane Smith 555 123 4567 today", false),
        );
        ledger.text_attached(
            "thread",
            &crate::fulcrum::format_shared_selection_text("Later note: Project Atlas closes Friday", false),
        );
        assert!(ledger.note_contains_share("thread", "Call Jane Smith 555 123 4567 tomorrow."));
        assert!(ledger.note_contains_share("thread", "Tell the team Project Atlas closes Friday."));
        assert!(!ledger.note_contains_share("thread", "Call Jane tomorrow."));
        assert!(!ledger.note_contains_share("other", "Tell the team Project Atlas closes Friday."));
        ledger.turn_ended("thread", 1);
        assert!(!ledger.note_contains_share("thread", "Call Jane Smith 555 123 4567 tomorrow."));
    }

    #[test]
    fn attached_text_keeps_exact_matches_and_utf8_excerpts_within_the_turn() {
        let mut ledger = ShareLedger::default();
        let text = "Contact: 甲乙\t  丙丁 today";
        for payload in ["short", text, "a b c d e f g h i j"] {
            ledger.text_attached("thread", &crate::fulcrum::format_shared_selection_text(payload, false));
        }
        assert!(ledger.note_contains_share("thread", "short"));
        assert!(ledger.note_contains_share("thread", "Ask 甲乙\t  丙丁 first."));
        assert!(ledger.note_contains_share("thread", "Check b c d e f g h i."));
        assert!(!ledger.note_contains_share("thread", "Write a short story."));
        ledger.clear_share_audits_for_thread("thread");
        assert!(!ledger.note_contains_share("thread", "short"));
    }

    #[test]
    fn a_wait_cannot_copy_a_short_clipboard_read_but_can_use_ordinary_words() {
        let mut ledger = ShareLedger::default();
        let text = crate::fulcrum::format_shared_clipboard_text("short", false);
        ledger.shown("thread", SHARE_KIND_CLIPBOARD, audit("clipboard"), Some(&text), None);
        assert!(ledger.note_contains_share("thread", "short"));
        assert!(!ledger.note_contains_share("thread", "Write a short story."));
    }

    proptest::proptest! {
        #[test]
        fn a_verbatim_excerpt_is_checked_at_utf8_boundaries(
            excerpt in "[a-zA-Z0-9 éあ日🙂\\n\\t]{1,40}",
            attached in proptest::bool::ANY,
        ) {
            let mut ledger = ShareLedger::default();
            let text = crate::fulcrum::format_shared_clipboard_text(&format!("!{excerpt}!"), false);
            if attached {
                ledger.text_attached("thread", &text);
            } else {
                ledger.shown("thread", SHARE_KIND_CLIPBOARD, audit("clipboard"), Some(&text), None);
            }
            let note = format!("Review >{excerpt}<");
            proptest::prop_assert_eq!(ledger.note_contains_share("thread", &note), excerpt.len() >= 12);
        }
    }

    #[test]
    fn wait_notes_check_only_the_bounded_part_of_recent_attachments() {
        let mut ledger = ShareLedger::default();
        let attach = |ledger: &mut ShareLedger, text: &str| {
            ledger.text_attached("thread", &crate::fulcrum::format_shared_clipboard_text(text, false));
        };
        attach(
            &mut ledger,
            &format!("First excerpt {}outside the fingerprint", "日".repeat(1400)),
        );
        assert!(ledger.note_contains_share("thread", "Review First excerpt."));
        assert!(!ledger.note_contains_share("thread", "Review outside the fingerprint."));
        for _ in 0..16 {
            attach(&mut ledger, "Recent excerpt");
        }
        assert!(!ledger.note_contains_share("thread", "Review First excerpt."));
        assert!(ledger.note_contains_share("thread", "Review Recent excerpt."));
    }

    #[test]
    fn an_attached_share_does_not_hide_an_unrelated_command_detail() {
        let mut ledger = ShareLedger::default();
        ledger.text_attached(
            "thread",
            &crate::fulcrum::format_shared_clipboard_text("cargo test --workspace", false),
        );
        let (detail, replaced) = ledger.sanitize_act_detail(
            ShareActTarget {
                thread_id: "thread",
                scope_id: "",
                turn: 1,
                harness_call_id: "command",
                is_new: true,
            },
            ShareActFields {
                kind: Some("command"),
                title: Some("shell"),
                state: Some(&ActState::Done),
                detail: Some("$ cargo test --workspace\nerror: test foo failed"),
            },
        );
        assert_eq!(
            detail.as_deref(),
            Some("$ cargo test --workspace\nerror: test foo failed")
        );
        assert!(!replaced);
    }
}
