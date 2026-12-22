// SPDX-License-Identifier: MIT
//! Date & Time page: the machine's time zone, chosen in a searchable picker,
//! and whether its clock is synced.

mod picker;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::date_time::{ClockBackend, ago, time_at};
use crate::pages::SettingsPage;
use crate::pages::choices::{activate, control, notice, stacked};
use crate::pages::common::{message_card, page_header, tab_focus, toggled};
use crate::theme::Palette;
use crowbar_actions::time_format::TimeFormat;
use crowbar_actions::time_zone::{ClockStatus, CurrentZone, Zone, city};
use crowbar_actions::zone_suggestions::LOOKUP_SERVICE;
use crowbar_ui::{TEXT_LABEL, TEXT_SUPPORTING, card, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Stateful, Task, Window, div, prelude::*, px, rgb};
use picker::{Choice, Picker};
use std::sync::Arc;
use std::time::Duration;

const WATCH_EVERY: Duration = Duration::from_secs(15);
const ZONES_LAST: i64 = 1800;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Clock {
    zone: CurrentZone,
    sync: Result<ClockStatus, String>,
    suggestions: Result<bool, String>,
}

impl Clock {
    fn read(backend: &dyn ClockBackend) -> Self {
        Self {
            zone: backend.current(),
            sync: backend.sync(),
            suggestions: backend.suggestions(),
        }
    }

    fn zone_label(&self) -> String {
        self.zone.zone.as_deref().map_or_else(|| "Not set".to_owned(), city)
    }

    fn suggestions_word(&self) -> &'static str {
        if self.suggestions == Ok(true) { "On" } else { "Off" }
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
    twenty_four_hour: FocusHandle,
    suggest: FocusHandle,
    open_when_ready: bool,
    begun: u64,
    zones_read_at: i64,
    watch: Option<Task<()>>,
}

impl DateTimePage {
    pub(crate) fn new(backend: Arc<dyn ClockBackend>, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            state: AsyncState::new(),
            zones: Ok(Arc::from([])),
            backend,
            picker: Picker::new(window, cx),
            twenty_four_hour: tab_focus(cx),
            suggest: tab_focus(cx),
            open_when_ready: false,
            begun: 0,
            zones_read_at: 0,
            watch: None,
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        notice(&self.state, None, "")
    }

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

    pub(crate) fn choose(&mut self, zone: &str, window: &mut Window, cx: &mut Context<Settings>) {
        let current = self.state.value().and_then(|clock| clock.zone.zone.as_deref());
        if current == Some(zone) {
            self.picker.close(window, cx);
            return;
        }
        let zone = zone.to_owned();
        let begun = self.change(
            format!("Changing the time zone to {}…", city(&zone)),
            move |backend| backend.set_zone(&zone),
            |clock| format!("The time zone is {}.", clock.zone_label()),
            "The time zone was not changed.",
            cx,
        );
        if begun {
            self.picker.close(window, cx);
        }
    }

    fn suggest(&mut self, enabled: bool, cx: &mut Context<Settings>) {
        self.change(
            "Saving…".to_owned(),
            move |backend| backend.set_suggestions(enabled),
            |clock| format!("Time zone suggestions are {}.", clock.suggestions_word().to_lowercase()),
            "Time zone suggestions were not changed.",
            cx,
        );
    }

    fn change(
        &mut self,
        pending: String,
        change: impl FnOnce(&dyn ClockBackend) -> Result<(), String> + Send + 'static,
        done: impl FnOnce(&Clock) -> String + 'static,
        failed: &'static str,
        cx: &mut Context<Settings>,
    ) -> bool {
        if !self.state.begin_mutation(pending) {
            return false;
        }
        self.begun += 1;
        let backend = Arc::clone(&self.backend);
        let task = cx.background_executor().spawn(async move {
            let changed = change(backend.as_ref());
            (changed, Clock::read(backend.as_ref()))
        });
        cx.spawn(async move |this, cx| {
            let (changed, clock) = task.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.pages.date_time.state;
                match changed {
                    Ok(()) => {
                        log::info!("STUDIO event=date-time-changed");
                        let status = done(&clock);
                        state.finish_mutation_ok(clock, status);
                    }
                    Err(error) => {
                        log::warn!("STUDIO event=date-time-failed {error}");
                        state.sync_value(clock);
                        state.finish_mutation_err(error, failed);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    fn time_format_row(
        &self,
        format: TimeFormat,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Stateful<Div> {
        const LABEL: &str = "Use 24-hour time";
        let on = format == TimeFormat::TwentyFourHour;
        let next = if on {
            TimeFormat::TwelveHour
        } else {
            TimeFormat::TwentyFourHour
        };
        let enabled = self.state.can_refresh();
        let row = control(&self.twenty_four_hour, p, window, enabled)
            .role(Role::Switch)
            .aria_label(LABEL)
            .aria_toggled(toggled(on))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(p.interface.emphasis())
                    .child(LABEL),
            )
            .when(!stacked(window), |row| {
                row.child(div().text_color(rgb(p.muted)).child(if on { "On" } else { "Off" }))
            })
            .child(toggle_pill(on, p));
        activate(row, enabled, cx, move |this, window, cx| {
            let page = &mut this.pages.date_time;
            window.focus(&page.twenty_four_hour, cx);
            page.change(
                "Saving…".to_owned(),
                move |backend| backend.set_time_format(next),
                |_| "The time format is saved.".to_owned(),
                "The time format was not changed.",
                cx,
            );
            this.navigation.reveal = true;
        })
    }

    fn suggestions_row(&self, clock: &Clock, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        const LABEL: &str = "Suggest a new time zone when I travel";
        let on = clock.suggestions == Ok(true);
        let detail = if clock.suggestions.is_err() {
            "This setting could not be read, so suggestions are off. Turn them on to save it again.".to_owned()
        } else {
            format!("Each new network is looked up once at {LOOKUP_SERVICE}, which sees this machine's public address.")
        };
        let enabled = self.state.can_refresh();
        let row = control(&self.suggest, p, window, enabled)
            .role(Role::Switch)
            .aria_label(LABEL)
            .aria_toggled(toggled(on))
            .aria_description(detail.clone())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(p.interface.emphasis())
                    .child(LABEL),
            )
            .when(!stacked(window), |row| {
                row.child(div().text_color(rgb(p.muted)).child(clock.suggestions_word()))
            })
            .child(toggle_pill(on, p));
        div()
            .flex()
            .flex_col()
            .child(activate(row, enabled, cx, move |this, window, cx| {
                window.focus(&this.pages.date_time.suggest, cx);
                this.navigation.reveal = true;
                this.pages.date_time.suggest(!on, cx);
            }))
            .child(note(detail, p))
    }

    fn watch(cx: &mut Context<Settings>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH_EVERY).await;
                let Ok(idle) = this.update(cx, |this, _| {
                    let page = &this.pages.date_time;
                    page.state
                        .can_refresh()
                        .then(|| (Arc::clone(&page.backend), page.begun, page.zones_read_at))
                }) else {
                    return;
                };
                let Some((backend, begun, zones_read_at)) = idle else {
                    continue;
                };
                let read = cx
                    .background_executor()
                    .spawn(async move {
                        let now = backend.now();
                        let moved = now / ZONES_LAST != zones_read_at / ZONES_LAST;
                        let zones = moved.then(|| (now, backend.zones()));
                        (Clock::read(backend.as_ref()), zones)
                    })
                    .await;
                let updated = this.update(cx, |this, cx| {
                    this.pages.date_time.observe(begun, read.0, read.1);
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        })
    }

    #[cfg(test)]
    pub(crate) fn read_now(&self) -> (u64, Clock) {
        (self.begun, Clock::read(self.backend.as_ref()))
    }

    pub(crate) fn observe(&mut self, begun: u64, clock: Clock, zones: Option<(i64, Result<Vec<Zone>, String>)>) {
        if begun != self.begun || self.state.value().is_none() {
            return;
        }
        if self
            .state
            .value()
            .is_some_and(|shown| shown.zone.zone != clock.zone.zone || shown.suggestions != clock.suggestions)
        {
            self.state.status.clear();
        }
        self.state.sync_value(clock);
        if let Some((at, zones)) = zones {
            self.take_zones(at, zones);
        }
    }

    fn take_zones(&mut self, at: i64, zones: Result<Vec<Zone>, String>) {
        match &zones {
            Ok(zones) => log::info!("STUDIO event=date-time-loaded zones={}", zones.len()),
            Err(error) => log::warn!("STUDIO event=time-zones-unavailable {error}"),
        }
        self.zones = zones.map(Arc::from);
        self.zones_read_at = at;
        if let Ok(zones) = &self.zones {
            self.picker.follow(zones);
        }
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
        self.begun += 1;
        let task = cx
            .background_executor()
            .spawn(async move { (Clock::read(backend.as_ref()), backend.now(), backend.zones()) });
        cx.spawn(async move |this, cx| {
            let (clock, at, zones) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.date_time;
                page.state.finish_ready(clock);
                page.take_zones(at, zones);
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
        if self.zones.is_err() {
            self.picker.close(window, cx);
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
        let format = crowbar_ui::time_format::current(cx);
        let value = clock.zone.utc_offset_minutes.map_or_else(
            || clock.zone_label(),
            |offset| format!("{} · {}", clock.zone_label(), time_at(format, now, offset)),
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
                        format,
                        enabled,
                    },
                    p,
                    window,
                    cx,
                ))
                .child(self.time_format_row(format, p, window, cx))
                .child(self.suggestions_row(clock, p, window, cx)),
        )
        .child(card(p).p_2().child(Self::sync_row(clock, now, p, window)))
    }
}
