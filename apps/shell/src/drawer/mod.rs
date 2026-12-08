// SPDX-License-Identifier: MIT
//! The Agent's surface (ADR 0035): GPUI drawer view driven by
//! `agent::AgentController` (with zero Lever IPC or `Model`/entity mutations
//! during `Render::render`), plus the shell-side effect executor, summon
//! gesture handler, and control-socket bounds tracker.

mod code;
#[cfg(feature = "gallery")]
pub mod gallery;
mod place;
mod render;
mod rows;
mod style;
mod thread_list;

pub use place::{DrawerPlace, Keeper as PlaceKeeper, WINDOW_APP_ID};

pub(crate) fn mix_color(a: u32, b: u32, t: f32) -> u32 {
    style::mix(a, b, t)
}

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

/// Monotonic generation bumped synchronously on the UI thread whenever the
/// person triggers a global stop (mark Stop or `Super+Escape`), so any
/// earlier queued `SendWithShare` / `ResumeAndSend` still waiting on the share
/// worker cannot undo the stop by calling `resume_agent` or dispatching `send`.
static STOP_EPOCH: AtomicU64 = AtomicU64::new(0);

/// The `STOP_EPOCH` the share worker last gave the Agent its hands back under.
/// A resume checks the epoch and calls `resume_agent` holding this lock; the
/// immediate stop calls `stop_agent` holding it too, unless a resume for a
/// message sent after its Stop has already begun. So a resume from before a
/// Stop never lands after it, and a Stop never lands after the person's next
/// message gave the hands back.
static RESUMED_EPOCH: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

use crate::{
    agent::{self, AgentEffect, AgentIntent, FocusTarget, ThreadAction, fullscreen_mark_overlay_output},
    chrome,
    composer::Composer,
    compositor,
    ui::{Model, close_active_popover, layer, layer_with_margin},
};

pub const AGENT_HEADER_HEIGHT: f32 = 52.;
/// How wide the floating mark over a fullscreen window may grow: YOLO mode's
/// state, the mark, and its Stop.
const MARK_OVERLAY_WIDTH: f32 = 248.;

/// What the summon gesture, Super+Space, does (ADR 0035).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// Bring the surface up, with the keyboard.
    Show,
    /// The surface is up and the keyboard elsewhere: bring it back.
    TakeKeyboard,
    /// The keyboard is in the surface: put it away, and give the keyboard
    /// back to the window that had it.
    PutAway,
}

pub fn gesture_does(up: bool, keyboard_in_surface: bool) -> Gesture {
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
}

/// The ways a thread becomes a project, as the popup lists them: a key, an
/// icon, a name, and what it does.
pub(crate) const PROJECT_SOURCES: [(&str, &str, &str, &str); 2] = [
    (
        "new",
        "folder-plus",
        "New project",
        "Start a folder in ~/Projects from a name",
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

/// The controls the drawer lays out in one frame, gathered as it prepaints
/// so the control socket can say where each is.
#[derive(Default)]
pub(crate) struct ControlFrame {
    pub(crate) controls: Vec<(String, Bounds<Pixels>, bool)>,
    pub(crate) thread_area: Option<Bounds<Pixels>>,
}

/// An empty element over its parent that records the parent's bounds under
/// `id` as the drawer prepaints.
pub(crate) fn tracked(frame: &Rc<RefCell<ControlFrame>>, id: String, in_thread: bool) -> impl IntoElement {
    let frame = frame.clone();
    canvas(
        move |bounds, _, _| frame.borrow_mut().controls.push((id, bounds, in_thread)),
        |_, _, _, _| {},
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
    let inside = |b: &Bounds<Pixels>, area: &Bounds<Pixels>| {
        let (top, bottom): (f32, f32) = (b.top().into(), b.bottom().into());
        let (area_top, area_bottom): (f32, f32) = (area.top().into(), area.bottom().into());
        top >= area_top - 0.5 && bottom <= area_bottom + 0.5
    };
    frame
        .controls
        .iter()
        .filter(|(_, b, in_thread)| !in_thread || frame.thread_area.as_ref().is_some_and(|area| inside(b, area)))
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

/// Keeps the `crowbar-shell`-only control-socket snapshot of the drawer and
/// mark up to date.
pub fn sync_agent_view(model: &Entity<Model>, cx: &App) {
    let m = model.read(cx);
    if let Ok(mut view) = m.agent_view.lock() {
        view.drawer_up = m.agent_window.is_some();
        view.popped_out = view.drawer_up && m.drawer_place.popped;
        view.mark_overlay = m.mark_overlay.is_some();
        view.mark_overlay_output = m.mark_overlay.as_ref().map(|(_, out)| out.clone());
        view.state = m.agent.state().clone();
        if !view.state.mark_shows_stop() {
            view.mark_stop = None;
        }
        if !view.state.yolo_mode {
            view.mark_yolo = None;
        }
        if !view.drawer_up {
            view.controls.clear();
            view.drawer_output = None;
            view.popped_out = false;
            view.list = None;
            view.draft.clear();
        }
    }
}

/// Stops the Agent's hands across every window and interrupts every active turn
/// when the person clicks the Stop control beside the mark.
pub fn stop_all_from_mark(model: &Entity<Model>, cx: &mut App) {
    log::info!("SHELL agent-mark stop=true");
    let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::StopAllFromMark));
    if apply_effects_from_app(model, effects, cx) {
        cx.refresh_windows();
    }
}

/// Turns YOLO mode off when the person clicks the YOLO state on the mark,
/// in the bar or over a fullscreen window.
pub fn yolo_off_from_mark(model: &Entity<Model>, cx: &mut App) {
    log::info!("SHELL agent-mark yolo-off=true");
    let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::SwitchYoloMode(false)));
    if apply_effects_from_app(model, effects, cx) {
        cx.refresh_windows();
    }
}

/// Opens, moves, or removes the floating fullscreen mark overlay to match
/// whether a fullscreen window is covering the bar while the mark is active.
pub fn sync_mark_overlay(model: &Entity<Model>, cx: &mut App) -> bool {
    let (want_output, existing_output, mark) = {
        let m = model.read(cx);
        // A popped-out window does not cover a fullscreen window like the drawer, so keep showing the mark.
        let drawer_shows = m.agent_window.is_some() && !m.drawer_place.popped;
        let effective_mark = if m.agent.state().take_highlight && m.agent.state().mark == agent::Mark::Idle {
            agent::Mark::Looking
        } else {
            m.agent.state().mark
        };
        let want =
            fullscreen_mark_overlay_output(effective_mark, m.agent.state().root_sign(), &m.snapshot, drawer_shows);
        let existing = m.mark_overlay.as_ref().map(|(_, out)| out.clone());
        (want, existing, effective_mark)
    };
    let mut overlay_changed = false;
    if want_output != existing_output {
        if let Some((w, _)) = model.update(cx, |m, _| m.mark_overlay.take()) {
            log::info!("SHELL agent-mark overlay=false state={}", mark.label());
            let _ = w.update(cx, |_, w, _| w.remove_window());
            overlay_changed = true;
        }
        if let Some(target_output) = want_output {
            let overlay_model = model.clone();
            match cx.open_window(
                layer_with_margin(
                    "mark",
                    Layer::Overlay,
                    Anchor::TOP | Anchor::RIGHT,
                    MARK_OVERLAY_WIDTH,
                    28.,
                    Some(-1.),
                    Some((px(8.), px(12.), px(0.), px(0.))),
                    KeyboardInteractivity::None,
                ),
                move |_, cx| cx.new(|_| chrome::MarkOverlay { model: overlay_model }),
            ) {
                Ok(w) => {
                    log::info!(
                        "SHELL agent-mark overlay=true output={} state={}",
                        target_output,
                        mark.label()
                    );
                    model.update(cx, |m, _| m.mark_overlay = Some((w, target_output)));
                    overlay_changed = true;
                }
                Err(e) => log::error!("Opening the Agent mark overlay: {e}"),
            }
        }
    }
    sync_agent_view(model, cx);
    overlay_changed
}

#[derive(Debug, PartialEq, Eq)]
enum ShellEffect {
    SendLeverCommand(agent::types::AgentCommand),
    GrantShare(agent::ShareGrant),
    RevokeShare {
        thread: String,
        kind: Option<String>,
        target: Option<String>,
        token: Option<String>,
    },
    BindShare {
        from: String,
        thread: String,
    },
    SendWithShare {
        grants: Vec<agent::ShareGrant>,
        command: agent::types::AgentCommand,
    },
    ResumeAndSend {
        grants: Vec<agent::ShareGrant>,
        command: agent::types::AgentCommand,
    },
    StopAgentHands,
    Root(agent::RootOp),
    AnswerShareWithGrant {
        grant: Option<agent::ShareGrant>,
        thread: String,
        request: String,
        answer: String,
    },
    LaunchSignIn,
    LaunchSettings {
        page: Option<String>,
    },
    Copy(String),
    AgentKeyboard(bool),
    SyncMarkOverlay,
    SyncAgentView,
    LogMarkChange {
        prev: agent::Mark,
        next: agent::Mark,
    },
    LogRequestAnswer(String),
    NotifyMarkOverlay,
    RefreshWindows,
}

#[derive(Debug, PartialEq, Eq)]
enum ViewEffect {
    SetComposerText(String),
    SetComposerPlaceholder(String),
    SetProjectNameText(String),
    SetProjectFolderText(String),
    SyncComposerMenu { list_open: bool, rail_open: bool },
    Focus(FocusTarget),
    ProjectFormOpened,
    ScrollToBottom,
    ScrollToBottomIfNearBottom,
    ResetScroll,
    NotifyDrawer,
}

#[derive(Debug, PartialEq, Eq)]
enum RoutedEffect {
    Shell(Box<ShellEffect>),
    View(ViewEffect),
}

/// Exhaustively routes every `AgentEffect` to either the shell runtime or the
/// `AgentSurface` view so adding a new effect is a compile error if unhandled.
fn classify_effect(effect: AgentEffect) -> RoutedEffect {
    match effect {
        AgentEffect::SendLeverCommand(cmd) => RoutedEffect::Shell(Box::new(ShellEffect::SendLeverCommand(cmd))),
        AgentEffect::GrantShare(grant) => RoutedEffect::Shell(Box::new(ShellEffect::GrantShare(grant))),
        AgentEffect::RevokeShare {
            thread,
            kind,
            target,
            token,
        } => RoutedEffect::Shell(Box::new(ShellEffect::RevokeShare {
            thread,
            kind,
            target,
            token,
        })),
        AgentEffect::BindShare { from, thread } => {
            RoutedEffect::Shell(Box::new(ShellEffect::BindShare { from, thread }))
        }
        AgentEffect::SendWithShare { grants, command } => {
            RoutedEffect::Shell(Box::new(ShellEffect::SendWithShare { grants, command }))
        }
        AgentEffect::ResumeAndSend { grants, command } => {
            RoutedEffect::Shell(Box::new(ShellEffect::ResumeAndSend { grants, command }))
        }
        AgentEffect::StopAgentHands => RoutedEffect::Shell(Box::new(ShellEffect::StopAgentHands)),
        AgentEffect::Root(op) => RoutedEffect::Shell(Box::new(ShellEffect::Root(op))),
        AgentEffect::AnswerShareWithGrant {
            grant,
            thread,
            request,
            answer,
        } => RoutedEffect::Shell(Box::new(ShellEffect::AnswerShareWithGrant {
            grant,
            thread,
            request,
            answer,
        })),
        AgentEffect::LaunchSignIn => RoutedEffect::Shell(Box::new(ShellEffect::LaunchSignIn)),
        AgentEffect::LaunchSettings { page } => RoutedEffect::Shell(Box::new(ShellEffect::LaunchSettings { page })),
        AgentEffect::Copy(text) => RoutedEffect::Shell(Box::new(ShellEffect::Copy(text))),
        AgentEffect::AgentKeyboard(to_surface) => RoutedEffect::Shell(Box::new(ShellEffect::AgentKeyboard(to_surface))),
        AgentEffect::SyncMarkOverlay => RoutedEffect::Shell(Box::new(ShellEffect::SyncMarkOverlay)),
        AgentEffect::SyncAgentView => RoutedEffect::Shell(Box::new(ShellEffect::SyncAgentView)),
        AgentEffect::LogMarkChange { prev, next } => {
            RoutedEffect::Shell(Box::new(ShellEffect::LogMarkChange { prev, next }))
        }
        AgentEffect::LogRequestAnswer(answer) => RoutedEffect::Shell(Box::new(ShellEffect::LogRequestAnswer(answer))),
        AgentEffect::NotifyMarkOverlay => RoutedEffect::Shell(Box::new(ShellEffect::NotifyMarkOverlay)),
        AgentEffect::RefreshWindows => RoutedEffect::Shell(Box::new(ShellEffect::RefreshWindows)),
        AgentEffect::SetComposerText(text) => RoutedEffect::View(ViewEffect::SetComposerText(text)),
        AgentEffect::SetComposerPlaceholder(text) => RoutedEffect::View(ViewEffect::SetComposerPlaceholder(text)),
        AgentEffect::SetProjectNameText(text) => RoutedEffect::View(ViewEffect::SetProjectNameText(text)),
        AgentEffect::SetProjectFolderText(text) => RoutedEffect::View(ViewEffect::SetProjectFolderText(text)),
        AgentEffect::SyncComposerMenu { list_open, rail_open } => {
            RoutedEffect::View(ViewEffect::SyncComposerMenu { list_open, rail_open })
        }
        AgentEffect::Focus(target) => RoutedEffect::View(ViewEffect::Focus(target)),
        AgentEffect::ProjectFormOpened => RoutedEffect::View(ViewEffect::ProjectFormOpened),
        AgentEffect::ScrollToBottom => RoutedEffect::View(ViewEffect::ScrollToBottom),
        AgentEffect::ScrollToBottomIfNearBottom => RoutedEffect::View(ViewEffect::ScrollToBottomIfNearBottom),
        AgentEffect::ResetScroll => RoutedEffect::View(ViewEffect::ResetScroll),
        AgentEffect::NotifyDrawer => RoutedEffect::View(ViewEffect::NotifyDrawer),
    }
}

/// Runs every Fulcrum Share mutation (`grant_share`, `revoke_share`,
/// `bind_share`) and Share-coupled Lever dispatch in strict FIFO order on one
/// dedicated worker thread so rapid toggle/send/cancel actions never overtake
/// one another.
fn enqueue_share_work(work: impl FnOnce() + Send + 'static) {
    use std::sync::{OnceLock, mpsc};
    type Task = Box<dyn FnOnce() + Send + 'static>;
    static SHARE_TX: OnceLock<mpsc::Sender<Task>> = OnceLock::new();
    let tx = SHARE_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Task>();
        let _ = std::thread::Builder::new()
            .name("crowbar-share-worker".into())
            .spawn(move || {
                while let Ok(task) = rx.recv() {
                    task();
                }
            });
        tx
    });
    let _ = tx.send(Box::new(work));
}

fn share_kind_noun(kind: &str) -> &'static str {
    match kind {
        "window" | "use_window" => "window",
        "display" | "use_display" => "display",
        _ => "clipboard",
    }
}

fn apply_grants(
    compositor: &compositor::CompositorClient,
    tx: &crate::events::Sender,
    grants: &[agent::ShareGrant],
) -> bool {
    if grants.len() == 1 {
        let grant = &grants[0];
        if let Err(err) = compositor.grant_share(
            &grant.thread,
            &grant.kind,
            grant.target.as_deref(),
            &grant.scope,
            grant.token.as_deref(),
        ) {
            let noun = share_kind_noun(&grant.kind);
            log::warn!("Grant share before send failed ({noun}): {err}");
            let _ = tx.send(crate::events::Event::ShareGrantFailed {
                thread: Some(grant.thread.clone()),
                request: None,
                kind: Some(grant.kind.clone()),
                target: grant.target.clone(),
                message: format!("Could not share {noun}: {err}"),
            });
            return false;
        }
    } else if grants.len() > 1 {
        let thread = grants[0].thread.clone();
        let clipboard = grants.iter().find(|g| g.kind == "clipboard");
        let visual = grants.iter().find(|g| matches!(g.kind.as_str(), "window" | "display"));
        let use_grant = grants
            .iter()
            .find(|g| matches!(g.kind.as_str(), "use_window" | "use_display"));
        if let Err(err) = compositor.grant_shares(
            &thread,
            clipboard.map(|c| c.scope.as_str()),
            clipboard.and_then(|c| c.token.as_deref()),
            visual.map(|v| v.kind.as_str()),
            visual.and_then(|v| v.target.as_deref()),
            visual.map(|v| v.scope.as_str()),
            visual.and_then(|v| v.token.as_deref()),
            use_grant.map(|u| u.kind.as_str()),
            use_grant.and_then(|u| u.target.as_deref()),
            use_grant.map(|u| u.scope.as_str()),
            use_grant.and_then(|u| u.token.as_deref()),
        ) {
            log::warn!("Batch grant shares before send failed: {err}");
            let _ = tx.send(crate::events::Event::ShareGrantFailed {
                thread: Some(thread),
                request: None,
                kind: None,
                target: None,
                message: format!("Could not share with this thread: {err}"),
            });
            return false;
        }
    }
    true
}

const STOPPED_BEFORE_SEND: &str = "The Agent was stopped before this message was sent. Send it again to carry on.";

/// Tells the controller a queued send never reached Lever, so the composer
/// stops waiting and the person can send it again.
fn not_sent(tx: &crate::events::Sender, message: &str) {
    let _ = tx.send(crate::events::Event::SendNotSent(message.to_string()));
}

/// Executes one shell-level (non-drawer-view) effect. Returns `true` when
/// windows should be refreshed.
fn execute_shell_effect(model: &Entity<Model>, effect: ShellEffect, cx: &mut App) -> bool {
    match effect {
        ShellEffect::SendLeverCommand(cmd) => {
            if let Some(tx) = model.read(cx).agent_tx.clone() {
                tx.dispatch(cmd);
            }
            false
        }
        ShellEffect::GrantShare(grant) => {
            let (compositor, tx) = {
                let m = model.read(cx);
                (m.compositor.clone(), m.tx.clone())
            };
            enqueue_share_work(move || {
                if let Err(err) = compositor.grant_share(
                    &grant.thread,
                    &grant.kind,
                    grant.target.as_deref(),
                    &grant.scope,
                    grant.token.as_deref(),
                ) {
                    let noun = share_kind_noun(&grant.kind);
                    log::warn!("Grant share failed ({noun}): {err}");
                    let _ = tx.send(crate::events::Event::ShareGrantFailed {
                        thread: Some(grant.thread),
                        request: None,
                        kind: Some(grant.kind),
                        target: grant.target,
                        message: format!("Could not share {noun}: {err}"),
                    });
                }
            });
            false
        }
        ShellEffect::RevokeShare {
            thread,
            kind,
            target,
            token,
        } => {
            let compositor = model.read(cx).compositor.clone();
            enqueue_share_work(move || {
                if let Err(err) = compositor.revoke_share(&thread, kind.as_deref(), target.as_deref(), token.as_deref())
                {
                    log::warn!("Revoke share failed: {err}");
                }
            });
            false
        }
        ShellEffect::Root(op) => {
            let (compositor, tx) = {
                let m = model.read(cx);
                (m.compositor.clone(), m.tx.clone())
            };
            // Serialize on the share worker so root asks stay ordered behind prior share grants.
            enqueue_share_work(move || {
                let (result, what) = match &op {
                    agent::RootOp::AskYoloMode => (compositor.ask_yolo_mode(), "ask for YOLO mode"),
                    agent::RootOp::YoloModeOff => (compositor.yolo_mode_off(), "turn YOLO mode off"),
                    agent::RootOp::AskRootAllowance(thread) => (
                        compositor.ask_root_allowance(thread),
                        "ask to let this thread act as root",
                    ),
                    agent::RootOp::EndRootAllowance(thread) => (
                        compositor.end_root_allowance(thread),
                        "end this thread's root allowance",
                    ),
                };
                log::info!("SHELL root op={op:?} ok={}", result.is_ok());
                if let Err(err) = result {
                    log::warn!("Could not {what}: {err}");
                    let _ = tx.send(crate::events::Event::RootAskFailed(format!("Could not {what}: {err}")));
                }
            });
            false
        }
        ShellEffect::BindShare { from, thread } => {
            let (compositor, tx) = {
                let m = model.read(cx);
                (m.compositor.clone(), m.tx.clone())
            };
            enqueue_share_work(move || {
                if let Err(err) = compositor.bind_share(&from, &thread) {
                    log::warn!("Bind share failed: {err}; revoking pending share key");
                    let _ = compositor.revoke_share(&from, None, None, None);
                    let _ = tx.send(crate::events::Event::ShareGrantFailed {
                        thread: Some(thread),
                        request: None,
                        kind: None,
                        target: None,
                        message: format!("Could not keep share allowance: {err}"),
                    });
                }
            });
            false
        }
        ShellEffect::SendWithShare { grants, command } => {
            let epoch = STOP_EPOCH.load(Ordering::Acquire);
            let (compositor, agent_tx, tx) = {
                let m = model.read(cx);
                (m.compositor.clone(), m.agent_tx.clone(), m.tx.clone())
            };
            enqueue_share_work(move || {
                if STOP_EPOCH.load(Ordering::Acquire) != epoch {
                    return not_sent(&tx, STOPPED_BEFORE_SEND);
                }
                if !apply_grants(&compositor, &tx, &grants) {
                    return;
                }
                if STOP_EPOCH.load(Ordering::Acquire) != epoch {
                    return not_sent(&tx, STOPPED_BEFORE_SEND);
                }
                if let Some(agent_tx) = agent_tx {
                    agent_tx.dispatch(command);
                }
            });
            false
        }
        ShellEffect::ResumeAndSend { grants, command } => {
            let epoch = STOP_EPOCH.load(Ordering::Acquire);
            let (compositor, agent_tx, tx) = {
                let m = model.read(cx);
                (m.compositor.clone(), m.agent_tx.clone(), m.tx.clone())
            };
            enqueue_share_work(move || {
                if STOP_EPOCH.load(Ordering::Acquire) != epoch {
                    return not_sent(&tx, STOPPED_BEFORE_SEND);
                }
                // Apply share grants before resuming hands so a grant failure leaves hands stopped.
                if !apply_grants(&compositor, &tx, &grants) {
                    return;
                }
                // Abort send if Fulcrum still holds the Agent's hands, or its inputs will be refused.
                let resumed = {
                    let mut resumed_epoch = RESUMED_EPOCH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    if STOP_EPOCH.load(Ordering::Acquire) != epoch {
                        return not_sent(&tx, STOPPED_BEFORE_SEND);
                    }
                    *resumed_epoch = epoch;
                    compositor.resume_agent()
                };
                if let Err(err) = resumed {
                    log::warn!("Resume agent hands before send failed: {err}");
                    return not_sent(&tx, &format!("Could not give the Agent its hands back: {err}"));
                }
                if STOP_EPOCH.load(Ordering::Acquire) != epoch {
                    return not_sent(&tx, STOPPED_BEFORE_SEND);
                }
                if let Some(agent_tx) = agent_tx {
                    agent_tx.dispatch(command);
                }
            });
            false
        }
        ShellEffect::StopAgentHands => {
            let stop_epoch = STOP_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
            let (compositor, agent_tx) = {
                let m = model.read(cx);
                (m.compositor.clone(), m.agent_tx.clone())
            };
            // Stop immediately (not behind slow share work) and again on the worker so queued resumes/sends cannot override it.
            let now = compositor.clone();
            std::thread::spawn(move || {
                let resumed_epoch = RESUMED_EPOCH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if *resumed_epoch < stop_epoch
                    && let Err(err) = now.stop_agent()
                {
                    log::warn!("Stop agent hands failed: {err}");
                }
                drop(resumed_epoch);
            });
            if let Some(agent_tx) = &agent_tx {
                agent_tx.dispatch(agent::types::AgentCommand::StopAll);
            }
            enqueue_share_work(move || {
                if let Err(err) = compositor.stop_agent() {
                    log::warn!("Stop agent hands failed: {err}");
                }
                if let Some(agent_tx) = agent_tx {
                    agent_tx.dispatch(agent::types::AgentCommand::StopAll);
                }
            });
            false
        }
        ShellEffect::AnswerShareWithGrant {
            grant,
            thread,
            request,
            answer,
        } => {
            let (compositor, agent_tx, tx) = {
                let m = model.read(cx);
                (m.compositor.clone(), m.agent_tx.clone(), m.tx.clone())
            };
            enqueue_share_work(move || {
                if let Some(grant) = grant
                    && let Err(err) = compositor.grant_share(
                        &grant.thread,
                        &grant.kind,
                        grant.target.as_deref(),
                        &grant.scope,
                        grant.token.as_deref(),
                    )
                {
                    let noun = share_kind_noun(&grant.kind);
                    log::warn!("Grant share before answering card failed ({noun}): {err}");
                    let _ = tx.send(crate::events::Event::ShareGrantFailed {
                        thread: Some(grant.thread),
                        request: Some(request),
                        kind: Some(grant.kind),
                        target: grant.target,
                        message: format!("Could not share {noun}: {err}"),
                    });
                    return;
                }
                if let Some(agent_tx) = agent_tx {
                    agent_tx.dispatch(agent::types::AgentCommand::AnswerShare {
                        thread,
                        request,
                        answer,
                    });
                }
            });
            false
        }
        ShellEffect::LaunchSignIn => {
            let (launcher, compositor, tx) = {
                let m = model.read(cx);
                (m.launcher_client.clone(), m.compositor.clone(), m.tx.clone())
            };
            launcher.launch_agent_sign_in(compositor, tx);
            false
        }
        ShellEffect::LaunchSettings { page } => {
            let (launcher, compositor, tx) = {
                let m = model.read(cx);
                (m.launcher_client.clone(), m.compositor.clone(), m.tx.clone())
            };
            launcher.launch_lever_settings(page.as_deref(), compositor, tx);
            false
        }
        ShellEffect::Copy(text) => {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            log::info!("SHELL agent-thread copied=true");
            false
        }
        ShellEffect::AgentKeyboard(to_surface) => {
            model.read(cx).compositor.agent_keyboard(to_surface);
            false
        }
        ShellEffect::SyncMarkOverlay => sync_mark_overlay(model, cx),
        ShellEffect::SyncAgentView => {
            sync_agent_view(model, cx);
            false
        }
        ShellEffect::LogMarkChange { prev, next } => {
            log::info!("SHELL agent-mark state={} prev={}", next.label(), prev.label());
            false
        }
        ShellEffect::LogRequestAnswer(answer) => {
            log::info!("SHELL agent-request answer={answer}");
            false
        }
        ShellEffect::NotifyMarkOverlay => {
            if let Some((w, _)) = model.read(cx).mark_overlay {
                let _ = w.update(cx, |_, _, cx| cx.notify());
            }
            false
        }
        ShellEffect::RefreshWindows => true,
    }
}

/// Applies effects emitted outside `AgentSurface` (e.g. from Lever events or
/// summon gestures). Returns `true` when GPUI windows should be refreshed.
pub fn apply_effects_from_app(model: &Entity<Model>, effects: Vec<AgentEffect>, cx: &mut App) -> bool {
    let mut refresh = false;
    for effect in effects {
        match classify_effect(effect) {
            RoutedEffect::View(view_effect) => {
                if let Some(w) = model.read(cx).agent_window {
                    let _ = w.update(cx, |view, w, cx| view.apply_view_effect(view_effect, Some(w), cx));
                }
            }
            RoutedEffect::Shell(shell_effect) => {
                if execute_shell_effect(model, *shell_effect, cx) {
                    refresh = true;
                }
            }
        }
    }
    refresh
}

/// GPUI view for the Agent's drawer surface.
/// Holds only GPUI handles, inputs, scroll/layout tracking, and subscriptions;
/// all domain and UI state lives in `Model::agent` (`AgentController`).
/// `Render::render` performs zero Lever IPC and zero `Model`/entity mutations
/// (it only clears the view-local scroll flag and publishes prepaint control
/// bounds to `agent_view`).
pub struct AgentSurface {
    pub(crate) model: Entity<Model>,
    pub(crate) focus: FocusHandle,
    pub(crate) input: Entity<Composer>,
    pub(crate) project_name_input: Entity<crowbar_ui::TextInput>,
    pub(crate) project_folder_input: Entity<crowbar_ui::TextInput>,
    pub(crate) scroll: ScrollHandle,
    /// The project popup's list of folders, so the row the keys are on can
    /// be brought into view.
    pub(crate) project_scroll: ScrollHandle,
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
    pub(crate) resize_grab: Option<(Pixels, f32)>,
    /// Lever can be reached, as of the frame being drawn.
    pub(crate) reachable: bool,
    /// How many letters of an act's title fit its row, as of the frame
    /// being drawn.
    pub(crate) act_chars: usize,
    /// The person's home, as of the frame being drawn, where Lever has said.
    pub(crate) home: Option<String>,
    /// What the person answered a request with, by the act it was about, as
    /// of the frame being drawn.
    pub(crate) act_outcomes: std::collections::HashMap<String, String>,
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
    pub(crate) project_row: usize,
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
    pub(crate) picker_harness: Option<String>,
    /// The provider whose Models the picker shows.
    pub(crate) picker_provider: Option<String>,
    /// What the person typed to find a Model in the picker.
    pub(crate) picker_search: Entity<crowbar_ui::TextInput>,
    _picker_sub: Subscription,
    /// When a press outside the picker closed it, so that the same press on
    /// the control that opens it does not open it again.
    picker_closed: Option<std::time::Instant>,
    /// What the person typed to narrow the list of threads.
    pub(crate) filter_input: Entity<crowbar_ui::TextInput>,
    _filter_sub: Subscription,
    /// The menu of a thread's row, where the person asked for it.
    pub(crate) thread_menu: Option<thread_list::ThreadMenu>,
    /// The thread whose title the person is typing over, in its row.
    pub(crate) renaming: Option<String>,
    /// The title the field opened with: left as it is, it names nothing.
    pub(crate) rename_was: String,
    pub(crate) rename_input: Entity<crowbar_ui::TextInput>,
    _rename_sub: Subscription,
    /// Takes the title typed when the keyboard leaves the field.
    pub(crate) rename_blur: Option<Subscription>,
    /// Timer that auto-advances after selecting a single-choice Q&A option.
    pub(crate) question_advance_task: Option<Task<()>>,
    pub(crate) frame: Rc<RefCell<ControlFrame>>,
    _input_sub: Subscription,
    _project_name_sub: Subscription,
    _project_folder_sub: Subscription,
    _release_sub: Subscription,
    _tick: Task<()>,
}

impl AgentSurface {
    pub fn new(
        model: Entity<Model>,
        output: String,
        left: f32,
        display_width: f32,
        popped: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_placeholder = model.read(cx).agent.composer_placeholder();
        let palette = model.read(cx).palette();
        let ui_palette = palette.to_ui_palette();
        let input = cx.new(|cx| {
            let mut composer = Composer::new(initial_placeholder, 16384, cx);
            composer.palette = palette;
            composer
        });
        let project_name_input = cx.new(|cx| {
            let mut field = crowbar_ui::TextInput::new("Project name", 128, cx)
                .with_style(crowbar_ui::TextInputStyle::Bare)
                .with_text_size(14.)
                .with_line_height(20.)
                .with_inner_height(24.)
                .with_inner_padding(4.)
                .with_tab_stop(false)
                .with_submit_cancel_keys(false);
            field.set_palette(ui_palette);
            field
        });
        let project_folder_input = cx.new(|cx| {
            let mut field = crowbar_ui::TextInput::new("~/Projects/<name>", 512, cx)
                .with_style(crowbar_ui::TextInputStyle::Bare)
                .with_text_size(14.)
                .with_line_height(20.)
                .with_inner_height(24.)
                .with_inner_padding(4.)
                .with_tab_stop(false)
                .with_submit_cancel_keys(false);
            field.set_palette(ui_palette);
            field
        });
        let filter_input = cx.new(|cx| {
            let mut field = crowbar_ui::TextInput::new("Filter threads", 128, cx)
                .with_style(crowbar_ui::TextInputStyle::Bare)
                .with_text_size(13.)
                .with_line_height(20.)
                .with_inner_height(22.)
                .with_inner_padding(2.)
                .with_submit_cancel_keys(false);
            field.set_palette(ui_palette);
            field
        });
        let filter_sub = cx.observe(&filter_input, |_, _, cx| cx.notify());
        let rename_input = cx.new(|cx| {
            // Let the thread row handle Enter and Escape so rename commit/cancel closes the inline field.
            let mut field = crowbar_ui::TextInput::new("Thread title", 200, cx)
                .with_style(crowbar_ui::TextInputStyle::Bare)
                .with_text_size(13.)
                .with_line_height(20.)
                .with_inner_height(20.)
                .with_inner_padding(0.)
                .with_tab_stop(false)
                .with_submit_cancel_keys(false);
            field.set_palette(ui_palette);
            field
        });
        let rename_sub = cx.observe(&rename_input, |_, _, cx| cx.notify());
        let picker_search = cx.new(|cx| {
            let mut field = crowbar_ui::TextInput::new("Search Models", 128, cx)
                .with_style(crowbar_ui::TextInputStyle::Bare)
                .with_text_size(13.)
                .with_line_height(20.)
                .with_inner_height(22.)
                .with_inner_padding(2.)
                .with_submit_cancel_keys(false);
            field.set_palette(ui_palette);
            field
        });
        let picker_sub = cx.observe(&picker_search, |_, _, cx| cx.notify());
        let project_search = cx.new(|cx| {
            let mut field = crowbar_ui::TextInput::new("Filter, or type a path", 512, cx)
                .with_style(crowbar_ui::TextInputStyle::Bare)
                .with_text_size(14.)
                .with_line_height(20.)
                .with_inner_height(24.)
                .with_inner_padding(2.)
                .with_tab_stop(false)
                .with_submit_cancel_keys(false);
            field.set_palette(ui_palette);
            field
        });
        let project_search_sub = cx.observe(&project_search, |this, _, cx| {
            this.project_row = 0;
            cx.notify();
        });
        let focus = cx.focus_handle();

        let input_sub = cx.observe(&input, |this, input, cx| {
            let text = input.read(cx).text();
            if text != this.model.read(cx).agent.current_draft() {
                this.question_advance_task = None;
            }
            let effects = this
                .model
                .update(cx, |m, _| m.agent.handle_intent(AgentIntent::DraftChanged(text)));
            this.apply_effects(effects, None, cx);
        });
        let project_name_sub = cx.observe(&project_name_input, |this, name_input, cx| {
            let name = name_input.read(cx).text().to_string();
            let effects = this
                .model
                .update(cx, |m, _| m.agent.handle_intent(AgentIntent::ProjectNameChanged(name)));
            this.apply_effects(effects, None, cx);
        });
        let project_folder_sub = cx.observe(&project_folder_input, |this, folder_input, cx| {
            let folder = folder_input.read(cx).text().to_string();
            let effects = this.model.update(cx, |m, _| {
                m.agent.handle_intent(AgentIntent::ProjectFolderChanged(folder))
            });
            this.apply_effects(effects, None, cx);
        });
        let release_sub = cx.on_release(|this, cx| {
            if reconcile_drawer_window(&this.model, cx) {
                cx.refresh_windows();
            }
        });
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |this, cx| {
                    if this.model.read(cx).agent.state().working() {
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
            scroll: ScrollHandle::new(),
            project_scroll: ScrollHandle::new(),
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
            act_outcomes: Default::default(),
            app_names: Default::default(),
            unwrapped_code: Default::default(),
            copied_code: None,
            code_thread: None,
            project_step: ProjectStep::Sources,
            project_row: 0,
            share_menu_row: 0,
            share_menu_seen: None,
            project_search,
            _project_search_sub: project_search_sub,
            picker_open: false,
            picker_harness: None,
            picker_provider: None,
            picker_search,
            _picker_sub: picker_sub,
            picker_closed: None,
            filter_input,
            _filter_sub: filter_sub,
            thread_menu: None,
            renaming: None,
            rename_was: String::new(),
            rename_input,
            _rename_sub: rename_sub,
            rename_blur: None,
            question_advance_task: None,
            frame: Rc::new(RefCell::new(ControlFrame::default())),
            _input_sub: input_sub,
            _project_name_sub: project_name_sub,
            _project_folder_sub: project_folder_sub,
            _release_sub: release_sub,
            _tick: tick,
        }
    }

    /// Synchronizes child input palettes whenever the active theme changes, so
    /// `Render::render` performs zero entity updates.
    pub fn sync_palette(&mut self, cx: &mut Context<Self>) {
        let p = self.model.read(cx).palette();
        let ui_p = p.to_ui_palette();
        self.input.update(cx, |input, _| input.palette = p);
        self.project_name_input.update(cx, |input, _| input.set_palette(ui_p));
        self.project_folder_input.update(cx, |input, _| input.set_palette(ui_p));
        self.filter_input.update(cx, |input, _| input.set_palette(ui_p));
        self.rename_input.update(cx, |input, _| input.set_palette(ui_p));
        self.picker_search.update(cx, |input, _| input.set_palette(ui_p));
        self.project_search.update(cx, |input, _| input.set_palette(ui_p));
        cx.notify();
    }

    pub(crate) fn schedule_question_auto_advance(
        &mut self,
        request_id: String,
        question_id: String,
        cx: &mut Context<Self>,
    ) {
        self.question_advance_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(180)).await;
            let _ = this.update(cx, |this, cx| {
                let matches = this.model.read(cx).agent.pending_question().is_some_and(|pq| {
                    pq.request_id == request_id
                        && pq.active_question.id == question_id
                        && !pq.sending
                        && !pq.collapsed
                        && pq.custom_answer.trim().is_empty()
                });
                if matches {
                    let effects = this.model.update(cx, |m, _| {
                        m.agent
                            .handle_intent(AgentIntent::QuestionAdvance { request: request_id })
                    });
                    this.apply_effects(effects, None, cx);
                }
            });
        }));
    }

    pub(crate) fn near_bottom(&self) -> bool {
        self.scroll.max_offset().y + self.scroll.offset().y <= px(2.)
    }

    /// Dispatches an `AgentIntent` from a view handler where `window` is at
    /// hand, returning `true` if any effects were emitted.
    pub(crate) fn dispatch_intent(&mut self, intent: AgentIntent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let effects = self.model.update(cx, |m, _| m.agent.handle_intent(intent));
        let had_effects = !effects.is_empty();
        self.apply_effects(effects, Some(window), cx);
        let (list_open, share_open) = {
            let m = self.model.read(cx);
            (m.agent.menu().is_some(), m.agent.render_snapshot().share_menu.is_some())
        };
        self.input.update(cx, |input, _| {
            input.list_open = list_open || share_open;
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
        if refresh {
            cx.refresh_windows();
        }
    }

    fn apply_view_effect(&mut self, effect: ViewEffect, window: Option<&mut Window>, cx: &mut Context<Self>) {
        match effect {
            ViewEffect::SetComposerText(text) => {
                if self.input.read(cx).text() != text {
                    self.input.update(cx, |input, cx| input.set_text(text, cx));
                }
            }
            ViewEffect::SetComposerPlaceholder(text) => {
                self.input.update(cx, |input, cx| input.set_placeholder(text, cx));
            }
            ViewEffect::SetProjectNameText(text) => {
                if self.project_name_input.read(cx).text() != text {
                    self.project_name_input.update(cx, |input, cx| input.set_text(text, cx));
                }
            }
            ViewEffect::SetProjectFolderText(text) => {
                if self.project_folder_input.read(cx).text() != text {
                    self.project_folder_input
                        .update(cx, |input, cx| input.set_text(text, cx));
                }
            }
            ViewEffect::SyncComposerMenu { list_open, rail_open } => {
                self.input.update(cx, |input, _| {
                    input.list_open = list_open;
                    input.rail_open = rail_open;
                });
            }
            ViewEffect::Focus(target) => {
                if let Some(window) = window {
                    match target {
                        FocusTarget::Surface => window.focus(&self.focus, cx),
                        FocusTarget::Composer => window.focus(&self.input.focus_handle(cx), cx),
                        // Only focus project_name_input on ProjectStep::Name; earlier steps focus the popup search.
                        FocusTarget::ProjectName if self.project_step == ProjectStep::Name => {
                            window.focus(&self.project_name_input.focus_handle(cx), cx)
                        }
                        // ProjectStep::Sources has no text field, so focus the popup itself.
                        FocusTarget::ProjectName | FocusTarget::ProjectFolder
                            if self.project_step == ProjectStep::Sources =>
                        {
                            window.focus(&self.focus, cx)
                        }
                        FocusTarget::ProjectName | FocusTarget::ProjectFolder => {
                            window.focus(&self.project_search.focus_handle(cx), cx)
                        }
                    }
                } else {
                    log::warn!("SHELL agent-surface dropped Focus({target:?}) without window");
                }
            }
            ViewEffect::ProjectFormOpened => {
                self.project_step = ProjectStep::Sources;
                self.project_row = 0;
                self.picker_open = false;
                self.project_search.update(cx, |input, cx| input.set_text("", cx));
                cx.notify();
            }
            ViewEffect::ScrollToBottom => {
                self.scroll_to_bottom = true;
                cx.notify();
            }
            ViewEffect::ScrollToBottomIfNearBottom => {
                if self.near_bottom() {
                    self.scroll_to_bottom = true;
                    self.scroll.scroll_to_bottom();
                }
            }
            ViewEffect::ResetScroll => {
                self.scroll_to_bottom = false;
                self.scroll.set_offset(point(px(0.), px(0.)));
            }
            ViewEffect::NotifyDrawer => {
                cx.notify();
            }
        }
    }

    pub(crate) fn action(&mut self, action: ThreadAction, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch_intent(AgentIntent::Action(action), window, cx);
    }

    /// Sends a failed turn's message again, as the person would: the same
    /// words, sent as the thread's next message.
    pub(crate) fn send_again(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).agent.pending_question().is_some() {
            return;
        }
        self.question_advance_task = None;
        self.dispatch_intent(AgentIntent::DraftChanged(message), window, cx);
        self.dispatch_intent(AgentIntent::Enter, window, cx);
        window.focus(&self.input.focus_handle(cx), cx);
    }

    /// Takes one of the project popup's ways: a new folder from a name, or
    /// a folder already there.
    pub(crate) fn project_pick(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.project_search.update(cx, |input, cx| input.set_text("", cx));
        self.project_row = 0;
        match source {
            "new" => {
                self.project_step = ProjectStep::Name;
                self.action(ThreadAction::PickProjectPlace("~/Projects".into()), window, cx);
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
        self.action(ThreadAction::UseProjectFolder(folder), window, cx);
        self.action(ThreadAction::ConfirmMakeProject, window, cx);
    }

    /// Back a step in the project popup, and out of it from its first.
    pub(crate) fn project_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.project_step {
            ProjectStep::Sources => self.action(ThreadAction::CancelMakeProject, window, cx),
            ProjectStep::Name | ProjectStep::Folder => {
                if self.model.read(cx).agent.project().browse_open {
                    self.action(ThreadAction::ToggleProjectBrowse, window, cx);
                }
                self.project_step = ProjectStep::Sources;
                self.project_row = 0;
                self.project_search.update(cx, |input, cx| input.set_text("", cx));
                window.focus(&self.focus, cx);
                cx.notify();
            }
        }
    }

    /// Shows one harness's providers and Models in the picker.
    pub(crate) fn pick_harness(&mut self, harness: String, cx: &mut Context<Self>) {
        self.picker_harness = Some(harness);
        self.picker_provider = None;
        self.picker_search.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    /// Shows one provider's Models in the picker.
    pub(crate) fn pick_provider(&mut self, provider: String, cx: &mut Context<Self>) {
        self.picker_provider = Some(provider);
        self.picker_search.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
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
        self.picker_harness = None;
        self.picker_provider = None;
        self.picker_search.update(cx, |input, cx| input.set_text("", cx));
        self.dispatch_intent(AgentIntent::PickerOpened, window, cx);
        window.focus(&self.picker_search.focus_handle(cx), cx);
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
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// A block of code wraps its lines, or scrolls sideways.
    pub(crate) fn toggle_code_wrap(&mut self, block: String, cx: &mut Context<Self>) {
        if !self.unwrapped_code.remove(&block) {
            self.unwrapped_code.insert(block);
        }
        cx.notify();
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

    /// Sets the drawer's width, as near `width` as its display allows.
    pub(crate) fn set_width(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.popped {
            return;
        }
        // Refresh display width from the window in case the output mode changed since summon.
        self.display_width = place::display_width_now(
            self.display_width,
            window.display(cx).map(|display| display.bounds().size.width.into()),
        );
        let width = place::clamp_width(self.display_width, width);
        let viewport = window.viewport_size();
        if (width - f32::from(viewport.width)).abs() < 0.5 {
            return;
        }
        window.resize(size(px(width), viewport.height));
        self.left = (self.display_width - width).max(0.);
        let fraction = place::fraction_for(self.display_width, width);
        self.model.update(cx, |m, _| m.drawer_place.fraction = fraction);
        cx.notify();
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
        let Some((grab, width)) = self.resize_grab else {
            return;
        };
        if pressed != Some(MouseButton::Left) {
            self.end_resize(cx);
            return;
        }
        // During a pointer grab, coordinates are relative to the press-time origin, so offset from initial width.
        self.set_width(place::dragged_width(width, (x - grab).into()), window, cx);
    }

    /// The person let go of the drawer's edge.
    pub(crate) fn end_resize(&mut self, cx: &mut Context<Self>) {
        if self.resize_grab.take().is_some() {
            self.keep_width(cx);
            cx.notify();
        }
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
        cx.defer(move |cx| crate::notifications::follow_agent(&model, cx));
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
        let summon = compositor::Summon {
            output: self.output.clone(),
            width: self.display_width,
            keyboard: false,
        };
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
                        show_agent_surface(&model, &summon, cx);
                    }
                    cx.refresh_windows();
                });
            })
            .detach();
        });
    }

    /// Puts the surface away. The keyboard goes back to the window that had
    /// it, if the surface holds it. A working turn keeps going behind it.
    pub fn put_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("SHELL agent-surface up=false");
        let effects = self.model.update(cx, |m, _| {
            m.agent_window = None;
            m.agent.handle_intent(AgentIntent::DrawerClosed)
        });
        window.remove_window();
        self.apply_effects(effects, Some(window), cx);
    }
}

/// Reconciles an optional drawer window slot against a liveness probe and
/// delivers `AgentIntent::DrawerClosed` when the tracked window vanished
/// externally. Returns `None` when no external close occurred.
fn reconcile_drawer_window_slot<W: Copy>(
    slot: &mut Option<W>,
    controller: &mut agent::AgentController,
    is_live: impl FnOnce(W) -> bool,
) -> Option<Vec<AgentEffect>> {
    let w = (*slot)?;
    if is_live(w) {
        return None;
    }
    *slot = None;
    Some(controller.handle_intent(AgentIntent::DrawerClosed))
}

/// Processes one Lever `AgentEvent` against the tracked drawer window slot and
/// `AgentController`: if the tracked drawer window vanished externally, closes
/// it first so the Lever event never runs `reconcile_ui` against a gone drawer.
fn process_agent_event_slot<W: Copy>(
    slot: &mut Option<W>,
    controller: &mut agent::AgentController,
    is_live: impl FnOnce(W) -> bool,
    event: agent::AgentEvent,
) -> (bool, Vec<AgentEffect>) {
    let external_close = reconcile_drawer_window_slot(slot, controller, is_live);
    let closed_externally = external_close.is_some();
    let mut effects = external_close.unwrap_or_default();
    effects.extend(controller.handle_event(event));
    (closed_externally, effects)
}

/// Checks whether the tracked drawer window is still live in GPUI. If the
/// compositor closed it externally (for example, when removing its display),
/// clears the stale handle and runs `AgentIntent::DrawerClosed` so subsequent
/// Lever events never treat a vanished drawer as open. Returns `true` when
/// windows should be refreshed.
pub fn reconcile_drawer_window(model: &Entity<Model>, cx: &mut App) -> bool {
    let Some(w) = model.read(cx).agent_window else {
        return false;
    };
    let live = w.update(cx, |_, _, _| ()).is_ok();
    let Some(effects) = model.update(cx, |m, _| {
        reconcile_drawer_window_slot(&mut m.agent_window, &mut m.agent, |_| live)
    }) else {
        return false;
    };
    log::info!("SHELL agent-surface up=false reason=external-close");
    apply_effects_from_app(model, effects, cx)
}

/// Reconciles external drawer closure (if any) and processes one Lever
/// `AgentEvent`, applying its emitted effects. Returns `true` when windows
/// should be refreshed.
pub fn handle_agent_event(model: &Entity<Model>, agent_event: agent::AgentEvent, cx: &mut App) -> bool {
    let live = model
        .read(cx)
        .agent_window
        .is_some_and(|w| w.update(cx, |_, _, _| ()).is_ok());
    let (closed_externally, effects) = model.update(cx, |m, _| {
        process_agent_event_slot(&mut m.agent_window, &mut m.agent, |_| live, agent_event)
    });
    if closed_externally {
        log::info!("SHELL agent-surface up=false reason=external-close");
    }
    apply_effects_from_app(model, effects, cx)
}

/// The Agent's surface as a window of its own: an ordinary window the
/// compositor lays out with the person's others.
fn agent_window_options() -> WindowOptions {
    let (width, height) = place::WINDOW_SIZE;
    let (min_width, min_height) = place::WINDOW_MIN;
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Agent".into()),
            ..Default::default()
        }),
        app_id: Some(place::WINDOW_APP_ID.into()),
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(width), px(height)),
        ))),
        window_min_size: Some(size(px(min_width), px(min_height))),
        // Override GPUI's 30fps default for unfocused/low-power windows.
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        thermal_frame_interval: None,
        ..Default::default()
    }
}

/// Brings the Agent's surface up, and asks the compositor to give it the
/// keyboard: the drawer on the display the gesture named, at the width the
/// person last gave it or a third of the display, or the window if the
/// person popped the surface out.
fn show_agent_surface(model: &Entity<Model>, summon: &compositor::Summon, cx: &mut App) {
    let place = {
        let keeper = model.read(cx).drawer_place_keeper.clone();
        if !keeper.is_saving()
            && let Some(latest) = keeper.try_read()
        {
            model.update(cx, |m, _| m.drawer_place = latest);
        }
        model.read(cx).drawer_place
    };
    let surface = model.clone();
    let output = summon.output.clone();
    let display_width = summon.width;
    let result = if place.popped {
        log::info!("SHELL agent-surface up=true window=true");
        cx.open_window(agent_window_options(), move |_, cx| {
            cx.new(|cx| AgentSurface::new(surface, output, 0., display_width, true, cx))
        })
    } else {
        let width = place::drawer_width(display_width, place.fraction);
        log::info!("SHELL agent-surface up=true output={} width={width}", summon.output);
        let left = (display_width - width).max(0.);
        cx.open_window(
            layer(
                "agent",
                Layer::Overlay,
                Anchor::TOP | Anchor::BOTTOM | Anchor::RIGHT,
                width,
                0.,
                Some(-1.),
                KeyboardInteractivity::OnDemand,
            ),
            move |_, cx| cx.new(|cx| AgentSurface::new(surface, output, left, display_width, false, cx)),
        )
    };
    match result {
        Ok(w) => {
            let effects = model.update(cx, |m, _| {
                m.agent_window = Some(w);
                m.agent.handle_intent(AgentIntent::DrawerOpened)
            });
            if apply_effects_from_app(model, effects, cx) {
                cx.refresh_windows();
            }
        }
        Err(e) => log::error!("Summoning the Agent's surface: {e}"),
    }
}

/// Polls `~/.config/crowbaros/drawer.json` (via the launcher service) on a
/// background thread so changes saved from Lever Settings apply to the Agent's
/// surface without blocking the shell's UI thread or restarting the shell.
/// Skips polling while a local save or an earlier poll is already in flight.
pub fn spawn_sync_external_drawer_place(model: &Entity<Model>, cx: &mut App) {
    use std::sync::atomic::Ordering;

    let (keeper, polling) = {
        let m = model.read(cx);
        (m.drawer_place_keeper.clone(), m.drawer_place_polling.clone())
    };
    if matches!(keeper, place::Keeper::Nowhere) || keeper.is_saving() {
        return;
    }
    if polling
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let start_gen = keeper.save_generation();
    let model = model.clone();
    cx.spawn(async move |cx| {
        let latest = cx.background_executor().spawn(async move { keeper.try_read() }).await;
        polling.store(false, Ordering::Release);
        let Some(latest) = latest else {
            return;
        };
        cx.update(|cx| {
            let (is_saving, current_gen, current, window, project_form_open) = {
                let m = model.read(cx);
                (
                    m.drawer_place_keeper.is_saving(),
                    m.drawer_place_keeper.save_generation(),
                    m.drawer_place,
                    m.agent_window,
                    m.agent.project_form_open(),
                )
            };
            if is_saving || current_gen != start_gen || latest == current {
                return;
            }
            if let Some(handle) = window {
                let dragging = handle
                    .read_with(cx, |surface, _| surface.resize_grab.is_some())
                    .unwrap_or(false);
                if dragging {
                    return;
                }
                if latest.popped != current.popped {
                    // Leave drawer_place unchanged while project form is open so a later poll applies the pop/dock transition.
                    if project_form_open {
                        return;
                    }
                    model.update(cx, |m, _| m.drawer_place = latest);
                    let _ = handle.update(cx, |surface, w, cx| {
                        surface.move_to_with_persist(latest.popped, false, w, cx);
                    });
                } else {
                    model.update(cx, |m, _| m.drawer_place = latest);
                    if !latest.popped {
                        let _ = handle.update(cx, |surface, w, cx| {
                            let width = place::drawer_width(surface.display_width, latest.fraction);
                            let viewport = w.viewport_size();
                            if (width - f32::from(viewport.width)).abs() >= 0.5 {
                                w.resize(size(px(width), viewport.height));
                            }
                            surface.left = (surface.display_width - width).max(0.);
                            cx.notify();
                        });
                        crate::notifications::follow_agent(&model, cx);
                        cx.refresh_windows();
                    }
                }
            } else {
                model.update(cx, |m, _| m.drawer_place = latest);
            }
        });
    })
    .detach();
}

/// The summon gesture: closes any active exclusive shell popover (so it cannot
/// retain keyboard focus over the Agent's surface), reconciles any external
/// compositor close of the drawer window, then brings the surface up, takes the
/// keyboard back, or puts it away.
/// Puts the drawer away, as Fulcrum asks when a window opens too wide for
/// the room beside it. A surface popped out into a window covers nothing,
/// and stays.
pub fn put_drawer_away(model: &Entity<Model>, cx: &mut App) {
    if reconcile_drawer_window(model, cx) {
        cx.refresh_windows();
    }
    let m = model.read(cx);
    let Some(w) = m.agent_window.filter(|_| !m.drawer_place.popped) else {
        return;
    };
    log::info!("SHELL agent-surface put-away source=compositor");
    let _ = w.update(cx, |view, w, cx| view.put_away(w, cx));
}

pub fn summoned(model: &Entity<Model>, summon: compositor::Summon, cx: &mut App) {
    close_active_popover(model, cx);
    if reconcile_drawer_window(model, cx) {
        cx.refresh_windows();
    }
    let agent = model.read(cx).agent_window;
    let up = agent.is_some();
    match gesture_does(up, summon.keyboard) {
        Gesture::Show => show_agent_surface(model, &summon, cx),
        Gesture::TakeKeyboard => {
            log::info!("SHELL agent-surface keyboard=true");
            if let Some(w) = agent {
                let _ = w.update(cx, |view, _, _| {
                    if view.output == summon.output {
                        view.display_width = summon.width;
                    }
                });
            }
            let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::TakeKeyboard));
            if apply_effects_from_app(model, effects, cx) {
                cx.refresh_windows();
            }
        }
        Gesture::PutAway => {
            if let Some(w) = agent {
                let _ = w.update(cx, |view, w, cx| view.put_away(w, cx));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Gesture, gesture_does, project_sources, should_answer_with_alt_digit, should_take_composer_enter};

    #[test]
    fn the_project_popup_lists_its_ways_and_narrows_them_by_what_is_typed() {
        let keys = |query: &str| -> Vec<&str> { project_sources(query).into_iter().map(|s| s.0).collect() };
        assert_eq!(keys(""), ["new", "folder"]);
        assert_eq!(keys("  LOCAL "), ["folder"]);
        assert_eq!(keys("name"), ["new"]);
        assert_eq!(keys("folder"), ["new", "folder"]);
        assert!(keys("git").is_empty());
    }
    use crate::agent::{
        AgentState,
        controller::{
            browse_start_path, display_folder_path, join_project_place, list_for_key, reconcile_draft_on_sent,
            should_reset_offer_on_menu_close, validate_project_form,
        },
        types::{ModeInfo, ModelInfo},
    };
    use crate::slash::{self, MenuKind};
    use gpui::Modifiers;
    use std::collections::HashMap;

    #[test]
    fn external_window_close_reconciles_drawer_before_lever_status_event() {
        use super::process_agent_event_slot;
        use crate::agent::{
            AgentController, AgentEffect, AgentEvent, AgentIntent, ThreadAction,
            types::{AgentCommand, CommandInfo, StatusInfo},
        };

        let status = |free_hosted_models: bool| StatusInfo {
            lever_version: "0.2.0".into(),
            harness_started: true,
            harnesses: vec!["opencode".into()],
            harness_ids: vec!["opencode".into()],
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
        use super::{RoutedEffect, ShellEffect, ViewEffect, classify_effect};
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
            classify_effect(AgentEffect::Root(crate::agent::RootOp::AskYoloMode)),
            RoutedEffect::Shell(b) if *b == ShellEffect::Root(crate::agent::RootOp::AskYoloMode)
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
                rail_open: false,
            }),
            RoutedEffect::View(ViewEffect::SyncComposerMenu {
                list_open: true,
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
        state.connected = true;
        state.list_view = false;
        state.thread = Some("t-1".into());
        state.mode = Some("plan".into());
        let loading = slash::menu("/mode ", &state, None).unwrap();
        assert!(loading.items.is_empty());

        state.offer_known = true;
        state.modes = ["ask-first", "full-access", "plan"]
            .map(|id| ModeInfo {
                id: id.into(),
                name: String::new(),
            })
            .to_vec();
        let loaded = slash::menu("/mode ", &state, None).unwrap();
        assert_eq!(loaded.start(), 2);
        assert_ne!(list_for_key(&loading, "/mode "), list_for_key(&loaded, "/mode "));
    }

    #[test]
    fn reconcile_draft_on_sent_preserves_post_send_edits_whether_open_or_closed() {
        let mut drafts = HashMap::from([("".to_string(), "hello".to_string())]);
        let next = reconcile_draft_on_sent(&mut drafts, "", "t-1", "hello", Some("hello"));
        assert_eq!(next.as_deref(), Some(""));
        assert!(!drafts.contains_key(""));
        assert!(!drafts.contains_key("t-1"));

        let mut drafts = HashMap::from([("".to_string(), "hello next".to_string())]);
        let next = reconcile_draft_on_sent(&mut drafts, "", "t-1", "hello", Some("hello next"));
        assert_eq!(next.as_deref(), Some("next"));
        assert_eq!(drafts.get("t-1").map(String::as_str), Some("next"));

        let mut drafts = HashMap::from([("t-1".to_string(), "replacement".to_string())]);
        let next = reconcile_draft_on_sent(&mut drafts, "t-1", "t-1", "hello", Some("replacement"));
        assert_eq!(next, None);
        assert_eq!(drafts.get("t-1").map(String::as_str), Some("replacement"));

        let mut drafts = HashMap::from([("".to_string(), "hello".to_string())]);
        reconcile_draft_on_sent(&mut drafts, "", "t-2", "hello", None);
        assert!(drafts.is_empty());

        let mut drafts = HashMap::from([("".to_string(), "rewritten before ack".to_string())]);
        reconcile_draft_on_sent(&mut drafts, "", "t-2", "hello", None);
        assert!(!drafts.contains_key(""));
        assert_eq!(drafts.get("t-2").map(String::as_str), Some("rewritten before ack"));
    }

    #[test]
    fn closing_effort_menu_resets_offer_guard_after_failed_model_lookup() {
        let mut state = AgentState::new(true);
        state.modes_error = Some("Models and modes are not available right now.".into());
        assert!(should_reset_offer_on_menu_close(Some(MenuKind::Efforts), &state));
        assert!(should_reset_offer_on_menu_close(Some(MenuKind::Models), &state));
        assert!(!should_reset_offer_on_menu_close(Some(MenuKind::Commands), &state));

        state.modes_error = None;
        state.models.push(ModelInfo {
            id: "acme/small".into(),
            name: "Small".into(),
            provider: Some("acme".into()),
            provider_name: Some("Acme".into()),
            starred: false,
            added: false,
        });
        state.modes.push(ModeInfo {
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
    fn primary_drawer_button_keeps_accent_fill_when_focused_or_hovered() {
        let p = crate::appearance::Palette::default();
        let primary = super::render::button_colors(p, true);
        assert_eq!(primary.bg, Some(p.accent));
        assert_eq!(primary.text, p.on_accent);
        assert_eq!(primary.focus_bg, Some(p.accent));
        assert_ne!(primary.focus_bg, Some(p.surface));
        assert_eq!(primary.hover_bg, None);

        let secondary = super::render::button_colors(p, false);
        assert_eq!(secondary.text, p.text);
        assert_eq!(secondary.focus_bg, Some(p.surface));
        assert_eq!(secondary.hover_bg, Some(p.surface));
    }

    #[test]
    fn resumed_epoch_is_only_locked_on_background_threads() {
        let non_test = include_str!("mod.rs")
            .split("\n#[cfg(test)]")
            .next()
            .expect("drawer/mod.rs test section");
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
