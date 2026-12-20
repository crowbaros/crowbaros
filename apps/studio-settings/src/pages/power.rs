// SPDX-License-Identifier: MIT
//! Power & Lock page: automatic screen lock and suspend timers.
//!
//! Reads, changes, and watches power settings exclusively through
//! `crowbar-actions` (`power get`, `power set`, and `PowerWatcher`).

use crate::Settings;
use crate::async_state::{AsyncData, AsyncState};
use crate::pages::SettingsPage;
use crate::pages::choices::{self, Choices, Field};
use crate::pages::common::{message_card, page_header, tab_focus, toggled};
use crate::theme::Palette;
use crowbar_actions::fulcrum::FulcrumBridge;
use crowbar_actions::idle_art::{self, IdleArtPaths, IdleArtSettings, Profile};
use crowbar_actions::power::{
    self, LOCK_TIMEOUTS, Power, PowerPaths, PowerSetArgs, PowerSettings, SUSPEND_TIMEOUTS, format_timeout,
};
use crowbar_actions::watch::PowerSnapshot;
use crowbar_ui::{TEXT_SUPPORTING, card, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PowerData {
    pub(crate) settings: PowerSettings,
    pub(crate) live: bool,
}

impl From<Power> for PowerData {
    fn from(value: Power) -> Self {
        Self {
            settings: value.to_settings(),
            live: value.live,
        }
    }
}

/// Pure, GPUI-independent state machine for the Power & Lock page.
pub(crate) struct PowerState {
    pub(crate) async_state: AsyncState<PowerData>,
    pending_external_snapshot: Option<PowerSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IdleArtData {
    enabled: bool,
    settings: IdleArtSettings,
}

impl Default for IdleArtData {
    fn default() -> Self {
        Self {
            enabled: false,
            settings: IdleArtSettings::default(),
        }
    }
}

struct IdleArtState {
    async_state: AsyncState<IdleArtData>,
}

impl IdleArtState {
    fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
        }
    }

    fn current(&self) -> IdleArtData {
        self.async_state.value().cloned().unwrap_or_default()
    }

    fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    fn finish_refresh(&mut self, result: Result<Option<IdleArtSettings>, String>) {
        match result {
            Ok(Some(settings)) => self.async_state.finish_ready(IdleArtData {
                enabled: true,
                settings,
            }),
            Ok(None) => self.async_state.finish_ready(IdleArtData::default()),
            Err(error) => self.async_state.finish_load_failed(error),
        }
    }

    fn begin_apply(&mut self) -> bool {
        self.async_state.begin_mutation("Saving idle art settings…")
    }

    fn finish_apply(&mut self, result: Result<IdleArtData, String>) {
        match result {
            Ok(data) => self.async_state.finish_mutation_ok(data, "Idle art settings saved."),
            Err(error) => self.async_state.finish_mutation_err(error, "Idle art update failed."),
        }
    }
}

impl PowerState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            pending_external_snapshot: None,
        }
    }

    pub(crate) fn current(&self) -> PowerSettings {
        self.async_state.value().map_or_default(|d| d.settings.clone())
    }

    fn live(&self) -> Option<bool> {
        self.async_state.value().map(|data| data.live)
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, result: Result<Power, String>) {
        match result {
            Ok(loaded) => {
                self.async_state.finish_ready(PowerData::from(loaded));
                self.async_state.status.clear();
            }
            Err(err) => {
                self.async_state.finish_load_failed(err);
            }
        }
    }

    pub(crate) fn begin_apply(&mut self) -> bool {
        self.async_state.begin_mutation("Updating power timers…")
    }

    pub(crate) fn finish_apply(&mut self, result: Result<Power, String>) -> Result<Power, String> {
        match result {
            Ok(applied) => {
                self.async_state
                    .finish_mutation_ok(PowerData::from(applied.clone()), "Power settings saved.");
                Ok(applied)
            }
            Err(err) => {
                self.async_state
                    .finish_mutation_err(err.clone(), "Power update failed.");
                Err(err)
            }
        }
    }

    /// Handles an external power change reported by
    /// `crowbar_actions::watch::PowerWatcher` (for example from `crowbar` or
    /// the Agent).
    ///
    /// Returns `true` when the page should re-query `power get` (which checks
    /// Fulcrum's live timers before falling back to disk) rather than treating
    /// a saved-file snapshot as live state.
    ///
    /// - While the page is `Idle` (never entered), ignores the event so
    ///   [`PowerPage::on_enter`] loads fresh state on first visit.
    /// - If a refresh or apply is currently in flight, remembers the latest
    ///   snapshot so [`Self::take_needs_external_refresh`] can trigger a
    ///   follow-up `power get` once the in-flight operation finishes.
    pub(crate) fn should_refresh_for_external_snapshot(&mut self, snapshot: PowerSnapshot) -> bool {
        if self.async_state.is_idle() {
            return false;
        }
        if self.async_state.is_in_flight() {
            self.pending_external_snapshot = Some(snapshot);
            return false;
        }
        self.snapshot_requires_refresh(&snapshot)
    }

    /// Returns `true` when a watcher snapshot arrived while a refresh or apply
    /// was in flight and disagrees with the now-committed state (or failed to
    /// parse), indicating the page should re-read `power get`.
    pub(crate) fn take_needs_external_refresh(&mut self) -> bool {
        let Some(snapshot) = self.pending_external_snapshot.take() else {
            return false;
        };
        self.snapshot_requires_refresh(&snapshot)
    }

    fn snapshot_requires_refresh(&self, snapshot: &PowerSnapshot) -> bool {
        match &snapshot.settings {
            Ok(saved) => {
                let next = saved.clone().unwrap_or_default();
                if let Some(current) = self.async_state.value() {
                    current.settings != next
                } else {
                    matches!(self.async_state.data, AsyncData::Failed(_))
                }
            }
            Err(err) => {
                log::warn!("STUDIO event=power-watch-invalid {}", err.message);
                true
            }
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        choices::notice(&self.async_state, self.live(), "Saved")
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Reading power timers…".into()
        } else if self.async_state.value().is_none() {
            "Power settings unavailable".into()
        } else {
            let cur = self.current();
            format!(
                "Lock: {} · Suspend: {}",
                format_timeout(cur.lock_after_secs),
                format_timeout(cur.suspend_after_secs)
            )
        }
    }
}

pub(crate) struct PowerPage {
    pub(crate) state: PowerState,
    paths: PowerPaths,
    bridge: Arc<dyn FulcrumBridge>,
    choices: Choices,
    lock: Field,
    suspend: Field,
    idle_paths: IdleArtPaths,
    idle_art: IdleArtState,
    idle_profile: Field,
    idle_enabled_focus: FocusHandle,
    idle_fixed_focus: FocusHandle,
    idle_gentle_focus: FocusHandle,
    idle_dim_focus: FocusHandle,
    idle_natural_focus: FocusHandle,
}

impl PowerPage {
    pub(crate) fn new(
        paths: PowerPaths,
        idle_paths: IdleArtPaths,
        bridge: Arc<dyn FulcrumBridge>,
        cx: &mut Context<Settings>,
    ) -> Self {
        Self {
            state: PowerState::new(),
            paths,
            bridge,
            choices: Choices::default(),
            lock: Field::new("Screen lock", cx),
            suspend: Field::new("Suspend", cx)
                .described_by("CrowbarOS saves your choice. Automatic suspend is unavailable."),
            idle_paths,
            idle_art: IdleArtState::new(),
            idle_profile: Field::new("Playback", cx),
            idle_enabled_focus: tab_focus(cx),
            idle_fixed_focus: tab_focus(cx),
            idle_gentle_focus: tab_focus(cx),
            idle_dim_focus: tab_focus(cx),
            idle_natural_focus: tab_focus(cx),
        }
    }

    fn apply_change(&mut self, args: PowerSetArgs, cx: &mut Context<Settings>) {
        if !self.state.begin_apply() {
            return;
        }
        let paths = self.paths.clone();
        let bridge = Arc::clone(&self.bridge);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { power::set_with(&paths, &args, bridge.as_ref()).map_err(|e| e.message) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.power.state.finish_apply(result) {
                    Ok(applied) => {
                        log::info!(
                            "STUDIO event=power-applied live={} lock={} suspend={}",
                            applied.live,
                            applied.lock_after_secs,
                            applied.suspend_after_secs
                        );
                    }
                    Err(err) => log::warn!("STUDIO event=power-apply-failed {err}"),
                }
                if this.pages.power.state.take_needs_external_refresh() {
                    this.pages.power.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_idle_change(&mut self, data: IdleArtData, cx: &mut Context<Settings>) {
        if !self.idle_art.begin_apply() {
            return;
        }
        let paths = self.idle_paths.clone();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            if data.enabled {
                idle_art::set(&paths, &data.settings)
                    .map(|settings| IdleArtData {
                        enabled: true,
                        settings,
                    })
                    .map_err(|error| error.message)
            } else {
                idle_art::disable(&paths)
                    .map(|()| IdleArtData::default())
                    .map_err(|error| error.message)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pages.power.idle_art.finish_apply(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_idle(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.idle_art.begin_refresh() {
            return false;
        }
        let paths = self.idle_paths.clone();
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { idle_art::load_saved(&paths).map_err(|error| error.message) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pages.power.idle_art.finish_refresh(result);
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn render_idle_art(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let data = self.idle_art.current();
        let available = idle_art::installed();
        if !available || self.idle_art.async_state.is_initial_loading() {
            let status = if available {
                "Reading Fjord idle-art preferences…"
            } else {
                "Fjord is not installed in this image. Install a tested Murmuration pair during the next Base build to enable it."
            };
            return card(p).p_2().child(
                div()
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child(status),
            );
        }
        let enabled = available && !self.idle_art.async_state.is_in_flight();
        let rows = self
            .choices
            .rows(|this| &mut this.pages.power.choices, enabled, p, window, cx);
        let profile = rows.row(
            &self.idle_profile,
            match data.settings.profile {
                Profile::Automatic => "Automatic".into(),
                Profile::Eco => "Eco (30 fps)".into(),
                Profile::Balanced => "Balanced (60 fps)".into(),
            },
            [
                ("Automatic".into(), data.settings.profile == Profile::Automatic),
                ("Eco (30 fps)".into(), data.settings.profile == Profile::Eco),
                ("Balanced (60 fps)".into(), data.settings.profile == Profile::Balanced),
            ],
            |this, index, cx| {
                let page = &mut this.pages.power;
                let mut next = page.idle_art.current();
                next.enabled = true;
                next.settings.profile = [Profile::Automatic, Profile::Eco, Profile::Balanced][index];
                page.apply_idle_change(next, cx);
            },
        );
        let switch = |focus: &FocusHandle,
                      label: &'static str,
                      description: &'static str,
                      value: bool,
                      apply: fn(&mut IdleArtSettings)| {
            let control = choices::control(focus, p, window, enabled)
                .role(Role::Switch)
                .aria_label(label)
                .aria_description(description)
                .aria_toggled(toggled(value))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(p.interface.emphasis())
                        .child(label),
                )
                .when(!choices::stacked(window), |d| {
                    d.child(div().text_color(rgb(p.muted)).child(if value { "On" } else { "Off" }))
                })
                .child(toggle_pill(value, p));
            choices::activate(control, enabled, cx, move |this, _, cx| {
                let page = &mut this.pages.power;
                let mut next = page.idle_art.current();
                next.enabled = true;
                apply(&mut next.settings);
                page.apply_idle_change(next, cx);
            })
        };
        let switches = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(switch(
                &self.idle_fixed_focus,
                "Fixed camera",
                "Keep the camera path fixed while the flock moves.",
                data.settings.fixed,
                |settings| settings.fixed = !settings.fixed,
            ))
            .child(switch(
                &self.idle_gentle_focus,
                "Gentle motion",
                "Prefer slower, less energetic flock motion.",
                data.settings.gentle,
                |settings| settings.gentle = !settings.gentle,
            ))
            .child(switch(
                &self.idle_dim_focus,
                "Dim scene",
                "Use the dimmer Fjord presentation.",
                data.settings.dim,
                |settings| settings.dim = !settings.dim,
            ))
            .child(switch(
                &self.idle_natural_focus,
                "Natural lighting",
                "Use the natural lighting variant.",
                data.settings.natural,
                |settings| settings.natural = !settings.natural,
            ));
        let toggle = choices::control(
            &self.idle_enabled_focus,
            p,
            window,
            available && !self.idle_art.async_state.is_in_flight(),
        )
        .role(Role::Switch)
        .aria_label("Fjord idle art")
        .aria_description("Show Fjord after the desktop has been idle for two minutes.")
        .aria_toggled(toggled(data.enabled))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_weight(p.interface.emphasis())
                .child("Fjord idle art"),
        )
        .when(!choices::stacked(window), |d| {
            d.child(
                div()
                    .text_color(rgb(p.muted))
                    .child(if data.enabled { "On" } else { "Off" }),
            )
        })
        .child(toggle_pill(data.enabled, p));
        let toggle = choices::activate(
            toggle,
            available && !self.idle_art.async_state.is_in_flight(),
            cx,
            move |this, _, cx| {
                let page = &mut this.pages.power;
                let current = page.idle_art.current();
                let mut next = current.clone();
                next.enabled = !current.enabled;
                page.apply_idle_change(next, cx);
            },
        );
        let status = if data.enabled {
            "Fjord starts after two minutes of idle time. Input dismisses it immediately."
        } else {
            "Fjord is off. Turn it on to show the screensaver after two minutes of idle time."
        };
        card(p)
            .p_2()
            .gap(px(2.))
            .child(toggle)
            .child(profile)
            .child(switches)
            .child(
                div()
                    .px(px(9.))
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child(status),
            )
    }
}

impl SettingsPage for PowerPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
        if self.idle_art.async_state.is_idle() {
            self.refresh_idle(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.begin_refresh() {
            return false;
        }
        let paths = self.paths.clone();
        let bridge = Arc::clone(&self.bridge);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { power::get_with(&paths, bridge.as_ref()).map_err(|e| e.message) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match &result {
                    Ok(settings) => {
                        log::info!(
                            "STUDIO event=power-loaded live={} lock={} suspend={}",
                            settings.live,
                            settings.lock_after_secs,
                            settings.suspend_after_secs
                        );
                    }
                    Err(err) => log::warn!("STUDIO event=power-load-failed {err}"),
                }
                this.pages.power.state.finish_refresh(result);
                if this.pages.power.state.take_needs_external_refresh() {
                    this.pages.power.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        self.refresh_idle(cx);
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.async_state.can_refresh()
    }

    fn blocks_close(&self) -> bool {
        self.state.async_state.busy || self.idle_art.async_state.busy
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state
            .async_state
            .error()
            .or_else(|| self.idle_art.async_state.error())
            .map(str::to_string)
    }

    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.choices.hide();
    }

    fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.choices.close(window, cx)
    }

    fn prepare_render(&mut self, _: Palette, window: &mut Window, _: &gpui::FocusHandle, _: &mut Context<Settings>) {
        self.choices.prepare(window);
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let page = div().flex().flex_col().gap_4().children(page_header(
            "Power & Lock",
            "Screen lock and suspend preferences.",
            self.state.live(),
            p,
            window,
        ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(p, "Reading power and idle lock timers…"));
        }

        let Some(data) = self.state.async_state.value() else {
            return page.child(message_card(p, "Choose Refresh to read power settings again."));
        };
        let current = &data.settings;
        let choices = self.choices.rows(
            |this| &mut this.pages.power.choices,
            !self.state.async_state.is_in_flight(),
            p,
            window,
            cx,
        );
        let idle = self.render_idle_art(p, window, cx);
        page.child(
            card(p)
                .p_2()
                .gap(px(2.))
                .child(choices.row(
                    &self.lock,
                    format_timeout(current.lock_after_secs),
                    LOCK_TIMEOUTS.map(|(secs, label)| (label.to_owned(), secs == current.lock_after_secs)),
                    |this, index, cx| {
                        this.pages.power.apply_change(
                            PowerSetArgs {
                                lock_after_secs: Some(LOCK_TIMEOUTS[index].0),
                                suspend_after_secs: None,
                            },
                            cx,
                        );
                    },
                ))
                .child(choices.row(
                    &self.suspend,
                    format_timeout(current.suspend_after_secs),
                    SUSPEND_TIMEOUTS.map(|(secs, label)| (label.to_owned(), secs == current.suspend_after_secs)),
                    |this, index, cx| {
                        this.pages.power.apply_change(
                            PowerSetArgs {
                                lock_after_secs: None,
                                suspend_after_secs: Some(SUSPEND_TIMEOUTS[index].0),
                            },
                            cx,
                        );
                    },
                )),
        )
        .child(
            div()
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child(if data.live {
                    "Screen lock changes take effect immediately. Media playback can delay locking."
                } else {
                    "Screen lock changes are saved for your next session. Media playback can delay locking."
                }),
        )
        .child(idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::fulcrum::FulcrumError;
    use crowbar_actions::input::InputSettings;
    use crowbar_actions::watch::PowerWatcher;
    use std::fs;
    use std::sync::Mutex;
    use std::time::Duration;

    struct LiveBridge {
        power: Mutex<PowerSettings>,
        fail_configure: bool,
    }

    impl FulcrumBridge for LiveBridge {
        fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
            Err(FulcrumError::NotConfigured("unused".into()))
        }

        fn configure_input(&self, _: &InputSettings) -> Result<(), FulcrumError> {
            Err(FulcrumError::NotConfigured("unused".into()))
        }

        fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
            Ok(self.power.lock().unwrap().clone())
        }

        fn configure_power(&self, settings: &PowerSettings) -> Result<(), FulcrumError> {
            if self.fail_configure {
                return Err(FulcrumError::Rejected("bridge refused timer".into()));
            }
            *self.power.lock().unwrap() = settings.clone();
            Ok(())
        }
    }

    #[test]
    fn power_state_uses_actions_and_updates_from_external_watcher() {
        let dir = tempfile::Builder::new().prefix("cb-power-page-").tempdir().unwrap();
        let paths = PowerPaths::in_dir(dir.path().join("crowbaros"));

        let bridge = LiveBridge {
            power: Mutex::new(PowerSettings {
                schema_version: 1,
                lock_after_secs: 300,
                suspend_after_secs: 0,
            }),
            fail_configure: false,
        };
        let mut state = PowerState::new();
        assert!(state.begin_refresh());
        assert!(!state.begin_apply(), "apply must be blocked while refresh is in flight");
        let loaded = power::get_with(&paths, &bridge).map_err(|e| e.message);
        state.finish_refresh(loaded);
        assert_eq!(state.live(), Some(true));
        assert_eq!(state.footer_status(), "Lock: 5 minutes · Suspend: Never");

        let (watch_handle, rx) = PowerWatcher::spawn(paths.clone()).unwrap();

        assert!(state.begin_apply());
        let res = power::set_with(
            &paths,
            &PowerSetArgs {
                lock_after_secs: Some(900),
                suspend_after_secs: Some(3600),
            },
            &bridge,
        )
        .map_err(|e| e.message);
        let applied = state.finish_apply(res).unwrap();
        assert!(applied.live);
        assert_eq!(state.footer_status(), "Power settings saved.");
        assert_eq!(state.current().lock_after_secs, 900);
        assert_eq!(power::load_saved(&paths).unwrap().unwrap().lock_after_secs, 900);

        if let Ok(own_snap) = rx.recv_timeout(Duration::from_secs(2)) {
            assert!(!state.should_refresh_for_external_snapshot(own_snap));
        }

        let mut idle = PowerState::new();
        assert!(!idle.should_refresh_for_external_snapshot(PowerSnapshot {
            settings: Ok(Some(PowerSettings {
                schema_version: 1,
                lock_after_secs: 1800,
                suspend_after_secs: 7200,
            })),
        }));

        let failing = LiveBridge {
            power: Mutex::new(state.current()),
            fail_configure: true,
        };
        assert!(state.begin_apply());
        let err = power::set_with(
            &paths,
            &PowerSetArgs {
                lock_after_secs: Some(120),
                suspend_after_secs: None,
            },
            &failing,
        )
        .map_err(|e| e.message);
        assert!(state.finish_apply(err).is_err());
        assert_eq!(state.async_state.error(), Some("bridge refused timer"));
        assert_eq!(state.current().lock_after_secs, 900);
        assert_eq!(state.current().suspend_after_secs, 3600);

        power::set_with(
            &paths,
            &PowerSetArgs {
                lock_after_secs: Some(1800),
                suspend_after_secs: Some(7200),
            },
            &bridge,
        )
        .unwrap();
        let snap = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher should report external power change");
        assert!(state.should_refresh_for_external_snapshot(snap));
        assert_eq!(
            state.current().lock_after_secs,
            900,
            "watcher event must not overwrite live state directly from disk"
        );
        assert!(state.begin_refresh());
        let refreshed = power::get_with(&paths, &bridge).map_err(|e| e.message);
        state.finish_refresh(refreshed);
        assert_eq!(state.live(), Some(true));
        assert_eq!(state.current().lock_after_secs, 1800);
        assert_eq!(state.current().suspend_after_secs, 7200);
        assert!(state.async_state.error().is_none());
        assert_eq!(state.footer_status(), "Lock: 30 minutes · Suspend: 2 hours");

        assert!(state.begin_apply());
        let disabled = power::set_with(
            &paths,
            &PowerSetArgs {
                lock_after_secs: Some(0),
                suspend_after_secs: Some(0),
            },
            &bridge,
        )
        .map_err(|e| e.message);
        state.finish_apply(disabled).unwrap();
        if let Ok(own_snap) = rx.recv_timeout(Duration::from_secs(2)) {
            assert!(!state.should_refresh_for_external_snapshot(own_snap));
        }
        fs::remove_file(paths.power_path()).unwrap();
        let delete_snap = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher should report deleted power.json");
        assert!(delete_snap.settings.as_ref().unwrap().is_none());
        assert!(state.should_refresh_for_external_snapshot(delete_snap));
        assert_eq!(
            state.current().lock_after_secs,
            0,
            "deleting power.json must not replace live disabled timer with default before refresh"
        );
        assert!(state.begin_refresh());
        let live_after_delete = power::get_with(&paths, &bridge).map_err(|e| e.message);
        state.finish_refresh(live_after_delete);
        assert_eq!(state.live(), Some(true));
        assert_eq!(state.current().lock_after_secs, 0);
        assert_eq!(state.current().suspend_after_secs, 0);
        assert_eq!(state.footer_status(), "Lock: Never · Suspend: Never");

        assert!(state.begin_refresh());
        let concurrent = PowerSnapshot {
            settings: Ok(Some(PowerSettings {
                schema_version: 1,
                lock_after_secs: 120,
                suspend_after_secs: 900,
            })),
        };
        assert!(!state.should_refresh_for_external_snapshot(concurrent));
        let stale = power::get_with(&paths, &bridge).map_err(|e| e.message);
        state.finish_refresh(stale);
        assert!(
            state.take_needs_external_refresh(),
            "in-flight watcher update must schedule a follow-up refresh"
        );
        assert!(!state.take_needs_external_refresh());

        drop(watch_handle);
    }
}
