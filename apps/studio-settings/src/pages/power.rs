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
use crowbar_actions::idle_art::{self, IdleArtPaths, IdleArtSettings, IdleArtState as IdleArtData, Profile};
use crowbar_actions::power::{
    self, LOCK_TIMEOUTS, Power, PowerPaths, PowerSetArgs, PowerSettings, SUSPEND_TIMEOUTS, format_timeout,
};
use crowbar_actions::watch::PowerSnapshot;
use crowbar_actions::{ActionError, ErrorKind};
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

#[derive(Clone, Copy)]
enum IdleChange {
    Toggle,
    Profile(Profile),
    Switch(fn(&mut IdleArtSettings)),
}

#[derive(Default)]
struct IdleArtState {
    async_state: AsyncState<IdleArtData>,
    refresh_pending: bool,
    conflict: Option<String>,
}

impl IdleArtState {
    fn external_change(&mut self) -> bool {
        if self.async_state.is_idle() {
            return false;
        }
        if self.async_state.is_in_flight() {
            self.refresh_pending = true;
            return false;
        }
        true
    }

    fn finish_refresh(&mut self, result: Result<IdleArtData, String>) -> bool {
        match result {
            Ok(data) => {
                self.async_state.finish_ready(data);
                if !self.refresh_pending {
                    self.async_state.error = self.conflict.take();
                }
            }
            Err(error) => {
                self.conflict = None;
                self.async_state.data = AsyncData::Failed(error.clone());
                self.async_state.finish_load_failed(error);
            }
        }
        std::mem::take(&mut self.refresh_pending)
    }

    fn begin_apply(&mut self, change: IdleChange) -> Option<(IdleArtData, IdleArtSettings)> {
        let current = self.async_state.value()?.clone();
        let disable = current.settings.enabled && matches!(change, IdleChange::Toggle);
        if !current.installed && !disable {
            return None;
        }
        let mut next = current.settings.clone();
        match change {
            IdleChange::Toggle => next.enabled = !next.enabled,
            IdleChange::Profile(profile) => next.profile = profile,
            IdleChange::Switch(apply) => apply(&mut next),
        }
        self.async_state
            .begin_mutation("Saving idle art settings…")
            .then_some((current, next))
    }

    fn finish_apply(&mut self, result: Result<IdleArtData, ActionError>) -> bool {
        match result {
            Ok(data) => self.async_state.finish_mutation_ok(data, "Idle art settings saved."),
            Err(error) => {
                if error.kind == ErrorKind::Conflict {
                    self.conflict = Some(error.message.clone());
                    self.refresh_pending = true;
                }
                self.async_state
                    .finish_mutation_err(error.message, "Idle art update failed.");
            }
        }
        std::mem::take(&mut self.refresh_pending)
    }
}

fn idle_status(settings: &IdleArtSettings, timers: &PowerSettings) -> &'static str {
    if !settings.enabled {
        "Choose Start Screensaver in the launcher to play Fjord once."
    } else if matches!(timers.lock_after_secs, 1..=120) {
        "Screen lock takes priority. Choose a lock time longer than two minutes for automatic playback."
    } else if matches!(timers.suspend_after_secs, 1..=120) {
        "The suspend timer takes priority. Choose a delay longer than two minutes for automatic playback."
    } else {
        "Fjord starts after two idle minutes. To play it now, choose Start Screensaver in the launcher."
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
    idle_paths: Result<IdleArtPaths, ActionError>,
    idle_art: IdleArtState,
    idle_profile: Field,
    idle_enabled_focus: FocusHandle,
    idle_fixed_focus: FocusHandle,
    idle_gentle_focus: FocusHandle,
    idle_dim_focus: FocusHandle,
    idle_natural_focus: FocusHandle,
    idle_wake_focus: FocusHandle,
}

impl PowerPage {
    pub(crate) fn new(
        paths: PowerPaths,
        idle_paths: Result<IdleArtPaths, ActionError>,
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
            idle_art: IdleArtState::default(),
            idle_profile: Field::new("Playback", cx),
            idle_enabled_focus: tab_focus(cx),
            idle_fixed_focus: tab_focus(cx),
            idle_gentle_focus: tab_focus(cx),
            idle_dim_focus: tab_focus(cx),
            idle_natural_focus: tab_focus(cx),
            idle_wake_focus: tab_focus(cx),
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

    fn apply_idle_change(&mut self, change: IdleChange, cx: &mut Context<Settings>) {
        let Some((expected, next)) = self.idle_art.begin_apply(change) else {
            return;
        };
        let paths = self.idle_paths.clone();
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { idle_art::save_if_unchanged(&paths?, &expected, &next) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.power;
                if page.idle_art.finish_apply(result) {
                    page.refresh_idle(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_idle(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.idle_art.async_state.begin_refresh() {
            return false;
        }
        let paths = self.idle_paths.clone();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            paths
                .and_then(|paths| idle_art::get(&paths))
                .map_err(|error| error.message)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.power;
                if page.idle_art.finish_refresh(result) {
                    page.refresh_idle(cx);
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    pub(crate) fn refresh_idle_external(&mut self, cx: &mut Context<Settings>) {
        if self.idle_art.external_change() {
            self.refresh_idle(cx);
        }
    }

    fn render_idle_art(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let Some(data) = self.idle_art.async_state.value() else {
            return message_card(
                p,
                if self.idle_art.async_state.error().is_some() {
                    "Could not read Fjord preferences. Choose Refresh to try again."
                } else {
                    "Reading Fjord preferences…"
                },
            );
        };
        if !data.installed && !data.settings.enabled {
            return message_card(p, "Fjord is unavailable in this image.");
        }
        let enabled = !self.idle_art.async_state.is_in_flight();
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
                let profile = [Profile::Automatic, Profile::Eco, Profile::Balanced][index];
                page.apply_idle_change(IdleChange::Profile(profile), cx);
            },
        );
        let switch =
            |focus: &FocusHandle, label: &'static str, description: &'static str, value: bool, change: IdleChange| {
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
                    page.apply_idle_change(change, cx);
                })
            };
        let switches = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(switch(
                &self.idle_fixed_focus,
                "Fixed camera",
                "Hold the camera still while the flock moves.",
                data.settings.fixed,
                IdleChange::Switch(|settings| settings.fixed = !settings.fixed),
            ))
            .child(switch(
                &self.idle_gentle_focus,
                "Gentle motion",
                "Prefer slower, less energetic flock motion.",
                data.settings.gentle,
                IdleChange::Switch(|settings| settings.gentle = !settings.gentle),
            ))
            .child(switch(
                &self.idle_dim_focus,
                "Dim scene",
                "Use the dimmer Fjord presentation.",
                data.settings.dim,
                IdleChange::Switch(|settings| settings.dim = !settings.dim),
            ))
            .child(switch(
                &self.idle_natural_focus,
                "Natural flight",
                "Show ordinary flight without spectacles.",
                data.settings.natural,
                IdleChange::Switch(|settings| settings.natural = !settings.natural),
            ))
            .child(switch(
                &self.idle_wake_focus,
                "Wake on mouse",
                "Allow mouse or touchpad input to dismiss Fjord. Turn off to use the keyboard only.",
                data.settings.wake_on_mouse,
                IdleChange::Switch(|settings| settings.wake_on_mouse = !settings.wake_on_mouse),
            ));
        let (label, status) = if data.installed {
            (
                "Start Fjord when idle",
                idle_status(&data.settings, &self.state.current()),
            )
        } else {
            (
                "Use Fjord when available",
                "Fjord is unavailable in this image. Turn this off to clear your saved choice.",
            )
        };
        let toggle = switch(
            &self.idle_enabled_focus,
            label,
            status,
            data.settings.enabled,
            IdleChange::Toggle,
        );
        let hint = if data.installed && !data.settings.wake_on_mouse {
            format!("{status} Press any key to return.")
        } else {
            status.to_owned()
        };
        card(p)
            .p_2()
            .gap(px(2.))
            .child(toggle)
            .when(data.installed, |card| card.child(profile).child(switches))
            .child(
                div()
                    .px(px(9.))
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child(hint),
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
        self.state.async_state.can_refresh() && self.idle_art.async_state.can_refresh()
    }

    fn blocks_close(&self) -> bool {
        self.state.async_state.busy || self.idle_art.async_state.busy
    }

    fn footer_status(&self) -> String {
        if self.idle_art.async_state.busy {
            return self.idle_art.async_state.status.clone();
        }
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
            "Screen lock, suspend and screensaver preferences.",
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

    fn idle(enabled: bool, installed: bool) -> IdleArtData {
        IdleArtData {
            installed,
            settings: IdleArtSettings {
                enabled,
                ..Default::default()
            },
        }
    }

    #[test]
    fn manual_and_timed_playback_share_choices_without_changing_the_timer() {
        let mut page = IdleArtState::default();
        assert!(!page.external_change());
        assert!(page.begin_apply(IdleChange::Toggle).is_none());
        assert!(page.async_state.begin_refresh());
        assert!(!page.finish_refresh(Ok(idle(false, true))));
        let (before, next) = page
            .begin_apply(IdleChange::Switch(|s| s.wake_on_mouse = false))
            .unwrap();
        assert!(!next.wake_on_mouse && !next.enabled);
        assert!(page.begin_apply(IdleChange::Toggle).is_none());
        assert!(!page.finish_apply(Ok(IdleArtData {
            settings: next,
            ..before
        })));
        let (before, next) = page.begin_apply(IdleChange::Profile(Profile::Balanced)).unwrap();
        assert_eq!(before.settings.profile, Profile::Automatic);
        let mut current = before;
        current.settings = next;
        assert!(!current.settings.enabled && !current.settings.wake_on_mouse);
        assert_eq!(current.settings.profile, Profile::Balanced);
        assert!(!page.finish_apply(Ok(current)));
        let (_, next) = page.begin_apply(IdleChange::Switch(|s| s.natural = true)).unwrap();
        assert!(next.natural);
        assert_eq!(next.profile, Profile::Balanced);
        assert!(!page.finish_apply(Ok(IdleArtData {
            settings: next,
            ..idle(true, true)
        })));
        let (before, enabled) = page.begin_apply(IdleChange::Toggle).unwrap();
        assert!(enabled.enabled && enabled.natural && !enabled.wake_on_mouse);
        assert!(!page.finish_apply(Ok(IdleArtData {
            settings: enabled,
            ..before
        })));
        let (_, manual) = page.begin_apply(IdleChange::Toggle).unwrap();
        assert!(!manual.enabled && manual.natural && !manual.wake_on_mouse);
    }

    #[test]
    fn a_saved_opt_in_can_be_removed_without_a_verified_pair() {
        let mut page = IdleArtState::default();
        assert!(page.async_state.begin_refresh());
        assert!(!page.finish_refresh(Ok(idle(true, false))));
        assert!(page.begin_apply(IdleChange::Profile(Profile::Balanced)).is_none());
        assert!(page.begin_apply(IdleChange::Switch(|s| s.dim = true)).is_none());
        assert_eq!(
            page.begin_apply(IdleChange::Toggle),
            Some((idle(true, false), IdleArtSettings::manual()))
        );
        assert!(!page.finish_apply(Ok(idle(false, false))));
        assert!(page.begin_apply(IdleChange::Toggle).is_none());
    }

    #[test]
    fn changes_during_a_read_or_save_trigger_a_fresh_read_and_failed_reads_hide_old_controls() {
        let mut page = IdleArtState::default();
        assert!(page.async_state.begin_refresh());
        assert!(!page.external_change());
        assert!(page.finish_refresh(Ok(idle(true, true))));
        assert!(page.async_state.begin_refresh());
        assert!(!page.finish_refresh(Ok(idle(false, true))));
        assert!(page.external_change());
        assert!(page.begin_apply(IdleChange::Toggle).is_some());
        assert!(!page.external_change());
        assert!(page.finish_apply(Ok(idle(true, true))));
        assert!(page.async_state.begin_refresh());
        assert!(!page.finish_refresh(Err("invalid".into())));
        assert!(page.async_state.value().is_none());
        assert_eq!(page.async_state.error(), Some("invalid"));
        assert!(page.begin_apply(IdleChange::Toggle).is_none());
        assert!(page.async_state.begin_refresh());
        assert!(!page.finish_refresh(Ok(idle(true, true))));
        assert!(page.begin_apply(IdleChange::Toggle).is_some());
        assert!(page.finish_apply(Err(ActionError::conflict("changed elsewhere"))));
        assert!(page.async_state.begin_refresh());
        assert!(!page.finish_refresh(Ok(idle(false, true))));
        assert_eq!(page.async_state.error(), Some("changed elsewhere"));
        assert!(!page.async_state.value().unwrap().settings.enabled);
    }

    #[test]
    fn only_the_final_successful_refresh_after_a_conflict_reports_it() {
        for failed in [false, true] {
            let mut page = IdleArtState::default();
            assert!(page.async_state.begin_refresh());
            assert!(!page.finish_refresh(Ok(idle(true, true))));
            assert!(page.begin_apply(IdleChange::Toggle).is_some());
            assert!(page.finish_apply(Err(ActionError::conflict("changed elsewhere"))));
            assert!(page.async_state.begin_refresh());
            if failed {
                assert!(!page.finish_refresh(Err("unreadable".into())));
                assert_eq!(page.async_state.error(), Some("unreadable"));
            } else {
                assert!(!page.external_change());
                assert!(page.finish_refresh(Ok(idle(true, true))));
            }
            assert!(page.async_state.begin_refresh());
            assert!(!page.finish_refresh(Ok(idle(false, true))));
            assert_eq!(page.async_state.error(), (!failed).then_some("changed elsewhere"));
            assert!(page.async_state.begin_refresh());
            assert!(!page.finish_refresh(Ok(idle(false, true))));
            assert!(page.async_state.error().is_none());
        }
    }

    #[test]
    fn power_deadlines_at_or_before_two_minutes_take_priority() {
        for enabled in [false, true] {
            for delay in [0, 1, 119, 120, 121, 300] {
                let timers = PowerSettings {
                    lock_after_secs: delay,
                    ..PowerSettings::default()
                };
                let blocked = enabled && (1..=120).contains(&delay);
                let settings = idle(enabled, true).settings;
                assert_eq!(
                    idle_status(&settings, &timers).contains("Screen lock takes priority"),
                    blocked
                );
                let timers = PowerSettings {
                    suspend_after_secs: delay,
                    ..PowerSettings::default()
                };
                assert_eq!(
                    idle_status(&settings, &timers).contains("suspend timer takes priority"),
                    blocked
                );
            }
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

        if let Ok(own_snap) = rx.recv_timeout(Duration::from_secs(30)) {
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
            .recv_timeout(Duration::from_secs(30))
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
        if let Ok(own_snap) = rx.recv_timeout(Duration::from_secs(30)) {
            assert!(!state.should_refresh_for_external_snapshot(own_snap));
        }
        fs::remove_file(paths.power_path()).unwrap();
        let delete_snap = rx
            .recv_timeout(Duration::from_secs(30))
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
