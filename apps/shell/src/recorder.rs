// SPDX-License-Identifier: MIT
//! What the shell knows of screen recording: what the person has asked of it, what the recorder
//! service says it is doing, and the link to that service. The views are in [`crate::record`].
mod flow;
mod link;
mod mirror;
mod spot;
#[cfg(test)]
mod tests;

use crowbar_protocol::recorder::{Camera, Saved, Stage, Target};
use gpui::{AnyWindowHandle, Bounds, DisplayId, Pixels, Point, Size, Task};

pub(crate) use flow::{Asked, Chosen, Effect, Flow, Input, Layer, Mark, Run, Watching};
pub(crate) use link::{Client, Event, start_from_env};
#[cfg(any(test, feature = "gallery"))]
pub(crate) use mirror::Frame;
pub(crate) use mirror::{Mirror, Sight};
pub(crate) use spot::Spot;

/// The display a recording is of, and the part of it that is recorded.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    /// Its connector name.
    pub(crate) output: String,
    /// `None` when it is not known, for the display Fulcrum gives a layer that names none.
    pub(crate) display: Option<DisplayId>,
}

/// A recording the recorder told of, and where it was started. Its window may go elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Started {
    pub(crate) id: u64,
    pub(crate) target: Target,
    pub(crate) place: Place,
}

/// How far a move of a recording's file to the Trash is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Removal {
    #[default]
    None,
    Moving,
    Failed,
}

/// A recording that has its file, and where it was started.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Finished {
    pub(crate) saved: Saved,
    pub(crate) place: Option<Place>,
    pub(crate) removal: Removal,
}

/// Where a recording's countdown keeps out of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Area {
    pub(crate) display: Size<Pixels>,
    /// The region or the window recorded, or `None` for the whole display.
    pub(crate) recorded: Option<Bounds<Pixels>>,
}

/// How the mark is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// Over the bar, or at the top of a display that has none.
    Desktop,
    /// Over a fullscreen window.
    Floating,
}

/// The mark's window, and the form and the display it was opened with.
#[derive(Clone, Copy)]
pub(crate) struct Shown {
    pub(crate) window: AnyWindowHandle,
    pub(crate) form: Form,
    pub(crate) display: Option<DisplayId>,
}

/// Where a window is on the desktop, and the displays it may lie across.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Whereabouts {
    pub(crate) window: Bounds<Pixels>,
    /// The display with its corner.
    pub(crate) on: String,
    pub(crate) displays: Vec<(String, Bounds<Pixels>)>,
}

impl Whereabouts {
    /// The display with this place in the window, or else the one with the window's corner.
    pub(crate) fn display(&self, at: Point<Pixels>) -> Option<&(String, Bounds<Pixels>)> {
        let place = self.window.origin + at;
        let holds = self.displays.iter().find(|(_, bounds)| bounds.contains(&place));
        holds.or_else(|| self.named(&self.on))
    }

    pub(crate) fn named(&self, name: &str) -> Option<&(String, Bounds<Pixels>)> {
        self.displays.iter().find(|(output, _)| output == name)
    }
}

/// The person's camera, as the shell shows it to them.
#[derive(Default)]
pub(crate) struct CameraShown {
    /// Those the machine has, as the recorder last said.
    pub(crate) there: Vec<Camera>,
    /// The one the person chose last.
    pub(crate) chosen: Option<String>,
    /// Holds the camera open.
    pub(crate) mirror: Option<Mirror>,
    /// Where the bubble is, kept through a recording.
    pub(crate) spot: Option<Spot>,
    /// Whether the person saw the bubble there. Until then it goes where the drawer leaves room.
    pub(crate) settled: bool,
    /// Whether the person put it there, or gave it its size.
    pub(crate) arranged: bool,
    /// Its window, and the display that was opened on.
    pub(crate) window: Option<(AnyWindowHandle, Option<DisplayId>)>,
    /// The camera to turn on, and its turn, once it is known where the recorded window is.
    pub(crate) waits: Option<(u64, String, Stage)>,
    /// Where the recorded window is.
    pub(crate) window_at: Option<Whereabouts>,
    /// The display the bubble stays on while the pointer has hold of it.
    pub(crate) held_on: Option<String>,
    /// The opening that waits for the sign to be drawn.
    pub(crate) unsigned: Option<u64>,
    /// Whether the person moves the bubble by keyboard.
    pub(crate) placing: bool,
    /// Asks which cameras there are.
    pub(crate) looking: Option<Task<()>>,
    /// Asks how large the display is that is recorded.
    pub(crate) learning: Option<Task<()>>,
    /// Asks the same again once the display changed.
    pub(crate) measuring: Option<Task<()>>,
}

impl CameraShown {
    /// Forgets where the bubble and the recorded window were.
    pub(crate) fn forget_place(&mut self) {
        (self.spot, self.window_at) = (None, None);
        (self.settled, self.arranged) = (false, false);
    }
}

/// The shell's one recording.
pub(crate) struct Recording {
    pub(crate) flow: Flow,
    pub(crate) client: Client,
    /// Where the mark is, which follows a recorded window.
    pub(crate) place: Option<Place>,
    /// Where the person chose what is to be recorded, until the shell asks for it.
    pub(crate) chosen: Option<(Place, Area)>,
    /// What the shell last asked to record, and where the person chose it.
    pub(crate) asking: Option<(Target, Place)>,
    /// Kept by its ID until its file is saved, also while no connection follows the recorder.
    pub(crate) started: Option<Started>,
    pub(crate) area: Option<Area>,
    /// The mark's windows: one, or one of each form while it is not known which Fulcrum shows.
    pub(crate) marks: Vec<Shown>,
    /// Whether the display recorded is the one with the bar.
    pub(crate) by_bar: bool,
    /// How wide the mark is for each room it may have, in the space the bar last drew for it, and
    /// whether it names a thread.
    pub(crate) room: Option<([f32; 2], bool)>,
    /// What is recorded, for the bubble to stay in it.
    pub(crate) target: Option<Target>,
    pub(crate) camera: CameraShown,
    /// Reads the display for the picker.
    pub(crate) preparing: Option<Task<()>>,
    /// Finds the display of a recording this shell did not start.
    pub(crate) finding: Option<Task<()>>,
    /// Moves the mark's time on.
    pub(crate) ticking: Option<Task<()>>,
    /// Its card is shown once an unlocked desktop has a display for it.
    pub(crate) waiting: Option<Finished>,
    /// What the card of a finished recording is to say when it opens.
    pub(crate) late: Option<(Saved, String)>,
    /// Finds the display for that card.
    pub(crate) placing: Option<Task<()>>,
}

impl Recording {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            flow: Flow::default(),
            client,
            place: None,
            chosen: None,
            asking: None,
            started: None,
            area: None,
            marks: Vec::new(),
            by_bar: false,
            room: None,
            target: None,
            camera: CameraShown::default(),
            preparing: None,
            finding: None,
            ticking: None,
            waiting: None,
            late: None,
            placing: None,
        }
    }

    /// The mark the bar keeps a space for.
    pub(crate) fn in_bar(&self) -> Option<Mark> {
        self.by_bar.then(|| self.flow.mark()).flatten()
    }
}
