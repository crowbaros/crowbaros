// SPDX-License-Identifier: MIT
use std::sync::Arc;

use anyhow::Result;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{
    choose::{self, CAMERA, DESKTOP_SOUND, MICROPHONE, POINTER, SETUP},
    tell,
};
use crate::{
    capture::{FrozenOutput, Selection},
    capture_ui::{surface, window_size},
    compositor::Target,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    picker::{Around, Event, Host, Picker},
    recorder::{self, Area, Chosen, Input, Place},
    screenshot,
    ui::{CAPTURE_LAYER, display_palette, layer},
};

const UNNAMED: &str = "This window cannot be recorded. Choose Region or Display.";

/// The picker in Record mode.
pub(crate) struct Choice {
    model: Entity<Model>,
    picker: Picker,
    focus: FocusHandle,
    error: Option<&'static str>,
}

/// Reads the display under the pointer and opens the picker over it.
pub(super) fn open(model: &Entity<Model>, cx: &mut App) {
    close_active_popover(model, cx);
    screenshot::close_notice(model, cx);
    let compositor = model.read(cx).compositor.clone();
    let recorder = model.read(cx).recording.client.clone();
    let work = cx.background_executor().spawn(async move {
        let target = compositor.adapter()?.prepare_screenshot()?;
        let frozen = FrozenOutput::capture(&target)?;
        anyhow::Ok((target, frozen, recorder.cameras()))
    });
    let owner = model.clone();
    let task = cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            owner.update(cx, |m, _| m.recording.preparing = None);
            let input = if owner.read(cx).active_popover.is_some() {
                Input::Gone(recorder::Layer::Preparation)
            } else {
                let shown = result.and_then(|(target, frozen, cameras)| {
                    owner.update(cx, |m, _| m.recording.camera.there = cameras);
                    show(&owner, target, Arc::new(frozen), cx)
                });
                match shown {
                    Ok(_) => Input::Opened,
                    Err(error) => {
                        log::warn!("Opening the recording picker: {error}");
                        Input::Unreadable
                    }
                }
            };
            tell(&owner, input, cx);
        });
    });
    model.update(cx, |m, _| m.recording.preparing = Some(task));
}

/// Opens the picker over a display already read.
pub(crate) fn show(
    model: &Entity<Model>,
    target: Target,
    frozen: Arc<FrozenOutput>,
    cx: &mut App,
) -> Result<WindowHandle<Choice>> {
    let owner = model.clone();
    let camera = &model.read(cx).recording.camera;
    let names: Vec<SharedString> = camera.there.iter().map(|camera| camera.name.clone().into()).collect();
    let last = camera.chosen.as_ref();
    let last = camera.there.iter().position(|camera| Some(&camera.id) == last);
    let view = cx.open_window(
        layer(
            CAPTURE_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            let mut picker = Picker::new(&SETUP, target, frozen, w);
            picker.offer(CAMERA, names, last.unwrap_or(0));
            cx.new(|cx| {
                cx.on_release(|view: &mut Choice, cx| {
                    view.leave(Input::Gone(recorder::Layer::Picker), cx);
                })
                .detach();
                Choice {
                    model: owner,
                    picker,
                    focus,
                    error: None,
                }
            })
        },
    )?;
    model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(view)));
    log::info!("SHELL recording picker=true");
    Ok(view)
}

impl Choice {
    fn leave(&self, input: Input, cx: &mut App) {
        let model = self.model.clone();
        cx.defer(move |cx| tell(&model, input, cx));
    }

    fn take(&mut self, selection: Selection, w: &Window, cx: &mut Context<Self>) {
        let on = self.picker.target();
        let Some(target) = choose::target(selection, on) else {
            self.error = Some(UNNAMED);
            cx.notify();
            return;
        };
        let recorded = match selection {
            Selection::Display => None,
            Selection::Region { start, end }
            | Selection::Window {
                top_left: start,
                bottom_right: end,
                ..
            } => {
                let at = |(x, y): (f64, f64)| point(px(x as f32), px(y as f32));
                let (a, b) = (at(start), at(end));
                Some(Bounds::from_corners(a.min(&b), a.max(&b)))
            }
        };
        let area = Area {
            display: size(px(on.width as f32), px(on.height as f32)),
            recorded,
        };
        let place = Place {
            output: on.output.clone(),
            display: w.display(cx).map(|display| display.id()),
        };
        let camera = self.picker.chosen(CAMERA).and_then(|chosen| {
            let camera = self.model.read(cx).recording.camera.there.get(chosen)?;
            Some(camera.id.clone())
        });
        let chosen = Chosen {
            camera,
            target,
            pointer: self.picker.is_on(POINTER),
            desktop_sound: self.picker.is_on(DESKTOP_SOUND),
            microphone: self.picker.is_on(MICROPHONE),
        };
        self.model.update(cx, |m, _| {
            m.recording.camera.window_at = None;
            m.recording.camera.spot = None;
            m.recording.chosen = Some((place.clone(), area));
            if m.recording.flow.thread().is_none() {
                m.recording.target = Some(chosen.target.clone());
                m.recording.place = Some(place);
                m.recording.area = Some(area);
                m.recording.finding = None;
            }
        });
        self.leave(Input::Chose(chosen), cx);
    }
}

impl Host for Choice {
    fn model(&self) -> &Entity<Model> {
        &self.model
    }

    fn picker(&mut self) -> Option<&mut Picker> {
        Some(&mut self.picker)
    }

    fn ready(&self) -> bool {
        true
    }

    fn picked(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Began => self.error = None,
            Event::Took(selection) => self.take(selection, w, cx),
            Event::Cancelled => self.leave(Input::Gone(recorder::Layer::Picker), cx),
            Event::Sampled(_) => {}
        }
    }
}

impl Popover for Choice {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        let _ = w.drop_image(self.picker.frozen().preview().clone());
        w.remove_window();
        log::info!("SHELL recording picker=false");
    }
}

impl Render for Choice {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = display_palette(self.model.read(cx).palette(), w.viewport_size().width.into());
        let around = Around {
            aside: None,
            status: self.error,
            covered: false,
        };
        surface("recording", p).key_context("Recording").child(self.picker.view(
            around,
            &self.focus,
            p,
            window_size(w),
            cx,
        ))
    }
}
