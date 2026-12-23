use crate::{event_loop::TimerId, model::ids::ClientId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrialPhase {
    Testing,
    Restoring,
    RestoreRefused,
}

#[derive(Clone, Debug)]
pub(crate) struct ModeTrial {
    pub(crate) previous: (i32, i32, i32),
    pub(crate) applied: (i32, i32, i32),
    pub(crate) positions: Vec<(u64, (i32, i32))>,
    pub(crate) deadline_ns: u64,
    pub(crate) timer: TimerId,
    pub(crate) phase: TrialPhase,
    pub(crate) restore_failures: usize,
}

impl ModeTrial {
    pub(crate) fn reverting(&self) -> bool {
        self.phase != TrialPhase::Testing
    }

    pub(crate) fn restore_mode(
        &self,
        offered: &[(i32, i32, i32)],
        preferred: Option<(i32, i32, i32)>,
    ) -> (i32, i32, i32) {
        const RESTORE_ATTEMPTS: usize = 3;
        if self.restore_failures < RESTORE_ATTEMPTS {
            return self.previous;
        }
        let mut attempts = vec![self.previous; RESTORE_ATTEMPTS];
        for mode in [preferred, offered.first().copied()].into_iter().flatten() {
            if mode != self.applied && offered.contains(&mode) && !attempts.contains(&mode) {
                attempts.push(mode);
            }
        }
        attempts[self.restore_failures % attempts.len()]
    }
}

#[derive(Clone, Debug)]
pub struct Output {
    pub number: u64,
    pub name: String,
    /// What the layout is kept by: the monitor's identity, or its name
    /// where the backend knows no other, with the name added for a twin of
    /// a monitor of the same identity (see `State::layout_key`).
    pub identity: String,
    /// The modes it can show: width, height, and refresh in millihertz.
    pub modes: Vec<(i32, i32, i32)>,
    /// In pixels: its mode.
    pub size: (i32, i32),
    /// In millihertz.
    pub refresh: i32,
    /// Its top-left corner on the desktop.
    pub position: (i32, i32),
    /// Its scale in 120ths: from 120 to 360, in steps of 6.
    pub scale_120: u32,
    pub(crate) physical_mm: (u32, u32),
    pub(crate) scale_explicit: bool,
    pub(crate) mode_unconfirmed: bool,
    pub(crate) trial: Option<ModeTrial>,
    pub(crate) frame_retry: Option<TimerId>,
    /// The scale rounded up, as `wl_output.scale` says it.
    pub scale: i32,
    pub global: u32,
    pub(crate) redraw: crate::model::redraw::Redraw,
    /// How many times it was drawn, or looked at for drawing.
    pub(crate) draws: u64,
    /// The last draw the display showed, by its number in `draws`.
    pub(crate) presented: u64,
    /// The draw on its way to the display, which will say when it shows it.
    /// A backend whose session pauses says so too, though the frame never
    /// shows: another virtual terminal shows instead of the desktop, so the
    /// desktop is off the display all the same.
    pub(crate) flipping: Option<u64>,
    /// Presentation feedback for the frame on its way to the display.
    pub(crate) presenting: Vec<(ClientId, u32)>,
}

/// The scale every output starts at, in 120ths.
pub(crate) const SCALE_ONE: u32 = 120;
/// The largest scale an output may take, in 120ths (300%).
pub(crate) const SCALE_MAX: u32 = 3 * SCALE_ONE;
/// One 5% display scale step, in 120ths.
pub(crate) const SCALE_STEP: u32 = 6;

/// Whether `scale_120` is a valid output scale (100% through 300% in 5% steps).
pub(crate) fn valid_scale_120(scale_120: u32) -> bool {
    (SCALE_ONE..=SCALE_MAX).contains(&scale_120) && scale_120.is_multiple_of(SCALE_STEP)
}

/// The farthest a display's top-left corner may be from the desktop's origin
/// on either axis, in logical pixels.
pub(crate) const PLACE_LIMIT: i32 = 1_000_000;

/// The place `x` and `y` name, or `None` where either is past
/// [`PLACE_LIMIT`].
pub(crate) fn valid_place(x: i64, y: i64) -> Option<(i32, i32)> {
    let axis = |at: i64| {
        i32::try_from(at)
            .ok()
            .filter(|at| (-PLACE_LIMIT..=PLACE_LIMIT).contains(at))
    };
    Some((axis(x)?, axis(y)?))
}

impl Output {
    pub(crate) fn set_scale(&mut self, scale_120: u32, explicit: bool) {
        self.scale_120 = scale_120;
        self.scale = scale_120.div_ceil(SCALE_ONE) as i32;
        self.scale_explicit = explicit;
    }

    pub(crate) fn mode(&self) -> (i32, i32, i32) {
        (self.size.0, self.size.1, self.refresh)
    }

    /// Its size on the desktop: its pixels over its scale.
    pub fn logical_size(&self) -> (i32, i32) {
        let scale = i64::from(self.scale_120.max(1));
        let over = |pixels: i32| ((i64::from(pixels) * 120 + scale / 2) / scale) as i32;
        (over(self.size.0), over(self.size.1))
    }

    /// The rectangle it covers on the desktop.
    pub fn rect(&self) -> crate::geometry::Rect {
        let (width, height) = self.logical_size();
        crate::geometry::Rect::new(self.position.0, self.position.1, width, height)
    }
}
