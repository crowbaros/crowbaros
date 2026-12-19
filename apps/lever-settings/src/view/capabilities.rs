// SPDX-License-Identifier: MIT

use crate::state::CapabilityTarget;
use crate::view::widgets::{WidgetCtx, page, page_title, section_title, settings_group, settings_row, subtle_button};
use crate::view::{
    LeverSettingsView,
    providers::{self, Change},
};
use crowbar_protocol::lever::{
    CapabilityAvailability, CapabilityResolvedTarget, CapabilitySettings, ImageGenerationStatusWire,
};
use crowbar_ui::UiPalette;
use gpui::{Context, IntoElement, Role, Window, div, prelude::*, px, rgb};

pub(super) fn harness_label(image: &ImageGenerationStatusWire, instance: &str, name: &str) -> String {
    if image.harnesses.iter().any(|h| h.name == name && h.instance != instance) {
        format!("Harness · {name} · {instance}")
    } else {
        format!("Harness · {name}")
    }
}

pub(super) fn resolved_harness_label(
    image: &ImageGenerationStatusWire,
    instance: &str,
    name: &str,
    model: Option<&str>,
) -> String {
    let mut label = harness_label(image, instance, name);
    if let Some(model) = model {
        label.push_str(" / ");
        label.push_str(model);
    }
    label
}

pub(super) fn choices(
    view: &LeverSettingsView,
    configured: &CapabilityTarget,
) -> Vec<(String, CapabilityTarget, bool)> {
    let image = &view.providers.status.image_generation;
    let mut choices = vec![
        ("Automatic".to_string(), CapabilityTarget::Auto, true),
        ("Off".to_string(), CapabilityTarget::Off, true),
    ];
    for harness in &image.harnesses {
        let readiness = if harness.ready { "" } else { " (not ready)" };
        choices.push((
            format!("{}{readiness}", harness_label(image, &harness.instance, &harness.name)),
            CapabilityTarget::Harness {
                instance: harness.instance.clone(),
            },
            true,
        ));
    }
    if let CapabilityTarget::Harness { instance } = configured
        && !image.harnesses.iter().any(|h| &h.instance == instance)
    {
        let name = view.state.instance(instance).map_or(instance, |h| &h.config.name);
        choices.push((format!("Harness · {name} (unavailable)"), configured.clone(), false));
    }
    for p in &image.providers {
        let pinned = match configured {
            CapabilityTarget::Provider { provider, model } if provider == &p.id => model.as_ref(),
            _ => None,
        };
        if !p.enabled {
            if let Some(model) = pinned {
                choices.push((
                    format!("Provider · {} / {model} (disabled)", p.name),
                    configured.clone(),
                    false,
                ));
            }
            continue;
        }
        let models = std::iter::once(&p.default_model)
            .chain(p.models.iter().filter(|m| **m != p.default_model))
            .chain(pinned.filter(|m| **m != p.default_model && !p.models.contains(m)));
        for model in models {
            choices.push((
                format!("Provider · {} / {}", p.name, model),
                CapabilityTarget::Provider {
                    provider: p.id.clone(),
                    model: Some(model.clone()),
                },
                true,
            ));
        }
    }
    choices
}

pub(crate) fn render(
    view: &LeverSettingsView,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let settings = &view.providers;
    let enabled = view.state.connected && settings.connected && settings.error.is_none() && !settings.saving;
    let image = &settings.status.image_generation;
    let mut configured = image.configured.clone();
    if let CapabilityTarget::Provider { provider, model } = &mut configured
        && model.is_none()
        && let Some(p) = image.providers.iter().find(|p| &p.id == provider)
    {
        *model = Some(p.default_model.clone());
    }
    let choices = choices(view, &configured);
    let status = match image.state {
        CapabilityAvailability::Off => "Image generation is off.".to_string(),
        CapabilityAvailability::Ambiguous => {
            "More than one target is ready. Choose a Harness or a Provider and Model.".into()
        }
        CapabilityAvailability::Ready => match image.resolved.as_ref() {
            Some(CapabilityResolvedTarget::Provider {
                provider_name, model, ..
            }) => format!("Image generation uses {provider_name} · {model}."),
            Some(CapabilityResolvedTarget::Harness {
                instance, name, model, ..
            }) => {
                let target = resolved_harness_label(image, instance, name, model.as_deref());
                format!("Image generation uses {target}.")
            }
            None => "Image generation is ready.".into(),
        },
        CapabilityAvailability::Unavailable => image
            .reason
            .clone()
            .unwrap_or_else(|| "No image generation target is available.".into()),
    };
    let mut targets = settings_group(palette).child(
        div()
            .id("capability-routing-status")
            .px(px(16.))
            .py(px(12.))
            .role(Role::Status)
            .aria_label(status.clone())
            .text_color(rgb(palette.text))
            .child(status),
    );
    for (label, target, selectable) in choices {
        let id = match &target {
            CapabilityTarget::Auto => "capability-auto".to_string(),
            CapabilityTarget::Off => "capability-off".to_string(),
            CapabilityTarget::Harness { instance } => format!("capability-harness-{instance}"),
            CapabilityTarget::Provider { provider, model } => {
                format!(
                    "capability-provider-{provider}/{}",
                    model.as_deref().unwrap_or_default()
                )
            }
        };
        let focus = view.focus_for(&id, cx);
        let after_save = focus.clone();
        let selected = configured == target;
        let button = subtle_button(
            id,
            if selected { "Selected" } else { "Use" },
            selected,
            false,
            enabled && selectable,
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            view.action_cb(cx, move |this, window, cx| {
                let image_generation = target.clone();
                providers::change_provider(
                    this,
                    window,
                    cx,
                    Change::Choose(after_save.clone()),
                    move |backend, _| backend.set_capabilities(CapabilitySettings { image_generation }),
                );
            }),
        )
        .role(Role::RadioButton)
        .aria_label(label.clone())
        .aria_selected(selected)
        .aria_toggled(if selected {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        });
        targets = targets.child(settings_row(div().truncate().child(label), None, button, palette));
    }
    page(&view.state, palette)
        .child(page_title("Capabilities", palette))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(section_title("Image generation", palette))
                .child(targets),
        )
}
