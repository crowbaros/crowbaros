use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use crate::{
    event_loop::TimerId,
    json::quote,
    model::{
        ids::{SurfaceId, window_id},
        yolo::YoloMode,
    },
};

pub(crate) mod recordings;

use recordings::{RecordingEnd, Recordings, SpentShare, WantedRecording};

/// Origin of a pointer or keyboard event entering the seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    /// Physical human input device (libinput / nested host window).
    Human,
    /// Synthetic input injected by an Agent pointer or keyboard.
    Agent,
    /// Input from a source that is not a physical device. Nothing makes it
    /// yet: Fulcrum serves no virtual keyboard or pointer protocol. It is
    /// here so the seat already refuses such input wherever only the person's
    /// own hand may act, as on an ask.
    Virtual,
}

/// Target unlocked by a Share or Allowance.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ShareTarget {
    /// Unlocks both the clipboard and the primary selection.
    Clipboard,
    /// What the desktop plays, in a recording. It is of the whole desktop and
    /// names no window or display.
    DesktopSound,
    /// Pinned to one mapped window for read-only captures.
    Window(SurfaceId),
    /// Pinned to one connected display by name for read-only captures.
    Display(String),
    /// Pinned to one mapped window for Agent input (also satisfies captures).
    UseWindow(SurfaceId),
    /// Pinned to one connected display by name for Agent input on every app window there (also satisfies captures).
    UseDisplay(String),
}

impl ShareTarget {
    pub(crate) fn kind_str(&self) -> &'static str {
        match self {
            ShareTarget::Clipboard => "clipboard",
            ShareTarget::DesktopSound => "desktop_sound",
            ShareTarget::Window(_) => "window",
            ShareTarget::Display(_) => "display",
            ShareTarget::UseWindow(_) => "use_window",
            ShareTarget::UseDisplay(_) => "use_display",
        }
    }

    pub(crate) fn is_use(&self) -> bool {
        matches!(self, ShareTarget::UseWindow(_) | ShareTarget::UseDisplay(_))
    }

    pub(crate) fn target_json(&self) -> String {
        match self {
            ShareTarget::Clipboard | ShareTarget::DesktopSound => "null".to_string(),
            ShareTarget::Window(surface) | ShareTarget::UseWindow(surface) => quote(&window_id(*surface)),
            ShareTarget::Display(name) | ShareTarget::UseDisplay(name) => quote(name),
        }
    }
}

/// How an Agent input op on a window was authorized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UseAuthorization {
    Denied,
    /// The thread opened the window, and uses it with no share.
    Owned,
    Yolo,
    Window,
    Display(String),
}

/// Duration of a Share grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShareScope {
    Once,
    Allowance,
}

/// What a transient capture outline highlights on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CaptureOutlineTarget {
    Window(SurfaceId),
    Display(String),
}

/// One active ~1.5s capture outline drawn by Fulcrum after a take.
pub(crate) struct CaptureOutline {
    pub(crate) id: u64,
    pub(crate) target: CaptureOutlineTarget,
    pub(crate) timer: TimerId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShareGrant {
    pub(crate) session_id: u64,
    /// Workspace that was showing when this grant was made (pins `use_display`
    /// shares to the workspace the person was looking at).
    pub(crate) workspace: u32,
    /// Whether the person gave it for a recording. For once, it then pays for
    /// that and for no capture, and one given for a capture for no recording.
    pub(crate) for_recording: bool,
}

/// How long after a real human press on the Agent's surface Fulcrum accepts
/// one Share grant from the shell. Each grant consumes the input token.
pub(crate) const HUMAN_INPUT_WINDOW: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct Shares {
    once: HashMap<(String, ShareTarget, Option<String>), ShareGrant>,
    allowances: HashMap<(String, ShareTarget), ShareGrant>,
    last_human_input: Option<Instant>,
    /// The last real press on any of the shell's surfaces, good for one ask
    /// to turn YOLO mode on.
    last_human_input_on_shell: Option<Instant>,
    yolo: YoloMode,
    /// Monotonic generation identifying the currently connected Agent (Lever)
    /// over `--agent-wayland-socket`.
    agent_session: u64,
    next_outline: u64,
    capture_outlines: Vec<CaptureOutline>,
    recordings: Recordings,
}

/// What a thread's shares say of one recording: whether its picture and the
/// desktop's sound are allowed, by what lasts or by shares for once that it
/// would use up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecordingCover {
    pub(crate) picture: bool,
    pub(crate) desktop_sound: bool,
    pub(crate) spends: Vec<SpentShare>,
}

impl Shares {
    pub(crate) fn recordings(&self) -> &Recordings {
        &self.recordings
    }

    pub(crate) fn recordings_mut(&mut self) -> &mut Recordings {
        &mut self.recordings
    }

    /// Whether `thread` may see `target`, a window or a display, under what no
    /// capture uses up: YOLO mode, an allowance, or a live use share.
    fn has_standing_capture_share(
        &self,
        thread: &str,
        target: &ShareTarget,
        window_display_and_workspace: Option<(&str, u32)>,
        current_workspace: u32,
    ) -> bool {
        match target {
            ShareTarget::Window(surface) => {
                self.has_standing_window_share(thread, *surface, window_display_and_workspace)
            }
            ShareTarget::Display(name) => {
                self.has_allowance(thread, target)
                    || self.has_live_use_display(self.agent_session, thread, name, current_workspace)
            }
            _ => false,
        }
    }

    /// Whether YOLO mode, or an allowance of `thread`'s, covers `target`.
    fn has_allowance(&self, thread: &str, target: &ShareTarget) -> bool {
        self.yolo.is_on()
            || self
                .allowances
                .get(&(thread.to_string(), target.clone()))
                .is_some_and(|bound| bound.session_id == self.agent_session)
    }

    /// A share of `target` for one recording that `thread` holds.
    fn once_share(&self, thread: &str, target: &ShareTarget) -> Option<SpentShare> {
        self.once
            .iter()
            .filter(|((t, k, _), bound)| {
                t == thread && k == target && bound.session_id == self.agent_session && bound.for_recording
            })
            .map(|((_, _, token), _)| token)
            .min()
            .map(|token| (target.clone(), token.clone()))
    }

    /// What covers the picture and the sound of `wanted`. `owned` is whether
    /// the thread opened its window itself, `place` where the window is and the
    /// workspace that shows, and `spent` what the recording used up when it
    /// began.
    pub(crate) fn recording_cover(
        &self,
        wanted: &WantedRecording,
        owned: bool,
        place: (Option<(&str, u32)>, u32),
        spent: &[SpentShare],
    ) -> RecordingCover {
        let (thread, target) = (wanted.thread.as_str(), &wanted.target.share());
        let mut spends = Vec::new();
        let mut covered = |standing: bool, target: &ShareTarget| {
            if standing || spent.iter().any(|(share, _)| share == target) {
                return true;
            }
            let once = self.once_share(thread, target);
            let covered = once.is_some();
            spends.extend(once);
            covered
        };
        let picture = covered(
            owned || self.has_standing_capture_share(thread, target, place.0, place.1),
            target,
        );
        let desktop_sound = !wanted.desktop_sound
            || covered(
                self.has_allowance(thread, &ShareTarget::DesktopSound),
                &ShareTarget::DesktopSound,
            );
        RecordingCover {
            picture,
            desktop_sound,
            spends,
        }
    }

    /// Uses up a share for once.
    pub(crate) fn spend(&mut self, thread: &str, (target, token): &SpentShare) {
        self.once.remove(&(thread.to_string(), target.clone(), token.clone()));
    }

    pub(crate) fn note_human_input_on_agent(&mut self) {
        self.last_human_input = Some(Instant::now());
    }

    pub(crate) fn clear_human_input(&mut self) {
        self.last_human_input = None;
    }

    pub(crate) fn note_human_input_on_shell(&mut self) {
        self.last_human_input_on_shell = Some(Instant::now());
    }

    pub(crate) fn clear_human_input_on_shell(&mut self) {
        self.last_human_input_on_shell = None;
    }

    /// A press was used: neither note of it is good for another.
    pub(crate) fn spend_human_input(&mut self) {
        self.last_human_input = None;
        self.last_human_input_on_shell = None;
    }

    pub(crate) fn has_recent_human_input_on_shell(&self, now: Instant) -> bool {
        self.last_human_input_on_shell
            .is_some_and(|at| now.saturating_duration_since(at) <= HUMAN_INPUT_WINDOW)
    }

    /// Allocation-free order-independent fingerprint of share/allowance/YOLO
    /// state for skipping no-op capture reconciliation passes.
    pub(crate) fn state_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.yolo.is_on().hash(&mut h);
        self.agent_session.hash(&mut h);
        self.once.len().hash(&mut h);
        self.allowances.len().hash(&mut h);
        let mut once_xor = 0u64;
        for (k, v) in &self.once {
            let mut eh = std::collections::hash_map::DefaultHasher::new();
            k.hash(&mut eh);
            v.session_id.hash(&mut eh);
            v.workspace.hash(&mut eh);
            once_xor ^= eh.finish();
        }
        once_xor.hash(&mut h);
        let mut allow_xor = 0u64;
        for (k, v) in &self.allowances {
            let mut eh = std::collections::hash_map::DefaultHasher::new();
            k.hash(&mut eh);
            v.session_id.hash(&mut eh);
            v.workspace.hash(&mut eh);
            allow_xor ^= eh.finish();
        }
        allow_xor.hash(&mut h);
        h.finish()
    }

    pub(crate) fn has_recent_human_input(&self, now: Instant) -> bool {
        self.last_human_input
            .is_some_and(|at| now.saturating_duration_since(at) <= HUMAN_INPUT_WINDOW)
    }

    pub(crate) fn is_authorized_clipboard(&self, session_id: u64, thread: &str, token: Option<&str>) -> bool {
        self.is_authorized(session_id, thread, &ShareTarget::Clipboard, token)
    }

    pub(crate) fn authorize_clipboard(&mut self, session_id: u64, thread: &str, token: Option<&str>) -> bool {
        self.authorize(session_id, thread, &ShareTarget::Clipboard, token)
    }

    fn is_authorized(&self, session_id: u64, thread: &str, target: &ShareTarget, token: Option<&str>) -> bool {
        if self.yolo.is_on() {
            return true;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return true;
        }
        let once_key = (thread.to_string(), target.clone(), token.map(str::to_string));
        self.once
            .get(&once_key)
            .is_some_and(|bound| bound.session_id == session_id)
    }

    fn authorize(&mut self, session_id: u64, thread: &str, target: &ShareTarget, token: Option<&str>) -> bool {
        if self.yolo.is_on() {
            return true;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return true;
        }
        let once_key = (thread.to_string(), target.clone(), token.map(str::to_string));
        if self
            .once
            .get(&once_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            self.once.remove(&once_key);
            return true;
        }
        false
    }

    fn has_live_use_window(&self, session_id: u64, thread: &str, surface: SurfaceId) -> bool {
        let target = ShareTarget::UseWindow(surface);
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return true;
        }
        self.once
            .iter()
            .any(|((t, k, _), bound)| bound.session_id == session_id && t == thread && k == &target)
    }

    fn has_live_use_display(&self, session_id: u64, thread: &str, display: &str, workspace: u32) -> bool {
        let allow_key = (thread.to_string(), ShareTarget::UseDisplay(display.to_string()));
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id && bound.workspace == workspace)
        {
            return true;
        }
        self.once.iter().any(|((t, k, _), bound)| {
            bound.session_id == session_id
                && bound.workspace == workspace
                && t == thread
                && matches!(k, ShareTarget::UseDisplay(name) if name == display)
        })
    }

    /// Checks whether `thread` may capture `target` (window or display) on a
    /// thread's Wayland socket. Accepts YOLO mode, a live capture
    /// Allowance or any matching one-shot capture Share, or a live use Share
    /// for the same window or its display (on the workspace where `use_display`
    /// was granted).
    pub(crate) fn is_capture_authorized_wayland(
        &self,
        thread: &str,
        target: &ShareTarget,
        window_display_and_workspace: Option<(&str, u32)>,
        current_workspace: u32,
    ) -> bool {
        let session_id = self.agent_session;
        if self.yolo.is_on() {
            return true;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return true;
        }
        if self.once.iter().any(|((t, k, _), bound)| {
            bound.session_id == session_id && t == thread && k == target && !bound.for_recording
        }) {
            return true;
        }
        match target {
            ShareTarget::Window(surface) => {
                if self.has_live_use_window(session_id, thread, *surface) {
                    return true;
                }
                if let Some((display, workspace)) = window_display_and_workspace
                    && self.has_live_use_display(session_id, thread, display, workspace)
                {
                    return true;
                }
                false
            }
            ShareTarget::Display(name) => self.has_live_use_display(session_id, thread, name, current_workspace),
            _ => false,
        }
    }

    /// Whether `thread` may see the window `surface` under a share that is
    /// not used up by a take: YOLO mode, a window allowance, or a live use
    /// share for the window or its display.
    pub(crate) fn has_standing_window_share(
        &self,
        thread: &str,
        surface: SurfaceId,
        window_display_and_workspace: Option<(&str, u32)>,
    ) -> bool {
        let session_id = self.agent_session;
        self.yolo.is_on()
            || self
                .allowances
                .get(&(thread.to_string(), ShareTarget::Window(surface)))
                .is_some_and(|bound| bound.session_id == session_id)
            || self.has_live_use_window(session_id, thread, surface)
            || window_display_and_workspace
                .is_some_and(|(display, workspace)| self.has_live_use_display(session_id, thread, display, workspace))
    }

    /// Consumes one matching one-shot capture share when that was what
    /// authorized a Wayland capture. Allowances, YOLO mode, and live use
    /// shares are never consumed by captures.
    pub(crate) fn consume_capture_once_wayland(
        &mut self,
        thread: &str,
        target: &ShareTarget,
        window_display_and_workspace: Option<(&str, u32)>,
        current_workspace: u32,
    ) {
        let session_id = self.agent_session;
        if self.yolo.is_on() {
            return;
        }
        let allow_key = (thread.to_string(), target.clone());
        if self
            .allowances
            .get(&allow_key)
            .is_some_and(|bound| bound.session_id == session_id)
        {
            return;
        }
        match target {
            ShareTarget::Window(surface) => {
                if self.has_live_use_window(session_id, thread, *surface) {
                    return;
                }
                if let Some((display, workspace)) = window_display_and_workspace
                    && self.has_live_use_display(session_id, thread, display, workspace)
                {
                    return;
                }
            }
            ShareTarget::Display(name) if self.has_live_use_display(session_id, thread, name, current_workspace) => {
                return;
            }
            _ => {}
        }
        // Prefer an untokened one-shot grant; otherwise consume the lexicographically smallest matching token for determinism.
        let key_to_remove = if self
            .once
            .get(&(thread.to_string(), target.clone(), None))
            .is_some_and(|b| b.session_id == session_id && !b.for_recording)
        {
            Some((thread.to_string(), target.clone(), None))
        } else {
            self.once
                .iter()
                .filter(|((t, k, _), b)| b.session_id == session_id && t == thread && k == target && !b.for_recording)
                .map(|(k, _)| k.clone())
                .min()
        };
        if let Some(key) = key_to_remove {
            self.once.remove(&key);
        }
    }

    /// Checks whether `thread` may send Agent input to `surface` on
    /// `(window_display, window_workspace)`. Read-only capture shares
    /// (`Window` / `Display`) never satisfy use, and `UseDisplay` shares only
    /// cover the workspace that was showing when granted.
    pub(crate) fn authorize_use(
        &self,
        thread: &str,
        surface: SurfaceId,
        window_display_and_workspace: Option<(&str, u32)>,
    ) -> UseAuthorization {
        let session_id = self.agent_session;
        if self.yolo.is_on() {
            return UseAuthorization::Yolo;
        }
        if self.has_live_use_window(session_id, thread, surface) {
            return UseAuthorization::Window;
        }
        if let Some((display, workspace)) = window_display_and_workspace
            && self.has_live_use_display(session_id, thread, display, workspace)
        {
            return UseAuthorization::Display(display.to_string());
        }
        UseAuthorization::Denied
    }

    /// Ends all turn-scoped (`once`) use shares for `thread`.
    pub(crate) fn end_turn_use_shares(&mut self, thread: &str) {
        self.once.retain(|(t, target, _), _| !(t == thread && target.is_use()));
    }

    pub(crate) fn covered_by(&self, target: &str, caller: &str) -> bool {
        let covers = |owner: &str, item: &ShareTarget, grant: &ShareGrant| {
            owner != target
                || grant.session_id != self.agent_session
                || self
                    .allowances
                    .get(&(caller.to_owned(), item.clone()))
                    .is_some_and(|held| {
                        held.session_id == self.agent_session
                            && (!matches!(item, ShareTarget::UseDisplay(_)) || held.workspace == grant.workspace)
                    })
        };
        self.allowances
            .iter()
            .all(|((owner, item), grant)| covers(owner, item, grant))
            && self
                .once
                .iter()
                .all(|((owner, item, _), grant)| covers(owner, item, grant))
    }

    pub(crate) fn allowances_json(&self) -> String {
        let mut entries: Vec<(&String, &ShareTarget)> = self.allowances.keys().map(|(t, k)| (t, k)).collect();
        entries.sort_by(|(ta, ka), (tb, kb)| ta.cmp(tb).then_with(|| ka.cmp(kb)));
        let items: Vec<String> = entries
            .into_iter()
            .map(|(thread, target)| {
                format!(
                    r#"{{"thread":{},"kind":{},"target":{}}}"#,
                    quote(thread),
                    quote(target.kind_str()),
                    target.target_json()
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    /// Active turn-scoped (`once`) use shares held in memory, deduplicated by `(thread, target)`.
    pub(crate) fn turn_uses_json(&self) -> String {
        let mut entries: Vec<(&String, &ShareTarget)> = self
            .once
            .keys()
            .filter(|(_, target, _)| target.is_use())
            .map(|(t, k, _)| (t, k))
            .collect();
        entries.sort_by(|(ta, ka), (tb, kb)| ta.cmp(tb).then_with(|| ka.cmp(kb)));
        entries.dedup();
        let items: Vec<String> = entries
            .into_iter()
            .map(|(thread, target)| {
                format!(
                    r#"{{"thread":{},"kind":{},"target":{}}}"#,
                    quote(thread),
                    quote(target.kind_str()),
                    target.target_json()
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    /// Whether machine-wide YOLO mode is on, its deadline not yet come.
    pub(crate) fn yolo_mode(&self) -> bool {
        self.yolo.is_on()
    }

    pub(crate) fn yolo(&self) -> &YoloMode {
        &self.yolo
    }

    pub(crate) fn yolo_mut(&mut self) -> &mut YoloMode {
        &mut self.yolo
    }

    /// The generation of the Agent's connection.
    pub(crate) fn agent_session(&self) -> u64 {
        self.agent_session
    }

    /// The Agent's connection went: every share and allowance ends, and the
    /// next connection is another generation.
    pub(crate) fn agent_went(&mut self) {
        self.once.clear();
        self.allowances.clear();
        self.recordings.end_where(RecordingEnd::Stopped, |_| true);
        self.agent_session = self.agent_session.wrapping_add(1);
    }

    /// Gives `thread` a share of `target`, for once or as an allowance.
    pub(crate) fn grant(
        &mut self,
        scope: ShareScope,
        thread: &str,
        target: ShareTarget,
        token: Option<String>,
        grant: ShareGrant,
    ) {
        match scope {
            ShareScope::Once => {
                self.once.insert((thread.to_string(), target, token), grant);
            }
            ShareScope::Allowance => {
                self.allowances.insert((thread.to_string(), target), grant);
            }
        }
    }

    /// Ends every share and allowance of `thread`.
    pub(crate) fn revoke_thread(&mut self, thread: &str) {
        self.once.retain(|(t, _, _), _| t != thread);
        self.allowances.retain(|(t, _), _| t != thread);
        self.recordings.revoke_spent(Some(thread), |_| true);
    }

    /// Ends the share for once that `thread` holds of `target` under `token`,
    /// unless it is used up. A recording that used it up goes on.
    pub(crate) fn revoke_once(&mut self, thread: &str, target: &ShareTarget, token: String) {
        self.spend(thread, &(target.clone(), Some(token)));
    }

    /// Ends every share and allowance `thread` holds of one kind of target.
    pub(crate) fn revoke_kind(&mut self, thread: &str, kind: &str) {
        let matches_kind = |target: &ShareTarget| target.kind_str() == kind;
        self.once.retain(|(t, k, _), _| !(t == thread && matches_kind(k)));
        self.allowances.retain(|(t, k), _| !(t == thread && matches_kind(k)));
        self.recordings
            .revoke_spent(Some(thread), |(share, _)| matches_kind(share));
    }

    /// Ends every share and the allowance `thread` holds of `target`.
    pub(crate) fn revoke_target(&mut self, thread: &str, target: &ShareTarget) {
        self.once.retain(|(t, k, _), _| !(t == thread && k == target));
        self.allowances.remove(&(thread.to_string(), target.clone()));
        self.recordings.revoke_spent(Some(thread), |(share, _)| share == target);
    }

    pub(crate) fn end_use_of(&mut self, window: SurfaceId) {
        let used = ShareTarget::UseWindow(window);
        self.once.retain(|(_, target, _), _| *target != used);
        self.allowances.retain(|(_, target), _| *target != used);
    }

    /// What `from` holds is `thread`'s from now.
    pub(crate) fn rebind_thread(&mut self, from: &str, thread: &str) {
        let moved_once: Vec<(ShareTarget, Option<String>, ShareGrant)> = self
            .once
            .iter()
            .filter(|((t, _, _), _)| t == from)
            .map(|((_, k, tok), g)| (k.clone(), tok.clone(), *g))
            .collect();
        for (target, token, grant) in moved_once {
            self.once.remove(&(from.to_string(), target.clone(), token.clone()));
            self.once.insert((thread.to_string(), target, token), grant);
        }
        let moved_allow: Vec<(ShareTarget, ShareGrant)> = self
            .allowances
            .iter()
            .filter(|((t, _), _)| t == from)
            .map(|((_, k), g)| (k.clone(), *g))
            .collect();
        for (target, grant) in moved_allow {
            self.allowances.remove(&(from.to_string(), target.clone()));
            self.allowances.insert((thread.to_string(), target), grant);
        }
    }

    /// What was shared is gone: every share and allowance of it, to be seen
    /// or to be used, ends.
    pub(crate) fn target_gone(&mut self, target: &ShareTarget, use_target: &ShareTarget) {
        self.once.retain(|(_, t, _), _| t != target && t != use_target);
        self.allowances.retain(|(_, t), _| t != target && t != use_target);
        self.recordings.revoke_spent(None, |(share, _)| share == target);
    }

    /// What the capture outlines there are highlight.
    pub(crate) fn outlined_targets(&self) -> Vec<CaptureOutlineTarget> {
        self.capture_outlines.iter().map(|o| o.target.clone()).collect()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn has_outlines(&self) -> bool {
        !self.capture_outlines.is_empty()
    }

    /// The number of the next capture outline.
    pub(crate) fn next_outline_id(&mut self) -> u64 {
        self.next_outline += 1;
        self.next_outline
    }

    pub(crate) fn add_outline(&mut self, outline: CaptureOutline) {
        self.capture_outlines.push(outline);
    }

    /// The capture outlines `predicate` picks, which are outlines no more.
    pub(crate) fn take_outlines(&mut self, predicate: impl Fn(&CaptureOutline) -> bool) -> Vec<CaptureOutline> {
        let mut removed = Vec::new();
        let mut idx = 0;
        while idx < self.capture_outlines.len() {
            if predicate(&self.capture_outlines[idx]) {
                removed.push(self.capture_outlines.swap_remove(idx));
            } else {
                idx += 1;
            }
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covering_a_thread_requires_every_live_target_kind_and_pinned_workspace() {
        let mut shares = Shares::default();
        let grant = ShareGrant {
            session_id: 0,
            workspace: 1,
            for_recording: false,
        };
        let item = ShareTarget::UseDisplay("TEST-1".into());
        shares.grant(ShareScope::Allowance, "other", item.clone(), None, grant);
        assert!(shares.covered_by("target", "caller"));
        shares.grant(ShareScope::Allowance, "target", item.clone(), None, grant);
        shares.grant(
            ShareScope::Allowance,
            "caller",
            ShareTarget::Display("TEST-1".into()),
            None,
            grant,
        );
        assert!(!shares.covered_by("target", "caller"));
        for wrong in [
            ShareGrant { workspace: 2, ..grant },
            ShareGrant { session_id: 1, ..grant },
        ] {
            shares.grant(ShareScope::Allowance, "caller", item.clone(), None, wrong);
            assert!(!shares.covered_by("target", "caller"));
        }
        shares.grant(ShareScope::Allowance, "caller", item, None, grant);
        assert!(shares.covered_by("target", "caller"));
        shares.grant(ShareScope::Once, "target", ShareTarget::UseWindow(11), None, grant);
        shares.grant(ShareScope::Once, "caller", ShareTarget::UseWindow(11), None, grant);
        assert!(!shares.covered_by("target", "caller"));
        shares.grant(ShareScope::Allowance, "caller", ShareTarget::UseWindow(11), None, grant);
        assert!(shares.covered_by("target", "caller"));
    }

    #[test]
    fn share_once_is_consumed_while_allowance_persists_and_respects_consumer() {
        let mut shares = Shares::default();
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));

        let grant = ShareGrant {
            session_id: 1,
            workspace: 1,
            for_recording: false,
        };
        shares.once.insert(("t-1".into(), ShareTarget::Clipboard, None), grant);
        assert!(!shares.is_authorized(2, "t-1", &ShareTarget::Clipboard, None));
        assert!(!shares.authorize(2, "t-1", &ShareTarget::Clipboard, None));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));

        shares
            .once
            .insert(("t-1".into(), ShareTarget::Clipboard, Some("req-a".into())), grant);
        shares
            .once
            .insert(("t-1".into(), ShareTarget::Clipboard, Some("req-b".into())), grant);
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("req-wrong")));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("req-a")));
        assert!(!shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("req-a")));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("req-b")));

        shares.allowances.insert(("t-1".into(), ShareTarget::Clipboard), grant);
        assert!(!shares.authorize(2, "t-1", &ShareTarget::Clipboard, None));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, None));
        assert!(shares.authorize(1, "t-1", &ShareTarget::Clipboard, Some("any-tok")));
        assert!(!shares.authorize(1, "t-2", &ShareTarget::Clipboard, None));
    }

    #[test]
    fn use_display_share_is_pinned_to_granted_workspace() {
        let mut shares = Shares {
            agent_session: 1,
            ..Default::default()
        };
        let surf_w1: SurfaceId = 10;
        let surf_w2: SurfaceId = 20;
        shares.allowances.insert(
            ("t-1".into(), ShareTarget::UseDisplay("DP-1".into())),
            ShareGrant {
                session_id: 1,
                workspace: 1,
                for_recording: false,
            },
        );
        assert_eq!(
            shares.authorize_use("t-1", surf_w1, Some(("DP-1", 1))),
            UseAuthorization::Display("DP-1".into())
        );
        assert!(shares.is_capture_authorized_wayland("t-1", &ShareTarget::Window(surf_w1), Some(("DP-1", 1)), 2));
        assert_eq!(
            shares.authorize_use("t-1", surf_w2, Some(("DP-1", 2))),
            UseAuthorization::Denied
        );
        assert!(!shares.is_capture_authorized_wayland("t-1", &ShareTarget::Window(surf_w2), Some(("DP-1", 2)), 2));
        assert!(!shares.is_capture_authorized_wayland("t-1", &ShareTarget::Display("DP-1".into()), None, 2));
        assert!(shares.is_capture_authorized_wayland("t-1", &ShareTarget::Display("DP-1".into()), None, 1));
        assert_eq!(shares.authorize_use("t-1", surf_w1, None), UseAuthorization::Denied);
    }

    #[test]
    fn human_input_window_expires_and_clears() {
        let mut shares = Shares::default();
        let now = Instant::now();
        assert!(!shares.has_recent_human_input(now));
        shares.last_human_input = Some(now);
        assert!(shares.has_recent_human_input(now + Duration::from_secs(4)));
        assert!(!shares.has_recent_human_input(now + HUMAN_INPUT_WINDOW + Duration::from_millis(1)));
        shares.clear_human_input();
        assert!(!shares.has_recent_human_input(now));
    }

    #[test]
    fn a_press_on_the_shell_expires_and_is_spent_with_the_press_on_the_agents_surface() {
        let mut shares = Shares::default();
        let now = Instant::now();
        assert!(!shares.has_recent_human_input_on_shell(now));
        shares.last_human_input_on_shell = Some(now);
        assert!(shares.has_recent_human_input_on_shell(now + Duration::from_secs(4)));
        assert!(!shares.has_recent_human_input_on_shell(now + HUMAN_INPUT_WINDOW + Duration::from_millis(1)));
        shares.clear_human_input();
        assert!(shares.has_recent_human_input_on_shell(now));
        shares.last_human_input = Some(now);
        shares.spend_human_input();
        assert!(!shares.has_recent_human_input_on_shell(now));
        assert!(!shares.has_recent_human_input(now));
    }
}
