// SPDX-License-Identifier: MIT
//! GPUI rendering for [`AgentSurface`] from an [`AgentRenderSnapshot`].
//! Performs zero Lever IPC and zero `Model`/entity mutations during paint
//! (only clears the view-local scroll flag and publishes prepaint control
//! bounds to `agent_view`).

pub(super) use gpui::{prelude::*, *};

pub(super) use super::{
    AGENT_HEADER_HEIGHT, AgentSurface, ControlFrame, ProjectStep, ShimmerArea, bar_mark_asset, code, columns,
    controls_behind, controls_on_display, project_sources, rows, should_answer_with_alt_digit,
    should_take_composer_enter,
    style::{self, Layout},
    takes_presses, thread_list, track_shimmer, tracked,
};
pub(super) use crate::{
    agent::{
        self, AgentIntent, AgentRenderSnapshot, ClipboardShareMode, ShareMenuKind, ShareScope, ThreadAction,
        VisualShareMode, VisualShareTarget, display_folder_path,
        slash::{Menu, MenuKind, Run},
        validate_project_form,
    },
    composer, drawer_place, markdown,
    theme::{Palette, literal_font},
    ui::{Next, Previous, SendMessage, icon},
};

pub(crate) use subagent_pane::subagent_owns_ask;

/// The most rows of a list shown at once. A longer list moves with the keys.
pub(super) const LIST_ROWS: usize = 10;
const CLOCK_DOT_GAP: f32 = 4.;

/// Single source of truth for whether the docked ask panel is currently visible
/// (used by both rendering and `Alt+digit` / bare-digit shortcut dispatch).
pub(crate) fn docked_ask_visible(picker_open: bool, menu_open: bool) -> bool {
    !picker_open && !menu_open
}

fn thread_progress(status: &'static str, p: Palette) -> impl IntoElement {
    div()
        .id("thread-progress")
        .role(Role::Status)
        .aria_label(status)
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(p.interface.px(style::SMALL))
        .text_color(rgb(p.focus))
        .child(style::state_dot(p.focus))
        .child(status)
}

fn disclosure_icon(expanded: bool, color: u32) -> Svg {
    icon(if expanded { "chevron-down" } else { "chevron-right" }, color, 12.).flex_none()
}

fn tabular_font(face: crowbar_ui::Typeface) -> Font {
    let mut font = literal_font(face);
    std::sync::Arc::make_mut(&mut font.features.0).push(("tnum".into(), 1));
    font
}

mod asks;
mod attachments;
mod beside;
mod changes;
mod chrome;
mod closing;
mod controls;
mod decisions;
mod evidence;
mod forks;
mod generated_image;
mod lightbox;
mod link_notice;
mod markdown_view;
mod notes;
mod picker;
mod places;
mod private_input;
mod question_record;
mod quotes;
mod shares;
pub(super) mod shimmer;
mod side;
mod subagent_pane;
mod tasks;
#[cfg(test)]
mod tests;
mod tray;
mod turn;
mod videos;
mod viewed_images;
mod viewer;
mod work_folders;

use super::{
    focus::{DecisionButton, DecisionFocus, HeaderMenuFocus, activate_button, activate_once, activate_with_source},
    reading::{NEWEST_HEIGHT, ReadingColumn},
};
use chrome::{HeaderContext, View, action_notice, wait_heading};
#[cfg(test)]
use chrome::{WaitTone, bar_offers_new_thread, wait_countdown, wait_detail_line, wait_icon, wait_line};
use controls::ThreadFade;
#[cfg(test)]
pub(super) use controls::button_colors;
#[cfg(test)]
use markdown_view::{BubbleBlock, bubble_quotes, link_place, parse_bubble_blocks, quote_pictures, quote_source_line};
use picker::{ActSays, act_says, folder_rows, shown_list, stepped_row};
#[cfg(test)]
use picker::{
    SettingsLine, instance_trouble, model_matches, picker_panel_height, settings_line, short_model_name, typed_path,
};
use quotes::quote_writing_takes_keys;
#[cfg(test)]
use quotes::{
    QuoteLine, anchor_visible_in_area, picture_column, picture_removable, picture_size, place_in_rect, preview_snippet,
    quote_lines, tray_height, tray_row_frame, tray_stack, tray_window,
};
pub(crate) use quotes::{TRAY_ROWS, UNDO_OFFER, edit_stands};
use shares::{initial_visual_share_row, visual_share_scroll_child_index};
use std::rc::Rc;
#[cfg(test)]
use turn::failure_summary;
use turn::{TurnView, title_adds_to_path};

impl AgentSurface {
    pub(crate) fn after_next_draw(&self, window: &Window, ready: impl FnOnce(&mut App) + 'static) {
        let frame = Rc::downgrade(&self.frame);
        window.on_next_frame(move |window, _| {
            if let Some(frame) = frame.upgrade() {
                frame.borrow_mut().after_draw = Some(Box::new(ready));
                window.refresh();
            }
        });
    }

    fn history_notice(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let link = self.navigation().history_to_load(state)?;
        let harness = state
            .pending_move()
            .map_or_else(|| state.thread_harness_name(), |m| Some(m.from_harness_name.as_str()))
            .filter(|s| !s.trim().is_empty() && s.chars().count() <= 24 && !s.contains(char::is_control))
            .unwrap_or("the harness");
        let status = if state.loading() {
            "Loading history…".to_owned()
        } else if state.turns().is_empty() {
            format!("Messages are still in {harness}.")
        } else {
            format!("Newer messages may be available in {harness}.")
        };
        Some(
            div()
                .w_full()
                .max_w(px(column))
                .mx_auto()
                .flex_none()
                .px(px(style::GUTTER))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .id("history-status")
                        .role(Role::Status)
                        .aria_label(status.clone())
                        .min_w_0()
                        .flex_1()
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(18.))
                        .text_color(rgb(p.muted))
                        .child(status),
                )
                .when(!state.loading(), |row| {
                    row.child(
                        self.button(
                            "load-history",
                            "Load history",
                            ThreadAction::LoadHistory(link.clone()),
                            state.connected() && !state.is_busy() && !controller.project.saving,
                            p,
                            cx,
                        )
                        .flex_none(),
                    )
                }),
        )
    }

    fn reveal_hidden_choice(&self, cx: &mut Context<Self>) -> bool {
        let frame = self.frame.borrow();
        let Some((id, reveal)) = &frame.menu_choice else {
            return false;
        };
        if frame.controls.iter().any(|(name, _, _)| name == id) {
            return false;
        }
        reveal.set(true);
        cx.notify();
        true
    }

    fn accepts_request_keys(&self, window: &Window, cx: &App) -> bool {
        !(self.scroll.guard_request_keys && self.focus.is_focused(window))
            && !self.browsing_threads(window, cx)
            && !self.input.read(cx).has_context_menu()
            && !self.model.read(cx).agent.header_menu_open()
    }

    fn undo_entry(&self, reviewing: bool, window: &mut Window, cx: &mut Context<Self>) -> FocusHandle {
        let entry = window.use_keyed_state("undo-entry", cx, |_, cx| {
            (cx.focus_handle().tab_stop(true), std::cell::Cell::new(false))
        });
        let (target, previous) = entry.read(cx);
        let returning = previous.replace(reviewing) && !reviewing;
        let target = target.clone();
        if returning && self.focus.is_focused(window) {
            window.focus(&target, cx);
        }
        target
    }

    fn restore_task_focus(&mut self, state: &agent::AgentState, window: &mut Window, cx: &mut Context<Self>) {
        super::focus::TaskFocus::keep_way_back(&mut self.scroll.task_focus, state);
        let Some(saved) = self.scroll.task_focus.last_mut() else {
            return;
        };
        if state.thread() != Some(&saved.parent) || state.list_view() {
            return;
        }
        if !state.loading() && std::mem::take(&mut saved.pending) && self.focus.is_focused(window) {
            cx.on_next_frame(window, |this, w, cx| {
                let Some(saved) = this.scroll.task_focus.last() else {
                    return;
                };
                let state = this.model.read(cx).agent.state();
                if !this.focus.is_focused(w) || state.thread() != Some(&saved.parent) || state.list_view() {
                    return;
                }
                if controls_on_display(&this.frame.borrow(), 0.)
                    .iter()
                    .any(|row| row.id == saved.control)
                {
                    w.focus(&saved.handle, cx);
                } else {
                    this.focus_composer(w, cx);
                }
            });
        }
    }

    fn header_keys(&self) -> Option<Rc<HeaderMenuFocus>> {
        self.scroll.header_menu.clone()
    }

    /// Tab or Shift+Tab: to the request chooser first, then an open menu, the
    /// full-size view or a quote, then the header menu, and otherwise along
    /// the drawer.
    fn tab_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_machine(forward, cx) {
            return;
        }
        if forward && self.focus_paste_choice(window, cx) {
            return;
        }
        if self.navigation().search_open() {
            self.switch_search_scope(window, cx);
            return;
        }
        if self.request_key(if forward { "down" } else { "up" }, window, cx) || self.thread_menu_open() {
            return;
        }
        if self.has_lightbox() {
            self.step_lightbox_focus(forward, window, cx);
            return;
        }
        if self.has_quote_popover() {
            self.step_quote_focus(window, cx);
            return;
        }
        if forward && self.focus.is_focused(window) && self.control_anchor("selection-copy").is_some() {
            window.focus(&self.quote_selection().copy_focus, cx);
            return;
        }
        if let Some(keys) = self.header_keys()
            && self.step_header_menu(&keys, forward, window, cx)
        {
            return;
        }
        self.step_focus(forward, window, cx);
    }

    fn step_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let step = if forward {
            Window::focus_next
        } else {
            Window::focus_prev
        };
        if (!self.showing_changes() && self.scroll.active.is_list())
            || (self.frame.borrow().parent_area.is_some() && self.scroll.beside.is_list())
        {
            self.scroll.pending_steps.push(step);
            cx.notify();
        } else {
            self.move_to_tab_stop(step, window, cx);
        }
    }
}

fn settings_notice(state: &agent::AgentState) -> Option<(&'static str, String)> {
    state.harness_settings_error().map(|title| {
        (
            title,
            "Harnesses are off. Open Lever Settings to see what needs fixing.".into(),
        )
    })
}

fn empty_thread_notice(state: &agent::AgentState) -> Option<(&'static str, String)> {
    if !state.configured() || !state.connected() {
        Some((
            "Agent is not reachable",
            "The Agent is not reachable right now. The drawer reconnects automatically once it is.".into(),
        ))
    } else if state.in_side() {
        Some((
            "Ask in Side",
            "The parent keeps working. Side starts with its access and can work in the same folder. To bring an answer back, select the part you want and choose Add to conversation.".into(),
        ))
    } else if let Some(notice) = settings_notice(state) {
        Some(notice)
    } else if state.no_harness() {
        Some((
            "No harness is on",
            "You can keep editing. Turn on a harness in Lever Settings to send.".into(),
        ))
    } else if state.sign_in_unknown() {
        Some((
            "Lever couldn’t check sign-in",
            "Choose Check harnesses in Lever Settings to try again.".into(),
        ))
    } else if let Some(harness) = state.no_harness_signed_in() {
        Some((
            "No harness is signed in",
            format!(
                "Sign in to {} below to send. You can write your message now, and it stays here.",
                harness.config.name
            ),
        ))
    } else if let Some(reason) = state.missing_model() {
        Some(("No Model available", reason.to_owned()))
    } else if state.no_models_available() {
        Some((
            "No Model available",
            state.no_models_message(state.last_pick_instance()),
        ))
    } else {
        None
    }
}

fn thread_notice(controller: &AgentRenderSnapshot) -> Option<String> {
    let state = &controller.state;
    controller
        .destination_warning()
        .or_else(|| state.error())
        .or_else(|| state.wait_refusal())
        .map(str::to_string)
        .or_else(|| state.draft_problem().filter(|_| !state.no_harness()))
        .or_else(|| {
            if state.turns().is_empty() {
                None
            } else if !state.configured() || !state.connected() {
                Some("The Agent is not reachable. Reconnecting automatically.".into())
            } else if state.no_harness() || state.instance_unusable().is_some() {
                None
            } else {
                state.missing_model().map(str::to_string)
            }
        })
}

fn workspace_notice(message: &'static str, column: f32, p: Palette) -> Div {
    div().absolute().top(px(4.)).left_0().right_0().child(
        div()
            .id("workspace-notice")
            .role(Role::Alert)
            .aria_label(message)
            .w(px(column - 2. * style::GUTTER))
            .mx_auto()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .items_start()
            .gap(px(8.))
            .child(div().flex_none().pt(px(1.)).child(icon("alert", p.warning(), 16.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.text))
                    .child(message),
            ),
    )
}

impl Render for AgentSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            self.scroll.guard_request_keys = false;
        }
        self.scroll.stops.retain_visible(window);
        if (self.stop_focus().focused(window).is_some()
            || self
                .retry_question_focus()
                .is_some_and(|handle| handle.is_focused(window))
            || self
                .scroll
                .task_decision
                .as_ref()
                .is_some_and(|handle| handle.is_focused(window))
            || self
                .frame
                .borrow()
                .transient_controls
                .iter()
                .any(|handle| handle.is_focused(window)))
            && let Some(previous) = window.focused(cx)
        {
            cx.defer_in(window, move |this, w, cx| {
                if previous.is_focused(w) && !previous.is_rendered(w) {
                    let rest = this.model.read(cx).agent.resting_focus();
                    this.apply_view_effect(super::ViewEffect::Focus(rest), Some(w), cx);
                }
            });
        }
        self.restore_search_focus_after_draw(window, cx);
        self.clear_selection_frame_for_render();
        self.let_go_of_previews(window, cx);
        let mut previous = self.frame.take();
        if !self.workspace_previews().active().is_empty() {
            cx.defer_in(window, |this, window, cx| {
                let model = this.model.read(cx);
                let covered = this.has_lightbox()
                    || this.navigation().choosing_request()
                    || this.picker_open
                    || model.agent.header_menu_open()
                    || model.agent.share_menu_open()
                    || model.agent.project_form_open()
                    || model.agent.folder_picker_open()
                    || (this.popped && super::window::agent_window_minimized(&model.snapshot.clients));
                this.scroll.workspace_previews.sync(
                    &this.frame.borrow().preview_tiles,
                    this.popped,
                    covered,
                    |target, cx| {
                        let assignment = &target.assignment;
                        target.current(this.model.read(cx))
                            && [&this.scroll.active, &this.scroll.beside]
                                .iter()
                                .any(|reading| reading.virtualized(&assignment.parent, assignment.turn))
                    },
                    window,
                    cx,
                );
            });
        }
        if let Some(ready) = previous.after_draw.take() {
            cx.defer(ready);
        }
        self.prepare_shimmer_frame(cx);
        let model = self.model.read(cx);
        let active = &model.snapshot.active;
        let behind_picker = model.agent.file_picker_open()
            && !self.popped
            && !active.address.is_empty()
            && active.class == "com.crowbaros.Files"
            && active.output == self.output;
        if previous.behind_file_picker != behind_picker {
            window.set_input_region(if behind_picker { Some(&[]) } else { None });
        }
        if behind_picker {
            self.frame.borrow_mut().behind_file_picker = true;
            if let Ok(mut view) = model.agent_view.lock() {
                view.controls.clear();
                view.behind = None;
                view.list = None;
            }
        }
        if behind_picker || !model.agent.drawer_up() {
            self.live_rows().borrow_mut().clear();
            self.clear_private_inputs(cx);
            self.clear_private_entry(cx);
            return div().size_full();
        }
        let header_keys = self
            .scroll
            .header_menu
            .get_or_insert_with(|| Rc::new(HeaderMenuFocus::new(cx)))
            .clone();
        self.check_private_entry(cx);
        let fitted = self.fit_palette(window, cx);
        let (p, mark_asset, controller, agent_view, mut widths, reduced_motion) = {
            let m = self.model.read(cx);
            (
                fitted,
                bar_mark_asset(m.palette()),
                std::rc::Rc::new(m.agent.render_snapshot()),
                m.agent_view.clone(),
                m.drawer_columns,
                m.preferences.reduced_motion,
            )
        };
        let mark = || ImageSource::Resource(Resource::Embedded(mark_asset.into()));
        let state = &controller.state;
        self.restore_task_focus(state, window, cx);
        self.track_list_target(&previous, state.list_revision(), window, cx);
        let agent = &self.model.read(cx).agent;
        self.navigation_mut().check_search(agent);
        if let Some(effect) = self.navigation_mut().continue_search(agent) {
            cx.defer_in(window, move |this, _, cx| this.apply_effects(vec![effect], None, cx));
        }
        self.reachable = state.configured() && state.connected();
        let shimmer_phase = self.reachable.then(|| self.shimmer_phase(reduced_motion)).flatten();
        self.home.clone_from(&controller.project.browse_home);
        self.app_names = {
            let apps = &self.model.read(cx).apps;
            state
                .turns()
                .iter()
                .flat_map(|t| &t.requests)
                .filter_map(|r| {
                    let id = r.action_card(|_| None)?.app?;
                    let app = apps.iter().find(|a| a.id == id)?;
                    Some((id, app.name.clone()))
                })
                .collect()
        };
        if self.code_thread.as_deref() != state.thread() {
            self.code_thread = state.thread().map(str::to_string);
            self.scroll.composer_tools = false;
            self.unwrapped_code.clear();
            self.copied_code = None;
            self.clear_live_tails();
            self.live_rows().borrow_mut().clear();
            self.reset_selection_for_thread_change(window, cx);
        }
        self.follow_live_rows(state.turns(), controller.open_subagent.as_deref(), cx);
        let archived = match &controller.project.panel {
            agent::controller::ProjectPanel::ArchivedThread { thread, .. } => Some(thread.as_str()),
            _ => None,
        };
        self.read_archived(archived);
        if state.list_view() && archived.is_none() {
            self.reset_selection_for_thread_change(window, cx);
        }
        self.settle_quote_tray(&controller.staged_quotes, cx);
        if self.share_menu_seen != controller.share_menu {
            self.share_menu_seen = controller.share_menu;
            self.share_menu_row = match controller.share_menu {
                Some(ShareMenuKind::Clipboard) if controller.clipboard_share == ClipboardShareMode::Allowance => 1,
                Some(ShareMenuKind::Visual | ShareMenuKind::Use) => {
                    let targets = Self::visual_share_capturable_targets(&controller);
                    let row = initial_visual_share_row(&controller, &targets);
                    if !targets.is_empty() {
                        let active_windows = controller
                            .shareable_windows
                            .iter()
                            .filter(|w| w.workspace == controller.active_workspace)
                            .count();
                        let child_ix = visual_share_scroll_child_index(active_windows, row);
                        let scroll = self.share_menu_scroll.clone();
                        window.on_next_frame(move |window, _| {
                            scroll.scroll_to_item(child_ix);
                            window.refresh();
                        });
                    }
                    row
                }
                _ => 0,
            };
        }
        let show_stop = state.can_stop();
        let needs_choice = state.needs_first_run_card();
        let draft = controller.draft.clone();
        let now = agent::unix_now();
        let showing_project_form = controller.project_form_open;
        let view = if controller.confirm_delete {
            View::Form
        } else if needs_choice {
            View::Choice
        } else if state.list_view() {
            View::List
        } else {
            View::Thread
        };
        let in_thread = view == View::Thread;

        // Compute pixel column width explicitly because GPUI percentage widths do not respect max_w alone.
        let viewport_width: f32 = window.viewport_size().width.into();
        let changes = controller
            .changes
            .as_ref()
            .filter(|v| in_thread && state.thread() == Some(&v.thread));
        let open_subagent = controller
            .open_subagent
            .as_deref()
            .filter(|_| in_thread && changes.is_none())
            .and_then(|id| state.find_subagent(id));
        let parent = controller.parent_state.as_ref().filter(|_| {
            in_thread
                && state.beside_parent().is_some()
                && viewport_width >= style::WIDE_FROM
                && open_subagent.is_none()
        });
        let open_subagent_id = open_subagent.map(|(_, sub)| sub.id.clone());
        if self.scroll.subagent_id != open_subagent_id {
            let working = open_subagent.is_some_and(|(_, sub)| sub.state.is_working());
            self.scroll.subagent = super::reading::Reading::open(state.thread(), working);
            self.scroll.subagent_id = open_subagent_id;
        }
        let target = open_subagent.and_then(|(turn, sub)| {
            if !state.connected()
                || !sub.controls.as_ref().is_some_and(|c| c.steer && !c.stopping)
                || turn.open_requests_of(&sub.id).next().is_some()
            {
                return None;
            }
            sub.target(state.thread()?)
        });
        self.mount_subagent_input(target, &controller.subagent_draft.text, window, cx);
        let subagent_beside = open_subagent.is_some() && viewport_width >= style::WIDE_FROM;
        let subagent_narrow = open_subagent.is_some() && viewport_width < style::WIDE_FROM;
        if subagent_narrow && !self.composer_mounted(window, cx) && self.input.focus_handle(cx).is_focused(window) {
            cx.defer_in(window, |this, w, cx| w.focus(&this.focus, cx));
        }
        if let Some(grab) = self.resize_grab {
            grab.preview(&mut widths);
        }
        let columns = columns::Columns::fit(viewport_width, parent.is_some() || subagent_beside, widths);
        let split = columns.threads.is_some();
        self.navigation_mut().show_list(split || view == View::List);
        if in_thread && !split {
            self.close_sidebar(window, cx);
        }
        let parent_width = columns.parent_width;
        let main_width = columns.main_width;
        let thread_width = if subagent_beside { parent_width } else { main_width };
        let layout = if parent.is_some() || subagent_beside {
            Layout::Single
        } else {
            style::layout_for(viewport_width)
        };
        let header_layout = if split { Layout::Split } else { layout };
        let workspace = state
            .thread()
            .filter(|_| in_thread)
            .and_then(|thread| self.workspace_button(thread, p, window, cx));
        let inline_actions = chrome::header_shows_actions(
            &controller,
            header_layout,
            view == View::Thread && (state.beside_parent().is_some() || subagent_beside),
            thread_width - chrome::workspace_width(workspace.as_ref(), p),
        );
        if inline_actions && (controller.header_menu || header_keys.holds_keyboard(window)) {
            let keys = header_keys.clone();
            cx.defer_in(window, move |this, w, cx| this.fold_header_menu(&keys, w, cx));
        }
        let column = style::column_width(thread_width);
        let room = style::message_room(thread_width, window.viewport_size().height, p);
        let selected = changes.map(|v| v.turn);
        if self.scroll.change_turn != selected {
            self.scroll.changes = ScrollHandle::new();
            self.scroll.change_turn = selected;
        }
        let to_bottom = changes.is_none() && std::mem::take(&mut self.scroll_to_bottom);
        self.scroll.keyboard &= window.last_input_was_keyboard();
        for step in self.scroll.pending_steps.drain(..) {
            self.scroll.keyboard = true;
            cx.defer_in(window, move |this, w, cx| this.move_to_tab_stop(step, w, cx));
        }
        let all = self.has_non_empty_selection() || window.is_a11y_active() || self.scroll.keyboard;
        let reading_column = |width| ReadingColumn {
            width: px(width),
            interface: p.interface,
            mono: p.mono,
        };
        if changes.is_none() {
            self.scroll.active.prepare(
                in_thread.then_some(state),
                reading_column(column),
                controller.place,
                to_bottom,
                all,
                window,
            );
        }
        let reading = if state.list_view() && !split {
            self.list_scroll()
        } else {
            self.thread_scroll()
        }
        .clone();
        if let Some(parent) = parent {
            let follow = self.scroll.beside.near_bottom();
            self.scroll.beside.prepare(
                Some(parent),
                reading_column(parent_width),
                controller.parent_place,
                follow,
                all,
                window,
            );
        }
        if open_subagent.is_some() {
            self.scroll.subagent.prepare(
                Some(state),
                reading_column(style::column_width(main_width)),
                None,
                false,
                true,
                window,
            );
        }
        // The act's row less its gutters, its rule, its kind, and its state.
        self.act_chars = ((column - 2. * style::GUTTER - 14. - 60. - 16. - 56.) / 7.25).max(12.) as usize;
        let composing = in_thread && !controller.confirm_promotion;
        let ask = self.docked_ask(&controller).filter(|_| composing);
        let inline_question = state.task_parent().is_some()
            && ask.is_some_and(|ask| matches!(ask.kind, agent::PendingAskKind::Question(_)) && !ask.collapsed);
        let decision = ask.filter(|ask| !matches!(ask.kind, agent::PendingAskKind::Question(_)));
        let composer_layout = chrome::ComposerLayout::fit(&controller, ask.map(AsRef::as_ref), window, p);
        let compact_composer = composing && composer_layout == chrome::ComposerLayout::ToolsButton;
        if !compact_composer || self.picker_open || controller.menu.is_some() || controller.share_menu.is_some() {
            self.scroll.composer_tools = false;
        }
        let short = style::shorter_than(window, 560., p);
        let changed = match (&self.scroll.decision, ask) {
            (Some(focus), Some(ask)) => !focus.same_panel(ask),
            (None, None) => false,
            _ => true,
        };
        if composing
            && self.scroll.decision.as_ref().is_some_and(|focus| {
                ((changed || (!self.reachable && focus.secret.is_some())) && focus.panel.contains_focused(window, cx))
                    || ((changed || short || !self.reachable) && focus.review.is_focused(window))
            })
            && let Some(previous) = window.focused(cx)
        {
            let interrupted = self
                .scroll
                .decision
                .as_ref()
                .and_then(|focus| focus.secret.as_ref())
                .is_some_and(|form| form.focused(window, cx).is_some());
            cx.defer_in(window, move |this, w, cx| {
                if previous.is_focused(w) {
                    if interrupted {
                        this.focus_after_interruption(w, cx);
                    } else if let Some(focus) = this.decision_focus() {
                        w.focus(&focus.heading, cx);
                    } else {
                        this.focus_composer(w, cx);
                    }
                }
            });
        }
        if changed {
            self.clear_private_inputs(cx);
            self.scroll.decision = ask.map(|ask| DecisionFocus::new(ask.clone(), cx));
        } else if let (Some(focus), Some(ask)) = (&mut self.scroll.decision, ask) {
            focus.shown = ask.clone();
        }
        if let (Some(focus), Some(ask)) = (&mut self.scroll.decision, decision) {
            let visible = !ask.collapsed
                && !showing_project_form
                && controller.folder_picker.is_none()
                && (!subagent_narrow
                    || open_subagent.is_some_and(|(turn, sub)| subagent_pane::subagent_owns_ask(turn, &sub.id, ask)));
            let was_visible = focus.has_form() || !previous.decision_choices.is_empty();
            if let Some(secret) = ask.private_request().filter(|_| visible && self.reachable) {
                if focus.secret.is_none() {
                    focus.secret = super::secret::SecretForm::new(secret, p.to_ui_palette(), cx);
                }
            } else if let Some(form) = focus.secret.take() {
                form.clear(cx);
            }
            if focus.threads.is_none()
                && visible
                && let Some(request) = ask.thread_request()
            {
                let offers = super::thread_choice::Offers::of(&self.model.read(cx).agent);
                focus.threads = Some(super::thread_choice::ThreadForm::new(
                    request,
                    &offers.list,
                    p.to_ui_palette(),
                    cx,
                ));
            }
            if focus.note.is_none()
                && visible
                && let Some(draft) = ask.note_request()
            {
                let revised = self
                    .model
                    .read(cx)
                    .agent
                    .project()
                    .note_drafts
                    .revised(&ask.link)
                    .cloned();
                focus.note = Some(super::notes::NoteForm::suggested(
                    p,
                    revised.as_ref().unwrap_or(draft),
                    cx,
                ));
            }
            focus.show_choices(visible, was_visible, window);
        }
        let compact_thread = in_thread && chrome::short_display(window, p);
        let bottom_padding = if compact_thread {
            4.
        } else if self.picker_open {
            8.
        } else if controller.task_details || inline_question || decision.is_some() {
            12.
        } else {
            24.
        };
        let column_body = move |first: bool, last: bool| {
            div()
                .w(px(column))
                .mx_auto()
                .px(px(style::GUTTER))
                .pt(px(if first { 16. } else { 28. }))
                .when(last, |body| body.pb(px(bottom_padding)))
                .flex()
                .flex_col()
                .gap(px(match view {
                    View::Thread => 28.,
                    View::List => 24.,
                    _ => 16.,
                }))
        };
        let mut body = column_body(true, true);

        let card = || div().w_full().max_w(p.grow(style::CARD_MAX));
        if controller.confirm_delete {
            let target = controller.delete_target.as_deref().or(state.thread());
            let named = target
                .and_then(|id| state.threads().iter().find(|t| t.thread == id))
                .map(|t| rows::row_title_or_untitled(&t.title))
                .or_else(|| {
                    state
                        .title()
                        .map(str::to_string)
                        .filter(|_| controller.delete_target.is_none())
                })
                .or_else(|| controller.delete_target.clone());
            let in_front = controller.delete_target.is_none();
            body = body
                .child(
                    div()
                        .text_size(p.interface.px(style::TITLE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Delete this thread?"),
                )
                .when_some(named, |body, title| {
                    body.child(
                        div()
                            .w_full()
                            .text_size(p.interface.px(style::BODY))
                            .line_height(p.interface.line(style::BODY_LINE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.text))
                            .child(title),
                    )
                })
                .when(controller.deleting_moved_archive, |body| body.child(card()
                    .text_size(p.interface.px(style::BODY))
                    .line_height(p.interface.line(style::BODY_LINE))
                    .text_color(rgb(p.text))
                    .child("The destination may already have this thread. Deletion removes only the archive here.")))
                .child(
                    card()
                        .text_size(p.interface.px(style::BODY))
                        .line_height(p.interface.line(style::BODY_LINE))
                        .text_color(rgb(p.muted))
                        .child(
                            "This removes the draft, messages, answers, notes, saved attachments and record of acts. Lever asks the harness to delete its session. Project files stay in place. You can’t undo deletion or recall messages already sent.",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(self.button(
                            "cancel-thread-delete",
                            "Cancel",
                            ThreadAction::CancelDelete,
                            true,
                            p,
                            cx,
                        ))
                        .child(self.danger_button(
                            "confirm-thread-delete",
                            "Delete thread",
                            ThreadAction::Delete,
                            state.connected() && !(in_front && show_stop),
                            p,
                            cx,
                        )),
                );
        } else if needs_choice && let Some(status) = state.setup_progress() {
            body = body.child(thread_progress(status, p));
        } else if needs_choice {
            let sign_in = state.no_harness_signed_in();
            let unknown = state.sign_in_unknown();
            let (title, says) = if let Some(notice) = settings_notice(state) {
                notice
            } else if state.no_harness() {
                (
                    "No harness is on",
                    "Switch a harness on in Lever Settings to start a thread.".to_owned(),
                )
            } else if unknown {
                (
                    "Lever couldn’t check sign-in",
                    "Choose Check harnesses in Lever Settings to try again.".to_owned(),
                )
            } else if let Some(harness) = sign_in {
                (
                    "No harness is signed in",
                    format!("Sign in to {} in a terminal to start a thread.", harness.config.name),
                )
            } else {
                (
                    "No harness is ready",
                    "Set up a harness in Lever Settings to start a thread.".to_owned(),
                )
            };
            let sign_in = sign_in.map(|harness| {
                let label = if unknown {
                    format!("Sign in to {}", harness.config.name)
                } else {
                    "Sign in".to_owned()
                };
                self.primary_button(
                    "agent-sign-in",
                    "",
                    ThreadAction::SignIn(Some(harness.config.id.clone())),
                    true,
                    p,
                    cx,
                )
                .aria_label(label.clone())
                .min_w_0()
                .max_w_full()
                .child(div().min_w_0().text_ellipsis().child(label))
            });
            let settings = ThreadAction::OpenSettings {
                page: Some("harnesses".into()),
            };
            body = body.child(
                div().pt(px(16.)).w_full().child(
                    card()
                        .p(px(18.))
                        .rounded(px(style::RADIUS_L))
                        .bg(rgb(style::block_fill(p)))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("setup-introduction")
                                .role(Role::Heading)
                                .aria_label(title)
                                .aria_description(says.clone())
                                .text_size(p.interface.px(style::HEADING))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.text))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(p.interface.px(style::UI))
                                .line_height(p.interface.line(20.))
                                .text_color(rgb(p.muted))
                                .child(format!("{says} {}", state.setup_modes())),
                        )
                        .child(div().pt(px(6.)).flex().items_center().flex_wrap().gap(px(8.)).map(
                            |row| match sign_in {
                                Some(button) => row.child(button).child(self.button(
                                    "agent-open-settings",
                                    "Open Lever Settings",
                                    settings,
                                    true,
                                    p,
                                    cx,
                                )),
                                None => row.child(self.primary_button(
                                    "agent-open-settings",
                                    "Open Lever Settings",
                                    settings,
                                    true,
                                    p,
                                    cx,
                                )),
                            },
                        )),
                ),
            );
        } else if state.list_view() {
            if split {
                let free = state.may_leave() && !controller.project.saving;
                let (label, action) = controller
                    .focused_project
                    .as_deref()
                    .and_then(|id| controller.project.get(id))
                    .map_or_else(
                        || ("New thread".to_string(), ThreadAction::New),
                        |project| {
                            (
                                format!(
                                    "New thread in {}",
                                    rows::project_name(project, &controller.project.saved)
                                ),
                                ThreadAction::NewInProject(project.id.clone()),
                            )
                        },
                    );
                body = body.child(
                    div()
                        .pt(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(p.interface.px(style::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("No thread in front"),
                        )
                        .child(
                            div()
                                .text_size(p.interface.px(style::UI))
                                .line_height(p.interface.line(20.))
                                .text_color(rgb(p.muted))
                                .child("Pick a thread from the list, or start a new one."),
                        )
                        .child(
                            div().pt(px(4.)).flex().max_w_full().child(
                                self.primary_button("list-new-thread", "", action, free, p, cx)
                                    .aria_label(label.clone())
                                    .min_w_0()
                                    .max_w_full()
                                    .child(div().min_w_0().text_ellipsis().child(label)),
                            ),
                        ),
                );
            } else {
                body = body.px(px(10.)).pt(px(6.));
                body = body.child(self.thread_rows(&controller, None, p, window, cx));
            }
        } else if let Some(view) = changes {
            let target = self.undo_entry(view.undo.is_some(), window, cx);
            let page = if let Some(stage) = &view.undo {
                self.undo_page(state, view, stage, p, window, cx)
            } else {
                let selection = self.selection_render_ctx(state, &reading, p, cx);
                self.change_page(view, &selection, &target, p, window, cx)
            };
            body = body.pt_0().child(page);
        } else if state.turns().is_empty()
            && let Some(notice) = self.history_notice(&controller, column, p, cx)
        {
            body = body.child(notice.px_0());
        } else if state.turns().is_empty() && (state.is_busy() || state.sending() || state.working()) {
            let status = if state.loading() {
                "Opening thread…"
            } else if state.sending() {
                "Sending message…"
            } else {
                "Working…"
            };
            body = body.child(thread_progress(status, p));
        } else if !state.turns().is_empty() {
            let controller = controller.clone();
            body = self.scroll.active.rows(
                self,
                state.turns().len(),
                window,
                cx,
                move |surface, range, window, cx| {
                    let state = &controller.state;
                    let last = range.end == state.turns().len();
                    let mut body = column_body(range.start == 0, last);
                    let sel_ctx = surface
                        .selection_render_ctx(state, &surface.scroll.active.handle, p, cx)
                        .with_search(surface.navigation().search_hit(state), &surface.scroll.active);
                    let turn_view = TurnView {
                        reading: &surface.scroll.active,
                        log_size: controls::log_size(column, window.viewport_size().height, p),
                        short,
                        compact: layout == Layout::Single || column < 520.,
                        now,
                        palette: p,
                        sel: &sel_ctx,
                        shimmer_phase,
                    };
                    if range.start == 0 {
                        if let Some(before) = state.earlier_before() {
                            body = body.child(surface.button(
                                "earlier-turns",
                                "Show earlier turns",
                                ThreadAction::EarlierTurns,
                                state.connected() && !state.is_busy(),
                                p,
                                cx,
                            ));
                            body = body.children(surface.earlier_task_links(&controller, before, p, cx));
                        }
                        for group in state.earlier_tasks().chunk_by(|a, b| a.group == b.group) {
                            body = body.child(surface.inline_task_group(
                                tasks::TaskRows {
                                    controller: &controller,
                                    parent: state,
                                    palette: p,
                                    now,
                                },
                                group,
                                window,
                                cx,
                            ));
                        }
                    }
                    let mut fork_note = surface.fork_history_note(&controller, p, cx);
                    for turn in &state.turns()[range] {
                        for moved in state.moves().iter().filter(|m| m.turn == turn.turn) {
                            body = body.child(surface.move_divider_committed(state, moved, p));
                        }
                        body = body.child(
                            surface
                                .scroll
                                .active
                                .track(turn.turn, surface.turn(&controller, turn, &turn_view, window, cx)),
                        );
                        if let Some((_, note)) = fork_note.take_if(|(boundary, _)| *boundary == turn.turn) {
                            body = body.child(note);
                        }
                    }
                    if last && let Some(pending) = state.pending_move() {
                        body = body.child(surface.move_divider_pending(state, pending, p));
                    }
                    body
                },
            );
        } else if let Some((title, says)) = empty_thread_notice(state) {
            let settings = if state.in_side() || !state.connected() {
                None
            } else if state.sign_in_unknown() {
                Some("empty-open-settings")
            } else if state.no_harness_signed_in().is_some() {
                None
            } else if state.no_harness() {
                (!state.thread_options_available()).then_some("empty-open-settings")
            } else if state.missing_model().is_some() || state.no_models_available() {
                Some("empty-open-settings-models")
            } else {
                None
            };
            body = body
                .min_h_full()
                .flex_none()
                .justify_center()
                .when(short, |b| b.py(px(8.)))
                .child(
                    card()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(if short { 4. } else { 8. }))
                        .child(
                            div()
                                .id("thread-introduction")
                                .role(Role::Heading)
                                .aria_label(title)
                                .aria_description(says.clone())
                                .text_size(p.interface.px(style::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(p.interface.px(style::UI))
                                .line_height(p.interface.line(20.))
                                .text_color(rgb(p.muted))
                                .child(says),
                        )
                        .when_some(settings, |d, id| {
                            d.child(div().pt(px(4.)).flex().child(self.primary_button(
                                id,
                                "Open Lever Settings",
                                ThreadAction::OpenSettings {
                                    page: Some("harnesses".into()),
                                },
                                true,
                                p,
                                cx,
                            )))
                        }),
                );
        }

        if view == View::Choice && !split && state.list_view() && !controller.project.saved.is_empty() {
            body = body.child(self.thread_rows(&controller, None, p, window, cx));
        }

        let error = if showing_project_form {
            None
        } else {
            thread_notice(&controller)
        };
        let composer_focused = self.input.focus_handle(cx).is_focused(window);
        if !self.browsing_threads(window, cx) {
            self.scroll.composer_focused = composer_focused;
        }
        let this = cx.entity().downgrade();

        let showing_turns = in_thread && changes.is_none();
        let fill_thread =
            !inline_question || !controller.overlaps().is_empty() || (showing_turns && self.scroll.active.is_list());
        if !showing_project_form && !split && state.list_view() {
            self.focus_list_start(window, cx);
        }
        let fade_top = if showing_turns {
            self.scroll.active.fade_top
        } else {
            reading.offset().y < px(-1.)
        };
        let show_newest = showing_turns && self.scroll.active.show_newest;
        let in_column = |strip: Div| strip.w(px(column)).mx_auto();
        let (above, below) = if view == View::List && !split {
            let (above, below) = self.activity_strip(&controller, style::GUTTER, p, window, cx);
            (above.map(in_column), below.map(in_column))
        } else {
            (None, None)
        };
        let reviewing = composer_layout == chrome::ComposerLayout::Question || composer_layout.decision();
        let available = attachments::decision_height(&controller, window, p);
        let tucked =
            compact_composer && (ask.is_some() || self.scroll.composer_tools) && style::shorter_than(window, 180., p);
        let lists_threads = ask.is_some_and(|ask| ask.needs_height());
        let show_header = if reviewing {
            available >= p.grow(if lists_threads { 260. } else { 180. })
        } else {
            !tucked || !attachments::has_material(&controller)
        };
        let show_thread = !reviewing && !tucked;
        let notice = error.map(|err| {
            let limit = if reviewing {
                attachments::decision_notice_height(window, p)
            } else if controller.pending_question.is_some() || lists_threads {
                p.grow(36.)
            } else {
                p.grow(90.)
            };
            let alert = div()
                .id("agent-thread-error")
                .role(Role::Alert)
                .aria_label(err.clone())
                .w_full()
                .max_h(limit)
                .overflow_y_scroll()
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(18.))
                .text_color(rgb(if reviewing { p.warning() } else { p.text }))
                .child(err);
            if reviewing {
                return div()
                    .flex_none()
                    .w(px(column - 2. * style::GUTTER))
                    .mx_auto()
                    .child(alert);
            }
            div().flex_none().w_full().pb(px(4.)).child(
                div()
                    .debug_selector(|| "thread-notice".into())
                    .w(px(column - 2. * style::GUTTER))
                    .mx_auto()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(style::RADIUS_M))
                    .bg(rgb(style::block_fill(p)))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().flex_none().pt(px(1.)).child(icon(
                        "alert",
                        if self.reachable { p.muted } else { p.warning() },
                        16.,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(6.))
                            .child(alert)
                            .when_some(controller.draft_recovery.clone(), |body, recovery| {
                                body.child(self.recovery_button(recovery, p, cx))
                            }),
                    ),
            )
        });
        let (notice, lone_notice) = if show_thread { (notice, None) } else { (None, notice) };
        let main_column = div().relative().flex_1().min_w_0().h_full().flex().flex_col();
        let main = main_column.when(show_header, |main| {
            main.child(self.header(
                &controller,
                HeaderContext {
                    beside: parent.is_some(),
                    show_actions: inline_actions,
                    workspace,
                    width: thread_width,
                    layout: header_layout,
                    view,
                    mark: mark(),
                    palette: p,
                    keys: header_keys.clone(),
                },
                window,
                cx,
            ))
        });
        let main = main.when(in_thread, |main| {
            main.children(decisions::request_context(&controller, window, p).map(in_column))
        });
        let main = main.when(show_header, |main| {
            main.when(show_thread && view != View::Form && !split, |main| {
                main.children(self.scope_bar(&controller, p, cx).map(in_column))
            })
            .when(view == View::List && !split, |main| {
                main.child(
                    div()
                        .flex_none()
                        .w(px(column - 2. * style::GUTTER))
                        .mx_auto()
                        .py(px(6.))
                        .child(self.filter_field(p, window, cx)),
                )
                .children(action_notice(self, &controller, p, cx).map(|notice| {
                    in_column(notice)
                        .pl(px(style::GUTTER))
                        .pr(px(style::GUTTER - 8.))
                        .py(px(4.))
                }))
                .children(above)
            })
            .when(
                view != View::Form
                    && state.task_parent().is_none()
                    && (!state.in_side() || !in_thread)
                    && !self.picker_open
                    && !self.scroll.composer_tools
                    && (!reviewing || available >= p.grow(if lists_threads { 320. } else { 224. }))
                    && !(tucked && ask.is_some_and(|a| matches!(a.kind, agent::PendingAskKind::QuestionPrompt { .. })))
                    && !(chrome::short_display(window, p) && controller.menu.is_some()),
                |main| main.child(self.project_bar(&controller, column, p, window, cx)),
            )
        });
        let waiting = closing::waiting_for_windows(state)
            .filter(|_| view != View::Form && (!reviewing || available >= p.grow(224.)));
        let shown = waiting.and_then(|row| Some((row.thread.as_str(), row.closing.as_ref()?.revision.as_str())));
        self.follow_closing_notice(shown, window, cx);
        self.follow_lost_focus(window, cx);
        let mut closing_notice = waiting.and_then(|row| self.closing_notice(&controller, row, thread_width, p, cx));
        let closing_in_thread = closing_notice.take_if(|_| show_thread);
        let main = main.when_some(
            controller.undo.filter(|_| {
                !showing_project_form && !reviewing && show_thread && matches!(view, View::List | View::Thread)
            }),
            |main, label| {
                main.child(
                    div()
                        .id("organization-notice")
                        .role(Role::Status)
                        .aria_label(label)
                        .flex_none()
                        .pl(px(style::column_inset(thread_width)))
                        .pr(px(style::column_inset(thread_width) - 8.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .bg(rgb(p.elevated()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(rgb(p.text))
                                .text_size(p.interface.px(style::UI))
                                .child(label),
                        )
                        .child(self.button(
                            "organization-undo",
                            "Undo",
                            ThreadAction::UndoOrganization,
                            !state.is_busy() && !controller.project.saving,
                            p,
                            cx,
                        ))
                        .child(activate_button(
                            style::icon_button("organization-dismiss", "close", "Dismiss Undo", true, p)
                                .child(tracked(&self.frame, "dismiss-undo".into(), false)),
                            |this, w, cx| this.action(ThreadAction::DismissUndo, w, cx),
                            cx,
                        )),
                )
            },
        );
        let main =
            main.children(lone_notice.filter(|_| reviewing && attachments::room_for_notice(&controller, window, p)));
        let main = main.when(show_thread, |main| {
            main.when(in_thread && !self.picker_open, |main| {
                main.when(!state.turns().is_empty(), |main| {
                    main.children(self.history_notice(&controller, column, p, cx))
                })
                .children(self.fork_origin(&controller, column, p, cx))
            })
            .when(
                in_thread && (state.task_parent().is_some() || state.in_side()),
                |main| {
                    main.child(self.related_identity(&controller, column, p, window, cx))
                        .children(self.child_overlaps(&controller, column, p, window, cx))
                        .children(self.child_ownership(&controller, column, p, cx))
                },
            )
            .when(in_thread && !self.picker_open, |main| {
                main.children(self.side_details(&controller, column, parent.is_some(), p, cx))
            })
            .when(in_thread, |main| {
                main.children(self.waiting_tasks(state, state.thread(), thread_width, p, cx))
            })
            .when_some(changes, |main, view| {
                let heading = if let Some(stage) = &view.undo {
                    self.undo_heading(stage, column, p, self.focus.is_focused(window), window, cx)
                } else {
                    self.change_heading(state, view, column, p, window, cx)
                };
                main.child(heading)
            })
            .child({
                let frame = self.frame.clone();
                div()
                    .when(fill_thread, gpui::Styled::flex_1)
                    .min_h_0()
                    .overflow_hidden()
                    .relative()
                    .flex()
                    .flex_col()
                    .when(showing_turns, |area| area.children(self.scroll.active.align()))
                    .child(
                        div()
                            .id(if changes.is_some() {
                                "agent-turn-changes"
                            } else {
                                "agent-thread"
                            })
                            .when(fill_thread, gpui::Styled::flex_1)
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&reading)
                            .when(controller.share_menu.is_some() && !self.picker_open, |d| {
                                d.opacity(0.62)
                            })
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .child(body),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| frame.borrow_mut().thread_area = Some(bounds),
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .when(fade_top, |area| {
                        area.child(
                            self.thread_fade(p, ThreadFade::Top)
                                .when(compact_thread, |fade| {
                                    let reply = if chrome::tiny_display(window, p) {
                                        style::BODY_LINE + bottom_padding
                                    } else {
                                        style::BODY_LINE + style::CONTROL + 8.
                                    };
                                    fade.h_auto().bottom(px(reply)).min_h(px(4.)).max_h(px(14.))
                                })
                                .when(view == View::List && !split, |fade| fade.h(px(style::LIST_EDGE - 1.))),
                        )
                    })
                    .when(changes.is_some() || (in_thread && state.turns().is_empty()), |area| {
                        area.child(controls::overflow(reading.clone(), p.canvas, p, true))
                    })
                    .when(show_newest, |area| {
                        area.child(self.thread_fade(p, ThreadFade::Newest)).child(
                            div()
                                .absolute()
                                .bottom(px(8.))
                                .left_0()
                                .w_full()
                                .flex()
                                .justify_center()
                                .child(self.newest_button(state.working() && !state.waiting(), composing, p, cx)),
                        )
                    })
                    .when_some(self.workspace_notice().filter(|_| in_thread), |area, message| {
                        area.child(workspace_notice(message, column, p))
                    })
            })
            .children(notice)
            .children(closing_in_thread)
            .when(in_thread, |main| main.children(self.link_notice(column, p, cx)))
            .when(!split && view == View::List, |main| {
                main.children(below)
                    .child(in_column(self.thread_list_footer("list-settings", p, cx)))
            })
        });
        let main = main.children(closing_notice);
        let main_mounted = controller.folder_picker.is_none() && !showing_project_form && !subagent_narrow;
        let main = main.when(composing && main_mounted, |main| {
            let main = main.children(self.private_panel_for_draft(column, window, p, cx));
            if self.named_form().is_some() {
                return main;
            }
            main.child(
                self.composer_area(
                    &controller,
                    chrome::ComposerView {
                        layout: composer_layout,
                        back_in_panel: controller.back_from_visit && !show_header,
                        column,
                        room,
                        focused: composer_focused,
                        waiting: Some(chrome::WaitingView {
                            shimmer_phase,
                            now,
                            log_size: controls::log_size(column, window.viewport_size().height, p),
                        }),
                        palette: p,
                    },
                    window,
                    cx,
                )
                .when(tucked, Styled::mt_auto),
            )
        });

        let shown_ask = ask.cloned();
        let surface_focus = self.focus.clone();
        let root = div()
            .size_full()
            .relative()
            .flex()
            .key_context("AgentSurface")
            .when(!showing_project_form || controller.folder_picker.is_some(), |root| {
                root.track_focus(&surface_focus)
            })
            .when(!self.attachment_tips_ready(), |d| {
                d.on_mouse_move(cx.listener(Self::resume_attachment_tips))
            })
            .on_action(cx.listener(|this, _: &Next, w, cx| this.tab_step(true, w, cx)))
            .on_action(cx.listener(|this, _: &Previous, w, cx| this.tab_step(false, w, cx)))
            .on_action(cx.listener(|this, _: &composer::Up, w, cx| {
                if !this.request_key("up", w, cx) && !this.step_share_menu(true, cx) {
                    this.dispatch_intent(AgentIntent::StepMenu(-1), w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Down, w, cx| {
                if !this.request_key("down", w, cx) && !this.step_share_menu(false, cx) {
                    this.dispatch_intent(AgentIntent::StepMenu(1), w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Left, w, cx| {
                this.dispatch_intent(AgentIntent::StepProvider(-1), w, cx);
            }))
            .on_action(cx.listener(|this, _: &composer::Right, w, cx| {
                this.dispatch_intent(AgentIntent::StepProvider(1), w, cx);
            }))
            .capture_action(cx.listener(|this, _: &composer::Take, w, cx| {
                if this.focus_paste_choice(w, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Take, w, cx| {
                if this.has_quote_popover() {
                    this.step_quote_focus(w, cx);
                } else if !this.activate_share_menu_row(false, w, cx) && !this.reveal_hidden_choice(cx) {
                    this.dispatch_intent(AgentIntent::TakeMenuRow, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Outdent, w, cx| this.tab_step(false, w, cx)))
            // GPUI dispatches bound actions (SendMessage) before on_key_down, so intercept menu/rename first.
            .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                if this.subagent_input_focused(w, cx) {
                    cx.stop_propagation();
                    this.send_subagent_input(w, cx);
                } else if this.navigation().choosing_request() || this.navigation().thread_menu.is_some() {
                    cx.propagate();
                } else if this.renaming.is_some() {
                    this.finish_rename(true, w, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Dismiss, w, cx| {
                if this.dismiss_private_entry(w, cx) {
                    return;
                }
                if this.model.read(cx).agent.project().linked.view.is_some() {
                    if this.linked_input().read(cx).has_context_menu() {
                        this.linked_input()
                            .update(cx, crate::composer::Composer::close_context_menu);
                        return;
                    }
                    if this.linked_input().focus_handle(cx).is_focused(w) && this.linked_input().read(cx).is_composing()
                    {
                        return;
                    }
                    this.project_back(w, cx);
                    return;
                }
                if this.goals_panel(cx).is_some() {
                    this.project_back(w, cx);
                    return;
                }
                if this.dismiss_requests(w, cx) || this.cancel_column_drag(cx) || this.dismiss_note(w, cx) {
                    return;
                }
                if this.navigation().thread_menu.is_some() {
                    this.thread_menu_key("escape", w, cx);
                } else if this.input.read(cx).has_context_menu() {
                    this.input.update(cx, crate::composer::Composer::close_context_menu);
                } else if this.has_lightbox() {
                    this.close_lightbox(w, cx);
                } else if this.has_quote_popover() {
                    this.cancel_quote_popover(w, cx);
                } else if this.has_selection() {
                    this.clear_text_selection(cx);
                    this.focus_composer(w, cx);
                } else if this.composer_tools_open() {
                    this.toggle_composer_tools(w, cx);
                } else {
                    this.dispatch_intent(AgentIntent::Dismiss, w, cx);
                }
            }))
            .capture_any_mouse_down(cx.listener(|this, _, w, cx| this.cancel_request_open(w, cx)))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                this.cancel_link_press();
                if !event.is_held {
                    this.cancel_request_open(w, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.has_selection() && !this.has_quote_popover() {
                        this.clear_text_selection(cx);
                    }
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                let key = event.keystroke.key.as_str();
                let modifiers = &event.keystroke.modifiers;
                if this.subagent_input_focused(w, cx) {
                    if key == "enter" && !modifiers.modified() {
                        if !event.is_held {
                            this.send_subagent_input(w, cx);
                        }
                        cx.stop_propagation();
                    } else if key == "escape" {
                        cx.stop_propagation();
                        if !event.is_held {
                            this.action(ThreadAction::CloseSubagent, w, cx);
                        }
                    }
                    return;
                }
                if this.model.read(cx).agent.folder_picker_open() {
                    if key == "escape" {
                        this.dispatch_intent(AgentIntent::Dismiss, w, cx);
                    } else if !modifiers.modified() && matches!(key, "pageup" | "pagedown") {
                        this.scroll_project_review(key, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.entry_key(event, w, cx)
                    || this.request_key(key, w, cx)
                    || (key == "escape" && this.cancel_column_drag(cx))
                    || this.private_key(event, w, cx)
                    || this.thread_choice_key(event, w, cx)
                    || this.suggested_note_key(event, w, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if key == "escape" && this.input.read(cx).has_context_menu() {
                    cx.stop_propagation();
                    this.input.update(cx, crate::composer::Composer::close_context_menu);
                    return;
                }
                let change_window = modifiers.control && !modifiers.alt && !modifiers.shift && key == "o";
                if quote_writing_takes_keys(this.has_quote_popover(), this.has_lightbox()) && !change_window {
                    if key == "escape" {
                        cx.stop_propagation();
                        this.cancel_quote_popover(w, cx);
                    } else if key == "enter" && !modifiers.modified() && this.input.focus_handle(cx).is_focused(w) {
                        cx.stop_propagation();
                        if !event.is_held && !this.pasting_comment(cx) {
                            this.quote_card().focus_comment(w, cx);
                        }
                    }
                    return;
                }
                if this.navigation().thread_menu.is_some() {
                    if this.navigation().search_open()
                        && modifiers.control
                        && modifiers.shift
                        && !modifiers.alt
                        && key == "l"
                    {
                        this.dismiss_search(w, cx);
                        this.list_key(event, w, cx);
                        cx.stop_propagation();
                        return;
                    }
                    let chord = modifiers.control || modifiers.alt || modifiers.platform;
                    if !chord
                        && ((event.is_held && (key == "enter" || key == "space" && !this.navigation().search_open()))
                            || this.thread_menu_key(key, w, cx))
                    {
                        cx.stop_propagation();
                    }
                    return;
                }
                if !(modifiers.control || modifiers.alt || modifiers.platform)
                    && let Some(keys) = this.header_keys()
                    && this.model.read(cx).agent.header_menu_open()
                {
                    if !modifiers.modified() && this.header_menu_key(&keys, key, w, cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if !matches!(key, "tab" | "enter") {
                        return;
                    }
                }
                if modifiers.control
                    && !modifiers.alt
                    && !modifiers.shift
                    && key == "k"
                    && this.renaming.is_none()
                    && !this.has_lightbox()
                {
                    cx.stop_propagation();
                    if !event.is_held {
                        this.open_commands(w, cx);
                    }
                    return;
                }
                if this.renaming.is_some() && matches!(key, "enter" | "escape") {
                    cx.stop_propagation();
                    if !event.is_held && !modifiers.modified() && !this.rename_composing(cx) {
                        this.finish_rename(key == "enter", w, cx);
                    }
                    return;
                }
                if modifiers.control && modifiers.alt && matches!(key, "left" | "right") {
                    cx.stop_propagation();
                    let step = if key == "left" {
                        drawer_place::STEP
                    } else {
                        -drawer_place::STEP
                    };
                    let width: f32 = w.viewport_size().width.into();
                    this.set_width(width + step, w, cx);
                    this.keep_width(cx);
                    return;
                }
                if change_window {
                    cx.stop_propagation();
                    if !event.is_held {
                        this.move_to(!this.popped, w, cx);
                    }
                    return;
                }
                let (needs_choice, form_open, list_view, confirm_delete) = {
                    let a = &this.model.read(cx).agent;
                    (
                        a.state().needs_first_run_card(),
                        a.project_form_open(),
                        a.state().list_view(),
                        a.confirm_delete(),
                    )
                };
                if !form_open
                    && !list_view
                    && !this.picker_open
                    && this.renaming.is_none()
                    && modifiers.control
                    && modifiers.shift
                    && !modifiers.alt
                    && !modifiers.platform
                    && !event.is_held
                    && matches!(key, "j" | "w" | "m" | "g")
                {
                    let agent = &this.model.read(cx).agent;
                    if key == "g" && agent::controller::goal_conversation(agent.state(), agent.project()).is_some() {
                        cx.stop_propagation();
                        this.action(ThreadAction::Goal(agent::controller::GoalAction::Open), w, cx);
                        return;
                    }
                    if key == "m" && agent.state().movable_thread().is_some() {
                        cx.stop_propagation();
                        this.action(ThreadAction::AskMove(None), w, cx);
                        return;
                    }
                    if key == "j"
                        && let Some(source) = agent.quote_window()
                    {
                        let address = source.id.clone();
                        cx.stop_propagation();
                        this.return_to_source(&address, w, cx);
                    } else if key == "w"
                        && let Some(thread) = agent.state().thread()
                        && let Some(target) = this.workspace_target(thread, w, cx)
                    {
                        this.switch_workspace(thread.to_owned(), target, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if !form_open
                    && key == "t"
                    && *modifiers == Modifiers::alt()
                    && !event.is_held
                    && !this.picker_open
                    && this.renaming.is_none()
                {
                    cx.stop_propagation();
                    this.action(ThreadAction::PairedThreads, w, cx);
                    return;
                }
                if !form_open
                    && key == "p"
                    && modifiers.control
                    && !modifiers.platform
                    && !modifiers.alt
                    && !event.is_held
                    && !this.picker_open
                    && this.renaming.is_none()
                {
                    cx.stop_propagation();
                    let state = this.model.read(cx).agent.state();
                    let action = if modifiers.shift && state.thread().is_none() && !state.list_view() {
                        ThreadAction::FindDestination { new_thread: false }
                    } else if modifiers.shift
                        && let Some(project) = state.open_thread_project()
                    {
                        ThreadAction::InspectProject(project.to_owned())
                    } else if modifiers.shift {
                        let Some(thread) = state.open_thread_summary() else {
                            return;
                        };
                        if !thread.archived && !thread.project_choices.is_empty() {
                            ThreadAction::AskChooseProject
                        } else if state.movable_thread().is_some() {
                            ThreadAction::AskMove(None)
                        } else {
                            return;
                        }
                    } else {
                        ThreadAction::AddProject
                    };
                    this.action(action, w, cx);
                    return;
                }
                if form_open && this.model.read(cx).agent.project().paired().is_some() {
                    if this.paired_key(event, w, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if form_open && this.model.read(cx).agent.project().linked.view.is_some() {
                    if this.linked_key(event, w, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if form_open {
                    let plain = should_take_composer_enter(event.is_held, &event.keystroke.modifiers, true);
                    let mut taken = true;
                    match (this.project_step, key) {
                        (_, "escape") => this.project_back(w, cx),
                        (ProjectStep::Sources, "m")
                            if *modifiers == Modifiers::alt()
                                && !event.is_held
                                && this.control_anchor("project-machines").is_some()
                                && this.model.read(cx).agent.can_open_project_panel() =>
                        {
                            this.dispatch_intent(AgentIntent::Linked(agent::controller::LinkedAction::Machines), w, cx);
                        }
                        (ProjectStep::Goals, _) => taken = this.goals_key(event, w, cx),
                        (ProjectStep::Notes, _) => taken = this.notes_key(event, w, cx),
                        (ProjectStep::Sources, "up" | "down") => {
                            let query = this.project_search.read(cx).text();
                            let items = this.project_rows(query, w, cx);
                            if !items.is_empty() {
                                this.project_row.step_project(&items, query, key == "up");
                                cx.notify();
                            }
                        }
                        (ProjectStep::Folder, "up" | "down") => {
                            let rows =
                                folder_rows(this.model.read(cx).agent.project(), this.project_search.read(cx).text())
                                    .len();
                            if rows > 0 {
                                this.project_row.index = stepped_row(this.project_row.index, rows, key == "up");
                                this.project_row.scroll.scroll_to_item(this.project_row.index);
                                cx.notify();
                            }
                        }
                        (ProjectStep::Folder, "enter") if event.keystroke.modifiers.control && !event.is_held => {
                            if this.project_search.read(cx).text().is_empty()
                                && let Some(dir) = this.model.read(cx).agent.project().browse_dir.clone()
                            {
                                this.project_use_folder(dir, w, cx);
                            }
                        }
                        (ProjectStep::Folder, "enter") if plain => {
                            let rows =
                                folder_rows(this.model.read(cx).agent.project(), this.project_search.read(cx).text());
                            if let Some((_, _, path)) =
                                rows.get(this.project_row.index.min(rows.len().saturating_sub(1)))
                            {
                                this.action(ThreadAction::BrowseProjectDir(path.clone()), w, cx);
                            }
                        }
                        (ProjectStep::Sources, "enter") if plain => {
                            let query = this.project_search.read(cx).text();
                            let items = this.project_rows(query, w, cx);
                            if let Some(index) = this.project_row.highlighted(&items, query) {
                                items[index].press(this, w, cx);
                                items[index].activate(this, w, cx);
                            }
                        }
                        (ProjectStep::Clone, "enter") if !event.is_held => {
                            use agent::controller::{CloneStep, ProjectPanel};
                            match &this.model.read(cx).agent.project().panel {
                                ProjectPanel::Clone(CloneStep::Edit(_))
                                    if plain && this.clone_fields().can_review(&this.project_name_input, w, cx) =>
                                {
                                    this.action(ThreadAction::ReviewClone, w, cx);
                                }
                                ProjectPanel::Clone(CloneStep::Review(_))
                                    if modifiers.control
                                        && !modifiers.shift
                                        && !modifiers.alt
                                        && !modifiers.platform =>
                                {
                                    this.action(ThreadAction::ConfirmClone, w, cx);
                                }
                                ProjectPanel::Clone(CloneStep::Cloned(_)) if plain => {
                                    this.action(ThreadAction::OpenClone, w, cx);
                                }
                                _ => {}
                            }
                        }
                        (ProjectStep::Sources, "pageup" | "pagedown" | "home" | "end")
                            if !modifiers.modified()
                                && matches!(
                                    this.model.read(cx).agent.project().panel,
                                    agent::controller::ProjectPanel::ReviewMove { .. }
                                        | agent::controller::ProjectPanel::ReviewArchive { .. }
                                        | agent::controller::ProjectPanel::ArchivedThread { .. }
                                        | agent::controller::ProjectPanel::Moved(_)
                                        | agent::controller::ProjectPanel::Recover { .. }
                                        | agent::controller::ProjectPanel::Action { .. }
                                        | agent::controller::ProjectPanel::Run(_)
                                ) =>
                        {
                            taken = this.scroll_project_review(key, cx);
                        }
                        (ProjectStep::Name, "enter") if plain => this.action(ThreadAction::ConfirmMakeProject, w, cx),
                        (ProjectStep::Clone | ProjectStep::Name, _) if !modifiers.modified() => {
                            taken = this.scroll_project_review(key, cx);
                        }
                        _ => taken = false,
                    }
                    if taken {
                        cx.stop_propagation();
                    }
                    return;
                }
                if key == "z"
                    && modifiers.control
                    && !modifiers.alt
                    && !modifiers.shift
                    && !modifiers.platform
                    && !this.picker_open
                    && this.renaming.is_none()
                    && !confirm_delete
                    && (this.navigation().focused(w).is_some() || this.focus.is_focused(w))
                    && this.control_anchor("undo-organization").is_some()
                {
                    if !event.is_held {
                        this.action(ThreadAction::UndoOrganization, w, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if !this.picker_open && this.renaming.is_none() && !confirm_delete && this.list_key(event, w, cx) {
                    cx.stop_propagation();
                    return;
                }
                if needs_choice {
                    return;
                }
                if this.scroll.change_turn.is_some()
                    && !this.picker_open
                    && !this.model.read(cx).agent.share_menu_open()
                    && this.renaming.is_none()
                    && !modifiers.modified()
                    && !this.input.focus_handle(cx).is_focused(w)
                    && super::focus::scroll_by_key(&this.scroll.changes, key, px(20.))
                {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.scroll.subagent_id.is_some()
                    && !this.picker_open
                    && !this.model.read(cx).agent.share_menu_open()
                    && this.renaming.is_none()
                    && !modifiers.modified()
                    && !this.input.focus_handle(cx).is_focused(w)
                    && super::focus::scroll_by_key(&this.scroll.subagent.handle, key, px(20.))
                {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                let composer_mounted = this.composer_mounted(w, cx);
                if key == "enter"
                    && event.keystroke.modifiers.shift
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                    && !event.is_held
                    && this.activate_share_menu_row(true, w, cx)
                {
                    cx.stop_propagation();
                } else if key == "enter"
                    && composer_mounted
                    && should_take_composer_enter(
                        false,
                        &event.keystroke.modifiers,
                        this.input.focus_handle(cx).is_focused(w),
                    )
                {
                    cx.stop_propagation();
                    if should_take_composer_enter(event.is_held, &event.keystroke.modifiers, true)
                        && !this.activate_share_menu_row(false, w, cx)
                        && (this.model.read(cx).agent.menu().is_some_and(|menu| menu.enter_sends)
                            || !this.reveal_hidden_choice(cx))
                    {
                        if let Some(shown) = shown_ask
                            .as_ref()
                            .filter(|_| composer_layout == chrome::ComposerLayout::DecisionWithDraftButton)
                        {
                            this.review_draft(shown, w, cx);
                        } else {
                            this.dispatch_intent(AgentIntent::Enter, w, cx);
                        }
                    }
                } else if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                    && ((matches!(key, "delete" | "backspace")
                        && !this.input.focus_handle(cx).is_focused(w)
                        && this.revoke_share_menu_row(w, cx))
                        || (matches!(key, "up" | "down") && this.step_share_menu(key == "up", cx)))
                {
                    cx.stop_propagation();
                } else if event.keystroke.modifiers.control {
                    let has_sel = this.has_non_empty_selection();
                    let composer_focused = this.input.focus_handle(cx).is_focused(w);
                    match key {
                        "c" if has_sel && !composer_focused && !modifiers.alt && !modifiers.platform => {
                            cx.stop_propagation();
                            this.copy_text_selection(modifiers.shift, cx);
                        }
                        _ => {}
                    }
                } else if this.has_lightbox() {
                    if key == "escape" {
                        cx.stop_propagation();
                        this.close_lightbox(w, cx);
                    } else if key == "left" {
                        cx.stop_propagation();
                        this.step_lightbox(-1, w, cx);
                    } else if key == "right" {
                        cx.stop_propagation();
                        this.step_lightbox(1, w, cx);
                    }
                } else if key == "escape" && this.has_selection() {
                    cx.stop_propagation();
                    this.clear_text_selection(cx);
                    this.focus_composer(w, cx);
                } else if !event.is_held
                    && !list_view
                    && !confirm_delete
                    && !form_open
                    && !this.model.read(cx).agent.confirm_promotion()
                    && this.reachable
                    && let Some(digit) = key.chars().next().and_then(|c| c.to_digit(10)).filter(|d| *d >= 1)
                    && this.accepts_request_keys(w, cx)
                    && let Some(shown) = shown_ask.as_ref().filter(|ask| ask.private_request().is_none())
                    && let Some(ask) = this.answering_ask(&shown.link.thread, cx)
                    && shown.same_request(&ask)
                    && shown.collapsed == ask.collapsed
                    && (f32::from(w.viewport_size().width) >= style::WIDE_FROM
                        || this.model.read(cx).agent.open_subagent_showing().is_none_or(|sub_id| {
                            this.model
                                .read(cx)
                                .agent
                                .state()
                                .find_subagent(sub_id)
                                .is_some_and(|(t, _)| subagent_pane::subagent_owns_ask(t, sub_id, &ask))
                        }))
                {
                    let alt_shortcut = modifiers.alt && !modifiers.control && !modifiers.platform && !modifiers.shift;
                    let bare_unfocused_digit = !modifiers.alt
                        && !modifiers.control
                        && !modifiers.shift
                        && !modifiers.platform
                        && !this.input.focus_handle(cx).is_focused(w);
                    match ask.kind {
                        _ if ask.collapsed => {
                            if alt_shortcut {
                                cx.stop_propagation();
                                this.cancel_question_auto_advance();
                                this.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
                            }
                        }
                        agent::PendingAskKind::Question(pq)
                            if !pq.sending && (alt_shortcut || bare_unfocused_digit) =>
                        {
                            if let Some(opt) = pq.active_question.options.get(digit as usize - 1) {
                                cx.stop_propagation();
                                let multi = pq.active_question.multi_select;
                                let opt_label = opt.label.clone();
                                if multi {
                                    this.cancel_question_auto_advance();
                                }
                                this.dispatch_intent(
                                    AgentIntent::QuestionToggleOption {
                                        request: pq.request_id,
                                        question_id: pq.active_question.id,
                                        option_label: opt_label,
                                    },
                                    w,
                                    cx,
                                );
                                if !multi {
                                    this.schedule_question_auto_advance(cx);
                                }
                            }
                        }
                        agent::PendingAskKind::Request { .. } | agent::PendingAskKind::Share { .. }
                            if alt_shortcut
                                && this.choice_ready(digit as usize - 1)
                                && should_answer_with_alt_digit(
                                    event.is_held,
                                    list_view,
                                    confirm_delete || form_open,
                                )
                                && this.dispatch_intent(AgentIntent::AnswerWaiting(digit as usize - 1), w, cx) =>
                        {
                            cx.stop_propagation();
                            this.focus_composer(w, cx);
                        }
                        _ => {}
                    }
                } else if key == "escape" && this.picker_open {
                    cx.stop_propagation();
                    this.close_picker(false, w, cx);
                } else if key == "escape" && this.model.read(cx).agent.share_menu_open() {
                    cx.stop_propagation();
                    this.dispatch_intent(AgentIntent::Dismiss, w, cx);
                } else if key == "escape" && this.composer_tools_open() {
                    cx.stop_propagation();
                    this.toggle_composer_tools(w, cx);
                } else if key == "escape" && confirm_delete {
                    this.action(ThreadAction::CancelDelete, w, cx);
                } else if key == "escape" && this.model.read(cx).agent.confirming_repeat() {
                    cx.stop_propagation();
                    this.action(ThreadAction::CancelRepeat, w, cx);
                } else if key == "escape" && this.model.read(cx).agent.confirming_retry() {
                    cx.stop_propagation();
                    this.action(ThreadAction::CancelRetry, w, cx);
                } else if key == "escape" && this.model.read(cx).agent.confirm_promotion() {
                    cx.stop_propagation();
                    this.action(ThreadAction::CancelPromotion, w, cx);
                } else if key == "escape"
                    && (this.scroll.change_turn.is_some()
                        || this.scroll.subagent_id.is_some()
                        || this.model.read(cx).agent.state().beside_parent().is_some())
                {
                    cx.stop_propagation();
                    this.dispatch_intent(AgentIntent::Dismiss, w, cx);
                }
            }))
            .font(literal_font(p.interface))
            .text_size(p.interface.px(style::UI))
            .text_color(rgb(p.text))
            .bg(rgb(p.canvas))
            .when(!self.popped, |root| root.border_l_1().border_color(rgb(p.line)));
        let root = if let Some(picker) = controller.folder_picker.as_ref() {
            root.child(self.folder_picker_layer(&controller, picker, p, window, cx))
        } else if showing_project_form {
            root.child(self.project_popup(&controller, viewport_width, p, &surface_focus, window, cx))
                .children(self.thread_menu_layer(&controller, p, window, cx))
                .children(self.text_menu(self.goal_menu(window, cx)).into_iter().flatten())
        } else {
            root.when_some(columns.threads, |root, list| {
                root.child(self.sidebar(&controller, mark(), list.width, p, window, cx))
            })
            .when_some(parent, |root, parent| {
                let pane = beside::ParentPane {
                    parent,
                    reading: &self.scroll.beside,
                    sidebar: split,
                    below: room.below,
                };
                root.child(self.beside(&controller, pane, p, now, window, cx))
            })
            .child(if subagent_narrow {
                if let Some((turn, subagent)) = open_subagent {
                    self.subagent_pane(
                        &controller,
                        subagent_pane::SubagentPane {
                            turn,
                            subagent,
                            reading: &self.scroll.subagent,
                            shimmer_phase,
                            width: main_width,
                            narrow: true,
                            composer_focused,
                        },
                        p,
                        now,
                        window,
                        cx,
                    )
                } else {
                    main
                }
            } else {
                main
            })
            .when(subagent_beside, |root| {
                if let Some((turn, subagent)) = open_subagent {
                    root.child(self.subagent_pane(
                        &controller,
                        subagent_pane::SubagentPane {
                            turn,
                            subagent,
                            reading: &self.scroll.subagent,
                            shimmer_phase,
                            width: main_width,
                            narrow: false,
                            composer_focused,
                        },
                        p,
                        now,
                        window,
                        cx,
                    ))
                } else {
                    root
                }
            })
            .children(
                [columns.threads, columns.review]
                    .into_iter()
                    .flatten()
                    .map(|divider| self.column_handle(divider, parent_width, subagent_beside, state, p, cx)),
            )
            .children(self.selection_pill(state, p, window, cx))
            .children(self.quote_popover_layer(p, window, cx))
            .children(
                self.header_menu_layer(&controller, &header_keys, p, window, cx)
                    .filter(|_| !inline_actions),
            )
            .children(self.lightbox_layer(p, window, cx))
            .children(self.thread_menu_layer(&controller, p, window, cx))
            .children(self.request_layer(&controller, p, window, cx))
            .when(composing, |root| {
                let menu = crate::composer::Composer::context_menu_overlay(&self.input, window, cx);
                root.children(self.text_menu(menu).into_iter().flatten())
            })
            .when(
                quote_writing_takes_keys(self.has_quote_popover(), self.has_lightbox()),
                |root| {
                    let menu = self.quote_card().context_menu(window, cx);
                    root.children(self.text_menu(menu).into_iter().flatten())
                },
            )
            .children(self.text_menu(self.rename_overlay(window, cx)).into_iter().flatten())
            .when(!self.popped, |root| {
                root.child(self.resize_handle(controller.share_menu.is_some() || self.picker_open, p, cx))
            })
            .when(matches!(self.resize_grab, Some(columns::Grab::Column { .. })), |root| {
                root.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude()
                        .cursor_col_resize(),
                )
            })
        };
        if !showing_project_form && split {
            self.focus_list_start(window, cx);
        }
        let mut keep_tails = std::collections::HashSet::new();
        if main_mounted
            && in_thread
            && let Some(turn) = state.working_turn()
            && let Some(footer) = turn.live_footer()
        {
            for act in turn.acts.iter().filter(|act| act.unfinished()) {
                if controller.expanded_acts.contains(&act.id) {
                    keep_tails.insert(format!("live-act:{}", act.id));
                }
            }
            for act in footer.waiting_commands {
                if act.shows_live_tail() {
                    keep_tails.insert(format!("wait-act:{}", act.id));
                }
            }
        }
        if let Some((_, sub)) = open_subagent.filter(|(_, sub)| sub.state.is_working()) {
            let open = |act: &&agent::Act| act.unfinished() && controller.expanded_acts.contains(&act.id);
            keep_tails.extend(sub.acts.iter().filter(open).map(|act| format!("live-act:{}", act.id)));
        }
        self.retain_live_tails(&keep_tails);
        root.child({
            let surface = this.clone();
            canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    let scrolled = surface.clone();
                    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && event.delta.pixel_delta(px(1.)) != Default::default() {
                            let _ = scrolled.update(cx, |this, cx| {
                                this.cancel_link_press();
                                this.cancel_request_open(window, cx);
                                this.save_position(window, cx);
                            });
                        }
                    });
                    let pressed = surface.clone();
                    window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = pressed.update(cx, |this, _| this.cancel_link_press());
                        }
                    });
                    let moved = surface.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = moved.update(cx, |this, cx| {
                                if this.pointer_still_at_close(event, cx) {
                                    cx.stop_propagation();
                                } else if this.resize_grab.is_some() {
                                    this.drag_width(event.position.x, event.pressed_button, window, cx);
                                } else if this.is_selecting() {
                                    this.drag_text_selection(event.position, event.pressed_button, window, cx);
                                }
                            });
                        }
                    });
                    let released = surface.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = released.update(cx, |this, cx| {
                                if event.button == MouseButton::Left && this.resize_grab.is_some() {
                                    if matches!(this.resize_grab, Some(columns::Grab::Column { .. })) {
                                        this.drag_width(event.position.x, Some(MouseButton::Left), window, cx);
                                    }
                                    this.end_resize(cx);
                                } else if this.is_selecting() {
                                    let released = (event.button == MouseButton::Left).then_some(event.position);
                                    this.end_text_selection(released, window, cx);
                                }
                            });
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_0()
        })
        .child({
            let frame = self.frame.clone();
            let parent_scroll = parent.map(|_| self.scroll.beside.clone());
            let (next_sel, last_sel, active_sel) = self.selection_frame_handles();
            let restoring = !state.loading()
                && self
                    .quote_selection()
                    .popover
                    .as_ref()
                    .is_some_and(|p| p.resume_at.is_some());
            let surface = this;
            let left = self.left;
            let output = (!self.popped).then(|| self.output.clone());
            let popped = self.popped;
            let list = controller.list_snapshot.clone();
            canvas(
                move |_, window, cx| {
                    let (thread_area, parent_area, subagent_area, shimmer_visible) = {
                        let mut f = frame.borrow_mut();
                        f.parent_area = parent_scroll.as_ref().map(super::reading::Reading::bounds);
                        let shimmer_visible = f.has_visible_shimmer(window.viewport_size());
                        (f.thread_area, f.parent_area, f.subagent_area, shimmer_visible)
                    };
                    let shimmer_surface = surface.clone();
                    cx.defer(move |cx| {
                        let _ = shimmer_surface.update(cx, |this, cx| this.finish_shimmer_frame(shimmer_visible, cx));
                    });
                    let (valid, anchor_changed) = {
                        let mut next = next_sel.borrow_mut();
                        let mut last = last_sel.borrow_mut();
                        next.thread_area = thread_area;
                        next.parent_area = parent_area;
                        next.subagent_area = subagent_area;
                        let prev_anchor = active_sel
                            .as_ref()
                            .filter(|s| !s.is_empty())
                            .and_then(|sel| last.selection_bounds(sel));
                        let prev_area = last.area_for(prev_anchor);
                        std::mem::swap(&mut *next, &mut *last);
                        next.clear();
                        let valid = active_sel.as_ref().is_none_or(|sel| last.is_selection_valid(sel));
                        let next_anchor = active_sel
                            .as_ref()
                            .filter(|s| !s.is_empty())
                            .and_then(|sel| last.selection_bounds(sel));
                        let anchor_changed = valid
                            && active_sel.as_ref().is_some_and(|s| !s.is_empty())
                            && (prev_anchor != next_anchor || prev_area != last.area_for(next_anchor));
                        (valid, anchor_changed)
                    };
                    if restoring {
                        let surface = surface.clone();
                        cx.defer(move |cx| {
                            let _ = surface.update(cx, super::AgentSurface::restore_quote_selection);
                        });
                    } else if !valid {
                        let surface = surface.clone();
                        cx.defer(move |cx| {
                            let _ = surface.update(cx, super::AgentSurface::clear_text_selection);
                        });
                    } else if anchor_changed {
                        let surface = surface.clone();
                        cx.defer(move |cx| {
                            let _ = surface.update(cx, |_, cx| cx.notify());
                        });
                    }
                    frame
                },
                move |_, frame, _, _| {
                    let (controls, behind) = {
                        let frame = frame.borrow();
                        (controls_on_display(&frame, left), controls_behind(&frame))
                    };
                    if let Ok(mut view) = agent_view.lock() {
                        view.controls = controls;
                        view.behind = behind;
                        view.drawer_output = output;
                        view.popped_out = popped;
                        view.list = list;
                        view.draft = draft;
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_0()
        })
    }
}
