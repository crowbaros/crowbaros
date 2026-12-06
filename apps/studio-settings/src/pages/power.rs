// SPDX-License-Identifier: MIT
//! Power & Lock page: automatic screen lock and suspend timers.
//!
//! Reads, changes, and watches power settings exclusively through
//! `crowbar-actions` (`power get`, `power set`, and `PowerWatcher`).

use crate::Settings;
use crate::async_state::{AsyncData, AsyncState};
use crate::pages::SettingsPage;
use crate::pages::common::{message_card, page_header, tab_focus};
use crate::theme::Palette;
use crowbar_actions::fulcrum::FulcrumBridge;
use crowbar_actions::power::{
    self, LOCK_TIMEOUTS, Power, PowerPaths, PowerSetArgs, PowerSettings, SUSPEND_TIMEOUTS, format_timeout,
};
use crowbar_actions::watch::PowerSnapshot;
use crowbar_ui::{action_chip, badge, card, divider, section_header};
use gpui::{Context, Div, FocusHandle, Role, Toggled, Window, div, prelude::*};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PowerData {
    pub settings: PowerSettings,
    pub live: bool,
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
pub struct PowerState {
    pub async_state: AsyncState<PowerData>,
    pending_external_snapshot: Option<PowerSnapshot>,
}

impl PowerState {
    pub fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            pending_external_snapshot: None,
        }
    }

    pub fn current(&self) -> PowerSettings {
        self.async_state.value().map(|d| d.settings.clone()).unwrap_or_default()
    }

    pub fn is_live(&self) -> bool {
        self.async_state.value().is_some_and(|d| d.live)
    }

    pub fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub fn finish_refresh(&mut self, result: Result<Power, String>) {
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

    pub fn begin_apply(&mut self) -> bool {
        self.async_state.begin_mutation("Updating power timers…")
    }

    pub fn finish_apply(&mut self, result: Result<Power, String>) -> Result<Power, String> {
        match result {
            Ok(applied) => {
                let status = if applied.live {
                    "Power & lock timers updated live."
                } else {
                    "Power & lock timers saved."
                };
                self.async_state
                    .finish_mutation_ok(PowerData::from(applied.clone()), status);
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
    pub fn should_refresh_for_external_snapshot(&mut self, snapshot: PowerSnapshot) -> bool {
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
    pub fn take_needs_external_refresh(&mut self) -> bool {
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

    pub fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Reading power timers…".into()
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

pub struct PowerPage {
    pub state: PowerState,
    paths: PowerPaths,
    bridge: Arc<dyn FulcrumBridge>,
    refresh_focus: FocusHandle,
}

impl PowerPage {
    pub fn new(paths: PowerPaths, bridge: Arc<dyn FulcrumBridge>, cx: &mut Context<Settings>) -> Self {
        Self {
            state: PowerState::new(),
            paths,
            bridge,
            refresh_focus: tab_focus(cx),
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
}

impl SettingsPage for PowerPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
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
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.async_state.can_refresh()
    }

    fn blocks_close(&self) -> bool {
        self.state.async_state.busy
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state.async_state.error().map(str::to_string)
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let live = self.state.is_live();
        let page = div().flex().flex_col().gap_4().child(page_header(
            "Power & Lock",
            "Automatic screen lock and sleep timers.",
            "power-refresh",
            &self.refresh_focus,
            self.state.async_state.is_loading(),
            self.state.async_state.busy,
            Some((if live { "Live via Fulcrum" } else { "Saved locally" }, live)),
            p,
            window,
            |this, _, cx| {
                this.pages.power.refresh(cx);
            },
            cx,
        ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(p, "Reading power and idle lock timers…"));
        }

        let current = self.state.current();

        let lock_card = card(p)
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(section_header(
                        "Automatic screen lock",
                        Some("Locks the session through Fulcrum when idle. Media playback can inhibit automatic locking."),
                        p,
                    ))
                    .child(badge(
                        format_timeout(current.lock_after_secs),
                        p,
                        current.lock_after_secs > 0,
                    )),
            )
            .child(divider(p))
            .child(div().flex().flex_wrap().gap_2().children(
                LOCK_TIMEOUTS.into_iter().enumerate().map(|(i, (secs, label))| {
                    let selected = current.lock_after_secs == secs;
                    let change = PowerSetArgs {
                        lock_after_secs: Some(secs),
                        suspend_after_secs: None,
                    };
                    action_chip(("power-lock", i), label, p, selected)
                        .role(Role::RadioButton)
                        .aria_label(format!("Automatic screen lock: {label}"))
                        .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.power.apply_change(change.clone(), cx);
                        }))
                }),
            ));

        let suspend_card = card(p)
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(section_header(
                        "Automatic suspend",
                        Some("Preferred inactivity timeout before suspending the machine."),
                        p,
                    ))
                    .child(badge(
                        format_timeout(current.suspend_after_secs),
                        p,
                        current.suspend_after_secs > 0,
                    )),
            )
            .child(divider(p))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(SUSPEND_TIMEOUTS.into_iter().enumerate().map(|(i, (secs, label))| {
                        let selected = current.suspend_after_secs == secs;
                        let change = PowerSetArgs {
                            lock_after_secs: None,
                            suspend_after_secs: Some(secs),
                        };
                        action_chip(("power-suspend", i), label, p, selected)
                            .role(Role::RadioButton)
                            .aria_label(format!("Automatic suspend: {label}"))
                            .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages.power.apply_change(change.clone(), cx);
                            }))
                    })),
            );

        page.child(lock_card).child(suspend_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::fulcrum::FulcrumError;
    use crowbar_actions::input::InputSettings;
    use crowbar_actions::watch::PowerWatcher;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("cb-power-page-{}-{label}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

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
        let dir = TempDir::new("live");
        let paths = PowerPaths::in_dir(dir.0.join("crowbaros"));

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
        assert!(state.is_live());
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
        assert_eq!(state.footer_status(), "Power & lock timers updated live.");
        assert_eq!(state.current().lock_after_secs, 900);
        assert_eq!(power::load_saved(&paths).unwrap().unwrap().lock_after_secs, 900);

        if let Ok(own_snap) = rx.recv_timeout(Duration::from_secs(2)) {
            assert!(!state.should_refresh_for_external_snapshot(own_snap));
        }

        // Idle page ignores watcher notifications until first visit (`on_enter`).
        let mut idle = PowerState::new();
        assert!(!idle.should_refresh_for_external_snapshot(PowerSnapshot {
            settings: Ok(Some(PowerSettings {
                schema_version: 1,
                lock_after_secs: 1800,
                suspend_after_secs: 7200,
            })),
        }));

        // Bridge error surfaces cleanly without overwriting committed state.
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

        // External change (as from `crowbar power set`) triggers a refresh through `power get`.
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
        assert!(state.is_live());
        assert_eq!(state.current().lock_after_secs, 1800);
        assert_eq!(state.current().suspend_after_secs, 7200);
        assert!(state.async_state.error().is_none());
        assert_eq!(state.footer_status(), "Lock: 30 minutes · Suspend: 2 hours");

        // Deleting `power.json` while automatic locking is disabled live must NOT
        // replace the displayed live timers with the 5-minute default; refreshing
        // through `power get` keeps Fulcrum's true live state (`lock_after_secs: 0`).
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
        assert!(state.is_live());
        assert_eq!(state.current().lock_after_secs, 0);
        assert_eq!(state.current().suspend_after_secs, 0);
        assert_eq!(state.footer_status(), "Lock: Never · Suspend: Never");

        // Watcher snapshot arriving while a refresh is in flight must not be lost.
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
