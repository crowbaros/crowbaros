// SPDX-License-Identifier: MIT

use super::widgets::{WidgetCtx, section_title, settings_group, settings_row, subtle_button};
use super::{LeverSettingsView, PageId};
use crowbar_protocol::lever::CopyStorage;
use crowbar_ui::{TEXT_SUPPORTING, UiPalette};
use gpui::{Context, IntoElement, Role, Task, Window, div, prelude::*, px, rgb};

#[derive(Default)]
pub(crate) struct Copies {
    pub(crate) total: Option<CopyStorage>,
    pub(crate) measuring: Option<Task<()>>,
    pub(crate) error: Option<String>,
}

pub(super) fn refresh(view: &mut LeverSettingsView, cx: &mut Context<LeverSettingsView>) {
    if view.state.page != PageId::General || !view.state.connected || view.copies.measuring.is_some() {
        return;
    }
    let backend = view.backend.clone();
    view.copies.error = None;
    view.copies.measuring = Some(cx.spawn(async move |this, cx| {
        let result = cx
            .background_executor()
            .spawn(async move { backend.copy_storage() })
            .await;
        let _ = this.update(cx, |this, cx| {
            this.copies.measuring = None;
            match result {
                Ok(total) => this.copies.total = Some(total),
                Err(error) => {
                    this.copies.total = None;
                    this.copies.error = Some(error.to_string());
                }
            }
            cx.notify();
        });
    }));
    cx.notify();
}

fn notes(total: &CopyStorage) -> Vec<&'static str> {
    let mut notes = Vec::new();
    if total.incomplete {
        notes.push("Lever couldn’t measure every folder. Check folder access and refresh.");
    }
    if total.prepared > 0 {
        notes.push("A copy may still be starting. If setup stopped, save any work from copies/.preparing-c-… elsewhere and retry the original request.");
    }
    if total.review_updates > 0 {
        notes.push("A review update left files in .git/lever-update. Keep that copy, save the files you need and start a fresh copy.");
    }
    if total.removing > 0 {
        notes
            .push("If a removal stopped, restart Lever. Lever can’t resume a removal recorded in an earlier database.");
    }
    notes
}

pub(super) fn render(
    view: &LeverSettingsView,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let copies = &view.copies;
    let total = copies.total.as_ref();
    let busy = copies.measuring.is_some();
    let enabled = view.state.connected && !busy;
    let amount = if busy {
        "Measuring…".to_string()
    } else if let Some(total) = total {
        if total.incomplete {
            format!("{} measured so far", total.size())
        } else {
            format!("{} on disk", total.size())
        }
    } else {
        "Storage unavailable".to_string()
    };
    let refresh_focus = view.focus_for("refresh-copy-storage", cx);
    let description = |control: &str| {
        format!(
            "Includes assigned work and builds across all projects. To review or remove copies, open a project draft in the drawer and select {control}, then Manage copies."
        )
    };
    let storage = settings_row(
        div()
            .id("copy-storage")
            .role(Role::Status)
            .aria_label(amount.clone())
            .aria_description(description("Choose where to work"))
            .child(amount),
        Some(&description("Change")),
        subtle_button(
            "refresh-copy-storage",
            "Refresh",
            false,
            false,
            enabled,
            WidgetCtx::new(&refresh_focus, refresh_focus.is_focused(window), palette),
            view.action_cb(cx, |this, _, cx| refresh(this, cx)),
        )
        .when(busy && refresh_focus.is_focused(window), |button| {
            button.track_focus(&refresh_focus)
        }),
        palette,
    );
    let mut group = settings_group(palette).child(storage);
    let notices = copies
        .error
        .iter()
        .cloned()
        .chain(total.into_iter().flat_map(notes).map(str::to_owned));
    for (index, message) in notices.enumerate() {
        group = group.child(
            div()
                .id(("copy-notice", index))
                .px(px(16.))
                .py(px(6.))
                .role(Role::Status)
                .aria_label(message.clone())
                .text_size(palette.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(palette.text))
                .child(message),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_title("Project copies", palette))
        .child(group)
}
