// SPDX-License-Identifier: MIT

use super::Updates;
use crowbar_actions::software::updates::{ReadyUpdates, UpdateReport};
use gpui::Context;

impl Updates {
    pub(crate) fn pose(
        &mut self,
        report: Option<UpdateReport>,
        ready: ReadyUpdates,
        snapshots: &[&str],
        cx: &mut Context<Self>,
    ) {
        self.report = report.unwrap_or_else(|| UpdateReport::of(None));
        self.ready = ready;
        self.snapshots = snapshots.iter().map(ToString::to_string).collect();
        cx.notify();
    }

    #[cfg(feature = "gallery")]
    pub(crate) fn pose_a_restore(&mut self, label: &str, cx: &mut Context<Self>) {
        self.goes_back_to = Some(label.to_owned());
        cx.notify();
    }
}
