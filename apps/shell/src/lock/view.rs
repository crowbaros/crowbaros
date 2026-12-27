// SPDX-License-Identifier: MIT
//! The lock screen of one display: the shared face with typing, focus and unlocking.

use super::{
    look::{self, follow_artwork, prepare},
    session::Session,
};
use crate::{model::Model, ui::Unlock};
use crowbar_ui::lock_screen::{Entry, Face, Message, Words};
use gpui::{prelude::*, *};

const CAPS_LOCK: &str = "Caps Lock is on";

/// Shown while the compositor has the session locked, and all it shows.
pub(crate) struct LockScreen {
    model: Entity<Model>,
    session: Entity<Session>,
    focus: FocusHandle,
}

impl LockScreen {
    pub(crate) fn new(
        model: Entity<Model>,
        session: Entity<Session>,
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        Self { model, session, focus }
    }

    pub(crate) fn answered(&self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| session.answered(result, cx));
    }

    #[cfg(test)]
    pub(crate) fn session(&self) -> &Entity<Session> {
        &self.session
    }

    fn submit(&self, cx: &mut Context<Self>) {
        self.session.update(cx, Session::submit);
    }

    fn face(&self, window: &mut Window, cx: &mut Context<Self>) -> Face {
        follow_artwork(&self.model, window, cx);
        let viewport = window.viewport_size();
        let display = (f32::from(viewport.width), f32::from(viewport.height));
        let model = self.model.read(cx);
        let ready = model.lock_faces.face(display).cloned();
        if ready.as_ref().is_none_or(|face| face.geometry.display != display) {
            let model = self.model.clone();
            cx.defer(move |cx| prepare(&model, cx));
        }
        ready.unwrap_or_else(|| look::plain(self.model.read(cx), display))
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
}

impl Render for LockScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let face = self.face(window, cx);
        let model = self.model.read(cx);
        let words = Words {
            time: model.lock_time.clone().into(),
            date: model.lock_date.clone().into(),
            person: model.person.clone().into(),
        };
        let asks = model.unlock_client.unlocks_with_password();
        let session = self.session.read(cx);
        let entry = Entry {
            typed: session.typed(),
            busy: session.busy(),
            caps_lock: asks && window.capslock().on,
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
            self.password(&face, entry, cx)
        } else {
            Self::unlock(&face, cx)
        };
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context("Lock")
            .on_action(cx.listener(|this, _: &Unlock, _, cx| this.submit(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.session.update(cx, |session, cx| session.key(event, cx));
            }))
            .on_modifiers_changed(cx.listener(|_, _: &ModifiersChangedEvent, _, cx| cx.notify()))
            .bg(rgb(face.palette.canvas))
            .child(face.around(words, [controls, status]))
    }
}
