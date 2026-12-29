// SPDX-License-Identifier: MIT
use super::{AgentSurface, PastePoint, agent, secret::SecretForm};
use agent::{controller::PendingIntake, private_paste::PrivatePaste};
use crowbar_protocol::lever::{RequestLink, SecretField, SecretValue};
use crowbar_ui::UiPalette;
use gpui::{prelude::*, *};

pub(super) fn clipboard_text(bytes: Vec<u8>) -> SecretValue {
    match String::from_utf8(bytes) {
        Ok(text) => SecretValue::new(text),
        Err(error) => {
            let mut bytes = error.into_bytes();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            crowbar_ipc::secret::wipe(&mut bytes);
            SecretValue::new(text)
        }
    }
}

pub(super) struct PrivateEntry {
    pub(super) pending: PendingIntake,
    pub(super) panel: Panel,
}

pub(super) enum Panel {
    Menu([FocusHandle; 3]),
    Form(NamedForm),
    Paste(Choice),
}

pub(super) struct NamedForm {
    pub(super) form: SecretForm,
    pub(super) error: Option<&'static str>,
    pub(super) scroll: ScrollHandle,
}

pub(super) struct Choice {
    pub(super) offer: PrivatePaste,
    pub(super) point: PastePoint,
    pub(super) request: Option<(RequestLink, EntityId)>,
    pub(super) first: FocusHandle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PasteAs {
    Private,
    Text,
    Answer,
}

impl NamedForm {
    pub(super) fn open(
        name: Option<String>,
        palette: UiPalette,
        window: &mut Window,
        cx: &mut Context<AgentSurface>,
    ) -> Option<Self> {
        let fields = [
            SecretField {
                name: "name".into(),
                label: "Public name".into(),
                placeholder: Some("Example API key".into()),
                secret: false,
                optional: false,
            },
            SecretField {
                name: "value".into(),
                label: "Secret value".into(),
                placeholder: None,
                secret: true,
                optional: false,
            },
        ];
        let form = SecretForm::fields(&fields, palette, cx)?;
        let index = usize::from(name.is_some());
        if let Some(name) = name {
            form.inputs[0].update(cx, |input, cx| input.set_text(name, cx));
        }
        window.focus(&form.inputs[index].focus_handle(cx), cx);
        Some(Self {
            form,
            error: None,
            scroll: ScrollHandle::new(),
        })
    }
}
