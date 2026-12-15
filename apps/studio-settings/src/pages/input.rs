// SPDX-License-Identifier: MIT

mod spelling;

use crate::Settings;
use crate::async_state::{AsyncData, AsyncState};
use crate::pages::SettingsPage;
use crate::pages::choices::{self, Choices, Field};
use crate::pages::common::{message_card, page_header, tab_focus, toggled};
use crate::theme::Palette;
use crowbar_actions::fulcrum::FulcrumBridge;
use crowbar_actions::input::{
    self, Input, InputPaths, InputSetArgs, InputSettings, LAYOUTS, POINTER_SPEEDS, REPEAT_DELAYS, REPEAT_RATES,
};
use crowbar_actions::watch::InputSnapshot;
use crowbar_ui::{TEXT_SUPPORTING, card, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InputData {
    pub(crate) settings: InputSettings,
    pub(crate) live: bool,
}

impl From<Input> for InputData {
    fn from(value: Input) -> Self {
        Self {
            settings: value.to_settings(),
            live: value.live,
        }
    }
}

/// Pure, GPUI-independent state machine for the Input page.
pub(crate) struct InputState {
    pub(crate) async_state: AsyncState<InputData>,
    pending_external_snapshot: Option<InputSnapshot>,
}

impl InputState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            pending_external_snapshot: None,
        }
    }

    pub(crate) fn current(&self) -> InputSettings {
        self.async_state.value().map_or_default(|d| d.settings.clone())
    }

    fn live(&self) -> Option<bool> {
        self.async_state.value().map(|data| data.live)
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, result: Result<Input, String>) {
        match result {
            Ok(loaded) => {
                self.async_state.finish_ready(InputData::from(loaded));
                self.async_state.status.clear();
            }
            Err(err) => {
                self.async_state.finish_load_failed(err);
            }
        }
    }

    pub(crate) fn begin_apply(&mut self) -> bool {
        self.async_state.begin_mutation("Applying input settings…")
    }

    pub(crate) fn finish_apply(&mut self, result: Result<Input, String>) -> Result<Input, String> {
        match result {
            Ok(applied) => {
                let status = if applied.live {
                    "Input settings applied live."
                } else {
                    "Input settings saved."
                };
                self.async_state
                    .finish_mutation_ok(InputData::from(applied.clone()), status);
                Ok(applied)
            }
            Err(err) => {
                self.async_state
                    .finish_mutation_err(err.clone(), "Input change failed.");
                Err(err)
            }
        }
    }

    /// Handles an external input change reported by
    /// `crowbar_actions::watch::InputWatcher` (for example from `crowbar` or
    /// the Agent).
    ///
    /// Returns `true` when the page should re-query `input get` (which checks
    /// Fulcrum's live input state before falling back to disk) rather than
    /// treating a saved-file snapshot as live state.
    ///
    /// - While the page is `Idle` (never entered), ignores the event so
    ///   [`InputPage::on_enter`] loads fresh state on first visit.
    /// - If a refresh or apply is currently in flight, remembers the latest
    ///   snapshot so [`Self::take_needs_external_refresh`] can trigger a
    ///   follow-up `input get` once the in-flight operation finishes.
    pub(crate) fn should_refresh_for_external_snapshot(&mut self, snapshot: InputSnapshot) -> bool {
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
    /// parse), indicating the page should re-read `input get`.
    pub(crate) fn take_needs_external_refresh(&mut self) -> bool {
        let Some(snapshot) = self.pending_external_snapshot.take() else {
            return false;
        };
        self.snapshot_requires_refresh(&snapshot)
    }

    fn snapshot_requires_refresh(&self, snapshot: &InputSnapshot) -> bool {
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
                log::warn!("STUDIO event=input-watch-invalid {}", err.message);
                true
            }
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        choices::notice(&self.async_state, self.live(), "Applied live")
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Reading input configuration…".into()
        } else if self.async_state.value().is_none() {
            "Input settings unavailable".into()
        } else {
            let cur = self.current();
            format!(
                "Layout {} · {} keys/s · Natural scroll {}",
                cur.layout,
                cur.repeat_rate,
                if cur.natural_scroll { "on" } else { "off" }
            )
        }
    }
}

pub(crate) struct InputPage {
    pub(crate) state: InputState,
    spelling: spelling::SpellingControl,
    paths: InputPaths,
    bridge: Arc<dyn FulcrumBridge>,
    choices: Choices,
    layout: Field,
    rate: Field,
    delay: Field,
    speed: Field,
    natural_scroll_focus: FocusHandle,
}

impl InputPage {
    pub(crate) fn new(
        paths: InputPaths,
        bridge: Arc<dyn FulcrumBridge>,
        watch: bool,
        probe: fn() -> bool,
        cx: &mut Context<Settings>,
    ) -> Self {
        Self {
            state: InputState::new(),
            spelling: spelling::SpellingControl::new(
                crowbar_actions::spelling::SpellingPaths::in_dir(paths.config_dir().to_path_buf()),
                watch,
                probe,
                cx,
            ),
            paths,
            bridge,
            choices: Choices::default(),
            layout: Field::new("Keyboard layout", cx),
            rate: Field::new("Repeat rate", cx),
            delay: Field::new("Repeat delay", cx),
            speed: Field::new("Pointer speed", cx),
            natural_scroll_focus: tab_focus(cx),
        }
    }

    fn apply_change(&mut self, args: InputSetArgs, cx: &mut Context<Settings>) {
        if !self.state.begin_apply() {
            return;
        }
        let paths = self.paths.clone();
        let bridge = Arc::clone(&self.bridge);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { input::set_with(&paths, &args, bridge.as_ref()).map_err(|e| e.message) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.input.state.finish_apply(result) {
                    Ok(applied) => {
                        log::info!(
                            "STUDIO event=input-applied live={} layout={} rate={} delay={} speed={} natural={}",
                            applied.live,
                            applied.layout,
                            applied.repeat_rate,
                            applied.repeat_delay,
                            applied.pointer_speed,
                            applied.natural_scroll
                        );
                    }
                    Err(err) => log::warn!("STUDIO event=input-apply-failed {err}"),
                }
                if this.pages.input.state.take_needs_external_refresh() {
                    this.pages.input.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl SettingsPage for InputPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        } else {
            self.spelling.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        self.spelling.refresh(cx);
        if !self.state.begin_refresh() {
            return false;
        }
        let paths = self.paths.clone();
        let bridge = Arc::clone(&self.bridge);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { input::get_with(&paths, bridge.as_ref()).map_err(|e| e.message) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match &result {
                    Ok(settings) => {
                        log::info!(
                            "STUDIO event=input-loaded live={} layout={} rate={} delay={} speed={} natural={}",
                            settings.live,
                            settings.layout,
                            settings.repeat_rate,
                            settings.repeat_delay,
                            settings.pointer_speed,
                            settings.natural_scroll
                        );
                    }
                    Err(err) => log::warn!("STUDIO event=input-load-failed {err}"),
                }
                this.pages.input.state.finish_refresh(result);
                if this.pages.input.state.take_needs_external_refresh() {
                    this.pages.input.refresh(cx);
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
        self.state.async_state.busy || self.spelling.state.busy
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state.async_state.error().map(str::to_string)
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
            "Input",
            "Keyboard, pointer and spelling settings.",
            self.state.live(),
            p,
            window,
        ));

        let spelling = self.spelling.render(p, window, cx);
        if self.state.async_state.is_initial_loading() {
            return page
                .child(message_card(p, "Reading keyboard and pointer settings…"))
                .child(spelling);
        }

        let Some(data) = self.state.async_state.value() else {
            return page
                .child(message_card(p, "Choose Refresh to read input settings again."))
                .child(spelling);
        };
        let current = &data.settings;
        let enabled = !self.state.async_state.is_in_flight();
        let rows = self
            .choices
            .rows(|this| &mut this.pages.input.choices, enabled, p, window, cx);
        let layout = LAYOUTS
            .iter()
            .find(|(id, _)| *id == current.layout)
            .map_or_else(|| current.layout.clone(), |(_, label)| (*label).to_owned());
        let speed = POINTER_SPEEDS
            .iter()
            .find(|(offset, _)| *offset == current.pointer_speed)
            .map_or_else(
                || format!("Custom ({:+})", current.pointer_speed),
                |(_, label)| (*label).to_owned(),
            );
        let keyboard = card(p)
            .p_2()
            .gap(px(2.))
            .child(rows.row(
                &self.layout,
                layout,
                LAYOUTS.map(|(id, name)| (name.to_owned(), id == current.layout)),
                |this, index, cx| {
                    this.pages.input.apply_change(
                        InputSetArgs {
                            layout: Some(LAYOUTS[index].0.into()),
                            ..Default::default()
                        },
                        cx,
                    );
                },
            ))
            .child(rows.row(
                &self.rate,
                format!("{} keys/s", current.repeat_rate),
                REPEAT_RATES.map(|rate| (format!("{rate} keys/s"), rate == current.repeat_rate)),
                |this, index, cx| {
                    this.pages.input.apply_change(
                        InputSetArgs {
                            repeat_rate: Some(REPEAT_RATES[index]),
                            ..Default::default()
                        },
                        cx,
                    );
                },
            ))
            .child(rows.row(
                &self.delay,
                format!("{} ms", current.repeat_delay),
                REPEAT_DELAYS.map(|delay| (format!("{delay} ms"), delay == current.repeat_delay)),
                |this, index, cx| {
                    this.pages.input.apply_change(
                        InputSetArgs {
                            repeat_delay: Some(REPEAT_DELAYS[index]),
                            ..Default::default()
                        },
                        cx,
                    );
                },
            ));

        let natural = current.natural_scroll;
        let switch = choices::control(&self.natural_scroll_focus, p, window, enabled)
            .role(Role::Switch)
            .aria_label("Natural scrolling")
            .aria_description("Move content in the same direction as your fingers.")
            .aria_toggled(toggled(natural))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(p.interface.emphasis())
                    .child("Natural scrolling"),
            )
            .when(!choices::stacked(window), |d| {
                d.child(div().text_color(rgb(p.muted)).child(if natural { "On" } else { "Off" }))
            })
            .child(toggle_pill(natural, p));
        let pointer = card(p)
            .p_2()
            .gap(px(2.))
            .child(rows.row(
                &self.speed,
                speed,
                POINTER_SPEEDS.map(|(offset, name)| (name.to_owned(), offset == current.pointer_speed)),
                |this, index, cx| {
                    this.pages.input.apply_change(
                        InputSetArgs {
                            pointer_speed: Some(POINTER_SPEEDS[index].0),
                            ..Default::default()
                        },
                        cx,
                    );
                },
            ))
            .child(choices::activate(switch, enabled, cx, |this, w, cx| {
                let page = &mut this.pages.input;
                page.choices.hide();
                w.focus(&page.natural_scroll_focus, cx);
                this.navigation.reveal = true;
                page.apply_change(
                    InputSetArgs {
                        natural_scroll: Some(!page.state.current().natural_scroll),
                        ..Default::default()
                    },
                    cx,
                );
            }))
            .child(
                div()
                    .px(px(9.))
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child("Natural scrolling moves content in the same direction as your fingers."),
            );
        page.child(keyboard).child(pointer).child(spelling)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::fulcrum::FulcrumError;
    use crowbar_actions::power::PowerSettings;
    use crowbar_actions::watch::InputWatcher;
    use std::fs;
    use std::sync::Mutex;
    use std::time::Duration;

    struct FakeBridge {
        state: Mutex<InputSettings>,
        live: bool,
        fail_configure: bool,
    }

    impl FulcrumBridge for FakeBridge {
        fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
            if self.live {
                Ok(self.state.lock().unwrap().clone())
            } else {
                Err(FulcrumError::NotConfigured("no socket".into()))
            }
        }

        fn configure_input(&self, next: &InputSettings) -> Result<(), FulcrumError> {
            if self.fail_configure {
                return Err(FulcrumError::Rejected("bridge rejected layout".into()));
            }
            if self.live {
                *self.state.lock().unwrap() = next.clone();
                return Ok(());
            }
            Err(FulcrumError::NotConfigured("no socket".into()))
        }

        fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
            Err(FulcrumError::NotConfigured("unused".into()))
        }

        fn configure_power(&self, _: &PowerSettings) -> Result<(), FulcrumError> {
            Err(FulcrumError::NotConfigured("unused".into()))
        }
    }

    #[test]
    fn input_state_uses_actions_and_updates_from_external_watcher() {
        let dir = tempfile::Builder::new().prefix("cb-input-page-").tempdir().unwrap();
        let paths = InputPaths::in_dir(dir.path().join("crowbaros"));
        let offline = FakeBridge {
            state: Mutex::new(InputSettings::default()),
            live: false,
            fail_configure: false,
        };

        let mut state = InputState::new();
        assert!(state.begin_refresh());
        assert!(!state.begin_apply(), "apply must be blocked while refresh is in flight");
        let loaded = input::get_with(&paths, &offline).map_err(|e| e.message);
        state.finish_refresh(loaded);
        assert_eq!(state.live(), Some(false));

        let (watch_handle, rx) = InputWatcher::spawn(paths.clone()).unwrap();

        assert!(state.begin_apply());
        let res = input::set_with(
            &paths,
            &InputSetArgs {
                layout: Some("de".into()),
                repeat_rate: Some(50),
                natural_scroll: Some(true),
                ..Default::default()
            },
            &offline,
        )
        .map_err(|e| e.message);
        let applied = state.finish_apply(res).unwrap();
        assert!(!applied.live);
        assert_eq!(state.footer_status(), "Input settings saved.");
        assert_eq!(state.current().layout, "de");
        assert_eq!(input::load_saved(&paths).unwrap().unwrap().layout, "de");

        if let Ok(own_snap) = rx.recv_timeout(Duration::from_secs(2)) {
            assert!(!state.should_refresh_for_external_snapshot(own_snap));
        }

        let mut idle = InputState::new();
        assert!(!idle.should_refresh_for_external_snapshot(InputSnapshot {
            settings: Ok(Some(InputSettings {
                layout: "gb".into(),
                ..InputSettings::default()
            })),
        }));

        let rejecting = FakeBridge {
            state: Mutex::new(state.current()),
            live: true,
            fail_configure: true,
        };
        assert!(state.begin_apply());
        let err = input::set_with(
            &paths,
            &InputSetArgs {
                layout: Some("fr".into()),
                ..Default::default()
            },
            &rejecting,
        )
        .map_err(|e| e.message);
        assert!(state.finish_apply(err).is_err());
        assert_eq!(state.async_state.error(), Some("bridge rejected layout"));
        assert_eq!(
            state.current().layout,
            "de",
            "rejected apply must not overwrite committed input settings"
        );

        input::set_with(
            &paths,
            &InputSetArgs {
                layout: Some("gb".into()),
                pointer_speed: Some(4),
                ..Default::default()
            },
            &offline,
        )
        .unwrap();
        let snap = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher should report external input change");
        assert!(state.should_refresh_for_external_snapshot(snap));
        assert_eq!(
            state.current().layout,
            "de",
            "watcher event must not overwrite committed input state directly from disk"
        );
        assert!(state.begin_refresh());
        let refreshed = input::get_with(&paths, &offline).map_err(|e| e.message);
        state.finish_refresh(refreshed);
        assert_eq!(state.live(), Some(false));
        assert_eq!(state.current().layout, "gb");
        assert_eq!(state.current().pointer_speed, 4);
        assert!(state.async_state.error().is_none());
        assert_eq!(state.footer_status(), "Layout gb · 50 keys/s · Natural scroll on");

        let live_bridge = FakeBridge {
            state: Mutex::new(InputSettings {
                layout: "de".into(),
                repeat_rate: 50,
                natural_scroll: true,
                ..InputSettings::default()
            }),
            live: true,
            fail_configure: false,
        };
        assert!(state.begin_refresh());
        let live_loaded = input::get_with(&paths, &live_bridge).map_err(|e| e.message);
        state.finish_refresh(live_loaded);
        assert_eq!(state.live(), Some(true));
        assert_eq!(state.current().layout, "de");

        fs::remove_file(paths.input_path()).unwrap();
        let delete_snap = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher should report deleted input.json");
        assert!(delete_snap.settings.as_ref().unwrap().is_none());
        assert!(state.should_refresh_for_external_snapshot(delete_snap));
        assert_eq!(
            state.current().layout,
            "de",
            "deleting input.json must not replace live layout with default before refresh"
        );
        assert!(state.begin_refresh());
        let live_after_delete = input::get_with(&paths, &live_bridge).map_err(|e| e.message);
        state.finish_refresh(live_after_delete);
        assert_eq!(state.live(), Some(true));
        assert_eq!(state.current().layout, "de");
        assert_eq!(state.current().repeat_rate, 50);
        assert!(state.current().natural_scroll);

        assert!(state.begin_refresh());
        let concurrent = InputSnapshot {
            settings: Ok(Some(InputSettings {
                layout: "fr".into(),
                ..state.current()
            })),
        };
        assert!(!state.should_refresh_for_external_snapshot(concurrent));
        let stale = input::get_with(&paths, &live_bridge).map_err(|e| e.message);
        state.finish_refresh(stale);
        assert!(
            state.take_needs_external_refresh(),
            "in-flight watcher update must schedule a follow-up refresh"
        );
        assert!(!state.take_needs_external_refresh());

        assert!(state.begin_apply());
        let own_echo = InputSnapshot {
            settings: Ok(Some(InputSettings {
                layout: "se".into(),
                ..state.current()
            })),
        };
        assert!(!state.should_refresh_for_external_snapshot(own_echo));
        let applied_se = input::set_with(
            &paths,
            &InputSetArgs {
                layout: Some("se".into()),
                ..Default::default()
            },
            &live_bridge,
        )
        .map_err(|e| e.message);
        state.finish_apply(applied_se).unwrap();
        assert!(
            !state.take_needs_external_refresh(),
            "matching own-write echo must not schedule a redundant refresh"
        );

        drop(watch_handle);
    }
}
