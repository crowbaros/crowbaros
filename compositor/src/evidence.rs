//! What the compositor shows it did, for the checks that run it: how many
//! commits each window and layer has made, how many frames it drew, and when
//! each window's or layer's first frame reached a display.
//!
//! The commit report is written after a commit or a frame, and at most every
//! [`EVERY`], so a still desktop, which commits nothing and draws nothing,
//! writes nothing, and no timer wakes the compositor for it. It gives the total
//! of each window and layer that committed since the report before, so the last
//! report that names one has its total. CrowbarOS's desktop check reads it, as
//! it read the spike's:
//!
//! ```text
//! commits so far: layer crowbaros-bar: 3, window 0x7 foot: 12 frames=41
//! ```
//!
//! After the workspace showing changes, or a window moves to another, each
//! layer's first commit that changes what it shows is logged with the time
//! since, as the bar's showing it (#273):
//!
//! ```text
//! layer crowbaros-bar drew 9.6 ms after the workspaces changed
//! ```
//!
//! Once per window or layer surface, when the first frame holding it reaches
//! a display, Fulcrum logs the time since its client connected, since its
//! first counted commit, and (for the first window shown after the shell's
//! `launching` request, within 60 s) since that request:
//!
//! ```text
//! first frame shown: window 0x95 chromium pid=29627 415.7 ms after its client connected, 45.7 ms after its first commit, 591.3 ms after the shell said it is launching
//! ```
//!
//! When a kept layer surface is unmapped and mapped again, the first frame
//! holding it after the remap logs:
//!
//! ```text
//! layer crowbaros-launcher shown again pid=29425 4.2 ms after its first commit
//! ```

use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

use crate::{
    State, log,
    model::{
        ids::{SurfaceId, window_id},
        surface::ShownState,
    },
};

/// The least time between two reports.
pub(crate) const EVERY: Duration = Duration::from_secs(5);

impl State {
    /// A window's or a layer surface's root committed.
    pub(crate) fn count_commit(&mut self, surface: SurfaceId) {
        let root = self.root_of(surface);
        let (label, mapped, window) = if let Some(layer) = self.layer_of(root) {
            (format!("layer {}", layer.namespace), layer.mapped, None)
        } else if self.window_stack().iter().any(|window| window.surface == root) {
            let app_id = self.xdg_surface(root).map_or("", |xdg| xdg.toplevel.app_id.as_str());
            (format!("window {} {app_id}", window_id(root)), true, Some(root))
        } else {
            return;
        };
        let damaged = self
            .surfaces
            .get(&root)
            .is_some_and(crate::model::surface::Surface::damaged_by_last_commit);
        if mapped
            && let Some(root_surface) = self.surfaces.get_mut(&root)
            && root_surface.first_counted_commit.is_none()
        {
            root_surface.first_counted_commit = Some(Instant::now());
        }
        if label.starts_with("layer ")
            && damaged
            && let Some(changed) = self.evidence.workspaces_changed_mut()
            && !changed.drawn.iter().any(|(drawn, _)| *drawn == label)
        {
            let after = changed.at.elapsed();
            log::info!(
                "{label} drew {:.1} ms after the workspaces changed",
                after.as_secs_f64() * 1000.0
            );
            changed.drawn.push((label.clone(), after));
        }
        self.evidence.record_commit(label, window);
        self.report();
    }

    /// The workspace showing changed, or a window moved to another.
    pub(crate) fn note_workspaces_changed(&mut self) {
        self.evidence.note_workspaces_changed(Instant::now());
    }

    /// The shell said it is about to start an app.
    pub(crate) fn note_launching(&mut self) {
        self.evidence.note_launching(Instant::now());
    }

    /// Queues each unshown window or layer root drawn in this pass on `output`
    /// so [`State::log_first_frames`] logs it once the display shows the frame.
    pub(crate) fn note_first_draws(&mut self, output: u64, surfaces: &[SurfaceId]) {
        let locked = self.locked();
        for &surface in surfaces {
            if locked && !self.is_lock_screen(surface) {
                continue;
            }
            let is_window = self.window_stack().iter().any(|window| window.surface == surface);
            let is_layer = self.layer_of(surface).is_some_and(|layer| layer.mapped);
            if !is_window && !is_layer {
                continue;
            }
            if self
                .surfaces
                .get(&surface)
                .is_some_and(|state| state.shown != ShownState::Shown)
            {
                self.evidence.queue_first_draw(output, surface);
            }
        }
    }

    /// Logs each queued window or layer surface on `output` once, as its first
    /// frame reaches the screen.
    pub(crate) fn log_first_frames(&mut self, output: u64) {
        let queued = self.evidence.take_first_draws(output);
        if queued.is_empty() {
            return;
        }
        let now = Instant::now();
        for surface in queued {
            let Some(state) = self.surfaces.get(&surface) else {
                continue;
            };
            if state.shown == ShownState::Shown {
                continue;
            }
            let shown_state = state.shown;
            let client_id = state.client;
            let first_commit = state.first_counted_commit;
            let (label, is_window) = if let Some(layer) = self.layer_of(surface).filter(|layer| layer.mapped) {
                (format!("layer {}", layer.namespace), false)
            } else if self.window_stack().iter().any(|window| window.surface == surface) {
                let app_id = self.xdg_surface(surface).map_or("", |xdg| xdg.toplevel.app_id.as_str());
                let label = if app_id.is_empty() {
                    format!("window {}", window_id(surface))
                } else {
                    format!("window {} {app_id}", window_id(surface))
                };
                (label, true)
            } else {
                continue;
            };
            let Some(client) = self.client(client_id) else {
                continue;
            };
            let pid = client.pid.unwrap_or(0);
            let after_connect = now.saturating_duration_since(client.connected_at);
            let after_commit = first_commit.map(|at| now.saturating_duration_since(at));
            let reshow = shown_state == ShownState::ReshowPending;
            let after_launching = if is_window {
                self.evidence.take_launching(now)
            } else {
                None
            };
            if let Some(state) = self.surfaces.get_mut(&surface) {
                state.shown = ShownState::Shown;
            }
            let line = if reshow {
                let mut line = format!("{label} shown again pid={pid}");
                if let Some(after_commit) = after_commit {
                    let _ = write!(
                        line,
                        " {:.1} ms after its first commit",
                        after_commit.as_secs_f64() * 1000.0
                    );
                }
                line
            } else {
                let mut line = format!(
                    "first frame shown: {label} pid={pid} {:.1} ms after its client connected",
                    after_connect.as_secs_f64() * 1000.0
                );
                if let Some(after_commit) = after_commit {
                    let _ = write!(
                        line,
                        ", {:.1} ms after its first commit",
                        after_commit.as_secs_f64() * 1000.0
                    );
                }
                if let Some(after_launching) = after_launching {
                    let _ = write!(
                        line,
                        ", {:.1} ms after the shell said it is launching",
                        after_launching.as_secs_f64() * 1000.0
                    );
                }
                line
            };
            log::info!("{line}");
            #[cfg(any(test, feature = "test-support"))]
            self.evidence.record_first_frame_shown(line);
        }
    }

    /// Drops any pending first-frame entries queued on a removed output.
    pub(crate) fn forget_output_first_draws(&mut self, output: u64) {
        self.evidence.forget_output(output);
    }

    /// Drops any pending first-frame entries queued for `surface`.
    pub(crate) fn forget_surface_first_draws(&mut self, surface: SurfaceId) {
        self.evidence.forget_surface(surface);
    }

    /// The layers that drew since the workspaces last changed, and how long
    /// after the change each did.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn drawn_since_workspaces_changed(&self) -> Vec<(String, Duration)> {
        self.evidence.drawn_since_workspaces_changed()
    }

    /// Every `first frame shown:` and `layer ... shown again` line logged since
    /// the compositor started.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn first_frames_shown(&self) -> Vec<String> {
        self.evidence.first_frames_shown()
    }

    /// Backdates the `launching` mark by `age` so tests can verify expiry
    /// without waiting a minute. Returns `false` if the monotonic clock has
    /// not yet reached `age`.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn backdate_launching(&mut self, age: Duration) -> bool {
        let Some(past) = Instant::now().checked_sub(age) else {
            return false;
        };
        self.evidence.note_launching(past);
        true
    }

    /// After a commit or a frame: reports, if the last report is old enough.
    pub(crate) fn report(&mut self) {
        if !self.evidence.report_due(Instant::now(), EVERY) {
            return;
        }
        let line = self.commit_report();
        log::info!("{line}");
        #[cfg(any(test, feature = "test-support"))]
        self.evidence.record_report(line);
    }

    /// Every `commits so far:` line logged since the compositor started.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn commit_reports(&self) -> Vec<String> {
        self.evidence.reports()
    }

    /// The next report's line, as it is logged.
    #[doc(hidden)]
    pub fn commit_report(&mut self) -> String {
        let surfaces = &self.surfaces;
        let commits: Vec<String> = self
            .evidence
            .take_commits(|window| surfaces.contains_key(&window))
            .iter()
            .map(|(label, total)| format!("{label}: {total}"))
            .collect();
        let gap = if commits.is_empty() { "" } else { " " };
        format!(
            "commits so far: {}{gap}frames={}",
            commits.join(", "),
            self.redraws.frames_drawn()
        )
    }
}
