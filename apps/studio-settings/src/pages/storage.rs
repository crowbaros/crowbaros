// SPDX-License-Identifier: MIT

use super::common::{PageAction, message_card, page_action_button, page_header, tab_focus};
use super::{SettingsPage, StorageCollector};
use crate::Settings;
use crate::async_state::AsyncState;
use crate::storage::{Action, StorageReport, valid_label};
use crate::system_info::format_bytes;
use crate::theme::Palette;
use crowbar_ui::{FONT_MONO, TEXT_BODY, TEXT_LABEL, TextInput, card, divider, section_header};
use gpui::{Context, Div, Entity, FocusHandle, Focusable, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

struct RestoreButton {
    label: String,
    created: String,
    focus: FocusHandle,
}

pub(crate) struct StoragePage {
    state: AsyncState<StorageReport>,
    collect: StorageCollector,
    name: Entity<TextInput>,
    create_focus: FocusHandle,
    restore: Vec<RestoreButton>,
}

impl StoragePage {
    pub(crate) fn new(collect: StorageCollector, cx: &mut Context<Settings>) -> Self {
        Self {
            state: AsyncState::new(),
            collect,
            name: cx.new(|cx| TextInput::new("Snapshot name", 48, cx).with_aria_label("Snapshot name")),
            create_focus: tab_focus(cx),
            restore: Vec::new(),
        }
    }

    fn start(&mut self, action: Action, name: String, cx: &mut Context<Settings>) {
        let Some(inventory) = self.state.value().and_then(|r| r.inventory.as_ref().ok()) else {
            return;
        };
        if inventory.pending.is_some() || self.state.is_in_flight() {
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
            self.state.error = Some(reason.into());
            cx.notify();
            return;
        }
        self.state.begin_mutation(action.waiting(&name));
        let collect = Arc::clone(&self.collect);
        let task = cx.background_executor().spawn(async move {
            let outcome = action.execute(&name);
            (outcome, collect(), name)
        });
        cx.spawn(async move |this, cx| {
            let (outcome, report, name) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.storage;
                let status = match action {
                    Action::Create => format!("Created '{name}'."),
                    Action::Rollback => format!("Rollback to '{name}' is staged for the next boot."),
                };
                match report {
                    Ok(report) => page
                        .state
                        .finish_mutation_ok(report, if outcome.is_ok() { status } else { String::new() }),
                    Err(e) => page
                        .state
                        .finish_mutation_err(e, if outcome.is_ok() { status } else { String::new() }),
                }
                if let Err(e) = outcome {
                    page.state.error = Some(e);
                } else if matches!(action, Action::Create) {
                    page.name.update(cx, crowbar_ui::TextInput::clear);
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
        let same_list = self.restore.len() == snapshots.len()
            && self
                .restore
                .iter()
                .zip(snapshots)
                .all(|(button, snapshot)| button.label == snapshot.label && button.created == snapshot.created);
        let lost_input = inventory.is_none()
            && (self.name.focus_handle(cx).is_focused(window) || self.create_focus.is_focused(window));
        if lost_input || (!same_list && self.restore.iter().any(|button| button.focus.is_focused(window))) {
            window.focus(fallback, cx);
        }
        if !same_list {
            self.restore = snapshots
                .iter()
                .map(|snapshot| RestoreButton {
                    label: snapshot.label.clone(),
                    created: snapshot.created.clone(),
                    focus: tab_focus(cx),
                })
                .collect();
        }
        self.name.update(cx, |input, _| {
            input.set_palette(p);
            input.set_disabled(self.state.is_in_flight() || inventory.is_none_or(|i| i.pending.is_some()));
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
                let state = &mut this.pages.storage.state;
                match result {
                    Ok(report) => {
                        log::info!("STUDIO event=storage-loaded volumes={}", report.volumes.len());
                        state.finish_ready(report);
                    }
                    Err(error) => state.finish_load_failed(error),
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
        if !self.state.status.is_empty() {
            return self.state.status.clone();
        }
        if self.state.is_loading() {
            "Reading storage…".into()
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
            "Disk space and the layout of your system volume.",
            None,
            p,
            window,
        ));
        let Some(report) = self.state.value() else {
            return if self.state.is_loading() {
                page.child(message_card(p, "Reading mounted volumes…"))
            } else {
                page
            };
        };
        let mut snapshots = card(p).p_4().gap_2().child(section_header("System snapshots", None, p));
        if let Some(root) = report.root().filter(|root| root.fstype == "btrfs") {
            let path = &root.fsroot;
            let layout = match root.subvolume_id() {
                Some(5) => format!("Btrfs top level (ID 5) · mounted root {path}"),
                Some(id) => format!("Btrfs subvolume ID {id} · mounted root {path}"),
                None => format!("Btrfs mounted root {path}"),
            };
            snapshots = snapshots.child(div().font_family(FONT_MONO).text_size(px(TEXT_LABEL)).child(layout));
        }
        snapshots = snapshots.child(
            div()
                .text_size(px(TEXT_BODY))
                .text_color(rgb(p.muted))
                .child(report.snapshot_status()),
        );
        match &report.inventory {
            Err(reason) => snapshots = snapshots.child(reason.clone()),
            Ok(inventory) => {
                let enabled = !self.state.is_in_flight() && inventory.pending.is_none();
                if let Some(name) = &inventory.pending {
                    snapshots = snapshots.child(format!("Next boot: restore '{name}'. Your home will be preserved."));
                }
                snapshots = snapshots.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(crate::scroll::target(
                            div().flex_1().child(self.name.clone()),
                            self.name.focus_handle(cx).is_focused(window),
                        ))
                        .child(
                            page_action_button(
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
                            .map(|button| crate::scroll::target(button, self.create_focus.is_focused(window))),
                        ),
                );
                if inventory.snapshots.is_empty() {
                    snapshots = snapshots.child("No system snapshots yet.");
                }
                for (snapshot, button) in inventory.snapshots.iter().zip(&self.restore) {
                    let focus = &button.focus;
                    let name = snapshot.label.clone();
                    let size = snapshot
                        .exclusive_bytes
                        .map_or_else(|| "Size delta unavailable".into(), |n| format!("{n} bytes exclusive"));
                    snapshots = snapshots.child(divider(p)).child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div().flex().flex_col().child(name.clone()).child(
                                    div()
                                        .text_color(rgb(p.muted))
                                        .text_size(px(TEXT_LABEL))
                                        .child(format!("{} · {size}", snapshot.created)),
                                ),
                            )
                            .child(
                                page_action_button(
                                    PageAction {
                                        id: focus.into(),
                                        focus,
                                        label: "Restore…".into(),
                                        p,
                                        primary: false,
                                        enabled,
                                    },
                                    window,
                                    cx,
                                    move |this, _, cx| this.pages.storage.start(Action::Rollback, name.clone(), cx),
                                )
                                .map(|button| crate::scroll::target(button, focus.is_focused(window)))
                                .aria_label(format!("Restore snapshot {}", snapshot.label)),
                            ),
                    );
                }
            }
        }
        let mut mounts = card(p).p_4().gap_2().child(section_header("Mounted volumes", None, p));
        for volume in &report.volumes {
            let capacity = match (volume.avail, volume.size) {
                (Some(avail), Some(size)) => format!("{} available of {}", format_bytes(avail), format_bytes(size)),
                (_, Some(size)) => format!("{} total", format_bytes(size)),
                _ => "Capacity unavailable".into(),
            };
            mounts = mounts.child(divider(p)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(TEXT_LABEL))
                            .child(format!("{} · {}", volume.target, volume.fstype)),
                    )
                    .child(div().text_size(px(TEXT_BODY)).text_color(rgb(p.muted)).child(capacity)),
            );
        }
        if report.volumes.is_empty() {
            mounts = mounts.child("No disk-backed mounts reported.");
        }
        page.child(snapshots).child(mounts)
    }
}
