// SPDX-License-Identifier: MIT
use super::AgentSurface;
use crowbar_protocol::lever::{
    MAX_SECRET_FIELD_BYTES, MAX_SECRET_FIELDS, SecretRequest, SecretValue, valid_secret_field,
};
use crowbar_ui::{TextInput, TextInputEvent, UiPalette};
use gpui::{prelude::*, *};
use std::{cell::Cell, collections::BTreeMap};

pub(super) struct SecretForm {
    pub(super) inputs: Vec<Entity<TextInput>>,
    last_focus: Cell<Option<(usize, Size<Pixels>)>>,
    pub(super) link_failed: bool,
    opening: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AgentSurface {
    fn private_form_mut(&mut self) -> Option<&mut SecretForm> {
        self.scroll.decision.as_mut()?.secret.as_mut()
    }

    pub(super) fn open_secret_url(&mut self, url: String, cx: &mut Context<Self>) {
        let launcher = self.model.read(cx).launcher_client.clone();
        let Some(form) = self.private_form_mut() else { return };
        form.link_failed = false;
        form.last_focus.set(None);
        let launch = cx.background_executor().spawn(async move { launcher.open_url(url) });
        form.opening = Some(cx.spawn(async move |this, cx| {
            if launch.await.is_err() {
                let _ = this.update(cx, |this, cx| {
                    if let Some(form) = this.private_form_mut() {
                        form.link_failed = true;
                        form.last_focus.set(None);
                        cx.notify();
                    }
                });
            }
        }));
        cx.notify();
    }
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
            last_focus: Cell::new(None),
            link_failed: false,
            opening: None,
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

    pub(super) fn take(&self, request: &SecretRequest, cx: &mut App) -> BTreeMap<String, SecretValue> {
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

    pub(super) fn field_to_reveal(&self, window: &Window, cx: &App) -> Option<usize> {
        let current = self.focused(window, cx).map(|index| (index, window.viewport_size()));
        if self.last_focus.replace(current) == current {
            return None;
        }
        current.map(|(index, _)| index)
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> Option<usize> {
        self.inputs
            .iter()
            .position(|input| input.focus_handle(cx).is_focused(window))
    }
}
