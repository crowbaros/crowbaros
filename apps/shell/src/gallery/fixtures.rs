// SPDX-License-Identifier: MIT
use crate::agent::{
    AgentEvent, AgentIntent, QuoteSource, QuoteTarget, StagedImage,
    controller::{QuoteAt, QuoteInput},
    types::{
        Act, ActState, CommandInfo, DirEntry, DirListing, EffortInfo, ModeInfo, ModelInfo, Note, Offer, Queued,
        Request, RequestAnswer, RequestState, ResumedThread, StatusInfo, Steer, Subagent, SubagentMessage,
        SubagentState, ThreadSummary, Turn, TurnState, WaitWire, unix_now,
    },
};
use crowbar_protocol::lever::{FailureCause, NotePlace, RetryOffer, TaskReport, TurnFailure};

use crowbar_protocol::lever::SwitchInfo;

pub(super) const HOME: &str = "/home/crowbar";

pub(super) fn status(models_chosen: bool) -> StatusInfo {
    StatusInfo {
        lever_version: "0.2.0".into(),
        harness_started: true,
        harnesses: vec!["OpenCode".into()],
        harness_ids: vec!["opencode".into()],
        sign_in: Default::default(),
        free_hosted_models: models_chosen,
        models_chosen,
        default_mode: Some("ask-first".into()),
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_error: None,
    }
}

pub(super) fn connected(resumed: Option<ResumedThread>) -> AgentEvent {
    AgentEvent::Connected {
        status: status(true),
        resumed: resumed.map(Box::new),
        preserved_thread: None,
        resume_error: None,
    }
}

pub(super) fn model(id: &str, name: &str, provider: &str, provider_name: &str) -> ModelInfo {
    ModelInfo {
        auto_unavailable: false,
        id: id.into(),
        name: name.into(),
        provider: Some(provider.into()),
        provider_name: Some(provider_name.into()),
        starred: false,
        added: false,
        switches: Default::default(),
    }
}

pub(super) fn offer() -> AgentEvent {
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
        access_source: None,
        requires_mode: false,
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

pub(super) fn claude_switches() -> Vec<SwitchInfo> {
    [
        (
            "fast",
            "Fast",
            "Faster replies that use credits at a higher rate, even when your plan has usage left.",
        ),
        (
            "ultracode",
            "Ultracode",
            "Can start many subagents on each task and use many more tokens.",
        ),
    ]
    .into_iter()
    .map(|(id, name, description)| SwitchInfo {
        id: id.into(),
        name: name.into(),
        description: description.into(),
    })
    .collect()
}

pub(super) fn efforts() -> AgentEvent {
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

pub(super) fn commands(thread: &str) -> AgentEvent {
    let command = |name: &str, description: &str| CommandInfo {
        kind: Default::default(),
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

pub(super) fn desktop_context_tool_detail() -> String {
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

pub(super) fn act(id: &str, kind: &str, title: &str, state: ActState, detail: Option<&str>) -> Act {
    Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: id.into(),
        kind: kind.into(),
        title: title.into(),
        state,
        detail: detail.map(Into::into),
        at: None,
        seq: None,
        cut_bytes: None,
    }
}

pub(super) fn turn(number: u64, message: &str, answer: &str, state: TurnState, ago: (i64, i64)) -> Turn {
    let now = unix_now();
    let working = matches!(state, TurnState::Working);
    Turn {
        tasks: Vec::new(),
        turn: number,
        message: message.into(),
        sender: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        acts: Vec::new(),
        thoughts: Vec::new(),
        compactions: Vec::new(),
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
        from_task: false,
        assignment: false,
        changes: None,
        cut_message: None,
        cut_answer: None,
        failure: None,
        retry: None,
        videos: Vec::new(),
        steered: Vec::new(),
        queued: Vec::new(),
    }
}

pub(super) fn answers() -> Vec<RequestAnswer> {
    [("once", "Allow once"), ("always", "Always allow"), ("no", "Reject")]
        .into_iter()
        .map(|(answer, name)| RequestAnswer {
            answer: answer.into(),
            name: name.into(),
        })
        .collect()
}

pub(super) fn resumed(thread: &str, title: &str, cwd: &str, turns: Vec<Turn>) -> ResumedThread {
    let working = turns.last().is_some_and(|t| matches!(t.state, TurnState::Working));
    ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: thread.into(),
        title: title.into(),
        cwd: cwd.into(),
        instance: Some("opencode".into()),
        session_instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        model: Some("anthropic/claude-sonnet-5-5".into()),
        effort: Some("medium".into()),
        switches: Default::default(),
        mode: Some("ask-first".into()),
        working,
        pending_move: None,
        moves: Vec::new(),
        turns,
    }
}

pub(super) const CHROME_ANSWER: &str = "\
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

pub(super) const SUBAGENT_LOOKING: &str = "The log has the cron runs. I'll search it for the backup job.";
pub(super) const SUBAGENT_FOUND: &str = "The last run was Tuesday at 02:00 and ended with exit status 1.";

/// Puts each act where the turn's answer stands after `said`, as Lever
/// marks an act that began once those words had come.
pub(super) fn after(said: &str, acts: Vec<Act>) -> Vec<Act> {
    acts.into_iter()
        .map(|act| Act {
            at: Some(said.len()),
            ..act
        })
        .collect()
}

pub(super) fn generated_image_thread(missing: bool) -> ResumedThread {
    use crate::agent::types::{GeneratedImageCard, ImageLaunch};
    use crowbar_protocol::lever::{GeneratedImageSource, GeneratedImageWire, TOOL_GENERATE_IMAGE};
    let mut landscape = turn(
        1,
        "Draw a sunset over the mountains for a postcard.",
        "I used warm colors for the sky and left the ridgeline in shadow.",
        TurnState::Done,
        (52, 24),
    );
    let mut completed = act(
        "act-sunset",
        TOOL_GENERATE_IMAGE,
        "Generate image",
        ActState::Done,
        None,
    );
    completed.at = Some(0);
    completed.seq = Some(1);
    let (height, thumb_width, thumb_height) = if missing { (1536, 160, 240) } else { (768, 240, 180) };
    completed.generated_image = Some(GeneratedImageCard {
        image: std::sync::Arc::new(GeneratedImageWire {
            id: "image-sunset".into(),
            mime_type: "image/png".into(),
            width: 1024,
            height,
            source: if missing {
                GeneratedImageSource::Harness("Studio".into())
            } else {
                GeneratedImageSource::Provider("OpenAI Images".into())
            },
            model: if missing {
                "studio/illustrator-portrait-v2".into()
            } else {
                "gpt-image-1".into()
            },
            thumbnail_base64: picture_sized("dusk", thumb_width, thumb_height).data_base64.to_string(),
        }),
        launch: if missing {
            ImageLaunch::Missing
        } else {
            ImageLaunch::Ready
        },
    });
    landscape.acts.push(completed);
    resumed("t-sunset", "Sunset postcard", HOME, vec![landscape])
}

pub(super) fn chrome_thread() -> ResumedThread {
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
pub(super) fn request_act_thread() -> ResumedThread {
    let mut first = turn(
        1,
        "Open the CrowbarOS site in the browser.",
        "I'll open it in Chromium.",
        TurnState::Working,
        (6, 0),
    );
    first.acts = vec![act("a1", "other", "crowbar_apps_start", ActState::Pending, None)];
    first.requests = vec![Request {
        secret: None,
        choice: None,
        note: None,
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

pub(super) fn thread_choice_thread(chosen: bool) -> ResumedThread {
    let mut first = turn(
        1,
        "Review what my other thread changed in the build.",
        if chosen {
            "I can read that thread now. I'll start with the failed command."
        } else {
            ""
        },
        TurnState::Working,
        (12, 0),
    );
    first.requests = vec![Request {
        secret: None,
        choice: Some(Box::new(crowbar_protocol::lever::ThreadRequest {
            search: None,
            chosen: chosen.then(|| crowbar_protocol::lever::ThreadChoice {
                thread: "t-long".into(),
                title: "Why the nested compositor build fails on my desktop but passes in CI".into(),
                project: Some("crowbaros".into()),
            }),
            readable: chosen,
        })),
        note: None,
        id: "r1".into(),
        act: None,
        subagent: None,
        kind: crowbar_protocol::lever::TOOL_REQUEST_THREAD.into(),
        title: "Review the build changes and the command that failed.".into(),
        detail: String::new(),
        path: None,
        answers: Vec::new(),
        questions: Vec::new(),
        state: if chosen {
            RequestState::Answered
        } else {
            RequestState::Waiting
        },
        answer: chosen.then(|| "once".into()),
        sending: None,
    }];
    resumed("t-chrome", "Set Chrome as the default browser", HOME, vec![first])
}

pub(super) fn request_thread() -> ResumedThread {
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
            secret: None,
            choice: None,
            note: None,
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
            secret: None,
            choice: None,
            note: None,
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

pub(super) fn trouble_thread() -> ResumedThread {
    let mut first = turn(
        1,
        "Find out why the nightly backup has not run since Tuesday.",
        "",
        TurnState::Failed("ECONNREFUSED: Unable to connect. Is the computer able to access the url?".into()),
        (4000, 3970),
    );
    first.failure = Some(TurnFailure {
        resets_at: None,
        cause: FailureCause::Unreachable,
        instance: Some("opencode".into()),
        harness: "OpenCode".into(),
        offers_sign_in: false,
    });
    first.retry = Some(RetryOffer {
        ask: Some("This turn ran “sv status backup”. Retry may repeat that work.".into()),
        leaves_out_shares: false,
        reset_hold: None,
    });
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
        told: None,
        progress: false,
    }];
    second.acts = vec![act(
        "a2",
        "command",
        "xbps-query -f restic | grep sv",
        ActState::Working,
        None,
    )];
    second.subagents = vec![Subagent {
        parent: None,
        controls: None,
        id: "sub-1".into(),
        title: "Read the backup logs".into(),
        state: SubagentState::Working,
        started: Some(unix_now() - 60),
        ended: None,
        at: None,
        seq: None,
        videos: Vec::new(),
        messages: vec![
            SubagentMessage {
                role: "prompt".into(),
                text: "Read /var/log/socklog/cron and say when the backup job last ran, and how it ended.".into(),
                seq: None,
                videos: Vec::new(),
            },
            SubagentMessage {
                role: "answer".into(),
                text: format!("{SUBAGENT_LOOKING}\n\n{SUBAGENT_FOUND}"),
                seq: None,
                videos: Vec::new(),
            },
        ],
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
        sender: None,
        state: "queued".into(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
    }];
    second.steered = vec![Steer {
        text: "It runs from cron, not as a service.".into(),
        sender: None,
        at: 68,
        seq: None,
        created_at: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
    }];
    resumed("t-backup", "Nightly backup stopped running", HOME, vec![first, second])
}

/// A thread whose working turn set three subagents on a review.
pub(super) fn subagents_thread() -> ResumedThread {
    let now = unix_now();
    let asked = |role: &str, text: &str| SubagentMessage {
        role: role.into(),
        text: text.into(),
        seq: None,
        videos: Vec::new(),
    };
    let mut review = turn(
        1,
        "Review the change to the lock screen before I open the pull request.",
        "I've set three subagents on the change: one for the compositor, one for the shell, and one to run the checks.",
        TurnState::Working,
        (131, 0),
    );
    review.acts = vec![act("a1", "command", "git diff --stat main", ActState::Done, None)];
    review.subagents = vec![
        Subagent {
            parent: None,
            controls: None,
            id: "sub-1".into(),
            title: "Review the compositor's lock handling".into(),
            state: SubagentState::Working,
            started: Some(now - 113),
            ended: None,
            at: None,
            seq: None,
            videos: Vec::new(),
            messages: vec![
                asked(
                    "prompt",
                    "Read compositor/src/lock.rs on this branch and say whether a key can reach a window while the lock is going up.",
                ),
                asked(
                    "answer",
                    "The lock surface is mapped before focus moves. I'm checking the path a resize takes.",
                ),
            ],
            acts: vec![
                Act {
                    at: Some(0),
                    ..act("s1", "read", "compositor/src/lock.rs", ActState::Done, None)
                },
                Act {
                    at: Some(46),
                    ..act(
                        "s2",
                        "search",
                        "set_keyboard_focus in compositor/src",
                        ActState::Working,
                        None,
                    )
                },
            ],
        },
        Subagent {
            parent: None,
            controls: None,
            id: "sub-2".into(),
            title: "Review the shell's lock screen".into(),
            state: SubagentState::Done,
            started: Some(now - 113),
            ended: Some(now - 72),
            at: None,
            seq: None,
            videos: Vec::new(),
            messages: vec![
                asked(
                    "prompt",
                    "Read apps/shell/src/lock.rs and say what changed in how the password field takes keys.",
                ),
                asked(
                    "answer",
                    "The field takes keys only once the lock layer has the keyboard. Nothing else changed.",
                ),
            ],
            acts: vec![
                act("s3", "read", "apps/shell/src/lock.rs", ActState::Done, None),
                act(
                    "s4",
                    "search",
                    "KeyboardInteractivity in apps/shell",
                    ActState::Done,
                    None,
                ),
                act("s5", "read", "apps/shell/src/ui.rs", ActState::Done, None),
            ],
        },
        Subagent {
            parent: None,
            controls: None,
            id: "sub-3".into(),
            title: "Run the compositor check".into(),
            state: SubagentState::Failed("The check could not start: no display for the nested compositor.".into()),
            started: Some(now - 113),
            ended: Some(now - 96),
            at: None,
            seq: None,
            videos: Vec::new(),
            messages: vec![asked(
                "prompt",
                "Run lab/void/compositor_check.py and report what fails.",
            )],
            acts: vec![act(
                "s6",
                "command",
                "lab/void/compositor_check.py --no-build",
                ActState::Failed,
                None,
            )],
        },
    ];
    resumed("t-review", "Review the lock screen change", HOME, vec![review])
}

pub(super) const LONG_BRIEF: &str = "\
# Check the retry worker

Read `worker/retry.py` and `worker/store.py`, then say what a restart does to a job that has **already failed twice**.

## What to look for

- Where the attempt count is kept, and whether `next_attempt` survives a restart
- A test that covers a restart between two attempts
- Anything the [retry notes](https://example.org/notes/retry) promise that the code does not do

## How to check

Run the recovery tests on their own first:

```sh
python3 -m unittest tests.test_recovery -v
```

1. Record each failure with the line it comes from.
2. Change nothing in `worker/`.

> A job is allowed three attempts in all, however often the worker restarts.

Finish with a short list of what to fix, most serious first.";

pub(super) fn subagent_work_thread() -> ResumedThread {
    let now = unix_now();
    let said = |role: &str, text: &str| SubagentMessage {
        role: role.into(),
        text: text.into(),
        seq: None,
        videos: Vec::new(),
    };
    let first = "The worker keeps `next_attempt` in the store. I'm checking where the count goes.";
    let found = "\n\nThe count stays in memory, so a restart gives a job three more attempts.";
    let second = "The recovery tests start from an empty store. I'll run them with two failures saved.";
    let asked = first.len() + found.len();
    let output = (1..=24)
        .map(|n| format!("test_restart_{n:02} (tests.test_recovery.Restart) ... ok"))
        .collect::<Vec<_>>()
        .join("\n");
    let at = |place: usize, act: Act| Act { at: Some(place), ..act };
    let mut turn = turn(
        1,
        "Find out what a restart does to a failing job.",
        "A subagent is reading the worker.",
        TurnState::Working,
        (131, 0),
    );
    turn.mode = Some("full-access".into());
    turn.subagents = vec![Subagent {
        parent: None,
        controls: None,
        id: "sub-retry".into(),
        title: "Check the retry worker".into(),
        state: SubagentState::Working,
        started: Some(now - 113),
        ended: None,
        at: None,
        seq: None,
        videos: Vec::new(),
        messages: vec![
            said("prompt", LONG_BRIEF),
            said("answer", &format!("{first}{found}")),
            said("prompt", "Now run the recovery tests with two failed attempts saved."),
            said("answer", second),
        ],
        acts: vec![
            at(0, act("sw-1", "read", "worker/retry.py", ActState::Done, None)),
            at(0, act("sw-2", "read", "worker/store.py", ActState::Done, None)),
            at(
                0,
                act(
                    "sw-3",
                    "command",
                    "rg next_attempt worker",
                    ActState::Done,
                    Some("worker/store.py:41: next_attempt = row[3]"),
                ),
            ),
            at(
                first.len(),
                act("sw-4", "search", "attempts in worker", ActState::Done, None),
            ),
            at(
                asked,
                act("sw-5", "read", "tests/test_recovery.py", ActState::Done, None),
            ),
            at(
                asked + second.len(),
                act("sw-6", "edit", "/tmp/two-failures.json", ActState::Done, None),
            ),
            at(
                asked + second.len(),
                act(
                    "sw-7",
                    "command",
                    "python3 -m unittest tests.test_recovery -v",
                    ActState::Working,
                    Some(&output),
                ),
            ),
        ],
    }];
    resumed("t-retry", "What a restart does to a failing job", HOME, vec![turn])
}

/// A multi-turn thread exercising interleaved prose, grouped 1-line work bursts,
/// standalone and mid-burst reasoning, inline compaction, ShareAudit formatting,
/// and inline native subagent + delegated child rows (including Waiting for you).
pub(super) fn timeline_thread() -> ResumedThread {
    use crate::agent::types::{Compaction, Thought};
    use crowbar_protocol::lever::{CompactionState, DelegateAccess, TaskChanges, TaskChild, TaskState, TaskSummary};

    let now = unix_now();
    let asked = |role: &str, text: &str| SubagentMessage {
        role: role.into(),
        text: text.into(),
        seq: None,
        videos: Vec::new(),
    };

    let t1_intro = "I'm checking the retry worker and having two threads check the branch.";
    let t1_mid = "Both local checks ran; updating the retry policy and re-running tests.";
    let t1_end = "Updated the retry worker and gave two checks to other threads.";
    let t1_answer = format!("{t1_intro}\n\n{t1_mid}\n\n{t1_end}");
    let t1_mid_at = t1_intro.len() + 2;
    let t1_end_at = t1_mid_at + t1_mid.len() + 2;

    let mut first = turn(
        1,
        "Review and tighten the retry policy.",
        &t1_answer,
        TurnState::Done,
        (420, 360),
    );
    first.compactions = vec![Compaction {
        id: "cmp-1".into(),
        state: CompactionState::Completed,
        started: Some(now - 420),
        ended: Some(now - 418),
        at: Some(0),
        seq: Some(1),
    }];
    first.thoughts = vec![
        Thought {
            id: "th-standalone".into(),
            text:
                "Inspecting collaboration agents\nChecking which harnesses are configured before giving out the checks."
                    .into(),
            at: Some(0),
            seq: Some(2),
            cut_bytes: None,
        },
        Thought {
            id: "th-mid".into(),
            text: "Checking retry backoff bounds before editing worker.rs".into(),
            at: Some(t1_mid_at),
            seq: Some(3),
            cut_bytes: None,
        },
    ];
    first.acts = vec![
        Act {
            at: Some(t1_mid_at),
            ..act(
                "a-edit",
                "edit",
                "src/worker.rs",
                ActState::Done,
                Some("Updated retry backoff"),
            )
        },
        Act {
            at: Some(t1_mid_at),
            ..act(
                "a-cmd-1",
                "command",
                "cargo test retry",
                ActState::Failed,
                Some("exit status 1: retry_cap_holds failed"),
            )
        },
        Act {
            at: Some(t1_mid_at),
            ..act(
                "a-cmd-2",
                "command",
                "cargo test retry",
                ActState::Done,
                Some("test result: ok. 12 passed"),
            )
        },
        Act {
            at: Some(t1_end_at),
            ..act(
                "a-clip",
                "other",
                "read_clipboard",
                ActState::Done,
                Some(r#"{"kind":"clipboard","mime":"text/plain","bytes":42,"truncated":false,"timestamp":1}"#),
            )
        },
    ];
    first.notes = vec![Note {
        id: "n-told".into(),
        text: "Lever told the Agent: “Review retry backoff” finished. 1 other task is still running.".into(),
        told: Some(NotePlace {
            at: t1_end_at as u64,
            order: 1,
        }),
        progress: false,
    }];
    first.tasks = vec![
        TaskSummary {
            role: None,
            system_copy: None,
            fleet: None,
            access: DelegateAccess::FilesOnly,
            mode: "read-only+never".into(),
            why: None,
            copy: None,
            changes: None,
            discussion: None,
            recovery: None,
            retry: None,
            waiting: false,
            delegates: None,
            group_stopped: false,
            group_work_pending: false,
            stopping: false,
            pause: None,
            return_pending: false,
            report: TaskReport::Each,
            independent: false,
            id: "rev-done".into(),
            group: "retry-council".into(),
            group_purpose: Some("Retry policy check".into()),
            purpose: Some("Check retry backoff".into()),
            turn: 1,
            position: 0,
            state: TaskState::Done,
            instance: "claude".into(),
            model: "claude-sonnet-5-5".into(),
            effort: Some("high".into()),
            child: Some(TaskChild {
                thread: "child-done".into(),
                turn: 1,
            }),
            started: now - 355,
            ended: Some(now - 310),
            error: None,
            activity: None,
            progress_turn: None,
            prompt_may_have_been_sent: None,
            excerpt: Some("Score: 9/10. Retry cap and jitter look solid.".into()),
            at: None,
            seq: None,
            overlaps: Vec::new(),
            after: Vec::new(),
            project_limit: None,
            needs: None,
        },
        TaskSummary {
            role: None,
            system_copy: None,
            fleet: None,
            access: DelegateAccess::Parent,
            mode: "full-access".into(),
            why: None,
            copy: None,
            changes: Some(Box::new(TaskChanges {
                reported: vec!["tests/retry.rs".into()],
                reported_count: 1,
                unattributed: vec!["Cargo.lock".into()],
                unattributed_count: 1,
                alone: false,
            })),
            discussion: None,
            recovery: None,
            retry: None,
            waiting: false,
            delegates: None,
            group_stopped: false,
            group_work_pending: false,
            stopping: false,
            pause: None,
            return_pending: false,
            report: TaskReport::Each,
            independent: false,
            id: "rev-wait".into(),
            group: "retry-council".into(),
            group_purpose: Some("Retry policy check".into()),
            purpose: Some("Check test coverage".into()),
            turn: 1,
            position: 1,
            state: TaskState::Working,
            instance: "codex".into(),
            model: "gpt-5.4".into(),
            effort: Some("high".into()),
            child: Some(TaskChild {
                thread: "child-wait".into(),
                turn: 1,
            }),
            started: now - 350,
            ended: None,
            error: None,
            activity: Some("Waiting on scope clarification".into()),
            progress_turn: None,
            prompt_may_have_been_sent: None,
            excerpt: None,
            at: None,
            seq: None,
            overlaps: Vec::new(),
            after: Vec::new(),
            project_limit: None,
            needs: None,
        },
    ];

    let mut bg_compact = turn(2, "/compact", "", TurnState::Done, (240, 238));
    bg_compact.from_harness = true;
    bg_compact.compactions = vec![Compaction {
        id: "cmp-2".into(),
        state: CompactionState::Completed,
        started: Some(now - 240),
        ended: Some(now - 238),
        at: Some(0),
        seq: Some(1),
    }];

    let mut third = turn(
        3,
        "Summarize the remaining test gap.",
        "I ran the full check suite and delegated a quick audit to a native subagent.",
        TurnState::Done,
        (90, 45),
    );
    third.acts = vec![Act {
        at: Some(0),
        ..act(
            "a-cmd-3",
            "command",
            "cargo test --workspace",
            ActState::Done,
            Some("ok"),
        )
    }];
    third.subagents = vec![Subagent {
        parent: None,
        controls: None,
        id: "sub-audit".into(),
        title: "Audit retry edge cases".into(),
        state: SubagentState::Done,
        started: Some(now - 80),
        ended: Some(now - 50),
        at: Some(0),
        seq: Some(2),
        videos: Vec::new(),
        messages: vec![
            asked("prompt", "Check whether interrupted retries persist attempt counts."),
            asked(
                "answer",
                "Attempt counts are persisted before sleep and restored cleanly on restart.",
            ),
        ],
        acts: vec![act("sa-1", "read", "src/worker.rs", ActState::Done, None)],
    }];

    let mut thread = resumed(
        "t-timeline",
        "Retry policy timeline",
        HOME,
        vec![first, bg_compact, third],
    );
    thread.mode = Some("full-access".into());
    thread
}

/// Active working turn with settled earlier work plus shimmering live reasoning
/// and edit rows in the bottom active-turn footer.
pub(super) fn live_reasoning_thread() -> ResumedThread {
    use crate::agent::types::Thought;

    let intro = "I checked the formatting rules and ran the test suite.";
    let mut first = turn(
        1,
        "Format the multiline test fixtures and verify the suite.",
        intro,
        TurnState::Working,
        (195, 0),
    );
    first.acts = vec![
        Act {
            at: Some(0),
            seq: Some(1),
            ..act(
                "lr-cmd-1",
                "command",
                "cargo test -p crowbar-lever",
                ActState::Done,
                Some("test result: ok. 64 passed"),
            )
        },
        Act {
            at: Some(intro.len()),
            seq: Some(3),
            ..act(
                "lr-edit-1",
                "edit",
                "lever/src/claude/tests.rs",
                ActState::Working,
                Some("Formatting multiline test vectors in lever/src/claude/tests.rs"),
            )
        },
    ];
    first.thoughts = vec![Thought {
        id: "lr-thought-1".into(),
        text: "**Inspecting test fixtures**\nChecking existing formatting helpers.\n\n**Formatting multiline code**\nWrapping the JSON fixture arrays so each case stays readable and passes rustfmt."
            .into(),
        at: Some(intro.len()),
        seq: Some(2),
        cut_bytes: None,
    }];
    resumed("t-live-reasoning", "Format multiline test fixtures", HOME, vec![first])
}

/// Active working turn with an expanded live command output tail and an in-turn
/// waiting command surfaced in the unified `Waiting` row.
pub(super) fn live_command_tail_thread() -> ResumedThread {
    let mut first = turn(
        1,
        "Run the integration suite and watch the build log.",
        "Running the integration suite while following the build log.",
        TurnState::Working,
        (82, 0),
    );
    let tail_lines = (1..=28)
        .map(|i| format!("[00:{i:02}] running test suite::case_{i:02} ... ok"))
        .collect::<Vec<_>>()
        .join("\n");
    let wait_lines = (1..=18)
        .map(|i| format!("[build] step {i:02}: packaging artifact chunk {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    first.acts = vec![
        Act {
            at: Some(0),
            seq: Some(1),
            ..act(
                "lc-cmd-1",
                "command",
                "cargo test --test suite",
                ActState::Working,
                Some(&tail_lines),
            )
        },
        Act {
            at: Some(0),
            seq: Some(2),
            ..act(
                "lc-wait-1",
                "command",
                "tail -f build.log",
                ActState::Working,
                Some(&wait_lines),
            )
        },
    ];
    resumed(
        "t-live-tail",
        "Run integration suite and watch build log",
        HOME,
        vec![first],
    )
}

/// Active working turn with an in-progress context compaction row.
pub(super) fn live_compaction_thread() -> ResumedThread {
    use crate::agent::types::Compaction;
    use crowbar_protocol::lever::CompactionState;

    let now = unix_now();
    let mut first = turn(
        1,
        "Summarize the earlier investigation before continuing.",
        "",
        TurnState::Working,
        (14, 0),
    );
    first.compactions = vec![Compaction {
        id: "cmp-live".into(),
        state: CompactionState::InProgress,
        started: Some(now - 14),
        ended: None,
        at: Some(0),
        seq: Some(1),
    }];
    resumed(
        "t-live-compaction",
        "Summarize earlier investigation",
        HOME,
        vec![first],
    )
}

pub(super) const LONG_ANSWER: &str = "\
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

pub(super) fn long_thread() -> ResumedThread {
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

pub(super) fn summary(
    thread: &str,
    title: &str,
    cwd: &str,
    state: &str,
    updated_ago: i64,
    subagents: u64,
) -> ThreadSummary {
    ThreadSummary {
        conversation: false,
        result_on_hold: false,
        decisions: Vec::new(),
        finished: false,
        copy: None,
        side: None,
        order: None,
        last_reply: None,
        fork: None,
        project: None,
        project_choices: Vec::new(),
        parent: None,
        archived: false,
        moved_away: false,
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
        pending: Vec::new(),
        queued: false,
        subagents,
        mode: Some("ask-first".into()),
        unread: false,
        titling: false,
        closing: None,
    }
}

/// Puts a listed thread on a harness instance and one of its Models.
pub(super) fn on(mut thread: ThreadSummary, instance: &str, harness: &str, model: &str) -> ThreadSummary {
    thread.instance = Some(instance.into());
    thread.harness_name = Some(harness.into());
    thread.model = Some(model.into());
    thread
}

pub(super) fn follow_up_thread(taken: bool, runs_on: bool) -> ResumedThread {
    let text = "How far along is it? I need the browser in ten minutes.";
    let mut update = turn(
        1,
        "Update Chrome, then make it the default browser.",
        "There is a newer version. I'm installing it now.",
        TurnState::Working,
        (140, 0),
    );
    update.acts = vec![Act {
        seq: Some(1),
        at: Some(update.answer.len()),
        ..act(
            "a1",
            "command",
            "crowbar vendor-apps update google-chrome",
            ActState::Working,
            None,
        )
    }];
    if taken {
        update.steered = vec![Steer {
            text: text.into(),
            sender: None,
            at: update.answer.len(),
            seq: Some(2),
            created_at: Some(unix_now() - 20),
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
        }];
    } else {
        update.queued = vec![Queued {
            id: "q1".into(),
            text: text.into(),
            sender: None,
            state: "confirming".into(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
        }];
    }
    if runs_on {
        update.state = TurnState::Done;
        update.ended = Some(unix_now() - 10);
        update
            .answer
            .push_str("\n\nThe download is about half done. I'll make it the default browser once it's installed.");
        update.acts[0].state = ActState::Background;
        update.acts[0].detail = Some(
            "Moved to the background so that the Agent could read your message. Its output shows here once it ends."
                .into(),
        );
    }
    resumed("t-chrome", "Set Chrome as the default browser", HOME, vec![update])
}

pub(super) fn holds_messages(turn: &mut Turn) {
    turn.acts.clear();
    turn.retry = Some(RetryOffer {
        ask: None,
        leaves_out_shares: true,
        reset_hold: None,
    });
    turn.queued = vec![Queued {
        id: "q1".into(),
        text: "Then tell me how much room the backups take.".into(),
        sender: None,
        state: "queued".into(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
    }];
    let mut result = timeline_thread().turns.remove(0).tasks.remove(0);
    result.return_pending = true;
    turn.tasks = vec![result];
}

pub(super) fn needs_sign_in(turn: &mut Turn) {
    turn.acts.clear();
    turn.state = TurnState::Failed("Not logged in · Please run /login".into());
    turn.failure = Some(TurnFailure {
        resets_at: None,
        cause: FailureCause::NotSignedIn,
        instance: Some("claude-code".into()),
        harness: "Claude Code".into(),
        offers_sign_in: true,
    });
    turn.retry = Some(RetryOffer::default());
}

pub(super) fn signed_out() -> AgentEvent {
    let mut event = instances();
    if let AgentEvent::Instances(snapshot) = &mut event {
        for instance in snapshot.instances.iter_mut().filter(|instance| instance.config.enabled) {
            instance.state = crowbar_protocol::lever::InstanceState::NotSignedIn;
        }
    }
    event
}

/// The harness instances Lever has: OpenCode, a Claude Code, and a second
/// Claude Code for work that is switched off.
pub(super) fn instances() -> AgentEvent {
    instances_for(None)
}

pub(super) fn instances_for(active: Option<&str>) -> AgentEvent {
    use crowbar_protocol::lever::{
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
            background_compaction: None,
            prompt_suggestions: true,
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
    let mut instances = vec![
        instance("opencode", HarnessKind::OpenCode, "OpenCode", "#49D7E8", true),
        instance("claude-code", HarnessKind::ClaudeCode, "Claude Code", "#D97757", true),
        instance("claude-work", HarnessKind::ClaudeCode, "Claude Work", "#8B7CF6", false),
    ];
    if active == Some("codex") {
        instances.push(instance("codex", HarnessKind::Codex, "Codex", "#49D7E8", true));
    }
    AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances,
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
pub(super) fn threads(front: &str) -> AgentEvent {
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

pub(super) const SITE: &str = "/home/crowbar/Projects/site";

/// A thread that set itself to work later: a build in the background, a
/// window to look at when it opens, and a check every morning.
pub(super) fn waits_thread() -> ResumedThread {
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
        "Check build.log for errors and warnings.\n\n[A wait you set came: Process 4182 (npm) ends.]\n{\"matched\":true,\"event\":\"process_exited\",\"process\":{\"pid\":4182,\"command\":\"npm\",\"exit_code\":0,\"signal\":null}}\nThe wait w-b0a1c2d3e4f5 has ended.",
        "The build ended with exit code 0. Its log shows 214 pages built and no warnings.",
        TurnState::Done,
        (2400, 2390),
    );
    second.from_wait = true;
    second.acts = vec![act("l1", "read", "build.log", ActState::Done, None)];
    resumed(
        "t-site",
        "Build the site and keep an eye on the backup",
        SITE,
        vec![first, second],
    )
}

pub(super) fn wait(
    id: &str,
    on: &str,
    what: &str,
    repeat: bool,
    held: Option<&str>,
    next: Option<i64>,
    turns: u64,
) -> WaitWire {
    WaitWire {
        retry_turn: None,
        calendar: None,
        jobs: Vec::new(),
        wait: id.into(),
        thread: "t-site".into(),
        on: on.into(),
        what: what.into(),
        note: None,
        repeat,
        held: held.map(Into::into),
        next,
        set: unix_now() - 5390,
        turns,
        came: false,
    }
}

pub(super) fn backup_wait() -> WaitWire {
    use chrono::TimeZone;
    let morning = chrono::Local::now()
        .date_naive()
        .succ_opt()
        .and_then(|day| day.and_hms_opt(7, 0, 0))
        .and_then(|at| chrono::Local.from_local_datetime(&at).single())
        .map(|at| at.timestamp());
    let calendar = crowbar_protocol::lever::WaitCalendar {
        hour: 7,
        minute: 0,
        weekdays: crowbar_protocol::lever::WaitDay::ALL.to_vec(),
    };
    WaitWire {
        note: Some("Check the site's backup log and report any failures.".into()),
        what: calendar.label(Default::default()),
        calendar: Some(calendar),
        ..wait("w-c1d2e3f4a5b6", "time", "", true, None, morning, 3)
    }
}

pub(super) fn waits() -> AgentEvent {
    AgentEvent::Waits(vec![
        backup_wait(),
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
pub(super) fn threads_with_site(front: &str) -> AgentEvent {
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
pub(super) fn home() -> AgentEvent {
    AgentEvent::Dirs(DirListing {
        identity: None,
        repository: None,
        path: HOME.into(),
        home: HOME.into(),
        parent: Some("/home".into()),
        entries: Vec::new(),
    })
}

pub(super) fn closing(many: bool, paused: bool) -> crowbar_protocol::lever::WindowsClosing {
    use crowbar_protocol::lever::{ThreadEnding, WindowsClosing};
    let windows: &[&str] = if many {
        &[
            "Workspace 1: Editor — notes.txt",
            "Workspace 2: foot — make check",
            "Workspace 2: LibreOffice Calc — Budget 2027",
        ]
    } else {
        &["Workspace 1: Editor — notes.txt"]
    };
    WindowsClosing {
        revision: "r1".into(),
        end: if many {
            ThreadEnding::Delete
        } else {
            ThreadEnding::Archive
        },
        project: None,
        windows: windows.iter().map(|&window| window.into()).collect(),
        count: if many { 5 } else { 1 },
        asked: !many,
        paused,
    }
}

pub(super) fn dirs() -> AgentEvent {
    let entry = |name: &str| DirEntry {
        name: name.into(),
        path: format!("{HOME}/Projects/{name}"),
    };
    AgentEvent::Dirs(DirListing {
        identity: None,
        repository: None,
        path: format!("{HOME}/Projects"),
        home: HOME.into(),
        parent: Some(HOME.into()),
        entries: ["field-notes", "site", "trip-planner"].into_iter().map(entry).collect(),
    })
}

pub(super) fn threads_with_move(thread: &ResumedThread) -> AgentEvent {
    let AgentEvent::Threads { mut threads, finished } = threads("done") else {
        unreachable!()
    };
    let mut selected = summary(&thread.thread, &thread.title, &thread.cwd, "done", 0, 0);
    selected.instance.clone_from(&thread.instance);
    selected.harness_name.clone_from(&thread.harness_name);
    selected.model.clone_from(&thread.model);
    selected.effort.clone_from(&thread.effort);
    selected.mode.clone_from(&thread.mode);
    selected.turns = thread.turns.len() as u64;
    threads.insert(0, selected);
    AgentEvent::Threads { threads, finished }
}

pub(super) fn moved_thread() -> ResumedThread {
    use crowbar_protocol::lever::{HarnessKind, PendingMoveWire, ThreadMoveWire};
    let mut first = turn(
        1,
        "Audit the compositor lock screen for any race between unlock and focus restore.",
        "I checked `compositor/src/lock.rs` and `dispatch/seat.rs`. Unlock clears the lock surface before restoring keyboard focus to the prior window, so keystrokes never leak into the lock screen.",
        TurnState::Done,
        (900, 862),
    );
    first.acts = vec![
        act("m1", "read", "compositor/src/lock.rs", ActState::Done, None),
        act("m2", "read", "compositor/src/dispatch/seat.rs", ActState::Done, None),
    ];
    let mut second = turn(
        2,
        "Write a regression test covering unlock while a fullscreen window is active.",
        "Added `unlock_restores_focus_to_fullscreen_window` in `compositor/tests/lock.rs` and verified it passes under the headless backend.",
        TurnState::Done,
        (240, 205),
    );
    second.acts = vec![
        act("m3", "edit", "compositor/tests/lock.rs", ActState::Done, None),
        act(
            "m4",
            "command",
            "cargo test --manifest-path compositor/Cargo.toml --test lock",
            ActState::Done,
            Some("test unlock_restores_focus_to_fullscreen_window ... ok"),
        ),
    ];
    ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-moved".into(),
        title: "Audit lock screen unlock focus restore".into(),
        cwd: "/home/crowbar/Code/crowbaros".into(),
        instance: Some("claude-work".into()),
        session_instance: Some("opencode".into()),
        harness_name: Some("Claude Work".into()),
        model: Some("claude-opus-4-7".into()),
        effort: Some("high".into()),
        switches: Default::default(),
        mode: Some("ask-first".into()),
        working: false,
        pending_move: Some(PendingMoveWire {
            from_instance: "opencode".into(),
            from_harness_name: "OpenCode".into(),
            from_kind: Some(HarnessKind::OpenCode),
            from_accent: Some("#49D7E8".into()),
            from_model: Some("anthropic/claude-opus-5-5".into()),
            to_instance: "claude-work".into(),
            to_harness_name: "Claude Work".into(),
            to_kind: Some(HarnessKind::ClaudeCode),
            to_accent: Some("#8B7CF6".into()),
            to_model: Some("claude-opus-4-7".into()),
            mode_changed_to: None,
            pre_pending_mode: Some("ask-first".into()),
        }),
        moves: vec![ThreadMoveWire {
            turn: 2,
            from_instance: "claude-code".into(),
            from_harness_name: "Claude Code".into(),
            from_kind: Some(HarnessKind::ClaudeCode),
            from_accent: Some("#D97757".into()),
            from_model: Some("claude-sonnet-4-6".into()),
            to_instance: "opencode".into(),
            to_harness_name: "OpenCode".into(),
            to_kind: Some(HarnessKind::OpenCode),
            to_accent: Some("#49D7E8".into()),
            to_model: Some("anthropic/claude-opus-5-5".into()),
            mode_changed_to: Some("ask-first".into()),
            failed: false,
            error: None,
        }],
        turns: vec![first, second],
    }
}

/// A picture drawn from arithmetic, so the gallery ships no image files.
pub(super) fn picture(kind: &str) -> StagedImage {
    picture_sized(kind, 320, 240)
}

fn picture_sized(kind: &str, width: u32, height: u32) -> StagedImage {
    use base64::Engine as _;
    StagedImage {
        id: 0,
        mime_type: "image/png".into(),
        width,
        height,
        label: None,
        data_base64: base64::engine::general_purpose::STANDARD
            .encode(drawing(kind, 0, width, height))
            .into(),
        source_path: None,
    }
}

/// The PNG of a picture, with its colors turned by `tint`. The same kind has
/// the same content at every size.
pub(super) fn drawing(kind: &str, tint: u32, width: u32, height: u32) -> Vec<u8> {
    const BARS: [u32; 6] = [62, 94, 80, 128, 108, 155];
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| {
        let t = t.clamp(0., 1.);
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]
    };
    let frame = image::RgbaImage::from_fn(width, height, |x, y| {
        let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
        let (x, y) = (x * 320 / width, y * 240 / height);
        let rgb = match kind {
            "dusk" => {
                let sky = mix([250., 176., 92.], [92., 62., 138.], 1. - v * 1.25);
                let aspect = height as f32 / width as f32;
                let sun = ((u - 0.68).powi(2) + ((v - 0.58) * aspect).powi(2)).sqrt();
                let lit = mix([255., 236., 190.], sky, (sun - 0.09) * 40.);
                let ridge = 0.72 + 0.07 * (u * 9.).sin() + 0.03 * (u * 23.).cos();
                if v > ridge { [38., 34., 58.] } else { lit }
            }
            "chart" => {
                let bar = x
                    .checked_sub(34)
                    .filter(|left| left % 44 < 27)
                    .and_then(|left| Some((left / 44, *BARS.get((left / 44) as usize)?)));
                match bar {
                    Some((slot, height)) if (216 - height..216).contains(&y) => {
                        mix([64., 150., 214.], [73., 215., 232.], slot as f32 / 5.)
                    }
                    _ if (215..217).contains(&y) => [176., 184., 194.],
                    _ => [246., 247., 249.],
                }
            }
            _ => {
                let row = y / 20;
                let in_row = y % 20 < 8 && y > 38;
                let reach = 102 + (row * 37) % 150;
                if y < 24 {
                    [34., 40., 50.]
                } else if x < 83 {
                    if in_row && (13..64).contains(&x) {
                        [58., 68., 82.]
                    } else {
                        [24., 29., 37.]
                    }
                } else if in_row && (102..reach + 40).contains(&x) {
                    if row == 5 { [73., 215., 232.] } else { [92., 108., 128.] }
                } else {
                    [17., 21., 28.]
                }
            }
        };
        let ink = |place: u32| rgb[((place + tint) % 3) as usize] as u8;
        image::Rgba([ink(0), ink(1), ink(2), 255])
    });
    let mut png = Vec::new();
    if image::DynamicImage::ImageRgba8(frame)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .is_err()
    {
        png.clear();
    }
    png
}

/// A picture as Lever keeps it on a sent message.
pub(super) fn sent_picture(id: &str, kind: &str, label: &str) -> crate::agent::ImageAttachmentWire {
    let staged = picture(kind);
    crate::agent::ImageAttachmentWire {
        id: id.into(),
        mime_type: staged.mime_type,
        width: staged.width,
        height: staged.height,
        label: Some(label.into()),
        thumbnail_base64: Some(staged.data_base64.to_string()),
    }
}

pub(super) fn from_window(app_id: &str, title: &str) -> QuoteSource {
    QuoteSource {
        app_id: Some(app_id.into()),
        title: Some(title.into()),
        workspace: Some(1),
        ..QuoteSource::default()
    }
}

/// A quote staged on a thread from outside the drawer, with its pictures.
pub(super) fn quote(thread: &str, text: &str, comment: &str, source: QuoteSource, pictures: &[&str]) -> AgentIntent {
    AgentIntent::AddQuote(Box::new(QuoteInput {
        at: QuoteAt::Chosen(QuoteTarget::Thread(thread.into())),
        preview: text.into(),
        markdown: text.into(),
        is_code: false,
        code_language: None,
        comment: comment.into(),
        source: Some(source),
        images: pictures.iter().map(|kind| picture(kind)).collect(),
    }))
}

/// Where in the Chrome thread's first reply `words` were quoted, between
/// `before` and `after` as the drawer shows that reply.
pub(super) fn chrome_reply_place(
    before: &str,
    words: &str,
    after: &str,
) -> Option<crate::agent::quote_place::QuotePlace> {
    let text = format!("{before}{words}{after}");
    crate::agent::quote_place::QuotePlace::record(
        &text,
        before.len()..before.len() + words.len(),
        "t-chrome",
        Some(crowbar_protocol::lever::ForkPoint {
            turn: 1,
            message: crowbar_protocol::lever::ForkMessage::Reply,
        }),
        "Set Chrome as the default browser",
    )
}

/// A quote of the thread's own words, as the drawer's selection stages it.
pub(super) fn quote_of_thread(text: &str, comment: &str, code_language: Option<&str>) -> AgentIntent {
    let (before, after) = match code_language {
        Some(_) => (
            ", so this does the same thing:\n\n",
            "\n  x-scheme-handler/http x-schem",
        ),
        None => ("s it in /etc/xdg/mimeapps.list. ", ", so you can set Chrome in eithe"),
    };
    AgentIntent::AddQuote(Box::new(QuoteInput {
        preview: text.into(),
        markdown: match code_language {
            Some(language) => format!("```{language}\n{text}\n```"),
            None => text.into(),
        },
        is_code: code_language.is_some(),
        code_language: code_language.map(str::to_string),
        comment: comment.into(),
        source: chrome_reply_place(before, text, after).map(crate::agent::QuoteSource::from_thread),
        ..Default::default()
    }))
}

pub(super) fn guidance(thread: &str, instance: &str, name: &str, off: bool) -> AgentEvent {
    use crowbar_protocol::lever::{
        DefinitionPath, Guidance, GuidanceSkill, GuidanceTarget, HarnessGuidance, InstructionSource, InstructionState,
        RepositoryGuidance, SessionInstructions, SkillState, StartedInstructions, ThreadCapabilities,
    };
    let given = |revision: char, sources: &[(&str, InstructionState)]| SessionInstructions {
        revision: Some(revision.to_string().repeat(40)),
        sources: sources
            .iter()
            .filter_map(|(path, state)| {
                Some(InstructionSource {
                    path: DefinitionPath::try_from(path.replace("INSTANCE", instance)).ok()?,
                    state: *state,
                })
            })
            .collect(),
        withheld: None,
    };
    let sources = [
        ("global/instructions/style.md", InstructionState::Replaced),
        ("global/instructions/checks.md", InstructionState::Applies),
        ("global/skills/release/SKILL.md", InstructionState::Applies),
        ("harness/INSTANCE/instructions/style.md", InstructionState::Applies),
        ("harness/INSTANCE/instructions/reviews.md", InstructionState::Applies),
    ];
    let skill = |name: &str, description: &str, state| GuidanceSkill {
        name: name.into(),
        description: description.into(),
        state,
    };
    let tools = [
        "desktop_context",
        "capture_window",
        "list_windows",
        "read_window",
        "type_text",
        "click",
        "wait",
        "apps_start",
        "sound_read",
        "network_read",
        "delegate",
        "task_messages",
        "launch_thread",
        "request_secret",
    ];
    let capabilities = if off {
        ThreadCapabilities {
            unavailable: vec![format!("{name} is turned off.")],
            ..Default::default()
        }
    } else {
        ThreadCapabilities {
            skills: vec![
                skill(
                    "council",
                    "Use when the person asks three reviewers to check a change independently.",
                    SkillState::Missing,
                ),
                skill(
                    "crowbaros",
                    "Use for CrowbarOS actions, themes, settings and software.",
                    SkillState::Available,
                ),
            ],
            tools: tools.map(str::to_owned).into(),
            unavailable: Vec::new(),
        }
    };
    AgentEvent::Guidance(Box::new(Guidance {
        target: GuidanceTarget::Thread(thread.into()),
        harnesses: vec![HarnessGuidance {
            instance: instance.into(),
            name: name.into(),
            instructions: given('b', &sources),
            repository: vec![
                RepositoryGuidance {
                    path: format!("{HOME}/Code/crowbaros/CLAUDE.md"),
                    read_by_harness: true,
                },
                RepositoryGuidance {
                    path: format!("{HOME}/Code/crowbaros/AGENTS.md"),
                    read_by_harness: false,
                },
            ],
        }],
        started: Some(StartedInstructions {
            given: given('5', &sources[..4]),
            changed: true,
        }),
        capabilities: Some(capabilities),
    }))
}

pub(super) fn project_list(concurrent: bool) -> Vec<AgentEvent> {
    use crowbar_protocol::lever::{PendingRequest, ProjectIcon, ProjectSummary, RequestLink};

    let project = |id: &str, name: &str, path: &str| ProjectSummary {
        archive: None,
        pinned: false,
        icon: Default::default(),
        id: id.into(),
        name: name.into(),
        primary: format!("{HOME}/{path}"),
        folders: Vec::new(),
        folder_identities: Default::default(),
        start: Default::default(),
    };
    let mut book = project("book", "Manuscript", "Writing/Manuscript");
    book.icon = ProjectIcon::Pencil;
    book.pinned = true;
    let old = project("old", "Manuscript", "Archive/Manuscript");
    let mut photos = project("photos", "Photographs from the Pacific Northwest", "Pictures/Northwest");
    photos.icon = ProjectIcon::Image;
    let checking = |id: &str, title: &str, folder: &ProjectSummary, question: &str| {
        let mut row = summary(id, title, &folder.primary, "waiting", 30, 0);
        row.project = Some(folder.id.clone());
        row.effort = Some("high".into());
        row.pending.push(PendingRequest {
            link: RequestLink {
                thread: id.into(),
                turn: 2,
                request: "r-check".into(),
                share: false,
            },
            title: question.into(),
        });
        row
    };
    let mut working = summary(
        "t-footnotes",
        "Check the footnotes and references in the last three chapters",
        &book.primary,
        "working",
        10,
        1,
    );
    working.project = Some(book.id.clone());
    working.effort = Some("high".into());
    let mut finished = summary("t-map", "A map for chapter six", &old.primary, "done", 600, 0);
    finished.project = Some(old.id.clone());
    finished.unread = true;
    let mut threads = vec![
        working,
        checking(
            "t-notes",
            "Fix the captions in the first chapter",
            &book,
            "Use the shorter captions?",
        ),
        checking(
            "t-prints",
            "Select images for the autumn exhibition",
            &photos,
            "Which size should I print?",
        ),
        finished,
        summary("t-chrome", "Set Chrome as the default browser", HOME, "done", 420, 0),
        summary(
            "t-weather",
            "What is the forecast for the weekend?",
            HOME,
            "done",
            7200,
            0,
        ),
    ];
    if concurrent {
        let mut exporting = summary(
            "t-export",
            "Export the contact sheets",
            &photos.primary,
            "working",
            12,
            0,
        );
        exporting.project = Some(photos.id.clone());
        exporting.queued = true;
        threads.push(exporting);
    }
    for (index, title) in [
        "Review the bridge scene",
        "Compare two chapter openings",
        "Arrange the illustrations",
        "An index of character names",
        "Organize the bibliography",
        "First outline",
    ]
    .into_iter()
    .enumerate()
    {
        let mut row = summary(
            &format!("t-chapter-{index}"),
            title,
            &book.primary,
            "done",
            3600 * (index as i64 + 1),
            0,
        );
        row.project = Some(book.id.clone());
        threads.push(row);
    }
    vec![
        connected(None),
        home(),
        instances(),
        AgentEvent::Projects(vec![], vec![book, photos, old], Some(HOME.to_owned())),
        AgentEvent::Threads {
            threads,
            finished: false,
        },
        offer(),
        efforts(),
    ]
}

pub(super) fn project_actions() -> (
    Vec<std::sync::Arc<crate::agent::types::SavedAction>>,
    crowbar_protocol::lever::ProjectScriptRun,
    crowbar_protocol::lever::ProjectScriptRun,
) {
    use crate::agent::types::SavedAction;
    use crowbar_protocol::lever::{ProjectCopyLocation, ProjectScriptRun, ProjectScriptStatus};

    let folder = format!("{HOME}/Writing/Manuscript");
    let mut pdf = SavedAction::sample("book", "pdf", &folder);
    pdf.project_name = "Manuscript".into();
    pdf.command =
        "pandoc chapters/*.md --toc --pdf-engine=xelatex --metadata title='The Harbor' -o build/book.pdf".into();
    pdf.copies.push(ProjectCopyLocation {
        id: "c-book".into(),
        path: format!("{HOME}/Copies/c-book/Manuscript"),
        folder: folder.clone(),
        branch: Some("shorter-opening".into()),
    });
    let mut tests = pdf.clone();
    tests.script_id = "tests".into();
    tests.name = "Run tests".into();
    tests.command = "make check".into();
    let running = ProjectScriptRun {
        run_id: "a-1".into(),
        request_id: None,
        project: "book".into(),
        script_id: "pdf".into(),
        name: pdf.name.clone(),
        command: pdf.command.clone(),
        cwd: folder,
        thread_id: None,
        setup: false,
        status: ProjectScriptStatus::Running,
        elapsed_ms: 74_000,
        stdout: (1..=64).map(|n| format!("Reading chapters/{n:02}.md\n")).collect(),
        stderr: (2..=30)
            .step_by(2)
            .map(|n| format!("chapters/{n:02}.md: this chapter has no summary\n"))
            .collect(),
        stdout_truncated: false,
        stderr_truncated: false,
        stdout_omitted_bytes: 0,
        stderr_omitted_bytes: 0,
        exit_code: None,
        signal: None,
        diagnostic: None,
    };
    let pages = |from: u32, to: u32| {
        (from..=to)
            .map(|n| format!("Typesetting page {n} of 612\n"))
            .collect::<String>()
    };
    let failed = ProjectScriptRun {
        status: ProjectScriptStatus::Failed,
        stdout: format!("{}[1,204,388 bytes left out here]\n{}", pages(1, 40), pages(480, 540)),
        stdout_truncated: true,
        stdout_omitted_bytes: 1_204_388,
        stderr: "chapters/09.md:41: missing figure harbor-map.png\nError producing PDF.\n".into(),
        exit_code: Some(43),
        diagnostic: Some("The command failed (exit status: 43). Check its output before retrying.".into()),
        ..running.clone()
    };
    (vec![pdf.into(), tests.into()], running, failed)
}
