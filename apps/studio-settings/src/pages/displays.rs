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
use crowbar_actions::displays::{DisplayMode, OutputDecision, OutputDraft, OutputInfo, OutputTrial};
use crowbar_ui::{TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, card};
use gpui::{Context, Div, FocusHandle, Role, Subscription, Window, div, prelude::*, px, rgb};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct ScaleApplyRequest {
    cached_live: Vec<OutputInfo>,
    output_name: String,
    scale: i32,
    selected_name: Option<String>,
}

impl ScaleApplyRequest {
    fn apply(&self, fulcrum: &dyn FulcrumControl) -> ApplyOutcome {
        run_apply_with_fresh_outputs(fulcrum, &self.cached_live, |live| {
            let idx = live.iter().position(|o| o.name == self.output_name)?;
            let mut drafts: Vec<_> = live.iter().map(OutputDraft::from_output).collect();
            drafts[idx].scale = self.scale;
            drafts[idx].pin_scale = true;
            Some(drafts)
        })
    }
}

pub(crate) struct PositionApplyRequest {
    pub(crate) cached_live: Vec<OutputInfo>,
    pub(crate) output_name: String,
    pub(crate) side: RelativeSide,
    pub(crate) selected_name: Option<String>,
}

struct ModeApplyRequest {
    output_name: String,
    previous: DisplayMode,
    applied: DisplayMode,
    applied_label: String,
}

struct ModeOutcome<T> {
    result: Result<T, DisplayError>,
    outputs: Result<Vec<OutputInfo>, DisplayError>,
}

impl<T> ModeOutcome<T> {
    fn still_showing(&self, name: &str, applied: DisplayMode) -> bool {
        self.outputs.as_ref().map_or(true, |outputs| {
            outputs
                .iter()
                .any(|output| output.name == name && OutputDraft::from_output(output).mode() == applied)
        })
    }
}

pub(crate) struct ApplyOutcome {
    pub(crate) live: Vec<OutputInfo>,
    pub(crate) attempted: Vec<OutputDraft>,
    pub(crate) result: Result<(Vec<String>, Vec<OutputInfo>), ApplyFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingModeConfirm {
    id: u64,
    trial: OutputTrial,
    previous: DisplayMode,
    applied: DisplayMode,
    applied_label: String,
    deadline: Instant,
    seconds_left: u8,
}

impl PendingModeConfirm {
    fn until_next_tick(&mut self, now: Instant) -> Duration {
        let remaining = self.deadline.saturating_duration_since(now);
        self.seconds_left = u8::try_from(remaining.as_nanos().div_ceil(1_000_000_000)).unwrap_or(u8::MAX);
        remaining.saturating_sub(Duration::from_secs(u64::from(self.seconds_left.saturating_sub(1))))
    }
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
    Unread {
        error: DisplayError,
    },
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
    mode_apply_in_flight: bool,
    revert_mode_on_arrival: bool,
    next_confirm_id: u64,
}

impl DisplaysState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            mode_confirm: None,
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

    fn begin_apply_scale(&mut self, selected: usize, scale: i32) -> Option<ScaleApplyRequest> {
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

    fn begin_apply_mode(&mut self, selected: usize, mode: DisplayMode) -> Option<ModeApplyRequest> {
        if self.mode_confirm.is_some() || self.async_state.is_in_flight() {
            return None;
        }
        let data = self.async_state.value()?;
        let output = data.outputs.get(selected)?;
        let previous = OutputDraft::from_output(output).mode();
        if previous == mode {
            return None;
        }
        let mut offered = output.modes.clone();
        offered.push(previous);
        let request = ModeApplyRequest {
            output_name: output.name.clone(),
            previous,
            applied: mode,
            applied_label: mode_label(mode, &offered),
        };
        if !self.async_state.begin_mutation("Applying…") {
            return None;
        }
        self.mode_apply_in_flight = true;
        self.revert_mode_on_arrival = false;
        Some(request)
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
            (ApplyFailure::Unread { error }, Some(data)) => {
                data.needs_refresh = true;
                (error, "Display changes not applied.".into())
            }
            (ApplyFailure::Reread { applied, error }, Some(data)) => {
                let status = data.settle_after_unread_apply(&applied, attempted);
                (error, status)
            }
            (
                ApplyFailure::Unread { error } | ApplyFailure::Apply { error, .. } | ApplyFailure::Reread { error, .. },
                _,
            ) => (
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

    fn settle_mode<T>(&mut self, name: &str, outcome: ModeOutcome<T>, mode: DisplayMode, status: &str) -> Option<T> {
        let failure_status = if outcome.still_showing(name, mode) {
            "Could not verify the display change."
        } else {
            "Display changes not applied."
        };
        let ModeOutcome { result, outputs } = outcome;
        let read_error = match outputs {
            Ok(outputs) => {
                self.async_state
                    .sync_value(DisplaysData::from_outputs(outputs, Some(name)));
                None
            }
            Err(error) => {
                if let Some(data) = self.async_state.value_mut() {
                    data.needs_refresh = true;
                    if result.is_ok()
                        && let Some(output) = data.outputs.iter_mut().find(|o| o.name == name)
                    {
                        (output.width, output.height, output.refresh) = (mode.width, mode.height, mode.refresh);
                    }
                }
                Some(error)
            }
        };
        match result {
            Ok(taken) => {
                self.async_state.busy = false;
                self.async_state.status = status.into();
                self.async_state.error = read_error.map(|error| error.message().to_owned());
                Some(taken)
            }
            Err(error) => {
                self.async_state.finish_mutation_err(error.message(), failure_status);
                None
            }
        }
    }

    fn arm_confirm(&mut self, mut confirm: PendingModeConfirm, now: Instant) -> u64 {
        confirm.until_next_tick(now);
        self.track_confirmation(confirm)
    }

    fn track_confirmation(&mut self, mut confirm: PendingModeConfirm) -> u64 {
        self.next_confirm_id = self.next_confirm_id.wrapping_add(1);
        confirm.id = self.next_confirm_id;
        self.mode_confirm = Some(confirm);
        self.next_confirm_id
    }

    fn finish_mode_apply(
        &mut self,
        request: ModeApplyRequest,
        outcome: ModeOutcome<(OutputTrial, Instant)>,
        now: Instant,
    ) -> Option<u64> {
        self.mode_apply_in_flight = false;
        let showing = outcome.still_showing(&request.output_name, request.applied);
        let Some((trial, deadline)) = self.settle_mode(&request.output_name, outcome, request.applied, "") else {
            self.revert_mode_on_arrival = false;
            return None;
        };
        self.revert_mode_on_arrival |= !showing || now >= deadline;
        Some(self.arm_confirm(
            PendingModeConfirm {
                id: 0,
                trial,
                previous: request.previous,
                applied: request.applied,
                applied_label: request.applied_label,
                deadline,
                seconds_left: 0,
            },
            now,
        ))
    }

    fn tick_mode_confirm(&mut self, id: u64, now: Instant) -> Option<Duration> {
        let confirm = self.mode_confirm.as_mut().filter(|c| c.id == id)?;
        if confirm.seconds_left == 0 {
            return Some(confirm.deadline.saturating_duration_since(now));
        }
        Some(confirm.until_next_tick(now))
    }

    fn begin_mode_decision(&mut self, decision: OutputDecision) -> Option<PendingModeConfirm> {
        let confirm = self.mode_confirm.as_ref()?;
        let status = match decision {
            OutputDecision::Keep if confirm.seconds_left == 0 => return None,
            OutputDecision::Keep => "Keeping…",
            OutputDecision::Revert => "Reverting…",
        };
        if !self.async_state.begin_mutation(status) {
            return None;
        }
        self.mode_confirm.take()
    }

    fn finish_mode_decision(
        &mut self,
        mut confirm: PendingModeConfirm,
        decision: OutputDecision,
        outcome: ModeOutcome<()>,
        now: Instant,
    ) -> Option<u64> {
        let (mode, status) = match decision {
            OutputDecision::Keep => (confirm.applied, "Display mode updated."),
            OutputDecision::Revert if outcome.still_showing(&confirm.trial.name, confirm.previous) => {
                (confirm.previous, "Display mode reverted.")
            }
            OutputDecision::Revert => (confirm.previous, "Display trial ended."),
        };
        let showing = outcome.still_showing(&confirm.trial.name, confirm.applied);
        if self.settle_mode(&confirm.trial.name, outcome, mode, status).is_some() || !showing {
            return None;
        }
        if decision == OutputDecision::Keep {
            return Some(self.arm_confirm(confirm, now));
        }
        let retry_at_deadline = now < confirm.deadline;
        confirm.seconds_left = 0;
        let id = self.track_confirmation(confirm);
        retry_at_deadline.then_some(id)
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

    pub(crate) fn has_pending_mode_confirm(&self) -> bool {
        self.state.mode_confirm.is_some()
    }

    /// Synchronously reverts any unconfirmed resolution/refresh change before closing.
    /// Returns `true` if no revert was needed or the revert succeeded, `false` if rollback failed.
    pub(crate) fn revert_pending_mode_sync(&mut self) -> bool {
        let Some(mut confirm) = self.state.mode_confirm.take() else {
            return true;
        };
        match self.fulcrum.decide_output(&confirm.trial, OutputDecision::Revert) {
            Ok(()) => true,
            Err(error) => {
                confirm.seconds_left = 0;
                self.state.mode_confirm = Some(confirm);
                self.state.async_state.error = Some(error.message().to_owned());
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
        let task = cx
            .background_executor()
            .spawn(async move { (req.apply(fulcrum.as_ref()), req.selected_name) });
        cx.spawn(async move |this, cx| {
            let (outcome, previous_name) = task.await;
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
        let Some(request) = self.state.begin_apply_mode(selected, mode) else {
            return;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        self.return_to_refresh_rate = same_resolution(request.previous, mode);
        let clock = cx.background_executor().clone();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = fulcrum
                .trial_output(&request.output_name, mode)
                .map(|(trial, remaining)| (trial, clock.now() + remaining));
            let outputs = fulcrum.fetch_outputs();
            (request, ModeOutcome { result, outputs })
        });
        cx.spawn(async move |this, cx| {
            let (request, outcome) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.displays;
                if let Some(id) = page
                    .state
                    .finish_mode_apply(request, outcome, cx.background_executor().now())
                {
                    if page.state.take_revert_on_arrival() {
                        page.revert_mode(cx);
                    } else {
                        page.focus_revert_pending = true;
                        this.navigation.reveal = true;
                        this.navigation.browsing = false;
                        page.start_mode_countdown(id, cx);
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
                let delay = this.update(cx, |this, cx| {
                    let page = &mut this.pages.displays;
                    let delay = page.state.tick_mode_confirm(id, cx.background_executor().now())?;
                    if delay.is_zero() {
                        page.revert_mode(cx);
                        return None;
                    }
                    cx.notify();
                    Some(delay)
                });
                let Ok(Some(delay)) = delay else {
                    break;
                };
                cx.background_executor().timer(delay).await;
            }
        })
        .detach();
    }

    fn keep_mode(&mut self, cx: &mut Context<Settings>) {
        self.decide_mode(OutputDecision::Keep, cx);
    }

    fn revert_mode(&mut self, cx: &mut Context<Settings>) {
        self.decide_mode(OutputDecision::Revert, cx);
    }

    fn decide_mode(&mut self, decision: OutputDecision, cx: &mut Context<Settings>) {
        let Some(confirm) = self.state.begin_mode_decision(decision) else {
            return;
        };
        self.focus_revert_pending = false;
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = fulcrum.decide_output(&confirm.trial, decision);
            let outputs = fulcrum.fetch_outputs();
            (confirm, ModeOutcome { result, outputs })
        });
        cx.spawn(async move |this, cx| {
            let (confirm, outcome) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.displays;
                let retry = page
                    .state
                    .finish_mode_decision(confirm, decision, outcome, cx.background_executor().now());
                if page.state.mode_confirm.is_some() {
                    page.focus_revert_pending = true;
                    this.navigation.reveal = true;
                }
                if let Some(id) = retry {
                    let can_keep = this.page == PageId::Displays
                        && page
                            .state
                            .mode_confirm
                            .as_ref()
                            .is_some_and(|confirm| confirm.seconds_left > 0);
                    if decision == OutputDecision::Keep && !can_keep {
                        page.revert_mode(cx);
                    } else {
                        page.start_mode_countdown(id, cx);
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
                    enabled: enabled
                        && self
                            .state
                            .mode_confirm
                            .as_ref()
                            .is_some_and(|confirm| confirm.seconds_left > 0),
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
                .and_then(|data| data.outputs.iter().find(|output| output.name == confirm.trial.name))
                .map_or_else(|| confirm.trial.name.clone(), monitor_label)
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
    let live = match fulcrum.fetch_outputs() {
        Ok(live) => live,
        Err(error) => {
            return ApplyOutcome {
                live: cached_live.to_vec(),
                attempted: Vec::new(),
                result: Err(ApplyFailure::Unread { error }),
            };
        }
    };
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
        .line_height(p.interface.line(if Layout::single_line_controls(window) {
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
    let width =
        (f32::from(window.viewport_size().width) - layout.sidebar(p.text_size()) - 2. * layout.inset(window)).max(1.);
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
                        .when(px(rect.width) >= p.grow(20.) && px(rect.height) >= p.grow(20.), |d| {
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
        let outcome = req.apply(&fake);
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

        let req = state.begin_apply_scale(0, 132).unwrap();
        let outcome = req.apply(&fake);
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

    fn applied_output() -> OutputInfo {
        OutputInfo {
            width: 1280,
            height: 720,
            ..output("DP-1", 120)
        }
    }

    fn applying_mode() -> (DisplaysState, ModeApplyRequest) {
        let mut state = loaded(&FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), at(output("HDMI-1", 120), 1920)])),
            refuses: None,
        });
        let request = state
            .begin_apply_mode(0, OutputDraft::from_output(&applied_output()).mode())
            .unwrap();
        (state, request)
    }

    fn trial() -> OutputTrial {
        OutputTrial {
            name: "DP-1".into(),
            deadline_ns: 15_000_000_000,
        }
    }

    #[test]
    fn the_compositors_deadline_includes_reread_time_and_skipped_ticks() {
        let (mut state, request) = applying_mode();
        let now = Instant::now();
        let deadline = now + Duration::from_secs(15);
        let id = state
            .finish_mode_apply(
                request,
                ModeOutcome {
                    result: Ok((trial(), deadline)),
                    outputs: Ok(vec![applied_output(), at(output("HDMI-1", 120), 1280)]),
                },
                now + Duration::from_millis(2500),
            )
            .unwrap();
        assert_eq!(state.mode_confirm.as_ref().unwrap().seconds_left, 13);
        assert_eq!(state.compact_notice(), Some("Keep mode?"));
        assert!(state.begin_refresh().is_none());
        assert!(state.begin_apply_scale(0, 144).is_none());
        assert!(state.begin_apply_position(RelativeSide::Below).is_none());
        state.select_display(1);
        assert_eq!(state.async_state.value().unwrap().selected, 0);
        let delay = state.tick_mode_confirm(id, now + Duration::from_millis(12_250));
        assert_eq!(delay, Some(Duration::from_millis(750)));
        assert_eq!(state.mode_confirm.as_ref().unwrap().seconds_left, 3);
        assert_eq!(state.tick_mode_confirm(id, deadline), Some(Duration::ZERO));
        assert!(state.begin_mode_decision(OutputDecision::Keep).is_none());
        let confirm = state.begin_mode_decision(OutputDecision::Revert).unwrap();
        assert_eq!(confirm.trial, trial());
        state.finish_mode_decision(
            confirm,
            OutputDecision::Revert,
            ModeOutcome {
                result: Ok(()),
                outputs: Ok(vec![output("DP-1", 120)]),
            },
            deadline,
        );
        assert!(state.mode_confirm.is_none());
        assert_eq!(state.async_state.value().unwrap().outputs[0].width, 1920);
        assert_eq!(state.footer_status(), "Display mode reverted.");
    }

    #[test]
    fn keep_retries_use_the_original_deadline_and_ignore_stale_ticks() {
        let (mut state, request) = applying_mode();
        let now = Instant::now();
        let deadline = now + Duration::from_secs(15);
        let id = state
            .finish_mode_apply(
                request,
                ModeOutcome {
                    result: Ok((trial(), deadline)),
                    outputs: Ok(vec![applied_output()]),
                },
                now,
            )
            .unwrap();
        let confirm = state.begin_mode_decision(OutputDecision::Keep).unwrap();
        let retry_at = now + Duration::from_secs(8);
        let retry = state
            .finish_mode_decision(
                confirm,
                OutputDecision::Keep,
                ModeOutcome {
                    result: Err(DisplayError::Failed("save refused".into())),
                    outputs: Ok(vec![applied_output()]),
                },
                retry_at,
            )
            .unwrap();
        assert_eq!(state.tick_mode_confirm(id, retry_at), None);
        assert_eq!(state.mode_confirm.as_ref().unwrap().seconds_left, 7);
        assert_eq!(state.async_state.error(), Some("save refused"));
        let confirm = state.begin_mode_decision(OutputDecision::Keep).unwrap();
        assert_eq!(confirm.trial, trial());
        state.finish_mode_decision(
            confirm,
            OutputDecision::Keep,
            ModeOutcome {
                result: Ok(()),
                outputs: Ok(vec![applied_output()]),
            },
            retry_at,
        );
        assert_eq!(state.tick_mode_confirm(retry, deadline), None);
        assert!(state.mode_confirm.is_none());
        assert_eq!(state.footer_status(), "Display mode updated.");
    }

    #[test]
    fn a_lost_keep_reply_at_expiry_disables_keep_and_a_stale_revert_cannot_claim_it_restored_a_mode() {
        let (mut state, request) = applying_mode();
        let now = Instant::now();
        let deadline = now + Duration::from_secs(15);
        state
            .finish_mode_apply(
                request,
                ModeOutcome {
                    result: Ok((trial(), deadline)),
                    outputs: Ok(vec![applied_output()]),
                },
                now,
            )
            .unwrap();
        let confirm = state.begin_mode_decision(OutputDecision::Keep).unwrap();
        let retry = state.finish_mode_decision(
            confirm,
            OutputDecision::Keep,
            ModeOutcome {
                result: Err(DisplayError::Failed("reply unavailable".into())),
                outputs: Ok(vec![applied_output()]),
            },
            deadline,
        );
        assert!(retry.is_some());
        assert!(state.begin_mode_decision(OutputDecision::Keep).is_none());
        let confirm = state.begin_mode_decision(OutputDecision::Revert).unwrap();
        state.finish_mode_decision(
            confirm,
            OutputDecision::Revert,
            ModeOutcome {
                result: Ok(()),
                outputs: Ok(vec![applied_output()]),
            },
            deadline,
        );
        assert_eq!(state.footer_status(), "Display trial ended.");
        assert_eq!(state.async_state.value().unwrap().outputs[0].width, 1280);
        assert!(state.mode_confirm.is_none());
    }

    #[test]
    fn an_acknowledged_trial_survives_a_failed_reread_and_a_failed_revert_can_be_retried() {
        let (mut state, request) = applying_mode();
        let now = Instant::now();
        let id = state
            .finish_mode_apply(
                request,
                ModeOutcome {
                    result: Ok((trial(), now + Duration::from_secs(15))),
                    outputs: Err(DisplayError::Failed("reread timed out".into())),
                },
                now,
            )
            .unwrap();
        assert_eq!(state.async_state.value().unwrap().outputs[0].width, 1280);
        assert!(state.async_state.value().unwrap().needs_refresh);
        let confirm = state.begin_mode_decision(OutputDecision::Revert).unwrap();
        let refused = || ModeOutcome {
            result: Err(DisplayError::Failed("revert refused".into())),
            outputs: Err(DisplayError::Failed("reread timed out".into())),
        };
        let retry = state
            .finish_mode_decision(confirm, OutputDecision::Revert, refused(), now)
            .unwrap();
        assert_eq!(state.compact_notice(), Some("Revert failed"));
        assert_eq!(state.tick_mode_confirm(id, now), None);
        let deadline = now + Duration::from_secs(15);
        assert_eq!(state.tick_mode_confirm(retry, now), Some(Duration::from_secs(15)));
        assert_eq!(state.tick_mode_confirm(retry, deadline), Some(Duration::ZERO));
        assert!(state.begin_mode_decision(OutputDecision::Keep).is_none());
        let confirm = state.begin_mode_decision(OutputDecision::Revert).unwrap();
        assert_eq!(
            state.finish_mode_decision(confirm, OutputDecision::Revert, refused(), deadline),
            None
        );
        assert_eq!(
            state.begin_mode_decision(OutputDecision::Revert).unwrap().trial,
            trial()
        );
    }

    #[test]
    fn a_refused_or_unacknowledged_trial_never_invents_a_deadline() {
        let unverified = "Could not verify the display change.";
        for (outputs, status) in [
            (Ok(vec![output("DP-1", 120)]), "Display changes not applied."),
            (Ok(vec![applied_output()]), unverified),
            (Err(DisplayError::Failed("reread timed out".into())), unverified),
        ] {
            let (mut state, request) = applying_mode();
            state.mark_revert_on_arrival();
            let result = state.finish_mode_apply(
                request,
                ModeOutcome {
                    result: Err(DisplayError::Failed("reply unavailable".into())),
                    outputs,
                },
                Instant::now(),
            );
            assert_eq!(result, None);
            assert!(state.mode_confirm.is_none());
            assert!(!state.take_revert_on_arrival());
            assert_eq!(state.async_state.error(), Some("reply unavailable"));
            assert_eq!(state.footer_status(), status);
            assert!(state.begin_refresh().is_some());
        }
    }

    #[test]
    fn expired_or_disconnected_trials_are_reverted_on_arrival() {
        let now = Instant::now();
        for (deadline, outputs) in [(now, vec![applied_output()]), (now + Duration::from_secs(15), vec![])] {
            let (mut state, request) = applying_mode();
            state
                .finish_mode_apply(
                    request,
                    ModeOutcome {
                        result: Ok((trial(), deadline)),
                        outputs: Ok(outputs),
                    },
                    now,
                )
                .unwrap();
            assert!(state.take_revert_on_arrival());
            assert_eq!(
                state.begin_mode_decision(OutputDecision::Revert).unwrap().trial,
                trial()
            );
        }
    }

    struct FullRow(Vec<OutputInfo>);

    impl FulcrumControl for FullRow {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            Ok(self.0.clone())
        }

        fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
            crate::fulcrum::SocketFulcrumControl::at("/nonexistent/displays").apply_outputs(live, drafts)
        }
    }

    #[test]
    fn a_position_already_taken_by_a_third_screen_is_refused_by_name_and_the_page_keeps_the_layout() {
        let row = [
            output("DP-1", 120),
            at(output("DP-2", 120), 1920),
            at(output("DP-3", 120), 3840),
        ];
        let fulcrum = FullRow(row.to_vec());
        let mut state = DisplaysState::new();
        state.finish_refresh(fulcrum.fetch_outputs(), Some("DP-3"));
        let request = state.begin_apply_position(RelativeSide::Right).unwrap();
        let outcome = run_apply_with_fresh_outputs(&fulcrum, &request.cached_live, |live| {
            let mut drafts: Vec<_> = live.iter().map(OutputDraft::from_output).collect();
            arrange_relative(&mut drafts, 2, request.side);
            Some(drafts)
        });
        let refused = state.finish_immediate_apply(
            outcome.result,
            Some(&outcome.live),
            &outcome.attempted,
            request.selected_name.as_deref(),
            "",
        );
        assert_eq!(refused, Err("DP-3 would overlap DP-2.".into()));
        assert_eq!(state.footer_status(), "Display changes not applied.");
        assert_eq!(state.async_state.value().unwrap().outputs, row);
    }

    struct UnreadThenWritable;

    impl FulcrumControl for UnreadThenWritable {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            Err(DisplayError::Failed("read timed out".into()))
        }

        fn apply_outputs(&self, _: &[OutputInfo], _: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
            panic!("a change was sent for displays that were not read")
        }
    }

    #[test]
    fn a_change_is_not_sent_when_the_displays_cannot_be_read_first() {
        let shown = vec![output("DP-1", 120), at(output("DP-2", 120), 1920)];
        for position in [true, false] {
            let mut state = DisplaysState::new();
            state.finish_refresh(Ok(shown.clone()), Some("DP-2"));
            let outcome = if position {
                let request = state.begin_apply_position(RelativeSide::Below).unwrap();
                run_apply_with_fresh_outputs(&UnreadThenWritable, &request.cached_live, |_| unreachable!())
            } else {
                state.begin_apply_scale(1, 180).unwrap().apply(&UnreadThenWritable)
            };
            let result = state.finish_immediate_apply(
                outcome.result,
                Some(&outcome.live),
                &outcome.attempted,
                Some("DP-2"),
                "",
            );
            assert_eq!(result, Err("read timed out".into()));
            assert_eq!(state.footer_status(), "Display changes not applied.");
            let data = state.async_state.value().unwrap();
            assert_eq!(data.outputs, shown);
            assert!(data.needs_refresh);
        }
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
