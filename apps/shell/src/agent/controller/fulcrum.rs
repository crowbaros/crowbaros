// SPDX-License-Identifier: MIT
use super::*;
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance, Snapshot};

impl AgentController {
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
        if mark_changed || stream_changed {
            effects.push(AgentEffect::NotifyMarkOverlay);
            effects.push(AgentEffect::RefreshWindows);
        }
        if changed && self.drawer_up {
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        }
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
