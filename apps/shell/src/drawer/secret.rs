use super::{AgentIntent, AgentSurface, agent};
use crowbar_protocol::lever::{
    MAX_SECRET_FIELD_BYTES, MAX_SECRET_FIELDS, SecretRequest, SecretValue, valid_secret_field,
};
use crowbar_ui::{TextInput, TextInputEvent, UiPalette};
use gpui::{prelude::*, *};
use std::collections::BTreeMap;

pub(super) struct SecretForm {
    pub(super) inputs: Vec<Entity<TextInput>>,
    _subscriptions: Vec<Subscription>,
}

impl SecretForm {
    pub(super) fn new(request: &SecretRequest, palette: UiPalette, cx: &mut Context<AgentSurface>) -> Option<Self> {
        if !(1..=MAX_SECRET_FIELDS).contains(&request.fields.len()) {
            return None;
        }
        let mut inputs = Vec::new();
        let mut subscriptions = Vec::new();
        for field in &request.fields {
            let input = cx.new(|cx| {
                let placeholder = field.placeholder.clone().unwrap_or_default();
                let label = if field.optional {
                    format!("{} (optional)", field.label)
                } else {
                    field.label.clone()
                };
                let mut input = if field.secret {
                    TextInput::new_masked(placeholder, MAX_SECRET_FIELD_BYTES, cx)
                } else {
                    TextInput::new(placeholder, MAX_SECRET_FIELD_BYTES, cx)
                }
                .with_aria_label(label)
                .with_submit_cancel_keys(false);
                input.set_palette(palette);
                input
            });
            subscriptions.push(cx.subscribe(&input, |_, _, event, cx| {
                if *event == TextInputEvent::Changed {
                    cx.notify();
                }
            }));
            inputs.push(input);
        }
        Some(Self {
            inputs,
            _subscriptions: subscriptions,
        })
    }

    pub(super) fn set_palette(&self, palette: UiPalette, cx: &mut App) {
        for input in &self.inputs {
            input.update(cx, |input, _| input.set_palette(palette));
        }
    }

    pub(super) fn complete(&self, request: &SecretRequest, cx: &App) -> bool {
        request.fields.len() == self.inputs.len()
            && request.fields.iter().zip(&self.inputs).all(|(field, input)| {
                let value = input.read(cx);
                !value.is_composing() && (field.optional || !value.is_empty()) && valid_secret_field(value.text())
            })
    }

    fn take(&self, request: &SecretRequest, cx: &mut App) -> BTreeMap<String, SecretValue> {
        request
            .fields
            .iter()
            .zip(&self.inputs)
            .filter_map(|(field, input)| {
                let value = SecretValue::new(input.update(cx, TextInput::take_text));
                (!value.as_str().is_empty()).then(|| (field.name.clone(), value))
            })
            .collect()
    }

    pub(super) fn clear(self, cx: &mut App) {
        for input in self.inputs {
            drop(SecretValue::new(input.update(cx, TextInput::take_text)));
        }
    }

    fn focused(&self, window: &Window, cx: &App) -> Option<usize> {
        self.inputs
            .iter()
            .position(|input| input.focus_handle(cx).is_focused(window))
    }
}

impl AgentSurface {
    pub(super) fn clear_private_inputs(&mut self, cx: &mut App) {
        if let Some(form) = self
            .scroll
            .decision
            .as_mut()
            .and_then(|decision| decision.secret.take())
        {
            form.clear(cx);
        }
    }

    pub(super) fn answer_private(
        &mut self,
        shown: &agent::PendingAskSnapshot,
        provide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focus) = self.decision_focus() else { return };
        if !self.reachable
            || !focus.ready()
            || !focus.shown.same_request(shown)
            || !self
                .answering_ask(&shown.link.thread, cx)
                .is_some_and(|live| !live.collapsed && shown.same_request(&live))
        {
            return;
        }
        let Some(form) = focus.secret.as_ref() else { return };
        let Some(secret) = shown.private_request() else { return };
        if provide && !form.complete(secret, cx) {
            return;
        }
        let values = provide.then(|| form.take(secret, cx));
        self.clear_private_inputs(cx);
        self.dispatch_intent(
            AgentIntent::AnswerSecret {
                request: shown.link.request.clone(),
                values,
            },
            window,
            cx,
        );
        self.focus_composer(window, cx);
    }

    pub(super) fn private_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(focus) = self.decision_focus() else {
            return false;
        };
        let Some(form) = &focus.secret else { return false };
        let key = &event.keystroke;
        let focused = form.focused(window, cx);
        if key.modifiers.modified() || focused.is_some_and(|idx| form.inputs[idx].read(cx).is_composing()) {
            return false;
        }
        let submit = match key.key.as_str() {
            "escape" => false,
            "enter" if focused.is_some() => true,
            _ => return false,
        };
        if !event.is_held {
            if submit && let Some(next) = focused.and_then(|idx| form.inputs.get(idx + 1)) {
                window.focus(&next.focus_handle(cx), cx);
            } else {
                self.answer_private(&focus.shown.clone(), submit, window, cx);
            }
        }
        true
    }
}
