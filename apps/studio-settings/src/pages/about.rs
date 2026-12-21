// SPDX-License-Identifier: MIT
//! About page: live hardware/OS summary and Studio Settings version details.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::pages::common::{message_card, page_header};
use crate::pages::{SettingsPage, SystemInfoCollector};
use crate::system_info::SystemSummary;
use crate::theme::Palette;
use crowbar_ui::{TEXT_LABEL, TEXT_TECHNICAL, card, section_header};
use gpui::{Context, Div, Role, SharedString, Window, div, prelude::*, px, rgb};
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

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        if self.async_state.is_loading() {
            Some("Reading details…")
        } else {
            self.async_state.value().map(|_| "Details loaded")
        }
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
}

impl AboutPage {
    pub(crate) fn new(collect_system_info: SystemInfoCollector) -> Self {
        Self {
            state: AboutState::new(),
            collect_system_info,
        }
    }
}

fn detail(label: &'static str, value: SharedString, stacked: bool, p: Palette) -> impl IntoElement {
    div()
        .id(label)
        .role(Role::Group)
        .aria_label(label)
        .aria_description(value.clone())
        .flex()
        .min_w_0()
        .items_start()
        .gap(px(12.))
        .when(stacked, |row| {
            row.flex_col().gap(px(2.)).line_height(p.interface.line(16.))
        })
        .child(
            div()
                .debug_selector(move || format!("{label} label"))
                .when(!stacked, |d| d.w(p.grow(142.)).flex_shrink_0())
                .text_size(p.interface.px(TEXT_LABEL))
                .text_color(rgb(p.muted))
                .child(label),
        )
        .child(
            div()
                .debug_selector(move || label.into())
                .min_w_0()
                .when(!stacked, gpui::Styled::flex_1)
                .when(stacked, gpui::Styled::w_full)
                .font(p.mono.font())
                .text_size(p.mono.px(TEXT_TECHNICAL))
                .text_color(rgb(p.text))
                .child(value),
        )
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

    fn render(&self, p: Palette, window: &Window, _cx: &Context<Settings>) -> Div {
        let page = div().flex().flex_col().gap_4().children(page_header(
            "About CrowbarOS",
            "System summary and Studio Settings details.",
            None,
            p,
            window,
        ));

        let stacked = window.viewport_size().width < px(456.);
        let group = || card(p).p(px(if stacked { 10. } else { 16. })).gap(px(10.));
        let sys_card = if let Some(info) = self.state.async_state.value() {
            group().children(
                [
                    ("Hostname", &info.hostname),
                    ("Operating system", &info.os_name),
                    ("Kernel", &info.kernel),
                    ("Processor", &info.cpu),
                    ("Memory", &info.memory),
                    ("Graphics", &info.gpu),
                    ("Root storage", &info.disk),
                ]
                .into_iter()
                .map(|(name, value)| detail(name, value.clone().into(), stacked, p)),
            )
        } else {
            message_card(p, "Reading system details…")
        };
        let app_card = group()
            .child(section_header(
                "Studio Settings",
                Some("Use Ctrl+L to choose a page and Tab to reach its controls."),
                p,
            ))
            .child(detail("Version", env!("CARGO_PKG_VERSION").into(), stacked, p))
            .child(detail("Software", "Rust / GPUI 0.3.15 / Wayland".into(), stacked, p));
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
