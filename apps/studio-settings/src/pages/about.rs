// SPDX-License-Identifier: MIT
//! About page: live hardware/OS summary and Studio Settings version details.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::pages::common::{PageHeader, message_card, page_header, tab_focus};
use crate::pages::{SettingsPage, SystemInfoCollector};
use crate::system_info::SystemSummary;
use crate::theme::Palette;
use crowbar_ui::{FONT_MONO, TEXT_BODY, TEXT_LABEL, TEXT_TECHNICAL, card, divider, section_header};
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

/// Pure, GPUI-independent state machine for the About / System page.
pub(crate) struct AboutState {
    pub(crate) async_state: AsyncState<SystemSummary>,
}

impl AboutState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
        }
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, summary: SystemSummary) {
        self.async_state.finish_ready(summary);
    }

    pub(crate) fn footer_status(&self) -> String {
        if self.async_state.is_loading() {
            "Reading system summary…".into()
        } else if let Some(info) = self.async_state.value() {
            format!("{} · Linux {}", info.hostname, info.kernel)
        } else {
            "CrowbarOS system summary".into()
        }
    }
}

pub(crate) struct AboutPage {
    pub(crate) state: AboutState,
    collect_system_info: SystemInfoCollector,
    refresh_focus: FocusHandle,
}

impl AboutPage {
    pub(crate) fn new(collect_system_info: SystemInfoCollector, cx: &mut Context<Settings>) -> Self {
        Self {
            state: AboutState::new(),
            collect_system_info,
            refresh_focus: tab_focus(cx),
        }
    }
}

impl SettingsPage for AboutPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.begin_refresh() {
            return false;
        }
        let collector = Arc::clone(&self.collect_system_info);
        cx.notify();
        let task = cx.background_executor().spawn(async move { collector() });
        cx.spawn(async move |this, cx| {
            let summary = task.await;
            let _ = this.update(cx, |this, cx| {
                log::info!("STUDIO event=system-loaded hostname={}", summary.hostname);
                this.pages.about.state.finish_refresh(summary);
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.async_state.can_refresh()
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state.async_state.error().map(str::to_string)
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let page = div().flex().flex_col().gap_4().child(page_header(
            PageHeader {
                title: "About CrowbarOS",
                subtitle: "System summary and Studio Settings details.",
                refresh_id: "about-refresh",
                refresh_focus: &self.refresh_focus,
                loading: self.state.async_state.is_loading(),
                disabled: false,
                status_badge: None,
                p,
            },
            window,
            cx,
            |this, _, cx| {
                this.pages.about.refresh(cx);
            },
        ));

        let sys_card = if let Some(info) = self.state.async_state.value() {
            let rows: [(&str, String); 7] = [
                ("Hostname", info.hostname.clone()),
                ("Operating System", info.os_name.clone()),
                ("Kernel", info.kernel.clone()),
                ("Processor", info.cpu.clone()),
                ("Memory", info.memory.clone()),
                ("Graphics", info.gpu.clone()),
                ("Root Storage", info.disk.clone()),
            ];
            let mut c = card(p).p_4().gap_2().child(section_header("This Machine", None, p));
            for (label, value) in rows {
                c = c.child(divider(p)).child(
                    div()
                        .py_1()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(div().text_size(px(TEXT_LABEL)).text_color(rgb(p.muted)).child(label))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(p.text))
                                .child(value),
                        ),
                );
            }
            c
        } else {
            message_card(p, "Reading hardware and OS summary…")
        };

        let app_card = card(p)
            .p_4()
            .gap_3()
            .child(section_header(
                "Studio Settings",
                Some("Your workspace, with room to make it your own."),
                p,
            ))
            .child(divider(p))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child("Configure Appearance, Displays, Network, Sound, Bluetooth, Input, Power, and Default Apps in one native Wayland surface.")
                    .child("Keyboard: Tab and Shift+Tab move focus. Enter or Space activates a control. Ctrl+S saves or applies; Ctrl+Z undoes; Ctrl+Q closes."),
            )
            .child(divider(p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_LABEL))
                            .child(format!(
                                "CrowbarOS · Studio Settings {}",
                                env!("CARGO_PKG_VERSION")
                            )),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(TEXT_TECHNICAL))
                            .text_color(rgb(p.muted))
                            .child("Rust / GPUI 0.3.15 / Wayland"),
                    ),
            );

        page.child(sys_card).child(app_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_state_transitions_and_formats_footer() {
        let mut state = AboutState::new();
        assert_eq!(state.footer_status(), "CrowbarOS system summary");
        assert!(state.begin_refresh());
        assert!(!state.begin_refresh(), "overlapping refresh rejected");
        assert_eq!(state.footer_status(), "Reading system summary…");

        state.finish_refresh(SystemSummary {
            hostname: "crowbaros".into(),
            os_name: "Void Linux".into(),
            kernel: "6.12.0".into(),
            cpu: "Test CPU".into(),
            memory: "2.0 GiB / 8.0 GiB used".into(),
            gpu: "VirtIO GPU".into(),
            disk: "4.0 GiB / 32.0 GiB (btrfs)".into(),
        });
        assert_eq!(state.footer_status(), "crowbaros · Linux 6.12.0");
    }
}
