//! In-memory Share audit attribution, turn-wide payload fingerprinting, and FIPS 180-4 SHA-256.

use super::turns::TurnTracker;
use crowbar_protocol::lever::ShareAudit;
use serde_json::Value;
use std::collections::VecDeque;

/// Classification state for a harness tool call identified as a Share read.
#[derive(Debug, Clone)]
pub(super) struct ShareActState {
    pub(super) kind: &'static str,
    /// Turn number of this act instance so a reused `harness_call_id` on a
    /// later turn resets cleanly while duplicate same-turn `ToolCall`s keep
    /// their classification and `audit_consumed` state.
    pub(super) turn: u64,
    /// Exact `ShareAudit` bound to this call when matched by payload
    /// fingerprint before completion, so concurrent out-of-order Share reads
    /// each record their own metadata.
    pub(super) pending_audit: Option<ShareAudit>,
    /// True when this act's payload matched multiple distinct pending captures
    /// ambiguously so completion must not guess via FIFO fallback.
    pub(super) ambiguous_audit: bool,
    pub(super) audit_consumed: bool,
}

/// Result of matching a harness act's `raw_detail` against queued Share audits.
pub(super) enum ShareAuditMatch {
    Matched(&'static str, ShareAudit),
    Ambiguous,
    None,
}

/// Queued MCP Share read audit waiting for its ACP act row, paired with a
/// bounded in-memory payload fingerprint (never persisted to SQLite) so raw
/// share output arriving under an arbitrary or pre-announced title is still
/// recognized and sanitized before reaching SQLite.
pub(super) struct PendingShareAudit {
    pub(super) audit: ShareAudit,
    pub(super) fingerprint: Option<String>,
    /// Full-payload SHA-256 digest of the normalized base64 image capture so
    /// distinct PNGs sharing a prefix never collide during audit attribution.
    pub(super) image_digest: Option<[u8; 32]>,
    /// Normalized base64 prefix (up to 4096 bytes) used only when an echo is
    /// truncated (`>= 64` base64 chars) and uniquely identifies one audit.
    pub(super) image_prefix: Option<String>,
}

fn static_share_kind(kind: &str) -> &'static str {
    match kind {
        "selection" => "selection",
        "window" => "window",
        "display" => "display",
        "terminal" => "terminal",
        _ => "clipboard",
    }
}

impl TurnTracker {
    pub(super) fn insert_pending_share_alias(&mut self, thread_id: String, alias: String) -> Option<String> {
        let mut evicted = None;
        if self.pending_share_aliases.len() >= 32
            && !self.pending_share_aliases.contains_key(&thread_id)
            && let Some(evict_key) = self
                .pending_share_aliases
                .keys()
                .find(|k| !self.working_turns.contains_key(*k))
                .cloned()
                .or_else(|| self.pending_share_aliases.keys().next().cloned())
        {
            evicted = self.pending_share_aliases.remove(&evict_key);
        }
        self.pending_share_aliases.insert(thread_id, alias);
        evicted
    }

    pub(super) fn record_share_audit(
        &mut self,
        thread_id: &str,
        kind: &str,
        audit: ShareAudit,
        payload_text: Option<&str>,
        extra_payload: Option<&str>,
    ) {
        let fingerprint = payload_text
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(bounded_share_fingerprint);
        let normalized_image = extra_payload.map(normalize_base64_str).filter(|s| !s.is_empty());
        let image_digest = normalized_image.as_deref().map(|s| sha256_bytes(s.as_bytes()));
        let image_prefix = normalized_image.as_deref().map(bounded_share_fingerprint);
        if let Some(fp) = fingerprint.as_ref() {
            let static_kind = static_share_kind(kind);
            let fps = self.turn_share_fingerprints.entry(thread_id.to_string()).or_default();
            if fps.len() >= 16 {
                fps.remove(0);
            }
            fps.push((static_kind, fp.clone()));
        }
        if let Some(fp) = image_prefix.as_ref() {
            let static_kind = static_share_kind(kind);
            let fps = self.turn_share_fingerprints.entry(thread_id.to_string()).or_default();
            if fps.len() >= 16 {
                fps.remove(0);
            }
            fps.push((static_kind, fp.clone()));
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
        });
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
        ShareAuditMatch::Matched(static_kind, pending.audit)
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

    pub(super) fn record_turn_share_fingerprint(&mut self, thread_id: &str, kind: &str, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let fp = bounded_share_fingerprint(trimmed);
        let static_kind = static_share_kind(kind);
        let fps = self.turn_share_fingerprints.entry(thread_id.to_string()).or_default();
        if fps.len() >= 16 {
            fps.remove(0);
        }
        fps.push((static_kind, fp));
    }

    /// Pops the sole pending image Share audit on `thread_id`. Returns `None`
    /// if zero or multiple image audits are pending so an unattributed image
    /// echo never consumes another capture's audit.
    pub(super) fn take_pending_image_share_audit(&mut self, thread_id: &str) -> Option<(&'static str, ShareAudit)> {
        let mut sole: Option<(String, usize)> = None;
        for ((tid, kind), queue) in &self.share_audits {
            if tid != thread_id {
                continue;
            }
            for (idx, item) in queue.iter().enumerate() {
                if item.audit.mime.starts_with("image/") {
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
        Some((static_share_kind(&kind_key), pending.audit))
    }

    pub(super) fn take_share_audit(&mut self, thread_id: &str, kind: &str) -> Option<ShareAudit> {
        let key = (thread_id.to_string(), kind.to_string());
        let pending = self.share_audits.get_mut(&key)?.pop_front()?;
        if self.share_audits.get(&key).is_some_and(VecDeque::is_empty) {
            self.share_audits.remove(&key);
        }
        Some(pending.audit)
    }

    pub(super) fn clear_pending_share_audits_for_thread(&mut self, thread_id: &str) {
        self.share_audits.retain(|(tid, _), _| tid != thread_id);
        self.known_non_share_acts.retain(|(tid, _, _), _| tid != thread_id);
        self.turn_share_fingerprints.remove(thread_id);
    }

    pub(super) fn clear_share_audits_for_thread(&mut self, thread_id: &str) {
        self.share_audits.retain(|(tid, _), _| tid != thread_id);
        self.share_act_calls.retain(|(tid, _, _), _| tid != thread_id);
        self.known_non_share_acts.retain(|(tid, _, _), _| tid != thread_id);
        self.turn_share_fingerprints.remove(thread_id);
        self.text_redactors.retain(|(tid, _), _| tid != thread_id);
    }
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

/// Minimal FIPS 180-4 SHA-256 digest used for in-memory full-payload Share
/// audit matching without adding a new crate dependency.
fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).next_multiple_of(64));
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.as_chunks::<64>().0 {
        for (i, &word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::sha256_bytes;

    #[test]
    fn sha256_matches_fips_180_4_vectors() {
        let hex = |bytes: [u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(
            hex(sha256_bytes(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256_bytes(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
