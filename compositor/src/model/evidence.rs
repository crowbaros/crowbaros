use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use crate::model::ids::SurfaceId;

/// The longest a shell `launching` mark stays live before it is dropped.
pub(crate) const LAUNCHING_MAX_AGE: Duration = Duration::from_secs(60);

/// The last change to the workspaces, and the layers that drew since.
pub(crate) struct WorkspacesChanged {
    pub(crate) at: Instant,
    pub(crate) drawn: Vec<(String, Duration)>,
}

/// The commits of one window or layer, and how many the last report that named it gave.
#[derive(Default)]
struct Commits {
    made: u64,
    reported: u64,
    window: Option<SurfaceId>,
}

/// Commit counts, workspace-change redraw timings, the shell's last
/// `launching` mark, and the surfaces waiting for their first frame to reach
/// a display.
#[derive(Default)]
pub(crate) struct Evidence {
    commits: BTreeMap<String, Commits>,
    last_report: Option<Instant>,
    workspaces_changed: Option<WorkspacesChanged>,
    launching: Option<Instant>,
    pending_first_draws: BTreeMap<u64, Vec<SurfaceId>>,
    #[cfg(any(test, feature = "test-support"))]
    first_frames_shown: Vec<String>,
    #[cfg(any(test, feature = "test-support"))]
    reports: Vec<String>,
}

impl Evidence {
    /// Counts a commit of a layer, or of `window`.
    pub(crate) fn record_commit(&mut self, label: String, window: Option<SurfaceId>) {
        let commits = self.commits.entry(label).or_default();
        commits.made += 1;
        commits.window = window;
    }

    /// The total of each window and layer that committed since the last call. A window that is no
    /// longer `open` is given a last time if it committed, and then forgotten.
    pub(crate) fn take_commits(&mut self, open: impl Fn(SurfaceId) -> bool) -> Vec<(String, u64)> {
        let mut changed = Vec::new();
        self.commits.retain(|label, commits| {
            if commits.reported < commits.made {
                commits.reported = commits.made;
                changed.push((label.clone(), commits.made));
            }
            commits.window.is_none_or(&open)
        });
        changed
    }

    pub(crate) fn report_due(&mut self, now: Instant, every: Duration) -> bool {
        if self.last_report.is_some_and(|last| now.duration_since(last) < every) {
            return false;
        }
        self.last_report = Some(now);
        true
    }

    pub(crate) fn note_workspaces_changed(&mut self, at: Instant) {
        self.workspaces_changed = Some(WorkspacesChanged { at, drawn: Vec::new() });
    }

    pub(crate) fn workspaces_changed_mut(&mut self) -> Option<&mut WorkspacesChanged> {
        self.workspaces_changed.as_mut()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn drawn_since_workspaces_changed(&self) -> Vec<(String, Duration)> {
        self.workspaces_changed
            .as_ref()
            .map_or_else(Vec::new, |changed| changed.drawn.clone())
    }

    pub(crate) fn note_launching(&mut self, at: Instant) {
        self.launching = Some(at);
    }

    pub(crate) fn take_launching(&mut self, now: Instant) -> Option<Duration> {
        let at = self.launching.take()?;
        let elapsed = now.saturating_duration_since(at);
        (elapsed <= LAUNCHING_MAX_AGE).then_some(elapsed)
    }

    pub(crate) fn queue_first_draw(&mut self, output: u64, surface: SurfaceId) {
        let queued = self.pending_first_draws.entry(output).or_default();
        if !queued.contains(&surface) {
            queued.push(surface);
        }
    }

    pub(crate) fn take_first_draws(&mut self, output: u64) -> Vec<SurfaceId> {
        self.pending_first_draws.remove(&output).unwrap_or_default()
    }

    pub(crate) fn forget_output(&mut self, output: u64) {
        self.pending_first_draws.remove(&output);
    }

    pub(crate) fn forget_surface(&mut self, surface: SurfaceId) {
        self.pending_first_draws.retain(|_, queued| {
            queued.retain(|&id| id != surface);
            !queued.is_empty()
        });
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn record_first_frame_shown(&mut self, line: String) {
        self.first_frames_shown.push(line);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn record_report(&mut self, line: String) {
        self.reports.push(line);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn reports(&self) -> Vec<String> {
        self.reports.clone()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn first_frames_shown(&self) -> Vec<String> {
        self.first_frames_shown.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_only_what_committed_since_the_last_and_forgets_a_closed_window() {
        let mut evidence = Evidence::default();
        let commit = |evidence: &mut Evidence, label: &str, window| evidence.record_commit(label.into(), window);
        let given = |label: &str, total| (label.to_string(), total);

        commit(&mut evidence, "layer bar", None);
        commit(&mut evidence, "window 0x7 foot", Some(7));
        commit(&mut evidence, "window 0x7 foot", Some(7));
        assert_eq!(
            evidence.take_commits(|_| true),
            [given("layer bar", 1), given("window 0x7 foot", 2)]
        );
        assert_eq!(evidence.take_commits(|_| true), []);

        commit(&mut evidence, "layer bar", None);
        assert_eq!(evidence.take_commits(|_| true), [given("layer bar", 2)]);

        commit(&mut evidence, "window 0x7 foot", Some(7));
        assert_eq!(evidence.take_commits(|_| false), [given("window 0x7 foot", 3)]);
        assert_eq!(evidence.commits.keys().collect::<Vec<_>>(), ["layer bar"]);
    }

    #[test]
    fn launching_mark_is_consumed_once_and_dropped_after_sixty_seconds() {
        let mut evidence = Evidence::default();
        let start = Instant::now();

        evidence.note_launching(start);
        assert_eq!(
            evidence.take_launching(start + Duration::from_millis(250)),
            Some(Duration::from_millis(250))
        );
        assert_eq!(evidence.take_launching(start + Duration::from_millis(300)), None);

        evidence.note_launching(start);
        assert_eq!(
            evidence.take_launching(start + LAUNCHING_MAX_AGE),
            Some(LAUNCHING_MAX_AGE)
        );

        evidence.note_launching(start);
        assert_eq!(
            evidence.take_launching(start + LAUNCHING_MAX_AGE + Duration::from_millis(1)),
            None
        );
        assert_eq!(evidence.take_launching(start), None);
    }
}
