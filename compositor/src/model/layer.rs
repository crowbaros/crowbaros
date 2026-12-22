use std::time::{Duration, Instant};

use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1;

use crate::{
    geometry::Rect,
    model::{
        agent::{ASK_NAMESPACE, ASK_NAMESPACE_PREFIX, MARK_NAMESPACE},
        ids::{ClientId, SurfaceId},
        lock::LOCK_NAMESPACE,
    },
};

pub(crate) const CAPTURE_NAMESPACE: &str = "crowbaros-capture";
pub(crate) const CAPTURE_NOTICE_NAMESPACE: &str = "crowbaros-capture-notice";
pub(crate) const CAPTURE_PINS_NAMESPACE: &str = "crowbaros-capture-pins";
pub(crate) const LAUNCHER_NAMESPACE: &str = "crowbaros-launcher";
pub(crate) const NOTIFICATIONS_NAMESPACE: &str = "crowbaros-notifications";
pub(crate) const RECORDING_CAMERA_NAMESPACE: &str = "crowbaros-recording-camera";
pub(crate) const RECORDING_COUNTDOWN_NAMESPACE: &str = "crowbaros-recording-countdown";
pub(crate) const RECORDING_FLOATING_MARK_NAMESPACE: &str = "crowbaros-recording-floating-mark";
pub(crate) const RECORDING_MARK_NAMESPACE: &str = "crowbaros-recording-mark";
pub(crate) const RECORDING_MENU_NAMESPACE: &str = "crowbaros-recording-menu";

/// Whether a recording leaves out the layer of this name, and its popups:
/// the marks, menu and countdown of the recording itself and its preview of the
/// camera, which the recorder draws into the video, notification cards, the
/// lock screen, any ask, and the screenshot picker, its editor, and its result
/// card, whose picture of the display holds whatever the others show. A pinned
/// picture stays: the person put it on the desktop.
pub(crate) fn kept_out_of_recordings(namespace: &str) -> bool {
    [
        RECORDING_MARK_NAMESPACE,
        RECORDING_FLOATING_MARK_NAMESPACE,
        RECORDING_COUNTDOWN_NAMESPACE,
        RECORDING_CAMERA_NAMESPACE,
        RECORDING_MENU_NAMESPACE,
        NOTIFICATIONS_NAMESPACE,
        CAPTURE_NAMESPACE,
        CAPTURE_NOTICE_NAMESPACE,
        LOCK_NAMESPACE,
        ASK_NAMESPACE,
    ]
    .contains(&namespace)
        || namespace.starts_with(ASK_NAMESPACE_PREFIX)
}

/// Whether the layer of this name is a mark that floats over a fullscreen
/// window, and shows and takes the pointer only while its display shows one.
pub(crate) fn floats_over_fullscreen(namespace: &str) -> bool {
    [MARK_NAMESPACE, RECORDING_FLOATING_MARK_NAMESPACE].contains(&namespace)
}

#[derive(Clone, Copy)]
pub(crate) enum ScreenshotOutput {
    Capture(u64, Instant),
    Preview(u64, Option<Instant>),
}

impl ScreenshotOutput {
    /// The output a result card that names none belongs on. One that is still
    /// reserved for Screenshot's overlay places a card only for as long as
    /// Screenshot takes to prepare.
    pub(crate) fn for_card(self) -> Option<u64> {
        match self {
            Self::Preview(number, _) => Some(number),
            Self::Capture(number, _) => self.preparing().then_some(number),
        }
    }

    pub(crate) fn preparing(self) -> bool {
        matches!(self, Self::Capture(_, since) | Self::Preview(_, Some(since)) if since.elapsed() < Duration::from_secs(5))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    pub(crate) size: (u32, u32),
    pub(crate) anchor: u32,
    pub(crate) exclusive_zone: i32,
    /// Top, right, bottom, left.
    pub(crate) margin: (i32, i32, i32, i32),
    pub(crate) keyboard: u32,
    pub(crate) layer: u32,
}

pub(crate) struct LayerSurface {
    pub surface: SurfaceId,
    pub client: ClientId,
    pub object: u32,
    pub output: u64,
    pub namespace: String,
    pub(crate) pending: Placement,
    pub(crate) current: Placement,
    pub(crate) configure_size: (u32, u32),
    /// Where it is on the desktop, from the last arrangement.
    pub rect: Rect,
    pub(crate) sent: Vec<u32>,
    pub(crate) pending_resize: Option<u32>,
    pub(crate) configured: bool,
    pub(crate) initial_commit: bool,
    pub mapped: bool,
}

impl LayerSurface {
    /// Whether it takes the keyboard when clicked.
    pub(crate) fn takes_keys(&self) -> bool {
        self.current.keyboard != zwlr_layer_surface_v1::keyboard_interactivity::NONE
    }

    /// Which of the four layers it is in.
    pub(crate) fn layer(&self) -> u32 {
        self.current.layer
    }
}
