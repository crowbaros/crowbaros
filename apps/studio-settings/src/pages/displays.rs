// SPDX-License-Identifier: MIT
//! Displays page: resolution, refresh rate, scale, and multi-monitor layout via Fulcrum.

mod scale;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::displays::{
    DisplayError, ModeChoices, PartialApply, RelativeSide, arrange_relative, format_refresh, format_scale,
    logical_size, monitor_name, project_diagram, same_resolution,
};
use crate::fulcrum::FulcrumControl;
use crate::layout::Layout;
use crate::pages::choices::{self, Choices, Field};
use crate::pages::common::{
    PageAction, device_button, device_name, message_card, page_header, reveal_group, tab_focus, toggled,
    unavailable_card,
};
use crate::pages::{FooterMode, PageId, SettingsPage};
use crate::theme::Palette;
use crowbar_actions::displays::{DisplayMode, OutputDraft, OutputInfo};
use crowbar_ui::{TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, card};
use gpui::{Context, Div, FocusHandle, Role, Subscription, Window, div, prelude::*, px, rgb};
use std::sync::Arc;
use std::time::Duration;

pub(crate) const MODE_CONFIRM_SECS: u8 = 15;

pub(crate) struct ScaleApplyRequest {
    pub(crate) cached_live: Vec<OutputInfo>,
    pub(crate) output_name: String,
    pub(crate) scale: i32,
    pub(crate) selected_name: Option<String>,
}

pub(crate) struct PositionApplyRequest {
    pub(crate) cached_live: Vec<OutputInfo>,
    pub(crate) output_name: String,
    pub(crate) side: RelativeSide,
    pub(crate) selected_name: Option<String>,
}

pub(crate) struct ModeApplyRequest {
    pub(crate) live: Vec<OutputInfo>,
    pub(crate) selected_name: Option<String>,
    pub(crate) output_name: String,
    pub(crate) previous: DisplayMode,
}

pub(crate) struct ApplyOutcome {
    pub(crate) live: Vec<OutputInfo>,
    pub(crate) attempted: Vec<OutputDraft>,
    pub(crate) result: Result<(Vec<String>, Vec<OutputInfo>), ApplyFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingModeConfirm {
    pub(crate) id: u64,
    pub(crate) output_name: String,
    pub(crate) previous: DisplayMode,
    applied_label: String,
    pub(crate) seconds_left: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplaysData {
    pub(crate) outputs: Vec<OutputInfo>,
    pub(crate) selected: usize,
    needs_refresh: bool,
}

impl DisplaysData {
    pub(crate) fn from_outputs(outputs: Vec<OutputInfo>, previous_name: Option<&str>) -> Self {
        let selected = previous_name
            .and_then(|name| outputs.iter().position(|o| o.name == name))
            .unwrap_or(0);
        Self {
            outputs,
            selected,
            needs_refresh: false,
        }
    }

    pub(crate) fn selected_name(&self) -> Option<String> {
        self.outputs.get(self.selected).map(|o| o.name.clone())
    }

    fn drafts(&self) -> Vec<OutputDraft> {
        self.outputs.iter().map(OutputDraft::from_output).collect()
    }

    fn settle_after_unread_apply(&mut self, applied: &[String], attempted: &[OutputDraft]) -> String {
        self.needs_refresh = true;
        if applied.is_empty() {
            return "Display settings applied, but the displays could not be read again.".into();
        }
        self.keep_acknowledged(applied, attempted);
        format!(
            "Applied to {}, but the displays could not be read again.",
            applied.join(", ")
        )
    }

    fn settle_after_unread_failure(
        &mut self,
        applied: &[String],
        attempted: &[OutputDraft],
        error: &DisplayError,
    ) -> String {
        self.needs_refresh = true;
        if !applied.is_empty() {
            self.keep_acknowledged(applied, attempted);
            return format!(
                "Applied to {}. Could not read the displays again to check the rest.",
                applied.join(", ")
            );
        }
        match error {
            DisplayError::Unavailable(_) => "Display changes not applied.".into(),
            DisplayError::Failed(_) => "Could not read the displays again to tell which changes took.".into(),
        }
    }

    fn keep_acknowledged(&mut self, applied: &[String], attempted: &[OutputDraft]) {
        for (output, draft) in self.outputs.iter_mut().zip(attempted) {
            if applied.contains(&output.name) {
                output.width = draft.width;
                output.height = draft.height;
                output.refresh = draft.refresh;
                output.x = draft.x;
                output.y = draft.y;
                output.scale = draft.scale;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApplyFailure {
    Apply {
        applied: Vec<String>,
        error: DisplayError,
        outputs: Option<Vec<OutputInfo>>,
    },
    Reread {
        applied: Vec<String>,
        error: DisplayError,
    },
}

/// Pure, GPUI-independent state machine for the Displays page.
pub(crate) struct DisplaysState {
    pub(crate) async_state: AsyncState<DisplaysData>,
    pub(crate) mode_confirm: Option<PendingModeConfirm>,
    reverting_confirm: Option<PendingModeConfirm>,
    mode_apply_in_flight: bool,
    revert_mode_on_arrival: bool,
    next_confirm_id: u64,
}

impl DisplaysState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            mode_confirm: None,
            reverting_confirm: None,
            mode_apply_in_flight: false,
            revert_mode_on_arrival: false,
            next_confirm_id: 0,
        }
    }

    pub(crate) fn begin_refresh(&mut self) -> Option<Option<String>> {
        if self.mode_confirm.is_some() || !self.async_state.begin_refresh() {
            return None;
        }
        Some(self.async_state.value().and_then(DisplaysData::selected_name))
    }

    pub(crate) fn finish_refresh(
        &mut self,
        result: Result<Vec<OutputInfo>, DisplayError>,
        previous_name: Option<&str>,
    ) {
        match result {
            Ok(outputs) => {
                self.async_state
                    .finish_ready(DisplaysData::from_outputs(outputs, previous_name));
            }
            Err(DisplayError::Unavailable(msg)) => {
                self.async_state.finish_unavailable(msg);
            }
            Err(DisplayError::Failed(msg)) => {
                if let Some(data) = self.async_state.value_mut() {
                    data.needs_refresh = true;
                }
                self.async_state.finish_load_failed(msg);
            }
        }
    }

    pub(crate) fn select_display(&mut self, index: usize) {
        if self.mode_confirm.is_some() || self.async_state.is_in_flight() {
            return;
        }
        if let Some(data) = self.async_state.value_mut()
            && index < data.outputs.len()
        {
            data.selected = index;
        }
    }

    pub(crate) fn begin_apply_scale(&mut self, selected: usize, scale: i32) -> Option<ScaleApplyRequest> {
        if self.mode_confirm.is_some() || self.async_state.is_in_flight() {
            return None;
        }
        let data = self.async_state.value()?;
        let output = data.outputs.get(selected)?;
        let cached_live = data.outputs.clone();
        let output_name = output.name.clone();
        let selected_name = data.selected_name();
        if !self.async_state.begin_mutation("Applying…") {
            return None;
        }
        Some(ScaleApplyRequest {
            cached_live,
            output_name,
            scale,
            selected_name,
        })
    }

    pub(crate) fn begin_apply_position(&mut self, side: RelativeSide) -> Option<PositionApplyRequest> {
        if self.mode_confirm.is_some() || self.async_state.is_in_flight() {
            return None;
        }
        let data = self.async_state.value()?;
        if data.outputs.len() < 2 {
            return None;
        }
        let idx = data.selected.min(data.outputs.len().saturating_sub(1));
        let cached_live = data.outputs.clone();
        let output_name = data.outputs[idx].name.clone();
        let selected_name = data.selected_name();
        if !self.async_state.begin_mutation("Applying…") {
            return None;
        }
        Some(PositionApplyRequest {
            cached_live,
            output_name,
            side,
            selected_name,
        })
    }

    pub(crate) fn begin_apply_mode(&mut self, selected: usize, mode: DisplayMode) -> Option<ModeApplyRequest> {
        if self.mode_confirm.is_some() || self.async_state.is_in_flight() {
            return None;
        }
        let data = self.async_state.value()?;
        let output = data.outputs.get(selected)?;
        let previous = OutputDraft::from_output(output).mode();
        if previous == mode {
            return None;
        }
        let live = data.outputs.clone();
        let selected_name = data.selected_name();
        let output_name = output.name.clone();
        if !self.async_state.begin_mutation("Applying…") {
            return None;
        }
        self.mode_apply_in_flight = true;
        self.revert_mode_on_arrival = false;
        Some(ModeApplyRequest {
            live,
            selected_name,
            output_name,
            previous,
        })
    }

    pub(crate) fn mark_revert_on_arrival(&mut self) {
        if self.mode_apply_in_flight {
            self.revert_mode_on_arrival = true;
        }
    }

    pub(crate) fn take_revert_on_arrival(&mut self) -> bool {
        std::mem::take(&mut self.revert_mode_on_arrival)
    }

    fn settle_apply_error(
        &mut self,
        failure: ApplyFailure,
        attempted_live: Option<&[OutputInfo]>,
        attempted: &[OutputDraft],
        previous_name: Option<&str>,
    ) -> String {
        let mut data = self.async_state.value_mut();
        if let (Some(live), Some(data)) = (attempted_live, data.as_deref_mut())
            && !live.is_empty()
            && live.len() == attempted.len()
        {
            *data = DisplaysData::from_outputs(live.to_vec(), previous_name);
        }
        let (error, status) = match (failure, data) {
            (
                ApplyFailure::Apply {
                    applied,
                    error,
                    outputs: Some(outputs),
                },
                Some(data),
            ) => {
                *data = DisplaysData::from_outputs(outputs, previous_name);
                let status = if applied.is_empty() {
                    "Display changes not applied.".into()
                } else {
                    format!("Applied to {}.", applied.join(", "))
                };
                (error, status)
            }
            (
                ApplyFailure::Apply {
                    applied,
                    error,
                    outputs: None,
                },
                Some(data),
            ) => {
                let status = data.settle_after_unread_failure(&applied, attempted, &error);
                (error, status)
            }
            (ApplyFailure::Reread { applied, error }, Some(data)) => {
                let status = data.settle_after_unread_apply(&applied, attempted);
                (error, status)
            }
            (ApplyFailure::Apply { error, .. } | ApplyFailure::Reread { error, .. }, _) => (
                error,
                "Could not read the displays again to tell which changes took.".into(),
            ),
        };
        let msg = error.message().to_string();
        self.async_state.finish_mutation_err(msg.clone(), status);
        msg
    }

    pub(crate) fn finish_immediate_apply(
        &mut self,
        result: Result<(Vec<String>, Vec<OutputInfo>), ApplyFailure>,
        attempted_live: Option<&[OutputInfo]>,
        attempted: &[OutputDraft],
        previous_name: Option<&str>,
        success_status: &str,
    ) -> Result<Vec<String>, String> {
        match result {
            Ok((applied, refreshed)) => {
                let status = if applied.is_empty() { "" } else { success_status };
                self.async_state
                    .finish_mutation_ok(DisplaysData::from_outputs(refreshed, previous_name), status);
                Ok(applied)
            }
            Err(failure) => Err(self.settle_apply_error(failure, attempted_live, attempted, previous_name)),
        }
    }

    pub(crate) fn finish_mode_apply(
        &mut self,
        outcome: ApplyOutcome,
        previous_name: Option<&str>,
        output_name: String,
        previous: DisplayMode,
        applied_mode: DisplayMode,
    ) -> Result<Option<u64>, String> {
        self.mode_apply_in_flight = false;
        let ApplyOutcome {
            live,
            attempted,
            result,
        } = outcome;
        let mut offered = live
            .iter()
            .find(|o| o.name == output_name)
            .map_or_default(|o| o.modes.clone());
        offered.push(previous);
        let applied_label = mode_label(applied_mode, &offered);
        let status = format!("Keep {applied_label}? Reverting in {MODE_CONFIRM_SECS}s.");
        let arm_confirm = |this: &mut Self, output_name: String| -> u64 {
            this.next_confirm_id = this.next_confirm_id.wrapping_add(1);
            let id = this.next_confirm_id;
            this.mode_confirm = Some(PendingModeConfirm {
                id,
                output_name,
                previous,
                applied_label,
                seconds_left: MODE_CONFIRM_SECS,
            });
            id
        };
        match result {
            Ok((applied, refreshed)) => {
                if !applied.contains(&output_name) {
                    self.revert_mode_on_arrival = false;
                    self.async_state
                        .finish_mutation_ok(DisplaysData::from_outputs(refreshed, previous_name), "");
                    return Ok(None);
                }
                self.async_state
                    .finish_mutation_ok(DisplaysData::from_outputs(refreshed, previous_name), status);
                Ok(Some(arm_confirm(self, output_name)))
            }
            Err(failure) => {
                let needs_rollback = match &failure {
                    ApplyFailure::Reread { applied, .. } => applied.contains(&output_name),
                    ApplyFailure::Apply { applied, outputs, .. } => {
                        applied.contains(&output_name)
                            || match outputs {
                                Some(refreshed) => refreshed
                                    .iter()
                                    .find(|o| o.name == output_name)
                                    .is_some_and(|o| OutputDraft::from_output(o).mode() != previous),
                                None => true,
                            }
                    }
                };
                let msg = self.settle_apply_error(failure, Some(&live), &attempted, previous_name);
                if needs_rollback {
                    self.async_state.status = status;
                    Ok(Some(arm_confirm(self, output_name)))
                } else {
                    self.revert_mode_on_arrival = false;
                    Err(msg)
                }
            }
        }
    }

    pub(crate) fn keep_mode(&mut self) -> bool {
        if self.mode_confirm.take().is_some() {
            self.async_state.error = None;
            self.async_state.status = "Display mode updated.".into();
            true
        } else {
            false
        }
    }

    /// Advances the countdown for confirmation `id`.
    /// Returns `None` if `id` is no longer active, `Some(false)` while counting down,
    /// and `Some(true)` when the countdown reached zero and must revert.
    pub(crate) fn tick_mode_confirm(&mut self, id: u64) -> Option<bool> {
        let confirm = self.mode_confirm.as_mut().filter(|c| c.id == id)?;
        if confirm.seconds_left > 1 {
            confirm.seconds_left -= 1;
            self.async_state.status = format!(
                "Keep {}? Reverting in {}s.",
                confirm.applied_label, confirm.seconds_left
            );
            Some(false)
        } else {
            confirm.seconds_left = 0;
            Some(true)
        }
    }

    pub(crate) fn revert_request_for_confirm(
        outputs: &[OutputInfo],
        confirm: &PendingModeConfirm,
    ) -> Option<(Vec<OutputInfo>, Vec<OutputDraft>)> {
        let idx = outputs.iter().position(|o| o.name == confirm.output_name)?;
        let live = outputs.to_vec();
        let mut drafts: Vec<OutputDraft> = outputs.iter().map(OutputDraft::from_output).collect();
        drafts[idx].width = confirm.previous.width;
        drafts[idx].height = confirm.previous.height;
        drafts[idx].refresh = confirm.previous.refresh;
        Some((live, drafts))
    }

    pub(crate) fn begin_revert_mode(&mut self) -> Option<(PendingModeConfirm, Vec<OutputInfo>, Option<String>)> {
        let confirm = self.mode_confirm.take()?;
        let data = self.async_state.value()?;
        let cached_live = data.outputs.clone();
        let selected_name = data.selected_name();
        if !self.async_state.begin_mutation("Reverting…") {
            self.mode_confirm = Some(confirm);
            return None;
        }
        self.reverting_confirm = Some(confirm.clone());
        Some((confirm, cached_live, selected_name))
    }

    pub(crate) fn finish_revert_mode(
        &mut self,
        result: Result<(Vec<String>, Vec<OutputInfo>), ApplyFailure>,
        attempted_live: Option<&[OutputInfo]>,
        attempted: &[OutputDraft],
        previous_name: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let confirm = self.reverting_confirm.take();
        match result {
            Ok((applied, refreshed)) => {
                self.async_state.finish_mutation_ok(
                    DisplaysData::from_outputs(refreshed, previous_name),
                    "Display mode reverted.",
                );
                Ok(applied)
            }
            Err(failure) => {
                let reverted_on_compositor = matches!(
                    &failure,
                    ApplyFailure::Reread { applied, .. }
                        if confirm.as_ref().is_some_and(|c| applied.contains(&c.output_name))
                );
                let msg = self.settle_apply_error(failure, attempted_live, attempted, previous_name);
                if !reverted_on_compositor && let Some(mut c) = confirm {
                    c.seconds_left = 0;
                    self.mode_confirm = Some(c);
                }
                Err(msg)
            }
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        if let Some(confirm) = &self.mode_confirm {
            return Some(if confirm.seconds_left == 0 {
                "Revert failed"
            } else {
                "Keep mode?"
            });
        }
        let state = &self.async_state;
        if state.is_in_flight() || state.error().is_some() || !state.status.is_empty() {
            return None;
        }
        state.value()?;
        Some("Up to date")
    }

    pub(crate) fn footer_status(&self) -> String {
        if let Some(confirm) = &self.mode_confirm {
            if confirm.seconds_left == 0 {
                format!(
                    "Could not revert {} — choose Revert to try again.",
                    confirm.applied_label
                )
            } else {
                format!(
                    "Keep {}? Reverting in {}s.",
                    confirm.applied_label, confirm.seconds_left
                )
            }
        } else if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Reading displays…".into()
        } else if self.async_state.error().is_some() {
            "Could not read display settings.".into()
        } else if self.async_state.unavailable().is_some() {
            "Display controls unavailable".into()
        } else {
            "Display settings up to date".into()
        }
    }
}

pub(crate) struct DisplaysPage {
    pub(crate) state: DisplaysState,
    fulcrum: Arc<dyn FulcrumControl>,
    display: Field,
    scale: scale::Scale,
    resolution: Field,
    refresh_rate: Field,
    return_to_refresh_rate: bool,
    position: Field,
    keep_focus: FocusHandle,
    revert_focus: FocusHandle,
    focus_revert_pending: bool,
    choices: Choices,
    _activation: Subscription,
}

impl Drop for DisplaysPage {
    fn drop(&mut self) {
        self.revert_pending_mode_sync();
    }
}

impl DisplaysPage {
    pub(crate) fn new(fulcrum: Arc<dyn FulcrumControl>, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active()
                && this.page == PageId::Displays
                && this.pages.displays.state.async_state.value().is_some()
                && this.pages.displays.can_refresh()
            {
                this.pages.displays.refresh(cx);
            }
        });
        Self {
            state: DisplaysState::new(),
            fulcrum,
            display: Field::new("Display", cx).device_names(),
            scale: scale::Scale::new(cx),
            resolution: Field::new("Resolution", cx),
            refresh_rate: Field::new("Refresh rate", cx),
            return_to_refresh_rate: false,
            position: Field::new("Position", cx),
            keep_focus: tab_focus(cx),
            revert_focus: tab_focus(cx),
            focus_revert_pending: false,
            choices: Choices::default(),
            _activation: activation,
        }
    }

    pub(crate) fn focus_revert(&self, window: &mut Window, cx: &mut Context<Settings>) {
        window.focus(&self.revert_focus, cx);
    }

    /// Synchronously reverts any unconfirmed resolution/refresh change before closing.
    /// Returns `true` if no revert was needed or the revert succeeded, `false` if rollback failed.
    pub(crate) fn revert_pending_mode_sync(&mut self) -> bool {
        let Some(confirm) = self
            .state
            .mode_confirm
            .take()
            .or_else(|| self.state.reverting_confirm.take())
        else {
            return true;
        };
        let outputs = self
            .fulcrum
            .fetch_outputs()
            .ok()
            .or_else(|| self.state.async_state.value().map(|data| data.outputs.clone()));
        let Some(outputs) = outputs else {
            let mut retained = confirm;
            retained.seconds_left = 0;
            self.state.mode_confirm = Some(retained);
            self.state.async_state.error = Some("Could not read displays to revert resolution.".into());
            return false;
        };
        let Some((live, drafts)) = DisplaysState::revert_request_for_confirm(&outputs, &confirm) else {
            return true;
        };
        match self.fulcrum.apply_outputs(&live, &drafts) {
            Ok(_) => {
                log::info!(
                    "STUDIO event=display-mode-reverted-on-close output={}",
                    confirm.output_name
                );
                true
            }
            Err(err) => {
                let msg = err.error.message().to_string();
                log::warn!(
                    "STUDIO event=display-mode-revert-on-close-failed output={} error={msg}",
                    confirm.output_name
                );
                let mut retained = confirm;
                retained.seconds_left = 0;
                self.state.mode_confirm = Some(retained);
                self.state.async_state.error = Some(msg);
                false
            }
        }
    }

    fn apply_scale(&mut self, selected: usize, scale: i32, cx: &mut Context<Settings>) {
        let Some(req) = self.state.begin_apply_scale(selected, scale) else {
            return;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            run_apply_with_fresh_outputs(fulcrum.as_ref(), &req.cached_live, |live| {
                let idx = live.iter().position(|o| o.name == req.output_name)?;
                let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
                drafts[idx].scale = req.scale;
                Some(drafts)
            })
        });
        let previous_name = req.selected_name;
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.displays.state.finish_immediate_apply(
                    outcome.result,
                    Some(&outcome.live),
                    &outcome.attempted,
                    previous_name.as_deref(),
                    "Display scale updated.",
                ) {
                    Ok(applied) => {
                        if !applied.is_empty() {
                            log::info!("STUDIO event=display-applied outputs={}", applied.join(","));
                        }
                    }
                    Err(msg) => {
                        log::warn!("STUDIO event=display-apply-failed {msg}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_position(&mut self, side: RelativeSide, cx: &mut Context<Settings>) {
        let Some(req) = self.state.begin_apply_position(side) else {
            return;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            run_apply_with_fresh_outputs(fulcrum.as_ref(), &req.cached_live, |live| {
                if live.len() < 2 {
                    return None;
                }
                let idx = live.iter().position(|o| o.name == req.output_name)?;
                let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
                arrange_relative(&mut drafts, idx, req.side);
                Some(drafts)
            })
        });
        let previous_name = req.selected_name;
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.displays.state.finish_immediate_apply(
                    outcome.result,
                    Some(&outcome.live),
                    &outcome.attempted,
                    previous_name.as_deref(),
                    "Display position updated.",
                ) {
                    Ok(applied) => {
                        if !applied.is_empty() {
                            log::info!("STUDIO event=display-applied outputs={}", applied.join(","));
                        }
                    }
                    Err(msg) => {
                        log::warn!("STUDIO event=display-apply-failed {msg}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn apply_mode(&mut self, selected: usize, mode: DisplayMode, cx: &mut Context<Settings>) {
        let Some(ModeApplyRequest {
            live: cached_live,
            selected_name: previous_name,
            output_name,
            previous: fallback_previous,
        }) = self.state.begin_apply_mode(selected, mode)
        else {
            return;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        self.return_to_refresh_rate = same_resolution(fallback_previous, mode);
        let target_name = output_name.clone();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let mut live_previous = fallback_previous;
            let outcome = run_apply_with_fresh_outputs(fulcrum.as_ref(), &cached_live, |live| {
                let idx = live.iter().position(|o| o.name == target_name)?;
                live_previous = OutputDraft::from_output(&live[idx]).mode();
                let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
                drafts[idx].width = mode.width;
                drafts[idx].height = mode.height;
                drafts[idx].refresh = mode.refresh;
                Some(drafts)
            });
            (outcome, live_previous)
        });
        cx.spawn(async move |this, cx| {
            let (outcome, previous) = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.displays.state.finish_mode_apply(
                    outcome,
                    previous_name.as_deref(),
                    output_name,
                    previous,
                    mode,
                ) {
                    Ok(Some(id)) => {
                        if this.pages.displays.state.take_revert_on_arrival() {
                            log::info!("STUDIO event=display-mode-reverting-after-leave");
                            this.pages.displays.revert_mode(cx);
                        } else {
                            this.pages.displays.focus_revert_pending = true;
                            this.navigation.reveal = true;
                            this.navigation.browsing = false;
                            this.pages.displays.start_mode_countdown(id, cx);
                            log::info!("STUDIO event=display-mode-applied awaiting-confirm=true");
                        }
                    }
                    Ok(None) => {
                        log::info!("STUDIO event=display-mode-unchanged");
                    }
                    Err(msg) => {
                        log::warn!("STUDIO event=display-mode-apply-failed {msg}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_mode_countdown(&mut self, id: u64, cx: &mut Context<Settings>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = this.update(cx, |this, cx| match this.pages.displays.state.tick_mode_confirm(id) {
                    None => false,
                    Some(false) => {
                        cx.notify();
                        true
                    }
                    Some(true) => {
                        this.pages.displays.revert_mode(cx);
                        cx.notify();
                        false
                    }
                });
                match keep_going {
                    Ok(true) => {}
                    _ => break,
                }
            }
        })
        .detach();
    }

    fn keep_mode(&mut self, cx: &mut Context<Settings>) {
        if self.state.keep_mode() {
            self.focus_revert_pending = false;
            log::info!("STUDIO event=display-mode-kept");
            cx.notify();
        }
    }

    fn revert_mode(&mut self, cx: &mut Context<Settings>) {
        self.focus_revert_pending = false;
        let Some((confirm, cached_live, previous_name)) = self.state.begin_revert_mode() else {
            return;
        };
        log::info!("STUDIO event=display-mode-reverting");
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            run_apply_with_fresh_outputs(fulcrum.as_ref(), &cached_live, |live| {
                DisplaysState::revert_request_for_confirm(live, &confirm).map(|(_, drafts)| drafts)
            })
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.displays.state.finish_revert_mode(
                    outcome.result,
                    Some(&outcome.live),
                    &outcome.attempted,
                    previous_name.as_deref(),
                ) {
                    Ok(applied) => {
                        log::info!("STUDIO event=display-mode-reverted outputs={}", applied.join(","));
                    }
                    Err(msg) => {
                        if this.pages.displays.state.mode_confirm.is_some() {
                            this.pages.displays.focus_revert_pending = true;
                            this.navigation.reveal = true;
                        }
                        log::warn!("STUDIO event=display-mode-revert-failed {msg}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn mode_actions(&self, enabled: bool, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(device_button(
                PageAction {
                    id: "display-mode-keep".into(),
                    focus: &self.keep_focus,
                    label: "Keep".into(),
                    p,
                    primary: true,
                    enabled,
                },
                window,
                cx,
                |this, _, cx| this.pages.displays.keep_mode(cx),
            ))
            .child(device_button(
                PageAction {
                    id: "display-mode-revert".into(),
                    focus: &self.revert_focus,
                    label: "Revert".into(),
                    p,
                    primary: false,
                    enabled,
                },
                window,
                cx,
                |this, _, cx| this.pages.displays.revert_mode(cx),
            ))
    }

    pub(crate) fn prepare_mode_confirmation(
        &mut self,
        on_titlebar: bool,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> bool {
        let pending = std::mem::take(&mut self.focus_revert_pending);
        if self.state.mode_confirm.is_none() || (!pending && Layout::fit(window) != Layout::SingleRow) {
            return false;
        }
        if pending || !(on_titlebar || self.keep_focus.is_focused(window) || self.revert_focus.is_focused(window)) {
            self.focus_revert(window, cx);
        }
        true
    }

    pub(crate) fn single_row_confirmation(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Option<Div> {
        let seconds = self.state.mode_confirm.as_ref()?.seconds_left;
        Some(self.timed_actions(seconds, p, window, cx).flex_1().min_h_0().px(px(5.)))
    }

    fn timed_actions(&self, seconds: u8, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let (label, status) = if seconds > 0 {
            (format!("{seconds}s"), format!("Reverting in {seconds}s"))
        } else {
            ("Failed".into(), "Revert failed".into())
        };
        div()
            .flex()
            .gap_1()
            .items_center()
            .child(
                div()
                    .id("display-mode-confirm")
                    .debug_selector(|| "Mode confirmation".into())
                    .role(Role::Status)
                    .aria_label(status)
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .flex_1()
                    .child(label),
            )
            .child(self.mode_actions(!self.state.async_state.is_in_flight(), p, window, cx))
    }

    fn mode_confirm_card(
        &self,
        confirm: &PendingModeConfirm,
        enabled: bool,
        compact: bool,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        if Layout::single_line_controls(window) {
            return self.timed_actions(confirm.seconds_left, p, window, cx);
        }
        let monitor = || {
            self.state
                .async_state
                .value()
                .and_then(|data| data.outputs.iter().find(|output| output.name == confirm.output_name))
                .map_or_else(|| confirm.output_name.clone(), monitor_label)
        };
        let message = if confirm.seconds_left == 0 {
            if compact {
                "Revert failed".into()
            } else {
                format!(
                    "Could not revert {} for {} — choose Revert to try again.",
                    confirm.applied_label,
                    monitor()
                )
            }
        } else if compact {
            format!("{} · {}s", confirm.applied_label, confirm.seconds_left)
        } else {
            format!(
                "Keep {} for {}? Reverting in {}s.",
                confirm.applied_label,
                monitor(),
                confirm.seconds_left
            )
        };
        let card = card(p)
            .border_color(rgb(p.focus))
            .p(px(if compact { 6. } else { 10. }))
            .gap(px(if compact { 4. } else { 8. }))
            .child(
                div()
                    .id("display-mode-confirm")
                    .debug_selector(|| "Mode confirmation".into())
                    .role(Role::Group)
                    .aria_label(message.clone())
                    .min_w_0()
                    .text_size(p.interface.px(if compact { TEXT_SUPPORTING } else { TEXT_LABEL }))
                    .font_weight(p.interface.emphasis())
                    .child(message),
            )
            .child(self.mode_actions(enabled, p, window, cx));
        reveal_group(
            card,
            self.keep_focus.is_focused(window) || self.revert_focus.is_focused(window),
            cx,
        )
    }
}

fn run_apply_with_fresh_outputs(
    fulcrum: &dyn FulcrumControl,
    cached_live: &[OutputInfo],
    build_drafts: impl FnOnce(&[OutputInfo]) -> Option<Vec<OutputDraft>>,
) -> ApplyOutcome {
    let live = fulcrum.fetch_outputs().unwrap_or_else(|_| cached_live.to_vec());
    let Some(attempted) = build_drafts(&live) else {
        return ApplyOutcome {
            result: Ok((Vec::new(), live.clone())),
            live,
            attempted: Vec::new(),
        };
    };
    if live.iter().zip(&attempted).all(|(o, d)| d.matches_output(o)) {
        return ApplyOutcome {
            result: Ok((Vec::new(), live.clone())),
            live,
            attempted,
        };
    }
    let result = run_apply_outputs(fulcrum, &live, &attempted);
    ApplyOutcome {
        live,
        attempted,
        result,
    }
}

fn run_apply_outputs(
    fulcrum: &dyn FulcrumControl,
    live: &[OutputInfo],
    drafts: &[OutputDraft],
) -> Result<(Vec<String>, Vec<OutputInfo>), ApplyFailure> {
    let applied = fulcrum
        .apply_outputs(live, drafts)
        .map_err(|PartialApply { applied, error }| ApplyFailure::Apply {
            applied,
            error,
            outputs: fulcrum.fetch_outputs().ok(),
        })?;
    match fulcrum.fetch_outputs() {
        Ok(refreshed) => Ok((applied, refreshed)),
        Err(error) => Err(ApplyFailure::Reread { applied, error }),
    }
}

impl SettingsPage for DisplaysPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle()
            || (self.state.async_state.value().is_some()
                && !self.state.async_state.is_in_flight()
                && self.state.mode_confirm.is_none())
        {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        let Some(previous_name) = self.state.begin_refresh() else {
            return false;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        self.choices.hide();
        let task = cx.background_executor().spawn(async move { fulcrum.fetch_outputs() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match &result {
                    Ok(outputs) => {
                        log::info!("STUDIO event=displays-loaded count={}", outputs.len());
                    }
                    Err(DisplayError::Failed(message)) => {
                        log::warn!("STUDIO event=displays-load-failed {message}");
                    }
                    Err(DisplayError::Unavailable(_)) => {}
                }
                this.pages
                    .displays
                    .state
                    .finish_refresh(result, previous_name.as_deref());
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn footer_mode(&self) -> FooterMode {
        FooterMode::Refresh
    }

    fn can_refresh(&self) -> bool {
        self.state.mode_confirm.is_none() && self.state.async_state.can_refresh()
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

    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.choices.hide();
        if self.state.mode_confirm.is_some() {
            self.revert_mode(cx);
        } else {
            self.state.mark_revert_on_arrival();
        }
    }

    fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.choices.close(window, cx)
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.choices.close(window, cx) {
            return true;
        }
        if self.state.mode_confirm.is_some() {
            self.revert_mode(cx);
            if self.return_to_refresh_rate {
                self.refresh_rate.focus(window, cx);
            } else {
                self.resolution.focus(window, cx);
            }
            return true;
        }
        false
    }

    fn prepare_render(&mut self, _: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        self.choices.prepare(window);
        let data = self.state.async_state.value();
        let count = data.map_or(0, |d| d.outputs.len());
        let (resolution_enabled, refresh_enabled) =
            data.and_then(|d| d.outputs.get(d.selected))
                .map_or((false, false), |output| {
                    let current = OutputDraft::from_output(output).mode();
                    let choices = ModeChoices::new(output);
                    (
                        choices.resolutions.iter().any(|&mode| !same_resolution(mode, current)),
                        choices.refresh_rates.iter().any(|&mode| mode != current),
                    )
                });
        if self.state.mode_confirm.is_none()
            && (self.keep_focus.is_focused(window) || self.revert_focus.is_focused(window))
        {
            if refresh_enabled && (self.return_to_refresh_rate || !resolution_enabled) {
                self.refresh_rate.focus(window, cx);
            } else if resolution_enabled {
                self.resolution.focus(window, cx);
            } else {
                window.focus(fallback, cx);
            }
            return;
        }
        if count < 2 && (self.display.is_focused(window) || self.position.is_focused(window))
            || count == 0 && self.scale.is_focused(window)
            || self.resolution.is_focused(window) && !resolution_enabled
            || self.refresh_rate.is_focused(window) && !refresh_enabled
        {
            window.focus(fallback, cx);
        }
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let in_flight = self.state.async_state.is_in_flight();
        let confirming = self.state.mode_confirm.is_some();
        let controls_enabled = !in_flight && !confirming;
        let mut page = div().flex().flex_col().gap_4().children(page_header(
            "Displays",
            "Changes apply immediately.",
            None,
            p,
            window,
        ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(p, "Reading connected displays…"));
        }

        if let Some(reason) = self.state.async_state.unavailable() {
            return page.child(unavailable_card(
                "Display controls unavailable",
                reason,
                "Sign into a Fulcrum session to adjust resolution, scale, and monitor layout.",
                p,
            ));
        }

        let Some(data) = self.state.async_state.value() else {
            let retry = "Choose Refresh to read display settings again.";
            return page.child(
                message_card(p, retry)
                    .id("display-retry")
                    .role(Role::Status)
                    .aria_label(retry),
            );
        };

        if data.outputs.is_empty() {
            return page.child(message_card(p, "No displays reported by Fulcrum."));
        }

        let selected = data.selected;
        let output = &data.outputs[selected];
        let many = data.outputs.len() > 1;
        let rows = self
            .choices
            .rows(|this| &mut this.pages.displays.choices, controls_enabled, p, window, cx)
            .single_line(Layout::single_line_controls(window));
        let compact = Layout::fit(window) == Layout::Compact;
        page = page.child(overview(data, p, window));
        if let Some(confirm) = &self.state.mode_confirm {
            page = page.child(self.mode_confirm_card(confirm, !in_flight, compact, p, window, cx));
        }
        if many {
            page = page.child(arrangement(data, controls_enabled, p, window, cx));
        }
        let mut controls = card(p).p_2().gap(px(6.));
        if many {
            controls = controls.child(
                rows.row(
                    &self.display,
                    data.numbered(selected),
                    data.outputs
                        .iter()
                        .enumerate()
                        .map(|(i, _)| (data.numbered(i), i == selected)),
                    |this, index, cx| {
                        this.pages.displays.state.select_display(index);
                        cx.notify();
                    },
                ),
            );
        }
        let current = data.selected_mode();
        let modes = ModeChoices::new(output);
        let resolutions = modes
            .resolutions
            .iter()
            .map(|&mode| (modes.resolution_label(mode), same_resolution(mode, current)))
            .collect::<Vec<_>>();
        let rates = modes
            .refresh_rates
            .iter()
            .map(|&mode| (format_refresh(mode, &modes.refresh_rates), current == mode))
            .collect::<Vec<_>>();
        controls = controls
            .child(self.scale.render(data, controls_enabled, p, window, cx))
            .child(rows.row(
                &self.resolution,
                modes.resolution_label(current),
                resolutions,
                move |this, index, cx| {
                    this.pages.displays.apply_mode(selected, modes.resolutions[index], cx);
                },
            ))
            .child(rows.row(
                &self.refresh_rate,
                format_refresh(current, &modes.refresh_rates),
                rates,
                move |this, index, cx| {
                    this.pages.displays.apply_mode(selected, modes.refresh_rates[index], cx);
                },
            ));
        if many {
            let placements = data.placements();
            let value = placements.iter().find(|(_, selected)| *selected).map_or_else(
                || format!("Custom ({}, {})", output.x, output.y),
                |(value, _)| value.clone(),
            );
            controls = controls.child(rows.row(&self.position, value, placements, |this, index, cx| {
                this.pages.displays.apply_position(RelativeSide::ALL[index], cx);
            }));
        }
        page.child(controls)
    }
}

impl DisplaysData {
    fn numbered(&self, index: usize) -> String {
        format!("{} · {}", index + 1, monitor_label(&self.outputs[index]))
    }

    fn selected_mode(&self) -> DisplayMode {
        OutputDraft::from_output(&self.outputs[self.selected]).mode()
    }

    fn placements(&self) -> [(String, bool); 4] {
        let drafts = self.drafts();
        let anchor = &self.outputs[usize::from(self.selected == 0)].name;
        RelativeSide::ALL.map(|side| {
            let label = match side {
                RelativeSide::Left | RelativeSide::Right => format!("{} of {anchor}", side.label()),
                RelativeSide::Above | RelativeSide::Below => format!("{} {anchor}", side.label()),
            };
            let output = &self.outputs[self.selected];
            (
                label,
                side.position(&drafts, self.selected) == Some((output.x, output.y)),
            )
        })
    }
}

fn mode_label(mode: DisplayMode, modes: &[DisplayMode]) -> String {
    format!("{}×{} · {}", mode.width, mode.height, format_refresh(mode, modes))
}

fn monitor_label(output: &OutputInfo) -> String {
    let name = monitor_name(output);
    if name == output.name {
        output.name.clone()
    } else {
        format!("{name} · {}", output.name)
    }
}

fn overview(data: &DisplaysData, p: Palette, window: &Window) -> Div {
    let compact = Layout::fit(window) == Layout::Compact;
    let output = &data.outputs[data.selected];
    let name = monitor_name(output);
    let scale = format_scale(output.scale);
    let mode = mode_label(data.selected_mode(), &output.modes);
    let (width, height) = logical_size(output.width, output.height, output.scale);
    let logical = format!("Logical size {width}×{height}");
    let title = format!("{}, {scale}, {mode}, {logical}", monitor_label(output));
    let summary = div()
        .debug_selector(|| "Display summary".into())
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(1.))
        .line_height(px(if Layout::single_line_controls(window) {
            14.
        } else if compact {
            16.
        } else {
            20.
        }))
        .child(
            div()
                .flex()
                .min_w_0()
                .gap_x_2()
                .items_center()
                .child(
                    device_name(name.to_owned(), p)
                        .font_weight(p.interface.emphasis())
                        .text_size(p.interface.px(TEXT_SECTION)),
                )
                .when(name != output.name, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_color(rgb(p.muted))
                            .text_size(p.interface.px(TEXT_SUPPORTING))
                            .child(output.name.clone()),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x_2()
                .text_size(p.interface.px(if compact { TEXT_SUPPORTING } else { TEXT_LABEL }))
                .child(format!("{mode} · {scale}"))
                .child(div().text_color(rgb(p.muted)).child(logical)),
        );
    div().child(
        div()
            .id("display-overview")
            .role(Role::Group)
            .aria_label(title)
            .when(data.needs_refresh, |d| {
                d.aria_description("Unverified display settings")
            })
            .min_w_0()
            .child(summary)
            .when(data.outputs.len() > 1, |d| {
                let position = format!("Position ({}, {})", output.x, output.y);
                d.child(
                    div()
                        .id("display-details")
                        .role(Role::Group)
                        .aria_label(position.clone())
                        .text_size(p.interface.px(TEXT_SUPPORTING))
                        .text_color(rgb(p.muted))
                        .child(position),
                )
            }),
    )
}

fn arrangement(data: &DisplaysData, enabled: bool, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
    let layout = Layout::fit(window);
    let width = (f32::from(window.viewport_size().width) - layout.sidebar() - 2. * layout.inset(window)).max(1.);
    let height = if layout == Layout::Compact { 56. } else { 112. };
    let drafts = data.drafts();
    let rects = project_diagram(&drafts, width, height, 4.);
    div()
        .debug_selector(|| "Display arrangement".into())
        .w_full()
        .h(px(height))
        .relative()
        .children(
            data.outputs
                .iter()
                .zip(rects)
                .enumerate()
                .map(|(index, (output, rect))| {
                    let selected = data.selected == index;
                    let label = (index + 1).to_string();
                    let node = div()
                        .id(("display-node", index))
                        .role(Role::RadioButton)
                        .aria_label(format!("Display {}", monitor_label(output)))
                        .aria_description(data.numbered(index))
                        .aria_toggled(toggled(selected))
                        .aria_disabled(!enabled)
                        .absolute()
                        .left(px(rect.x))
                        .top(px(rect.y))
                        .w(px(rect.width))
                        .h(px(rect.height))
                        .rounded(px(5.))
                        .border_2()
                        .border_color(rgb(if selected { p.focus } else { p.line }))
                        .bg(rgb(if selected { p.surface_elevated } else { p.surface }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .when(rect.width >= 20. && rect.height >= 20., |d| {
                            d.child(
                                div()
                                    .text_size(p.interface.px(TEXT_SUPPORTING))
                                    .font_weight(p.interface.emphasis())
                                    .child(label),
                            )
                        })
                        .when(enabled, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(rgb(p.surface_elevated)))
                        })
                        .when(!enabled, |d| d.opacity(0.5));
                    choices::activate(node, enabled, cx, move |this, w, cx| {
                        let page = &mut this.pages.displays;
                        page.choices.hide();
                        page.state.select_display(index);
                        page.display.focus(w, cx);
                        this.navigation.reveal = true;
                        cx.notify();
                    })
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fulcrum::FulcrumControl;
    use std::sync::Mutex;

    struct FakeFulcrum {
        outputs: Mutex<Result<Vec<OutputInfo>, DisplayError>>,
        refuses: Option<&'static str>,
    }

    impl FulcrumControl for FakeFulcrum {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            self.outputs.lock().unwrap().clone()
        }

        fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
            let mut applied = Vec::new();
            let mut guard = self.outputs.lock().unwrap();
            for (o, d) in live.iter().zip(drafts) {
                if d.matches_output(o) {
                    continue;
                }
                if self.refuses == Some(o.name.as_str()) {
                    return Err(PartialApply {
                        applied,
                        error: DisplayError::Failed("mode rejected".into()),
                    });
                }
                applied.push(o.name.clone());
                if let Ok(list) = guard.as_mut() {
                    reshape(list, o, d);
                }
            }
            Ok(applied)
        }
    }

    fn reshape(list: &mut [OutputInfo], seen: &OutputInfo, draft: &OutputDraft) {
        let Some(slot) = list.iter_mut().find(|o| o.name == seen.name) else {
            return;
        };
        let (old_width, _) = logical_size(slot.width, slot.height, slot.scale);
        let old_right = slot.x + old_width;
        let sent = draft.carried_onto(seen, slot);
        (slot.width, slot.height, slot.refresh) = (sent.width, sent.height, sent.refresh);
        (slot.x, slot.y, slot.scale) = (sent.x, sent.y, sent.scale);
        let (new_width, _) = logical_size(slot.width, slot.height, slot.scale);
        let shift = new_width - old_width;
        for other in list.iter_mut().filter(|o| o.name != seen.name && o.x >= old_right) {
            other.x += shift;
        }
    }

    fn output(name: &str, scale: i32) -> OutputInfo {
        OutputInfo {
            name: name.into(),
            identity: format!("EDID-{name}"),
            width: 1920,
            height: 1080,
            refresh: 60000,
            x: 0,
            y: 0,
            scale,
            modes: vec![
                DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh: 60000,
                },
                DisplayMode {
                    width: 1280,
                    height: 720,
                    refresh: 60000,
                },
            ],
        }
    }

    fn at(mut output: OutputInfo, x: i32) -> OutputInfo {
        output.x = x;
        output
    }

    fn loaded(fulcrum: &FakeFulcrum) -> DisplaysState {
        let mut state = DisplaysState::new();
        let prev = state.begin_refresh().unwrap();
        state.finish_refresh(fulcrum.fetch_outputs(), prev.as_deref());
        state
    }

    #[test]
    fn scale_and_position_apply_immediately_without_confirmation() {
        let fake = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), at(output("HDMI-1", 120), 1920)])),
            refuses: None,
        };
        let mut state = loaded(&fake);
        assert_eq!(state.footer_status(), "Display settings up to date");

        let req = state.begin_apply_scale(0, 120).unwrap();
        let outcome = run_apply_with_fresh_outputs(&fake, &req.cached_live, |live| {
            let idx = live.iter().position(|o| o.name == req.output_name)?;
            let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
            drafts[idx].scale = req.scale;
            Some(drafts)
        });
        assert_eq!(
            state.finish_immediate_apply(
                outcome.result,
                Some(&outcome.live),
                &outcome.attempted,
                req.selected_name.as_deref(),
                "Display scale updated."
            ),
            Ok(Vec::new())
        );

        let req = state.begin_apply_scale(0, 132).unwrap();
        let outcome = run_apply_with_fresh_outputs(&fake, &req.cached_live, |live| {
            let idx = live.iter().position(|o| o.name == req.output_name)?;
            let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
            drafts[idx].scale = req.scale;
            Some(drafts)
        });
        assert_eq!(
            state.finish_immediate_apply(
                outcome.result,
                Some(&outcome.live),
                &outcome.attempted,
                req.selected_name.as_deref(),
                "Display scale updated."
            ),
            Ok(vec!["DP-1".to_string()])
        );
        assert!(state.mode_confirm.is_none());
        assert_eq!(state.async_state.value().unwrap().outputs[0].scale, 132);
        assert_eq!(state.footer_status(), "Display scale updated.");

        state.select_display(1);
        let req = state.begin_apply_position(RelativeSide::Below).unwrap();
        let outcome = run_apply_with_fresh_outputs(&fake, &req.cached_live, |live| {
            let idx = live.iter().position(|o| o.name == req.output_name)?;
            let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
            arrange_relative(&mut drafts, idx, req.side);
            Some(drafts)
        });
        assert!(
            state
                .finish_immediate_apply(
                    outcome.result,
                    Some(&outcome.live),
                    &outcome.attempted,
                    req.selected_name.as_deref(),
                    "Display position updated."
                )
                .is_ok()
        );
        assert!(state.mode_confirm.is_none());
        let data = state.async_state.value().unwrap();
        assert_eq!(data.selected, 1);
        assert_eq!((data.outputs[1].x, data.outputs[1].y), (0, 982));
    }

    #[test]
    fn mode_change_applies_immediately_starts_countdown_and_supports_keep_revert_and_timeout() {
        let fake = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120)])),
            refuses: None,
        };
        let mut state = loaded(&fake);
        let next = DisplayMode {
            width: 1280,
            height: 720,
            refresh: 60000,
        };
        let req = state.begin_apply_mode(0, next).unwrap();
        let outcome = run_apply_with_fresh_outputs(&fake, &req.live, |live| {
            let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
            drafts[0].width = next.width;
            drafts[0].height = next.height;
            drafts[0].refresh = next.refresh;
            Some(drafts)
        });
        let id = state
            .finish_mode_apply(
                outcome,
                req.selected_name.as_deref(),
                req.output_name,
                req.previous,
                next,
            )
            .unwrap()
            .unwrap();
        assert_eq!(fake.fetch_outputs().unwrap()[0].width, 1280);
        assert_eq!(state.mode_confirm.as_ref().unwrap().seconds_left, MODE_CONFIRM_SECS);
        assert_eq!(state.compact_notice(), Some("Keep mode?"));
        assert!(state.begin_refresh().is_none(), "refresh blocked while confirming");

        for remaining in (1..MODE_CONFIRM_SECS).rev() {
            assert_eq!(state.tick_mode_confirm(id), Some(false));
            assert_eq!(state.mode_confirm.as_ref().unwrap().seconds_left, remaining);
        }
        assert_eq!(state.tick_mode_confirm(id), Some(true));

        let (confirm, cached_live, sel) = state.begin_revert_mode().unwrap();
        let outcome = run_apply_with_fresh_outputs(&fake, &cached_live, |live| {
            DisplaysState::revert_request_for_confirm(live, &confirm).map(|(_, drafts)| drafts)
        });
        state
            .finish_revert_mode(outcome.result, Some(&outcome.live), &outcome.attempted, sel.as_deref())
            .unwrap();
        assert!(state.mode_confirm.is_none());
        assert_eq!(fake.fetch_outputs().unwrap()[0].width, 1920);

        let req = state.begin_apply_mode(0, next).unwrap();
        let outcome = run_apply_with_fresh_outputs(&fake, &req.live, |live| {
            let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
            drafts[0].width = next.width;
            drafts[0].height = next.height;
            drafts[0].refresh = next.refresh;
            Some(drafts)
        });
        let id2 = state
            .finish_mode_apply(
                outcome,
                req.selected_name.as_deref(),
                req.output_name,
                req.previous,
                next,
            )
            .unwrap()
            .unwrap();
        assert!(state.keep_mode());
        assert!(state.mode_confirm.is_none());
        assert_eq!(state.tick_mode_confirm(id2), None);
        assert_eq!(fake.fetch_outputs().unwrap()[0].width, 1280);
        assert_eq!(state.footer_status(), "Display mode updated.");
    }

    #[test]
    fn failed_mode_change_does_not_enter_confirmation() {
        let fake = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120)])),
            refuses: Some("DP-1"),
        };
        let mut state = loaded(&fake);
        let next = DisplayMode {
            width: 1280,
            height: 720,
            refresh: 60000,
        };
        let req = state.begin_apply_mode(0, next).unwrap();
        let outcome = run_apply_with_fresh_outputs(&fake, &req.live, |live| {
            let mut drafts: Vec<OutputDraft> = live.iter().map(OutputDraft::from_output).collect();
            drafts[0].width = next.width;
            drafts[0].height = next.height;
            drafts[0].refresh = next.refresh;
            Some(drafts)
        });
        assert!(
            state
                .finish_mode_apply(
                    outcome,
                    req.selected_name.as_deref(),
                    req.output_name,
                    req.previous,
                    next,
                )
                .is_err()
        );
        assert!(state.mode_confirm.is_none());
        assert_eq!(state.async_state.error(), Some("mode rejected"));
    }

    #[test]
    fn applied_mode_with_failed_reread_still_arms_rollback_and_failed_revert_retains_recovery() {
        let fake = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120)])),
            refuses: None,
        };
        let mut state = loaded(&fake);
        let next = DisplayMode {
            width: 1280,
            height: 720,
            refresh: 60000,
        };
        let req = state.begin_apply_mode(0, next).unwrap();
        let mut attempted: Vec<OutputDraft> = req.live.iter().map(OutputDraft::from_output).collect();
        attempted[0].width = next.width;
        attempted[0].height = next.height;
        attempted[0].refresh = next.refresh;
        let outcome = ApplyOutcome {
            live: req.live,
            attempted,
            result: Err(ApplyFailure::Reread {
                applied: vec!["DP-1".into()],
                error: DisplayError::Failed("reread timed out".into()),
            }),
        };
        let id = state
            .finish_mode_apply(
                outcome,
                req.selected_name.as_deref(),
                req.output_name,
                req.previous,
                next,
            )
            .expect("acknowledged modeset must arm rollback even when reread fails")
            .expect("confirmation id present");
        assert!(state.mode_confirm.is_some());
        assert_eq!(state.async_state.value().unwrap().outputs[0].width, 1280);
        assert_eq!(state.tick_mode_confirm(id), Some(false));

        let (confirm, cached_live, sel) = state.begin_revert_mode().unwrap();
        let (_, drafts) = DisplaysState::revert_request_for_confirm(&cached_live, &confirm).unwrap();
        let revert_err = Err(ApplyFailure::Apply {
            applied: Vec::new(),
            error: DisplayError::Failed("revert rejected".into()),
            outputs: None,
        });
        assert!(
            state
                .finish_revert_mode(revert_err, Some(&cached_live), &drafts, sel.as_deref())
                .is_err()
        );
        assert!(state.mode_confirm.is_some(), "failed revert must retain recovery state");
        assert_eq!(state.compact_notice(), Some("Revert failed"));

        let mut lost_ack_state = loaded(&fake);
        let req = lost_ack_state.begin_apply_mode(0, next).unwrap();
        let mut changed_reread = req.live.clone();
        changed_reread[0].width = next.width;
        changed_reread[0].height = next.height;
        changed_reread[0].refresh = next.refresh;
        let outcome = ApplyOutcome {
            live: req.live.clone(),
            attempted: req.live.iter().map(OutputDraft::from_output).collect(),
            result: Err(ApplyFailure::Apply {
                applied: Vec::new(),
                error: DisplayError::Failed("reply timed out".into()),
                outputs: Some(changed_reread),
            }),
        };
        assert!(
            lost_ack_state
                .finish_mode_apply(
                    outcome,
                    req.selected_name.as_deref(),
                    req.output_name,
                    req.previous,
                    next,
                )
                .expect("lost ack with changed reread must arm rollback")
                .is_some()
        );
        assert!(lost_ack_state.mode_confirm.is_some());

        let mut uncertain_state = loaded(&fake);
        let req = uncertain_state.begin_apply_mode(0, next).unwrap();
        let outcome = ApplyOutcome {
            live: req.live.clone(),
            attempted: req.live.iter().map(OutputDraft::from_output).collect(),
            result: Err(ApplyFailure::Apply {
                applied: Vec::new(),
                error: DisplayError::Failed("socket closed".into()),
                outputs: None,
            }),
        };
        assert!(
            uncertain_state
                .finish_mode_apply(
                    outcome,
                    req.selected_name.as_deref(),
                    req.output_name,
                    req.previous,
                    next,
                )
                .expect("uncertain apply outcome with unread outputs must arm rollback")
                .is_some()
        );
        assert!(uncertain_state.mode_confirm.is_some());
    }

    #[test]
    fn displays_state_surfaces_unavailable_desktop_cleanly() {
        let mut state = DisplaysState::new();
        let prev = state.begin_refresh().unwrap();
        state.finish_refresh(
            Err(DisplayError::Unavailable("No Fulcrum socket".into())),
            prev.as_deref(),
        );
        assert_eq!(state.async_state.unavailable(), Some("No Fulcrum socket"));
        assert_eq!(state.footer_status(), "Display controls unavailable");
    }
}
