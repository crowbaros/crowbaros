// SPDX-License-Identifier: MIT
//! Power & Lock page: automatic screen lock and suspend timers.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::fulcrum::FulcrumControl;
use crate::pages::SettingsPage;
use crate::pages::common::{message_card, page_header, tab_focus};
use crate::power_config::{
    self, LOCK_TIMEOUTS, PowerSettings, SUSPEND_TIMEOUTS, format_timeout,
};
use crate::theme::Palette;
use crowbar_ui::{action_chip, badge, card, divider, section_header};
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PowerData {
    pub settings: PowerSettings,
    pub live: bool,
}

/// Pure, GPUI-independent state machine for the Power & Lock page.
pub struct PowerState {
    pub async_state: AsyncState<PowerData>,
}

impl PowerState {
    pub fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
        }
    }

    pub fn current(&self) -> PowerSettings {
        self.async_state
            .value()
            .map(|d| d.settings.clone())
            .unwrap_or_default()
    }

    pub fn is_live(&self) -> bool {
        self.async_state.value().is_some_and(|d| d.live)
    }

    pub fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub fn finish_refresh(&mut self, settings: PowerSettings, live: bool) {
        self.async_state.finish_ready(PowerData { settings, live });
    }

    pub fn begin_apply(&mut self, next: PowerSettings) -> Option<PowerSettings> {
        let clean = next.clamped();
        if !self.async_state.begin_mutation("Updating power timers…") {
            return None;
        }
        Some(clean)
    }

    pub fn finish_apply(
        &mut self,
        result: Result<(PowerSettings, power_config::ApplyOutcome), String>,
    ) -> Result<power_config::ApplyOutcome, String> {
        match result {
            Ok((applied, outcome)) => {
                if let Some(save_err) = &outcome.save_error {
                    self.async_state.finish_mutation_ok(
                        PowerData {
                            settings: applied,
                            live: outcome.live,
                        },
                        "Power timers applied live; could not save.",
                    );
                    self.async_state.error = Some(save_err.clone());
                } else {
                    let status = if outcome.live {
                        "Power & lock timers updated live."
                    } else {
                        "Power & lock timers saved."
                    };
                    self.async_state.finish_mutation_ok(
                        PowerData {
                            settings: applied,
                            live: outcome.live,
                        },
                        status,
                    );
                }
                Ok(outcome)
            }
            Err(err) => {
                self.async_state
                    .finish_mutation_err(err.clone(), "Power update failed.");
                Err(err)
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
    fulcrum: Arc<dyn FulcrumControl>,
    refresh_focus: FocusHandle,
}

impl PowerPage {
    pub fn new(fulcrum: Arc<dyn FulcrumControl>, cx: &mut Context<Settings>) -> Self {
        Self {
            state: PowerState::new(),
            fulcrum,
            refresh_focus: tab_focus(cx),
        }
    }

    fn apply_settings(&mut self, next: PowerSettings, cx: &mut Context<Settings>) {
        let Some(clean) = self.state.begin_apply(next) else {
            return;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            power_config::apply_and_save_with(fulcrum.as_ref(), None, &clean)
                .map(|live| (clean, live))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let logged = result.as_ref().ok().cloned();
                match this.pages.power.state.finish_apply(result) {
                    Ok(outcome) => {
                        if let Some(save_err) = &outcome.save_error {
                            log::warn!("STUDIO event=power-save-failed {save_err}");
                        }
                        if let Some((applied, _)) = logged {
                            log::info!(
                                "STUDIO event=power-applied live={} lock={} suspend={}",
                                outcome.live,
                                applied.lock_after_secs,
                                applied.suspend_after_secs
                            );
                        }
                    }
                    Err(err) => log::warn!("STUDIO event=power-apply-failed {err}"),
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
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { power_config::load_live_or_saved_with(fulcrum.as_ref(), None) });
        cx.spawn(async move |this, cx| {
            let (settings, live) = task.await;
            let _ = this.update(cx, |this, cx| {
                log::info!(
                    "STUDIO event=power-loaded live={} lock={} suspend={}",
                    live,
                    settings.lock_after_secs,
                    settings.suspend_after_secs
                );
                this.pages.power.state.finish_refresh(settings, live);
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
                    let next_cfg = PowerSettings {
                        lock_after_secs: secs,
                        ..current.clone()
                    };
                    action_chip(("power-lock", i), label, p, selected).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pages.power.apply_settings(next_cfg.clone(), cx);
                        },
                    ))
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
            .child(div().flex().flex_wrap().gap_2().children(
                SUSPEND_TIMEOUTS.into_iter().enumerate().map(|(i, (secs, label))| {
                    let selected = current.suspend_after_secs == secs;
                    let next_cfg = PowerSettings {
                        suspend_after_secs: secs,
                        ..current.clone()
                    };
                    action_chip(("power-suspend", i), label, p, selected).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pages.power.apply_settings(next_cfg.clone(), cx);
                        },
                    ))
                }),
            ));

        page.child(lock_card).child(suspend_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::{DisplayError, OutputDraft, OutputInfo};
    use crate::fulcrum::FulcrumError;
    use crate::input_config::InputSettings;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "cb-power-page-{}-{label}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct LiveFulcrum {
        power: Mutex<PowerSettings>,
        fail_configure: bool,
    }

    impl FulcrumControl for LiveFulcrum {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            Err(DisplayError::Unavailable("unused".into()))
        }
        fn apply_outputs(&self, _: &[OutputInfo], _: &[OutputDraft]) -> Result<Vec<String>, DisplayError> {
            Err(DisplayError::Unavailable("unused".into()))
        }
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
                return Err(FulcrumError::Failed("bridge refused timer".into()));
            }
            *self.power.lock().unwrap() = settings.clone();
            Ok(())
        }
    }

    #[test]
    fn power_state_applies_live_and_persists_or_surfaces_rejection() {
        let dir = TempDir::new("live");
        let cfg_path = dir.0.join("crowbaros/power.json");

        let fulcrum = LiveFulcrum {
            power: Mutex::new(PowerSettings {
                schema_version: 1,
                lock_after_secs: 300,
                suspend_after_secs: 0,
            }),
            fail_configure: false,
        };
        let mut state = PowerState::new();
        assert!(state.begin_refresh());
        assert!(
            state.begin_apply(PowerSettings::default()).is_none(),
            "apply must be blocked while refresh is in flight"
        );
        let (loaded, live) = power_config::load_live_or_saved_with(&fulcrum, Some(&cfg_path));
        state.finish_refresh(loaded, live);
        assert!(state.is_live());
        assert_eq!(state.footer_status(), "Lock: 5 minutes · Suspend: Never");

        let next = PowerSettings {
            schema_version: 1,
            lock_after_secs: 900,
            suspend_after_secs: 3600,
        };
        let clean = state.begin_apply(next).unwrap();
        let res = power_config::apply_and_save_with(&fulcrum, Some(&cfg_path), &clean)
            .map(|l| (clean, l));
        assert_eq!(
            state.finish_apply(res),
            Ok(power_config::ApplyOutcome {
                live: true,
                save_error: None,
            })
        );
        assert_eq!(state.footer_status(), "Power & lock timers updated live.");
        assert_eq!(state.current().lock_after_secs, 900);
        assert_eq!(power_config::load_from(&cfg_path).unwrap().unwrap().lock_after_secs, 900);

        // Bridge error surfaces cleanly without overwriting committed state.
        let failing = LiveFulcrum {
            power: Mutex::new(PowerSettings::default()),
            fail_configure: true,
        };
        let clean2 = state.begin_apply(PowerSettings::default()).unwrap();
        let err = power_config::apply_and_save_with(&failing, Some(&cfg_path), &clean2)
            .map(|l| (clean2, l));
        assert!(state.finish_apply(err).is_err());
        assert_eq!(state.async_state.error(), Some("bridge refused timer"));
        assert_eq!(
            state.current().lock_after_secs,
            900,
            "rejected apply must preserve previous committed lock timer"
        );
        assert_eq!(
            state.current().suspend_after_secs,
            3600,
            "rejected apply must preserve previous committed suspend timer"
        );

        // Live apply succeeding while disk persistence fails must reflect the live timer
        // and surface the persistence error so subsequent edits do not revert Fulcrum.
        let unwritable = dir.0.join("not-a-dir");
        fs::write(&unwritable, "blocker").unwrap();
        let bad_cfg = unwritable.join("power.json");
        let live_next = PowerSettings {
            lock_after_secs: 1800,
            ..state.current()
        };
        let clean3 = state.begin_apply(live_next).unwrap();
        let partial = power_config::apply_and_save_with(&fulcrum, Some(&bad_cfg), &clean3)
            .map(|o| (clean3, o));
        let outcome = state.finish_apply(partial).unwrap();
        assert!(outcome.live);
        assert!(outcome.save_error.is_some());
        assert_eq!(state.current().lock_after_secs, 1800);
        assert_eq!(state.current().suspend_after_secs, 3600);
        assert!(state.async_state.error().is_some());
        assert_eq!(
            state.footer_status(),
            "Power timers applied live; could not save."
        );
    }
}
