// SPDX-License-Identifier: MIT
//! Recording the screen: the picker in Record mode, the countdown and the mark. What happens when
//! is [`recorder::Flow`]'s to say. This module does what it asks and shows where it stands.
mod camera;
mod card;
mod choose;
mod countdown;
mod mark;
mod menu;
mod pick;
mod quote;

#[cfg(test)]
mod tests;

use std::time::Instant;

use crowbar_protocol::{
    recorder::{Request, State, Target},
    settings_bridge::OutputInfo,
};
use gpui::{App, DisplayId, Entity, PlatformDisplay, Task, point, px};

use crate::{
    chrome::{MarkRoom, recording_width},
    compositor::WindowBounds,
    model::{Model, close_active_popover},
    recorder::{self, Asked, Effect, Input, Layer, Mark, Place, Started},
    screenshot,
};
#[cfg(feature = "gallery")]
pub(crate) use {countdown::Countdown, pick::show as show_picker};

/// Opens the picker, cancels the countdown or stops the recording.
pub(crate) fn toggle(model: &Entity<Model>, cx: &mut App) {
    tell(model, Input::Toggle, cx);
}

/// Opens or closes the menu of the recording that runs.
pub(crate) fn toggle_menu(model: &Entity<Model>, cx: &mut App) {
    menu::toggle(model, cx);
}

fn menu_is_open(m: &Model) -> bool {
    m.popover::<menu::Menu>().is_some()
}

pub(crate) fn lock(model: &Entity<Model>, locked: bool, cx: &mut App) {
    card::lock(model, locked, cx);
    tell(model, Input::Lock(locked), cx);
}

/// Shows a finished recording's card that had no display to be on.
pub(crate) fn displays_changed(model: &Entity<Model>, cx: &mut App) {
    card::show_waiting(model, cx);
}

/// Takes what the link to the recorder says.
pub(crate) fn heard(model: &Entity<Model>, event: recorder::Event, cx: &mut App) {
    let input = match event {
        recorder::Event::State(state) => {
            if let State::Starting { id, target, thread } | State::Recording { id, target, thread, .. } = &state
                && (thread.is_none() || !model.read(cx).recording.flow.is_asked_for())
            {
                record_of(model, target, cx);
                find(model, *id, target, cx);
            }
            Input::Heard(state)
        }
        recorder::Event::Saved(saved) => return card::saved(model, saved, cx),
        recorder::Event::Lost => Input::Lost,
        recorder::Event::Discarded => Input::Discarded,
        recorder::Event::SavedFirst(saved) => Input::SavedFirst(saved),
        recorder::Event::Camera(turn, sight) => return camera::heard(model, turn, sight, cx),
        recorder::Event::Answered(request, answer) => {
            let asked = asked(&request);
            match answer {
                Ok(()) if asked == Asked::Start => Input::Started,
                Ok(()) => return,
                Err(why) => Input::Refused(asked, why),
            }
        }
    };
    tell(model, input, cx);
}

pub(crate) fn window_moved(model: &Entity<Model>, window: WindowBounds, cx: &mut App) {
    camera::window_moved(model, window, cx);
}

/// Keeps what is recorded. What was known of another target is forgotten.
fn record_of(model: &Entity<Model>, target: &Target, cx: &mut App) {
    model.update(cx, |m, _| {
        if m.recording.target.as_ref() != Some(target) {
            m.recording.target = Some(target.clone());
            m.recording.area = None;
            m.recording.camera.window_at = None;
        }
    });
}

/// Asks the recorder which cameras there are, for what shows them.
fn look_for_cameras(model: &Entity<Model>, cx: &mut App) {
    let client = model.read(cx).recording.client.clone();
    let work = cx.background_executor().spawn(async move { client.cameras() });
    let owner = model.clone();
    let task = cx.spawn(async move |cx| {
        let there = work.await;
        cx.update(|cx| {
            owner.update(cx, |m, _| m.recording.camera.there = there);
            menu::sync(&owner, cx);
        });
    });
    model.update(cx, |m, _| m.recording.camera.looking = Some(task));
}

fn asked(request: &Request) -> Asked {
    match request {
        Request::Start { .. } => Asked::Start,
        Request::Pause { .. } | Request::Resume { .. } | Request::Microphone { .. } => Asked::Change,
        Request::Stop { .. }
        | Request::Discard { .. }
        | Request::Status
        | Request::Subscribe
        | Request::Cameras
        | Request::Camera { .. }
        | Request::Prepare { .. }
        | Request::StartForThread { .. }
        | Request::StopForThread { .. } => Asked::Stop,
    }
}

/// Puts the mark back on the display the Agent's recording is of, once the person's is refused.
fn return_to_the_agents(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    if m.recording.flow.thread().is_none() {
        return;
    }
    if let Some(Started { id, target, .. }) = m.recording.started.clone() {
        find(model, id, &target, cx);
    }
}

/// Moves the recording on and does what follows.
pub(crate) fn tell(model: &Entity<Model>, input: Input, cx: &mut App) {
    let now = cx.background_executor().now();
    let marked = |model: &Entity<Model>, cx: &App| model.read(cx).recording.flow.mark().map(Mark::can_stop);
    let before = marked(model, cx);
    let refused = matches!(input, Input::Refused(Asked::Start, _));
    let effects = model.update(cx, |m, _| {
        if refused {
            m.recording.asking = None;
        }
        m.recording.flow.step(input, now)
    });
    for effect in effects {
        run(model, effect, cx);
    }
    if refused {
        return_to_the_agents(model, cx);
    }
    sync(model, cx);
    if marked(model, cx) != before {
        crate::launcher::refresh_entries(model, cx);
    }
}

fn run(model: &Entity<Model>, effect: Effect, cx: &mut App) {
    match effect {
        Effect::Pick => pick::open(model, cx),
        Effect::Close => {
            model.update(cx, |m, _| m.recording.preparing = None);
            let ours = |popover: crate::model::ActivePopover| {
                popover.is::<pick::Choice>() || popover.is::<countdown::Countdown>()
            };
            if model.read(cx).active_popover.is_some_and(ours) {
                close_active_popover(model, cx);
            }
        }
        Effect::CountDown => {
            if let Err(error) = countdown::open(model, cx) {
                log::error!("Opening the recording countdown: {error}");
                tell(model, Input::Gone(Layer::Countdown), cx);
            }
        }
        Effect::Watch(turn, id, stage) => camera::watch(model, turn, id, stage, cx),
        Effect::Unwatch(turn) => camera::unwatch(model, turn, cx),
        Effect::Send(request) => {
            let asked = asked(&request);
            log::info!("SHELL recording asked={asked:?}");
            if let Request::Start { target, .. } = &request {
                model.update(cx, |m, _| {
                    let recording = &mut m.recording;
                    let (place, area) = recording.chosen.take().unzip();
                    (recording.place, recording.area) = (place, area);
                    recording.target = Some(target.clone());
                    recording.finding = None;
                    recording.asking = recording.place.clone().map(|place| (target.clone(), place));
                });
            }
            if !model.read(cx).recording.client.send(request) {
                tell(model, Input::Refused(asked, None), cx);
            }
        }
        Effect::Say(message) => screenshot::status(model, message, cx),
        Effect::SayOf(saved, message) => {
            if !card::say(model, &saved, &message, cx) && !model.read(cx).recording.flow.is_locked() {
                screenshot::status(model, message, cx);
            }
        }
    }
}

/// The display that shows what is recorded. A window's is not known before Fulcrum tells of it.
fn shows(m: &Model, target: &Target) -> Option<String> {
    match target {
        Target::Display { output } | Target::Region { output, .. } => Some(output.clone()),
        Target::Window { id } => m
            .snapshot
            .clients
            .iter()
            .find(|client| client.address == *id)
            .map(|client| client.output.clone())
            .filter(|output| !output.is_empty()),
    }
}

/// Keeps where recording `id` was started: where the person chose it, or for one begun outside the
/// shell, or before it, the display that shows it when the shell first knows of one.
fn keep_start(model: &Entity<Model>, id: u64, target: &Target, output: Option<&str>, cx: &mut App) {
    model.update(cx, |m, _| {
        let recording = &mut m.recording;
        let kept = recording.started.as_ref();
        if kept.is_some_and(|started| started.id == id && !started.place.output.is_empty()) {
            return;
        }
        let chosen = recording.asking.take().filter(|(asked, _)| asked == target);
        let place = chosen.map_or_else(
            || Place {
                output: output.unwrap_or_default().to_owned(),
                display: None,
            },
            |(_, place)| place,
        );
        recording.started = Some(Started {
            id,
            target: target.clone(),
            place,
        });
    });
}

/// Looks for a recording's display again when Fulcrum had not told of its window yet.
fn find_late(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    let unplaced = m
        .recording
        .started
        .as_ref()
        .filter(|started| started.place.output.is_empty() && m.recording.flow.mark().is_some())
        .filter(|started| shows(m, &started.target).is_some());
    if let Some(Started { id, target, .. }) = unplaced.cloned() {
        find(model, id, &target, cx);
    }
}

/// Keeps the display a recording is on, which one started outside the shell names alone.
fn find(model: &Entity<Model>, id: u64, target: &Target, cx: &mut App) {
    let output = shows(model.read(cx), target);
    keep_start(model, id, target, output.as_deref(), cx);
    locate(model, output, cx);
}

/// Looks for GPUI's display of the output that shows what is recorded, unless it is known.
fn locate(model: &Entity<Model>, output: Option<String>, cx: &mut App) {
    let m = model.read(cx);
    let looked = |place: &Place| place.display.is_some() || m.recording.finding.is_some();
    if let Some(place) = &m.recording.place
        && output
            .as_ref()
            .is_none_or(|output| *output == place.output && looked(place))
    {
        return;
    }
    let output = output.unwrap_or_default();
    let displays = cx.displays();
    let only = match displays.as_slice() {
        [display] => Some(display.id()),
        _ => None,
    };
    let compositor = m.compositor.clone();
    let task = (only.is_none() && !output.is_empty()).then(|| {
        let work = cx.background_executor().spawn(async move { compositor.outputs() });
        let owner = model.clone();
        cx.spawn(async move |cx| {
            let outputs = work.await;
            cx.update(|cx| {
                let output = owner
                    .read(cx)
                    .recording
                    .place
                    .as_ref()
                    .map(|place| place.output.clone());
                let display = output
                    .zip(outputs.ok())
                    .and_then(|(output, outputs)| named(&outputs, &output, cx));
                owner.update(cx, |m, _| {
                    m.recording.finding = None;
                    if let Some(place) = &mut m.recording.place {
                        place.display = display;
                    }
                });
                camera::place(&owner, cx);
                sync(&owner, cx);
            });
        })
    });
    model.update(cx, |m, _| {
        m.recording.place = Some(Place { output, display: only });
        m.recording.finding = task;
    });
}

/// GPUI's display for the output Fulcrum calls `name`.
fn named(outputs: &[OutputInfo], name: &str, cx: &App) -> Option<DisplayId> {
    let output = outputs.iter().find(|output| output.name == name)?;
    let displays = cx.displays();
    let place = (output.x as f32, output.y as f32);
    let display = displays.iter().find(|display| is_at(place, display.as_ref()))?;
    Some(display.id())
}

/// Whether Fulcrum's output at this place is GPUI's `display`. Both give its place on the desktop, and GPUI
/// divides it by the display's whole scale.
fn is_at((x, y): (f32, f32), display: &dyn PlatformDisplay) -> bool {
    let bounds = display.bounds();
    let scale = display
        .physical_size()
        .filter(|_| bounds.size.width > px(0.))
        .map_or(1., |size| size.width.0 as f32 / f32::from(bounds.size.width));
    let at = bounds.origin.map(|along| f32::from(along) * scale);
    let away = at - point(x, y);
    away.x.abs() < 1. && away.y.abs() < 1.
}

fn bar_display(cx: &mut App) -> Option<DisplayId> {
    let bar = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<crate::chrome::Bar>())?;
    bar.update(cx, |_, w, cx| w.display(cx).map(|display| display.id()))
        .ok()?
}

/// Shows the mark as the recording and the windows on its display now want it.
pub(crate) fn sync(model: &Entity<Model>, cx: &mut App) {
    find_late(model, cx);
    menu::sync(model, cx);
    card::show_waiting(model, cx);
    camera::sync(model, cx);
    let recording = &model.read(cx).recording;
    let marked = recording.flow.mark().is_some();
    let over = !marked && !recording.flow.waits_for(Layer::Countdown);
    if !marked && recording.marks.is_empty() && !recording.by_bar {
        if over && recording.place.is_some() {
            forget(model, cx);
        }
        return;
    }
    let display = recording.place.as_ref().and_then(|place| place.display);
    let by_bar = marked && bar_display(cx).is_some_and(|bar| display.is_none_or(|display| display == bar));
    model.update(cx, |m, _| m.recording.by_bar = by_bar);
    if over {
        forget(model, cx);
    }
    mark::sync(model, cx);
    follow_time(model, cx);
    make_room(model, cx);
}

/// Draws the bar again when the mark takes another width in it, or none.
fn make_room(model: &Entity<Model>, cx: &mut App) {
    let changed = model.update(cx, |m, _| {
        let text = m.palette().text_size();
        let (named, both) = (m.recording.flow.thread().is_some(), m.recording.flow.has_both_signs());
        let room = m.recording.in_bar().map(|mark| {
            let widths = [MarkRoom::Whole, MarkRoom::Small].map(|room| recording_width(mark, both, room, text));
            (widths, named)
        });
        std::mem::replace(&mut m.recording.room, room) != room
    });
    if changed {
        cx.refresh_windows();
    }
}

fn forget(model: &Entity<Model>, cx: &mut App) {
    model.update(cx, |m, _| {
        m.recording.place = None;
        m.recording.area = None;
        m.recording.finding = None;
        m.recording.target = None;
        m.recording.camera.spot = None;
        m.recording.camera.window_at = None;
    });
}

fn follow_time(model: &Entity<Model>, cx: &mut App) {
    let now = cx.background_executor().now();
    let recording = &model.read(cx).recording;
    if recording.flow.next_second(now).is_some() == recording.ticking.is_some() {
        return;
    }
    let ticking = recording.ticking.is_none().then(|| tick(model.clone(), cx));
    model.update(cx, |m, _| m.recording.ticking = ticking);
}

fn tick(model: Entity<Model>, cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        while let Some(wait) = cx.update(|cx| {
            let now = cx.background_executor().now();
            model.read(cx).recording.flow.next_second(now)
        }) {
            cx.background_executor().timer(wait).await;
            cx.update(|cx| tick_at(&model, cx.background_executor().now(), cx));
        }
    })
}

fn tick_at(model: &Entity<Model>, now: Instant, cx: &mut App) {
    if model.update(cx, |m, _| m.recording.flow.tick(now)) {
        mark::refresh(model, cx);
        make_room(model, cx);
    }
}
