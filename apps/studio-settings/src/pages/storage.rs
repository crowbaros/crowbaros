// SPDX-License-Identifier: MIT

use super::common::{message_card, page_header, tab_focus};
use super::{SettingsPage, StorageCollector};
use crate::Settings;
use crate::async_state::AsyncState;
use crate::storage::StorageReport;
use crate::system_info::format_bytes;
use crate::theme::Palette;
use crowbar_ui::{FONT_MONO, TEXT_BODY, TEXT_LABEL, card, divider, section_header};
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

pub struct StoragePage {
    state: AsyncState<StorageReport>,
    collect: StorageCollector,
    refresh_focus: FocusHandle,
}

impl StoragePage {
    pub fn new(collect: StorageCollector, cx: &mut Context<Settings>) -> Self {
        Self {
            state: AsyncState::new(),
            collect,
            refresh_focus: tab_focus(cx),
        }
    }
}

impl SettingsPage for StoragePage {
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
        let page = div().flex().flex_col().gap_4().child(page_header(
            "Storage & Snapshots",
            "Disk space and the layout of your system volume.",
            "storage-refresh",
            &self.refresh_focus,
            self.state.is_loading(),
            false,
            None,
            p,
            window,
            |this, _, cx| {
                this.pages.storage.refresh(cx);
            },
            cx,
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
