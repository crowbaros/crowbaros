// SPDX-License-Identifier: MIT

use super::widgets::{
    WidgetCtx, dropdown_box, dropdown_wrap, section_title, select_option, select_trigger, settings_group, settings_row,
    subtle_button,
};
use super::{Dropdown, LeverSettingsView, PageId};
use crowbar_protocol::lever::{CopyRetention, CopyStorage, SetCopyRetention};
use crowbar_ui::{TEXT_SUPPORTING, UiPalette};
use gpui::{Context, IntoElement, Role, Task, Window, div, prelude::*, px, rgb};

#[derive(Default)]
pub(super) struct Copies {
    total: Option<CopyStorage>,
    measuring: Option<Task<()>>,
    saving: Option<Task<()>>,
    error: Option<String>,
}

pub(super) fn refresh(view: &mut LeverSettingsView, cx: &mut Context<LeverSettingsView>) {
    if view.state.page != PageId::General
        || !view.state.connected
        || view.copies.measuring.is_some()
        || view.copies.saving.is_some()
    {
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

fn save(view: &mut LeverSettingsView, retention: CopyRetention, cx: &mut Context<LeverSettingsView>) {
    let Some(total) = &view.copies.total else { return };
    let expected = total.retention;
    if expected == retention
        || view.copies.saving.is_some()
        || view.copies.measuring.is_some()
        || !view.state.connected
        || view.state.snapshot().settings_error.is_some()
    {
        return;
    }
    let backend = view.backend.clone();
    view.copies.saving = Some(cx.spawn(async move |this, cx| {
        let result = cx
            .background_executor()
            .spawn(async move { backend.set_copy_retention(SetCopyRetention { expected, retention }) })
            .await;
        let _ = this.update(cx, |this, cx| {
            this.copies.saving = None;
            match result {
                Ok(()) => {
                    if let Some(total) = &mut this.copies.total {
                        total.retention = retention;
                    }
                    refresh(this, cx);
                }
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

fn label(period: CopyRetention) -> &'static str {
    match period {
        CopyRetention::Forever => "Forever",
        CopyRetention::OneDay => "1 day",
        CopyRetention::SevenDays => "7 days",
        CopyRetention::ThirtyDays => "30 days",
        CopyRetention::NinetyDays => "90 days",
    }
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
        notes.push("Removal is in progress. If it stops, restart Lever to finish checking the files.");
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
    let busy = copies.measuring.is_some() || copies.saving.is_some();
    let enabled = view.state.connected && !busy;
    let amount = if copies.measuring.is_some() {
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
    let storage = settings_row(
        div()
            .id("copy-storage")
            .role(Role::Status)
            .aria_label(amount.clone())
            .child(amount),
        Some("Across all projects, including assigned work and build files."),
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
    let trigger = Dropdown::CopyRetention;
    let focused = view.focus_for(trigger.trigger(), cx);
    let paused = view.state.snapshot().settings_error.is_some();
    let editable = enabled && total.is_some() && !paused;
    let open = view.open_dropdown == Some(trigger) && editable;
    let selected = total.map(|item| item.retention);
    let menu = open.then(|| {
        let mut menu = dropdown_box();
        for (index, period) in CopyRetention::ALL.into_iter().enumerate() {
            let id = format!("copy-retention-{index}");
            let focus = view.focus_for(&id, cx);
            menu = menu.child(select_option(
                id,
                label(period),
                selected == Some(period),
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    save(this, period, cx);
                }),
            ));
        }
        menu
    });
    let value = if paused {
        "Paused"
    } else if copies.saving.is_some() {
        "Saving…"
    } else {
        selected.map_or("Unavailable", label)
    };
    let period = settings_row(
        "Keep after integration",
        Some(
            "Lever removes only unchanged copies with every edit applied. Older copies may qualify right away. Unique work stays.",
        ),
        dropdown_wrap(
            select_trigger(
                trigger.trigger(),
                "Keep copies after integration",
                value,
                open,
                editable,
                WidgetCtx::new(&focused, focused.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.toggle_dropdown(trigger);
                    cx.notify();
                }),
            )
            .when(busy && focused.is_focused(window), |button| {
                button.track_focus(&focused)
            }),
            menu,
            view,
            window,
            cx,
        ),
        palette,
    );
    let mut group = settings_group(palette).child(storage).child(period);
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
