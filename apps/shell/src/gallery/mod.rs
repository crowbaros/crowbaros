// SPDX-License-Identifier: MIT
//! The drawer gallery: the Agent's surface in each of its states, from fixed
//! records and with no Lever, for design work. It draws through the same
//! `AgentController` and `AgentSurface` as the desktop does, on any compositor
//! with layer shell. Built only with the `gallery` feature.
//!
//! ```sh
//! crowbaros-shell --drawer-gallery thread [--theme light] [--display-width 1280] \\
//!     [--width 900] [--place window] [--scroll top]
//! ```
//!
//! The bar gallery shows the real bar, as Base draws it, from a fixed
//! snapshot of the desktop and fixed threads, with no compositor or Lever:
//!
//! ```sh
//! crowbaros-shell --bar-gallery agent-workspaces [--theme light] [--display-width 1280]
//! ```
//!
//! The recording gallery shows the picker in Record mode, the countdown and the mark:
//!
//! ```sh
//! crowbaros-shell --record-gallery recording [--theme light] [--text large]
//! ```

use anyhow::{Context as _, bail};
use crowbar_protocol::lever::GeneratedImageLaunchStatus;
use crowbar_theme::{Theme, builtin::nullkeel_dark};
use gpui::{layer_shell::Anchor, layer_shell::*, *};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{
    agent::{
        AgentController, AgentEffect, AgentEvent, AgentIntent, AgentViewSnapshot, CommandSender,
        controller::DraftArchive,
        types::{AgentCommand, ResumedThread},
    },
    catalog::AppEntry,
    chrome, composer,
    compositor::{Client, CompositorClient, Snapshot, Summon, Workspace},
    drawer::{
        AgentSurface, MarkOverlay, agent_window, apply_effects_from_app, handle_agent_event, rows::MenuItem, summoned,
    },
    drawer_place::{self, DrawerPlace},
    events,
    launcher_client::LauncherClient,
    model::{Model, ModelInit},
    ui::{self, Assets, BAR_HEIGHT, layer, with_margin},
    unlock::UnlockClient,
};

mod bar;
mod dock;
mod fixtures;
mod folders;
mod native;
mod notes;
mod record;
mod scenes;
mod videos;
mod viewed;

/// A view that draws nothing.
struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(crate) use bar::run_bar;
/// The scenes, by name.
#[cfg(test)]
use bar::{BAR_SCENES, bar_options, bar_snapshot, bar_theme_catalog, built_in_theme};
pub(crate) use dock::run_dock;
#[cfg(test)]
use dock::{DOCK_SCENES, dock_apps, dock_options, dock_snapshot};
pub(crate) use record::run_record;

pub(crate) const SCENES: &[&str] = &[
    "thread",
    "thread-more",
    "generated-image",
    "generated-image-missing",
    "viewed-reply",
    "viewed-image",
    "viewed-images",
    "viewed-image-removed",
    "viewed-image-full",
    "viewed-images-subagent",
    "video",
    "video-no-still",
    "video-long-name",
    "video-failed",
    "timeline",
    "timeline-expanded",
    "follow-up",
    "follow-up-taken",
    "follow-up-runs-on",
    "follow-up-list",
    "live-reasoning",
    "live-command-tail",
    "live-compaction",
    "quotes-one",
    "quotes-mixed",
    "quotes-many",
    "quotes-all",
    "quotes-clear",
    "quotes-undo",
    "quote-edit",
    "quote-edit-words",
    "quote-edit-pictures",
    "quote-comment",
    "quote-structure",
    "quotes-sent",
    "quotes-sent-details",
    "request",
    "request-act",
    "request-warning",
    "request-scope",
    "request-question",
    "request-question-multi",
    "request-question-answered",
    "request-question-long",
    "request-question-several",
    "request-question-skipped",
    "request-plan",
    "request-thread",
    "request-thread-chosen",
    "request-thread-read",
    "request-note",
    "request-note-long",
    "share",
    "share-menu",
    "share-clipboard-menu",
    "share-both",
    "share-use",
    "share-use-menu",
    "mark-using",
    "list",
    "project-list",
    "project-activity",
    "list-menu",
    "list-menu-copy",
    "list-rename",
    "list-delete",
    "list-guidance",
    "list-guidance-all",
    "list-guidance-off",
    "empty",
    "first-run",
    "first-run-signed-out",
    "first-run-no-harness",
    "commands",
    "models",
    "picker",
    "picker-instances",
    "picker-claude",
    "picker-move",
    "thread-moved",
    "thread-instance-off",
    "thread-instance-removed",
    "thread-no-harness",
    "trouble",
    "delegates",
    "delegates-paired",
    "delegates-paired-stop",
    "delegate-paired-ask",
    "delegate-paired-decision",
    "delegate-paired-child",
    "delegates-done",
    "delegates-failed",
    "delegates-retrying",
    "delegates-retry-spent",
    "delegate-ask",
    "delegate-ask-group",
    "role-picker",
    "team-picker",
    "team-return",
    "team-manage",
    "delegate-picker",
    "delegate-empty",
    "delegates-interrupted",
    "delegates-uncertain",
    "delegates-repeat-failed",
    "delegates-repeat-stopped",
    "delegates-continuing",
    "delegates-resumed",
    "delegates-saved",
    "delegates-return-interrupted",
    "delegates-stopped",
    "delegates-waiting",
    "delegates-waiting-held",
    "delegates-waiting-message",
    "delegates-project-queue",
    "delegate-child",
    "delegate-brief",
    "delegate-brief-whole",
    "delegate-child-retrying",
    "delegate-question",
    "delegate-finding",
    "delegate-stale",
    "delegate-proof",
    "delegate-recheck",
    "delegate-unknown",
    "delegates-editing",
    "delegate-editing",
    "delegate-test-editing",
    "delegate-question-editing",
    "delegate-approval-editing",
    "delegate-mode",
    "delegate-mode-independent",
    "delegate-mode-refused",
    "delegates-nested",
    "delegates-nested-list",
    "delegate-waiting",
    "delegate-order",
    "delegate-order-held",
    "delegate-result-held",
    "delegate-grandchild",
    "delegate-copies-preparing",
    "delegate-copies",
    "delegate-copies-done",
    "delegate-copy-refused",
    "delegate-system-placement",
    "delegate-system-selection",
    "delegate-system-recovery",
    "delegate-system-kept",
    "delegate-system-child",
    "delegate-copy-child",
    "delegate-copy-stale",
    "delegate-copy-recheck",
    "delegate-copy-ask",
    "subagents",
    "subagents-open",
    "subagent-workflow",
    "subagent-waiting",
    "subagent-reader",
    "subagent-message",
    "subagent-read-only",
    "subagent-work",
    "subagent-work-open",
    "subagent-work-folded",
    "subagent-prompt",
    "subagent-prompt-whole",
    "failed",
    "failed-ask",
    "failed-queued",
    "failed-sign-in",
    "failed-limit",
    "failed-limit-held",
    "failed-limit-jobs",
    "signed-out",
    "offline",
    "project",
    "project-name",
    "project-folder",
    "project-actions",
    "action-review",
    "action-running",
    "action-failed",
    "action-notice",
    "project-clone",
    "project-clone-parent",
    "draft-folder",
    "draft-writers",
    "draft-unchecked",
    "draft-copying",
    "draft-copy-failed",
    "draft-copy",
    "draft-recovery",
    "folder-picker",
    "folder-picker-plain",
    "notes",
    "notes-empty",
    "note-changed",
    "delete",
    "closing",
    "closing-many",
    "closing-list",
    "closing-paused",
    "long",
    "waits",
    "waits-one",
    "waits-list",
    "waits-folded",
    "waits-many",
];

/// What a scene does once the drawer is up.
pub(super) enum Then {
    Event(Box<AgentEvent>),
    ChildHistory {
        parent: Box<ResumedThread>,
        child: Box<ResumedThread>,
    },
    Intent(AgentIntent),
    /// Answer what the full-size view asks about the pictures the Agent
    /// looked at, as Lever does.
    AnswerCommands,
    AnswerMode,
    Draft(&'static str),
    /// Bring up the picker of Model, effort, and mode.
    Picker,
    /// Browse a specific harness instance on the open picker's rail.
    PickHarness(&'static str),
    /// Bring up the menu of a thread's row at a place, with the menu of
    /// what to copy open beside it or not.
    ThreadMenu {
        thread: &'static str,
        at: (f32, f32),
        copy: bool,
    },
    Details(&'static str),
    /// Turn a thread's title into the field it is named in.
    Rename(&'static str),
    /// Take one of the project popup's ways.
    ProjectSource(&'static str),
    ProjectName(&'static str),
    SavedActions(Vec<std::sync::Arc<crate::agent::types::SavedAction>>),
    CloneRemote(&'static str),
    BrowseParent,
    /// Open one of the staged quotes, by its place in the tray, to edit it.
    EditQuote(usize),
    CommentQuote(&'static str),
    ChooseThread(&'static str),
    /// Show every staged quote, not the newest few.
    UnfoldQuotes,
    /// Remove one of the staged quotes, by its place in the tray.
    RemoveQuoteAt(usize),
    /// Open all the Agent was told of where a sent quote came from.
    ShowQuoteDetails(&'static str),
}

pub(super) struct Scene {
    pub(super) events: Vec<AgentEvent>,
    pub(super) then: Vec<Then>,
}

struct Options {
    scene: String,
    theme: Theme,
    large_text: bool,
    display_width: f32,
    /// Show the thread from its first line, not its newest.
    top: bool,
    /// The drawer's width, where it is not a third of the display.
    width: Option<f32>,
    /// Show the surface as a window of its own.
    window: bool,
}

fn options(args: Vec<String>) -> anyhow::Result<Options> {
    let mut args = args.into_iter();
    let scene = args
        .next()
        .with_context(|| format!("Name a scene: {}", SCENES.join(", ")))?;
    if !SCENES.contains(&scene.as_str()) {
        bail!("No scene {scene}. The scenes: {}", SCENES.join(", "));
    }
    let mut out = Options {
        scene,
        theme: nullkeel_dark(),
        large_text: false,
        display_width: 1280.,
        top: false,
        width: None,
        window: false,
    };
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--theme" => out.theme = bar::built_in_theme(&value)?,
            "--display-width" => out.display_width = value.parse().context("--display-width takes pixels")?,
            "--width" => out.width = Some(value.parse().context("--width takes pixels")?),
            "--text" => {
                out.large_text = match value.as_str() {
                    "default" => false,
                    "large" => true,
                    other => bail!("No text size {other}: default or large"),
                }
            }
            "--place" => {
                out.window = match value.as_str() {
                    "window" => true,
                    "drawer" => false,
                    other => bail!("No place {other}: drawer or window"),
                }
            }
            "--scroll" => {
                out.top = match value.as_str() {
                    "top" => true,
                    "newest" => false,
                    other => bail!("No place {other}: top or newest"),
                }
            }
            other => bail!("Unknown flag {other}"),
        }
    }
    Ok(out)
}

fn comment_quote(words: &str, view: &mut AgentSurface, window: &mut Window, cx: &mut Context<AgentSurface>) {
    use crate::drawer::selection::{SelectionPoint, ThreadSelection};

    let scope = "md-1";
    let selection = view
        .quotes
        .last_frame
        .borrow()
        .scope_segments(scope)
        .into_iter()
        .find_map(|segment| {
            let start = segment.display_text.find(words)?;
            let at = |offset| SelectionPoint {
                segment: segment.segment_ix,
                offset,
            };
            Some(ThreadSelection {
                scope: scope.into(),
                anchor: at(start),
                head: at(start + words.len()),
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            })
        });
    view.quotes.selection = selection;
    view.open_quote_popover_from_selection(window, cx);
}

fn answer_commands(model: &Entity<Model>, cx: &mut App) {
    let (lever, asked) = CommandSender::capture_commands();
    let (answers, answered) = crate::channel::channel();
    model.update(cx, |m, _| m.agent_tx = Some(lever));
    std::thread::spawn(move || {
        for command in asked {
            let answer = match command {
                AgentCommand::ControlSubagent { target, text } => {
                    let message = text.is_some();
                    let Some(event) = native::control(&target, text) else {
                        continue;
                    };
                    if answers.send(event).is_err() {
                        break;
                    }
                    AgentEvent::SubagentControlled {
                        target,
                        message,
                        error: None,
                    }
                }
                AgentCommand::SetMode { thread, mode } => AgentEvent::ModeSet { thread, mode },
                AgentCommand::ReadViewedImage(request) => AgentEvent::ViewedImage(viewed::answer(request)),
                AgentCommand::OpenViewedImage { request, started } => AgentEvent::ViewedImageLaunch {
                    thread: request.thread,
                    id: request.id,
                    started,
                    status: GeneratedImageLaunchStatus::Changed,
                },
                _ => continue,
            };
            if answers.send(answer).is_err() {
                break;
            }
        }
    });
    let model = model.clone();
    cx.spawn(async move |cx| {
        while let Ok(answer) = answered.recv().await {
            cx.update(|cx| handle_agent_event(&model, answer, cx));
        }
    })
    .detach();
}

pub(crate) fn run(args: Vec<String>) -> anyhow::Result<()> {
    let options = options(args)?;
    let scene = scenes::scene(&options.scene);
    let mut themes = bar::bar_theme_catalog(&options.theme);
    if options.large_text {
        themes.active.text_size = crowbar_theme::typography::TextSize::STOPS[7];
    }
    let (tx, _rx) = events::channel();
    gpui_platform::application().with_assets(Assets).run(move |cx| {
        crowbar_ui::load_fonts(cx);
        crowbar_ui::bind_text_input_keys(cx);
        composer::bind(cx);
        ui::bind_keys(cx);

        let controller = AgentController::restore(DraftArchive::default(), folders::FIRST_KEY);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        let model = cx.new(|_| {
            Model::new(ModelInit {
                agent: controller,
                agent_tx: None,
                agent_view,
                tx,
                compositor: CompositorClient::disconnected(),
                launcher_client: LauncherClient::from_env(),
                unlock_client: UnlockClient::from_env(),
                notify_link: None,
                agent_surface_moved: crate::notification_cards::follow_agent,
                person: crate::lock::person_label(),
            })
        });
        model.update(cx, |m, _| {
            m.themes = Some(themes);
            // The apps Base ships, not the ones on the machine drawing.
            m.apps = vec![AppEntry {
                id: "chromium.desktop".into(),
                name: "Chromium".into(),
                description: "Access the Internet".into(),
                path: "/usr/share/applications/chromium.desktop".into(),
                wm_class: "chromium-browser".into(),
                keywords: String::new(),
                icon_name: "chromium".into(),
                actions: Vec::new(),
            }];
            m.drawer_place = DrawerPlace {
                fraction: options
                    .width
                    .and_then(|width| drawer_place::fraction_for(options.display_width, width)),
                popped: options.window,
            };
        });
        // Keep a dummy background layer open so GPUI does not exit while switching between drawer and window.
        let _ = cx.open_window(
            layer(
                "gallery",
                Layer::Background,
                Anchor::TOP | Anchor::LEFT,
                1.,
                1.,
                Some(-1.),
                KeyboardInteractivity::None,
            ),
            |_, cx| cx.new(|_| Nothing),
        );
        for event in scene.events {
            handle_agent_event(&model, event, cx);
        }
        if options.scene == "mark-using" {
            let foot = Client {
                address: "0x2".into(),
                class: "foot".into(),
                title: "~/Code/crowbaros".into(),
                workspace: Workspace { id: 1 },
                attention: false,
                fullscreen: false,
                placement: Default::default(),
                minimized: false,
                output: "Virtual-1".into(),
                thread: None,
                agent: false,
            };
            let snapshot = Snapshot {
                workspace: 1,
                clients: vec![foot.clone()],
                active: foot,
                connected: true,
                locked: false,
                visiting: None,
            };
            model.update(cx, |m, _| {
                m.snapshot = snapshot;
                m.clock = "9:15 AM".into();
            });
            for then in scene.then {
                match then {
                    Then::Event(event) => {
                        handle_agent_event(&model, *event, cx);
                    }
                    Then::Intent(intent) => {
                        let effects = model.update(cx, |m, _| m.agent.handle_intent(intent));
                        apply_effects_from_app(&model, effects, cx);
                    }
                    _ => {}
                }
            }
            let bar_model = model.clone();
            let _ = cx.open_window(
                layer(
                    "bar",
                    Layer::Top,
                    Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                    0.,
                    BAR_HEIGHT,
                    Some(BAR_HEIGHT),
                    KeyboardInteractivity::None,
                ),
                move |_, cx| cx.new(|_| chrome::Bar { model: bar_model }),
            );
            let overlay_model = model.clone();
            let _ = cx.open_window(
                with_margin(
                    layer(
                        "gallery",
                        Layer::Overlay,
                        Anchor::TOP | Anchor::RIGHT,
                        188.,
                        28.,
                        Some(-1.),
                        KeyboardInteractivity::None,
                    ),
                    (px(36.), px(12.), px(0.), px(0.)),
                ),
                move |w, cx| cx.new(|cx| MarkOverlay::new(overlay_model, w, cx)),
            );
            cx.refresh_windows();
            return;
        }
        summoned(
            &model,
            Summon {
                output: "gallery".into(),
                width: options.display_width,
                keyboard: false,
            },
            cx,
        );
        for then in scene.then {
            let Some(window) = agent_window(model.read(cx)) else {
                break;
            };
            match then {
                Then::ChildHistory { parent, child } => {
                    let Ok(drawer) = window.entity(cx) else {
                        continue;
                    };
                    let model = model.clone();
                    cx.observe(&drawer, move |_, cx| {
                        let state = model.read(cx).agent.state();
                        if !state.loading() {
                            return;
                        }
                        if state.thread() == Some(&child.thread) {
                            handle_agent_event(&model, AgentEvent::Resumed(*child.clone()), cx);
                            let link = AgentEvent::TaskParent {
                                thread: child.thread.clone(),
                                parent: Some(parent.clone()),
                            };
                            handle_agent_event(&model, link, cx);
                            let evidence = AgentEvent::TaskEvidence {
                                thread: child.thread.clone(),
                                evidence: None,
                            };
                            handle_agent_event(&model, evidence, cx);
                        } else if state.thread() == Some(&parent.thread) {
                            handle_agent_event(&model, AgentEvent::Resumed(*parent.clone()), cx);
                        }
                    })
                    .detach();
                }
                Then::Event(event) => {
                    handle_agent_event(&model, *event, cx);
                }
                Then::Intent(intent) => {
                    let effects = model.update(cx, |m, _| m.agent.handle_intent(intent));
                    apply_effects_from_app(&model, effects, cx);
                }
                Then::AnswerCommands | Then::AnswerMode => answer_commands(&model, cx),
                Then::Draft(text) => {
                    let _ = window.update(cx, |view, _, cx| {
                        view.input.update(cx, |input, cx| input.set_text(text, cx));
                    });
                }
                Then::Picker => {
                    let _ = window.update(cx, AgentSurface::toggle_picker);
                }
                Then::PickHarness(id) => {
                    let _ = window.update(cx, |view, _, cx| view.pick_harness(id.into(), cx));
                }
                Then::ThreadMenu { thread, at, copy } => {
                    let _ = window.update(cx, |view, window, cx| {
                        view.open_thread_menu(thread.into(), point(px(at.0), px(at.1)), window, cx);
                        if copy {
                            view.take_menu_item(MenuItem::Copy, window, cx);
                        }
                    });
                }
                Then::Details(thread) => {
                    let _ = window.update(cx, |view, _, cx| view.toggle_details(thread, true, cx));
                }
                Then::Rename(thread) => {
                    let _ = window.update(cx, |view, window, cx| view.start_rename(thread.into(), window, cx));
                }
                Then::ProjectSource(source) => {
                    let _ = window.update(cx, |view, window, cx| view.project_pick(source, window, cx));
                }
                Then::SavedActions(actions) => {
                    model.update(cx, |m, _| m.scripts.receive(Some(actions)));
                }
                Then::CloneRemote(text) => {
                    let _ = window.update(cx, |view, _, cx| view.set_clone_remote(text, cx));
                }
                Then::BrowseParent => {
                    let _ = window.update(cx, |view, window, cx| {
                        view.action(crate::agent::ThreadAction::BrowseProjectParent, window, cx);
                    });
                }
                Then::ProjectName(text) => {
                    let _ = window.update(cx, |view, _, cx| {
                        view.project_name_input.update(cx, |input, cx| input.set_text(text, cx));
                    });
                }
                Then::EditQuote(place) => {
                    let staged = model.read(cx).agent.render_snapshot().staged_quotes;
                    if let Some(quote) = staged.get(place) {
                        let _ = window.update(cx, |view, window, cx| {
                            view.edit_staged_quote(quote, window, cx);
                        });
                    }
                }
                Then::ChooseThread(thread) => {
                    let _ = window.update(cx, |_, window, cx| {
                        cx.on_next_frame(window, move |_, window, cx| {
                            cx.on_next_frame(window, move |view, _, cx| view.choose_thread(thread.into(), cx));
                        });
                    });
                }
                Then::CommentQuote(words) => {
                    let _ = window.update(cx, |_, window, cx| {
                        cx.on_next_frame(window, move |view, window, cx| {
                            if view.quotes.last_frame.borrow().segments.is_empty() {
                                cx.on_next_frame(window, move |view, window, cx| {
                                    comment_quote(words, view, window, cx);
                                });
                            } else {
                                comment_quote(words, view, window, cx);
                            }
                        });
                    });
                }
                Then::UnfoldQuotes => {
                    let _ = window.update(cx, |view, _, cx| view.toggle_quote_tray(cx));
                }
                Then::ShowQuoteDetails(source) => {
                    let _ = window.update(cx, |view, _, cx| view.toggle_quote_details(source.into(), cx));
                }
                Then::RemoveQuoteAt(place) => {
                    let staged = model.read(cx).agent.render_snapshot().staged_quotes;
                    if let Some(quote) = staged.get(place) {
                        let removal = AgentIntent::RemoveQuote {
                            id: quote.id,
                            comment: None,
                        };
                        let effects = model.update(cx, |m, _| m.agent.handle_intent(removal));
                        apply_effects_from_app(&model, effects, cx);
                    }
                }
            }
        }
        cx.refresh_windows();
        // Defer scroll placement until initial layout completes.
        let place = if options.top {
            AgentEffect::ResetScroll
        } else {
            AgentEffect::ScrollToBottom
        };
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            cx.update(|cx| {
                apply_effects_from_app(&model, vec![place, AgentEffect::NotifyDrawer], cx);
            });
        })
        .detach();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::scenes::scene;
    use super::{
        BAR_SCENES, DOCK_SCENES, SCENES, Then, bar_options, bar_snapshot, bar_theme_catalog, built_in_theme, dock_apps,
        dock_options, dock_snapshot, options,
    };
    use crate::agent::{
        AgentController, AgentIntent, ThreadAction, TimelineItem,
        types::{ImageLaunch, pictures_of_run},
    };
    use crowbar_protocol::lever::{ViewedImageCopy, ViewedImageRequest};

    #[test]
    fn completed_delegates_account_for_the_work_already_shown() {
        let shown = |name| {
            let mut controller = AgentController::new(true);
            for event in scene(name).events {
                controller.handle_event(event);
            }
            controller.render_snapshot()
        };
        let now = crate::agent::unix_now();
        let working = shown("delegate-child");
        let live = &working.parent_state.as_ref().unwrap().turns()[1].tasks;
        let done = shown("delegate-proof");
        let parent = done.parent_state.as_ref().unwrap();
        for task in live {
            let finished = parent.turns()[1]
                .tasks
                .iter()
                .find(|other| other.id == task.id)
                .unwrap();
            let elapsed = task.ended.unwrap_or(now) - task.started;
            let total = finished.ended.unwrap() - finished.started;
            assert!(
                total >= elapsed,
                "{} finished in {total}s after showing {elapsed}s",
                task.id
            );
            assert!(finished.ended.unwrap() <= parent.turns()[2].started.unwrap());
            if done.state.thread() == Some(task.id.as_str()) {
                let answer = &done.state.turns()[0];
                assert_eq!(answer.ended.unwrap() - answer.started.unwrap(), total);
            }
        }
    }

    #[test]
    fn every_scene_reaches_a_state_from_its_records() {
        for &name in SCENES {
            let scene = scene(name);
            let mut controller = AgentController::restore(
                crate::gallery::DraftArchive::default(),
                crate::gallery::folders::FIRST_KEY,
            );
            for event in scene.events {
                let _ = controller.handle_event(event);
            }
            let _ = controller.handle_intent(AgentIntent::DrawerOpened);
            for then in scene.then {
                let intent = match then {
                    Then::ChildHistory { parent, child } => {
                        assert_eq!(controller.state().thread(), Some(parent.thread.as_str()));
                        let link = child.parent.as_ref().unwrap();
                        assert_eq!(link.thread, parent.thread);
                        assert!(
                            parent
                                .turns
                                .iter()
                                .flat_map(|turn| &turn.tasks)
                                .any(|task| task.id == link.task
                                    && task.child.as_ref().is_some_and(|c| c.thread == child.thread))
                        );
                        continue;
                    }
                    Then::Event(event) => {
                        let _ = controller.handle_event(*event);
                        continue;
                    }
                    Then::Intent(intent) => intent,
                    Then::AnswerMode => {
                        assert_eq!(controller.state().shown_mode().as_deref(), Some("full-access"));
                        continue;
                    }
                    Then::AnswerCommands => {
                        let thread = controller.state().thread().unwrap().to_owned();
                        let turn = &controller.state().turns()[0];
                        let subagents = turn.subagents.iter().flat_map(|sub| &sub.acts);
                        for picture in pictures_of_run(turn.acts.iter().chain(subagents), &[]) {
                            let answer = super::viewed::answer(ViewedImageRequest {
                                thread: thread.clone(),
                                id: picture.image.id.clone(),
                            });
                            let kept = matches!(answer.copy, ViewedImageCopy::Kept { .. });
                            assert_eq!(kept, name != "viewed-image-removed", "{name} {}", picture.image.id);
                        }
                        continue;
                    }
                    Then::Draft(text) => AgentIntent::DraftChanged(text.into()),
                    Then::Picker => AgentIntent::PickerOpened,
                    Then::PickHarness(id) => {
                        assert!(
                            controller.state().picker_offers(id),
                            "{name}: {id} is unlocked on picker rail"
                        );
                        continue;
                    }
                    Then::ProjectSource("new") => AgentIntent::Action(ThreadAction::PickProjectPlace(
                        crowbar_fs::new_folder::PROJECTS_PLACE.into(),
                    )),
                    Then::ProjectSource(_) => AgentIntent::Action(ThreadAction::ToggleProjectBrowse),
                    Then::SavedActions(_) => continue,
                    Then::ProjectName(text) => AgentIntent::ProjectNameChanged(text.into()),
                    Then::CloneRemote(text) => AgentIntent::ProjectRemoteChanged(text.into()),
                    Then::BrowseParent => AgentIntent::Action(ThreadAction::BrowseProjectParent),
                    // ThreadMenu, Details and Rename are view-local; verify the target thread exists without controller dispatch.
                    Then::ThreadMenu { thread, .. } | Then::Rename(thread) | Then::Details(thread) => {
                        assert!(
                            controller.state().threads().iter().any(|t| t.thread == thread),
                            "{name}: {thread} is listed"
                        );
                        continue;
                    }
                    Then::UnfoldQuotes => {
                        assert!(
                            controller.render_snapshot().staged_quotes.len() > crate::drawer::TRAY_ROWS,
                            "{name}: more quotes are staged than the tray shows"
                        );
                        continue;
                    }
                    Then::ShowQuoteDetails(source) => {
                        assert!(
                            source.starts_with(&format!("turn-user-{}-source-", controller.state().turns().len())),
                            "{name}: {source} is of the newest turn"
                        );
                        continue;
                    }
                    Then::RemoveQuoteAt(place) => {
                        let staged = controller.render_snapshot().staged_quotes;
                        assert!(staged.len() > place, "{name}: quote {place} is staged");
                        AgentIntent::RemoveQuote {
                            id: staged[place].id,
                            comment: None,
                        }
                    }
                    Then::EditQuote(place) => {
                        assert!(
                            controller.render_snapshot().staged_quotes.len() > place,
                            "{name}: quote {place} is staged"
                        );
                        continue;
                    }
                    Then::ChooseThread(thread) => {
                        assert!(
                            controller.state().threads().iter().any(|row| row.thread == thread),
                            "{name}: {thread} is listed"
                        );
                        continue;
                    }
                    Then::CommentQuote(words) => {
                        assert!(controller.state().turns()[0].answer.contains(words), "{name}: {words}");
                        continue;
                    }
                };
                let _ = controller.handle_intent(intent);
            }
            let state = controller.state();
            if matches!(name, "picker-move" | "thread-moved") {
                let selected = state
                    .threads()
                    .iter()
                    .find(|row| Some(row.thread.as_str()) == state.thread())
                    .unwrap_or_else(|| panic!("{name}: no selected thread"));
                assert_eq!(selected.instance.as_deref(), state.active_instance(), "{name}");
                assert_eq!(selected.model, state.shown_model(), "{name}");
                assert_eq!(selected.mode, state.shown_mode(), "{name}");
                assert_eq!(selected.effort, state.shown_effort(), "{name}");
            }
            match name {
                "first-run" => assert!(state.needs_first_run_card() && state.needs_model_choice(), "{name}"),
                "first-run-signed-out" => {
                    assert!(
                        state.needs_first_run_card() && state.no_harness_signed_in().is_some(),
                        "{name}"
                    );
                }
                "signed-out" => {
                    assert!(state.no_harness_signed_in().is_some() && !state.can_send(), "{name}");
                    assert_eq!(controller.current_draft(), "Find the largest folders", "{name}");
                }
                "follow-up" => assert_eq!(state.turns()[0].queued.len(), 1, "{name}"),
                "follow-up-taken" => {
                    let turn = &state.turns()[0];
                    assert!(turn.has_yet_to_read(&turn.steered[0]), "{name}");
                }
                "follow-up-runs-on" => assert!(state.current_turn().is_none() && state.can_stop(), "{name}"),
                "follow-up-list" => assert!(state.sending() && state.list_view() && !state.is_busy(), "{name}"),
                "failed-ask" => assert!(controller.confirming_retry(), "{name}"),
                "failed-limit-jobs" => {
                    assert!(state.retry_at(1, crate::agent::types::unix_now()).is_some(), "{name}");
                    assert!(state.retry_harnesses().is_empty(), "{name}");
                }
                "failed-limit" | "failed-limit-held" => {
                    let held = name == "failed-limit-held";
                    assert_eq!(state.retry_wait(1).is_some(), held, "{name}");
                    assert_eq!(
                        state.retry_at(1, crate::agent::types::unix_now()).is_none(),
                        held,
                        "{name}"
                    );
                    let options = state.retry_harnesses();
                    assert_eq!(options.len(), 1, "{name}");
                    assert_eq!(options[0].config.id, "opencode", "{name}");
                }
                "failed-queued" => {
                    assert!(state.queue_waits_for_person() && state.result_waits_behind(1), "{name}");
                }
                "first-run-no-harness" => assert!(state.needs_first_run_card() && state.no_harness(), "{name}"),
                "viewed-reply" => {
                    let turn = &state.turns()[0];
                    let placed = turn.reply_videos().within(&turn.answer);
                    assert_eq!(placed.len(), 2);
                    assert_eq!(placed[0].caption(), "Launch times by day");
                    let work = turn.work_pictures(None, &turn.acts);
                    assert_eq!(work.len(), 1);
                    assert!(work[0].in_reply.is_some());
                }
                "viewed-image" | "viewed-images" | "viewed-image-removed" | "viewed-image-full" => {
                    let turn = &state.turns()[0];
                    let shown = pictures_of_run(&turn.acts, &[]).len();
                    let looks = turn.acts.iter().flat_map(|act| &act.viewed_images).count();
                    let expected = match name {
                        "viewed-image" | "viewed-image-full" => (1, 1),
                        "viewed-images" => (16, 17),
                        _ => (2, 2),
                    };
                    assert_eq!((shown, looks), expected, "{name}");
                    assert!(matches!(turn.timeline()[0], TimelineItem::WorkBurst { .. }), "{name}");
                    let full = controller.image_limit_notice_in_view("settings-wide.png").is_some();
                    assert_eq!(full, name == "viewed-image-full", "{name}");
                    assert!(controller.pictures_refused_in_view().is_none(), "{name}");
                }
                "video" | "video-no-still" | "video-long-name" | "video-failed" => {
                    let turn = &state.turns()[0];
                    let timeline = turn.timeline();
                    let [TimelineItem::WorkBurst { .. }, TimelineItem::Prose(answer)] = timeline[..] else {
                        panic!("{name}: {timeline:?}")
                    };
                    let videos = turn.reply_videos();
                    let shown = videos.within(answer);
                    assert_eq!(shown.len(), turn.videos.len(), "{name}");
                    let stills = shown.iter().filter_map(|video| video.card.video.still.as_ref());
                    for still in stills.clone() {
                        assert!(
                            crate::drawer::selection::video_still(&still.png_base64).is_some(),
                            "{name}"
                        );
                    }
                    assert_eq!(
                        (shown.len(), stills.count()),
                        (if name == "video" { 1 } else { 2 }, 1),
                        "{name}"
                    );
                    let ready = shown.iter().all(|video| video.card.launch == ImageLaunch::Ready);
                    assert_eq!(ready, name != "video-failed", "{name}");
                }
                "viewed-images-subagent" => {
                    let turn = &state.turns()[0];
                    assert!(controller.open_subagent_showing().is_some(), "{name}");
                    assert!(pictures_of_run(&turn.acts, &[]).is_empty(), "{name}");
                    assert_eq!(pictures_of_run(&turn.subagents[0].acts, &[]).len(), 5, "{name}");
                }
                "list" | "list-menu" | "list-menu-copy" | "list-rename" => assert!(state.list_view(), "{name}"),
                "project-list" | "project-activity" => {
                    assert!(state.list_view());
                    let drafts = controller.render_snapshot().unsent_threads;
                    assert_eq!(drafts.len(), 1);
                    assert_eq!(drafts[0].project.as_ref().unwrap().id, "book");
                    assert_eq!(drafts[0].text, "Check the closing paragraph");
                    let activity = crate::drawer::rows::Activity::all(state.threads(), controller.stopping_threads());
                    let extra = usize::from(name == "project-activity");
                    assert_eq!(
                        (activity.waiting.len(), activity.working.len(), activity.queued.len()),
                        (2, 1 + extra, extra)
                    );
                    use crate::drawer::rows::ActivityTarget;
                    let [ActivityTarget::Request(first), ActivityTarget::Request(second)] = activity.waiting.as_slice()
                    else {
                        unreachable!()
                    };
                    assert_eq!(first.request, second.request);
                    assert_ne!(first.thread, second.thread);
                }
                "list-delete" => {
                    assert!(controller.confirm_delete(), "{name}");
                    assert_eq!(
                        controller.render_snapshot().delete_target.as_deref(),
                        Some("t-long"),
                        "{name}"
                    );
                }
                "list-guidance" | "list-guidance-all" | "list-guidance-off" => {
                    let thread = if name == "list-guidance-off" {
                        "t-long"
                    } else {
                        "t-image"
                    };
                    let Some(crate::agent::GuidanceRead::Ready { guidance, all }) = controller.guidance(thread) else {
                        panic!("{name}")
                    };
                    let row = controller.state().threads().iter().find(|row| row.thread == thread);
                    let instance = row.and_then(|row| row.instance.as_deref()).unwrap();
                    assert_eq!(guidance.harnesses[0].instance, instance, "{name}");
                    let crate::agent::AgentEvent::Instances(known) = super::fixtures::instances() else {
                        panic!("{name}")
                    };
                    let known = known.instances.iter().find(|known| known.config.id == instance);
                    let offered = guidance.capabilities.as_ref().unwrap();
                    assert_eq!(known.unwrap().config.enabled, !offered.tools.is_empty(), "{name}");
                    assert_eq!(*all, name == "list-guidance-all");
                    assert!(guidance.started.as_ref().unwrap().changed);
                }
                "delegates-editing" => {
                    let tasks = &state.turns()[1].tasks;
                    let limited: Vec<_> = tasks.iter().map(|task| task.access.limited()).collect();
                    assert_eq!(limited, [true, false, false]);
                    assert_eq!(tasks.iter().filter(|task| task.why.is_some()).count(), 1);
                    assert_eq!(tasks.iter().filter(|task| !task.overlaps.is_empty()).count(), 2);
                    let changes = tasks.iter().filter_map(|task| task.changes.as_deref());
                    assert!(changes.clone().any(|changes| !changes.reported.is_empty()));
                    assert!(changes.clone().any(|changes| !changes.unattributed.is_empty()));
                }
                "delegates-waiting"
                | "delegates-waiting-held"
                | "delegates-waiting-message"
                | "delegates-project-queue" => {
                    use crowbar_protocol::lever::RecoveryAction;
                    let [first, second] = state.turns() else {
                        panic!("{name}")
                    };
                    assert!(first.tasks[1].never_started() && first.tasks[1].child.is_none());
                    assert!(second.tasks[2].waits_to_start() && second.tasks[2].child.is_none());
                    if name == "delegates-project-queue" {
                        let project = controller.project().get("tide").unwrap();
                        assert_eq!(state.open_thread_project(), Some(project.id.as_str()));
                        assert_eq!(state.open_thread_summary().unwrap().cwd, project.primary);
                        assert_eq!(project.name, "Tide");
                        assert!(second.tasks[2].after.is_empty());
                        assert_eq!(second.tasks[2].project_limit, Some(2));
                        assert_eq!(
                            second
                                .tasks
                                .iter()
                                .filter(|task| task.child.is_some() && task.state.is_active())
                                .count(),
                            2
                        );
                    }
                    let held = name == "delegates-waiting-held";
                    let close = RecoveryAction::ReturnResults {}.request("parent", &second.tasks);
                    assert_eq!(close.is_some(), held, "{name}");
                }
                "delegate-copies" | "delegate-copies-done" | "delegate-copy-refused" => {
                    use crowbar_protocol::lever::TaskState;
                    let tasks = &state.turns()[0].tasks;
                    let made = |task: &crowbar_protocol::lever::TaskSummary| {
                        task.copy.as_ref().is_some_and(|copy| copy.made.is_some())
                    };
                    let made: Vec<_> = tasks.iter().map(made).collect();
                    let ended = tasks.iter().all(|task| !task.state.is_active());
                    let refused = tasks.iter().filter(|task| task.state == TaskState::Refused).count();
                    let expected = match name {
                        "delegate-copies" => (vec![true, true, false, false, false], false, 0),
                        "delegate-copies-done" => (vec![true, true, false], true, 0),
                        _ => (vec![true, false, false], false, 1),
                    };
                    assert_eq!((made, ended, refused), expected, "{name}");
                }
                "delegate-copies-preparing" => {
                    let turn = &state.turns()[0];
                    assert!(turn.tasks.is_empty() && turn.notes[0].progress);
                }
                "delegate-copy-child" | "delegate-copy-stale" | "delegate-copy-recheck" => {
                    let snapshot = controller.render_snapshot();
                    let facts = snapshot.own_copy_facts.unwrap();
                    assert!(
                        facts.contains("Made from: Current work\nLeft out 3 ignored items"),
                        "{facts}"
                    );
                    assert_eq!(
                        snapshot.task_evidence.is_some(),
                        name != "delegate-copy-child",
                        "{name}"
                    );
                    let asks = controller
                        .current_draft()
                        .contains("Read there and change nothing in it.");
                    assert_eq!(asks, name == "delegate-copy-recheck", "{name}");
                }
                "delegate-system-child" => {
                    let copy = state.task_parent().unwrap().system_copy.as_ref().unwrap();
                    assert_eq!(copy.owner.as_deref(), state.thread());
                }
                "delegate-system-selection" | "delegate-system-recovery" | "delegate-system-kept" => {
                    let task = &state.turns()[0].tasks[0];
                    let copy = task.system_copy.as_ref().unwrap();
                    assert_eq!(copy.id.as_deref(), Some("c-7f3a91d2"));
                    assert_eq!(task.child.is_none(), name == "delegate-system-kept");
                }
                "delegate-system-placement" => {
                    let ask = controller.pending_ask().unwrap();
                    let crate::agent::PendingAskKind::Request { request, .. } = &ask.kind else {
                        panic!("{name}")
                    };
                    assert!(request.gives_work());
                    assert!(request.answers.iter().any(|choice| choice.answer == "in-system-copy"));
                }
                "delegate-copy-ask" => {
                    let ask = controller.pending_ask().unwrap();
                    let crate::agent::PendingAskKind::Request { request, .. } = &ask.kind else {
                        panic!("{name}")
                    };
                    assert!(request.gives_work() && request.answers.len() == 3, "{name}");
                }
                "delegate-editing"
                | "delegate-test-editing"
                | "delegate-question-editing"
                | "delegate-approval-editing"
                | "delegate-mode"
                | "delegate-mode-independent"
                | "delegate-mode-refused" => {
                    let parent = state.task_parent().unwrap();
                    assert!(!parent.access.limited());
                    assert_eq!(state.mode_locked(), name.ends_with("-editing"));
                    assert_eq!(
                        controller.pending_question().is_some(),
                        name == "delegate-question-editing"
                    );
                    assert_eq!(parent.independent, name == "delegate-mode-independent");
                    assert_eq!(state.picker_modes(), ["ask-first", "full-access", "plan"]);
                    let snapshot = controller.render_snapshot();
                    let approval = name == "delegate-approval-editing";
                    assert_eq!(snapshot.overlaps().len(), if approval { 3 } else { 1 });
                    for warning in snapshot.overlaps() {
                        assert_ne!(Some(warning.thread.as_str()), state.thread());
                    }
                    if approval {
                        assert!(matches!(
                            controller.pending_ask().unwrap().kind,
                            crate::agent::PendingAskKind::Request { .. }
                        ));
                    }
                    assert_eq!(state.error().is_some(), name == "delegate-mode-refused");
                }
                "delegates-nested" | "delegates-nested-list" => {
                    let said: Vec<_> = state.turns()[0]
                        .tasks
                        .iter()
                        .map(|task| task.delegates_status().unwrap())
                        .collect();
                    assert_eq!(
                        said,
                        [
                            "Waiting for 2 delegates",
                            "1 delegate working",
                            "Waiting for 1 delegate"
                        ]
                    );
                    assert_eq!(state.list_view(), name == "delegates-nested-list");
                }
                "delegate-order" => {
                    let snapshot = controller.render_snapshot();
                    let said = |tasks: &[crowbar_protocol::lever::TaskSummary]| tasks[0].delegates_status();
                    let above = &snapshot.parent_state.as_ref().unwrap().turns()[0].tasks;
                    assert_eq!(said(above).as_deref(), Some("Waiting for 1 delegate"));
                    let tasks = &state.turns()[0].tasks;
                    assert_eq!(
                        tasks
                            .iter()
                            .map(crowbar_protocol::lever::TaskSummary::waits_to_start)
                            .collect::<Vec<_>>(),
                        [false, false, true]
                    );
                }
                "delegate-result-held" => {
                    assert!(state.list_view());
                    let owners: Vec<_> = state
                        .threads()
                        .iter()
                        .filter(|row| row.result_on_hold)
                        .map(|row| row.thread.as_str())
                        .collect();
                    assert_eq!(owners, ["restart"]);
                    assert!(state.threads().iter().all(|row| !row.waiting && !row.working));
                }
                "delegate-order-held" => {
                    let snapshot = controller.render_snapshot();
                    let above = &snapshot.parent_state.as_ref().unwrap().turns()[0].tasks;
                    assert_eq!(above[0].state, crowbar_protocol::lever::TaskState::Interrupted);
                    let tasks = &state.turns()[0].tasks;
                    let close = crowbar_protocol::lever::RecoveryAction::ReturnResults {};
                    assert!(close.request("restart", tasks).is_some());
                    assert_eq!(
                        tasks[2].wait_status().as_deref(),
                        Some("Ready to start. Decide about this thread’s unfinished task or this group to go on.")
                    );
                }
                "delegate-waiting" | "delegate-grandchild" => {
                    let snapshot = controller.render_snapshot();
                    let parent = snapshot.parent_state.as_ref().unwrap();
                    assert_eq!(parent.thread(), state.beside_parent(), "{name}");
                    assert_eq!(parent.task_parent().is_some(), name == "delegate-grandchild");
                    assert!(state.can_stop(), "{name}");
                }
                "delegates" | "delegates-done" | "delegates-failed" => {
                    assert_eq!(state.turns()[1].tasks.len(), 3, "{name}");
                }
                "delegates-paired" | "delegates-paired-stop" => {
                    use crowbar_protocol::lever::{FleetTaskState::*, TaskSummary};
                    let tasks = &state.turns()[1].tasks;
                    assert!(tasks.iter().all(|task| task.child.is_none()));
                    let statuses: Vec<_> = tasks
                        .iter()
                        .map(|task| task.fleet.as_deref().unwrap().status().unwrap())
                        .collect();
                    assert!(tasks[0].excerpt.is_some());
                    if name == "delegates-paired-stop" {
                        assert_eq!(statuses, [Done, Stopping, Stopping]);
                        assert_eq!(TaskSummary::group_status(tasks), Some("Stopping group"));
                        assert!(!tasks.iter().any(TaskSummary::can_stop_group));
                    } else {
                        assert_eq!(statuses, [Done, Unconfirmed, Question]);
                        assert!(tasks[2].waiting && tasks[2].can_stop_group());
                    }
                }
                "delegate-paired-decision" => {
                    use crowbar_protocol::lever::{FleetTaskState, FleetTaskView};
                    let tasks = &state.turns()[1].tasks;
                    assert_eq!(tasks.len(), 1);
                    let task = &tasks[0];
                    assert!(task.waiting && task.can_stop_group() && task.child.is_none());
                    assert!(matches!(
                        task.fleet.as_deref(),
                        Some(FleetTaskView::Outgoing {
                            handoff: true,
                            state: FleetTaskState::LocalDecision,
                            ..
                        })
                    ));
                }
                "delegate-paired-child" => {
                    let parent = state.task_parent().unwrap();
                    assert_eq!(parent.fleet.as_deref().unwrap().location(), "From Book · CCCCCCCC");
                    assert_eq!(parent.thread, "parent");
                    assert!(controller.render_snapshot().parent_state.is_some());
                }
                "delegates-retrying" | "delegates-retry-spent" => {
                    let status: Vec<_> = state.turns()[1]
                        .tasks
                        .iter()
                        .map(crowbar_protocol::lever::TaskSummary::retry_status)
                        .collect();
                    let expected = if name == "delegates-retrying" {
                        [None, Some("Trying again, attempt 2 of 3"), Some("Attempt 2 of 3")]
                    } else {
                        [
                            Some("Finished on attempt 2"),
                            Some("Tried 3 times. No prompt was sent."),
                            None,
                        ]
                    };
                    assert_eq!(status, expected.map(|text| text.map(str::to_owned)), "{name}");
                }
                "delegate-child-retrying" => {
                    let snapshot = controller.render_snapshot();
                    assert!(snapshot.assignment(1).unwrap().waits_to_retry(), "{name}");
                    assert!(!state.turns()[0].has_agent_activity(), "{name}");
                }
                "role-picker" | "team-picker" | "team-return" | "team-manage" => {
                    assert_eq!(state.instance_unusable(), None, "{name}");
                    assert!(state.can_send(), "{name}");
                    let expected = match name {
                        "role-picker" => "role:reviewer",
                        "team-picker" => "team:second-look",
                        "team-return" => "return:t-first",
                        _ => "member:researcher",
                    };
                    let menu = controller.render_snapshot().menu.unwrap();
                    assert!(menu.items.iter().any(|item| item.id == expected), "{name} {menu:?}");
                    if name == "team-manage" {
                        for (role, model, access) in [
                            ("researcher", "Astra", "Ask first"),
                            ("reviewer", "GPT-5.4", "Read-only commands"),
                        ] {
                            let id = format!("member:{role}");
                            let item = menu.items.iter().find(|item| item.id == id).unwrap();
                            assert!(item.detail.contains(access), "{item:?}");
                            assert!(item.label.contains(model) && item.detail.contains("high"), "{item:?}");
                        }
                    }
                }
                "delegate-picker" | "delegate-empty" => {
                    assert!(state.delegate_targets_known());
                    let menu = controller.render_snapshot().menu.unwrap();
                    if name == "delegate-empty" {
                        assert!(menu.note.as_deref().is_some_and(|note| note.contains("No harness")));
                    } else {
                        assert_eq!(state.delegate_capacity().unwrap().available, 2);
                        let access: Vec<_> = menu.items.iter().map(|item| item.detail.as_str()).collect();
                        assert_eq!(access[1], "Ask first");
                        assert_eq!(access[2], "Read-only commands · No project edits");
                    }
                }
                "delegate-ask" | "delegate-ask-group" | "delegate-paired-ask" => {
                    let ask = controller.pending_ask().unwrap();
                    let crate::agent::PendingAskKind::Request { request, .. } = &ask.kind else {
                        panic!("{name}")
                    };
                    assert!(request.gives_work(), "{name}");
                }
                "delegates-interrupted"
                | "delegates-uncertain"
                | "delegates-repeat-failed"
                | "delegates-repeat-stopped"
                | "delegates-continuing"
                | "delegates-resumed"
                | "delegates-saved"
                | "delegates-return-interrupted"
                | "delegates-stopped" => {
                    use crowbar_protocol::lever::{RecoveryAction, RecoveryState, TaskState};
                    let tasks = &state.turns()[1].tasks;
                    assert_eq!(tasks[0].state, TaskState::Done);
                    let unsent = RecoveryAction::ResumeRemaining {};
                    let left = tasks.iter().filter(|task| unsent.selects(task)).count();
                    assert_eq!(
                        left,
                        match name {
                            "delegates-interrupted" => 2,
                            "delegates-uncertain" | "delegates-continuing" => 1,
                            _ => 0,
                        },
                        "{name}"
                    );
                    assert_eq!(controller.confirming_repeat(), name == "delegates-uncertain", "{name}");
                    if name == "delegates-uncertain" {
                        assert_eq!(tasks[2].child.as_ref().unwrap().turn, 2);
                        assert_eq!(tasks[2].progress_turn, Some(1));
                    }
                    if matches!(name, "delegates-repeat-failed" | "delegates-repeat-stopped") {
                        assert!(
                            tasks[1..]
                                .iter()
                                .all(|t| t.dispatch_warning().is_some() && RecoveryAction::for_task(t).is_none())
                        );
                        assert_eq!(tasks[1].state, TaskState::Failed);
                        assert_eq!(tasks[1].child.is_none(), name == "delegates-repeat-stopped");
                        assert_eq!(
                            tasks[2].state,
                            if name == "delegates-repeat-stopped" {
                                TaskState::Stopped
                            } else {
                                TaskState::Failed
                            }
                        );
                        assert!(tasks[1..].iter().filter_map(|t| t.child.as_ref()).all(|c| c.turn == 2));
                        assert!(tasks[2].child.is_some());
                        assert!(tasks[1].activity.is_none() && tasks[1].progress_turn.is_none());
                        assert_eq!(tasks[2].progress_turn, Some(1));
                        assert!(state.turns()[2].from_task);
                    }
                    assert_eq!(
                        RecoveryAction::ReturnResults {}.request("parent", tasks).is_some(),
                        matches!(
                            name,
                            "delegates-interrupted" | "delegates-uncertain" | "delegates-saved"
                        ),
                        "{name}"
                    );
                    if name == "delegates-return-interrupted" {
                        assert_eq!(
                            tasks[0].recovery.unwrap().state,
                            RecoveryState::ReturnInterrupted { turn: 3 }
                        );
                        assert!(state.turns()[2].from_task);
                    }
                    if name == "delegates-resumed" {
                        assert!(tasks[1].state.is_active() && tasks[2].waiting);
                    }
                    if name == "delegates-stopped" {
                        assert_eq!(tasks[0].recovery.unwrap().state, RecoveryState::Suppressed);
                    }
                }
                "delegate-finding" | "delegate-stale" | "delegate-proof" | "delegate-recheck" | "delegate-unknown" => {
                    let display = controller.render_snapshot();
                    assert_eq!(display.task_evidence.as_deref().unwrap().task, "restart");
                    assert_eq!(
                        display.task_details,
                        matches!(name, "delegate-proof" | "delegate-recheck")
                    );
                    assert_eq!(display.unedited_recheck, name == "delegate-recheck");
                    if name == "delegate-recheck" {
                        assert_eq!(display.state.thread(), Some("restart"));
                        assert!(display.draft.contains("A restart resets the retry count."));
                    }
                }
                "subagent-workflow" | "subagent-waiting" | "subagent-reader" | "subagent-read-only"
                | "subagent-message" => {
                    assert!(state.instance_unusable().is_none());
                    let (turn, reader) = state.find_subagent("red").unwrap();
                    let controls = reader.controls.as_ref().unwrap();
                    assert_eq!(controls.steer, name == "subagent-message");
                    assert_eq!(controls.stop, name != "subagent-read-only");
                    assert_eq!(
                        controller.open_subagent_showing(),
                        (!matches!(name, "subagent-workflow" | "subagent-waiting")).then_some("red")
                    );
                    if matches!(name, "subagent-workflow" | "subagent-waiting" | "subagent-reader") {
                        assert_eq!(turn.subagents.len(), 3);
                        assert_eq!(reader.parent.as_deref(), Some("survey"));
                        assert_eq!(
                            turn.requests
                                .iter()
                                .any(|request| request.subagent.as_deref() == Some("red")),
                            name == "subagent-waiting"
                        );
                    }
                }
                "subagent-work"
                | "subagent-work-open"
                | "subagent-work-folded"
                | "subagent-prompt"
                | "subagent-prompt-whole" => {
                    let snapshot = controller.render_snapshot();
                    let (turn, sub) = state
                        .find_subagent(controller.open_subagent_showing().unwrap())
                        .unwrap();
                    let footer = sub.live_footer(turn).unwrap();
                    let timeline = sub.timeline_settled(turn, Some(&footer));
                    let prompts = timeline
                        .iter()
                        .filter(|item| matches!(item, TimelineItem::Prompt { .. }));
                    assert_eq!(prompts.count(), 2, "{name}");
                    assert_eq!(footer.act.map(|act| act.id.as_str()), Some("sw-7"), "{name}");
                    let whole = match name {
                        "subagent-prompt" => Some(false),
                        "subagent-prompt-whole" => Some(true),
                        _ => None,
                    };
                    assert_eq!(snapshot.open_briefs.values().next().copied(), whole, "{name}");
                    assert_eq!(
                        snapshot.collapsed_subagent_footers.is_empty(),
                        name != "subagent-work-folded",
                        "{name}"
                    );
                }
                "delegate-brief" | "delegate-brief-whole" => {
                    let snapshot = controller.render_snapshot();
                    let whole = snapshot.open_briefs.get(&crate::agent::controller::BriefPlace::Turn(1));
                    assert_eq!(whole, Some(&(name == "delegate-brief-whole")), "{name}");
                }
                "delegate-child" | "delegate-question" => {
                    assert!(controller.render_snapshot().parent_state.is_some(), "{name}");
                    assert_eq!(controller.pending_question().is_some(), name == "delegate-question");
                }
                "live-reasoning" => {
                    let snapshot = controller.render_snapshot();
                    assert!(snapshot.expanded_thoughts.contains("lr-thought-1"), "{name}");
                    let footer = state.turns()[0].live_footer().expect("live footer");
                    assert!(footer.thought.is_some() && footer.act.is_some(), "{name}");
                }
                "live-command-tail" => {
                    let snapshot = controller.render_snapshot();
                    assert!(snapshot.expanded_acts.contains("lc-cmd-1"), "{name}");
                    assert!(!snapshot.waits_folded, "{name}");
                    assert_eq!(state.turns()[0].waiting_commands().len(), 1, "{name}");
                }
                "live-compaction" => {
                    let footer = state.turns()[0].live_footer().expect("live footer");
                    assert!(footer.compaction.is_some(), "{name}");
                }
                "waits-one" => {
                    let saved = state.waits_of("t-site");
                    assert_eq!(saved.len(), 1);
                    assert_eq!(
                        saved[0].note.as_deref(),
                        Some("Check the site's backup log and report any failures.")
                    );
                    assert!(controller.render_snapshot().waits_folded);
                }
                "waits" => {
                    assert_eq!(state.waits_of("t-site").len(), 3, "{name}");
                    assert!(!controller.render_snapshot().waits_folded, "{name}");
                }
                "waits-folded" => {
                    assert_eq!(state.waits_of("t-site").len(), 3, "{name}");
                    assert!(controller.render_snapshot().waits_folded, "{name}");
                }
                "waits-many" => {
                    assert_eq!(state.waits_of("t-site").len(), 8, "{name}");
                    assert!(!controller.render_snapshot().waits_folded, "{name}");
                }
                "waits-list" => {
                    assert!(state.list_view(), "{name}");
                    assert_eq!(state.waits_note("t-site").as_deref(), Some("3 waits, 1 held"), "{name}");
                }
                "empty" | "share-clipboard-menu" => assert!(state.turns().is_empty() && !state.list_view(), "{name}"),
                "offline" => assert!(!state.connected(), "{name}"),
                "commands" | "models" => assert!(controller.menu().is_some(), "{name}"),
                "picker" => assert_eq!(state.shown_mode().as_deref(), Some("full-access"), "{name}"),
                "picker-instances" => assert_eq!(state.enabled_instances().len(), 2, "{name}"),
                "picker-claude" => {
                    assert_eq!(state.active_instance(), Some("claude-code"), "{name}");
                    assert_eq!(state.modes().len(), 5, "{name}");
                    assert_eq!(state.switches_on().collect::<Vec<_>>(), ["Ultracode"], "{name}");
                }
                "picker-move" => {
                    assert_eq!(state.active_instance(), Some("claude-code"), "{name}");
                    assert!(state.picker_offers("opencode"), "{name}");
                    assert_eq!(state.mode_after_move("opencode"), Some("ask-first"), "{name}");
                }
                "thread-moved" => {
                    assert_eq!(state.moves().len(), 1, "{name}");
                    assert!(state.pending_move().is_some(), "{name}");
                    assert!(state.can_send(), "{name}");
                }
                "thread-instance-off" => {
                    assert_eq!(
                        state.instance_unusable(),
                        Some(crate::agent::InstanceUnusable::Off {
                            name: "Claude Work".into()
                        }),
                        "{name}"
                    );
                    assert!(!state.can_send(), "{name}");
                    assert_eq!(
                        controller.composer_placeholder(),
                        "Claude Work is off — pick another harness below to continue",
                        "{name}"
                    );
                }
                "thread-instance-removed" => {
                    assert_eq!(
                        state.instance_unusable(),
                        Some(crate::agent::InstanceUnusable::Removed {
                            name: "Gemini CLI".into()
                        }),
                        "{name}"
                    );
                    assert!(!state.can_send(), "{name}");
                    assert_eq!(
                        controller.composer_placeholder(),
                        "Gemini CLI was removed — pick another harness below to continue",
                        "{name}"
                    );
                }
                "thread-no-harness" => {
                    assert_eq!(
                        state.instance_unusable(),
                        Some(crate::agent::InstanceUnusable::NoInstanceOn),
                        "{name}"
                    );
                    assert!(!state.can_send(), "{name}");
                    assert_eq!(
                        controller.composer_placeholder(),
                        "No harness is on — open Lever Settings",
                        "{name}"
                    );
                }
                "request-question" => {
                    let req = &state.turns()[0].requests[0];
                    assert_eq!(req.kind, "question", "{name}");
                    assert_eq!(req.questions.len(), 2, "{name}");
                    let pq = controller.render_snapshot().pending_question.expect("pending question");
                    assert_eq!(pq.question_index, 0);
                }
                "request-question-multi" => {
                    let pq = controller.render_snapshot().pending_question.expect("pending question");
                    assert_eq!(pq.question_index, 1);
                    assert_eq!(pq.selected_options, vec!["Retry backoff"]);
                    assert!(pq.is_complete);
                }
                "request-plan" => {
                    let req = &state.turns()[0].requests[0];
                    assert_eq!(req.kind, "plan", "{name}");
                }
                "request-thread" | "request-thread-chosen" | "request-thread-read" => {
                    let ask = controller.render_snapshot().pending_ask;
                    let waits = ask.is_some_and(|ask| ask.thread_request().is_some());
                    assert_eq!(waits, name != "request-thread-read", "{name}");
                }
                "request-act" => {
                    let req = &state.turns()[0].requests[0];
                    let card = req.action_card(|_| None).expect("an action");
                    assert_eq!(card.fields.len(), 1, "{name}");
                }
                "request-warning" | "request-scope" => {
                    let req = &state.turns()[0].requests[0];
                    assert_eq!(req.answers.len(), 4);
                    let label = req.answers[1].label();
                    assert_eq!(label.contains('\n'), name == "request-warning");
                    if name == "request-scope" {
                        assert!(label.contains("rest of this session"));
                    }
                }
                "request-note" | "request-note-long" => {
                    let ask = controller.render_snapshot().pending_ask;
                    assert!(ask.is_some_and(|ask| ask.note_request().is_some()), "{name}");
                }
                "action-notice" => assert!(controller.state().list_view(), "{name}"),
                "notes"
                | "notes-empty"
                | "note-changed"
                | "project"
                | "project-name"
                | "project-folder"
                | "project-clone"
                | "project-clone-parent"
                | "project-actions"
                | "action-review"
                | "action-running"
                | "action-failed" => {
                    assert!(controller.project_form_open(), "{name}");
                }
                "draft-folder" | "draft-writers" | "draft-unchecked" | "draft-copying" | "draft-copy-failed"
                | "draft-copy" | "draft-recovery" => {
                    use crate::agent::controller::DraftPlace;
                    let work = controller.render_snapshot().work_place.unwrap();
                    let reached = match work.workspace.place {
                        DraftPlace::Folder if work.unchecked.is_some() => "draft-unchecked",
                        DraftPlace::Folder => ["draft-folder", "draft-writers"][usize::from(work.others.is_some())],
                        DraftPlace::Copying(_) => "draft-copying",
                        DraftPlace::Failed { .. } => "draft-copy-failed",
                        DraftPlace::Copy(copy)
                            if matches!(copy.start, crowbar_protocol::lever::CopyStart::RecoveryPoint(_)) =>
                        {
                            "draft-recovery"
                        }
                        DraftPlace::Copy(_) => "draft-copy",
                    };
                    assert_eq!(reached, name);
                }
                "folder-picker" | "folder-picker-plain" => {
                    let picker = controller.render_snapshot().folder_picker.unwrap();
                    assert!(!picker.busy() && !picker.copies.is_empty(), "{name}");
                    assert_eq!(picker.folder.unwrap().git.is_some(), name == "folder-picker", "{name}");
                }
                "delete" => assert!(controller.confirm_delete(), "{name}"),
                "closing" | "closing-many" | "closing-list" | "closing-paused" => {
                    assert!(state.threads().iter().any(|row| row.closing.is_some()), "{name}");
                }
                "quotes-one" => assert_eq!(controller.render_snapshot().staged_quotes.len(), 1, "{name}"),
                "quotes-mixed" | "quote-edit" | "quote-edit-words" => {
                    assert_eq!(controller.render_snapshot().staged_quotes.len(), 3, "{name}");
                }
                "quotes-clear" | "quotes-undo" => {
                    let snapshot = controller.render_snapshot();
                    let removed = if name == "quotes-clear" { 3 } else { 1 };
                    assert_eq!(snapshot.removed_quotes, removed, "{name}");
                    assert_eq!(snapshot.staged_quotes.len(), 3 - removed, "{name}");
                }
                "quotes-many" | "quotes-all" | "quote-edit-pictures" => {
                    assert_eq!(controller.render_snapshot().staged_quotes.len(), 6, "{name}");
                }
                _ => assert!(!state.turns().is_empty(), "{name}"),
            }
        }
    }

    #[test]
    fn each_bar_scene_parses_and_an_unknown_one_is_refused() {
        for name in BAR_SCENES {
            let ok = bar_options(vec![name.into(), "--theme".into(), "light".into()]).unwrap();
            assert_eq!(ok.scene, name);
            assert_eq!(ok.theme.id, "nullkeel-light");
            let snapshot = bar_snapshot(name);
            let expected_title = if name == "minimized" { "" } else { "foot — ~/src" };
            assert_eq!(snapshot.active.title, expected_title, "{name}");
            let threads = snapshot.clients.iter().filter(|c| c.thread.is_some()).count();
            assert_eq!(threads == 0, name == "plain", "{name}");
            assert_eq!(snapshot.visiting.is_some(), name == "visiting", "{name}");
        }
        assert!(bar_options(vec![]).is_err());
        assert!(bar_options(vec!["nowhere".into()]).is_err());
        assert!(bar_options(vec!["plain".into(), "--width".into(), "900".into()]).is_err());
        assert!(bar_options(vec!["plain".into(), "--display-width".into(), "1280".into()]).is_ok());
    }

    #[test]
    fn the_bar_knows_the_built_in_themes_with_the_chosen_one_active() {
        for (theme, id) in [
            ("dark", "nullkeel-dark"),
            ("light", "nullkeel-light"),
            ("warm-paper", "warm-paper"),
        ] {
            let catalog = bar_theme_catalog(&built_in_theme(theme).unwrap());
            assert_eq!(catalog.themes.len(), crowbar_theme::BUILTIN_THEME_IDS.len());
            assert_eq!(catalog.active.theme_id, id);
            assert_eq!(catalog.active.background.as_deref(), Some("signal-feather.png"));
            assert_eq!(
                catalog.shipped_backgrounds,
                ["signal-feather.png", "nightwatch.png", "quiet-signal.png"]
            );
        }
    }

    #[test]
    fn each_dock_scene_parses_and_populates_expected_windows() {
        for name in DOCK_SCENES {
            let ok = dock_options(vec![name.into(), "--theme".into(), "light".into()]).unwrap();
            assert_eq!(ok.scene, name);
            assert_eq!(ok.theme.id, "nullkeel-light");
            let snapshot = dock_snapshot(name);
            let apps = dock_apps();
            let mut dock = crate::dock::Dock::default();
            dock.reconcile(&apps, &snapshot.clients);
            assert!(!dock.minimized_order.is_empty(), "{name}");
            if name == "overflow" {
                assert!(dock.minimized_order.len() > crate::dock::MAX_SHELF_ICONS);
            }
        }
        assert!(dock_options(vec![]).is_err());
        assert!(dock_options(vec!["nowhere".into()]).is_err());
        assert!(dock_options(vec!["shelf".into(), "--display-width".into(), "1280".into()]).is_ok());
    }

    #[test]
    fn an_unknown_scene_or_flag_is_refused() {
        assert!(options(vec![]).is_err());
        assert!(options(vec!["nowhere".into()]).is_err());
        assert!(options(vec!["thread".into(), "--theme".into(), "plaid".into()]).is_err());
        assert!(options(vec!["project-list".into(), "--text".into(), "smallest".into()]).is_err());
        assert!(
            options(vec!["project-list".into(), "--text".into(), "large".into()])
                .unwrap()
                .large_text
        );
        let ok = options(vec!["thread".into(), "--theme".into(), "light".into()]).unwrap();
        assert_eq!(ok.theme.id, "nullkeel-light");
    }
}
