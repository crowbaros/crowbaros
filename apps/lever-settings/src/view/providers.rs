// SPDX-License-Identifier: MIT

use super::{LeverSettingsView, inputs, widgets::*};
use crate::backend::{BackendError, LeverBackend};
use crate::state::{PageId, PendingConfirm, ProviderDestination, ProviderSettingsState};
use crowbar_protocol::lever::{
    CapabilityStatus, DEFAULT_PROVIDER_SECRET_NAME, ProviderConfig, ProviderKeyStatus, ProviderKind, SecretValue,
    check_base_url,
};
use crowbar_ui::{TextInput, UiPalette};
use gpui::{Context, IntoElement, Role, Window, div, prelude::*, px, rgb};

pub(super) enum Change {
    Save(String),
    Remove,
    Choose(gpui::FocusHandle),
    Project,
}

type ResultSnapshot = Result<CapabilityStatus, BackendError>;

struct Form {
    provider: ProviderConfig,
    base: Option<ProviderConfig>,
    secret: Option<SecretValue>,
    clear: bool,
}

impl Form {
    fn save(self, backend: &dyn LeverBackend, partial: &mut Option<CapabilityStatus>) -> ResultSnapshot {
        let Self {
            provider,
            base,
            secret,
            clear,
        } = self;
        let Some(mut expected) = base else {
            return backend.add_provider(provider, secret);
        };
        if provider != expected {
            let destination = provider.effective_base_url().to_owned();
            let saved = backend.update_provider(provider, &expected)?;
            if secret.is_none() && !clear {
                return Ok(saved);
            }
            let target = saved
                .image_generation
                .providers
                .iter()
                .find(|p| p.id == expected.id)
                .ok_or_else(|| BackendError::Transport("The Provider is no longer configured.".into()))?;
            if target.kind != expected.kind || target.base_url != destination.trim() {
                *partial = Some(saved);
                return Err(BackendError::Transport(
                    "The Provider address changed. Check the current address and try again.".into(),
                ));
            }
            expected = ProviderSettingsState::from_wire(target);
            *partial = Some(saved);
        }
        if let Some(value) = secret {
            backend.set_provider_secret(&expected, value)
        } else if clear {
            backend.remove_provider_secret(&expected)
        } else {
            backend.capability_request(crowbar_protocol::lever::ClientRequest::CapabilityStatus)
        }
    }
}

pub(super) fn change_provider(
    view: &mut LeverSettingsView,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
    change: Change,
    apply: impl FnOnce(&dyn LeverBackend, &mut Option<CapabilityStatus>) -> ResultSnapshot + Send + 'static,
) {
    if view.providers.saving {
        return;
    }
    view.providers.begin_change();
    view.state.refusal_error = None;
    view.state.notice = Some("Saving…".into());
    view.sync_provider_disabled(cx);
    cx.notify();
    let backend = view.backend.clone();
    cx.spawn_in(window, async move |this, cx| {
        let (result, partial) = cx
            .background_executor()
            .spawn(async move {
                let mut partial = None;
                let result = apply(backend.as_ref(), &mut partial);
                (result, partial)
            })
            .await;
        let _ = this.update_in(cx, |this, window, cx| {
            this.state.notice = None;
            if !this.providers.connected || !this.state.connected {
                this.providers.finish_change(None);
                this.sync_provider_disabled(cx);
                cx.notify();
                return;
            }
            let confirmed = result.is_ok();
            let snapshot = match result {
                Ok(status) => Some(status),
                Err(err) => {
                    this.state.refusal_error = Some(if partial.is_some() {
                        format!("Provider saved, but the API key could not be changed. {err}")
                    } else {
                        err.to_string()
                    });
                    partial
                }
            };
            let saved = snapshot.is_some();
            this.providers.finish_change(snapshot);
            if confirmed && this.providers.error.is_none() {
                match &change {
                    Change::Save(_) => this.state.settings_saved("Saved Provider settings.".into()),
                    Change::Remove => this
                        .state
                        .settings_saved("Removed the Provider and its API key.".into()),
                    Change::Choose(_) | Change::Project => {}
                }
            }
            if saved {
                this.refresh_project_images(cx);
                if let Change::Save(id) = &change {
                    this.providers.select(Some(id.clone()));
                }
                this.sync_provider_inputs(cx);
            }
            this.sync_provider_disabled(cx);
            if this.state.page == PageId::Providers {
                this.focus_provider(window, cx);
            } else if let Change::Choose(focus) = change {
                window.focus(&focus, cx);
            }
            cx.notify();
        });
    })
    .detach();
}

fn save_provider(view: &mut LeverSettingsView, window: &mut Window, cx: &mut Context<LeverSettingsView>) {
    let state = &mut view.providers;
    if state.saving || state.conflict() || !state.draft_is_dirty() {
        return;
    }
    let Some(provider) = state.draft.clone() else {
        return;
    };
    let id = provider.id.clone();
    let secret = state
        .secret_pending
        .then(|| SecretValue::new(view.provider_secret_input.update(cx, TextInput::take_text)));
    state.secret_pending = false;
    let clear = state.secret_clear
        || (!provider.needs_secret()
            && !provider.requires_secret()
            && state.draft_base.as_ref().is_some_and(ProviderConfig::needs_secret));
    let form = Form {
        provider,
        base: state.draft_base.clone(),
        secret,
        clear,
    };
    change_provider(view, window, cx, Change::Save(id), move |backend, partial| {
        form.save(backend, partial)
    });
}

fn key_label(status: ProviderKeyStatus) -> &'static str {
    if status == ProviderKeyStatus::NotRequired {
        ProviderKeyStatus::NotSet.label()
    } else {
        status.label()
    }
}

pub(crate) fn render(
    view: &LeverSettingsView,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let state = &view.providers;
    let enabled = view.state.connected && state.connected && state.error.is_none() && !state.saving;
    let mut list = settings_group(palette);
    if state.status.image_generation.providers.is_empty() && enabled {
        list = list.child(
            div()
                .id("providers-empty")
                .px(px(16.))
                .py(px(12.))
                .role(Role::Status)
                .aria_label("No Providers configured")
                .text_color(rgb(palette.muted))
                .child("No Providers configured yet."),
        );
    }
    for provider in &state.status.image_generation.providers {
        let id = provider.id.clone();
        let selected = state.selected_id.as_ref() == Some(&id);
        let key = format!("provider-row-{id}");
        let focus = view.focus_for(&key, cx);
        let key_status = key_label(provider.key_status);
        let detail = if provider.insecure_http_warning {
            format!("{key_status} · Plain HTTP")
        } else {
            key_status.to_string()
        };
        let label = format!("{} · {detail}", provider.name);
        let row = div()
            .id(key)
            .role(Role::Button)
            .aria_label(label)
            .aria_selected(selected)
            .w_full()
            .px(px(14.))
            .py(px(8.))
            .rounded(px(8.))
            .when(selected, |d| d.bg(gpui::rgba(palette.selection_bg())))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().child(provider.name.clone()))
                    .child(
                        div()
                            .text_color(rgb(palette.muted))
                            .text_size(palette.interface.px(crowbar_ui::TEXT_SUPPORTING))
                            .child(detail),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(palette.muted))
                    .text_size(palette.interface.px(crowbar_ui::TEXT_TECHNICAL))
                    .child(provider.base_url.clone()),
            );
        list = list.child(attach_activation(
            row,
            &focus,
            focus.is_focused(window),
            enabled,
            false,
            palette,
            view.action_cb(cx, move |this, w, cx| {
                if selected {
                    this.focus_provider(w, cx);
                } else {
                    this.open_provider(ProviderDestination::Existing(id.clone()), w, cx);
                }
            }),
        ));
    }
    let mut add = div().flex().flex_wrap().gap(px(8.));
    for kind in ProviderKind::ALL {
        let id = format!("providers-add-{}", kind.as_str());
        let focus = view.focus_for(&id, cx);
        add = add.child(subtle_button(
            id,
            format!("Add {}", kind.label()),
            false,
            false,
            enabled,
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            view.action_cb(cx, move |this, w, cx| {
                this.open_provider(ProviderDestination::New(kind), w, cx);
            }),
        ));
    }
    let page = page(&view.state, palette)
        .child(page_title("Providers", palette))
        .child(div().flex().flex_col().gap(px(8.)).child(list).child(add));
    let Some(provider) = &state.draft else { return page };
    let key_status = state
        .selected_status()
        .map_or(ProviderKeyStatus::NotSet, |p| p.key_status);
    let new_address = state
        .draft_base
        .as_ref()
        .is_some_and(|base| provider.effective_base_url() != base.effective_base_url());
    let status = if new_address && key_status == ProviderKeyStatus::Set {
        "Saving this address removes the old key."
    } else if state.secret_clear {
        "Remove on save"
    } else {
        key_label(key_status)
    };
    let width = px(320.);
    let secret_control = if state.locked() {
        let message = "Unlock the keyring to edit this key.";
        div()
            .id("provider-key-locked")
            .role(Role::Status)
            .aria_label(message)
            .text_color(rgb(palette.muted))
            .child(message)
            .into_any_element()
    } else {
        input_field(view.provider_secret_input.clone())
            .w(width)
            .into_any_element()
    };
    let mut body = settings_group(palette)
        .child(settings_row(
            "Provider name",
            Some(provider.kind.label()),
            input_field(view.provider_name_input.clone()).w(width),
            palette,
        ))
        .child(settings_row(
            "Base URL",
            Some("Leave blank for the standard endpoint."),
            input_field(view.provider_base_url_input.clone()).w(width),
            palette,
        ));
    let warning = check_base_url(provider.effective_base_url()).is_ok_and(|url| url.is_insecure());
    if warning {
        let focus = view.focus_for("providers-http", cx);
        let warning = "Plain HTTP sends API keys and images to another machine without encryption.";
        body = body.child(settings_row(
            div()
                .id("providers-http-warning")
                .role(Role::Alert)
                .aria_label(warning)
                .child(warning),
            Some("Allow plain HTTP for this address"),
            switch(
                "providers-http",
                "Allow plain HTTP",
                provider.allow_insecure_http,
                enabled,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, |this, _, cx| {
                    if let Some(draft) = this.providers.draft.as_mut() {
                        draft.allow_insecure_http = !draft.allow_insecure_http;
                    }
                    cx.notify();
                }),
            ),
            palette,
        ));
    }
    body = body
        .child(settings_row(
            "Default Model ID",
            None,
            input_field(view.provider_model_id_input.clone()).w(width),
            palette,
        ))
        .child(settings_row("API key", Some(status), secret_control, palette));
    if !provider.requires_secret()
        && !state.locked()
        && (new_address || key_status != ProviderKeyStatus::Set)
        && !state.secret_pending
    {
        let focus = view.focus_for("providers-auth", cx);
        body = body.child(settings_row(
            "Require an API key",
            Some("Turn off for a server without authentication."),
            switch(
                "providers-auth",
                "Require an API key",
                provider.needs_secret(),
                enabled,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, |this, _, cx| {
                    if let Some(draft) = this.providers.draft.as_mut() {
                        draft.api_key_secret = (!draft.needs_secret()).then(|| DEFAULT_PROVIDER_SECRET_NAME.into());
                    }
                    cx.notify();
                }),
            ),
            palette,
        ));
    }
    let save = view.focus_for("providers-save", cx);
    let discard = view.focus_for("providers-discard", cx);
    let remove = view.focus_for("providers-remove", cx);
    let clear = view.focus_for("providers-clear-secret", cx);
    let dirty = state.draft_is_dirty();
    if state.conflict() {
        let warning = "This Provider changed elsewhere. Discard your edits to load the latest settings.";
        body = body.child(
            div()
                .id("provider-conflict")
                .role(Role::Alert)
                .aria_label(warning)
                .px(px(16.))
                .child(warning),
        );
    }
    let can_save =
        enabled && !state.conflict() && !provider.name.trim().is_empty() && (!warning || provider.allow_insecure_http);
    let actions = div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .child(subtle_button(
            "providers-save",
            "Save Provider",
            true,
            false,
            can_save && dirty,
            WidgetCtx::new(&save, save.is_focused(window), palette),
            view.action_cb(cx, save_provider),
        ))
        .child(subtle_button(
            "providers-discard",
            "Discard",
            false,
            false,
            dirty && !state.saving,
            WidgetCtx::new(&discard, discard.is_focused(window), palette),
            view.action_cb(cx, |this, w, cx| {
                this.open_provider(ProviderDestination::Discard, w, cx);
            }),
        ))
        .child(subtle_button(
            "providers-clear-secret",
            "Clear API key",
            false,
            false,
            can_save && !new_address && key_status == ProviderKeyStatus::Set && !state.secret_clear,
            WidgetCtx::new(&clear, clear.is_focused(window), palette),
            view.action_cb(cx, |this, w, cx| {
                this.providers.secret_clear = true;
                this.providers.secret_pending = false;
                inputs::clear_entry(&this.provider_secret_input, cx);
                w.focus(&this.focus_for("providers-save", cx), cx);
                cx.notify();
            }),
        ))
        .child(subtle_button(
            "providers-remove",
            "Remove Provider",
            false,
            true,
            enabled && !dirty && !state.locked() && state.selected_id.is_some(),
            WidgetCtx::new(&remove, remove.is_focused(window), palette),
            view.action_cb(cx, |this, _, cx| {
                if let Some(p) = this.providers.selected_status() {
                    this.state.confirm = Some(PendingConfirm::RemoveProvider {
                        id: p.id.clone(),
                        name: p.name.clone(),
                    });
                }
                cx.notify();
            }),
        ));
    page.child(
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section_title(
                if state.selected_id.is_some() {
                    "Provider details"
                } else {
                    "New Provider"
                },
                palette,
            ))
            .child(body)
            .child(actions),
    )
}

#[cfg(all(test, feature = "gallery"))]
#[gpui::test]
fn a_late_provider_reply_cannot_confirm_a_save_during_a_settings_error(cx: &mut gpui::TestAppContext) {
    let (view, window) = crate::tree_tests::open("providers-configured", cx);
    window.update(|w, cx| {
        view.update(cx, |v, cx| {
            let id = v.providers.selected_id.clone().unwrap();
            let mut invalid = v.providers.status.clone();
            let saved = invalid.clone();
            change_provider(v, w, cx, Change::Save(id), move |_, _| Ok(saved));
            invalid.settings_error = Some("Invalid settings".into());
            v.apply_provider_update(invalid, cx);
        });
    });
    window.run_until_parked();
    view.read_with(window, |v, _| {
        assert!(!v.providers.saving);
        assert_eq!(v.providers.error.as_deref(), Some("Invalid settings"));
        assert!(v.state.notice.is_none(), "{:?}", v.state.notice);
    });
}
