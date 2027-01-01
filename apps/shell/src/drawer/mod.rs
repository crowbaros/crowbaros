// SPDX-License-Identifier: MIT
//! The Agent's surface: GPUI drawer view driven by
//! `agent::AgentController` (with zero Lever IPC or `Model`/entity mutations
//! during `Render::render`), plus the shell-side effect executor, summon
//! gesture handler, and control-socket bounds tracker.

mod code;
mod columns;
mod effects;
mod focus;
mod goals;
mod lightbox;
mod links;
mod live_rows;
mod mark;
mod notes;
mod previews;
mod private_input;
mod project_folder;
mod reading;
mod render;
mod review_gate;
pub(crate) mod rows;
mod run_output;
mod secret;
pub(crate) mod selection;
mod style;
mod subagent_input;
mod thread_choice;
mod thread_list;
mod waits;
mod window;
mod workspace;
mod workspace_preview;

#[cfg(feature = "gallery")]
pub(crate) use effects::MarkOverlay;
pub(crate) use effects::{agent_window, apply_effects_from_app, stop_all_from_mark, sync_mark_overlay};
pub(crate) use mark::{activity_mark, activity_summary, bar_mark_asset, render_mark_stop, render_root_sign};
#[cfg(all(test, feature = "gallery"))]
pub(crate) use render::TRAY_ROWS;
pub(crate) use selection::decode_png_thumbnail_base64;
pub(crate) use window::{
    handle_agent_event, open_activity_from_launcher, open_from_app, open_from_launcher, open_to_target, preload_drawer,
    project_actions_changed, put_agent_surface_away, put_drawer_away, recheck_workspace_previews,
    reconcile_drawer_window, room_beside, spawn_sync_external_drawer_place, summoned, toggle_from_bar,
    trigger_in_drawer_quote,
};

use crowbar_protocol::lever::{
    GeneratedImageLaunchStatus, MAX_NOTE_SEARCH_BYTES, RequestLink, SecretValue, ViewedImageCopy, ViewedImageReply,
    ViewedImageRequest, ViewedImageWire, WorkspaceAction,
};
use effects::{RoutedEffect, ViewEffect, classify_effect, execute_shell_effect};
use gpui::{prelude::*, *};
use lightbox::{LargerPicture, LightboxSource, LightboxState};
use private_input::{Choice, NamedForm, Panel, PasteAs, PrivateEntry};
use std::{cell::RefCell, rc::Rc, time::Duration};
use window::show_agent_surface;

use crate::{
    agent::{
        self, AgentEffect, AgentIntent, FocusTarget, ThreadAction,
        controller::{
            GoalAction, GoalsPanel, LinkedAction, LinkedPage, LinkedView, NoteAction, PairedAction, PairedGoalAction,
            PairedPage, PairedView, PendingIntake, QuoteAt, QuoteInput,
        },
        quote_place::QuotePlace,
    },
    channel::Receiver,
    composer::{Composer, PastePoint},
    compositor::{self, WorkspaceOutcome},
    drawer_place,
    model::{Model, QuotePopoverState, agent_surface_moved},
    quote_card::{CardEvent, QuoteCard, Report},
};

pub(crate) const AGENT_HEADER_HEIGHT: f32 = 52.;
pub(super) const PROJECT_NAME_FIELD: style::Field = style::Field {
    text: 14.,
    height: 24.,
    padding: 4.,
};
const END_WINDOWS_DWELL: std::time::Duration = std::time::Duration::from_millis(500);
const VIEWED_IMAGE_FAILED: &str = "Couldn’t load the larger picture.";
const PROJECT_SEARCH_FIELD: style::Field = style::Field {
    text: 14.,
    height: 24.,
    padding: 2.,
};
const SEARCH_FIELD: style::Field = style::Field {
    text: 13.,
    height: 22.,
    padding: 2.,
};
const RENAME_FIELD: style::Field = style::Field {
    text: 13.,
    height: 20.,
    padding: 0.,
};
/// How wide the floating mark over a fullscreen window may grow: YOLO mode's
/// state, the mark, and its Stop.
pub(super) const MARK_OVERLAY_WIDTH: f32 = 248.;

fn open_from_mark(
    model: &Entity<Model>,
    mark: agent::Mark,
    output: String,
    width: f32,
    display: Option<DisplayId>,
    inspect: bool,
    cx: &mut App,
) {
    if let Some(visit) = mark_visit(model, mark, cx) {
        if inspect && model.read(cx).agent.state().ask_threads().is_empty() {
            window::open_at(model, output, width, display, cx, AgentSurface::show_machine_activity);
        } else {
            window::open_at(model, output, width, display, cx, visit);
        }
    }
}

fn mark_visit(
    model: &Entity<Model>,
    mark: agent::Mark,
    cx: &mut App,
) -> Option<impl FnOnce(&mut AgentSurface, &mut Window, &mut Context<AgentSurface>) + use<>> {
    let m = model.read(cx);
    if m.snapshot.locked || m.agent.state().mark() != mark || m.agent.stopping() {
        return None;
    }
    let protected = !m.agent.state().ask_threads().is_empty();
    let activity = if mark == agent::Mark::Done {
        let results = rows::Activity::finished(m.agent.finished_away());
        if results.finished.is_empty() {
            return None;
        }
        results
    } else if protected || m.agent.has_marked_threads() {
        rows::Activity::for_mark(&m.agent)
    } else {
        return None;
    };
    if !protected
        && let Some(handle) = agent_window(m)
        && handle
            .update(cx, |surface, _, cx| {
                surface.busy_for_activity(cx) || surface.input.read(cx).has_context_menu()
            })
            .unwrap_or(false)
    {
        return None;
    }
    Some(thread_list::visit((!protected).then_some((mark, activity))))
}

fn link_targets(state: &agent::AgentState) -> impl Iterator<Item = &agent::types::ThreadSummary> {
    state.listed(true).filter(|_| state.connected())
}

fn can_follow_thread(state: &agent::AgentState, id: &str, anchored: bool) -> bool {
    state.may_leave() && (anchored || state.thread() != Some(id))
}

/// What the summon gesture, Super+L, does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gesture {
    /// Bring the surface up, with the keyboard.
    Show,
    /// The surface is up and the keyboard elsewhere: bring it back.
    TakeKeyboard,
    /// The keyboard is in the surface: put it away, and give the keyboard
    /// back to the window that had it.
    PutAway,
}

pub(crate) fn gesture_does(up: bool, keyboard_in_surface: bool) -> Gesture {
    match (up, keyboard_in_surface) {
        (false, _) => Gesture::Show,
        (true, false) => Gesture::TakeKeyboard,
        (true, true) => Gesture::PutAway,
    }
}

/// Where the person is in making a thread a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProjectStep {
    /// The ways to do it.
    Sources,
    /// A new folder, from a name.
    Name,
    /// A folder already there, looked for.
    Folder,
    Clone,
    Goals,
    /// The project's notes.
    Notes,
}

/// The ways a thread becomes a project, as the popup lists them: a key, an
/// icon, a name, and what it does.
pub(crate) const PROJECT_SOURCES: [(&str, &str, &str, &str); 2] = [
    (
        "new",
        "folder-plus",
        "New project",
        "Name a new folder and choose where it goes",
    ),
    (
        "folder",
        "folder",
        "Local folder",
        "Use a folder already on this machine",
    ),
];

/// The sources whose name has what the person typed.
pub(crate) fn project_sources(query: &str) -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    let query = query.trim().to_lowercase();
    PROJECT_SOURCES
        .into_iter()
        .filter(|(_, _, name, says)| {
            query.is_empty() || name.to_lowercase().contains(&query) || says.to_lowercase().contains(&query)
        })
        .collect()
}

/// Plain Enter in the focused message box counts once per physical press;
/// held key repeats and modified Enters (like Shift+Enter) are not taken.
pub(crate) fn should_take_composer_enter(is_held: bool, modifiers: &Modifiers, input_focused: bool) -> bool {
    input_focused && !is_held && !modifiers.shift && !modifiers.control && !modifiers.alt && !modifiers.platform
}

/// Alt+digit answers a waiting permission request only on an initial key press
/// while viewing the thread.
pub(crate) fn should_answer_with_alt_digit(is_held: bool, list_view: bool, confirm_delete: bool) -> bool {
    !is_held && !list_view && !confirm_delete
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShimmerArea {
    Thread,
    Subagent,
    Chrome,
}

type AfterDraw = Box<dyn FnOnce(&mut App)>;

/// The controls the drawer lays out in one frame, gathered as it prepaints
/// so the control socket can say where each is.
#[derive(Default)]
pub(crate) struct ControlFrame {
    behind_file_picker: bool,
    after_draw: Option<AfterDraw>,
    pub(crate) controls: Vec<(String, Bounds<Pixels>, bool)>,
    behind: Option<usize>,
    transient_controls: Vec<FocusHandle>,
    preview_tiles: Vec<(u64, Bounds<Pixels>)>,
    decision_choices: Vec<usize>,
    menu_choice: Option<(String, Rc<std::cell::Cell<bool>>)>,
    pub(crate) thread_area: Option<Bounds<Pixels>>,
    parent_area: Option<Bounds<Pixels>>,
    pub(crate) subagent_area: Option<Bounds<Pixels>>,
    shimmer_targets: Vec<(Bounds<Pixels>, ShimmerArea)>,
}

impl ControlFrame {
    pub(super) fn has_visible_shimmer(&self, viewport: Size<Pixels>) -> bool {
        let screen = Bounds {
            origin: point(px(0.), px(0.)),
            size: viewport,
        };
        let intersects = |a: Bounds<Pixels>, b: Bounds<Pixels>| {
            a.size.width > px(0.)
                && a.size.height > px(0.)
                && a.right() > b.left()
                && a.left() < b.right()
                && a.bottom() > b.top()
                && a.top() < b.bottom()
        };
        let within = |bounds: &Bounds<Pixels>, area: Option<Bounds<Pixels>>| {
            area.is_some_and(|area| intersects(*bounds, area) && intersects(*bounds, screen))
        };
        self.shimmer_targets.iter().any(|(bounds, area)| match area {
            ShimmerArea::Thread => within(bounds, self.thread_area),
            ShimmerArea::Subagent => within(bounds, self.subagent_area),
            ShimmerArea::Chrome => intersects(*bounds, screen),
        })
    }
}

/// An empty element over its parent that records the parent's bounds under
/// `id` as the drawer prepaints.
pub(crate) fn tracked(frame: &Rc<RefCell<ControlFrame>>, id: String, in_thread: bool) -> impl IntoElement {
    let frame = frame.clone();
    canvas(
        move |bounds, _, _| frame.borrow_mut().controls.push((id, bounds, in_thread)),
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Goes first in a backdrop that takes every press on the drawer. Counts the
/// controls drawn so far as behind it.
pub(crate) fn takes_presses(frame: &Rc<RefCell<ControlFrame>>) -> impl IntoElement {
    let frame = frame.clone();
    canvas(
        move |_, _, _| {
            let mut frame = frame.borrow_mut();
            frame.behind = Some(frame.controls.len());
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0()
}

pub(super) fn track_shimmer(frame: &Rc<RefCell<ControlFrame>>, area: ShimmerArea) -> impl IntoElement {
    let frame = frame.clone();
    canvas(
        move |bounds, _, _| frame.borrow_mut().shimmer_targets.push((bounds, area)),
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The controls of a frame in the display's logical pixels, leaving out
/// those of the thread scrolled out of view.
pub(crate) fn controls_on_display(frame: &ControlFrame, left: f32) -> Vec<agent::ControlBounds> {
    let round = |v: f32| (v * 10.).round() / 10.;
    frame
        .controls
        .iter()
        .filter(|control| on_display(frame, control))
        .map(|(id, b, _)| {
            let (x, y, w, h): (f32, f32, f32, f32) = (
                b.origin.x.into(),
                b.origin.y.into(),
                b.size.width.into(),
                b.size.height.into(),
            );
            agent::ControlBounds {
                id: id.clone(),
                x: round(left + x),
                y: round(y),
                w: round(w),
                h: round(h),
            }
        })
        .collect()
}

/// How many of the controls on the display, from the first, are behind a
/// backdrop that takes every press. None while there is none.
pub(crate) fn controls_behind(frame: &ControlFrame) -> Option<usize> {
    let drawn = frame.controls.iter().take(frame.behind?);
    Some(drawn.filter(|control| on_display(frame, control)).count())
}

fn on_display(frame: &ControlFrame, (_, b, in_thread): &(String, Bounds<Pixels>, bool)) -> bool {
    let inside = |b: &Bounds<Pixels>, area: &Bounds<Pixels>| {
        let (top, bottom): (f32, f32) = (b.top().into(), b.bottom().into());
        let (area_top, area_bottom): (f32, f32) = (area.top().into(), area.bottom().into());
        top >= area_top - 0.5 && bottom <= area_bottom + 0.5
    };
    let area = frame
        .parent_area
        .as_ref()
        .filter(|area| b.left() < area.right())
        .or_else(|| {
            frame
                .subagent_area
                .as_ref()
                .filter(|area| b.left() >= area.left() && b.right() <= area.right() + px(1.))
        })
        .or(frame.thread_area.as_ref());
    !in_thread || area.is_some_and(|area| inside(b, area))
}

/// Whether the mark shows YOLO mode's state with its one-click off: only
/// over a fullscreen window, since the bar's shield shows it otherwise.
fn mark_shows_yolo(yolo: bool, mark_overlay: bool) -> bool {
    yolo && mark_overlay
}

/// Keeps the `crowbar-shell`-only control-socket snapshot of the drawer and
/// mark up to date.
pub(crate) fn sync_agent_view(model: &Entity<Model>, cx: &App) {
    let m = model.read(cx);
    if let Ok(mut view) = m.agent_view.lock() {
        view.drawer_up = m.agent_window.is_some();
        view.popped_out = view.drawer_up && m.drawer_place.popped;
        view.mark_overlay = m.mark_overlay.is_some();
        view.mark_overlay_output = m.mark_overlay.as_ref().map(|(_, out)| out.clone());
        view.state = m.agent.state().clone();
        let projects = m.agent.project();
        if view.projects.as_slice() != projects.saved.as_ref() {
            view.projects = projects.saved.to_vec();
        }
        view.inspected_project = match &projects.panel {
            agent::controller::ProjectPanel::Inspect(id) if !projects.browse_open => Some(id.clone()),
            _ => None,
        };
        if !view.state.mark_shows_stop() {
            view.mark_stop = None;
        }
        if !mark_shows_yolo(view.state.yolo_mode(), view.mark_overlay) {
            view.mark_yolo = None;
        }
        if !view.drawer_up {
            view.controls.clear();
            view.behind = None;
            view.drawer_output = None;
            view.popped_out = false;
            view.list = None;
            view.draft.clear();
        }
    }
}

#[derive(Default)]
struct PickerHarness {
    id: Option<String>,
    provider: Option<String>,
    show_current_settings: bool,
    at_end: bool,
    mode_focus: Option<(String, FocusHandle)>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum WorkspaceTarget {
    Agent,
    Personal(i32),
}

#[derive(Default)]
struct WorkspaceFeedback {
    notice: Option<&'static str>,
    waiting: Option<Task<()>>,
}

#[derive(Default)]
struct ProjectCursor {
    index: usize,
    action: Option<Box<ThreadAction>>,
    navigated: bool,
    pointer_moved: bool,
    scroll: ScrollHandle,
    gate: review_gate::ReviewGate,
    opened: Option<std::time::Instant>,
    stops: bool,
    output: run_output::RunOutput,
    restore_focus: Option<Subscription>,
}

impl ProjectCursor {
    fn reset(&mut self) {
        self.gate = review_gate::ReviewGate::default();
        self.opened = None;
        self.stops = false;
        self.index = 0;
        self.action = None;
        self.navigated = false;
        self.pointer_moved = false;
        self.scroll.set_offset(Point::default());
    }
}

fn project_search_hint(project: &agent::controller::ProjectFormState) -> &'static str {
    if let Some((hint, _)) = project.paired().and_then(PairedView::input) {
        return hint;
    }
    if project
        .goals()
        .and_then(|goals| goals.paired.as_ref())
        .is_some_and(|form| form.addressing())
    {
        return "IP address and port from fleet accept";
    }
    if let Some((hint, _)) = project.linked.view.as_deref().and_then(LinkedView::input) {
        return hint;
    }
    if project.notes().is_some() {
        return "Search notes";
    }
    if project.picking_destination() {
        "Find a project by name or folder"
    } else {
        "Filter folders or enter a path"
    }
}

/// GPUI view for the Agent's drawer surface.
/// Holds only GPUI handles, inputs, scroll/layout tracking, and subscriptions;
/// all domain and UI state lives in `Model::agent` (`AgentController`).
/// `Render::render` performs zero Lever IPC and zero `Model`/entity mutations
/// (it only clears the view-local scroll flag and publishes prepaint control
/// bounds to `agent_view`).
pub(crate) struct AgentSurface {
    pub(crate) model: Entity<Model>,
    pub(crate) focus: FocusHandle,
    pub(crate) input: Entity<Composer>,
    pub(crate) project_name_input: Entity<crowbar_ui::TextInput>,
    project_folder_input: project_folder::ProjectFolderInput,
    scroll: reading::ScrollState,
    /// The window/display Share popover's target list, so arrow navigation
    /// and initial selection keep the highlighted row in view.
    pub(crate) share_menu_scroll: ScrollHandle,
    pub(crate) scroll_to_bottom: bool,
    pub(crate) output: String,
    pub(crate) left: f32,
    /// The width of the display the surface was summoned on.
    pub(crate) display_width: f32,
    /// The surface is a window of its own, not the drawer.
    pub(crate) popped: bool,
    /// Where the pointer took hold of the drawer's edge, and how wide the
    /// drawer was then, while the person drags it.
    resize_grab: Option<columns::Grab>,
    /// Lever can be reached, as of the frame being drawn.
    pub(crate) reachable: bool,
    /// How many letters of an act's title fit its row, as of the frame
    /// being drawn.
    pub(crate) act_chars: usize,
    /// The person's home, as of the frame being drawn, where Lever has said.
    pub(crate) home: Option<String>,
    /// The names of the apps the requests in front ask to start, by their
    /// entries' IDs, as of the frame being drawn.
    pub(crate) app_names: std::collections::HashMap<String, String>,
    /// The blocks of code the person set to scroll sideways, not wrap.
    pub(crate) unwrapped_code: std::collections::HashSet<String>,
    /// The block of code copied a moment ago, which says so.
    pub(crate) copied_code: Option<String>,
    /// The thread the two above are of.
    pub(crate) code_thread: Option<String>,
    /// Where the person is in the project popup, and the row the keys are on.
    pub(crate) project_step: ProjectStep,
    project_row: ProjectCursor,
    /// Highlighted row in the open Share popover (Clipboard or Window/Display),
    /// reset whenever the open popover kind changes.
    pub(crate) share_menu_row: usize,
    pub(crate) share_menu_seen: Option<agent::ShareMenuKind>,
    /// What the person typed to narrow what the project popup lists.
    pub(crate) project_search: Entity<crowbar_ui::TextInput>,
    _project_search_sub: Subscription,
    /// The picker of Model, effort, and mode is up over the message box.
    pub(crate) picker_open: bool,
    /// The harness the person turned to on the picker's rail.
    picker_harness: PickerHarness,
    /// What the person typed to find a Model in the picker.
    pub(crate) picker_search: Entity<crowbar_ui::TextInput>,
    _picker_sub: Subscription,
    /// When a press outside the picker closed it, so that the same press on
    /// the control that opens it does not open it again.
    picker_closed: Option<std::time::Instant>,
    /// What the person typed to narrow the list of threads.
    pub(crate) filter_input: Entity<crowbar_ui::TextInput>,
    _filter_sub: Subscription,
    /// The thread whose title the person is typing over, in its row.
    pub(crate) renaming: Option<thread_list::Rename>,
    /// The title the field opened with: left as it is, it names nothing.
    pub(crate) rename_was: String,
    pub(crate) rename_input: Entity<crowbar_ui::TextInput>,
    _rename_sub: Subscription,
    /// Takes the title typed when the keyboard leaves the field.
    pub(crate) rename_blur: Option<Subscription>,
    /// Timer that auto-advances after selecting a single-choice Q&A option.
    pub(crate) question_advance_task: Option<Task<()>>,
    pub(crate) frame: Rc<RefCell<ControlFrame>>,
    pub(crate) quotes: selection::QuoteSelection,
    _input_sub: Subscription,
    _input_events_sub: Subscription,
    _project_name_sub: Subscription,
    _release_sub: Subscription,
    _tick: Task<()>,
}

impl AgentSurface {
    fn subagent_input(&self) -> Option<&subagent_input::SubagentInput> {
        self.scroll.subagent_input.as_ref()
    }

    fn mount_subagent_input(
        &mut self,
        target: Option<agent::types::SubagentTarget>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.subagent_input().map(|input| &input.target) == target.as_ref() {
            return;
        }
        if self.subagent_input_focused(window, cx) {
            cx.defer_in(window, |this, w, cx| w.focus(&this.focus, cx));
        }
        let palette = self.model.read(cx).palette().to_ui_palette();
        self.scroll.subagent_input =
            target.map(|target| subagent_input::SubagentInput::new(target, text.to_owned(), palette, cx));
    }

    fn subagent_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.subagent_input()
            .is_some_and(|input| input.field.focus_handle(cx).is_focused(window))
    }

    fn edit_subagent(&self, target: &agent::types::SubagentTarget, text: String, cx: &mut Context<Self>) {
        self.model.update(cx, |m, _| m.agent.edit_subagent(target, text));
    }

    fn send_subagent_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.subagent_input() else { return };
        if !editor.field.read(cx).is_composing() {
            let target = editor.target.clone();
            let text = editor.field.read(cx).text().to_owned();
            self.edit_subagent(&target, text, cx);
            self.action(ThreadAction::MessageSubagent(target), window, cx);
        }
    }

    fn navigation(&self) -> &thread_list::Navigation {
        &self.scroll.list
    }

    fn navigation_mut(&mut self) -> &mut thread_list::Navigation {
        &mut self.scroll.list
    }

    fn editing_thread_list(&self, window: &Window, cx: &App) -> bool {
        self.rename_input.focus_handle(cx).is_focused(window) || self.filter_input.focus_handle(cx).is_focused(window)
    }

    fn browsing_threads(&self, window: &Window, cx: &App) -> bool {
        self.editing_thread_list(window, cx) || self.navigation().sidebar_focused(window, cx)
    }

    fn return_to_thread(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.composer_focused {
            self.focus_composer(w, cx);
        } else {
            w.focus(&self.focus, cx);
        }
    }

    fn list_scroll(&self) -> &ScrollHandle {
        &self.scroll.list.sidebar
    }

    fn task_link_focus(&self, control: &str, child: &str, state: &agent::AgentState) -> Option<&FocusHandle> {
        self.scroll
            .task_focus
            .iter()
            .find(|saved| saved.control == control && saved.child == child && state.thread() == Some(&saved.parent))
            .map(|saved| &saved.handle)
    }

    fn remember_task_focus(&mut self, control: &str, child: &str, window: &Window, cx: &App) {
        if let Some(parent) = self.model.read(cx).agent.state().thread()
            && let Some(handle) = window.focused(cx)
        {
            self.scroll.task_focus.retain(|saved| saved.parent != parent);
            self.scroll.task_focus.push(focus::TaskFocus {
                parent: parent.to_owned(),
                child: child.to_owned(),
                control: control.to_owned(),
                handle,
                pending: true,
            });
        }
    }

    fn closing_notice_shown(&self) -> Option<&focus::ClosingNotice> {
        self.scroll.closing.as_ref()
    }

    fn follow_closing_notice(&mut self, shown: Option<(&str, &str)>, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.scroll.closing.as_ref();
        if last.map(|notice| (notice.thread.as_str(), notice.revision.as_str())) == shown {
            return;
        }
        let focused = last
            .filter(|notice| notice.panel.contains_focused(window, cx))
            .and_then(|_| window.focused(cx));
        self.scroll.closing = shown.map(|(thread, revision)| focus::ClosingNotice {
            thread: thread.to_owned(),
            revision: revision.to_owned(),
            since: cx.background_executor().now(),
            panel: cx.focus_handle(),
        });
        if let Some(previous) = focused {
            cx.defer_in(window, move |this, w, cx| {
                if previous.is_focused(w) {
                    let rest = this.model.read(cx).agent.resting_focus();
                    this.apply_view_effect(ViewEffect::Focus(rest), Some(w), cx);
                }
            });
        }
    }

    fn follow_lost_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.project_folder_input.work_place_focused = self.work_place_focus().contains_focused(window, cx);
        self.project_row
            .restore_focus
            .get_or_insert_with(|| cx.on_focus_lost(window, Self::restore_lost_focus));
    }

    fn restore_lost_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent = &self.model.read(cx).agent;
        if matches!(
            agent.project().panel,
            agent::controller::ProjectPanel::Run(_) | agent::controller::ProjectPanel::Goals(_)
        ) {
            self.focus_composer(window, cx);
            cx.defer_in(window, |_, _, cx| cx.notify());
        } else if self.project_folder_input.work_place_focused {
            let rest = agent.resting_focus();
            cx.defer_in(window, move |this, w, cx| {
                this.apply_view_effect(ViewEffect::Focus(rest), Some(w), cx);
            });
        }
    }

    fn ends_windows_too_soon(&self, action: &ThreadAction, cx: &App) -> bool {
        matches!(action, ThreadAction::AnswerClosing { thread, revision, end: true }
        if self.closing_notice_shown().is_none_or(|notice| {
            notice.thread != *thread
                || notice.revision != *revision
                || cx.background_executor().now().saturating_duration_since(notice.since) < END_WINDOWS_DWELL
        }))
    }

    fn decision_focus(&self) -> Option<&focus::DecisionFocus> {
        self.scroll.decision.as_ref()
    }

    fn retry_question_focus(&self) -> Option<&FocusHandle> {
        self.scroll.retry_question.as_ref()
    }

    fn task_decision_anchor(&self, turn: u64) -> (Option<&FocusHandle>, Canvas<()>) {
        (
            self.scroll.task_decision.as_ref(),
            self.scroll.active.check_anchor(turn),
        )
    }

    fn composer_focus(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }

    fn stop_focus(&self) -> &focus::StopFocus {
        &self.scroll.stops
    }

    pub(crate) fn new(
        model: Entity<Model>,
        output: String,
        left: f32,
        display_width: f32,
        popped: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let ignored = model.update(cx, |m, _| m.agent.spelling_scope());
        let initial_placeholder = model.read(cx).agent.composer_placeholder();
        let palette = model.read(cx).palette();
        let ui_palette = palette.to_ui_palette();
        let input = cx.new(|cx| {
            let mut composer = Composer::for_thread(initial_placeholder, 16384, cx);
            composer.palette = palette;
            let agent = &model.read(cx).agent;
            if agent.drawer_up() {
                composer.set_text(agent.current_draft().to_owned(), cx);
            }
            composer.check_spelling(ignored, cx);
            composer.set_suggestion(model.read(cx).agent.suggestion().map(str::to_owned), cx);
            composer
        });
        cx.on_release(Self::clear_private_inputs).detach();
        cx.on_release(Self::clear_private_entry).detach();
        cx.on_release(|this, cx| this.clear_workspace_previews(None, cx))
            .detach();
        let quotes = selection::QuoteSelection::new(palette, cx);
        let project_name_input = cx.new(|cx| {
            let field = crowbar_ui::TextInput::new("Project name", crowbar_fs::new_folder::MAX_NAME_BYTES, cx)
                .with_aria_label("Project name")
                .with_submit_cancel_keys(false);
            PROJECT_NAME_FIELD.fit(field, ui_palette)
        });
        let project_folder_input = project_folder::ProjectFolderInput::new(palette, cx);
        let list_place = model.read(cx).agent.list_place().clone();
        let filter_input = cx.new(|cx| {
            let field = crowbar_ui::TextInput::new("Filter threads", 128, cx).with_submit_cancel_keys(false);
            let mut field = SEARCH_FIELD.fit(field, ui_palette);
            field.set_text(list_place.filter.clone(), cx);
            field
        });
        let filter_sub = cx.observe(&filter_input, |_, _, cx| cx.notify());
        let rename_input = cx.new(|cx| {
            // Let the thread row handle Enter and Escape so rename commit/cancel closes the inline field.
            let field = crowbar_ui::TextInput::new("Thread title", 200, cx)
                .with_tab_stop(false)
                .with_submit_cancel_keys(false);
            RENAME_FIELD.fit(field, ui_palette)
        });
        let rename_sub = cx.observe(&rename_input, |_, _, cx| cx.notify());
        let picker_search = cx.new(|cx| {
            let field = crowbar_ui::TextInput::new("Search Models", 128, cx).with_submit_cancel_keys(false);
            SEARCH_FIELD.fit(field, ui_palette)
        });
        let picker_sub = cx.observe(&picker_search, |_, _, cx| cx.notify());
        let project_search = cx.new(|cx| {
            let field = crowbar_ui::TextInput::new(
                project_search_hint(model.read(cx).agent.project()),
                MAX_NOTE_SEARCH_BYTES,
                cx,
            )
            .with_submit_cancel_keys(false);
            PROJECT_SEARCH_FIELD.fit(field, ui_palette)
        });
        let project_search_sub = cx.subscribe(&project_search, |this, search, event, cx| {
            if *event == crowbar_ui::TextInputEvent::Changed {
                this.project_row.reset();
                if let Some(view) = this.model.read(cx).agent.project().paired() {
                    let input = search.read(cx).text();
                    if view.input().is_some_and(|(_, current)| current != input) {
                        this.project_review_scroll().set_offset(Point::default());
                        this.update_project_field(AgentIntent::Paired(PairedAction::Input(input.to_owned())), cx);
                    }
                    return;
                }
                if let Some(view) = &this.model.read(cx).agent.project().linked.view {
                    let input = search.read(cx).text();
                    if view.input().is_some_and(|(_, current)| current != input) {
                        this.update_project_field(AgentIntent::Linked(LinkedAction::Input(input.to_owned())), cx);
                    }
                    return;
                }
                if let Some(form) = this
                    .goals_panel(cx)
                    .and_then(|g| g.paired.as_ref())
                    .filter(|f| f.addressing())
                {
                    let text = search.read(cx).text();
                    if form.address != text {
                        let update = ThreadAction::Goal(GoalAction::Paired(PairedGoalAction::Address(text.to_owned())));
                        this.update_project_field(AgentIntent::Action(update), cx);
                    }
                    return;
                }
                if this.project_step == ProjectStep::Notes {
                    let typed = NoteAction::Search(search.read(cx).text().to_owned());
                    this.update_project_field(AgentIntent::Action(ThreadAction::Note(typed)), cx);
                }
                if search.read(cx).is_empty() {
                    this.project_row.action = this.model.read(cx).agent.recovery_destination().map(Box::new);
                }
                cx.notify();
            }
        });
        let focus = cx.focus_handle();

        let input_sub = cx.observe(&input, |this, _, cx| this.sync_input(cx));
        let input_events_sub = cx.subscribe(
            &input,
            |this, _, event: &crate::composer::ComposerEvent, cx| match event {
                crate::composer::ComposerEvent::AcceptSuggestion(text) => {
                    if this.input.read(cx).text().is_empty() {
                        let effects = this.model.update(cx, |m, _| {
                            m.agent.handle_intent(AgentIntent::AcceptSuggestion(text.clone()))
                        });
                        this.apply_effects(effects, None, cx);
                    }
                }
                crate::composer::ComposerEvent::PasteRequested => this.handle_composer_paste(cx),
            },
        );
        let project_name_sub = cx.observe(&project_name_input, |this, name_input, cx| {
            let name = name_input.read(cx).text().to_string();
            this.update_project_field(AgentIntent::ProjectNameChanged(name), cx);
        });
        let release_sub = cx.on_release(|this, cx| {
            if agent_window(this.model.read(cx)).is_some_and(|window| window.entity(cx).is_err()) {
                this.remember_place(None, cx);
                this.remember_list(None, cx);
                if reconcile_drawer_window(&this.model, cx) {
                    cx.refresh_windows();
                }
            }
        });
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |this, cx| {
                    this.tick_machine_activity(cx);
                    if this.model.read(cx).agent.elapsed_time_running() {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });

        Self {
            model,
            focus,
            input,
            project_name_input,
            project_folder_input,
            scroll: reading::ScrollState {
                list: thread_list::Navigation::from_place(list_place),
                ..Default::default()
            },
            share_menu_scroll: ScrollHandle::new(),
            scroll_to_bottom: false,
            output,
            left,
            display_width,
            popped,
            resize_grab: None,
            reachable: true,
            act_chars: 40,
            home: None,
            app_names: Default::default(),
            unwrapped_code: Default::default(),
            copied_code: None,
            code_thread: None,
            project_step: ProjectStep::Sources,
            project_row: ProjectCursor::default(),
            share_menu_row: 0,
            share_menu_seen: None,
            project_search,
            _project_search_sub: project_search_sub,
            picker_open: false,
            picker_harness: PickerHarness::default(),
            picker_search,
            _picker_sub: picker_sub,
            picker_closed: None,
            filter_input,
            _filter_sub: filter_sub,
            renaming: None,
            rename_was: String::new(),
            rename_input,
            _rename_sub: rename_sub,
            rename_blur: None,
            question_advance_task: None,
            frame: Rc::new(RefCell::new(ControlFrame::default())),
            quotes,
            _input_sub: input_sub,
            _input_events_sub: input_events_sub,
            _project_name_sub: project_name_sub,
            _release_sub: release_sub,
            _tick: tick,
        }
    }

    /// The palette this surface draws with: the person's, capped while the surface is cramped.
    pub(crate) fn palette(&self, cx: &App) -> crate::theme::Palette {
        style::fitted(self.model.read(cx).palette(), self.scroll.viewport_height)
    }

    /// The height this surface last drew at, which decides whether it is cramped.
    pub(crate) fn height(&self) -> Option<f32> {
        self.scroll.viewport_height
    }

    pub(crate) fn fit_palette(&mut self, window: &Window, cx: &mut Context<Self>) -> crate::theme::Palette {
        let before = self.palette(cx).to_ui_palette();
        self.scroll.viewport_height = Some(window.viewport_size().height.into());
        let fitted = self.palette(cx);
        if fitted.to_ui_palette() != before {
            self.sync_palette(cx);
        }
        fitted
    }

    /// Gives the child inputs the palette this surface draws with, when the theme, the text size or the room changes.
    pub(crate) fn sync_palette(&mut self, cx: &mut Context<Self>) {
        let p = self.palette(cx);
        let ui_p = p.to_ui_palette();
        self.input.update(cx, |input, _| input.palette = p);
        self.quotes.card.set_palette(p, cx);
        if let Some(input) = self.subagent_input() {
            input.field.update(cx, |field, _| field.set_palette(ui_p));
        }
        self.navigation().set_search_palette(ui_p, cx);
        self.project_folder_input.set_palette(p, cx);
        if let Some(panel) = self.named_form() {
            panel.form.set_palette(ui_p, cx);
        }
        if let Some(form) = self.decision_focus().and_then(|focus| focus.secret.as_ref()) {
            form.set_palette(ui_p, cx);
        }
        if let Some(form) = self.decision_focus().and_then(|focus| focus.threads.as_ref()) {
            form.search.clone().update(cx, |input, _| input.set_palette(ui_p));
        }
        if let Some(form) = self.decision_focus().and_then(|focus| focus.note.as_ref()) {
            form.set_palette(p, cx);
        }
        for field in [
            &self.project_name_input,
            &self.filter_input,
            &self.rename_input,
            &self.picker_search,
            &self.project_search,
        ] {
            field.update(cx, |input, _| input.set_palette(ui_p));
        }
        self.sync_shimmer_ticker(cx);
        cx.notify();
    }

    pub(super) fn prepare_shimmer_frame(&mut self, cx: &mut Context<Self>) {
        let should_prepare = {
            let m = self.model.read(cx);
            let reachable = m.agent.state().configured() && m.agent.state().connected();
            render::shimmer::shimmer_should_tick(
                m.agent.drawer_up(),
                m.agent.has_live_shimmer(),
                m.preferences.reduced_motion,
                reachable,
            )
        };
        if should_prepare {
            if self.scroll.live_motion.shimmer_start.is_none() {
                self.scroll.live_motion.shimmer_start = Some(std::time::Instant::now());
            }
        } else {
            self.scroll.live_motion.shimmer_rendered.set(false);
            self.scroll.live_motion.shimmer_task = None;
            self.scroll.live_motion.shimmer_start = None;
        }
    }

    pub(super) fn finish_shimmer_frame(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.scroll.live_motion.shimmer_rendered.set(visible);
        self.sync_shimmer_ticker(cx);
    }

    pub(super) fn sync_shimmer_ticker(&mut self, cx: &mut Context<Self>) {
        let should_tick = {
            let m = self.model.read(cx);
            let reachable = m.agent.state().configured() && m.agent.state().connected();
            let visible = m.agent.has_live_shimmer() && self.scroll.live_motion.shimmer_rendered.get();
            render::shimmer::shimmer_should_tick(m.agent.drawer_up(), visible, m.preferences.reduced_motion, reachable)
        };
        if !should_tick {
            self.scroll.live_motion.shimmer_task = None;
            self.scroll.live_motion.shimmer_start = None;
            return;
        }
        if self.scroll.live_motion.shimmer_start.is_none() {
            self.scroll.live_motion.shimmer_start = Some(std::time::Instant::now());
        }
        if self.scroll.live_motion.shimmer_task.is_some() {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(render::shimmer::SHIMMER_TICK_MS))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    let should = {
                        let m = this.model.read(cx);
                        let reachable = m.agent.state().configured() && m.agent.state().connected();
                        let visible = m.agent.has_live_shimmer() && this.scroll.live_motion.shimmer_rendered.get();
                        render::shimmer::shimmer_should_tick(
                            m.agent.drawer_up(),
                            visible,
                            m.preferences.reduced_motion,
                            reachable,
                        )
                    };
                    if should {
                        cx.notify();
                        true
                    } else {
                        this.scroll.live_motion.shimmer_task = None;
                        this.scroll.live_motion.shimmer_start = None;
                        false
                    }
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        });
        self.scroll.live_motion.shimmer_task = Some(task);
    }

    pub(super) fn shimmer_phase(&self, reduced_motion: bool) -> Option<f32> {
        let start = self.scroll.live_motion.shimmer_start?;
        render::shimmer::shimmer_phase_for_elapsed(start.elapsed(), reduced_motion)
    }

    pub(super) fn live_tails(&self) -> &Rc<RefCell<std::collections::HashMap<String, reading::LiveTailEntry>>> {
        &self.scroll.live_motion.live_tails
    }

    pub(super) fn clear_live_tails(&self) {
        self.scroll.live_motion.live_tails.borrow_mut().clear();
    }

    fn live_rows(&self) -> &RefCell<live_rows::LiveRows> {
        &self.scroll.live_motion.live_rows
    }

    pub(super) fn follow_live_rows(&self, turns: &[agent::Turn], open_subagent: Option<&str>, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if !self.live_rows().borrow_mut().follow(turns, open_subagent, now) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(live_rows::NAME_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if this.live_rows().borrow_mut().reveal(cx.background_executor().now()) {
                    this.stay_at_end();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn retain_live_tails(&self, keep: &std::collections::HashSet<String>) {
        self.scroll
            .live_motion
            .live_tails
            .borrow_mut()
            .retain(|key, _| keep.contains(key));
    }

    #[cfg(test)]
    pub(super) fn shimmer_ticking(&self) -> bool {
        self.scroll.live_motion.shimmer_task.is_some()
    }

    fn docked_ask<'a>(
        &self,
        controller: &'a agent::AgentRenderSnapshot,
    ) -> Option<&'a std::sync::Arc<agent::PendingAskSnapshot>> {
        controller.pending_ask.as_ref().filter(|_| {
            !controller.confirm_promotion
                && render::docked_ask_visible(
                    self.picker_open,
                    controller.share_menu.is_some() || controller.menu.is_some(),
                )
        })
    }

    fn answering_ask(&self, thread: &str, cx: &App) -> Option<agent::PendingAskSnapshot> {
        let agent = &self.model.read(cx).agent;
        if self.answering_thread(thread, cx)
            && render::docked_ask_visible(self.picker_open, agent.share_menu_open() || agent.menu().is_some())
        {
            agent.pending_ask()
        } else {
            None
        }
    }

    fn private_form_mut(&mut self) -> Option<&mut secret::SecretForm> {
        self.scroll.decision.as_mut()?.secret.as_mut()
    }

    fn thread_form_mut(&mut self) -> Option<&mut thread_choice::ThreadForm> {
        self.scroll.decision.as_mut()?.threads.as_mut()
    }

    fn suggested_note_mut(&mut self) -> Option<&mut notes::NoteForm> {
        self.scroll.decision.as_mut()?.note.as_mut()
    }

    fn note_source_name(&self, source: &str, cx: &App) -> String {
        notes::source_name(source, self.model.read(cx).agent.state().threads())
    }

    fn can_keep_selection(&self, cx: &App) -> bool {
        let agent = &self.model.read(cx).agent;
        agent.can_open_project_panel() && agent::controller::notes_project(agent.state(), agent.project()).is_some()
    }

    fn selected_passage(&self, cx: &App) -> Option<(String, Option<String>)> {
        let selected = self.selection_quote(self.model.read(cx).agent.state())?;
        let source = selected
            .place
            .and_then(|place| crowbar_protocol::lever::message_link(&place.thread, place.point?));
        Some((selected.extracted.markdown, source))
    }

    fn goals_panel<'a>(&self, cx: &'a App) -> Option<&'a GoalsPanel> {
        self.model.read(cx).agent.project().goals()
    }

    fn goal_form(&self) -> &goals::GoalForm {
        &self.project_folder_input.goals
    }

    fn note_form(&self) -> &notes::NoteForm {
        &self.project_folder_input.note
    }

    fn note_form_mut(&mut self) -> &mut notes::NoteForm {
        &mut self.project_folder_input.note
    }

    fn note_typed(&mut self, cx: &mut Context<Self>) {
        let draft = self.note_form().draft(cx);
        self.update_project_field(AgentIntent::Action(ThreadAction::Note(NoteAction::Typed(draft))), cx);
    }

    fn editing_note(&self, cx: &App) -> bool {
        self.model.read(cx).agent.project().note_drafts.form().is_some()
    }

    fn note_must_be_read(&self, cx: &App) -> bool {
        let edit = self.model.read(cx).agent.project().note_drafts.form();
        edit.is_some_and(agent::controller::NoteEdit::must_be_read)
    }

    fn read_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_form().read_on();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn selected_note(&self, cx: &App) -> Option<String> {
        let notes = self.model.read(cx).agent.project().notes()?;
        Some(notes.notes()[notes.selected()?].id.clone())
    }

    fn scroll_notes(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let scrolled = self.project_folder_input.scroll_review(key, px(20.));
        if scrolled {
            cx.notify();
        }
        scrolled
    }

    fn open_note_file(&mut self, project: &str, path: &str, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let Some(project) = model.agent.project().get(project) else {
            return;
        };
        let file = std::path::Path::new(&project.primary).join(path);
        let launcher = model.launcher_client.clone();
        let unopened = NoteAction::Unopened(path.to_owned());
        self.quotes.opening_link = Some(links::open(
            move || launcher.open_file(&file),
            |this, _, cx| this.update_project_field(AgentIntent::Action(ThreadAction::Note(unopened)), cx),
            cx,
        ));
    }

    fn project_search_focused(&self, window: &Window, cx: &App) -> bool {
        self.project_search.focus_handle(cx).is_focused(window)
    }

    fn composing_search(&self, cx: &App) -> bool {
        self.project_search.read(cx).is_composing()
    }

    fn project_folders(&self, project: Option<&str>, cx: &App) -> Vec<String> {
        let agent = &self.model.read(cx).agent;
        let project = project.or_else(|| agent.state().open_thread_project());
        let project = project.and_then(|id| agent.project().get(id));
        project.map_or_default(|project| {
            let primary = std::iter::once(&project.primary);
            primary.chain(&project.folders).cloned().collect()
        })
    }

    fn fill_note_form(&mut self, cx: &mut Context<Self>) {
        let editing = self.model.read(cx).agent.project().note_drafts.form();
        if let Some(draft) = editing.map(|edit| edit.draft.clone()) {
            self.note_form_mut().fill(&draft, cx);
        }
    }

    fn thread_offers(&self, cx: &App) -> thread_choice::Offers {
        thread_choice::Offers::of(&self.model.read(cx).agent)
    }

    fn focus_after_interruption(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.scroll.guard_request_keys = true;
    }

    fn private_entry(&self) -> Option<&PrivateEntry> {
        self.scroll.private_entry.as_ref()
    }

    fn can_keep_private(&self, cx: &App) -> bool {
        let agent = &self.model.read(cx).agent;
        agent.accepts_files() && !agent.state().takes_text_only()
    }

    fn private_intake(&self, source: agent::DraftIntake, cx: &mut App) -> PendingIntake {
        self.model.update(cx, |m, _| {
            let (key, _) = m.agent.attachment_intake_context();
            m.agent.track_intake(&key, source)
        })
    }

    fn accepts_entry(&self, entry: &PrivateEntry, cx: &App) -> bool {
        let agent = &self.model.read(cx).agent;
        agent.accepts_input(&entry.pending) && !agent.project_form_open() && agent.state().connected()
    }

    fn clear_private_entry(&mut self, cx: &mut App) {
        if let Some(PrivateEntry {
            panel: Panel::Form(panel),
            ..
        }) = self.scroll.private_entry.take()
        {
            panel.form.clear(cx);
        }
    }

    fn check_private_entry(&mut self, cx: &mut App) {
        if self.private_entry().is_some_and(|entry| !self.accepts_entry(entry, cx)) {
            self.clear_private_entry(cx);
        }
    }

    fn dismiss_private_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.scroll.private_entry.is_none() {
            return false;
        }
        self.clear_private_entry(cx);
        self.focus_composer(window, cx);
        cx.notify();
        true
    }

    fn named_form(&self) -> Option<&NamedForm> {
        match &self.private_entry()?.panel {
            Panel::Form(panel) => Some(panel),
            _ => None,
        }
    }

    fn toggle_attach_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_private_entry(window, cx) || !self.model.read(cx).agent.accepts_files() {
            return;
        }
        let handles = std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        window.focus(&handles[0], cx);
        self.scroll.private_entry = Some(PrivateEntry {
            pending: self.private_intake(agent::DraftIntake::SecretForm, cx),
            panel: Panel::Menu(handles),
        });
        cx.notify();
    }

    fn open_secret_form(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let agent = &self.model.read(cx).agent;
        if !agent.composer_visible() || !self.can_keep_private(cx) {
            return;
        }
        self.clear_private_entry(cx);
        let Some(panel) = NamedForm::open(name, self.palette(cx).to_ui_palette(), window, cx) else {
            return;
        };
        self.scroll.private_entry = Some(PrivateEntry {
            pending: self.private_intake(agent::DraftIntake::SecretForm, cx),
            panel: Panel::Form(panel),
        });
        cx.notify();
    }

    fn add_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.check_private_entry(cx);
        let Some(PrivateEntry {
            panel: Panel::Form(panel),
            ..
        }) = &mut self.scroll.private_entry
        else {
            return;
        };
        if panel.form.inputs.iter().any(|input| input.read(cx).is_composing()) {
            return;
        }
        let name = panel.form.inputs[0].read(cx).text().trim().to_owned();
        let value = SecretValue::new(panel.form.inputs[1].read(cx).text());
        let values = [(name, value)].into();
        if let Err(error) = self.model.read(cx).agent.check_secrets(&values) {
            panel.error = Some(error);
            cx.notify();
            return;
        }
        self.clear_private_entry(cx);
        self.dispatch_intent(AgentIntent::StageSecrets(values), window, cx);
        self.focus_composer(window, cx);
    }

    fn entry_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(entry) = &self.scroll.private_entry else {
            return false;
        };
        if event.keystroke.modifiers.modified() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        if let Panel::Form(panel) = &entry.panel
            && let Some(index) = panel.form.focused(window, cx)
        {
            if panel.form.inputs[index].read(cx).is_composing() {
                return false;
            }
            if key == "enter" {
                if !event.is_held {
                    if let Some(next) = panel.form.inputs.get(index + 1) {
                        window.focus(&next.focus_handle(cx), cx);
                    } else {
                        self.add_secret(window, cx);
                    }
                }
                return true;
            }
        }
        if let Panel::Menu(handles) = &entry.panel
            && let Some(i) = handles.iter().position(|h| h.is_focused(window))
            && matches!(key, "up" | "down")
        {
            let step = if key == "up" { handles.len() - 1 } else { 1 };
            window.focus(&handles[(i + step) % handles.len()], cx);
            return true;
        }
        key == "escape" && self.dismiss_private_entry(window, cx)
    }

    fn focus_paste_choice(&self, window: &mut Window, cx: &mut App) -> bool {
        if let Some(PrivateEntry {
            panel: Panel::Paste(choice),
            ..
        }) = &self.scroll.private_entry
            && self.composer_focus(cx).is_focused(window)
        {
            window.focus(&choice.first, cx);
            return true;
        }
        false
    }

    fn empty_request_field(&self, cx: &App) -> Option<(RequestLink, Entity<crowbar_ui::TextInput>)> {
        let focus = self.decision_focus()?;
        let ask = &focus.shown;
        let request = ask.private_request()?;
        if !focus.ready()
            || !self
                .answering_ask(&ask.link.thread, cx)
                .is_some_and(|live| !live.collapsed && ask.same_request(&live))
        {
            return None;
        }
        let form = focus.secret.as_ref()?;
        let mut empty = request.fields.iter().zip(&form.inputs).filter(|(field, input)| {
            let input = input.read(cx);
            field.secret && input.is_masked() && input.is_empty() && !input.is_composing()
        });
        let (_, input) = empty.next()?;
        empty.next().is_none().then(|| (ask.link.clone(), input.clone()))
    }

    fn paste_destination(&self, choice: &Choice, cx: &App) -> Option<Entity<crowbar_ui::TextInput>> {
        let (link, id) = choice.request.as_ref()?;
        let (live, input) = self.empty_request_field(cx)?;
        (&live == link && input.entity_id() == *id).then_some(input)
    }

    fn offer_private_paste(
        &mut self,
        point: PastePoint,
        offer: agent::private_paste::PrivatePaste,
        cx: &mut Context<Self>,
    ) {
        if self.scroll.private_entry.is_some() {
            self.input_failed("Finish the private input first, then paste again.".into(), cx);
            return;
        }
        let request = offer
            .single_value()
            .and_then(|_| self.empty_request_field(cx))
            .map(|(link, input)| (link, input.entity_id()));
        self.scroll.private_entry = Some(PrivateEntry {
            pending: self.private_intake(agent::DraftIntake::PrivatePaste, cx),
            panel: Panel::Paste(Choice {
                point,
                offer,
                request,
                first: cx.focus_handle().tab_stop(true),
            }),
        });
        self.cancel_question_auto_advance();
        cx.notify();
    }

    fn check_pasted_text<'a>(
        &self,
        point: &PastePoint,
        text: &str,
        private: impl Iterator<Item = &'a str>,
        cx: &App,
    ) -> Result<(), &'static str> {
        let Some(preview) = self.input.read(cx).preview_paste(point, text) else {
            return Err("Couldn’t paste here. Try again.");
        };
        self.model.read(cx).agent.check_public_text(preview.text.as_str())?;
        let mut private = private.peekable();
        if private.peek().is_some() && preview.private_offer().is_some() {
            return Err("Paste each key separately.");
        }
        if private.any(|value| preview.text.as_str().contains(value)) {
            return Err("Keep the secret value out of the message.");
        }
        Ok(())
    }

    fn choose_paste(&mut self, action: PasteAs, window: &mut Window, cx: &mut Context<Self>) {
        use std::borrow::Cow;

        self.check_private_entry(cx);
        let Some(PrivateEntry {
            panel: Panel::Paste(choice),
            ..
        }) = self
            .scroll
            .private_entry
            .take_if(|entry| matches!(entry.panel, Panel::Paste(_)))
        else {
            return;
        };
        let mut attached = None;
        let mut fill = None;
        let text = match action {
            PasteAs::Text => Cow::Borrowed(choice.offer.original()),
            PasteAs::Private => {
                let staged = self.model.read(cx).agent.staged_secrets();
                let taken: Vec<_> = staged.iter().filter(|s| !s.missing).map(|s| s.name.as_str()).collect();
                let (public, values) = match choice.offer.private(&taken) {
                    Ok(split) => split,
                    Err(message) => return self.paste_failed(message, window, cx),
                };
                if let Err(message) = self.model.read(cx).agent.check_secrets(&values) {
                    return self.paste_failed(message, window, cx);
                }
                attached = Some(values);
                Cow::Owned(public)
            }
            PasteAs::Answer => {
                let Some(input) = self.paste_destination(&choice, cx) else {
                    return self.paste_failed("That field is no longer waiting. Paste again.", window, cx);
                };
                let (public, _) = match choice.offer.private(&[]) {
                    Ok(split) => split,
                    Err(message) => return self.paste_failed(message, window, cx),
                };
                fill = Some(input);
                Cow::Owned(public)
            }
        };
        let edges = choice.offer.edges().filter(|_| action != PasteAs::Text);
        if let Some((before, after)) = edges {
            choice.point.include_edges(before, after);
        }
        if !text.is_empty() || edges.is_some() {
            let private = attached
                .iter()
                .flat_map(|values| values.values().map(SecretValue::as_str))
                .chain(fill.as_ref().and_then(|_| choice.offer.single_value()));
            if let Err(message) = self.check_pasted_text(&choice.point, &text, private, cx) {
                return self.paste_failed(message, window, cx);
            }
            if !self
                .input
                .update(cx, |composer, cx| composer.paste_whole_at(choice.point, &text, cx))
            {
                return self.paste_failed("Couldn’t paste the whole message here. Try again.", window, cx);
            }
            self.sync_input(cx);
        }
        if let Some(input) = fill
            && let Some(value) = choice.offer.single_value()
        {
            input.update(cx, |input, cx| input.set_text(value, cx));
            window.focus(&input.focus_handle(cx), cx);
        } else {
            if let Some(values) = attached {
                self.dispatch_intent(AgentIntent::StageSecrets(values), window, cx);
            }
            self.focus_composer(window, cx);
        }
        cx.notify();
    }

    fn paste_failed(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input_failed(message.into(), cx);
        self.focus_composer(window, cx);
    }

    fn clear_private_inputs(&mut self, cx: &mut App) {
        if let Some(form) = self
            .scroll
            .decision
            .as_mut()
            .and_then(|decision| decision.secret.take())
        {
            form.clear(cx);
        }
    }

    fn answer_private(
        &mut self,
        shown: &agent::PendingAskSnapshot,
        provide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focus) = self.decision_focus() else { return };
        if !focus.ready()
            || !focus.shown.same_request(shown)
            || !self
                .answering_ask(&shown.link.thread, cx)
                .is_some_and(|live| !live.collapsed && shown.same_request(&live))
        {
            return;
        }
        let Some(form) = focus.secret.as_ref() else { return };
        let Some(secret) = shown.private_request() else { return };
        if provide && !form.complete(secret, cx) {
            return;
        }
        let values = provide.then(|| form.take(secret, cx));
        self.clear_private_inputs(cx);
        self.dispatch_intent(
            AgentIntent::AnswerSecret {
                request: shown.link.request.clone(),
                values,
            },
            window,
            cx,
        );
        self.focus_composer(window, cx);
    }

    fn private_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(focus) = self.decision_focus() else {
            return false;
        };
        let Some(form) = &focus.secret else { return false };
        if !focus.form_focused(window, cx) {
            return false;
        }
        let key = &event.keystroke;
        let focused = form.focused(window, cx);
        if key.modifiers.modified() || focused.is_some_and(|idx| form.inputs[idx].read(cx).is_composing()) {
            return false;
        }
        let submit = match key.key.as_str() {
            "escape" => false,
            "enter" if focused.is_some() => true,
            _ => return false,
        };
        if !event.is_held {
            if submit && let Some(next) = focused.and_then(|idx| form.inputs.get(idx + 1)) {
                window.focus(&next.focus_handle(cx), cx);
            } else {
                self.answer_private(&focus.shown.clone(), submit, window, cx);
            }
        }
        true
    }

    fn focus_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ask = self.model.read(cx).agent.pending_ask();
        if let Some(ask) = ask.filter(|ask| !matches!(ask.kind, agent::PendingAskKind::Question(_))) {
            if let Some(focus) = self.decision_focus()
                && (focus.threads.is_some()
                    || focus.note.is_some()
                    || focus.secret.is_some() && ask.private_request().is_some())
                && focus.shown.same_request(&ask)
            {
                window.focus(&focus.heading, cx);
                return;
            }
            self.clear_private_inputs(cx);
            let decision = focus::DecisionFocus::new(std::sync::Arc::new(ask), cx);
            window.focus(&decision.heading, cx);
            self.scroll.decision = Some(decision);
        } else {
            self.focus_composer(window, cx);
        }
    }

    fn answering_thread(&self, thread: &str, cx: &App) -> bool {
        let agent = &self.model.read(cx).agent;
        agent.composer_visible() && agent.state().connected() && agent.state().thread() == Some(thread)
    }

    fn answering_question(&self, cx: &App) -> bool {
        self.decision_focus().is_some_and(|focus| {
            matches!(&focus.shown.kind, agent::PendingAskKind::Question(q) if !q.sending)
                && self
                    .answering_ask(&focus.shown.link.thread, cx)
                    .is_some_and(|ask| focus.shown.same_request(&ask))
        })
    }

    fn cancel_question_auto_advance(&mut self) {
        self.question_advance_task = None;
    }

    fn stay_at_end(&mut self) {
        if self.scroll.subagent.near_bottom() {
            self.scroll.subagent.to_bottom();
        }
        if self.near_bottom() {
            self.scroll_to_bottom = true;
            self.scroll.active.to_bottom();
        }
    }

    fn jump_to_latest(&mut self, composing: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to_bottom = true;
        if composing {
            self.focus_composer(window, cx);
        }
        cx.notify();
    }

    /// Puts the header and Share menus away for something else that takes
    /// the keyboard, leaving it on More if it was in the header menu.
    fn put_away_header_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(keys) = &self.scroll.header_menu
            && keys.item_focused(window)
        {
            window.focus(&keys.more, cx);
        }
        self.dispatch_intent(AgentIntent::MenuOpened, window, cx);
    }

    pub(crate) fn focused_draft(&self, window: &Window, cx: &App) -> Option<(EntityId, String)> {
        let agent = &self.model.read(cx).agent;
        (self.composer_focus(cx).is_focused(window)
            && agent.composer_visible()
            && !agent.project_form_open()
            && !agent.state().sending()
            && agent.pending_ask().is_none())
        .then(|| (self.input.entity_id(), agent.current_draft_key()))
    }

    pub(crate) fn type_in_draft(&self, draft: &(EntityId, String), key: &Keystroke, window: &mut Window, cx: &mut App) {
        if self.focused_draft(window, cx).as_ref() == Some(draft) {
            self.input
                .update(cx, |input, cx| input.continue_typing(key, window, cx));
        }
    }

    fn composer_tools_open(&self) -> bool {
        self.scroll.composer_tools
    }

    fn toggle_composer_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll.composer_tools = !self.scroll.composer_tools;
        if !self.scroll.composer_tools {
            self.focus_composer(window, cx);
        }
        cx.notify();
    }

    fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        let linked = &self.model.read(cx).agent.project().linked;
        if let Some(view) = &linked.view {
            if view.input().is_some() {
                window.focus(&self.project_search.focus_handle(cx), cx);
            } else if view
                .composer()
                .is_some_and(|peer| peer.draft(&linked.drafts).is_none_or(|draft| draft.submitted.is_none()))
            {
                window.focus(&self.linked_input().focus_handle(cx), cx);
            } else {
                window.focus(&self.focus, cx);
            }
        } else if self.model.read(cx).agent.project_form_open() {
            match self.project_step {
                ProjectStep::Sources
                    if self.model.read(cx).agent.project().picking_destination()
                        || self
                            .model
                            .read(cx)
                            .agent
                            .project()
                            .paired()
                            .and_then(PairedView::input)
                            .is_some() =>
                {
                    window.focus(&self.project_search.focus_handle(cx), cx);
                }
                ProjectStep::Sources => window.focus(&self.focus, cx),
                ProjectStep::Name => window.focus(&self.project_name_input.focus_handle(cx), cx),
                ProjectStep::Goals => {
                    let editing = self.goals_panel(cx).is_some_and(GoalsPanel::editing);
                    let paired = self.goals_panel(cx).and_then(|g| g.paired.as_ref());
                    if paired.is_some_and(|f| f.addressing()) {
                        window.focus(&self.project_search.focus_handle(cx), cx);
                    } else if paired.is_some_and(|f| f.writing()) {
                        window.focus(&self.goal_form().brief.focus_handle(cx), cx);
                    } else if editing {
                        window.focus(&self.goal_form().fields[0].focus_handle(cx), cx);
                    } else {
                        window.focus(&self.focus, cx);
                    }
                }
                ProjectStep::Notes if self.editing_note(cx) => {
                    window.focus(&self.note_form().text.focus_handle(cx), cx);
                }
                ProjectStep::Folder | ProjectStep::Notes => {
                    window.focus(&self.project_search.focus_handle(cx), cx);
                }
                ProjectStep::Clone => {
                    if matches!(
                        self.model.read(cx).agent.project().panel,
                        agent::controller::ProjectPanel::Clone(agent::controller::CloneStep::Edit(_))
                    ) {
                        window.focus(&self.project_folder_input.remote.focus_handle(cx), cx);
                    } else {
                        window.focus(&self.focus, cx);
                    }
                }
            }
        } else if self.model.read(cx).agent.composer_visible() && self.composer_mounted(window, cx) {
            window.focus(&self.composer_focus(cx), cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    fn composer_mounted(&self, window: &Window, cx: &App) -> bool {
        if f32::from(window.viewport_size().width) >= style::WIDE_FROM {
            return true;
        }
        let agent = &self.model.read(cx).agent;
        let Some(sub_id) = agent.open_subagent_showing() else {
            return true;
        };
        agent.pending_ask().is_some_and(|ask| {
            matches!(ask.kind, agent::PendingAskKind::Question(_))
                && agent
                    .state()
                    .find_subagent(sub_id)
                    .is_some_and(|(turn, _)| render::subagent_owns_ask(turn, sub_id, &ask))
        })
    }

    fn schedule_question_auto_advance(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = self.model.read(cx).agent.pending_ask() else {
            return;
        };
        if !matches!(&chosen.kind, agent::PendingAskKind::Question(q)
            if !q.sending && !q.collapsed && !q.active_question.multi_select
                && !q.selected_options.is_empty() && q.custom_answer.trim().is_empty())
        {
            return;
        }
        self.question_advance_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(180)).await;
            let _ = this.update(cx, |this, cx| {
                this.question_advance_task = None;
                if this
                    .answering_ask(&chosen.link.thread, cx)
                    .is_some_and(|ask| chosen.same_request(&ask))
                {
                    let effects = this.model.update(cx, |m, _| {
                        m.agent.handle_intent(AgentIntent::QuestionAdvance {
                            request: chosen.link.request,
                        })
                    });
                    this.apply_effects(effects, None, cx);
                }
            });
        }));
    }

    fn return_to_source(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self
            .model
            .read(cx)
            .agent
            .quote_window()
            .filter(|source| source.id == address)
        else {
            return;
        };
        let app_id = source.app_id.clone();
        self.show_personal_window(address, &app_id, window, cx);
    }

    fn show_personal_window(&mut self, address: &str, app_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        if !m.snapshot.connected
            || m.snapshot.locked
            || !m
                .snapshot
                .clients
                .iter()
                .any(|client| client.address == address && client.class == app_id && client.thread.is_none())
        {
            return;
        }
        let compositor = m.compositor.clone();
        self.put_away(window, cx);
        compositor.focus_window(address.into());
    }

    fn workspace_return_hint(&self, home: i32) -> Option<String> {
        (self.popped && (1..=9).contains(&home)).then(|| format!("Press Super+{home} to return."))
    }

    fn workspace_target(&self, thread: &str, window: &Window, cx: &App) -> Option<WorkspaceTarget> {
        let m = self.model.read(cx);
        let snapshot = &m.snapshot;
        if !snapshot.connected
            || snapshot.locked
            || m.agent.state().list_view()
            || m.agent.state().thread() != Some(thread)
        {
            return None;
        }
        if snapshot.visiting.as_deref().is_some_and(|visited| {
            let given_to = |state: &crate::agent::AgentState| {
                state
                    .tasks()
                    .any(|task| task.child.as_ref().is_some_and(|child| child.thread == visited))
            };
            visited == thread
                || given_to(m.agent.state())
                || (f32::from(window.viewport_size().width) >= style::WIDE_FROM
                    && m.agent.state().beside_parent().is_some()
                    && m.agent.open_subagent_showing().is_none()
                    && m.agent.parent_state().as_deref().is_some_and(given_to))
        }) {
            return (snapshot.workspace > 0).then_some(WorkspaceTarget::Personal(snapshot.workspace));
        }
        crate::agent_workspaces::thread_has_windows(snapshot, thread).then_some(WorkspaceTarget::Agent)
    }

    fn switch_workspace(&mut self, thread: String, target: WorkspaceTarget, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        let (action, request) = match target {
            WorkspaceTarget::Agent => (WorkspaceAction::Visit, compositor::Request::Show { thread }),
            WorkspaceTarget::Personal(_) => {
                let Some(visited) = m.snapshot.visiting.as_deref() else {
                    return self.workspace_result(None, cx);
                };
                (
                    WorkspaceAction::Return,
                    compositor::Request::arrange(WorkspaceAction::Return, visited, None, &m.snapshot),
                )
            }
        };
        let reply = m.compositor.agent_workspace_requests(vec![request]);
        self.workspace_result(Some((action, reply)), cx);
    }

    fn workspace_previews(&self) -> &workspace_preview::Previews {
        &self.scroll.workspace_previews
    }

    fn toggle_workspace_preview(
        &mut self,
        target: &workspace_preview::Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll.workspace_previews.toggle(target, &self.model, window, cx);
    }

    pub(crate) fn clear_workspace_previews(&mut self, window: Option<&mut Window>, cx: &mut App) {
        self.scroll.workspace_previews.clear(window, cx);
    }

    pub(crate) fn end_workspace_preview(
        &mut self,
        end: compositor::PreviewEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll.workspace_previews.end(end, Some(window), cx);
    }

    pub(crate) fn workspace_preview_visibility(
        &mut self,
        number: u64,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll
            .workspace_previews
            .visibility(number, visible, Some(window), cx);
    }

    fn recheck_workspace_previews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll.workspace_previews.recheck(&self.model, window, cx);
    }

    fn request_preview_frame(
        &mut self,
        number: u64,
        cx: &mut Context<Self>,
    ) -> Option<Receiver<crate::compositor::PreviewFrame>> {
        self.scroll.workspace_previews.request(number, &self.model, cx)
    }

    fn present_preview_frame(
        &mut self,
        number: u64,
        frame: Option<crate::compositor::PreviewFrame>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.scroll.workspace_previews.present(number, frame, &self.model, cx)
    }

    fn use_task_workspace(&mut self, choice: &workspace::Choice, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        if choice.requests(&m.snapshot).is_none() || !choice.assignment.matches(&m.agent) {
            return self.workspace_result(None, cx);
        }
        let action = match choice.action {
            workspace::Action::Visit(_) => WorkspaceAction::Visit,
            workspace::Action::Return => WorkspaceAction::Return,
            workspace::Action::Bring(_) => WorkspaceAction::BringHere,
        };
        let choice = choice.clone();
        let reply = m
            .compositor
            .checked_workspace_requests(move |snapshot| choice.requests(snapshot));
        self.workspace_result(Some((action, reply)), cx);
    }

    fn workspace_result(
        &mut self,
        pending: Option<(WorkspaceAction, Receiver<WorkspaceOutcome>)>,
        cx: &mut Context<Self>,
    ) {
        const CHANGED: &str = "The window or workspace changed. Check the task and try again.";
        if self.scroll.workspace_feedback.notice.take().is_some() {
            cx.notify();
        }
        self.scroll.workspace_feedback.waiting = Some(cx.spawn(async move |this, cx| {
            let message = match pending {
                None => CHANGED,
                Some((action, reply)) => match reply.recv().await {
                    Ok(WorkspaceOutcome::Applied) => return,
                    Ok(WorkspaceOutcome::Changed) => CHANGED,
                    Ok(WorkspaceOutcome::Unavailable) | Err(_) => "The desktop is unavailable. Try again.",
                    Ok(WorkspaceOutcome::Failed) => match action {
                        WorkspaceAction::Visit => "Couldn’t confirm the visit. Check the window before trying again.",
                        WorkspaceAction::Return => {
                            "Couldn’t confirm the return. Check your workspace before trying again."
                        }
                        WorkspaceAction::BringHere => {
                            "Couldn’t confirm the move. Check the window before trying again."
                        }
                    },
                },
            };
            let _ = this.update(cx, |this, cx| {
                this.scroll.workspace_feedback.notice = Some(message);
                cx.notify();
            });
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                this.scroll.workspace_feedback.notice = None;
                cx.notify();
            });
        }));
    }

    fn workspace_notice(&self) -> Option<&'static str> {
        self.scroll.workspace_feedback.notice
    }

    fn desktop<'a>(&'a self, cx: &'a App) -> &'a compositor::Snapshot {
        &self.model.read(cx).snapshot
    }

    pub(crate) fn near_bottom(&self) -> bool {
        self.scroll.active.near_bottom()
    }

    fn showing_changes(&self) -> bool {
        self.scroll.change_turn.is_some()
    }

    fn thread_scroll(&self) -> &ScrollHandle {
        if self.showing_changes() {
            &self.scroll.changes
        } else {
            &self.scroll.active.handle
        }
    }

    fn reveal_thread_button(&self, button: Stateful<Div>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        focus::reveal_on_focus(button, &[self.thread_scroll()], window, cx)
    }

    fn remember_list(&self, window: Option<&Window>, cx: &mut App) {
        let place = self.navigation().place(window, &self.filter_input, cx);
        let effects = self.model.update(cx, |model, _| {
            model.agent.handle_intent(AgentIntent::RememberList(place))
        });
        effects::apply_effects_from_app(&self.model, effects, cx);
    }

    fn remember_place(&self, window: Option<&Window>, cx: &mut App) {
        let composer = window
            .filter(|w| !self.browsing_threads(w, cx))
            .map_or(self.scroll.composer_focused, |w| {
                self.input.focus_handle(cx).is_focused(w)
            });
        if let Some((thread, place)) = self.scroll.active.position(composer) {
            let effects = self.model.update(cx, |m, _| {
                m.agent.handle_intent(AgentIntent::RememberPlace { thread, place })
            });
            effects::apply_effects_from_app(&self.model, effects, cx);
        }
    }

    /// Where what a turn offers is asked for.
    pub(super) fn launcher_socket(&self, cx: &App) -> std::path::PathBuf {
        self.model.read(cx).launcher_client.socket()
    }

    /// Dispatches an `AgentIntent` from a view handler where `window` is at
    /// hand, returning `true` if any effects were emitted.
    pub(crate) fn dispatch_intent(&mut self, intent: AgentIntent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(intent, AgentIntent::Linked(LinkedAction::Send)) && self.linked_send_blocked(cx) {
            return false;
        }
        if matches!(intent, AgentIntent::Enter) && self.quote_send_blocker(cx).is_some() {
            return false;
        }
        if !matches!(intent, AgentIntent::TakeKeyboard) {
            self.navigation_mut().settings_return = None;
        }
        let leaving = match &intent {
            AgentIntent::ReturnHistory(_)
            | AgentIntent::Action(
                ThreadAction::Open(_)
                | ThreadAction::WorkFolder(agent::controller::FolderAction::OpenVersion { .. })
                | ThreadAction::VisitActivity(_)
                | ThreadAction::BackFromSide
                | ThreadAction::Side { .. }
                | ThreadAction::AddToConversation { .. }
                | ThreadAction::OpenRequest(_)
                | ThreadAction::OpenDecision(_)
                | ThreadAction::Goal(GoalAction::Follow(_))
                | ThreadAction::BackFromVisit
                | ThreadAction::BackFromList
                | ThreadAction::Fork { .. }
                | ThreadAction::EditMessage { .. }
                | ThreadAction::OpenOrigin { .. }
                | ThreadAction::OpenAssignment { .. }
                | ThreadAction::OpenParentSubagent { .. }
                | ThreadAction::TaskSource {
                    target: agent::TaskPlace::Parent,
                    ..
                }
                | ThreadAction::OpenDraft(_)
                | ThreadAction::New
                | ThreadAction::NewInProject(_)
                | ThreadAction::ProjectConversation(_)
                | ThreadAction::OpenConversation { .. }
                | ThreadAction::LauncherPrompt { .. }
                | ThreadAction::FocusProject(_)
                | ThreadAction::List
                | ThreadAction::AskDelete
                | ThreadAction::AskDeleteThread(_),
            )
            | AgentIntent::Pick(
                agent::slash::Run::New
                | agent::slash::Run::Side(_)
                | agent::slash::Run::Threads
                | agent::slash::Run::Delete,
            ) => true,
            AgentIntent::Enter | AgentIntent::TakeMenuRow | AgentIntent::ClickMenuRow(_) => {
                let agent = &self.model.read(cx).agent;
                agent.pending_question().is_none()
                    && (agent.current_draft().starts_with('/')
                        || agent.menu().is_some_and(|menu| {
                            menu.inline.is_some() && (!matches!(intent, AgentIntent::Enter) || !menu.enter_sends)
                        }))
            }
            AgentIntent::Dismiss => self.model.read(cx).agent.dismiss_returns_to_parent(),
            _ => false,
        };
        if leaving {
            if !self.leave_quote_edit(window, cx) {
                return false;
            }
            if !self.navigation().choosing_request() && self.model.read(cx).agent.state().list_view() {
                self.remember_list(Some(window), cx);
            }
            if !self.model.read(cx).agent.state().list_view() && !self.navigation().choosing_request() {
                self.remember_place(Some(window), cx);
            }
            self.close_picker(false, window, cx);
        }
        let agent = &self.model.read(cx).agent;
        let input = self.input.read(cx);
        let filter = self.filter_input.focus_handle(cx);
        let was_list = agent.state().list_view();
        let remembered = self
            .navigation_mut()
            .remember_draft(&intent, agent, input, window, &filter);
        let returning = matches!(
            intent,
            AgentIntent::Action(ThreadAction::BackFromVisit | ThreadAction::BackFromList)
        );
        let visiting = agent.visiting_activity();
        let list_hidden = !self.navigation().list_shown;
        let effects = self.model.update(cx, |m, _| m.agent.handle_intent(intent));
        let had_effects = !effects.is_empty();
        self.apply_effects(effects, Some(window), cx);
        if returning && had_effects {
            let agent = &self.model.read(cx).agent;
            let input = self.input.read(cx);
            if let Some(selection) = self.navigation_mut().returning_selection(agent, input) {
                self.input
                    .update(cx, |input, cx| input.restore_selection(selection, cx));
            }
        } else if !remembered {
            let agent = &self.model.read(cx).agent;
            if (visiting && !agent.visiting_activity()) || (!was_list && agent.state().list_view()) {
                self.navigation_mut().forget_visit();
            }
        }
        if list_hidden && self.model.read(cx).agent.state().list_view() {
            let effects = self
                .model
                .update(cx, |m, _| m.agent.handle_intent(AgentIntent::ListShown));
            self.apply_effects(effects, Some(window), cx);
        }
        let snapshot = self.model.read(cx).agent.render_snapshot();
        let share_open = snapshot.share_menu.is_some();
        self.input.update(cx, |input, _| {
            input.list_open = share_open || snapshot.menu.is_some();
            input.list_arrows = share_open || snapshot.menu.as_deref().is_some_and(agent::slash::Menu::takes_arrows);
        });
        had_effects
    }

    /// Single exhaustive effect executor used by both windowed handlers and
    /// entity observers (`window = None`).
    fn apply_effects(&mut self, effects: Vec<AgentEffect>, mut window: Option<&mut Window>, cx: &mut Context<Self>) {
        let mut refresh = false;
        for effect in effects {
            match classify_effect(effect) {
                RoutedEffect::View(view_effect) => {
                    self.apply_view_effect(view_effect, window.as_deref_mut(), cx);
                }
                RoutedEffect::Shell(shell_effect) => {
                    if execute_shell_effect(&self.model, *shell_effect, cx) {
                        refresh = true;
                    }
                }
            }
        }
        self.sync_shimmer_ticker(cx);
        if refresh {
            cx.refresh_windows();
        }
    }

    fn clone_fields(&self) -> &project_folder::ProjectFolderInput {
        &self.project_folder_input
    }

    #[cfg(feature = "gallery")]
    pub(crate) fn set_clone_remote(&self, remote: &str, cx: &mut Context<Self>) {
        self.clone_fields()
            .remote
            .update(cx, |input, cx| input.set_text(remote, cx));
    }

    fn more_branches(&self) -> &FocusHandle {
        &self.project_folder_input.branches
    }

    fn more_recovery_points(&self) -> &FocusHandle {
        &self.project_folder_input.recovery_points
    }

    fn work_place_focus(&self) -> &FocusHandle {
        &self.project_folder_input.work_place
    }

    fn linked_input(&self) -> &Entity<Composer> {
        &self.project_folder_input.linked
    }

    fn linked_send_blocked(&self, cx: &App) -> bool {
        let field = self.linked_input().read(cx);
        field.pasting_comment() || field.is_composing() || field.has_context_menu()
    }

    fn linked_typed(&mut self, cx: &mut Context<Self>) {
        let linked = &self.model.read(cx).agent.project().linked;
        let Some(peer) = linked.view.as_deref().and_then(LinkedView::composer) else {
            return;
        };
        let draft = peer.draft(&linked.drafts);
        let text = self.linked_input().read(cx).text();
        if draft.is_none_or(|d| d.submitted.is_none()) && draft.map_or("", |d| &d.text) != text {
            self.update_project_field(AgentIntent::Linked(LinkedAction::Edit(text)), cx);
        }
        cx.notify();
    }

    fn paired_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let plain = !event.keystroke.modifiers.modified();
        let field = self.project_search.focus_handle(cx).is_focused(window);
        if field && self.composing_search(cx) {
            return matches!(key, "enter" | "escape");
        }
        match key {
            "escape" if plain => {
                self.dispatch_intent(AgentIntent::Paired(PairedAction::Back), window, cx);
            }
            "pageup" | "pagedown" if plain => return self.scroll_project_review(key, cx),
            "up" | "down" if plain => {
                if key == "down" {
                    window.focus_next(cx);
                } else {
                    window.focus_prev(cx);
                }
            }
            "enter"
                if field
                    && plain
                    && !event.is_held
                    && self
                        .model
                        .read(cx)
                        .agent
                        .project()
                        .paired()
                        .is_some_and(|view| matches!(view.page, PairedPage::Address { .. })) =>
            {
                self.dispatch_intent(AgentIntent::Paired(PairedAction::Connect), window, cx);
            }
            _ => return false,
        }
        true
    }

    fn linked_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.model.read(cx).agent.project().linked.view.as_deref() else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        let plain = !modifiers.modified();
        let writing = self.linked_input().focus_handle(cx).is_focused(window);
        let field = self.project_search_focused(window, cx);
        if self.linked_input().read(cx).has_context_menu() {
            return false;
        }
        if (writing && self.linked_input().read(cx).is_composing()) || (field && self.composing_search(cx)) {
            return matches!(key, "enter" | "escape");
        }
        let action = match key {
            "escape" if plain => LinkedAction::Back,
            "pageup" | "pagedown" if plain => return self.scroll_project_review(key, cx),
            "up" | "down" if plain && !writing => {
                if key == "down" {
                    window.focus_next(cx);
                } else {
                    window.focus_prev(cx);
                }
                return true;
            }
            "enter" if writing && plain => {
                self.linked_input().update(cx, Composer::insert_newline);
                return true;
            }
            "enter" if !event.is_held && *modifiers == Modifiers::control() && view.composer().is_some() => {
                LinkedAction::Send
            }
            "enter" if !event.is_held && field && plain => match view.page {
                LinkedPage::Address { .. } => LinkedAction::Inspect,
                LinkedPage::Threads(_) => LinkedAction::Search,
                _ => return false,
            },
            _ => return false,
        };
        self.dispatch_intent(AgentIntent::Linked(action), window, cx);
        true
    }

    fn project_review_scroll(&self) -> &ScrollHandle {
        &self.project_folder_input.review_scroll
    }

    fn scroll_project_review(&self, key: &str, cx: &mut Context<Self>) -> bool {
        use agent::controller::{CloneStep, ProjectPanel};
        let typing = self.project_step == ProjectStep::Name
            || matches!(
                self.model.read(cx).agent.project().panel,
                ProjectPanel::Clone(CloneStep::Edit(_))
            );
        if typing && !matches!(key, "pageup" | "pagedown") {
            return false;
        }
        let line = self.palette(cx).mono.line(18.) + review_gate::SNAP_ROOM;
        let scrolled = if matches!(self.model.read(cx).agent.project().panel, ProjectPanel::Run(_)) {
            self.project_row
                .output
                .scroll_by_key(self.project_review_scroll(), key, line)
        } else {
            self.project_folder_input.scroll_review(key, line)
        };
        if !scrolled {
            return false;
        }
        cx.notify();
        true
    }

    fn update_project_field(&mut self, change: AgentIntent, cx: &mut Context<Self>) {
        let effects = self.model.update(cx, |m, _| m.agent.handle_intent(change));
        self.apply_effects(effects, None, cx);
    }

    fn apply_view_effect(&mut self, effect: ViewEffect, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if matches!(
            effect,
            ViewEffect::NotifyDrawer | ViewEffect::SyncComposerMenu { .. } | ViewEffect::SetComposerText(_)
        ) {
            let ignored = self.model.update(cx, |m, _| m.agent.spelling_scope());
            self.input.update(cx, |input, cx| {
                if !self.model.read(cx).agent.composer_visible() {
                    input.close_context_menu(cx);
                }
                input.check_spelling(ignored, cx);
                input.set_suggestion(self.model.read(cx).agent.suggestion().map(str::to_owned), cx);
            });
        }
        match effect {
            ViewEffect::History(delivery) => {
                let agent = &self.model.read(cx).agent;
                let input = self.input.read(cx);
                if let Some(w) = window
                    && let Some(intent) = self.navigation_mut().receive_history(delivery, agent, input)
                {
                    if let AgentIntent::Action(action) = intent {
                        self.action(action, w, cx);
                    } else {
                        let returning = matches!(intent, AgentIntent::ReturnHistory(_));
                        self.dispatch_intent(intent, w, cx);
                        if returning {
                            self.finish_search_return(w, cx);
                        }
                    }
                }
                cx.notify();
            }
            ViewEffect::ClearSubagentInput(target, sent) => {
                if let Some(editor) = self.subagent_input()
                    && editor.target == target
                    && editor.field.read(cx).text() == sent
                {
                    editor.field.update(cx, |input, cx| input.set_text("", cx));
                }
            }
            ViewEffect::SetComposerText(text) => {
                let caret = self.model.read(cx).agent.draft_caret();
                self.input.update(cx, |input, cx| {
                    input.set_text(text, cx);
                    if let Some(at) = caret
                        && input.selection() != (at, at)
                    {
                        input.restore_selection((at, at), cx);
                    }
                });
            }
            ViewEffect::SetComposerPlaceholder(text) => {
                self.input.update(cx, |input, cx| input.set_placeholder(text, cx));
            }
            ViewEffect::SetProjectNameText(text) => {
                if self.project_name_input.read(cx).text() != text {
                    self.project_name_input.update(cx, |input, cx| input.set_text(text, cx));
                }
            }
            ViewEffect::SetProjectPlaceText(text) => {
                if self.project_folder_input.parent.read(cx).text() != text {
                    self.project_folder_input
                        .parent
                        .update(cx, |input, cx| input.set_text(text, cx));
                }
            }
            ViewEffect::SyncComposerMenu {
                list_open,
                list_arrows,
                rail_open,
            } => {
                self.input.update(cx, |input, _| {
                    input.list_open = list_open;
                    input.list_arrows = list_arrows;
                    input.rail_open = rail_open;
                });
            }
            ViewEffect::Focus(_) if self.navigation().search_open() => {}
            ViewEffect::Focus(target) => {
                if self.project_step == ProjectStep::Clone
                    && !matches!(target, FocusTarget::ProjectName | FocusTarget::ProjectParent)
                {
                    self.project_folder_input.review_scroll.set_offset(Point::default());
                }
                if let Some(window) = window {
                    match target {
                        FocusTarget::Surface | FocusTarget::Composer if self.has_lightbox() => {}
                        FocusTarget::Surface | FocusTarget::Composer if self.resume_quote(window, cx) => {}
                        FocusTarget::Surface | FocusTarget::Composer
                            if self.navigation_mut().restore_project_row(window, cx) => {}
                        FocusTarget::Surface
                            if self.model.read(cx).agent.state().list_view()
                                && (self.navigation().focused(window).is_some()
                                    || self.editing_thread_list(window, cx)) => {}
                        FocusTarget::Surface if self.model.read(cx).agent.confirming_retry() => {
                            let handle = self
                                .scroll
                                .retry_question
                                .get_or_insert_with(|| cx.focus_handle().tab_stop(true));
                            window.focus(handle, cx);
                        }
                        FocusTarget::Surface => window.focus(&self.focus, cx),
                        FocusTarget::SubagentInput => {
                            if let Some(input) = self.subagent_input() {
                                window.focus(&input.field.focus_handle(cx), cx);
                            }
                        }
                        FocusTarget::List => {
                            window.focus(&self.focus, cx);
                            let place = self.model.read(cx).agent.list_place();
                            self.navigation_mut().restore_position(place);
                            cx.notify();
                        }
                        FocusTarget::Request => self.focus_request(window, cx),
                        FocusTarget::TaskDecision => {
                            let handle = self
                                .scroll
                                .task_decision
                                .get_or_insert_with(|| cx.focus_handle().tab_stop(true));
                            window.focus(handle, cx);
                        }
                        FocusTarget::Composer => self.focus_composer(window, cx),
                        FocusTarget::ProjectRemote => {
                            window.focus(&self.project_folder_input.remote.focus_handle(cx), cx);
                        }
                        FocusTarget::ProjectParent => {
                            window.focus(&self.project_folder_input.parent.focus_handle(cx), cx);
                        }
                        FocusTarget::Branches => window.focus(&self.project_folder_input.branches, cx),
                        FocusTarget::RecoveryPoints => window.focus(&self.project_folder_input.recovery_points, cx),
                        // Only focus project_name_input where a new folder is named; earlier steps focus the popup search.
                        FocusTarget::ProjectName
                            if matches!(self.project_step, ProjectStep::Name | ProjectStep::Clone) =>
                        {
                            window.focus(&self.project_name_input.focus_handle(cx), cx);
                        }
                        FocusTarget::ProjectName if self.model.read(cx).agent.project().paired().is_some() => {
                            self.focus_composer(window, cx);
                        }
                        FocusTarget::ProjectName | FocusTarget::ProjectFolder
                            if self.project_step == ProjectStep::Sources
                                && !self.model.read(cx).agent.project().picking_destination() =>
                        {
                            window.focus(&self.focus, cx);
                        }
                        FocusTarget::ProjectName
                            if matches!(self.project_step, ProjectStep::Notes | ProjectStep::Goals) =>
                        {
                            self.focus_composer(window, cx);
                        }
                        FocusTarget::ProjectName | FocusTarget::ProjectFolder => {
                            window.focus(&self.project_search.focus_handle(cx), cx);
                        }
                    }
                } else {
                    log::warn!("SHELL agent-surface dropped Focus({target:?}) without window");
                }
            }
            ViewEffect::OpenUrl(url) => {
                let launcher = self.model.read(cx).launcher_client.clone();
                if let Some(form) = self.private_form_mut() {
                    form.open_url(launcher, url, cx);
                }
            }
            ViewEffect::OpenSecretForm => {
                if let Some(window) = window {
                    self.open_secret_form(None, window, cx);
                }
            }
            ViewEffect::OpenFileReferencePicker => {
                if let Some(window) = window {
                    self.open_file_picker(true, window, cx);
                }
            }
            ViewEffect::ProjectFormOpened => {
                self.project_folder_input.review_scroll.set_offset(Point::default());
                let project = self.model.read(cx).agent.project();
                let hint = project_search_hint(project);
                let linked = &project.linked;
                let typed = project
                    .paired()
                    .and_then(PairedView::input)
                    .or_else(|| linked.view.as_deref().and_then(LinkedView::input))
                    .map_or_else(
                        || project.notes().map_or_default(|notes| notes.search.clone()),
                        |(_, text)| text.to_owned(),
                    );
                let message = linked
                    .view
                    .as_deref()
                    .and_then(LinkedView::composer)
                    .and_then(|peer| peer.draft(&linked.drafts))
                    .map_or_default(|draft| draft.text.clone());
                let paired = project.goals().and_then(|g| g.paired.as_ref());
                let typed = paired.filter(|f| f.addressing()).map_or(typed, |f| f.address.clone());
                let (brief, paste_error) = paired.map_or_default(|f| (f.brief.clone(), f.paste_error));
                let goal_selection = project
                    .goals()
                    .and_then(|goals| goals.restored.as_ref())
                    .and_then(|(_, place)| place.selection);
                let fields = project
                    .goals()
                    .filter(|goals| goals.editing())
                    .and_then(|goals| goals.edit.as_ref())
                    .map(|edit| (edit.words.clone(), edit.paste_errors));
                self.project_step = if project.goals().is_some() {
                    ProjectStep::Goals
                } else if project.notes().is_some() {
                    ProjectStep::Notes
                } else if project.browse_open {
                    ProjectStep::Folder
                } else if matches!(project.panel, agent::controller::ProjectPanel::Clone(_)) {
                    ProjectStep::Clone
                } else {
                    ProjectStep::Sources
                };
                self.project_folder_input
                    .remote
                    .update(cx, crowbar_ui::TextInput::clear);
                self.project_row.reset();
                self.picker_open = false;
                self.project_search.update(cx, |input, cx| {
                    input.set_placeholder(hint, cx);
                    input.set_text(typed, cx);
                });
                self.linked_input()
                    .update(cx, |input, cx| input.begin_note(message, cx));
                self.goal_form()
                    .brief
                    .update(cx, |input, cx| input.resume_note(brief, paste_error, cx));
                self.goal_form().placed.take();
                if let Some((draft, selection)) = goal_selection
                    && gpui::hash(&self.input.read(cx).text()) == draft
                {
                    self.input
                        .update(cx, |input, cx| input.restore_selection(selection, cx));
                }
                if let Some((words, paste_errors)) = fields {
                    self.goal_form().fill(words, paste_errors, cx);
                } else {
                    self.goal_form().clear(cx);
                }
                self.fill_note_form(cx);
                cx.notify();
            }
            ViewEffect::ScrollToBottom => {
                self.scroll_to_bottom = true;
                cx.notify();
            }
            ViewEffect::ScrollToBottomIfNearBottom => self.stay_at_end(),
            ViewEffect::ResetScroll => {
                self.navigation_mut().leave_requests();
                self.scroll_to_bottom = false;
                self.scroll.active = reading::Reading::default();
            }
            ViewEffect::NotifyDrawer => {
                if self.project_step == ProjectStep::Goals && self.goals_panel(cx).is_none_or(|panel| !panel.editing())
                {
                    self.goal_form().clear(cx);
                }
                if !self.model.read(cx).agent.project_form_open()
                    && !self.project_folder_input.remote.read(cx).is_empty()
                {
                    self.project_folder_input
                        .remote
                        .update(cx, crowbar_ui::TextInput::clear);
                }
                cx.notify();
            }
        }
    }

    pub(crate) fn action(&mut self, mut action: ThreadAction, window: &mut Window, cx: &mut Context<Self>) {
        if let ThreadAction::Goal(GoalAction::Follow(place)) = &mut action {
            let input = self.input.read(cx);
            place.selection = Some((gpui::hash(&input.text()), input.selection()));
        }
        if let ThreadAction::Goal(GoalAction::Paired(PairedGoalAction::Send)) = &action
            && !self
                .goals_panel(cx)
                .and_then(|g| g.paired.as_deref())
                .is_some_and(|form| self.goal_form().can_send_brief(form, cx))
        {
            return;
        }
        if let ThreadAction::Goal(GoalAction::Save(words)) = &action
            && (!self.goal_form().can_save(cx) || self.goal_form().words(cx) != *words)
        {
            return;
        }
        if self.ends_windows_too_soon(&action, cx) {
            return;
        }
        self.question_advance_task = None;
        if matches!(action, ThreadAction::UndoFiles(_)) {
            self.scroll.changes.set_offset(Point::default());
        }
        let action = if let ThreadAction::AskMove(None) = action {
            let excerpt = self.selection_pill_snapshot().map(|s| s.extracted.plain.into());
            self.clear_text_selection(cx);
            ThreadAction::AskMove(excerpt)
        } else {
            action
        };
        if matches!(
            action,
            ThreadAction::WorkFolder(
                agent::controller::FolderAction::Show
                    | agent::controller::FolderAction::ShowFork
                    | agent::controller::FolderAction::Compare { .. }
                    | agent::controller::FolderAction::RefreshVersions
                    | agent::controller::FolderAction::SaveVersions { .. }
                    | agent::controller::FolderAction::Manage
                    | agent::controller::FolderAction::Review(_)
                    | agent::controller::FolderAction::ConfirmRemoval { .. }
            )
        ) || matches!(&action,
            ThreadAction::WorkFolder(
                agent::controller::FolderAction::Integrate(choice)
            ) if !matches!(choice,
                agent::controller::IntegrationChoice::Keep(_) | agent::controller::IntegrationChoice::Copy(_)
            )
        ) {
            self.project_folder_input.review_scroll.set_offset(Point::default());
        }
        if matches!(action, ThreadAction::BrowseProjectDir(_)) {
            self.project_row.reset();
            self.project_search.update(cx, |input, cx| input.set_text("", cx));
            window.focus(&self.project_search.focus_handle(cx), cx);
        }
        let back = matches!(action, ThreadAction::BackFromVisit);
        let agent = &self.model.read(cx).agent;
        let returning = back && self.navigation().visiting_search(agent.state());
        if returning && !agent.can_open_from_launcher() {
            return;
        }
        if returning && let Some(link) = agent.history_return() {
            if agent.state().connected() {
                if let Some(effect) = self.navigation_mut().request_return(link) {
                    self.apply_effects(vec![effect], Some(window), cx);
                }
            } else {
                self.dispatch_intent(AgentIntent::ReturnHistory(None), window, cx);
                self.finish_search_return(window, cx);
            }
            return;
        }
        let scope = match &action {
            ThreadAction::FocusProject(id) => Some(id.clone()),
            _ => None,
        };
        let loading_history = matches!(action, ThreadAction::LoadHistory(_));
        let opened = action.clone();
        self.dispatch_intent(AgentIntent::Action(action), window, cx);
        if !self.picker_open && self.model.read(cx).agent.picking_retry().is_some() {
            self.picker_closed = None;
            self.toggle_picker(window, cx);
        }
        match opened {
            ThreadAction::InspectProject(_) => {
                let _ = self.model.read(cx).tx.send(crate::events::Event::CheckProjectActions);
            }
            ThreadAction::ViewRun(key) => {
                self.project_review_scroll().scroll_to_bottom();
                self.project_row.output = run_output::RunOutput::default();
                self.model.update(cx, |m, _| m.scripts.see(key));
            }
            ThreadAction::BrowseProjectParent if self.model.read(cx).agent.project().choosing_parent => {
                self.show_project_step(ProjectStep::Folder, cx);
                window.focus(&self.project_search.focus_handle(cx), cx);
            }
            _ => {}
        }
        if loading_history && self.model.read(cx).agent.state().loading() {
            self.navigation_mut().cancel_return();
        }
        if let Some(id) = scope
            && self.model.read(cx).agent.focused_project() == id.as_deref()
        {
            self.filter_input.update(cx, |field, cx| field.set_text("", cx));
            self.navigation_mut().change_scope(id.as_deref());
            cx.notify();
        }
        if back && self.model.read(cx).agent.state().list_view() {
            let place = self.model.read(cx).agent.list_place();
            self.navigation_mut().restore_position(place);
        }
        if returning && !self.model.read(cx).agent.visiting_history() {
            self.finish_search_return(window, cx);
        }
    }

    fn finish_search_return(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((draft, selection)) = self.navigation_mut().return_to_search(window, cx)
            && self.input.read(cx).text() == draft
        {
            self.input
                .update(cx, |input, cx| input.restore_selection(selection, cx));
        }
    }

    /// Takes one of the project popup's ways: a new folder from a name, or
    /// a folder already there.
    pub(crate) fn project_pick(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.project_search.update(cx, |input, cx| input.set_text("", cx));
        self.project_row.reset();
        match source {
            "paste-excerpt" => {
                self.project_folder_input.review_scroll.set_offset(Point::default());
                let text = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .unwrap_or_default();
                self.action(ThreadAction::SetMoveExcerpt(text), window, cx);
                window.focus(&self.focus, cx);
            }
            "new" => {
                self.project_step = ProjectStep::Name;
                self.action(ThreadAction::PickProjectPlace(self.project_place(cx)), window, cx);
                window.focus(&self.project_name_input.focus_handle(cx), cx);
            }
            _ => {
                self.project_step = ProjectStep::Folder;
                if !self.model.read(cx).agent.project().browse_open {
                    self.action(ThreadAction::ToggleProjectBrowse, window, cx);
                }
                window.focus(&self.project_search.focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    /// Makes the folder shown the thread's project, as it is, with nothing
    /// in it changed.
    pub(crate) fn project_use_folder(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        let choosing_parent = self.model.read(cx).agent.project().choosing_parent;
        self.action(ThreadAction::UseProjectFolder(folder), window, cx);
        if choosing_parent && !self.model.read(cx).agent.project().choosing_parent {
            self.show_new_folder(cx);
        }
    }

    fn project_place(&self, cx: &App) -> String {
        let chosen = self.model.read(cx).agent.project().place.clone();
        chosen.unwrap_or_else(|| crowbar_fs::new_folder::PROJECTS_PLACE.into())
    }

    fn show_project_step(&mut self, step: ProjectStep, cx: &mut Context<Self>) {
        self.project_step = step;
        self.project_row.reset();
        self.project_search.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    fn show_new_folder(&mut self, cx: &mut Context<Self>) {
        let cloning = matches!(
            self.model.read(cx).agent.project().panel,
            agent::controller::ProjectPanel::Clone(_)
        );
        self.show_project_step(if cloning { ProjectStep::Clone } else { ProjectStep::Name }, cx);
    }

    fn open_project_actions(&mut self, project: String, window: &mut Window, cx: &mut Context<Self>) {
        self.action(ThreadAction::InspectProject(project.clone()), window, cx);
        let scripts = &self.model.read(cx).scripts;
        let first = scripts
            .saved
            .iter()
            .find(|action| action.project == project)
            .map_or_else(
                || ThreadAction::project_settings(&project),
                |action| ThreadAction::ReviewAction {
                    action: action.clone(),
                    copy: None,
                },
            );
        cx.defer_in(window, move |this, _, cx| {
            this.project_row.action = Some(Box::new(first));
            cx.notify();
        });
    }

    /// Back a step in the project popup, and out of it from its first.
    pub(crate) fn project_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use agent::controller::{CloneStep, ProjectPanel};
        let project = self.model.read(cx).agent.project();
        if project.paired().is_some() {
            self.dispatch_intent(AgentIntent::Paired(PairedAction::Back), window, cx);
            return;
        }
        if project.linked.view.is_some() {
            self.dispatch_intent(AgentIntent::Linked(LinkedAction::Back), window, cx);
            return;
        }
        if self.project_step == ProjectStep::Sources && !project.saving {
            match &project.panel {
                ProjectPanel::ArchivedThread { project: Some(id), .. } if project.archived(id).is_some() => {
                    self.action(ThreadAction::ArchivedProject(id.clone()), window, cx);
                    return;
                }
                ProjectPanel::ArchivedThread { .. } | ProjectPanel::ArchivedProject(_) => {
                    self.action(ThreadAction::Archived, window, cx);
                    return;
                }
                ProjectPanel::Archived => {
                    self.action(ThreadAction::AddProject, window, cx);
                    return;
                }
                ProjectPanel::Action { action, .. } => {
                    self.action(ThreadAction::InspectProject(action.project.clone()), window, cx);
                    return;
                }
                ProjectPanel::ReviewMove { excerpt, .. } => {
                    self.action(ThreadAction::AskMove(excerpt.clone()), window, cx);
                    return;
                }
                ProjectPanel::Recover {
                    request, from_draft, ..
                } => {
                    let action = if !matches!(request.action, crowbar_protocol::lever::FolderRecovery::TryAgain) {
                        ThreadAction::RecoverFolder(request.path.clone())
                    } else if *from_draft {
                        ThreadAction::CancelMakeProject
                    } else {
                        ThreadAction::InspectProject(request.project.clone())
                    };
                    self.action(action, window, cx);
                    return;
                }
                _ => {}
            }
        }
        match self.project_step {
            ProjectStep::Folder if project.choosing_parent => {
                self.action(ThreadAction::ToggleProjectBrowse, window, cx);
                self.show_new_folder(cx);
                window.focus(&self.project_folder_input.parent.focus_handle(cx), cx);
            }
            ProjectStep::Clone => {
                let agent = &self.model.read(cx).agent;
                let action = match &agent.project().panel {
                    ProjectPanel::Clone(CloneStep::Review(_)) => ThreadAction::EditClone,
                    ProjectPanel::Clone(CloneStep::Running(_)) => ThreadAction::CancelClone,
                    _ if agent.project().saving || !agent.state().connected() => ThreadAction::CancelMakeProject,
                    _ => ThreadAction::AddProject,
                };
                self.action(action, window, cx);
            }
            ProjectStep::Sources
                if project.from_projects
                    && matches!(project.panel, ProjectPanel::Inspect(_) | ProjectPanel::Hidden) =>
            {
                let action = if matches!(&project.panel, ProjectPanel::Inspect(id) if project.hidden.iter().any(|p| &p.id == id))
                {
                    ThreadAction::HiddenProjects
                } else {
                    ThreadAction::AddProject
                };
                self.action(action, window, cx);
            }
            ProjectStep::Notes if self.editing_note(cx) => {
                self.action(ThreadAction::Note(NoteAction::Cancel), window, cx);
            }
            ProjectStep::Goals if project.goals().is_some_and(GoalsPanel::back) => {
                self.action(ThreadAction::Goal(GoalAction::Back), window, cx);
            }
            ProjectStep::Sources | ProjectStep::Notes | ProjectStep::Goals => {
                self.action(ThreadAction::CancelMakeProject, window, cx);
            }
            ProjectStep::Name | ProjectStep::Folder => {
                self.show_project_step(ProjectStep::Sources, cx);
                if self.model.read(cx).agent.project().browse_open {
                    self.action(ThreadAction::ToggleProjectBrowse, window, cx);
                } else {
                    self.action(ThreadAction::PickProjectPlace(self.project_place(cx)), window, cx);
                }
                window.focus(&self.focus, cx);
            }
        }
    }

    /// Shows one harness's providers and Models in the picker.
    pub(crate) fn pick_harness(&mut self, harness: String, cx: &mut Context<Self>) {
        self.picker_harness = PickerHarness {
            id: Some(harness),
            at_end: self.picker_harness.at_end,
            ..PickerHarness::default()
        };
        self.picker_search.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    /// Shows one provider's Models in the picker.
    pub(crate) fn pick_provider(&mut self, provider: String, cx: &mut Context<Self>) {
        self.picker_harness.provider = Some(provider);
        self.picker_search.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    fn toggle_mode_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_picker(window, cx);
        let state = self.model.read(cx).agent.state();
        if !self.picker_open {
            return;
        }
        let available = state.picker_modes();
        let mode = if state.task_parent().is_some() {
            state
                .shown_mode()
                .or_else(|| available.first().map(|id| (*id).to_owned()))
        } else if state.access_problem().is_some() {
            self.picker_harness.show_current_settings = true;
            available.first().map(|id| (*id).to_owned())
        } else {
            Some(state.shown_mode().unwrap_or_else(|| "ask-first".into())).filter(|id| available.contains(&id.as_str()))
        };
        if !state.mode_locked()
            && let Some(mode) = mode
        {
            let focus = cx.focus_handle().tab_stop(true);
            window.focus(&focus, cx);
            self.picker_harness.show_current_settings = true;
            self.picker_harness.mode_focus = Some((mode, focus));
        }
    }

    fn mode_only_picker(&self, cx: &App) -> bool {
        let agent = &self.model.read(cx).agent;
        agent.state().task_parent().is_some() && agent.picking_retry().is_none()
    }

    /// Brings up the picker of Model, effort, and mode, or puts it away.
    pub(crate) fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Debounce re-open when the outside-click that closed the picker landed on its toggle button.
        if self
            .picker_closed
            .take()
            .is_some_and(|at| at.elapsed() < Duration::from_millis(300))
        {
            return;
        }
        if self.picker_open {
            return self.close_picker(false, window, cx);
        }
        self.picker_open = true;
        self.picker_harness = PickerHarness::default();
        self.picker_search.update(cx, |input, cx| input.set_text("", cx));
        self.dispatch_intent(AgentIntent::PickerOpened, window, cx);
        if !self.mode_only_picker(cx) {
            window.focus(&self.picker_search.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Puts the picker away, and the keyboard back in the message box.
    pub(crate) fn close_picker(&mut self, from_outside: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.picker_open {
            return;
        }
        self.picker_open = false;
        self.picker_closed = from_outside.then(std::time::Instant::now);
        self.dispatch_intent(AgentIntent::PickerClosed, window, cx);
        if !self.model.read(cx).agent.confirming_retry() {
            window.focus(&self.input.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// A block of code wraps its lines, or scrolls sideways.
    pub(crate) fn toggle_code_wrap(&mut self, block: String, cx: &mut Context<Self>) {
        if !self.unwrapped_code.remove(&block) {
            self.unwrapped_code.insert(block);
        }
        cx.notify();
    }

    pub(crate) fn is_copied(&self, id: &str) -> bool {
        self.copied_code.as_deref() == Some(id)
    }

    fn copy_reply(&mut self, owner: &str, number: u64, feedback: &str, cx: &mut Context<Self>) {
        let state = self.model.read(cx).agent.state();
        if state.thread() == Some(owner)
            && let Some(reply) = state.turns().iter().find(|turn| turn.turn == number)
            && matches!(reply.state, agent::TurnState::Done)
        {
            self.copy_code(feedback.to_owned(), reply.answer.clone(), cx);
        }
    }

    /// Puts a block of code on the clipboard as it was written, and says so
    /// on the block for a moment.
    pub(crate) fn copy_code(&mut self, block: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        log::info!("SHELL agent-code copied=true");
        self.copied_code = Some(block.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copied_code.as_deref() == Some(block.as_str()) {
                    this.copied_code = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn clear_selection_frame_for_render(&self) {
        self.quotes.next_frame.borrow_mut().clear();
    }

    pub(crate) fn reset_selection_for_thread_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll.workspace_feedback = WorkspaceFeedback::default();
        let held = self
            .take_lightbox(window, cx)
            .is_some_and(|lightbox| lightbox.holds_focus(window));
        self.leave_quote_target(window, cx);
        self.quotes.reset();
        if held {
            self.focus_composer(window, cx);
        }
    }

    fn read_archived(&mut self, thread: Option<&str>) {
        if self.quotes.archived.as_deref() != thread {
            self.quotes.leave_words();
            self.quotes.archived = thread.map(str::to_owned);
        }
    }

    fn quote_selection(&self) -> &selection::QuoteSelection {
        &self.quotes
    }

    pub(crate) fn selection_frame_handles(
        &self,
    ) -> (
        Rc<RefCell<selection::SelectionFrame>>,
        Rc<RefCell<selection::SelectionFrame>>,
        Option<selection::ThreadSelection>,
    ) {
        (
            self.quotes.next_frame.clone(),
            self.quotes.last_frame.clone(),
            self.quotes.selection.clone(),
        )
    }

    pub(crate) fn is_selecting(&self) -> bool {
        self.quotes.selecting
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.quotes.selection.is_some()
    }

    pub(crate) fn has_non_empty_selection(&self) -> bool {
        self.quotes.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    pub(crate) fn has_quote_popover(&self) -> bool {
        self.quotes.popover.is_some()
    }

    pub(crate) fn quote_comment_focused(&self, window: &Window, cx: &App) -> bool {
        self.quotes.card.comment_focused(window, cx)
    }

    pub(crate) fn quote_comment_entity(&self) -> Entity<Composer> {
        self.quotes.card.comment().clone()
    }

    pub(crate) fn quote_card(&self) -> &crate::quote_card::QuoteCard {
        &self.quotes.card
    }

    /// Carries out what the person did in the card of a quote being added
    /// or edited.
    pub(crate) fn on_quote_card(&mut self, event: CardEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            CardEvent::Confirm { .. } => self.confirm_quote_popover(window, cx),
            CardEvent::Cancel => self.cancel_quote_popover(window, cx),
            CardEvent::Remove => {
                if let Some(id) = self.quote_editing_id()
                    && let Some((popover, comment)) = self.take_comment(cx)
                    && self.model.read(cx).agent.matches_draft_target(&popover.target)
                {
                    self.remove_staged_quotes(
                        AgentIntent::RemoveQuote {
                            id,
                            comment: Some(comment),
                        },
                        window,
                        cx,
                    );
                }
            }
            CardEvent::OpenSource => {
                if let Some(place) = self.quotes.popover.as_ref().and_then(|popover| popover.place.clone()) {
                    self.open_quote_source(&place, window, cx);
                }
            }
            CardEvent::Blocked | CardEvent::Destination | CardEvent::Attach | CardEvent::RemovePicture(_) => {}
        }
    }

    /// Where a host of the quote card hears what the person did in it.
    pub(crate) fn quote_card_report(&self, cx: &mut Context<Self>) -> Report {
        Rc::new(cx.listener(|this, event: &CardEvent, window, cx| this.on_quote_card(*event, window, cx)))
    }

    fn pasting_comment(&self, cx: &App) -> bool {
        self.has_quote_popover() && self.quotes.card.pasting(cx)
    }

    fn quote_send_blocker(&self, cx: &App) -> Option<&'static str> {
        self.quotes.popover.as_ref()?;
        let field = self.quotes.card.comment().read(cx);
        let status = field.comment_paste_status()?;
        Some(if field.pasting_comment() {
            status
        } else {
            "Review the quote before sending"
        })
    }

    pub(crate) fn quote_popover_snapshot(&self) -> Option<QuotePopoverState> {
        self.quotes.popover.clone()
    }

    pub(crate) fn selection_pill_snapshot(&self) -> Option<selection::SelectionPillSnapshot> {
        if self.quotes.selecting || self.quotes.popover.is_some() {
            return None;
        }
        let sel = self.quotes.selection.as_ref().filter(|s| !s.is_empty())?;
        let frame = self.quotes.last_frame.borrow();
        let extracted = frame.extract(sel)?;
        let anchor = frame.selection_bounds(sel)?;
        Some(selection::SelectionPillSnapshot {
            in_parent: sel.scope.starts_with("parent-"),
            quotable: frame.quotable(sel),
            extracted,
            anchor,
            source: frame.quote_source_bounds(sel),
            thread_area: frame.area_for(Some(anchor)),
            copied: self.quotes.copied.as_ref().map(|(format, _)| *format),
        })
    }

    /// What a link to where a thread quote came from shows: the message's
    /// name, and whether it opens now. `None` when the thread is missing,
    /// archived or deleted.
    pub(crate) fn quote_source_target(&self, place: &QuotePlace, cx: &App) -> Option<(String, bool)> {
        let state = self.model.read(cx).agent.state();
        let row = link_targets(state).find(|row| row.thread == place.thread)?;
        let title = Some(row.title.trim()).filter(|t| !t.is_empty()).unwrap_or(place.name());
        Some((
            agent::quote_place::message_name(title, place.point),
            self.quote_send_blocker(cx).is_none() && can_follow_thread(state, &row.thread, place.point.is_some()),
        ))
    }

    /// Opens the message a thread quote came from.
    /// A comment being changed is kept first, while its quote's thread is
    /// still the one open.
    pub(crate) fn open_quote_source(&mut self, place: &QuotePlace, window: &mut Window, cx: &mut Context<Self>) {
        if self.quote_source_target(place, cx).is_none_or(|(_, opens)| !opens) {
            return;
        }
        if self.quote_editing_id().is_some() {
            self.finish_quote_popover(false, window, cx);
        }
        self.open_thread_link(place.thread.clone(), place.point, window, cx);
    }

    /// What a quote of the active selection takes, and where it is.
    pub(crate) fn selection_quote(&self, state: &agent::AgentState) -> Option<selection::SelectedQuote> {
        let sel = self.quotes.selection.as_ref().filter(|s| !s.is_empty())?;
        self.quotes.last_frame.borrow().quote(sel, state)
    }

    /// Fills a quote carried to Side or back to the conversation with what
    /// a quote of the selection takes, as the person acts. `None` when the
    /// selection holds no words to quote.
    pub(crate) fn with_selection_place(&self, mut action: ThreadAction, cx: &App) -> Option<ThreadAction> {
        if let ThreadAction::Side { quote: Some(quote), .. } | ThreadAction::AddToConversation { quote, .. } =
            &mut action
        {
            let selected = self.selection_quote(self.model.read(cx).agent.state())?;
            quote.preview = selected.extracted.plain;
            quote.markdown = selected.extracted.markdown;
            quote.is_code = selected.extracted.is_code;
            quote.code_language = selected.extracted.code_language;
            quote.place = selected.place;
        }
        Some(action)
    }

    /// Starts a pointer-driven text selection inside a thread message scope.
    pub(crate) fn begin_text_selection(
        &mut self,
        start: selection::SelectionStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.leave_quote_edit(window, cx) {
            return;
        }
        let writing = self.input.focus_handle(cx).is_focused(window);
        self.quotes.copied = None;
        self.quotes.drag_origin = Some(start.position);
        self.quotes.selecting = true;
        let seg_text = self
            .quotes
            .last_frame
            .borrow()
            .segment_text(&start.scope, start.segment_ix)
            .map(str::to_string);
        let (anchor, head, granularity, anchor_word) = match start.click_count {
            2 => {
                let range = seg_text
                    .as_deref()
                    .map_or(start.offset..start.offset, |t| selection::word_bounds(t, start.offset));
                (
                    selection::SelectionPoint {
                        segment: start.segment_ix,
                        offset: range.start,
                    },
                    selection::SelectionPoint {
                        segment: start.segment_ix,
                        offset: range.end,
                    },
                    selection::SelectionGranularity::Word,
                    range,
                )
            }
            3.. => {
                let range = seg_text.as_deref().map_or(start.offset..start.offset, |t| {
                    selection::line_bounds_at(t, start.offset)
                });
                (
                    selection::SelectionPoint {
                        segment: start.segment_ix,
                        offset: range.start,
                    },
                    selection::SelectionPoint {
                        segment: start.segment_ix,
                        offset: range.end,
                    },
                    selection::SelectionGranularity::Segment,
                    range,
                )
            }
            _ => (
                selection::SelectionPoint {
                    segment: start.segment_ix,
                    offset: start.offset,
                },
                selection::SelectionPoint {
                    segment: start.segment_ix,
                    offset: start.offset,
                },
                selection::SelectionGranularity::Char,
                start.offset..start.offset,
            ),
        };
        self.quotes.pending_link = (start.click_count == 1)
            .then_some(start.clicked_link)
            .flatten()
            .map(|(_, link)| selection::PressedLink {
                link,
                at: start.position,
                writing,
            });
        let mut sel = selection::ThreadSelection {
            scope: start.scope,
            anchor,
            head,
            granularity,
            anchor_word,
            anchor_snippet: None,
            tail_snippet: None,
        };
        if !sel.is_empty() {
            let (head_snip, tail_snip) = self.quotes.last_frame.borrow().selection_snippets(&sel);
            sel.anchor_snippet = head_snip;
            sel.tail_snippet = tail_snip;
        }
        self.quotes.selection = Some(sel);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Extends the active thread text selection as the pointer drags.
    pub(crate) fn drag_text_selection(
        &mut self,
        position: Point<Pixels>,
        pressed: Option<MouseButton>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.quotes.selecting {
            return;
        }
        if pressed != Some(MouseButton::Left) {
            self.end_text_selection(None, window, cx);
            return;
        }
        self.quotes.pending_link.take_if(|pressed| !pressed.holds(position));
        if self.quotes.pending_link.is_some() {
            return;
        }
        let Some(sel) = self.quotes.selection.as_mut() else {
            self.quotes.selecting = false;
            return;
        };
        let frame = self.quotes.last_frame.borrow();
        let Some(hit) = frame.hit_test_in_scope(&sel.scope, position) else {
            return;
        };
        match sel.granularity {
            selection::SelectionGranularity::Char => {
                sel.head = hit;
            }
            selection::SelectionGranularity::Word => {
                let hit_range = frame
                    .segment_text(&sel.scope, hit.segment)
                    .map_or(hit.offset..hit.offset, |t| selection::word_bounds(t, hit.offset));
                let anchor_start = selection::SelectionPoint {
                    segment: sel.anchor.segment,
                    offset: sel.anchor_word.start,
                };
                let anchor_end = selection::SelectionPoint {
                    segment: sel.anchor.segment,
                    offset: sel.anchor_word.end,
                };
                if hit < anchor_start {
                    sel.anchor = anchor_end;
                    sel.head = selection::SelectionPoint {
                        segment: hit.segment,
                        offset: hit_range.start,
                    };
                } else {
                    sel.anchor = anchor_start;
                    sel.head = selection::SelectionPoint {
                        segment: hit.segment,
                        offset: hit_range.end,
                    };
                }
            }
            selection::SelectionGranularity::Segment => {
                let hit_range = frame
                    .segment_text(&sel.scope, hit.segment)
                    .map_or(hit.offset..hit.offset, |t| selection::line_bounds_at(t, hit.offset));
                let anchor_start = selection::SelectionPoint {
                    segment: sel.anchor.segment,
                    offset: sel.anchor_word.start,
                };
                let anchor_end = selection::SelectionPoint {
                    segment: sel.anchor.segment,
                    offset: sel.anchor_word.end,
                };
                if hit < anchor_start {
                    sel.anchor = anchor_end;
                    sel.head = selection::SelectionPoint {
                        segment: hit.segment,
                        offset: hit_range.start,
                    };
                } else {
                    sel.anchor = anchor_start;
                    sel.head = selection::SelectionPoint {
                        segment: hit.segment,
                        offset: hit_range.end,
                    };
                }
            }
        }
        if sel.is_empty() {
            sel.anchor_snippet = None;
            sel.tail_snippet = None;
        } else {
            let (head_snip, tail_snip) = frame.selection_snippets(sel);
            sel.anchor_snippet = head_snip;
            sel.tail_snippet = tail_snip;
        }
        cx.notify();
    }

    fn thread_link_enabled(&self, id: &str, anchored: bool, cx: &App) -> Option<bool> {
        let state = self.model.read(cx).agent.state();
        link_targets(state)
            .find(|row| row.thread == id)
            .map(|row| can_follow_thread(state, &row.thread, anchored))
    }

    fn open_thread_link(
        &mut self,
        id: String,
        point: Option<crowbar_protocol::lever::ForkPoint>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.thread_link_enabled(&id, point.is_some(), cx) == Some(true) {
            let action = match point {
                Some(point) => ThreadAction::OpenOrigin { thread: id, point },
                None => ThreadAction::Open(id),
            };
            self.action(action, window, cx);
        }
    }

    fn cancel_link_press(&mut self) {
        self.quotes.pending_link = None;
    }

    fn follow_link(&mut self, id: String, link: links::Link, window: &mut Window, cx: &mut Context<Self>) {
        match link {
            links::Link::Thread {
                id, goal: Some(goal), ..
            } => {
                if self.model.read(cx).agent.state().thread() == Some(&id) {
                    self.action(ThreadAction::Goal(GoalAction::View(goal)), window, cx);
                }
            }
            links::Link::Thread { id, point, .. } => self.open_thread_link(id, point, window, cx),
            links::Link::Web { url, .. } => self.open_web_link(url, cx),
            links::Link::File { path, .. } => self.open_file_link(path, false, cx),
            links::Link::Copy { url, .. } => self.copy_code(id, url, cx),
        }
    }

    fn open_web_link(&mut self, url: String, cx: &mut Context<Self>) {
        self.quotes.unopened_link = None;
        self.copied_code = None;
        let launcher = self.model.read(cx).launcher_client.clone();
        let address = url.clone();
        self.quotes.opening_link = Some(links::open(
            move || launcher.open_url(url),
            |this, _, _| this.quotes.unopened_link = Some(links::Unopened::Web(address)),
            cx,
        ));
        cx.notify();
    }

    fn open_file_link(&mut self, path: String, show_in_files: bool, cx: &mut Context<Self>) {
        self.quotes.unopened_link = None;
        self.copied_code = None;
        let launcher = self.model.read(cx).launcher_client.clone();
        let file = std::path::PathBuf::from(&path);
        self.quotes.opening_link = Some(links::open(
            move || launcher.open_file_link(&file, show_in_files),
            |this, reason, _| {
                this.quotes.unopened_link = Some(links::Unopened::File {
                    path,
                    reason: reason.unwrap_or(crowbar_protocol::launcher::FileRefusal::Unavailable),
                });
            },
            cx,
        ));
        cx.notify();
    }

    fn unopened_link(&self) -> Option<&links::Unopened> {
        self.quotes.unopened_link.as_ref()
    }

    fn dismiss_unopened_link(&mut self, cx: &mut Context<Self>) {
        self.quotes.unopened_link = None;
        cx.notify();
    }

    pub(crate) fn end_text_selection(
        &mut self,
        left_release: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.quotes.selecting {
            return;
        }
        self.quotes.selecting = false;
        let pressed = self.quotes.pending_link.take();
        let is_empty = self
            .quotes
            .selection
            .as_ref()
            .is_none_or(selection::ThreadSelection::is_empty);
        if is_empty {
            let pressed = pressed.filter(|pressed| left_release.is_some_and(|at| pressed.holds(at)));
            let shown = pressed.and_then(|pressed| {
                let shown = self.quotes.last_frame.borrow().link_at(pressed.at, window);
                Some((pressed, shown?))
            });
            if let Some((pressed, (id, link))) = shown
                && link.same_destination(&pressed.link)
            {
                if pressed.writing && !matches!(link, links::Link::Thread { .. }) {
                    window.focus(&self.input.focus_handle(cx), cx);
                }
                self.follow_link(id, link, window, cx);
            }
            self.quotes.selection = None;
        }
        self.quotes.drag_origin = None;
        cx.notify();
    }

    pub(crate) fn clear_text_selection(&mut self, cx: &mut Context<Self>) {
        let changed = self.quotes.selection.take().is_some() || self.quotes.selecting || self.quotes.copied.is_some();
        self.quotes.selecting = false;
        self.quotes.pending_link = None;
        self.quotes.drag_origin = None;
        self.quotes.copied = None;
        if changed {
            cx.notify();
        }
    }

    /// Copies the active thread selection as plain text or raw Markdown.
    pub(crate) fn copy_text_selection(&mut self, as_markdown: bool, cx: &mut Context<Self>) -> bool {
        let Some(sel) = self.quotes.selection.as_ref().filter(|s| !s.is_empty()) else {
            return false;
        };
        let Some(extracted) = self.quotes.last_frame.borrow().extract(sel) else {
            return false;
        };
        let format = if as_markdown && extracted.has_markdown {
            selection::Copied::Markdown
        } else {
            selection::Copied::Text
        };
        let text = if as_markdown {
            extracted.markdown
        } else {
            extracted.plain
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let clear = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            let _ = this.update(cx, |this, cx| {
                this.quotes.copied = None;
                cx.notify();
            });
        });
        self.quotes.copied = Some((format, clear));
        cx.notify();
        true
    }

    /// Opens the floating Quote comment popover for the active thread text selection.
    pub(crate) fn open_quote_popover_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(quote) = self.selection_quote(self.model.read(cx).agent.state()) else {
            return false;
        };
        self.close_picker(false, window, cx);
        let selection::SelectedQuote { extracted, place } = quote;
        self.quotes.popover = Some(QuotePopoverState {
            resume_at: None,
            target: self.model.update(cx, |m, _| m.agent.track_quote()),
            editing_id: None,
            place,
            preview: extracted.plain,
            markdown: extracted.markdown,
            is_code: extracted.is_code,
            code_language: extracted.code_language,
        });
        self.quotes.card.begin(String::new(), &self.model, cx);
        self.quotes.card.focus_comment(window, cx);
        cx.notify();
        true
    }

    /// Opens a staged quote where it sits in the tray, to change its comment.
    /// A comment being written on another staged quote is kept first.
    pub(crate) fn edit_staged_quote(
        &mut self,
        quote: &agent::StagedQuote,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.leave_quote_edit(window, cx) {
            return;
        }
        self.close_picker(false, window, cx);
        self.quotes.popover = Some(QuotePopoverState {
            resume_at: None,
            target: self.model.update(cx, |m, _| m.agent.track_quote()),
            editing_id: Some(quote.id),
            place: quote.source.as_ref().and_then(|source| source.thread.clone()),
            preview: quote.preview.clone(),
            markdown: quote.markdown.clone(),
            is_code: quote.is_code,
            code_language: quote.code_language.clone(),
        });
        self.quotes.card.begin(quote.comment.clone(), &self.model, cx);
        self.focus_quote_edit(window, cx);
    }

    fn focus_quote_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, _| input.trap_tab = true);
        if self.quotes.comment_blur.is_none() {
            let card = self.quotes.card.card_focus().clone();
            self.quotes.comment_blur = Some(cx.on_focus_out(&card, window, |this, _, window, cx| {
                if this.quote_editing_id().is_some() && !this.has_lightbox() {
                    this.finish_quote_popover(false, window, cx);
                }
            }));
        }
        self.quotes.card.focus_comment(window, cx);
        cx.notify();
    }

    /// The staged quote whose comment is being changed in the tray.
    pub(crate) fn quote_editing_id(&self) -> Option<u64> {
        self.quotes.popover.as_ref().and_then(|popover| popover.editing_id)
    }

    /// Drops what the tray holds open for quotes that are no longer staged.
    pub(crate) fn settle_quote_tray(&mut self, staged: &[agent::StagedQuote], cx: &mut Context<Self>) {
        let ids: Vec<u64> = staged.iter().map(|quote| quote.id).collect();
        if !render::edit_stands(self.quote_editing_id(), &ids) {
            self.take_comment(cx);
        }
        if staged.len() <= render::TRAY_ROWS {
            self.quotes.tray_unfolded = false;
        }
    }

    /// The sent quotes whose places the person opened to read in full.
    pub(crate) fn quote_details_shown(&self) -> &std::collections::HashSet<String> {
        &self.quotes.details_shown
    }

    /// Shows, or folds away again, all the Agent was told of where a sent
    /// quote came from.
    pub(crate) fn toggle_quote_details(&mut self, source: String, cx: &mut Context<Self>) {
        if !self.quotes.details_shown.remove(&source) {
            self.quotes.details_shown.insert(source);
        }
        cx.notify();
    }

    /// Whether the person asked to see every staged quote.
    pub(crate) fn quote_tray_unfolded(&self) -> bool {
        self.quotes.tray_unfolded
    }

    pub(crate) fn quote_tray_scroll(&self) -> ScrollHandle {
        self.quotes.tray_scroll.clone()
    }

    /// How many times the person has removed staged quotes, which tells one
    /// offer to put them back from the next.
    pub(crate) fn quote_removals(&self) -> u64 {
        self.quotes.removals
    }

    pub(crate) fn toggle_quote_tray(&mut self, cx: &mut Context<Self>) {
        self.quotes.tray_unfolded = !self.quotes.tray_unfolded;
        cx.notify();
    }

    /// Removes staged quotes, and offers for a few seconds to put them back.
    pub(crate) fn remove_staged_quotes(&mut self, removal: AgentIntent, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(removal, AgentIntent::ClearQuotes) && !self.leave_quote_edit(window, cx) {
            return;
        }
        self.dispatch_intent(removal, window, cx);
        self.quotes.removals += 1;
        self.focus_composer(window, cx);
        self.quotes.undo_blur = None;
        self.quotes.undo_lapse = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(render::UNDO_OFFER).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let focus = &this.quotes.undo_focus;
                if focus.is_focused(window) {
                    this.quotes.undo_blur = Some(cx.on_blur(focus, window, |this, w, cx| {
                        if !this.quotes.undo_focus.is_focused(w) {
                            this.expire_quote_undo(cx);
                        }
                    }));
                } else {
                    this.expire_quote_undo(cx);
                }
            });
        }));
    }

    fn expire_quote_undo(&mut self, cx: &mut Context<Self>) {
        self.quotes.undo_blur = None;
        let effects = self
            .model
            .update(cx, |m, _| m.agent.handle_intent(AgentIntent::ForgetRemovedQuotes));
        self.apply_effects(effects, None, cx);
    }

    fn put_away_quote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_quote_popover() {
            return;
        }
        if self.quote_send_blocker(cx).is_none() {
            if self.quote_editing_id().is_some() {
                self.finish_quote_popover(true, window, cx);
                return;
            }
            if self.quotes.card.comment_text(cx).is_empty() {
                self.take_comment(cx);
                return;
            }
        }
        self.suspend_quote(window, cx);
    }

    fn leave_quote_target(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(popover) = &self.quotes.popover else {
            return;
        };
        let agent = &self.model.read(cx).agent;
        if !agent.tracks_quote(&popover.target) {
            self.take_comment(cx);
        } else if agent.state().list_view() || !agent.matches_draft_target(&popover.target) {
            if popover.editing_id.is_none()
                && self.quote_send_blocker(cx).is_none()
                && self.quotes.card.comment_text(cx).is_empty()
            {
                self.take_comment(cx);
            } else {
                self.suspend_quote(window, cx);
                self.quotes.card = QuoteCard::new(self.palette(cx), cx);
            }
        }
    }

    fn suspend_quote(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(mut popover) = self.quotes.popover.take() {
            if popover.editing_id.is_none() && popover.resume_at.is_none() {
                popover.resume_at = self.quotes.selection.as_ref().and_then(|selection| {
                    let frame = self.quotes.last_frame.borrow();
                    let bounds = frame.selection_bounds(selection)?;
                    Some(Box::new(crate::model::QuoteAnchor {
                        selection: selection.clone(),
                        viewport: window.viewport_size(),
                        area: frame.area_for(Some(bounds))?,
                        bounds,
                        source: frame.quote_source_bounds(selection),
                    }))
                });
            }
            self.quotes.save_after_paste = None;
            self.quotes.comment_blur = None;
            self.input.update(cx, |input, _| input.trap_tab = false);
            let comment = self.quote_comment_entity();
            comment.update(cx, Composer::close_context_menu);
            self.model.update(cx, |m, _| {
                m.drawer_quotes.retain(|(saved, _)| m.agent.tracks_quote(&saved.target));
                m.drawer_quotes.push((popover, comment.into()));
            });
        }
    }

    fn restore_quote_selection(&mut self, cx: &mut Context<Self>) {
        let Some(popover) = self.quotes.popover.as_mut() else {
            return;
        };
        let Some(saved) = popover.resume_at.take() else {
            return;
        };
        let frame = self.quotes.last_frame.borrow();
        let state = self.model.read(cx).agent.state();
        if self.quotes.selection.is_none()
            && frame.is_selection_valid(&saved.selection)
            && let Some(current) = frame.quote(&saved.selection, state)
            && let (Some(here), Some(then)) = (current.place, &popover.place)
            && here.thread == then.thread
            && here.point == then.point
            && here.before == then.before
            && here.nth == then.nth
            && current.extracted.plain == popover.preview
            && current.extracted.markdown == popover.markdown
        {
            self.quotes.selection = Some(saved.selection);
        }
        cx.notify();
    }

    fn resume_quote(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.leave_quote_target(window, cx);
        let model = self.model.read(cx);
        if model.drawer_quotes.is_empty() || !model.agent.composer_visible() || model.agent.project_form_open() {
            return false;
        }
        let Some((popover, comment)) = self.model.update(cx, |m, _| {
            m.drawer_quotes.retain(|(saved, _)| m.agent.tracks_quote(&saved.target));
            let index = m
                .drawer_quotes
                .iter()
                .position(|(saved, _)| m.agent.matches_draft_target(&saved.target))?;
            Some(m.drawer_quotes.swap_remove(index))
        }) else {
            return false;
        };
        let model = self.model.read(cx);
        let agent = &model.agent;
        if popover
            .editing_id
            .is_some_and(|id| !agent.render_snapshot().staged_quotes.iter().any(|quote| quote.id == id))
        {
            return false;
        }
        let Ok(comment) = comment.downcast::<Composer>() else {
            return false;
        };
        let palette = self.palette(cx);
        self.quotes.comment_blur = None;
        self.quotes.card = QuoteCard::with_comment(comment, cx);
        self.quotes.card.set_palette(palette, cx);
        self.quotes.popover = Some(popover);
        if self.quote_editing_id().is_some() {
            self.focus_quote_edit(window, cx);
        } else {
            self.quotes.card.focus_comment(window, cx);
            cx.notify();
        }
        true
    }

    fn take_comment(&mut self, cx: &mut Context<Self>) -> Option<(QuotePopoverState, String)> {
        let popover = self.quotes.popover.take()?;
        self.quotes.save_after_paste = None;
        self.input.update(cx, |input, _| input.trap_tab = false);
        let comment = self.quotes.card.take_comment(cx);
        Some((popover, comment))
    }

    fn leave_quote_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.quote_editing_id().is_none() {
            return true;
        }
        if self.quote_send_blocker(cx).is_some() {
            self.quotes.card.focus_comment(window, cx);
            return false;
        }
        self.finish_quote_popover(false, window, cx);
        true
    }

    fn save_after_comment_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quotes.save_after_paste = Some(cx.observe_in(self.quotes.card.comment(), window, |this, field, w, cx| {
            if field.read(cx).pasting_comment() {
                return;
            }
            this.quotes.save_after_paste = None;
            if field.read(cx).comment_paste_status().is_none()
                && !this.has_lightbox()
                && !this.quotes.card.card_focus().contains_focused(w, cx)
            {
                this.finish_quote_popover(false, w, cx);
            }
        }));
    }

    /// Confirms the Quote popover, staging or updating the quote card and returning focus.
    pub(crate) fn confirm_quote_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_quote_popover(true, window, cx);
    }

    /// Stages or updates the quote being written, moving the keys on from
    /// its comment unless the person has already put them elsewhere.
    fn finish_quote_popover(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.pasting_comment(cx) {
            if refocus {
                self.quotes.card.focus_comment(window, cx);
            } else {
                self.save_after_comment_paste(window, cx);
            }
            return;
        }
        if !refocus && self.quote_send_blocker(cx).is_some() {
            return;
        }
        let Some((popover, comment)) = self.take_comment(cx) else {
            return;
        };
        if !self.model.read(cx).agent.matches_draft_target(&popover.target) {
            cx.notify();
            return;
        }
        let intent = match popover.editing_id {
            Some(id) => AgentIntent::UpdateQuote { id, comment },
            None => AgentIntent::AddQuote(Box::new(QuoteInput {
                at: QuoteAt::Current,
                preview: popover.preview,
                markdown: popover.markdown,
                is_code: popover.is_code,
                code_language: popover.code_language,
                comment,
                source: popover.place.map(agent::QuoteSource::from_thread),
                images: Vec::new(),
            })),
        };
        self.quotes.selection = None;
        self.quotes.selecting = false;
        self.quotes.copied = None;
        self.dispatch_intent(intent, window, cx);
        if refocus {
            self.focus_composer(window, cx);
        }
        cx.notify();
    }

    /// Cancels the Quote popover without modifying staged quotes.
    pub(crate) fn cancel_quote_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((popover, _)) = self.take_comment(cx) else {
            return;
        };
        if popover.editing_id.is_some() || !self.has_non_empty_selection() {
            self.focus_composer(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(crate) fn has_lightbox(&self) -> bool {
        self.quotes.lightbox.is_some()
    }

    fn lightbox(&self) -> Option<&LightboxState> {
        self.quotes.lightbox.as_ref()
    }

    pub(crate) fn cached_thumbnail(&self, cache_key: &str, b64: &str) -> Option<std::sync::Arc<RenderImage>> {
        self.cached_preview(cache_key, || {
            selection::decode_png_thumbnail_base64(b64).map(|(_, _, render)| render)
        })
    }

    fn cached_preview(
        &self,
        cache_key: &str,
        decode: impl FnOnce() -> Option<std::sync::Arc<RenderImage>>,
    ) -> Option<std::sync::Arc<RenderImage>> {
        self.quotes.previews.borrow_mut().get(cache_key, decode)
    }

    /// Lets go of the small pictures the drawer has not shown for longest.
    fn let_go_of_previews(&self, window: &mut Window, cx: &mut Context<Self>) {
        for image in self.quotes.previews.borrow_mut().next_frame() {
            cx.drop_image(image, Some(window));
        }
    }

    /// A picture's thumbnail, cut to fill a frame `width` by `height`, kept
    /// under `id`.
    pub(crate) fn cached_thumbnail_shaped(
        &self,
        id: &str,
        data_base64: &str,
        (width, height): (f32, f32),
    ) -> Option<std::sync::Arc<RenderImage>> {
        let key = format!("{id}-{}x{}", width.round(), height.round());
        self.cached_preview(&key, || {
            selection::decode_png_thumbnail_shaped(data_base64, width / height)
        })
    }

    fn apply_intake_outcome(
        &mut self,
        target_key: String,
        outcome: crate::composer_attachments::IntakeOutcome,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if outcome.images.is_empty() && outcome.documents.is_empty() && outcome.notice.is_none() {
            return;
        }
        let effects = self.model.update(cx, |m, _| {
            m.agent.handle_intent(AgentIntent::StageAttachments {
                target_key,
                images: outcome.images,
                documents: outcome.documents,
                notice: outcome.notice,
            })
        });
        self.apply_effects(effects, window, cx);
    }

    fn sync_input(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let text = input.text();
        let (anchor, head) = input.selection();
        let caret = (anchor == head).then_some(head);
        let agent = &self.model.read(cx).agent;
        let changed = text != agent.current_draft();
        if changed {
            self.question_advance_task = None;
            self.scroll.keyboard = false;
        } else if caret == agent.draft_caret() {
            cx.notify();
            return;
        }
        let intent = if changed && caret == Some(text.len()) {
            AgentIntent::DraftChanged(text)
        } else {
            AgentIntent::DraftAt { text, caret }
        };
        let effects = self.model.update(cx, |m, _| m.agent.handle_intent(intent));
        self.apply_effects(effects, None, cx);
    }

    fn input_failed(&mut self, notice: String, cx: &mut Context<Self>) {
        let effects = self
            .model
            .update(cx, |m, _| m.agent.handle_intent(AgentIntent::TextInputFailed(notice)));
        self.apply_effects(effects, None, cx);
    }

    fn text_only_notice(&mut self, cx: &mut Context<Self>) {
        let notice = if self.model.read(cx).agent.pending_question().is_some() {
            "Answers accept text only."
        } else {
            "Only text can be pasted into this thread."
        };
        self.input_failed(notice.into(), cx);
    }

    fn receive_pasted_files(
        &mut self,
        target_key: String,
        task: Task<crate::composer_attachments::IntakeOutcome>,
        cx: &mut Context<Self>,
    ) {
        let pending = self.model.update(cx, |m, _| {
            m.agent.track_intake(&target_key, agent::DraftIntake::PasteFiles)
        });
        cx.notify();
        let task = task.with_timeout(Duration::from_secs(30), cx.background_executor());
        cx.spawn(async move |this, cx| {
            let outcome = task
                .await
                .unwrap_or_else(|_| crate::composer_attachments::IntakeOutcome {
                    notice: Some("The paste timed out. Try attaching the files again.".into()),
                    ..Default::default()
                });
            drop(pending);
            let _ = this.update(cx, |this, cx| {
                this.apply_intake_outcome(target_key, outcome, None, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_pasted_text(&mut self, point: PastePoint, result: Result<SecretValue, String>, cx: &mut Context<Self>) {
        let notice = match result {
            Ok(text) if !text.as_str().is_empty() => {
                let preview = self.input.read(cx).preview_paste(&point, text.as_str());
                if let Some(preview) = &preview
                    && let Some(offer) = preview.private_offer()
                {
                    if preview.inserted.len() != text.as_str().len() - text.as_str().matches("\r\n").count() {
                        return self.input_failed("The whole key didn’t fit. Paste it separately.".into(), cx);
                    }
                    return self.offer_private_paste(point, offer, cx);
                }
                let text = match agent::private_paste::PrivatePaste::check(text) {
                    Ok(offer) => return self.offer_private_paste(point, offer, cx),
                    Err(text) => text,
                };
                let Some(preview) = preview else {
                    return self.input_failed("Couldn’t paste here. Try again.".into(), cx);
                };
                if let Err(message) = self.model.read(cx).agent.check_public_text(preview.text.as_str()) {
                    return self.input_failed(message.into(), cx);
                }
                if self
                    .input
                    .update(cx, |composer, cx| composer.paste_at(point, text.as_str(), cx))
                {
                    self.sync_input(cx);
                    return;
                }
                "Couldn’t paste here. Try again.".into()
            }
            Ok(_) => return,
            Err(notice) => notice,
        };
        self.input_failed(notice, cx);
    }

    fn receive_pasted_text(&mut self, target_key: String, task: Task<Result<Vec<u8>, String>>, cx: &mut Context<Self>) {
        self.cancel_question_auto_advance();
        let point = self.input.update(cx, |input, _| input.paste_point());
        let pending = self.model.update(cx, |m, _| {
            m.agent.track_intake(&target_key, agent::DraftIntake::PasteText)
        });
        cx.notify();
        let task = task.with_timeout(Duration::from_secs(30), cx.background_executor());
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err("The paste timed out. Try again.".into()))
                .map(private_input::clipboard_text);
            let _ = this.update(cx, |this, cx| {
                if this.model.read(cx).agent.accepts_input(&pending) {
                    this.apply_pasted_text(point, result, cx);
                }
                drop(pending);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn handle_composer_paste(&mut self, cx: &mut Context<Self>) {
        use crate::composer_attachments::{
            ClipboardOfferKind, MAX_CLIPBOARD_IMAGE_BYTES, MAX_CLIPBOARD_TEXT_BYTES, intake_clipboard_image,
            intake_paths_with_inspector, parse_uri_list_bytes, read_bounded, select_paste_mime,
        };

        let text_only = !self.model.read(cx).agent.accepts_files();
        let (target_key, intake_ctx) = self.model.update(cx, |m, _| m.agent.attachment_intake_context());
        let launcher = self.model.read(cx).launcher_client.clone();

        if let Some(offered) = cx.clipboard_mime_types() {
            let refs: Vec<&str> = offered.iter().map(String::as_str).collect();
            let Some((mime, kind)) = select_paste_mime(&refs) else {
                return;
            };
            if text_only && !matches!(kind, ClipboardOfferKind::Text) {
                self.text_only_notice(cx);
                return;
            }
            match kind {
                ClipboardOfferKind::UriList => {
                    let Some((_, reader)) = cx.open_clipboard_mime(mime) else {
                        return;
                    };
                    let task = cx.background_executor().spawn(async move {
                        match read_bounded(reader, MAX_CLIPBOARD_TEXT_BYTES) {
                            Ok(bytes) => {
                                let (paths, skipped) = parse_uri_list_bytes(&bytes);
                                intake_paths_with_inspector(&paths, skipped, &intake_ctx, |p| {
                                    launcher.inspect_attachment(p).ok()
                                })
                            }
                            Err(err) => crate::composer_attachments::IntakeOutcome {
                                notice: Some(err),
                                ..Default::default()
                            },
                        }
                    });
                    self.receive_pasted_files(target_key, task, cx);
                }
                ClipboardOfferKind::Image(fmt) => {
                    let Some((_, reader)) = cx.open_clipboard_mime(mime) else {
                        return;
                    };
                    let task = cx.background_executor().spawn(async move {
                        match read_bounded(reader, MAX_CLIPBOARD_IMAGE_BYTES) {
                            Ok(bytes) => intake_clipboard_image(&bytes, fmt, &intake_ctx),
                            Err(err) => crate::composer_attachments::IntakeOutcome {
                                notice: Some(err),
                                ..Default::default()
                            },
                        }
                    });
                    self.receive_pasted_files(target_key, task, cx);
                }
                ClipboardOfferKind::Text => {
                    let Some((owned, reader)) = cx.open_clipboard_mime(mime) else {
                        return;
                    };
                    if owned {
                        let point = self.input.update(cx, |input, _| input.paste_point());
                        self.apply_pasted_text(
                            point,
                            read_bounded(reader, MAX_CLIPBOARD_TEXT_BYTES).map(private_input::clipboard_text),
                            cx,
                        );
                    } else {
                        let task = cx
                            .background_executor()
                            .spawn(async move { read_bounded(reader, MAX_CLIPBOARD_TEXT_BYTES) });
                        self.receive_pasted_text(target_key, task, cx);
                    }
                }
                ClipboardOfferKind::UnsupportedImage => {
                    self.apply_intake_outcome(
                        target_key,
                        crate::composer_attachments::IntakeOutcome {
                            notice: Some("Unsupported clipboard image format (supported: PNG, JPEG, WebP, GIF)".into()),
                            ..Default::default()
                        },
                        None,
                        cx,
                    );
                }
            }
            return;
        }

        if let Some(item) = cx.read_from_clipboard() {
            if let Some(img_entry) = item.entries().iter().find_map(|entry| match entry {
                ClipboardEntry::Image(img) => Some(img.clone()),
                _ => None,
            }) {
                if text_only {
                    self.text_only_notice(cx);
                    return;
                }
                let fmt = match img_entry.format() {
                    gpui::ImageFormat::Png => Some(image::ImageFormat::Png),
                    gpui::ImageFormat::Jpeg => Some(image::ImageFormat::Jpeg),
                    gpui::ImageFormat::Webp => Some(image::ImageFormat::WebP),
                    gpui::ImageFormat::Gif => Some(image::ImageFormat::Gif),
                    _ => None,
                };
                let Some(fmt) = fmt else {
                    self.apply_intake_outcome(
                        target_key,
                        crate::composer_attachments::IntakeOutcome {
                            notice: Some("Unsupported clipboard image format (supported: PNG, JPEG, WebP, GIF)".into()),
                            ..Default::default()
                        },
                        None,
                        cx,
                    );
                    return;
                };
                let bytes = img_entry.bytes().to_vec();
                let task = cx
                    .background_executor()
                    .spawn(async move { intake_clipboard_image(&bytes, fmt, &intake_ctx) });
                self.receive_pasted_files(target_key, task, cx);
                return;
            }
            if let Some(text) = item.text() {
                let point = self.input.update(cx, |input, _| input.paste_point());
                self.apply_pasted_text(point, Ok(SecretValue::new(text)), cx);
            }
        }
    }

    fn pointer_still_at_close(&self, event: &MouseMoveEvent, cx: &mut App) -> bool {
        let Some((output, point)) = &self.model.read(cx).drawer_pointer_on_close else {
            return false;
        };
        if !self.popped && output == &self.output && *point == event.position && event.pressed_button.is_none() {
            return true;
        }
        self.model.update(cx, |model, _| model.drawer_pointer_on_close = None);
        false
    }

    fn attachment_tips_ready(&self) -> bool {
        self.quotes.picker_pointer.is_none()
    }

    fn resume_attachment_tips(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.quotes.picker_pointer.is_some_and(|point| point != event.position) {
            self.quotes.picker_pointer = None;
            cx.notify();
        }
    }

    fn open_file_picker(&mut self, reference: bool, window: &mut Window, cx: &mut Context<Self>) {
        let agent = &self.model.read(cx).agent;
        if agent.file_picker_busy() || !reference && !agent.accepts_files() {
            return;
        }
        self.cancel_question_auto_advance();
        let pointer = window.mouse_position();
        let point = reference.then(|| self.input.update(cx, |input, _| input.paste_point()));
        let source = if reference {
            agent::DraftIntake::Reference
        } else {
            agent::DraftIntake::Attach
        };
        cx.notify();

        let (target_key, intake_ctx, pending) = self.model.update(cx, |m, _| {
            let (key, intake) = m.agent.attachment_intake_context();
            let pending = m.agent.track_intake(&key, source);
            (key, intake, pending)
        });
        let launcher = self.model.read(cx).launcher_client.clone();
        let direct = launcher.is_configured() && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none();
        let picker = (!direct).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some(if reference { "Insert path" } else { "Attach" }.into()),
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match picker {
                Some(rx) => match rx.await {
                    Ok(Ok(Some(paths))) => Some(Ok(paths)),
                    Ok(Err(_)) if launcher.is_configured() => None,
                    Ok(Err(err)) => Some(Err(format!("Could not open file picker. {err}"))),
                    _ => Some(Ok(Vec::new())),
                },
                None => None,
            };
            let picked = match picked {
                Some(result) => result,
                None => {
                    let client = launcher.clone();
                    cx.background_executor()
                        .spawn(async move { client.pick_files_for_draft(reference).map_err(|e| e.to_string()) })
                        .await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.model.update(cx, |m, _| m.agent.file_picker_closed());
                this.quotes.picker_pointer = Some(pointer);
                let agent = &this.model.read(cx).agent;
                if agent.accepts_input(&pending) {
                    window.focus(&this.input.focus_handle(cx), cx);
                    this.model.read(cx).compositor.agent_keyboard(true);
                }
                cx.notify();
            });
            let (paths, outcome) = cx
                .background_executor()
                .spawn(async move {
                    match picked {
                        Ok(paths) if paths.is_empty() => (None, None),
                        Ok(paths) if reference => match crate::composer_attachments::file_references(&paths) {
                            Ok(text) => (Some(text), None),
                            Err(notice) => (
                                None,
                                Some(crate::composer_attachments::IntakeOutcome {
                                    notice: Some(notice),
                                    ..Default::default()
                                }),
                            ),
                        },
                        Ok(paths) => (
                            None,
                            Some(crate::composer_attachments::intake_paths_with_inspector(
                                &paths,
                                0,
                                &intake_ctx,
                                |p| launcher.inspect_attachment(p).ok(),
                            )),
                        ),
                        Err(err) => (
                            None,
                            Some(crate::composer_attachments::IntakeOutcome {
                                notice: Some(err),
                                ..Default::default()
                            }),
                        ),
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let accepts = this.model.read(cx).agent.accepts_input(&pending);
                if let Some(point) = point {
                    if accepts {
                        if let Some(text) = paths {
                            this.apply_pasted_text(point, Ok(SecretValue::new(text)), cx);
                        } else if let Some(notice) = outcome.and_then(|o| o.notice) {
                            this.input_failed(notice, cx);
                        }
                    }
                } else if let Some(outcome) = outcome {
                    this.apply_intake_outcome(target_key, outcome, Some(window), cx);
                }
                drop(pending);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_lightbox(
        &mut self,
        items: Vec<LightboxSource>,
        index: usize,
        opener: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        self.take_lightbox(window, cx);
        let lightbox = LightboxState::new(items, index, opener, cx);
        let view = lightbox.focus.view.clone();
        self.quotes.lightbox = Some(lightbox);
        window.focus(&view, cx);
        self.load_lightbox_item(window, cx);
    }

    pub(crate) fn open_lightbox_staged_list(
        &mut self,
        images: &[agent::StagedImage],
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = images.iter().cloned().map(LightboxSource::Staged).collect();
        self.open_lightbox(items, index, None, window, cx);
    }

    pub(crate) fn open_lightbox_attachments(
        &mut self,
        thread: &str,
        attachments: &[agent::ImageAttachmentWire],
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = attachments
            .iter()
            .cloned()
            .map(|attachment| LightboxSource::Attachment {
                thread: thread.to_owned(),
                attachment,
            })
            .collect();
        self.open_lightbox(items, index, None, window, cx);
    }

    /// Opens one of a run's pictures full size among the others of the run.
    /// The keyboard returns to the thumbnail it was opened from.
    fn open_lightbox_viewed(
        &mut self,
        thread: &str,
        images: &[std::sync::Arc<ViewedImageWire>],
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = images
            .iter()
            .cloned()
            .map(|image| LightboxSource::Viewed {
                thread: thread.to_owned(),
                image,
            })
            .collect();
        let opener = window.focused(cx);
        self.open_lightbox(items, index, opener, window, cx);
    }

    /// Asks for the larger picture of the item in view.
    fn load_lightbox_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lever = self.model.read(cx).agent_tx.clone();
        let Some(lightbox) = self.quotes.lightbox.as_mut() else {
            return;
        };
        let old = lightbox.image.take();
        lightbox.decoding = None;
        lightbox.data_base64 = None;
        lightbox.sendable = None;
        lightbox.notice = None;
        lightbox.original = false;
        lightbox.launch = agent::types::ImageLaunch::Ready;
        lightbox.larger = LargerPicture::Loading;
        match (lightbox.item(), lever) {
            (Some(LightboxSource::Staged(image)), _) => lightbox.data_base64 = Some(image.data_base64.clone()),
            (Some(LightboxSource::Attachment { thread, attachment }), Some(lever)) => {
                lever.dispatch(agent::types::AgentCommand::ReadAttachment {
                    thread: thread.clone(),
                    id: attachment.id.clone(),
                });
            }
            (Some(LightboxSource::Viewed { thread, image }), Some(lever)) => {
                lever.dispatch(agent::types::AgentCommand::ReadViewedImage(ViewedImageRequest {
                    thread: thread.clone(),
                    id: image.id.clone(),
                }));
            }
            (_, None) => lightbox.larger = LargerPicture::Failed("The Agent is not reachable right now.".into()),
            (None, Some(_)) => {}
        }
        if let Some(old) = old {
            cx.drop_image(old, Some(window));
        }
        self.decode_lightbox_image(window, cx);
        self.settle_lightbox(window, cx);
    }

    fn retry_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lightbox().is_some_and(LightboxState::can_retry) {
            self.load_lightbox_item(window, cx);
        }
    }

    pub(crate) fn step_lightbox(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lightbox) = self.quotes.lightbox.as_mut() else {
            return;
        };
        let next = lightbox::step_lightbox_index(lightbox.index, lightbox.items.len(), delta);
        if next == lightbox.index {
            return;
        }
        lightbox.index = next;
        self.load_lightbox_item(window, cx);
    }

    fn step_lightbox_focus(&self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = self.lightbox().and_then(|view| view.step_focus(forward, window)) {
            window.focus(&next, cx);
            cx.notify();
        }
    }

    fn settle_lightbox(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = self.lightbox().and_then(|view| view.settle_focus(window)) {
            window.focus(&next, cx);
        }
        cx.notify();
    }

    pub(crate) fn deliver_lightbox_attachment(
        &mut self,
        id: &str,
        data_base64: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(lightbox) = self.quotes.lightbox.as_mut() else {
            return;
        };
        if lightbox.item().is_some_and(|item| item.is_attachment(id)) {
            lightbox.data_base64 = Some(data_base64.into());
            self.decode_lightbox_image(window, cx);
        }
    }

    pub(crate) fn deliver_viewed_image(
        &mut self,
        reply: ViewedImageReply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(lightbox) = self.quotes.lightbox.as_mut() else {
            return;
        };
        if !lightbox
            .item()
            .is_some_and(|item| item.is_viewed(&reply.thread, &reply.id))
        {
            return;
        }
        lightbox.original = reply.original;
        match reply.copy {
            ViewedImageCopy::Kept { data_base64, .. } => {
                lightbox.data_base64 = Some(data_base64.into());
                self.decode_lightbox_image(window, cx);
            }
            ViewedImageCopy::Removed => lightbox.larger = LargerPicture::Removed,
            ViewedImageCopy::Unavailable => lightbox.larger = LargerPicture::Failed(VIEWED_IMAGE_FAILED.into()),
        }
        self.settle_lightbox(window, cx);
    }

    /// Decodes the larger picture away from the drawer's thread. Stepping to
    /// another picture or closing the view ends it.
    fn decode_lightbox_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lightbox) = self.quotes.lightbox.as_mut() else {
            return;
        };
        let Some(data) = lightbox.data_base64.clone() else {
            return;
        };
        let viewed = matches!(lightbox.item(), Some(LightboxSource::Viewed { .. }));
        let quoted_as = lightbox
            .item()
            .filter(|_| lightbox.offers_quote())
            .map(LightboxSource::title);
        let decoded = cx.background_spawn(async move {
            let image = if viewed {
                selection::viewed_copy(&data)
            } else {
                selection::decode_png_base64(&data)
            }?;
            let sendable = quoted_as.map(|name| crate::composer_attachments::stage_png(data, name));
            Some((image, sendable))
        });
        lightbox.decoding = Some(cx.spawn_in(window, async move |this, cx| {
            let decoded = decoded.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(lightbox) = this.quotes.lightbox.as_mut() else {
                    return;
                };
                let old = lightbox.image.take();
                if let Some((image, sendable)) = decoded {
                    lightbox.larger = LargerPicture::Shown;
                    lightbox.image = Some(image);
                    lightbox.sendable = sendable.map(|picture| picture.map_err(Into::into));
                } else {
                    let failed = if viewed {
                        VIEWED_IMAGE_FAILED
                    } else {
                        "Could not decode image."
                    };
                    lightbox.data_base64 = None;
                    lightbox.larger = LargerPicture::Failed(failed.into());
                }
                if let Some(old) = old {
                    cx.drop_image(old, Some(window));
                }
                this.settle_lightbox(window, cx);
            });
        }));
    }

    /// Ends the wait for a sent picture, whose reply carries no thread and
    /// may be any error. A picture the Agent looked at ends its own wait.
    pub(crate) fn fail_lightbox_attachment(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lightbox) = self.quotes.lightbox.as_mut() else {
            return;
        };
        if lightbox.larger != LargerPicture::Loading
            || !matches!(lightbox.item(), Some(LightboxSource::Attachment { .. }))
        {
            return;
        }
        lightbox.larger = LargerPicture::Failed(message.to_owned().into());
        self.settle_lightbox(window, cx);
    }

    /// Asks for the original file of the picture in view to open in Viewer.
    fn open_lightbox_original(&mut self, cx: &mut Context<Self>) {
        let Some(lever) = self.model.read(cx).agent_tx.clone() else {
            return;
        };
        let Some(lightbox) = self.quotes.lightbox.as_mut() else {
            return;
        };
        if !lightbox.original || matches!(lightbox.launch, agent::types::ImageLaunch::Opening(_)) {
            return;
        }
        let Some(LightboxSource::Viewed { thread, image }) = lightbox.item() else {
            return;
        };
        let started = std::time::Instant::now();
        lever.dispatch(agent::types::AgentCommand::OpenViewedImage {
            request: ViewedImageRequest {
                thread: thread.clone(),
                id: image.id.clone(),
            },
            started,
        });
        lightbox.launch = agent::types::ImageLaunch::Opening(started);
        lightbox.notice = None;
        cx.notify();
    }

    pub(crate) fn deliver_viewed_launch(
        &mut self,
        started: std::time::Instant,
        status: GeneratedImageLaunchStatus,
        cx: &mut Context<Self>,
    ) {
        if let Some(lightbox) = self.quotes.lightbox.as_mut()
            && lightbox.launch == agent::types::ImageLaunch::Opening(started)
        {
            lightbox.launch = status.into();
            if lightbox.launch != agent::types::ImageLaunch::Ready {
                lightbox.notice = None;
            }
            cx.notify();
        }
    }

    /// Ends the full-size view. Returns what it was, when there was one.
    fn take_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<LightboxState> {
        let mut lightbox = self.quotes.lightbox.take()?;
        if let Some(image) = lightbox.image.take() {
            cx.drop_image(image, Some(window));
        }
        cx.notify();
        Some(lightbox)
    }

    pub(crate) fn close_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lightbox) = self.take_lightbox(window, cx) else {
            return;
        };
        if let Some(opener) = lightbox.opener.filter(|opener| opener.is_rendered(window)) {
            window.focus(&opener, cx);
        } else if self.quote_editing_id().is_some() {
            self.quotes.card.focus_comment(window, cx);
        } else if !self.model.read(cx).agent.state().list_view() {
            window.focus(&self.input.focus_handle(cx), cx);
        }
    }

    /// Why the message box in view takes no picture at all.
    fn pictures_refused_here(&self, cx: &App) -> Option<SharedString> {
        self.model.read(cx).agent.pictures_refused_in_view().map(Into::into)
    }

    /// Why the picture in front cannot be quoted in the message box in view.
    fn lightbox_quote_refusal(&self, cx: &App) -> Option<SharedString> {
        self.pictures_refused_here(cx)
            .or_else(|| self.lightbox()?.quote_refusal())
    }

    /// Stages the picture in front as a quote and goes to the message box,
    /// where the person can comment on it. A message that holds as many
    /// images as it may stays as it is, and the view says so.
    fn quote_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lightbox_quote_refusal(cx).is_some() {
            return;
        }
        let Some(lightbox) = self.quotes.lightbox.as_mut() else {
            return;
        };
        let (Some(name), Some(Ok(picture))) = (lightbox.item().map(LightboxSource::title), &lightbox.sendable) else {
            return;
        };
        if let Some(notice) = self.model.read(cx).agent.image_limit_notice_in_view(&name) {
            lightbox.notice = Some(notice.into());
            cx.notify();
            return;
        }
        let quote = QuoteInput {
            source: Some(agent::QuoteSource {
                title: Some(name),
                ..Default::default()
            }),
            images: vec![picture.clone()],
            ..QuoteInput::default()
        };
        self.take_lightbox(window, cx);
        let comment_kept = self.leave_quote_edit(window, cx);
        self.dispatch_intent(AgentIntent::AddQuote(Box::new(quote)), window, cx);
        if !self.composer_mounted(window, cx) {
            self.action(ThreadAction::CloseSubagent, window, cx);
        }
        if comment_kept {
            self.focus_composer(window, cx);
        } else {
            self.quotes.card.focus_comment(window, cx);
        }
    }

    fn current_display(&self, window: &Window, cx: &App) -> Size<Pixels> {
        let display = crate::ui::display_extent(window, cx);
        let width = drawer_place::display_width_now(self.display_width, display.map(|s| s.width.into()));
        let height = display
            .map(|s| s.height.round())
            .filter(|height| *height >= px(1.))
            .unwrap_or_else(|| window.viewport_size().height);
        size(px(width), height)
    }

    fn room_beside(&self) -> Option<window::RoomBeside> {
        (!self.popped).then(|| window::RoomBeside {
            output: self.output.clone(),
            left: px(self.left),
        })
    }

    pub(super) fn follow_activation(window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let effects = this.model.update(cx, |m, _| m.agent.refresh_guidance());
                this.apply_effects(effects, Some(window), cx);
            }
        })
        .detach();
    }

    fn refit_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let display = self.current_display(window, cx);
        let viewport = window.viewport_size();
        if px(self.display_width) == display.width
            && viewport.height == display.height
            && (self.resize_grab.is_some() || viewport.width == px(self.preferred_width(cx)))
        {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let _ = this.update_in(cx, |this, window, cx| {
                this.display_width = this.current_display(window, cx).width.into();
                this.resize_grab = None;
                this.apply_drawer_place(window, cx);
            });
        })
        .detach();
    }

    fn preferred_width(&self, cx: &App) -> f32 {
        drawer_place::drawer_width(self.display_width, self.model.read(cx).drawer_place.fraction)
    }

    fn apply_drawer_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resize_drawer(self.preferred_width(cx), window, cx);
        let model = self.model.clone();
        cx.defer(move |cx| agent_surface_moved(&model, cx));
    }

    fn resize_drawer(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) {
        let target = size(px(width), self.current_display(window, cx).height);
        if !(target.width >= px(1.) && target.height >= px(1.)) {
            return;
        }
        if window.viewport_size() != target {
            window.resize(target);
        }
        self.left = (self.display_width - width).max(0.);
        cx.notify();
    }

    fn reset_width(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.display_width = self.current_display(window, cx).width.into();
        self.model.update(cx, |m, _| m.drawer_place.fraction = None);
        self.resize_drawer(drawer_place::agent_surface_width(self.display_width), window, cx);
        self.keep_width(cx);
    }

    /// Sets the drawer's width, as near `width` as its display allows.
    pub(crate) fn set_width(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.popped {
            return;
        }
        self.display_width = self.current_display(window, cx).width.into();
        let width = drawer_place::clamp_width(self.display_width, width);
        if (width - f32::from(window.viewport_size().width)).abs() < 0.5 {
            return;
        }
        self.resize_drawer(width, window, cx);
        let fraction = drawer_place::fraction_for(self.display_width, width);
        self.model.update(cx, |m, _| m.drawer_place.fraction = fraction);
    }

    /// The pointer moved while the person holds the drawer's edge: the edge
    /// follows it. A move with the button up ends the hold.
    pub(crate) fn drag_width(
        &mut self,
        x: Pixels,
        pressed: Option<MouseButton>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(grab) = &mut self.resize_grab else {
            return;
        };
        if pressed != Some(MouseButton::Left) {
            self.end_resize(cx);
            return;
        }
        match grab {
            columns::Grab::Drawer { start, width } => {
                let next = drawer_place::dragged_width(*width, (x - *start).into());
                self.set_width(next, window, cx);
            }
            columns::Grab::Column { start, divider, width } => {
                let next = divider.moved((x - *start).into());
                if (*width - next).abs() >= 0.5 {
                    *width = next;
                    cx.notify();
                }
            }
        }
    }

    /// The person let go of the drawer's edge.
    pub(crate) fn end_resize(&mut self, cx: &mut Context<Self>) {
        match self.resize_grab.take() {
            Some(columns::Grab::Drawer { .. }) => self.keep_width(cx),
            Some(columns::Grab::Column { divider, width, .. }) => {
                if (width - divider.width).abs() >= 0.5 {
                    self.keep_column(divider.column, Some(width), cx);
                }
            }
            None => return,
        }
        cx.notify();
    }

    fn cancel_column_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if !matches!(self.resize_grab, Some(columns::Grab::Column { .. })) {
            return false;
        }
        self.resize_grab = None;
        cx.notify();
        true
    }

    fn keep_column(&self, column: columns::Column, width: Option<f32>, cx: &mut Context<Self>) {
        self.model.update(cx, |m, _| {
            let mut saved = m.drawer_columns;
            column.set(&mut saved, width);
            if saved != m.drawer_columns {
                m.drawer_columns = saved;
                m.drawer_place_keeper.keep_columns(saved);
            }
        });
        cx.notify();
    }

    /// Keeps the width the drawer has now, for the next summon.
    pub(crate) fn keep_width(&self, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        log::info!(
            "SHELL agent-surface width={} display={} fraction={:?}",
            (self.display_width - self.left).round(),
            self.display_width,
            m.drawer_place.fraction
        );
        m.drawer_place_keeper.keep(m.drawer_place);
        let model = self.model.clone();
        cx.defer(move |cx| agent_surface_moved(&model, cx));
    }

    /// Moves the surface between the drawer and a window of its own. What it
    /// shows stays: the thread, and what the message box holds.
    pub(crate) fn move_to(&mut self, popped: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to_with_persist(popped, true, window, cx);
    }

    /// Moves the surface between the drawer and a window of its own, persisting
    /// the change to `drawer.json` only when initiated locally (not when
    /// mirroring a change already saved by Lever Settings).
    fn move_to_with_persist(&mut self, popped: bool, persist: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Do not recreate the surface while the project form is open, which would discard typed input.
        if self.popped == popped || self.model.read(cx).agent.project_form_open() {
            return;
        }
        let model = self.model.clone();
        let display = window.display(cx).map(|display| display.id());
        let output = model
            .read(cx)
            .snapshot
            .clients
            .iter()
            .find(|client| self.popped && client.class == agent::WINDOW_APP_ID && !client.output.is_empty())
            .map_or(&self.output, |client| &client.output);
        let summon = compositor::Summon {
            output: output.clone(),
            width: self.current_display(window, cx).width.into(),
            keyboard: false,
        };
        self.suspend_quote(window, cx);
        self.put_away(window, cx);
        // Wait 40ms after closing the old surface so the compositor finishes tearing it down first.
        cx.defer(move |cx| {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(40)).await;
                cx.update(|cx| {
                    model.update(cx, |m, _| {
                        m.drawer_place.popped = popped;
                        if persist {
                            m.drawer_place_keeper.keep(m.drawer_place);
                        }
                    });
                    if model.read(cx).agent_window.is_none() {
                        show_agent_surface(&model, &summon, display, cx);
                    }
                    cx.refresh_windows();
                });
            })
            .detach();
        });
    }

    /// Tears down the surface's tracked state and cached images before its
    /// GPUI window closes.
    pub(crate) fn prepare_put_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_workspace_previews(Some(window), cx);
        self.clear_private_inputs(cx);
        self.put_away_quote(window, cx);
        self.remember_place(Some(window), cx);
        self.remember_list(Some(window), cx);
        log::info!("SHELL agent-surface up=false");
        self.take_lightbox(window, cx);
        for image in self.quotes.previews.borrow_mut().take_all() {
            cx.drop_image(image, Some(window));
        }
        let effects = self.model.update(cx, |m, _| {
            if m.agent_window == Some(window.window_handle()) {
                m.drawer_pointer_on_close = (!self.popped).then(|| (self.output.clone(), window.mouse_position()));
                m.agent_window = None;
            }
            m.agent.handle_intent(AgentIntent::DrawerClosed)
        });
        self.apply_effects(effects, Some(window), cx);
    }

    /// Puts the surface away. The keyboard goes back to the window that had
    /// it, if the surface holds it. A working turn keeps going behind it.
    pub(crate) fn put_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keep = !self.popped && self.model.read(cx).agent_window == Some(window.window_handle());
        self.prepare_put_away(window, cx);
        if keep {
            window.set_input_region(None);
            window::keep_layer(&self.model, self.output.clone(), window, cx);
        } else {
            window.remove_window();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::window::process_agent_event_slot;
    use super::{
        Gesture, gesture_does, mark_shows_yolo, project_sources, should_answer_with_alt_digit,
        should_take_composer_enter,
    };

    #[test]
    fn the_mark_shows_yolo_mode_only_over_a_fullscreen_window() {
        assert!(mark_shows_yolo(true, true));
        assert!(
            !mark_shows_yolo(true, false),
            "the bar's shield shows it outside fullscreen"
        );
        assert!(!mark_shows_yolo(false, true));
        assert!(!mark_shows_yolo(false, false));
    }

    #[test]
    fn the_project_popup_lists_its_ways_and_narrows_them_by_what_is_typed() {
        let keys = |query: &str| -> Vec<&str> { project_sources(query).into_iter().map(|s| s.0).collect() };
        assert_eq!(keys(""), ["new", "folder"]);
        assert_eq!(keys("  LOCAL "), ["folder"]);
        assert_eq!(keys("name"), ["new"]);
        assert_eq!(keys("folder"), ["new", "folder"]);
        assert!(keys("git").is_empty());
    }
    use crate::agent::slash::{self, MenuKind};
    use crate::agent::{
        AgentState,
        controller::{
            browse_start_path, display_folder_path, join_project_place, list_for_key, reconcile_draft_on_sent,
            should_reset_offer_on_menu_close, validate_project_form,
        },
        types::{ModeInfo, ModelInfo},
    };
    use gpui::Modifiers;
    use std::collections::HashMap;

    #[test]
    fn external_window_close_reconciles_drawer_before_lever_status_event() {
        use crate::agent::{
            AgentController, AgentEffect, AgentEvent, AgentIntent, ThreadAction,
            types::{AgentCommand, CommandInfo, StatusInfo},
        };

        let status = |free_hosted_models: bool| StatusInfo {
            lever_version: "0.2.0".into(),
            harness_started: true,
            harnesses: vec!["opencode".into()],
            harness_ids: vec!["opencode".into()],
            sign_in: Default::default(),
            free_hosted_models,
            models_chosen: true,
            default_mode: Some("ask-first".into()),
            new_thread: Default::default(),
            last_pick: Default::default(),
            settings_error: None,
        };

        let mut live_ctrl = AgentController::new(true);
        let _ = live_ctrl.handle_event(AgentEvent::Connected {
            status: status(true),
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        });
        let mut live_slot = Some(1usize);
        let _ = live_ctrl.handle_intent(AgentIntent::DrawerOpened);
        let _ = live_ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
        let _ = live_ctrl.handle_event(AgentEvent::Commands {
            thread: None,
            instance: None,
            commands: vec![CommandInfo {
                kind: Default::default(),
                name: "review".into(),
                description: "Review changes".into(),
                hint: None,
            }],
            known: true,
        });
        let _ = live_ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
        let (closed_externally, live_effects) = process_agent_event_slot(
            &mut live_slot,
            &mut live_ctrl,
            |_| true,
            AgentEvent::Status(status(false)),
        );
        assert!(!closed_externally);
        assert_eq!(live_slot, Some(1));
        assert!(live_ctrl.drawer_up());
        assert!(live_effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendLeverCommand(AgentCommand::FetchCommands { thread: None, .. })
        )));

        let mut dead_ctrl = AgentController::new(true);
        let _ = dead_ctrl.handle_event(AgentEvent::Connected {
            status: status(true),
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        });
        let mut dead_slot = Some(2usize);
        let _ = dead_ctrl.handle_intent(AgentIntent::DrawerOpened);
        let _ = dead_ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
        let _ = dead_ctrl.handle_event(AgentEvent::Commands {
            thread: None,
            instance: None,
            commands: vec![CommandInfo {
                kind: Default::default(),
                name: "review".into(),
                description: "Review changes".into(),
                hint: None,
            }],
            known: true,
        });
        let _ = dead_ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
        assert!(dead_ctrl.drawer_up());
        assert!(dead_ctrl.menu().is_some());

        let (closed_externally, dead_effects) = process_agent_event_slot(
            &mut dead_slot,
            &mut dead_ctrl,
            |_| false,
            AgentEvent::Status(status(false)),
        );
        assert!(closed_externally);
        assert_eq!(dead_slot, None);
        assert!(!dead_ctrl.drawer_up());
        assert!(dead_ctrl.menu().is_none());
        assert!(dead_effects.contains(&AgentEffect::SyncMarkOverlay));
        assert!(dead_effects.contains(&AgentEffect::AgentKeyboard(false)));
        assert!(!dead_effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendLeverCommand(AgentCommand::FetchCommands { .. } | AgentCommand::FetchModes { .. })
        )));
    }

    #[test]
    fn classify_effect_routes_shell_and_view_effects_exhaustively() {
        use super::effects::{RoutedEffect, ShellEffect, ViewEffect, classify_effect};
        use crate::agent::{AgentEffect, FocusTarget, Mark, types::AgentCommand};

        assert!(matches!(
            classify_effect(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus)),
            RoutedEffect::Shell(b) if *b == ShellEffect::SendLeverCommand(AgentCommand::RefreshStatus)
        ));
        assert!(matches!(
            classify_effect(AgentEffect::LogRequestAnswer("once".into())),
            RoutedEffect::Shell(b) if matches!(*b, ShellEffect::LogRequestAnswer(ref a) if a == "once")
        ));
        assert!(matches!(
            classify_effect(AgentEffect::LogMarkChange {
                prev: Mark::Idle,
                next: Mark::Working,
            }),
            RoutedEffect::Shell(b) if matches!(*b, ShellEffect::LogMarkChange { .. })
        ));
        assert!(matches!(
            classify_effect(AgentEffect::Root(crate::agent::RootOp::AskYoloMode(
                crate::agent::YoloDuration::OneHour
            ))),
            RoutedEffect::Shell(b) if *b == ShellEffect::Root(crate::agent::RootOp::AskYoloMode(
                crate::agent::YoloDuration::OneHour
            ))
        ));
        assert!(matches!(
            classify_effect(AgentEffect::Focus(FocusTarget::Composer)),
            RoutedEffect::View(ViewEffect::Focus(FocusTarget::Composer))
        ));
        assert!(matches!(
            classify_effect(AgentEffect::ScrollToBottom),
            RoutedEffect::View(ViewEffect::ScrollToBottom)
        ));
        assert!(matches!(
            classify_effect(AgentEffect::ScrollToBottomIfNearBottom),
            RoutedEffect::View(ViewEffect::ScrollToBottomIfNearBottom)
        ));
        assert!(matches!(
            classify_effect(AgentEffect::SyncComposerMenu {
                list_open: true,
                list_arrows: true,
                rail_open: false,
            }),
            RoutedEffect::View(ViewEffect::SyncComposerMenu {
                list_open: true,
                list_arrows: true,
                rail_open: false,
            })
        ));
    }

    #[test]
    fn the_summon_gesture_shows_the_agents_surface_returns_the_keyboard_or_puts_it_away() {
        assert_eq!(gesture_does(false, false), Gesture::Show);
        assert_eq!(gesture_does(true, false), Gesture::TakeKeyboard);
        assert_eq!(gesture_does(true, true), Gesture::PutAway);
        assert_eq!(gesture_does(false, true), Gesture::Show);
    }

    #[test]
    fn held_enter_and_modified_enter_are_ignored_in_composer() {
        let plain = Modifiers::default();
        assert!(should_take_composer_enter(false, &plain, true));
        assert!(!should_take_composer_enter(true, &plain, true));
        assert!(!should_take_composer_enter(false, &plain, false));
        assert!(!should_take_composer_enter(false, &Modifiers::shift(), true));
        assert!(!should_take_composer_enter(false, &Modifiers::control(), true));
        assert!(!should_take_composer_enter(false, &Modifiers::alt(), true));
    }

    #[test]
    fn alt_digit_is_ignored_when_held_or_away_from_thread() {
        assert!(should_answer_with_alt_digit(false, false, false));
        assert!(!should_answer_with_alt_digit(true, false, false));
        assert!(!should_answer_with_alt_digit(false, true, false));
        assert!(!should_answer_with_alt_digit(false, false, true));
    }

    #[test]
    fn list_for_key_changes_when_async_choices_arrive() {
        let mut state = AgentState::new(true);
        state.set_connected_for_test(true);
        state.set_list_view_for_test(false);
        state.set_thread_for_test(Some("t-1".into()));
        state.set_mode_for_test(Some("plan".into()));
        let loading = slash::menu("/mode ", &state, None).unwrap();
        assert!(loading.items.is_empty());

        state.set_offer_known_for_test(true);
        state.set_modes_for_test(
            ["ask-first", "full-access", "plan"]
                .map(|id| ModeInfo {
                    id: id.into(),
                    name: String::new(),
                })
                .to_vec(),
        );
        let loaded = slash::menu("/mode ", &state, None).unwrap();
        assert_eq!(loaded.start(), 2);
        assert_ne!(list_for_key(&loading, "/mode "), list_for_key(&loaded, "/mode "));
    }

    #[test]
    fn reconcile_draft_on_sent_preserves_post_send_edits_whether_open_or_closed() {
        let mut drafts = HashMap::from([(String::new(), "hello".to_string())]);
        let next = reconcile_draft_on_sent(&mut drafts, "", "t-1", "hello", Some("hello"));
        assert_eq!(next.as_deref(), Some(""));
        assert!(!drafts.contains_key(""));
        assert!(!drafts.contains_key("t-1"));

        let mut drafts = HashMap::from([(String::new(), "hello next".to_string())]);
        let next = reconcile_draft_on_sent(&mut drafts, "", "t-1", "hello", Some("hello next"));
        assert_eq!(next.as_deref(), Some("next"));
        assert_eq!(drafts.get("t-1").map(String::as_str), Some("next"));

        let mut drafts = HashMap::from([("t-1".to_string(), "replacement".to_string())]);
        let next = reconcile_draft_on_sent(&mut drafts, "t-1", "t-1", "hello", Some("replacement"));
        assert_eq!(next, None);
        assert_eq!(drafts.get("t-1").map(String::as_str), Some("replacement"));

        let mut drafts = HashMap::from([(String::new(), "hello".to_string())]);
        reconcile_draft_on_sent(&mut drafts, "", "t-2", "hello", None);
        assert!(drafts.is_empty());

        let mut drafts = HashMap::from([(String::new(), "rewritten before ack".to_string())]);
        reconcile_draft_on_sent(&mut drafts, "", "t-2", "hello", None);
        assert!(!drafts.contains_key(""));
        assert_eq!(drafts.get("t-2").map(String::as_str), Some("rewritten before ack"));
    }

    #[test]
    fn closing_effort_menu_resets_offer_guard_after_failed_model_lookup() {
        let mut state = AgentState::new(true);
        state.set_modes_error_for_test(Some("Models and modes are not available right now.".into()));
        assert!(should_reset_offer_on_menu_close(Some(MenuKind::Efforts), &state));
        assert!(should_reset_offer_on_menu_close(Some(MenuKind::Models), &state));
        assert!(!should_reset_offer_on_menu_close(Some(MenuKind::Commands), &state));

        state.set_modes_error_for_test(None);
        state.push_model_for_test(ModelInfo {
            auto_unavailable: false,
            id: "acme/small".into(),
            name: "Small".into(),
            provider: Some("acme".into()),
            provider_name: Some("Acme".into()),
            starred: false,
            added: false,
            switches: Default::default(),
        });
        state.push_mode_for_test(ModeInfo {
            id: "ask-first".into(),
            name: "Ask first".into(),
        });
        assert!(!should_reset_offer_on_menu_close(Some(MenuKind::Efforts), &state));
        assert!(should_reset_offer_on_menu_close(Some(MenuKind::Models), &state));
    }

    #[test]
    fn make_project_form_offers_projects_folder_and_allows_custom_folder() {
        assert_eq!(join_project_place("~/Projects", ""), "~/Projects");
        assert_eq!(join_project_place("~/Projects", "  notes "), "~/Projects/notes");
        assert_eq!(join_project_place("~/Code", "notes"), "~/Code/notes");
        assert_eq!(join_project_place("~/Code/", ""), "~/Code");
        assert_eq!(join_project_place("~/notes ", "my-app"), "~/notes /my-app");
        assert_eq!(join_project_place("~/notes ", ""), "~/notes ");
        assert_eq!(join_project_place(" ~ ", "Book"), "~/Book");
        assert_eq!(browse_start_path("  ~/notes "), Some("~/notes ".into()));
        assert_eq!(browse_start_path("   "), None);
        assert_eq!(
            display_folder_path("/home/crowbar/Projects/notes", Some("/home/crowbar")),
            "~/Projects/notes"
        );
        assert_eq!(display_folder_path("/home/crowbar", Some("/home/crowbar")), "~");

        assert_eq!(
            validate_project_form("notes", "~/Projects/notes", Some("~/Projects")),
            Ok((Some("notes".into()), None, None))
        );
        assert!(validate_project_form("", "~/Projects", Some("~/Projects")).is_err());
        assert!(validate_project_form("a/b", "~/Projects/a/b", Some("~/Projects")).is_err());
        assert!(validate_project_form("bad\nname", "~/Projects/bad", Some("~/Projects")).is_err());

        assert!(validate_project_form("", "~/Code", Some("~/Code")).is_err());
        assert!(validate_project_form("", "~", Some("~")).is_err());
        assert_eq!(
            validate_project_form("notes", "~/Code/notes", Some("~/Code")),
            Ok((Some("notes".into()), Some("~/Code".into()), None))
        );

        assert_eq!(
            validate_project_form("notes", "~/Code/notes", None),
            Ok((None, None, Some("~/Code/notes".into())))
        );
        assert_eq!(
            validate_project_form("notes", "~/notes ", None),
            Ok((None, None, Some("~/notes ".into())))
        );
        assert_eq!(
            validate_project_form("my-app", "~/notes /my-app", Some("~/notes ")),
            Ok((Some("my-app".into()), Some("~/notes ".into()), None))
        );
        assert_eq!(
            validate_project_form("", "/home/crowbar/ExistingWork", None),
            Ok((None, None, Some("/home/crowbar/ExistingWork".into())))
        );
        assert!(validate_project_form("", "relative/path", None).is_err());

        assert_eq!(
            display_folder_path("/home/shared/team/app", None),
            "/home/shared/team/app"
        );
        assert_eq!(
            display_folder_path("/home/shared/team/app", Some("/home/person")),
            "/home/shared/team/app"
        );
    }

    #[test]
    fn the_primary_drawer_button_uses_on_accent_ink_for_focus_in_every_theme() {
        for theme in crowbar_theme::builtin_themes() {
            let p = crate::theme::Palette::from_colors(&theme.colors);
            let primary = super::render::button_colors(p, true);
            assert_eq!(primary.focus_border, p.on_accent, "{}", theme.id);
        }
    }

    #[test]
    fn primary_drawer_button_keeps_accent_fill_when_focused_or_hovered() {
        let p = crate::theme::Palette::default();
        let primary = super::render::button_colors(p, true);
        assert_eq!(primary.bg, Some(p.accent));
        assert_eq!(primary.text, p.on_accent);
        assert_eq!(primary.focus_bg, Some(p.accent));
        assert_ne!(primary.focus_bg, Some(p.surface));
        assert_eq!(primary.hover_bg, None);

        let secondary = super::render::button_colors(p, false);
        assert_eq!(secondary.text, p.text);
        assert_eq!(secondary.border, None);
        assert_eq!(secondary.focus_border, p.focus);
        assert_eq!(secondary.focus_bg, Some(p.surface));
        assert_eq!(secondary.hover_bg, Some(p.surface));
    }

    #[test]
    fn resumed_epoch_is_only_locked_on_background_threads() {
        let non_test = include_str!("effects.rs");
        let bytes = non_test.as_bytes();
        let mut i = 0usize;
        let mut depth = 0usize;
        let mut pending_worker = false;
        let mut worker_depths: Vec<usize> = Vec::new();
        let mut lock_sites = 0usize;

        while i < bytes.len() {
            if non_test[i..].starts_with("//") {
                if let Some(nl) = non_test[i..].find('\n') {
                    i += nl + 1;
                } else {
                    break;
                }
                continue;
            }
            if bytes[i] == b'"' {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            if non_test[i..].starts_with("enqueue_share_work(") || non_test[i..].starts_with("thread::spawn(") {
                pending_worker = true;
            } else if non_test[i..].starts_with("RESUMED_EPOCH") {
                let prev = i
                    .checked_sub(1)
                    .is_some_and(|p| bytes[p].is_ascii_alphanumeric() || bytes[p] == b'_');
                let next = bytes
                    .get(i + "RESUMED_EPOCH".len())
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
                if !prev && !next {
                    let is_decl = non_test[..i].trim_end().ends_with("static");
                    if !is_decl {
                        assert!(
                            !worker_depths.is_empty(),
                            "RESUMED_EPOCH accessed outside enqueue_share_work / thread::spawn at byte {i}"
                        );
                        lock_sites += 1;
                    }
                }
                i += "RESUMED_EPOCH".len();
                continue;
            }
            match bytes[i] {
                b'{' => {
                    depth += 1;
                    if pending_worker {
                        worker_depths.push(depth);
                        pending_worker = false;
                    }
                }
                b'}' => {
                    if worker_depths.last().copied() == Some(depth) {
                        worker_depths.pop();
                    }
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
            i += 1;
        }
        assert!(
            lock_sites >= 2,
            "expected at least two RESUMED_EPOCH worker sites, found {lock_sites}"
        );
    }
}
