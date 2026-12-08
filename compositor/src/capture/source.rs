use crate::{
    State,
    model::{
        capture::CaptureSourceKind,
        ids::SurfaceId,
        shares::{CaptureOutlineTarget, ShareTarget},
    },
};

impl State {
    /// Whether `thread` may currently see/capture `surface` (desktop unlocked,
    /// non-Agent mapped window, authorized by share/allowance/use/YOLO).
    pub(crate) fn thread_can_see_window(&self, thread: &str, surface: SurfaceId) -> bool {
        // Threads can always see their own windows regardless of shares or lock state (`agent_workspaces.rs`).
        if self.thread_owns_window(thread, surface) {
            return true;
        }
        if self.locked() {
            return false;
        }
        let exists = self
            .window_stack()
            .iter()
            .any(|w| w.surface == surface && !self.is_agent_window(w.surface));
        if !exists {
            return false;
        }
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        self.shares.is_capture_authorized_wayland(
            thread,
            &ShareTarget::Window(surface),
            disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
            self.workspace(),
        )
    }

    /// Whether `thread` may currently capture output `output_number`.
    pub(crate) fn thread_can_see_output(&self, thread: &str, output_number: u64) -> Option<String> {
        if self.locked() {
            return None;
        }
        let output = self.outputs().iter().find(|o| o.number == output_number)?;
        let target = ShareTarget::Display(output.name.clone());
        // Display shares pinned to a human workspace apply only while that workspace is shown, not during an agent visit.
        if self
            .shares
            .is_capture_authorized_wayland(thread, &target, None, self.workspace_on_output(output_number))
        {
            Some(output.name.clone())
        } else {
            None
        }
    }

    /// Computes the native pixel buffer size of `source` if `thread_socket` is
    /// currently authorized to capture it and the desktop is unlocked.
    pub(super) fn capture_source_size(&self, thread_socket: u64, source: CaptureSourceKind) -> Option<(i32, i32)> {
        let thread_id = self.thread_id_for_socket(thread_socket)?;
        if self.locked()
            && !matches!(source, CaptureSourceKind::Window(surface) if self.thread_owns_window(thread_id, surface))
        {
            return None;
        }
        match source {
            CaptureSourceKind::Output(number) => {
                self.thread_can_see_output(thread_id, number)?;
                let output = self.outputs().iter().find(|o| o.number == number)?;
                (output.size.0 > 0 && output.size.1 > 0).then_some(output.size)
            }
            CaptureSourceKind::Window(surface) => {
                if !self.thread_can_see_window(thread_id, surface) {
                    return None;
                }
                self.window_capture_pixel_size(surface)
            }
            CaptureSourceKind::Closed => None,
        }
    }

    pub(super) fn capture_source_outline_target(&self, source: CaptureSourceKind) -> Option<CaptureOutlineTarget> {
        match source {
            CaptureSourceKind::Window(surface) => Some(CaptureOutlineTarget::Window(surface)),
            CaptureSourceKind::Output(number) => self
                .outputs()
                .iter()
                .find(|o| o.number == number)
                .map(|o| CaptureOutlineTarget::Display(o.name.clone())),
            CaptureSourceKind::Closed => None,
        }
    }

    pub(super) fn capture_source_outline_visible(&self, source: CaptureSourceKind) -> bool {
        match source {
            CaptureSourceKind::Output(_) => !self.locked(),
            CaptureSourceKind::Window(surface) => !self.locked() && self.window_is_shown(surface),
            CaptureSourceKind::Closed => false,
        }
    }
}
