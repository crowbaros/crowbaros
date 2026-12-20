// SPDX-License-Identifier: MIT

mod details;

use super::common::{PageAction, fresh_click, message_card, page_action_button, page_header, reveal_group, tab_focus};
use super::{SettingsPage, SnapshotAction, StorageCollector, choices};
use crate::Settings;
use crate::async_state::AsyncState;
use crate::layout::{self, Layout};
use crate::storage::{Action, StorageReport, valid_label};
use crate::theme::Palette;
use crowbar_ui::{TEXT_BODY, TextInput, TextInputStyle, compact::search_field};
use gpui::{Context, Div, Entity, FocusHandle, Focusable, Role, Stateful, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

struct RestoreButton {
    label: String,
    created: String,
    focus: FocusHandle,
}

pub(crate) struct StoragePage {
    state: AsyncState<StorageReport>,
    collect: StorageCollector,
    execute: SnapshotAction,
    name: Entity<TextInput>,
    create_focus: FocusHandle,
    restore: Vec<RestoreButton>,
    staged: Option<String>,
}

impl StoragePage {
    pub(crate) fn new(collect: StorageCollector, execute: SnapshotAction, cx: &mut Context<Settings>) -> Self {
        Self {
            state: AsyncState::new(),
            collect,
            execute,
            name: cx.new(|cx| {
                TextInput::new("Snapshot name", 48, cx)
                    .with_style(TextInputStyle::Bare)
                    .with_text_size(13.)
                    .with_line_height(20.)
                    .with_aria_label("Snapshot name")
            }),
            create_focus: tab_focus(cx),
            restore: Vec::new(),
            staged: None,
        }
    }

    pub(crate) fn compact_notice(&self, window: &Window) -> Option<&str> {
        if self.state.is_loading() {
            Some("Reading…")
        } else if self.state.busy {
            Some("Awaiting reply…")
        } else if self.state.error().is_some() {
            None
        } else if self.staged.is_some() {
            Some("Restore pending")
        } else if let Some(target) = self.restore.iter().find(|entry| entry.focus.is_focused(window)) {
            Some(&target.label)
        } else if !self.state.status.is_empty() {
            Some("Snapshot created")
        } else {
            None
        }
    }

    pub(crate) fn snapshot_result(&self) -> Option<String> {
        if !self.state.status.is_empty() {
            return Some(self.state.status.clone());
        }
        self.staged.as_ref().map(|name| format!("Restore {name} at next boot"))
    }

    fn remember_restore(&mut self, report: &StorageReport) {
        if let Ok(inventory) = &report.inventory {
            self.staged.clone_from(&inventory.pending);
        }
    }

    fn start(&mut self, action: Action, name: String, cx: &mut Context<Settings>) {
        let Some(inventory) = self.state.value().and_then(|r| r.inventory.as_ref().ok()) else {
            return;
        };
        if self.staged.is_some() || self.state.is_in_flight() {
            return;
        }
        let exists = inventory.snapshots.iter().any(|s| s.label == name);
        let reason = if !valid_label(&name) {
            Some("Use 1–48 letters, digits, hyphens or underscores. Start with a letter or digit.")
        } else if matches!(action, Action::Create) && exists {
            Some("A snapshot already has this name.")
        } else if matches!(action, Action::Rollback) && !exists {
            Some("Refresh to see the available snapshots.")
        } else {
            None
        };
        if let Some(reason) = reason {
            self.state.status.clear();
            self.state.error = Some(reason.into());
            cx.notify();
            return;
        }
        self.state.begin_mutation(action.waiting(&name));
        let collect = Arc::clone(&self.collect);
        let execute = Arc::clone(&self.execute);
        let task = cx.background_executor().spawn(async move {
            let outcome = execute(action, &name);
            (outcome, collect(), name)
        });
        cx.spawn(async move |this, cx| {
            let (outcome, report, name) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.storage;
                let status = match (&outcome, action) {
                    (Err(_), _) => String::new(),
                    (Ok(()), Action::Create) => format!("Created '{name}'."),
                    (Ok(()), Action::Rollback) => format!("Restore {name} at next boot"),
                };
                match report {
                    Ok(report) => {
                        page.remember_restore(&report);
                        page.state.finish_mutation_ok(report, status);
                    }
                    Err(e) => page.state.finish_mutation_err(e, status),
                }
                if let Err(e) = outcome {
                    page.state.error = Some(e);
                } else if matches!(action, Action::Create) {
                    page.name.update(cx, crowbar_ui::TextInput::clear);
                } else {
                    page.staged = Some(name);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl SettingsPage for StoragePage {
    fn blocks_close(&self) -> bool {
        self.state.busy
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        let inventory = self.state.value().and_then(|r| r.inventory.as_ref().ok());
        let snapshots = inventory.map_or(&[][..], |i| i.snapshots.as_slice());
        let pending = self.staged.is_some();
        let same_list = self.restore.len() == snapshots.len()
            && self.restore.iter().zip(snapshots).all(|(button, snapshot)| {
                button.label == snapshot.label && button.created == snapshot.created && button.focus.tab_stop != pending
            });
        let name = self.name.focus_handle(cx).tab_stop(!pending);
        self.create_focus = self.create_focus.clone().tab_stop(!pending);
        let lost_input =
            (inventory.is_none() || pending) && (name.is_focused(window) || self.create_focus.is_focused(window));
        if lost_input || (!same_list && self.restore.iter().any(|button| button.focus.is_focused(window))) {
            window.focus(fallback, cx);
        }
        if !same_list {
            self.restore = snapshots
                .iter()
                .map(|snapshot| RestoreButton {
                    label: snapshot.label.clone(),
                    created: snapshot.created.clone(),
                    focus: cx.focus_handle().tab_stop(!pending),
                })
                .collect();
        }
        self.name.update(cx, |input, _| {
            input.set_palette(p);
            input.set_disabled(self.state.is_in_flight() || inventory.is_none() || pending);
        });
    }

    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.begin_refresh() {
            return false;
        }
        let collect = Arc::clone(&self.collect);
        let task = cx.background_executor().spawn(async move { collect() });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.storage;
                match result {
                    Ok(report) => {
                        log::info!("STUDIO event=storage-loaded volumes={}", report.volumes.len());
                        page.remember_restore(&report);
                        page.state.finish_ready(report);
                    }
                    Err(error) => page.state.finish_load_failed(error),
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.can_refresh()
    }

    fn footer_status(&self) -> String {
        if self.state.is_loading() {
            "Reading storage…".into()
        } else if let Some(result) = self.snapshot_result() {
            result
        } else if let Some(report) = self.state.value() {
            match report.volumes.len() {
                1 => "1 mounted volume".into(),
                count => format!("{count} mounted volumes"),
            }
        } else {
            "Storage unavailable".into()
        }
    }

    fn error(&self) -> Option<String> {
        self.state.error().map(str::to_owned)
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let page = div().flex().flex_col().gap_4().children(page_header(
            "Storage & Snapshots",
            "Available space on mounted volumes and snapshots of your system files.",
            None,
            p,
            window,
        ));
        let Some(report) = self.state.value() else {
            return if self.state.is_loading() {
                page.child(message_card(p, "Reading mounted volumes…"))
            } else {
                page.child(message_card(p, "Choose Refresh to read storage again."))
            };
        };
        let page = page.child(details::volumes(report, p, window));
        let stacked = choices::stacked(window);
        let mut snapshots = details::section(p, window).child(details::layout(report, stacked, p));
        if let Some(name) = &self.staged {
            let pending = format!("Restore {name} at next boot");
            snapshots = snapshots.child(
                div()
                    .id("pending-restore")
                    .role(Role::Status)
                    .aria_label(pending.clone())
                    .aria_description("Your home will be preserved.")
                    .text_size(p.interface.px(TEXT_BODY))
                    .child(pending)
                    .child(div().text_color(rgb(p.muted)).child("Your home will be preserved.")),
            );
        }
        let inventory = match &report.inventory {
            Err(reason) => return page.child(snapshots.child(details::message(reason, "snapshots-unavailable", p))),
            Ok(data) => data,
        };
        let enabled = !self.state.is_in_flight() && self.staged.is_none();
        let compact = Layout::fit(window) == Layout::Compact;
        let space = Layout::height(window) - Layout::PAGE_BAR - Layout::ACTIONS;
        let naming = self.name.focus_handle(cx).is_focused(window);
        let creating = self.create_focus.is_focused(window);
        let input = search_field(&self.name, None, p, window, cx)
            .debug_selector(|| "Snapshot input".into())
            .when(!enabled, |d| {
                d.cursor_default().capture_any_mouse_down(|event, w, cx| {
                    if event.button == gpui::MouseButton::Left {
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                })
            })
            .pr_2()
            .when(compact, |d| d.h(p.grow(28.).min(px(space))))
            .when(!compact, |d| d.h(p.grow(34.)))
            .when(stacked, gpui::Styled::w_full)
            .when(!stacked, gpui::Styled::flex_1)
            .map(|d| crate::scroll::target(d, naming));
        let create = page_action_button(
            PageAction {
                id: "snapshot-create".into(),
                focus: &self.create_focus,
                label: "Create snapshot…".into(),
                p,
                primary: true,
                enabled,
            },
            window,
            cx,
            |this, _, cx| {
                let name = this.pages.storage.name.read(cx).text().to_owned();
                this.pages.storage.start(Action::Create, name, cx);
            },
        )
        .debug_selector(|| "Create snapshot".into())
        .map(|b| snapshot_button(b, p))
        .when(compact, |b| layout::small(p, b))
        .map(|d| crate::scroll::target(d, creating));
        let form = div()
            .debug_selector(|| "Snapshot form".into())
            .flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .when(stacked, |d| d.flex_col().items_start().gap_1())
            .child(input)
            .child(create);
        snapshots = snapshots.child(reveal_group(form, naming || creating, cx));
        if inventory.snapshots.is_empty() {
            snapshots = snapshots.child(details::message("No system snapshots yet.", "no-snapshots", p));
        }
        let numbered = compact && space < 67. && inventory.snapshots.len() > 1;
        for (index, (entry, button)) in inventory.snapshots.iter().zip(&self.restore).enumerate() {
            let focus = &button.focus;
            let name = entry.label.clone();
            let (title, caption) = if numbered {
                let number = index + 1;
                (format!("#{number} {name}"), format!("Restore #{number}…"))
            } else {
                (name.clone(), "Restore…".to_owned())
            };
            let accessible_name = if numbered {
                format!("{caption} {name}")
            } else {
                format!("Restore snapshot {name}")
            };
            let focused = focus.is_focused(window);
            let restore = page_action_button(
                PageAction {
                    id: focus.into(),
                    focus,
                    label: caption.clone().into(),
                    p,
                    primary: false,
                    enabled,
                },
                window,
                cx,
                move |this, _, cx| {
                    this.navigation.browsing = false;
                    this.navigation.reveal = true;
                    this.pages.storage.start(Action::Rollback, name.clone(), cx);
                },
            )
            .debug_selector(move || {
                if focused && !numbered {
                    "Focused restore".into()
                } else {
                    caption
                }
            })
            .map(|b| snapshot_button(b, p))
            .when(compact, |b| layout::small(p, b))
            .map(|button| crate::scroll::target(button, focused))
            .aria_label(accessible_name);
            snapshots = snapshots.child(details::snapshot(entry, title, restore, focused, stacked, p, cx));
        }
        page.child(snapshots)
    }
}

fn snapshot_button(button: Stateful<Div>, p: Palette) -> Stateful<Div> {
    fresh_click(button)
        .h(p.grow(28.))
        .px_2()
        .rounded(px(6.))
        .flex_none()
        .whitespace_nowrap()
}
