// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{share_kind_is_capture, share_kind_is_use};
use std::collections::BTreeMap;

use super::super::types::{Mark, RequestView, RootSign, ShareRequest, request_view, share_request_view};
use super::AgentState;
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance, ShareKind};

/// Whether YOLO mode is on, and for how long, as Fulcrum holds it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum YoloMode {
    #[default]
    Off,
    /// On until this time, in Unix seconds.
    Until(u64),
    UntilOff,
}

impl YoloMode {
    /// YOLO mode as Fulcrum's `root` event says it: on or off, and the
    /// deadline of a timed one.
    pub(crate) fn of(on: bool, until: Option<u64>) -> Self {
        match (on, until) {
            (false, _) => YoloMode::Off,
            (true, Some(until)) => YoloMode::Until(until),
            (true, None) => YoloMode::UntilOff,
        }
    }

    pub(crate) fn is_off(&self) -> bool {
        *self == YoloMode::Off
    }
}

impl AgentState {
    pub(crate) fn has_allowance(&self, thread: &str, kind: ShareKind, target: Option<&str>) -> bool {
        self.active_allowances
            .iter()
            .any(|a| !a.turn_only && a.thread == thread && a.kind == kind.as_str() && a.target.as_deref() == target)
    }

    /// Whether `thread` holds an active clipboard Allowance in Fulcrum.
    pub(crate) fn has_clipboard_allowance(&self, thread: &str) -> bool {
        self.has_allowance(thread, ShareKind::Clipboard, None)
    }

    /// Active visual (`window` or `display`) Allowance held by `thread` in Fulcrum, if any.
    /// Returns `(kind, target)`.
    pub(crate) fn visual_allowance(&self, thread: &str) -> Option<(String, String)> {
        self.visual_allowances(thread).into_iter().next()
    }

    /// All active visual (`window` or `display`) Allowances held by `thread` in Fulcrum.
    /// Returns `(kind, target)` pairs in Fulcrum's stable order.
    pub(crate) fn visual_allowances(&self, thread: &str) -> Vec<(String, String)> {
        self.active_allowances
            .iter()
            .filter_map(|a| {
                if !a.turn_only
                    && a.thread == thread
                    && share_kind_is_capture(&a.kind)
                    && let Some(target) = a.target.as_deref().filter(|t| !t.is_empty())
                {
                    Some((a.kind.clone(), target.to_string()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// All active use (`use_window` or `use_display`) Allowances held by `thread` in Fulcrum.
    /// Returns `(kind, target)` pairs in Fulcrum's stable order.
    pub(crate) fn use_allowances(&self, thread: &str) -> Vec<(String, String)> {
        self.active_allowances
            .iter()
            .filter_map(|a| {
                if !a.turn_only
                    && a.thread == thread
                    && share_kind_is_use(&a.kind)
                    && let Some(target) = a.target.as_deref().filter(|t| !t.is_empty())
                {
                    Some((a.kind.clone(), target.to_string()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// All live turn-scoped (`once`) use shares (`use_window` or `use_display`)
    /// held by `thread` in Fulcrum for the active turn.
    pub(crate) fn turn_uses(&self, thread: &str) -> Vec<(String, String)> {
        self.active_allowances
            .iter()
            .filter_map(|a| {
                if a.turn_only
                    && a.thread == thread
                    && share_kind_is_use(&a.kind)
                    && let Some(target) = a.target.as_deref().filter(|t| !t.is_empty())
                {
                    Some((a.kind.clone(), target.to_string()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Atomically updates active Fulcrum allowances, active window uses, active
    /// capture streams, and global stop state from `shares_changed` / `list_shares`.
    pub(crate) fn set_shares_state(
        &mut self,
        allowances: Vec<ShareAllowance>,
        active_uses: Vec<ActiveWindowUse>,
        active_streams: Vec<ActiveCaptureStream>,
        stopped: bool,
    ) -> bool {
        let before_mark = self.mark;
        let changed = self.active_allowances != allowances
            || self.active_uses != active_uses
            || self.active_streams != active_streams
            || self.hands_stopped != stopped;
        self.active_allowances = allowances;
        self.active_uses = active_uses;
        self.active_streams = active_streams;
        self.hands_stopped = stopped;
        self.refresh_mark();
        changed || self.mark != before_mark
    }

    pub(crate) fn hands_stopped(&self) -> bool {
        self.hands_stopped
    }

    /// Marks the Agent's hands as stopped until Fulcrum reports otherwise.
    pub(crate) fn mark_hands_stopped(&mut self) {
        self.hands_stopped = true;
    }

    pub(crate) fn yolo_mode(&self) -> bool {
        !self.yolo_mode.is_off()
    }

    pub(crate) fn mark_highlighted(&self) -> bool {
        self.take_highlight || !self.active_streams.is_empty()
    }

    pub(crate) fn effective_mark(&self) -> Mark {
        if self.take_highlight && self.mark == Mark::Idle {
            Mark::Looking
        } else {
            self.mark
        }
    }

    /// Sets YOLO mode, when a timed YOLO mode ends, and the threads' root
    /// allowances as Fulcrum holds them. Returns whether anything changed.
    pub(crate) fn set_root_state(&mut self, yolo: bool, until: Option<u64>, allowances: Vec<String>) -> bool {
        let yolo = YoloMode::of(yolo, until);
        let changed = self.yolo_mode != yolo || self.root_allowances != allowances;
        self.yolo_mode = yolo;
        self.root_allowances = allowances;
        changed
    }

    /// Whether the thread in front holds a root allowance.
    pub(crate) fn thread_has_root_allowance(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| self.root_allowances.contains(thread))
    }

    /// What the mark shows of root, beside its state: YOLO mode, or that
    /// some thread holds a root allowance.
    pub(crate) fn root_sign(&self) -> Option<RootSign> {
        if self.yolo_mode() {
            Some(RootSign::Yolo)
        } else if !self.root_allowances.is_empty() {
            Some(RootSign::Allowance)
        } else {
            None
        }
    }

    /// Sets the threads whose asks wait over the Agent's surface. Returns
    /// whether anything the person sees changed.
    /// The threads whose asks wait over the Agent's surface.
    pub(crate) fn ask_threads(&self) -> &[String] {
        &self.ask_threads
    }

    pub(crate) fn set_ask_threads(&mut self, threads: Vec<String>) -> bool {
        let before_mark = self.mark;
        let changed = self.ask_threads != threads;
        self.ask_threads = threads;
        self.refresh_mark();
        changed || self.mark != before_mark
    }

    /// Sets or clears the transient live-take highlight on the bar mark.
    pub(crate) fn set_take_highlight(&mut self, highlight: bool) -> bool {
        if self.take_highlight == highlight {
            return false;
        }
        self.take_highlight = highlight;
        true
    }

    /// The mode the drawer shows: the thread's, or for the drawer's new
    /// thread, the one picked for it or the starting mode.
    pub(crate) fn begin_answer(&mut self, request: &str, answer: &str) -> Option<String> {
        if !self.connected {
            return None;
        }
        let thread = self.thread.clone()?;
        let turn = self
            .turns
            .iter_mut()
            .find(|t| t.requests.iter().any(|r| r.id == request))?;
        let state = turn.state.clone();
        let req = turn.requests.iter_mut().find(|r| r.id == request)?;
        if request_view(&state, req) != RequestView::Waiting || !req.answers.iter().any(|a| a.answer == answer) {
            return None;
        }
        req.sending = Some(answer.to_string());
        Some(thread)
    }

    pub(crate) fn begin_secret_answer(
        &mut self,
        request: &str,
        values: Option<&BTreeMap<String, crowbar_protocol::lever::SecretValue>>,
    ) -> Option<String> {
        if !self.connected {
            return None;
        }
        let thread = self.thread.clone()?;
        let turn = self
            .turns
            .iter_mut()
            .find(|turn| turn.requests.iter().any(|r| r.id == request))?;
        let req = turn.requests.iter_mut().find(|r| r.id == request)?;
        if !req.private() || request_view(&turn.state, req) != RequestView::Waiting {
            return None;
        }
        let fields = &req.secret.as_ref()?.fields;
        if let Some(values) = values
            && (values.keys().any(|key| !fields.iter().any(|field| &field.name == key))
                || fields.iter().any(|field| {
                    let value = values.get(&field.name).map_or("", |v| v.as_str());
                    !crowbar_protocol::lever::valid_secret_field(value) || (!field.optional && value.is_empty())
                }))
        {
            return None;
        }
        req.sending = Some(if values.is_some() { "provided" } else { "declined" }.into());
        Some(thread)
    }

    pub(crate) fn keep_note_edits(&mut self, request: &str, note: &crowbar_protocol::lever::NoteDraft) {
        let mut requests = self.turns.iter_mut().flat_map(|turn| &mut turn.requests);
        if let Some(req) = requests.find(|req| req.id == request && req.note.is_some()) {
            req.note = Some(Box::new(note.clone()));
        }
    }

    pub(crate) fn begin_thread_answer(&mut self, request: &str, answer: &str) -> Option<String> {
        if !self.connected {
            return None;
        }
        let thread = self.thread.clone()?;
        let turn = self
            .turns
            .iter_mut()
            .find(|turn| turn.requests.iter().any(|r| r.id == request))?;
        let req = turn.requests.iter_mut().find(|r| r.id == request)?;
        let open = if answer == crowbar_protocol::lever::TAKE_BACK {
            turn.state == crate::agent::TurnState::Working && req.choice.as_ref().is_some_and(|choice| choice.readable)
        } else {
            request_view(&turn.state, req) == RequestView::Waiting
        };
        if !(req.chooses_thread() || req.suggests_note()) || !open || req.sending.is_some() {
            return None;
        }
        req.sending = Some(answer.to_owned());
        Some(thread)
    }

    /// The person answered a structured question request.
    pub(crate) fn begin_answer_question(
        &mut self,
        request: &str,
        responses: &BTreeMap<String, String>,
    ) -> Option<String> {
        if !self.connected || responses.is_empty() {
            return None;
        }
        let thread = self.thread.clone()?;
        let turn = self
            .turns
            .iter_mut()
            .find(|t| t.requests.iter().any(|r| r.id == request))?;
        let state = turn.state.clone();
        let req = turn.requests.iter_mut().find(|r| r.id == request)?;
        if request_view(&state, req) != RequestView::Waiting || req.kind != "question" {
            return None;
        }
        let summary = if responses.len() == 1 {
            responses
                .values()
                .next()
                .cloned()
                .unwrap_or_else(|| "reply".to_string())
        } else {
            format!("{} answers", responses.len())
        };
        req.sending = Some(summary);
        Some(thread)
    }

    /// The person answered an inline Share request. Returns its thread and what it asked for.
    pub(crate) fn begin_answer_share(&mut self, request: &str, answer: &str) -> Option<(String, ShareRequest)> {
        if !self.connected || !matches!(answer, "once" | "allowance" | "no") {
            return None;
        }
        let thread = self.thread.clone()?;
        let turn = self
            .turns
            .iter_mut()
            .find(|t| t.share_requests.iter().any(|r| r.id == request))?;
        let state = turn.state.clone();
        let req = turn.share_requests.iter_mut().find(|r| r.id == request)?;
        if share_request_view(&state, req) != RequestView::Waiting {
            return None;
        }
        req.sending = Some(answer.to_string());
        req.error = None;
        Some((thread, req.clone()))
    }

    /// Records a Fulcrum grant failure on a pending inline Share card or the drawer banner.
    pub(crate) fn share_grant_failed(&mut self, request: Option<&str>, message: String) -> bool {
        if let Some(req_id) = request {
            for turn in &mut self.turns {
                if let Some(req) = turn.share_requests.iter_mut().find(|r| r.id == req_id) {
                    req.sending = None;
                    req.error = Some(message);
                    return true;
                }
            }
        } else {
            self.sending.message = None;
        }
        self.error = Some(message);
        true
    }
}
