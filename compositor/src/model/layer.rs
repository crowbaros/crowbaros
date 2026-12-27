use std::time::{Duration, Instant};

use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1;

use crate::{
    geometry::Rect,
    model::{
        agent::{AGENT_NAMESPACE, ASK_NAMESPACE, ASK_NAMESPACE_PREFIX, MARK_NAMESPACE},
        clipboard::{QUOTE_LANDING_NAMESPACE, QUOTE_NAMESPACE},
        ids::{ClientId, SurfaceId},
        lock::LOCK_NAMESPACE,
    },
};

pub(crate) const CAPTURE_NAMESPACE: &str = "crowbaros-capture";
pub(crate) const CAPTURE_NOTICE_NAMESPACE: &str = "crowbaros-capture-notice";
pub(crate) const CAPTURE_PINS_NAMESPACE: &str = "crowbaros-capture-pins";
pub(crate) const CAPTURE_STATUS_NAMESPACE: &str = "crowbaros-capture-status";
pub(crate) const LAUNCHER_NAMESPACE: &str = "crowbaros-launcher";
pub(crate) const NOTIFICATIONS_NAMESPACE: &str = "crowbaros-notifications";
pub(crate) const RECORDING_CAMERA_NAMESPACE: &str = "crowbaros-recording-camera";
pub(crate) const RECORDING_COUNTDOWN_NAMESPACE: &str = "crowbaros-recording-countdown";
pub(crate) const RECORDING_FLOATING_MARK_NAMESPACE: &str = "crowbaros-recording-floating-mark";
pub(crate) const RECORDING_MARK_NAMESPACE: &str = "crowbaros-recording-mark";
pub(crate) const RECORDING_MENU_NAMESPACE: &str = "crowbaros-recording-menu";

/// Who is shown the desktop, besides the person at the display and their own
/// screenshots, which hold every layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Viewer {
    /// Whoever is given a recording.
    Recording,
    /// A thread that a display is shared with.
    Thread,
    /// An app that takes a picture of a display.
    App,
}

/// The shell's layers that Fulcrum knows by name, each with those it is kept
/// from, its popups included. The rest of the shell's layers show to everyone.
///
/// A recording leaves out its own marks, menu and countdown, the preview of the
/// camera, which the recorder draws into the video, and whatever is private to
/// the person or stands in front of the desktop for a moment. A thread gets
/// neither the Agent's own surfaces nor the camera, and nobody gets the
/// screenshot picker or a result card, whose picture of the display, or frame of
/// a recording, holds whatever the others show. A pinned picture stays: the person put it on the desktop.
const LAYERS: &[(&str, &[Viewer])] = {
    use Viewer::{App, Recording, Thread};
    &[
        (AGENT_NAMESPACE, &[Thread]),
        (MARK_NAMESPACE, &[Thread]),
        (ASK_NAMESPACE, &[Recording, Thread]),
        (LOCK_NAMESPACE, &[Recording, Thread]),
        (LAUNCHER_NAMESPACE, &[]),
        (NOTIFICATIONS_NAMESPACE, &[Recording]),
        (QUOTE_NAMESPACE, &[Thread]),
        (QUOTE_LANDING_NAMESPACE, &[Thread]),
        (CAPTURE_NAMESPACE, &[Recording, Thread, App]),
        (CAPTURE_NOTICE_NAMESPACE, &[Recording, Thread, App]),
        (CAPTURE_STATUS_NAMESPACE, &[]),
        (CAPTURE_PINS_NAMESPACE, &[]),
        (RECORDING_CAMERA_NAMESPACE, &[Recording, Thread, App]),
        (RECORDING_COUNTDOWN_NAMESPACE, &[Recording]),
        (RECORDING_FLOATING_MARK_NAMESPACE, &[Recording]),
        (RECORDING_MARK_NAMESPACE, &[Recording]),
        (RECORDING_MENU_NAMESPACE, &[Recording]),
    ]
};

/// Whether the layer of this name, and its popups, are kept from `viewer`.
pub(crate) fn kept_from(viewer: Viewer, namespace: &str) -> bool {
    let known = if namespace.starts_with(ASK_NAMESPACE_PREFIX) {
        ASK_NAMESPACE
    } else {
        namespace
    };
    LAYERS
        .iter()
        .any(|(name, from)| *name == known && from.contains(&viewer))
}

/// Whether the layer of this name is a mark of the recording. The camera's
/// preview goes under both, so that it never hides the sign or Stop.
pub(crate) fn marks_a_recording(namespace: &str) -> bool {
    [RECORDING_MARK_NAMESPACE, RECORDING_FLOATING_MARK_NAMESPACE].contains(&namespace)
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

    pub(crate) fn asks_for_every_key(&self) -> bool {
        self.current.keyboard == zwlr_layer_surface_v1::keyboard_interactivity::EXCLUSIVE
    }

    /// Which of the four layers it is in.
    pub(crate) fn layer(&self) -> u32 {
        self.current.layer
    }
}

/// Each layer Fulcrum knows by name, and whether it is kept from a thread's
/// capture and from a recording.
#[cfg(any(test, feature = "test-support"))]
pub fn layers_for_tests() -> impl Iterator<Item = (&'static str, bool, bool)> {
    let known = LAYERS.iter();
    known.map(|(name, from)| (*name, from.contains(&Viewer::Thread), from.contains(&Viewer::Recording)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{Value, parse_object};

    #[test]
    fn every_layer_known_by_name_says_who_it_is_kept_from() {
        let named = parse_object(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shell-layers/namespaces.json"
        )))
        .unwrap();
        for (surface, name) in named {
            let entries = LAYERS
                .iter()
                .filter(|(known, _)| name == Value::String((*known).to_owned()));
            assert_eq!(entries.count(), 1, "{surface} has no one entry in LAYERS");
        }
        for viewer in [Viewer::Recording, Viewer::Thread, Viewer::App] {
            assert!(kept_from(viewer, RECORDING_CAMERA_NAMESPACE), "{viewer:?}");
            assert!(!kept_from(viewer, "crowbaros-bar"), "{viewer:?}");
            assert_eq!(
                kept_from(viewer, "crowbaros-ask-1"),
                kept_from(viewer, ASK_NAMESPACE),
                "{viewer:?}"
            );
        }
    }
}
