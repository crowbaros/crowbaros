// SPDX-License-Identifier: MIT
//! What the person types to unlock, and what became of it, whichever window shows it.

use crate::model::Model;
use gpui::{Context, Entity, KeyDownEvent};

const MAX_PASSWORD: usize = 1024;

pub(crate) struct Session {
    model: Entity<Model>,
    password: String,
    error: Option<String>,
    busy: bool,
}

impl Session {
    pub(crate) fn new(model: Entity<Model>) -> Self {
        Self {
            model,
            password: String::new(),
            error: None,
            busy: false,
        }
    }

    pub(crate) fn typed(&self) -> usize {
        self.password.chars().count()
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
        unlock.unlock_with_password(std::mem::take(&mut self.password), tx);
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
