// SPDX-License-Identifier: MIT
//! Input page: keyboard layout, repeat rate/delay, pointer speed, and natural scrolling.
//!
//! Reads, changes, and watches input settings exclusively through
//! `crowbar-actions` (`input get`, `input set`, and `InputWatcher`).

use crate::Settings;
use crate::async_state::{AsyncData, AsyncState};
use crate::pages::SettingsPage;
use crate::pages::common::{message_card, page_header, tab_focus, toggle_pill};
use crate::theme::Palette;
use crowbar_actions::fulcrum::FulcrumBridge;
use crowbar_actions::input::{
    self, Input, InputPaths, InputSetArgs, InputSettings, LAYOUTS, POINTER_SPEEDS, REPEAT_DELAYS, REPEAT_RATES,
};
use crowbar_actions::watch::InputSnapshot;
use crowbar_ui::{FONT_MONO, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, action_chip, card, divider, section_header};
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Toggled, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputData {
    pub settings: InputSettings,
    pub live: bool,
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
pub struct InputState {
    pub async_state: AsyncState<InputData>,
    pending_external_snapshot: Option<InputSnapshot>,
}

impl InputState {
    pub fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            pending_external_snapshot: None,
        }
    }

    pub fn current(&self) -> InputSettings {
        self.async_state.value().map(|d| d.settings.clone()).unwrap_or_default()
    }

    pub fn is_live(&self) -> bool {
        self.async_state.value().is_some_and(|d| d.live)
    }

    pub fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub fn finish_refresh(&mut self, result: Result<Input, String>) {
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

    pub fn begin_apply(&mut self) -> bool {
        self.async_state.begin_mutation("Applying input settings…")
    }

    pub fn finish_apply(&mut self, result: Result<Input, String>) -> Result<Input, String> {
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
    pub fn should_refresh_for_external_snapshot(&mut self, snapshot: InputSnapshot) -> bool {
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
    pub fn take_needs_external_refresh(&mut self) -> bool {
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

    pub fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Reading input configuration…".into()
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

pub struct InputPage {
    pub state: InputState,
    paths: InputPaths,
    bridge: Arc<dyn FulcrumBridge>,
    refresh_focus: FocusHandle,
    natural_scroll_focus: FocusHandle,
}

impl InputPage {
    pub fn new(paths: InputPaths, bridge: Arc<dyn FulcrumBridge>, cx: &mut Context<Settings>) -> Self {
        Self {
            state: InputState::new(),
            paths,
            bridge,
            refresh_focus: tab_focus(cx),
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
            "Input",
            "Keyboard layout, key repeat, and pointer feel.",
            "input-refresh",
            &self.refresh_focus,
            self.state.async_state.is_loading(),
            self.state.async_state.busy,
            Some((if live { "Live via Fulcrum" } else { "Saved locally" }, live)),
            p,
            window,
            |this, _, cx| {
                this.pages.input.refresh(cx);
            },
            cx,
        ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(p, "Reading keyboard and pointer settings…"));
        }

        let current = self.state.current();

        let keyboard_card = card(p)
            .p_4()
            .gap_3()
            .child(section_header(
                "Keyboard",
                Some("Applied immediately to active Wayland apps through Fulcrum."),
                p,
            ))
            .child(divider(p))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(TEXT_LABEL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Keyboard layout"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(TEXT_TECHNICAL))
                                    .text_color(rgb(p.muted))
                                    .child(format!("xkb: {}", current.layout)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(LAYOUTS.into_iter().enumerate().map(|(i, (code, label))| {
                                let selected = current.layout == code;
                                let change = InputSetArgs {
                                    layout: Some(code.to_string()),
                                    ..Default::default()
                                };
                                action_chip(("input-layout", i), label, p, selected)
                                    .role(Role::RadioButton)
                                    .aria_label(format!("Keyboard layout: {label}"))
                                    .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pages.input.apply_change(change.clone(), cx);
                                    }))
                            })),
                    ),
            )
            .child(divider(p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(TEXT_LABEL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Repeat rate"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(TEXT_TECHNICAL))
                                    .text_color(rgb(p.muted))
                                    .child(format!("{} keys / sec", current.repeat_rate)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(REPEAT_RATES.into_iter().enumerate().map(|(i, rate)| {
                                let selected = current.repeat_rate == rate;
                                let change = InputSetArgs {
                                    repeat_rate: Some(rate),
                                    ..Default::default()
                                };
                                action_chip(("input-rate", i), format!("{rate}/s"), p, selected)
                                    .role(Role::RadioButton)
                                    .aria_label(format!("Repeat rate: {rate}/s"))
                                    .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pages.input.apply_change(change.clone(), cx);
                                    }))
                            })),
                    ),
            )
            .child(divider(p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(TEXT_LABEL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Repeat delay"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(TEXT_TECHNICAL))
                                    .text_color(rgb(p.muted))
                                    .child(format!("{} ms before repeating", current.repeat_delay)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(REPEAT_DELAYS.into_iter().enumerate().map(|(i, delay)| {
                                let selected = current.repeat_delay == delay;
                                let change = InputSetArgs {
                                    repeat_delay: Some(delay),
                                    ..Default::default()
                                };
                                action_chip(("input-delay", i), format!("{delay} ms"), p, selected)
                                    .role(Role::RadioButton)
                                    .aria_label(format!("Repeat delay: {delay} ms"))
                                    .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pages.input.apply_change(change.clone(), cx);
                                    }))
                            })),
                    ),
            );

        let nat = current.natural_scroll;
        let next_nat = InputSetArgs {
            natural_scroll: Some(!nat),
            ..Default::default()
        };
        let nat_focus = self.natural_scroll_focus.is_focused(window);
        let nat_focus_click = self.natural_scroll_focus.clone();

        let pointer_card = card(p)
            .p_4()
            .gap_3()
            .child(section_header(
                "Pointer & Scrolling",
                Some("Mouse and touchpad sensitivity and scroll direction."),
                p,
            ))
            .child(divider(p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(TEXT_LABEL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Pointer speed"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(TEXT_TECHNICAL))
                                    .text_color(rgb(p.muted))
                                    .child(format!("Offset {:+}", current.pointer_speed)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(POINTER_SPEEDS.into_iter().enumerate().map(|(i, (speed, label))| {
                                let selected = current.pointer_speed == speed;
                                let change = InputSetArgs {
                                    pointer_speed: Some(speed),
                                    ..Default::default()
                                };
                                action_chip(("input-speed", i), label, p, selected)
                                    .role(Role::RadioButton)
                                    .aria_label(format!("Pointer speed: {label}"))
                                    .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pages.input.apply_change(change.clone(), cx);
                                    }))
                            })),
                    ),
            )
            .child(divider(p))
            .child(
                div()
                    .id("input-natural-scroll")
                    .role(Role::Switch)
                    .aria_label("Natural scrolling")
                    .aria_description("Content tracks finger movement instead of scrollbar direction.")
                    .aria_toggled(if nat { Toggled::True } else { Toggled::False })
                    .track_focus(&self.natural_scroll_focus)
                    .flex()
                    .items_center()
                    .gap_4()
                    .py_2()
                    .px_2()
                    .rounded(px(8.))
                    .border_2()
                    .border_color(rgb(if nat_focus { p.focus } else { p.surface }))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(TEXT_LABEL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Natural scrolling"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_SUPPORTING))
                                    .text_color(rgb(p.muted))
                                    .child("Content tracks finger movement instead of scrollbar direction."),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SUPPORTING))
                            .text_color(rgb(p.muted))
                            .child(if nat { "On" } else { "Off" }),
                    )
                    .child(toggle_pill(nat, p))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        w.focus(&nat_focus_click, cx);
                        this.pages.input.apply_change(next_nat.clone(), cx);
                    })),
            );

        page.child(keyboard_card).child(pointer_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::fulcrum::FulcrumError;
    use crowbar_actions::power::PowerSettings;
    use crowbar_actions::watch::InputWatcher;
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
            let dir = std::env::temp_dir().join(format!("cb-input-page-{}-{label}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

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
        let dir = TempDir::new("actions");
        let paths = InputPaths::in_dir(dir.0.join("crowbaros"));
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
        assert!(!state.is_live());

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

        // Drain the watcher event from our own write (no-op because state already matches).
        if let Ok(own_snap) = rx.recv_timeout(Duration::from_secs(2)) {
            assert!(!state.should_refresh_for_external_snapshot(own_snap));
        }

        // Idle page ignores watcher notifications until first visit (`on_enter`).
        let mut idle = InputState::new();
        assert!(!idle.should_refresh_for_external_snapshot(InputSnapshot {
            settings: Ok(Some(InputSettings {
                layout: "gb".into(),
                ..InputSettings::default()
            })),
        }));

        // Rejected apply must surface the error without overwriting committed state.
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

        // External change (as from `crowbar input set`) schedules a refresh through `input get`.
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
        assert!(!state.is_live());
        assert_eq!(state.current().layout, "gb");
        assert_eq!(state.current().pointer_speed, 4);
        assert!(state.async_state.error().is_none());
        assert_eq!(state.footer_status(), "Layout gb · 50 keys/s · Natural scroll on");

        // When Fulcrum is live, deleting `input.json` on disk must NOT replace the
        // displayed live settings with defaults; refreshing via `input get` keeps
        // Fulcrum's real live state (`layout: "de"`, `live: true`).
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
        assert!(state.is_live());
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
        assert!(state.is_live());
        assert_eq!(state.current().layout, "de");
        assert_eq!(state.current().repeat_rate, 50);
        assert!(state.current().natural_scroll);

        // Watcher snapshot arriving while a refresh is in flight must not be lost:
        // once the stale refresh finishes, take_needs_external_refresh() requests a re-read.
        assert!(state.begin_refresh());
        let concurrent = InputSnapshot {
            settings: Ok(Some(InputSettings {
                layout: "fr".into(),
                ..state.current()
            })),
        };
        assert!(!state.should_refresh_for_external_snapshot(concurrent));
        // Stale refresh finishes with old "de" state.
        let stale = input::get_with(&paths, &live_bridge).map_err(|e| e.message);
        state.finish_refresh(stale);
        assert!(
            state.take_needs_external_refresh(),
            "in-flight watcher update must schedule a follow-up refresh"
        );
        assert!(!state.take_needs_external_refresh());

        // Watcher echo matching our just-applied state does NOT trigger a redundant refresh.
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
