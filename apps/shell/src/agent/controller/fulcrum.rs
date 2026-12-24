// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::types::AgentCommand;
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance, Snapshot};

impl AgentController {
    /// Forgets what Fulcrum was told of threads' titles, so each is told
    /// again.
    pub(super) fn forget_told_titles(&mut self) {
        self.told_titles.clear();
    }

    /// Tells Fulcrum the title of each thread whose ask waits, and of
    /// `also`, where it differs from what Fulcrum was last told, so the asks
    /// that name a thread name it by its title too.
    pub(super) fn tell_thread_titles(&mut self, also: Option<&str>, effects: &mut Vec<AgentEffect>) {
        let threads: Vec<String> = self
            .state
            .ask_threads()
            .iter()
            .map(String::as_str)
            .chain(also)
            .map(str::to_string)
            .collect();
        for thread in threads {
            let title = self.thread_title(&thread);
            if self.told_titles.get(&thread).map_or("", String::as_str) != title {
                self.told_titles.insert(thread.clone(), title.clone());
                effects.push(AgentEffect::Root(RootOp::ThreadTitle(thread, title)));
            }
        }
    }

    /// `thread`'s title, or an empty one where it has none yet.
    pub(super) fn thread_title(&self, thread: &str) -> String {
        let listed = self
            .state
            .threads()
            .iter()
            .find(|listed| listed.thread == thread)
            .map(|listed| listed.title.as_str());
        let open = (self.state.thread() == Some(thread))
            .then(|| self.state.title())
            .flatten();
        listed
            .into_iter()
            .chain(open)
            .map(str::trim)
            .find(|title| !title.is_empty())
            .unwrap_or_default()
            .to_string()
    }

    pub(super) fn apply_shares_state(
        &mut self,
        allowances: Vec<ShareAllowance>,
        active_uses: Vec<ActiveWindowUse>,
        active_streams: Vec<ActiveCaptureStream>,
        stopped: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        let confirmed_pending = self.shares.fulcrum_reported(&allowances);
        let prev_mark = self.state.mark();
        let was_stopping = self.stopping();
        let prev_stream_active = self.state.any_capture_stream_active();
        if stopped {
            self.stop_unconfirmed = false;
        }
        let stopped = stopped || self.stop_unconfirmed;
        let changed = self
            .state
            .set_shares_state(allowances, active_uses, active_streams, stopped)
            || confirmed_pending;
        let mark_changed = self.state.mark() != prev_mark;
        let stream_changed = self.state.any_capture_stream_active() != prev_stream_active;
        if mark_changed {
            effects.push(AgentEffect::LogMarkChange {
                prev: prev_mark,
                next: self.state.mark(),
            });
        }
        effects.push(AgentEffect::SyncMarkOverlay);
        if mark_changed || stream_changed || was_stopping != self.stopping() {
            effects.push(AgentEffect::NotifyMarkOverlay);
            effects.push(AgentEffect::RefreshWindows);
        }
        if changed && self.drawer_up {
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    pub(super) fn dispatch(&mut self, command: AgentCommand, grants: Vec<ShareGrant>, shares: bool) -> AgentEffect {
        if self.resumes_hands() {
            AgentEffect::ResumeAndSend { grants, command }
        } else if shares || self.state.follows_another_send() {
            AgentEffect::SendWithShare { grants, command }
        } else {
            AgentEffect::SendLeverCommand(command)
        }
    }

    fn resumes_hands(&mut self) -> bool {
        let stopped = self.state.hands_stopped();
        if stopped {
            // Keep `hands_stopped` until Fulcrum confirms `stopped: false` so a failed resume retries on next send.
            self.stop_unconfirmed = false;
        }
        stopped
    }

    pub(super) fn stop_all_hands(&mut self, effects: &mut Vec<AgentEffect>) {
        self.state.mark_hands_stopped();
        self.stop_unconfirmed = true;
        effects.push(AgentEffect::StopAgentHands);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::SyncMarkOverlay);
        effects.push(AgentEffect::NotifyMarkOverlay);
        effects.push(AgentEffect::RefreshWindows);
    }

    pub(crate) fn quote_window(&self) -> Option<&ShareableWindow> {
        if self.state.list_view() || self.state.is_busy() {
            return None;
        }
        self.desktop.source_window(self.state.thread()?)
    }

    pub(super) fn forget_quote_window(&mut self, thread: &str) {
        self.desktop.forget_source(thread);
    }

    pub(super) fn apply_desktop_snapshot(&mut self, snapshot: Snapshot, displays: Vec<String>) -> bool {
        let mut changed = self.desktop.apply_desktop_snapshot(snapshot, displays);
        if self.shares.prune_stale_visual_targets(&self.desktop) {
            changed = true;
        }
        changed
    }

    pub(super) fn apply_authoritative_displays(&mut self, displays: Vec<String>) -> bool {
        let mut changed = self.desktop.apply_authoritative_displays(displays);
        if self.shares.prune_stale_visual_targets(&self.desktop) {
            changed = true;
        }
        changed
    }
}
