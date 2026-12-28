// SPDX-License-Identifier: MIT

use super::{
    clicked,
    look::{self, follow_window, plain},
};
use crate::model::{Model, lock::Session};
use crowbar_ui::lock_screen::{Entry, Face, Message, Words};
use gpui::{prelude::*, *};

const CAPS_LOCK: &str = "Caps Lock is on";

pub(crate) struct LockScreen {
    model: Entity<Model>,
    session: Entity<Session>,
    display: DisplayId,
    signs_in: bool,
    focus: FocusHandle,
    modifiers: Option<Modifiers>,
}

impl LockScreen {
    pub(crate) fn new(
        model: Entity<Model>,
        session: Entity<Session>,
        display: DisplayId,
        signs_in: bool,
        focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_window_activation(window, |screen, window, _| {
            if !window.is_window_active() {
                screen.modifiers = None;
            }
        })
        .detach();
        cx.observe(&session, |screen, _, cx| {
            if screen.signs_in {
                cx.notify();
            }
        })
        .detach();
        Self {
            model,
            session,
            display,
            signs_in,
            focus,
            modifiers: None,
        }
    }

    pub(crate) fn display(&self) -> DisplayId {
        self.display
    }

    pub(crate) fn show_sign_in(&mut self, signs_in: bool, cx: &mut Context<Self>) {
        if self.signs_in != signs_in {
            self.signs_in = signs_in;
            self.modifiers = None;
            cx.notify();
        }
    }

    fn submit(&self, cx: &mut Context<Self>) {
        self.session.update(cx, Session::submit);
    }

    fn face(&self, window: &mut Window, cx: &mut Context<Self>) -> Face {
        follow_window(&self.model, self.display, window, cx);
        let scale = window.scale_factor();
        let pixels = window.viewport_size().to_device_pixels(scale);
        let viewport = pixels.to_pixels(scale);
        let display = (f32::from(viewport.width), f32::from(viewport.height));
        let across = look::pixels(self.display, cx).unwrap_or(pixels).width;
        let model = self.model.read(cx);
        let ready = model.lock_faces.face(display, across.0 as f32);
        let mut face = ready.cloned().unwrap_or_else(|| plain(model, display, cx));
        face.geometry.display = display;
        face
    }

    fn password(&self, face: &Face, entry: Entry, cx: &mut Context<Self>) -> AnyElement {
        let ready = entry.typed > 0 && !entry.busy;
        let input = face
            .entry(entry)
            .id("password-input")
            .role(Role::PasswordInput)
            .aria_label("Password")
            .aria_disabled(entry.busy);
        let caps_lock = face
            .caps_mark(entry.caps_lock)
            .id("caps-lock")
            .when(entry.caps_lock, |mark| mark.role(Role::Image).aria_label(CAPS_LOCK));
        let ink = face.palette.on_accent;
        let unlock = face
            .arrow(ready)
            .id("unlock")
            .role(Role::Button)
            .aria_label("Unlock")
            .aria_disabled(!ready)
            .when(ready, |button| {
                button
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(face.palette.accent))
                    .hover(move |style| style.border_color(rgb(ink)))
            })
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));
        face.field(entry)
            .child(input)
            .child(caps_lock)
            .child(unlock)
            .into_any_element()
    }

    fn unlock(face: &Face, cx: &mut Context<Self>) -> AnyElement {
        let ink = face.palette.on_accent;
        face.unlock()
            .id("unlock")
            .role(Role::Button)
            .aria_label("Unlock")
            .cursor_pointer()
            .border_1()
            .border_color(rgb(face.palette.accent))
            .hover(move |style| style.border_color(rgb(ink)))
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
            .into_any_element()
    }

    fn sign_in(&self, face: &Face, cx: &mut Context<Self>) -> Div {
        let model = self.model.read(cx);
        let words = Words {
            time: model.lock_time.clone().into(),
            date: model.lock_date.clone().into(),
            person: model.person.clone().into(),
        };
        let asks = model.unlock_client.unlocks_with_password();
        let session = self.session.read(cx);
        if session.hidden() {
            return face.clock_only(words);
        }
        let entry = Entry {
            typed: session.typed(),
            busy: session.busy(),
            caps_lock: asks && session.caps_lock(),
            failed: session.error().is_some(),
        };
        let message = match session.error() {
            Some(error) => Message::Error(error.to_owned().into()),
            None if entry.busy => Message::Busy("Checking password…".into()),
            None if entry.caps_lock => Message::Hint(CAPS_LOCK.into()),
            None => Message::Hint(face.hint(asks)),
        };
        let status = face
            .message(&message)
            .id("sign-in-status")
            .role(if entry.failed { Role::Alert } else { Role::Status })
            .aria_label(message.text().clone())
            .into_any_element();
        let controls = if asks {
            self.password(face, entry, cx)
        } else {
            Self::unlock(face, cx)
        };
        face.around(words, [controls, status])
    }
}

impl Render for LockScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let face = self.face(window, cx);
        let (width, height) = face.geometry.display;
        let wallpaper_only =
            !self.signs_in || (self.model.read(cx).preferences.lock_hide_clock && self.session.read(cx).hidden());
        let screen = if wallpaper_only {
            face.wallpaper.clone().layer((width, height), 0.)
        } else {
            self.sign_in(&face, cx)
        };
        div()
            .relative()
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .bg(rgb(face.palette.canvas))
            .track_focus(&self.focus)
            .key_context("Lock")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.session.update(cx, |session, cx| session.key(event, cx));
                cx.stop_propagation();
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                let previous = this.modifiers.replace(event.modifiers);
                this.session
                    .update(cx, |session, cx| session.modifiers(previous, event, cx));
            }))
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                this.session.update(cx, Session::mouse);
            }))
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                if this.session.read(cx).hidden() {
                    cx.stop_propagation();
                }
                this.session.update(cx, Session::mouse);
                let (model, display) = (this.model.clone(), this.display);
                cx.defer(move |cx| clicked(&model, display, cx));
            }))
            .child(screen)
    }
}
