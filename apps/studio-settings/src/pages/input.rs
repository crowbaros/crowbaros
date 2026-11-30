// SPDX-License-Identifier: MIT
//! Input page: keyboard layout, repeat rate/delay, pointer speed, and natural scrolling.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::fulcrum::FulcrumControl;
use crate::input_config::{self, InputSettings, LAYOUTS, POINTER_SPEEDS, REPEAT_DELAYS, REPEAT_RATES};
use crate::pages::SettingsPage;
use crate::pages::common::{message_card, page_header, tab_focus, toggle_pill};
use crate::theme::Palette;
use crowbar_ui::{FONT_MONO, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, action_chip, card, divider, section_header};
use gpui::{Context, Div, FocusHandle, FontWeight, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputData {
    pub settings: InputSettings,
    pub live: bool,
}

/// Pure, GPUI-independent state machine for the Input page.
pub struct InputState {
    pub async_state: AsyncState<InputData>,
}

impl InputState {
    pub fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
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

    pub fn finish_refresh(&mut self, settings: InputSettings, live: bool) {
        self.async_state.finish_ready(InputData { settings, live });
    }

    pub fn begin_apply(&mut self, next: InputSettings) -> Option<InputSettings> {
        let clean = next.clamped();
        if !self.async_state.begin_mutation("Applying input settings…") {
            return None;
        }
        Some(clean)
    }

    pub fn finish_apply(
        &mut self,
        result: Result<(InputSettings, input_config::ApplyOutcome), String>,
    ) -> Result<input_config::ApplyOutcome, String> {
        match result {
            Ok((applied, outcome)) => {
                if let Some(save_err) = &outcome.save_error {
                    self.async_state.finish_mutation_ok(
                        InputData {
                            settings: applied,
                            live: outcome.live,
                        },
                        "Input settings applied live; could not save.",
                    );
                    self.async_state.error = Some(save_err.clone());
                } else {
                    let status = if outcome.live {
                        "Input settings applied live."
                    } else {
                        "Input settings saved."
                    };
                    self.async_state.finish_mutation_ok(
                        InputData {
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
                    .finish_mutation_err(err.clone(), "Input change failed.");
                Err(err)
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
    fulcrum: Arc<dyn FulcrumControl>,
    refresh_focus: FocusHandle,
    natural_scroll_focus: FocusHandle,
}

impl InputPage {
    pub fn new(fulcrum: Arc<dyn FulcrumControl>, cx: &mut Context<Settings>) -> Self {
        Self {
            state: InputState::new(),
            fulcrum,
            refresh_focus: tab_focus(cx),
            natural_scroll_focus: tab_focus(cx),
        }
    }

    fn apply_settings(&mut self, next: InputSettings, cx: &mut Context<Settings>) {
        let Some(clean) = self.state.begin_apply(next) else {
            return;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            input_config::apply_and_save_with(fulcrum.as_ref(), None, &clean).map(|live| (clean, live))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let logged = result.as_ref().ok().cloned();
                match this.pages.input.state.finish_apply(result) {
                    Ok(outcome) => {
                        if let Some(save_err) = &outcome.save_error {
                            log::warn!("STUDIO event=input-save-failed {save_err}");
                        }
                        if let Some((applied, _)) = logged {
                            log::info!(
                                "STUDIO event=input-applied live={} layout={} rate={} delay={} speed={} natural={}",
                                outcome.live,
                                applied.layout,
                                applied.repeat_rate,
                                applied.repeat_delay,
                                applied.pointer_speed,
                                applied.natural_scroll
                            );
                        }
                    }
                    Err(err) => log::warn!("STUDIO event=input-apply-failed {err}"),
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
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { input_config::load_live_or_saved_with(fulcrum.as_ref(), None) });
        cx.spawn(async move |this, cx| {
            let (settings, live) = task.await;
            let _ = this.update(cx, |this, cx| {
                log::info!(
                    "STUDIO event=input-loaded live={} layout={} rate={} delay={} speed={} natural={}",
                    live,
                    settings.layout,
                    settings.repeat_rate,
                    settings.repeat_delay,
                    settings.pointer_speed,
                    settings.natural_scroll
                );
                this.pages.input.state.finish_refresh(settings, live);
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
                                let next_cfg = InputSettings {
                                    layout: code.to_string(),
                                    ..current.clone()
                                };
                                action_chip(("input-layout", i), label, p, selected).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.pages.input.apply_settings(next_cfg.clone(), cx);
                                    },
                                ))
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
                                let next_cfg = InputSettings {
                                    repeat_rate: rate,
                                    ..current.clone()
                                };
                                action_chip(("input-rate", i), format!("{rate}/s"), p, selected).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.pages.input.apply_settings(next_cfg.clone(), cx);
                                    },
                                ))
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
                                let next_cfg = InputSettings {
                                    repeat_delay: delay,
                                    ..current.clone()
                                };
                                action_chip(("input-delay", i), format!("{delay} ms"), p, selected).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.pages.input.apply_settings(next_cfg.clone(), cx);
                                    }),
                                )
                            })),
                    ),
            );

        let nat = current.natural_scroll;
        let next_nat = InputSettings {
            natural_scroll: !nat,
            ..current.clone()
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
                                let next_cfg = InputSettings {
                                    pointer_speed: speed,
                                    ..current.clone()
                                };
                                action_chip(("input-speed", i), label, p, selected).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.pages.input.apply_settings(next_cfg.clone(), cx);
                                    },
                                ))
                            })),
                    ),
            )
            .child(divider(p))
            .child(
                div()
                    .id("input-natural-scroll")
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
                        w.focus(&nat_focus_click);
                        this.pages.input.apply_settings(next_nat.clone(), cx);
                    })),
            );

        page.child(keyboard_card).child(pointer_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::{DisplayError, OutputDraft, OutputInfo};
    use crate::fulcrum::FulcrumError;
    use crate::power_config::PowerSettings;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    struct OfflineFulcrum {
        live: bool,
        fail_configure: bool,
    }
    impl FulcrumControl for OfflineFulcrum {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            Err(DisplayError::Unavailable("offline".into()))
        }
        fn apply_outputs(&self, _: &[OutputInfo], _: &[OutputDraft]) -> Result<Vec<String>, DisplayError> {
            Err(DisplayError::Unavailable("offline".into()))
        }
        fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
            Err(FulcrumError::NotConfigured("no socket".into()))
        }
        fn configure_input(&self, _: &InputSettings) -> Result<(), FulcrumError> {
            if self.fail_configure {
                return Err(FulcrumError::Failed("bridge rejected layout".into()));
            }
            if self.live {
                return Ok(());
            }
            Err(FulcrumError::NotConfigured("no socket".into()))
        }
        fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
            Err(FulcrumError::NotConfigured("no socket".into()))
        }
        fn configure_power(&self, _: &PowerSettings) -> Result<(), FulcrumError> {
            Err(FulcrumError::NotConfigured("no socket".into()))
        }
    }

    #[test]
    fn input_state_persists_to_temp_file_and_preserves_state_on_rejection() {
        let dir = TempDir::new("persist");
        let cfg_path = dir.0.join("crowbaros/input.json");
        let offline = OfflineFulcrum {
            live: false,
            fail_configure: false,
        };

        let mut state = InputState::new();
        assert!(state.begin_refresh());
        assert!(
            state.begin_apply(InputSettings::default()).is_none(),
            "apply must be blocked while refresh is in flight"
        );
        let (loaded, live) = input_config::load_live_or_saved_with(&offline, Some(&cfg_path));
        state.finish_refresh(loaded, live);
        assert!(!state.is_live());

        let next = InputSettings {
            layout: "de".into(),
            repeat_rate: 50,
            natural_scroll: true,
            ..InputSettings::default()
        };
        let clean = state.begin_apply(next).unwrap();
        let res = input_config::apply_and_save_with(&offline, Some(&cfg_path), &clean).map(|l| (clean, l));
        assert_eq!(
            state.finish_apply(res),
            Ok(input_config::ApplyOutcome {
                live: false,
                save_error: None,
            })
        );
        assert_eq!(state.footer_status(), "Input settings saved.");
        assert_eq!(state.current().layout, "de");
        assert_eq!(input_config::load_from(&cfg_path).unwrap().unwrap().layout, "de");

        // Rejected apply must surface the error without overwriting committed state.
        let rejecting = OfflineFulcrum {
            live: false,
            fail_configure: true,
        };
        let rejected = InputSettings {
            layout: "fr".into(),
            ..state.current()
        };
        let clean2 = state.begin_apply(rejected).unwrap();
        let err = input_config::apply_and_save_with(&rejecting, Some(&cfg_path), &clean2).map(|l| (clean2, l));
        assert!(state.finish_apply(err).is_err());
        assert_eq!(state.async_state.error(), Some("bridge rejected layout"));
        assert_eq!(
            state.current().layout,
            "de",
            "rejected apply must not overwrite committed input settings"
        );

        // Live apply succeeding while disk persistence fails must reflect the live state
        // and surface the persistence error so subsequent edits do not revert Fulcrum.
        let live_ok = OfflineFulcrum {
            live: true,
            fail_configure: false,
        };
        let unwritable_path = dir.0.join("not-a-dir");
        fs::write(&unwritable_path, "blocker").unwrap();
        let bad_cfg = unwritable_path.join("input.json");
        let live_next = InputSettings {
            layout: "gb".into(),
            ..state.current()
        };
        let clean3 = state.begin_apply(live_next).unwrap();
        let partial = input_config::apply_and_save_with(&live_ok, Some(&bad_cfg), &clean3).map(|o| (clean3, o));
        let outcome = state.finish_apply(partial).unwrap();
        assert!(outcome.live);
        assert!(outcome.save_error.is_some());
        assert_eq!(state.current().layout, "gb");
        assert!(state.async_state.error().is_some());
        assert_eq!(state.footer_status(), "Input settings applied live; could not save.");
    }
}
