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

use anyhow::{Context as _, bail};
use crowbar_ipc::protocol::DesktopWindow;
use gpui::{layer_shell::Anchor, layer_shell::*, *};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use super::{DrawerPlace, apply_effects_from_app, handle_agent_event, place, summoned};
use crate::{
    agent::{
        AgentController, AgentEffect, AgentEvent, AgentIntent, AgentViewSnapshot, ShareAudit, ShareRequest,
        ThreadAction,
        types::{
            Act, ActState, CommandInfo, DesktopContext, DirEntry, DirListing, EffortInfo, ModeInfo, ModelInfo, Note,
            Offer, Queued, Request, RequestAnswer, RequestQuestion, RequestQuestionOption, RequestState, ResumedThread,
            StatusInfo, Steer, Subagent, SubagentMessage, SubagentState, ThreadSummary, Turn, TurnState, WaitWire,
            unix_now,
        },
    },
    appearance::{Preferences, Theme},
    catalog::AppEntry,
    chrome, composer,
    compositor::{ActiveWindowUse, Client, CompositorClient, ShareAllowance, Snapshot, Summon, Workspace},
    events,
    launcher_client::LauncherClient,
    ui::{self, Assets, BAR_HEIGHT, Model, layer, layer_with_margin},
    unlock::UnlockClient,
};

/// A view that draws nothing.
struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The scenes, by name.
pub const SCENES: [&str; 37] = [
    "thread",
    "request",
    "request-act",
    "request-question",
    "request-question-multi",
    "request-plan",
    "share",
    "share-menu",
    "share-clipboard-menu",
    "share-both",
    "share-use",
    "share-use-menu",
    "mark-using",
    "list",
    "list-menu",
    "list-menu-copy",
    "list-rename",
    "list-delete",
    "empty",
    "first-run",
    "first-run-no-harness",
    "commands",
    "models",
    "picker",
    "picker-instances",
    "picker-claude",
    "trouble",
    "failed",
    "offline",
    "project",
    "project-name",
    "project-folder",
    "delete",
    "long",
    "waits",
    "waits-list",
    "waits-many",
];

const HOME: &str = "/home/crowbar";

/// What a scene does once the drawer is up.
enum Then {
    Event(Box<AgentEvent>),
    Intent(AgentIntent),
    Draft(&'static str),
    /// Bring up the picker of Model, effort, and mode.
    Picker,
    /// Bring up the menu of a thread's row at a place, with the menu of
    /// what to copy open beside it or not.
    ThreadMenu {
        thread: &'static str,
        at: (f32, f32),
        copy: bool,
    },
    /// Turn a thread's title into the field it is named in.
    Rename(&'static str),
    /// Take one of the project popup's ways.
    ProjectSource(&'static str),
    ProjectName(&'static str),
}

struct Scene {
    events: Vec<AgentEvent>,
    then: Vec<Then>,
}

struct Options {
    scene: String,
    theme: Theme,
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
        theme: Theme::Dark,
        display_width: 1280.,
        top: false,
        width: None,
        window: false,
    };
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--theme" => {
                out.theme = match value.as_str() {
                    "dark" => Theme::Dark,
                    "light" => Theme::Light,
                    "warm-paper" => Theme::WarmPaper,
                    other => bail!("No theme {other}: dark, light, or warm-paper"),
                }
            }
            "--display-width" => out.display_width = value.parse().context("--display-width takes pixels")?,
            "--width" => out.width = Some(value.parse().context("--width takes pixels")?),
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

pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    let options = options(args)?;
    let scene = scene(&options.scene);
    let (tx, _rx) = events::channel();
    gpui_platform::application().with_assets(Assets).run(move |cx| {
        crowbar_ui::load_fonts(cx);
        crowbar_ui::bind_text_input_keys(cx);
        composer::bind(cx);
        ui::bind_keys(cx);

        let controller = AgentController::new(true);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        let preferences = Preferences {
            theme: options.theme,
            ..Default::default()
        };
        let model = cx.new(|_| {
            Model::new(
                preferences,
                controller,
                None,
                agent_view,
                tx,
                CompositorClient::disconnected(),
                LauncherClient::from_env(),
                UnlockClient::from_env(),
                None,
            )
        });
        model.update(cx, |m, _| {
            // The apps Base ships, not the ones on the machine drawing.
            m.apps = vec![AppEntry {
                id: "chromium.desktop".into(),
                name: "Chromium".into(),
                description: "Access the Internet".into(),
                path: "/usr/share/applications/chromium.desktop".into(),
                wm_class: "chromium-browser".into(),
                keywords: String::new(),
                icon_name: "chromium".into(),
            }];
            m.drawer_place = DrawerPlace {
                fraction: options
                    .width
                    .and_then(|width| place::fraction_for(options.display_width, width)),
                popped: options.window,
            };
        });
        // The shell always has its bar; the gallery has this, so that it
        // goes on while the surface moves between the drawer and a window.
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
                output: "Virtual-1".into(),
                thread: None,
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
                m.clock = "09:15".into();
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
                layer_with_margin(
                    "mark",
                    Layer::Overlay,
                    Anchor::TOP | Anchor::RIGHT,
                    188.,
                    28.,
                    Some(-1.),
                    Some((px(36.), px(12.), px(0.), px(0.))),
                    KeyboardInteractivity::None,
                ),
                move |_, cx| cx.new(|_| chrome::MarkOverlay { model: overlay_model }),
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
            let Some(window) = model.read(cx).agent_window else {
                break;
            };
            match then {
                Then::Event(event) => {
                    handle_agent_event(&model, *event, cx);
                }
                Then::Intent(intent) => {
                    let effects = model.update(cx, |m, _| m.agent.handle_intent(intent));
                    apply_effects_from_app(&model, effects, cx);
                }
                Then::Draft(text) => {
                    let _ = window.update(cx, |view, _, cx| {
                        view.input.update(cx, |input, cx| input.set_text(text, cx));
                    });
                }
                Then::Picker => {
                    let _ = window.update(cx, |view, window, cx| view.toggle_picker(window, cx));
                }
                Then::ThreadMenu { thread, at, copy } => {
                    let _ = window.update(cx, |view, window, cx| {
                        view.open_thread_menu(thread.into(), point(px(at.0), px(at.1)), window, cx);
                        if copy {
                            view.take_menu_item(super::rows::MenuItem::Copy, window, cx);
                        }
                    });
                }
                Then::Rename(thread) => {
                    let _ = window.update(cx, |view, window, cx| view.start_rename(thread.into(), window, cx));
                }
                Then::ProjectSource(source) => {
                    let _ = window.update(cx, |view, window, cx| view.project_pick(source, window, cx));
                }
                Then::ProjectName(text) => {
                    let _ = window.update(cx, |view, _, cx| {
                        view.project_name_input.update(cx, |input, cx| input.set_text(text, cx));
                    });
                }
            }
        }
        cx.refresh_windows();
        // The thread is laid out by now: settle where it shows from.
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

fn status(models_chosen: bool) -> StatusInfo {
    StatusInfo {
        lever_version: "0.2.0".into(),
        harness_started: true,
        harnesses: vec!["OpenCode".into()],
        harness_ids: vec!["opencode".into()],
        free_hosted_models: models_chosen,
        models_chosen,
        default_mode: Some("ask-first".into()),
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_error: None,
    }
}

fn connected(resumed: Option<ResumedThread>) -> AgentEvent {
    AgentEvent::Connected {
        status: status(true),
        resumed,
        preserved_thread: None,
        resume_error: None,
    }
}

fn model(id: &str, name: &str, provider: &str, provider_name: &str) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        name: name.into(),
        provider: Some(provider.into()),
        provider_name: Some(provider_name.into()),
        starred: false,
        added: false,
    }
}

fn offer() -> AgentEvent {
    AgentEvent::Offer(Offer {
        instance: None,
        supported: true,
        models: vec![
            model("zen/big-pickle", "Big Pickle", "zen", "OpenCode Zen"),
            model("zen/grok-code", "Grok Code Fast", "zen", "OpenCode Zen"),
            model("anthropic/claude-opus-5-5", "Claude Opus 5.5", "anthropic", "Anthropic"),
            model(
                "anthropic/claude-sonnet-5-5",
                "Claude Sonnet 5.5",
                "anthropic",
                "Anthropic",
            ),
            model(
                "anthropic/claude-haiku-5-5",
                "Claude Haiku 5.5",
                "anthropic",
                "Anthropic",
            ),
            model("ollama/qwen3-coder:30b", "qwen3-coder:30b", "ollama", "Ollama"),
            model("ollama/llama4:8b", "llama4:8b", "ollama", "Ollama"),
        ],
        default_model: Some("zen/big-pickle".into()),
        free_hosted_models: true,
        modes: ["ask-first", "full-access", "plan"]
            .into_iter()
            .map(|id| ModeInfo {
                id: id.into(),
                name: String::new(),
            })
            .collect(),
        steering: true,
    })
}

fn efforts() -> AgentEvent {
    AgentEvent::Efforts {
        instance: None,
        model: "anthropic/claude-sonnet-5-5".into(),
        efforts: [("low", "Low"), ("medium", "Medium"), ("high", "High")]
            .into_iter()
            .map(|(id, name)| EffortInfo {
                id: id.into(),
                name: name.into(),
            })
            .collect(),
    }
}

fn commands(thread: &str) -> AgentEvent {
    let command = |name: &str, description: &str| CommandInfo {
        name: name.into(),
        description: description.into(),
        hint: None,
    };
    AgentEvent::Commands {
        thread: Some(thread.into()),
        instance: None,
        commands: vec![
            command("init", "Write an AGENTS.md for this folder"),
            command("review", "Review the changes on this branch"),
            command("compact", "Summarise the thread so far to free up room"),
        ],
        known: true,
    }
}

fn window(id: &str, app_id: &str, title: &str, workspace: i32) -> DesktopWindow {
    DesktopWindow {
        id: id.into(),
        app_id: app_id.into(),
        title: title.into(),
        workspace,
        display: None,
        mode: None,
        rect: None,
        attention: false,
        thread: None,
    }
}

fn context() -> DesktopContext {
    let windows = vec![
        window("0x1", "google-chrome", "Void Linux packages", 1),
        window("0x2", "foot", "~/Code/crowbaros", 1),
        window("0x3", "com.crowbaros.StudioSettings", "Studio Settings", 2),
    ];
    DesktopContext {
        workspace: 1,
        active: windows.first().cloned(),
        locked: false,
        pointer_display: None,
        windows,
        displays: Vec::new(),
        delta: None,
    }
}

fn desktop_context_tool_detail() -> String {
    serde_json::json!({
        "workspace": 1,
        "active": {
            "id": "0x1",
            "app_id": "google-chrome",
            "title": "Void Linux packages",
            "workspace": 1,
            "display": "DP-1",
            "mode": "maximized",
            "rect": { "x": 0, "y": 24, "width": 2560, "height": 1368 },
            "attention": false
        },
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            {
                "id": "0x1",
                "app_id": "google-chrome",
                "title": "Void Linux packages",
                "workspace": 1,
                "display": "DP-1",
                "mode": "maximized",
                "rect": { "x": 0, "y": 24, "width": 2560, "height": 1368 },
                "attention": false
            },
            {
                "id": "0x2",
                "app_id": "foot",
                "title": "~/Code/crowbaros",
                "workspace": 1,
                "display": "DP-1",
                "mode": "floating",
                "rect": { "x": 48, "y": 72, "width": 960, "height": 640 },
                "attention": false
            }
        ],
        "displays": [
            { "name": "DP-1", "width": 2560, "height": 1440, "x": 0, "y": 0, "scale": 120 }
        ]
    })
    .to_string()
}

fn act(id: &str, kind: &str, title: &str, state: ActState, detail: Option<&str>) -> Act {
    Act {
        id: id.into(),
        kind: kind.into(),
        title: title.into(),
        state,
        detail: detail.map(Into::into),
        at: None,
    }
}

fn turn(number: u64, message: &str, answer: &str, state: TurnState, ago: (i64, i64)) -> Turn {
    let now = unix_now();
    let working = matches!(state, TurnState::Working);
    Turn {
        turn: number,
        message: message.into(),
        context: Some(context()),
        shares: Vec::new(),
        acts: Vec::new(),
        notes: Vec::new(),
        requests: Vec::new(),
        share_requests: Vec::new(),
        subagents: Vec::new(),
        mode: Some("ask-first".into()),
        answer: answer.into(),
        state,
        started: Some(now - ago.0),
        ended: (!working).then_some(now - ago.1),
        from_harness: false,
        from_wait: false,
        steered: Vec::new(),
        queued: Vec::new(),
    }
}

fn answers() -> Vec<RequestAnswer> {
    [("once", "Allow once"), ("always", "Always allow"), ("no", "Reject")]
        .into_iter()
        .map(|(answer, name)| RequestAnswer {
            answer: answer.into(),
            name: name.into(),
        })
        .collect()
}

fn resumed(thread: &str, title: &str, cwd: &str, turns: Vec<Turn>) -> ResumedThread {
    let working = turns.last().is_some_and(|t| matches!(t.state, TurnState::Working));
    ResumedThread {
        thread: thread.into(),
        title: title.into(),
        cwd: cwd.into(),
        instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        model: Some("anthropic/claude-sonnet-5-5".into()),
        effort: Some("medium".into()),
        mode: Some("ask-first".into()),
        working,
        turns,
    }
}

const CHROME_ANSWER: &str = "\
Chromium is the default browser on Base, because the image ships it in `/etc/xdg/mimeapps.list`. \
A choice in your own `~/.config/mimeapps.list` wins over that file, so you can set Chrome in either of two ways.

## Settings

Open **Settings → Default Apps → Web Browser** and pick **Google Chrome**.

## Terminal

Base includes `xdg-utils`, so this does the same thing:

```sh
xdg-mime default google-chrome.desktop \\
  x-scheme-handler/http x-scheme-handler/https \\
  text/html application/xhtml+xml
```

To check it worked:

1. Run `xdg-mime query default x-scheme-handler/https`.
2. It should print `google-chrome.desktop`.

> This changes the default for your account only.";

const SUBAGENT_LOOKING: &str = "The log has the cron runs. I'll search it for the backup job.";
const SUBAGENT_FOUND: &str = "The last run was Tuesday at 02:00 and ended with exit status 1.";

/// Puts each act where the turn's answer stands after `said`, as Lever
/// marks an act that began once those words had come.
fn after(said: &str, acts: Vec<Act>) -> Vec<Act> {
    acts.into_iter()
        .map(|act| Act {
            at: Some(said.len()),
            ..act
        })
        .collect()
}

fn chrome_thread() -> ResumedThread {
    // What the Agent said before it looked folds away with its acts.
    let looking = "I'll check which browser is the default now, and where that is set.";
    let mut first = turn(
        1,
        "I installed Chrome. How do I make it the default browser?",
        &format!("{looking}\n\n{CHROME_ANSWER}"),
        TurnState::Done,
        (640, 617),
    );
    first.acts = after(
        looking,
        vec![
            act("a1", "read", "/etc/xdg/mimeapps.list", ActState::Done, None),
            act(
                "a2",
                "search",
                "x-scheme-handler in ~/.config",
                ActState::Done,
                Some("No matches."),
            ),
            act(
                "a3",
                "command",
                "xdg-mime query default x-scheme-handler/https",
                ActState::Done,
                Some("chromium.desktop"),
            ),
        ],
    );
    let mut second = turn(
        2,
        "Do it for me, and check that it worked.",
        "Chrome now handles `http` and `https`. Checking what the desktop reports.",
        TurnState::Working,
        (42, 0),
    );
    second.context = None;
    let ctx_detail = desktop_context_tool_detail();
    second.acts = vec![
        act(
            "a4",
            "other",
            "crowbar_desktop_context",
            ActState::Done,
            Some(&ctx_detail),
        ),
        act(
            "a5",
            "command",
            "xdg-mime default google-chrome.desktop x-scheme-handler/http x-scheme-handler/https",
            ActState::Done,
            None,
        ),
        act(
            "a6",
            "command",
            "xdg-mime query default x-scheme-handler/https",
            ActState::Working,
            None,
        ),
    ];
    resumed(
        "t-chrome",
        "Set Chrome as the default browser",
        HOME,
        vec![first, second],
    )
}

/// A thread in Ask first whose Agent asks to start an app with a link.
fn request_act_thread() -> ResumedThread {
    let mut first = turn(
        1,
        "Open the CrowbarOS site in the browser.",
        "I'll open it in Chromium.",
        TurnState::Working,
        (6, 0),
    );
    first.acts = vec![act("a1", "other", "crowbar_apps_start", ActState::Pending, None)];
    first.requests = vec![Request {
        id: "r1".into(),
        act: Some("a1".into()),
        subagent: None,
        kind: "other".into(),
        title: "crowbar_apps_start".into(),
        detail: r#"{"id":"chromium.desktop","link":"https://example.org"}"#.into(),
        path: None,
        answers: answers(),
        questions: Vec::new(),
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    }];
    resumed("t-open", "Open the CrowbarOS site", HOME, vec![first])
}

fn request_thread() -> ResumedThread {
    // What the Agent says between its acts shows among them while it works.
    let looking = "I'll look at how your prompt is set.";
    let found = "The prompt comes from bash, not from the terminal, and Base uses Void's default. \
                 I'll set a shorter one in your `~/.bashrc`.";
    let said = format!("{looking}\n\n{found}");
    let mut first = turn(
        1,
        "Make the terminal prompt show only the folder, not my user name.",
        &said,
        TurnState::Working,
        (18, 0),
    );
    first.acts = after(
        looking,
        vec![
            act("a1", "read", "~/.bashrc", ActState::Done, None),
            act(
                "a2",
                "command",
                "grep -n PS1 /etc/bash/bashrc",
                ActState::Done,
                Some("12:PS1='[\\u@\\h \\W]\\$ '"),
            ),
        ],
    );
    first.acts.extend(after(
        &said,
        vec![act("a3", "edit", "~/.bashrc", ActState::Pending, None)],
    ));
    first.requests = vec![
        Request {
            id: "r1".into(),
            act: Some("a2".into()),
            subagent: None,
            kind: "command".into(),
            title: "grep -n PS1 /etc/bash/bashrc".into(),
            detail: "grep -n PS1 /etc/bash/bashrc".into(),
            path: None,
            answers: answers(),
            questions: Vec::new(),
            state: RequestState::Answered,
            answer: Some("once".into()),
            sending: None,
        },
        Request {
            id: "r2".into(),
            act: Some("a3".into()),
            subagent: None,
            kind: "edit".into(),
            title: "Edit ~/.bashrc".into(),
            detail: " # Prompt\n-PS1='[\\u@\\h \\W]\\$ '\n+PS1='\\w \\$ '\n export EDITOR=nvim".into(),
            path: Some("/home/crowbar/.bashrc".into()),
            answers: answers(),
            questions: Vec::new(),
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    ];
    resumed("t-prompt", "Shorten the terminal prompt", HOME, vec![first])
}

fn trouble_thread() -> ResumedThread {
    let mut first = turn(
        1,
        "Find out why the nightly backup has not run since Tuesday.",
        "",
        TurnState::Failed(
            "The Model stopped answering: the provider returned 529 (overloaded). Send the message again to retry."
                .into(),
        ),
        (4000, 3970),
    );
    first.acts = vec![act(
        "a1",
        "command",
        "sv status backup",
        ActState::Failed,
        Some("fail: backup: unable to change to service directory: file does not exist"),
    )];
    let mut second = turn(
        2,
        "Try again, and look at the logs too.",
        "The service directory is missing, so runit never starts the backup. I've asked a subagent to read the logs while I check the package.",
        TurnState::Working,
        (95, 0),
    );
    second.notes = vec![Note {
        id: "n1".into(),
        text: "The harness could not load this thread's session, so the Agent has none of the earlier turns.".into(),
    }];
    second.acts = vec![act(
        "a2",
        "command",
        "xbps-query -f restic | grep sv",
        ActState::Working,
        None,
    )];
    second.subagents = vec![Subagent {
        id: "sub-1".into(),
        title: "Read the backup logs".into(),
        state: SubagentState::Working,
        started: Some(unix_now() - 60),
        ended: None,
        messages: vec![
            SubagentMessage {
                role: "prompt".into(),
                text: "Read /var/log/socklog/cron and say when the backup job last ran, and how it ended.".into(),
            },
            SubagentMessage {
                role: "answer".into(),
                text: format!("{SUBAGENT_LOOKING}\n\n{SUBAGENT_FOUND}"),
            },
        ],
        // What the subagent said before it searched shows among its acts.
        acts: vec![
            act("s1", "read", "/var/log/socklog/cron/current", ActState::Done, None),
            act("s2", "search", "restic in /var/log/socklog", ActState::Working, None),
        ]
        .into_iter()
        .zip([0, SUBAGENT_LOOKING.len()])
        .map(|(act, at)| Act { at: Some(at), ..act })
        .collect(),
    }];
    second.queued = vec![Queued {
        id: "q1".into(),
        text: "Also tell me how much room the backups take.".into(),
        state: "queued".into(),
    }];
    second.steered = vec![Steer {
        text: "It runs from cron, not as a service.".into(),
        at: 68,
        context: None,
        shares: Vec::new(),
    }];
    resumed("t-backup", "Nightly backup stopped running", HOME, vec![first, second])
}

const LONG_ANSWER: &str = "\
The build fails in `compositor/src/backend/session.rs` because `libseat_open_seat` is called before the runtime directory exists.

```text
error[E0308]: mismatched types --> compositor/src/backend/session.rs:214:37 expected `&mut SeatListener`, found `SeatListener`
```

| Step | Result |
| --- | --- |
| cargo fmt --check | passed |
| cargo clippy | 1 error |

See [the session notes](https://example.org/a/very/long/path/that/keeps/going/and/going/session-notes.html) for the order the helpers start in.

- A deeply nested point
  - with a second level that wraps over more than one line of the drawer when it is as narrow as a third of a small display
    - and a third";

fn long_thread() -> ResumedThread {
    let mut first = turn(
        1,
        "Why does `cargo build --release --locked --features nested --manifest-path compositor/Cargo.toml` fail on my desktop but pass in CI? Supercalifragilisticexpialidocious_no_break_token_that_goes_on.",
        LONG_ANSWER,
        TurnState::Stopped,
        (7300, 3600),
    );
    first.acts = (1..=14)
        .map(|n| {
            act(
                &format!("a{n}"),
                if n % 3 == 0 { "command" } else { "read" },
                &format!("compositor/src/backend/a_rather_long_module_name_number_{n}_that_will_not_fit.rs"),
                ActState::Done,
                None,
            )
        })
        .collect();
    resumed(
        "t-long",
        "Why the nested compositor build fails on my desktop but passes in CI and what to change so both agree",
        "/home/crowbar/Code/crowbaros/compositor/src/backend/a-folder-with-a-long-name",
        vec![first],
    )
}

fn summary(thread: &str, title: &str, cwd: &str, state: &str, updated_ago: i64, subagents: u64) -> ThreadSummary {
    ThreadSummary {
        archived: false,
        thread: thread.into(),
        title: title.into(),
        cwd: cwd.into(),
        instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        model: Some("anthropic/claude-sonnet-5-5".into()),
        effort: None,
        started: unix_now() - updated_ago - 600,
        updated: unix_now() - updated_ago,
        turns: 2,
        state: if matches!(state, "working" | "waiting") {
            "working".into()
        } else {
            state.into()
        },
        working: state == "working",
        waiting: state == "waiting",
        subagents,
        mode: Some("ask-first".into()),
        unread: false,
        titling: false,
    }
}

/// Puts a listed thread on a harness instance and one of its Models.
fn on(mut thread: ThreadSummary, instance: &str, harness: &str, model: &str) -> ThreadSummary {
    thread.instance = Some(instance.into());
    thread.harness_name = Some(harness.into());
    thread.model = Some(model.into());
    thread
}

/// The harness instances Lever has: OpenCode, a Claude Code, and a second
/// Claude Code for work that is switched off.
fn instances() -> AgentEvent {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot,
    };
    let instance = |id: &str, kind, name: &str, accent: &str, enabled: bool| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind,
            name: name.into(),
            accent: accent.into(),
            enabled,
            program: id.into(),
            config_dir: None,
            args: Vec::new(),
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: id != "claude-work",
        installed: true,
        state: if enabled {
            InstanceState::SignedIn
        } else {
            InstanceState::Off
        },
        version: None,
        signed_in_as: None,
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };
    AgentEvent::Instances(InstancesSnapshot {
        instances: vec![
            instance("opencode", HarnessKind::OpenCode, "OpenCode", "#49D7E8", true),
            instance("claude-code", HarnessKind::ClaudeCode, "Claude Code", "#D97757", true),
            instance("claude-work", HarnessKind::ClaudeCode, "Claude Work", "#8B7CF6", false),
        ],
        new_thread: Default::default(),
        last_pick: Default::default(),
        titles: Default::default(),
        settings_path: None,
        settings_error: None,
    })
}

/// The threads Lever lists. `front` says how the thread in front stands.
/// Among them are one with no project, one with a long title, one a turn of
/// which ended unread, one whose instance is off, and one whose instance is
/// gone.
fn threads(front: &str) -> AgentEvent {
    let mut image = on(
        summary(
            "t-image",
            "Build and boot the latest image on the test machine",
            "/home/crowbar/Code/crowbaros",
            "done",
            3600 * 3,
            2,
        ),
        "claude-code",
        "Claude Code",
        "claude-opus-5-5",
    );
    image.unread = true;
    let mut untitled = summary("t-untitled", "", "/tmp", "interrupted", 3600 * 24 * 40, 0);
    untitled.model = None;
    AgentEvent::Threads {
        threads: vec![
            summary("t-chrome", "Set Chrome as the default browser", HOME, front, 20, 0),
            on(
                summary("t-prompt", "Shorten the terminal prompt", HOME, "waiting", 240, 0),
                "claude-code",
                "Claude Code",
                "claude-sonnet-5-5",
            ),
            summary("t-backup", "Nightly backup stopped running", HOME, "failed", 4000, 1),
            image,
            on(
                summary(
                    "t-long",
                    "Why the nested compositor build fails on my desktop but passes in CI and what to change so both agree",
                    "/home/crowbar/Code/crowbaros",
                    "stopped",
                    3600 * 26,
                    0,
                ),
                "claude-work",
                "Claude Work",
                "claude-opus-5-5",
            ),
            on(
                summary(
                    "t-trip",
                    "Plan the October trip",
                    "/home/crowbar/Projects/trip-planner",
                    "done",
                    3600 * 24 * 9,
                    0,
                ),
                "gemini",
                "Gemini CLI",
                "gemini-4-neon",
            ),
            untitled,
        ],
        finished: false,
    }
}

const SITE: &str = "/home/crowbar/Projects/site";

/// A thread that set itself to work later: a build in the background, a
/// window to look at when it opens, and a check every morning.
fn waits_thread() -> ResumedThread {
    let mut first = turn(
        1,
        "Build the site in the background. When the build ends, check its log, and look at last night's backup every morning.",
        "The build runs in the background as process 4182. I set three waits: one for the build to end, one for the release notes to open in Editor, and one for each morning, to look at the backup.",
        TurnState::Done,
        (5400, 5380),
    );
    first.acts = vec![
        act("b1", "execute", "npm run build &", ActState::Done, Some("[1] 4182")),
        act("w1", "other", "crowbar_set_wait", ActState::Done, None),
        act("w2", "other", "crowbar_set_wait", ActState::Done, None),
        act("w3", "other", "crowbar_set_wait", ActState::Done, None),
    ];
    let mut second = turn(
        2,
        "[A wait you set came: Process 4182 (npm) ends.]\n{\"matched\":true,\"event\":\"process_exited\",\"process\":{\"pid\":4182,\"command\":\"npm\",\"exit_code\":0,\"signal\":null}}\nThe wait w-b0a1c2d3e4f5 has ended.",
        "The build ended with exit code 0. Its log shows 214 pages built and no warnings.",
        TurnState::Done,
        (2400, 2390),
    );
    second.from_wait = true;
    second.context = None;
    second.acts = vec![act("l1", "read", "build.log", ActState::Done, None)];
    resumed(
        "t-site",
        "Build the site and keep an eye on the backup",
        SITE,
        vec![first, second],
    )
}

#[allow(clippy::too_many_arguments)]
fn wait(id: &str, on: &str, what: &str, repeat: bool, held: Option<&str>, next: Option<i64>, turns: u64) -> WaitWire {
    WaitWire {
        wait: id.into(),
        thread: "t-site".into(),
        on: on.into(),
        what: what.into(),
        repeat,
        held: held.map(Into::into),
        next,
        set: unix_now() - 5390,
        turns,
        came: false,
    }
}

/// The waits Lever lists: the site thread's three, one of them held for
/// coming too often.
fn waits() -> AgentEvent {
    use chrono::TimeZone;
    let morning = chrono::Local::now()
        .date_naive()
        .succ_opt()
        .and_then(|day| day.and_hms_opt(7, 0, 0))
        .and_then(|at| chrono::Local.from_local_datetime(&at).single())
        .map(|at| at.timestamp());
    AgentEvent::Waits(vec![
        wait("w-c1d2e3f4a5b6", "time", "Every day", true, None, morning, 3),
        wait(
            "w-d2e3f4a5b6c7",
            "window_opened",
            "A window opens (app com.crowbaros.Editor, title with \"release notes\")",
            false,
            None,
            None,
            0,
        ),
        wait(
            "w-e3f4a5b6c7d8",
            "window_closed",
            "A window closes (app foot)",
            true,
            Some("too-often"),
            None,
            12,
        ),
    ])
}

/// The threads Lever lists, with the site thread first.
fn threads_with_site(front: &str) -> AgentEvent {
    let AgentEvent::Threads { mut threads, finished } = threads(front) else {
        unreachable!("threads lists threads");
    };
    threads.insert(
        0,
        summary(
            "t-site",
            "Build the site and keep an eye on the backup",
            SITE,
            "done",
            40,
            0,
        ),
    );
    AgentEvent::Threads { threads, finished }
}

/// What Lever says of the person's home when the drawer asks, as it does
/// on each connection.
fn home() -> AgentEvent {
    AgentEvent::Dirs(DirListing {
        path: HOME.into(),
        home: HOME.into(),
        parent: Some("/home".into()),
        entries: Vec::new(),
    })
}

fn dirs() -> AgentEvent {
    // Lever lists the nearest folder that exists: for a project to be made
    // in ~/Projects, that is ~/Projects.
    let entry = |name: &str| DirEntry {
        name: name.into(),
        path: format!("{HOME}/Projects/{name}"),
    };
    AgentEvent::Dirs(DirListing {
        path: format!("{HOME}/Projects"),
        home: HOME.into(),
        parent: Some(HOME.into()),
        entries: ["field-notes", "site", "trip-planner"].into_iter().map(entry).collect(),
    })
}

fn scene(name: &str) -> Scene {
    let action = |action: ThreadAction| Then::Intent(AgentIntent::Action(action));
    let settled = || {
        let mut thread = chrome_thread();
        thread.turns.truncate(1);
        thread.working = false;
        thread
    };
    let with = |thread: ResumedThread| {
        let id = thread.thread.clone();
        let front = if thread.working { "working" } else { "done" };
        vec![
            connected(Some(thread)),
            home(),
            instances(),
            threads(front),
            offer(),
            efforts(),
            commands(&id),
        ]
    };
    match name {
        "thread" => Scene {
            events: with(chrome_thread()),
            then: Vec::new(),
        },
        "request" => Scene {
            events: with(request_thread()),
            then: Vec::new(),
        },
        "request-act" => Scene {
            events: with(request_act_thread()),
            then: Vec::new(),
        },
        "share" | "share-menu" | "share-both" => {
            let now = unix_now();
            let mut first = turn(
                1,
                "Check the layout spacing in Editor and compare with the stack trace I copied.",
                "The bottom row in `notes.md` clips when both share pills are active. Moving the share controls into their own compact row gives the model picker and window chip room to breathe.",
                TurnState::Done,
                (180, 168),
            );
            first.shares = vec![
                ShareAudit {
                    kind: "clipboard".into(),
                    mime: "text/plain;charset=utf-8".into(),
                    bytes: 1420,
                    timestamp: now - 180,
                    ..Default::default()
                },
                ShareAudit {
                    kind: "window".into(),
                    target: Some("0x2".into()),
                    title: Some("notes.md".into()),
                    app_id: Some("com.crowbaros.Editor".into()),
                    width: Some(1280),
                    height: Some(800),
                    scale: Some(120),
                    mime: "image/png".into(),
                    bytes: 84_200,
                    timestamp: now - 179,
                    ..Default::default()
                },
                ShareAudit {
                    kind: "display".into(),
                    target: Some("Virtual-1".into()),
                    title: Some("Virtual-1".into()),
                    width: Some(1920),
                    height: Some(1080),
                    scale: Some(120),
                    mime: "image/png".into(),
                    bytes: 192_400,
                    timestamp: now - 178,
                    ..Default::default()
                },
            ];
            first.acts = vec![
                act(
                    "clip-1",
                    "read",
                    "crowbar_read_clipboard",
                    ActState::Done,
                    Some(
                        r#"{"kind":"clipboard","mime":"text/plain;charset=utf-8","bytes":1420,"truncated":false,"timestamp":1700000000}"#,
                    ),
                ),
                act(
                    "cap-1",
                    "read",
                    "crowbar_capture_window",
                    ActState::Done,
                    Some(
                        r#"{"kind":"window","target":"0x2","title":"notes.md","app_id":"com.crowbaros.Editor","width":1280,"height":800,"scale":120,"mime":"image/png","bytes":84200,"truncated":false,"timestamp":1700000001}"#,
                    ),
                ),
                act(
                    "cap-2",
                    "read",
                    "crowbar_capture_display",
                    ActState::Done,
                    Some(
                        r#"{"kind":"display","target":"Virtual-1","title":"Virtual-1","width":1920,"height":1080,"scale":120,"mime":"image/png","bytes":192400,"truncated":false,"timestamp":1700000002}"#,
                    ),
                ),
            ];
            let mut second = turn(
                2,
                "Take a look at Terminal too to verify the test output.",
                "I'll capture Terminal once you share it.",
                TurnState::Working,
                (12, 0),
            );
            // Desktop did not change since Turn 1's baseline; unchanged turns carry no context chrome.
            second.context = None;
            second.share_requests = vec![ShareRequest {
                id: "sh-1".into(),
                kind: "window".into(),
                target: Some("0x3".into()),
                label: Some("Terminal — ~/Code/crowbaros".into()),
                state: RequestState::Waiting,
                answer: None,
                sending: None,
                error: None,
            }];
            let editor = Client {
                address: "0x2".into(),
                class: "com.crowbaros.Editor".into(),
                title: "notes.md".into(),
                workspace: Workspace { id: 1 },
                attention: false,
                fullscreen: false,
                output: "Virtual-1".into(),
                thread: None,
            };
            let terminal = Client {
                address: "0x3".into(),
                class: "com.crowbaros.Terminal".into(),
                title: "~/Code/crowbaros".into(),
                workspace: Workspace { id: 1 },
                attention: false,
                fullscreen: false,
                output: "Virtual-1".into(),
                thread: None,
            };
            let files = Client {
                address: "0x4".into(),
                class: "com.crowbaros.Files".into(),
                title: "Projects".into(),
                workspace: Workspace { id: 2 },
                attention: false,
                fullscreen: false,
                output: "Virtual-1".into(),
                thread: None,
            };
            let snapshot = Snapshot {
                workspace: 1,
                clients: vec![editor.clone(), terminal, files],
                active: editor,
                connected: true,
                locked: false,
                visiting: None,
            };
            let turns = if name == "share-both" {
                vec![first]
            } else {
                vec![first, second]
            };
            let thread = resumed("t-share", "Review Editor spacing and logs", HOME, turns);
            let allowances = if name == "share-both" {
                vec![
                    ShareAllowance {
                        thread: "t-share".into(),
                        kind: "window".into(),
                        target: Some("0x2".into()),
                        turn_only: false,
                    },
                    ShareAllowance {
                        thread: "t-share".into(),
                        kind: "window".into(),
                        target: Some("0x3".into()),
                        turn_only: false,
                    },
                ]
            } else {
                vec![ShareAllowance {
                    thread: "t-share".into(),
                    kind: "window".into(),
                    target: Some("0x2".into()),
                    turn_only: false,
                }]
            };
            let mut then = vec![
                Then::Intent(AgentIntent::DesktopSnapshot {
                    snapshot,
                    displays: vec!["Virtual-1".into()],
                }),
                Then::Intent(AgentIntent::SharesChanged(allowances)),
                action(ThreadAction::Acts(1)),
            ];
            if name == "share-menu" {
                then.push(action(ThreadAction::ToggleVisualShareMenu));
            } else if name == "share-both" {
                then.push(action(ThreadAction::PickClipboardShare(
                    crate::agent::ClipboardShareMode::Once,
                )));
            }
            let mut events = with(thread);
            for ev in &mut events {
                if let AgentEvent::Threads { threads: list, .. } = ev {
                    list.insert(
                        0,
                        summary(
                            "t-share",
                            "Review Editor spacing and logs",
                            HOME,
                            if name == "share-both" { "done" } else { "waiting" },
                            12,
                            0,
                        ),
                    );
                }
            }
            Scene { events, then }
        }
        "share-use" | "share-use-menu" => {
            let mut first = turn(
                1,
                "Update the title in Editor and run the checks in Terminal.",
                "I clicked the Editor heading and typed the updated title.",
                TurnState::Done,
                (14, 12),
            );
            first.shares = vec![ShareAudit {
                kind: "use_window".into(),
                target: Some("0x2".into()),
                title: Some("notes.md".into()),
                app_id: Some("com.crowbaros.Editor".into()),
                width: None,
                height: None,
                scale: None,
                mime: "application/x-crowbar-use".into(),
                bytes: 0,
                truncated: false,
                timestamp: 1_700_000_001,
            }];
            first.acts = vec![
                act(
                    "use-1",
                    "input",
                    "Clicked Editor — notes.md (400, 120)",
                    ActState::Done,
                    None,
                ),
                act(
                    "use-2",
                    "input",
                    "Typed in Editor — notes.md",
                    ActState::Done,
                    Some("Release checklist"),
                ),
            ];
            let mut second = turn(
                2,
                "Now run the verification script in Terminal.",
                "I'll type the command in Terminal once you share its use.",
                TurnState::Working,
                (12, 0),
            );
            second.context = None;
            second.share_requests = vec![ShareRequest {
                id: "sh-use-1".into(),
                kind: "use_window".into(),
                target: Some("0x3".into()),
                label: Some("Terminal — ~/Code/crowbaros".into()),
                state: RequestState::Waiting,
                answer: None,
                sending: None,
                error: None,
            }];
            let editor = Client {
                address: "0x2".into(),
                class: "com.crowbaros.Editor".into(),
                title: "notes.md".into(),
                workspace: Workspace { id: 1 },
                attention: false,
                fullscreen: false,
                output: "Virtual-1".into(),
                thread: None,
            };
            let terminal = Client {
                address: "0x3".into(),
                class: "com.crowbaros.Terminal".into(),
                title: "~/Code/crowbaros".into(),
                workspace: Workspace { id: 1 },
                attention: false,
                fullscreen: false,
                output: "Virtual-1".into(),
                thread: None,
            };
            let files = Client {
                address: "0x4".into(),
                class: "com.crowbaros.Files".into(),
                title: "Projects".into(),
                workspace: Workspace { id: 2 },
                attention: false,
                fullscreen: false,
                output: "Virtual-1".into(),
                thread: None,
            };
            let snapshot = Snapshot {
                workspace: 1,
                clients: vec![editor.clone(), terminal, files],
                active: editor,
                connected: true,
                locked: false,
                visiting: None,
            };
            let thread = resumed("t-share-use", "Edit notes and run checks", HOME, vec![first, second]);
            let allowances = vec![ShareAllowance {
                thread: "t-share-use".into(),
                kind: "use_window".into(),
                target: Some("0x2".into()),
                turn_only: false,
            }];
            let mut then = vec![
                Then::Intent(AgentIntent::DesktopSnapshot {
                    snapshot,
                    displays: vec!["Virtual-1".into()],
                }),
                Then::Intent(AgentIntent::SharesChanged(allowances)),
                action(ThreadAction::Acts(1)),
                action(ThreadAction::Act("use-2".into())),
            ];
            if name == "share-use-menu" {
                then.push(action(ThreadAction::ToggleUseShareMenu));
            }
            let mut events = with(thread);
            for ev in &mut events {
                if let AgentEvent::Threads { threads: list, .. } = ev {
                    list.insert(
                        0,
                        summary("t-share-use", "Edit notes and run checks", HOME, "waiting", 12, 0),
                    );
                }
            }
            Scene { events, then }
        }
        "share-clipboard-menu" => {
            let editor = Client {
                address: "0x2".into(),
                class: "com.crowbaros.Editor".into(),
                title: "notes.md".into(),
                workspace: Workspace { id: 1 },
                attention: false,
                fullscreen: false,
                output: "Virtual-1".into(),
                thread: None,
            };
            let terminal = Client {
                address: "0x3".into(),
                class: "com.crowbaros.Terminal".into(),
                title: "~/Code/crowbaros".into(),
                workspace: Workspace { id: 1 },
                attention: false,
                fullscreen: false,
                output: "Virtual-1".into(),
                thread: None,
            };
            let snapshot = Snapshot {
                workspace: 1,
                clients: vec![editor.clone(), terminal],
                active: editor,
                connected: true,
                locked: false,
                visiting: None,
            };
            Scene {
                events: vec![connected(None), home(), threads("working"), offer()],
                then: vec![
                    action(ThreadAction::New),
                    Then::Intent(AgentIntent::DesktopSnapshot {
                        snapshot,
                        displays: vec!["Virtual-1".into()],
                    }),
                    action(ThreadAction::ToggleShareMenu),
                ],
            }
        }
        "mark-using" => Scene {
            events: vec![
                connected(Some(settled())),
                home(),
                threads("working"),
                offer(),
                AgentEvent::Activity {
                    working: vec!["t-1".into()],
                    waiting: Vec::new(),
                },
            ],
            then: vec![Then::Intent(AgentIntent::SharesState {
                allowances: vec![ShareAllowance {
                    thread: "t-1".into(),
                    kind: "use_window".into(),
                    target: Some("0x2".into()),
                    turn_only: false,
                }],
                active_uses: vec![ActiveWindowUse {
                    thread: "t-1".into(),
                    window: "0x2".into(),
                }],
                active_streams: Vec::new(),
                stopped: false,
            })],
        },
        "list" => Scene {
            events: with(chrome_thread()),
            then: vec![action(ThreadAction::List)],
        },
        "list-menu" => Scene {
            events: with(chrome_thread()),
            then: vec![
                action(ThreadAction::List),
                Then::ThreadMenu {
                    thread: "t-image",
                    at: (150., 330.),
                    copy: false,
                },
            ],
        },
        "list-menu-copy" => Scene {
            events: with(chrome_thread()),
            then: vec![
                action(ThreadAction::List),
                Then::ThreadMenu {
                    thread: "t-image",
                    at: (150., 330.),
                    copy: true,
                },
            ],
        },
        "list-rename" => Scene {
            events: with(chrome_thread()),
            then: vec![action(ThreadAction::List), Then::Rename("t-image")],
        },
        "list-delete" => Scene {
            events: with(chrome_thread()),
            then: vec![
                action(ThreadAction::List),
                action(ThreadAction::AskDeleteThread("t-long".into())),
            ],
        },
        "empty" => Scene {
            events: vec![connected(None), home(), threads("working"), offer()],
            then: vec![action(ThreadAction::New)],
        },
        "first-run" => Scene {
            events: vec![AgentEvent::Connected {
                status: status(false),
                resumed: None,
                preserved_thread: None,
                resume_error: None,
            }],
            then: Vec::new(),
        },
        "first-run-no-harness" => Scene {
            events: vec![AgentEvent::Connected {
                status: StatusInfo {
                    harness_started: false,
                    harnesses: Vec::new(),
                    harness_ids: Vec::new(),
                    free_hosted_models: false,
                    models_chosen: false,
                    ..status(false)
                },
                resumed: None,
                preserved_thread: None,
                resume_error: None,
            }],
            then: Vec::new(),
        },
        "commands" => Scene {
            events: with(settled()),
            then: vec![Then::Draft("/")],
        },
        "models" => Scene {
            events: with(settled()),
            then: vec![Then::Draft("/model ")],
        },
        "picker" => Scene {
            events: {
                use crowbar_ipc::protocol::{
                    HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
                    InstancesSnapshot,
                };
                let mut thread = settled();
                thread.mode = Some("full-access".into());
                let mut events = with(thread);
                events.push(AgentEvent::Instances(InstancesSnapshot {
                    instances: vec![
                        HarnessInstanceStatus {
                            config: HarnessInstanceConfig {
                                id: "opencode".into(),
                                kind: HarnessKind::OpenCode,
                                name: "OpenCode".into(),
                                accent: "#6e9cd8".into(),
                                enabled: true,
                                program: "/usr/local/bin/opencode".into(),
                                config_dir: None,
                                args: vec!["acp".into()],
                                env: Default::default(),
                                sensitive_env: Vec::new(),
                                free_hosted_models: true,
                                models: InstanceModelsConfig::default(),
                                watch_paths: Vec::new(),
                            },
                            builtin: true,
                            installed: true,
                            state: InstanceState::SignedIn,
                            version: Some("1.4.2".into()),
                            signed_in_as: Some("Zen".into()),
                            state_detail: None,
                            sensitive_env_set: Vec::new(),
                            keyring_locked: false,
                        },
                        HarnessInstanceStatus {
                            config: HarnessInstanceConfig {
                                id: "acp-local".into(),
                                kind: HarnessKind::Acp,
                                name: "Local ACP".into(),
                                accent: "#74b49b".into(),
                                enabled: true,
                                program: "/usr/local/bin/local-acp".into(),
                                config_dir: None,
                                args: Vec::new(),
                                env: Default::default(),
                                sensitive_env: Vec::new(),
                                free_hosted_models: false,
                                models: InstanceModelsConfig::default(),
                                watch_paths: Vec::new(),
                            },
                            builtin: false,
                            installed: true,
                            state: InstanceState::SignedIn,
                            version: Some("0.9.1".into()),
                            signed_in_as: None,
                            state_detail: None,
                            sensitive_env_set: Vec::new(),
                            keyring_locked: false,
                        },
                    ],
                    new_thread: Default::default(),
                    last_pick: Default::default(),
                    titles: Default::default(),
                    settings_path: None,
                    settings_error: None,
                }));
                events.push(AgentEvent::Offer(Offer {
                    instance: Some("opencode".into()),
                    supported: true,
                    models: vec![
                        model("zen/big-pickle", "Big Pickle", "zen", "OpenCode Zen"),
                        model(
                            "anthropic/claude-sonnet-5-5",
                            "Claude Sonnet 5.5",
                            "anthropic",
                            "Anthropic",
                        ),
                    ],
                    default_model: Some("zen/big-pickle".into()),
                    free_hosted_models: true,
                    modes: ["ask-first", "full-access", "plan"]
                        .into_iter()
                        .map(|id| ModeInfo {
                            id: id.into(),
                            name: String::new(),
                        })
                        .collect(),
                    steering: true,
                }));
                events.push(AgentEvent::Offer(Offer {
                    instance: Some("acp-local".into()),
                    supported: true,
                    models: vec![model("local/coder-14b", "Coder 14B", "local", "Local")],
                    default_model: Some("local/coder-14b".into()),
                    free_hosted_models: false,
                    modes: ["ask-first", "full-access"]
                        .into_iter()
                        .map(|id| ModeInfo {
                            id: id.into(),
                            name: String::new(),
                        })
                        .collect(),
                    steering: true,
                }));
                events
            },
            then: vec![Then::Picker],
        },
        "picker-instances" => Scene {
            events: {
                use crowbar_ipc::protocol::{
                    HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
                    InstancesSnapshot,
                };
                vec![
                    connected(None),
                    home(),
                    threads("working"),
                    AgentEvent::Instances(InstancesSnapshot {
                        instances: vec![
                            HarnessInstanceStatus {
                                config: HarnessInstanceConfig {
                                    id: "opencode".into(),
                                    kind: HarnessKind::OpenCode,
                                    name: "OpenCode".into(),
                                    accent: "#6e9cd8".into(),
                                    enabled: true,
                                    program: "/usr/local/bin/opencode".into(),
                                    config_dir: None,
                                    args: vec!["acp".into()],
                                    env: Default::default(),
                                    sensitive_env: Vec::new(),
                                    free_hosted_models: true,
                                    models: InstanceModelsConfig::default(),
                                    watch_paths: Vec::new(),
                                },
                                builtin: true,
                                installed: true,
                                state: InstanceState::SignedIn,
                                version: Some("1.4.2".into()),
                                signed_in_as: Some("Zen".into()),
                                state_detail: None,
                                sensitive_env_set: Vec::new(),
                                keyring_locked: false,
                            },
                            HarnessInstanceStatus {
                                config: HarnessInstanceConfig {
                                    id: "acp-local".into(),
                                    kind: HarnessKind::Acp,
                                    name: "Local ACP".into(),
                                    accent: "#74b49b".into(),
                                    enabled: true,
                                    program: "/usr/local/bin/local-acp".into(),
                                    config_dir: None,
                                    args: Vec::new(),
                                    env: Default::default(),
                                    sensitive_env: Vec::new(),
                                    free_hosted_models: false,
                                    models: InstanceModelsConfig::default(),
                                    watch_paths: Vec::new(),
                                },
                                builtin: false,
                                installed: true,
                                state: InstanceState::SignedIn,
                                version: Some("0.9.1".into()),
                                signed_in_as: None,
                                state_detail: None,
                                sensitive_env_set: Vec::new(),
                                keyring_locked: false,
                            },
                        ],
                        new_thread: Default::default(),
                        last_pick: Default::default(),
                        titles: Default::default(),
                        settings_path: None,
                        settings_error: None,
                    }),
                    AgentEvent::Offer(Offer {
                        instance: Some("opencode".into()),
                        supported: true,
                        models: vec![
                            model("zen/big-pickle", "Big Pickle", "zen", "OpenCode Zen"),
                            model(
                                "anthropic/claude-sonnet-5-5",
                                "Claude Sonnet 5.5",
                                "anthropic",
                                "Anthropic",
                            ),
                        ],
                        default_model: Some("zen/big-pickle".into()),
                        free_hosted_models: true,
                        modes: ["ask-first", "full-access", "plan"]
                            .into_iter()
                            .map(|id| ModeInfo {
                                id: id.into(),
                                name: String::new(),
                            })
                            .collect(),
                        steering: true,
                    }),
                    AgentEvent::Offer(Offer {
                        instance: Some("acp-local".into()),
                        supported: true,
                        models: vec![model("local/coder-14b", "Coder 14B", "local", "Local")],
                        default_model: Some("local/coder-14b".into()),
                        free_hosted_models: false,
                        modes: ["ask-first", "full-access"]
                            .into_iter()
                            .map(|id| ModeInfo {
                                id: id.into(),
                                name: String::new(),
                            })
                            .collect(),
                        steering: true,
                    }),
                ]
            },
            then: vec![action(ThreadAction::New), Then::Picker],
        },
        "picker-claude" => Scene {
            events: {
                use crowbar_ipc::protocol::{
                    HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
                    InstancesSnapshot,
                };
                vec![
                    connected(None),
                    home(),
                    threads("working"),
                    AgentEvent::Instances(InstancesSnapshot {
                        instances: vec![
                            HarnessInstanceStatus {
                                config: HarnessInstanceConfig {
                                    id: "claude-code".into(),
                                    kind: HarnessKind::ClaudeCode,
                                    name: "Claude Code".into(),
                                    accent: "#e38b55".into(),
                                    enabled: true,
                                    program: "/usr/local/bin/claude".into(),
                                    config_dir: None,
                                    args: Vec::new(),
                                    env: Default::default(),
                                    sensitive_env: Vec::new(),
                                    free_hosted_models: false,
                                    models: InstanceModelsConfig::default(),
                                    watch_paths: Vec::new(),
                                },
                                builtin: true,
                                installed: true,
                                state: InstanceState::SignedIn,
                                version: Some("2.1.337".into()),
                                signed_in_as: Some("alex@example.com".into()),
                                state_detail: None,
                                sensitive_env_set: Vec::new(),
                                keyring_locked: false,
                            },
                            HarnessInstanceStatus {
                                config: HarnessInstanceConfig {
                                    id: "acp-local".into(),
                                    kind: HarnessKind::Acp,
                                    name: "Local ACP".into(),
                                    accent: "#74b49b".into(),
                                    enabled: true,
                                    program: "/usr/local/bin/local-acp".into(),
                                    config_dir: None,
                                    args: Vec::new(),
                                    env: Default::default(),
                                    sensitive_env: Vec::new(),
                                    free_hosted_models: false,
                                    models: InstanceModelsConfig::default(),
                                    watch_paths: Vec::new(),
                                },
                                builtin: false,
                                installed: true,
                                state: InstanceState::SignedIn,
                                version: Some("0.9.1".into()),
                                signed_in_as: None,
                                state_detail: None,
                                sensitive_env_set: Vec::new(),
                                keyring_locked: false,
                            },
                        ],
                        new_thread: crowbar_ipc::protocol::NewThreadStart {
                            instance: Some("claude-code".into()),
                            model: Some("claude-sonnet-4-6".into()),
                            effort: None,
                            mode: Some("accept-edits".into()),
                        },
                        last_pick: Default::default(),
                        titles: Default::default(),
                        settings_path: None,
                        settings_error: None,
                    }),
                    AgentEvent::Offer(Offer {
                        instance: Some("claude-code".into()),
                        supported: true,
                        models: vec![
                            model("claude-sonnet-4-6", "Claude Sonnet 4.6", "anthropic", "Anthropic"),
                            model("claude-opus-4-7", "Claude Opus 4.7", "anthropic", "Anthropic"),
                            model("claude-haiku-4-5", "Claude Haiku 4.5", "anthropic", "Anthropic"),
                        ],
                        default_model: Some("claude-sonnet-4-6".into()),
                        free_hosted_models: false,
                        modes: ["ask-first", "accept-edits", "auto", "plan", "full-access"]
                            .into_iter()
                            .map(|id| ModeInfo {
                                id: id.into(),
                                name: String::new(),
                            })
                            .collect(),
                        steering: true,
                    }),
                    AgentEvent::Offer(Offer {
                        instance: Some("acp-local".into()),
                        supported: true,
                        models: vec![model("local/coder-14b", "Coder 14B", "local", "Local")],
                        default_model: Some("local/coder-14b".into()),
                        free_hosted_models: false,
                        modes: ["ask-first", "plan", "full-access"]
                            .into_iter()
                            .map(|id| ModeInfo {
                                id: id.into(),
                                name: String::new(),
                            })
                            .collect(),
                        steering: true,
                    }),
                ]
            },
            then: vec![action(ThreadAction::New), Then::Picker],
        },
        "request-question" => Scene {
            events: {
                let mut t = turn(
                    1,
                    "Set up session persistence for the background worker.",
                    "I checked the existing config loader and have two quick questions before scaffolding the store.",
                    TurnState::Working,
                    (120, 0),
                );
                t.requests = vec![Request {
                    id: "r-q".into(),
                    act: None,
                    subagent: None,
                    kind: "question".into(),
                    title: "Question".into(),
                    detail: "Which store?".into(),
                    path: None,
                    answers: vec![RequestAnswer {
                        answer: "no".into(),
                        name: "Skip".into(),
                    }],
                    questions: vec![
                        RequestQuestion {
                            id: "q-1".into(),
                            header: Some("Storage".into()),
                            prompt: "Which storage backend should hold background jobs?".into(),
                            multi_select: false,
                            options: vec![
                                RequestQuestionOption {
                                    id: "option-1".into(),
                                    label: "SQLite (Recommended)".into(),
                                    description: Some("Single local file with WAL mode and zero daemon setup.".into()),
                                    preview: Some("PRAGMA journal_mode = WAL;\nCREATE TABLE jobs (id TEXT PRIMARY KEY, state TEXT NOT NULL);".into()),
                                },
                                RequestQuestionOption {
                                    id: "option-2".into(),
                                    label: "In-memory".into(),
                                    description: Some("Fastest for tests, does not persist across restarts.".into()),
                                    preview: None,
                                },
                            ],
                        },
                        RequestQuestion {
                            id: "q-2".into(),
                            header: Some("Safeguards".into()),
                            prompt: "Which safeguards should be enabled by default?".into(),
                            multi_select: true,
                            options: vec![
                                RequestQuestionOption {
                                    id: "option-1".into(),
                                    label: "Retry backoff".into(),
                                    description: Some("Exponential backoff on transient I/O errors.".into()),
                                    preview: None,
                                },
                                RequestQuestionOption {
                                    id: "option-2".into(),
                                    label: "Dead-letter log".into(),
                                    description: None,
                                    preview: None,
                                },
                            ],
                        },
                    ],
                    state: RequestState::Waiting,
                    answer: None,
                    sending: None,
                }];
                with(resumed("t-q", "Set up session persistence", HOME, vec![t]))
            },
            then: Vec::new(),
        },
        "request-question-multi" => Scene {
            events: {
                let mut t = turn(
                    1,
                    "Set up session persistence for the background worker.",
                    "I checked the existing config loader and have two quick questions before scaffolding the store.",
                    TurnState::Working,
                    (120, 0),
                );
                t.requests = vec![Request {
                    id: "r-q".into(),
                    act: None,
                    subagent: None,
                    kind: "question".into(),
                    title: "Question".into(),
                    detail: "Which store?".into(),
                    path: None,
                    answers: vec![RequestAnswer {
                        answer: "no".into(),
                        name: "Skip".into(),
                    }],
                    questions: vec![
                        RequestQuestion {
                            id: "q-1".into(),
                            header: Some("Storage".into()),
                            prompt: "Which storage backend should hold background jobs?".into(),
                            multi_select: false,
                            options: vec![
                                RequestQuestionOption {
                                    id: "option-1".into(),
                                    label: "SQLite (Recommended)".into(),
                                    description: Some("Single local file with WAL mode and zero daemon setup.".into()),
                                    preview: None,
                                },
                                RequestQuestionOption {
                                    id: "option-2".into(),
                                    label: "In-memory".into(),
                                    description: Some("Fastest for tests, does not persist across restarts.".into()),
                                    preview: None,
                                },
                            ],
                        },
                        RequestQuestion {
                            id: "q-2".into(),
                            header: Some("Safeguards".into()),
                            prompt: "Which safeguards should be enabled by default?".into(),
                            multi_select: true,
                            options: vec![
                                RequestQuestionOption {
                                    id: "option-1".into(),
                                    label: "Retry backoff".into(),
                                    description: Some("Exponential backoff on transient I/O errors.".into()),
                                    preview: None,
                                },
                                RequestQuestionOption {
                                    id: "option-2".into(),
                                    label: "Dead-letter log".into(),
                                    description: None,
                                    preview: None,
                                },
                            ],
                        },
                    ],
                    state: RequestState::Waiting,
                    answer: None,
                    sending: None,
                }];
                with(resumed("t-q", "Set up session persistence", HOME, vec![t]))
            },
            then: vec![
                Then::Intent(AgentIntent::QuestionToggleOption {
                    request: "r-q".into(),
                    question_id: "q-1".into(),
                    option_label: "SQLite (Recommended)".into(),
                }),
                Then::Intent(AgentIntent::QuestionAdvance { request: "r-q".into() }),
                Then::Intent(AgentIntent::QuestionToggleOption {
                    request: "r-q".into(),
                    question_id: "q-2".into(),
                    option_label: "Retry backoff".into(),
                }),
            ],
        },
        "request-plan" => Scene {
            events: {
                let mut t = turn(
                    1,
                    "Plan a clean migration from polling to event-driven reload.",
                    "Here is the proposed implementation plan ready for your review.",
                    TurnState::Working,
                    (120, 0),
                );
                t.mode = Some("plan".into());
                t.requests = vec![Request {
                    id: "r-plan".into(),
                    act: None,
                    subagent: None,
                    kind: "plan".into(),
                    title: "Approve plan".into(),
                    detail: "# Event-driven config reload\n- Replace the 2s timer loop with inotify watches on the settings path.\n+ Debounce burst file saves over 75ms before reloading.\n\n# Verification\n- Add a unit test simulating atomic rename saves.".into(),
                    path: Some("/home/crowbar/plan.md".into()),
                    answers: vec![
                        RequestAnswer {
                            answer: "once".into(),
                            name: "Approve".into(),
                        },
                        RequestAnswer {
                            answer: "no".into(),
                            name: "Reject".into(),
                        },
                    ],
                    questions: Vec::new(),
                    state: RequestState::Waiting,
                    answer: None,
                    sending: None,
                }];
                with(resumed("t-plan", "Plan event-driven reload", HOME, vec![t]))
            },
            then: Vec::new(),
        },
        "trouble" => Scene {
            events: with(trouble_thread()),
            then: vec![action(ThreadAction::Subagent("sub-1".into()))],
        },
        "failed" => Scene {
            events: {
                let mut thread = trouble_thread();
                thread.turns.truncate(1);
                thread.working = false;
                with(thread)
            },
            then: Vec::new(),
        },
        "offline" => Scene {
            events: {
                let mut events = with(request_thread());
                events.push(AgentEvent::Disconnected);
                events
            },
            then: Vec::new(),
        },
        "project" => Scene {
            events: with(settled()),
            then: vec![action(ThreadAction::AskMakeProject)],
        },
        "project-name" => Scene {
            events: with(settled()),
            then: vec![
                action(ThreadAction::AskMakeProject),
                Then::ProjectSource("new"),
                Then::ProjectName("browser-defaults"),
            ],
        },
        "project-folder" => Scene {
            events: with(settled()),
            then: vec![
                action(ThreadAction::AskMakeProject),
                Then::ProjectSource("folder"),
                Then::Event(Box::new(dirs())),
            ],
        },
        "delete" => Scene {
            events: with(settled()),
            then: vec![action(ThreadAction::AskDelete)],
        },
        "waits-many" => Scene {
            events: {
                let mut events = vec![
                    connected(Some(waits_thread())),
                    home(),
                    threads_with_site("done"),
                    offer(),
                    efforts(),
                    commands("t-site"),
                ];
                // As many waits as a thread may have.
                let AgentEvent::Waits(mut many) = waits() else {
                    unreachable!("waits lists waits");
                };
                for n in 0..5 {
                    many.push(wait(
                        &format!("w-f{n}a5b6c7d8e9"),
                        "window_opened",
                        &format!("A window opens (title with \"report {n}\")"),
                        false,
                        None,
                        None,
                        0,
                    ));
                }
                events.push(AgentEvent::Waits(many));
                events
            },
            then: Vec::new(),
        },
        "waits" | "waits-list" => Scene {
            events: vec![
                connected(Some(waits_thread())),
                home(),
                threads_with_site("done"),
                offer(),
                efforts(),
                commands("t-site"),
                waits(),
            ],
            then: if name == "waits-list" {
                vec![action(ThreadAction::List)]
            } else {
                Vec::new()
            },
        },
        _ => Scene {
            events: with(long_thread()),
            then: vec![action(ThreadAction::Acts(1))],
        },
    }
}

/// The bar gallery's scenes, by name.
pub const BAR_SCENES: [&str; 5] = ["plain", "agent-workspaces", "visiting", "menu", "themes"];

/// What the bar gallery shows: a scene, in a theme.
struct BarOptions {
    scene: String,
    theme: Theme,
}

fn bar_options(args: Vec<String>) -> anyhow::Result<BarOptions> {
    let mut args = args.into_iter();
    let scene = args
        .next()
        .with_context(|| format!("Name a scene: {}", BAR_SCENES.join(", ")))?;
    if !BAR_SCENES.contains(&scene.as_str()) {
        bail!("No scene {scene}. The scenes: {}", BAR_SCENES.join(", "));
    }
    let mut out = BarOptions {
        scene,
        theme: Theme::Dark,
    };
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--theme" => {
                out.theme = match value.as_str() {
                    "dark" => Theme::Dark,
                    "light" => Theme::Light,
                    "warm-paper" => Theme::WarmPaper,
                    other => bail!("No theme {other}: dark, light, or warm-paper"),
                }
            }
            // The bar spans whatever display it is on; the flag is taken so a
            // capture script can pass the drawer gallery's flags unchanged.
            "--display-width" => {
                let _: f32 = value.parse().context("--display-width takes pixels")?;
            }
            other => bail!("Unknown flag {other}"),
        }
    }
    Ok(out)
}

/// The desktop a bar scene shows: the person's terminal on workspace 1 with
/// the keyboard, and, but for `plain`, two threads' windows.
fn bar_snapshot(scene: &str) -> Snapshot {
    let window = |id: &str, class: &str, title: &str, workspace: i32, thread: Option<&str>| Client {
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: workspace },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: thread.map(str::to_string),
    };
    let foot = window("0x2", "foot", "foot — ~/src", 1, None);
    let mut clients = vec![foot.clone()];
    if scene != "plain" {
        clients.extend([
            window(
                "0x3",
                "foot",
                "~/build",
                crate::compositor::AGENT_WORKSPACE,
                Some("t-build"),
            ),
            window("0x4", "foot", "make check", 2, Some("t-build")),
            window(
                "0x5",
                "chromium",
                "Bank sign-in",
                crate::compositor::AGENT_WORKSPACE,
                Some("t-bank"),
            ),
        ]);
    }
    Snapshot {
        workspace: 1,
        clients,
        active: foot,
        connected: true,
        locked: false,
        visiting: (scene == "visiting").then(|| "t-build".to_string()),
    }
}

/// The threads a bar scene knows of, so each chip shows its thread's title.
fn bar_threads() -> AgentEvent {
    AgentEvent::Threads {
        threads: vec![
            summary("t-build", "Fix the build", HOME, "working", 20, 0),
            summary("t-bank", "Sign in to the bank portal", HOME, "working", 60, 0),
        ],
        finished: true,
    }
}

/// The installed themes a bar scene knows of: the built-ins, with the one
/// matching `theme` active on its first background.
fn bar_theme_catalog(theme: Theme) -> crate::appearance::ThemeCatalog {
    let id = match theme {
        Theme::Dark => "nullkeel-dark",
        Theme::Light => "nullkeel-light",
        Theme::WarmPaper => "warm-paper",
    };
    let active = crowbar_theme::builtin_theme(id).expect("a built-in theme");
    let background = active.backgrounds.first().cloned();
    crate::appearance::ThemeCatalog {
        active: crowbar_theme::ActiveTheme::from_theme(active, false, background),
        themes: crowbar_theme::builtin_themes(),
    }
}

/// Shows the bar in a scene: `--bar-gallery <scene>`.
pub fn run_bar(args: Vec<String>) -> anyhow::Result<()> {
    let options = bar_options(args)?;
    let (tx, _rx) = events::channel();
    gpui_platform::application().with_assets(Assets).run(move |cx| {
        crowbar_ui::load_fonts(cx);
        ui::bind_keys(cx);
        let controller = AgentController::new(true);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        let preferences = Preferences {
            theme: options.theme,
            ..Default::default()
        };
        let model = cx.new(|_| {
            Model::new(
                preferences,
                controller,
                None,
                agent_view,
                tx,
                CompositorClient::disconnected(),
                LauncherClient::from_env(),
                UnlockClient::from_env(),
                None,
            )
        });
        let scene = options.scene.clone();
        model.update(cx, |m, _| {
            m.snapshot = bar_snapshot(&scene);
            m.clock = "Fri, Dec 4 · 09:15".into();
            if scene == "themes" {
                m.themes = Some(bar_theme_catalog(options.theme));
            }
        });
        if scene != "plain" {
            handle_agent_event(&model, bar_threads(), cx);
            let effects = model.update(cx, |m, _| {
                m.agent.handle_intent(AgentIntent::SharesState {
                    allowances: Vec::new(),
                    active_uses: vec![ActiveWindowUse {
                        thread: "t-bank".into(),
                        window: "0x5".into(),
                    }],
                    active_streams: Vec::new(),
                    stopped: false,
                })
            });
            apply_effects_from_app(&model, effects, cx);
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
        if scene == "menu" {
            // Under t-build's chip, the second, since chips go in the order
            // of their threads' IDs: past the bar's padding, the
            // applications button, two dividers, the four numbered chips,
            // and t-bank's chip.
            crate::agent_workspaces::toggle_menu(model.clone(), "t-build".into(), 172., cx);
        }
        if scene == "themes" {
            crate::appearance::toggle_theme_switcher(model.clone(), cx);
        }
        cx.refresh_windows();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BAR_SCENES, SCENES, Then, bar_options, bar_snapshot, bar_theme_catalog, options, scene};
    use crate::{
        agent::{AgentController, AgentIntent, ThreadAction},
        appearance::Theme,
    };

    #[test]
    fn every_scene_reaches_a_state_from_its_records() {
        for name in SCENES {
            let scene = scene(name);
            let mut controller = AgentController::new(true);
            for event in scene.events {
                let _ = controller.handle_event(event);
            }
            let _ = controller.handle_intent(AgentIntent::DrawerOpened);
            for then in scene.then {
                let intent = match then {
                    Then::Event(event) => {
                        let _ = controller.handle_event(*event);
                        continue;
                    }
                    Then::Intent(intent) => intent,
                    Then::Draft(text) => AgentIntent::DraftChanged(text.into()),
                    Then::Picker => AgentIntent::PickerOpened,
                    Then::ProjectSource("new") => {
                        AgentIntent::Action(ThreadAction::PickProjectPlace("~/Projects".into()))
                    }
                    Then::ProjectSource(_) => AgentIntent::Action(ThreadAction::ToggleProjectBrowse),
                    Then::ProjectName(text) => AgentIntent::ProjectNameChanged(text.into()),
                    // A row's menu and the field its title is named in are
                    // the view's: the controller hears of neither.
                    Then::ThreadMenu { thread, .. } | Then::Rename(thread) => {
                        assert!(
                            controller.state().threads.iter().any(|t| t.thread == thread),
                            "{name}: {thread} is listed"
                        );
                        continue;
                    }
                };
                let _ = controller.handle_intent(intent);
            }
            let state = controller.state();
            match name {
                "first-run" => assert!(state.needs_first_run_card() && state.needs_model_choice(), "{name}"),
                "first-run-no-harness" => assert!(state.needs_first_run_card() && state.no_harness, "{name}"),
                "list" | "list-menu" | "list-menu-copy" | "list-rename" => assert!(state.list_view, "{name}"),
                "list-delete" => {
                    assert!(controller.confirm_delete(), "{name}");
                    assert_eq!(
                        controller.render_snapshot().delete_target.as_deref(),
                        Some("t-long"),
                        "{name}"
                    );
                }
                "waits" => assert_eq!(state.waits_of("t-site").len(), 3, "{name}"),
                "waits-many" => assert_eq!(state.waits_of("t-site").len(), 8, "{name}"),
                "waits-list" => {
                    assert!(state.list_view, "{name}");
                    assert_eq!(state.waits_note("t-site").as_deref(), Some("3 waits, 1 held"), "{name}");
                }
                "empty" | "share-clipboard-menu" => assert!(state.turns.is_empty() && !state.list_view, "{name}"),
                "offline" => assert!(!state.connected, "{name}"),
                "commands" | "models" => assert!(controller.menu().is_some(), "{name}"),
                "picker" => assert_eq!(state.shown_mode().as_deref(), Some("full-access"), "{name}"),
                "picker-instances" => assert_eq!(state.enabled_instances().len(), 2, "{name}"),
                "picker-claude" => {
                    assert_eq!(state.active_instance(), Some("claude-code"), "{name}");
                    assert_eq!(state.modes.len(), 5, "{name}");
                }
                "request-question" => {
                    let req = &state.turns[0].requests[0];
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
                    let req = &state.turns[0].requests[0];
                    assert_eq!(req.kind, "plan", "{name}");
                }
                "request-act" => {
                    let req = &state.turns[0].requests[0];
                    let card = crate::agent::action_request(&req.title, &req.detail, |_| None).expect("an action");
                    assert_eq!(card.fields.len(), 1, "{name}");
                }
                "project" | "project-name" | "project-folder" => {
                    assert!(controller.project_form_open(), "{name}")
                }
                "delete" => assert!(controller.confirm_delete(), "{name}"),
                _ => assert!(!state.turns.is_empty(), "{name}"),
            }
        }
    }

    #[test]
    fn each_bar_scene_parses_and_an_unknown_one_is_refused() {
        for name in BAR_SCENES {
            let ok = bar_options(vec![name.into(), "--theme".into(), "light".into()]).unwrap();
            assert_eq!(ok.scene, name);
            assert_eq!(ok.theme, Theme::Light);
            let snapshot = bar_snapshot(name);
            assert_eq!(snapshot.active.title, "foot — ~/src", "{name}");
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
            (Theme::Dark, "nullkeel-dark"),
            (Theme::Light, "nullkeel-light"),
            (Theme::WarmPaper, "warm-paper"),
        ] {
            let catalog = bar_theme_catalog(theme);
            assert_eq!(catalog.themes.len(), crowbar_theme::BUILTIN_THEME_IDS.len());
            assert_eq!(catalog.active.theme_id, id);
            assert_eq!(catalog.active.background.as_deref(), Some("signal-feather.png"));
        }
    }

    #[test]
    fn an_unknown_scene_or_flag_is_refused() {
        assert!(options(vec![]).is_err());
        assert!(options(vec!["nowhere".into()]).is_err());
        assert!(options(vec!["thread".into(), "--theme".into(), "plaid".into()]).is_err());
        let ok = options(vec!["thread".into(), "--theme".into(), "light".into()]).unwrap();
        assert_eq!(ok.theme, Theme::Light);
    }
}
