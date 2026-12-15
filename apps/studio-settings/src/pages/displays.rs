// SPDX-License-Identifier: MIT
//! Displays page: resolution, refresh rate, scale, and multi-monitor layout via Fulcrum.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::displays::{
    DisplayError, PartialApply, RelativeSide, SCALES, arrange_relative, dedup_sorted_modes, format_refresh,
    format_scale, logical_size, project_diagram,
};
use crate::fulcrum::FulcrumControl;
use crate::pages::common::{message_card, page_header, toggled, unavailable_card};
use crate::pages::{FooterMode, SettingsPage};
use crate::theme::Palette;
use crowbar_actions::displays::{DisplayMode, OutputDraft, OutputInfo};
use crowbar_ui::{
    FONT_MONO, TEXT_SECTION, TEXT_SELECTION_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, action_chip, badge, card,
};
use gpui::{Context, Div, FontWeight, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplaysData {
    pub(crate) outputs: Vec<OutputInfo>,
    pub(crate) drafts: Vec<OutputDraft>,
    pub(crate) selected: usize,
    needs_refresh: bool,
}

impl DisplaysData {
    pub(crate) fn from_outputs(outputs: Vec<OutputInfo>, previous_name: Option<&str>) -> Self {
        let selected = previous_name
            .and_then(|name| outputs.iter().position(|o| o.name == name))
            .unwrap_or(0);
        let drafts = outputs.iter().map(OutputDraft::from_output).collect();
        Self {
            outputs,
            drafts,
            selected,
            needs_refresh: false,
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.outputs.len() == self.drafts.len()
            && self
                .outputs
                .iter()
                .zip(&self.drafts)
                .any(|(live, draft)| !draft.matches_output(live))
    }

    pub(crate) fn selected_name(&self) -> Option<String> {
        self.outputs.get(self.selected).map(|o| o.name.clone())
    }

    fn edit_of(&self, output: &OutputInfo) -> Option<(&OutputInfo, &OutputDraft)> {
        self.outputs.iter().zip(&self.drafts).find(|(before, draft)| {
            before.name == output.name && before.identity == output.identity && !draft.matches_output(before)
        })
    }

    fn settle_after_failed_apply(
        &mut self,
        applied: &[String],
        outputs: Vec<OutputInfo>,
        previous_name: Option<&str>,
    ) -> String {
        let mut took = applied.to_vec();
        let mut pending = Vec::new();
        let drafts = outputs
            .iter()
            .map(|output| match self.edit_of(output) {
                Some((before, draft)) if !applied.contains(&output.name) => {
                    let kept = draft.carried_onto(before, output);
                    if kept.matches_output(output) {
                        took.push(output.name.clone());
                    } else {
                        pending.push(output.name.clone());
                    }
                    kept
                }
                _ => OutputDraft::from_output(output),
            })
            .collect();
        let gone: Vec<String> = self
            .outputs
            .iter()
            .zip(&self.drafts)
            .filter(|(before, draft)| {
                !draft.matches_output(before)
                    && !applied.contains(&before.name)
                    && !outputs
                        .iter()
                        .any(|o| o.name == before.name && o.identity == before.identity)
            })
            .map(|(before, _)| before.name.clone())
            .collect();
        let mut settled = Self::from_outputs(outputs, previous_name);
        settled.drafts = drafts;
        *self = settled;
        if took.is_empty() && gone.is_empty() {
            return "Display changes not applied.".into();
        }
        let mut said = Vec::new();
        if !took.is_empty() {
            said.push(format!("Applied to {}.", took.join(", ")));
        }
        if !pending.is_empty() {
            said.push(format!("Not applied to {}.", pending.join(", ")));
        }
        if !gone.is_empty() {
            said.push(format!("No longer connected: {}.", gone.join(", ")));
        }
        said.join(" ")
    }

    fn settle_after_unread_apply(&mut self, applied: &[String]) -> String {
        self.needs_refresh = true;
        if applied.is_empty() {
            return "Display settings applied, but the displays could not be read again.".into();
        }
        self.keep_acknowledged(applied);
        format!(
            "Applied to {}, but the displays could not be read again.",
            applied.join(", ")
        )
    }

    fn settle_after_unread_failure(&mut self, applied: &[String], error: &DisplayError) -> String {
        self.needs_refresh = true;
        if !applied.is_empty() {
            self.keep_acknowledged(applied);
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

    fn keep_acknowledged(&mut self, applied: &[String]) {
        for (output, draft) in self.outputs.iter_mut().zip(&self.drafts) {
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
}

impl DisplaysState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.async_state.value().is_some_and(DisplaysData::dirty)
    }

    pub(crate) fn can_apply(&self) -> bool {
        self.dirty() && !self.async_state.is_in_flight()
    }

    pub(crate) fn begin_refresh(&mut self) -> Option<Option<String>> {
        if !self.async_state.begin_refresh() {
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
        if let Some(data) = self.async_state.value_mut()
            && index < data.outputs.len()
        {
            data.selected = index;
        }
    }

    pub(crate) fn set_scale(&mut self, selected: usize, scale: i32) -> bool {
        if self.async_state.is_in_flight() {
            return false;
        }
        let Some(data) = self.async_state.value_mut() else {
            return false;
        };
        if let Some(draft) = data.drafts.get_mut(selected) {
            draft.scale = scale;
            self.draft_feedback("");
            return true;
        }
        false
    }

    pub(crate) fn set_mode(&mut self, selected: usize, mode: DisplayMode) -> bool {
        if self.async_state.is_in_flight() {
            return false;
        }
        let Some(data) = self.async_state.value_mut() else {
            return false;
        };
        if let Some(draft) = data.drafts.get_mut(selected) {
            draft.width = mode.width;
            draft.height = mode.height;
            draft.refresh = mode.refresh;
            self.draft_feedback("");
            return true;
        }
        false
    }

    pub(crate) fn arrange_selected(&mut self, side: RelativeSide) -> bool {
        if self.async_state.is_in_flight() {
            return false;
        }
        let Some(data) = self.async_state.value_mut() else {
            return false;
        };
        if data.drafts.len() < 2 {
            return false;
        }
        let idx = data.selected.min(data.drafts.len().saturating_sub(1));
        arrange_relative(&mut data.drafts, idx, side);
        self.draft_feedback("");
        true
    }

    pub(crate) fn begin_apply(&mut self) -> Option<(Vec<OutputInfo>, Vec<OutputDraft>, Option<String>)> {
        if !self.dirty() || !self.async_state.begin_mutation("Applying…") {
            return None;
        }
        let data = self.async_state.value()?;
        Some((data.outputs.clone(), data.drafts.clone(), data.selected_name()))
    }

    pub(crate) fn finish_apply(
        &mut self,
        result: Result<(Vec<String>, Vec<OutputInfo>), ApplyFailure>,
        previous_name: Option<&str>,
    ) -> Result<Vec<String>, String> {
        match result {
            Ok((applied, refreshed)) => {
                self.async_state.finish_mutation_ok(
                    DisplaysData::from_outputs(refreshed, previous_name),
                    "Display settings applied.",
                );
                Ok(applied)
            }
            Err(failure) => {
                let data = self.async_state.value_mut();
                let (error, status) = match (failure, data) {
                    (
                        ApplyFailure::Apply {
                            applied,
                            error,
                            outputs: Some(outputs),
                        },
                        Some(data),
                    ) => {
                        let status = data.settle_after_failed_apply(&applied, outputs, previous_name);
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
                        let status = data.settle_after_unread_failure(&applied, &error);
                        (error, status)
                    }
                    (ApplyFailure::Reread { applied, error }, Some(data)) => {
                        let status = data.settle_after_unread_apply(&applied);
                        (error, status)
                    }
                    (ApplyFailure::Apply { error, .. } | ApplyFailure::Reread { error, .. }, _) => (
                        error,
                        "Could not read the displays again to tell which changes took.".into(),
                    ),
                };
                let msg = error.message().to_string();
                self.async_state.finish_mutation_err(msg.clone(), status);
                Err(msg)
            }
        }
    }

    pub(crate) fn undo(&mut self) -> bool {
        if self.async_state.is_in_flight() || !self.dirty() {
            return false;
        }
        if let Some(data) = self.async_state.value_mut() {
            data.drafts = data.outputs.iter().map(OutputDraft::from_output).collect();
        }
        self.draft_feedback("Display changes reset.");
        true
    }

    fn draft_feedback(&mut self, status: &str) {
        self.async_state.status.clear();
        if !self.async_state.value().is_some_and(|data| data.needs_refresh) {
            self.async_state.status.push_str(status);
            self.async_state.error = None;
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        let state = &self.async_state;
        if state.is_in_flight() || state.error().is_some() || !state.status.is_empty() {
            return None;
        }
        let data = state.value()?;
        Some(if data.dirty() { "Not applied" } else { "Up to date" })
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Reading displays…".into()
        } else if self.async_state.error().is_some() {
            "Could not read display settings.".into()
        } else if self.async_state.unavailable().is_some() {
            "Display controls unavailable".into()
        } else if self.dirty() {
            "Pending display changes · not applied".into()
        } else {
            "Display settings up to date".into()
        }
    }
}

pub(crate) struct DisplaysPage {
    pub(crate) state: DisplaysState,
    fulcrum: Arc<dyn FulcrumControl>,
}

impl DisplaysPage {
    pub(crate) fn new(fulcrum: Arc<dyn FulcrumControl>) -> Self {
        Self {
            state: DisplaysState::new(),
            fulcrum,
        }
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
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        let Some(previous_name) = self.state.begin_refresh() else {
            return false;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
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

    fn dirty(&self) -> bool {
        self.state.dirty()
    }

    fn save(&mut self, cx: &mut Context<Settings>) -> bool {
        let Some((live, drafts, previous_name)) = self.state.begin_apply() else {
            return false;
        };
        let fulcrum = Arc::clone(&self.fulcrum);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { run_apply_outputs(fulcrum.as_ref(), &live, &drafts) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.displays.state.finish_apply(result, previous_name.as_deref()) {
                    Ok(applied) => {
                        this.close_guard.keep_editing();
                        log::info!("STUDIO event=display-applied outputs={}", applied.join(","));
                    }
                    Err(msg) => {
                        log::warn!("STUDIO event=display-apply-failed {msg}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn undo(&mut self, cx: &mut Context<Settings>) -> bool {
        if self.state.undo() {
            log::info!("STUDIO event=display-undo");
            cx.notify();
            true
        } else {
            false
        }
    }

    fn footer_mode(&self) -> FooterMode {
        if self.dirty() || self.blocks_close() {
            FooterMode::SaveUndo
        } else {
            FooterMode::Refresh
        }
    }

    fn primary_label(&self) -> &'static str {
        if self.state.async_state.busy {
            "Applying…"
        } else {
            "Apply changes"
        }
    }

    fn can_primary(&self) -> bool {
        self.state.can_apply()
    }

    fn can_refresh(&self) -> bool {
        !self.dirty() && self.state.async_state.can_refresh()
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
        let in_flight = self.state.async_state.is_in_flight();
        let mut page = div().flex().flex_col().gap_4().children(page_header(
            "Displays",
            "Resolution, scale, and layout for connected monitors.",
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

        let selected = data.selected.min(data.outputs.len() - 1);
        let stage_w = 540.0f32;
        let stage_h = 114.0f32;
        let rects = project_diagram(&data.drafts, stage_w, stage_h, 10.0);

        let mut stage = div().w(px(stage_w)).h(px(stage_h)).relative();
        for (i, ((output, draft), rect)) in data.outputs.iter().zip(&data.drafts).zip(rects).enumerate() {
            let is_selected = i == selected;
            let (lw, lh) = logical_size(draft.width, draft.height, draft.scale);
            let modified = !draft.matches_output(output);
            stage = stage.child(
                div()
                    .id(("display-node", i))
                    .role(Role::RadioButton)
                    .aria_label(format!("Display {}", output.name))
                    .aria_toggled(toggled(is_selected))
                    .absolute()
                    .left(px(rect.x))
                    .top(px(rect.y))
                    .w(px(rect.width))
                    .h(px(rect.height))
                    .rounded(px(8.))
                    .border_2()
                    .border_color(rgb(if is_selected { p.focus } else { p.line }))
                    .bg(rgb(p.canvas))
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if is_selected { p.text } else { p.muted }))
                            .child(output.name.clone()),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(TEXT_SELECTION_LABEL))
                            .text_color(rgb(p.muted))
                            .child(format!("{lw}×{lh}")),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(TEXT_SELECTION_LABEL))
                            .text_color(rgb(if modified { p.accent } else { p.muted }))
                            .child(format_scale(draft.scale)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pages.displays.state.select_display(i);
                        cx.notify();
                    })),
            );
        }

        let mut arrangement = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Arrangement"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(p.muted))
                            .max_w_full()
                            .debug_selector(|| "Display count".into())
                            .child(if data.outputs.len() == 1 {
                                "1 display connected".to_string()
                            } else {
                                format!(
                                    "{} displays connected · click a display to configure",
                                    data.outputs.len()
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(126.))
                    .rounded(px(12.))
                    .bg(rgb(p.surface))
                    .border_1()
                    .border_color(rgb(p.line))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(stage),
            );

        if data.outputs.len() >= 2 {
            let anchor_idx = if selected == 0 { 1 } else { 0 };
            let anchor_name = data.outputs[anchor_idx].name.clone();
            let selected_name = data.outputs[selected].name.clone();
            arrangement = arrangement.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .child(format!("Place {selected_name} relative to {anchor_name}")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .children(RelativeSide::ALL.into_iter().enumerate().map(|(si, side)| {
                                let phrase = match side {
                                    RelativeSide::Left => "left of",
                                    RelativeSide::Right => "right of",
                                    RelativeSide::Above => "above",
                                    RelativeSide::Below => "below",
                                };
                                div()
                                    .id(("display-side", si))
                                    .role(Role::Button)
                                    .aria_label(format!("Place {selected_name} {phrase} {anchor_name}"))
                                    .aria_disabled(in_flight)
                                    .h(px(30.))
                                    .px_3()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(p.line))
                                    .bg(rgb(p.surface))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.text))
                                    .when(in_flight, |d| d.opacity(0.45))
                                    .when(!in_flight, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
                                    .child(side.label())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if this.pages.displays.state.arrange_selected(side) {
                                            if this.close_guard.confirming_close {
                                                this.dismiss_close_confirmation(window, cx);
                                            } else {
                                                cx.notify();
                                            }
                                        }
                                    }))
                            })),
                    ),
            );
        }

        page = page.child(arrangement);

        let output = &data.outputs[selected];
        let draft = &data.drafts[selected];
        let (lw, lh) = logical_size(draft.width, draft.height, draft.scale);
        let modified = !draft.matches_output(output);
        let identity_text = if output.identity.trim().is_empty() {
            "Connected display".to_string()
        } else {
            output.identity.clone()
        };

        page = page.child(
            card(p)
                .px_4()
                .py_3()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_size(px(TEXT_SECTION))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(output.name.clone()),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(TEXT_TECHNICAL))
                                        .text_color(rgb(p.muted))
                                        .child(identity_text),
                                ),
                        )
                        .child(badge(if modified { "Pending" } else { "Active" }, p, modified)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_4()
                        .font_family(FONT_MONO)
                        .text_size(px(TEXT_TECHNICAL))
                        .text_color(rgb(p.text))
                        .child(format!(
                            "Mode: {}×{} @ {}",
                            draft.width,
                            draft.height,
                            format_refresh(draft.refresh)
                        ))
                        .child(format!("Logical: {lw}×{lh}"))
                        .child(format!("Position: ({}, {})", draft.x, draft.y)),
                ),
        );

        let current_scale = draft.scale;
        page = page.child(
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
                                .text_size(px(TEXT_SECTION))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Scale"),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(p.muted))
                                .child("Interface size in 25% steps"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(SCALES.into_iter().enumerate().map(|(si, scale)| {
                            let is_active = current_scale == scale;
                            action_chip(("display-scale", si), format_scale(scale), p, is_active)
                                .role(Role::RadioButton)
                                .aria_label(format!("Scale {}", format_scale(scale)))
                                .aria_toggled(toggled(is_active))
                                .aria_disabled(in_flight)
                                .when(in_flight, |d| d.opacity(0.45))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if this.pages.displays.state.set_scale(selected, scale) {
                                        if this.close_guard.confirming_close {
                                            this.dismiss_close_confirmation(window, cx);
                                        } else {
                                            cx.notify();
                                        }
                                    }
                                }))
                        })),
                ),
        );

        let current_mode = draft.mode();
        let live_mode = DisplayMode {
            width: output.width,
            height: output.height,
            refresh: output.refresh,
        };
        let modes = dedup_sorted_modes(&output.modes, current_mode);
        let mut mode_list = div()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.surface))
            .overflow_hidden()
            .flex()
            .flex_col();

        for (mi, mode) in modes.into_iter().enumerate() {
            let is_selected = mode == current_mode;
            let is_live = mode == live_mode;
            mode_list = mode_list.child(
                div()
                    .id(("display-mode", mi))
                    .role(Role::RadioButton)
                    .aria_label(format!(
                        "{} × {} @ {}",
                        mode.width,
                        mode.height,
                        format_refresh(mode.refresh)
                    ))
                    .aria_toggled(toggled(is_selected))
                    .aria_disabled(in_flight)
                    .px_4()
                    .py_3()
                    .when(mi > 0, |d| d.border_t_1().border_color(rgb(p.line)))
                    .when(is_selected, |d| d.bg(rgb(p.canvas)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .when(in_flight, |d| d.opacity(0.45))
                    .when(!in_flight, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(if is_selected {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::SEMIBOLD
                                    })
                                    .child(format!("{} × {}", mode.width, mode.height)),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(TEXT_SUPPORTING))
                                    .text_color(rgb(p.muted))
                                    .child(format_refresh(mode.refresh)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(is_selected, |d| {
                                d.child(div().size(px(7.)).rounded_full().bg(rgb(p.accent)))
                            })
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if is_selected { p.text } else { p.muted }))
                                    .child(if is_selected {
                                        "Selected"
                                    } else if is_live {
                                        "Current"
                                    } else {
                                        ""
                                    }),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.pages.displays.state.set_mode(selected, mode) {
                            if this.close_guard.confirming_close {
                                this.dismiss_close_confirmation(window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                    })),
            );
        }

        page.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Resolution & refresh rate"),
                )
                .child(mode_list),
        )
        .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(
            "Applied display settings take effect immediately and are remembered for this monitor across sessions.",
        ))
    }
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
            modes: vec![],
        }
    }

    #[test]
    fn displays_state_tracks_dirty_preserves_selection_and_handles_apply_errors() {
        let fake = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), output("HDMI-1", 120)])),
            refuses: None,
        };
        let mut state = DisplaysState::new();
        let prev = state.begin_refresh().unwrap();
        assert!(state.async_state.is_initial_loading());
        state.finish_refresh(fake.fetch_outputs(), prev.as_deref());
        assert!(!state.dirty());
        assert_eq!(state.footer_status(), "Display settings up to date");

        state.select_display(1);
        assert!(state.set_scale(1, 150));
        assert!(state.dirty());
        assert!(state.can_apply());
        assert_eq!(state.footer_status(), "Pending display changes · not applied");

        let (live, drafts, sel_name) = state.begin_apply().unwrap();
        assert_eq!(sel_name.as_deref(), Some("HDMI-1"));
        assert!(!state.set_scale(1, 180), "edits locked while applying");

        let res = run_apply_outputs(&fake, &live, &drafts);
        assert_eq!(
            state.finish_apply(res, sel_name.as_deref()),
            Ok(vec!["HDMI-1".to_string()])
        );
        assert!(!state.dirty());
        assert_eq!(state.async_state.value().unwrap().selected, 1);
        assert_eq!(state.footer_status(), "Display settings applied.");

        let prev = state.begin_refresh().unwrap();
        assert!(!state.set_scale(1, 180), "scale edit locked during refresh");
        assert!(
            !state.set_mode(
                1,
                DisplayMode {
                    width: 1280,
                    height: 720,
                    refresh: 60000,
                }
            ),
            "mode edit locked during refresh"
        );
        assert!(
            !state.arrange_selected(RelativeSide::Left),
            "arrangement edit locked during refresh"
        );
        assert!(!state.undo(), "undo locked during refresh");
        assert!(state.begin_apply().is_none(), "apply locked during refresh");
        state.finish_refresh(fake.fetch_outputs(), prev.as_deref());

        let failing = FakeFulcrum {
            outputs: Mutex::new(fake.fetch_outputs()),
            refuses: Some("HDMI-1"),
        };
        assert!(state.set_scale(1, 240));
        let (live, drafts, sel_name) = state.begin_apply().unwrap();
        let err = run_apply_outputs(&failing, &live, &drafts);
        assert!(state.finish_apply(err, sel_name.as_deref()).is_err());
        assert_eq!(state.async_state.error(), Some("mode rejected"));
        assert!(state.undo());
        assert!(!state.dirty());
        assert_eq!(state.async_state.error(), None);
        assert!(!state.undo(), "undo on clean displays must be a no-op");
    }

    fn loaded(fulcrum: &FakeFulcrum) -> DisplaysState {
        let mut state = DisplaysState::new();
        let prev = state.begin_refresh().unwrap();
        state.finish_refresh(fulcrum.fetch_outputs(), prev.as_deref());
        state
    }

    #[test]
    fn a_failed_apply_says_which_displays_took_and_keeps_the_rest_pending() {
        let fulcrum = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), output("HDMI-1", 120)])),
            refuses: Some("HDMI-1"),
        };
        let mut state = loaded(&fulcrum);
        assert!(state.set_scale(0, 150));
        assert!(state.set_scale(1, 180));

        let (live, drafts, sel_name) = state.begin_apply().unwrap();
        let result = run_apply_outputs(&fulcrum, &live, &drafts);
        assert_eq!(
            state.finish_apply(result, sel_name.as_deref()),
            Err("mode rejected".to_string())
        );

        assert_eq!(state.footer_status(), "Applied to DP-1. Not applied to HDMI-1.");
        assert_eq!(state.async_state.error(), Some("mode rejected"));
        let data = state.async_state.value().unwrap();
        assert_eq!(data.outputs[0].scale, 150);
        assert_eq!(data.outputs[1].scale, 120);
        assert_eq!(data.drafts[1].scale, 180);
        assert!(state.dirty());

        assert!(state.undo());
        assert!(!state.dirty());
        assert_eq!(state.async_state.value().unwrap().outputs[0].scale, 150);
    }

    #[test]
    fn a_failed_apply_that_cannot_read_the_displays_again_does_not_claim_nothing_took() {
        let fulcrum = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), output("HDMI-1", 120)])),
            refuses: Some("HDMI-1"),
        };
        let mut state = loaded(&fulcrum);
        assert!(state.set_scale(0, 150));
        assert!(state.set_scale(1, 180));
        let (live, drafts, sel_name) = state.begin_apply().unwrap();
        *fulcrum.outputs.lock().unwrap() = Err(DisplayError::Unavailable("gone".into()));

        let result = run_apply_outputs(&fulcrum, &live, &drafts);
        assert!(state.finish_apply(result, sel_name.as_deref()).is_err());
        assert_eq!(
            state.footer_status(),
            "Applied to DP-1. Could not read the displays again to check the rest."
        );
        assert_eq!(state.async_state.error(), Some("mode rejected"));
        let data = state.async_state.value().unwrap();
        assert!(
            data.drafts[0].matches_output(&data.outputs[0]),
            "DP-1 is not sent again"
        );
        assert!(
            !data.drafts[1].matches_output(&data.outputs[1]),
            "HDMI-1 is still pending"
        );
        assert!(state.undo());
        assert_eq!(state.footer_status(), "Could not read display settings.");
        assert_eq!(state.compact_notice(), None);
        assert_eq!(state.async_state.error(), Some("mode rejected"));
        assert!(!state.dirty());
    }

    #[test]
    fn an_apply_that_reached_no_fulcrum_says_nothing_was_applied() {
        let mut state = loaded(&FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120)])),
            refuses: None,
        });
        assert!(state.set_scale(0, 150));
        let (_, _, sel_name) = state.begin_apply().unwrap();
        let failure = ApplyFailure::Apply {
            applied: Vec::new(),
            error: DisplayError::Unavailable("gone".into()),
            outputs: None,
        };

        assert!(state.finish_apply(Err(failure), sel_name.as_deref()).is_err());
        assert_eq!(state.footer_status(), "Display changes not applied.");
        assert!(state.dirty());
    }

    #[test]
    fn a_lost_reply_with_nothing_acknowledged_does_not_claim_nothing_took() {
        let mut state = loaded(&FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120)])),
            refuses: None,
        });
        assert!(state.set_scale(0, 150));
        let (_, _, sel_name) = state.begin_apply().unwrap();
        let failure = ApplyFailure::Apply {
            applied: Vec::new(),
            error: DisplayError::Failed("no reply".into()),
            outputs: None,
        };

        assert!(state.finish_apply(Err(failure), sel_name.as_deref()).is_err());
        assert_eq!(
            state.footer_status(),
            "Could not read the displays again to tell which changes took."
        );
        assert!(state.dirty());
    }

    #[test]
    fn a_change_the_displays_show_counts_as_applied_though_fulcrum_did_not_answer() {
        let mut state = loaded(&FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120)])),
            refuses: None,
        });
        assert!(state.set_scale(0, 150));
        let (_, _, sel_name) = state.begin_apply().unwrap();
        let failure = ApplyFailure::Apply {
            applied: Vec::new(),
            error: DisplayError::Failed("no reply".into()),
            outputs: Some(vec![output("DP-1", 150)]),
        };

        assert!(state.finish_apply(Err(failure), sel_name.as_deref()).is_err());
        assert_eq!(state.footer_status(), "Applied to DP-1.");
        assert!(!state.dirty());
    }

    #[test]
    fn a_failed_apply_where_nothing_took_says_so() {
        let fulcrum = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), output("HDMI-1", 120)])),
            refuses: Some("DP-1"),
        };
        let mut state = loaded(&fulcrum);
        assert!(state.set_scale(0, 150));
        assert!(state.set_scale(1, 180));
        let (live, drafts, sel_name) = state.begin_apply().unwrap();
        let result = run_apply_outputs(&fulcrum, &live, &drafts);
        assert!(state.finish_apply(result, sel_name.as_deref()).is_err());
        assert_eq!(state.footer_status(), "Display changes not applied.");
        let data = state.async_state.value().unwrap();
        assert_eq!((data.drafts[0].scale, data.drafts[1].scale), (150, 180));
    }

    fn at(mut output: OutputInfo, x: i32) -> OutputInfo {
        output.x = x;
        output
    }

    #[test]
    fn a_failed_apply_keeps_only_what_the_person_changed_where_fulcrum_moved_the_rest() {
        let fulcrum = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![
                at(output("DP-1", 120), 0),
                at(output("DP-2", 120), 1920),
                at(output("HDMI-1", 120), 3840),
            ])),
            refuses: Some("DP-2"),
        };
        let mut state = loaded(&fulcrum);
        assert!(state.set_scale(0, 240));
        let smaller = DisplayMode {
            width: 1280,
            height: 720,
            refresh: 60000,
        };
        assert!(state.set_mode(1, smaller));

        let (live, drafts, sel_name) = state.begin_apply().unwrap();
        let result = run_apply_outputs(&fulcrum, &live, &drafts);
        assert!(state.finish_apply(result, sel_name.as_deref()).is_err());

        assert_eq!(state.footer_status(), "Applied to DP-1. Not applied to DP-2.");
        let data = state.async_state.value().unwrap();
        assert_eq!((data.outputs[1].x, data.outputs[2].x), (960, 2880));
        assert_eq!(data.drafts[1].mode(), smaller);
        assert_eq!(data.drafts[1].x, 960, "the place Fulcrum gave it, not the old one");
        assert!(
            data.drafts[2].matches_output(&data.outputs[2]),
            "HDMI-1 was not changed"
        );
    }

    #[test]
    fn a_failed_apply_names_a_changed_display_that_is_no_longer_connected() {
        let mut state = loaded(&FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), at(output("HDMI-1", 120), 1920)])),
            refuses: None,
        });
        assert!(state.set_scale(0, 150));
        assert!(state.set_scale(1, 180));
        let (_, _, sel_name) = state.begin_apply().unwrap();
        let failure = ApplyFailure::Apply {
            applied: vec!["DP-1".into()],
            error: DisplayError::Failed("mode rejected".into()),
            outputs: Some(vec![output("DP-1", 150)]),
        };

        assert!(state.finish_apply(Err(failure), sel_name.as_deref()).is_err());
        assert_eq!(state.footer_status(), "Applied to DP-1. No longer connected: HDMI-1.");
        assert!(!state.dirty());
    }

    #[test]
    fn a_display_that_took_and_was_then_moved_by_fulcrum_counts_as_applied() {
        let fulcrum = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![
                at(output("B", 120), 1920),
                at(output("A", 120), 0),
                at(output("C", 120), 3840),
            ])),
            refuses: Some("C"),
        };
        let mut state = loaded(&fulcrum);
        if let Some(data) = state.async_state.value_mut() {
            data.drafts[0].y = 100;
        }
        assert!(state.set_mode(
            1,
            DisplayMode {
                width: 1280,
                height: 720,
                refresh: 60000,
            }
        ));
        assert!(state.set_scale(2, 180));

        let (live, drafts, sel_name) = state.begin_apply().unwrap();
        let result = run_apply_outputs(&fulcrum, &live, &drafts);
        assert!(state.finish_apply(result, sel_name.as_deref()).is_err());

        assert_eq!(state.footer_status(), "Applied to B, A. Not applied to C.");
        let data = state.async_state.value().unwrap();
        assert_eq!((data.outputs[0].x, data.outputs[0].y), (1280, 100));
        assert!(data.drafts[0].matches_output(&data.outputs[0]), "B is not sent back");
        assert_eq!((data.drafts[2].x, data.drafts[2].scale), (3200, 180));
    }

    #[test]
    fn a_connector_another_monitor_now_uses_gets_no_draft_of_the_old_ones() {
        let mut state = loaded(&FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), at(output("HDMI-1", 120), 1920)])),
            refuses: None,
        });
        assert!(state.set_scale(1, 180));
        let (_, _, sel_name) = state.begin_apply().unwrap();
        let mut other = at(output("HDMI-1", 120), 1920);
        other.identity = "EDID-another".into();
        let failure = ApplyFailure::Apply {
            applied: Vec::new(),
            error: DisplayError::Failed("mode rejected".into()),
            outputs: Some(vec![output("DP-1", 120), other]),
        };

        assert!(state.finish_apply(Err(failure), sel_name.as_deref()).is_err());
        assert_eq!(state.footer_status(), "No longer connected: HDMI-1.");
        assert!(!state.dirty());
    }

    #[test]
    fn an_apply_that_took_but_cannot_be_read_again_says_it_took() {
        let fulcrum = FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), at(output("HDMI-1", 120), 1920)])),
            refuses: None,
        };
        let mut state = loaded(&fulcrum);
        assert!(state.set_scale(1, 180));
        let (live, drafts, sel_name) = state.begin_apply().unwrap();
        *fulcrum.outputs.lock().unwrap() = Err(DisplayError::Unavailable("gone".into()));

        let result = run_apply_outputs(&fulcrum, &live, &drafts);
        assert!(matches!(result, Err(ApplyFailure::Reread { .. })));
        assert_eq!(state.finish_apply(result, sel_name.as_deref()), Err("gone".to_string()));
        assert_eq!(
            state.footer_status(),
            "Applied to HDMI-1, but the displays could not be read again."
        );
        assert!(!state.dirty());
        assert_eq!(state.async_state.value().unwrap().outputs[1].scale, 180);
    }

    #[test]
    fn a_failed_display_read_does_not_claim_the_settings_are_up_to_date() {
        let mut state = DisplaysState::new();
        for ready in [false, true] {
            if ready {
                let prev = state.begin_refresh().unwrap();
                state.finish_refresh(Ok(vec![output("DP-1", 120)]), prev.as_deref());
                assert_eq!(state.compact_notice(), Some("Up to date"));
            }
            let prev = state.begin_refresh().unwrap();
            state.finish_refresh(Err(DisplayError::Failed("No reply".into())), prev.as_deref());
            assert_eq!(state.footer_status(), "Could not read display settings.");
            assert_eq!(state.compact_notice(), None);
            assert_eq!(state.async_state.value().is_some(), ready);
        }
        let prev = state.begin_refresh().unwrap();
        state.finish_refresh(Ok(vec![output("DP-1", 120)]), prev.as_deref());
        assert_eq!(state.footer_status(), "Display settings up to date");
    }

    fn after_failed_refresh() -> DisplaysState {
        let mut state = loaded(&FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120), at(output("HDMI-1", 120), 1920)])),
            refuses: None,
        });
        let prev = state.begin_refresh().unwrap();
        state.finish_refresh(Err(DisplayError::Failed("No reply".into())), prev.as_deref());
        state
    }

    fn needs_display_read(state: &DisplaysState) {
        assert_eq!(state.footer_status(), "Could not read display settings.");
        assert_eq!(state.compact_notice(), None);
        assert_eq!(state.async_state.error(), Some("No reply"));
    }

    #[test]
    fn a_failed_display_read_survives_selecting_the_current_scale() {
        let mut state = after_failed_refresh();
        state.set_scale(0, 120);
        needs_display_read(&state);
        assert!(!state.dirty());
    }

    #[test]
    fn a_failed_display_read_survives_selecting_the_current_mode() {
        let mut state = after_failed_refresh();
        let mode = state.async_state.value().unwrap().drafts[0].mode();
        state.set_mode(0, mode);
        needs_display_read(&state);
        assert!(!state.dirty());
    }

    #[test]
    fn a_failed_display_read_survives_placing_a_display_where_it_already_is() {
        let mut state = after_failed_refresh();
        state.arrange_selected(RelativeSide::Left);
        needs_display_read(&state);
        assert!(!state.dirty());
    }

    #[test]
    fn a_failed_display_read_survives_editing_and_resetting_a_draft() {
        let mut state = after_failed_refresh();
        assert!(state.set_scale(0, 180));
        assert!(state.dirty());
        needs_display_read(&state);
        assert!(state.undo());
        needs_display_read(&state);
        assert!(state.arrange_selected(RelativeSide::Above));
        assert!(state.arrange_selected(RelativeSide::Left));
        assert!(!state.dirty());
        needs_display_read(&state);
        let prev = state.begin_refresh().unwrap();
        state.finish_refresh(Ok(vec![output("DP-1", 120)]), prev.as_deref());
        assert_eq!(state.async_state.error(), None);
        assert_eq!(state.compact_notice(), Some("Up to date"));
        assert_eq!(state.footer_status(), "Display settings up to date");
    }

    #[test]
    fn a_failed_display_read_after_apply_needs_a_verified_result() {
        let mut state = loaded(&FakeFulcrum {
            outputs: Mutex::new(Ok(vec![output("DP-1", 120)])),
            refuses: None,
        });
        assert!(state.set_scale(0, 180));
        let (_, _, selected) = state.begin_apply().unwrap();
        let failure = ApplyFailure::Reread {
            applied: vec!["DP-1".into()],
            error: DisplayError::Failed("No reply".into()),
        };
        assert!(state.finish_apply(Err(failure), selected.as_deref()).is_err());
        assert!(state.set_scale(0, 150));
        assert!(state.undo());
        needs_display_read(&state);
        assert!(state.set_scale(0, 240));
        let (_, _, selected) = state.begin_apply().unwrap();
        state
            .finish_apply(
                Ok((vec!["DP-1".into()], vec![output("DP-1", 240)])),
                selected.as_deref(),
            )
            .unwrap();
        assert_eq!(state.async_state.error(), None);
        assert!(state.set_scale(0, 180));
        assert_eq!(state.compact_notice(), Some("Not applied"));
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
        assert!(!state.dirty());
    }
}
