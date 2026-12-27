// SPDX-License-Identifier: MIT

use super::Model;
use gpui::{Context, DisplayId, Entity, KeyDownEvent, Subscription, Task};

const MAX_PASSWORD: usize = 1024;

pub(crate) struct Session {
    model: Entity<Model>,
    display: Option<DisplayId>,
    password: String,
    caps_lock: bool,
    error: Option<String>,
    busy: bool,
    leaving: bool,
    again: Option<Task<()>>,
    _displays: Subscription,
}

impl Session {
    pub(crate) fn new(model: Entity<Model>, displays: Subscription) -> Self {
        Self {
            model,
            display: None,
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
        if self.display != display {
            self.display = display;
            cx.notify();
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
        if self.busy {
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
        self.busy = true;
        self.error = None;
        unlock.unlock_with_password(std::mem::take(&mut self.password), cx.entity_id(), tx);
        cx.notify();
    }

    pub(crate) fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.busy || !self.model.read(cx).unlock_client.unlocks_with_password() {
            return;
        }
        let k = &event.keystroke;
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
        cx.notify();
    }

    pub(crate) fn answered(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.busy = false;
        self.error = result.err();
        cx.notify();
    }
}
