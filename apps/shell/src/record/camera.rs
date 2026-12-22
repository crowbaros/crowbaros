// SPDX-License-Identifier: MIT
//! The person's round picture on the desktop, where the recorder draws it in the video. Fulcrum
//! leaves this one out of recordings.
use std::sync::Arc;

use anyhow::{Context as _, Result};
use crowbar_protocol::recorder::{MAX_FRAME_SIDE, Refusal, Request, Shown, Stage, Target};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{is_at, locate, tell};
use crate::{
    compositor::WindowBounds,
    model::Model,
    recorder::{Area, Input, Mirror, Sight, Spot, Watching, Whereabouts},
    screenshot,
    ui::{RECORDING_CAMERA_LAYER, display_palette, layer, with_margin},
};

/// How near its edge a drag makes the bubble larger or smaller.
const RIM: f32 = 14.;
/// How much a step of the wheel changes it, as a share.
const WHEEL: f32 = 1.08;
/// Bands of the input region, which make it round.
const BANDS: u16 = 12;
const UNPLACED: &str = "The camera could not be shown. Try again.";

/// A drag of the bubble. Until the button is up, Fulcrum gives the pointer's place from where the
/// bubble was when it was pressed, however it moves meanwhile.
#[derive(Clone, Copy)]
struct Drag {
    /// Where that was on the display.
    from: Point<Pixels>,
    /// Where in the bubble it was taken hold of.
    grip: Point<Pixels>,
    /// The bubble's middle on the display, where its edge is what is held.
    middle: Option<Point<Pixels>>,
}

pub(crate) struct CameraView {
    model: Entity<Model>,
    picture: Option<Arc<RenderImage>>,
    hover: bool,
    drag: Option<Drag>,
    /// The size its input region was last made for.
    input: Pixels,
    /// How many pixels across it was when its frames were last asked for.
    pixels: u32,
}

/// The display of a recorded window that has the bubble, where Fulcrum told of it. A window may lie
/// across several.
fn shown_on(m: &Model) -> Option<&(String, Bounds<Pixels>)> {
    let camera = &m.recording.camera;
    let there = camera.window_at.as_ref()?;
    let held = camera.held_on.as_ref().and_then(|name| there.named(name));
    let size = there.window.size;
    held.or_else(|| there.display(spot(m, size).bounds(size).center()))
}

/// The part of the bubble's display that is recorded, or nothing while that is not known.
fn recorded(m: &Model) -> Option<Bounds<Pixels>> {
    let recording = &m.recording;
    let picked = recording.area.and_then(|area| area.recorded);
    match recording.target.as_ref()? {
        Target::Display { .. } => recording.area.map(|area| Bounds::new(Point::default(), area.display)),
        &Target::Region {
            x, y, width, height, ..
        } => {
            let [x, y, width, height] = [x, y, width, height].map(|length| px(length as f32));
            Some(Bounds::new(point(x, y), size(width, height)))
        }
        Target::Window { .. } => {
            let Some(there) = &recording.camera.window_at else {
                return picked;
            };
            let corner = shown_on(m).map_or_default(|(_, bounds)| bounds.origin);
            Some(Bounds::new(there.window.origin - corner, there.window.size))
        }
    }
}

fn spot(m: &Model, area: Size<Pixels>) -> Spot {
    m.recording.camera.spot.unwrap_or_else(|| Spot::new(area))
}

/// The display the bubble goes on, by its ID where that is needed. Nothing while it is not known
/// which of several it is.
fn display(m: &Model, cx: &App) -> Option<Option<DisplayId>> {
    let displays = cx.displays();
    if displays.len() > 1
        && let Some((_, bounds)) = shown_on(m)
    {
        let corner = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let found = displays.iter().find(|display| is_at(corner, display.as_ref()));
        return found.map(|display| Some(display.id()));
    }
    let known = m.recording.place.as_ref().and_then(|place| place.display);
    (known.is_some() || displays.len() < 2).then_some(known)
}

/// Holds a camera, and shows the person themselves once it gives a frame.
pub(super) fn watch(model: &Entity<Model>, turn: u64, camera: String, stage: Stage, cx: &mut App) {
    model.update(cx, |m, _| m.recording.camera.chosen = Some(camera.clone()));
    let m = model.read(cx);
    if let Some(Target::Window { id }) = &m.recording.target {
        m.compositor.follow_window(Some(id.clone()));
    }
    let Some(area) = recorded(m) else {
        return learn_the_area(model, turn, camera, stage, cx);
    };
    let spot = spot(m, area.size);
    let shown = Shown {
        bubble: spot.bubble(area.size),
        pixels: MAX_FRAME_SIDE,
    };
    let request = Request::Camera { camera, stage, shown };
    let mirror = model.update(cx, |m, _| {
        let held = &mut m.recording.camera;
        (held.mirror, held.waits) = (None, None);
        held.spot = Some(spot);
        held.mirror = m.recording.client.hold(turn, request);
        held.mirror.is_some()
    });
    log::info!("SHELL recording camera=true");
    if !mirror {
        refuse(model, turn, cx);
    }
}

/// Turns the camera off that nobody can see themselves in, and says so. Its sign stays until the
/// recorder has closed it.
fn give_up(model: &Entity<Model>, error: &anyhow::Error, cx: &mut App) {
    log::error!("Showing the camera: {error}");
    tell(model, Input::Camera(None), cx);
    screenshot::status(model, UNPLACED, cx);
}

/// Says that a camera could not be asked for.
fn refuse(model: &Entity<Model>, turn: u64, cx: &mut App) {
    let why = (Refusal::Unavailable, UNPLACED.to_owned());
    tell(model, Input::Seen(turn, Sight::Closed(Some(why))), cx);
}

/// Asks how large the display of a recording is that this shell did not start, and then goes on.
/// Fulcrum tells where a window is by itself.
fn learn_the_area(model: &Entity<Model>, turn: u64, camera: String, stage: Stage, cx: &mut App) {
    let m = model.read(cx);
    if matches!(m.recording.target, Some(Target::Window { .. })) {
        model.update(cx, |m, _| m.recording.camera.waits = Some((turn, camera, stage)));
        return;
    }
    let compositor = m.compositor.clone();
    let output = match &m.recording.target {
        Some(Target::Display { output } | Target::Region { output, .. }) => output.clone(),
        _ => return refuse(model, turn, cx),
    };
    let work = cx.background_executor().spawn(async move { compositor.outputs() });
    let owner = model.clone();
    let task = cx.spawn(async move |cx| {
        let outputs = work.await.unwrap_or_default();
        cx.update(|cx| {
            let Some(found) = outputs.iter().find(|found| found.name == output && found.scale > 0) else {
                return refuse(&owner, turn, cx);
            };
            let logical = |length: i32| px((length as f32 * 120. / found.scale as f32).round());
            let display = size(logical(found.width), logical(found.height));
            owner.update(cx, |m, _| {
                m.recording.area = Some(Area {
                    display,
                    recorded: None,
                });
            });
            watch(&owner, turn, camera, stage, cx);
        });
    });
    model.update(cx, |m, _| m.recording.camera.learning = Some(task));
}

/// Lets go of the camera of `turn`. The recorder says once it has closed it. One that it was not
/// asked for yet is not open.
pub(super) fn unwatch(model: &Entity<Model>, turn: u64, cx: &mut App) {
    let asked = model.update(cx, |m, _| {
        let camera = &mut m.recording.camera;
        camera.waits = None;
        camera.learning = None;
        camera.unsigned = None;
        if matches!(m.recording.target, Some(Target::Window { .. })) {
            m.compositor.follow_window(None);
        }
        camera.mirror.take().is_some_and(|mirror| mirror.turn == turn)
    });
    hide(model, cx);
    log::info!("SHELL recording camera=false");
    if !asked {
        tell(model, Input::Seen(turn, Sight::Closed(None)), cx);
    }
}

/// Shows the bubble only while the camera gives frames.
pub(super) fn sync(model: &Entity<Model>, cx: &mut App) {
    if model.read(cx).recording.flow.camera() != Some(Watching::On) {
        hide(model, cx);
    }
}

fn hide(model: &Entity<Model>, cx: &mut App) {
    let window = model.update(cx, |m, _| {
        m.recording.camera.held_on = None;
        m.recording.camera.window.take()
    });
    if let Some((window, _)) = window {
        let _ = window.update(cx, |_, w, _| w.remove_window());
    }
}

/// Takes in what the camera does that was asked for with `turn`.
pub(super) fn heard(model: &Entity<Model>, turn: u64, sight: Sight, cx: &mut App) {
    if sight != Sight::Frame {
        let gone = matches!(&sight, Sight::Closed(Some((Refusal::NoTarget, _))));
        model.update(cx, |m, _| {
            let camera = &mut m.recording.camera;
            if camera.mirror.as_ref().is_some_and(|mirror| mirror.turn == turn) {
                camera.unsigned = match sight {
                    Sight::Opening(opening) => Some(opening),
                    _ => None,
                };
            }
        });
        tell(model, Input::Seen(turn, sight), cx);
        if gone && super::menu_is_open(model.read(cx)) {
            super::look_for_cameras(model, cx);
        }
        return;
    }
    let held = model.read(cx).recording.camera.mirror.as_ref();
    let Some(frame) = held.filter(|mirror| mirror.turn == turn).and_then(Mirror::take_frame) else {
        return;
    };
    if model.read(cx).recording.flow.camera() != Some(Watching::On) {
        tell(model, Input::Seen(turn, Sight::Frame), cx);
    }
    if model.read(cx).recording.flow.camera() != Some(Watching::On) {
        return;
    }
    let picture = crowbar_ui::render_image_from_bgra(frame.side, frame.side, frame.pixels);
    if model.read(cx).recording.camera.window.is_none()
        && let Err(error) = open(model, cx)
    {
        return give_up(model, &error, cx);
    }
    let window = model.read(cx).recording.camera.window;
    let view = window.and_then(|(window, _)| window.downcast::<CameraView>());
    if let (Some(view), Some(picture)) = (view, picture) {
        let _ = view.update(cx, |view, w, cx| {
            if let Some(before) = view.picture.replace(picture) {
                let _ = w.drop_image(before);
            }
            cx.notify();
        });
    }
}

/// The sign of the camera is drawn, which an opening waits for.
pub(super) fn signed(model: &Entity<Model>, cx: &mut App) {
    model.update(cx, |m, _| {
        let camera = &mut m.recording.camera;
        if let (Some(mirror), Some(opening)) = (&camera.mirror, camera.unsigned.take()) {
            mirror.signed(opening);
        }
    });
}

/// Fulcrum says where the window is that is recorded.
pub(super) fn window_moved(model: &Entity<Model>, window: WindowBounds, cx: &mut App) {
    let m = model.read(cx);
    let ours = matches!(&m.recording.target, Some(Target::Window { id }) if *id == window.id);
    let Some(bounds) = window.bounds.filter(|_| ours) else {
        return;
    };
    let logical = |bounds: [i32; 4]| {
        let [x, y, width, height] = bounds.map(|length| px(length as f32));
        Bounds::new(point(x, y), size(width, height))
    };
    let mut there = Whereabouts {
        window: logical(bounds),
        on: window.output.clone(),
        displays: window
            .displays
            .into_iter()
            .map(|display| (display.output, logical(display.bounds)))
            .collect(),
    };
    there.window.origin += there.named(&there.on).map_or_default(|(_, bounds)| bounds.origin);
    let elsewhere = m
        .recording
        .place
        .as_ref()
        .is_some_and(|place| place.output != window.output);
    model.update(cx, |m, _| {
        m.recording.camera.window_at = Some(there);
    });
    if elsewhere {
        locate(model, Some(window.output), cx);
    }
    if let Some((turn, camera, stage)) = model.update(cx, |m, _| m.recording.camera.waits.take()) {
        watch(model, turn, camera, stage, cx);
    }
    place(model, cx);
}

/// Moves or resizes the bubble, on the desktop and in the video.
pub(super) fn arrange(model: &Entity<Model>, change: impl FnOnce(&mut Spot, Size<Pixels>), cx: &mut App) {
    let m = model.read(cx);
    let Some(area) = recorded(m) else { return };
    let mut spot = spot(m, area.size);
    change(&mut spot, area.size);
    model.update(cx, |m, _| m.recording.camera.spot = Some(spot));
    place(model, cx);
}

/// Where the bubble is on the display.
pub(super) fn bounds(m: &Model) -> Option<Bounds<Pixels>> {
    let area = recorded(m)?;
    let mut bounds = spot(m, area.size).bounds(area.size);
    bounds.origin += area.origin;
    Some(bounds)
}

/// Puts the window and the recorder's bubble where the bubble is now.
pub(super) fn place(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    let (Some(area), Some(bounds)) = (recorded(m), bounds(m)) else {
        return;
    };
    let shows = m.recording.flow.camera() == Some(Watching::On);
    let on = display(m, cx);
    if m.recording.camera.window.map(|(_, on)| on) != on {
        hide(model, cx);
        if shows && let Err(error) = open(model, cx) {
            return give_up(model, &error, cx);
        }
    }
    let window = model.read(cx).recording.camera.window;
    let scale = window.and_then(|(window, _)| {
        window
            .update(cx, |_, w, _| {
                w.set_layer_margin((bounds.origin.y, px(0.), px(0.), bounds.origin.x));
                if w.viewport_size() != bounds.size {
                    w.resize(bounds.size);
                }
                w.refresh();
                w.scale_factor()
            })
            .ok()
    });
    let m = model.read(cx);
    if let Some(mirror) = &m.recording.camera.mirror {
        let pixels = scale.map_or(MAX_FRAME_SIDE, |scale| {
            (f32::from(bounds.size.width) * scale).round() as u32
        });
        mirror.place(Shown {
            bubble: spot(m, area.size).bubble(area.size),
            pixels: pixels.clamp(1, MAX_FRAME_SIDE),
        });
    }
}

/// Shows the bubble, once its display is known.
fn open(model: &Entity<Model>, cx: &mut App) -> Result<()> {
    let m = model.read(cx);
    let Some(display) = display(m, cx) else { return Ok(()) };
    let bounds = bounds(m).context("It is not known what is recorded")?;
    let side = f32::from(bounds.size.width);
    let mut options = with_margin(
        layer(
            RECORDING_CAMERA_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::LEFT,
            side,
            side,
            Some(-1.),
            KeyboardInteractivity::None,
        ),
        (bounds.origin.y, px(0.), px(0.), bounds.origin.x),
    );
    options.display_id = display;
    options.focus = false;
    let owner = model.clone();
    let view = cx.open_window(options, move |_, cx| {
        cx.new(|cx| {
            cx.on_release(|view: &mut CameraView, cx| {
                if let Some(picture) = view.picture.take() {
                    cx.drop_image(picture, None);
                }
            })
            .detach();
            CameraView {
                model: owner,
                picture: None,
                hover: false,
                drag: None,
                input: px(0.),
                pixels: 0,
            }
        })
    })?;
    model.update(cx, |m, _| m.recording.camera.window = Some((view.into(), display)));
    place(model, cx);
    Ok(())
}

/// Bands that together cover a disc of this size.
fn disc(side: Pixels) -> Vec<Bounds<Pixels>> {
    let (radius, bands) = (side / 2., f32::from(BANDS));
    (0..BANDS)
        .map(|band| {
            let (top, foot) = (side * (f32::from(band) / bands), side * (f32::from(band + 1) / bands));
            let nearest = f32::from(radius.clamp(top, foot) - radius);
            let half = px((f32::from(radius).powi(2) - nearest.powi(2)).max(0.).sqrt());
            Bounds::from_corners(
                point((radius - half).floor(), top.floor()),
                point((radius + half).ceil(), foot.ceil()),
            )
        })
        .collect()
}

impl CameraView {
    fn press(&mut self, event: &MouseDownEvent, w: &Window, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        let Some(at) = bounds(m) else { return };
        let on = shown_on(m).map(|(output, _)| output.clone());
        self.model.update(cx, |m, _| m.recording.camera.held_on = on);
        let radius = w.viewport_size().width / 2.;
        let on_edge = distance(event.position, point(radius, radius)) > radius - px(RIM);
        self.drag = Some(Drag {
            from: at.origin,
            grip: event.position,
            middle: on_edge.then(|| at.center()),
        });
        cx.notify();
    }

    fn hovers(&mut self, hover: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.hover, hover) != hover {
            cx.notify();
        }
    }

    fn motion(&mut self, at: Point<Pixels>, w: &Window, cx: &mut Context<Self>) {
        let Some(Drag { from, grip, middle }) = self.drag else {
            let radius = w.viewport_size().width / 2.;
            return self.hovers(distance(at, point(radius, radius)) <= radius, cx);
        };
        let on_display = from + at;
        let model = self.model.clone();
        cx.defer(move |cx| {
            let start = recorded(model.read(cx)).map_or_default(|area| area.origin);
            arrange(
                &model,
                |spot, area| match middle {
                    None => spot.move_to(on_display - grip - start, area),
                    Some(middle) => spot.resize(distance(on_display, middle) * 2., area),
                },
                cx,
            );
        });
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let steps = event.delta.pixel_delta(px(24.)).y / px(24.);
        if !steps.is_finite() || steps == 0. || self.drag.is_some() {
            return;
        }
        let model = self.model.clone();
        cx.defer(move |cx| {
            arrange(
                &model,
                |spot, area| spot.resize(spot.bounds(area).size.width * WHEEL.powf(steps), area),
                cx,
            );
        });
    }
}

fn distance(one: Point<Pixels>, other: Point<Pixels>) -> Pixels {
    let away = one - other;
    px(f32::from(away.x).hypot(f32::from(away.y)))
}

impl Render for CameraView {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let side = w.viewport_size().width;
        if self.input != side {
            self.input = side;
            w.set_input_region(Some(&disc(side)));
        }
        let pixels = (f32::from(side) * w.scale_factor()).round() as u32;
        if std::mem::replace(&mut self.pixels, pixels) != pixels {
            let model = self.model.clone();
            cx.defer(move |cx| place(&model, cx));
        }
        let m = self.model.read(cx);
        let p = display_palette(m.palette(), 0.);
        let ringed = self.hover || self.drag.is_some() || m.recording.camera.placing;
        let view = cx.entity().downgrade();
        let follow = canvas(
            |_, _, _| {},
            move |_, (), w, _| {
                let moving = view.clone();
                w.on_mouse_event(move |event: &MouseMoveEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = moving.update(cx, |view, cx| view.motion(event.position, w, cx));
                    }
                });
                let leaving = view.clone();
                w.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = leaving.update(cx, |view, cx| view.hovers(false, cx));
                    }
                });
                let dropping = view.clone();
                w.on_mouse_event(move |event: &MouseUpEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let _ = dropping.update(cx, |view, cx| {
                            let dragged = view.drag.is_some();
                            view.motion(event.position, w, cx);
                            view.drag = None;
                            if dragged {
                                let model = view.model.clone();
                                cx.defer(move |cx| {
                                    model.update(cx, |m, _| m.recording.camera.held_on = None);
                                    place(&model, cx);
                                });
                            }
                            cx.notify();
                        });
                    }
                });
            },
        );
        div()
            .id("recording-camera")
            .debug_selector(|| "Recording camera".into())
            .role(Role::Image)
            .aria_label("Your camera, as the recording shows it")
            .size_full()
            .relative()
            .rounded_full()
            .overflow_hidden()
            .cursor(if self.drag.is_some_and(|drag| drag.middle.is_some()) {
                CursorStyle::ResizeUpLeftDownRight
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event, w, cx| view.press(event, w, cx)),
            )
            .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| view.wheel(event, cx)))
            .children(
                self.picture
                    .clone()
                    .map(|picture| img(picture).size_full().rounded_full().object_fit(ObjectFit::Fill)),
            )
            .when(ringed, |d| {
                d.child(
                    div()
                        .debug_selector(|| "Camera ring".into())
                        .absolute()
                        .inset_0()
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(p.accent)),
                )
            })
            .child(follow.absolute().size_full())
    }
}
