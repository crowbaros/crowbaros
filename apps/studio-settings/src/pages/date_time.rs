// SPDX-License-Identifier: MIT
//! Date & Time page: the machine's time zone, chosen in a searchable picker,
//! and whether its clock is synced.

mod picker;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::date_time::{ClockBackend, ago, time_at};
use crate::pages::PageId;
use crate::pages::SettingsPage;
use crate::pages::choices::{notice, stacked};
use crate::pages::common::{message_card, page_header};
use crate::theme::Palette;
use crowbar_actions::time_zone::{ClockStatus, CurrentZone, Zone, city};
use crowbar_ui::{TEXT_LABEL, TEXT_SUPPORTING, card};
use gpui::{Context, Div, FocusHandle, Role, Task, Window, div, prelude::*, px, rgb};
use picker::{Choice, Picker};
use std::sync::Arc;
use std::time::Duration;

const WATCH_EVERY: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Clock {
    zone: CurrentZone,
    sync: Result<ClockStatus, String>,
}

impl Clock {
    fn read(backend: &dyn ClockBackend) -> Self {
        Self {
            zone: backend.current(),
            sync: backend.sync(),
        }
    }

    fn zone_label(&self) -> String {
        self.zone.zone.as_deref().map_or_else(|| "Not set".to_owned(), city)
    }

    fn sync_words(&self, now: i64) -> (&'static str, String) {
        match &self.sync {
            Ok(ClockStatus {
                synced: true,
                last_sync: Some(at),
            }) => ("Synced", format!("Last synced {}.", ago(now, *at))),
            Ok(ClockStatus {
                last_sync: Some(at), ..
            }) => (
                "Not synced",
                format!(
                    "Last synced {}. It syncs again when a time server answers.",
                    ago(now, *at)
                ),
            ),
            Ok(_) => (
                "Not synced yet",
                "The clock is set when a time server answers.".to_owned(),
            ),
            Err(_) => (
                "Unavailable",
                "Clock sync could not be read. Choose Refresh to try again.".to_owned(),
            ),
        }
    }
}

pub(crate) struct DateTimePage {
    state: AsyncState<Clock>,
    zones: Result<Arc<[Zone]>, String>,
    backend: Arc<dyn ClockBackend>,
    picker: Picker,
    open_when_ready: bool,
    changes: u64,
    watch: Option<Task<()>>,
}

impl DateTimePage {
    pub(crate) fn new(backend: Arc<dyn ClockBackend>, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            state: AsyncState::new(),
            zones: Ok(Arc::from([])),
            backend,
            picker: Picker::new(window, cx),
            open_when_ready: false,
            changes: 0,
            watch: None,
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        notice(&self.state, None, "")
    }

    /// Opens the time zone picker, once the zones are read.
    pub(crate) fn pick_time_zone(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.open_when_ready = self.state.value().is_none() || !self.state.can_refresh();
        if !self.open_when_ready {
            self.open_picker(window, cx);
        }
    }

    fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.open_when_ready = false;
        if let Ok(zones) = &self.zones {
            let current = self.state.value().and_then(|clock| clock.zone.zone.as_deref());
            self.picker.open(zones, current, window, cx);
        }
    }

    fn choose(&mut self, zone: &str, window: &mut Window, cx: &mut Context<Settings>) {
        self.picker.close(window, cx);
        let current = self.state.value().and_then(|clock| clock.zone.zone.as_deref());
        let place = city(zone);
        if current == Some(zone) || !self.state.begin_mutation(format!("Changing the time zone to {place}…")) {
            return;
        }
        self.changes += 1;
        let backend = Arc::clone(&self.backend);
        let zone = zone.to_owned();
        let task = cx.background_executor().spawn(async move {
            let changed = backend.set_zone(&zone);
            (changed, Clock::read(backend.as_ref()))
        });
        cx.spawn(async move |this, cx| {
            let (changed, clock) = task.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.pages.date_time.state;
                match changed {
                    Ok(()) => {
                        log::info!("STUDIO event=time-zone-changed");
                        state.finish_mutation_ok(clock, format!("The time zone is {place}."));
                    }
                    Err(error) => {
                        log::warn!("STUDIO event=time-zone-failed {error}");
                        state.sync_value(clock);
                        state.finish_mutation_err(error, "The time zone was not changed.");
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn watch(cx: &mut Context<Settings>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH_EVERY).await;
                let Ok(Some((backend, changes))) = this.update(cx, |this, _| {
                    let page = &this.pages.date_time;
                    (this.page == PageId::DateTime).then(|| (Arc::clone(&page.backend), page.changes))
                }) else {
                    return;
                };
                let clock = cx
                    .background_executor()
                    .spawn(async move { Clock::read(backend.as_ref()) })
                    .await;
                let updated = this.update(cx, |this, cx| {
                    let page = &mut this.pages.date_time;
                    if page.changes == changes && page.state.value().is_some() && page.state.can_refresh() {
                        page.state.sync_value(clock);
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    return;
                }
            }
        })
    }

    fn sync_row(clock: &Clock, now: i64, p: Palette, window: &Window) -> Div {
        let (value, detail) = clock.sync_words(now);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("clock-sync")
                    .role(Role::Group)
                    .aria_label(format!("Clock sync: {value}"))
                    .aria_description(detail.clone())
                    .flex()
                    .min_w_0()
                    .min_h(p.grow(32.))
                    .px(px(9.))
                    .py(px(6.))
                    .gap(px(8.))
                    .justify_between()
                    .when(stacked(window), |row| row.flex_col().gap(px(1.)))
                    .text_size(p.interface.px(TEXT_LABEL))
                    .child(div().font_weight(p.interface.emphasis()).child("Clock sync"))
                    .child(div().text_color(rgb(p.muted)).child(value)),
            )
            .child(note(detail, p))
    }
}

fn note(text: impl Into<gpui::SharedString>, p: Palette) -> Div {
    div()
        .px(px(9.))
        .pb(px(4.))
        .text_size(p.interface.px(TEXT_SUPPORTING))
        .text_color(rgb(p.muted))
        .child(text.into())
}

impl SettingsPage for DateTimePage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.refresh(cx);
        self.watch = Some(Self::watch(cx));
    }

    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.open_when_ready = false;
        self.watch = None;
        self.picker.hide(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.begin_refresh() {
            return false;
        }
        let backend = Arc::clone(&self.backend);
        let task = cx
            .background_executor()
            .spawn(async move { (Clock::read(backend.as_ref()), backend.zones()) });
        cx.spawn(async move |this, cx| {
            let (clock, zones) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.date_time;
                match &zones {
                    Ok(zones) => log::info!("STUDIO event=date-time-loaded zones={}", zones.len()),
                    Err(error) => log::warn!("STUDIO event=time-zones-unavailable {error}"),
                }
                page.zones = zones.map(Arc::from);
                page.state.finish_ready(clock);
                if let Ok(zones) = &page.zones {
                    page.picker.follow(zones);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.can_refresh()
    }

    fn blocks_close(&self) -> bool {
        self.state.busy
    }

    fn footer_status(&self) -> String {
        if !self.state.status.is_empty() {
            self.state.status.clone()
        } else if self.state.is_loading() {
            "Reading the clock…".into()
        } else {
            "The time zone changes when you choose one.".into()
        }
    }

    fn error(&self) -> Option<String> {
        self.state.error().map(str::to_owned).or_else(|| {
            self.zones
                .is_err()
                .then(|| "The system's time zones could not be read. Choose Refresh to try again.".to_owned())
        })
    }

    fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.picker.close(window, cx)
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, _: &FocusHandle, cx: &mut Context<Settings>) {
        if self.open_when_ready && self.state.value().is_some() && self.state.can_refresh() {
            self.open_picker(window, cx);
        }
        self.picker.prepare(p, window, cx);
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let page = div().flex().flex_col().gap_4().children(page_header(
            "Date & Time",
            "Choose the time zone every clock on this machine shows.",
            None,
            p,
            window,
        ));
        let Some(clock) = self.state.value() else {
            return page.child(message_card(p, "Reading the clock…"));
        };
        let now = self.backend.now();
        let value = clock.zone.utc_offset_minutes.map_or_else(
            || clock.zone_label(),
            |offset| format!("{} · {}", clock.zone_label(), time_at(now, offset)),
        );
        let zones = self.zones.as_deref().unwrap_or_default();
        let enabled = self.state.can_refresh() && !zones.is_empty();
        page.child(
            card(p)
                .p_2()
                .gap(px(2.))
                .child(self.picker.render(
                    Choice {
                        value,
                        zones,
                        current: clock.zone.zone.as_deref(),
                        now,
                        enabled,
                    },
                    p,
                    window,
                    cx,
                ))
                .when(!self.picker.is_open(), |d| {
                    d.child(note("The clock keeps running. Only the time it shows changes.", p))
                }),
        )
        .child(card(p).p_2().child(Self::sync_row(clock, now, p, window)))
    }
}
