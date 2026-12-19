// SPDX-License-Identifier: MIT
use super::turn::field_fill;
use super::*;
use crate::drawer::focus::{reveal_on_focus, reveal_picker_row, track_picker_focus};
use crowbar_protocol::lever::HarnessInstanceStatus;
use std::fmt::Write as _;

pub(crate) fn shown_list<T>(picker_open: bool, list: Option<T>) -> Option<T> {
    list.filter(|_| !picker_open)
}

/// One thing an act's row says after its title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActSays<'a> {
    /// What the person answered the act's request with.
    Answered(&'a str),
    /// How the act stands.
    Stands(&'a str),
}

/// What an act's row says after its title: what the person answered its
/// request with, and how the act stands unless it is done, which says
/// nothing. An act that was allowed and then failed says both, so the
/// answer never stands in for how the act ended.
pub(crate) fn act_says<'a>(outcome: Option<&'a str>, stands: &'a str) -> Vec<ActSays<'a>> {
    outcome
        .map(ActSays::Answered)
        .into_iter()
        .chain((stands != "Done").then_some(ActSays::Stands(stands)))
        .collect()
}

/// The rows of the project popup's folder list: the way up, then the
/// folders whose name has what the person typed. Each is its name, whether
/// it is the way up, and its path.
pub(crate) fn folder_rows(proj: &agent::controller::ProjectFormState, query: &str) -> Vec<(String, bool, String)> {
    // Full paths bypass list filtering so hidden folders and entries past Lever's cap remain reachable.
    if let Some(path) = typed_path(query, proj.browse_home.as_deref()) {
        return vec![(format!("Go to {}", query.trim()), false, path)];
    }
    if proj.browse_dir.is_none() && proj.browse_failed {
        return vec![("Go home".into(), false, "~".into())];
    }
    let query = query.trim().to_lowercase();
    let repository = proj.repository.iter().filter(|_| query.is_empty()).map(|root| {
        (
            format!("Repository: {}", display_folder_path(root, proj.browse_home.as_deref())),
            false,
            root.clone(),
        )
    });
    let up = proj
        .browse_parent
        .iter()
        .filter(|parent| query.is_empty() && Some(*parent) != proj.repository.as_ref())
        .map(|parent| ("..".to_string(), true, parent.clone()));
    let entries = proj
        .browse_entries
        .iter()
        .filter(|entry| query.is_empty() || entry.name.to_lowercase().contains(&query))
        .map(|entry| (format!("{}/", entry.name), false, entry.path.clone()));
    repository.chain(up).chain(entries).collect()
}

/// The row the keys are on after a step up or down a list of `rows`, going
/// round at either end.
pub(crate) fn stepped_row(row: usize, rows: usize, up: bool) -> usize {
    if rows == 0 {
        return 0;
    }
    let step = if up { rows - 1 } else { 1 };
    (row.min(rows - 1) + step) % rows
}

/// A path the person typed in full in the folder list's field: one from
/// the root, or from home with `~`. Anything else is part of a name.
pub(crate) fn typed_path(query: &str, home: Option<&str>) -> Option<String> {
    let query = query.trim();
    if query.starts_with('/') {
        return Some(query.to_string());
    }
    let rest = query.strip_prefix('~')?;
    if !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    Some(format!("{}{rest}", home?.trim_end_matches('/')))
}

/// What the message box's line of settings shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsLine {
    /// Nothing: no Agent is set up.
    Nothing,
    /// Words that say why there is nothing to pick.
    Status,
    /// The thread's Model and mode. They open the picker only while `live`:
    /// with Lever out of reach they stay, dimmed, so the person still sees
    /// what the thread runs on.
    Controls { live: bool },
}

pub(crate) fn settings_line(configured: bool, no_harness: bool, connected: bool) -> SettingsLine {
    if !configured {
        SettingsLine::Nothing
    } else if no_harness {
        SettingsLine::Status
    } else {
        SettingsLine::Controls { live: connected }
    }
}

/// A Model's name where room is short: without the maker's name at its
/// head, which the harness's mark beside it already tells. Only a name that
/// goes on with another word loses it, so "Claude Sonnet 5.5" is "Sonnet
/// 5.5" and "Gemini 4 Neon" stays whole.
pub(crate) fn short_model_name(name: &str) -> &str {
    let word = |word: &str| !word.is_empty() && word.chars().all(char::is_alphabetic);
    if let Some((maker, rest)) = name.split_once(' ')
        && let Some((family, version)) = rest.split_once(' ')
        && word(maker)
        && word(family)
        && version.starts_with(|c: char| c.is_ascii_digit())
    {
        return rest;
    }
    name
}

fn composer_harness(state: &agent::AgentState) -> Option<rows::HarnessMark> {
    let id = state.active_instance()?;
    let instances = state.instances();
    if let Some(instance) = instances.iter().find(|inst| inst.config.id == id) {
        return Some(rows::instance_mark(instance, instances));
    }
    if let Some(pending) = state.pending_move().filter(|m| m.to_instance == id) {
        return Some(rows::move_endpoint_mark(
            id,
            &pending.to_harness_name,
            pending.to_kind,
            pending.to_accent.as_deref(),
            instances,
        ));
    }
    let name = state.enabled_harness_name(id)?;
    let kind = crowbar_protocol::lever::HarnessKind::from_word(id).filter(|k| k.label() == name);
    Some(rows::move_endpoint_mark(id, name, kind, None, instances))
}

struct ComposerModel {
    harness: Option<rows::HarnessMark>,
    name: String,
    effort: Option<String>,
    has_model: bool,
    moving: bool,
}

impl ComposerModel {
    fn new(state: &agent::AgentState) -> Self {
        let model = state.shown_model();
        let harness = composer_harness(state);
        let name = match &model {
            Some(model) => state.model_label(model),
            None => harness
                .as_ref()
                .map(|mark| mark.name.clone())
                .or_else(|| state.harnesses().first().cloned())
                .unwrap_or_else(|| "Model".into()),
        };
        let effort = state
            .shown_effort()
            .filter(|effort| effort != "default")
            .map(|effort| state.effort_label(model.as_deref(), &effort));
        let moving = harness.is_some()
            && state
                .pending_move()
                .is_some_and(|m| state.active_instance() == Some(&m.to_instance));
        Self {
            harness,
            name,
            effort,
            has_model: model.is_some(),
            moving,
        }
    }

    fn with_harness(&self, name: &str) -> String {
        if self.has_model
            && let Some(mark) = &self.harness
        {
            format!("{} · {name}", mark.name)
        } else {
            name.to_owned()
        }
    }

    fn description(&self) -> String {
        let mut text = self.with_harness(&self.name);
        if let Some(effort) = &self.effort {
            text.push_str(" · ");
            text.push_str(effort);
        }
        if self.moving {
            text.insert_str(0, "Next message to ");
        }
        text
    }

    fn label(&self, compact: bool, narrow: bool) -> String {
        let name = if compact {
            short_model_name(&self.name)
        } else {
            &self.name
        };
        if !self.moving {
            return name.to_owned();
        }
        let mut label = self.with_harness(name);
        if !narrow {
            label.insert_str(0, "Next · ");
        }
        label
    }
}

struct ComposerModelTip {
    model: Entity<crate::model::Model>,
    palette: Palette,
}

impl Render for ComposerModelTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.model.read(cx).agent.state();
        style::Tip::new(ComposerModel::new(state).description(), self.palette).element()
    }
}

pub(crate) fn picker_panel_height(surface_height: f32) -> f32 {
    const HEADER_AND_COMPOSER: f32 = 232.;
    const MAX_PANEL: f32 = 644.;
    const COMPACT_PANEL: f32 = 292.;
    (surface_height - HEADER_AND_COMPOSER).clamp(COMPACT_PANEL, MAX_PANEL)
}

/// The height of a line of a heading over one of the picker's lists.
const PICKER_HEADING: f32 = 16.;
const MIN_LISTS_ROOM: f32 = 3. * style::CONTROL + PICKER_HEADING + 20.;

/// Why a harness has no Models to pick, where its state says, as the
/// picker's rail and its list tell the person. `offer_known` is whether
/// Lever has said what the harness offers.
pub(crate) fn instance_trouble(inst: &HarnessInstanceStatus, offer_known: bool) -> Option<&'static str> {
    use crowbar_protocol::lever::InstanceState;
    let free_hosted = inst.config.kind.supports_free_hosted_models() && inst.config.free_hosted_models;
    match inst.state {
        _ if !inst.config.enabled => Some("Off"),
        InstanceState::Off => Some("Off"),
        InstanceState::NotInstalled => Some("Not installed"),
        InstanceState::NotSignedIn if !free_hosted && !offer_known => Some("Not signed in"),
        InstanceState::Locked => Some("Locked"),
        InstanceState::UnsupportedVersion => Some("Unsupported version"),
        _ => None,
    }
}

/// Whether a search in the picker finds `model`: by its name, its ID, its
/// provider's name, or the name of its harness.
pub(crate) fn model_matches(model: &agent::types::ModelInfo, harness: Option<&str>, query: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(query);
    has(model.label()) || has(&model.id) || model.provider_name.as_deref().is_some_and(has) || harness.is_some_and(has)
}

pub(super) fn harness_position(state: &agent::AgentState, id: &str) -> Option<&'static str> {
    if let Some(pending) = state.pending_move() {
        if pending.to_instance == id {
            Some("Next")
        } else {
            (pending.from_instance == id).then_some("Current")
        }
    } else {
        (state.active_instance() == Some(id)).then_some("Current")
    }
}

fn unrestricted_writes(id: &str) -> bool {
    id == "full-access"
        || crowbar_protocol::lever::AccessMode::parse(id)
            .is_some_and(|m| m.writes == crowbar_protocol::lever::WriteScope::Unrestricted)
}

/// Subtle footer line shown in the Model picker when browsing another harness's
/// Models on an existing idle thread.
pub(crate) fn picker_move_hint(
    state: &agent::AgentState,
    browsed_id: Option<&str>,
    browsed_name: Option<&str>,
    stacked: bool,
) -> Option<String> {
    if state.thread().is_none() || state.mode_locked() {
        return None;
    }
    let target_id = browsed_id?;
    let target_name = browsed_name?;
    let same = state.thread_instance() == Some(target_id);
    let current = state.shown_mode();
    let next = state.mode_after_move(target_id);
    if same && (next.is_none() || current.as_deref() == next) {
        return None;
    }
    let action = if same {
        "on"
    } else if state.cancels_pending_move(target_id) {
        "to stay on"
    } else {
        "to move to"
    };
    let mut text = format!("Pick a Model {action} {target_name}.");
    let separator = if stacked { "\n" } else { " " };
    if next == Some(crowbar_protocol::lever::CHOOSE_ACCESS) {
        text.push_str(separator);
        text.push_str("Choose access before sending.");
    } else if let (Some(mode), Some(next)) = (current.as_deref(), next)
        && mode != next
    {
        let label = |id: &str, modes: &[agent::types::ModeInfo]| {
            crowbar_protocol::lever::AccessMode::parse(id).map_or_else(
                || agent::mode_name(id, modes),
                crowbar_protocol::lever::AccessMode::display_name,
            )
        };
        let from = label(mode, state.modes());
        let to = label(next, state.offer_modes(target_id).unwrap_or_default());
        if from == to {
            let _ = write!(text, "{separator}Access will be “{to}”.");
        } else {
            let _ = write!(text, "{separator}“{from}” becomes “{to}”.");
        }
    }
    Some(text)
}

const HOSTED_SCOPE: &str = "All threads · OpenCode’s makers get requests.";

fn project_sources(fields: [(&str, &str); 4], p: Palette) -> Div {
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for (field, source) in fields {
        if let Some((_, names)) = groups.iter_mut().find(|(key, _)| *key == source) {
            names.push(field);
        } else {
            groups.push((source, vec![field]));
        }
    }
    div()
        .px(px(6.))
        .pb(px(4.))
        .text_size(px(style::SMALL))
        .line_height(px(18.))
        .text_color(rgb(p.muted))
        .children(groups.into_iter().enumerate().map(|(i, (source, names))| {
            let info = format!("{source} · {}", names.join(", "));
            div()
                .id(("project-choice-source", i))
                .role(Role::Label)
                .aria_label(info.clone())
                .child(info)
        }))
}

fn model_sources(switch: Option<Stateful<Div>>, settings: Stateful<Div>, p: Palette) -> Div {
    let has_switch = switch.is_some();
    div()
        .relative()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(4.))
                .children(switch)
                .child(div().flex_1())
                .child(settings),
        )
        .when(has_switch, |d| {
            d.child(
                div()
                    .id("free-hosted-models-note")
                    .role(Role::Label)
                    .aria_label(HOSTED_SCOPE)
                    .w_full()
                    .px(px(6.))
                    .text_size(px(style::META))
                    .line_height(px(16.))
                    .text_color(rgb(p.muted))
                    .child(HOSTED_SCOPE),
            )
        })
}

/// The switch for free hosted Models, as the picker and the Model list both
/// show it: its knob is to the right while they are on.
fn free_models_switch(
    id: &'static str,
    instance: &HarnessInstanceStatus,
    instances: &[HarnessInstanceStatus],
    p: Palette,
) -> Stateful<Div> {
    let on = instance.config.free_hosted_models;
    let name = format!("Free hosted Models for {}", rows::instance_name(instance, instances));
    div()
        .id(id)
        .role(Role::Switch)
        .aria_label(name.clone())
        .aria_description(HOSTED_SCOPE)
        .tooltip({
            let label = name.clone();
            move |_, cx| cx.new(|_| style::Tip::new(label.clone(), p)).into()
        })
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .min_w_0()
        .tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .focus(move |s| s.border_color(rgb(p.focus)))
        .h(px(style::CONTROL))
        .px(px(5.))
        .rounded(px(style::RADIUS_S))
        .flex()
        .items_center()
        .gap(px(5.))
        .cursor_pointer()
        .text_size(px(style::UI))
        .text_color(rgb(p.text))
        .hover(move |s| s.bg(rgb(p.surface)))
        .child(div().min_w_0().truncate().text_ellipsis_middle().child(name))
        .child(
            div()
                .flex_none()
                .w(px(28.))
                .h(px(16.))
                .p(px(2.))
                .rounded_full()
                .bg(rgb(if on { p.accent } else { p.line }))
                .flex()
                .when(on, gpui::Styled::justify_end)
                .child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .bg(rgb(if on { p.on_accent } else { p.elevated() })),
                ),
        )
}

/// Quiet link at the foot of the Model picker that opens Lever Settings.
fn settings_control(id: &'static str, label: &'static str, has_switch: bool, column: f32, p: Palette) -> Stateful<Div> {
    let compact = has_switch && column < 460.;
    let ink = crowbar_theme::ensure_contrast(p.accent, p.elevated(), 4.5);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .relative()
        .flex_none()
        .tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .focus(move |s| s.border_color(rgb(p.focus)))
        .h(px(style::CONTROL))
        .px(px(5.))
        .rounded(px(style::RADIUS_S))
        .flex()
        .items_center()
        .gap(px(5.))
        .cursor_pointer()
        .text_size(px(style::UI))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ink))
        .hover(move |s| s.bg(rgb(p.surface)).text_color(rgb(p.text)))
        .child(icon("gear", ink, if compact { 16. } else { 13. }))
        .when(!compact, |d| d.child(label))
        .when(compact, |d| {
            d.tooltip(move |_, cx| cx.new(|_| style::Tip::new(label, p)).into())
        })
}

fn picker_action(button: Stateful<Div>, intent: AgentIntent, cx: &mut Context<AgentSurface>) -> Stateful<Div> {
    let activate = move |this: &mut AgentSurface, w: &mut Window, cx: &mut Context<AgentSurface>| {
        if matches!(
            intent,
            AgentIntent::Pick(Run::Settings) | AgentIntent::Action(ThreadAction::OpenSettings { .. })
        ) {
            this.close_picker(false, w, cx);
        }
        this.dispatch_intent(intent.clone(), w, cx);
    };
    let click = activate.clone();
    button
        .on_click(cx.listener(move |this, _, w, cx| click(this, w, cx)))
        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
            cx.stop_propagation();
            activate(this, w, cx);
        }))
}

impl AgentSurface {
    pub(super) fn list_panel(
        &self,
        controller: &AgentRenderSnapshot,
        menu: &Menu,
        column: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let highlight = controller.highlight.min(menu.items.len().saturating_sub(1));
        let first = highlight
            .saturating_sub(LIST_ROWS - 1)
            .min(menu.items.len().saturating_sub(LIST_ROWS));
        let commands = menu.kind == MenuKind::Commands;
        let mut rows = div().flex_1().min_w_0().flex().flex_col();
        for (at, item) in menu.items.iter().enumerate().skip(first).take(LIST_ROWS) {
            let on = at == highlight;
            let refused = item.refusal.is_some();
            rows = rows.child(
                div()
                    .id(SharedString::from(item.id.clone()))
                    .relative()
                    .w_full()
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .when(on, |r| {
                        r.bg(rgb(p.surface)).child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(6.))
                                .bottom(px(6.))
                                .w(px(2.))
                                .rounded_full()
                                .bg(rgb(p.focus)),
                        )
                    })
                    .when(refused, |r| r.opacity(0.55))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_none()
                            .when(commands, |d| {
                                d.min_w(px(100.))
                                    .font_family("IBM Plex Mono")
                                    .text_size(px(style::SMALL))
                            })
                            .when(!commands, |d| d.text_size(px(style::UI)))
                            .text_color(rgb(p.text))
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .text_ellipsis()
                            .child(item.refusal.clone().unwrap_or_else(|| item.detail.clone())),
                    )
                    .when_some(item.tag.clone(), |r, tag| {
                        r.child(
                            div()
                                .flex_none()
                                .text_size(px(style::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.muted))
                                .child(tag),
                        )
                    })
                    .when(item.current, |r| {
                        r.child(div().flex_none().child(icon("check", p.focus, 14.)))
                    })
                    .child(tracked(&self.frame, item.id.clone(), false))
                    .on_mouse_move(cx.listener(move |this, _, w, cx| {
                        this.dispatch_intent(AgentIntent::HoverMenuRow(at), w, cx);
                    }))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.dispatch_intent(AgentIntent::ClickMenuRow(at), w, cx);
                    })),
            );
        }
        let hidden = menu.items.len().saturating_sub(first + LIST_ROWS);
        if first > 0 || hidden > 0 {
            rows = rows.child(
                div()
                    .px(px(10.))
                    .pt(px(2.))
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child(format!("{} of {}", highlight + 1, menu.items.len())),
            );
        }
        if let Some(note) = &menu.note {
            rows = rows.child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(style::SMALL))
                    .line_height(px(18.))
                    .text_color(rgb(p.muted))
                    .child(note.clone()),
            );
        }
        let mut body = div().w_full().flex().gap(px(6.));
        if !menu.rail.is_empty() {
            let mut rail = div().flex_none().w(px(108.)).pr(px(6.)).flex().flex_col();
            for provider in &menu.rail {
                let on = Some(&provider.id) == menu.provider.as_ref();
                let id = format!("provider:{}", provider.id);
                let pick = provider.id.clone();
                rail = rail.child(
                    div()
                        .id(SharedString::from(id.clone()))
                        .relative()
                        .w_full()
                        .h(px(30.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_size(px(style::SMALL))
                        .when(on, |r| {
                            r.bg(rgb(p.surface))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.text))
                        })
                        .when(!on, |r| {
                            r.text_color(rgb(p.muted)).hover(move |s| s.text_color(rgb(p.text)))
                        })
                        .child(div().w_full().text_ellipsis().child(provider.name.clone()))
                        .child(tracked(&self.frame, id, false))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::SelectProvider(pick.clone()), w, cx);
                        })),
                );
            }
            body = body.child(rail);
        }
        body = body.child(rows);

        let keys = match (menu.kind, menu.rail.is_empty()) {
            (MenuKind::Commands, _) => "↑↓ move   Enter pick   Esc close",
            (_, false) => "↑↓ move   ←→ provider   Enter pick   Esc close",
            _ => "↑↓ move   Enter pick   Esc close",
        };
        div()
            .w_full()
            .p(px(6.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .gap(px(4.))
            .when_some(menu.title.clone(), |d, title| {
                d.child(
                    div()
                        .px(px(8.))
                        .pt(px(2.))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(title),
                )
            })
            .child(body)
            .when(menu.kind == MenuKind::Models, |d| {
                let free = menu
                    .free_models_instance
                    .as_deref()
                    .and_then(|id| controller.state.free_models_instance(id));
                let switch = free.map(|inst| {
                    picker_action(
                        free_models_switch("model-picker-free-models", inst, controller.state.instances(), p)
                            .child(tracked(&self.frame, "toggle-free-models".into(), false)),
                        AgentIntent::ModelPickerFreeModels {
                            instance: inst.config.id.clone(),
                            enabled: !inst.config.free_hosted_models,
                        },
                        cx,
                    )
                });
                let settings = picker_action(
                    settings_control("model-picker-settings", "Lever Settings", switch.is_some(), column, p)
                        .child(tracked(&self.frame, "picker-settings".into(), false)),
                    AgentIntent::Pick(Run::Settings),
                    cx,
                );
                d.child(model_sources(switch, settings, p).px(px(2.)).pt(px(4.)))
            })
            .child(
                div()
                    .mx(px(2.))
                    .px(px(6.))
                    .pt(px(6.))
                    .pb(px(1.))
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child(keys),
            )
    }

    pub(super) fn status_line(&self, state: &agent::AgentState, p: Palette) -> Div {
        let model = state.shown_model();
        let mut parts: Vec<String> = Vec::new();
        if !state.configured() || !state.connected() {
            parts.push("Not reachable".into());
        } else if state.no_harness() {
            parts.push("No harness".into());
        } else {
            match &model {
                Some(model) => parts.push(state.model_label(model)),
                None => parts.extend(state.harnesses().first().cloned()),
            }
            if let Some(effort) = state.shown_effort().filter(|effort| effort != "default") {
                parts.push(state.effort_label(model.as_deref(), &effort));
            }
            if let Some(mode) = state.shown_mode() {
                parts.push(agent::mode_name(&mode, state.modes()));
            }
        }
        div()
            .flex_1()
            .min_w_0()
            .text_size(px(style::SMALL))
            .text_color(rgb(p.muted))
            .text_ellipsis()
            .child(parts.join("  ·  "))
    }

    /// What the thread runs on, in the message box: its Model and effort,
    /// and its mode, each a control that brings up the picker. When the target
    /// harness instance is off, removed, or unusable, renders a lightweight
    /// muted harness chip and settings link instead of a stacked banner.
    pub(super) fn settings(&self, state: &agent::AgentState, column: f32, p: Palette, cx: &mut Context<Self>) -> Div {
        let compact = column < 520.;
        let fill = if p.is_dark() {
            style::mix(field_fill(p), p.text, 0.08)
        } else {
            p.surface
        };
        if !state.configured() {
            return div().flex_1();
        }
        if let Some(unusable) = state.instance_unusable() {
            let project = state
                .draft_project()
                .filter(|p| p.start.instance.as_deref() == state.active_instance() && !state.no_harness());
            let open_settings = ThreadAction::OpenSettings {
                page: Some(project.map_or_else(
                    || "harnesses".into(),
                    |p| crowbar_protocol::lever::project_settings_page(&p.id),
                )),
            };
            if unusable == agent::InstanceUnusable::NoInstanceOn {
                let click = open_settings.clone();
                return div().flex_1().min_w_0().flex().items_center().child(
                    div()
                        .id("composer-open-lever-settings")
                        .role(Role::Button)
                        .aria_label("Open Lever Settings")
                        .relative()
                        .flex_none()
                        .h(px(24.))
                        .px(px(8.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(fill))
                        .border_1()
                        .border_color(transparent_black())
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .tab_index(0)
                        .cursor_pointer()
                        .text_size(px(style::SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                        .focus(move |s| s.border_color(rgb(p.focus)))
                        .child(icon("gear", p.muted, 12.))
                        .child("Open Lever Settings")
                        .child(tracked(&self.frame, "open-lever-settings".into(), false))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.action(click.clone(), w, cx);
                        }))
                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            this.action(open_settings.clone(), w, cx);
                        })),
                );
            }
            let mark = state
                .active_instance()
                .and_then(|id| state.instances().iter().find(|inst| inst.config.id == id))
                .map_or_else(
                    || {
                        let fallback = state
                            .thread_harness_name()
                            .or_else(|| state.active_instance())
                            .unwrap_or("Harness");
                        rows::removed_mark(fallback)
                    },
                    |inst| {
                        let mut m = rows::instance_mark(inst, state.instances());
                        if m.dimmed.is_none() {
                            m.dimmed = Some(rows::Dimmed::Off);
                        }
                        m
                    },
                );
            let chip_label = unusable.chip_label();
            let show_settings = unusable.fixable_in_settings() || project.is_some();
            let settings_label = if project.is_some() {
                "Project settings"
            } else {
                "Lever Settings"
            };
            let settings_click = open_settings.clone();
            return div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id("agent-picker-model")
                        .relative()
                        .min_w_0()
                        .h(px(24.))
                        .px(px(6.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(fill))
                        .border_1()
                        .border_color(transparent_black())
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .tab_index(0)
                        .cursor_pointer()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.text_color(rgb(p.text)))
                        .when(self.picker_open, |c| c.text_color(rgb(p.text)))
                        .focus(move |s| s.border_color(rgb(p.focus)))
                        .child(thread_list::harness_icon(&mark, 14., fill, p))
                        .child(div().min_w_0().text_ellipsis().child(chip_label))
                        .child(div().flex_none().child(icon("chevron-down", p.muted, 12.)))
                        .child(tracked(&self.frame, "picker".into(), false))
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.toggle_picker(w, cx);
                        }))
                        .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            this.toggle_picker(w, cx);
                        })),
                )
                .when(show_settings, |row| {
                    row.child(
                        div()
                            .id("composer-lever-settings")
                            .role(Role::Button)
                            .aria_label(settings_label)
                            .relative()
                            .flex_none()
                            .h(px(24.))
                            .px(px(6.))
                            .rounded(px(style::RADIUS_S))
                            .border_1()
                            .border_color(transparent_black())
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .tab_index(0)
                            .cursor_pointer()
                            .text_size(px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .hover(move |s| s.bg(rgb(fill)).text_color(rgb(p.text)))
                            .focus(move |s| s.border_color(rgb(p.focus)))
                            .child(icon("gear", p.muted, 12.))
                            .child(settings_label)
                            .child(tracked(&self.frame, "composer-lever-settings".into(), false))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.action(settings_click.clone(), w, cx);
                            }))
                            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                cx.stop_propagation();
                                this.action(open_settings.clone(), w, cx);
                            })),
                    )
                });
        }
        let live = match settings_line(state.configured(), state.no_harness(), state.connected()) {
            SettingsLine::Nothing => return div().flex_1(),
            SettingsLine::Status => return self.status_line(state, p),
            SettingsLine::Controls { live } => live,
        };
        let narrow = column < 400.;
        let mode = state.shown_mode();
        let full_access = mode.as_deref().is_some_and(unrestricted_writes);
        let selection = ComposerModel::new(state);
        let runs_on = selection.label(compact, narrow);
        let description = selection.description();
        let ComposerModel { harness, effort, .. } = selection;
        let model = self.model.clone();
        let chip = |id: &'static str, control: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_disabled(!live)
                .relative()
                .min_w_0()
                .h(px(24.))
                .px(px(if narrow { 4. } else { 6. }))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(transparent_black())
                .flex()
                .items_center()
                .gap(px(if compact { 3. } else { 4. }))
                .text_size(px(style::SMALL))
                .child(tracked(&self.frame, control.into(), false))
                .when(live, |chip| {
                    chip.tab_index(0)
                        .cursor_pointer()
                        .focus(move |s| s.border_color(rgb(p.focus)))
                        .on_click(cx.listener(|this, _, w, cx| this.toggle_picker(w, cx)))
                        .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            this.toggle_picker(w, cx);
                        }))
                })
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .when(!live, |row| row.opacity(0.6))
            .child(
                chip("agent-picker-model", "picker")
                    .flex_1()
                    .aria_label(description)
                    .tooltip(move |_, cx| {
                        cx.new(|_| ComposerModelTip {
                            model: model.clone(),
                            palette: p,
                        })
                        .into()
                    })
                    .bg(rgb(fill))
                    .text_color(rgb(p.muted))
                    .when(live, |chip| chip.hover(move |s| s.text_color(rgb(p.text))))
                    .when(self.picker_open, |c| c.text_color(rgb(p.text)))
                    .when_some(harness, |c, mark| {
                        c.child(thread_list::harness_icon(&mark, 14., fill, p))
                    })
                    .child(
                        div()
                            .debug_selector(|| "composer-model".into())
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .child(runs_on),
                    )
                    .when_some(effort, |c, label| {
                        c.child(
                            div()
                                .debug_selector(|| "composer-effort".into())
                                .flex_none()
                                .max_w(px(84.))
                                .truncate()
                                .child(format!("· {label}")),
                        )
                    })
                    .when(!narrow || mode.is_none(), |c| {
                        c.child(
                            div()
                                .flex_none()
                                .child(icon("chevron-down", p.muted, if compact { 9. } else { 12. })),
                        )
                    }),
            )
            .when_some(mode, |row, mode| {
                let name = agent::mode_name(&mode, state.modes());
                let tip = name.clone();
                let access = chip("agent-picker-mode", "mode")
                    .aria_label(name.clone())
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                    .flex_none()
                    .max_w(gpui::relative(0.53));
                let label = div()
                    .debug_selector(|| "composer-access".into())
                    .min_w_0()
                    .truncate()
                    .child(name);
                row.child(if full_access {
                    access
                        .bg(rgb(style::mix(p.canvas, p.warning(), 0.16)))
                        .text_color(rgb(p.warning()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(div().flex_none().child(icon("shield-off", p.warning(), 13.)))
                        .child(label)
                        .child(div().flex_none().child(icon("chevron-down", p.warning(), 12.)))
                } else {
                    access
                        .bg(rgb(fill))
                        .text_color(rgb(p.muted))
                        .when(live, |chip| chip.hover(move |s| s.text_color(rgb(p.text))))
                        .child(label)
                        .child(
                            div()
                                .flex_none()
                                .child(icon("chevron-down", p.muted, if compact { 9. } else { 12. })),
                        )
                })
            })
    }

    fn current_settings(
        &self,
        state: &agent::AgentState,
        short: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pending = state.pending_move().is_some();
        let title = if pending { "Next message" } else { "Current settings" };
        let mut details = String::new();
        if let Some(effort) = state.shown_effort().filter(|level| !level.is_empty()) {
            let label = state.effort_label(state.shown_model().as_deref(), &effort);
            let _ = write!(details, " · {label} effort");
        }
        let mode = state.shown_mode();
        let warning = mode.as_deref().is_some_and(unrestricted_writes);
        if let Some(mode) = mode {
            details.push_str(" · ");
            details.push_str(&agent::mode_name(&mode, state.modes()));
        }
        let label = format!("{title}{details}");
        let summary = if short && !pending && !details.is_empty() {
            format!("Current{details}")
        } else {
            label.clone()
        };
        let toggle = |this: &mut Self, cx: &mut Context<Self>| {
            let settings = &mut this.picker_harness.show_current_settings;
            *settings = !*settings;
            cx.notify();
        };
        div()
            .id("picker-current-settings")
            .role(Role::Button)
            .aria_label(label)
            .aria_description("Change effort and mode for the next message")
            .aria_expanded(self.picker_harness.show_current_settings)
            .relative()
            .w_full()
            .min_h(px(28.))
            .px(px(6.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(style::SMALL))
            .text_color(rgb(p.muted))
            .cursor_pointer()
            .border_1()
            .border_color(transparent_black())
            .focus(move |s| s.border_color(rgb(p.focus)))
            .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
            .child(disclosure_icon(
                self.picker_harness.show_current_settings,
                style::accent_ink(p),
            ))
            .when(warning, |row| row.child(icon("shield-off", p.warning(), 13.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(warning, |label| label.text_color(rgb(p.warning())))
                    .child(summary),
            )
            .child(tracked(&self.frame, "picker-current-settings".into(), false))
            .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                cx.stop_propagation();
                toggle(this, cx);
            }))
    }

    pub(super) fn picker_panel(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let [panel_scroll, lists_scroll, providers_scroll, models_scroll] = window
            .use_state(cx, |_, _| std::array::from_fn(|_| ScrollHandle::new()))
            .read(cx)
            .clone();
        let state = &controller.state;
        let locked = state.mode_locked();
        let current = state.shown_model();
        let query = self.picker_search.read(cx).text().trim().to_lowercase();
        let searching = !query.is_empty();
        let harnesses = state.picker_instances();
        let offering: Vec<_> = harnesses
            .iter()
            .copied()
            .filter(|inst| state.picker_offers(&inst.config.id))
            .collect();
        let harness = state.picker_instance(self.picker_harness.id.as_deref());
        let harness_name = |inst: &HarnessInstanceStatus| rows::instance_name(inst, state.instances());
        let harness_id = harness.map(|inst| inst.config.id.as_str());
        let active = state.active_instance();
        // The thread's Model is ticked only among the Models of its harness.
        let on_active = harness_id.is_none() || harness_id == active;
        // Use the selected harness's offered models once known, or the drawer's model list if none.
        let offered: Option<&[agent::types::ModelInfo]> = match harness_id {
            Some(id) => state.offer_models(id),
            None => Some(state.models()),
        };
        let providers = agent::providers(offered.unwrap_or_default());
        let provider = self
            .picker_harness
            .provider
            .clone()
            .filter(|id| providers.iter().any(|each| &each.id == id))
            .or_else(|| {
                let model = current.as_deref().filter(|_| on_active)?;
                offered?
                    .iter()
                    .find(|m| m.id == model)
                    .map(|m| m.provider.clone().unwrap_or_default())
            })
            .or_else(|| providers.first().map(|each| each.id.clone()))
            .unwrap_or_default();
        let pick = |instance: Option<&str>, model: &str| match instance {
            Some(instance) => Run::PickInstanceModel {
                instance: instance.to_string(),
                model: model.to_string(),
            },
            None => Run::PickModel(model.to_string()),
        };
        let selected = style::mix(p.elevated(), p.focus, if p.is_dark() { 0.14 } else { 0.1 });
        let heading = |text: &'static str| {
            div()
                .id(text)
                .role(Role::Heading)
                .aria_label(text)
                .px(px(8.))
                .pb(px(4.))
                .text_size(px(style::SMALL))
                .line_height(px(PICKER_HEADING))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.muted))
                .child(text)
        };
        let note = |text: String| {
            div()
                .flex_none()
                .px(px(8.))
                .py(px(4.))
                .text_size(px(style::SMALL))
                .line_height(px(18.))
                .text_color(rgb(p.muted))
                .child(text)
        };
        let mut focused_move = None;
        let mut row = |id: String,
                       control: String,
                       label: String,
                       detail: Option<String>,
                       hint: Option<&str>,
                       on: bool,
                       run: Run,
                       window: &mut Window,
                       cx: &mut Context<Self>| {
            let name = detail
                .as_ref()
                .map_or_else(|| label.clone(), |source| format!("{label} · {source}"));
            let tip = hint.map_or_else(|| name.clone(), |hint| format!("{name}\n{hint}"));
            div()
                .id(SharedString::from(id))
                .role(Role::Button)
                .aria_label(name)
                .when_some(hint, |r, hint| r.aria_description(hint.to_string()))
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .aria_disabled(locked)
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                .relative()
                .flex_none()
                .w_full()
                .h(px(if detail.is_some() { 42. } else { style::CONTROL }))
                .px(px(8.))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(style::UI))
                .text_color(rgb(p.text))
                .when(on, |r| r.bg(rgb(selected)).font_weight(FontWeight::SEMIBOLD))
                .when(!locked, gpui::Styled::cursor_pointer)
                .when(!locked && !on, |r| {
                    r.text_color(rgb(style::accent_ink(p)))
                        .font_weight(FontWeight::MEDIUM)
                        .hover(move |s| s.bg(rgb(p.surface)))
                })
                .border_1()
                .border_color(transparent_black())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .line_height(px(18.))
                        .child(div().w_full().truncate().text_ellipsis_middle().child(label))
                        .when_some(detail, |text, detail| {
                            text.child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .line_height(px(16.))
                                    .text_size(px(style::SMALL))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(rgb(p.muted))
                                    .child(detail),
                            )
                        }),
                )
                .when(on, |r| r.child(div().flex_none().child(icon("check", p.focus, 14.))))
                .child(tracked(&self.frame, control, false))
                .when(!locked, |button| {
                    let (button, focus) = track_picker_focus(button, window, cx);
                    if focus.focused {
                        focused_move = hint.map(str::to_owned);
                    }
                    let button = button
                        .focus(move |s| s.border_color(rgb(p.focus)))
                        .when(focus.reveal, |b| {
                            b.child(reveal_picker_row(&[&models_scroll, &lists_scroll, &panel_scroll]))
                        });
                    picker_action(button, AgentIntent::Pick(run), cx)
                })
        };

        let height = f32::from(window.viewport_size().height);
        let short = height < 580.;
        let stacked = column < 512.;
        let inline_harness = stacked && short;
        let min_lists = if inline_harness {
            2. * style::CONTROL + PICKER_HEADING + 12.
        } else if searching {
            MIN_LISTS_ROOM
        } else if stacked {
            MIN_LISTS_ROOM + PICKER_HEADING + 6.
        } else {
            MIN_LISTS_ROOM - style::CONTROL
        };
        let mut harness_rail = div()
            .flex_none()
            .flex()
            .gap(px(2.))
            .when(stacked, |d| d.w_full().items_center().flex_wrap())
            .when(!stacked, |d| d.w(px(172.)).flex_col())
            .child(
                heading("Harness")
                    .when(stacked && !short, gpui::Styled::w_full)
                    .when(inline_harness, |d| d.px(px(4.)).pb_0()),
            );
        let stays_on = state
            .instances()
            .iter()
            .find(|inst| Some(inst.config.id.as_str()) == state.thread_instance())
            .map(harness_name)
            .or_else(|| state.thread_harness_name().map(str::to_owned))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "another harness".into());
        for inst in &harnesses {
            let id = inst.config.id.clone();
            let name = harness_name(inst);
            let offers = state.picker_offers(&id);
            let position = harness_position(state, &id);
            let on = !searching && Some(id.as_str()) == harness_id;
            let says = if !offers {
                if locked {
                    format!("{name}  ·  Wait for the current turn to finish to move this thread")
                } else if let Some(trouble) = instance_trouble(inst, state.offer_models(&id).is_some()) {
                    format!("{name}  ·  {trouble}")
                } else {
                    format!("{name}  ·  This thread is on {stays_on}")
                }
            } else if let Some(trouble) = instance_trouble(inst, state.offer_models(&id).is_some()) {
                format!("{name}  ·  {trouble}")
            } else {
                name.clone()
            };
            let tip = if let Some(label) = position {
                format!("{says} · {label} harness")
            } else {
                says.clone()
            };
            let pick = id.clone();
            harness_rail = harness_rail.child(
                div()
                    .id(SharedString::from(format!("picker-harness-{id}")))
                    .role(Role::Button)
                    .aria_label(says)
                    .when_some(position, |r, label| r.aria_description(format!("{label} harness")))
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .aria_disabled(!offers)
                    .relative()
                    .flex_none()
                    .h(px(style::CONTROL))
                    .when(stacked, |r| r.max_w(px(172.)))
                    .when(!stacked, gpui::Styled::w_full)
                    .px(px(if inline_harness { 4. } else { 8. }))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .gap(px(if inline_harness { 4. } else { 6. }))
                    .text_size(px(if inline_harness { style::SMALL } else { style::UI }))
                    .text_color(rgb(p.muted))
                    .border_1()
                    .border_color(transparent_black())
                    .when(on, |r| {
                        r.bg(rgb(selected))
                            .text_color(rgb(p.text))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(offers, |r| {
                        r.cursor_pointer()
                            .map(|b| reveal_on_focus(b, &[&lists_scroll, &panel_scroll], window, cx))
                            .focus(move |s| s.border_color(rgb(p.focus)))
                    })
                    .when(offers && !on, |r| r.hover(move |s| s.bg(rgb(p.surface))))
                    // A harness the thread cannot move to is there to be seen.
                    .when(!offers, |r| r.opacity(0.38))
                    .child(thread_list::harness_icon(
                        &rows::instance_mark(inst, state.instances()),
                        16.,
                        if on { selected } else { p.elevated() },
                        p,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .when(!stacked, gpui::Styled::flex_1)
                            .child(name),
                    )
                    .when_some(position, |r, label| {
                        r.child(
                            div()
                                .flex_none()
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .child(label),
                        )
                    })
                    .child(tracked(&self.frame, format!("picker-harness:{id}"), false))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                    .on_click({
                        let pick = pick.clone();
                        cx.listener(move |this, _, _, cx| {
                            if offers {
                                this.pick_harness(pick.clone(), cx);
                            }
                        })
                    })
                    .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                        cx.stop_propagation();
                        if offers {
                            this.pick_harness(pick.clone(), cx);
                        }
                    })),
            );
        }

        let show_providers = providers.len() > 1 || providers.first().is_some_and(|p| !p.id.is_empty());
        let rail = div()
            .flex_none()
            .w(px((column * 0.24).clamp(122., 148.)))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(heading("Provider"));
        let mut provider_list = div()
            .id("agent-picker-providers")
            .track_scroll(&providers_scroll)
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.));
        for each in &providers {
            let on = !searching && each.id == provider;
            let pick = each.id.clone();
            let name = each.name.clone();
            provider_list = provider_list.child(
                div()
                    .id(SharedString::from(format!("picker-provider-{}", each.id)))
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(name.clone(), p)).into())
                    .relative()
                    .flex_none()
                    .w_full()
                    .h(px(style::CONTROL))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(style::UI))
                    .when(on, |r| {
                        r.bg(rgb(selected))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                    })
                    .when(!on, |r| {
                        r.text_color(rgb(p.muted)).hover(move |s| s.text_color(rgb(p.text)))
                    })
                    .map(|b| reveal_on_focus(b, &[&providers_scroll, &lists_scroll, &panel_scroll], window, cx))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .child(div().w_full().text_ellipsis().child(each.name.clone()))
                    .child(tracked(&self.frame, format!("picker-provider:{}", each.id), false))
                    .on_click({
                        let pick = pick.clone();
                        cx.listener(move |this, _, _, cx| this.pick_provider(pick.clone(), cx))
                    })
                    .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                        cx.stop_propagation();
                        this.pick_provider(pick.clone(), cx);
                    })),
            );
        }
        let rail = rail.child(provider_list);

        let search_focused = self.picker_search.focus_handle(cx).is_focused(window);
        let had_search_focus = window.use_state(cx, |_, _| std::cell::Cell::new(false));
        if !had_search_focus.read(cx).replace(search_focused) && search_focused {
            panel_scroll.set_offset(Point::default());
            lists_scroll.set_offset(Point::default());
        }
        let mut models = div()
            .id("agent-picker-models")
            .track_scroll(&models_scroll)
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.));
        let shortcuts = || {
            let hint = if searching {
                "Esc closes"
            } else {
                "Esc closes · Type /model, /effort or /mode"
            };
            div()
                .id("picker-shortcuts")
                .role(Role::Label)
                .aria_label(hint)
                .flex_none()
                .text_size(px(style::META))
                .line_height(px(16.))
                .text_color(rgb(p.muted))
                .child(hint)
        };
        let search = div()
            .w_full()
            .px(px(8.))
            .pt(px(if short { 4. } else { 8. }))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(30.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(p.surface))
                    .border_1()
                    .border_color(if search_focused {
                        rgb(p.focus).into()
                    } else {
                        transparent_black()
                    })
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(div().flex_none().child(icon("search", p.muted, 14.)))
                    .child(div().flex_1().min_w_0().child(self.picker_search.clone())),
            )
            .when(!stacked, |row| row.child(shortcuts().pr(px(4.))));
        let browse_hint = if searching {
            None
        } else {
            picker_move_hint(state, harness_id, harness.map(harness_name).as_deref(), stacked)
        };
        if searching {
            let groups: Vec<(Option<&HarnessInstanceStatus>, &[agent::types::ModelInfo])> = if offering.is_empty() {
                vec![(None, state.models())]
            } else {
                offering
                    .iter()
                    .map(|inst| (Some(*inst), state.offer_models(&inst.config.id).unwrap_or_default()))
                    .collect()
            };
            let mut found = false;
            for (inst, offer) in groups {
                let of = inst.map(|inst| inst.config.id.as_str());
                let source = inst.map(harness_name);
                let hits: Vec<_> = offer
                    .iter()
                    .filter(|m| model_matches(m, source.as_deref(), &query))
                    .collect();
                if hits.is_empty() {
                    continue;
                }
                found = true;
                let hint = picker_move_hint(state, of, source.as_deref(), stacked);
                for model in hits {
                    let id = match of {
                        Some(of) => format!("picker-search-{}-{of}-{}", of.len(), model.id),
                        None => format!("picker-search-{}", model.id),
                    };
                    let control = match of.filter(|of| Some(*of) != harness_id) {
                        Some(of) => format!("picker-model:{of}:{}", model.id),
                        None => format!("picker-model:{}", model.id),
                    };
                    let provider = model.provider_name.as_deref().filter(|name| !name.trim().is_empty());
                    let detail = match (provider, source.as_deref()) {
                        (Some(provider), Some(harness)) => Some(format!("{provider} · {harness}")),
                        _ => provider.or(source.as_deref()).map(str::to_owned),
                    };
                    models = models.child(row(
                        id,
                        control,
                        model.label().to_string(),
                        detail,
                        hint.as_deref(),
                        (of.is_none() || of == active) && current.as_deref() == Some(model.id.as_str()),
                        pick(of, &model.id),
                        window,
                        cx,
                    ));
                }
            }
            if !found {
                models = models.child(note("No Model has that in its name.".to_string()));
            }
        } else {
            let of_provider: Vec<_> = offered
                .unwrap_or_default()
                .iter()
                .filter(|m| m.provider.as_deref().unwrap_or_default() == provider)
                .collect();
            for model in &of_provider {
                models = models.child(row(
                    format!("picker-model-{}", model.id),
                    format!("picker-model:{}", model.id),
                    model.label().to_string(),
                    None,
                    browse_hint.as_deref(),
                    on_active && current.as_deref() == Some(model.id.as_str()),
                    pick(harness_id, &model.id),
                    window,
                    cx,
                ));
            }
            if of_provider.is_empty() {
                let trouble = harness.and_then(|inst| instance_trouble(inst, offered.is_some()));
                models = models.child(note(
                    if let Some(error) = state.modes_error().map(str::to_string).filter(|_| on_active) {
                        error
                    } else if let Some(trouble) = trouble {
                        trouble.to_string()
                    } else if offered.is_none() || (on_active && (state.modes_loading() || !state.offer_known())) {
                        "Asking the harness for its Models…".to_string()
                    } else {
                        state.no_models_message(harness_id)
                    },
                ));
            }
        }

        let mut choice =
            |id: String, control: String, label: String, on: bool, caution: bool, run: Run, cx: &mut Context<Self>| {
                let ink = if on && caution { p.warning() } else { p.text };
                div()
                    .id(SharedString::from(id))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .aria_disabled(locked)
                    .relative()
                    .flex_none()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(style::UI))
                    .when(on && caution, |c| {
                        c.bg(rgb(style::mix(p.canvas, p.warning(), 0.18)))
                            .child(icon("shield-off", p.warning(), 13.))
                    })
                    .when(on && !caution, |c| c.bg(rgb(selected)))
                    .when(on, |c| c.font_weight(FontWeight::SEMIBOLD).text_color(rgb(ink)))
                    .when(!on, |c| c.text_color(rgb(p.muted)))
                    .when(!locked, |c| {
                        c.cursor_pointer().hover(move |s| s.text_color(rgb(p.text)))
                    })
                    .border_1()
                    .border_color(transparent_black())
                    .child(label)
                    .when(on, |c| {
                        c.child(icon("check", if caution { p.warning() } else { p.focus }, 12.))
                    })
                    .child(tracked(&self.frame, control, false))
                    .when(!locked, |button| {
                        let button = reveal_on_focus(button, &[&panel_scroll], window, cx)
                            .focus(move |s| s.border_color(rgb(p.focus)));
                        picker_action(button, AgentIntent::Pick(run), cx)
                    })
            };

        let effort = state.shown_effort();
        let levels = current
            .as_deref()
            .and_then(|model| state.efforts_for(model))
            .map_or_default(<[_]>::to_vec);
        let effort_heading = if on_active { "Effort" } else { "Current effort" };
        let mut efforts = div()
            .w_full()
            .flex()
            .gap(px(2.))
            .flex_wrap()
            .items_center()
            .child(heading(effort_heading).pb(px(0.)));
        for level in &levels {
            let label = if level.name.trim().is_empty() {
                state.effort_label(current.as_deref(), &level.id)
            } else {
                level.name.clone()
            };
            efforts = efforts.child(choice(
                format!("picker-effort-{}", level.id),
                format!("picker-effort:{}", level.id),
                label,
                effort.as_deref() == Some(level.id.as_str()),
                false,
                Run::PickEffort(level.id.clone()),
                cx,
            ));
        }
        if levels.is_empty() {
            let label = effort.as_deref().filter(|level| !level.is_empty()).map_or_else(
                || "No levels listed".into(),
                |level| state.effort_label(current.as_deref(), level),
            );
            efforts = efforts.child(
                div()
                    .id("picker-current-effort")
                    .role(Role::Status)
                    .aria_label(format!("{effort_heading}, {label}"))
                    .min_w_0()
                    .px(px(8.))
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .text_ellipsis()
                    .child(label),
            );
        }

        let mode = state.shown_mode();
        let mut modes = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .child(heading(if on_active { "Mode" } else { "Current mode" }).pb(px(0.)));
        for id in state.picker_modes() {
            modes = modes.child(choice(
                format!("picker-mode-{id}"),
                format!("picker-mode:{id}"),
                agent::mode_name(id, state.modes()),
                mode.as_deref() == Some(id),
                unrestricted_writes(id),
                Run::PickMode(id.to_string()),
                cx,
            ));
        }

        let switch = harness_id
            .filter(|_| !searching)
            .and_then(|id| state.free_models_instance(id));
        let mut reveal_sources = false;
        let mut source_tab = |button, cx: &mut Context<Self>| {
            let (button, focus) = track_picker_focus(button, window, cx);
            reveal_sources |= focus.reveal;
            button
        };
        let hosted = switch.map(|inst| {
            picker_action(
                free_models_switch("picker-free-models", inst, state.instances(), p)
                    .map(|b| source_tab(b, cx))
                    .child(tracked(&self.frame, "toggle-free-models".into(), false)),
                AgentIntent::Pick(Run::SetFreeModels {
                    instance: inst.config.id.clone(),
                    enabled: !inst.config.free_hosted_models,
                }),
                cx,
            )
        });
        let (settings_label, settings_intent) = if let Some(project) = state.draft_project() {
            (
                "Project settings",
                AgentIntent::Action(ThreadAction::OpenSettings {
                    page: Some(crowbar_protocol::lever::project_settings_page(&project.id)),
                }),
            )
        } else {
            ("Lever Settings", AgentIntent::Pick(Run::Settings))
        };
        let settings = picker_action(
            settings_control("picker-settings", settings_label, hosted.is_some(), column, p)
                .map(|b| source_tab(b, cx))
                .child(tracked(&self.frame, "picker-settings".into(), false)),
            settings_intent,
            cx,
        );
        let sources = model_sources(hosted, settings, p)
            .pb(px(if short { 0. } else { 4. }))
            .when(reveal_sources, |row| row.child(reveal_picker_row(&[&panel_scroll])));
        let move_hint = if searching { focused_move } else { browse_hint };
        let summarize_settings = !locked && (searching || move_hint.is_some());
        let settings_collapsed = summarize_settings && !self.picker_harness.show_current_settings;
        let show_effort = !summarize_settings || !levels.is_empty() || effort.as_deref().is_none_or(str::is_empty);
        let harnesses = (!searching && !harnesses.is_empty()).then_some(harness_rail);
        let (above, beside) = if stacked { (harnesses, None) } else { (None, harnesses) };
        let columns = div()
            .w_full()
            .flex_1()
            .min_h(px(PICKER_HEADING + 6. + style::CONTROL))
            .flex()
            .gap(px(8.))
            .children(beside)
            .when(!searching && show_providers, |d| d.child(rail))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(heading("Model"))
                    .child(models),
            );
        div()
            .id("agent-picker")
            .debug_selector(|| "picker-panel".into())
            .h(px(picker_panel_height(height)))
            .track_scroll(&panel_scroll)
            .w_full()
            .min_h_0()
            .overflow_y_scroll()
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(style::mix(p.elevated(), p.line, 0.4)))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, w, cx| this.close_picker(true, w, cx)))
            .child(search.flex_none())
            .child(
                div()
                    .id("agent-picker-lists")
                    .debug_selector(|| "picker-lists".into())
                    .track_scroll(&lists_scroll)
                    .flex_1()
                    .min_h(px(min_lists))
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .py(px(if short {
                        4.
                    } else if stacked {
                        8.
                    } else {
                        12.
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(if short { 4. } else { 8. }))
                    .when(locked, |d| d.opacity(0.55))
                    .children(above)
                    .child(columns),
            )
            .when_some(move_hint, |d, hint| {
                d.child(
                    div()
                        .id("picker-move-hint")
                        .flex_none()
                        .role(Role::Status)
                        .aria_label(hint.clone())
                        .mx(px(8.))
                        .rounded(px(style::RADIUS_M))
                        .px(px(8.))
                        .py(px(if short { 4. } else { 8. }))
                        .bg(rgb(style::mix(p.elevated(), p.accent, 0.07)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(style::SMALL))
                        .line_height(px(18.))
                        .text_color(rgb(p.text))
                        .child(div().flex_none().child(icon("swap", p.muted, 14.)))
                        .child(div().flex_1().min_w_0().child(hint)),
                )
            })
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .px(px(8.))
                    .py(px(match (short, settings_collapsed) {
                        (true, true) => 0.,
                        (false, false) => 8.,
                        _ => 4.,
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .when(locked, |d| d.opacity(0.55))
                    .when(summarize_settings, |d| {
                        d.child(reveal_on_focus(
                            self.current_settings(state, short, p, cx),
                            &[&panel_scroll],
                            window,
                            cx,
                        ))
                    })
                    .when(!settings_collapsed, |d| {
                        d.when(show_effort, |d| d.child(efforts)).child(modes).when_some(
                            mode.as_deref().and_then(crowbar_protocol::lever::AccessMode::parse),
                            |row, policy| {
                                row.child(
                                    div()
                                        .text_size(px(style::SMALL))
                                        .text_color(rgb(p.muted))
                                        .child(policy.description()),
                                )
                            },
                        )
                    }),
            )
            .when(locked, |d| {
                d.child(
                    div()
                        .flex_none()
                        .w_full()
                        .px(px(16.))
                        .pb(px(6.))
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child("The Agent is working on this thread. These can change once it stops."),
                )
            })
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .px(px(8.))
                    .pt(px(if short { 0. } else { 4. }))
                    .pb(px(4.))
                    .when(switch.is_some(), |footer| {
                        footer
                            .rounded_b(px(style::RADIUS_L - 1.))
                            .bg(rgb(style::mix(p.elevated(), p.surface, 0.65)))
                    })
                    .when_some(state.project_sources(), |footer, fields| {
                        footer.child(project_sources(fields, p))
                    })
                    .child(sources)
                    .when(stacked, |footer| {
                        footer.child(shortcuts().px(px(6.)).pt(px(if short { 0. } else { 4. })))
                    }),
            )
    }
}
