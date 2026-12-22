use crate::{
    State,
    identity::CaptureOwner,
    model::{capture::CaptureSourceKind, ids::SurfaceId, scene::Scene, shares::ShareTarget},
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

    /// The native pixel size of `source`, if `owner` may capture it now.
    pub(super) fn capture_source_size(&self, owner: CaptureOwner, source: CaptureSourceKind) -> Option<(i32, i32)> {
        match owner {
            CaptureOwner::Thread(socket) => self.thread_source_size(socket, source),
            CaptureOwner::Recorder => self.recorder_source_size(source),
            CaptureOwner::ThreadRecording(recording) => self
                .recording_goes_on(recording)
                .then(|| self.recorder_source_size(source))
                .flatten(),
        }
    }

    /// What a frame of `source` shows `owner` now, in native pixels.
    pub(super) fn capture_scene(
        &self,
        owner: CaptureOwner,
        source: CaptureSourceKind,
        paint_cursors: bool,
    ) -> Option<Scene> {
        match (owner, source) {
            (CaptureOwner::Thread(_), CaptureSourceKind::Output(number)) => {
                self.display_capture_scene_native(number, paint_cursors, false)
            }
            (CaptureOwner::ThreadRecording(_), CaptureSourceKind::Output(number)) => {
                self.display_capture_scene_native(number, paint_cursors, true)
            }
            (CaptureOwner::Recorder, CaptureSourceKind::Output(number)) => {
                self.recording_scene(number, None, paint_cursors)
            }
            (CaptureOwner::Recorder, CaptureSourceKind::Region(number, region)) => {
                self.recording_scene(number, Some(region), paint_cursors)
            }
            (_, CaptureSourceKind::Window(surface)) => self.window_capture_scene_native(surface, owner, paint_cursors),
            (CaptureOwner::Thread(_) | CaptureOwner::ThreadRecording(_), CaptureSourceKind::Region(..))
            | (_, CaptureSourceKind::Closed) => None,
        }
    }

    /// The person records any display, region, or mapped window of theirs,
    /// and nothing while the desktop is locked.
    fn recorder_source_size(&self, source: CaptureSourceKind) -> Option<(i32, i32)> {
        if self.locked() {
            return None;
        }
        let area = match source {
            CaptureSourceKind::Output(number) => self.recorded_area(number, None)?,
            CaptureSourceKind::Region(number, region) => self.recorded_area(number, Some(region))?,
            CaptureSourceKind::Window(surface) => {
                return self.window_capture_pixel_size(surface, CaptureOwner::Recorder);
            }
            CaptureSourceKind::Closed => return None,
        };
        Some((area.width, area.height))
    }

    fn thread_source_size(&self, thread_socket: u64, source: CaptureSourceKind) -> Option<(i32, i32)> {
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
                self.window_capture_pixel_size(surface, CaptureOwner::Thread(thread_socket))
            }
            CaptureSourceKind::Region(..) | CaptureSourceKind::Closed => None,
        }
    }

    pub(super) fn capture_source_outline_visible(&self, source: CaptureSourceKind) -> bool {
        match source {
            CaptureSourceKind::Output(_) => !self.locked(),
            CaptureSourceKind::Window(surface) => !self.locked() && self.window_is_shown(surface),
            CaptureSourceKind::Region(..) | CaptureSourceKind::Closed => false,
        }
    }
}
