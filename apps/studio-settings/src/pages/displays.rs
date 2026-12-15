// SPDX-License-Identifier: MIT
//! Displays page: resolution, refresh rate, scale, and multi-monitor layout via Fulcrum.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::displays::{
    DisplayError, PartialApply, RelativeSide, SCALES, arrange_relative, dedup_sorted_modes, format_refresh,
    format_scale, logical_size, project_diagram,
};
use crate::fulcrum::FulcrumControl;
use crate::layout::Layout;
use crate::pages::choices::{self, Choices, Field};
use crate::pages::common::{message_card, page_header, toggled, unavailable_card};
use crate::pages::{FooterMode, SettingsPage};
use crate::theme::Palette;
use crowbar_actions::displays::{DisplayMode, OutputDraft, OutputInfo};
use crowbar_ui::{TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, card};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};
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
    display: Field,
    scale: Field,
    resolution: Field,
    position: Field,
    choices: Choices,
}

impl DisplaysPage {
    pub(crate) fn new(fulcrum: Arc<dyn FulcrumControl>, cx: &mut Context<Settings>) -> Self {
        Self {
            state: DisplaysState::new(),
            fulcrum,
            display: Field::new("Display", cx),
            scale: Field::new("Scale", cx),
            resolution: Field::new("Resolution", cx),
            position: Field::new("Position", cx),
            choices: Choices::default(),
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

    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.choices.hide();
    }

    fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.choices.close(window, cx)
    }

    fn prepare_render(&mut self, _: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        self.choices.prepare(window);
        let data = self.state.async_state.value();
        let count = data.map_or(0, |d| d.outputs.len());
        if count < 2 && (self.display.is_focused(window) || self.position.is_focused(window))
            || count == 0 && self.scale.is_focused(window)
            || self.resolution.is_focused(window)
                && data.is_none_or(|d| {
                    d.outputs.is_empty() || d.modes().iter().all(|mode| *mode == d.drafts[d.selected].mode())
                })
        {
            window.focus(fallback, cx);
        }
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let in_flight = self.state.async_state.is_in_flight();
        let mut page = div().flex().flex_col().gap_4().children(page_header(
            "Displays",
            "Changes take effect when you apply them.",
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
        let draft = &data.drafts[selected];
        let many = data.outputs.len() > 1;
        let rows = self
            .choices
            .rows(|this| &mut this.pages.displays.choices, !in_flight, p, window, cx);
        let compact = Layout::fit(window) == Layout::Compact;
        page = page.child(overview(data, p, window));
        if many {
            page = page.child(arrangement(data, !in_flight, p, window, cx));
        }
        let mut controls = card(p).p_2().gap(px(6.));
        if many {
            controls = controls.child(rows.row(
                &self.display,
                data.numbered(selected),
                data.outputs.iter().enumerate().map(|(i, output)| {
                    let mut label = data.numbered(i);
                    if !data.drafts[i].matches_output(output) {
                        label.push_str(" · Pending");
                    }
                    (label, i == selected)
                }),
                |this, index, cx| {
                    this.pages.displays.state.select_display(index);
                    cx.notify();
                },
            ));
        }
        let modes = data.modes();
        let options = modes
            .iter()
            .map(|&mode| (mode_label(mode), draft.mode() == mode))
            .collect::<Vec<_>>();
        controls = controls
            .child(rows.row(
                &self.scale,
                format_scale(draft.scale),
                SCALES.map(|scale| (format_scale(scale), draft.scale == scale)),
                move |this, index, cx| {
                    if this.pages.displays.state.set_scale(selected, SCALES[index]) {
                        this.close_guard.keep_editing();
                        cx.notify();
                    }
                },
            ))
            .child(rows.row(
                &self.resolution,
                mode_label(draft.mode()),
                options,
                move |this, index, cx| {
                    if this.pages.displays.state.set_mode(selected, modes[index]) {
                        this.close_guard.keep_editing();
                        cx.notify();
                    }
                },
            ));
        if many {
            let placements = data.placements();
            let value = placements.iter().find(|(_, selected)| *selected).map_or_else(
                || format!("Custom ({}, {})", draft.x, draft.y),
                |(value, _)| value.clone(),
            );
            controls = controls.child(rows.row(&self.position, value, placements, |this, index, cx| {
                if this.pages.displays.state.arrange_selected(RelativeSide::ALL[index]) {
                    this.close_guard.keep_editing();
                    cx.notify();
                }
            }));
        }
        page.child(controls).when(compact, |d| d.child(details(data, p)))
    }
}

impl DisplaysData {
    fn numbered(&self, index: usize) -> String {
        format!("{} · {}", index + 1, self.outputs[index].name)
    }

    fn modes(&self) -> Vec<DisplayMode> {
        let output = &self.outputs[self.selected];
        let live = OutputDraft::from_output(output).mode();
        let mut modes = dedup_sorted_modes(&output.modes, live);
        let draft = self.drafts[self.selected].mode();
        if !modes.contains(&draft) {
            modes = dedup_sorted_modes(&modes, draft);
        }
        modes
    }

    fn placements(&self) -> [(String, bool); 4] {
        let anchor = &self.outputs[usize::from(self.selected == 0)].name;
        RelativeSide::ALL.map(|side| {
            let label = match side {
                RelativeSide::Left | RelativeSide::Right => format!("{} of {anchor}", side.label()),
                RelativeSide::Above | RelativeSide::Below => format!("{} {anchor}", side.label()),
            };
            let draft = &self.drafts[self.selected];
            (
                label,
                side.position(&self.drafts, self.selected) == Some((draft.x, draft.y)),
            )
        })
    }
}

fn mode_label(mode: DisplayMode) -> String {
    format!("{}×{} · {}", mode.width, mode.height, format_refresh(mode.refresh))
}

fn comparison(data: &DisplaysData, stacked: bool) -> Option<String> {
    let live = &data.outputs[data.selected];
    let draft = &data.drafts[data.selected];
    let mut previous = Vec::new();
    if live.scale != draft.scale {
        previous.push(format_scale(live.scale));
    }
    if (live.width, live.height) != (draft.width, draft.height) {
        previous.push(format!("{}×{}", live.width, live.height));
    }
    if live.refresh != draft.refresh {
        previous.push(format_refresh(live.refresh));
    }
    if (live.x, live.y) != (draft.x, draft.y) {
        previous.push(format!("Position ({}, {})", live.x, live.y));
    }
    let kind = if data.needs_refresh { "Unverified" } else { "Active" };
    if stacked && previous.len() > 1 {
        let heading = if live.scale != draft.scale {
            format!("{kind} · {}", previous.remove(0))
        } else if data.needs_refresh {
            kind.into()
        } else {
            "Active settings".into()
        };
        return Some(format!("{heading}\n{}", previous.join(" · ")));
    }
    (!previous.is_empty()).then(|| format!("{kind} · {}", previous.join(" · ")))
}

fn overview(data: &DisplaysData, p: Palette, window: &Window) -> Div {
    let compact = Layout::fit(window) == Layout::Compact;
    let output = &data.outputs[data.selected];
    let draft = &data.drafts[data.selected];
    let value = format_scale(draft.scale);
    let mode = mode_label(draft.mode());
    let title = format!("{}, {value}, {mode}", output.name);
    let status = comparison(data, choices::stacked(window));
    let tight = compact && status.is_some();
    let summary = div()
        .debug_selector(|| "Display summary".into())
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(1.))
        .line_height(px(if tight { 15. } else { 17. }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x_2()
                .items_center()
                .child(
                    div()
                        .min_w_0()
                        .font_weight(p.interface.emphasis())
                        .text_size(p.interface.px(TEXT_SECTION))
                        .child(output.name.clone()),
                )
                .when(compact, |d| {
                    d.child(div().text_size(p.interface.px(TEXT_LABEL)).child(value))
                }),
        )
        .when(compact, |d| {
            d.child(
                div()
                    .text_size(p.interface.px(TEXT_LABEL))
                    .text_color(rgb(p.muted))
                    .child(mode),
            )
        })
        .when(!compact, |d| d.child(details(data, p)));
    let overview = div()
        .flex()
        .flex_col()
        .gap(px(if tight { 1. } else { 4. }))
        .min_w_0()
        .child(summary)
        .id("display-overview")
        .role(Role::Group)
        .aria_label(title)
        .when_some(status, |d, status| {
            d.aria_description(format!("Pending changes. {status}")).child(
                div()
                    .debug_selector(|| "Display comparison".into())
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .line_height(px(if tight { 14. } else { 16. }))
                    .child(status),
            )
        });
    div().child(overview)
}

fn details(data: &DisplaysData, p: Palette) -> Div {
    let output = &data.outputs[data.selected];
    let draft = &data.drafts[data.selected];
    let (width, height) = logical_size(draft.width, draft.height, draft.scale);
    let mut fields = Vec::new();
    if !output.identity.trim().is_empty() {
        fields.push(output.identity.clone());
    }
    fields.push(format!("Logical size {width}×{height}"));
    if data.outputs.len() > 1 || (draft.x, draft.y) != (output.x, output.y) {
        fields.push(format!("Position ({}, {})", draft.x, draft.y));
    }
    let label = fields.join(" · ");
    div().child(
        div()
            .id("display-details")
            .role(Role::Group)
            .aria_label(label.clone())
            .min_w_0()
            .text_size(p.interface.px(TEXT_SUPPORTING))
            .text_color(rgb(p.muted))
            .child(label),
    )
}

fn arrangement(data: &DisplaysData, enabled: bool, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
    let layout = Layout::fit(window);
    let width = (f32::from(window.viewport_size().width) - layout.sidebar() - 2. * layout.inset(window)).max(1.);
    let height = if layout == Layout::Compact { 56. } else { 112. };
    let rects = project_diagram(&data.drafts, width, height, 4.);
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
                        .aria_label(format!("Display {}", output.name))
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
