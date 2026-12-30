// SPDX-License-Identifier: MIT
use crowbar_actions::git::CloneField;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use std::sync::atomic::{AtomicU64, Ordering};

use super::mark::{activity_mark, chip_height, render_mark_stop, render_root_sign};
use crate::{
    agent::{self, AgentEffect, AgentIntent, FocusTarget, fullscreen_mark_overlay_output},
    compositor,
    model::Model,
    ui::{MARK_LAYER, layer, layer_display_size, with_margin},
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

/// Stops the Agent's hands across every window and interrupts every active turn
/// when the person clicks the Stop control beside the mark.
pub(crate) fn stop_all_from_mark(model: &Entity<Model>, cx: &mut App) {
    log::info!("SHELL agent-mark stop=true");
    let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::StopAllFromMark));
    if apply_effects_from_app(model, effects, cx) {
        cx.refresh_windows();
    }
}

/// Turns YOLO mode off when the person clicks the YOLO state on the mark
/// over a fullscreen window.
pub(crate) fn yolo_off_from_mark(model: &Entity<Model>, cx: &mut App) {
    log::info!("SHELL agent-mark yolo-off=true");
    let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::YoloModeOff));
    if apply_effects_from_app(model, effects, cx) {
        cx.refresh_windows();
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ShellEffect {
    CheckClone {
        request: u64,
        args: crowbar_protocol::launcher::GitCloneArgs,
    },
    CloneRepository(agent::types::CloneJob),
    SaveDrafts(std::sync::Arc<agent::controller::DraftArchive>),
    SendLeverCommand(agent::types::AgentCommand),
    GrantShare(agent::ShareGrant),
    RevokeShare {
        thread: String,
        kind: Option<compositor::ShareKind>,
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
        grants: Vec<agent::ShareGrant>,
        thread: String,
        request: String,
        answer: String,
    },
    LaunchSignIn(Option<String>),
    OpenFolder(u64, crowbar_protocol::launcher::FolderLaunch),
    LaunchSettings {
        page: Option<String>,
    },
    OpenFile(String),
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
pub(super) enum ViewEffect {
    History(agent::types::HistoryDelivery),
    SetComposerText(String),
    ClearSubagentInput(crate::agent::types::SubagentTarget, String),
    SetComposerPlaceholder(String),
    SetProjectNameText(String),
    SetProjectPlaceText(String),
    SyncComposerMenu {
        list_open: bool,
        list_arrows: bool,
        rail_open: bool,
    },
    Focus(FocusTarget),
    OpenFileReferencePicker,
    OpenSecretForm,
    OpenUrl(String),
    ProjectFormOpened,
    ScrollToBottom,
    ScrollToBottomIfNearBottom,
    ResetScroll,
    NotifyDrawer,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RoutedEffect {
    Shell(Box<ShellEffect>),
    View(ViewEffect),
}

/// Exhaustively routes every `AgentEffect` to either the shell runtime or the
/// `super::AgentSurface` view so adding a new effect is a compile error if unhandled.
pub(super) fn classify_effect(effect: AgentEffect) -> RoutedEffect {
    match effect {
        AgentEffect::CheckClone { request, args } => {
            RoutedEffect::Shell(Box::new(ShellEffect::CheckClone { request, args }))
        }
        AgentEffect::CloneRepository(job) => RoutedEffect::Shell(Box::new(ShellEffect::CloneRepository(job))),
        AgentEffect::SaveDrafts(drafts) => RoutedEffect::Shell(Box::new(ShellEffect::SaveDrafts(drafts))),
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
            grants,
            thread,
            request,
            answer,
        } => RoutedEffect::Shell(Box::new(ShellEffect::AnswerShareWithGrant {
            grants,
            thread,
            request,
            answer,
        })),
        AgentEffect::LaunchSignIn(instance) => RoutedEffect::Shell(Box::new(ShellEffect::LaunchSignIn(instance))),
        AgentEffect::OpenFolder(request, folder) => {
            RoutedEffect::Shell(Box::new(ShellEffect::OpenFolder(request, folder)))
        }
        AgentEffect::LaunchSettings { page } => RoutedEffect::Shell(Box::new(ShellEffect::LaunchSettings { page })),
        AgentEffect::OpenFile(path) => RoutedEffect::Shell(Box::new(ShellEffect::OpenFile(path))),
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
        AgentEffect::History(delivery) => RoutedEffect::View(ViewEffect::History(delivery)),
        AgentEffect::ClearSubagentInput(target, sent) => {
            RoutedEffect::View(ViewEffect::ClearSubagentInput(target, sent))
        }
        AgentEffect::SetComposerText(text) => RoutedEffect::View(ViewEffect::SetComposerText(text)),
        AgentEffect::SetComposerPlaceholder(text) => RoutedEffect::View(ViewEffect::SetComposerPlaceholder(text)),
        AgentEffect::SetProjectNameText(text) => RoutedEffect::View(ViewEffect::SetProjectNameText(text)),
        AgentEffect::SetProjectPlaceText(text) => RoutedEffect::View(ViewEffect::SetProjectPlaceText(text)),
        AgentEffect::SyncComposerMenu {
            list_open,
            list_arrows,
            rail_open,
        } => RoutedEffect::View(ViewEffect::SyncComposerMenu {
            list_open,
            list_arrows,
            rail_open,
        }),
        AgentEffect::Focus(target) => RoutedEffect::View(ViewEffect::Focus(target)),
        AgentEffect::OpenSecretForm => RoutedEffect::View(ViewEffect::OpenSecretForm),
        AgentEffect::OpenFileReferencePicker => RoutedEffect::View(ViewEffect::OpenFileReferencePicker),
        AgentEffect::OpenUrl(url) => RoutedEffect::View(ViewEffect::OpenUrl(url)),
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

fn share_kind_noun(kind: compositor::ShareKind) -> &'static str {
    match kind {
        compositor::ShareKind::Window | compositor::ShareKind::UseWindow => "window",
        compositor::ShareKind::Display | compositor::ShareKind::UseDisplay => "display",
        compositor::ShareKind::Clipboard => "clipboard",
        compositor::ShareKind::DesktopSound => "desktop sound",
    }
}

/// Shares `grants`, all of one thread, in Fulcrum: all of them or none. An error says which.
fn grant(compositor: &compositor::CompositorClient, grants: &[agent::ShareGrant]) -> Result<(), String> {
    let [first, others @ ..] = grants else {
        return Ok(());
    };
    if others.is_empty() && !first.for_recording {
        let shared = compositor.grant_share(
            &first.thread,
            first.kind,
            first.target.as_deref(),
            first.scope,
            first.token.as_deref(),
        );
        return shared.map_err(|err| format!("Could not share {}: {err}", share_kind_noun(first.kind)));
    }
    let of = |wanted: fn(compositor::ShareKind) -> bool| grants.iter().find(|grant| wanted(grant.kind));
    let clipboard = of(|kind| kind == compositor::ShareKind::Clipboard);
    let visual = of(|kind| matches!(kind, compositor::ShareKind::Window | compositor::ShareKind::Display));
    let sound = of(|kind| kind == compositor::ShareKind::DesktopSound);
    let used = of(compositor::ShareKind::is_use);
    let shared = compositor.grant_shares(
        &first.thread,
        &compositor::SharesGrantRequest {
            clipboard_scope: clipboard.map(|c| c.scope),
            clipboard_token: clipboard.and_then(|c| c.token.as_deref()),
            visual_kind: visual.map(|v| v.kind),
            visual_target: visual.and_then(|v| v.target.as_deref()),
            visual_scope: visual.map(|v| v.scope),
            visual_token: visual.and_then(|v| v.token.as_deref()),
            for_recording: visual.is_some_and(|v| v.for_recording),
            desktop_sound_scope: sound.map(|s| s.scope),
            desktop_sound_token: sound.and_then(|s| s.token.as_deref()),
            use_kind: used.map(|u| u.kind),
            use_target: used.and_then(|u| u.target.as_deref()),
            use_scope: used.map(|u| u.scope),
            use_token: used.and_then(|u| u.token.as_deref()),
        },
    );
    let what = if others.is_empty() {
        share_kind_noun(first.kind)
    } else {
        "with this thread"
    };
    shared.map_err(|err| format!("Could not share {what}: {err}"))
}

/// Shares `grants` before what needs them is sent, for the card `request` or for a send, and says
/// so when it could not.
fn apply_grants(
    compositor: &compositor::CompositorClient,
    tx: &crate::events::Sender,
    grants: &[agent::ShareGrant],
    request: Option<&str>,
) -> bool {
    let Err(message) = grant(compositor, grants) else {
        return true;
    };
    log::warn!("{message}");
    let only = match grants {
        [only] => Some(only),
        _ => None,
    };
    let _ = tx.send(crate::events::Event::ShareGrantFailed {
        thread: grants.first().map(|grant| grant.thread.clone()),
        request: request.map(str::to_owned),
        kind: only.map(|grant| grant.kind),
        target: only.and_then(|grant| grant.target.clone()),
        message,
    });
    false
}

const STOPPED_BEFORE_SEND: &str = "The Agent was stopped before this message was sent. Send it again to carry on.";

/// Tells the controller a queued send never reached Lever, so the composer
/// stops waiting and the person can send it again.
fn not_sent(tx: &crate::events::Sender, command: &agent::types::AgentCommand, message: &str) {
    use agent::types::AgentCommand;
    let (thread, draft_key) = match command {
        AgentCommand::AskSide(request) => (None, Some(request.draft_key.clone())),
        AgentCommand::Send { thread, draft_key, .. } => (thread.clone(), draft_key.clone()),
        AgentCommand::Retry { thread, .. } | AgentCommand::Recheck { thread, .. } => (Some(thread.clone()), None),
        _ => (None, None),
    };
    let _ = tx.send(crate::events::Event::SendNotSent {
        thread,
        draft_key,
        message: message.to_owned(),
    });
}

/// Executes one shell-level (non-drawer-view) effect. Returns `true` when
/// windows should be refreshed.
pub(super) fn execute_shell_effect(model: &Entity<Model>, effect: ShellEffect, cx: &mut App) -> bool {
    match effect {
        ShellEffect::CheckClone { request, args } => {
            let launcher = model.read(cx).launcher_client.clone();
            let tx = model.read(cx).tx.clone();
            let checked = move |result| {
                let _ = tx.send(agent::AgentEvent::CloneChecked(request, result).into());
            };
            let report = checked.clone();
            let worker = std::thread::Builder::new()
                .name("project-clone-check".into())
                .spawn(move || report(crate::launcher_client::git::plan_clone(&launcher, args)));
            if worker.is_err() {
                let error = crowbar_actions::ActionError::unavailable("Could not check the folder. Try again.");
                checked(Err(CloneField::Parent.refuses(error)));
            }
            false
        }
        ShellEffect::CloneRepository(job) => {
            let launcher = model.read(cx).launcher_client.clone();
            let tx = model.read(cx).tx.clone();
            let pending = job.clone();
            let worker = std::thread::Builder::new().name("project-clone".into()).spawn(move || {
                let result = crate::launcher_client::git::clone_project(&launcher, &pending);
                let _ = tx.send(agent::AgentEvent::CloneFinished(pending, result).into());
            });
            if worker.is_err() {
                let error = crowbar_actions::ActionError::unavailable("Could not start the clone. Try again.");
                let _ = model
                    .read(cx)
                    .tx
                    .send(agent::AgentEvent::CloneFinished(job, Err(CloneField::Remote.refuses(error))).into());
            }
            false
        }
        ShellEffect::SaveDrafts(drafts) => {
            if let Some(tx) = &model.read(cx).agent_tx {
                tx.save_drafts(drafts);
            }
            false
        }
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
                apply_grants(&compositor, &tx, &[grant], None);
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
                if let Err(err) = compositor.revoke_share(&thread, kind, target.as_deref(), token.as_deref()) {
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
                if let agent::RootOp::ThreadTitle(thread, title) = &op {
                    if let Err(err) = compositor.thread_title(thread, title) {
                        log::warn!("Could not tell Fulcrum the title of {thread}: {err}");
                    }
                    return;
                }
                let (result, what) = match &op {
                    agent::RootOp::AskYoloMode(duration) => (compositor.ask_yolo_mode(*duration), "ask for YOLO mode"),
                    agent::RootOp::YoloModeOff => (compositor.yolo_mode_off(), "turn YOLO mode off"),
                    agent::RootOp::AskRootAllowance(thread) => (
                        compositor.ask_root_allowance(thread),
                        "ask to let this thread act as root",
                    ),
                    agent::RootOp::EndRootAllowance(thread) => (
                        compositor.end_root_allowance(thread),
                        "end this thread's root allowance",
                    ),
                    agent::RootOp::ThreadTitle(..) => return,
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
                    return not_sent(&tx, &command, STOPPED_BEFORE_SEND);
                }
                if !apply_grants(&compositor, &tx, &grants, None) {
                    return;
                }
                if STOP_EPOCH.load(Ordering::Acquire) != epoch {
                    return not_sent(&tx, &command, STOPPED_BEFORE_SEND);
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
                    return not_sent(&tx, &command, STOPPED_BEFORE_SEND);
                }
                // Apply share grants before resuming hands so a grant failure leaves hands stopped.
                if !apply_grants(&compositor, &tx, &grants, None) {
                    return;
                }
                // Abort send if Fulcrum still holds the Agent's hands, or its inputs will be refused.
                let resumed = {
                    let mut resumed_epoch = RESUMED_EPOCH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    if STOP_EPOCH.load(Ordering::Acquire) != epoch {
                        return not_sent(&tx, &command, STOPPED_BEFORE_SEND);
                    }
                    *resumed_epoch = epoch;
                    compositor.resume_agent()
                };
                if let Err(err) = resumed {
                    log::warn!("Resume agent hands before send failed: {err}");
                    return not_sent(
                        &tx,
                        &command,
                        &format!("Could not give the Agent its hands back: {err}"),
                    );
                }
                if STOP_EPOCH.load(Ordering::Acquire) != epoch {
                    return not_sent(&tx, &command, STOPPED_BEFORE_SEND);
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
            grants,
            thread,
            request,
            answer,
        } => {
            let (compositor, agent_tx, tx) = {
                let m = model.read(cx);
                (m.compositor.clone(), m.agent_tx.clone(), m.tx.clone())
            };
            enqueue_share_work(move || {
                if !apply_grants(&compositor, &tx, &grants, Some(&request)) {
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
        ShellEffect::LaunchSignIn(instance) => {
            let (launcher, compositor, tx) = {
                let m = model.read(cx);
                (m.launcher_client.clone(), m.compositor.clone(), m.tx.carrying())
            };
            launcher.launch_agent_sign_in(instance.as_deref(), compositor, tx);
            false
        }
        ShellEffect::OpenFolder(request, folder) => {
            let m = model.read(cx);
            m.launcher_client
                .open_folder(request, folder, m.compositor.clone(), m.tx.carrying());
            false
        }
        ShellEffect::LaunchSettings { page } => {
            let (launcher, compositor, tx) = {
                let m = model.read(cx);
                (m.launcher_client.clone(), m.compositor.clone(), m.tx.carrying())
            };
            launcher.launch_lever_settings(page.as_deref(), compositor, tx);
            false
        }
        ShellEffect::OpenFile(path) => {
            let launcher = model.read(cx).launcher_client.clone();
            std::thread::spawn(move || {
                if let Err(err) = launcher.open_file(std::path::Path::new(&path)) {
                    log::warn!("Opening document '{path}' failed: {err}");
                }
            });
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
            super::sync_agent_view(model, cx);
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
            let overlay = model
                .read(cx)
                .mark_overlay
                .as_ref()
                .and_then(|(w, _)| w.downcast::<MarkOverlay>());
            if let Some(w) = overlay {
                let _ = w.update(cx, |_, _, cx| cx.notify());
            }
            false
        }
        ShellEffect::RefreshWindows => true,
    }
}

/// Applies effects emitted outside `super::AgentSurface` (e.g. from Lever events or
/// summon gestures). Returns `true` when GPUI windows should be refreshed.
pub(crate) fn apply_effects_from_app(model: &Entity<Model>, effects: Vec<AgentEffect>, cx: &mut App) -> bool {
    let mut refresh = false;
    for effect in effects {
        match classify_effect(effect) {
            RoutedEffect::View(view_effect) => {
                if let Some(w) = agent_window(model.read(cx)) {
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

pub(crate) struct MarkOverlay {
    model: Entity<Model>,
    _displays: Subscription,
}

fn clear_mark_bounds(model: &Model) {
    if let Ok(mut view) = model.agent_view.lock() {
        view.mark_stop = None;
        view.mark_yolo = None;
    }
}

impl MarkOverlay {
    pub(crate) fn new(model: Entity<Model>, window: &Window, cx: &App) -> Self {
        window.observe_window_display(|w, _| w.refresh()).detach();
        let handle = window.window_handle();
        let displays = cx.observe_displays(move |event, cx| {
            if matches!(event, DisplayEvent::Added(_) | DisplayEvent::Removed(_)) {
                let _ = handle.update(cx, |_, w, _| w.refresh());
            }
        });
        Self {
            model,
            _displays: displays,
        }
    }
}

fn mark_overlay_size(p: crate::theme::Palette) -> Size<Pixels> {
    size(p.grow(super::MARK_OVERLAY_WIDTH), chip_height(p) + px(10.))
}

impl Render for MarkOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let strip = mark_overlay_size(self.model.read(cx).palette());
        let (pill, preview) = activity_mark(&self.model, strip, false, |pill| pill, window, cx);
        let m = self.model.read(cx);
        let p = m.palette();
        let show_stop = m.agent.state().mark_shows_stop();
        let root_sign = m.agent.state().root_sign();
        let offset = layer_display_size(window, cx)
            .map(|size| (f32::from(size.width - window.viewport_size().width) - 12.).max(0.));
        let track = || offset.map(|x| (m.agent_view.clone(), x, 8.));
        if offset.is_none() {
            clear_mark_bounds(m);
        }
        div()
            .w_full()
            .h(strip.height)
            .flex()
            .items_center()
            .justify_end()
            .font(p.interface.font())
            .when(pill.is_some() || root_sign.is_some(), |d| {
                d.child(
                    div()
                        .px(px(4.))
                        .py(px(3.))
                        .rounded(px(7.))
                        .bg(rgb(p.canvas))
                        .border_1()
                        .border_color(rgb(p.line))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when_some(root_sign, |row, sign| {
                            row.child(render_root_sign(sign, p, track()).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if sign == agent::RootSign::Yolo {
                                        yolo_off_from_mark(&this.model, cx);
                                    }
                                },
                            )))
                        })
                        .when_some(pill, gpui::ParentElement::child)
                        .when(show_stop, |row| {
                            row.child(
                                render_mark_stop(p, track())
                                    .on_click(cx.listener(|this, _, _, cx| stop_all_from_mark(&this.model, cx))),
                            )
                        }),
                )
            })
            .children(preview)
    }
}

/// Opens, moves, or removes the floating fullscreen mark overlay to match
/// whether a fullscreen window is covering the bar while the mark is active.
pub(crate) fn sync_mark_overlay(model: &Entity<Model>, cx: &mut App) -> bool {
    let (want_output, existing_output, mark, p) = {
        let m = model.read(cx);
        // A popped-out window does not cover a fullscreen window like the drawer, so keep showing the mark.
        let drawer_shows = m.agent_window.is_some() && !m.drawer_place.popped;
        let effective_mark = m.agent.state().effective_mark();
        let want =
            fullscreen_mark_overlay_output(effective_mark, m.agent.state().root_sign(), &m.snapshot, drawer_shows);
        let existing = m.mark_overlay.as_ref().map(|(_, out)| out.clone());
        (want, existing, effective_mark, m.palette())
    };
    let mut overlay_changed = false;
    if want_output != existing_output {
        clear_mark_bounds(model.read(cx));
        if let Some((w, _)) = model.update(cx, |m, _| m.mark_overlay.take()) {
            log::info!("SHELL agent-mark overlay=false state={}", mark.label());
            let _ = w.update(cx, |_, w, _| w.remove_window());
            overlay_changed = true;
        }
        if let Some(target_output) = want_output {
            let overlay_model = model.clone();
            match cx.open_window(
                with_margin(
                    layer(
                        MARK_LAYER,
                        Layer::Overlay,
                        Anchor::TOP | Anchor::RIGHT,
                        mark_overlay_size(p).width.into(),
                        mark_overlay_size(p).height.into(),
                        Some(-1.),
                        KeyboardInteractivity::None,
                    ),
                    (px(8.), px(12.), px(0.), px(0.)),
                ),
                move |w, cx| cx.new(|cx| MarkOverlay::new(overlay_model, w, cx)),
            ) {
                Ok(w) => {
                    log::info!(
                        "SHELL agent-mark overlay=true output={} state={}",
                        target_output,
                        mark.label()
                    );
                    model.update(cx, |m, _| m.mark_overlay = Some((w.into(), target_output)));
                    overlay_changed = true;
                }
                Err(e) => log::error!("Opening the Agent mark overlay: {e}"),
            }
        }
    }
    super::sync_agent_view(model, cx);
    overlay_changed
}

/// The Agent's surface, while it is up.
pub(crate) fn agent_window(model: &Model) -> Option<WindowHandle<super::AgentSurface>> {
    model.agent_window.and_then(|window| window.downcast())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{agent, grant};
    use crate::compositor::{CompositorClient, ShareKind, ShareScope, test_support::scripted};

    #[test]
    fn a_share_for_a_recording_says_so_to_fulcrum_and_one_for_a_look_does_not() {
        const DONE: &[&str] = &[r#"{"reply":"ok"}"#];
        let share = |kind, target: Option<&str>, for_recording| agent::ShareGrant {
            thread: "t-1".into(),
            kind,
            target: target.map(str::to_owned),
            scope: ShareScope::Once,
            token: Some("sh-1".into()),
            for_recording,
        };
        let window = |for_recording| share(ShareKind::Window, Some("0x2"), for_recording);
        let sound = || share(ShareKind::DesktopSound, None, true);
        let (compositor, peer) = scripted(vec![
            (
                r#"{"op":"grant_share","thread":"t-1","kind":"window","scope":"once","target":"0x2","token":"sh-1"}"#,
                DONE,
            ),
            (
                r#"{"op":"grant_shares","thread":"t-1","visual_kind":"window","visual_target":"0x2",
                    "visual_scope":"once","visual_token":"sh-1","recording":true}"#,
                DONE,
            ),
            (
                r#"{"op":"grant_shares","thread":"t-1","visual_kind":"window","visual_target":"0x2",
                    "visual_scope":"once","visual_token":"sh-1","recording":true,
                    "desktop_sound_scope":"once","desktop_sound_token":"sh-1"}"#,
                DONE,
            ),
            (
                r#"{"op":"grant_shares","thread":"t-1","desktop_sound_scope":"once","desktop_sound_token":"sh-1"}"#,
                DONE,
            ),
        ]);
        let compositor = CompositorClient::from_adapter(Arc::new(compositor));
        for grants in [
            vec![window(false)],
            vec![window(true)],
            vec![window(true), sound()],
            vec![sound()],
        ] {
            grant(&compositor, &grants).unwrap();
        }
        peer.join().unwrap();
    }
}
