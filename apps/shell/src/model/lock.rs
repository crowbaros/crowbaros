// SPDX-License-Identifier: MIT

use super::Model;
use crowbar_theme::lock_screen::CardReveal;
use gpui::{App, Context, DisplayId, Entity, KeyDownEvent, Modifiers, ModifiersChangedEvent, Subscription, Task};
use std::time::Instant;

const MAX_PASSWORD: usize = 1024;

pub(crate) struct Session {
    model: Entity<Model>,
    display: Option<DisplayId>,
    hidden: bool,
    wake_key_held: bool,
    idle: Option<(Instant, Task<()>)>,
    password: String,
    caps_lock: bool,
    error: Option<String>,
    busy: bool,
    leaving: bool,
    again: Option<Task<()>>,
    _displays: Subscription,
}

pub(crate) struct CardVisibilityChanged;

impl gpui::EventEmitter<CardVisibilityChanged> for Session {}

impl Session {
    pub(crate) fn new(model: Entity<Model>, displays: Subscription, cx: &App) -> Self {
        let hidden = model.read(cx).preferences.lock_card_timeout.duration().is_some();
        Self {
            model,
            display: None,
            hidden,
            wake_key_held: false,
            idle: None,
            password: String::new(),
            caps_lock: false,
            error: None,
            busy: false,
            leaving: false,
            again: None,
            _displays: displays,
        }
    }

    pub(crate) fn display(&self) -> Option<DisplayId> {
        self.display
    }

    pub(crate) fn show_on(&mut self, display: Option<DisplayId>, cx: &mut Context<Self>) {
        let first = self.display.is_none();
        self.display = display;
        if first || display.is_none() {
            self.restart(cx);
        }
    }

    pub(crate) fn hidden(&self) -> bool {
        self.hidden
    }

    pub(crate) fn timeout_changed(&mut self, cx: &mut Context<Self>) {
        self.idle = None;
        if self.model.read(cx).preferences.lock_card_timeout.duration().is_none() {
            self.reveal(cx);
        } else {
            self.restart(cx);
        }
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        if self.hidden {
            self.hidden = false;
            cx.emit(CardVisibilityChanged);
            cx.notify();
        }
        self.restart(cx);
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        let Some(delay) = self.model.read(cx).preferences.lock_card_timeout.duration() else {
            return;
        };
        if self.display.is_none() || self.hidden || self.busy || !self.password.is_empty() {
            self.idle = None;
            return;
        }
        let deadline = cx.background_executor().now() + delay;
        if let Some((expires, _)) = &mut self.idle {
            *expires = deadline;
            return;
        }
        let task = cx.spawn(async move |session, cx| {
            let mut wait = delay;
            loop {
                cx.background_executor().timer(wait).await;
                let Ok(Some(remaining)) = session.update(cx, Self::expire) else {
                    break;
                };
                wait = remaining;
            }
        });
        self.idle = Some((deadline, task));
    }

    fn expire(&mut self, cx: &mut Context<Self>) -> Option<std::time::Duration> {
        let (deadline, _) = self.idle.as_ref()?;
        let now = cx.background_executor().now();
        if *deadline > now {
            return Some(*deadline - now);
        }
        self.idle = None;
        self.hidden = true;
        cx.emit(CardVisibilityChanged);
        cx.notify();
        None
    }

    pub(crate) fn mouse(&mut self, cx: &mut Context<Self>) {
        if !self.hidden || self.model.read(cx).preferences.lock_card_reveal != CardReveal::Keyboard {
            self.reveal(cx);
        }
    }

    pub(crate) fn modifiers(
        &mut self,
        previous: Option<Modifiers>,
        event: &ModifiersChangedEvent,
        cx: &mut Context<Self>,
    ) {
        if previous.is_some_and(|held| !event.modifiers.is_subset_of(&held) || event.capslock.on != self.caps_lock) {
            self.keyboard(false, cx);
        }
        self.caps_lock_is(event.capslock.on, cx);
    }

    fn keyboard(&mut self, enter: bool, cx: &mut Context<Self>) {
        if !self.hidden || enter || self.model.read(cx).preferences.lock_card_reveal != CardReveal::Mouse {
            self.reveal(cx);
        }
    }

    pub(crate) fn leave(&mut self) {
        self.leaving = true;
    }

    pub(crate) fn leaves(&self) -> bool {
        self.leaving
    }

    pub(crate) fn tries_again(&mut self, again: Task<()>) {
        self.again = Some(again);
    }

    pub(crate) fn leaves_nothing_behind(&self) -> bool {
        self.leaving && !self.busy && self.password.is_empty()
    }

    pub(crate) fn caps_lock(&self) -> bool {
        self.caps_lock
    }

    pub(crate) fn caps_lock_is(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.caps_lock != on {
            self.caps_lock = on;
            cx.notify();
        }
    }

    pub(crate) fn typed(&self) -> usize {
        self.password.chars().count()
    }

    #[cfg(test)]
    pub(crate) fn password(&self) -> &str {
        &self.password
    }

    pub(crate) fn busy(&self) -> bool {
        self.busy
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn submit(&mut self, cx: &mut Context<Self>) {
        if self.hidden || self.busy {
            return;
        }
        let m = self.model.read(cx);
        if !m.unlock_client.unlocks_with_password() {
            m.compositor.lock(false);
            return;
        }
        if self.password.is_empty() {
            return;
        }
        let tx = m.tx.carrying();
        let unlock = m.unlock_client.clone();
        self.idle = None;
        self.busy = true;
        self.error = None;
        unlock.unlock_with_password(std::mem::take(&mut self.password), cx.entity_id(), tx);
        cx.notify();
    }

    pub(crate) fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let enter = k.key == "enter" && !k.modifiers.modified();
        self.wake_key_held = self.hidden || (event.is_held && self.wake_key_held);
        self.keyboard(enter, cx);
        if self.wake_key_held {
            return;
        }
        if enter {
            if !event.is_held {
                self.submit(cx);
            }
            return;
        }
        if self.busy || !self.model.read(cx).unlock_client.unlocks_with_password() {
            return;
        }
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform || k.modifiers.function {
            return;
        }
        match k.key.as_str() {
            "backspace" => {
                self.password.pop();
            }
            "escape" => self.password.clear(),
            _ => match &k.key_char {
                Some(c) if !c.chars().any(char::is_control) && self.password.len() + c.len() <= MAX_PASSWORD => {
                    self.password.push_str(c);
                }
                _ => return,
            },
        }
        self.error = None;
        self.restart(cx);
        cx.notify();
    }

    pub(crate) fn answered(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.busy = false;
        self.error = result.err();
        self.restart(cx);
        cx.notify();
    }
}
